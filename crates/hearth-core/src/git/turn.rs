//! What one turn changed in a checkout, whoever wrote it: the files as they were before it and after it, kept as two
//! git trees. Their contents go to a folder of Hearth's own (`store`), so nothing is written in the repository: no
//! commit, no branch, not its index.

use super::diff::{changed_files, shown_patch, FileChange};
use super::run::{git_with, Env};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// A new file larger than this is not kept: a video or a build's output would be copied with every turn.
const NEW_FILE_MAX: u64 = 4 * 1024 * 1024;
const NEW_FILES_MAX: usize = 3_000;

/// The checkout's files now, as a tree in `store`. Files that git ignores are left out.
pub fn snapshot(checkout: &Path, store: &Path) -> Result<String, String> {
    let places = git_with(checkout, &["rev-parse", "--path-format=absolute", "--show-toplevel", "--absolute-git-dir"], &[], None)?;
    let (top, own) = places.split_once('\n').map(|(a, b)| (PathBuf::from(a.trim()), PathBuf::from(b.trim()))).ok_or("git did not say where it is")?;
    let mut env = store_env(checkout, store)?;
    // A copy of the index knows which files did not change, so only the others are read.
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let index = store.join(format!("index-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    if own.join("index").exists() {
        std::fs::copy(own.join("index"), &index).map_err(|e| format!("copy git's index: {e}"))?;
    }
    env.push(("GIT_INDEX_FILE", index.to_string_lossy().into_owned()));
    let tree = tree_of(&top, &env);
    let _ = std::fs::remove_file(&index);
    tree
}

fn tree_of(top: &Path, env: &Env) -> Result<String, String> {
    git_with(top, &["add", "-u"], env, None)?;
    let new = git_with(top, &["ls-files", "--others", "--exclude-standard", "-z"], env, None)?;
    let small = |f: &&str| std::fs::symlink_metadata(top.join(f)).is_ok_and(|m| !m.is_dir() && m.len() <= NEW_FILE_MAX);
    let new: String = new.split('\0').filter(|f| !f.is_empty()).filter(small).take(NEW_FILES_MAX).map(|f| format!("{f}\0")).collect();
    if !new.is_empty() {
        git_with(top, &["update-index", "--add", "-z", "--stdin"], env, Some(&new))?;
    }
    git_with(top, &["write-tree"], env, None)
}

/// New contents go to `store`; what the repository has already is read from it.
pub(super) fn store_env(checkout: &Path, store: &Path) -> Result<Env, String> {
    std::fs::create_dir_all(store).map_err(|e| format!("{}: {e}", store.display()))?;
    let objects = git_with(checkout, &["rev-parse", "--path-format=absolute", "--git-path", "objects"], &[], None)?;
    Ok(vec![("GIT_OBJECT_DIRECTORY", store.to_string_lossy().into_owned()), ("GIT_ALTERNATE_OBJECT_DIRECTORIES", objects)])
}

/// The files that differ between two snapshots.
pub fn turn_files(checkout: &Path, store: &Path, before: &str, after: &str) -> Result<Vec<FileChange>, String> {
    changed_files(checkout, &store_env(checkout, store)?, &[before, after])
}

/// One file's patch between two snapshots.
pub fn turn_patch(checkout: &Path, store: &Path, before: &str, after: &str, file: &Path) -> Result<String, String> {
    shown_patch(checkout, &store_env(checkout, store)?, &[before, after], Some(file))
}

#[cfg(test)]
mod tests {
    use super::super::run::git;
    use super::*;

    #[test]
    fn a_turns_files_are_told_and_the_repository_stays_as_it_was() {
        let tmp = tempfile::tempdir().unwrap();
        let (repo, store) = (tmp.path().join("tide"), tmp.path().join("store"));
        std::fs::create_dir_all(repo.join("src")).unwrap();
        let g = |args: &[&str]| git(&repo, args).unwrap();
        let write = |name: &str, text: &str| std::fs::write(repo.join(name), text).unwrap();
        g(&["init", "-q", "-b", "main"]);
        g(&["config", "core.autocrlf", "false"]);
        write(".gitignore", "out\n");
        write("src/a.rs", "one\ntwo\n");
        write("b.txt", "keep\n");
        g(&["add", "."]);
        g(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "first"]);
        // The person's own unsaved work from before the turn is not the turn's.
        write("b.txt", "keep\nmine\n");
        let state = || (g(&["status", "--porcelain"]), g(&["count-objects", "-v"]), std::fs::read(repo.join(".git/index")).unwrap());
        let untouched = state();
        let before = snapshot(&repo.join("src"), &store).unwrap();
        assert_eq!(state(), untouched, "nothing is written in the repository");

        write("src/a.rs", "one\nTWO\nthree\n");
        write("new é.txt", "new\n");
        write("out", "built\n");
        std::fs::write(repo.join("video.bin"), vec![1u8; NEW_FILE_MAX as usize + 1]).unwrap();
        let after = snapshot(&repo, &store).unwrap();
        let files = turn_files(&repo, &store, &before, &after).unwrap();
        let told: Vec<_> = files.iter().map(|f| (f.path.to_str().unwrap(), f.added, f.removed)).collect();
        assert_eq!(told, [("new é.txt", Some(1), Some(0)), ("src/a.rs", Some(2), Some(1))]);
        let patch = turn_patch(&repo, &store, &before, &after, Path::new("src/a.rs")).unwrap();
        assert!(patch.contains("\n-two") && patch.contains("\n+TWO"), "{patch}");

        // It still reads the same once the agent has committed.
        g(&["add", "src"]);
        g(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "second"]);
        assert_eq!(turn_files(&repo, &store, &before, &after).unwrap(), files);
        assert_eq!(snapshot(&repo, &store).unwrap(), after, "a commit alone changes no file");
        assert!(snapshot(tmp.path(), &store).is_err(), "a folder without git has none");
        // Several turns may begin at once.
        std::thread::scope(|threads| {
            let all: Vec<_> = (0..4).map(|_| threads.spawn(|| snapshot(&repo, &store))).collect();
            assert!(all.into_iter().all(|t| t.join().unwrap().as_ref() == Ok(&after)));
        });
    }
}
