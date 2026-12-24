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

pub fn worktrees_root(paths: &HearthPaths, repo: &Path) -> PathBuf {
    let name = repo.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "repo".into());
    paths.hearth_state_dir.join("worktrees").join(name)
}

/// Makes `hearth/<slug>` from `base` (the current HEAD when `None`) and checks it out in its own folder.
pub fn create_worktree(
    paths: &HearthPaths,
    repo: &Path,
    slug: &WorktreeSlug,
    base: Option<&str>,
) -> Result<SessionWorktree, String> {
    let path = worktrees_root(paths, repo).join(slug.as_str());
    if path.exists() {
        return Err(format!("{} already exists", path.display()));
    }
    let branch = slug.branch();
    let target = path.to_string_lossy().into_owned();
    git(repo, &["worktree", "add", "-b", &branch, &target, base.unwrap_or("HEAD")])?;
    let head = git(&path, &["rev-parse", "HEAD"])?;
    Ok(SessionWorktree { path, branch, head })
}

/// A worktree for a task called `title`. Work of the same name gets a number, and a title without a usable letter the
/// time, so asking twice never fails.
pub fn create_task_worktree(paths: &HearthPaths, repo: &Path, title: &str) -> Result<(WorktreeSlug, SessionWorktree), String> {
    let base = WorktreeSlug::from_title(title).unwrap_or_else(|| WorktreeSlug(format!("task-{}", chrono::Utc::now().format("%H%M%S"))));
    let taken = |slug: &WorktreeSlug| {
        worktrees_root(paths, repo).join(slug.as_str()).exists()
            || git(repo, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{}", slug.branch())]).is_ok()
    };
    let numbered = (2..100).map(|n| WorktreeSlug(format!("{}-{n}", base.as_str())));
    let slug = std::iter::once(base.clone()).chain(numbered).find(|s| !taken(s)).ok_or("this name is used too often")?;
    let made = create_worktree(paths, repo, &slug, None)?;
    Ok((slug, made))
}

/// Hearth's worktrees of `repo` (branches under `hearth/`).
pub fn list_worktrees(repo: &Path) -> Result<Vec<SessionWorktree>, String> {
    Ok(parse_porcelain(&git(repo, &["worktree", "list", "--porcelain"])?)
        .into_iter()
        .filter(|w| w.branch.starts_with(BRANCH_PREFIX))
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
    let branch = slug.branch();
    let found = list_worktrees(repo)?
        .into_iter()
        .find(|w| w.branch == branch)
        .ok_or_else(|| format!("no worktree on {branch}"))?;
    if !force && is_worktree_dirty(&found.path)? {
        return Err(
            "worktree has uncommitted changes; commit/stash first or pass force=true".into(),
        );
    }
    remove_worktree(repo, slug, force)?;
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
    let branch = slug.branch();
    let found = list_worktrees(repo)?
        .into_iter()
        .find(|w| w.branch == branch)
        .ok_or_else(|| format!("no worktree on {branch}"))?;
    let target = found.path.to_string_lossy().into_owned();
    let mut args = vec!["worktree", "remove"];
    if force {
        args.push("--force");
    }
    args.push(&target);
    git(repo, &args)?;
    Ok(found)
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
        let make = |title: &str| create_task_worktree(&paths, &repo, title).unwrap();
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
}
