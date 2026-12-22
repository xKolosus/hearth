//! The scanner: one thread that runs the planner against the real world (folder notifications, the lock file,
//! the transcripts, hearth.db) and publishes each finished scan on the board. The rules live in the planner; this
//! file only carries them out.

use super::board::ScanBoard;
use super::lock_policy::{lock_state, LockState};
use super::planner::{LiveRecheck, Planner, Step};
use crate::claude::live::scan_live;
use crate::db::HearthDb;
use crate::model::WorkspaceSnapshot;
use crate::os::{watch_folder, FolderChange, FolderWatch};
use crate::paths::HearthPaths;
use crate::refresh::{active_transcripts, refresh_files, OpenCodeWatch};
use crate::repo::KnownRepo;
use crate::serve::external_lock::{LockFile, LockSource};
use crate::snapshot::{load_fast_snapshot, open_seeded, repos_known_to, walk_all};
use chrono::{DateTime, Utc};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long the loop waits for a notification before asking the planner again (the lock or the clock may have
/// moved on without one).
const LISTEN: Duration = Duration::from_millis(500);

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
    let mut scanner = Scanner::open(paths);
    loop {
        listen(&rx, &mut planner);
        if let Some(store) = opencode.poll(Instant::now()) {
            planner.changed(FolderChange::Paths(vec![store]), Instant::now());
        }
        let changed = live_rx.try_iter().count() > 0;
        if live.due(changed, Instant::now()) && scanner.sync_live() {
            board.publish(Utc::now(), None);
        }
        let step = planner.next(current_lock(lock.as_ref()), Instant::now(), || scanner.active());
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
}

impl Scanner {
    /// Starts from what hearth.db stored last, so a start under a held lock has something to refresh without a
    /// walk.
    fn open(paths: HearthPaths) -> Self {
        let db = open_seeded(&paths);
        let last = load_fast_snapshot(&paths);
        let repos = last.as_ref().map(repos_known_to).unwrap_or_default();
        Scanner { paths, db, last, repos }
    }

    /// Stores which sessions have a live Claude process; true when any session's live state changed.
    fn sync_live(&mut self) -> bool {
        let Some(db) = self.db.as_mut() else { return false };
        let live: Vec<_> =
            scan_live(&self.paths.claude_sessions_dir()).iter().map(|s| (s.session_id.clone(), s.state())).collect();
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
