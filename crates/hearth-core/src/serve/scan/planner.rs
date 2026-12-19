//! Master's scan rules as a pure planner: fed with folder notifications, the lock state and the clock, it says
//! what the scanner does next. No I/O here, so every rule is tested on its own.

use super::lock_policy::LockState;
use crate::os::FolderChange;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Changes are gathered this long before a refresh, so a session writing ten lines costs one.
const DEBOUNCE: Duration = Duration::from_secs(1);
/// At most one refresh this often, whatever the notifications say (master's 2 s).
const MIN_GAP: Duration = Duration::from_secs(2);
/// Active sessions turn idle with time alone; their own transcripts are checked again this often.
const ACTIVE_RECHECK: Duration = Duration::from_secs(10);
/// Without folder notifications (a watch failed), a full walk this often while the lock is free.
const FALLBACK_WALK: Duration = Duration::from_secs(60);

/// Claude's live registry is read again this often even without a notification: a crashed process changes no file.
const LIVE_RECHECK: Duration = Duration::from_secs(10);

/// When to read Claude's live registry (`~/.claude/sessions`): when its folder changed, and every [`LIVE_RECHECK`].
#[derive(Debug, Default)]
pub struct LiveRecheck {
    last: Option<Instant>,
}

impl LiveRecheck {
    pub fn new() -> Self {
        Self::default()
    }

    /// True when the registry should be read now; `changed`: its folder sent a notification.
    pub fn due(&mut self, changed: bool, now: Instant) -> bool {
        let due = changed || self.last.is_none_or(|t| now.duration_since(t) >= LIVE_RECHECK);
        if due {
            self.last = Some(now);
        }
        due
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Wait,
    /// Walk every folder: on start, after an overflow, after the lock is released.
    Full,
    /// Re-read only these transcripts.
    Files(Vec<PathBuf>),
}

/// The rules, without any I/O: fed with notifications, the lock and the clock, it says what to do next.
#[derive(Debug)]
pub struct Planner {
    paths: BTreeSet<PathBuf>,
    since: Option<Instant>,
    full: bool,
    last_scan: Option<Instant>,
    last_active: Instant,
    last_lock: LockState,
    watching: bool,
}

impl Planner {
    /// `watching`: folder notifications work. A first full walk is always due.
    pub fn new(now: Instant, watching: bool) -> Self {
        Planner {
            paths: BTreeSet::new(),
            since: None,
            full: true,
            last_scan: None,
            last_active: now,
            last_lock: LockState::Free,
            watching,
        }
    }

    pub fn changed(&mut self, change: FolderChange, now: Instant) {
        match change {
            FolderChange::Overflow => self.full = true,
            FolderChange::Paths(paths) => {
                if !paths.is_empty() && self.since.is_none() {
                    self.since = Some(now);
                }
                self.paths.extend(paths);
            }
        }
    }

    /// What to do now. `active` lists the transcripts of sessions shown as active (asked only when due).
    pub fn next(&mut self, lock: LockState, now: Instant, active: impl FnOnce() -> Vec<PathBuf>) -> Step {
        if self.last_lock != LockState::Free && lock == LockState::Free {
            self.full = true; // released: catch anything the notifications missed
        }
        self.last_lock = lock;
        if lock == LockState::Timed {
            return Step::Wait;
        }
        let gap_ok = self.last_scan.is_none_or(|t| now.duration_since(t) >= MIN_GAP);
        if !self.watching && lock == LockState::Free && self.last_scan.is_none_or(|t| now.duration_since(t) >= FALLBACK_WALK) {
            self.full = true;
        }
        if self.full && lock == LockState::Free && gap_ok {
            self.full = false;
            self.paths.clear();
            self.since = None;
            self.last_scan = Some(now);
            self.last_active = now;
            return Step::Full;
        }
        if now.duration_since(self.last_active) >= ACTIVE_RECHECK {
            self.last_active = now;
            let due = active();
            if !due.is_empty() {
                self.since.get_or_insert(now.checked_sub(DEBOUNCE).unwrap_or(now));
                self.paths.extend(due);
            }
        }
        let settled = self.since.is_some_and(|t| now.duration_since(t) >= DEBOUNCE);
        if !self.paths.is_empty() && settled && gap_ok {
            self.since = None;
            self.last_scan = Some(now);
            return Step::Files(std::mem::take(&mut self.paths).into_iter().collect());
        }
        Step::Wait
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(name: &str) -> PathBuf {
        PathBuf::from(format!(r"C:\t\{name}.jsonl"))
    }

    fn files(paths: &[&str]) -> FolderChange {
        FolderChange::Paths(paths.iter().map(|n| p(n)).collect())
    }

    #[test]
    fn the_live_registry_is_read_at_once_on_a_change_and_every_ten_seconds_otherwise() {
        let t0 = Instant::now();
        let mut live = LiveRecheck::new();
        assert!(live.due(false, t0), "the first look");
        assert!(!live.due(false, t0 + Duration::from_secs(9)));
        assert!(live.due(true, t0 + Duration::from_secs(9)), "a change is read at once");
        assert!(!live.due(false, t0 + Duration::from_secs(18)));
        assert!(live.due(false, t0 + Duration::from_secs(19)));
    }

    #[test]
    fn a_burst_of_changes_becomes_one_refresh_of_just_those_files() {
        let t0 = Instant::now();
        let mut pl = Planner::new(t0, true);
        assert_eq!(pl.next(LockState::Free, t0, Vec::new), Step::Full, "the first walk");
        for i in 0..10 {
            pl.changed(files(&["a", "b"]), t0 + Duration::from_millis(100 * i));
        }
        assert_eq!(pl.next(LockState::Free, t0 + Duration::from_millis(1500), Vec::new), Step::Wait, "2 s gap");
        assert_eq!(pl.next(LockState::Free, t0 + Duration::from_secs(2), Vec::new), Step::Files(vec![p("a"), p("b")]));
        assert_eq!(pl.next(LockState::Free, t0 + Duration::from_secs(5), Vec::new), Step::Wait, "nothing changed");
    }

    #[test]
    fn nothing_changing_means_no_scan_at_all() {
        let t0 = Instant::now();
        let mut pl = Planner::new(t0, true);
        let _ = pl.next(LockState::Free, t0, Vec::new);
        for s in 1..600 {
            assert_eq!(pl.next(LockState::Free, t0 + Duration::from_secs(s), Vec::new), Step::Wait);
        }
    }

    #[test]
    fn under_a_held_lock_only_named_files_are_read_and_a_full_walk_waits_for_the_release() {
        let t0 = Instant::now();
        let mut pl = Planner::new(t0, true);
        // Started while a build holds the machine: no first walk yet.
        assert_eq!(pl.next(LockState::Held, t0, Vec::new), Step::Wait);
        pl.changed(FolderChange::Overflow, t0);
        pl.changed(files(&["a"]), t0);
        assert_eq!(pl.next(LockState::Held, t0 + Duration::from_secs(3), Vec::new), Step::Files(vec![p("a")]));
        assert_eq!(pl.next(LockState::Held, t0 + Duration::from_secs(9), Vec::new), Step::Wait);
        assert_eq!(pl.next(LockState::Free, t0 + Duration::from_secs(10), Vec::new), Step::Full, "released");
        assert_eq!(pl.next(LockState::Free, t0 + Duration::from_secs(13), Vec::new), Step::Wait, "once");
    }

    #[test]
    fn a_timed_lock_stops_everything_and_the_queue_is_caught_up_after() {
        let t0 = Instant::now();
        let mut pl = Planner::new(t0, true);
        let _ = pl.next(LockState::Free, t0, Vec::new);
        pl.changed(files(&["a"]), t0 + Duration::from_secs(5));
        for s in 6..300 {
            let step = pl.next(LockState::Timed, t0 + Duration::from_secs(s), || vec![p("busy")]);
            assert_eq!(step, Step::Wait, "nothing at all during a timed run");
        }
        assert_eq!(pl.next(LockState::Free, t0 + Duration::from_secs(300), Vec::new), Step::Full, "caught up");
    }

    #[test]
    fn active_sessions_are_rechecked_now_and_then_so_they_can_turn_idle() {
        let t0 = Instant::now();
        let mut pl = Planner::new(t0, true);
        let _ = pl.next(LockState::Held, t0, Vec::new);
        assert_eq!(pl.next(LockState::Held, t0 + Duration::from_secs(5), || vec![p("live")]), Step::Wait);
        assert_eq!(pl.next(LockState::Held, t0 + Duration::from_secs(10), || vec![p("live")]), Step::Files(vec![p("live")]));
    }

    #[test]
    fn without_notifications_a_free_machine_is_walked_once_a_minute() {
        let t0 = Instant::now();
        let mut pl = Planner::new(t0, false);
        assert_eq!(pl.next(LockState::Free, t0, Vec::new), Step::Full);
        assert_eq!(pl.next(LockState::Free, t0 + Duration::from_secs(30), Vec::new), Step::Wait);
        assert_eq!(pl.next(LockState::Free, t0 + FALLBACK_WALK, Vec::new), Step::Full);
        assert_eq!(pl.next(LockState::Held, t0 + FALLBACK_WALK * 3, Vec::new), Step::Wait, "never under a lock");
    }
}
