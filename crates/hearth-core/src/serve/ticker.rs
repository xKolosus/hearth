//! Serve's ticker: it ticks once a second only while a slot is live or a process tree is still being ended (a
//! lease can lapse, a process can die, a queued job can be granted). With nothing live it sleeps until its bell
//! rings: a request was answered, or the shared lock file changed. Idle serve then wakes for nothing.
//!
//! A gap well over a second between two ticks means the PC slept or serve stalled, and no holder could heartbeat
//! meanwhile: leases are moved past it before anything is reaped. A gap after an idle sleep is only idleness.

use super::rules::RulesFile;
use super::scan::ScanBoard;
use super::service::Service;
use crate::os::{watch_folder, FolderChange};
use chrono::Utc;
use std::path::Path;
use std::sync::mpsc::channel;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// How often the ticker runs while something is live.
const TICK: Duration = Duration::from_secs(1);
/// A gap between ticks longer than this means the PC slept or serve stalled.
const PAUSE_SECS: i64 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pace {
    /// A slot is live or a tree is being ended: tick every second.
    Ticking,
    /// Nothing can change by itself: sleep until the bell rings.
    Idle,
}

/// How the ticker waits next, given whether the service has anything that changes with time.
pub fn pace(wants_ticks: bool) -> Pace {
    if wants_ticks {
        Pace::Ticking
    } else {
        Pace::Idle
    }
}

/// The pause to forgive on waking from a wait at `waited` pace after `gap`: only a ticking wait that ran long.
pub fn pause_to_forgive(waited: Pace, gap: chrono::Duration) -> Option<chrono::Duration> {
    (waited == Pace::Ticking && gap > chrono::Duration::seconds(PAUSE_SECS)).then_some(gap)
}

/// Whether a change in the lock file's folder may be the lock file itself (`lock_name`), or anything (overflow).
pub fn touches_lock(change: &FolderChange, lock_name: &str) -> bool {
    match change {
        FolderChange::Overflow => true,
        FolderChange::Paths(paths) => paths
            .iter()
            .any(|p| p.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(lock_name))),
    }
}

/// Wakes the ticker. Ringing while it ticks costs one early tick; ringing while it sleeps starts it again.
#[derive(Default)]
pub struct Bell {
    rung: Mutex<bool>,
    cv: Condvar,
}

impl Bell {
    pub fn ring(&self) {
        *self.rung.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.cv.notify_all();
    }

    /// Waits until rung or until `timeout` (`None`: only a ring ends it), then clears the bell.
    pub fn wait(&self, timeout: Option<Duration>) {
        // The mutex guards one bool: a poisoned lock still holds a usable value.
        let mut rung = self.rung.lock().unwrap_or_else(|e| e.into_inner());
        let deadline = timeout.map(|t| Instant::now() + t);
        while !*rung {
            rung = match deadline {
                None => self.cv.wait(rung).unwrap_or_else(|e| e.into_inner()),
                Some(d) => {
                    let left = d.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        break;
                    }
                    self.cv.wait_timeout(rung, left).unwrap_or_else(|e| e.into_inner()).0
                }
            };
        }
        *rung = false;
    }
}

/// Runs the ticker on its own thread for as long as serve runs.
pub(super) fn start(service: Arc<Mutex<Service>>, bell: Arc<Bell>, board: Arc<ScanBoard>, mut rules: RulesFile) {
    std::thread::spawn(move || {
        let mut last = Utc::now();
        loop {
            let waited = service.lock().map(|s| pace(s.wants_ticks())).unwrap_or(Pace::Ticking);
            bell.wait(match waited {
                Pace::Ticking => Some(TICK),
                Pace::Idle => None,
            });
            let now = Utc::now();
            let changed = rules.changed();
            if let Ok(mut s) = service.lock() {
                if let Some(rules) = &changed {
                    s.follow(rules);
                }
                if let Some(lost) = pause_to_forgive(waited, now - last) {
                    s.forgive_pause(lost);
                }
                s.tick(now);
                board.publish_queue(s.queue_stamp());
            }
            last = now;
        }
    });
}

/// Rings `bell` whenever the shared lock file may have changed, so an idle serve notices a hold taken outside it.
/// If the folder cannot be watched, the lock is still read on every request and on every tick while ticking.
pub fn ring_on_lock_changes(lock: &Path, bell: Arc<Bell>) {
    let (Some(dir), Some(name)) = (lock.parent(), lock.file_name()) else { return };
    let name = name.to_string_lossy().to_string();
    let (tx, rx) = channel();
    let Ok(watch) = watch_folder(dir, tx) else { return };
    std::thread::spawn(move || {
        let _watch = watch;
        for change in rx {
            if touches_lock(&change, &name) {
                bell.ring();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn with_no_live_slot_the_ticker_sleeps_until_rung() {
        assert_eq!(pace(false), Pace::Idle);
        assert_eq!(pace(true), Pace::Ticking);
    }

    #[test]
    fn only_a_long_gap_between_ticks_is_a_pause_to_forgive() {
        let gap = chrono::Duration::seconds(3600);
        assert_eq!(pause_to_forgive(Pace::Ticking, gap), Some(gap), "the PC slept while a slot was live");
        assert_eq!(pause_to_forgive(Pace::Idle, gap), None, "an idle hour is not a pause");
        assert_eq!(pause_to_forgive(Pace::Ticking, chrono::Duration::seconds(2)), None);
    }

    #[test]
    fn an_idle_wait_ends_on_a_ring_and_a_ticking_wait_on_its_timeout() {
        let bell = Arc::new(Bell::default());
        let ringer = Arc::clone(&bell);
        let started = Instant::now();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            ringer.ring();
        });
        bell.wait(None);
        t.join().unwrap();
        assert!(started.elapsed() >= Duration::from_millis(50));
        let started = Instant::now();
        bell.wait(Some(Duration::from_millis(30)));
        assert!(started.elapsed() >= Duration::from_millis(30), "the ring was cleared: this wait timed out");
    }

    #[test]
    fn only_changes_to_the_lock_file_ring() {
        let lock = "build.lock";
        let one = |p: &str| FolderChange::Paths(vec![PathBuf::from(p)]);
        assert!(touches_lock(&one("D:/tools/parrots/Build.lock"), lock));
        assert!(!touches_lock(&one("D:/tools/parrots/notes.md"), lock));
        assert!(touches_lock(&FolderChange::Overflow, lock));
    }
}
