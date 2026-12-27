mod parser;
mod quota;
pub(crate) mod state;
mod workspace;

#[cfg(test)]
mod tests;

pub use parser::{parse_agy_transcript, parse_agy_transcript_with_workspace};
pub(crate) use parser::{has_truncated_content, read_full_step_content};
pub use quota::{fetch_agy_usage, parse_agy_usage_json};
pub use workspace::extract_user_request;

use crate::db::{ns_to_system_time, system_time_to_ns, DbCachedSession, SessionSyncMeta};
use crate::model::{truncate_clean, Provider, SessionRecord};
use crate::repo::{resolve_repo_name, settled_repo_name, KnownRepo};
use chrono::{DateTime, Utc};
use parser::parse_agy_transcript_with_meta;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;
use workspace::{load_agy_history_workspaces, load_agy_summaries, AgySummaryMeta};

/// Bumped whenever the parser reads a transcript differently (2: turn times run to the last step; 6: ignore T3 boilerplate summary titles; 7: unwrap delegated T3 child prompts; 8: read truncated USER_INPUT from transcript_full.jsonl; 9: no T3 banner in a title).
/// Cached records from another version are parsed again on the next scan instead of keeping their old numbers.
pub(crate) const AGY_PARSER_VERSION: u32 = 9;

#[derive(Clone, Default, Serialize, Deserialize)]
struct AgyStatusMeta {
    /// The parser version that produced the cached record; 0 for records written before versions existed.
    #[serde(default)]
    parser_version: u32,
    last_step_type: String,
    last_step_status: String,
    last_planner_had_tools: bool,
    last_tool_name: Option<String>,
    open_turn_start: Option<DateTime<Utc>>,
    /// The open turn's last step by the agent, and whether the newest step was one (see `parser::extends_turn`).
    #[serde(default)]
    open_turn_last: Option<DateTime<Utc>>,
    #[serde(default)]
    last_step_extends: bool,
}

#[derive(Clone)]
pub(super) struct CachedAgy {
    pub(super) len: u64,
    pub(super) mtime: SystemTime,
    pub(super) record: SessionRecord,
    pub(super) last_step_type: String,
    pub(super) last_step_status: String,
    pub(super) last_planner_had_tools: bool,
    pub(super) last_tool_name: Option<String>,
    pub(super) open_turn_start: Option<DateTime<Utc>>,
    pub(super) open_turn_last: Option<DateTime<Utc>>,
    pub(super) last_step_extends: bool,
}

pub(super) fn agy_cache() -> &'static Mutex<HashMap<PathBuf, CachedAgy>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedAgy>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Seed the in-memory parser cache from persisted SQLite metadata so cold starts
/// skip re-parsing unchanged Antigravity transcripts (0 bytes read).
pub(crate) fn seed_agy_cache(entries: &HashMap<PathBuf, DbCachedSession>) {
    let Ok(mut guard) = agy_cache().lock() else {
        return;
    };
    for (path, entry) in entries {
        if entry.record.provider != Provider::Google {
            continue;
        }
        if guard.contains_key(path) {
            continue;
        }
        let meta: AgyStatusMeta =
            serde_json::from_str(&entry.last_meta_json).unwrap_or_default();
        if meta.parser_version != AGY_PARSER_VERSION {
            // Parsed by another parser version: leave it out so the scan reads the transcript again.
            continue;
        }
        guard.insert(
            path.clone(),
            CachedAgy {
                len: entry.file_len,
                mtime: ns_to_system_time(entry.mtime_ns),
                record: entry.record.clone(),
                last_step_type: meta.last_step_type,
                last_step_status: meta.last_step_status,
                last_planner_had_tools: meta.last_planner_had_tools,
                last_tool_name: meta.last_tool_name,
                open_turn_start: meta.open_turn_start,
                open_turn_last: meta.open_turn_last,
                last_step_extends: meta.last_step_extends,
            },
        );
    }
}

/// Export current in-memory file cache metadata so `HearthDb::sync_snapshot` can persist it.
pub(crate) fn export_agy_sync_meta(wanted: impl Fn(&Path) -> bool) -> HashMap<PathBuf, SessionSyncMeta> {
    let Ok(guard) = agy_cache().lock() else {
        return HashMap::new();
    };
    guard
        .iter()
        .filter(|(path, _)| wanted(path))
        .map(|(path, hit)| {
            let meta = AgyStatusMeta {
                parser_version: AGY_PARSER_VERSION,
                last_step_type: hit.last_step_type.clone(),
                last_step_status: hit.last_step_status.clone(),
                last_planner_had_tools: hit.last_planner_had_tools,
                last_tool_name: hit.last_tool_name.clone(),
                open_turn_start: hit.open_turn_start,
                open_turn_last: hit.open_turn_last,
                last_step_extends: hit.last_step_extends,
            };
            (
                path.clone(),
                SessionSyncMeta {
                    file_len: hit.len,
                    mtime_ns: system_time_to_ns(hit.mtime),
                    last_meta_json: serde_json::to_string(&meta)
                        .unwrap_or_else(|_| "{}".into()),
                },
            )
        })
        .collect()
}

/// Scan all Antigravity (`agy`) conversations under `brain_dir`.
/// Strictly read-only.
pub fn scan_agy_sessions(
    brain_dir: &Path,
    known_repos: &[KnownRepo],
    now: DateTime<Utc>,
) -> Vec<SessionRecord> {
    let Ok(entries) = std::fs::read_dir(brain_dir) else {
        return Vec::new();
    };
    let mut candidates: Vec<(SystemTime, u64, String, PathBuf, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|ft| ft.is_dir()) {
            continue;
        }
        let dir = entry.path();
        let Some(id) = dir.file_name().and_then(|n| n.to_str()).map(str::to_string) else {
            continue;
        };
        if id.starts_with('.') {
            continue;
        }
        let transcript = dir
            .join(".system_generated")
            .join("logs")
            .join("transcript.jsonl");
        let Ok(meta) = std::fs::metadata(&transcript) else {
            continue;
        };
        let file_len = meta.len();
        let mtime = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
        candidates.push((mtime, file_len, id, dir, transcript));
    }
    candidates.sort_by(|a, b| b.0.cmp(&a.0));
    candidates.truncate(120);

    let notes = AgyNotes::read(brain_dir);
    let mut sessions = Vec::new();
    for (mtime, file_len, id, dir, transcript) in candidates {
        if let Some(mut rec) = parse_agy_transcript_with_meta(
            &id,
            &dir,
            &transcript,
            Some((file_len, mtime)),
            notes.folder(&id),
            known_repos,
            now,
        ) {
            notes.lay_over(&mut rec, known_repos);
            sessions.push(rec);
        }
    }
    sessions.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    sessions
}

/// What agy itself notes about its conversations, beside their transcripts under `brain_dir`: title, folder and parent. It
/// often notes them after a conversation's last line, so they are laid over what the transcript says each time.
/// The files are read again only when they changed.
pub(crate) struct AgyNotes {
    folders: HashMap<String, PathBuf>,
    summaries: Arc<HashMap<String, AgySummaryMeta>>,
}

impl AgyNotes {
    pub(crate) fn read(brain_dir: &Path) -> Self {
        AgyNotes { folders: load_agy_history_workspaces(brain_dir), summaries: load_agy_summaries(brain_dir) }
    }

    /// Whether both say the same of every conversation. agy writes its notes with every step, mostly only the time.
    pub(crate) fn same_as(&self, other: &AgyNotes) -> bool {
        self.folders == other.folders && (Arc::ptr_eq(&self.summaries, &other.summaries) || self.summaries == other.summaries)
    }

    /// The folder noted for the conversation `id`; `None` until agy has (a conversation's first moments).
    pub(crate) fn folder(&self, id: &str) -> Option<&Path> {
        self.folders.get(id).or_else(|| self.summaries.get(id)?.workspace.as_ref()).map(PathBuf::as_path)
    }

    fn parent(&self, id: &str) -> Option<&str> {
        self.summaries.get(id).map(|m| m.parent_conversation_id.trim()).filter(|p| !p.is_empty() && *p != id)
    }

    /// agy's generated title, else a subagent's agent name. agy names clones of the parent agent `self`, which says
    /// nothing, so those keep their transcript title. T3 Code wraps prompts in `<t3_code_instructions>` which causes
    /// agy's summariser to title unrelated sessions "Configure T3 Code interaction mode"; ignore those so the unwrapped
    /// user request title wins.
    fn title(&self, id: &str, is_subagent: bool) -> Option<String> {
        let meta = self.summaries.get(id)?;
        let agent = Some(meta.agent_name.trim()).filter(|a| is_subagent && *a != "self");
        [Some(meta.title.as_str()), agent]
            .into_iter()
            .flatten()
            .map(|t| truncate_clean(t, 72))
            .find(|t| !t.is_empty() && !is_t3_boilerplate_title(t))
    }

    /// The project and folder of the conversation `id`, when they are other than `repo` and `cwd`.
    fn place(&self, id: &str, repo: &str, cwd: Option<&Path>, known: &[KnownRepo]) -> Option<(String, PathBuf)> {
        let dir = self.folder(id).filter(|dir| cwd != Some(*dir))?;
        let known_one = |dir: &Path| Some(resolve_repo_name(Some(dir), None, known)).filter(|n| known.iter().any(|r| r.name == *n));
        let place = if dir.is_dir() {
            let name = known_one(dir).unwrap_or_else(|| settled_repo_name(Some(repo.to_string()), Some(dir), None, known));
            (name, dir.to_path_buf())
        } else {
            // Gone since. The worktree of a boxed run stood in a folder named after its project; any other name says nothing.
            let name = known_one(dir).or_else(|| known_one(dir.parent()?)).unwrap_or_else(|| repo.to_string());
            (name, cwd.unwrap_or(dir).to_path_buf())
        };
        (place.0 != repo || cwd != Some(place.1.as_path())).then_some(place)
    }

    /// Gives a session the title, parent, project and folder agy noted; true when one of them is new.
    pub(crate) fn lay_over(&self, rec: &mut SessionRecord, known: &[KnownRepo]) -> bool {
        let mut new = false;
        if let Some(parent) = self.parent(&rec.id).filter(|_| rec.parent_session_id.is_none()) {
            rec.parent_session_id = Some(parent.to_string());
            rec.is_subagent = true;
            new = true;
        }
        if let Some(title) = self.title(&rec.id, rec.is_subagent).filter(|t| *t != rec.title) {
            rec.title = title;
            new = true;
        }
        if let Some((repo, cwd)) = self.place(&rec.id, &rec.repo, rec.cwd.as_deref(), known) {
            rec.repo = repo;
            rec.cwd = Some(cwd);
            new = true;
        }
        new
    }

    /// The same for a stored row: its title, project and folder, when one of them is new.
    pub(crate) fn settle(&self, id: &str, title: &str, repo: &str, cwd: Option<&Path>, known: &[KnownRepo]) -> Option<(String, String, Option<PathBuf>)> {
        let noted = self.title(id, self.parent(id).is_some()).filter(|t| t != title);
        let place = self.place(id, repo, cwd, known);
        if noted.is_none() && place.is_none() {
            return None;
        }
        let (repo, cwd) = place.map_or_else(|| (repo.to_string(), cwd.map(Path::to_path_buf)), |(r, c)| (r, Some(c)));
        Some((noted.unwrap_or_else(|| title.to_string()), repo, cwd))
    }
}

/// Auto-generated summary titles Antigravity produces from T3 Code's `<t3_code_instructions>` header rather than the
/// user's own prompt.
fn is_t3_boilerplate_title(title: &str) -> bool {
    let lower = title.trim().to_ascii_lowercase();
    lower.contains("t3 code interaction mode")
}
