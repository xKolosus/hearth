mod content;
mod parser;
mod quota;

#[cfg(test)]
mod tests;

pub(crate) use content::{
    extract_claude_assistant_blocks, extract_claude_content_text, strip_system_tags,
};
pub use parser::parse_claude_jsonl;
pub use quota::compute_claude_usage_buckets;

use crate::db::{ns_to_system_time, system_time_to_ns, DbCachedSession, SessionSyncMeta};
use crate::model::{Provider, SessionRecord};
use crate::repo::{decode_claude_project_dir, KnownRepo};
use chrono::{DateTime, Utc};
use parser::parse_claude_jsonl_with_meta;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

#[derive(Clone, Default, Serialize, Deserialize)]
struct ClaudeStatusMeta {
    last_entry_type: String,
    last_stop_reason: Option<String>,
    last_tool_name: Option<String>,
    open_turn_start: Option<DateTime<Utc>>,
    #[serde(default)]
    custom_title_event: Option<String>,
    #[serde(default)]
    agent_name_event: Option<String>,
    #[serde(default)]
    summary_event: Option<String>,
}

#[derive(Clone)]
pub(super) struct CachedClaude {
    pub(super) len: u64,
    pub(super) mtime: SystemTime,
    pub(super) record: SessionRecord,
    pub(super) last_entry_type: String,
    pub(super) last_stop_reason: Option<String>,
    pub(super) last_tool_name: Option<String>,
    pub(super) open_turn_start: Option<DateTime<Utc>>,
    pub(super) custom_title_event: Option<String>,
    pub(super) agent_name_event: Option<String>,
    pub(super) summary_event: Option<String>,
}

pub(super) fn claude_cache() -> &'static Mutex<HashMap<PathBuf, CachedClaude>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedClaude>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Seed the in-memory parser cache from persisted SQLite metadata so cold starts
/// skip re-parsing unchanged Claude transcripts (0 bytes read).
pub(crate) fn seed_claude_cache(entries: &HashMap<PathBuf, DbCachedSession>) {
    let Ok(mut guard) = claude_cache().lock() else {
        return;
    };
    for (path, entry) in entries {
        if entry.record.provider != Provider::Anthropic {
            continue;
        }
        // Self-heal stale `<synthetic>` model rows from older builds by forcing one re-parse.
        if entry.record.model.trim().starts_with('<') {
            continue;
        }
        if guard.contains_key(path) {
            continue;
        }
        let meta: ClaudeStatusMeta =
            serde_json::from_str(&entry.last_meta_json).unwrap_or_default();
        guard.insert(
            path.clone(),
            CachedClaude {
                len: entry.file_len,
                mtime: ns_to_system_time(entry.mtime_ns),
                record: entry.record.clone(),
                last_entry_type: meta.last_entry_type,
                last_stop_reason: meta.last_stop_reason,
                last_tool_name: meta.last_tool_name,
                open_turn_start: meta.open_turn_start,
                custom_title_event: meta.custom_title_event,
                agent_name_event: meta.agent_name_event,
                summary_event: meta.summary_event,
            },
        );
    }
}

/// Export current in-memory file cache metadata so `HearthDb::sync_snapshot` can persist it.
pub(crate) fn export_claude_sync_meta() -> HashMap<PathBuf, SessionSyncMeta> {
    let Ok(guard) = claude_cache().lock() else {
        return HashMap::new();
    };
    guard
        .iter()
        .map(|(path, hit)| {
            let meta = ClaudeStatusMeta {
                last_entry_type: hit.last_entry_type.clone(),
                last_stop_reason: hit.last_stop_reason.clone(),
                last_tool_name: hit.last_tool_name.clone(),
                open_turn_start: hit.open_turn_start,
                custom_title_event: hit.custom_title_event.clone(),
                agent_name_event: hit.agent_name_event.clone(),
                summary_event: hit.summary_event.clone(),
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

/// Strictly READ-ONLY scanner for Claude Code's local project session JSONL files
/// under `~/.claude/projects/<encoded-cwd>/<session-id>.jsonl`.
pub fn scan_claude_sessions(
    projects_dir: &Path,
    known_repos: &[KnownRepo],
    now: DateTime<Utc>,
) -> Vec<SessionRecord> {
    let Ok(project_dirs) = std::fs::read_dir(projects_dir) else {
        return Vec::new();
    };
    let mut primary: Vec<(SystemTime, u64, String, PathBuf, Option<PathBuf>)> = Vec::new();
    let mut subagents: Vec<(SystemTime, u64, String, PathBuf, Option<PathBuf>)> = Vec::new();
    for entry in project_dirs.flatten() {
        if !entry.file_type().is_ok_and(|ft| ft.is_dir()) {
            continue;
        }
        let pdir = entry.path();
        let encoded_name = pdir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        let fallback_cwd = decode_claude_project_dir(&encoded_name);

        let Ok(files) = std::fs::read_dir(&pdir) else {
            continue;
        };
        for f in files.flatten() {
            if !f.file_type().is_ok_and(|ft| ft.is_file()) {
                continue;
            }
            let path = f.path();
            if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()).map(str::to_string) else {
                continue;
            };
            let meta = f.metadata().ok();
            let file_len = meta.as_ref().map(|m| m.len()).unwrap_or(0);
            let mtime = meta
                .as_ref()
                .and_then(|m| m.modified().ok())
                .unwrap_or(std::time::UNIX_EPOCH);
            if stem.starts_with("agent-") {
                subagents.push((mtime, file_len, stem, path, fallback_cwd.clone()));
            } else {
                primary.push((mtime, file_len, stem, path, fallback_cwd.clone()));
            }
        }
    }
    primary.sort_by(|a, b| b.0.cmp(&a.0));
    primary.truncate(120);
    subagents.sort_by(|a, b| b.0.cmp(&a.0));
    subagents.truncate(40);

    let mut sessions = Vec::new();
    for (mtime, file_len, stem, path, fallback_cwd) in primary.into_iter().chain(subagents) {
        if let Some(rec) = parse_claude_jsonl_with_meta(
            &stem,
            &path,
            Some((file_len, mtime)),
            fallback_cwd.as_deref(),
            known_repos,
            now,
        ) {
            sessions.push(rec);
        }
    }
    sessions.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    sessions
}
