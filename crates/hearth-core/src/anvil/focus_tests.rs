//! A focus on a simulated 6-core, 16 GB PC (4 cores and 13 GB for jobs), with an injected clock: a test for each rule,
//! what is owed to the other projects, and what each waiting job is told.

use super::*;
use chrono::{DateTime, Duration, FixedOffset, TimeZone, Utc};

const PC: Budget = Budget { cores: 4, ram_mb: 13 * 1024 };

/// Jobs here ask for quarters of the PC: a core and 3 GB each. Memory is what they run short of.
const QUARTER_MB: u32 = 3 * 1024;

struct Alive;
impl ProcessProbe for Alive {
    fn is_alive(&self, _: u32) -> bool {
        true
    }
}

/// Minutes after 14:00.
fn min(m: i64) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 23, 14, 0, 0).unwrap() + Duration::minutes(m)
}

fn sched() -> Scheduler {
    let night = NightRule::default().at_offset(FixedOffset::east_opt(0).unwrap());
    Scheduler::new(PC, Policy::default()).with_night(night)
}

/// A job of `repo` asking `cores` quarters of the PC, light on the disk, with its cap in minutes.
fn job(s: &mut Scheduler, repo: &str, cores: u32, max: Option<u32>, at: DateTime<Utc>) -> SlotId {
    weighing(s, repo, Weight::new(cores, cores * QUARTER_MB, DiskLoad::Light), max, at)
}

fn weighing(s: &mut Scheduler, repo: &str, weight: Weight, max: Option<u32>, at: DateTime<Utc>) -> SlotId {
    let req = SlotRequest {
        holder: format!("{repo} agent"),
        provider: None,
        repo: repo.into(),
        command: "cargo test".into(),
        kind: if weight.exclusive { JobKind::Bench } else { JobKind::Test },
        weight,
        pid: 0,
        expected_secs: None,
    };
    let id = s.request(req, at);
    s.set_max_minutes(id, max);
    id
}

fn strict(s: &mut Scheduler, id: SlotId) {
    s.set_order(id, Order { strict: true, ..Order::default() });
}

fn focus_on(s: &mut Scheduler, project: &str, until: i64, only: bool, at: i64) {
    let focus = Focus { project: project.into(), folder: None, until: min(until), only, why: None, set_by: None };
    s.set_focus(focus.checked(min(at)).unwrap(), min(at));
}

/// Ticks at `m` with every lease fresh; the slots granted.
fn tick(s: &mut Scheduler, m: i64) -> Vec<SlotId> {
    let ids: Vec<SlotId> = s.live().map(|sl| sl.id).collect();
    for id in ids {
        s.heartbeat(id, min(m)).unwrap();
    }
    s.tick(min(m), &Alive, None)
        .into_iter()
        .filter_map(|e| if let Event::Granted(id) = e { Some(id) } else { None })
        .collect()
}

fn end(s: &mut Scheduler, id: SlotId, m: i64) {
    s.release(id, min(m)).unwrap();
}

fn state(s: &Scheduler, id: SlotId) -> SlotState {
    s.get(id).unwrap().state
}

const NONE: Vec<SlotId> = Vec::new();

#[test]
fn the_projects_jobs_start_before_the_others_and_nothing_that_runs_is_stopped() {
    let mut s = sched();
    let running = job(&mut s, "lore", 4, None, min(0));
    assert_eq!(tick(&mut s, 0), [running]);
    let lore = job(&mut s, "lore", 4, Some(5), min(1));
    let hearth = job(&mut s, "Hearth", 4, None, min(2));
    focus_on(&mut s, "hearth", 120, false, 3);
    assert_eq!(tick(&mut s, 3), NONE);
    assert_eq!(state(&s, running), SlotState::Running, "it keeps running");
    assert_eq!((s.position(hearth), s.position(lore)), (Some(1), Some(2)));
    end(&mut s, running, 10);
    assert_eq!(tick(&mut s, 10), [hearth]);
    let again = job(&mut s, "hearth", 4, None, min(11));
    end(&mut s, hearth, 20);
    assert_eq!(tick(&mut s, 20), [again], "one asked for later goes first too");
    end(&mut s, again, 30);
    assert_eq!(tick(&mut s, 30), [lore], "none of the project's waits: the others run");
}

#[test]
fn others_use_the_room_left_only_when_they_are_sure_to_end_before_the_project_could_start() {
    let mut s = sched();
    let running = job(&mut s, "hearth", 3, Some(60), min(0));
    tick(&mut s, 0);
    focus_on(&mut s, "hearth", 240, false, 0);
    let waits = job(&mut s, "hearth", 2, None, min(1));
    let open_end = job(&mut s, "lore", 1, None, min(2));
    let long = job(&mut s, "lore", 1, Some(15), min(2));
    let short = job(&mut s, "lore", 1, Some(5), min(3));
    assert_eq!(tick(&mut s, 3), [short], "backfill is off in anvil.json: the focus fills the room itself");
    assert!(s.is_backfilled(short));
    end(&mut s, short, 8);
    assert_eq!(tick(&mut s, 8), NONE);
    assert_eq!((state(&s, open_end), state(&s, long)), (SlotState::Queued, SlotState::Queued));
    let late = job(&mut s, "lore", 1, Some(5), min(56));
    assert_eq!(tick(&mut s, 56), NONE, "it could still run at minute 60");
    end(&mut s, running, 57);
    assert_eq!(tick(&mut s, 57), [waits, long, late], "nothing of the project waits any more");
    assert_eq!(state(&s, open_end), SlotState::Queued, "nobody knows how long it takes");
}

#[test]
fn nothing_uses_the_room_left_while_the_project_waits_for_the_whole_pc() {
    let mut s = sched();
    job(&mut s, "hearth", 2, Some(60), min(0));
    tick(&mut s, 0);
    focus_on(&mut s, "hearth", 240, false, 0);
    weighing(&mut s, "hearth", Weight::exclusive(), Some(10), min(1));
    job(&mut s, "lore", 1, Some(2), min(2));
    assert_eq!(tick(&mut s, 2), NONE);
}

#[test]
fn only_keeps_the_others_waiting_on_an_idle_pc_until_it_ends_by_itself() {
    let mut s = sched();
    focus_on(&mut s, "hearth", 60, true, 0);
    let lore = job(&mut s, "lore", 1, Some(2), min(1));
    assert_eq!(tick(&mut s, 1), NONE);
    assert_eq!(s.waits_for(lore, min(1)).as_deref(), Some("waits: only Hearth runs until 15:00"));
    let hearth = job(&mut s, "hearth", 1, None, min(2));
    assert_eq!(tick(&mut s, 2), [hearth]);
    assert_eq!(tick(&mut s, 59), NONE);
    assert_eq!(tick(&mut s, 60), [lore]);
    assert!(s.focus().is_none());
}

#[test]
fn the_project_passes_a_build_lock_job_and_lighter_jobs_of_no_focus_do_not() {
    let mut s = sched();
    let running = job(&mut s, "hearth", 3, Some(60), min(0));
    tick(&mut s, 0);
    focus_on(&mut s, "hearth", 240, false, 0);
    let locked = job(&mut s, "lore", 2, Some(20), min(1));
    strict(&mut s, locked);
    let light = job(&mut s, "gatafy", 1, Some(5), min(2));
    assert_eq!(tick(&mut s, 2), NONE, "the lock job keeps its promise against gatafy's");
    let hearth = job(&mut s, "hearth", 1, None, min(3));
    assert_eq!(tick(&mut s, 3), [hearth]);
    // The same while one of the project's waits, and room is left.
    let big = job(&mut s, "hearth", 4, None, min(4));
    assert_eq!(tick(&mut s, 4), NONE);
    end(&mut s, hearth, 5);
    assert_eq!(tick(&mut s, 5), NONE);
    assert_eq!(state(&s, light), SlotState::Queued);
    end(&mut s, running, 6);
    assert_eq!(tick(&mut s, 6), [big]);
}

#[test]
fn a_build_lock_job_of_the_project_is_not_passed_by_its_own_short_checks() {
    let mut s = sched();
    let running = job(&mut s, "lore", 4, None, min(0));
    tick(&mut s, 0);
    focus_on(&mut s, "hearth", 240, false, 0);
    let locked = job(&mut s, "hearth", 4, Some(30), min(1));
    strict(&mut s, locked);
    let check = job(&mut s, "hearth", 1, Some(2), min(2));
    assert_eq!(tick(&mut s, 2), NONE);
    assert_eq!((s.position(locked), s.position(check)), (Some(1), Some(2)));
    end(&mut s, running, 3);
    assert_eq!(tick(&mut s, 3), [locked]);
}

#[test]
fn a_bench_of_another_project_waits_for_the_end_holds_no_place_and_then_goes_first() {
    let mut s = sched();
    focus_on(&mut s, "hearth", 60, false, 0);
    let bench = weighing(&mut s, "lore", Weight::exclusive(), Some(10), min(1));
    assert_eq!(tick(&mut s, 1), NONE, "even on an idle PC");
    assert_eq!(s.waits_for(bench, min(1)).as_deref(), Some("waits: Hearth goes first until 15:00"));
    let light = job(&mut s, "lore", 1, Some(20), min(2));
    assert_eq!(tick(&mut s, 2), [light], "the ones behind it are admitted as if it were absent");
    let later = job(&mut s, "hearth", 4, None, min(3));
    tick(&mut s, 3);
    end(&mut s, light, 60);
    assert_eq!(tick(&mut s, 60), [bench], "older than the project's own job");
    end(&mut s, bench, 70);
    assert_eq!(tick(&mut s, 70), [later]);
}

#[test]
fn the_night_rule_stays_as_it_is_for_the_projects_own_long_bench() {
    let mut s = sched();
    focus_on(&mut s, "hearth", 600, false, 0);
    let bench = weighing(&mut s, "hearth", Weight::exclusive(), Some(60), min(1));
    s.set_night(bench, true, false);
    let check = job(&mut s, "hearth", 1, Some(5), min(2));
    let lore = job(&mut s, "lore", 1, Some(20), min(3));
    assert_eq!(tick(&mut s, 3), [check, lore], "by day it holds no place");
    end(&mut s, check, 10);
    end(&mut s, lore, 10);
    assert_eq!(tick(&mut s, 479), NONE);
    assert_eq!(tick(&mut s, 480), [bench], "22:00");
}

#[test]
fn when_it_ends_the_old_order_is_back_and_nobody_lost_their_place() {
    let mut s = sched();
    let running = job(&mut s, "gatafy", 4, None, min(0));
    tick(&mut s, 0);
    let first = job(&mut s, "lore", 4, None, min(1));
    let second = job(&mut s, "hearth", 4, None, min(2));
    let third = job(&mut s, "gatafy", 1, None, min(3));
    focus_on(&mut s, "hearth", 60, false, 4);
    tick(&mut s, 4);
    assert_eq!(s.line(), [second, first, third]);
    assert_eq!(s.end_focus(min(20)).map(|f| f.project), Some("hearth".into()));
    assert!(s.end_focus(min(20)).is_none());
    assert_eq!(s.line(), [first, second, third]);
    end(&mut s, running, 21);
    assert_eq!(tick(&mut s, 21), [first], "it waited longest, and past its bypass time nothing lighter passes it");
}

#[test]
fn a_focus_set_again_lets_the_job_that_waited_longest_through_first() {
    let mut s = sched();
    let running = job(&mut s, "hearth", 4, None, min(0));
    tick(&mut s, 0);
    focus_on(&mut s, "hearth", 60, false, 0);
    let (lore, gatafy) = (job(&mut s, "lore", 4, None, min(1)), job(&mut s, "gatafy", 1, None, min(2)));
    let hearth = job(&mut s, "hearth", 1, Some(5), min(3));
    assert_eq!(tick(&mut s, 61), NONE);
    assert!(s.focus().is_none(), "over");
    focus_on(&mut s, "hearth", 180, true, 62);
    assert_eq!(s.line(), [lore, hearth, gatafy]);
    assert_eq!(s.waits_for(lore, min(62)).as_deref(), Some("waits for memory: needs 12 GB, the running jobs leave 1 GB"), "it is not held");
    end(&mut s, running, 63);
    assert_eq!(tick(&mut s, 63), [lore]);
    end(&mut s, lore, 70);
    assert_eq!(tick(&mut s, 70), [hearth], "one, not two");
    assert_eq!(tick(&mut s, 71), NONE);
    assert_eq!(state(&s, gatafy), SlotState::Queued);
    // The next time it is gatafy's turn.
    s.end_focus(min(80)).unwrap();
    end(&mut s, hearth, 80);
    focus_on(&mut s, "hearth", 180, true, 80);
    assert_eq!(tick(&mut s, 80), [gatafy]);
}

#[test]
fn the_one_let_through_may_be_a_bench_and_holds_the_line_until_the_pc_is_free() {
    let mut s = sched();
    focus_on(&mut s, "hearth", 60, false, 0);
    let bench = weighing(&mut s, "lore", Weight::exclusive(), Some(10), min(1));
    let running = job(&mut s, "hearth", 1, None, min(2));
    assert_eq!(tick(&mut s, 2), [running]);
    tick(&mut s, 60);
    focus_on(&mut s, "hearth", 120, false, 61);
    let light = job(&mut s, "hearth", 1, None, min(62));
    assert_eq!(tick(&mut s, 62), NONE);
    end(&mut s, running, 63);
    assert_eq!(tick(&mut s, 63), [bench]);
    end(&mut s, bench, 70);
    assert_eq!(tick(&mut s, 70), [light]);
}

#[test]
fn nothing_is_owed_to_a_job_that_did_not_wait_out_a_focus() {
    let mut s = sched();
    focus_on(&mut s, "hearth", 60, true, 0);
    tick(&mut s, 60);
    let lore = job(&mut s, "lore", 1, None, min(61));
    focus_on(&mut s, "hearth", 120, true, 62);
    assert_eq!(tick(&mut s, 62), NONE);
    assert_eq!(state(&s, lore), SlotState::Queued);
}

#[test]
fn changing_a_focus_is_no_end_until_it_would_last_more_than_a_day() {
    let mut s = sched();
    focus_on(&mut s, "hearth", 60, true, 0);
    let lore = job(&mut s, "lore", 1, None, min(1));
    focus_on(&mut s, "hearth", 24 * 60, true, 30);
    assert_eq!(tick(&mut s, 30), NONE);
    focus_on(&mut s, "gatafy", 24 * 60 + 1, true, 120);
    assert_eq!(tick(&mut s, 120), [lore], "a day on end: one goes first");
    let next = job(&mut s, "lore", 1, None, min(121));
    focus_on(&mut s, "hearth", 25 * 60, true, 122);
    assert_eq!(tick(&mut s, 122), NONE, "a new day began");
    assert_eq!(state(&s, next), SlotState::Queued);
}

#[test]
fn every_worktree_of_the_repository_counts_whatever_name_the_job_was_given() {
    let mut s = sched();
    let focus = Focus {
        project: "hearth".into(),
        folder: Some("/code/hearth".into()),
        until: min(60),
        only: true,
        why: None,
        set_by: None,
    };
    s.set_focus(focus, min(0));
    let worktree = job(&mut s, "agent-a290f397", 1, None, min(0));
    s.set_folder(worktree, Some("/code/hearth".into()));
    let named = job(&mut s, "HEARTH", 1, None, min(0));
    let elsewhere = job(&mut s, "hearth", 1, None, min(0));
    s.set_folder(elsewhere, Some("/code/lore".into()));
    assert_eq!(tick(&mut s, 0), [worktree, named]);
    assert!(!s.in_focus(elsewhere));
}

#[test]
fn inside_the_project_short_checks_go_first_and_a_long_job_is_passed_at_most_twice() {
    let mut s = sched();
    let running = job(&mut s, "lore", 4, None, min(0));
    tick(&mut s, 0);
    let long = job(&mut s, "hearth", 4, Some(40), min(1));
    let checks: Vec<SlotId> = (0..3).map(|i| job(&mut s, "hearth", 4, Some(5), min(2 + i))).collect();
    assert_eq!(s.line(), [long, checks[0], checks[1], checks[2]], "without a focus the oldest goes first");
    focus_on(&mut s, "hearth", 240, false, 5);
    assert_eq!(s.line(), [checks[0], checks[1], long, checks[2]]);
    end(&mut s, running, 6);
    for (i, expected) in [checks[0], checks[1], long, checks[2]].into_iter().enumerate() {
        let m = 6 + 5 * i as i64;
        assert_eq!(tick(&mut s, m), [expected], "turn {i}");
        end(&mut s, expected, m + 4);
    }
}

#[test]
fn a_long_job_that_waits_for_room_is_passed_twice_and_then_holds_the_line() {
    let mut s = sched();
    let running = job(&mut s, "lore", 1, Some(60), min(0));
    tick(&mut s, 0);
    focus_on(&mut s, "hearth", 240, false, 0);
    let long = job(&mut s, "hearth", 4, Some(40), min(1));
    let light: Vec<SlotId> = (0..3).map(|_| job(&mut s, "hearth", 1, Some(20), min(1))).collect();
    assert_eq!(tick(&mut s, 1), light[..2].to_vec(), "there is room for the third");
    assert_eq!(s.project(long).passed, MOST_PASSES);
    let check = job(&mut s, "hearth", 1, Some(5), min(2));
    assert_eq!(tick(&mut s, 2), NONE);
    // A restart remembers it.
    let mut again = Scheduler::from_slots(PC, Policy::default(), s.slots().to_vec()).with_night(s.night());
    again.set_focus_book(s.focus_book().clone());
    again.set_project(long, s.project(long));
    assert_eq!(tick(&mut again, 3), NONE);
    for id in [running, light[0], light[1]] {
        end(&mut again, id, 4);
    }
    assert_eq!(tick(&mut again, 4), [long]);
    assert_eq!(state(&again, check), SlotState::Queued);
}

#[test]
fn a_bench_of_the_project_is_not_passed_by_its_checks() {
    let mut s = sched();
    let running = job(&mut s, "lore", 1, None, min(0));
    tick(&mut s, 0);
    focus_on(&mut s, "hearth", 240, false, 0);
    let bench = weighing(&mut s, "hearth", Weight::exclusive(), Some(5), min(1));
    job(&mut s, "hearth", 1, Some(2), min(2));
    assert_eq!(tick(&mut s, 2), NONE);
    end(&mut s, running, 3);
    assert_eq!(tick(&mut s, 3), [bench]);
}

#[test]
fn with_backfill_on_a_long_job_is_still_passed_at_most_twice() {
    let mut s = sched().with_backfill(BackfillRule::on(10));
    job(&mut s, "lore", 1, Some(120), min(0));
    tick(&mut s, 0);
    focus_on(&mut s, "hearth", 240, false, 0);
    let long = job(&mut s, "hearth", 4, Some(40), min(1));
    let light: Vec<SlotId> = (0..3).map(|_| job(&mut s, "hearth", 1, Some(5), min(1))).collect();
    let lore = job(&mut s, "lore", 1, Some(4), min(1));
    assert_eq!(tick(&mut s, 1), light[..2].to_vec());
    end(&mut s, light[0], 2);
    assert_eq!(tick(&mut s, 2), [lore], "the room left is still used by others");
    assert_eq!((state(&s, long), state(&s, light[2])), (SlotState::Queued, SlotState::Queued));
}

#[test]
fn each_job_a_focus_holds_says_so_and_the_others_say_what_they_need() {
    let mut s = sched();
    let running = job(&mut s, "hearth", 4, None, min(0));
    tick(&mut s, 0);
    let lore: Vec<SlotId> = (1..3).map(|m| job(&mut s, "lore", 1, Some(20), min(m))).collect();
    focus_on(&mut s, "hearth", 60, false, 3);
    assert_eq!(s.waits_for(lore[0], min(3)).as_deref(), Some("waits for memory: needs 3 GB, the running jobs leave 1 GB"));
    assert_eq!(s.waits_for(lore[1], min(3)).as_deref(), Some("waits for memory: needs 3 GB, the running jobs leave 1 GB"), "none of the project's waits, so the focus holds nobody");
    let hearth = job(&mut s, "hearth", 2, None, min(4));
    for id in &lore {
        assert_eq!(s.waits_for(*id, min(4)).as_deref(), Some("waits: Hearth goes first until 15:00"));
    }
    assert_eq!(s.waits_for(hearth, min(4)).as_deref(), Some("waits for memory: needs 6 GB, the running jobs leave 1 GB"));
    assert_eq!(s.waits_for(running, min(4)), None);
    let behind = "waits behind #1 in line, which has waited long and goes next";
    assert_eq!(s.waits_for(lore[1], min(60)).as_deref(), Some(behind), "its time has come");
}

#[test]
fn a_job_that_waits_for_the_disk_is_said_to_let_others_by_when_it_does() {
    let mut s = sched();
    let heavy = |gb: u32| Weight::new(1, gb * 1024, DiskLoad::Heavy);
    let light = Weight::new(1, 1024, DiskLoad::Light);
    let runs = weighing(&mut s, "lore", heavy(2), None, min(0));
    assert_eq!(tick(&mut s, 0), [runs]);
    focus_on(&mut s, "hearth", 120, false, 0);
    let disk = weighing(&mut s, "lore", heavy(4), Some(10), min(1));
    assert_eq!(tick(&mut s, 1), NONE);
    // None of the project's waits: the others go by the usual rules, and after ten minutes its place is kept.
    let by = weighing(&mut s, "lore", light, Some(5), min(12));
    let more = weighing(&mut s, "lore", light, Some(5), min(12));
    assert_eq!(tick(&mut s, 12), [by]);
    assert_eq!(s.waits_for(disk, min(12)).as_deref(), Some("waits for the disk: another job is using it heavily"));
    let kept = "waits behind #1 in line, whose place is kept until the disk is free";
    assert_eq!(s.waits_for(more, min(12)).as_deref(), Some(kept));
    // One of the project's own that waited as long holds the whole line, though there is room.
    let own = weighing(&mut s, "hearth", heavy(4), None, min(13));
    assert_eq!(tick(&mut s, 13), NONE);
    let later = weighing(&mut s, "hearth", light, None, min(24));
    assert_eq!(tick(&mut s, 24), NONE);
    assert_eq!((s.position(own), s.position(later)), (Some(1), Some(2)));
    let behind = "waits behind #1 in line, which has waited long and goes next";
    assert_eq!(s.waits_for(later, min(24)).as_deref(), Some(behind));
}

// While none of the project's jobs waits, another project's may not shut it out for long.

#[test]
fn a_long_job_that_takes_the_whole_pc_waits_though_none_of_the_projects_does() {
    let mut s = sched();
    focus_on(&mut s, "hearth", 60, false, 0);
    let long = job(&mut s, "lore", 4, Some(70), min(1));
    assert_eq!(tick(&mut s, 1), NONE, "it would keep the project out for 70 minutes");
    assert_eq!(s.waits_for(long, min(1)).as_deref(), Some("waits: Hearth goes first until 15:00"));
    // It holds no place, also with the build lock: a job that may share the PC starts, and the project's still can.
    strict(&mut s, long);
    let light = job(&mut s, "gatafy", 1, Some(20), min(2));
    assert_eq!(tick(&mut s, 2), [light]);
    let hearth = job(&mut s, "hearth", 3, None, min(3));
    assert_eq!(tick(&mut s, 3), [hearth]);
    end(&mut s, light, 40);
    end(&mut s, hearth, 40);
    assert_eq!(tick(&mut s, 59), NONE);
    assert_eq!(tick(&mut s, 60), [long]);
}

#[test]
fn a_short_job_starts_though_it_takes_the_whole_pc() {
    let mut s = sched();
    focus_on(&mut s, "hearth", 60, false, 0);
    let short = weighing(&mut s, "lore", Weight::new(4, 8 * 1024, DiskLoad::Heavy), Some(10), min(1));
    assert_eq!(tick(&mut s, 1), [short]);
}

#[test]
fn while_none_of_the_projects_waits_the_others_start_what_ends_within_twenty_minutes() {
    let mut s = sched();
    focus_on(&mut s, "hearth", 120, false, 0);
    let heavy = Weight::new(2, 2 * 1024, DiskLoad::Heavy);
    let in_time = weighing(&mut s, "lore", heavy, Some(MOST_MINUTES_OF_OTHERS), min(1));
    let over = job(&mut s, "lore", 1, Some(MOST_MINUTES_OF_OTHERS + 1), min(1));
    let unknown = job(&mut s, "lore", 1, None, min(1));
    assert_eq!(tick(&mut s, 1), [in_time]);
    assert_eq!(tick(&mut s, 2), NONE);
    for id in [over, unknown] {
        assert_eq!(s.waits_for(id, min(2)).as_deref(), Some("waits: Hearth goes first until 16:00"));
    }
    // Without a cap, the time it usually takes counts.
    let usual = SlotRequest {
        holder: "lore agent".into(),
        provider: None,
        repo: "lore".into(),
        command: "cargo test".into(),
        kind: JobKind::Test,
        weight: Weight::new(1, 1024, DiskLoad::Light),
        pid: 0,
        expected_secs: Some(20 * 60),
    };
    let usual = s.request(usual, min(3));
    assert_eq!(tick(&mut s, 3), [usual]);
}

#[test]
fn what_the_project_runs_itself_is_not_counted_against_the_others() {
    let mut s = sched();
    focus_on(&mut s, "hearth", 120, false, 0);
    let hearth = job(&mut s, "hearth", 2, None, min(0));
    let lore = job(&mut s, "lore", 2, Some(20), min(0));
    assert_eq!(tick(&mut s, 0), [hearth, lore]);
}

#[test]
fn the_job_let_through_first_may_be_long_and_take_the_whole_pc() {
    let mut s = sched();
    let running = job(&mut s, "hearth", 1, None, min(0));
    tick(&mut s, 0);
    focus_on(&mut s, "hearth", 60, false, 0);
    let long = weighing(&mut s, "lore", Weight::new(4, 12 * 1024, DiskLoad::Heavy), Some(70), min(1));
    assert_eq!(tick(&mut s, 60), NONE);
    focus_on(&mut s, "hearth", 120, false, 61);
    end(&mut s, running, 62);
    assert_eq!(tick(&mut s, 62), [long]);
}
