//! Running `git` in a repository: no console window on Windows, stdout as text, stderr in the error.

use super::guard::{guard, shown_plainly};
use crate::model::hide_console_window;
use std::path::Path;
use std::io::Write;
use std::process::{Command, Output, Stdio};

/// Variables for one git command.
pub(super) type Env = Vec<(&'static str, String)>;

/// `git -C <repo> <args>`; the trimmed stdout, or git's own message when it fails.
pub fn git(repo: &Path, args: &[&str]) -> Result<String, String> {
    git_with(repo, args, &Env::new(), None)
}

/// [`git`] with variables of its own, and text on its input.
pub(super) fn git_with(repo: &Path, args: &[&str], env: &[(&'static str, String)], input: Option<&str>) -> Result<String, String> {
    let out = git_output(repo, args, env, input)?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        let err = said(repo, &err);
        Err(format!("git {}: {}", args.first().copied().unwrap_or(""), if err.is_empty() { out.status.to_string() } else { err }))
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
    let mut cmd = Command::new("git");
    guard(&mut cmd, &["-C".as_ref(), repo.as_os_str()], args)?;
    cmd.arg("-C").arg(repo).args(shown_plainly(args)).envs(env.iter().map(|(k, v)| (*k, v)));
    hide_console_window(&mut cmd);
    let Some(input) = input else { return cmd.output().map_err(|e| format!("run git: {e}")) };
    let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("run git: {e}"))?;
    let mut pipe = child.stdin.take();
    // On its own thread: git may write before it has read everything.
    std::thread::scope(|threads| {
        threads.spawn(move || pipe.take().map(|mut p| p.write_all(input.as_bytes())));
        child.wait_with_output().map_err(|e| format!("run git: {e}"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_without_git_gets_one_plain_sentence() {
        let tmp = tempfile::tempdir().unwrap();
        for args in [&["diff", "HEAD"][..], &["status", "--porcelain"], &["worktree", "list"]] {
            let err = git(tmp.path(), args).unwrap_err();
            assert_eq!(err, format!("git {}: {} is not a git repository.", args[0], tmp.path().display()));
        }
    }
}
