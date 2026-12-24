//! The git work behind the diff panel. git can take a while on a big repository, so each job runs on its own
//! thread and its answer is taken in by polling, like agy's model list. Only the latest job matters: starting one
//! drops the wait for the one before.

use hearth_core::git::{
    commit_files, commit_patch, default_branch, git, session_changes, session_patch, turn_files, turn_patch, FileChange,
    SessionChanges,
};
use crate::turn_log::TurnTrees;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

/// Which changes a patch is of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    /// Everything since the session's branch left its base (committed and not): the fork point's sha.
    Since(String),
    /// One commit, one of the session's turns: its sha.
    Commit(String),
    /// What one answer changed.
    Turn(TurnTrees),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Job {
    /// The base, every changed file and the session's commits.
    Changes { checkout: PathBuf },
    /// The files one commit changed.
    CommitFiles { checkout: PathBuf, sha: String },
    /// The files one answer changed; answered as a commit's.
    TurnFiles { checkout: PathBuf, turn: TurnTrees },
    /// One file's patch.
    Patch { checkout: PathBuf, scope: Scope, file: PathBuf },
}

/// A job and its number; an answer is taken only while its number is the latest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub seq: u64,
    pub job: Job,
}

/// What the checkout's changes were read against.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loaded {
    pub base: String,
    pub changes: SessionChanges,
}

/// Why there are no changes to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    NotARepo,
    NoBase,
    Git(String),
}

impl Problem {
    /// The panel's plain sentence for it.
    pub fn message(&self, checkout: &Path) -> String {
        match self {
            Problem::NotARepo => format!("{} is not a git repository, so there are no changes to show.", checkout.display()),
            Problem::NoBase => "This repository has no main or master branch to compare the session's work against.".into(),
            Problem::Git(e) => format!("git could not read the changes: {e}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    Changes(Result<Loaded, Problem>),
    CommitFiles(Result<Vec<FileChange>, String>),
    Patch(Result<String, String>),
}

impl Job {
    /// The answer when the job's thread ended without one (it panicked).
    fn lost(&self) -> Answer {
        const LOST: &str = "git ended without an answer";
        match self {
            Job::Changes { .. } => Answer::Changes(Err(Problem::Git(LOST.into()))),
            Job::CommitFiles { .. } | Job::TurnFiles { .. } => Answer::CommitFiles(Err(LOST.into())),
            Job::Patch { .. } => Answer::Patch(Err(LOST.into())),
        }
    }
}

/// Runs a job with git, on the calling thread.
pub fn run(job: Job) -> Answer {
    match job {
        Job::Changes { checkout } => Answer::Changes(load_changes(&checkout)),
        Job::CommitFiles { checkout, sha } => Answer::CommitFiles(commit_files(&checkout, &sha)),
        Job::TurnFiles { checkout, turn } => Answer::CommitFiles(turn_files(&checkout, &turn.store, &turn.before, &turn.after)),
        Job::Patch { checkout, scope, file } => Answer::Patch(match scope {
            Scope::Since(fork_point) => session_patch(&checkout, &fork_point, Some(file.as_path())),
            Scope::Commit(sha) => commit_patch(&checkout, &sha, Some(file.as_path())),
            Scope::Turn(t) => turn_patch(&checkout, &t.store, &t.before, &t.after, &file),
        }),
    }
}

fn load_changes(checkout: &Path) -> Result<Loaded, Problem> {
    // A folder git does not know (or one that is gone) is said plainly, not as git's error.
    if git(checkout, &["rev-parse", "--is-inside-work-tree"]).is_err() {
        return Err(Problem::NotARepo);
    }
    let base = default_branch(checkout).ok_or(Problem::NoBase)?;
    let changes = session_changes(checkout, &base).map_err(Problem::Git)?;
    Ok(Loaded { base, changes })
}

/// The job in flight, if any.
#[derive(Default)]
pub struct DiffWorker {
    waiting: Option<Waiting>,
}

struct Waiting {
    seq: u64,
    rx: Receiver<Answer>,
    lost: Answer,
}

impl DiffWorker {
    /// Runs the request's job with `work` (git's [`run`], or a test's stand-in) in the background, in place of any job
    /// still running.
    pub fn start_with(&mut self, request: Request, work: impl FnOnce(Job) -> Answer + Send + 'static) {
        let Request { seq, job } = request;
        let lost = job.lost();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let _ = tx.send(work(job));
        });
        self.waiting = Some(Waiting { seq, rx, lost });
    }

    /// The answer and its request's number, once it has come.
    pub fn poll(&mut self) -> Option<(u64, Answer)> {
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

    /// Stops waiting; the job's answer, when it comes, goes nowhere.
    pub fn cancel(&mut self) {
        self.waiting = None;
    }

    pub fn is_waiting(&self) -> bool {
        self.waiting.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn wait(worker: &mut DiffWorker) -> Option<(u64, Answer)> {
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

    fn patch_job() -> Request {
        Request {
            seq: 7,
            job: Job::Patch { checkout: "D:/x".into(), scope: Scope::Since("abc".into()), file: "a.rs".into() },
        }
    }

    #[test]
    fn an_answer_comes_back_with_its_number() {
        let mut worker = DiffWorker::default();
        assert!(worker.poll().is_none(), "nothing asked");
        worker.start_with(patch_job(), |_| Answer::Patch(Ok("+x".into())));
        assert!(worker.is_waiting());
        assert_eq!(wait(&mut worker), Some((7, Answer::Patch(Ok("+x".into())))));
        assert!(!worker.is_waiting());
    }

    #[test]
    fn a_job_that_dies_still_answers() {
        let mut worker = DiffWorker::default();
        worker.start_with(patch_job(), |_| panic!("git fell over"));
        assert_eq!(wait(&mut worker), Some((7, Answer::Patch(Err("git ended without an answer".into())))));
    }

    #[test]
    fn a_cancelled_job_answers_nothing() {
        let mut worker = DiffWorker::default();
        worker.start_with(patch_job(), |_| Answer::Patch(Ok(String::new())));
        worker.cancel();
        assert!(!worker.is_waiting());
        assert!(worker.poll().is_none());
    }

    #[test]
    fn problems_read_plainly() {
        let msg = Problem::NotARepo.message(Path::new("D:/notes"));
        assert!(msg.starts_with("D:/notes is not a git repository"), "{msg}");
        assert!(Problem::NoBase.message(Path::new("x")).contains("no main or master"));
    }
}
