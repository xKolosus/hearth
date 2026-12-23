//! A made-up day of jobs replayed through the scheduler on a made-up clock, without a focus and with one: how long the
//! project's jobs waited, how long the others did, when everything was done and how much of the PC stood unused.
//! `cargo test -p hearth-core --lib focus_replay -- --nocapture` prints the figures.

use super::*;
use chrono::{DateTime, Duration, FixedOffset, TimeZone, Utc};
use std::collections::HashMap;

/// 153 jobs of 4 projects and 6 agents, between 08:00 and 21:00; three of other projects take all cores for an hour.
const DAY: &str = include_str!("testdata/made_up_day.csv");
const PC: Budget = Budget { cores: 4, ram_mb: 13 * 1024 };
const PROJECT: &str = "hearth";
/// The clock moves in steps this long.
const STEP_SECS: i64 = 5;
/// The focus lasts from 08:00 to 21:45.
const FOCUS_ENDS: i64 = (13 * 60 + 45) * 60;

struct Alive;
impl ProcessProbe for Alive {
    fn is_alive(&self, _: u32) -> bool {
        true
    }
}

struct Job {
    asked: i64,
    project: String,
    agent: String,
    kind: JobKind,
    weight: Weight,
    runs: i64,
    usual: Option<u32>,
    cap: Option<u32>,
}

fn day() -> Vec<Job> {
    DAY.lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .map(|line| {
            let f: Vec<&str> = line.trim().split(',').collect();
            let kind = JobKind::parse(f[3]).unwrap();
            let shared = Weight::new(f[4].parse().unwrap(), f[5].parse().unwrap(), DiskLoad::parse(f[6]).unwrap());
            Job {
                asked: f[0].parse().unwrap(),
                project: f[1].into(),
                agent: f[2].into(),
                kind,
                weight: if kind.forces_exclusive() { Weight::exclusive() } else { shared },
                runs: f[7].parse().unwrap(),
                usual: f[8].parse().ok(),
                cap: f[9].parse().ok(),
            }
        })
        .collect()
}

/// `secs` after 08:00.
fn at(secs: i64) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 23, 8, 0, 0).unwrap() + Duration::seconds(secs)
}

/// The middle and the worst of some waits, in seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Waits {
    middle: i64,
    mean: i64,
    worst: i64,
}

fn waits(mut secs: Vec<i64>) -> Waits {
    secs.sort_unstable();
    Waits {
        middle: secs[secs.len() / 2],
        mean: secs.iter().sum::<i64>() / secs.len() as i64,
        worst: secs[secs.len() - 1],
    }
}

struct Figures {
    project: Waits,
    others: Waits,
    /// From the first job asked for to the end of the last one.
    all_done: i64,
    /// The share of the cores' time in which no job held them, until everything was done.
    unused: f64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Way {
    NoFocus,
    First,
    /// First, with any job of another project started while none of the project's waits.
    FirstAnySize,
    Only,
}

fn replay(jobs: &[Job], backfill: bool, way: Way) -> Figures {
    let night = NightRule::default().at_offset(FixedOffset::east_opt(0).unwrap());
    let mut s = Scheduler::new(PC, Policy::default()).with_night(night).with_backfill(BackfillRule::new(backfill, 10));
    s.any_size = way == Way::FirstAnySize;
    if way != Way::NoFocus {
        let only = way == Way::Only;
        let focus =
            Focus { project: PROJECT.into(), folder: None, until: at(FOCUS_ENDS), only, why: None, set_by: None };
        s.set_focus(focus.checked(at(0)).unwrap(), at(0));
    }
    let mut asked: HashMap<SlotId, usize> = HashMap::new();
    let mut waited: HashMap<SlotId, i64> = HashMap::new();
    let (mut next, mut now, mut last_end, mut core_secs) = (0, 0, 0, 0);
    while waited.len() < jobs.len() || s.running().next().is_some() {
        assert!(now < 48 * 3600, "every job starts");
        let ran = |r: &Slot| now - (r.started_at.unwrap() - at(0)).num_seconds();
        let over: Vec<SlotId> = s.running().filter(|r| ran(r) >= jobs[asked[&r.id]].runs).map(|r| r.id).collect();
        for id in over {
            s.release(id, at(now)).unwrap();
            last_end = now;
        }
        while next < jobs.len() && jobs[next].asked <= now {
            let j = &jobs[next];
            let req = SlotRequest {
                holder: j.agent.clone(),
                provider: None,
                repo: j.project.clone(),
                command: format!("job {next}"),
                kind: j.kind,
                weight: j.weight,
                pid: 0,
                expected_secs: j.usual,
            };
            let id = s.request(req, at(now));
            s.set_max_minutes(id, j.cap);
            asked.insert(id, next);
            next += 1;
        }
        let live: Vec<SlotId> = s.live().map(|l| l.id).collect();
        for id in live {
            s.heartbeat(id, at(now)).unwrap();
        }
        for event in s.tick(at(now), &Alive, None) {
            let Event::Granted(id) = event else { panic!("{event:?}") };
            waited.insert(id, now - jobs[asked[&id]].asked);
        }
        let used: u32 = s.running().map(|r| if r.weight.exclusive { PC.cores } else { r.weight.cores }).sum();
        assert!(used <= PC.cores);
        core_secs += i64::from(used) * STEP_SECS;
        now += STEP_SECS;
    }
    let of = |ours: bool| {
        waits(waited.iter().filter(|(id, _)| (jobs[asked[id]].project == PROJECT) == ours).map(|(_, w)| *w).collect())
    };
    let all_done = last_end - jobs[0].asked;
    Figures {
        project: of(true),
        others: of(false),
        all_done,
        unused: 1.0 - core_secs as f64 / (all_done * i64::from(PC.cores)) as f64,
    }
}

fn print(name: &str, f: &Figures) {
    let m = |secs: i64| secs as f64 / 60.0;
    println!(
        "{name:<30} project {:>5.1} / {:>5.1} / {:>6.1} | others {:>5.1} / {:>5.1} / {:>6.1} | all done {:>6.1} | \
         unused {:>4.1} %",
        m(f.project.middle), m(f.project.mean), m(f.project.worst),
        m(f.others.middle), m(f.others.mean), m(f.others.worst),
        m(f.all_done), f.unused * 100.0,
    );
}

#[test]
fn a_focus_at_least_halves_the_projects_waits_and_the_day_is_hardly_longer() {
    let jobs = day();
    assert_eq!(jobs.len(), 153);
    println!("minutes waited: middle / mean / worst; minutes from the first job asked for until all were done");
    for backfill in [false, true] {
        let fill = if backfill { "backfill" } else { "no backfill" };
        let without = replay(&jobs, backfill, Way::NoFocus);
        let first = replay(&jobs, backfill, Way::First);
        let only = replay(&jobs, backfill, Way::Only);
        print(&format!("{fill}, no focus"), &without);
        print(&format!("{fill}, first"), &first);
        print(&format!("{fill}, first, any size"), &replay(&jobs, backfill, Way::FirstAnySize));
        print(&format!("{fill}, only"), &only);
        assert!(first.project.middle * 2 <= without.project.middle, "{fill}: the middle wait");
        assert!(first.project.mean * 2 <= without.project.mean, "{fill}: the mean wait");
        assert!(first.project.worst <= without.project.worst, "{fill}: the worst wait");
        assert!(first.all_done * 100 <= without.all_done * 105, "{fill}: all together");
    }
}
