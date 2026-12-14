//! The branch a session's work is compared against: the remote's default branch when the clone knows it
//! (`origin/HEAD`), else `main`, else `master`. A diff panel needs one base for every session of a repository.

use super::run::git;
use std::path::Path;

/// Tried in this order when the clone has no `origin/HEAD` (a repository made locally, or cloned without it).
const FALLBACKS: [&str; 2] = ["main", "master"];
const ORIGIN_PREFIX: &str = "refs/remotes/origin/";

/// The base branch of the repository at `repo`, as a name `git merge-base` takes; `None` when it has neither an
/// `origin/HEAD` nor a `main` or `master` branch.
pub fn default_branch(repo: &Path) -> Option<String> {
    let origin_head = git(repo, &["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"]).ok();
    choose_base(origin_head.as_deref(), |branch| {
        let reference = format!("refs/heads/{branch}");
        git(repo, &["rev-parse", "--verify", "--quiet", &reference]).is_ok()
    })
}

/// The rule behind [`default_branch`], without git: `origin_head` is what `symbolic-ref refs/remotes/origin/HEAD`
/// printed, and `has_local` says whether a local branch exists. The local branch is preferred, since a session's
/// branch was made from it; the remote one stands in when there is no local copy.
pub fn choose_base(origin_head: Option<&str>, has_local: impl Fn(&str) -> bool) -> Option<String> {
    let remote_default = origin_head
        .and_then(|reference| reference.trim().strip_prefix(ORIGIN_PREFIX))
        .filter(|name| !name.is_empty());
    if let Some(name) = remote_default {
        return Some(if has_local(name) { name.to_string() } else { format!("origin/{name}") });
    }
    FALLBACKS.into_iter().find(|&branch| has_local(branch)).map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local(branches: &'static [&'static str]) -> impl Fn(&str) -> bool {
        move |b: &str| branches.iter().any(|&known| known == b)
    }

    #[test]
    fn the_remotes_default_branch_comes_first() {
        let head = Some("refs/remotes/origin/develop\n");
        assert_eq!(choose_base(head, local(&["develop", "main"])), Some("develop".into()));
        assert_eq!(choose_base(head, local(&["main"])), Some("origin/develop".into()), "no local copy");
    }

    #[test]
    fn without_origin_head_main_then_master() {
        assert_eq!(choose_base(None, local(&["main", "master"])), Some("main".into()));
        assert_eq!(choose_base(None, local(&["master"])), Some("master".into()));
        assert_eq!(choose_base(None, local(&["trunk"])), None);
        assert_eq!(choose_base(Some("garbage"), local(&["master"])), Some("master".into()));
    }

    #[test]
    fn a_local_repository_on_master_compares_against_master() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path();
        let g = |args: &[&str]| git(repo, args).unwrap();
        g(&["init", "-q", "-b", "master"]);
        g(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "first"]);
        assert_eq!(default_branch(repo), Some("master".into()));
        g(&["branch", "-q", "-m", "trunk"]);
        assert_eq!(default_branch(repo), None, "neither main nor master");
    }
}
