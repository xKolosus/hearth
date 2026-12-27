//! Serve's ticker: it ticks once a second only while a slot is live or a process tree is still being ended (a
//! lease can lapse, a process can die, a queued job can be granted). With nothing live it sleeps until its bell
//! rings: a request was answered, or the shared lock file changed. Idle serve then wakes for nothing. A PC that slept
//! is noticed by the service itself (`Service::notice_pause`): a request may come before the first tick.

use super::rules::RulesFile;
use super::scan::ScanBoard;
use super::service::Service;
use crate::os::{watch_folder, FolderChange};
use chrono::Utc;
use std::path::{Path, PathBuf};
use std::sync::mpsc::channel;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// How often the ticker runs while something is live.
const TICK: Duration = Duration::from_secs(1);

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
    if let Ok(mut s) = service.lock() {
        s.watch_for_pauses(Utc::now());
    }
    std::thread::spawn(move || {
        loop {
            let waited = service.lock().map(|s| pace(s.wants_ticks())).unwrap_or(Pace::Ticking);
            bell.wait(match waited {
                Pace::Ticking => Some(TICK),
                Pace::Idle => None,
            });
            let now = Utc::now();
            let changed = rules.changed();
            let mut crowded = None;
            if let Ok(mut s) = service.lock() {
                if let Some(rules) = &changed {
                    s.follow(rules);
                }
                s.notice_pause(now);
                s.tick(now);
                board.publish_queue(s.queue_stamp());
                crowded = in_the_way(&mut s);
            }
            if let Some(state_dir) = crowded {
                // On a thread of its own: a program may take seconds to leave, and slots do not wait for it.
                // With no thread to be had they stay, and see the build themselves at their next look.
                let _ = std::thread::Builder::new().spawn(move || crate::holder::leave_all_in(&state_dir));
            }
        }
    });
}

/// Hearth's folder when a job came since the last look: the programs there that wait for a message leave their memory to it.
fn in_the_way(service: &mut Service) -> Option<PathBuf> {
    service.take_needs_room().then(|| service.state_dir()).flatten()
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
    use crate::anvil::{Budget, JobKind, Policy, ProcessProbe, Scheduler};
    use crate::db::HearthDb;
    use crate::serve::external_lock::LockSource;
    use crate::serve::{FreeRam, Request, Response, SlotAsk};

    struct Alive;
    impl ProcessProbe for Alive {
        fn is_alive(&self, _: u32) -> bool {
            true
        }
    }
    impl FreeRam for Alive {
        fn free_ram_mb(&self) -> Option<u32> {
            None
        }
    }
    impl LockSource for Alive {
        fn read(&self) -> Option<String> {
            Some("someone 2026-12-27 10:00 cargo build".into())
        }
        fn remove_if_slot(&self, _: u64) {}
    }

    fn service(dir: &Path, lock: Option<Box<dyn LockSource>>) -> Service {
        let db = HearthDb::open_path(&dir.join("hearth.db")).unwrap();
        let sched = Scheduler::new(Budget::for_machine(6, 16 * 1024), Policy::default());
        Service::new(sched, db, Box::new(Alive), Box::new(Alive), lock).unwrap()
    }

    #[test]
    fn a_job_that_waits_or_starts_sends_waiting_programs_away_once() {
        let tmp = tempfile::tempdir().unwrap();
        let mut s = service(tmp.path(), None);
        let now = Utc::now();
        s.tick(now);
        assert_eq!(in_the_way(&mut s), None, "with no job they may stay");
        let whole = |holder: &str| Request::RequestSlot {
            ask: SlotAsk {
                holder: holder.into(),
                provider: None,
                repo: "tide".into(),
                command: "cargo bench".into(),
                kind: JobKind::Bench,
                weight: None,
                pid: std::process::id(),
                expected_secs: None,
                strict: false,
                priority: 0,
                after: None,
                max_minutes: None,
                now: true,
                client_token: None,
                session: None,
                name: None,
                folder: None,
            },
        };
        let there = Some(tmp.path().to_path_buf());
        assert!(!matches!(s.handle(whole("first"), now), Response::Error { .. }));
        s.tick(now);
        assert_eq!(in_the_way(&mut s), there, "one that runs");
        s.tick(now);
        assert_eq!(in_the_way(&mut s), None, "once for each job");
        assert!(!matches!(s.handle(whole("second"), now), Response::Error { .. }));
        assert_eq!(in_the_way(&mut s), there, "one that has to wait");

        let other = tempfile::tempdir().unwrap();
        let mut s = service(other.path(), Some(Box::new(Alive)));
        s.tick(now);
        assert_eq!(in_the_way(&mut s), Some(other.path().to_path_buf()), "a build that took the shared lock by itself");
    }

    #[test]
    fn with_no_live_slot_the_ticker_sleeps_until_rung() {
        assert_eq!(pace(false), Pace::Idle);
        assert_eq!(pace(true), Pace::Ticking);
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
