//! Git, as Hearth uses it: one place that runs the `git` binary (no console window, a clear error), and what is
//! built on it. Worktrees give each session its own checkout and branch, like T3 Code and Orca do; `github`
//! reads each branch's pull request and checks through the user's `gh`.

mod base;
mod diff;
mod files;
mod github;
mod guard;
mod land;
mod revert;
mod run;
mod turn;
mod worktree;

pub use base::{choose_base, default_branch};
pub use diff::{is_in_repo, commit_files, commit_patch, head_at, leave_out_older, oldest_note, session_changes, session_patch, top_of, Commit, FileChange, SessionChanges};
pub use files::{clean_repo_rel_path, is_sensitive_file, list_repo_dir, list_repo_dir_filtered, list_repo_tree, read_repo_file, FilePreview, FileStatus, RepoDirListing, RepoEntry, DEFAULT_PREVIEW_BYTES, MAX_DIR_ENTRIES, MAX_TREE_ENTRIES};
pub use github::{branch_pr, BranchPr, ChecksState, PrState};
pub use land::{is_halfway_merge_error, land, land_exactly, landing_branch, plan_landing, worktree_on, Landing};
pub(crate) use guard::guard;
pub use revert::{look_at_revert, revert_file, undo_revert, Reverted, Unsaved};
pub use run::git;
#[cfg(test)]
pub(crate) use run::tests::with_cap;
pub use turn::{snapshot, turn_files, turn_patch};
pub use worktree::{
    branch_prefix, cleanup_branch, cleanup_branch_report, cleanup_worktree, copies_folder, copies_root, create_task_worktree,
    check_changes, dirty_paths, is_own_branch, list_project_worktrees, create_worktree, is_worktree_dirty, list_worktrees, project_worktrees, prune_repo_worktrees,
    remove_worktree, worktrees_root, CleanOutcome, ProjectWorktrees, SessionWorktree, WorktreeHealth, WorktreeSlug, BRANCH_PREFIX,
};
