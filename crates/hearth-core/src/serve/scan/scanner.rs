//! The scanner: one thread that runs the planner against the real world (folder notifications, the lock file,
//! the transcripts, hearth.db) and publishes each finished scan on the board. The rules live in the planner; this
//! file only carries them out.

use super::board::ScanBoard;
use super::lock_policy::{lock_state, LockState};
use super::planner::{LiveRecheck, Planner, Step};
use crate::claude::live::{process_runs, scan_live_with};
use crate::db::HearthDb;
use crate::model::{LiveState, WorkspaceSnapshot};
use crate::os::{watch_folder, FolderChange, FolderWatch};
use crate::paths::HearthPaths;
use crate::refresh::{active_transcripts, refresh_files, settle_stored_agy, AgyNotesWatch, OpenCodeWatch};
use crate::repo::KnownRepo;
use crate::serve::external_lock::{LockFile, LockSource};
use crate::snapshot::{load_fast_snapshot, open_seeded, repos_known_to, walk_all};
use chrono::{DateTime, Utc};
use std::collections::HashSet;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

/// How long the loop waits for a notification before asking the planner again (the lock or the clock may have
/// moved on without one).
const LISTEN: Duration = Duration::from_millis(500);

/// How often the quota's files are looked at for a new reading.
const QUOTA_LOOK: Duration = Duration::from_secs(10);

/// Notices a new quota reading, whoever wrote it: no transcript changes then, so nothing else would show it.
struct QuotaWatch {
    files: [PathBuf; 4],
    seen: [Option<SystemTime>; 4],
    looked: Instant,
}

impl QuotaWatch {
    fn new(paths: &HearthPaths, now: Instant) -> Self {
        let files = crate::provider_limits::reading_files(paths);
        QuotaWatch { seen: Self::times(&files), files, looked: now }
    }

    fn times(files: &[PathBuf; 4]) -> [Option<SystemTime>; 4] {
        files.each_ref().map(|f| std::fs::metadata(f).and_then(|m| m.modified()).ok())
    }

    fn changed(&mut self, now: Instant) -> bool {
        if now.duration_since(self.looked) < QUOTA_LOOK {
            return false;
        }
        self.looked = now;
        let times = Self::times(&self.files);
        std::mem::replace(&mut self.seen, times) != times
    }
}

/// Starts the scanner on its own thread; slots, leases and messages never wait on it.
pub fn start(paths: HearthPaths, lock_file: Option<PathBuf>) -> Arc<ScanBoard> {
    let board = Arc::new(ScanBoard::default());
    let out = Arc::clone(&board);
    std::thread::spawn(move || run(paths, lock_file.map(LockFile), &out));
    board
}

fn run(paths: HearthPaths, lock: Option<LockFile>, board: &ScanBoard) {
    let (tx, rx) = channel();
    let watches = watch_roots(&paths, &tx);
    let mut planner = Planner::new(Instant::now(), watches.len() == paths.agy_brain_dirs().len() + 1);
    // Claude's live registry: which sessions have a running process, and whether it is in a turn.
    let (live_tx, live_rx) = channel();
    let _live_watch = watch_folder(&paths.claude_sessions_dir(), live_tx).ok();
    let mut live = LiveRecheck::new();
    // OpenCode's sessions live in one SQLite store, not in watched transcript folders.
    let mut opencode = OpenCodeWatch::new(&paths);
    let mut quota = QuotaWatch::new(&paths, Instant::now());
    // What Antigravity notes about a conversation (its title, its folder) lies outside those folders too.
    let mut agy_notes = AgyNotesWatch::new(&paths);
    let mut scanner = Scanner::open(paths);
    loop {
        listen(&rx, &mut planner);
        if let Some(store) = opencode.poll(Instant::now()) {
            planner.changed(FolderChange::Paths(vec![store]), Instant::now());
        }
        let noted = agy_notes.poll(Instant::now());
        if !noted.is_empty() {
            planner.changed(FolderChange::Paths(noted), Instant::now());
        }
        // One that begins to wait, or goes on, changes nothing in the registry at that moment.
        let changed = live_rx.try_iter().count() > 0 || scanner.others_wait();
        if live.due(changed, Instant::now()) && scanner.sync_live() {
            board.publish(Utc::now(), None);
        }
        let held = current_lock(lock.as_ref());
        let mut step = planner.next(held, Instant::now(), || scanner.active());
        if step == Step::Wait && held != LockState::Timed && quota.changed(Instant::now()) {
            // No transcript is read: the rest is put together again, with the new numbers.
            step = Step::Files(Vec::new());
        }
        if step == Step::Wait {
            continue;
        }
        let now = Utc::now();
        match catch_unwind(AssertUnwindSafe(|| scanner.apply(&step, now))) {
            Ok(true) => {
                // A session the scan just added may already have a live process.
                scanner.sync_live();
                board.publish(now, None);
            }
            Ok(false) => {}
            Err(_) => board.publish(now, Some(format!("the scan for {step:?} failed; the last result stays"))),
        }
    }
}

/// One watch per transcript root. A root that cannot be watched is left out; the planner then falls back to
/// timed walks.
fn watch_roots(paths: &HearthPaths, tx: &Sender<FolderChange>) -> Vec<FolderWatch> {
    let mut roots = paths.agy_brain_dirs();
    roots.push(paths.claude_projects_dir.clone());
    roots.iter().filter_map(|root| watch_folder(root, tx.clone()).ok()).collect()
}

/// Hands every notification that arrives within [`LISTEN`] to the planner.
fn listen(rx: &Receiver<FolderChange>, planner: &mut Planner) {
    if let Ok(change) = rx.recv_timeout(LISTEN) {
        planner.changed(change, Instant::now());
    }
    while let Ok(change) = rx.try_recv() {
        planner.changed(change, Instant::now());
    }
}

/// The lock as it is right now: read on every pass, never remembered (master's rule).
fn current_lock(lock: Option<&LockFile>) -> LockState {
    lock_state(lock.and_then(|l| l.read()).as_deref())
}

/// What the scanner holds between passes: hearth.db, the last snapshot and the repos it knows.
struct Scanner {
    paths: HearthPaths,
    db: Option<HearthDb>,
    last: Option<WorkspaceSnapshot>,
    repos: Vec<KnownRepo>,
    /// The Claude processes that only wait in Hearth for the next message, at the last look.
    waiting: HashSet<u32>,
}

impl Scanner {
    /// Starts from what hearth.db stored last, so a start under a held lock has something to refresh without a
    /// walk.
    fn open(paths: HearthPaths) -> Self {
        let db = open_seeded(&paths);
        let last = load_fast_snapshot(&paths);
        let repos = last.as_ref().map(repos_known_to).unwrap_or_default();
        Scanner { paths, db, last, repos, waiting: HashSet::new() }
    }

    fn others_wait(&self) -> bool {
        crate::holder::parked_pids(&self.paths) != self.waiting
    }

    /// The sessions a Claude process has open. One that Hearth keeps for the next message is not among them: to the person
    /// that answer is over.
    fn open_now(&mut self) -> Vec<(String, LiveState)> {
        self.waiting = crate::holder::parked_pids(&self.paths);
        let open = scan_live_with(&self.paths.claude_sessions_dir(), |entry| process_runs(entry) && !self.waiting.contains(&entry.pid));
        open.iter().map(|s| (s.session_id.clone(), s.state())).collect()
    }

    /// Stores which sessions have a live Claude process; true when any session's live state changed.
    fn sync_live(&mut self) -> bool {
        let live = self.open_now();
        let Some(db) = self.db.as_mut() else { return false };
        db.set_live_sessions(&live).is_ok_and(|n| n > 0)
    }

    fn active(&self) -> Vec<PathBuf> {
        self.last.as_ref().map(active_transcripts).unwrap_or_default()
    }

    /// Carries out one step; true when a new snapshot was stored.
    fn apply(&mut self, step: &Step, now: DateTime<Utc>) -> bool {
        match step {
            Step::Wait => false,
            Step::Full => {
                let (snap, repos) = walk_all(&self.paths, self.db.as_mut(), now);
                if let Some(db) = self.db.as_mut() {
                    let _ = settle_stored_agy(&self.paths, db, &repos);
                }
                self.repos = repos;
                self.last = Some(snap);
                true
            }
            Step::Files(changed) => {
                let Some(prev) = self.last.as_ref() else { return false };
                let snap = refresh_files(&self.paths, self.db.as_mut(), &self.repos, prev, changed, now);
                self.last = Some(snap);
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Provider, QuotaBucket};

    #[test]
    fn a_program_that_waits_for_the_next_message_does_not_show_its_conversation_as_open() {
        let tmp = tempfile::TempDir::new().unwrap();
        let paths = HearthPaths {
            agy_brain_dir: tmp.path().join("brain"),
            claude_projects_dir: tmp.path().join(".claude").join("projects"),
            hearth_state_dir: tmp.path().join("state"),
            code_roots: Vec::new(),
        };
        let pid = std::process::id();
        let (registry, seat) = (paths.claude_sessions_dir(), paths.hearth_state_dir.join("warm").join("run-1"));
        std::fs::create_dir_all(&registry).unwrap();
        std::fs::create_dir_all(&seat).unwrap();
        std::fs::write(registry.join(format!("{pid}.json")), format!(r#"{{"pid":{pid},"sessionId":"s1","status":"idle"}}"#)).unwrap();
        let mut scanner = Scanner::open(paths);
        let ids = |s: &mut Scanner| s.open_now().into_iter().map(|(id, _)| id).collect::<Vec<_>>();
        assert_eq!(ids(&mut scanner), ["s1"]);

        let holder = std::fs::File::create(seat.join("alive.lock")).unwrap();
        holder.try_lock().unwrap();
        let note = format!(r#"{{"session":"s1","cwd":null,"pids":[{pid}],"since":"2026-12-27T10:00:00Z"}}"#);
        std::fs::write(seat.join("seat.json"), note).unwrap();
        assert!(scanner.others_wait() && ids(&mut scanner).is_empty());
        assert!(!scanner.others_wait(), "seen already");
        drop(holder);
        assert!(scanner.others_wait(), "its holder is gone");
        assert_eq!(ids(&mut scanner), ["s1"], "a note alone hides nothing");
    }

    #[test]
    fn a_new_reading_reaches_the_stored_result_and_an_ended_plan_leaves_it() {
        let tmp = tempfile::TempDir::new().unwrap();
        let paths = HearthPaths {
            agy_brain_dir: tmp.path().join("brain"),
            claude_projects_dir: tmp.path().join("home").join(".claude").join("projects"),
            hearth_state_dir: tmp.path().join("state"),
            code_roots: Vec::new(),
        };
        let bucket = |id: &str, left| QuotaBucket {
            provider: Provider::Google,
            group: "Gemini Models".into(),
            id: id.into(),
            name: id.into(),
            window: "weekly".into(),
            remaining_fraction: left,
            reset_time: None,
            description: None,
        };
        let ledger = crate::ledger::Ledger::new(paths.clone());
        ledger.write_cached_quota(&[bucket("a", 0.9), bucket("b", 0.5)]).unwrap();
        let (start, now) = (Instant::now(), Utc::now());
        let mut quota = QuotaWatch::new(&paths, start);
        let mut scanner = Scanner::open(paths.clone());
        let nothing = Step::Files(Vec::new());
        scanner.last.get_or_insert(crate::model::WorkspaceSnapshot {
            generated_at: now,
            repos: Vec::new(),
            all_sessions: Vec::new(),
            quota: Vec::new(),
            claims: Vec::new(),
            overlaps: Vec::new(),
            build_lock: None,
            ledger_runs: Vec::new(),
            gallery: Vec::new(),
        });
        assert!(scanner.apply(&nothing, now));
        assert!(!quota.changed(start + QUOTA_LOOK), "nothing new");

        std::thread::sleep(Duration::from_millis(20));
        ledger.write_cached_quota(&[bucket("a", 0.4)]).unwrap();
        assert!(!quota.changed(start + QUOTA_LOOK), "not looked at every half second");
        assert!(quota.changed(start + QUOTA_LOOK * 2));
        assert!(!quota.changed(start + QUOTA_LOOK * 3), "once");
        assert!(scanner.apply(&nothing, now));
        let stored = scanner.db.as_ref().unwrap().stored_quota();
        assert_eq!(stored, [("a".to_string(), Some(0.4))]);
    }
}
