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

/// Hearth's worktrees of `repo` (branches under `hearth/`).
pub fn list_worktrees(repo: &Path) -> Result<Vec<SessionWorktree>, String> {
    Ok(parse_porcelain(&git(repo, &["worktree", "list", "--porcelain"])?)
        .into_iter()
        .filter(|w| w.branch.starts_with(BRANCH_PREFIX))
        .collect())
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
fn parse_porcelain(text: &str) -> Vec<SessionWorktree> {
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
}
