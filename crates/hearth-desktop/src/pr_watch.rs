//! Keeps the PR badges of the sessions on screen current: the schedule says which checkouts are due, the worker
//! looks at them in the background, and the answers become [`PrBadges`]. The window calls [`PrWatch::tick`] and
//! [`PrWatch::poll`] on its half-second timer and never waits.

use crate::pr_badge::PrBadges;
use crate::pr_jobs::{check, PrWorker};
use crate::pr_schedule::{Checked, PrSchedule};
use std::path::{Path, PathBuf};
use std::time::Instant;

pub struct PrWatch {
    schedule: PrSchedule,
    worker: PrWorker,
}

impl Default for PrWatch {
    fn default() -> Self {
        PrWatch::with_runner(check)
    }
}

impl PrWatch {
    fn with_runner(runner: fn(&Path) -> Checked) -> PrWatch {
        PrWatch { schedule: PrSchedule::default(), worker: PrWorker::new(runner) }
    }

    /// Starts looking at what is due among `wanted` (the checkouts on screen), unless a batch is still running.
    pub fn tick(&mut self, wanted: &[PathBuf], now: Instant) {
        if self.worker.is_busy() {
            return;
        }
        let due = self.schedule.due(wanted, now);
        if due.is_empty() {
            return;
        }
        self.schedule.asked(&due, now);
        self.worker.start(due);
    }

    /// Takes in the answers that have come. True when a badge changed.
    pub fn poll(&mut self, now: Instant) -> bool {
        let mut changed = false;
        for (checkout, checked) in self.worker.poll() {
            changed |= self.schedule.answered(&checkout, checked, now);
        }
        changed
    }

    pub fn badges(&self) -> PrBadges {
        PrBadges::from_prs(self.schedule.prs())
    }

    pub fn is_busy(&self) -> bool {
        self.worker.is_busy()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hearth_core::git::{BranchPr, ChecksState, PrState};
    use std::time::Duration;

    fn fake(checkout: &Path) -> Checked {
        if checkout.ends_with("fix") {
            Checked::Pr(BranchPr {
                number: 42,
                title: "Fix".into(),
                url: "https://github.com/o/r/pull/42".into(),
                state: PrState::Open,
                checks: ChecksState::Passing,
            })
        } else {
            Checked::OtherBranch
        }
    }

    fn settle(watch: &mut PrWatch, now: Instant) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut changed = false;
        while watch.worker.is_busy() && Instant::now() < deadline {
            changed |= watch.poll(now);
            std::thread::sleep(Duration::from_millis(5));
        }
        changed
    }

    #[test]
    fn checkouts_on_screen_get_their_badges_in_the_background() {
        let mut watch = PrWatch::with_runner(fake);
        let t0 = Instant::now();
        let wanted = [PathBuf::from("wt/fix"), PathBuf::from("repo")];
        watch.tick(&wanted, t0);
        assert!(watch.worker.is_busy());
        watch.tick(&wanted, t0);
        assert!(settle(&mut watch, t0));
        let badges = watch.badges();
        assert_eq!(badges.for_checkout(Path::new("wt/fix")).map(|b| b.number), Some(42));
        assert!(badges.for_checkout(Path::new("repo")).is_none());

        watch.tick(&wanted, t0 + Duration::from_secs(30));
        assert!(!watch.worker.is_busy(), "nothing is due within the minute");
        watch.tick(&wanted, t0 + Duration::from_secs(61));
        assert!(watch.worker.is_busy(), "the hearth branch is asked again");
        assert!(!settle(&mut watch, t0), "the same answer changes nothing");
    }
}
