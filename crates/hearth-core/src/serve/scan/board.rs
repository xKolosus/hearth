//! The scan's published result: a generation number front ends wait on (a long poll), so they read hearth.db only
//! when something changed.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

/// The longest one long poll waits; the client gives up reading after 30 s.
pub const MAX_WAIT: Duration = Duration::from_secs(25);

/// The generation front ends wait on: it rises after every scan that finished.
#[derive(Default)]
pub struct ScanBoard {
    state: Mutex<Published>,
    /// What the queue and the mail were at `Published::queue`.
    stamp: Mutex<u64>,
    changed: Condvar,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Published {
    pub generation: u64,
    /// Rises when the build queue or the mail changed, for a front end that waits on those too.
    #[serde(default)]
    pub queue: u64,
    pub scanned_at: Option<DateTime<Utc>>,
    /// The last scan's failure, if it failed (the previous result stays).
    pub error: Option<String>,
}

impl ScanBoard {
    pub fn publish(&self, at: DateTime<Utc>, error: Option<String>) {
        if let Ok(mut s) = self.state.lock() {
            if error.is_none() {
                s.generation += 1;
                s.scanned_at = Some(at);
            }
            s.error = error;
        }
        self.changed.notify_all();
    }

    /// Wakes whoever waits on the queue if `stamp` is not the one published last.
    pub fn publish_queue(&self, stamp: u64) {
        let Ok(mut last) = self.stamp.lock() else { return };
        if *last == stamp {
            return;
        }
        *last = stamp;
        if let Ok(mut s) = self.state.lock() {
            s.queue += 1;
        }
        self.changed.notify_all();
    }

    /// Returns as soon as the generation is past `after`, or after `wait` (at most [`MAX_WAIT`]). With `queue`, a
    /// queue past that ends the wait too.
    pub fn wait_past(&self, after: u64, queue: Option<u64>, wait: Duration) -> Published {
        let wait = wait.min(MAX_WAIT);
        let Ok(guard) = self.state.lock() else { return Published::default() };
        match self.changed.wait_timeout_while(guard, wait, |s| {
            s.generation <= after && queue.is_none_or(|q| s.queue <= q)
        }) {
            Ok((s, _)) => s.clone(),
            Err(_) => Published::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Instant;

    #[test]
    fn a_long_poll_returns_on_the_next_generation_or_at_its_time() {
        let board = Arc::new(ScanBoard::default());
        let t = Instant::now();
        assert_eq!(board.wait_past(0, None, Duration::from_millis(50)).generation, 0);
        assert!(t.elapsed() >= Duration::from_millis(50));
        let b2 = Arc::clone(&board);
        let waiter = std::thread::spawn(move || b2.wait_past(0, None, Duration::from_secs(5)));
        std::thread::sleep(Duration::from_millis(50));
        board.publish(Utc::now(), None);
        let got = waiter.join().unwrap();
        assert_eq!(got.generation, 1);
        assert!(got.scanned_at.is_some());
        board.publish(Utc::now(), Some("boom".into()));
        let after = board.wait_past(0, None, Duration::from_millis(1));
        assert_eq!((after.generation, after.error.as_deref()), (1, Some("boom")), "a failed scan keeps the result");
    }

    #[test]
    fn a_change_of_the_queue_wakes_only_who_waits_on_it() {
        let board = Arc::new(ScanBoard::default());
        let b2 = Arc::clone(&board);
        let waiter = std::thread::spawn(move || b2.wait_past(0, Some(0), Duration::from_secs(5)));
        std::thread::sleep(Duration::from_millis(50));
        board.publish_queue(7);
        let got = waiter.join().unwrap();
        assert_eq!((got.generation, got.queue), (0, 1));
        board.publish_queue(7);
        assert_eq!(board.wait_past(0, Some(1), Duration::from_millis(1)).queue, 1, "the same queue is no news");
        let t = Instant::now();
        board.wait_past(0, None, Duration::from_millis(50));
        assert!(t.elapsed() >= Duration::from_millis(50), "who did not ask is not woken");
    }
}
