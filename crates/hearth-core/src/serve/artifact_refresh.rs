//! Serve keeps the local artifacts index (`artifact_index` in hearth.db) fresh: every [`EVERY`] it runs one bounded,
//! incremental pass ([`crate::artifact_index::reindex`]) on its own thread, never while an exclusive Anvil job runs
//! (a benchmark must not share the disk with a file walk), and a pass stops between batches when one starts.
//! Failures are retried on the next round and logged once each; nothing here touches the network.

use super::service::Service;
use crate::HearthPaths;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How often the index is brought up to date.
const EVERY: Duration = Duration::from_secs(5 * 60);
/// How long to wait before trying again while an exclusive job runs.
const BUSY_RETRY: Duration = Duration::from_secs(60);
/// Every this many passes, one scans every stored session again (not only those updated since the last pass), so
/// a file a session mentioned while the index was off is still found.
const FULL_EVERY: u32 = 12;

/// Whether pass number `n` (counted from 0) is a full one: the first, then every [`FULL_EVERY`]th.
pub fn is_full_pass(n: u32) -> bool {
    n % FULL_EVERY == 0
}

/// The loop's memory between rounds: completed passes (which decide when the next full one is due) and the last
/// error logged (each distinct error is logged once).
#[derive(Debug, Default)]
struct Loop {
    passes: u32,
    last_error: Option<String>,
}

impl Loop {
    /// Takes one round's outcome and says how long to sleep. Only a pass that finished (no error, nothing left for
    /// later) counts, so a full pass that failed or was cut short is tried again as a full pass.
    fn after(&mut self, outcome: Result<crate::PassReport, String>) -> Duration {
        match outcome {
            Ok(report) => {
                self.last_error = None;
                if report.interrupted {
                    return BUSY_RETRY;
                }
                if !report.truncated {
                    self.passes = self.passes.wrapping_add(1);
                }
                EVERY
            }
            Err(e) => {
                if self.last_error.as_deref() != Some(e.as_str()) {
                    eprintln!("hearth serve: artifacts index pass failed: {e}");
                    self.last_error = Some(e);
                }
                EVERY
            }
        }
    }
}

/// Starts the indexer thread. The first pass waits one `BUSY_RETRY`, so serve's own start-up stays light. The pass
/// asks between batches whether an exclusive job started, and stops at once if one did.
pub fn start(paths: HearthPaths, service: Arc<Mutex<Service>>) {
    std::thread::spawn(move || {
        let exclusive = || service.lock().map(|s| s.exclusive_running()).unwrap_or(true);
        let mut state = Loop::default();
        let mut wait = BUSY_RETRY;
        loop {
            std::thread::sleep(wait);
            if exclusive() {
                wait = BUSY_RETRY;
                continue;
            }
            let outcome = crate::artifact_index::reindex_with(&paths, is_full_pass(state.passes), &exclusive);
            wait = state.after(outcome);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_pass_and_every_twelfth_are_full() {
        let full: Vec<u32> = (0..30).filter(|n| is_full_pass(*n)).collect();
        assert_eq!(full, [0, 12, 24]);
        assert_eq!(EVERY, Duration::from_secs(300));
    }

    #[test]
    fn only_finished_passes_count_and_errors_are_logged_once() {
        let mut l = Loop::default();
        assert_eq!(l.after(Err("disk".into())), EVERY);
        assert_eq!((l.passes, l.last_error.as_deref()), (0, Some("disk")), "a failed full pass is not counted");
        l.after(Err("disk".into()));
        assert_eq!(l.last_error.as_deref(), Some("disk"));
        let cut = crate::PassReport { truncated: true, ..Default::default() };
        assert_eq!(l.after(Ok(cut)), EVERY);
        assert_eq!(l.passes, 0, "a truncated pass is not counted either");
        let stopped = crate::PassReport { truncated: true, interrupted: true, ..Default::default() };
        assert_eq!(l.after(Ok(stopped)), BUSY_RETRY);
        assert_eq!(l.after(Ok(crate::PassReport::default())), EVERY);
        assert_eq!((l.passes, l.last_error.as_deref()), (1, None));
    }
}
