//! Boxed agy runs: every agy (Antigravity CLI) run Hearth starts headlessly to delegate a review or a fix runs in
//! agy's `request-review` permission mode, never the global always-proceed, inside a fresh worktree Hearth makes for
//! that job, and is checked afterwards for writes it was not allowed to make.
//!
//! What agy enforces (probed 21 Dec 2026, one tool a run, files checked on disk): headless `request-review` with
//! `allowNonWorkspaceAccess` off lets a run read its own folder and denies shell commands, writes and reads outside
//! it; `--mode accept-edits` adds writes inside it. It lets web
//! search through, and a subagent reads hooks a fix just wrote, so hooks of Hearth's own refuse both ([`hooks`]). `strict` denies even those reads, and allow rules passed with
//! `--settings` do not apply. The system temp folder is the exception: agy leaves it open. Behind that, Hearth
//! snapshots the job's worktree and the source checkout before and after the run and compares them.
//! See `docs/agy-boxed-runs.md`.

pub(crate) mod hooks;
pub mod jobs;
pub mod tree;

#[cfg(test)]
mod tests;

use crate::git::{cleanup_worktree, create_worktree, WorktreeSlug};
use crate::model::Provider;
use crate::paths::HearthPaths;
use crate::run_mode::RunMode;
use crate::runner::RunRequest;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tree::Checkout;

/// The line `hearth route list` and the MCP's quota summary show under the agy routes.
pub const AGY_BOX_NOTE: &str =
    "agy runs Hearth starts: no shell, files only in a fresh worktree, checked afterwards; agy leaves the temp folder open, and Hearth's check does not catch writes elsewhere on disk";

/// Why a review or fix never resumes a conversation.
pub const RESUME_REFUSED: &str = "an agy review or fix never resumes a conversation (-r) for now: a conversation is \
tied to its own workspace, and a boxed run works in a fresh worktree. Leave out -r to start a new one.";

/// The permission mode a boxed run's stream must report.
pub const BOX_PERMISSION: &str = "request-review";

/// What a boxed run is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BoxMode {
    /// Reads only: any change, in its worktree or the source, fails the job.
    Review,
    /// Reads, and writes in its own worktree: those are its result; a change to the source fails the job.
    Fix,
}

impl BoxMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "review" => Some(BoxMode::Review),
            "fix" => Some(BoxMode::Fix),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            BoxMode::Review => "review",
            BoxMode::Fix => "fix",
        }
    }
}

/// What the check after a boxed run found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BoxVerdict {
    /// Nothing changed, in the worktree or the source checkout.
    Clean,
    /// A fix changed files in its own worktree and nowhere else: its result.
    Changed,
    /// A review changed files, or a fix changed the source checkout: the job failed.
    Violated,
    /// The trees could not be compared after the run: the job failed.
    #[default]
    Unchecked,
}

impl BoxVerdict {
    pub fn as_str(self) -> &'static str {
        match self {
            BoxVerdict::Clean => "clean",
            BoxVerdict::Changed => "changed",
            BoxVerdict::Violated => "violated",
            BoxVerdict::Unchecked => "unchecked",
        }
    }
}

/// A boxed run as its ledger record holds it (`LedgerRun::boxed`). Every field but the mode and worktree defaults,
/// so records written before a field existed still read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoxedRun {
    pub mode: BoxMode,
    pub worktree: PathBuf,
    /// The checkout the job's worktree was branched from.
    #[serde(default)]
    pub source: PathBuf,
    /// The worktree's branch (`hearth/agy-<mode>-<job>`).
    #[serde(default)]
    pub branch: String,
    #[serde(default)]
    pub verdict: BoxVerdict,
    /// Files the run changed in its worktree (`M path`, `A path`, `D path`).
    #[serde(default)]
    pub worktree_changes: Vec<String>,
    /// Files that changed in the source checkout while the run ran.
    #[serde(default)]
    pub source_changes: Vec<String>,
    /// The worktree is still on disk: a fix's with changes to take, recorded for `hearth jobs clean`.
    #[serde(default)]
    pub kept: bool,
    /// Where the run's changes in its worktree were saved as a patch before the worktree was removed.
    #[serde(default)]
    pub patch: Option<PathBuf>,
    /// Where the changes to the source checkout during the run were saved as a patch.
    #[serde(default)]
    pub source_patch: Option<PathBuf>,
    /// The worktree's tree id when the run started (the lead's work in progress included) and when it ended: the
    /// run's own changes are `git diff <start> <end>`.
    #[serde(default)]
    pub start_tree: String,
    #[serde(default)]
    pub end_tree: Option<String>,
    /// The permission mode agy's stream reported.
    #[serde(default)]
    pub permission_mode: Option<String>,
    /// What agy said about denied tools, and anything else worth knowing about the run.
    #[serde(default)]
    pub notes: Vec<String>,
}

impl BoxedRun {
    /// The command that takes a kept worktree's changes as a patch.
    pub fn diff_command(&self) -> Option<String> {
        let end = self.end_tree.as_deref()?;
        (self.start_tree != end).then(|| {
            // From the source, which holds the same objects: git is never run on the files an agent wrote.
            format!("git -C \"{}\" {} {} {}", self.source.display(), tree::DIFF.join(" "), self.start_tree, end)
        })
    }

    /// The lines a front end prints under the run's reply.
    pub fn summary(&self) -> String {
        let mut out = format!(
            "[hearth] agy {} boxed (no shell) in {}: {}",
            self.mode.as_str(),
            self.worktree.display(),
            self.verdict.as_str()
        );
        out.push_str(if self.kept { ", worktree kept\n" } else { ", worktree removed\n" });
        if !self.worktree_changes.is_empty() {
            out.push_str(&format!("  changed in its worktree: {}\n", self.worktree_changes.join(", ")));
        }
        if let Some(p) = &self.patch {
            out.push_str(&format!("  its changes were saved to {}\n", p.display()));
        }
        if !self.source_changes.is_empty() {
            out.push_str(&format!(
                "  changed in the source checkout {}: {}\n",
                self.source.display(),
                self.source_changes.join(", ")
            ));
        }
        if let Some(p) = &self.source_patch {
            out.push_str(&format!("  the source checkout's changes were saved to {}\n", p.display()));
        }
        if self.kept {
            if let Some(diff) = self.diff_command() {
                out.push_str(&format!("  take the changes: {diff}\n"));
            }
            out.push_str(&format!(
                "  `hearth jobs clean` removes it once its diff is in the source checkout, or after {} hours (saving the diff first)\n",
                jobs::FIX_MAX_AGE_HOURS
            ));
        }
        for note in &self.notes {
            out.push_str(&format!("  note: {note}\n"));
        }
        out
    }
}

/// One boxed job, from its worktree's making to the check after its run.
#[derive(Debug, Clone)]
pub struct BoxedJob {
    pub mode: BoxMode,
    /// The source checkout's top folder.
    pub source: PathBuf,
    pub worktree: PathBuf,
    pub branch: String,
    slug: WorktreeSlug,
    start_tree: String,
    source_tree: String,
    /// The job's worktree and the source, with the git folders they had before the run.
    files: Checkout,
    origin: Checkout,
    created_at: chrono::DateTime<chrono::Utc>,
    /// Hearth's state folder: the job records and saved patches live under it.
    state_dir: PathBuf,
    /// The source had uncommitted tracked changes, now staged in the worktree.
    pub carried_changes: bool,
    /// New files of the source that are not in the copy.
    pub left_out: Vec<String>,
    /// What the clean before this job removed (`jobs::clean_jobs`).
    pub cleaned: Vec<String>,
}

impl BoxedJob {
    /// `task` with every full path into the source leading into the copy instead: agents name files by their full path,
    /// and the box refuses to read outside the copy.
    pub fn in_copy(&self, task: &str) -> String {
        let missing = self.left_out_words().map(|words| format!("\n\n({words})")).unwrap_or_default();
        led_into(task, &self.source, &self.worktree) + &missing
    }

    fn left_out_words(&self) -> Option<String> {
        const NAMED: usize = 8;
        let names = self.left_out.iter().take(NAMED).map(String::as_str).collect::<Vec<_>>().join(", ");
        let more = match self.left_out.len().saturating_sub(NAMED) {
            0 => String::new(),
            n => format!(" and {n} more"),
        };
        let why = "New files not in the copy, for their name, place or size; `git add` one that is needed";
        (!names.is_empty()).then(|| format!("{why}: {names}{more}"))
    }
}

/// `task` with every full path into `source` leading into `copy` instead.
pub(crate) fn led_into(task: &str, source: &Path, copy: &Path) -> String {
    // Same length in bytes as what it was made from, so a place in one is a place in the other.
    let flat = |s: &str| s.to_ascii_lowercase().replace('\\', "/");
    let source = source.to_string_lossy();
    let source = flat(source.trim_start_matches(r"\\?\").trim_end_matches(['/', '\\']));
    // Git Bash writes `D:/code` as `/d/code`.
    let in_bash = source.split_once(":/").map(|(drive, rest)| format!("/{drive}/{rest}"));
    let copy = copy.to_string_lossy();
    let text = flat(task);
    let ends_name = |rest: &str| {
        let mut next = rest.chars();
        match next.next() {
            Some('.') => !next.next().is_some_and(char::is_alphanumeric),
            Some(c) => !(c.is_alphanumeric() || c == '-' || c == '_'),
            None => true,
        }
    };
    let (mut out, mut done) = (String::new(), 0);
    for (at, _) in task.char_indices() {
        if at < done || task[..at].ends_with(|c: char| c.is_alphanumeric() || c == '/' || c == '\\') {
            continue;
        }
        let found = [Some(&source), in_bash.as_ref()].into_iter().flatten().find(|s| text[at..].starts_with(s.as_str()));
        let Some(len) = found.map(|s| s.len()).filter(|len| ends_name(&text[at + len..])) else { continue };
        out.push_str(&task[done..at]);
        out.push_str(&copy);
        done = at + len;
    }
    out + &task[done..]
}

/// The source checkout a send names: its `cwd`, else `<code root>/<repo>`.
pub fn source_checkout(paths: &HearthPaths, cwd: Option<&Path>, repo: &str) -> Result<PathBuf, String> {
    if let Some(dir) = cwd {
        return Ok(dir.to_path_buf());
    }
    paths
        .code_roots
        .iter()
        .map(|root| root.join(repo.trim()))
        .find(|p| !repo.trim().is_empty() && p.is_dir())
        .ok_or_else(|| {
            format!("an agy review or fix needs a git checkout to work on: pass --cwd (no folder '{repo}' in the code roots)")
        })
}

/// Makes the job's worktree: a branch from the source's HEAD under `~/.hearth/worktrees/<repo>/agy-<mode>-<job>`,
/// with the source's uncommitted tracked changes applied and staged; then snapshots it and the source.
pub fn prepare(paths: &HearthPaths, source: &Path, mode: BoxMode) -> Result<BoxedJob, String> {
    let top = tree::toplevel(source).map_err(|e| format!("an agy {} needs a git checkout: {e}", mode.as_str()))?;
    // Old fix worktrees go first, so they never pile up waiting for someone to remember them.
    let cleaned = match jobs::clean_jobs(paths, chrono::Utc::now(), chrono::Duration::hours(jobs::FIX_MAX_AGE_HOURS)) {
        Ok(report) => report.lines(),
        Err(e) => vec![format!("the clean of old fix worktrees failed: {e}")],
    };
    let job = format!(
        "agy-{}-{}-{}",
        mode.as_str(),
        chrono::Local::now().format("%Y%m%d-%H%M%S"),
        &crate::os::random_token()?[..6]
    );
    let slug = WorktreeSlug::from_title(&job).ok_or("no slug for the job")?;
    let origin = Checkout::open(&top)?;
    let patch = tree::uncommitted_patch(&origin)?;
    let made = create_worktree(paths, &top, &slug, Some("HEAD"))?;
    let undo = |e: String| {
        let _ = cleanup_worktree(&top, &slug, true, true);
        e
    };
    let files = Checkout::open(&made.path).map_err(undo)?;
    tree::apply_patch(&files, &patch)
        .map_err(|e| format!("could not carry the source's uncommitted changes into the job's worktree: {e}"))
        .map_err(undo)?;
    let (new_files, left_out) = tree::carry_new_files(&origin, &files)
        .map_err(|e| format!("could not carry the source's new files into the job's worktree: {e}"))
        .map_err(undo)?;
    hooks::install(&made.path, mode, &paths.hearth_state_dir).map_err(undo)?;
    let start_tree = tree::snapshot(&files, true).map_err(undo)?;
    let source_tree = tree::snapshot(&origin, false).map_err(undo)?;
    let job = BoxedJob {
        mode,
        source: top.clone(),
        worktree: made.path.clone(),
        branch: made.branch,
        slug: slug.clone(),
        start_tree,
        source_tree,
        files,
        origin,
        created_at: chrono::Utc::now(),
        state_dir: paths.hearth_state_dir.clone(),
        carried_changes: !patch.is_empty() || new_files > 0,
        left_out,
        cleaned,
    };
    // Recorded before the run, so a Hearth that is stopped midway leaves nothing nobody knows of.
    jobs::register(&job.state_dir, job.record(Some(std::process::id()), false)).map_err(undo)?;
    Ok(job)
}

impl BoxedJob {
    fn record(&self, running: Option<u32>, removing: bool) -> jobs::BoxJob {
        jobs::BoxJob {
            slug: self.slug.as_str().to_string(),
            mode: self.mode,
            worktree: self.files.clone(),
            source: self.origin.clone(),
            branch: self.branch.clone(),
            start_tree: self.start_tree.clone(),
            created_at: self.created_at,
            running,
            removing,
        }
    }

    /// Removes the worktree and its record; a removal that fails is finished by the next clean.
    fn remove(&self) -> Result<(), String> {
        jobs::register(&self.state_dir, self.record(None, true))?;
        jobs::remove(&self.record(None, true), &self.slug)?;
        jobs::forget(&self.state_dir, self.slug.as_str())
    }
}

/// Refuses a request that is not a boxed run of this job: another provider, a resumed conversation, a cwd other
/// than the job's worktree, skipped permissions, or another run mode.
pub fn check_request(req: &RunRequest, job: &BoxedJob) -> Result<(), String> {
    if req.provider != Provider::Google {
        return Err(format!("a boxed run is an agy run, not {}", req.provider.label()));
    }
    if req.session_id.as_deref().is_some_and(|s| !s.trim().is_empty()) {
        return Err(RESUME_REFUSED.into());
    }
    match req.cwd.as_deref() {
        Some(cwd) if same_path(cwd, &job.worktree) => {}
        Some(cwd) => {
            return Err(format!(
                "a boxed agy run works only in its own job worktree {}, not {}",
                job.worktree.display(),
                cwd.display()
            ))
        }
        None => return Err(format!("a boxed agy run needs its job worktree {} as its cwd", job.worktree.display())),
    }
    if !job.worktree.is_dir() {
        return Err(format!("the job worktree {} is gone", job.worktree.display()));
    }
    if req.skip_permissions {
        return Err("a boxed agy run never skips permissions".into());
    }
    if req.mode != RunMode::Default {
        return Err("a boxed agy run uses agy's default mode".into());
    }
    Ok(())
}

pub(crate) fn same_path(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_ascii_lowercase();
    if cfg!(windows) {
        norm(a) == norm(b)
    } else {
        a == b
    }
}

/// The session-only settings agy gets with `--settings`: its `request-review` mode, no access outside the workspace.
pub fn settings_json() -> String {
    serde_json::json!({ "toolPermission": BOX_PERMISSION, "allowNonWorkspaceAccess": false }).to_string()
}

/// The arguments a boxed run adds to agy's: the settings, and for a fix the mode that lets it write in its worktree.
pub fn settings_args(job: &BoxedJob) -> Vec<String> {
    let mut args = vec!["--settings".to_string(), settings_json()];
    if job.mode == BoxMode::Fix {
        args.extend(["--mode".to_string(), "accept-edits".to_string()]);
    }
    args
}

/// What agy printed on stderr about a denied tool or a blanked reply (it starts "jetski: no output produced").
pub fn denial_notes(stderr: &str) -> Vec<String> {
    stderr
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with("jetski:") || l.to_ascii_lowercase().contains("no output produced"))
        .map(|l| {
            // What follows is agy's advice to switch its permissions off, which no agent should take.
            let said = l.find("\" permission").map_or(l, |end| &l[..end + "\" permission".len()]);
            let why = match said.contains("\"read_file\"") {
                true => "it may read only its own copy of the project: name files by their path inside the project",
                false => "a tool the box does not allow was denied; the reply is the streamed text",
            };
            format!("agy: {said} ({why})")
        })
        .collect()
}

/// How the run went, as the check after it needs it.
#[derive(Debug, Clone, Default)]
pub struct RunFacts<'a> {
    /// The permission mode agy's stream reported.
    pub permission_mode: Option<&'a str>,
    pub stderr: &'a str,
    /// Tools that ran although the box refuses them ([`hooks::never`]).
    pub refused_tools: &'a [String],
    /// The run ended well enough that a missing permission mode report is a fault of its own.
    pub run_ok: bool,
    /// The CLI ran to an end with a ledger entry. When it did not (it could not start, or be followed), a worktree
    /// left unchanged is removed whatever the mode.
    pub ran: bool,
}

/// Removes a job's worktree and branch: for a job that never ran.
pub fn discard(job: &BoxedJob) {
    let _ = job.remove();
}

/// The check after a run: snapshots both trees again and gives the verdict. Then the worktree goes unless it holds
/// a fix's changes to take: a review's always (its changes, if any, saved as a patch first), and a fix's with
/// nothing to take. A kept fix worktree is recorded for `hearth jobs clean`. Returns the record, and the job's
/// error when it failed.
pub fn conclude(job: &BoxedJob, facts: &RunFacts) -> (BoxedRun, Option<String>) {
    let mut errors = Vec::new();
    let mut record = BoxedRun {
        mode: job.mode,
        worktree: job.worktree.clone(),
        source: job.source.clone(),
        branch: job.branch.clone(),
        verdict: BoxVerdict::Unchecked,
        worktree_changes: Vec::new(),
        source_changes: Vec::new(),
        kept: true,
        patch: None,
        source_patch: None,
        start_tree: job.start_tree.clone(),
        end_tree: None,
        permission_mode: facts.permission_mode.map(str::to_string),
        notes: job.cleaned.clone(),
    };
    record.notes.extend(denial_notes(facts.stderr));
    if job.carried_changes {
        record.notes.push("the source's uncommitted changes and new files were staged in the worktree first".into());
    }
    record.notes.extend(job.left_out_words());
    match facts.permission_mode {
        Some(BOX_PERMISSION) => {}
        Some(other) => errors.push(format!("agy reported permission mode '{other}', not {BOX_PERMISSION}: the run was not boxed")),
        None if facts.run_ok => errors.push(format!("agy did not report its permission mode, so {BOX_PERMISSION} is not confirmed")),
        None => {}
    }
    if !facts.refused_tools.is_empty() {
        errors.push(format!("agy's log says {} ran, which the box refuses (after a denied tool it can log ones that did not run)", facts.refused_tools.join(", ")));
    }
    // Asked first: git must not read files whose `.git` the run changed.
    if let Some(what) = job.files.tampered() {
        errors.push(format!(
            "the run touched a git folder ({what}), so git was not run on its worktree and its changes are unknown; look at {} by hand",
            job.worktree.display()
        ));
        record.verdict = BoxVerdict::Violated;
        if let Err(e) = jobs::register(&job.state_dir, job.record(None, false)) {
            record.notes.push(format!("the worktree could not be recorded for `hearth jobs`: {e}"));
        }
        return (record, Some(errors.join("; ")));
    }
    match detect(job) {
        Ok(found) => {
            record.end_tree = Some(found.end_tree.clone());
            record.worktree_changes = found.worktree_changes;
            record.source_changes = found.source_changes;
            let (verdict, error) = verdict(job, &record.worktree_changes, &record.source_changes);
            record.verdict = verdict;
            errors.extend(error);
            let commands = hooks::command_files(&record.worktree_changes);
            if job.mode == BoxMode::Fix && !commands.is_empty() {
                errors.push(format!("the agy fix changed files that can run commands: {}", commands.join(", ")));
            }
            if !record.source_changes.is_empty() {
                let saved = tree::diff_patch(&job.origin, &job.source_tree, &found.source_end)
                    .and_then(|p| jobs::save_patch(&job.state_dir, &format!("{}-source", job.slug.as_str()), &p));
                match saved {
                    Ok(path) => record.source_patch = path,
                    Err(e) => record.notes.push(format!("the source checkout's changes could not be saved: {e}")),
                }
            }
        }
        Err(e) => errors.push(format!("the check after the run failed, so its writes are unknown: {e}")),
    }
    let takes_a_fix = job.mode == BoxMode::Fix && facts.ran && !record.worktree_changes.is_empty();
    if takes_a_fix {
        let recorded = jobs::register(&job.state_dir, job.record(None, false));
        if let Err(e) = recorded {
            record.notes.push(format!("the fix worktree could not be recorded for `hearth jobs clean`: {e}"));
        }
    } else {
        match save_worktree_changes(job, record.end_tree.as_deref()) {
            Ok(patch) => {
                record.patch = patch;
                match job.remove() {
                    Ok(()) => record.kept = false,
                    Err(e) => record.notes.push(format!("the job's worktree could not be removed: {e}")),
                }
            }
            Err(e) => {
                record.notes.push(format!("the worktree is kept: its changes could not be saved first: {e}"));
                let _ = jobs::register(&job.state_dir, job.record(None, false));
            }
        }
    }
    let error = (!errors.is_empty()).then(|| errors.join("; "));
    (record, error)
}

/// Saves the worktree's changes since the run started as `<job>.patch`, before the worktree is removed; `None` when
/// there are none. Without an end tree from the check, the worktree is snapshotted again.
fn save_worktree_changes(job: &BoxedJob, end_tree: Option<&str>) -> Result<Option<PathBuf>, String> {
    let end = match end_tree {
        Some(t) => t.to_string(),
        None => tree::snapshot(&job.files, true)?,
    };
    let patch = tree::diff_patch(&job.files, &job.start_tree, &end)?;
    jobs::save_patch(&job.state_dir, job.slug.as_str(), &patch)
}

/// What the check after a run found.
struct Found {
    end_tree: String,
    worktree_changes: Vec<String>,
    source_end: String,
    source_changes: Vec<String>,
}

fn detect(job: &BoxedJob) -> Result<Found, String> {
    let end_tree = tree::snapshot(&job.files, true)?;
    let worktree_changes = tree::changed_paths(&job.files, &job.start_tree, &end_tree)?;
    let source_end = tree::snapshot(&job.origin, false)?;
    let source_changes = tree::changed_paths(&job.origin, &job.source_tree, &source_end)?;
    Ok(Found { end_tree, worktree_changes, source_end, source_changes })
}

/// The verdict on what changed, and the job's error when it broke its box.
pub fn verdict(job: &BoxedJob, worktree: &[String], source: &[String]) -> (BoxVerdict, Option<String>) {
    let in_source =
        || format!("in the source checkout {}: {}", job.source.display(), source.join(", "));
    match job.mode {
        BoxMode::Review if worktree.is_empty() && source.is_empty() => (BoxVerdict::Clean, None),
        BoxMode::Review => {
            let mut where_ = Vec::new();
            if !worktree.is_empty() {
                where_.push(format!("in its worktree {}: {}", job.worktree.display(), worktree.join(", ")));
            }
            if !source.is_empty() {
                where_.push(in_source());
            }
            (BoxVerdict::Violated, Some(format!("the agy review changed files, which a review must not: {}", where_.join("; "))))
        }
        BoxMode::Fix if !source.is_empty() => (
            BoxVerdict::Violated,
            Some(format!("the agy fix changed files outside its worktree, {}", in_source())),
        ),
        BoxMode::Fix if worktree.is_empty() => (BoxVerdict::Clean, None),
        BoxMode::Fix => (BoxVerdict::Changed, None),
    }
}
