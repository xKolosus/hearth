//! What a session changed, for a diff panel like T3 Code's: every file against where the session's branch left its
//! base (committed and uncommitted work together), and the commits it made, newest first, so a panel can show the
//! changes turn by turn.

use super::run::{git, git_output, git_with};
use chrono::{DateTime, Utc};
use std::collections::HashSet;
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

/// The top of the checkout that `folder` is in, or `folder` itself. git names a changed file from the top but looks for one
/// from the folder it runs in, so a session at work in a subfolder needs the top for both.
pub fn top_of(folder: &Path) -> PathBuf {
    let top = folder.is_dir().then(|| folder.ancestors().find(|f| f.join(".git").exists())).flatten();
    top.unwrap_or(folder).to_path_buf()
}

/// Whether `folder` is in a repository, told without starting git.
pub fn is_in_repo(folder: &Path) -> bool {
    folder.ancestors().any(|f| f.join(".git").exists())
}

/// Files git does not know yet, a new one's lines all added. Past these limits a file is named without its count, and no more
/// are listed: a build's output that nothing ignores would be read whole.
const NEW_FILE_MAX: u64 = 4 * 1024 * 1024;
const NEW_FILES_MAX: usize = 3_000;

fn new_files(top: &Path) -> Result<Vec<FileChange>, String> {
    let listed = git(top, &["ls-files", "--others", "--exclude-standard", "-z"])?;
    // A folder with a repository of its own is listed with a slash at its end.
    let files = listed.split('\0').filter(|f| !f.is_empty() && !f.ends_with('/')).take(NEW_FILES_MAX);
    Ok(files.map(|f| {
        let added = new_lines(&top.join(f));
        FileChange { path: PathBuf::from(f), added, removed: added.map(|_| 0) }
    }).collect())
}

/// The lines of a new file as git counts them; `None` for a binary or a very large one.
fn new_lines(file: &Path) -> Option<u32> {
    let small = std::fs::symlink_metadata(file).is_ok_and(|m| m.is_file() && m.len() <= NEW_FILE_MAX);
    let text = small.then(|| std::fs::read(file).ok()).flatten()?;
    if text.iter().take(8_000).any(|b| *b == 0) {
        return None;
    }
    let ends = text.iter().filter(|b| **b == b'\n').count();
    Some((ends + usize::from(text.last().is_some_and(|b| *b != b'\n'))) as u32)
}

/// The changes in the checkout at `worktree` since it left `base` (a branch such as `main`).
pub fn session_changes(worktree: &Path, base: &str) -> Result<SessionChanges, String> {
    let fork_point = git(worktree, &["merge-base", base, "HEAD"])?;
    let mut files = changed_files(worktree, &[], &[&fork_point])?;
    files.extend(new_files(worktree)?);
    files.sort_by(|a, b| a.path.as_os_str().cmp(b.path.as_os_str()));
    let range = format!("{fork_point}..HEAD");
    let commits = parse_log(&git(worktree, &["log", "--format=%H%x1f%s", &range])?);
    Ok(SessionChanges { fork_point, files, commits })
}

/// The commit that this checkout stood on at `then`, as git itself noted it; the oldest it noted when that is later.
pub fn head_at(worktree: &Path, then: DateTime<Utc>) -> Option<String> {
    let at = format!("HEAD@{{{}}}", then.format("%Y-%m-%d %H:%M:%S +0000"));
    git(worktree, &["rev-parse", "--verify", "--quiet", &at]).ok().filter(|sha| !sha.is_empty())
}

/// When git first noted where this checkout stands; what was before that, it cannot tell.
pub fn oldest_note(worktree: &Path) -> Option<DateTime<Utc>> {
    let notes = git(worktree, &["log", "-g", "--date=unix", "--format=%gd", "HEAD"]).ok()?;
    let secs = notes.lines().last()?.split_once("@{")?.1.trim_end_matches('}').parse().ok()?;
    DateTime::from_timestamp(secs, 0)
}

/// Takes out of `changes` what lay there, unsaved in git, before `begun`: new files and edits that nobody wrote to since.
pub fn leave_out_older(top: &Path, changes: &mut SessionChanges, begun: DateTime<Utc>) -> Result<(), String> {
    let list = |args: &[&str]| git(top, args).map(|t| t.split('\0').filter(|f| !f.is_empty()).map(PathBuf::from).collect::<HashSet<_>>());
    let untouched = |f: &PathBuf| {
        let Ok(meta) = std::fs::symlink_metadata(top.join(f)) else { return false };
        // A copy keeps the time its text was written, but it was made now.
        let made = meta.created().ok().is_some_and(|t| DateTime::<Utc>::from(t) >= begun);
        !made && meta.modified().is_ok_and(|t| DateTime::<Utc>::from(t) < begun)
    };
    let mut new = list(&["ls-files", "--others", "--exclude-standard", "-z"])?;
    new.retain(untouched);
    let moved = moved_here(top, &changes.fork_point, &new)?;
    let edited = list(&["diff", "--name-only", "--diff-filter=AM", "-z", "HEAD"])?;
    let committed = list(&["diff", "--name-only", "-z", &changes.fork_point, "HEAD"])?;
    changes.files.retain(|f| {
        let older = new.contains(&f.path) || (edited.contains(&f.path) && !committed.contains(&f.path) && untouched(&f.path));
        !older || moved.contains(&f.path)
    });
    Ok(())
}

/// Those of `new` that are a file git misses elsewhere: moving a file changes none of its times.
fn moved_here(top: &Path, fork_point: &str, new: &HashSet<PathBuf>) -> Result<HashSet<PathBuf>, String> {
    let gone = git(top, &["diff", "--raw", "--no-abbrev", "--no-renames", "--diff-filter=D", "-z", fork_point])?;
    let gone: HashSet<&str> = gone.split('\0').filter(|f| f.starts_with(':')).filter_map(|f| f.split(' ').nth(2)).collect();
    if gone.is_empty() || new.is_empty() {
        return Ok(HashSet::new());
    }
    let names: String = new.iter().map(|f| format!("{}\n", f.to_string_lossy())).collect();
    let texts = git_with(top, &["hash-object", "--stdin-paths"], &[], Some(&names))?;
    Ok(new.iter().zip(texts.lines()).filter(|(_, text)| gone.contains(text)).map(|(f, _)| f.clone()).collect())
}

/// The full patch of one file (or of everything when `file` is `None`) since `fork_point`, for showing.
pub fn session_patch(worktree: &Path, fork_point: &str, file: Option<&Path>) -> Result<String, String> {
    let patch = shown_patch(worktree, &[], &[fork_point], file)?;
    match file {
        Some(file) if patch.is_empty() => new_file_patch(worktree, file),
        _ => Ok(patch),
    }
}

/// The patch of a file git does not know yet; empty for one it knows.
fn new_file_patch(top: &Path, file: &Path) -> Result<String, String> {
    let name = file.to_string_lossy();
    if git(top, &["ls-files", "--others", "--exclude-standard", "--", &name])?.is_empty() {
        return Ok(String::new());
    }
    // Its exit code says that the two differ, so it is no failure.
    let out = git_output(top, &["diff", "--no-index", "--", "/dev/null", &name], &[], None)?;
    Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
}

/// A line that says a file's line endings changed, as a note of the patch (git's own start the same way).
const ENDINGS_NOTE: &str = "\\ The line endings changed in this file. Below are its other changes.";
const ONLY_ENDINGS_NOTE: &str = "\\ Only the line endings changed in this file.";

/// A file rewritten with other line endings has every line changed for git: here it counts, and shows, what else
/// changed, and says that the endings did.
const IGNORE_ENDINGS: &str = "--ignore-cr-at-eol";

pub(super) fn changed_files(worktree: &Path, env: &[(&'static str, String)], revs: &[&str]) -> Result<Vec<FileChange>, String> {
    let list = |how: &[&str]| git_with(worktree, &[&["diff", "--numstat", "-z"], how, revs].concat(), env, None).map(|t| parse_numstat(&t));
    let mut files = list(&[])?;
    // git leaves out a file of which only the endings changed.
    let real = list(&[IGNORE_ENDINGS])?;
    for f in files.iter_mut().filter(|f| f.added.is_some()) {
        let other = real.iter().find(|r| r.path == f.path);
        (f.added, f.removed) = other.map_or((Some(0), Some(0)), |r| (r.added, r.removed));
    }
    Ok(files)
}

pub(super) fn shown_patch(worktree: &Path, env: &[(&'static str, String)], revs: &[&str], file: Option<&Path>) -> Result<String, String> {
    let named = file.map(|f| f.to_string_lossy().into_owned());
    let of: Vec<&str> = named.iter().flat_map(|f| ["--", f.as_str()]).collect();
    let run = |how: &[&str]| git_with(worktree, &[&["diff"], how, revs, of.as_slice()].concat(), env, None);
    let patch = run(&[IGNORE_ENDINGS])?;
    if file.is_none() || run(&["--numstat"])? == run(&["--numstat", IGNORE_ENDINGS])? {
        return Ok(patch);
    }
    Ok(match patch.contains("\n@@") {
        true => format!("{ENDINGS_NOTE}\n{patch}"),
        false => ONLY_ENDINGS_NOTE.to_string(),
    })
}

/// The files one commit (one of the session's turns) changed against its parent, for a per-turn filter.
pub fn commit_files(worktree: &Path, sha: &str) -> Result<Vec<FileChange>, String> {
    let parent = format!("{sha}^");
    changed_files(worktree, &[], &[&parent, sha])
}

/// One commit's patch of `file` (or all of it when `file` is `None`).
pub fn commit_patch(worktree: &Path, sha: &str, file: Option<&Path>) -> Result<String, String> {
    let parent = format!("{sha}^");
    shown_patch(worktree, &[], &[&parent, sha], file)
}

/// `git diff --numstat -z`: `added\tremoved\tpath\0` per file ("-" for binary). Renames give
/// `added\tremoved\t\0old\0new\0`; the new path is kept.
pub(super) fn parse_numstat(text: &str) -> Vec<FileChange> {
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
    fn changed_line_endings_do_not_hide_the_real_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path();
        let g = |args: &[&str]| git(repo, args).unwrap();
        g(&["init", "-q", "-b", "main"]);
        g(&["config", "core.autocrlf", "false"]);
        for name in ["both.txt", "ends.txt", "plain.txt"] {
            std::fs::write(repo.join(name), "one\ntwo\nthree\n").unwrap();
        }
        g(&["add", "."]);
        g(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "first"]);
        std::fs::write(repo.join("both.txt"), "one\r\nTWO\r\nthree\r\n").unwrap();
        std::fs::write(repo.join("ends.txt"), "one\r\ntwo\r\nthree\r\n").unwrap();
        std::fs::write(repo.join("plain.txt"), "one\ntwo\nthree\nfour\n").unwrap();
        let changes = session_changes(repo, "main").unwrap();
        let counts: Vec<_> = changes.files.iter().map(|f| (f.path.to_str().unwrap(), f.added, f.removed)).collect();
        let n = Some;
        assert_eq!(counts, [("both.txt", n(1), n(1)), ("ends.txt", n(0), n(0)), ("plain.txt", n(1), n(0))]);
        let patch = |name: &str| session_patch(repo, &changes.fork_point, Some(Path::new(name))).unwrap();
        let both = patch("both.txt");
        assert!(both.starts_with(ENDINGS_NOTE) && both.contains("\n-two") && !both.contains("\n-one"), "{both}");
        assert_eq!(patch("ends.txt"), ONLY_ENDINGS_NOTE);
        assert!(patch("plain.txt").starts_with("diff "), "nothing to say of a file whose endings stayed");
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
    fn a_new_file_is_a_change_and_a_subfolder_leads_to_the_top() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path();
        let g = |args: &[&str]| git(repo, args).unwrap();
        g(&["init", "-q", "-b", "main"]);
        g(&["config", "core.autocrlf", "false"]);
        std::fs::create_dir_all(repo.join("crates/core")).unwrap();
        std::fs::write(repo.join(".gitignore"), "out\n").unwrap();
        std::fs::write(repo.join("crates/core/a.rs"), "one\n").unwrap();
        g(&["add", "."]);
        g(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "first"]);
        std::fs::write(repo.join("crates/core/a.rs"), "one\ntwo\n").unwrap();
        std::fs::write(repo.join("crates/new file.rs"), "x\ny").unwrap();
        std::fs::write(repo.join("crates/pic.png"), b"a\0b").unwrap();
        std::fs::write(repo.join("crates/empty.txt"), "").unwrap();
        std::fs::write(repo.join("out"), "left out\n").unwrap();

        let top = top_of(&repo.join("crates/core"));
        assert_eq!(top, repo);
        assert_eq!(top_of(&repo.join("gone")), repo.join("gone"), "a folder that is gone is not taken for the one above it");
        let changes = session_changes(&top, "main").unwrap();
        let got: Vec<_> = changes.files.iter().map(|f| (f.path.to_str().unwrap(), f.added, f.removed)).collect();
        let n = Some;
        assert_eq!(got, [("crates/core/a.rs", n(1), n(0)), ("crates/empty.txt", n(0), n(0)), ("crates/new file.rs", n(2), n(0)), ("crates/pic.png", None, None)]);
        let patch = |name: &str| session_patch(&top, &changes.fork_point, Some(Path::new(name))).unwrap();
        assert!(patch("crates/core/a.rs").contains("+two"));
        assert!(patch("crates/new file.rs").contains("+x\n+y"), "{}", patch("crates/new file.rs"));
        assert!(patch("crates/pic.png").contains("Binary files"));
        assert!(patch(".gitignore").is_empty(), "a file nobody changed has no patch");
        assert!(git(repo, &["status", "--porcelain"]).unwrap().contains("?? "), "looking adds nothing to the repository");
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
