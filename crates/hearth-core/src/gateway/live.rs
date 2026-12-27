//! The gateway's real data source: this machine's descriptor without paths, the sessions of the allow-listed projects
//! and their conversations, Anvil's status read without side effects, and what each plan has left.

use super::acts::{Act, Done};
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
use crate::holder::{self, HeldLook, HeldNow, HeldTask};
use crate::ledger::Ledger;
use crate::paths::HearthPaths;
use crate::run_control::RunControl;
use crate::path_key::{canonical_path, is_within, path_parts};
use crate::run_mode::RunMode;
use crate::runner::{Ask, AskKind, AskReply, RunEvent, RunRequest};
use crate::serve::StatusView;
use crate::session_guard;
use crate::HearthEngine;
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::channel;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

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
fn allowed_by_folder<'a>(dir: &Path, projects: &'a [MachineProject]) -> Option<&'a MachineProject> {
    if leads_into_a_private_one(dir, projects) {
        return None;
    }
    let direct = crate::path_key::project_for_path(dir, projects);
    if direct.is_some_and(|p| p.private) {
        return None;
    }
    let main = dir.exists().then(|| crate::repo::main_folder(dir)).flatten();
    if let Some(ref m) = main {
        // When `dir` is a separate worktree outside `m`, a private main repository always wins.
        if !is_within(&real_parts(dir), &real_parts(m))
            && (leads_into_a_private_one(m, projects)
                || crate::path_key::project_for_path(m, projects).is_some_and(|p| p.private))
        {
            return None;
        }
    }
    if let Some(p) = direct {
        return Some(p);
    }
    let m = main?;
    crate::path_key::project_for_path(&m, projects).filter(|p| !p.private && !leads_into_a_private_one(&m, projects))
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
fn title_of(s: &SessionRecord) -> String {
    shown(&s.display_title(), 72).0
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
const MAX_DIFF_FILES: usize = 200;
const MAX_DIFF_PATCH_BYTES: usize = 64 * 1024;
/// Raw patch bytes scanned by `hide` before truncation (dropped at a line boundary so keys are never split).
const MAX_RAW_PATCH_BYTES: usize = 256 * 1024;
/// Cached TTL for `/projects` so repeated phone opens do not hammer git.
const PROJECTS_TTL: Duration = Duration::from_secs(15);

/// Counts dirty entries in `checkout` that fall inside allowed folders (never counting files in private/hidden subfolders).
fn allowed_dirty_count(checkout: &Path, raw: Option<usize>, projects: &[MachineProject]) -> Option<usize> {
    let n = raw?;
    if n == 0 || !projects.iter().any(|p| p.private) {
        return Some(n);
    }
    let top = crate::git::top_of(checkout);
    let paths = crate::git::dirty_paths(&top)?;
    Some(paths.into_iter().filter(|rel| allowed_by_folder(&top.join(rel), projects).is_some()).count())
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
fn allowed_project_root<'a>(project: &str, projects: &'a [MachineProject]) -> Option<(&'a MachineProject, PathBuf)> {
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
    // Filter every changed file against the allow-list before counting, listing, or patching.
    let allowed_files: Vec<(&crate::git::FileChange, String)> = changes
        .files
        .iter()
        .filter(|f| allowed_by_folder(&top.join(&f.path), projects).is_some())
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

/// Safely cleans a clean, merged, Hearth-owned worktree of an allow-listed project from a phone (never `force`).
/// Never returns raw git errors (which can contain local folder paths) and checks sessions inside subfolders, live
/// processes (`s.live.is_some()`), held runs, and starting runs.
pub(super) fn clean_project_worktree(
    projects: &[MachineProject],
    sessions: &[SessionRecord],
    extra_busy_ids: &HashSet<String>,
    project: &str,
    branch: &str,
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
    let wt_parts = real_parts(&wt.path);
    let busy = sessions.iter().any(|s| {
        let in_wt = s.cwd.as_deref().is_some_and(|c| is_within(&real_parts(c), &wt_parts));
        in_wt && (s.status.is_active() || s.live.is_some() || extra_busy_ids.contains(&s.id))
    });
    if busy {
        return Err((409, "A session is still open in this worktree.".into()));
    }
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

/// One conversation. `None`: no such session, or one the phone may not see; the caller cannot tell which.
pub fn session_page(
    sessions: &[SessionRecord],
    projects: &[MachineProject],
    id: &str,
    after: Option<u64>,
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
    match s.source_path.as_deref().map(|p| conversation::read(p, s.provider, after)) {
        Some(Ok(page)) => {
            v["items"] = Value::Array(page.items);
            v["next"] = json!(page.next);
            v["more"] = json!(page.more);
            v["older"] = json!(page.older);
            v["fresh"] = json!(page.fresh);
        }
        Some(Err(_)) => v["note"] = json!("The conversation could not be read. Try again."),
        None => v["note"] = json!("The text of this conversation can only be read on the PC."),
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

/// A stamp for the list and one for each session the phone may see. A new message alone changes its own session's stamp,
/// not the list's.
pub(super) fn session_stamps(sessions: &[SessionRecord], projects: &[MachineProject]) -> Stamps {
    let mut list = DefaultHasher::new();
    let mut stamps = Stamps::new();
    for s in sessions.iter().filter(|s| on_allow_list(s, projects)) {
        let row = (&s.id, title_of(s), &s.repo, s.status.human_label(), doing(s), s.pending_questions.len(), turn_ended(s));
        row.hash(&mut list);
        stamps.insert(Thing::Session(s.id.clone()), stamp_of((row, s.updated_at, s.turn_count, &s.last_message)));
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
}

/// A record that ends in the middle of a turn counts as work for this long (`infer_claude_status`).
const LOOKS_AT_WORK: Duration = Duration::from_secs(30);

/// How long a phone waits to hear that its turn began.
const BEGINS_WITHIN: Duration = Duration::from_secs(8);

impl LiveSource {
    pub fn new(paths: HearthPaths, queue: impl QueueSource + 'static) -> LiveSource {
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
        }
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
    /// from the next answer.
    fn with_sessions<R>(&self, f: impl FnOnce(&[SessionRecord], &[MachineProject]) -> R) -> R {
        let stored = self.stored();
        let sessions = (*stored).as_ref().map_or(&[][..], |ws| ws.all_sessions.as_slice());
        f(sessions, &HearthConfig::load(&self.paths).phone_projects())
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
        let probe = crate::mailbox::OncePerPass::new(&crate::mailbox::SystemSessionProbe);
        match session_guard::claim_checked(&self.paths, s.provider, &s.id, &session_guard::Check::Resume, &probe, Utc::now()) {
            // The run takes it again.
            Ok(lock) => drop(lock),
            Err(_) => {
                let waits = session_guard::deliver_to_inbox(&self.paths, s.provider, &s.id, &s.repo, &text, true);
                return if waits { Ok(Some("It is open in another app. Your message waits there for its next step.".into())) } else { Err((409, "It is in use on the PC.".into())) };
            }
        }
        // Only Claude asks before it acts when nobody sits at the PC.
        if s.provider != Provider::Anthropic {
            return Err((409, "From a phone, only Claude can begin a new turn for now.".into()));
        }
        let own = self.with_db(|db| {
            let runs = s.source_path.as_deref().and_then(crate::transcript_model_id);
            let listed = crate::saved_models(&self.paths.hearth_state_dir, s.provider);
            db.session_run_prefs_now(&s.id, runs.as_deref(), &listed).ok().flatten()
        });
        let own = own.flatten().unwrap_or_default();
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
        let Ok(dir) = holder::new_held_dir(&self.paths) else { return not_started(503) };
        let task = HeldTask { request, answers: true, sent_at: Utc::now(), model_shown: None };
        let ledger = Ledger::new(self.paths.clone());
        let (tx, events) = channel();
        std::thread::spawn(move || holder::start_held(&ledger, &dir, task, tx, &RunControl::answering()));
        match events.recv_timeout(BEGINS_WITHIN) {
            Ok(RunEvent::Failed(_)) => not_started(409),
            // It goes on in its own program; nobody listens here.
            _ => Ok(None),
        }
    }

    fn act_on(&self, s: &SessionRecord, act: Act) -> Done {
        let run = self.held().into_iter().find(|r| r.session == s.id);
        let gone = || Err((409, "It no longer waits for this.".to_string()));
        match (act, run) {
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
        let mut v = self.with_sessions(|all, projects| session_page(all, projects, id, after))?;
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

    fn clean_worktree(&self, project: &str, branch: &str) -> Done {
        let mut busy_ids: HashSet<String> = self.held().into_iter().map(|r| r.session).collect();
        busy_ids.extend(self.starting().iter().cloned());
        let (out, msg) = self.with_sessions(|all, projects| {
            clean_project_worktree(projects, all, &busy_ids, project, branch)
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
                    *own ^= of;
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
