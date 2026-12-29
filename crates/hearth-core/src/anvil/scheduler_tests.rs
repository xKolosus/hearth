//! The scheduler's behaviour on a simulated 6-core, 16 GB PC: no clock, no processes, no builds.

use super::*;
use crate::anvil::NightRule;
use chrono::{DateTime, Duration, TimeZone, Utc};
use std::cell::RefCell;
use std::collections::HashSet;

const PC: Budget = Budget { cores: 4, ram_mb: 13 * 1024 };

#[derive(Default)]
struct Procs {
    dead: RefCell<HashSet<u32>>,
}

impl Procs {
    fn kill(&self, pid: u32) {
        self.dead.borrow_mut().insert(pid);
    }
}

impl ProcessProbe for Procs {
    fn is_alive(&self, pid: u32) -> bool {
        !self.dead.borrow().contains(&pid)
    }
}

fn t0() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 13, 18, 0, 0).unwrap()
}

fn at(secs: i64) -> DateTime<Utc> {
    t0() + Duration::seconds(secs)
}

fn req(holder: &str, kind: JobKind, weight: Weight, pid: u32) -> SlotRequest {
    SlotRequest {
        holder: holder.into(),
        provider: None,
        repo: "parrots".into(),
        command: format!("{} job", kind.as_str()),
        kind,
        weight,
        pid,
        expected_secs: None,
    }
}

fn light(holder: &str, pid: u32) -> SlotRequest {
    req(holder, JobKind::Other, Weight::new(1, 1024, DiskLoad::Light), pid)
}

fn build(holder: &str, pid: u32) -> SlotRequest {
    // It needs all the memory jobs get, so nothing runs beside it.
    req(holder, JobKind::Build, Weight::new(4, PC.ram_mb, DiskLoad::Heavy), pid)
}

fn state(s: &Scheduler, id: SlotId) -> SlotState {
    s.get(id).unwrap().state
}

fn granted(events: &[Event]) -> Vec<SlotId> {
    events.iter().filter_map(|e| if let Event::Granted(id) = e { Some(*id) } else { None }).collect()
}

/// Ticks with every process alive and RAM unknown, keeping all leases fresh.
fn tick(s: &mut Scheduler, now: DateTime<Utc>) -> Vec<SlotId> {
    let ids: Vec<SlotId> = s.live().map(|sl| sl.id).collect();
    for id in ids {
        s.heartbeat(id, now).unwrap();
    }
    granted(&s.tick(now, &Procs::default(), None))
}

#[test]
fn light_jobs_run_side_by_side_and_the_next_starts_when_one_is_released() {
    let mut s = Scheduler::new(PC, Policy::default());
    let ids: Vec<SlotId> = (0..5).map(|i| s.request(light(&format!("j{i}"), 100 + i), t0())).collect();
    assert_eq!(tick(&mut s, at(1)), ids[..3].to_vec());
    assert_eq!(state(&s, ids[3]), SlotState::Queued);
    assert_eq!(s.position(ids[3]), Some(1));
    assert_eq!(s.release(ids[1], at(5)), Ok(SlotState::Done));
    assert_eq!(tick(&mut s, at(6)), vec![ids[3]]);
    let run = s.get(ids[3]).unwrap();
    assert_eq!((run.started_at, s.get(ids[1]).unwrap().ended_at), (Some(at(6)), Some(at(5))));
}

#[test]
fn a_scan_waits_for_the_build_but_a_light_job_behind_it_goes_ahead() {
    let mut s = Scheduler::new(PC, Policy::default());
    let small_build = s.request(req("props", JobKind::Build, Weight::new(2, 4096, DiskLoad::Heavy), 1), t0());
    let scan = s.request(req("hub", JobKind::Scan, JobKind::Scan.default_weight(), 2), t0());
    let edit = s.request(light("ui", 3), t0());
    assert_eq!(tick(&mut s, at(1)), vec![small_build, edit]);
    assert_eq!(state(&s, scan), SlotState::Queued);
    s.release(small_build, at(60)).unwrap();
    assert_eq!(tick(&mut s, at(61)), vec![scan]);
}

#[test]
fn a_bench_waits_for_an_empty_machine_runs_alone_and_nothing_jumps_it() {
    let mut s = Scheduler::new(PC, Policy::default());
    let a = s.request(light("a", 1), t0());
    let bench = s.request(req("hp", JobKind::Bench, JobKind::Bench.default_weight(), 2), t0());
    let late = s.request(light("late", 3), t0());
    assert_eq!(tick(&mut s, at(1)), vec![a]);
    assert_eq!(state(&s, late), SlotState::Queued, "no backfill past an exclusive job");
    s.release(a, at(30)).unwrap();
    assert_eq!(tick(&mut s, at(31)), vec![bench]);
    assert_eq!(tick(&mut s, at(32)), Vec::<SlotId>::new());
    assert_eq!((s.summary().free_cores, s.summary().free_ram_mb), (0, 0), "a bench holds the whole machine");
    s.release(bench, at(90)).unwrap();
    assert_eq!(tick(&mut s, at(91)), vec![late]);
}

#[test]
fn a_heavy_job_lets_lighter_ones_pass_only_until_its_bypass_time_runs_out() {
    let policy = Policy { lease: Duration::seconds(90), max_bypass: Duration::minutes(10) };
    let mut s = Scheduler::new(PC, policy);
    let first = s.request(light("first", 1), t0());
    assert_eq!(tick(&mut s, at(1)), vec![first]);
    let heavy = s.request(build("hp", 2), at(2));
    let early = s.request(light("early", 3), at(3));
    assert_eq!(tick(&mut s, at(4)), vec![early], "within bypass time a light job passes the build");
    s.release(first, at(500)).unwrap();
    let late = s.request(light("late", 4), at(603));
    assert_eq!(tick(&mut s, at(603)), Vec::<SlotId>::new(), "past bypass time the build holds the line");
    assert_eq!(state(&s, late), SlotState::Queued);
    s.release(early, at(610)).unwrap();
    assert_eq!(tick(&mut s, at(611)), vec![heavy]);
    assert_eq!(state(&s, late), SlotState::Queued, "the build takes all the memory");
}

#[test]
fn a_dead_holder_or_a_lapsed_lease_frees_the_slot_and_the_next_job_starts_at_once() {
    let mut s = Scheduler::new(PC, Policy::default());
    let procs = Procs::default();
    let b1 = s.request(build("one", 11), t0());
    let b2 = s.request(build("two", 12), t0());
    let b3 = s.request(build("three", 0), t0());
    assert_eq!(granted(&s.tick(at(1), &procs, None)), vec![b1]);

    procs.kill(11);
    s.heartbeat(b2, at(30)).unwrap();
    s.heartbeat(b3, at(30)).unwrap();
    let ev = s.tick(at(31), &procs, None);
    assert_eq!(ev, vec![Event::Reaped(b1, ReapReason::ProcessGone), Event::Granted(b2)]);

    // b2's holder stops heart-beating; b3 (no pid) keeps its lease alive.
    s.heartbeat(b3, at(100)).unwrap();
    let ev = s.tick(at(130), &procs, None);
    assert_eq!(ev, vec![Event::Reaped(b2, ReapReason::LeaseExpired), Event::Granted(b3)]);
    assert_eq!(s.get(b2).unwrap().ended_at, Some(at(130)));
}

#[test]
fn a_waiter_that_died_in_the_queue_is_reaped_too() {
    let mut s = Scheduler::new(PC, Policy::default());
    let procs = Procs::default();
    let holder = s.request(build("holder", 1), t0());
    let waiter = s.request(build("waiter", 2), t0());
    s.tick(at(1), &procs, None);
    procs.kill(2);
    assert_eq!(s.tick(at(2), &procs, None), vec![Event::Reaped(waiter, ReapReason::ProcessGone)]);
    assert_eq!(state(&s, holder), SlotState::Running);
    assert_eq!(s.position(waiter), None);
}

#[test]
fn releasing_twice_or_an_unknown_slot_is_an_error_and_a_queued_release_cancels() {
    let mut s = Scheduler::new(PC, Policy::default());
    let a = s.request(build("a", 1), t0());
    let b = s.request(build("b", 2), t0());
    tick(&mut s, at(1));
    assert_eq!(s.release(b, at(2)), Ok(SlotState::Cancelled));
    assert_eq!(s.release(a, at(3)), Ok(SlotState::Done));
    assert_eq!(s.release(a, at(4)), Err(SchedError::NotLive(a, SlotState::Done)));
    assert_eq!(s.heartbeat(b, at(4)), Err(SchedError::NotLive(b, SlotState::Cancelled)));
    assert_eq!(s.release(99, at(4)), Err(SchedError::UnknownSlot(99)));
    assert_eq!(SchedError::NotLive(a, SlotState::Done).to_string(), "slot 1 is already done");
}

#[test]
fn an_oversized_request_is_cut_to_the_budget_and_runs_alone() {
    let mut s = Scheduler::new(PC, Policy::default());
    let big = s.request(req("big", JobKind::Build, Weight::new(16, 64 * 1024, DiskLoad::Heavy), 1), t0());
    let small = s.request(light("small", 2), t0());
    assert_eq!(s.get(big).unwrap().weight, Weight::new(4, 13 * 1024, DiskLoad::Heavy));
    assert_eq!(tick(&mut s, at(1)), vec![big]);
    assert_eq!(state(&s, small), SlotState::Queued);
}

#[test]
fn low_free_ram_stops_jobs_doubling_up_but_never_a_lone_job() {
    let mut s = Scheduler::new(PC, Policy::default());
    let procs = Procs::default();
    let a = s.request(light("a", 1), t0());
    let b = s.request(light("b", 2), t0());
    // 2.5 GB free: 0.5 GB above the reserve, so only one 1 GB job may start.
    assert_eq!(granted(&s.tick(at(1), &procs, Some(2560))), vec![a]);
    assert_eq!(state(&s, b), SlotState::Queued);
    s.release(a, at(2)).unwrap();
    assert_eq!(granted(&s.tick(at(3), &procs, Some(1024))), vec![b], "alone, it starts even when RAM is short");
    // Three minutes on, b has taken the memory it needs.
    s.heartbeat(b, at(80)).unwrap();
    s.heartbeat(b, at(160)).unwrap();
    let c = s.request(light("c", 3), at(184));
    let d = s.request(light("d", 4), at(184));
    // 3.5 GB free: 1.5 GB above the reserve, room for one more 1 GB job beside b.
    assert_eq!(granted(&s.tick(at(185), &procs, Some(3584))), vec![c]);
    s.heartbeat(d, at(185)).unwrap();
    assert_eq!(granted(&s.tick(at(186), &procs, Some(5 * 1024))), vec![d]);
}

#[test]
fn the_summary_counts_what_runs_and_waits() {
    let mut s = Scheduler::new(PC, Policy::default());
    s.request(req("b", JobKind::Build, Weight::new(2, 4096, DiskLoad::Heavy), 1), t0());
    s.request(light("l", 2), t0());
    s.request(req("scan", JobKind::Scan, JobKind::Scan.default_weight(), 3), t0());
    tick(&mut s, at(1));
    let sum = s.summary();
    assert_eq!(sum.in_use.running, 2);
    assert_eq!((sum.in_use.cores, sum.in_use.ram_mb, sum.in_use.disk_heavy), (3, 5120, 1));
    assert_eq!((sum.free_cores, sum.free_ram_mb, sum.queued), (1, 13 * 1024 - 5120, 1));
}

#[test]
fn a_rebuilt_scheduler_keeps_ids_unique_and_forgets_only_old_finished_slots() {
    let mut s = Scheduler::new(PC, Policy::default());
    let a = s.request(light("a", 1), t0());
    let b = s.request(light("b", 2), t0());
    tick(&mut s, at(1));
    s.release(a, at(10)).unwrap();
    let mut back = Scheduler::from_slots(PC, Policy::default(), s.slots().to_vec());
    let c = back.request(light("c", 3), at(20));
    assert!(c > b);
    back.forget_finished(at(5));
    assert!(back.get(a).is_some(), "ended at 10, after the cut");
    back.forget_finished(at(11));
    assert!(back.get(a).is_none());
    assert_eq!(back.live().count(), 2);
    back.reserve_ids_through(40);
    assert_eq!(back.request(light("d", 5), at(30)), 41);
    back.reserve_ids_through(7);
    assert_eq!(back.request(light("e", 6), at(30)), 42, "never goes back");
}

#[test]
fn an_outside_hold_runs_at_once_beside_whatever_runs_and_blocks_what_waits() {
    let mut s = Scheduler::new(PC, Policy::default());
    let a = s.request(light("a", 1), t0());
    tick(&mut s, at(1));
    let mut lock = req("parrots (build.lock)", JobKind::Other, Weight::exclusive(), 0);
    lock.expected_secs = Some(900);
    let held = s.hold_external(lock, Some(at(-60)), at(2));
    assert_eq!(state(&s, held), SlotState::Running);
    assert_eq!(s.get(held).unwrap().expected_end(), Some(at(840)));
    assert_eq!(state(&s, a), SlotState::Running, "what already ran keeps running");
    let b = s.request(light("b", 2), at(3));
    assert_eq!(tick(&mut s, at(4)), Vec::<SlotId>::new());
    s.release(held, at(10)).unwrap();
    assert_eq!(tick(&mut s, at(11)), vec![b]);
}

#[test]
fn a_running_slot_with_a_known_length_says_until_when() {
    let mut s = Scheduler::new(PC, Policy::default());
    let mut r = build("hp", 1);
    r.expected_secs = Some(600);
    let id = s.request(r, t0());
    assert_eq!(s.get(id).unwrap().expected_end(), None, "not started yet");
    tick(&mut s, at(30));
    let slot = s.get(id).unwrap();
    assert_eq!(slot.expected_end(), Some(at(630)));
    assert_eq!(slot.age_secs(at(90)), 60);
}

#[test]
fn each_job_in_line_says_what_it_waits_for() {
    let heavy = |cores, gb: u32| Weight::new(cores, gb * 1024, DiskLoad::Heavy);
    let easy = |cores, gb: u32| Weight::new(cores, gb * 1024, DiskLoad::Light);
    // (what runs, what waits, free memory by Windows in GB, the words)
    let cases = [
        (easy(2, 2), easy(1, 3), Some(3), "waits for memory: needs 3 GB, the PC can give 1 GB (2 GB is kept free)"),
        (easy(1, 11), easy(1, 3), None, "waits for memory: needs 3 GB, the running jobs leave 2 GB"),
                (heavy(1, 1), heavy(1, 1), Some(12), "waits for the disk: another job is using it heavily"),
        (easy(1, 1), Weight::exclusive(), Some(12), "waits for the running jobs to end: it runs alone"),
        (Weight::exclusive(), easy(1, 1), Some(12), "waits for a job that has the whole machine"),
    ];
    for (runs, waits, free, words) in cases {
        let mut s = Scheduler::new(PC, Policy::default());
        let first = s.request(req("one", JobKind::Other, runs, 1), t0());
        // It runs already when Windows is asked again: `free` is what is left beside it.
        tick(&mut s, t0());
        let next = s.request(req("two", JobKind::Other, waits, 2), at(201));
        let behind = s.request(req("three", JobKind::Other, waits, 3), at(202));
        s.heartbeat(first, at(200)).unwrap();
        s.tick(at(203), &Procs::default(), free.map(|gb| gb * 1024));
        assert_eq!(s.waits_for(next, at(204)).as_deref(), Some(words));
        assert_eq!(s.waits_for(first, at(204)), None, "{words}");
        // The one behind needs the same, but for a job that runs alone: nothing passes that.
        let alone = "waits behind #1 in line, which runs alone and goes next";
        let its = if waits.exclusive { alone } else { words };
        assert_eq!(s.waits_for(behind, at(204)).as_deref(), Some(its));
    }
}

#[test]
fn a_job_held_behind_one_that_waited_long_says_so_though_it_would_fit() {
    let mut s = Scheduler::new(PC, Policy::default());
    let small = |holder: &str, pid| req(holder, JobKind::Test, Weight::new(2, 6 * 1024, DiskLoad::Light), pid);
    let runs = s.request(small("one", 1), t0());
    let big = s.request(req("two", JobKind::Test, Weight::new(4, 12 * 1024, DiskLoad::Light), 2), t0());
    assert_eq!(tick(&mut s, at(1)), vec![runs]);
    let late = s.request(small("three", 3), at(700));
    assert_eq!(tick(&mut s, at(701)), Vec::<u64>::new(), "7 GB are free, and it may not take them");
    assert_eq!(s.waits_for(big, at(702)).as_deref(), Some("waits for memory: needs 12 GB, the running jobs leave 7 GB"));
    assert_eq!(s.waits_for(late, at(702)).as_deref(), Some("waits behind #1 in line, which has waited long and goes next"));
}

#[test]
fn a_job_whose_command_failed_frees_its_room_and_says_why() {
    let mut s = Scheduler::new(PC, Policy::default());
    let bench = s.request(req("hp", JobKind::Bench, JobKind::Bench.default_weight(), 1), t0());
    let waiting = s.request(build("next", 2), t0());
    assert_eq!(tick(&mut s, at(1)), vec![bench]);
    assert_eq!(s.fail(waiting, "exit code 1", at(3)), Ok(SlotState::Cancelled), "it never ran");
    assert_eq!(s.fail(bench, "exit code 101", at(4)), Ok(SlotState::Done));
    let word = |s: &Scheduler, id| s.get(id).map(|x| (x.state_word(), x.failed.clone()));
    assert_eq!(word(&s, bench), Some(("failed", Some("exit code 101".into()))));
    assert_eq!(word(&s, waiting), Some(("cancelled", None)));
    assert_eq!(s.running().count(), 0);
}

#[test]
fn a_job_stopped_at_its_cap_ends_timed_out_and_frees_its_room() {
    let mut s = Scheduler::new(PC, Policy::default());
    let bench = s.request(req("hp", JobKind::Bench, JobKind::Bench.default_weight(), 1), t0());
    let next = s.request(light("next", 2), t0());
    assert_eq!(tick(&mut s, at(1)), vec![bench]);
    assert_eq!(s.time_out(bench, at(30)), Ok(SlotState::TimedOut));
    assert_eq!(s.time_out(bench, at(31)), Err(SchedError::NotLive(bench, SlotState::TimedOut)));
    assert_eq!(tick(&mut s, at(31)), vec![next], "the next job starts at once");
    let waiting = s.request(build("waiting", 3), at(32));
    assert_eq!(s.time_out(waiting, at(33)), Ok(SlotState::Cancelled), "a queued job is only cancelled");
}

#[test]
fn a_pause_of_the_whole_pc_does_not_lapse_anyones_lease() {
    let mut s = Scheduler::new(PC, Policy::default());
    let procs = Procs::default();
    let b1 = s.request(build("one", 0), t0());
    let b2 = s.request(build("two", 0), t0());
    assert_eq!(granted(&s.tick(at(1), &procs, None)), vec![b1]);
    // The PC sleeps for an hour: nobody could heartbeat.
    assert_eq!(s.forgive_pause(Duration::seconds(3600)), vec![b1, b2]);
    assert_eq!(s.tick(at(3601), &procs, None), Vec::new(), "nothing lapses for the pause");
    assert_eq!(state(&s, b1), SlotState::Running);
    // A holder that stays silent after waking still lapses as usual.
    let ev = s.tick(at(3601 + 120), &procs, None);
    assert!(ev.contains(&Event::Reaped(b1, ReapReason::LeaseExpired)), "{ev:?}");
}

#[test]
fn a_strict_job_is_never_bypassed_even_within_bypass_time() {
    let mut s = Scheduler::new(PC, Policy::default());
    let first = s.request(light("first", 1), t0());
    assert_eq!(tick(&mut s, at(1)), vec![first]);
    let locked = s.request(build("hearth --build-lock", 2), at(2));
    s.set_order(locked, Order { strict: true, ..Order::default() });
    let early = s.request(light("early", 3), at(3));
    assert_eq!(tick(&mut s, at(4)), Vec::<SlotId>::new(), "nothing passes a strict job");
    assert_eq!(s.position(early), Some(2));
    s.release(first, at(30)).unwrap();
    assert_eq!(tick(&mut s, at(31)), vec![locked]);
    assert!(s.order(locked).strict);
    assert_eq!(s.order(early), Order::default());
}

#[test]
fn a_requeued_job_keeps_its_id_and_age_and_stays_at_the_head_of_the_line() {
    let mut s = Scheduler::new(PC, Policy::default());
    let locked = s.request(build("hearth --build-lock", 1), t0());
    s.set_order(locked, Order { strict: true, ..Order::default() });
    assert_eq!(tick(&mut s, at(1)), vec![locked]);
    let later = s.request(light("later", 2), at(2));
    // The holder finds build.lock taken by hand; serve follows that lock as an exclusive hold.
    let hand = s.hold_external(req("props (build.lock)", JobKind::Other, Weight::exclusive(), 0), None, at(3));
    assert_eq!(s.requeue(locked, at(3)), Ok(()));
    assert_eq!(s.requeue(locked, at(3)), Err(SchedError::NotLive(locked, SlotState::Queued)));
    let back = s.get(locked).unwrap();
    assert_eq!((back.state, back.created_at, back.started_at), (SlotState::Queued, t0(), None));
    assert_eq!((s.position(locked), s.position(later)), (Some(1), Some(2)));
    assert_eq!(tick(&mut s, at(4)), Vec::<SlotId>::new(), "nothing starts beside the hand lock");
    s.release(hand, at(60)).unwrap();
    assert_eq!(tick(&mut s, at(61)), vec![locked], "the strict job goes first and the light one still waits");
    assert_eq!(state(&s, later), SlotState::Queued);
}

// The night window. The rule reads UTC as local time here, so `day(h, m)` is the clock on the wall.

fn day(h: u32, m: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 14, h, m, 0).unwrap()
}

fn night_sched() -> Scheduler {
    let rule = NightRule::default().at_offset(chrono::FixedOffset::east_opt(0).unwrap());
    Scheduler::new(PC, Policy::default()).with_night(rule)
}

/// A bench queued as the service queues one: long and exclusive, so it waits for the night.
fn night_bench(s: &mut Scheduler, holder: &str, pid: u32, now: DateTime<Utc>) -> SlotId {
    let id = s.request(req(holder, JobKind::Bench, JobKind::Bench.default_weight(), pid), now);
    s.set_night(id, true, false);
    id
}

fn tick_at(s: &mut Scheduler, now: DateTime<Utc>) -> Vec<SlotId> {
    let ids: Vec<SlotId> = s.live().map(|sl| sl.id).collect();
    for id in ids {
        s.heartbeat(id, now).unwrap();
    }
    granted(&s.tick(now, &Procs::default(), None))
}

#[test]
fn a_long_bench_queued_by_day_is_deferred_and_a_later_short_job_runs_before_it() {
    let mut s = night_sched();
    let bench = night_bench(&mut s, "lore", 1, day(14, 0));
    let test = s.request(build("hearth", 2), day(14, 1));
    assert_eq!(tick_at(&mut s, day(14, 2)), vec![test], "the deferred bench holds no place against it");
    assert_eq!(state(&s, bench), SlotState::Queued);
    let why = s.deferral(bench, day(14, 2)).expect("deferred by day");
    assert_eq!(why.line(), "waits for 22:00 (bench > 20 min)");
    assert_eq!(s.deferral(test, day(14, 2)), None);
    s.release(test, day(14, 30)).unwrap();
    assert_eq!(tick_at(&mut s, day(15, 0)), Vec::<SlotId>::new(), "an idle machine still does not start it by day");
}

#[test]
fn the_deferred_bench_starts_when_the_window_opens_and_a_running_one_is_never_stopped() {
    let mut s = night_sched();
    let bench = night_bench(&mut s, "lore", 1, day(14, 0));
    assert_eq!(tick_at(&mut s, day(21, 59)), Vec::<SlotId>::new());
    assert_eq!(tick_at(&mut s, day(22, 0)), vec![bench]);
    assert_eq!(s.deferral(bench, day(22, 0)), None);
    // The window closes at 08:00; the bench keeps running past it, and still holds the machine.
    assert_eq!(tick_at(&mut s, day(8, 30) + Duration::days(1)), Vec::<SlotId>::new());
    assert_eq!(state(&s, bench), SlotState::Running);
}

#[test]
fn deferred_benches_keep_their_order_among_themselves() {
    let mut s = night_sched();
    let first = night_bench(&mut s, "a", 1, day(13, 0));
    let second = night_bench(&mut s, "b", 2, day(13, 1));
    let short = s.request(light("c", 3), day(13, 2));
    assert_eq!(tick_at(&mut s, day(14, 0)), vec![short]);
    s.release(short, day(14, 5)).unwrap();
    assert_eq!(tick_at(&mut s, day(22, 0)), vec![first], "the older bench first, the other waits behind it");
    assert_eq!(state(&s, second), SlotState::Queued);
    s.release(first, day(22, 50)).unwrap();
    assert_eq!(tick_at(&mut s, day(22, 51)), vec![second]);
}

#[test]
fn inside_the_window_a_night_slot_is_plain_fifo_and_nothing_jumps_it() {
    let mut s = night_sched();
    let a = s.request(light("a", 1), day(23, 0));
    let bench = night_bench(&mut s, "lore", 2, day(23, 1));
    let late = s.request(light("late", 3), day(23, 2));
    assert_eq!(tick_at(&mut s, day(23, 3)), vec![a]);
    assert_eq!(state(&s, late), SlotState::Queued, "an exclusive job holds the line, as before the rule");
    s.release(a, day(23, 10)).unwrap();
    assert_eq!(tick_at(&mut s, day(23, 11)), vec![bench]);
    assert_eq!(s.deferral(bench, day(23, 11)), None);
}

#[test]
fn a_slot_not_marked_night_only_is_never_deferred_whatever_the_hour() {
    let mut s = night_sched();
    let bench = s.request(req("old", JobKind::Bench, JobKind::Bench.default_weight(), 1), day(14, 0));
    assert_eq!(tick_at(&mut s, day(14, 1)), vec![bench], "a slot queued before the rule keeps its place");
}

#[test]
fn memory_wait_names_pc_memory_when_os_ram_is_tighter_than_budget() {
    let mut s = Scheduler::new(PC, Policy::default());
    let running = s.request(req("lore", JobKind::Test, Weight::new(2, 3400, DiskLoad::Heavy), 1), t0());
    assert_eq!(tick(&mut s, t0()), vec![running]);
    let waiter = s.request(req("bench", JobKind::Test, Weight::new(1, 1536, DiskLoad::Light), 2), at(1));
    s.tick(at(2), &Procs::default(), Some(2048));
    assert_eq!(
        s.waits_for(waiter, at(2)).as_deref(),
        Some("waits for memory: needs 1.5 GB, the PC can give 0 GB (2 GB is kept free)"),
    );
    // Without an OS reading, only the Anvil budget applies.
    let mut s2 = Scheduler::new(PC, Policy::default());
    s2.request(req("big", JobKind::Test, Weight::new(1, 12 * 1024, DiskLoad::Light), 1), t0());
    tick(&mut s2, t0());
    let waiter2 = s2.request(req("next", JobKind::Test, Weight::new(1, 2 * 1024, DiskLoad::Light), 2), at(1));
    s2.tick(at(2), &Procs::default(), None);
    assert_eq!(
        s2.waits_for(waiter2, at(2)).as_deref(),
        Some("waits for memory: needs 2 GB, the running jobs leave 1 GB"),
    );
}

/// A job of `gb` gigabytes, light or heavy on the disk, that asks for all four cores.
fn wide(holder: &str, pid: u32, gb: u32, disk: DiskLoad) -> SlotRequest {
    req(holder, JobKind::Test, Weight::new(4, gb * 1024, disk), pid)
}

#[test]
fn three_jobs_run_at_once_whatever_cores_they_ask_for() {
    let mut s = Scheduler::new(PC, Policy::default());
    let ids: Vec<SlotId> = (0..4).map(|i| s.request(wide("j", 1 + i, 1, DiskLoad::Light), t0())).collect();
    assert_eq!(tick(&mut s, at(1)), ids[..3].to_vec());
    assert_eq!(s.waits_for(ids[3], at(2)).as_deref(), Some("waits for a place: 3 jobs at once"));
}

#[test]
fn memory_a_job_has_not_taken_yet_is_not_lent_twice() {
    let mut s = Scheduler::new(PC, Policy::default());
    let procs = Procs::default();
    let first = s.request(wide("a", 1, 4, DiskLoad::Light), t0());
    assert_eq!(granted(&s.tick(at(0), &procs, Some(8 * 1024))), vec![first]);
    // Ten seconds on it has taken nothing, so Windows still says 8 GB: 6 to lend, less what the first will take.
    let second = s.request(wide("b", 2, 3, DiskLoad::Light), at(5));
    assert_eq!(granted(&s.tick(at(10), &procs, Some(8 * 1024))), Vec::<SlotId>::new());
    let why = "waits for memory: needs 3 GB, the PC can give 2 GB (2 GB is kept free)";
    assert_eq!(s.waits_for(second, at(10)).as_deref(), Some(why));
    for id in [first, second] {
        s.heartbeat(id, at(80)).unwrap();
        s.heartbeat(id, at(170)).unwrap();
    }
    // Three minutes on, what it uses is out of the free figure already.
    assert_eq!(granted(&s.tick(at(180), &procs, Some(5 * 1024 + 100))), vec![second]);
}

#[test]
fn all_a_job_needs_is_kept_for_it_until_three_minutes_have_passed() {
    let mut s = Scheduler::new(PC, Policy::default());
    let procs = Procs::default();
    let links_late = s.request(wide("a", 1, 4, DiskLoad::Light), t0());
    assert_eq!(granted(&s.tick(at(0), &procs, Some(8 * 1024))), vec![links_late]);
    let second = s.request(wide("b", 2, 3, DiskLoad::Light), at(5));
    for secs in [80, 160] {
        for id in [links_late, second] {
            s.heartbeat(id, at(secs)).unwrap();
        }
    }
    // It has taken 1 GB, and takes the rest when it links: of the 5 GB above the reserve, 4 are still its own.
    for secs in [90, 179] {
        assert_eq!(granted(&s.tick(at(secs), &procs, Some(7 * 1024))), Vec::<SlotId>::new(), "after {secs} s");
        let why = "waits for memory: needs 3 GB, the PC can give 1 GB (2 GB is kept free)";
        assert_eq!(s.waits_for(second, at(secs)).as_deref(), Some(why));
    }
    assert_eq!(granted(&s.tick(at(180), &procs, Some(5 * 1024))), vec![second], "now what Windows calls free is free");
}

/// A job that ends within `max` minutes, for backfill.
fn capped(s: &mut Scheduler, req: SlotRequest, max: u32, at: DateTime<Utc>) -> SlotId {
    let id = s.request(req, at);
    s.set_max_minutes(id, Some(max));
    id
}

#[test]
fn a_short_job_is_not_backfilled_into_the_memory_kept_for_the_one_that_waits_for_the_disk() {
    let mut s = Scheduler::new(PC, Policy::default()).with_backfill(BackfillRule::on(10));
    let runs = capped(&mut s, wide("a", 1, 2, DiskLoad::Heavy), 30, t0());
    let disk = s.request(wide("b", 2, 6, DiskLoad::Heavy), t0());
    assert_eq!(tick(&mut s, at(1)), vec![runs]);
    // 13 GB: 2 run and 6 are kept. All three would end long before the disk is expected to be free.
    let fat = capped(&mut s, wide("c", 3, 6, DiskLoad::Light), 5, at(1200));
    let by = capped(&mut s, wide("d", 4, 1, DiskLoad::Light), 5, at(1200));
    let short = capped(&mut s, wide("e", 5, 1, DiskLoad::Light), 5, at(1200));
    assert_eq!(tick(&mut s, at(1202)), vec![by, short]);
    assert!(s.is_backfilled(short) && !s.is_backfilled(by), "the third place may still be used: the disk's job gives its own");
    // It ends earlier than anybody knew, and nothing stands in the way.
    s.release(runs, at(1300)).unwrap();
    assert_eq!(tick(&mut s, at(1301)), vec![disk]);
    assert_eq!(state(&s, fat), SlotState::Queued);
}

#[test]
fn backfill_behind_another_head_keeps_the_memory_of_the_one_that_waits_for_the_disk() {
    let mut s = Scheduler::new(PC, Policy::default()).with_backfill(BackfillRule::on(10));
    let runs = capped(&mut s, wide("a", 1, 2, DiskLoad::Heavy), 30, t0());
    let disk = s.request(wide("b", 2, 6, DiskLoad::Heavy), t0());
    let locked = s.request(wide("c", 3, 12, DiskLoad::Light), t0());
    s.set_order(locked, Order { strict: true, ..Order::default() });
    assert_eq!(tick(&mut s, at(1)), vec![runs]);
    // The strict job is the head: nothing passes it but backfill, and #1 still keeps its memory.
    let fat = capped(&mut s, wide("d", 4, 6, DiskLoad::Light), 5, at(1200));
    let thin = capped(&mut s, wide("e", 5, 1, DiskLoad::Light), 5, at(1200));
    assert_eq!(tick(&mut s, at(1202)), vec![thin]);
    assert!(s.is_backfilled(thin));
    s.release(runs, at(1300)).unwrap();
    assert_eq!(tick(&mut s, at(1301)), vec![disk]);
    assert_eq!((state(&s, locked), state(&s, fat)), (SlotState::Queued, SlotState::Queued));
}

#[test]
fn a_job_that_waits_only_for_the_disk_lets_others_by_and_keeps_its_place() {
    let mut s = Scheduler::new(PC, Policy::default());
    let runs = s.request(wide("a", 1, 2, DiskLoad::Heavy), t0());
    let disk = s.request(wide("b", 2, 4, DiskLoad::Heavy), t0());
    assert_eq!(tick(&mut s, at(1)), vec![runs]);
    // Long past the ten minutes: one may go by, a second would take the kept place.
    let by = s.request(light("c", 3), at(1200));
    let more = s.request(light("d", 4), at(1201));
    assert_eq!(tick(&mut s, at(1202)), vec![by]);
    assert_eq!(s.waits_for(disk, at(1203)).as_deref(), Some("waits for the disk: another job is using it heavily"));
    assert_eq!(s.waits_for(more, at(1203)).as_deref(), Some("waits behind #1 in line, whose place is kept until the disk is free"));
    s.release(runs, at(1300)).unwrap();
    assert_eq!(tick(&mut s, at(1301)), vec![disk, more], "it starts the moment the disk is free");
}

#[test]
fn a_job_may_not_go_by_into_the_memory_the_waiting_one_needs() {
    let mut s = Scheduler::new(PC, Policy::default());
    let runs = s.request(wide("a", 1, 4, DiskLoad::Heavy), t0());
    let disk = s.request(wide("b", 2, 7, DiskLoad::Heavy), t0());
    assert_eq!(tick(&mut s, at(1)), vec![runs]);
    let fat = s.request(wide("c", 3, 3, DiskLoad::Light), at(1200));
    let thin = s.request(wide("d", 4, 2, DiskLoad::Light), at(1201));
    assert_eq!(tick(&mut s, at(1202)), vec![thin], "13 GB: 4 run, 7 are kept, 2 are left");
    assert_eq!((state(&s, disk), state(&s, fat)), (SlotState::Queued, SlotState::Queued));
}
