//! When each waiting job may start, for people to read: the real scheduler runs ahead on a copy of the queue, each job
//! ending when jobs like it usually do. An estimate only; nothing is decided by it.

use super::budget::Budget;
use super::scheduler::{Event, Policy, ProcessProbe, Scheduler};
use super::slot::{Slot, SlotId, SlotState};
use chrono::{DateTime, Duration, Utc};
use std::collections::HashMap;

/// Waiting jobs looked at. Further back an estimate says nothing anyway.
const MOST_WAITING: usize = 100;

struct Lives;

impl ProcessProbe for Lives {
    fn is_alive(&self, _: u32) -> bool {
        true
    }
}

/// When each of the waiting `slots` may start. A job is missing when that cannot be told: it waits for one whose
/// length nobody knows, or for the night. One that is past its usual length is expected to end any minute.
pub fn expected_starts<'a>(
    budget: Budget,
    slots: impl IntoIterator<Item = &'a Slot>,
    now: DateTime<Utc>,
) -> HashMap<SlotId, DateTime<Utc>> {
    let mut waiting = 0;
    let copy: Vec<Slot> = slots
        .into_iter()
        .filter(|s| match s.state {
            SlotState::Running => true,
            SlotState::Queued if s.night_only => false,
            SlotState::Queued => {
                waiting += 1;
                waiting <= MOST_WAITING
            }
            _ => false,
        })
        .cloned()
        // Its holder keeps it alive for as long as it takes.
        .map(|s| Slot { lease_expires_at: DateTime::<Utc>::MAX_UTC, ..s })
        .collect();
    let mut ends: HashMap<SlotId, DateTime<Utc>> = copy
        .iter()
        .filter(|s| s.state == SlotState::Running)
        .filter_map(|s| Some((s.id, s.expected_end()?.max(now + Duration::minutes(1)))))
        .collect();
    let mut sched = Scheduler::from_slots(budget, Policy::default(), copy);
    let mut starts = HashMap::new();
    let mut at = now;
    loop {
        for event in sched.tick(at, &Lives, None) {
            let Event::Granted(id) = event else { continue };
            starts.insert(id, at);
            if let Some(end) = sched.get(id).and_then(Slot::expected_end) {
                ends.insert(id, end);
            }
        }
        let Some((&id, &end)) = ends.iter().min_by_key(|(id, end)| (**end, **id)) else { return starts };
        ends.remove(&id);
        let _ = sched.release(id, end);
        at = end;
    }
}

#[cfg(test)]
mod tests {
    use super::super::slot::SlotRequest;
    use super::super::weight::{DiskLoad, JobKind, Weight};
    use super::*;
    use chrono::TimeZone;

    const PC: Budget = Budget { cores: 4, ram_mb: 13 * 1024 };

    fn t(minutes: i64) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 22, 20, 0, 0).unwrap() + Duration::minutes(minutes)
    }

    /// Queues jobs of (quarters of the PC, heavy disk, minutes) at 20:00 and starts what fits.
    fn queue(jobs: &[(u32, bool, Option<u32>)]) -> Vec<Slot> {
        let mut s = Scheduler::new(PC, Policy::default());
        for &(cores, heavy, minutes) in jobs {
            let weight = match cores {
                0 => Weight::exclusive(),
                n => Weight::new(n, n * 3 * 1024, if heavy { DiskLoad::Heavy } else { DiskLoad::Light }),
            };
            let req = SlotRequest {
                holder: "a".into(),
                provider: None,
                repo: "shop".into(),
                command: "cargo test".into(),
                kind: JobKind::Test,
                weight,
                pid: 1,
                expected_secs: minutes.map(|m| m * 60),
            };
            s.request(req, t(0));
        }
        s.tick(t(0), &Lives, None);
        s.slots().to_vec()
    }

    fn minutes(slots: &[Slot], now: i64) -> Vec<(SlotId, i64)> {
        let mut all: Vec<_> =
            expected_starts(PC, slots, t(now)).into_iter().map(|(id, at)| (id, (at - t(0)).num_minutes())).collect();
        all.sort();
        all
    }

    #[test]
    fn jobs_start_one_after_another_and_side_by_side_where_they_fit() {
        // 1 runs. 2 and 3 want the disk too, one at a time; 4 needs the whole PC.
        let slots = queue(&[(2, true, Some(10)), (4, true, Some(6)), (1, true, Some(3)), (0, true, Some(5))]);
        assert_eq!(minutes(&slots, 2), [(2, 10), (3, 16), (4, 19)]);
        let slots = queue(&[(4, true, Some(10)), (2, false, Some(6)), (2, false, Some(3))]);
        assert_eq!(minutes(&slots, 2), [(2, 10), (3, 10)], "both fit once the first ends");
    }

    #[test]
    fn a_late_job_ends_any_minute_and_an_unknown_length_gives_no_time() {
        let slots = queue(&[(4, true, Some(10)), (4, true, Some(6)), (4, true, Some(1))]);
        assert_eq!(minutes(&slots, 30), [(2, 31), (3, 37)]);
        let slots = queue(&[(4, true, Some(10)), (4, true, None), (4, true, Some(1))]);
        assert_eq!(minutes(&slots, 2), [(2, 10)], "nobody knows when the second one ends");
        assert!(minutes(&queue(&[(4, true, None), (4, true, Some(1))]), 2).is_empty());
        assert!(minutes(&[], 2).is_empty());
    }

    #[test]
    fn a_job_for_the_night_has_no_time_and_holds_up_nobody() {
        let mut slots = queue(&[(4, true, Some(10)), (0, true, Some(60)), (4, true, Some(1))]);
        slots[1].night_only = true;
        assert_eq!(minutes(&slots, 2), [(3, 10)]);
    }

    #[test]
    fn a_very_long_queue_ends() {
        let slots = queue(&[(4, true, Some(1)); 400]);
        assert_eq!(expected_starts(PC, &slots, t(0)).len(), MOST_WAITING);
    }
}
