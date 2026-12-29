//! Takes one file back to its last commit, and back again. What was not committed is nowhere else, so it is read before
//! anything is written, and [`undo_revert`] puts it back.

use super::diff::parse_numstat;
use super::run::{git, git_output};
use std::path::{Path, PathBuf};

/// What going back to the last commit would throw away. `None`: a file that has no lines to count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unsaved {
    pub added: Option<u32>,
    pub removed: Option<u32>,
}

/// A file that was taken back, with what it held before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reverted {
    pub top: PathBuf,
    pub file: PathBuf,
    /// `None`: it had been deleted.
    before: Option<Vec<u8>>,
    after: Option<Vec<u8>>,
    /// Its line in git's index, as `ls-files -s` tells it.
    staged: String,
}

fn content(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{} could not be read: {e}", path.display())),
    }
}

/// Whether nothing was ever committed here: the branch has a name and no commit. A branch that git cannot read looks the
/// same to `rev-parse`, but then it does not tell the name.
fn has_no_commit(top: &Path) -> Result<bool, String> {
    let head = git_output(top, &["rev-parse", "--verify", "-q", "HEAD"], &[], None)?;
    Ok(head.status.code() == Some(1) && git(top, &["symbolic-ref", "-q", "HEAD"]).is_ok())
}

/// What [`revert_file`] would throw away, or why there is nothing to go back to.
pub fn look_at_revert(top: &Path, file: &Path) -> Result<Unsaved, String> {
    let name = file.to_string_lossy();
    if has_no_commit(top)? || git(top, &["ls-tree", "HEAD", "--", &name])?.is_empty() {
        return Err(format!("{} is new, so there is nothing to go back to. Delete it if you do not want it.", file.display()));
    }
    let changed = parse_numstat(&git(top, &["diff", "--no-renames", "--numstat", "-z", "HEAD", "--", &name])?);
    match changed.first() {
        Some(c) => Ok(Unsaved { added: c.added, removed: c.removed }),
        None => Err(format!("All changes in {} are committed, so there is nothing to throw away.", file.display())),
    }
}

/// Takes `file` back to the last commit.
pub fn revert_file(top: &Path, file: &Path) -> Result<Reverted, String> {
    look_at_revert(top, file)?;
    let (name, path) = (file.to_string_lossy(), top.join(file));
    let staged = git(top, &["ls-files", "-s", "--", &name])?;
    let before = content(&path)?;
    git(top, &["checkout", "HEAD", "--", &name])?;
    Ok(Reverted { top: top.to_path_buf(), file: file.to_path_buf(), before, after: content(&path)?, staged })
}

/// Puts back what [`revert_file`] threw away. Refuses when the file was written since: that would be lost instead.
pub fn undo_revert(done: &Reverted) -> Result<(), String> {
    let path = done.top.join(&done.file);
    if content(&path)? != done.after {
        return Err(format!("{} was changed again since, so it was left as it is.", done.file.display()));
    }
    let written = match &done.before {
        Some(bytes) => std::fs::write(&path, bytes),
        None => std::fs::remove_file(&path),
    };
    written.map_err(|e| format!("{} could not be put back: {e}", done.file.display()))?;
    // "<mode> <object> <stage>\t<name>": what was staged is staged again.
    let mut parts = done.staged.split_whitespace();
    if let (Some(mode), Some(object), Some("0")) = (parts.next(), parts.next(), parts.next()) {
        git(&done.top, &["update-index", "--cacheinfo", mode, object, &done.file.to_string_lossy()])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::run::tests::with_cap;
    use super::*;

    fn repo(dir: &Path) -> impl Fn(&[&str]) -> String + '_ {
        let g = move |args: &[&str]| git(dir, args).unwrap();
        g(&["init", "-q", "-b", "main"]);
        g(&["config", "core.autocrlf", "false"]);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/a.rs"), "one\ntwo\n").unwrap();
        g(&["add", "."]);
        g(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "first"]);
        g
    }

    #[test]
    fn a_reverted_file_can_be_put_back_with_what_was_staged() {
        let tmp = tempfile::tempdir().unwrap();
        let (top, file) = (tmp.path(), Path::new("src/a.rs"));
        let g = repo(top);
        std::fs::write(top.join(file), "one\nstaged\n").unwrap();
        g(&["add", "src/a.rs"]);
        std::fs::write(top.join(file), "one\nstaged\nand not\n").unwrap();
        let was = g(&["status", "--porcelain"]);

        assert_eq!(look_at_revert(top, file), Ok(Unsaved { added: Some(2), removed: Some(1) }));
        assert_eq!(std::fs::read_to_string(top.join(file)).unwrap(), "one\nstaged\nand not\n", "looking changes nothing");
        let done = revert_file(top, file).unwrap();
        assert_eq!(std::fs::read_to_string(top.join(file)).unwrap(), "one\ntwo\n");
        assert_eq!(g(&["status", "--porcelain"]), "");

        undo_revert(&done).unwrap();
        assert_eq!(std::fs::read_to_string(top.join(file)).unwrap(), "one\nstaged\nand not\n");
        assert_eq!(g(&["status", "--porcelain"]), was);
    }

    #[test]
    fn an_undo_never_writes_over_newer_work() {
        let tmp = tempfile::tempdir().unwrap();
        let (top, file) = (tmp.path(), Path::new("src/a.rs"));
        let _g = repo(top);
        std::fs::write(top.join(file), "mine\n").unwrap();
        let done = revert_file(top, file).unwrap();
        std::fs::write(top.join(file), "an agent's\n").unwrap();
        assert!(undo_revert(&done).unwrap_err().contains("changed again"));
        assert_eq!(std::fs::read_to_string(top.join(file)).unwrap(), "an agent's\n");
    }

    #[test]
    fn a_deleted_file_comes_back_and_goes_again() {
        let tmp = tempfile::tempdir().unwrap();
        let (top, file) = (tmp.path(), Path::new("src/a.rs"));
        let _g = repo(top);
        std::fs::remove_file(top.join(file)).unwrap();
        let done = revert_file(top, file).unwrap();
        assert!(top.join(file).exists());
        undo_revert(&done).unwrap();
        assert!(!top.join(file).exists());
    }

    /// "It is new, delete it if you do not want it" is no thing to say of a file that git could not be asked about.
    #[test]
    fn a_file_is_not_called_new_when_git_gave_no_answer() {
        let tmp = tempfile::tempdir().unwrap();
        let (top, file) = (tmp.path(), Path::new("src/a.rs"));
        let _g = repo(top);
        std::fs::write(top.join(file), "mine\n").unwrap();
        let slow = with_cap("ls-tree", std::time::Duration::ZERO, || revert_file(top, file)).unwrap_err();
        assert!(slow.contains("took longer") && !slow.contains("is new"), "{slow}");
        assert_eq!(std::fs::read_to_string(top.join(file)).unwrap(), "mine\n");

        let elsewhere = tempfile::tempdir().unwrap();
        let failed = look_at_revert(elsewhere.path(), file).unwrap_err();
        assert!(failed.contains("not a git repository") && !failed.contains("is new"), "{failed}");
    }

    #[test]
    fn every_file_is_new_before_the_first_commit() {
        let tmp = tempfile::tempdir().unwrap();
        let (top, file) = (tmp.path(), Path::new("a.rs"));
        git(top, &["init", "-q", "-b", "main"]).unwrap();
        std::fs::write(top.join(file), "mine\n").unwrap();
        for staged in [false, true] {
            if staged {
                git(top, &["add", "a.rs"]).unwrap();
            }
            let why = revert_file(top, file).unwrap_err();
            assert!(why.contains("is new") && !why.contains("HEAD"), "{why}");
        }
        assert_eq!(std::fs::read_to_string(top.join(file)).unwrap(), "mine\n");

        // A branch that git cannot read had commits, so its files are not called new.
        std::fs::write(top.join(".git/refs/heads/main"), "damaged\n").unwrap();
        let why = look_at_revert(top, file).unwrap_err();
        assert!(!why.contains("is new"), "{why}");
    }

    #[test]
    fn a_new_file_and_one_that_is_committed_are_left_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let top = tmp.path();
        let g = repo(top);
        std::fs::write(top.join("new.rs"), "x\n").unwrap();
        assert!(revert_file(top, Path::new("new.rs")).unwrap_err().contains("is new"));
        g(&["add", "new.rs"]);
        assert!(revert_file(top, Path::new("new.rs")).unwrap_err().contains("is new"));
        assert!(top.join("new.rs").exists());
        assert!(revert_file(top, Path::new("src/a.rs")).unwrap_err().contains("are committed"));
    }
}
