//! Keeping job worktrees from piling up. Every boxed job is recorded in `~/.hearth/agy-jobs/fix-jobs.json` from the
//! moment its worktree exists until it is removed, so one whose Hearth was stopped is found again. A fix's worktree is
//! kept after its run, for the lead to take its diff. `hearth jobs clean`, and the start of every boxed run, remove the
//! recorded ones that are no longer needed, each after saving its diff as a patch in `~/.hearth/agy-jobs/patches/`.
//! Only worktrees Hearth recorded, under its own worktrees folder and on their own `hearth/agy-` branch, are ever
//! removed.

use super::tree::{self, Checkout};
use super::BoxMode;
use crate::git::{cleanup_worktree, git, list_worktrees, WorktreeSlug, BRANCH_PREFIX};
use crate::os::{lock_path_for, FileLock};
use crate::paths::HearthPaths;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// How old a kept fix worktree gets before it is removed whether or not its diff was taken.
pub const FIX_MAX_AGE_HOURS: i64 = 48;

/// A job's worktree, as its record holds it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoxJob {
    pub slug: String,
    pub mode: BoxMode,
    pub worktree: Checkout,
    pub source: Checkout,
    pub branch: String,
    /// The worktree's tree when the run started: the fix's own changes are everything since.
    pub start_tree: String,
    pub created_at: DateTime<Utc>,
    /// The Hearth process running it; `None` once its run ended.
    #[serde(default)]
    pub running: Option<u32>,
    /// Its diff is saved and its removal began: a removal that stopped halfway is finished from here.
    #[serde(default)]
    pub removing: bool,
}

/// A job worktree a clean removed.
#[derive(Debug, Clone, PartialEq)]
pub struct Removed {
    pub slug: String,
    pub worktree: PathBuf,
    /// Where its diff was saved (none when it had no changes).
    pub patch: Option<PathBuf>,
    pub why: String,
}

/// What a clean did: the worktrees it removed, the ones it kept and why, and records it dropped or could not act on.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CleanReport {
    pub removed: Vec<Removed>,
    pub kept: Vec<(String, String)>,
    pub problems: Vec<String>,
}

impl CleanReport {
    /// One line per worktree removed, and per problem.
    pub fn lines(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .removed
            .iter()
            .map(|r| {
                let patch = r.patch.as_ref().map(|p| format!(", diff saved to {}", p.display())).unwrap_or_default();
                format!("removed job worktree {} ({}){patch}", r.worktree.display(), r.why)
            })
            .collect();
        out.extend(self.problems.iter().cloned());
        out
    }
}

pub fn jobs_dir(state: &Path) -> PathBuf {
    state.join("agy-jobs")
}

/// Where the diffs of removed job worktrees are saved.
pub fn patches_dir(state: &Path) -> PathBuf {
    jobs_dir(state).join("patches")
}

fn registry_path(state: &Path) -> PathBuf {
    jobs_dir(state).join("fix-jobs.json")
}

fn lock(state: &Path) -> Result<FileLock, String> {
    std::fs::create_dir_all(jobs_dir(state)).map_err(|e| format!("create {}: {e}", jobs_dir(state).display()))?;
    FileLock::exclusive(&lock_path_for(&registry_path(state)))
}

/// The recorded fix jobs (none when the file is missing or unreadable).
pub fn load(state: &Path) -> Vec<BoxJob> {
    std::fs::read_to_string(registry_path(state))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn store(state: &Path, jobs: &[BoxJob]) -> Result<(), String> {
    let path = registry_path(state);
    let tmp = path.with_extension("tmp");
    let data = serde_json::to_string_pretty(jobs).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, data).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("rename {}: {e}", path.display()))
}

/// Records a job's worktree, in place of its earlier record.
pub(super) fn register(state: &Path, job: BoxJob) -> Result<(), String> {
    let _held = lock(state)?;
    let mut jobs = load(state);
    jobs.retain(|j| j.slug != job.slug);
    jobs.push(job);
    store(state, &jobs)
}

/// Drops a job's record, once its worktree is gone.
pub(super) fn forget(state: &Path, slug: &str) -> Result<(), String> {
    let _held = lock(state)?;
    let mut jobs = load(state);
    jobs.retain(|j| j.slug != slug);
    store(state, &jobs)
}

/// Saves `patch` as `<name>.patch` in the patches folder; `None` for an empty patch.
pub(super) fn save_patch(state: &Path, name: &str, patch: &[u8]) -> Result<Option<PathBuf>, String> {
    if patch.is_empty() {
        return Ok(None);
    }
    let dir = patches_dir(state);
    std::fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let path = dir.join(format!("{name}.patch"));
    std::fs::write(&path, patch).map_err(|e| format!("write {}: {e}", path.display()))?;
    Ok(Some(path))
}

/// Whether a record names a worktree Hearth made for a job: under its own worktrees folder, named for the job, on its
/// own `hearth/agy-` branch, and listed by git as that branch's worktree (or no longer, once its removal began).
fn owned_by_hearth(paths: &HearthPaths, job: &BoxJob) -> Result<WorktreeSlug, String> {
    let ours = paths.hearth_state_dir.join("worktrees");
    let dir = &job.worktree.dir;
    let named = dir.file_name().map(|n| n.to_string_lossy() == job.slug).unwrap_or(false);
    let slug = WorktreeSlug::from_title(&job.slug).filter(|s| s.as_str() == job.slug);
    match slug {
        Some(slug)
            if job.slug.starts_with(&format!("agy-{}-", job.mode.as_str()))
                && named
                && dir.starts_with(&ours)
                && !dir.components().any(|c| c == std::path::Component::ParentDir)
                && job.branch == format!("{BRANCH_PREFIX}{}", job.slug) =>
        {
            let listed = list_worktrees(&job.source.dir)?.into_iter().find(|w| w.branch == job.branch);
            match listed {
                Some(w) if super::same_path(&w.path, dir) => Ok(slug),
                Some(w) => Err(format!("git lists {} on {}, not the recorded {}", job.branch, w.path.display(), dir.display())),
                None if job.removing => Ok(slug),
                None => Err(format!("git lists no worktree on {}", job.branch)),
            }
        }
        _ => Err(format!("{} is not a job worktree Hearth made under {}", dir.display(), ours.display())),
    }
}

/// Removes a job's worktree and branch. An open file can stop git halfway on Windows, after it forgot the worktree;
/// then the folder and the branch are finished here.
pub(super) fn remove(job: &BoxJob, slug: &WorktreeSlug) -> Result<(), String> {
    let source = &job.source.dir;
    if list_worktrees(source)?.iter().any(|w| w.branch == job.branch) {
        return cleanup_worktree(source, slug, true, true).map(|_| ());
    }
    let dir = &job.worktree.dir;
    if dir.exists() {
        std::fs::remove_dir_all(dir).map_err(|e| format!("remove {}: {e}", dir.display()))?;
    }
    if !git(source, &["branch", "--list", &job.branch])?.is_empty() {
        git(source, &["branch", "-D", &job.branch])?;
    }
    Ok(())
}

/// What a clean decided about one job's worktree.
enum Fate {
    /// It can go: where its diff was saved, and why. Its record says `removing` by then.
    Go(Option<PathBuf>, String),
    Keep(String),
}

/// Removes the recorded worktrees nobody needs: a review's whose Hearth is gone, and a fix's whose diff is in its
/// source checkout already, or that is older than `max_age`. Each goes after its diff is saved; records whose worktree
/// is gone are dropped. Nothing Hearth did not record is touched, nor a job still running.
pub fn clean_jobs(paths: &HearthPaths, now: DateTime<Utc>, max_age: Duration) -> Result<CleanReport, String> {
    let state = &paths.hearth_state_dir;
    if !registry_path(state).exists() {
        return Ok(CleanReport::default());
    }
    let _held = lock(state)?;
    let mut report = CleanReport::default();
    let mut left = Vec::new();
    for mut job in load(state) {
        let dir = job.worktree.dir.clone();
        let age = now - job.created_at;
        if job.running.is_some_and(crate::os::is_pid_alive) && age < Duration::hours(FIX_MAX_AGE_HOURS) {
            left.push(job);
            continue;
        }
        if !dir.is_dir() && !job.removing {
            report.problems.push(format!("job worktree {} was already gone; its record is dropped", dir.display()));
            continue;
        }
        let slug = match owned_by_hearth(paths, &job) {
            Ok(slug) => slug,
            Err(why) => {
                report.problems.push(format!("left alone: {why}"));
                left.push(job);
                continue;
            }
        };
        match decide(state, &mut job, age, max_age) {
            Ok(Fate::Go(patch, why)) => match remove(&job, &slug) {
                Ok(()) => report.removed.push(Removed { slug: job.slug.clone(), worktree: dir, patch, why }),
                Err(e) => {
                    report.problems.push(format!("could not remove {}: {e}", dir.display()));
                    left.push(job);
                }
            },
            Ok(Fate::Keep(why)) => {
                report.kept.push((job.slug.clone(), why));
                left.push(job);
            }
            Err(e) => {
                report.problems.push(format!("left alone: {}: {e}", dir.display()));
                left.push(job);
            }
        }
    }
    store(state, &left)?;
    Ok(report)
}

fn decide(state: &Path, job: &mut BoxJob, age: Duration, max_age: Duration) -> Result<Fate, String> {
    if job.removing {
        return Ok(Fate::Go(None, "its removal had stopped halfway".into()));
    }
    if let Some(what) = job.worktree.tampered() {
        return Err(format!("{what}, so git is not run on it; look at it, then delete it by hand"));
    }
    let end = tree::snapshot(&job.worktree, true)?;
    let patch = tree::diff_patch(&job.worktree, &job.start_tree, &end)?;
    let why = if patch.is_empty() {
        "no changes to take".to_string()
    } else if job.mode == BoxMode::Review {
        "its review was cut off".to_string()
    } else if tree::already_applied(&job.source, &patch) {
        "its diff is in the source checkout".to_string()
    } else if age > max_age {
        format!("older than {} hours", max_age.num_hours())
    } else {
        return Ok(Fate::Keep(format!("diff not taken yet, {} hours old", age.num_hours())));
    };
    let saved = save_patch(state, &job.slug, &patch)?;
    job.removing = true;
    Ok(Fate::Go(saved, why))
}
