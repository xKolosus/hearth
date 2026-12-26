//! The git side of a boxed agy run: the lead's uncommitted work carried into the job's worktree, and snapshots of a
//! checkout's files as a tree id (a temp index, `git add -A`, `git write-tree`), so a run's writes show as the
//! difference of two trees. The checkout's own index and files are never touched.
//!
//! A worktree an agent worked in is not trusted: git run there would follow a rewritten `.git`, and run what a config,
//! a hook or a nested repository names (`core.fsmonitor`, `post-index-change`; reproduced 21 Dec 2026). So the git
//! folder is found once, before the run ([`Checkout::open`]), every later call names it, with hooks and fsmonitor off,
//! and [`Checkout::tampered`] is asked before git reads the files at all.

use crate::git::{git, guard};
use crate::model::hide_console_window;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

/// Every diff Hearth saves or prints is a plain one: Git for Windows turns `.docx` and `.pdf` into text through a
/// textconv even with `--binary`, and that patch does not apply, or is empty.
pub(super) const DIFF: &[&str] =
    &["diff", "--binary", "--no-textconv", "--no-ext-diff", "--no-color", "--src-prefix=a/", "--dst-prefix=b/"];

/// A checkout with the git folder it had when Hearth opened it, so nothing written in its files later changes which
/// repository, config or hooks git uses.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Checkout {
    /// The top folder of the files.
    pub dir: PathBuf,
    /// Its own git folder (`<repo>/.git`, or `<repo>/.git/worktrees/<name>`), outside a worktree's files.
    pub git_dir: PathBuf,
    /// What a worktree's `.git` file said; empty for a main checkout, whose `.git` is a folder.
    pub dot_git: String,
}

impl Checkout {
    pub(super) fn open(dir: &Path) -> Result<Self, String> {
        let git_dir = PathBuf::from(git(dir, &["rev-parse", "--absolute-git-dir"])?);
        let dot_git = std::fs::read_to_string(dir.join(".git")).unwrap_or_default();
        Ok(Checkout { dir: dir.to_path_buf(), git_dir, dot_git })
    }

    /// Why git must not read a job worktree's files: its `.git` file changed, or another repository was put inside.
    pub(super) fn tampered(&self) -> Option<String> {
        let dot = self.dir.join(".git");
        let same = dot.is_file() && std::fs::read_to_string(&dot).is_ok_and(|now| now == self.dot_git);
        if self.dot_git.is_empty() || !same {
            return Some(format!("{} was changed", dot.display()));
        }
        let mut folders = vec![self.dir.clone()];
        while let Some(folder) = folders.pop() {
            let entries = match std::fs::read_dir(&folder) {
                Ok(entries) => entries,
                Err(e) => return Some(format!("{} could not be read: {e}", folder.display())),
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if entry.file_name().to_string_lossy().eq_ignore_ascii_case(".git") && path != dot {
                    return Some(format!("{} was added", path.display()));
                }
                // A link is not followed: git stores it as a link.
                if entry.file_type().is_ok_and(|t| t.is_dir()) {
                    folders.push(path);
                }
            }
        }
        None
    }
}

/// git on `at`'s files with its recorded git folder, no hooks and no fsmonitor; `env` set, stdin fed from `input`. The
/// raw stdout (a patch must keep its last newline), or git's own message.
fn git_raw(at: &Checkout, args: &[&str], env: &[(&str, &Path)], input: Option<&[u8]>) -> Result<Vec<u8>, String> {
    let mut cmd = Command::new("git");
    guard(&mut cmd, &["--git-dir".as_ref(), at.git_dir.as_os_str()], args)?;
    cmd.current_dir(&at.dir).env_remove("GIT_INDEX_FILE");
    cmd.arg("--git-dir").arg(&at.git_dir).arg("--work-tree").arg(&at.dir);
    // A folder that does not exist, where the run could not have made one: no hook is found.
    cmd.arg("-c").arg(format!("core.hooksPath={}", at.git_dir.join("hearth-no-hooks").display()));
    cmd.args(["-c", "core.fsmonitor=false", "-c", "core.quotePath=false"]).args(args);
    for (k, v) in env {
        cmd.env(k, v);
    }
    cmd.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    hide_console_window(&mut cmd);
    let mut child = cmd.spawn().map_err(|e| format!("run git: {e}"))?;
    if let (Some(bytes), Some(mut stdin)) = (input, child.stdin.take()) {
        let bytes = bytes.to_vec();
        // Written on its own thread, so a large patch never blocks against git's own output.
        std::thread::spawn(move || {
            let _ = stdin.write_all(&bytes);
        });
    }
    let out = child.wait_with_output().map_err(|e| format!("run git: {e}"))?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(format!(
            "git {}: {}",
            args.first().copied().unwrap_or(""),
            if err.is_empty() { out.status.to_string() } else { err }
        ))
    }
}

/// The checkout's top folder, or why `dir` is not a git checkout.
pub(super) fn toplevel(dir: &Path) -> Result<PathBuf, String> {
    if !dir.is_dir() {
        return Err(format!("{} is not a folder", dir.display()));
    }
    let top = git(dir, &["rev-parse", "--show-toplevel"])
        .map_err(|_| format!("{} is not a git checkout", dir.display()))?;
    git(dir, &["rev-parse", "--verify", "-q", "HEAD"])
        .map_err(|_| format!("{} has no commit yet to branch a worktree from", dir.display()))?;
    Ok(PathBuf::from(top))
}

fn diff(at: &Checkout, trees: &[&str]) -> Result<Vec<u8>, String> {
    let args: Vec<&str> = DIFF.iter().chain(trees).copied().collect();
    git_raw(at, &args, &[], None)
}

/// The source's uncommitted changes to tracked files, staged or not (`git diff HEAD`); empty when clean.
pub(super) fn uncommitted_patch(source: &Checkout) -> Result<Vec<u8>, String> {
    diff(source, &["HEAD"])
}

/// Applies `patch` to the worktree and its index, so the lead's work in progress is staged there and the run's
/// own changes show apart from it.
pub(super) fn apply_patch(worktree: &Checkout, patch: &[u8]) -> Result<(), String> {
    if patch.is_empty() {
        return Ok(());
    }
    git_raw(worktree, &["apply", "--index", "--whitespace=nowarn", "-"], &[], Some(patch)).map(|_| ())
}

const MAX_NEW_FILE_BYTES: u64 = 1024 * 1024;
const MAX_NEW_FILES: usize = 300;

/// Copies the source's new files, those git does not know and does not ignore, into the worktree and stages them there.
/// Returns how many, and the ones left out: names that look like a secret, hidden folders, links, large files.
pub(super) fn carry_new_files(source: &Checkout, worktree: &Checkout) -> Result<(usize, Vec<String>), String> {
    let listed = git_raw(source, &["ls-files", "--others", "--exclude-standard", "-z"], &[], None)?;
    let top = source.dir.canonicalize().map_err(|e| format!("{}: {e}", source.dir.display()))?;
    let (mut carried, mut left_out) = (Vec::new(), Vec::new());
    for name in String::from_utf8_lossy(&listed).split('\0').filter(|n| !n.is_empty()) {
        let from = source.dir.join(name);
        // A name that ends in `/` is another repository.
        let plain = std::fs::symlink_metadata(&from).is_ok_and(|m| m.is_file() && m.len() <= MAX_NEW_FILE_BYTES)
            && from.canonicalize().is_ok_and(|real| real.starts_with(&top));
        if !plain || carried.len() == MAX_NEW_FILES || crate::artifact_index::index_excluded(Path::new(name), &[]) {
            left_out.push(name.to_string());
            continue;
        }
        let to = worktree.dir.join(name);
        to.parent().map_or(Ok(()), std::fs::create_dir_all).map_err(|e| format!("{name}: {e}"))?;
        std::fs::copy(&from, &to).map_err(|e| format!("{name}: {e}"))?;
        carried.push(name.to_string());
    }
    if !carried.is_empty() {
        let names = carried.join("\0");
        let literal = [("GIT_LITERAL_PATHSPECS", Path::new("1"))];
        git_raw(worktree, &["add", "--pathspec-from-file=-", "--pathspec-file-nul"], &literal, Some(names.as_bytes()))?;
    }
    Ok((carried.len(), left_out))
}

/// The checkout's files as a tree id: tracked and untracked files, and ignored ones too when `with_ignored` (a job's
/// fresh worktree has none of its own, so anything ignored there was written by the run; the source checkout's ignored
/// build output is left out). The index is a temp copy of the checkout's own, so unchanged files are not hashed again
/// and the checkout's real index is never written.
pub(super) fn snapshot(at: &Checkout, with_ignored: bool) -> Result<String, String> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let real = at.git_dir.join("index");
    let temp = std::env::temp_dir().join(format!(
        "hearth-box-index-{}-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    if real.is_file() {
        std::fs::copy(&real, &temp).map_err(|e| format!("copy the index of {}: {e}", at.dir.display()))?;
    }
    let env = [("GIT_INDEX_FILE", temp.as_path())];
    let mut add = vec!["add", "-A"];
    if with_ignored {
        add.push("--force");
    }
    let result = git_raw(at, &add, &env, None)
        .and_then(|_| git_raw(at, &["write-tree"], &env, None))
        .map(|out| String::from_utf8_lossy(&out).trim().to_string());
    let _ = std::fs::remove_file(&temp);
    let tree = result?;
    if tree.len() < 40 || !tree.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!("git write-tree gave no tree id in {}: {tree}", at.dir.display()));
    }
    Ok(tree)
}

/// The paths that differ between two snapshots, as `M path`, `A path`, `D path` (no rename pairing, no quoting).
pub(super) fn changed_paths(at: &Checkout, before: &str, after: &str) -> Result<Vec<String>, String> {
    if before == after {
        return Ok(Vec::new());
    }
    let out = git_raw(at, &["diff-tree", "-r", "-z", "--no-renames", "--name-status", before, after], &[], None)?;
    let text = String::from_utf8_lossy(&out);
    let parts: Vec<&str> = text.split('\0').collect();
    Ok(parts.chunks_exact(2).map(|p| format!("{} {}", p[0], p[1])).collect())
}

/// The difference of two snapshots as a binary patch: empty when they are the same, and an error when git gives an
/// empty patch for trees that differ, so changes are never taken for none.
pub(super) fn diff_patch(at: &Checkout, before: &str, after: &str) -> Result<Vec<u8>, String> {
    if before == after {
        return Ok(Vec::new());
    }
    let patch = diff(at, &[before, after])?;
    if patch.is_empty() {
        return Err(format!("git gave no patch for {before}..{after}, which differ"));
    }
    Ok(patch)
}

/// Whether `patch` is already in the checkout `at`: it applies there in reverse (`git apply --check -R`).
pub(super) fn already_applied(at: &Checkout, patch: &[u8]) -> bool {
    !patch.is_empty() && git_raw(at, &["apply", "--check", "-R", "-"], &[], Some(patch)).is_ok()
}
