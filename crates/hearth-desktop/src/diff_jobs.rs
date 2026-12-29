//! The git work behind the diff panel. git can take a while on a big repository, so each job runs on its own
//! thread and its answer is taken in by polling, like agy's model list. Only the latest job matters: starting one
//! drops the wait for the one before.

use hearth_core::git::{
    commit_files, commit_patch, default_branch, git, head_at, is_sensitive_file, leave_out_older, look_at_revert, oldest_note, revert_file, session_changes,
    session_patch, turn_files, turn_patch, undo_revert, FileChange, Reverted, SessionChanges, Unsaved,
};
use crate::turn_log::TurnTrees;
use chrono::{DateTime, Local, Utc};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

/// A session of many days on main has changed hundreds of files, and git takes long to read them from a cold disk: at first
/// only its last day is read.
const LAST_DAY_HOURS: i64 = 24;
const LAST_DAY: &str = "the last 24 hours";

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
    /// The base, every changed file and the commits of the session that began at `begun`. Unless `full_session`, a session of
    /// more than a day on main is read for its last day only.
    Changes { checkout: PathBuf, begun: Option<DateTime<Utc>>, full_session: bool },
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
    /// Only the last day was read, and the session has commits from before it.
    pub narrowed: bool,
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
    /// The patch was not read: the file may hold keys or passwords, and a window can be shared or photographed.
    Hidden,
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
        Job::Changes { checkout, begun, full_session } => Answer::Changes(load_changes(&checkout, begun, full_session)),
        Job::CommitFiles { checkout, sha } => Answer::CommitFiles(commit_files(&checkout, &sha)),
        Job::TurnFiles { checkout, turn } => Answer::CommitFiles(turn_files(&checkout, &turn.store, &turn.before, &turn.after)),
        // The rule of Files and of the phone, whatever the patch is of.
        Job::Patch { file, .. } if is_sensitive_file(&file.to_string_lossy()) => Answer::Hidden,
        Job::Patch { checkout, scope, file } => Answer::Patch(match scope {
            Scope::Since(fork_point) => session_patch(&checkout, &fork_point, Some(file.as_path())),
            Scope::Commit(sha) => commit_patch(&checkout, &sha, Some(file.as_path())),
            Scope::Turn(t) => turn_patch(&checkout, &t.store, &t.before, &t.after, &file),
        }),
    }
}

fn load_changes(checkout: &Path, begun: Option<DateTime<Utc>>, full_session: bool) -> Result<Loaded, Problem> {
    load_changes_at(checkout, begun, full_session, Utc::now())
}

fn load_changes_at(checkout: &Path, begun: Option<DateTime<Utc>>, full_session: bool, now: DateTime<Utc>) -> Result<Loaded, Problem> {
    // Two answers from one git. In a repository without a commit it gives neither, so then the folder is asked about alone.
    let head = match git(checkout, &["rev-parse", "--is-inside-work-tree", "HEAD"]) {
        Ok(said) => said.lines().last().map(str::to_string),
        // A folder git does not know (or one that is gone) is said plainly, not as git's error.
        Err(_) if git(checkout, &["rev-parse", "--is-inside-work-tree"]).is_err() => return Err(Problem::NotARepo),
        Err(_) => None,
    };
    let base = default_branch(checkout).ok_or(Problem::NoBase)?;
    let fork = |with: &str| git(checkout, &["merge-base", with, "HEAD"]).ok();
    // A branch whose history was written anew shares no commit with the base: then the session's own start is all there is.
    let left_base = fork(&base);
    // At work on the base itself, or its commits are in the base by now: what came since the session began says more.
    let has_no_commits = left_base.is_none() || left_base == head;
    let start = begun.filter(|_| has_no_commits).and_then(|b| Some((b, head_at(checkout, b)?)));
    let last_day = match &start {
        Some((begun, start)) if !full_session => a_day_ago(checkout, *begun, start, now),
        _ => None,
    };
    let since = match start {
        Some((begun, start)) => match session_changes(checkout, last_day.as_deref().unwrap_or(&start)) {
            Ok(changes) => Some((begun, changes)),
            // Its start is in another history; any other failure is told.
            Err(why) if fork(&start).is_some() => return Err(Problem::Git(why)),
            Err(_) => None,
        },
        None => None,
    };
    let (base, mut changes) = match since {
        Some((_, changes)) if last_day.is_some() => (LAST_DAY.into(), changes),
        Some((begun, changes)) => {
            // The session may be older than what git remembers of this folder.
            let (what, at) = match oldest_note(checkout).filter(|oldest| *oldest > begun) {
                Some(oldest) => ("the oldest state git remembers here", oldest),
                None => ("the start of this session", begun),
            };
            (format!("{what} ({})", at.with_timezone(&Local).format("%d %b %H:%M")), changes)
        }
        None => {
            let changes = session_changes(checkout, if left_base.is_some() { &base } else { "HEAD" }).map_err(Problem::Git)?;
            (if left_base.is_some() { base } else { "the last commit".into() }, changes)
        }
    };
    // From the session's own start in the last day too: what it wrote before that and never saved in git is still its work.
    if let Some(begun) = begun {
        leave_out_older(checkout, &mut changes, begun).map_err(Problem::Git)?;
    }
    Ok(Loaded { base, changes, narrowed: last_day.is_some() })
}

/// The commit from which the last day of a longer session is read, or `None` when that spares git nothing. Told by where the
/// history of now left each of the two: a day ago the folder may have stood on an old branch, which would show more, not less.
fn a_day_ago(checkout: &Path, begun: DateTime<Utc>, start: &str, now: DateTime<Utc>) -> Option<String> {
    let day = chrono::Duration::hours(LAST_DAY_HOURS);
    if now - begun <= day {
        return None;
    }
    let recent = head_at(checkout, now - day).filter(|recent| recent != start)?;
    let fork = |with: &str| git(checkout, &["merge-base", with, "HEAD"]).ok();
    let (from_start, from_recent) = (fork(start)?, fork(&recent)?);
    let later = from_start != from_recent && git(checkout, &["merge-base", "--is-ancestor", &from_start, &from_recent]).is_ok();
    later.then_some(from_recent)
}

/// Taking a file back to its last commit. Apart from [`Job`]: another file being chosen must not lose its answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RevertJob {
    Look { checkout: PathBuf, file: PathBuf },
    Go { checkout: PathBuf, file: PathBuf },
    Undo(Reverted),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RevertAnswer {
    /// It would throw this away.
    Looked { file: PathBuf, unsaved: Unsaved },
    Went(Reverted),
    Undone { file: PathBuf },
    Refused(String),
}

pub fn run_revert(job: RevertJob) -> RevertAnswer {
    let done = match job {
        RevertJob::Look { checkout, file } => look_at_revert(&checkout, &file).map(|unsaved| RevertAnswer::Looked { file, unsaved }),
        RevertJob::Go { checkout, file } => revert_file(&checkout, &file).map(RevertAnswer::Went),
        RevertJob::Undo(done) => undo_revert(&done).map(|()| RevertAnswer::Undone { file: done.file }),
    };
    done.unwrap_or_else(RevertAnswer::Refused)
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

    /// The panel had shown only git's own error.
    #[test]
    fn a_branch_that_shares_no_commit_with_main_still_shows_its_changes() {
        let repo = std::env::temp_dir().join(format!("hearth-diff-apart-{}", std::process::id()));
        std::fs::create_dir_all(&repo).unwrap();
        let start = 1_700_000_000;
        let g = |at: i64, args: &[&str]| {
            let mut cmd = std::process::Command::new("git");
            cmd.arg("-C").arg(&repo).args(["-c", "user.name=t", "-c", "user.email=t@t"]).args(args);
            let done = cmd.env("GIT_COMMITTER_DATE", format!("{at} +0000")).output().unwrap();
            assert!(done.status.success(), "{args:?}: {}", String::from_utf8_lossy(&done.stderr));
        };
        g(start, &["init", "-q", "-b", "main"]);
        g(start, &["commit", "-q", "--allow-empty", "-m", "old history"]);
        g(start, &["checkout", "-q", "--orphan", "anew"]);
        for (n, name) in ["before", "after"].into_iter().enumerate() {
            std::fs::write(repo.join(format!("{name}.txt")), "x\n").unwrap();
            g(start, &["add", "."]);
            g(start + 100 + n as i64 * 3600, &["commit", "-q", "-m", name]);
        }
        std::fs::write(repo.join("not yet.txt"), "x\n").unwrap();
        let begun = load_changes(&repo, DateTime::from_timestamp(start + 1800, 0), true);
        let unknown = load_changes(&repo, None, true);
        // The session itself wrote the history anew: its start is in no history either.
        g(start + 9000, &["checkout", "-q", "--orphan", "anew-again"]);
        g(start + 9000, &["commit", "-q", "-m", "all in one"]);
        let rewritten = load_changes(&repo, DateTime::from_timestamp(start + 1800, 0), true);
        let _ = std::fs::remove_dir_all(&repo);
        let files = |l: &Loaded| l.changes.files.iter().map(|f| f.path.display().to_string()).collect::<Vec<_>>();
        let (begun, unknown, rewritten) = (begun.unwrap(), unknown.unwrap(), rewritten.unwrap());
        assert_eq!((rewritten.base.as_str(), files(&rewritten)), ("the last commit", vec!["not yet.txt".to_string()]));
        assert_eq!(files(&begun), ["after.txt", "not yet.txt"]);
        assert!(begun.base.starts_with("the start of this session ("), "{}", begun.base);
        assert_eq!((unknown.base.as_str(), files(&unknown)), ("the last commit", vec!["not yet.txt".to_string()]));
    }

    #[test]
    fn a_session_on_main_shows_what_came_since_it_began() {
        let repo = std::env::temp_dir().join(format!("hearth-diff-since-{}", std::process::id()));
        std::fs::create_dir_all(&repo).unwrap();
        // git dates a commit, and its own note of it, by this variable.
        let g = |at: i64, args: &[&str]| {
            let mut cmd = std::process::Command::new("git");
            cmd.arg("-C").arg(&repo).args(["-c", "user.name=t", "-c", "user.email=t@t"]).args(args);
            let done = cmd.env("GIT_COMMITTER_DATE", format!("{at} +0000")).output().unwrap();
            assert!(done.status.success(), "{args:?}: {}", String::from_utf8_lossy(&done.stderr));
        };
        let start = 1_700_000_000;
        g(start, &["init", "-q", "-b", "main"]);
        for (n, name) in ["before", "after", "later"].into_iter().enumerate() {
            std::fs::write(repo.join(format!("{name}.txt")), "x\n").unwrap();
            g(start, &["add", "."]);
            g(start + n as i64 * 3600, &["commit", "-q", "-m", name]);
        }
        std::fs::write(repo.join("not yet.txt"), "x\n").unwrap();
        let load = |begun: Option<i64>| load_changes(&repo, begun.and_then(|b| DateTime::from_timestamp(b, 0)), true).unwrap();
        let (unknown, begun, older) = (load(None), load(Some(start + 1800)), load(Some(start - 86_400)));
        g(start + 9000, &["checkout", "-q", "-b", "work"]);
        g(start + 9000, &["commit", "-q", "--allow-empty", "-m", "on the branch"]);
        let on_a_branch = load(Some(start + 1800));
        let _ = std::fs::remove_dir_all(&repo);

        let files = |l: &Loaded| l.changes.files.iter().map(|f| f.path.display().to_string()).collect::<Vec<_>>();
        let commits = |l: &Loaded| l.changes.commits.iter().map(|c| c.subject.clone()).collect::<Vec<_>>();
        assert_eq!((unknown.base.as_str(), files(&unknown)), ("main", vec!["not yet.txt".to_string()]));
        assert!(begun.base.starts_with("the start of this session ("), "{}", begun.base);
        assert_eq!(files(&begun), ["after.txt", "later.txt", "not yet.txt"]);
        assert!(older.base.starts_with("the oldest state git remembers here ("), "{}", older.base);
        assert_eq!(commits(&begun), ["later", "after"]);
        assert_eq!((on_a_branch.base.as_str(), commits(&on_a_branch)), ("main", vec!["on the branch".to_string()]));
    }

    #[test]
    fn a_session_on_main_is_compared_with_its_start_and_nothing_else() {
        let repo = std::env::temp_dir().join(format!("hearth-diff-once-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&repo);
        std::fs::create_dir_all(&repo).unwrap();
        let start = 1_700_000_000;
        let g = |at: i64, args: &[&str]| {
            let mut cmd = std::process::Command::new("git");
            cmd.arg("-C").arg(&repo).args(["-c", "user.name=t", "-c", "user.email=t@t"]).args(args);
            let done = cmd.env("GIT_COMMITTER_DATE", format!("{at} +0000")).output().unwrap();
            assert!(done.status.success(), "{args:?}: {}", String::from_utf8_lossy(&done.stderr));
            String::from_utf8_lossy(&done.stdout).trim().to_string()
        };
        let load = |begun: Option<i64>| load_changes(&repo, begun.and_then(|b| DateTime::from_timestamp(b, 0)), true);
        let not_a_repo = load(Some(start));
        g(start, &["init", "-q", "-b", "main"]);
        let no_commit_yet = load(Some(start));
        std::fs::write(repo.join("a.txt"), "one\n").unwrap();
        g(start, &["add", "."]);
        g(start, &["commit", "-q", "-m", "before"]);
        let first = g(start, &["rev-parse", "HEAD"]);
        std::fs::write(repo.join("a.txt"), "one\ntwo\n").unwrap();
        let unsaved = load(Some(start + 1800));
        let unsaved_so_far = session_changes(&repo, &first);
        g(start + 3600, &["commit", "-q", "-am", "after"]);
        std::fs::write(repo.join("new.txt"), "x\n").unwrap();
        let committed = load(Some(start + 1800));
        let committed_so_far = session_changes(&repo, &first);
        // A branch whose work is in main by now, and main went on.
        g(start + 3600, &["checkout", "-q", "-b", "work"]);
        g(start + 3600, &["checkout", "-q", "main"]);
        g(start + 7200, &["commit", "-q", "--allow-empty", "-m", "main goes on"]);
        g(start + 7200, &["checkout", "-q", "work"]);
        let brought_in = load(Some(start + 1800));
        let begun_unknown = load(None);
        let _ = std::fs::remove_dir_all(&repo);

        assert_eq!(not_a_repo, Err(Problem::NotARepo));
        assert_eq!(no_commit_yet, Err(Problem::NoBase));
        for (got, expected) in [(unsaved, &unsaved_so_far), (committed, &committed_so_far), (brought_in, &committed_so_far)] {
            let got = got.unwrap();
            assert!(got.base.starts_with("the start of this session ("), "{}", got.base);
            assert_eq!((&got.changes, &got.changes.fork_point), (expected.as_ref().unwrap(), &first));
        }
        let unknown = begun_unknown.unwrap();
        assert_eq!((unknown.base.as_str(), unknown.changes.commits.len(), unknown.changes.files.len()), ("main", 0, 1));
    }

    const HOUR: i64 = 3600;
    const START: i64 = 1_700_000_000;

    /// A repository on main whose "before", "day one" and "day two" were committed 0, 1 and 30 hours after [`START`].
    fn three_days(name: &str) -> (PathBuf, impl Fn(i64, &[&str])) {
        let repo = std::env::temp_dir().join(format!("hearth-diff-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&repo);
        std::fs::create_dir_all(&repo).unwrap();
        let at = repo.clone();
        let g = move |hours: i64, args: &[&str]| {
            let mut cmd = std::process::Command::new("git");
            cmd.arg("-C").arg(&at).args(["-c", "user.name=t", "-c", "user.email=t@t"]).args(args);
            let done = cmd.env("GIT_COMMITTER_DATE", format!("{} +0000", START + hours * HOUR)).output().unwrap();
            assert!(done.status.success(), "{args:?}: {}", String::from_utf8_lossy(&done.stderr));
        };
        g(0, &["init", "-q", "-b", "main"]);
        for (hours, name) in [(0, "before"), (1, "day one"), (30, "day two")] {
            // The folder stood on an old branch for a while, a day before the 50th hour.
            if hours == 30 {
                g(25, &["checkout", "-q", "-b", "old", "HEAD~1"]);
                g(27, &["checkout", "-q", "main"]);
            }
            std::fs::write(repo.join(format!("{name}.txt")), "x\n").unwrap();
            g(hours, &["add", "."]);
            g(hours, &["commit", "-q", "-m", name]);
        }
        std::fs::write(repo.join("not yet.txt"), "x\n").unwrap();
        (repo, g)
    }

    /// What is read at `now` of a session that began at `begun`, both in minutes after [`START`].
    fn read(repo: &Path, begun: i64, now: i64, full_session: bool) -> Loaded {
        let at = |minutes: i64| DateTime::from_timestamp(START + minutes * 60, 0).unwrap();
        load_changes_at(repo, Some(at(begun)), full_session, at(now)).unwrap()
    }

    fn names(l: &Loaded) -> Vec<String> {
        l.changes.files.iter().map(|f| f.path.display().to_string()).collect()
    }

    /// Hundreds of files of a session three days old took git 10 to 20 seconds on a cold disk.
    #[test]
    fn a_session_of_days_on_main_is_read_for_its_last_day_until_all_of_it_is_asked_for() {
        let (repo, g) = three_days("days");
        // A day before the 52nd hour is the 28th: back on main, at "day one".
        let last_day = read(&repo, 30, 52 * 60, false);
        let full = read(&repo, 30, 52 * 60, true);
        let within_a_day = read(&repo, 30, 24 * 60, false);
        // Begun at the 28th hour: a day before the 53rd it had saved nothing yet.
        let nothing_older = read(&repo, 28 * 60, 53 * 60, false);
        g(51, &["checkout", "-q", "-b", "work"]);
        g(51, &["commit", "-q", "--allow-empty", "-m", "on the branch"]);
        let on_a_branch = read(&repo, 30, 52 * 60, false);
        let _ = std::fs::remove_dir_all(&repo);

        assert_eq!((last_day.base.as_str(), last_day.narrowed), ("the last 24 hours", true));
        assert_eq!(names(&last_day), ["day two.txt", "not yet.txt"]);
        assert_eq!(last_day.changes.commits.iter().map(|c| c.subject.as_str()).collect::<Vec<_>>(), ["day two"]);
        for whole in [&full, &within_a_day] {
            assert!(!whole.narrowed && whole.base.starts_with("the start of this session ("), "{}", whole.base);
            assert_eq!(names(whole), ["day one.txt", "day two.txt", "not yet.txt"]);
        }
        assert!(!nothing_older.narrowed && nothing_older.base.starts_with("the start of this session ("), "{}", nothing_older.base);
        assert_eq!(names(&nothing_older), ["day two.txt", "not yet.txt"]);
        assert_eq!((on_a_branch.base.as_str(), on_a_branch.narrowed), ("main", false));
    }

    #[test]
    fn a_day_ago_on_an_old_branch_does_not_show_more_than_the_session_did() {
        let (repo, _) = three_days("old-branch");
        // A day before the 50th hour is the 26th: on the old branch, which left main before the session began.
        let read = read(&repo, 2 * 60, 50 * 60, false);
        let _ = std::fs::remove_dir_all(&repo);
        assert!(!read.narrowed && read.base.starts_with("the start of this session ("), "{}", read.base);
        assert_eq!(names(&read), ["day two.txt", "not yet.txt"]);
    }

    #[cfg(windows)]
    #[test]
    fn what_a_session_wrote_before_its_last_day_and_never_saved_is_still_shown() {
        use std::os::windows::fs::FileTimesExt;
        let (repo, _) = three_days("unsaved");
        let hour_two = std::time::UNIX_EPOCH + Duration::from_secs((START + 2 * HOUR) as u64);
        let written = std::fs::FileTimes::new().set_created(hour_two).set_modified(hour_two);
        std::fs::File::options().write(true).open(repo.join("not yet.txt")).unwrap().set_times(written).unwrap();
        let read = read(&repo, 30, 52 * 60, false);
        let _ = std::fs::remove_dir_all(&repo);
        assert!(read.narrowed);
        assert_eq!(names(&read), ["day two.txt", "not yet.txt"]);
    }

    #[test]
    fn what_lay_there_before_the_session_is_not_its_work() {
        let repo = std::env::temp_dir().join(format!("hearth-diff-older-{}", std::process::id()));
        std::fs::create_dir_all(repo.join("moved")).unwrap();
        let g = |args: &[&str]| git(&repo, &[&["-c", "user.name=t", "-c", "user.email=t@t"], args].concat()).unwrap();
        let write = |name: &str, text: &str| std::fs::write(repo.join(name), text).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]).unwrap();
        ["edited.txt", "saved.txt", "goes.txt"].iter().for_each(|f| write(f, &format!("{f}\n")));
        g(&["add", "."]);
        g(&["commit", "-q", "-m", "first"]);
        // The person's own, from before.
        ["edited.txt", "saved.txt", "note.txt", "grows.txt"].iter().for_each(|f| write(f, "mine\n"));
        std::thread::sleep(Duration::from_millis(1_100));
        let begun = Utc::now();
        std::thread::sleep(Duration::from_millis(1_100));
        write("grows.txt", "mine\nand its\n");
        write("new.txt", "its\n");
        std::fs::rename(repo.join("goes.txt"), repo.join("moved/goes.txt")).unwrap();
        g(&["commit", "-q", "-m", "it saves what was there", "--", "saved.txt"]);
        let loaded = load_changes(&repo, Some(begun), false);
        let _ = std::fs::remove_dir_all(&repo);
        let files: Vec<_> = loaded.unwrap().changes.files.iter().map(|f| f.path.display().to_string()).collect();
        assert_eq!(files, ["goes.txt", "grows.txt", "moved/goes.txt", "new.txt", "saved.txt"]);
    }

    #[test]
    fn the_patch_of_a_file_that_may_hold_secrets_is_never_read() {
        let repo = std::env::temp_dir().join(format!("hearth-diff-secrets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&repo);
        std::fs::create_dir_all(repo.join("sub")).unwrap();
        let g = |args: &[&str]| git(&repo, &[&["-c", "user.name=t", "-c", "user.email=t@t"][..], args].concat()).unwrap();
        g(&["init", "-q", "-b", "main"]);
        let secret = [".env", "sub/.env.local", "server.key", "sub/cert.pem", "serve.json"];
        let write = |text: &str| secret.iter().chain(&["plain.txt"]).for_each(|f| std::fs::write(repo.join(f), text).unwrap());
        for text in ["made-up-one\n", "made-up-two\n"] {
            write(text);
            g(&["add", "."]);
            g(&["commit", "-q", "-m", "a turn"]);
        }
        write("made-up-three\n");
        let sha = g(&["rev-parse", "HEAD"]).trim().to_string();
        let patch = |scope: &Scope, file: &str| run(Job::Patch { checkout: repo.clone(), scope: scope.clone(), file: file.into() });
        let scopes = [Scope::Since(sha.clone()), Scope::Commit(sha)];
        let hidden: Vec<Answer> = scopes.iter().flat_map(|s| secret.iter().map(|f| patch(s, f)).collect::<Vec<_>>()).collect();
        let plain: Vec<Answer> = scopes.iter().map(|s| patch(s, "plain.txt")).collect();
        let _ = std::fs::remove_dir_all(&repo);
        assert!(hidden.len() == 10 && hidden.iter().all(|a| *a == Answer::Hidden), "{hidden:?}");
        assert!(plain.iter().all(|a| matches!(a, Answer::Patch(Ok(text)) if text.contains("made-up"))), "{plain:?}");
    }

    #[test]
    fn problems_read_plainly() {
        let msg = Problem::NotARepo.message(Path::new("D:/notes"));
        assert!(msg.starts_with("D:/notes is not a git repository"), "{msg}");
        assert!(Problem::NoBase.message(Path::new("x")).contains("no main or master"));
    }
}
