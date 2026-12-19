//! When the tray starts `hearth serve` itself. Serve is started hidden (no console window) when none answers, but a
//! serve that keeps dying, or a `hearth.exe` that is missing, must not be restarted in a loop: at most
//! `MAX_STARTS` starts in any `WINDOW`; past that the tray only looks for serve until the oldest start ages out.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// How many starts the tray makes within `WINDOW` before it stops starting serve for a while.
pub const MAX_STARTS: usize = 3;
pub const WINDOW: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, Default)]
pub struct Supervisor {
    /// When each recent start was made, oldest first; none older than `WINDOW`.
    starts: VecDeque<Instant>,
}

impl Supervisor {
    /// Records a start at `now` and returns true when one is allowed; returns false (recording nothing) when the
    /// tray has already started serve `MAX_STARTS` times within `WINDOW`.
    pub fn try_start(&mut self, now: Instant) -> bool {
        while self.starts.front().is_some_and(|&t| now.saturating_duration_since(t) >= WINDOW) {
            self.starts.pop_front();
        }
        if self.starts.len() >= MAX_STARTS {
            return false;
        }
        self.starts.push_back(now);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_max_starts_then_refuses_within_the_window() {
        let t0 = Instant::now();
        let mut s = Supervisor::default();
        for i in 0..MAX_STARTS {
            assert!(s.try_start(t0 + Duration::from_secs(i as u64)), "start {i} should be allowed");
        }
        assert!(!s.try_start(t0 + Duration::from_secs(60)));
        // A refused start is not recorded, so it does not push the next allowed start further out.
        assert!(!s.try_start(t0 + WINDOW - Duration::from_secs(1)));
    }

    #[test]
    fn a_start_is_allowed_again_once_the_oldest_ages_out() {
        let t0 = Instant::now();
        let mut s = Supervisor::default();
        for i in 0..MAX_STARTS {
            assert!(s.try_start(t0 + Duration::from_secs(i as u64 * 10)));
        }
        assert!(s.try_start(t0 + WINDOW));
        // Only the oldest aged out: the next is refused until the second one does too.
        assert!(!s.try_start(t0 + WINDOW + Duration::from_secs(5)));
        assert!(s.try_start(t0 + WINDOW + Duration::from_secs(10)));
    }
}
