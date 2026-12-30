//! The gateway's real data source: this machine's descriptor without paths, the sessions of the allow-listed projects
//! and their conversations, Anvil's status read without side effects, and what each plan has left.

use super::acts::{asks_from_afar, Act, Done, DoneWith, Landable, NewSession, NOT_FROM_A_PHONE};
use super::bring_in;
use super::changes::{Stamps, Thing};
use super::conversation::{self, shown};
use super::answers::GatewaySource;
use super::job_projects::JobProjects;
use super::queue::QueueSource;
use super::secrets::hide;
use super::usage;
use crate::anvil::{Slot, SlotState};
use crate::config::HearthConfig;
use crate::db::HearthDb;
use crate::engine::Snapshot;
use crate::machine::{self, MachineDescriptor, MachineProject, ProviderProbe};
use crate::model::{LiveStatus, Provider, QuestionPrompt, SessionRecord, SessionStatus, WorkspaceSnapshot};
use crate::model_catalog::{by_effort, split_effort, with_effort, Effort, ModelOption};
use crate::holder::{self, HeldLook, HeldNow, HeldTask};
use crate::ledger::Ledger;
use crate::paths::HearthPaths;
use crate::run_control::RunControl;
use crate::path_key::{canonical_path, is_within, path_parts};
use crate::run_mode::RunMode;
use crate::runner::{is_slash_command, Ask, AskKind, AskReply, RunEvent, RunRequest};
use crate::serve::StatusView;
use crate::session_guard;
use crate::HearthEngine;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::{Duration, Instant, SystemTime};

/// The descriptor as the gateway shows it: no project path anywhere, and no word of a private project.
/// `probes_ready` false: the provider probes have not finished yet, so `providers` is empty and says so.
pub fn gateway_env(d: &MachineDescriptor, probes_ready: bool) -> Value {
    let projects: Vec<Value> = d
        .projects
        .iter()
        .filter(|p| !p.private)
        .map(|p| json!({"name": p.name, "spawn": p.spawn.label(), "private": false}))
        .collect();
    json!({
        "name": d.name,
        "os": {"family": d.os.family, "version": d.os.version},
        "hearth_version": d.hearth_version,
        "providers_state": if probes_ready { "ready" } else { "unknown" },
        "providers": d.providers.iter().map(|p| json!({
            "provider": p.provider, "installed": p.installed, "logged_in": p.logged_in, "version": p.version,
        })).collect::<Vec<_>>(),
        "projects": projects,
        "max_sessions": d.max_sessions,
        "sessions_running": d.sessions_running,
        "anvil": d.anvil.as_ref().map(|a| json!({"running": a.running, "queued": a.queued, "deferred": a.deferred})),
    })
}

/// The project a folder belongs to, unless that is private: by whole path components, never a string prefix, and the
/// longest project path wins (the shared matcher in `path_key`). A project with no path has no folders.
/// A git worktree outside the project folder inherits its main repository's project, provided neither the worktree
/// folder nor the main repository is private or hidden.
pub(super) fn allowed_by_folder<'a>(dir: &Path, projects: &'a [MachineProject]) -> Option<&'a MachineProject> {
    if leads_into_a_private_one(dir, projects) {
        return None;
    }
    let direct = crate::path_key::project_for_path(dir, projects).or_else(|| project_for_real(dir, projects));
    if direct.is_some_and(|p| p.private) {
        return None;
    }
    let main = dir.exists().then(|| crate::repo::main_folder(dir)).flatten();
    if let Some(ref m) = main {
        // When `dir` is a separate worktree outside `m`, a private main repository always wins.
        if !is_within(&real_parts(dir), &real_parts(m))
            && (leads_into_a_private_one(m, projects)
                || crate::path_key::project_for_path(m, projects)
                    .or_else(|| project_for_real(m, projects))
                    .is_some_and(|p| p.private))
        {
            return None;
        }
    }
    if let Some(p) = direct {
        return Some(p);
    }
    let m = main?;
    crate::path_key::project_for_path(&m, projects)
        .or_else(|| project_for_real(&m, projects))
        .filter(|p| !p.private && !leads_into_a_private_one(&m, projects))
}

/// Same as `path_key::project_for_path`, comparing canonical paths so Windows 8.3 short paths match git's long paths.
fn project_for_real<'a>(dir: &Path, projects: &'a [MachineProject]) -> Option<&'a MachineProject> {
    let dir = real_parts(dir);
    projects
        .iter()
        .filter(|p| !p.path.trim().is_empty())
        .filter_map(|p| {
            let root = real_parts(Path::new(p.path.trim()));
            is_within(&dir, &root).then_some(((root.len(), p.private), p))
        })
        .max_by_key(|(k, _)| *k)
        .map(|(_, p)| p)
}

/// Whether `path` lies in a private project, as it is written or by where its links lead.
fn is_private_folder(path: &Path, projects: &[MachineProject]) -> bool {
    leads_into_a_private_one(path, projects) || crate::path_key::project_for_path(path, projects).is_some_and(|p| p.private)
}

/// Whether the phone may see `rel`, a file of the checkout at `top`. A private folder is one of the project's own, and `main`
/// is the project's own folder: in a worktree the same files lie elsewhere, so both places are asked. That also holds for a
/// file that is deleted.
pub(super) fn is_shown(rel: &Path, main: &Path, top: &Path, projects: &[MachineProject]) -> bool {
    let places = [main.join(rel), top.join(rel)];
    places.iter().any(|at| allowed_by_folder(at, projects).is_some()) && !places.iter().any(|at| is_private_folder(at, projects))
}

/// The project's own folder for the checkout at `top`: the same one, unless that is a worktree.
fn main_of(top: &Path) -> PathBuf {
    crate::repo::main_folder(top).unwrap_or_else(|| top.to_path_buf())
}

/// Whether the folder is really in a private project, by a link in its path or in the one the settings name.
fn leads_into_a_private_one(dir: &Path, projects: &[MachineProject]) -> bool {
    if projects.iter().all(|p| !p.private) {
        return false;
    }
    let dir = real_parts(dir);
    let real = projects.iter().filter(|p| !p.path.is_empty()).map(|p| (real_parts(Path::new(&p.path)), p.private));
    real.filter(|(root, _)| is_within(&dir, root)).max_by_key(|(root, private)| (root.len(), *private)).is_some_and(|(_, private)| private)
}

/// The folder a path leads to, looked up once a minute: every answer asks for those of all sessions.
fn real_parts(path: &Path) -> Arc<Vec<String>> {
    type Known = HashMap<PathBuf, (Instant, Arc<Vec<String>>)>;
    static KNOWN: LazyLock<Mutex<Known>> = LazyLock::new(Mutex::default);
    let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((at, parts)) = known.get(path) {
        if at.elapsed() < Duration::from_secs(60) {
            return Arc::clone(parts);
        }
    }
    if known.len() > 5_000 {
        known.clear();
    }
    let parts = Arc::new(path_parts(&canonical_path(path)));
    known.insert(path.to_path_buf(), (Instant::now(), Arc::clone(&parts)));
    parts
}

/// The project with that name, unless a private one has it too: a name alone does not tell which of them is meant.
fn allowed_by_name<'a>(name: &str, projects: &'a [MachineProject]) -> Option<&'a MachineProject> {
    let name = name.trim().to_lowercase();
    let folder = |p: &MachineProject| Path::new(&p.path).file_name().is_some_and(|n| n.to_string_lossy().to_lowercase() == name);
    let mut same = projects.iter().filter(|p| p.display_name().to_lowercase() == name || (p.private && folder(p)));
    let first = same.next().filter(|p| !p.private)?;
    same.all(|p| !p.private).then_some(first)
}

/// Whether a session in `folder` belongs to a project that is not private: by name only when it has no folder.
fn is_allowed(folder: Option<&Path>, name: &str, projects: &[MachineProject]) -> bool {
    match folder {
        Some(dir) => allowed_by_folder(dir, projects).is_some(),
        None => allowed_by_name(name, projects).is_some(),
    }
}

fn on_allow_list(s: &SessionRecord, projects: &[MachineProject]) -> bool {
    is_allowed(s.cwd.as_deref(), &s.repo, projects)
}

/// The title the desktop app shows. It can be the first message; the phone may read that anyway.
pub(super) fn title_of(s: &SessionRecord) -> String {
    shown(&s.display_title(), 72).0
}

/// The project's name as sessions and runs have it: its folder's.
fn folder_name(root: &Path) -> String {
    root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn is_working(s: &SessionRecord) -> bool {
    let busy = s.live.as_ref().is_some_and(|l| l.status == LiveStatus::Busy);
    busy || matches!(s.status, SessionStatus::Answering | SessionStatus::ToolUse(_))
}

/// Whether a session's last turn has ended (not merely quiet in the middle of a build or tool call).
/// Without a live registry entry, a session whose last recorded step is `"user"` or `"tool"` may still be running a
/// slow command rather than finished.
fn turn_ended(s: &SessionRecord) -> bool {
    let waiting = !s.pending_questions.is_empty() || matches!(s.status, SessionStatus::Waiting);
    !is_working(s) && !waiting && (s.live.is_some() || !matches!(s.last_role.as_str(), "user" | "tool"))
}

/// The short line the desktop app shows for what a session does now; `None` when it does nothing.
fn doing(s: &SessionRecord) -> Option<String> {
    if !s.pending_questions.is_empty() || matches!(s.status, SessionStatus::Waiting) {
        return Some("Waiting for your answer".into());
    }
    is_working(s).then(|| s.work.doing.as_deref().map_or_else(|| "Thinking".to_string(), hide))
}

/// Title, project, provider, state, what it does now, whether a question waits, last activity. Never a message or a
/// path. Only sessions of allow-listed projects (an empty list means none).
pub fn session_rows(sessions: &[SessionRecord], projects: &[MachineProject], now: DateTime<Utc>) -> Value {
    let rows: Vec<Value> = sessions
        .iter()
        .filter(|s| on_allow_list(s, projects))
        .map(|s| {
            json!({
                "id": s.id,
                "title": title_of(s),
                "project": s.repo,
                "provider": s.provider.db_text(),
                "state": s.status.human_label(),
                "active": s.status.is_active(),
                "needs_you": matches!(s.status, SessionStatus::Waiting),
                "last_activity": s.updated_at.unwrap_or(now).to_rfc3339(),
                "doing": doing(s),
                "question": !s.pending_questions.is_empty(),
                "ended": turn_ended(s),
            })
        })
        .collect();
    json!({ "sessions": rows })
}

const MAX_QUESTIONS: usize = 4;
const MAX_OPTIONS: usize = 6;

fn questions(s: &SessionRecord) -> Vec<Value> {
    let options = |all: &[String]| all.iter().take(MAX_OPTIONS).map(|o| shown(o, 200).0).collect::<Vec<_>>();
    let one = |q: &QuestionPrompt| json!({"text": shown(&q.question, 1_000).0, "options": options(&q.options)});
    s.pending_questions.iter().take(MAX_QUESTIONS).map(one).collect()
}

/// Maximum files listed in `/diff` and maximum bytes of unified patch returned to a phone.
pub(super) const MAX_DIFF_FILES: usize = 200;
const MAX_DIFF_PATCH_BYTES: usize = 64 * 1024;
/// Raw patch bytes scanned by `hide` before truncation (dropped at a line boundary so keys are never split).
const MAX_RAW_PATCH_BYTES: usize = 256 * 1024;
/// Cached TTL for `/projects` so repeated phone opens do not hammer git.
const PROJECTS_TTL: Duration = Duration::from_secs(15);

/// Counts dirty entries in `checkout` that the phone may see (never files in private/hidden subfolders, wherever the
/// checkout lies).
fn allowed_dirty_count(checkout: &Path, raw: Option<usize>, projects: &[MachineProject]) -> Option<usize> {
    let n = raw?;
    if n == 0 || !projects.iter().any(|p| p.private) {
        return Some(n);
    }
    let top = crate::git::top_of(checkout);
    let main = main_of(&top);
    let sees = |rel: &Path| is_shown(rel, &main, &top, projects);
    let holds_a_private_one = |rel: &Path| {
        let places = [real_parts(&main.join(rel)), real_parts(&top.join(rel))];
        let mut private = projects.iter().filter(|p| p.private && !p.path.is_empty()).map(|p| real_parts(Path::new(&p.path)));
        private.any(|root| places.iter().any(|at| is_within(&root, at)))
    };
    let counts = |rel: &PathBuf| {
        let name = rel.to_string_lossy();
        if !name.ends_with('/') || !holds_a_private_one(rel) {
            return sees(rel);
        }
        // git names a new folder and not what is in it, and that may be the private one alone.
        let files = crate::git::git(&top, &["ls-files", "--others", "--exclude-standard", "-z", "--", &name]);
        files.is_ok_and(|all| all.split('\0').any(|f| !f.is_empty() && sees(Path::new(f))))
    };
    let dirty = crate::git::dirty_paths(&top)?;
    Some(dirty.iter().filter(|rel| counts(rel)).count())
}

/// Allowed projects with their default branch, main dirty count, and worktree health (never local paths).
pub(super) fn projects_view(
    projects: &[MachineProject],
    tracked: &[crate::db::TrackedWorktree],
    sessions: &[SessionRecord],
) -> Value {
    let mut allowed_ids: HashSet<&str> = HashSet::new();
    let mut by_cwd: HashMap<String, (&str, Option<DateTime<Utc>>)> = HashMap::new();
    for s in sessions.iter().filter(|s| on_allow_list(s, projects)) {
        allowed_ids.insert(s.id.as_str());
        if let Some(cwd) = s.cwd.as_deref() {
            let key = crate::repo::normalize_path_key(cwd);
            let replace = by_cwd.get(&key).is_none_or(|(_, prev)| s.updated_at > *prev);
            if replace {
                by_cwd.insert(key, (s.id.as_str(), s.updated_at));
            }
        }
    }
    let mut out = Vec::new();
    for p in projects.iter().filter(|p| !p.private) {
        let dir = Path::new(&p.path);
        // Only main repository roots (`.git` directory, not worktree `.git` files) are listed as projects.
        if !dir.is_dir() || !dir.join(".git").is_dir() || allowed_by_folder(dir, projects).is_none() {
            continue;
        }
        let Ok(summary) = crate::git::project_worktrees(dir, tracked) else {
            continue;
        };
        let worktrees: Vec<Value> = summary
            .worktrees
            .into_iter()
            .filter(|w| allowed_by_folder(&w.path, projects).is_some())
            .map(|w| {
                let session_id = w
                    .session_id
                    .filter(|id| allowed_ids.contains(id.as_str()))
                    .or_else(|| {
                        let key = crate::repo::normalize_path_key(&w.path);
                        by_cwd.get(&key).map(|(id, _)| (*id).to_string())
                    });
                let dirty = allowed_dirty_count(&w.path, w.dirty, projects);
                json!({
                    "slug": shown(&w.slug, 64).0,
                    "branch": shown(&w.branch, 96).0,
                    "session_id": session_id,
                    "dirty": dirty,
                    "ahead": w.ahead,
                    "behind": w.behind,
                    "merged": w.merged,
                    "own": w.own,
                })
            })
            .collect();
        let main_dirty = allowed_dirty_count(dir, summary.main_dirty, projects);
        out.push(json!({
            "name": shown(&p.display_name(), 64).0,
            "default_branch": summary.default_branch.as_deref().map(|b| shown(b, 64).0),
            "main_dirty": main_dirty,
            "worktrees": worktrees,
        }));
    }
    json!({ "projects": out })
}

/// Resolves an allowed main repository root by its displayed project name (never private, never ambiguous, never a worktree).
pub(super) fn allowed_project_root<'a>(project: &str, projects: &'a [MachineProject]) -> Option<(&'a MachineProject, PathBuf)> {
    let wanted = project.trim().to_lowercase();
    let mut matches = projects.iter().filter(|p| {
        !p.private && p.display_name().to_lowercase() == wanted
    });
    let first = matches.next()?;
    // Refuse ambiguous names when two allowed projects share the same display name (M4).
    if matches.next().is_some() {
        return None;
    }
    let p = allowed_by_name(project, projects)?;
    if p.path != first.path {
        return None;
    }
    let dir = PathBuf::from(&p.path);
    if !dir.is_dir() || !dir.join(".git").is_dir() || allowed_by_folder(&dir, projects).is_none() {
        return None;
    }
    Some((p, dir))
}

/// Lists one directory inside an allow-listed project, filtering out private subfolders BEFORE status rollup and BEFORE
/// the entry cap so private subfolders never leak into parent status badges or entry counts.
pub(super) fn project_files_view(projects: &[MachineProject], project: &str, rel: &str) -> Option<Value> {
    let (p, dir) = allowed_project_root(project, projects)?;
    let top = crate::git::top_of(&dir);
    let clean_sub = crate::git::clean_repo_rel_path(rel, true).ok()?;
    if !clean_sub.is_empty() && allowed_by_folder(&top.join(&clean_sub), projects).is_none() {
        return None;
    }
    let listing = crate::git::list_repo_dir_filtered(&top, &clean_sub, |path| {
        allowed_by_folder(path, projects).is_some()
    })
    .ok()?;
    let rows: Vec<Value> = listing
        .entries
        .into_iter()
        .map(|e| {
            json!({
                "name": shown(&e.name, 120).0,
                "path": shown(&e.path, 300).0,
                "is_dir": e.is_dir,
                "size": e.size,
                "status": e.status.map(|s| s.code()),
                "sensitive": e.sensitive,
            })
        })
        .collect();
    Some(json!({
        "project": shown(&p.display_name(), 64).0,
        "path": shown(&clean_sub, 300).0,
        "entries": rows,
        "truncated": listing.truncated,
    }))
}

/// Bounded read-only preview of one repo-relative file inside an allow-listed project.
/// Hides sensitive files (including canonical/alias spellings) without reading them, refuses gitignored files,
/// drops any partial trailing line before hiding secrets, and rejects private subfolders.
pub(super) fn project_file_view(projects: &[MachineProject], project: &str, rel: &str) -> Option<Value> {
    let (p, dir) = allowed_project_root(project, projects)?;
    let top = crate::git::top_of(&dir);
    let clean = crate::git::clean_repo_rel_path(rel, false).ok()?;
    if allowed_by_folder(&top.join(&clean), projects).is_none() {
        return None;
    }
    if crate::git::is_sensitive_file(&clean) {
        return Some(json!({
            "project": shown(&p.display_name(), 64).0,
            "path": shown(&clean, 300).0,
            "text": Value::Null,
            "binary": false,
            "sensitive": true,
            "truncated": false,
            "size": 0,
            "note": "File hidden for a key or environment file.",
        }));
    }
    let preview = crate::git::read_repo_file(&top, &clean, MAX_RAW_PATCH_BYTES).ok()?;
    // Also verify the resolved canonical path stays inside an allowed folder (catches internal symlinks into private subfolders).
    if allowed_by_folder(&top.join(&preview.path), projects).is_none() {
        return None;
    }
    if preview.sensitive {
        return Some(json!({
            "project": shown(&p.display_name(), 64).0,
            "path": shown(&preview.path, 300).0,
            "text": Value::Null,
            "binary": false,
            "sensitive": true,
            "truncated": false,
            "size": 0,
            "note": "File hidden for a key or environment file.",
        }));
    }
    let (text, truncated, note) = if preview.binary {
        (Value::Null, false, Some("Binary file cannot be shown as text."))
    } else if let Some(raw) = preview.text {
        // If `read_repo_file` hit the 256 KB cap mid-line, drop the partial trailing line before `hide` runs (L9).
        let safe_raw = if preview.truncated {
            match raw.rfind('\n') {
                Some(i) => &raw[..=i],
                None => "",
            }
        } else {
            &raw
        };
        let (clean_text, cut) = sanitize_patch(safe_raw);
        let truncated = preview.truncated || cut;
        let note = truncated.then_some("Showing the first part of a long file.");
        (json!(clean_text), truncated, note)
    } else {
        (Value::Null, false, Some("Could not read this file."))
    };
    Some(json!({
        "project": shown(&p.display_name(), 64).0,
        "path": shown(&preview.path, 300).0,
        "text": text,
        "binary": preview.binary,
        "sensitive": preview.sensitive,
        "truncated": truncated,
        "size": preview.size,
        "note": note,
    }))
}

/// Shared privacy-filtered diff builder for both session checkouts (`GET /diff`) and project main checkouts (`GET /project/diff`).
fn checkout_diff(
    checkout: &Path,
    id: &str,
    project_name: &str,
    projects: &[MachineProject],
    file: Option<&str>,
) -> Option<Value> {
    if !checkout.is_dir() || crate::git::git(checkout, &["rev-parse", "--is-inside-work-tree"]).is_err() {
        return Some(json!({
            "id": id,
            "project": shown(project_name, 64).0,
            "branch": Value::Null,
            "base": Value::Null,
            "files": [],
            "total_files": 0,
            "note": "This folder is not a git repository.",
        }));
    }
    let top = crate::git::top_of(checkout);
    let branch = crate::git::git(&top, &["rev-parse", "--abbrev-ref", "HEAD"])
        .ok()
        .map(|b| b.trim().to_string())
        .filter(|b| !b.is_empty() && b != "HEAD");
    let default_b = crate::git::default_branch(&top);
    let (base_ref, base_label) = match default_b.as_deref() {
        Some(b) if crate::git::git(&top, &["merge-base", &format!("refs/heads/{b}"), "HEAD"]).is_ok() => {
            (b.to_string(), b.to_string())
        }
        _ => ("HEAD".to_string(), "the last commit".to_string()),
    };
    let Ok(changes) = crate::git::session_changes(&top, &base_ref) else {
        return Some(json!({
            "id": id,
            "project": shown(project_name, 64).0,
            "branch": branch.as_deref().map(|b| shown(b, 96).0),
            "base": shown(&base_label, 64).0,
            "files": [],
            "total_files": 0,
            "note": "Could not read git changes for this folder.",
        }));
    };
    let main = main_of(&top);
    let sees = |rel: &Path| is_shown(rel, &main, &top, projects);
    // Filter every changed file against the allow-list before counting, listing, or patching.
    let allowed_files: Vec<(&crate::git::FileChange, String)> = changes
        .files
        .iter()
        .filter(|f| sees(&f.path))
        .map(|f| (f, f.path.to_string_lossy().replace('\\', "/")))
        .collect();
    if let Some(rel) = file {
        let wanted = rel.replace('\\', "/");
        if !allowed_files.iter().any(|(_, p)| p == &wanted) {
            return None;
        }
    }
    let total_files = allowed_files.len();
    let files: Vec<Value> = allowed_files
        .iter()
        .take(MAX_DIFF_FILES)
        .map(|(f, path)| {
            json!({
                "path": shown(path, 300).0,
                "added": f.added,
                "removed": f.removed,
            })
        })
        .collect();
    let mut out = json!({
        "id": id,
        "project": shown(project_name, 64).0,
        "branch": branch.as_deref().map(|b| shown(b, 96).0),
        "base": shown(&base_label, 64).0,
        "files": files,
        "total_files": total_files,
    });
    if let Some(rel) = file {
        let wanted = rel.replace('\\', "/");
        if crate::git::is_sensitive_file(&wanted) {
            out["file"] = json!(shown(&wanted, 300).0);
            out["note"] = json!("Patch hidden for a key or environment file.");
            return Some(out);
        }
        // A patch can name more than its file: the old name of a moved one, or a folder that the file took the place of.
        let names = || crate::git::git(&top, &["diff", "--name-only", "--no-renames", "-z", &changes.fork_point, "--", &wanted]);
        let sees_all = || names().is_ok_and(|all| all.split('\0').filter(|f| !f.is_empty()).all(|f| sees(Path::new(f))));
        if projects.iter().any(|p| p.private) && !sees_all() {
            out["file"] = json!(shown(&wanted, 300).0);
            out["note"] = json!("Patch hidden: it also touches files not shown to this phone.");
            return Some(out);
        }
        match crate::git::session_patch(&top, &changes.fork_point, Some(Path::new(&wanted))) {
            Ok(raw) => {
                let (patch, truncated) = sanitize_patch(&raw);
                out["file"] = json!(shown(&wanted, 300).0);
                out["patch"] = json!(patch);
                out["truncated"] = json!(truncated);
            }
            Err(_) => {
                out["file"] = json!(shown(&wanted, 300).0);
                out["note"] = json!("Could not read the patch for this file.");
            }
        }
    }
    Some(out)
}

/// Direct diff of an allow-listed project's main checkout (no open session required).
pub(super) fn project_diff_view(projects: &[MachineProject], project: &str, file: Option<&str>) -> Option<Value> {
    let (p, dir) = allowed_project_root(project, projects)?;
    checkout_diff(&dir, "", &p.display_name(), projects, file)
}

/// Whether an agent works in `folder` or in a folder of it, or has a session open there. `busy`: sessions that a held run
/// works for. `held_in`: folders where one works.
pub(super) fn is_in_use(folder: &Path, sessions: &[SessionRecord], busy: &HashSet<String>, held_in: &[PathBuf]) -> bool {
    let root = real_parts(folder);
    let inside = |dir: &Path| is_within(&real_parts(dir), &root);
    let open = |s: &SessionRecord| s.status.is_active() || s.live.is_some() || busy.contains(&s.id);
    held_in.iter().any(|dir| inside(dir)) || sessions.iter().any(|s| open(s) && s.cwd.as_deref().is_some_and(inside))
}

/// Safely cleans a clean, merged, Hearth-owned worktree of an allow-listed project from a phone (never `force`).
/// Never returns raw git errors (which can contain local folder paths) and checks sessions inside subfolders, live
/// processes (`s.live.is_some()`), held runs, and starting runs. `free` is given the folder just before it goes: Windows
/// removes none that a program is in.
pub(super) fn clean_project_worktree(
    projects: &[MachineProject],
    sessions: &[SessionRecord],
    extra_busy_ids: &HashSet<String>,
    project: &str,
    branch: &str,
    free: impl FnOnce(&Path),
) -> Result<(crate::git::CleanOutcome, String), (u16, String)> {
    let (_, dir) = allowed_project_root(project, projects).ok_or_else(|| (404, "not found".to_string()))?;
    let summary = crate::git::project_worktrees(&dir, &[])
        .map_err(|_| (500, "Could not check this project's worktrees.".to_string()))?;
    let wt = summary
        .worktrees
        .into_iter()
        .find(|w| w.branch == branch && w.own && allowed_by_folder(&w.path, projects).is_some())
        .ok_or_else(|| (404, "worktree not found".to_string()))?;
    if wt.dirty != Some(0) {
        return Err((409, "Worktree has uncommitted changes and cannot be cleaned from a phone.".into()));
    }
    if !wt.merged {
        return Err((409, "Only merged Hearth worktrees can be cleaned from a phone.".into()));
    }
    if is_in_use(&wt.path, sessions, extra_busy_ids, &[]) {
        return Err((409, "A session is still open in this worktree.".into()));
    }
    free(&wt.path);
    let out = crate::git::cleanup_branch_report(&dir, branch, true, false)
        .map_err(|_| (409, "Could not remove this worktree. A program on the PC may still have it open.".to_string()))?;
    let msg = if out.branch_deleted {
        format!("Cleaned worktree and deleted merged branch {branch}.")
    } else {
        format!("Cleaned worktree (branch {branch} kept).")
    };
    Ok((out, msg))
}

/// Sanitizes a unified patch or file preview safely: caps raw input at a line boundary, hides secrets FIRST, removes
/// unsafe control and bidi override characters, and finally truncates to `MAX_DIFF_PATCH_BYTES` at a line boundary.
fn sanitize_patch(raw: &str) -> (String, bool) {
    let (bounded, mut truncated) = if raw.len() > MAX_RAW_PATCH_BYTES {
        let mut end = MAX_RAW_PATCH_BYTES;
        while end > 0 && !raw.is_char_boundary(end) {
            end -= 1;
        }
        // Drop any partial trailing line so a secret crossing the cap is never passed half-cut to `hide`.
        let cut_at = raw[..end].rfind('\n').map(|i| i + 1).unwrap_or(0);
        (&raw[..cut_at], true)
    } else {
        (raw, false)
    };
    let hidden = hide(bounded);
    let cleaned: String = hidden
        .chars()
        .filter(|&c| {
            c == '\n'
                || c == '\t'
                || (!c.is_control()
                    && !matches!(c, '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'))
        })
        .collect();
    if cleaned.len() > MAX_DIFF_PATCH_BYTES {
        truncated = true;
        let mut end = MAX_DIFF_PATCH_BYTES;
        while end > 0 && !cleaned.is_char_boundary(end) {
            end -= 1;
        }
        let cut_at = cleaned[..end].rfind('\n').map(|i| i + 1).filter(|&i| i > 0).unwrap_or(end);
        (cleaned[..cut_at].to_string(), truncated)
    } else {
        (cleaned, truncated)
    }
}

/// Changed files (and optional bounded unified patch for one repo-relative file) of an allow-listed session.
pub(super) fn session_diff(
    sessions: &[SessionRecord],
    projects: &[MachineProject],
    id: &str,
    file: Option<&str>,
) -> Option<Value> {
    let s = sessions.iter().find(|s| s.id == id).filter(|s| on_allow_list(s, projects))?;
    let Some(checkout) = s.cwd.as_deref() else {
        return Some(json!({
            "id": s.id,
            "project": s.repo,
            "branch": Value::Null,
            "base": Value::Null,
            "files": [],
            "total_files": 0,
            "note": "This session is not in a git folder.",
        }));
    };
    checkout_diff(checkout, &s.id, &s.repo, projects, file)
}

const ONLY_ON_THE_PC: &str = "The text of this conversation can only be read on the PC.";

/// One conversation. `None`: no such session, or one the phone may not see; the caller cannot tell which.
pub fn session_page(
    sessions: &[SessionRecord],
    projects: &[MachineProject],
    id: &str,
    after: Option<u64>,
) -> Option<Value> {
    session_page_with_thoughts(sessions, projects, id, after, false)
}

fn session_page_with_thoughts(
    sessions: &[SessionRecord],
    projects: &[MachineProject],
    id: &str,
    after: Option<u64>,
    thoughts: bool,
) -> Option<Value> {
    let s = sessions.iter().find(|s| s.id == id).filter(|s| on_allow_list(s, projects))?;
    let mut v = json!({
        "id": s.id,
        "title": title_of(s),
        "project": s.repo,
        "provider": s.provider.db_text(),
        "state": s.status.human_label(),
        "doing": doing(s),
        "questions": questions(s),
        "items": [], "next": after, "more": false, "older": false, "fresh": false,
    });
    match s.source_path.as_deref().map(|p| conversation::read(p, s.provider, after, thoughts)) {
        Some(Ok(page)) => {
            v["items"] = Value::Array(page.items);
            v["next"] = json!(page.next);
            v["more"] = json!(page.more);
            v["older"] = json!(page.older);
            v["fresh"] = json!(page.fresh);
        }
        Some(Err(_)) => v["note"] = json!("The conversation could not be read. Try again."),
        None => v["note"] = json!(ONLY_ON_THE_PC),
    }
    Some(v)
}

/// What a run waits for, as the phone shows it. `whole`: nothing of it is hidden or cut, so it can be allowed from there.
fn ask_view(ask: &Ask) -> Value {
    let (detail, was_cut) = shown(&ask.detail, 4_000);
    let kind = match &ask.kind {
        AskKind::Permission => "permission",
        AskKind::Plan => "plan",
        AskKind::Questions(_) => "questions",
    };
    let questions: Vec<Value> = match &ask.kind {
        AskKind::Questions(all) => all
            .iter()
            .map(|q| {
                let options: Vec<Value> = q.options.iter().take(MAX_OPTIONS).map(|(label, means)| json!({"label": shown(label, 200).0, "means": shown(means, 300).0})).collect();
                json!({"text": shown(&q.question, 1_000).0, "options": options, "multi": q.multi})
            })
            .collect(),
        _ => Vec::new(),
    };
    let whole = !was_cut && detail == ask.detail && !ask.is_cut() && shown(&ask.wants, 300).0 == ask.wants;
    json!({"id": ask.id, "kind": kind, "wants": shown(&ask.wants, 300).0, "detail": detail, "whole": whole, "questions": questions})
}

fn stamp_of(of: impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    of.hash(&mut h);
    h.finish()
}

/// Whether its transcript grows now, as far as the last scan knows.
fn is_streaming(s: &SessionRecord) -> bool {
    s.status.is_active() || is_working(s)
}

/// How long the transcript is and when it was last written: that tells of new words before the next scan does.
fn written(s: &SessionRecord) -> Option<(u64, Option<SystemTime>)> {
    let file = std::fs::metadata(s.source_path.as_deref()?).ok()?;
    Some((file.len(), file.modified().ok()))
}

/// A stamp for the list and one for each session the phone may see. A new message alone changes its own session's stamp,
/// not the list's. Only of a session at work is the transcript looked at: there can be thousands of others.
pub(super) fn session_stamps(sessions: &[SessionRecord], projects: &[MachineProject]) -> Stamps {
    let mut list = DefaultHasher::new();
    let mut stamps = Stamps::new();
    for s in sessions.iter().filter(|s| on_allow_list(s, projects)) {
        let row = (&s.id, title_of(s), &s.repo, s.status.human_label(), doing(s), s.pending_questions.len(), turn_ended(s));
        row.hash(&mut list);
        let text = if is_streaming(s) { written(s) } else { None };
        stamps.insert(Thing::Session(s.id.clone()), stamp_of((row, s.updated_at, s.turn_count, &s.last_message, text)));
    }
    stamps.insert(Thing::Sessions, list.finish());
    stamps
}

/// Live jobs shown at most; the counts beside them are of all.
const MAX_LIVE_JOBS: usize = 40;
const MAX_ENDED_JOBS: usize = 6;

/// A job and its place in line, if it waits.
type PlacedJob = (Slot, Option<usize>);

/// Another number whenever a job of an allowed project joined, started, moved in line or ended. A private job's own moves
/// and the agents' mail change nothing here: a phone must not learn from it when they happen.
pub(super) fn queue_stamp(jobs: &[PlacedJob], projects: &JobProjects) -> u64 {
    let named = jobs.iter().filter(|(job, _)| projects.of(job).is_some());
    stamp_of(named.map(|(job, position)| (job.id, job.state, position)).collect::<Vec<_>>())
}

/// Anvil's queue for the phone: who, which project (by its name in the settings), what kind and how long. Never the
/// command, a path or a process id. A job that may not be named keeps its place in the queue. It says `private` whether
/// its project is a private one or an unknown one: the difference would tell that a private project exists.
pub(super) fn anvil_view(s: &StatusView, projects: &JobProjects, now: DateTime<Utc>) -> Value {
    let last = |path: &str| -> String {
        let name = path.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or_default();
        name.chars().take(60).collect()
    };
    let row = |v: &crate::serve::SlotView| {
        let s = &v.slot;
        let project = projects.of(s);
        json!({
            "id": s.id,
            "state": s.state.as_str(),
            "position": v.position,
            "who": project.map(|_| last(&s.holder)).unwrap_or_default(),
            "project": project.map(|p| p.display_name()).unwrap_or_default(),
            "private": project.is_none(),
            "kind": s.kind.as_str(),
            "secs": crate::serve::HoldAge::of(s, now).held_secs,
            "expected": s.expected_secs,
            "tonight": v.deferred.is_some(),
        })
    };
    let (live, ended): (Vec<_>, Vec<_>) = s.slots.iter().partition(|v| v.slot.state.is_live());
    let mut live = live;
    live.sort_by_key(|v| (v.slot.state != SlotState::Running, v.position, v.slot.id));
    let jobs: Vec<Value> = live.into_iter().take(MAX_LIVE_JOBS).chain(ended.into_iter().take(MAX_ENDED_JOBS)).map(row).collect();
    json!({
        "running": s.summary.in_use.running,
        "queued": s.summary.queued,
        "free_cores": s.summary.free_cores,
        "free_ram_mb": s.summary.free_ram_mb,
        "jobs": jobs,
    })
}

/// How old the stored sessions an answer is made from may be.
const SESSIONS_TTL: Duration = Duration::from_secs(1);
/// While nothing is written to hearth.db the sessions are not read again before this: a waiting phone asks each second.
/// Not longer, as a session that is quiet for a while counts as idle without a word in it.
const SAME_FOR: Duration = Duration::from_secs(5);
/// The page counts on from what it got, so an old answer must not be much older than its own asking.
const ANVIL_TTL: Duration = Duration::from_secs(2);
/// Rebuilt this often (the probes inside are not: see [`PROBE_TTL`]).
const ENV_TTL: Duration = Duration::from_secs(10);
/// Provider probes run the providers' binaries (`--version`), so they are refreshed this rarely, off the request path.
const PROBE_TTL: Duration = Duration::from_secs(10 * 60);

fn empty_snapshot() -> Snapshot {
    Snapshot {
        sessions: Vec::new(),
        repos: Vec::new(),
        gallery: Vec::new(),
        claims: Vec::new(),
        build_lock: None,
        google_quota: Default::default(),
        stats: Default::default(),
    }
}

#[derive(Default)]
struct ProbeCache {
    value: Option<Vec<ProviderProbe>>,
    at: Option<Instant>,
    refreshing: bool,
}

/// Models of one provider that a phone is told of.
const MAX_MODELS: usize = 200;

/// A provider's models as a phone chooses among them. Antigravity lists one for each effort level: a phone sees it once.
fn to_choose(provider: Provider, listed: &[ModelOption]) -> Vec<ModelOption> {
    if provider == Provider::Google { by_effort(listed) } else { listed.to_vec() }
}

/// The levels a model takes, as `/models` tells them and `/session/new` takes them: all of its provider's when the list
/// says nothing. Antigravity's list says it all: a model without levels there has none, and with no model it is the
/// levels that `models` have.
fn efforts_of(provider: Provider, model: Option<&ModelOption>, models: &[ModelOption]) -> Vec<&'static str> {
    let all = Effort::accepted_by(provider).iter().map(|e| e.cli_text());
    let has = |m: &ModelOption, level: &str| m.efforts.iter().flatten().any(|l| l == level);
    let takes = |level: &str| match model {
        Some(m) => has(m, level) || (provider != Provider::Google && m.efforts.is_none()),
        None => provider != Provider::Google || models.iter().any(|m| has(m, level)),
    };
    all.filter(|level| takes(*level)).collect()
}

/// The model and the effort that Antigravity goes on with in a conversation: the choice saved in Hearth, else the model its
/// transcript names (`runs`), as Antigravity forgets it. What was chosen and is not listed goes on as it is: Antigravity
/// says no to it, and does not work with another one unasked.
fn agy_goes_on_with(listed: &[ModelOption], chosen: Option<String>, effort: Option<String>, runs: Option<&str>) -> (Option<String>, Option<String>) {
    let find = |model: &str| {
        let (name, level) = split_effort(model).unwrap_or((model, ""));
        let level = effort.as_deref().or(Some(level).filter(|l| !l.is_empty()));
        with_effort(listed, name, level).or_else(|| listed.iter().find(|m| m.id == model).map(|m| m.id.clone()))
    };
    let of = |id: String| {
        let level = split_effort(&id).map(|(_, level)| level.to_string());
        (Some(id), level)
    };
    match chosen {
        Some(model) => find(&model).map_or((Some(model), effort.clone()), of),
        None => runs.and_then(find).map_or((None, effort.clone()), of),
    }
}

const TAKES_NO_COMMANDS: &str = "From a phone, Antigravity takes no commands. Write it without the / at the start.";
const AGY_NOT_READY: &str = "Antigravity is switched off or not installed on this PC.";

/// A provider's list as `model_lists` saves it.
#[derive(Deserialize)]
struct SavedModels {
    fetched_at: DateTime<Utc>,
    models: Vec<ModelOption>,
}

/// Every provider's saved list by its name, from one look at the file. `saved_models` and `models_are_old` read all of it for
/// each question.
fn all_saved_models(state_dir: &Path) -> HashMap<String, SavedModels> {
    let text = std::fs::read_to_string(state_dir.join("models.json"));
    text.ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

impl SavedModels {
    fn is_old(&self, now: DateTime<Utc>) -> bool {
        now - self.fetched_at > chrono::Duration::hours(crate::model_lists::MODELS_FRESH_HOURS) || self.models.is_empty()
    }
}

/// One provider for `/models`: its saved list, and no word of where its program is. One that a phone cannot begin a session
/// with has no list: it would be sent for nothing.
fn provider_row(provider: Provider, models: &[ModelOption], installed: bool, logged_in: bool, stale: bool) -> Value {
    let label = if provider == Provider::Anthropic { "Claude" } else { provider.label() };
    // Claude is shown as ready before it is found, as it always was.
    let startable = asks_from_afar(provider) && (installed || provider == Provider::Anthropic);
    let models = if startable { to_choose(provider, models) } else { Vec::new() };
    let model = |m: &ModelOption| json!({"id": m.id, "label": shown(&m.label, 120).0, "efforts": efforts_of(provider, Some(m), &models), "older": m.older});
    json!({
        "provider": provider.db_text(),
        "label": shown(label, 64).0,
        "startable": startable,
        "installed": installed,
        "logged_in": logged_in,
        "efforts": efforts_of(provider, None, &models),
        "models": models.iter().take(MAX_MODELS).map(model).collect::<Vec<_>>(),
        "stale": stale,
    })
}

/// The model and the effort to begin a session with, or why this PC does not begin one with those.
fn check_choice(listed: &[ModelOption], wanted: &NewSession) -> Result<(Option<String>, Option<String>), (u16, String)> {
    let models = to_choose(wanted.provider, listed);
    let model = match wanted.model.as_deref() {
        None => None,
        Some(id) => Some(models.iter().find(|m| m.id == id).ok_or((400u16, "This PC does not list that model. Load the models again.".to_string()))?),
    };
    match wanted.effort.as_deref() {
        Some(effort) if !efforts_of(wanted.provider, model, &models).contains(&effort) => Err((400, "That model does not take this effort.".into())),
        effort => {
            // One that has levels is listed, and run, by its name and its level.
            let own = model.filter(|m| wanted.provider == Provider::Google && m.efforts.is_some()).and_then(|m| with_effort(listed, &m.id, effort));
            let level = own.as_deref().and_then(split_effort).map(|(_, level)| level.to_string());
            Ok((own.or_else(|| wanted.model.clone()), level.or_else(|| wanted.effort.clone())))
        }
    }
}

/// Starts a turn in a program of its own, and gives what it reports.
type Begin = Box<dyn Fn(&HearthPaths, HeldTask) -> Result<Receiver<RunEvent>, String> + Send + Sync>;

fn begin_held(paths: &HearthPaths, task: HeldTask) -> Result<Receiver<RunEvent>, String> {
    let dir = holder::new_held_dir(paths)?;
    let ledger = Ledger::new(paths.clone());
    let (tx, events) = channel();
    std::thread::spawn(move || holder::start_held(&ledger, &dir, task, tx, &RunControl::answering()));
    Ok(events)
}

/// The new session's id once its program names it; `None` when that takes longer than a phone waits. An error: it ended
/// before, so there is no session. What it says of that stays here, as it can name a folder.
fn session_begun(events: &Receiver<RunEvent>) -> Result<Option<String>, ()> {
    let until = Instant::now() + BEGINS_WITHIN;
    loop {
        match events.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok(RunEvent::SessionKnown(id)) => return Ok(Some(id)),
            Ok(RunEvent::Failed(_) | RunEvent::Finished { .. }) | Err(RecvTimeoutError::Disconnected) => return Err(()),
            Ok(_) => {}
            Err(RecvTimeoutError::Timeout) => return Ok(None),
        }
    }
}

/// Takes back a worktree made a moment ago for a session that did not begin. True when it is gone; one in which anything
/// was done stays.
fn take_back(root: &Path, made: &crate::git::SessionWorktree) -> bool {
    let untouched = crate::git::git(&made.path, &["rev-parse", "HEAD"]).is_ok_and(|head| head == made.head);
    untouched && crate::git::cleanup_branch_report(root, &made.branch, true, false).is_ok()
}

/// A session that a phone began, as far as this PC knows it before a scan found it.
struct RecentNew {
    begun: Instant,
    session: SessionRecord,
}

/// How long one is kept: a scan finds it within seconds, unless none is made.
const NEW_FOR: Duration = Duration::from_secs(90);
const MAX_RECENT_NEW: usize = 32;

impl RecentNew {
    /// The run that `request` begins, before its program has named the session.
    fn of(request: &RunRequest, branch: Option<String>) -> SessionRecord {
        let now = Utc::now();
        SessionRecord {
            id: String::new(),
            provider: request.provider,
            model: request.model.clone().unwrap_or_default(),
            // Whole: a key that is cut first is no longer known for one.
            title: hide(request.prompt.lines().next().unwrap_or_default()),
            repo: request.repo.clone(),
            cwd: request.cwd.clone(),
            branch,
            status: SessionStatus::Answering,
            last_role: "user".into(),
            last_message: String::new(),
            recent_messages: Vec::new(),
            started_at: Some(now),
            updated_at: Some(now),
            last_turn_secs: None,
            active_secs: 0.0,
            turn_count: 0,
            tokens: Default::default(),
            images: Vec::new(),
            source_path: None,
            is_subagent: false,
            pending_questions: Vec::new(),
            archived: false,
            pinned: false,
            notes: String::new(),
            parent_session_id: None,
            custom_title: None,
            live: None,
            work: Default::default(),
        }
    }

    /// The session as it is now. Its run tells more, while that goes on.
    fn now(&self, paths: &HearthPaths) -> SessionRecord {
        let mut session = self.session.clone();
        if self.begun.elapsed() >= LOOKS_AT_WORK {
            session.status = SessionStatus::Idle;
        }
        session.source_path = match session.provider {
            Provider::Google => Some(session_guard::agy_transcript(paths, &session.id)).filter(|file| file.is_file()),
            _ => crate::runner::shown_in::transcript(paths, &session.id),
        };
        session
    }
}

/// Runs of phones that may go on at once for a phone to begin one more session.
const MAX_PHONE_RUNS: usize = 3;

/// A session that begins now. It counts until this is dropped.
struct Beginning<'a>(&'a AtomicUsize);

impl Drop for Beginning<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The stored sessions as last read, what [`HearthDb::written`] said just before, and when that was.
struct LastRead {
    written: (i64, i64),
    at: Instant,
    sessions: Arc<Option<WorkspaceSnapshot>>,
}

pub struct LiveSource {
    paths: HearthPaths,
    engine: HearthEngine,
    queue: Box<dyn QueueSource>,
    /// Opened once, on first use, and kept: no migration per request.
    db: Mutex<Option<HearthDb>>,
    probes: Arc<Mutex<ProbeCache>>,
    env_cache: Cache<Value>,
    /// The scan serve stored last; empty when there is none.
    stored: Cache<Arc<Option<WorkspaceSnapshot>>>,
    read: Mutex<Option<LastRead>>,
    anvil_cache: Cache<Value>,
    projects_cache: Cache<Value>,
    held: Mutex<HeldLook>,
    /// Sessions whose turn a phone started a moment ago.
    starting: Mutex<HashSet<String>>,
    /// Sessions whose turn a phone stopped, and when.
    stopped: Mutex<HashMap<String, Instant>>,
    /// Sessions that a phone began a moment ago, by their id: no scan may have found them yet.
    recent_new: Mutex<HashMap<String, RecentNew>>,
    /// How many requests begin a session now.
    beginning: AtomicUsize,
    /// Held by the one that brings work into a main branch: between its last look and the merge no other one moves it.
    landing: Mutex<()>,
    begin: Begin,
}

/// A record that ends in the middle of a turn counts as work for this long (`infer_claude_status`).
const LOOKS_AT_WORK: Duration = Duration::from_secs(30);

/// How long a phone waits to hear that its turn began.
const BEGINS_WITHIN: Duration = Duration::from_secs(8);

impl LiveSource {
    pub fn new(paths: HearthPaths, queue: impl QueueSource + 'static) -> LiveSource {
        // A release that is ended, or panics, drops nothing.
        bring_in::sweep(&paths.hearth_state_dir);
        LiveSource {
            engine: HearthEngine::from_paths(paths.clone()),
            paths,
            queue: Box::new(queue),
            db: Mutex::new(None),
            probes: Arc::new(Mutex::new(ProbeCache::default())),
            env_cache: Cache::default(),
            stored: Cache::default(),
            read: Mutex::default(),
            anvil_cache: Cache::default(),
            projects_cache: Cache::default(),
            held: Mutex::default(),
            starting: Mutex::default(),
            stopped: Mutex::default(),
            recent_new: Mutex::default(),
            beginning: AtomicUsize::new(0),
            landing: Mutex::default(),
            begin: Box::new(begin_held),
        }
    }

    /// With something else in the place of the program that runs a turn.
    #[cfg(test)]
    pub(super) fn beginning_with(self, begin: impl Fn(&HearthPaths, HeldTask) -> Result<Receiver<RunEvent>, String> + Send + Sync + 'static) -> LiveSource {
        LiveSource { begin: Box::new(begin), ..self }
    }

    /// As while another branch is brought in.
    #[cfg(test)]
    pub(super) fn landing_now(&self) -> MutexGuard<'_, ()> {
        self.landing.lock().unwrap()
    }

    /// Runs `f` on the gateway's one database connection.
    fn with_db<R>(&self, f: impl FnOnce(&HearthDb) -> R) -> Option<R> {
        let mut slot = self.db.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() {
            *slot = HearthDb::open(&self.paths).ok();
        }
        slot.as_ref().map(f)
    }

    /// The scan serve already stored. No fallback to a full transcript walk: a request must stay cheap.
    fn stored(&self) -> Arc<Option<WorkspaceSnapshot>> {
        self.stored.get(SESSIONS_TTL, || self.with_db(|db| self.read_if_written(db)).unwrap_or_default())
    }

    fn read_if_written(&self, db: &HearthDb) -> Arc<Option<WorkspaceSnapshot>> {
        let mut last = self.read.lock().unwrap_or_else(PoisonError::into_inner);
        let (written, at) = (db.written(), Instant::now());
        if let Some(l) = last.as_ref().filter(|l| Some(l.written) == written && l.at.elapsed() < SAME_FOR) {
            return Arc::clone(&l.sessions);
        }
        let read = db.load_fast_snapshot(&self.paths);
        let whole = read.is_ok();
        let sessions = Arc::new(read.ok().flatten());
        *last = written.filter(|_| whole).map(|written| LastRead { written, at, sessions: Arc::clone(&sessions) });
        sessions
    }

    fn snapshot(&self) -> Snapshot {
        (*self.stored()).as_ref().map_or_else(empty_snapshot, |ws| self.engine.present(ws, 0.0, None))
    }

    /// Runs `f` on the stored sessions and the projects as the settings have them now: a project made private is gone
    /// from the next answer. Those that a phone began and no scan found yet are among them, and are asked the same.
    fn with_sessions<R>(&self, f: impl FnOnce(&[SessionRecord], &[MachineProject]) -> R) -> R {
        let stored = self.stored();
        let sessions = (*stored).as_ref().map_or(&[][..], |ws| ws.all_sessions.as_slice());
        let mut all = self.not_found_yet(sessions);
        let projects = HearthConfig::load(&self.paths).phone_projects();
        if all.is_empty() {
            return f(sessions, &projects);
        }
        all.extend_from_slice(sessions);
        f(&all, &projects)
    }

    fn recent_new(&self) -> MutexGuard<'_, HashMap<String, RecentNew>> {
        let mut new = self.recent_new.lock().unwrap_or_else(PoisonError::into_inner);
        new.retain(|_, n| n.begun.elapsed() < NEW_FOR);
        new
    }

    /// The sessions that a phone began and `stored` does not have, the newest first.
    fn not_found_yet(&self, stored: &[SessionRecord]) -> Vec<SessionRecord> {
        let new = self.recent_new();
        let mut missing: Vec<&RecentNew> = new.values().filter(|n| !stored.iter().any(|s| s.id == n.session.id)).collect();
        missing.sort_by_key(|n| std::cmp::Reverse(n.begun));
        missing.into_iter().map(|n| n.now(&self.paths)).collect()
    }

    /// Shows a session from now on, before a scan finds it: what it asks first is to be answered at once.
    fn show_new(&self, session: SessionRecord) {
        let mut new = self.recent_new();
        if new.len() >= MAX_RECENT_NEW {
            let oldest = new.iter().min_by_key(|(_, n)| n.begun).map(|(id, _)| id.clone());
            oldest.map(|id| new.remove(&id));
        }
        new.insert(session.id.clone(), RecentNew { begun: Instant::now(), session });
    }

    /// The runs in programs of their own that go on now.
    fn held(&self) -> Vec<HeldNow> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner).now(&self.paths)
    }

    fn was_stopped(&self, id: &str) -> bool {
        let mut stopped = self.stopped.lock().unwrap_or_else(PoisonError::into_inner);
        stopped.retain(|_, at| at.elapsed() < LOOKS_AT_WORK);
        stopped.contains_key(id)
    }

    fn starting(&self) -> MutexGuard<'_, HashSet<String>> {
        self.starting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The session's next turn, with the model, effort and mode it has in Hearth. It never skips the checks, whatever the
    /// PC's own settings say: what it wants to do, it asks.
    fn start_turn(&self, s: &SessionRecord, text: String) -> Done {
        let not_started = |code| Err((code, "The PC could not start it. Look there.".to_string()));
        // Hearth's own program may wait with the conversation open for just this message. To ask for the lock would send it
        // away. The run looks by itself whether that program will do, and takes the lock if not.
        if !holder::has_seat(&self.paths, &s.id) {
            let probe = crate::mailbox::OncePerPass::new(&crate::mailbox::SystemSessionProbe);
            match session_guard::claim_checked(&self.paths, s.provider, &s.id, &session_guard::Check::Resume, &probe, Utc::now()) {
                // The run takes it again.
                Ok(lock) => drop(lock),
                Err(_) => {
                    let waits = session_guard::deliver_to_inbox(&self.paths, s.provider, &s.id, &s.repo, &text, true);
                    return if waits { Ok(Some("It is open in another app. Your message waits there for its next step.".into())) } else { Err((409, "It is in use on the PC.".into())) };
                }
            }
        }
        if !asks_from_afar(s.provider) {
            return Err((409, NOT_FROM_A_PHONE.into()));
        }
        let is_agy = s.provider == Provider::Google;
        if is_agy && !self.agy_is_ready(&HearthConfig::load(&self.paths)) {
            return Err((409, AGY_NOT_READY.into()));
        }
        let runs = s.source_path.as_deref().and_then(crate::transcript_model_id);
        let listed = crate::saved_models(&self.paths.hearth_state_dir, s.provider);
        let own = self.with_db(|db| db.session_run_prefs_now(&s.id, runs.as_deref(), &listed).ok().flatten());
        let mut own = own.flatten().unwrap_or_default();
        if is_agy {
            // It asks over `acp`, which Hearth uses in no other mode.
            if own.mode == RunMode::Plan {
                return Err((409, "This session is set to plan only. From a phone, Antigravity cannot do that. Change it on the PC.".into()));
            }
            (own.model, own.effort) = agy_goes_on_with(&listed, own.model, own.effort, runs.as_deref());
        }
        let request = RunRequest {
            provider: s.provider,
            session_id: Some(s.id.clone()),
            repo: s.repo.clone(),
            cwd: s.cwd.clone(),
            model: own.model,
            effort: own.effort,
            mode: if own.mode == RunMode::Plan { RunMode::Plan } else { RunMode::Default },
            tag: Some(crate::runner::PHONE_TAG.into()),
            prompt: text,
            skip_permissions: false,
            handoff_from: None,
        };
        let task = HeldTask { request, answers: true, sent_at: Utc::now(), model_shown: None };
        let Ok(events) = (self.begin)(&self.paths, task) else { return not_started(503) };
        match events.recv_timeout(BEGINS_WITHIN) {
            Ok(RunEvent::Failed(_)) => not_started(409),
            // It goes on in its own program; nobody listens here.
            _ => Ok(None),
        }
    }

    /// A copy of the project for a new session, on a branch named after what it is asked.
    fn copy_for(&self, wanted: &NewSession, config: &HearthConfig, root: &Path, projects: &[MachineProject]) -> Result<crate::git::SessionWorktree, (u16, String)> {
        let not_made = || (409u16, "The worktree could not be made, so nothing was started. Look on the PC.".to_string());
        // A key in the first line must not become a branch's name.
        let title: String = hide(wanted.prompt.lines().next().unwrap_or_default()).chars().take(48).collect();
        let (slug, made) = crate::git::create_task_worktree(&config.copies_root(&self.paths), config.new_branch_prefix(), root, &title).map_err(|_| not_made())?;
        self.projects_cache.forget();
        if allowed_by_folder(&made.path, projects).is_none() {
            take_back(root, &made);
            return Err(not_made());
        }
        let _ = self.with_db(|db| {
            db.register_worktree(&crate::db::TrackedWorktree {
                path: made.path.clone(),
                repo_name: folder_name(root),
                repo_root: root.to_path_buf(),
                branch: made.branch.clone(),
                slug: slug.as_str().to_string(),
                session_id: None,
                provider: Some(wanted.provider),
                status: crate::db::WorktreeStatus::Active,
                created_at: Utc::now(),
                cleaned_at: None,
            })
        });
        Ok(made)
    }

    /// The folders in which held runs work.
    fn held_in(&self, held: &[HeldNow]) -> Vec<PathBuf> {
        self.at_work(held).into_iter().filter_map(|(task, _)| task.request.cwd).collect()
    }

    /// Counts one more session that begins. `None`: as many runs of phones go on as may.
    fn may_begin(&self) -> Option<Beginning<'_>> {
        let others = self.beginning.fetch_add(1, Ordering::SeqCst);
        let this = Beginning(&self.beginning);
        let mut runs = self.at_work(&self.held());
        runs.retain(|(task, _)| task.request.tag.as_deref() == Some(crate::runner::PHONE_TAG));
        let named = runs.iter().filter(|(_, is_named)| *is_named).count();
        // One that begins now has a request, and soon a folder too: it is one all the same.
        let unnamed = (runs.len() - named).max(others);
        (named + unnamed < MAX_PHONE_RUNS).then_some(this)
    }

    /// The tasks of the runs in `held`, and of any that began a moment ago and has not named its session yet; and whether it
    /// has.
    fn at_work(&self, held: &[HeldNow]) -> Vec<(HeldTask, bool)> {
        const BEGINS: i64 = 30;
        let all = std::fs::read_dir(self.paths.hearth_state_dir.join("held")).into_iter().flatten().flatten().map(|e| e.path());
        all.filter_map(|dir| {
            let task: HeldTask = serde_json::from_slice(&std::fs::read(dir.join("task.json")).ok()?).ok()?;
            let names_none = || !std::fs::read_to_string(dir.join("log.jsonl")).is_ok_and(|log| log.contains("SessionKnown"));
            let begins = || task.request.session_id.is_none() && (Utc::now() - task.sent_at).num_seconds() < BEGINS && names_none();
            let is_named = held.iter().any(|run| run.dir == dir);
            let works = is_named || begins();
            works.then_some((task, is_named))
        })
        .collect()
    }

    /// Looks at a worktree with all that this PC knows of who works where.
    fn with_worktrees<R>(&self, f: impl FnOnce(&bring_in::Now) -> R) -> R {
        let held = self.held();
        let mut busy: HashSet<String> = held.iter().map(|r| r.session.clone()).collect();
        busy.extend(self.starting().iter().cloned());
        let held_in = self.held_in(&held);
        self.with_sessions(|sessions, projects| {
            f(&bring_in::Now { projects, sessions, busy: &busy, held_in: &held_in, state_dir: &self.paths.hearth_state_dir })
        })
    }

    fn act_on(&self, s: &SessionRecord, act: Act) -> Done {
        let run = self.held().into_iter().find(|r| r.session == s.id);
        let gone = || Err((409, "It no longer waits for this.".to_string()));
        match (act, run) {
            // A command can change what it asks about, or start helpers that nobody is asked about.
            (Act::Say(text), _) if s.provider == Provider::Google && is_slash_command(&text) => Err((400, TAKES_NO_COMMANDS.into())),
            (Act::Stop, Some(run)) => {
                holder::stop(&run.dir);
                self.stopped.lock().unwrap_or_else(PoisonError::into_inner).insert(s.id.clone(), Instant::now());
                Ok(None)
            }
            (Act::Stop, None) => Err((409, "Nothing that Hearth started works there now.".into())),
            (Act::Answer { ask, reply }, Some(run)) => {
                let Some(asked) = run.asks.iter().find(|a| a.id == ask) else { return gone() };
                match (&asked.kind, &reply) {
                    (AskKind::Questions(all), AskReply::Answers(given)) if all.len() == given.len() => {}
                    (AskKind::Permission | AskKind::Plan, AskReply::Deny(_)) => {}
                    (AskKind::Permission | AskKind::Plan, AskReply::Allow) if ask_view(asked)["whole"] == true => {}
                    (AskKind::Permission | AskKind::Plan, AskReply::Allow) => {
                        return Err((409, "Not all of it can be shown here. Allow it on the PC.".into()));
                    }
                    _ => return Err((400, "This does not answer what it asks.".into())),
                }
                if holder::answer(&run.dir, &ask, &reply) { Ok(None) } else { gone() }
            }
            (Act::Answer { .. }, None) => gone(),
            (Act::Say(text), Some(run)) => {
                let mark = format!("phone-{:x}", Utc::now().timestamp_micros());
                match holder::say(&run.dir, &mark, &text) {
                    true if s.provider == Provider::Google => Ok(Some("It reads this when this answer is over.".into())),
                    true => Ok(Some("It reads this at its next step.".into())),
                    false => Err((409, "It takes no message while it works. Send it when it has finished.".into())),
                }
            }
            (Act::Say(text), None) => {
                if !self.starting().insert(s.id.clone()) {
                    return Err((409, "Another message is on its way there.".into()));
                }
                let done = self.start_turn(s, text);
                self.starting().remove(&s.id);
                done
            }
            (Act::CleanWorktree { .. }, _) => Err((404, "not found".into())),
        }
    }

    /// The queue, and which of its jobs may be named. `None` when either cannot be read: without the folders a private
    /// job could be taken for another project's.
    fn anvil_now(&self, projects: &[MachineProject]) -> Option<Value> {
        let queue = self.queue.queue(true)?;
        Some(anvil_view(&queue.status?, &JobProjects::new(projects, queue.folders.into_iter().collect()), Utc::now()))
    }

    /// Whether the provider's program is on this PC: what `/env` found last, which starts no new look, else a look at its
    /// place.
    fn is_installed(&self, config: &HearthConfig, provider: Provider) -> bool {
        let found = self.probes.lock().unwrap_or_else(PoisonError::into_inner).value.as_ref().and_then(|all| {
            all.iter().find(|p| p.provider == provider.cli_name()).map(|p| p.installed)
        });
        found.unwrap_or_else(|| asks_from_afar(provider) && crate::config::resolve_binary(&config.provider(provider).binary_path).is_some())
    }

    fn agy_is_ready(&self, config: &HearthConfig) -> bool {
        config.provider(Provider::Google).enabled && self.is_installed(config, Provider::Google)
    }

    /// What the probes found so far, and whether it is a result at all. A stale or missing result starts one refresh
    /// on a background thread; this call never waits for it and never holds the lock while probing.
    fn probe_result(&self) -> (Vec<ProviderProbe>, bool) {
        let (value, start) = {
            let mut c = self.probes.lock().unwrap_or_else(|e| e.into_inner());
            let stale = c.at.is_none_or(|at| at.elapsed() >= PROBE_TTL);
            let start = stale && !c.refreshing;
            if start {
                c.refreshing = true;
            }
            (c.value.clone(), start)
        };
        if start {
            let (cache, paths) = (Arc::clone(&self.probes), self.paths.clone());
            let spawned = std::thread::Builder::new().name("hearth-gateway-probe".into()).spawn(move || {
                let config = HearthConfig::load(&paths);
                let found = machine::probe_providers(&config, &paths);
                let mut c = cache.lock().unwrap_or_else(|e| e.into_inner());
                c.value = Some(found);
                c.at = Some(Instant::now());
                c.refreshing = false;
            });
            if spawned.is_err() {
                self.probes.lock().unwrap_or_else(|e| e.into_inner()).refreshing = false;
            }
        }
        match value {
            Some(v) => (v, true),
            None => (Vec::new(), false),
        }
    }
}

/// A value kept for a short time, with the moment its making began.
struct Cache<T> {
    kept: Mutex<Kept<T>>,
    /// Held by the one that makes a new value, so that all who ask meanwhile take that one.
    making: Mutex<()>,
}

struct Kept<T> {
    /// With what it was made for: the projects a phone may see, where that matters.
    value: Option<(Instant, String, T)>,
    /// A value whose making began before this is not used, even when it is stored later.
    not_before: Option<Instant>,
}

impl<T> Default for Cache<T> {
    fn default() -> Self {
        Cache { kept: Mutex::new(Kept { value: None, not_before: None }), making: Mutex::default() }
    }
}

impl<T: Clone> Cache<T> {
    /// The kept value while it is fresh, else a new one.
    fn get(&self, ttl: Duration, build: impl FnOnce() -> T) -> T {
        self.get_for("", ttl, build)
    }

    /// Like [`get`](Self::get), and never one that was made for something else.
    fn get_for(&self, what: &str, ttl: Duration, build: impl FnOnce() -> T) -> T {
        if let Some(v) = self.fresh(what, ttl) {
            return v;
        }
        let _one = self.making.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(v) = self.fresh(what, ttl) {
            return v;
        }
        let began = Instant::now();
        let v = build();
        self.kept.lock().unwrap_or_else(|e| e.into_inner()).value = Some((began, what.to_string(), v.clone()));
        v
    }

    fn fresh(&self, what: &str, ttl: Duration) -> Option<T> {
        let kept = self.kept.lock().unwrap_or_else(|e| e.into_inner());
        let (began, of, v) = kept.value.as_ref()?;
        (of == what && began.elapsed() < ttl && kept.not_before.is_none_or(|t| *began >= t)).then(|| v.clone())
    }

    fn forget(&self) {
        self.kept.lock().unwrap_or_else(|e| e.into_inner()).not_before = Some(Instant::now());
    }
}

impl GatewaySource for LiveSource {
    fn machine_name(&self) -> String {
        HearthConfig::load(&self.paths).machine.effective_name()
    }

    fn env(&self) -> Value {
        let mut config = HearthConfig::load(&self.paths);
        config.machine.projects = config.phone_projects();
        let seen = serde_json::to_string(&config.machine.projects).unwrap_or_default();
        self.env_cache.get_for(&seen, ENV_TTL, || {
            let (probes, ready) = self.probe_result();
            let mut snapshot = self.snapshot();
            snapshot.sessions.retain(|s| is_allowed(s.cwd.as_deref(), &s.repo_name, &config.machine.projects));
            let status = self.queue.queue(true).and_then(|q| q.status);
            let d = machine::descriptor(&config, machine::local_os(), probes, &snapshot, status.as_ref());
            gateway_env(&d, ready)
        })
    }

    fn sessions(&self) -> Value {
        let mut v = self.with_sessions(|all, projects| session_rows(all, projects, Utc::now()));
        let held = self.held();
        for row in v["sessions"].as_array_mut().into_iter().flatten() {
            let Some(run) = held.iter().find(|r| row["id"] == r.session.as_str()) else {
                if row["id"].as_str().is_some_and(|id| self.was_stopped(id)) {
                    row["doing"] = Value::Null;
                    row["ended"] = json!(false);
                }
                continue;
            };
            row["active"] = json!(true);
            row["ended"] = json!(false);
            if !run.asks.is_empty() {
                (row["needs_you"], row["doing"]) = (json!(true), json!("Waiting for your answer"));
            } else if row["doing"].is_null() {
                row["doing"] = json!("Thinking");
            }
        }
        v
    }

    fn session(&self, id: &str, after: Option<u64>) -> Option<Value> {
        self.session_with_thoughts(id, after, false)
    }

    fn session_with_thoughts(&self, id: &str, after: Option<u64>, thoughts: bool) -> Option<Value> {
        let mut v = self.with_sessions(|all, projects| session_page_with_thoughts(all, projects, id, after, thoughts))?;
        let run = self.held().into_iter().find(|r| r.session == id);
        v["runs_here"] = json!(run.is_some());
        if let Some(run) = run {
            if let Some(ask) = run.asks.first() {
                v["ask"] = ask_view(ask);
                v["questions"] = json!([]);
            } else if v["doing"].is_null() {
                v["doing"] = json!("Thinking");
            }
        } else if self.was_stopped(id) {
            v["doing"] = Value::Null;
        }
        if v["note"] == ONLY_ON_THE_PC && self.recent_new().contains_key(id) {
            v["note"] = json!("It is starting. Its words show here in a moment.");
        }
        Some(v)
    }

    fn act(&self, id: &str, act: Act) -> Done {
        let found = self.with_sessions(|all, projects| all.iter().find(|s| s.id == id).filter(|s| on_allow_list(s, projects)).cloned());
        let s = found.ok_or((404, "not found".to_string()))?;
        self.act_on(&s, act)
    }

    fn anvil(&self) -> Value {
        let projects = HearthConfig::load(&self.paths).phone_projects();
        let seen = serde_json::to_string(&projects).unwrap_or_default();
        self.anvil_cache.get_for(&seen, ANVIL_TTL, || self.anvil_now(&projects).unwrap_or_else(|| json!({"error": "anvil status unavailable"})))
    }

    fn usage(&self) -> Value {
        usage::plans(self.with_db(|db| usage::saved(db, &self.paths)).unwrap_or_default(), Utc::now())
    }

    fn projects(&self) -> Value {
        let projects = HearthConfig::load(&self.paths).phone_projects();
        let seen = serde_json::to_string(&projects).unwrap_or_default();
        self.projects_cache.get_for(&seen, PROJECTS_TTL, || {
            let tracked = self.with_db(|db| db.list_tracked_worktrees(true).unwrap_or_default()).unwrap_or_default();
            self.with_sessions(|all, allow| projects_view(allow, &tracked, all))
        })
    }

    fn diff(&self, id: &str, file: Option<&str>) -> Option<Value> {
        self.with_sessions(|all, projects| session_diff(all, projects, id, file))
    }

    fn project_files(&self, project: &str, path: &str) -> Option<Value> {
        let projects = HearthConfig::load(&self.paths).phone_projects();
        project_files_view(&projects, project, path)
    }

    fn project_file(&self, project: &str, path: &str) -> Option<Value> {
        let projects = HearthConfig::load(&self.paths).phone_projects();
        project_file_view(&projects, project, path)
    }

    fn project_diff(&self, project: &str, file: Option<&str>) -> Option<Value> {
        let projects = HearthConfig::load(&self.paths).phone_projects();
        project_diff_view(&projects, project, file)
    }

    /// From what is on the disk: no provider's program is started for it.
    fn models(&self) -> Value {
        let config = HearthConfig::load(&self.paths);
        let (saved, now) = (all_saved_models(&self.paths.hearth_state_dir), Utc::now());
        // What `/env` found last. It starts no new look.
        let probes = self.probes.lock().unwrap_or_else(PoisonError::into_inner).value.clone().unwrap_or_default();
        let row = |provider: Provider| {
            let probe = probes.iter().find(|p| p.provider == provider.cli_name());
            // Until the probes are done: Claude's sign-in beside its projects folder.
            let has_login = || provider == Provider::Anthropic && self.paths.claude_projects_dir.parent().is_some_and(|d| d.join(".credentials.json").is_file());
            let installed = self.is_installed(&config, provider);
            let logged_in = probe.and_then(|p| p.logged_in).unwrap_or_else(has_login);
            let list = saved.get(provider.cli_name());
            provider_row(provider, list.map_or(&[][..], |l| l.models.as_slice()), installed, logged_in, list.is_none_or(|l| l.is_old(now)))
        };
        let shown = |p: &Provider| *p == Provider::Anthropic || config.provider(*p).enabled;
        json!({ "providers": config.providers().into_iter().filter(shown).map(row).collect::<Vec<_>>() })
    }

    fn new_session(&self, project: &str, wanted: NewSession) -> DoneWith {
        let config = HearthConfig::load(&self.paths);
        let projects = config.phone_projects();
        let (_, root) = allowed_project_root(project, &projects).ok_or((404u16, "not found".to_string()))?;
        if !asks_from_afar(wanted.provider) {
            return Err((409, NOT_FROM_A_PHONE.into()));
        }
        if wanted.provider == Provider::Google {
            if !self.agy_is_ready(&config) {
                return Err((409, AGY_NOT_READY.into()));
            }
            if is_slash_command(&wanted.prompt) {
                return Err((400, TAKES_NO_COMMANDS.into()));
            }
        }
        let (model, effort) = check_choice(&crate::saved_models(&self.paths.hearth_state_dir, wanted.provider), &wanted)?;
        let Some(_place) = self.may_begin() else {
            return Err((429, format!("{MAX_PHONE_RUNS} answers that phones asked for are still being worked on. Wait for one to end, or stop one.")));
        };
        let made = if wanted.worktree { Some(self.copy_for(&wanted, &config, &root, &projects)?) } else { None };
        let request = RunRequest {
            provider: wanted.provider,
            session_id: None,
            repo: folder_name(&root),
            cwd: Some(made.as_ref().map_or_else(|| root.clone(), |m| m.path.clone())),
            model,
            effort,
            // It never skips the checks, whatever the request or the PC's own settings say.
            mode: RunMode::Default,
            tag: Some(crate::runner::PHONE_TAG.into()),
            prompt: wanted.prompt,
            skip_permissions: false,
            handoff_from: None,
        };
        let new = RecentNew::of(&request, made.as_ref().map(|m| m.branch.clone()));
        let task = HeldTask { request, answers: true, sent_at: Utc::now(), model_shown: None };
        let begun = (self.begin)(&self.paths, task).map_err(drop).and_then(|events| session_begun(&events));
        let Ok(session) = begun else {
            if let Some(made) = &made {
                holder::leave_under(&self.paths, &made.path);
            }
            if let Some(made) = made.as_ref().filter(|m| take_back(&root, m)) {
                let _ = self.with_db(|db| db.mark_worktree_status(&made.path, crate::db::WorktreeStatus::Cleaned));
            }
            self.projects_cache.forget();
            return Err((409, "The PC could not start it. Look there.".into()));
        };
        if let Some(id) = &session {
            self.show_new(SessionRecord { id: id.clone(), ..new });
        }
        if let (Some(made), Some(id)) = (&made, &session) {
            let _ = self.with_db(|db| db.attach_worktree_session(&made.path, id));
        }
        self.projects_cache.forget();
        let branch = made.map(|m| m.branch);
        let note = match (&session, &branch) {
            (None, _) => Some("It is starting. It shows in the list in a moment.".to_string()),
            (_, Some(branch)) => Some(format!("It works in a copy of its own, on {branch}.")),
            _ => None,
        };
        Ok(json!({"done": true, "session_id": session, "branch": branch, "note": note}))
    }

    fn plan_worktree(&self, project: &str, branch: &str) -> DoneWith {
        self.with_worktrees(|now| bring_in::plan(now, project, branch))
    }

    fn land_worktree(&self, project: &str, wanted: Landable) -> DoneWith {
        // Not waited for: a merge can take long, and each request that waits keeps a thread.
        let _one = match self.landing.try_lock() {
            Ok(one) => one,
            Err(TryLockError::Poisoned(one)) => one.into_inner(),
            Err(TryLockError::WouldBlock) => return Err((409, "Another branch is being brought in right now. Try again in a moment.".into())),
        };
        let done = self.with_worktrees(|now| bring_in::land(now, project, &wanted));
        self.projects_cache.forget();
        done
    }

    fn clean_worktree(&self, project: &str, branch: &str) -> Done {
        let mut busy_ids: HashSet<String> = self.held().into_iter().map(|r| r.session).collect();
        busy_ids.extend(self.starting().iter().cloned());
        let (out, msg) = self.with_sessions(|all, projects| {
            clean_project_worktree(projects, all, &busy_ids, project, branch, |folder| holder::leave_under(&self.paths, folder))
        })?;
        let _ = self.with_db(|db| db.mark_worktree_status(&out.worktree.path, crate::db::WorktreeStatus::Cleaned));
        self.projects_cache.forget();
        Ok(Some(msg))
    }

    /// Whatever is read after this is at least as new as the stamps: a phone that is told of a change must not get an
    /// older kept answer.
    fn stamps(&self) -> Stamps {
        self.anvil_cache.forget();
        self.stored.forget();
        let held = self.held();
        self.with_sessions(|sessions, projects| {
            let mut stamps = session_stamps(sessions, projects);
            for run in &held {
                let of = stamp_of((&run.session, run.asks.iter().map(|a| &a.id).collect::<Vec<_>>()));
                // Only one that the phone may see is in there.
                if let Some(own) = stamps.get_mut(&Thing::Session(run.session.clone())) {
                    // The scan can still call it quiet: its transcript grows all the same.
                    let quiet = sessions.iter().find(|s| s.id == run.session).filter(|s| !is_streaming(s));
                    *own ^= of ^ quiet.and_then(written).map_or(0, stamp_of);
                    *stamps.entry(Thing::Sessions).or_default() ^= of;
                }
            }
            // A queue that cannot be read has no stamp. Once it can be read again it counts as changed.
            if let Some(queue) = self.queue.queue(false) {
                stamps.insert(Thing::Anvil, queue_stamp(&queue.live, &JobProjects::new(projects, queue.folders.into_iter().collect())));
            }
            stamps
        })
    }
}
