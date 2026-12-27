//! A worktree per session: its own checkout and branch, so parallel agents never edit the same files. Worktrees
//! live outside the repository, under `~/.hearth/worktrees/<repo>/<slug>`, so they never show in its `git status`.
//! Removing one keeps its branch: the work stays reachable until someone deletes the branch on purpose.

use super::run::git;
use crate::paths::HearthPaths;
use std::path::{Path, PathBuf};

/// Branches Hearth makes start with this, so its worktrees can be told from anyone else's.
pub const BRANCH_PREFIX: &str = "hearth/";
const MAX_SLUG: usize = 48;

/// A worktree's name: lowercase letters, digits and dashes, used for both its folder and its branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeSlug(String);

impl WorktreeSlug {
    /// Makes a slug from any title ("Fix the TUI paste!" → "fix-the-tui-paste"); `None` if nothing usable is left.
    pub fn from_title(title: &str) -> Option<Self> {
        let mut slug = String::new();
        for c in title.chars().flat_map(char::to_lowercase) {
            if c.is_ascii_alphanumeric() {
                slug.push(c);
            } else if !slug.is_empty() && !slug.ends_with('-') {
                slug.push('-');
            }
            if slug.len() >= MAX_SLUG {
                break;
            }
        }
        let slug = slug.trim_end_matches('-').to_string();
        (!slug.is_empty()).then_some(WorktreeSlug(slug))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn branch(&self) -> String {
        format!("{BRANCH_PREFIX}{}", self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionWorktree {
    pub path: PathBuf,
    /// The branch, without `refs/heads/`.
    pub branch: String,
    pub head: String,
}

/// Where worktrees go unless the person chose a folder.
pub fn copies_root(paths: &HearthPaths) -> PathBuf {
    paths.hearth_state_dir.join("worktrees")
}

pub fn worktrees_root(paths: &HearthPaths, repo: &Path) -> PathBuf {
    in_root(&copies_root(paths), repo)
}

fn in_root(root: &Path, repo: &Path) -> PathBuf {
    let main = crate::repo::main_folder(repo);
    let named = main.as_deref().unwrap_or(repo);
    root.join(named.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "repo".into()))
}

/// What the person wrote for the start of new branches, as it is used: with a "/" after a word. An error says why git
/// would not take it.
pub fn branch_prefix(said: &str) -> Result<String, String> {
    let mut prefix = said.trim().to_string();
    if prefix.is_empty() {
        return Ok(prefix);
    }
    if prefix.ends_with(|c: char| c.is_ascii_alphanumeric()) {
        prefix.push('/');
    }
    let known = |c: char| c.is_ascii_alphanumeric() || "/-_.".contains(c);
    let part = |p: &str| !p.is_empty() && !p.starts_with(['.', '-']) && !p.ends_with('.') && !p.ends_with(".lock") && !p.contains("..");
    // As the first part of a whole name: the last piece has the task's words after it.
    if prefix.len() > 60 || !prefix.chars().all(known) || !format!("{prefix}x").split('/').all(part) {
        return Err("a branch name takes letters, digits, - _ . and / between them".into());
    }
    Ok(prefix)
}

/// The person's own folder for copies, as it is used. An error says why it cannot be one.
pub fn copies_folder(said: &str) -> Result<String, String> {
    let folder = said.trim().trim_matches('"').trim();
    let path = Path::new(folder);
    if folder.is_empty() {
        return Ok(String::new());
    }
    if !path.is_absolute() {
        return Err("write the whole path, such as D:\\copies".into());
    }
    if path.is_file() {
        return Err("that is a file".into());
    }
    match path.ancestors().find(|a| a.join(".git").exists()) {
        Some(project) => Err(format!("it is inside the project {}, where every copy would show as a change", project.display())),
        None => Ok(folder.to_string()),
    }
}

/// Makes `hearth/<slug>` from `base` (the current HEAD when `None`) and checks it out in its own folder.
pub fn create_worktree(
    paths: &HearthPaths,
    repo: &Path,
    slug: &WorktreeSlug,
    base: Option<&str>,
) -> Result<SessionWorktree, String> {
    make(&worktrees_root(paths, repo).join(slug.as_str()), repo, slug.branch(), base)
}

fn make(path: &Path, repo: &Path, branch: String, base: Option<&str>) -> Result<SessionWorktree, String> {
    if path.exists() {
        return Err(format!("{} already exists", path.display()));
    }
    let target = path.to_string_lossy().into_owned();
    git(repo, &["worktree", "add", "-b", &branch, &target, base.unwrap_or("HEAD")])?;
    let head = git(path, &["rev-parse", "HEAD"])?;
    if !branch.starts_with(BRANCH_PREFIX) {
        // Its name does not say whose it is; git forgets this with the branch.
        git(repo, &["config", &own_key(&branch), "true"])?;
    }
    Ok(SessionWorktree { path: path.to_path_buf(), branch, head })
}

fn own_key(branch: &str) -> String {
    format!("branch.{branch}.hearth")
}

/// Whether Hearth made `branch`, whatever new ones are called now.
pub fn is_own_branch(checkout: &Path, branch: &str) -> bool {
    branch.starts_with(BRANCH_PREFIX) || git(checkout, &["config", "--get", &own_key(branch)]).is_ok_and(|v| v.trim() == "true")
}

/// A worktree for a task called `title`, in `root` and on a branch that starts with `prefix`. Work of the same name gets a number, and a title without a usable letter the
/// time, so asking twice never fails.
pub fn create_task_worktree(root: &Path, prefix: &str, repo: &Path, title: &str) -> Result<(WorktreeSlug, SessionWorktree), String> {
    let folder = in_root(root, repo);
    let branch = |slug: &WorktreeSlug| format!("{prefix}{}", slug.as_str());
    let base = WorktreeSlug::from_title(title).unwrap_or_else(|| WorktreeSlug(format!("task-{}", chrono::Utc::now().format("%H%M%S"))));
    let taken = |slug: &WorktreeSlug| {
        folder.join(slug.as_str()).exists()
            || git(repo, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{}", branch(slug))]).is_ok()
    };
    let numbered = (2..100).map(|n| WorktreeSlug(format!("{}-{n}", base.as_str())));
    let slug = std::iter::once(base.clone()).chain(numbered).find(|s| !taken(s)).ok_or("this name is used too often")?;
    let made = make(&folder.join(slug.as_str()), repo, branch(&slug), None)?;
    Ok((slug, made))
}

/// Hearth's worktrees of `repo`, whatever their branches are called.
pub fn list_worktrees(repo: &Path) -> Result<Vec<SessionWorktree>, String> {
    Ok(parse_porcelain(&git(repo, &["worktree", "list", "--porcelain"])?)
        .into_iter()
        .filter(|w| is_own_branch(repo, &w.branch))
        .collect())
}

/// Returns `true` when the worktree has uncommitted or untracked changes.
pub fn is_worktree_dirty(path: &Path) -> Result<bool, String> {
    let out = git(path, &["status", "--porcelain"])?;
    Ok(!out.trim().is_empty())
}

/// Safely cleans up a Hearth worktree: guards against uncommitted changes unless `force`,
/// removes the worktree, prunes stale metadata, and optionally deletes its branch.
pub fn cleanup_worktree(
    repo: &Path,
    slug: &WorktreeSlug,
    delete_branch: bool,
    force: bool,
) -> Result<SessionWorktree, String> {
    cleanup_branch(repo, &slug.branch(), delete_branch, force)
}

/// [`cleanup_worktree`] by the branch's whole name.
pub fn cleanup_branch(repo: &Path, branch: &str, delete_branch: bool, force: bool) -> Result<SessionWorktree, String> {
    let found = on_branch(repo, branch)?;
    if !force && is_worktree_dirty(&found.path)? {
        return Err(
            "worktree has uncommitted changes; commit/stash first or pass force=true".into(),
        );
    }
    remove(repo, &found, force)?;
    let _ = git(repo, &["worktree", "prune"]);
    if delete_branch {
        git(repo, &["branch", if force { "-D" } else { "-d" }, &found.branch])?;
    }
    Ok(found)
}

/// Prunes stale git worktree administrative files for `repo`.
pub fn prune_repo_worktrees(repo: &Path) -> Result<(), String> {
    git(repo, &["worktree", "prune"]).map(|_| ())
}

/// Removes the worktree's folder and keeps its branch. Refuses one with uncommitted changes unless `force`.
pub fn remove_worktree(repo: &Path, slug: &WorktreeSlug, force: bool) -> Result<SessionWorktree, String> {
    let found = on_branch(repo, &slug.branch())?;
    remove(repo, &found, force)?;
    Ok(found)
}

/// The worktree of a branch Hearth made; anyone else's is as if it were not there.
fn on_branch(repo: &Path, branch: &str) -> Result<SessionWorktree, String> {
    let all = parse_porcelain(&git(repo, &["worktree", "list", "--porcelain"])?);
    all.into_iter().find(|w| w.branch == branch && is_own_branch(repo, branch)).ok_or_else(|| format!("no worktree on {branch}"))
}

fn remove(repo: &Path, found: &SessionWorktree, force: bool) -> Result<(), String> {
    let target = found.path.to_string_lossy().into_owned();
    let mut args = vec!["worktree", "remove"];
    if force {
        args.push("--force");
    }
    args.push(&target);
    git(repo, &args).map(|_| ())
}

/// `git worktree list --porcelain`: blocks of `worktree <path>`, `HEAD <sha>`, `branch refs/heads/<name>`.
pub(super) fn parse_porcelain(text: &str) -> Vec<SessionWorktree> {
    text.split("\n\n")
        .filter_map(|block| {
            let mut path = None;
            let mut head = String::new();
            let mut branch = None;
            for line in block.lines() {
                if let Some(p) = line.strip_prefix("worktree ") {
                    path = Some(PathBuf::from(p));
                } else if let Some(h) = line.strip_prefix("HEAD ") {
                    head = h.to_string();
                } else if let Some(b) = line.strip_prefix("branch ") {
                    branch = Some(b.strip_prefix("refs/heads/").unwrap_or(b).to_string());
                }
            }
            Some(SessionWorktree { path: path?, branch: branch?, head })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_become_safe_slugs() {
        let s = |t: &str| WorktreeSlug::from_title(t).map(|s| s.as_str().to_string());
        assert_eq!(s("Fix the TUI paste!"), Some("fix-the-tui-paste".into()));
        assert_eq!(s("  ../../etc  "), Some("etc".into()));
        assert_eq!(s("Ünïcode — mix 42"), Some("n-code-mix-42".into()));
        assert_eq!(s("!!!"), None);
        assert!(s(&"a".repeat(200)).unwrap().len() <= MAX_SLUG);
        assert_eq!(WorktreeSlug::from_title("x").unwrap().branch(), "hearth/x");
    }

    #[test]
    fn porcelain_lists_each_worktree_with_its_branch() {
        let text = "worktree D:/code/hearth\nHEAD aaa\nbranch refs/heads/main\n\n\
                    worktree C:/u/.hearth/worktrees/hearth/fix-paste\nHEAD bbb\nbranch refs/heads/hearth/fix-paste\n\n\
                    worktree C:/u/detached\nHEAD ccc\ndetached\n";
        let got = parse_porcelain(text);
        assert_eq!(got.len(), 2, "a detached worktree has no branch");
        assert_eq!(got[1].branch, "hearth/fix-paste");
        assert_eq!(got[1].head, "bbb");
    }

    #[test]
    fn a_worktree_is_made_listed_and_removed_with_its_branch_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("demo");
        std::fs::create_dir_all(&repo).unwrap();
        let g = |args: &[&str]| git(&repo, args).unwrap();
        g(&["init", "-q", "-b", "main"]);
        g(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "first"]);
        let paths = HearthPaths {
            agy_brain_dir: tmp.path().join("agy"),
            claude_projects_dir: tmp.path().join("claude"),
            hearth_state_dir: tmp.path().join("state"),
            code_roots: Vec::new(),
        };
        let slug = WorktreeSlug::from_title("Try a thing").unwrap();
        let made = create_worktree(&paths, &repo, &slug, None).unwrap();
        assert!(made.path.join(".git").exists());
        assert_eq!(list_worktrees(&repo).unwrap().len(), 1);
        assert!(create_worktree(&paths, &repo, &slug, None).is_err(), "never twice");
        remove_worktree(&repo, &slug, false).unwrap();
        assert!(!made.path.exists());
        assert!(list_worktrees(&repo).unwrap().is_empty());
        assert_eq!(g(&["branch", "--list", "hearth/try-a-thing"]).trim_start_matches(['*', ' ']), "hearth/try-a-thing");
    }

    #[test]
    fn work_of_the_same_name_gets_a_worktree_of_its_own_each_time() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("demo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]).unwrap();
        git(&repo, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "first"]).unwrap();
        let paths = HearthPaths {
            agy_brain_dir: tmp.path().join("agy"),
            claude_projects_dir: tmp.path().join("claude"),
            hearth_state_dir: tmp.path().join("state"),
            code_roots: Vec::new(),
        };
        let make = |title: &str| create_task_worktree(&copies_root(&paths), BRANCH_PREFIX, &repo, title).unwrap();
        let (first, second) = (make("Fix the tide"), make("Fix the tide"));
        assert_eq!((first.0.as_str(), second.0.as_str()), ("fix-the-tide", "fix-the-tide-2"));
        assert!(first.1.path != second.1.path && second.1.path.join(".git").exists());
        // Its folder is gone and its branch stays: that name is still in use.
        remove_worktree(&repo, &second.0, false).unwrap();
        assert_eq!(make("Fix the tide").0.as_str(), "fix-the-tide-3");
        assert!(make("???").0.as_str().starts_with("task-"));
    }

    #[test]
    fn dirty_worktree_blocks_unforced_cleanup_and_force_removes_with_branch() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("demo");
        std::fs::create_dir_all(&repo).unwrap();
        let g = |args: &[&str]| git(&repo, args).unwrap();
        g(&["init", "-q", "-b", "main"]);
        g(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "first"]);
        let paths = HearthPaths {
            agy_brain_dir: tmp.path().join("agy"),
            claude_projects_dir: tmp.path().join("claude"),
            hearth_state_dir: tmp.path().join("state"),
            code_roots: Vec::new(),
        };
        let slug = WorktreeSlug::from_title("Dirty check").unwrap();
        let made = create_worktree(&paths, &repo, &slug, None).unwrap();
        assert!(!is_worktree_dirty(&made.path).unwrap());

        std::fs::write(made.path.join("notes.txt"), "uncommitted").unwrap();
        assert!(is_worktree_dirty(&made.path).unwrap());

        let err = cleanup_worktree(&repo, &slug, false, false).unwrap_err();
        assert!(err.contains("uncommitted changes"), "unexpected error: {err}");
        assert!(made.path.exists());

        cleanup_worktree(&repo, &slug, true, true).unwrap();
        assert!(!made.path.exists());
        assert!(g(&["branch", "--list", "hearth/dirty-check"]).trim().is_empty());
        prune_repo_worktrees(&repo).unwrap();
    }

    #[test]
    fn clean_worktree_cleanup_deletes_branch_and_prunes() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("demo");
        std::fs::create_dir_all(&repo).unwrap();
        let g = |args: &[&str]| git(&repo, args).unwrap();
        g(&["init", "-q", "-b", "main"]);
        g(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "first"]);
        let paths = HearthPaths {
            agy_brain_dir: tmp.path().join("agy"),
            claude_projects_dir: tmp.path().join("claude"),
            hearth_state_dir: tmp.path().join("state"),
            code_roots: Vec::new(),
        };
        let slug = WorktreeSlug::from_title("Clean exit").unwrap();
        let made = create_worktree(&paths, &repo, &slug, None).unwrap();
        assert!(!is_worktree_dirty(&made.path).unwrap());

        let removed = cleanup_worktree(&repo, &slug, true, false).unwrap();
        assert_eq!(removed.branch, "hearth/clean-exit");
        assert!(!made.path.exists());
        assert!(g(&["branch", "--list", "hearth/clean-exit"]).trim().is_empty());
    }

    #[test]
    fn a_copy_can_have_another_folder_and_branch_name_and_is_still_known_as_ours() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("demo");
        std::fs::create_dir_all(&repo).unwrap();
        let g = |args: &[&str]| git(&repo, args).unwrap();
        g(&["init", "-q", "-b", "main"]);
        g(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "first"]);
        let root = tmp.path().join("copies");
        let (_, made) = create_task_worktree(&root, "feature/", &repo, "Fix the tide").unwrap();
        assert_eq!((made.path.clone(), made.branch.as_str()), (root.join("demo").join("fix-the-tide"), "feature/fix-the-tide"));
        assert!(is_own_branch(&repo, "feature/fix-the-tide") && is_own_branch(&made.path, "feature/fix-the-tide"));
        // Somebody's own worktree with a name like it is not Hearth's to clean.
        let theirs = tmp.path().join("theirs");
        g(&["worktree", "add", "-q", "-b", "feature/mine", theirs.to_str().unwrap()]);
        assert!(!is_own_branch(&repo, "feature/mine"));
        assert!(cleanup_branch(&repo, "feature/mine", false, true).unwrap_err().contains("no worktree"));
        assert!(theirs.join(".git").exists());
        assert_eq!(list_worktrees(&repo).unwrap().len(), 1, "listed as ours, and theirs is not");
        assert_eq!(cleanup_branch(&repo, "feature/fix-the-tide", false, false).unwrap().path.file_name(), made.path.file_name());
        assert!(!made.path.exists());
        // A worktree created from inside another worktree still lives under the main repo's name, not the worktree's.
        let (_, nested) = create_task_worktree(&root, "hearth/", &theirs, "Nested check").unwrap();
        assert_eq!(nested.path, root.join("demo").join("nested-check"));
        let _ = cleanup_branch(&repo, "hearth/nested-check", true, true);
    }

    #[test]
    fn a_branch_start_and_a_folder_are_checked_before_they_are_kept() {
        for (said, used) in [("", ""), (" cosmin ", "cosmin/"), ("team/ui", "team/ui/"), ("wip-", "wip-"), ("a_b/", "a_b/")] {
            assert_eq!(branch_prefix(said).as_deref(), Ok(used), "{said:?}");
        }
        for bad in ["/x", "a//b", "-x", "a b", "a..b", ".x", "x~", "a.lock/b", "\u{e9}t\u{e9}", &"a".repeat(80)] {
            assert!(branch_prefix(bad).is_err(), "{bad:?}");
        }
        let tmp = tempfile::tempdir().unwrap();
        let own = tmp.path().join("copies");
        let said = format!(" \"{}\" ", own.display());
        assert_eq!(copies_folder(&said).unwrap(), own.display().to_string(), "it need not be there yet");
        assert_eq!(copies_folder("  ").unwrap(), "");
        assert!(copies_folder("copies").is_err());
        std::fs::create_dir_all(tmp.path().join("shop/.git")).unwrap();
        assert!(copies_folder(tmp.path().join("shop/copies").to_str().unwrap()).unwrap_err().contains("inside the project"));
        std::fs::write(tmp.path().join("note"), "x").unwrap();
        assert!(copies_folder(tmp.path().join("note").to_str().unwrap()).is_err());
    }
}
