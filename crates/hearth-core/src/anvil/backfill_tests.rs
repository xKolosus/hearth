//! Short-job backfill on a simulated 6-core, 16 GB PC (4 cores and 13 GB for jobs), with an injected clock: when
//! it lets a short job pass the head of the queue, each of the five reasons it refuses, the idle-machine rule and
//! its aging, and that it is off unless switched on.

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

fn t0() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 14, 14, 0, 0).unwrap()
}

fn min(m: i64) -> DateTime<Utc> {
    t0() + Duration::minutes(m)
}

fn with(rule: BackfillRule) -> Scheduler {
    let night = NightRule::default().at_offset(FixedOffset::east_opt(0).unwrap());
    Scheduler::new(PC, Policy::default()).with_night(night).with_backfill(rule)
}

/// Backfill on, short meaning a cap of at most 10 minutes.
fn on() -> Scheduler {
    with(BackfillRule::on(10))
}

/// A job asking `cores` quarters of the PC, light on the disk, with its stated length and cap in minutes.
fn job(s: &mut Scheduler, holder: &str, cores: u32, minutes: Option<u32>, max: Option<u32>, at: DateTime<Utc>) -> SlotId {
    job_weighing(s, holder, Weight::new(cores, cores * QUARTER_MB, DiskLoad::Light), minutes, max, at)
}

fn job_weighing(
    s: &mut Scheduler,
    holder: &str,
    weight: Weight,
    minutes: Option<u32>,
    max: Option<u32>,
    at: DateTime<Utc>,
) -> SlotId {
    let req = SlotRequest {
        holder: holder.into(),
        provider: None,
        repo: "hearth".into(),
        command: format!("{holder} job"),
        kind: JobKind::Other,
        weight,
        pid: 0,
        expected_secs: minutes.map(|m| m * 60),
    };
    let id = s.request(req, at);
    s.set_max_minutes(id, max);
    id
}

/// What `hearth run --build-lock` queues: never bypassed by the ordinary rule.
fn strict_job(s: &mut Scheduler, holder: &str, cores: u32, max: Option<u32>, at: DateTime<Utc>) -> SlotId {
    let id = job(s, holder, cores, None, max, at);
    s.set_order(id, Order { strict: true, ..Order::default() });
    id
}

/// Ticks at `now` with every lease fresh and RAM as given; the slots granted.
fn tick_ram(s: &mut Scheduler, now: DateTime<Utc>, free_ram_mb: Option<u32>) -> Vec<SlotId> {
    let ids: Vec<SlotId> = s.live().map(|sl| sl.id).collect();
    for id in ids {
        s.heartbeat(id, now).unwrap();
    }
    s.tick(now, &Alive, free_ram_mb)
        .into_iter()
        .filter_map(|e| if let Event::Granted(id) = e { Some(id) } else { None })
        .collect()
}

fn tick(s: &mut Scheduler, now: DateTime<Utc>) -> Vec<SlotId> {
    tick_ram(s, now, None)
}

fn state(s: &Scheduler, id: SlotId) -> SlotState {
    s.get(id).unwrap().state
}

/// A job with three quarters of the PC runs, capped at an hour; a strict one that needs half of it waits at the head for its room.
fn busy_with_a_strict_head(s: &mut Scheduler) -> (SlotId, SlotId) {
    let running = job(s, "lore tests", 3, None, Some(60), t0());
    assert_eq!(tick(s, min(0)), vec![running]);
    let head = strict_job(s, "hearth gate", 2, Some(30), min(1));
    (running, head)
}

#[test]
fn a_short_job_that_fits_and_ends_before_the_head_could_start_is_backfilled() {
    let mut s = on();
    let (running, head) = busy_with_a_strict_head(&mut s);
    let short = job(&mut s, "props test", 1, None, Some(5), min(2));
    assert_eq!(tick(&mut s, min(3)), vec![short], "it passes the strict head");
    assert!(s.is_backfilled(short));
    assert_eq!(s.cap(short), SlotCap { max_minutes: Some(5), backfilled: true });
    assert!(!s.is_backfilled(running) && !s.is_backfilled(head));
    assert_eq!(state(&s, head), SlotState::Queued);
    assert_eq!(s.position(head), Some(1), "the head keeps its place");
    // The short job ends long before the running one; the head then starts as it always would have.
    s.release(short, min(7)).unwrap();
    assert_eq!(tick(&mut s, min(8)), Vec::<SlotId>::new());
    s.release(running, min(40)).unwrap();
    assert_eq!(tick(&mut s, min(40)), vec![head]);
}

#[test]
fn backfill_is_off_by_default_and_nothing_passes_the_head() {
    let mut s = Scheduler::new(PC, Policy::default());
    assert_eq!(s.backfill(), BackfillRule::default());
    assert!(!s.backfill().enabled);
    let (_, head) = busy_with_a_strict_head(&mut s);
    let short = job(&mut s, "props test", 1, None, Some(5), min(2));
    assert_eq!(tick(&mut s, min(3)), Vec::<SlotId>::new());
    assert_eq!((state(&s, short), state(&s, head)), (SlotState::Queued, SlotState::Queued));
    assert!(!s.is_backfilled(short));
    let mut off = with(BackfillRule { enabled: false, short_minutes: 60 });
    busy_with_a_strict_head(&mut off);
    let short = job(&mut off, "props test", 1, None, Some(5), min(2));
    assert_eq!(tick(&mut off, min(3)), Vec::<SlotId>::new(), "a threshold alone does not switch it on");
    assert_eq!(state(&off, short), SlotState::Queued);
}

#[test]
fn refused_a_when_the_cap_is_over_the_threshold_or_not_declared() {
    let mut s = on();
    busy_with_a_strict_head(&mut s);
    let long = job(&mut s, "eleven", 1, None, Some(11), min(2));
    let uncapped = job(&mut s, "uncapped", 1, Some(2), None, min(2));
    assert_eq!(tick(&mut s, min(3)), Vec::<SlotId>::new(), "a stated length is not a cap");
    assert_eq!((state(&s, long), state(&s, uncapped)), (SlotState::Queued, SlotState::Queued));
    // The threshold is anvil.json's: at 11 minutes the first one is short.
    let mut wide = with(BackfillRule::on(11));
    busy_with_a_strict_head(&mut wide);
    let eleven = job(&mut wide, "eleven", 1, None, Some(11), min(2));
    assert_eq!(tick(&mut wide, min(3)), vec![eleven]);
}

#[test]
fn refused_b_when_it_does_not_fit_the_room_free_now() {
    let mut s = on();
    busy_with_a_strict_head(&mut s);
    let wide = job(&mut s, "two cores", 2, None, Some(5), min(2));
    assert_eq!(tick(&mut s, min(3)), Vec::<SlotId>::new(), "3 + 2 quarters are more than there is");
    assert_eq!(state(&s, wide), SlotState::Queued);
    // RAM: 2.5 GB free is 0.5 GB above the reserve, short of the 3 GB it asks.
    let one = job(&mut s, "one core", 1, None, Some(5), min(4));
    assert_eq!(tick_ram(&mut s, min(5), Some(2560)), Vec::<SlotId>::new());
    assert_eq!(state(&s, one), SlotState::Queued);
    assert_eq!(tick_ram(&mut s, min(6), Some(7 * 1024)), vec![one], "with the RAM free it goes");
    // Two disk-heavy jobs never run side by side.
    let mut d = on();
    let heavy = job_weighing(&mut d, "heavy", Weight::new(2, 2 * QUARTER_MB, DiskLoad::Heavy), None, Some(60), t0());
    tick(&mut d, min(0));
    strict_job(&mut d, "head", 4, None, min(1));
    let disk = job_weighing(&mut d, "disk", Weight::new(1, 1024, DiskLoad::Heavy), None, Some(5), min(2));
    assert_eq!(tick(&mut d, min(3)), Vec::<SlotId>::new());
    assert_eq!((state(&d, heavy), state(&d, disk)), (SlotState::Running, SlotState::Queued));
}

#[test]
fn refused_c_while_an_exclusive_job_runs() {
    let mut s = on();
    let bench = job_weighing(&mut s, "bench", Weight::exclusive(), Some(60), Some(60), t0());
    assert_eq!(tick(&mut s, min(0)), vec![bench]);
    let head = strict_job(&mut s, "head", 2, Some(30), min(1));
    let short = job(&mut s, "short", 1, None, Some(2), min(2));
    assert_eq!(tick(&mut s, min(3)), Vec::<SlotId>::new(), "a bench runs alone, backfill or not");
    assert_eq!((state(&s, head), state(&s, short)), (SlotState::Queued, SlotState::Queued));
    // So does the outside build lock, which serve holds as an exclusive slot with its cap as its length.
    let mut l = on();
    let lock = SlotRequest {
        holder: "parrots (build.lock)".into(),
        provider: None,
        repo: "parrots".into(),
        command: "cargo build, cap 60".into(),
        kind: JobKind::Other,
        weight: Weight::exclusive(),
        pid: 0,
        expected_secs: Some(3600),
    };
    l.hold_external(lock, None, t0());
    strict_job(&mut l, "head", 2, Some(30), min(1));
    let short = job(&mut l, "short", 1, None, Some(2), min(2));
    assert_eq!(tick(&mut l, min(3)), Vec::<SlotId>::new());
    assert_eq!(state(&l, short), SlotState::Queued);
}

#[test]
fn refused_d_when_it_is_exclusive_itself() {
    let mut s = on();
    busy_with_a_strict_head(&mut s);
    let alone = job_weighing(&mut s, "short bench", Weight::exclusive(), Some(2), Some(2), min(2));
    let fits = job(&mut s, "fits", 1, None, Some(2), min(2));
    assert_eq!(tick(&mut s, min(3)), vec![fits], "the exclusive one is skipped, the next short one is not");
    assert_eq!(state(&s, alone), SlotState::Queued);
    assert!(!s.is_backfilled(alone));
}

#[test]
fn refused_e_when_it_could_still_run_when_the_head_could_start() {
    let mut s = on();
    // The running job is capped at 8 minutes: the head could start at 0:08 at the soonest.
    job(&mut s, "running", 3, None, Some(8), t0());
    tick(&mut s, min(0));
    let head = strict_job(&mut s, "head", 2, Some(30), min(1));
    let ten = job(&mut s, "ten", 1, None, Some(10), min(1));
    let five = job(&mut s, "five", 1, None, Some(5), min(1));
    assert_eq!(tick(&mut s, min(2)), vec![five], "0:02 + 10 is past 0:08, 0:02 + 5 is not");
    assert_eq!((state(&s, head), state(&s, ten)), (SlotState::Queued, SlotState::Queued));

    // Ending exactly when the head could start does not delay it.
    let mut edge = on();
    job(&mut edge, "running", 3, None, Some(8), t0());
    tick(&mut edge, min(0));
    strict_job(&mut edge, "head", 2, None, min(1));
    let five = job(&mut edge, "five", 1, None, Some(5), min(1));
    assert_eq!(tick(&mut edge, min(3)), vec![five]);
}

#[test]
fn refused_e_when_the_heads_start_cannot_be_projected() {
    // The running job declared neither a length nor a cap: it could end at any moment.
    let mut s = on();
    job(&mut s, "running", 3, None, None, t0());
    tick(&mut s, min(0));
    strict_job(&mut s, "head", 2, Some(30), min(1));
    let short = job(&mut s, "short", 1, None, Some(1), min(1));
    assert_eq!(tick(&mut s, min(2)), Vec::<SlotId>::new());
    assert_eq!(state(&s, short), SlotState::Queued);
}

#[test]
fn the_projection_takes_the_earlier_of_stated_length_and_cap_and_the_earliest_running_job() {
    // Stated 4 minutes, capped at 60: projected to end at 0:04.
    let mut s = on();
    job(&mut s, "running", 3, Some(4), Some(60), t0());
    tick(&mut s, min(0));
    strict_job(&mut s, "head", 2, None, min(1));
    let five = job(&mut s, "five", 1, None, Some(5), min(1));
    let one = job(&mut s, "one", 1, None, Some(1), min(1));
    assert_eq!(tick(&mut s, min(2)), vec![one], "0:07 is past 0:04, 0:03 is not");
    assert_eq!(state(&s, five), SlotState::Queued);
    // Past its stated end the running job could end at any moment: nothing more is backfilled.
    s.release(one, min(3)).unwrap();
    let late = job(&mut s, "late", 1, None, Some(1), min(5));
    assert_eq!(tick(&mut s, min(5)), Vec::<SlotId>::new());
    assert_eq!(state(&s, late), SlotState::Queued);

    // Of two running jobs, the one projected to end first bounds the backfill.
    let mut two = on();
    job(&mut two, "long", 1, None, Some(60), t0());
    job(&mut two, "soon", 1, None, Some(6), t0());
    tick(&mut two, min(0));
    strict_job(&mut two, "head", 4, None, min(1));
    let five = job(&mut two, "five", 1, None, Some(5), min(1));
    let three = job(&mut two, "three", 1, None, Some(3), min(1));
    assert_eq!(tick(&mut two, min(2)), vec![three], "bounded by 0:06, not 1:00");
    assert_eq!(state(&two, five), SlotState::Queued);
}

#[test]
fn several_short_jobs_may_be_backfilled_while_they_fit_together() {
    let mut s = on();
    job(&mut s, "running", 2, None, Some(60), t0());
    tick(&mut s, min(0));
    strict_job(&mut s, "head", 4, None, min(1));
    let a = job(&mut s, "a", 1, None, Some(5), min(1));
    let b = job(&mut s, "b", 1, None, Some(5), min(1));
    let c = job(&mut s, "c", 1, None, Some(5), min(1));
    assert_eq!(tick(&mut s, min(2)), vec![a, b], "2 + 1 + 1 quarters fill the PC");
    assert_eq!(state(&s, c), SlotState::Queued);
    assert!(s.is_backfilled(a) && s.is_backfilled(b) && !s.is_backfilled(c));
}

#[test]
fn a_head_that_may_still_be_bypassed_is_passed_by_the_ordinary_rule_not_by_backfill() {
    // A non-strict job within its bypass time lets lighter jobs pass as before; they are not marked backfilled.
    let mut s = on();
    job(&mut s, "running", 3, None, None, t0());
    tick(&mut s, min(0));
    let heavy = job(&mut s, "heavy", 2, None, None, min(1));
    let light = job(&mut s, "light", 1, None, None, min(1));
    assert_eq!(tick(&mut s, min(2)), vec![light]);
    assert!(!s.is_backfilled(light));
    assert_eq!(state(&s, heavy), SlotState::Queued);
}

#[test]
fn an_exclusive_head_is_never_backfilled_past() {
    // A bench waits for the 2-core job capped at an hour; a 1-core, 5-minute job would fit and end in time, but if
    // the running job ended early the bench would wait for it.
    let mut s = on();
    let running = job(&mut s, "running", 2, None, Some(60), t0());
    tick(&mut s, min(0));
    let bench = bench(&mut s, Some(30), Some(30), min(1));
    let short = job(&mut s, "short", 1, None, Some(5), min(1));
    assert_eq!(tick(&mut s, min(2)), Vec::<SlotId>::new());
    assert_eq!((state(&s, bench), state(&s, short)), (SlotState::Queued, SlotState::Queued));
    s.release(running, min(10)).unwrap();
    assert_eq!(tick(&mut s, min(10)), vec![bench], "the bench starts the moment the machine is free");
}

#[test]
fn a_requeued_slot_is_no_longer_marked_backfilled() {
    let mut s = on();
    busy_with_a_strict_head(&mut s);
    let short = job(&mut s, "short", 1, None, Some(5), min(2));
    assert_eq!(tick(&mut s, min(3)), vec![short]);
    s.requeue(short, min(4)).unwrap();
    assert!(!s.is_backfilled(short));
    assert_eq!(s.cap(short).max_minutes, Some(5), "its cap stays");
}

// The idle machine: a long head may let one short job go first.

/// A bench (exclusive) stated to run `minutes`, queued at `at`.
fn bench(s: &mut Scheduler, minutes: Option<u32>, max: Option<u32>, at: DateTime<Utc>) -> SlotId {
    job_weighing(s, "lore bench", Weight::exclusive(), minutes, max, at)
}

/// A long job that takes every job core, so nothing runs beside it, but is not exclusive.
fn long_head(s: &mut Scheduler, minutes: Option<u32>, max: Option<u32>, at: DateTime<Utc>) -> SlotId {
    job(s, "lore tests", 4, minutes, max, at)
}

#[test]
fn on_an_idle_machine_one_short_job_goes_before_a_long_head_and_then_the_head_holds_the_line() {
    let mut s = on();
    let long = long_head(&mut s, Some(60), None, t0());
    let short = job(&mut s, "short", 1, None, Some(5), t0());
    let uncapped = job(&mut s, "uncapped", 2, None, None, t0());
    assert_eq!(tick(&mut s, min(1)), vec![short], "the uncapped job does not slip in beside the short one");
    assert!(s.is_backfilled(short));
    assert_eq!((state(&s, long), s.position(long)), (SlotState::Queued, Some(1)));
    assert_eq!(tick(&mut s, min(2)), Vec::<SlotId>::new(), "nor on a later tick: the passed head holds the line");
    assert_eq!(state(&s, uncapped), SlotState::Queued);
    // Only a job sure to end before the short one does may still pass.
    let tiny = job(&mut s, "tiny", 1, None, Some(3), min(2));
    let late = job(&mut s, "late", 1, None, Some(5), min(2));
    assert_eq!(tick(&mut s, min(3)), vec![tiny], "0:06 is when the short one ends: 0:06 fits, 0:08 does not");
    s.release(short, min(4)).unwrap();
    s.release(tiny, min(5)).unwrap();
    assert_eq!(tick(&mut s, min(5)), vec![long], "passed once already: the head goes now");
    assert_eq!((state(&s, uncapped), state(&s, late)), (SlotState::Queued, SlotState::Queued));
    assert!(!s.is_backfilled(long));
}

#[test]
fn the_idle_rule_never_passes_a_strict_or_an_exclusive_head() {
    let mut s = on();
    let strict = strict_job(&mut s, "hearth --build-lock", 4, Some(60), t0());
    job(&mut s, "short", 1, None, Some(5), t0());
    assert_eq!(tick(&mut s, min(1)), vec![strict], "a --build-lock head is never passed");
    let mut s = on();
    let bench = bench(&mut s, Some(60), None, t0());
    job(&mut s, "short", 1, None, Some(5), t0());
    assert_eq!(tick(&mut s, min(1)), vec![bench], "a bench is never passed");
}

#[test]
fn on_an_idle_machine_the_short_cap_is_at_most_a_quarter_of_the_heads_length() {
    // A 31-minute head: a quarter is 7.75 minutes.
    let mut s = on();
    let long = long_head(&mut s, Some(31), None, t0());
    job(&mut s, "eight", 1, None, Some(8), t0());
    assert_eq!(tick(&mut s, min(1)), vec![long]);
    let mut s = on();
    long_head(&mut s, Some(31), None, t0());
    let seven = job(&mut s, "seven", 1, None, Some(7), t0());
    assert_eq!(tick(&mut s, min(1)), vec![seven]);
}

#[test]
fn a_head_that_has_waited_15_minutes_is_not_passed_on_an_idle_machine() {
    let mut s = on();
    let long = long_head(&mut s, Some(60), None, t0());
    let short = job(&mut s, "short", 1, None, Some(5), t0());
    assert_eq!(tick(&mut s, min(15)), vec![long], "aged: long jobs never starve");
    assert_eq!(state(&s, short), SlotState::Queued);

    let mut fresh = on();
    long_head(&mut fresh, Some(60), None, t0());
    let short = job(&mut fresh, "short", 1, None, Some(5), t0());
    assert_eq!(tick(&mut fresh, min(14)), vec![short], "14 minutes in, it may still be passed");
}

#[test]
fn only_a_head_longer_than_30_minutes_is_passed_on_an_idle_machine() {
    for (minutes, max, passed) in [
        (Some(30), None, false),
        (Some(31), None, true),
        (None, Some(45), true),
        (None, None, false),
        (Some(20), Some(90), false),
    ] {
        let mut s = on();
        let long = long_head(&mut s, minutes, max, t0());
        let short = job(&mut s, "short", 1, None, Some(5), t0());
        let want = if passed { vec![short] } else { vec![long] };
        assert_eq!(tick(&mut s, min(1)), want, "stated {minutes:?}, cap {max:?}");
    }
}

#[test]
fn on_an_idle_machine_the_short_job_must_be_short_not_exclusive_and_otherwise_blocked() {
    // Not short: the head goes.
    let mut s = on();
    let long = long_head(&mut s, Some(60), None, t0());
    job(&mut s, "eleven", 1, None, Some(11), t0());
    assert_eq!(tick(&mut s, min(1)), vec![long]);
    // Exclusive itself: the head goes.
    let mut s = on();
    let long = long_head(&mut s, Some(60), None, t0());
    bench(&mut s, Some(2), Some(2), t0());
    assert_eq!(tick(&mut s, min(1)), vec![long]);
    // A short job that runs beside the long head anyway starts with it, not as a backfill.
    let mut s = on();
    let long = job(&mut s, "long build", 2, Some(60), None, t0());
    let short = job(&mut s, "short", 1, None, Some(5), t0());
    assert_eq!(tick(&mut s, min(1)), vec![long, short]);
    assert!(!s.is_backfilled(short));
}

#[test]
fn the_idle_rule_is_off_by_default() {
    let mut s = Scheduler::new(PC, Policy::default());
    let long = long_head(&mut s, Some(60), None, t0());
    let short = job(&mut s, "short", 1, None, Some(5), t0());
    assert_eq!(tick(&mut s, min(1)), vec![long]);
    assert_eq!(state(&s, short), SlotState::Queued);
}

#[test]
fn a_bench_deferred_to_the_night_is_not_the_head_the_idle_rule_looks_at() {
    let mut s = on();
    let night = bench(&mut s, Some(90), None, t0());
    s.set_night(night, true, false);
    let long = long_head(&mut s, Some(60), None, t0());
    let short = job(&mut s, "short", 1, None, Some(5), t0());
    assert_eq!(tick(&mut s, min(1)), vec![short], "14:01 by day: the deferred bench holds no place");
    assert_eq!((state(&s, night), state(&s, long)), (SlotState::Queued, SlotState::Queued));
}

#[test]
fn a_rebuilt_scheduler_keeps_caps_and_forgets_those_of_old_finished_slots() {
    let mut s = on();
    let (running, _) = busy_with_a_strict_head(&mut s);
    let short = job(&mut s, "short", 1, None, Some(5), min(2));
    tick(&mut s, min(3));
    let mut back = Scheduler::from_slots(PC, Policy::default(), s.slots().to_vec());
    assert!(!back.is_backfilled(short), "caps come back from hearth.db, not from the slots");
    back.set_cap(short, s.cap(short));
    back.set_cap(running, s.cap(running));
    assert!(back.is_backfilled(short));
    assert_eq!(back.cap(running).max_minutes, Some(60));
    back.set_max_minutes(short, None);
    assert_eq!(back.cap(short), SlotCap { max_minutes: None, backfilled: true }, "the flag outlives a new cap");
    back.release(short, min(4)).unwrap();
    back.forget_finished(min(5));
    assert_eq!(back.cap(short), SlotCap::default());
    assert_eq!(back.cap(running).max_minutes, Some(60), "a live slot keeps its cap");
}

#[test]
fn disk_heavy_head_ignores_shorter_or_uncapped_disk_light_runners() {
    let heavy = |s: &mut Scheduler, holder: &str, cores: u32, max: Option<u32>, at: DateTime<Utc>| {
        job_weighing(s, holder, Weight::new(cores, 1024, DiskLoad::Heavy), None, max, at)
    };
    let mut s = on();
    let lore = heavy(&mut s, "lore", 2, Some(30), t0());
    let side = job(&mut s, "side", 1, None, None, t0());
    assert_eq!(tick(&mut s, min(0)), vec![lore, side]);

    // Queue a disk-heavy head and age it past both max_bypass (10m) and HEAD_AGING_MINUTES (15m).
    let head = heavy(&mut s, "gatafy", 2, None, min(1));
    assert_eq!(tick(&mut s, min(17)), Vec::<SlotId>::new());

    // A short disk-light job fits in the idle 1 core and finishes well before `lore` ends at 0:30.
    let phone = job(&mut s, "phone", 1, None, Some(4), min(17));
    assert_eq!(tick(&mut s, min(17)), vec![phone]);
    assert!(s.is_backfilled(phone));
    assert_eq!(state(&s, head), SlotState::Queued);

    // Even when the disk-light side job ends sooner (0:19), the disk-heavy head still waits on `lore` (0:30).
    let mut s2 = on();
    let lore2 = heavy(&mut s2, "lore", 2, Some(30), t0());
    let side2 = job(&mut s2, "side", 1, None, Some(19), t0());
    assert_eq!(tick(&mut s2, min(0)), vec![lore2, side2]);
    let head2 = heavy(&mut s2, "gatafy", 2, None, min(1));
    assert_eq!(tick(&mut s2, min(17)), Vec::<SlotId>::new());
    let phone2 = job(&mut s2, "phone", 1, None, Some(4), min(17));
    assert_eq!(tick(&mut s2, min(17)), vec![phone2]);
    assert!(s2.is_backfilled(phone2));
    assert_eq!(state(&s2, head2), SlotState::Queued);
}
