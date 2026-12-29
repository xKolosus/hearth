//! Running `git` in a repository: no console window on Windows, stdout as text, stderr in the error, and never for longer
//! than its [`Limit`]: a git that hangs (a network drive, a lock, a hook that asks something) would hang its caller too.

use super::guard::{guard, shown_plainly};
use crate::os::output_capped;
use std::path::Path;
use std::process::{Command, Output};
use std::time::Duration;

/// How long a git command that only looks may take.
const LOOK: Duration = Duration::from_secs(60);
/// The same for all others. Ended half way they leave something behind, and a hook may run the project's checks.
const WRITE: Duration = Duration::from_secs(600);

/// Variables for one git command.
pub(super) type Env = Vec<(&'static str, String)>;

/// Why a git command gave no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Fail {
    /// It said so itself, or could not be started.
    Said(String),
    /// Hearth stopped it. What it was asked is not known, and what it was doing may be half done.
    TimedOut(String),
}

impl From<Fail> for String {
    fn from(fail: Fail) -> String {
        match fail {
            Fail::Said(why) | Fail::TimedOut(why) => why,
        }
    }
}

/// How long the git command with these arguments may take.
pub(super) fn cap_for(args: &[&str]) -> Duration {
    match args {
        ["status" | "diff" | "log" | "show" | "rev-parse" | "rev-list" | "merge-base" | "ls-files" | "ls-tree" | "for-each-ref" | "check-ignore" | "symbolic-ref", ..] => LOOK,
        ["config", how, ..] if how.starts_with("--get") => LOOK,
        ["worktree", "list", ..] => LOOK,
        _ => WRITE,
    }
}

/// What a guarded git command may take, and its name for when it takes longer.
#[derive(Debug)]
#[must_use]
pub(crate) struct Limit {
    name: String,
    cap: Duration,
}

impl Limit {
    pub(super) fn of(args: &[&str]) -> Limit {
        let name = args.first().copied().unwrap_or_default();
        #[cfg(test)]
        let cap = tests::cap_set_for(name).unwrap_or_else(|| cap_for(args));
        #[cfg(not(test))]
        let cap = cap_for(args);
        Limit { name: name.to_string(), cap }
    }

    /// Runs `cmd`, without a window. All that it said, whatever its exit code.
    pub(crate) fn output(&self, cmd: &mut Command, input: Option<&[u8]>) -> Result<Output, Fail> {
        match output_capped(cmd, input.map(<[u8]>::to_vec), self.cap) {
            Ok(Some(out)) => Ok(out),
            Ok(None) => {
                let long = if self.cap > LOOK { "10 minutes" } else { "a minute" };
                Err(Fail::TimedOut(format!("git {} took longer than {long}, so Hearth stopped it.", self.name)))
            }
            Err(e) => Err(Fail::Said(format!("run git: {e}"))),
        }
    }
}

/// `git -C <repo> <args>`; the trimmed stdout, or git's own message when it fails.
pub fn git(repo: &Path, args: &[&str]) -> Result<String, String> {
    git_with(repo, args, &Env::new(), None)
}

/// [`git`] with variables of its own, and text on its input.
pub(super) fn git_with(repo: &Path, args: &[&str], env: &[(&'static str, String)], input: Option<&str>) -> Result<String, String> {
    try_git(repo, args, env, input).map_err(String::from)
}

/// [`git_with`] for who must know whether git said no or was stopped.
pub(super) fn try_git(repo: &Path, args: &[&str], env: &[(&'static str, String)], input: Option<&str>) -> Result<String, Fail> {
    let out = run(repo, args, env, input)?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        let err = said(repo, &err);
        Err(Fail::Said(format!("git {}: {}", args.first().copied().unwrap_or(""), if err.is_empty() { out.status.to_string() } else { err })))
    }
}

/// git's words for a failure, fit to show. In a folder without a repository some commands print their whole manual.
fn said(repo: &Path, err: &str) -> String {
    if err.contains("ot a git repository") {
        return format!("{} is not a git repository.", repo.display());
    }
    let manual = err.find("\nusage: ").unwrap_or(err.len());
    err[..manual].trim().to_string()
}

/// All that git said, for a command whose exit code is an answer.
pub(super) fn git_output(repo: &Path, args: &[&str], env: &[(&'static str, String)], input: Option<&str>) -> Result<Output, String> {
    run(repo, args, env, input).map_err(String::from)
}

fn run(repo: &Path, args: &[&str], env: &[(&'static str, String)], input: Option<&str>) -> Result<Output, Fail> {
    let mut cmd = Command::new("git");
    let limit = guard(&mut cmd, &["-C".as_ref(), repo.as_os_str()], args)?;
    cmd.arg("-C").arg(repo).args(shown_plainly(args)).envs(env.iter().map(|(k, v)| (*k, v)));
    limit.output(&mut cmd, input.map(str::as_bytes))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::cell::Cell;

    thread_local! {
        static CAP: Cell<Option<(&'static str, Duration)>> = const { Cell::new(None) };
    }

    pub(super) fn cap_set_for(command: &str) -> Option<Duration> {
        CAP.get().filter(|(which, _)| *which == command).map(|(_, cap)| cap)
    }

    /// Runs `body` with another time for each git `command` that this thread starts. With none at all it always runs out.
    pub(crate) fn with_cap<T>(command: &'static str, cap: Duration, body: impl FnOnce() -> T) -> T {
        struct Back;
        impl Drop for Back {
            fn drop(&mut self) {
                CAP.set(None);
            }
        }
        CAP.set(Some((command, cap)));
        let _back = Back;
        body()
    }

    #[test]
    fn a_look_gets_a_minute_and_what_writes_gets_ten() {
        for look in [
            &["status", "--porcelain"][..],
            &["diff", "HEAD"],
            &["log", "-1"],
            &["show", "HEAD"],
            &["rev-parse", "HEAD"],
            &["rev-list", "--count", "HEAD"],
            &["merge-base", "main", "HEAD"],
            &["ls-files"],
            &["ls-tree", "HEAD"],
            &["for-each-ref"],
            &["check-ignore", "--stdin"],
            &["symbolic-ref", "HEAD"],
            &["config", "--get", "user.name"],
            &["config", "--get-regexp", "x"],
            &["worktree", "list", "--porcelain"],
        ] {
            assert_eq!(cap_for(look), LOOK, "{look:?}");
        }
        for write in [
            &["commit", "-m", "x"][..],
            &["merge", "work"],
            &["merge-tree", "--write-tree"],
            &["add", "-A"],
            &["checkout", "--", "a"],
            &["config", "user.name", "--get"],
            &["config"],
            &["worktree", "add", "x"],
            &["worktree", "remove", "list"],
            &["update-index"],
            &[],
        ] {
            assert_eq!(cap_for(write), WRITE, "{write:?}");
        }
    }

    #[test]
    fn a_git_that_was_stopped_is_told_from_one_that_said_no() {
        let tmp = tempfile::tempdir().unwrap();
        git(tmp.path(), &["init", "-q"]).unwrap();
        let ask = |args: &[&str]| try_git(tmp.path(), args, &[], None);
        assert!(matches!(ask(&["rev-parse", "--verify", "no-such"]), Err(Fail::Said(_))));
        let stopped = with_cap("rev-parse", Duration::ZERO, || ask(&["rev-parse", "--git-dir"]));
        assert_eq!(stopped, Err(Fail::TimedOut("git rev-parse took longer than a minute, so Hearth stopped it.".into())));
        assert!(ask(&["rev-parse", "--git-dir"]).is_ok());
    }

    #[test]
    fn a_folder_without_git_gets_one_plain_sentence() {
        let tmp = tempfile::tempdir().unwrap();
        for args in [&["diff", "HEAD"][..], &["status", "--porcelain"], &["worktree", "list"]] {
            let err = git(tmp.path(), args).unwrap_err();
            assert_eq!(err, format!("git {}: {} is not a git repository.", args[0], tmp.path().display()));
        }
    }
}
