//! Background git work behind the project Worktrees sheet. git can be slow on large repositories, so listing
//! worktrees, checking landing plans, merging, and cleaning run on a worker thread and answers are polled on the
//! window's timer. Only the latest job matters: starting a new one drops the wait for the previous one.

use chrono::{DateTime, Utc};
use hearth_core::artifact_scan::normalize_path_key;
use hearth_core::git::{
    cleanup_branch_report, default_branch, git, is_sensitive_file, land, list_repo_tree, list_worktrees, plan_landing,
    list_project_worktrees, read_repo_file, session_changes, session_patch, top_of, CleanOutcome, FilePreview, Landing,
    ProjectWorktrees, RepoDirListing, SessionChanges, WorktreeHealth, MAX_TREE_ENTRIES,
};

/// Generous local byte cap for Desktop `Files` previews (Gateway/Phone keep a tighter 64 KB cap).
pub const DESKTOP_PREVIEW_BYTES: usize = 512 * 1024;
use hearth_core::{HearthPaths, LiveStatus, SessionRecord, TrackedWorktree};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

/// Minimal session metadata needed by the Worktrees sheet (avoids cloning full `SessionRecord`s on the UI thread).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRef {
    pub id: String,
    pub title: String,
    pub cwd: Option<PathBuf>,
    pub started_at: Option<DateTime<Utc>>,
    pub updated_at: Option<DateTime<Utc>>,
    pub active: bool,
}

impl SessionRef {
    pub fn from_record(s: &SessionRecord) -> Self {
        let live_active = s
            .live
            .as_ref()
            .is_some_and(|l| matches!(l.status, LiveStatus::Busy));
        Self {
            id: s.id.clone(),
            title: s.display_title(),
            cwd: s.cwd.clone(),
            started_at: s.started_at,
            updated_at: s.updated_at,
            active: s.status.is_active() || live_active,
        }
    }
}

/// Result of reading a checkout's changes against its default branch (or `HEAD` when unrelated).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedChanges {
    pub checkout: PathBuf,
    pub branch: Option<String>,
    pub base: String,
    pub changes: SessionChanges,
}

#[derive(Debug, Clone)]
pub enum WorktreeJob {
    /// Read which worktrees the project has; `ChangeChecks` tells what is not committed in each.
    List { repo_root: PathBuf, tracked: Vec<TrackedWorktree> },
    /// Remove an owned worktree, deleting its branch only when `delete_branch` is true. `paths`: the Hearth whose waiting
    /// programs leave it first.
    Clean { paths: HearthPaths, repo_root: PathBuf, branch: String, delete_branch: bool, force: bool },
    /// Preview what bringing `branch` from `worktree` into the default branch would do.
    PlanLand { worktree: PathBuf, store: PathBuf, branch: String },
    /// Commit any uncommitted changes in `worktree` and merge `branch` into the default branch.
    Land { worktree: PathBuf, store: PathBuf, title: String, branch: String },
    /// List non-ignored files in `checkout` for the `Files` tab.
    ListFiles { checkout: PathBuf },
    /// Read a bounded preview of `rel` inside `checkout` for the `Files` tab.
    ReadFile { checkout: PathBuf, rel: String },
    /// Read the unified diff patch for one file inside the `Files` tab's inline `File | Diff` toggle.
    LoadFileDiff { checkout: PathBuf, fork_point: Option<String>, rel: PathBuf },
    /// Read changed files in `checkout` against its default branch (or `HEAD` when unrelated).
    LoadChanges { checkout: PathBuf },
    /// Read the unified diff patch for one file in `checkout` against `fork_point`.
    LoadPatch { checkout: PathBuf, fork_point: String, rel: PathBuf },
}

/// A job and its sequence number; stale answers are dropped.
#[derive(Debug, Clone)]
pub struct WorktreeRequest {
    pub seq: u64,
    pub job: WorktreeJob,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorktreeAnswer {
    Listed(Result<ProjectWorktrees, String>),
    Cleaned { branch: String, delete_branch: bool, result: Result<CleanOutcome, String> },
    LandPlanned { branch: String, result: Result<Landing, String> },
    Landed { branch: String, result: Result<Landing, String> },
    FilesListed { checkout: PathBuf, result: Result<RepoDirListing, String> },
    FileRead { checkout: PathBuf, rel: String, result: Result<FilePreview, String> },
    FileDiffLoaded { checkout: PathBuf, rel: PathBuf, result: Result<String, String> },
    ChangesLoaded { checkout: PathBuf, result: Result<LoadedChanges, String> },
    PatchLoaded { checkout: PathBuf, rel: PathBuf, result: Result<String, String> },
}

impl WorktreeJob {
    /// The answer delivered if the worker thread stops without sending one.
    fn lost(&self) -> WorktreeAnswer {
        const LOST: &str = "git ended without an answer";
        match self {
            WorktreeJob::List { .. } => WorktreeAnswer::Listed(Err(LOST.into())),
            WorktreeJob::Clean { branch, delete_branch, .. } => WorktreeAnswer::Cleaned {
                branch: branch.clone(),
                delete_branch: *delete_branch,
                result: Err(LOST.into()),
            },
            WorktreeJob::PlanLand { branch, .. } => WorktreeAnswer::LandPlanned {
                branch: branch.clone(),
                result: Err(LOST.into()),
            },
            WorktreeJob::Land { branch, .. } => WorktreeAnswer::Landed {
                branch: branch.clone(),
                result: Err(LOST.into()),
            },
            WorktreeJob::ListFiles { checkout } => WorktreeAnswer::FilesListed {
                checkout: checkout.clone(),
                result: Err(LOST.into()),
            },
            WorktreeJob::ReadFile { checkout, rel } => WorktreeAnswer::FileRead {
                checkout: checkout.clone(),
                rel: rel.clone(),
                result: Err(LOST.into()),
            },
            WorktreeJob::LoadFileDiff { checkout, rel, .. } => WorktreeAnswer::FileDiffLoaded {
                checkout: checkout.clone(),
                rel: rel.clone(),
                result: Err(LOST.into()),
            },
            WorktreeJob::LoadChanges { checkout } => WorktreeAnswer::ChangesLoaded {
                checkout: checkout.clone(),
                result: Err(LOST.into()),
            },
            WorktreeJob::LoadPatch { checkout, rel, .. } => WorktreeAnswer::PatchLoaded {
                checkout: checkout.clone(),
                rel: rel.clone(),
                result: Err(LOST.into()),
            },
        }
    }
}

/// Sends away the programs that wait for a message in the worktree of `branch`: Windows removes no folder that one is in.
pub fn free_worktree(paths: &HearthPaths, repo_root: &Path, branch: &str) {
    let all = list_worktrees(repo_root).unwrap_or_default();
    if let Some(worktree) = all.iter().find(|w| w.branch == branch) {
        hearth_core::holder::leave_under(paths, &worktree.path);
    }
}

/// Runs a worktree git job on the calling thread.
pub fn run(job: WorktreeJob) -> WorktreeAnswer {
    match job {
        WorktreeJob::List { repo_root, tracked } => WorktreeAnswer::Listed(list_project_worktrees(&repo_root, &tracked)),
        WorktreeJob::Clean { paths, repo_root, branch, delete_branch, force } => {
            free_worktree(&paths, &repo_root, &branch);
            let result = cleanup_branch_report(&repo_root, &branch, delete_branch, force);
            WorktreeAnswer::Cleaned { branch, delete_branch, result }
        }
        WorktreeJob::PlanLand { worktree, store, branch } => {
            let result = plan_landing(&worktree, &store);
            WorktreeAnswer::LandPlanned { branch, result }
        }
        WorktreeJob::Land { worktree, store, title, branch } => {
            let result = land(&worktree, &store, &title);
            WorktreeAnswer::Landed { branch, result }
        }
        WorktreeJob::ListFiles { checkout } => {
            let result = list_repo_tree(&checkout, "", MAX_TREE_ENTRIES);
            WorktreeAnswer::FilesListed { checkout, result }
        }
        WorktreeJob::ReadFile { checkout, rel } => {
            let result = read_repo_file(&checkout, &rel, DESKTOP_PREVIEW_BYTES);
            WorktreeAnswer::FileRead { checkout, rel, result }
        }
        WorktreeJob::LoadFileDiff { checkout, fork_point, rel } => {
            let result = load_file_patch(&checkout, fork_point.as_deref(), &rel);
            WorktreeAnswer::FileDiffLoaded { checkout, rel, result }
        }
        WorktreeJob::LoadChanges { checkout } => {
            let result = load_checkout_changes(&checkout);
            WorktreeAnswer::ChangesLoaded { checkout, result }
        }
        WorktreeJob::LoadPatch { checkout, fork_point, rel } => {
            let result = load_file_patch(&checkout, Some(&fork_point), &rel);
            WorktreeAnswer::PatchLoaded { checkout, rel, result }
        }
    }
}

/// Loads changes for `checkout` against its default branch, falling back to `HEAD` when the branch
/// shares no commit with the default branch (same safe pattern as `diff_jobs.rs`).
pub fn load_checkout_changes(checkout: &Path) -> Result<LoadedChanges, String> {
    let top = top_of(checkout);
    if git(&top, &["rev-parse", "--is-inside-work-tree"]).is_err() {
        return Err(format!("{} is not a git repository.", checkout.display()));
    }
    let branch = git(&top, &["rev-parse", "--abbrev-ref", "HEAD"])
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && s != "HEAD");
    let default = default_branch(&top);
    let (base, changes) = match default {
        Some(ref b) if git(&top, &["merge-base", b, "HEAD"]).is_ok() => {
            let ch = session_changes(&top, b)?;
            (b.clone(), ch)
        }
        _ => {
            let ch = session_changes(&top, "HEAD")?;
            ("HEAD".to_string(), ch)
        }
    };
    Ok(LoadedChanges { checkout: top, branch, base, changes })
}

/// Loads the unified diff for one repo-relative file, reusing `fork_point` when already known or
/// computing the merge-base against the default branch (falling back to `HEAD`).
/// Refuses sensitive files (`.env*`, `*.pem`, `*.key`, etc.) so `Diff` never reveals what `File` hides.
pub fn load_file_patch(checkout: &Path, fork_point: Option<&str>, rel: &Path) -> Result<String, String> {
    let rel_posix = rel.to_string_lossy().replace('\\', "/");
    if is_sensitive_file(&rel_posix) {
        return Err("Hidden: sensitive file is not shown in diff preview.".into());
    }
    let top = top_of(checkout);
    if let Some(fp) = fork_point.filter(|s| !s.is_empty()) {
        return session_patch(&top, fp, Some(rel));
    }
    if git(&top, &["rev-parse", "--is-inside-work-tree"]).is_err() {
        return Err(format!("{} is not a git repository.", checkout.display()));
    }
    let fp = default_branch(&top)
        .and_then(|b| git(&top, &["merge-base", &b, "HEAD"]).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "HEAD".to_string());
    session_patch(&top, &fp, Some(rel))
}

/// Matches a worktree to a session: prefers `w.session_id`, otherwise picks the newest session whose normalized
/// `cwd` matches `normalize_path_key(&w.path)`.
pub fn match_session<'a>(w: &WorktreeHealth, sessions: &'a [SessionRef]) -> Option<&'a SessionRef> {
    if let Some(sid) = w.session_id.as_deref() {
        if let Some(found) = sessions.iter().find(|s| s.id == sid) {
            return Some(found);
        }
    }
    let target_key = normalize_path_key(&w.path);
    if target_key.is_empty() {
        return None;
    }
    sessions
        .iter()
        .filter(|s| s.cwd.as_deref().is_some_and(|cwd| normalize_path_key(cwd) == target_key))
        .max_by_key(|s| s.updated_at.or(s.started_at))
}

/// The single worktree job currently running, if any.
#[derive(Default)]
pub struct WorktreeWorker {
    waiting: Option<Waiting>,
}

struct Waiting {
    seq: u64,
    rx: Receiver<WorktreeAnswer>,
    lost: WorktreeAnswer,
}

impl WorktreeWorker {
    /// Starts `request` on a background thread using `work`, replacing any earlier wait.
    pub fn start_with(&mut self, request: WorktreeRequest, work: impl FnOnce(WorktreeJob) -> WorktreeAnswer + Send + 'static) {
        let WorktreeRequest { seq, job } = request;
        let lost = job.lost();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let _ = tx.send(work(job));
        });
        self.waiting = Some(Waiting { seq, rx, lost });
    }

    /// Returns the answer and its request number once the worker has finished.
    pub fn poll(&mut self) -> Option<(u64, WorktreeAnswer)> {
        let waiting = self.waiting.as_ref()?;
        let answer = match waiting.rx.try_recv() {
            Ok(answer) => answer,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => waiting.lost.clone(),
        };
        let seq = waiting.seq;
        self.waiting = None;
        Some((seq, answer))
    }

    /// Drops the wait; any late result is ignored.
    pub fn cancel(&mut self) {
        self.waiting = None;
    }

    pub fn is_waiting(&self) -> bool {
        self.waiting.is_some()
    }
}

/// Looks for uncommitted changes in many checkouts, off the window's thread, and hands each answer over as it comes.
#[derive(Default)]
pub struct ChangeChecks {
    rx: Option<Receiver<(PathBuf, Option<usize>)>>,
}

impl ChangeChecks {
    /// Starts on `checkouts`; what an earlier start still had to look at is left.
    pub fn start(&mut self, checkouts: Vec<PathBuf>) {
        self.rx = None;
        if checkouts.is_empty() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        thread::spawn(move || {
            hearth_core::git::check_changes(&checkouts, |i, dirty| tx.send((checkouts[i].clone(), dirty)).is_ok());
        });
    }

    /// Every answer that has come since the last look.
    pub fn poll(&mut self) -> Vec<(PathBuf, Option<usize>)> {
        let Some(rx) = &self.rx else { return Vec::new() };
        let mut found = Vec::new();
        loop {
            match rx.try_recv() {
                Ok(one) => found.push(one),
                Err(TryRecvError::Empty) => return found,
                Err(TryRecvError::Disconnected) => break,
            }
        }
        self.rx = None;
        found
    }

    pub fn cancel(&mut self) {
        self.rx = None;
    }

    pub fn is_waiting(&self) -> bool {
        self.rx.is_some()
    }
}

/// A Hearth that is nowhere: a test never names the real one.
#[cfg(test)]
pub(crate) fn test_paths() -> HearthPaths {
    let root = std::env::temp_dir().join("hearth-worktree-tests-no-such-folder");
    HearthPaths {
        agy_brain_dir: root.join("agy"),
        claude_projects_dir: root.join("claude"),
        hearth_state_dir: root.join("hearth"),
        code_roots: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn wait(worker: &mut WorktreeWorker) -> Option<(u64, WorktreeAnswer)> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(got) = worker.poll() {
                return Some(got);
            }
            if Instant::now() > deadline {
                return None;
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn list_req(seq: u64) -> WorktreeRequest {
        WorktreeRequest {
            seq,
            job: WorktreeJob::List { repo_root: PathBuf::from("D:/code/demo"), tracked: Vec::new() },
        }
    }

    fn session(id: &str, cwd: &str, updated_secs: i64) -> SessionRef {
        let ts = DateTime::<Utc>::from_timestamp(updated_secs, 0);
        SessionRef {
            id: id.into(),
            title: format!("Title {id}"),
            cwd: Some(PathBuf::from(cwd)),
            started_at: ts,
            updated_at: ts,
            active: false,
        }
    }

    fn health(path: &str, session_id: Option<&str>) -> WorktreeHealth {
        WorktreeHealth {
            path: PathBuf::from(path),
            slug: "fix-ui".into(),
            branch: "hearth/fix-ui".into(),
            own: true,
            dirty: Some(0),
            ahead: Some(0),
            behind: Some(0),
            merged: false,
            session_id: session_id.map(str::to_string),
        }
    }

    #[test]
    fn worker_returns_answer_with_sequence_number() {
        let mut worker = WorktreeWorker::default();
        assert!(worker.poll().is_none());
        let expected = ProjectWorktrees { default_branch: Some("main".into()), main_dirty: Some(2), worktrees: Vec::new() };
        let clone = expected.clone();
        worker.start_with(list_req(11), move |_| WorktreeAnswer::Listed(Ok(clone)));
        assert!(worker.is_waiting());
        assert_eq!(wait(&mut worker), Some((11, WorktreeAnswer::Listed(Ok(expected)))));
        assert!(!worker.is_waiting());
    }

    #[test]
    fn worker_reports_error_when_thread_panics() {
        let mut worker = WorktreeWorker::default();
        worker.start_with(WorktreeRequest {
            seq: 3,
            job: WorktreeJob::Clean {
                paths: test_paths(),
                repo_root: PathBuf::from("D:/code/demo"),
                branch: "hearth/a".into(),
                delete_branch: true,
                force: false,
            },
        }, |_| panic!("boom"));
        assert_eq!(
            wait(&mut worker),
            Some((
                3,
                WorktreeAnswer::Cleaned {
                    branch: "hearth/a".into(),
                    delete_branch: true,
                    result: Err("git ended without an answer".into()),
                }
            ))
        );
    }

    #[test]
    fn cancelled_worker_drops_result() {
        let mut worker = WorktreeWorker::default();
        worker.start_with(list_req(5), |_| WorktreeAnswer::Listed(Ok(ProjectWorktrees { default_branch: None, main_dirty: Some(0), worktrees: Vec::new() })));
        worker.cancel();
        assert!(!worker.is_waiting());
        assert!(worker.poll().is_none());
    }

    #[test]
    fn match_session_prefers_explicit_id_then_newest_normalized_cwd() {
        let s_explicit = session("s-explicit", "D:/other", 10);
        let s_older = session("s-older", r"d:\code\wt\fix-ui\", 100);
        let s_newer = session("s-newer", r"\\?\D:\Code\WT\fix-ui", 200);
        let sessions = [s_explicit, s_older, s_newer];

        let with_id = health(r"D:\code\wt\fix-ui", Some("s-explicit"));
        assert_eq!(match_session(&with_id, &sessions).map(|s| s.id.as_str()), Some("s-explicit"));

        let missing_id = health(r"D:\code\wt\fix-ui", Some("gone-id"));
        assert_eq!(match_session(&missing_id, &sessions).map(|s| s.id.as_str()), Some("s-newer"));

        let no_id = health("D:/code/wt/fix-ui/", None);
        assert_eq!(match_session(&no_id, &sessions).map(|s| s.id.as_str()), Some("s-newer"));

        let unmatched = health("D:/somewhere/else", None);
        assert!(match_session(&unmatched, &sessions).is_none());
    }
}
