mod parser;
mod quota;
pub(crate) mod state;
mod workspace;

#[cfg(test)]
mod tests;

pub use parser::{parse_agy_transcript, parse_agy_transcript_with_workspace};
pub use quota::{fetch_agy_usage, parse_agy_usage_json};
pub use workspace::extract_user_request;

use crate::db::{ns_to_system_time, system_time_to_ns, DbCachedSession, SessionSyncMeta};
use crate::model::{truncate_clean, Provider, SessionRecord};
use crate::repo::KnownRepo;
use chrono::{DateTime, Utc};
use parser::parse_agy_transcript_with_meta;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;
use workspace::{load_agy_history_workspaces, load_agy_summaries, AgySummaryMeta};

/// Bumped whenever the parser reads a transcript differently (2: turn times run to the last step). Cached
/// records from another version are parsed again on the next scan instead of keeping their old numbers.
pub(crate) const AGY_PARSER_VERSION: u32 = 4;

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

    let workspaces = load_agy_history_workspaces(brain_dir);
    let summaries = load_agy_summaries(brain_dir);
    let mut sessions = Vec::new();
    for (mtime, file_len, id, dir, transcript) in candidates {
        let ws = workspaces.get(&id).or_else(|| summaries.get(&id)?.workspace.as_ref()).map(|p| p.as_path());
        if let Some(mut rec) = parse_agy_transcript_with_meta(
            &id,
            &dir,
            &transcript,
            Some((file_len, mtime)),
            ws,
            known_repos,
            now,
        ) {
            if let Some(meta) = summaries.get(&rec.id) {
                apply_summary_meta(&mut rec, meta);
            }
            sessions.push(rec);
        }
    }
    sessions.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    sessions
}

/// The folder agy itself noted for the conversation `id` under `brain_dir`; `None` until it has (a conversation's first
/// moments). Both files it notes them in are read again only when they changed.
pub fn noted_folder(brain_dir: &Path, id: &str) -> Option<PathBuf> {
    let from_history = load_agy_history_workspaces(brain_dir).remove(id);
    from_history.or_else(|| load_agy_summaries(brain_dir).remove(id)?.workspace)
}

/// Overlays agy's own summary row: its generated title, else a subagent's agent name, and the parent link.
/// agy names clones of the parent agent `self`, which says nothing, so those keep their transcript title.
fn apply_summary_meta(record: &mut SessionRecord, meta: &AgySummaryMeta) {
    let meta_parent = meta.parent_conversation_id.trim();
    if record.parent_session_id.is_none() && !meta_parent.is_empty() && meta_parent != record.id {
        record.parent_session_id = Some(meta_parent.to_string());
        record.is_subagent = true;
    }

    let meta_agent = meta.agent_name.trim();
    let title = truncate_clean(&meta.title, 72);
    if !title.is_empty() {
        record.title = title;
    } else if record.is_subagent && !meta_agent.is_empty() && meta_agent != "self" {
        record.title = truncate_clean(meta_agent, 72);
    }
}
