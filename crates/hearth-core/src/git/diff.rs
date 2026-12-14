//! What a session changed, for a diff panel like T3 Code's: every file against where the session's branch left its
//! base (committed and uncommitted work together), and the commits it made, newest first, so a panel can show the
//! changes turn by turn.

use super::run::git;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChange {
    pub path: PathBuf,
    /// `None` for a binary file.
    pub added: Option<u32>,
    pub removed: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    pub sha: String,
    pub subject: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionChanges {
    /// Where the branch left `base`.
    pub fork_point: String,
    pub files: Vec<FileChange>,
    pub commits: Vec<Commit>,
}

/// The changes in the checkout at `worktree` since it left `base` (a branch such as `main`).
pub fn session_changes(worktree: &Path, base: &str) -> Result<SessionChanges, String> {
    let fork_point = git(worktree, &["merge-base", base, "HEAD"])?;
    let files = parse_numstat(&git(worktree, &["diff", "--numstat", "-z", &fork_point])?);
    let range = format!("{fork_point}..HEAD");
    let commits = parse_log(&git(worktree, &["log", "--format=%H%x1f%s", &range])?);
    Ok(SessionChanges { fork_point, files, commits })
}

/// The full patch of one file (or of everything when `file` is `None`) since `fork_point`, for showing.
pub fn session_patch(worktree: &Path, fork_point: &str, file: Option<&Path>) -> Result<String, String> {
    let shown = file.map(|f| f.to_string_lossy().into_owned());
    let mut args = vec!["diff", fork_point];
    if let Some(f) = shown.as_deref() {
        args.extend(["--", f]);
    }
    git(worktree, &args)
}

/// The files one commit (one of the session's turns) changed against its parent, for a per-turn filter.
pub fn commit_files(worktree: &Path, sha: &str) -> Result<Vec<FileChange>, String> {
    let parent = format!("{sha}^");
    Ok(parse_numstat(&git(worktree, &["diff", "--numstat", "-z", &parent, sha])?))
}

/// One commit's patch of `file` (or all of it when `file` is `None`).
pub fn commit_patch(worktree: &Path, sha: &str, file: Option<&Path>) -> Result<String, String> {
    let parent = format!("{sha}^");
    let shown = file.map(|f| f.to_string_lossy().into_owned());
    let mut args = vec!["diff", parent.as_str(), sha];
    if let Some(f) = shown.as_deref() {
        args.extend(["--", f]);
    }
    git(worktree, &args)
}

/// `git diff --numstat -z`: `added\tremoved\tpath\0` per file ("-" for binary). Renames give
/// `added\tremoved\t\0old\0new\0`; the new path is kept.
fn parse_numstat(text: &str) -> Vec<FileChange> {
    let mut out = Vec::new();
    let mut fields = text.split('\0');
    while let Some(head) = fields.next() {
        let mut parts = head.splitn(3, '\t');
        let (Some(a), Some(r), Some(path)) = (parts.next(), parts.next(), parts.next()) else { continue };
        let path = if path.is_empty() {
            let _old = fields.next();
            match fields.next() {
                Some(new) => new.to_string(),
                None => break,
            }
        } else {
            path.to_string()
        };
        out.push(FileChange { path: PathBuf::from(path), added: a.parse().ok(), removed: r.parse().ok() });
    }
    out
}

fn parse_log(text: &str) -> Vec<Commit> {
    text.lines()
        .filter_map(|l| l.split_once('\u{1f}'))
        .map(|(sha, subject)| Commit { sha: sha.to_string(), subject: subject.to_string() })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numstat_lists_files_binaries_and_renames() {
        let text = "3\t1\tsrc/a.rs\0-\t-\tlogo.png\0002\t0\t\0old.rs\0new.rs\0";
        let got = parse_numstat(text);
        assert_eq!(got.len(), 3);
        assert_eq!((got[0].added, got[0].removed), (Some(3), Some(1)));
        assert_eq!((got[1].added, got[1].removed), (None, None));
        assert_eq!(got[2].path, PathBuf::from("new.rs"));
    }

    #[test]
    fn a_sessions_work_is_seen_committed_and_not() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path();
        let g = |args: &[&str]| git(repo, args).unwrap();
        let commit = |msg: &str| g(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-am", msg]);
        g(&["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("a.txt"), "one\n").unwrap();
        g(&["add", "a.txt"]);
        commit("first");
        g(&["switch", "-q", "-c", "hearth/x"]);
        std::fs::write(repo.join("a.txt"), "one\ntwo\n").unwrap();
        commit("turn 1");
        std::fs::write(repo.join("a.txt"), "one\ntwo\nthree\n").unwrap(); // not committed yet

        let changes = session_changes(repo, "main").unwrap();
        assert_eq!(changes.commits.len(), 1);
        assert_eq!(changes.commits[0].subject, "turn 1");
        assert_eq!(changes.files, vec![FileChange { path: "a.txt".into(), added: Some(2), removed: Some(0) }]);
        assert!(session_patch(repo, &changes.fork_point, Some(Path::new("a.txt"))).unwrap().contains("+three"));
    }

    #[test]
    fn each_commit_is_seen_on_its_own() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path();
        let g = |args: &[&str]| git(repo, args).unwrap();
        let commit = |msg: &str| g(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-am", msg]);
        g(&["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("a.txt"), "one\n").unwrap();
        std::fs::write(repo.join("b.txt"), "x\n").unwrap();
        g(&["add", "a.txt", "b.txt"]);
        commit("first");
        g(&["switch", "-q", "-c", "hearth/y"]);
        std::fs::write(repo.join("a.txt"), "one\ntwo\n").unwrap();
        commit("turn 1");
        std::fs::write(repo.join("b.txt"), "y\n").unwrap();
        commit("turn 2");

        let changes = session_changes(repo, "main").unwrap();
        let (turn2, turn1) = (&changes.commits[0], &changes.commits[1]);
        assert_eq!(turn1.subject, "turn 1");
        let files = commit_files(repo, &turn1.sha).unwrap();
        assert_eq!(files, vec![FileChange { path: "a.txt".into(), added: Some(1), removed: Some(0) }]);
        assert_eq!(commit_files(repo, &turn2.sha).unwrap()[0].path, PathBuf::from("b.txt"));
        let patch = commit_patch(repo, &turn2.sha, Some(Path::new("b.txt"))).unwrap();
        assert!(patch.contains("-x") && patch.contains("+y"));
        assert!(commit_patch(repo, &turn2.sha, Some(Path::new("a.txt"))).unwrap().is_empty(), "turn 2 left a.txt alone");
    }
}
