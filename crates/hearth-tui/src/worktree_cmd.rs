//! `hearth worktree new | list | rm`: a checkout and branch per session, made outside the repository.

use clap::Subcommand;
use hearth_core::git::{branch_pr, create_worktree, list_worktrees, remove_worktree, WorktreeSlug};
use hearth_core::HearthPaths;
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum WorktreeCmd {
    /// Make `hearth/<slug>` from the current HEAD (or --base) in `~/.hearth/worktrees/<repo>/<slug>`; prints its path.
    New {
        /// What the session is for; it becomes the slug ("Fix the paste" → fix-the-paste).
        title: String,
        /// The repository (default: the current folder).
        #[arg(long)]
        repo: Option<PathBuf>,
        /// Commit or branch to start from.
        #[arg(long)]
        base: Option<String>,
    },
    /// Hearth's worktrees of the repository.
    List {
        #[arg(long)]
        repo: Option<PathBuf>,
        /// Also each branch's pull request and checks (through `gh`).
        #[arg(long)]
        prs: bool,
    },
    /// Remove a worktree's folder; its branch stays. Refuses uncommitted changes unless --force.
    Rm {
        slug: String,
        #[arg(long)]
        repo: Option<PathBuf>,
        #[arg(long)]
        force: bool,
    },
}

fn repo_or_cwd(repo: Option<&Path>) -> Result<PathBuf, String> {
    match repo {
        Some(r) => Ok(r.to_path_buf()),
        None => std::env::current_dir().map_err(|e| e.to_string()),
    }
}

fn slug(text: &str) -> Result<WorktreeSlug, String> {
    WorktreeSlug::from_title(text).ok_or_else(|| format!("'{text}' has no letters or digits to name a worktree"))
}

pub fn cmd_worktree(paths: &HearthPaths, cmd: WorktreeCmd, out: &mut impl Write) -> Result<(), String> {
    match cmd {
        WorktreeCmd::New { title, repo, base } => {
            let repo = repo_or_cwd(repo.as_deref())?;
            let made = create_worktree(paths, &repo, &slug(&title)?, base.as_deref())?;
            w(&mut *out, format!("{}  ({} at {})", made.path.display(), made.branch, short(&made.head)))
        }
        WorktreeCmd::List { repo, prs } => {
            let repo = repo_or_cwd(repo.as_deref())?;
            let all = list_worktrees(&repo)?;
            if all.is_empty() {
                return w(&mut *out, "No Hearth worktrees in this repository.".into());
            }
            for t in all {
                let pr = if prs { pr_cell(&repo, &t.branch) } else { String::new() };
                w(&mut *out, format!("{:<32} {}  {}{pr}", t.branch, short(&t.head), t.path.display()))?;
            }
            Ok(())
        }
        WorktreeCmd::Rm { slug: name, repo, force } => {
            let repo = repo_or_cwd(repo.as_deref())?;
            let gone = remove_worktree(&repo, &slug(&name)?, force)?;
            w(&mut *out, format!("Removed {}; branch {} kept.", gone.path.display(), gone.branch))
        }
    }
}

fn w(out: &mut impl Write, line: String) -> Result<(), String> {
    writeln!(out, "{line}").map_err(|e| e.to_string())
}

fn pr_cell(repo: &Path, branch: &str) -> String {
    match branch_pr(repo, branch) {
        Ok(Some(pr)) => format!("  PR #{} {:?}, checks {:?}", pr.number, pr.state, pr.checks),
        Ok(None) => "  no PR".into(),
        Err(e) => format!("  ({e})"),
    }
}

fn short(sha: &str) -> &str {
    &sha[..sha.len().min(9)]
}
