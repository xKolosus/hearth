mod asks;
mod content;
pub mod live;
mod parser;
mod limits;
mod plan_report;
mod quota;

#[cfg(test)]
mod tests;

pub(crate) use asks::asks_before_it_acts;
pub use asks::works_unasked;
pub(crate) use content::{extract_claude_content_text, is_harness_note, is_stand_in, queued_prompt, strip_system_tags};
pub use parser::parse_claude_jsonl;
pub use limits::{claude_limit_events, claude_limit_events_cached, LimitHit};
pub use plan_report::{
    parse_reset_time, parse_used_percent, source_is_displayable, write_plan_reading, PlanReport,
    MAX_SOURCE_CHARS, PLAN_READING_FILE,
};
pub use quota::{
    compute_claude_usage_buckets, extract_claude_rate_limits, refresh_claude_quota, write_claude_quota_snapshot,
    STATUSLINE_READING_FILE,
};

use crate::db::{ns_to_system_time, system_time_to_ns, DbCachedSession, SessionSyncMeta};
use crate::model::{truncate_clean, Provider, SessionRecord, SessionStatus};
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
    open_turn_end: Option<DateTime<Utc>>,
    #[serde(default)]
    custom_title_event: Option<String>,
    #[serde(default)]
    agent_name_event: Option<String>,
    #[serde(default)]
    summary_event: Option<String>,
    /// [`TITLE_EVENTS_VERSION`] once the three title events above were recorded; rows from older builds lack them.
    #[serde(default)]
    title_events_v: u8,
    /// Whether the row's plan was read from its transcript; rows from older builds have none.
    #[serde(default)]
    plan_read: bool,
    /// Whether Claude's own title (`ai-title`) was looked for; older builds passed it by.
    #[serde(default)]
    own_title_read: bool,
    /// Whether stopped turns count in the active time; older builds left them out.
    #[serde(default)]
    stopped_turns_timed: bool,
}

/// Bump to make cold starts re-parse every Claude transcript once instead of trusting persisted rows. That costs a long
/// session its totals, since only the ends of a transcript over 2 MB are read again: prefer a field like `plan_read`.
const TITLE_EVENTS_VERSION: u8 = 1;

/// Longest text still read as Claude Code's own login notice; a longer answer that mentions the command is the model's.
const LOGIN_ERROR_MAX_BYTES: usize = 600;

/// Whether an assistant turn is Claude Code saying its login expired rather than an answer from the model, so the
/// feed can show it as a notice with a way to sign in.
pub fn is_login_error(text: &str) -> bool {
    let t = text.trim();
    t.len() < LOGIN_ERROR_MAX_BYTES
        && (t.starts_with("Failed to authenticate") || t.contains("claude auth login"))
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
    pub(super) open_turn_end: Option<DateTime<Utc>>,
    pub(super) custom_title_event: Option<String>,
    pub(super) agent_name_event: Option<String>,
    pub(super) summary_event: Option<String>,
    /// `false`: the record is good but for its plan, which the next parse looks up without counting anything again.
    pub(super) plan_read: bool,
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
        // Rows saved before title events were tracked would pin the old title: force one full re-parse.
        if meta.title_events_v < TITLE_EVENTS_VERSION {
            continue;
        }
        // Read whole again, so nothing is lost: longer ones get their title, and count stopped turns, from their next line on.
        let unnamed = meta.custom_title_event.is_none() && meta.agent_name_event.is_none() && meta.summary_event.is_none();
        let missing = (unnamed && !meta.own_title_read) || !meta.stopped_turns_timed;
        if missing && entry.file_len <= parser::READ_WHOLE_MAX {
            continue;
        }
        let mut record = entry.record.clone();
        if !meta.plan_read {
            record.work = Default::default();
        }
        guard.insert(
            path.clone(),
            CachedClaude {
                len: entry.file_len,
                mtime: ns_to_system_time(entry.mtime_ns),
                record,
                last_entry_type: meta.last_entry_type,
                last_stop_reason: meta.last_stop_reason,
                last_tool_name: meta.last_tool_name,
                open_turn_start: meta.open_turn_start,
                open_turn_end: meta.open_turn_end,
                custom_title_event: meta.custom_title_event,
                agent_name_event: meta.agent_name_event,
                summary_event: meta.summary_event,
                plan_read: meta.plan_read,
            },
        );
    }
}

/// Export current in-memory file cache metadata so `HearthDb::sync_snapshot` can persist it.
pub(crate) fn export_claude_sync_meta(wanted: impl Fn(&Path) -> bool) -> HashMap<PathBuf, SessionSyncMeta> {
    let Ok(guard) = claude_cache().lock() else {
        return HashMap::new();
    };
    guard
        .iter()
        .filter(|(path, _)| wanted(path))
        .map(|(path, hit)| {
            let meta = ClaudeStatusMeta {
                last_entry_type: hit.last_entry_type.clone(),
                last_stop_reason: hit.last_stop_reason.clone(),
                last_tool_name: hit.last_tool_name.clone(),
                open_turn_start: hit.open_turn_start,
                open_turn_end: hit.open_turn_end,
                custom_title_event: hit.custom_title_event.clone(),
                agent_name_event: hit.agent_name_event.clone(),
                summary_event: hit.summary_event.clone(),
                title_events_v: TITLE_EVENTS_VERSION,
                plan_read: hit.plan_read,
                own_title_read: true,
                stopped_turns_timed: true,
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
    let mut primary: Vec<Candidate> = Vec::new();
    let mut subagents: Vec<Candidate> = Vec::new();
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
            let Ok(ft) = f.file_type() else {
                continue;
            };
            // Current layout: `<session-id>/subagents/agent-<id>.jsonl` beside the parent's transcript.
            if ft.is_dir() {
                let Some(parent_id) = f.file_name().to_str().filter(|n| is_uuid_like(n)).map(str::to_string)
                else {
                    continue;
                };
                let Ok(sub_files) = std::fs::read_dir(f.path().join("subagents")) else {
                    continue;
                };
                for sf in sub_files.flatten() {
                    if let Some(c) = jsonl_candidate(&sf, &fallback_cwd, Some(&parent_id)) {
                        if c.stem.starts_with("agent-") {
                            subagents.push(c);
                        }
                    }
                }
                continue;
            }
            let Some(c) = jsonl_candidate(&f, &fallback_cwd, None) else {
                continue;
            };
            // Older layout: `agent-*.jsonl` directly in the project folder.
            if c.stem.starts_with("agent-") {
                subagents.push(c);
            } else {
                primary.push(c);
            }
        }
    }
    primary.sort_by(|a, b| b.mtime.cmp(&a.mtime));
    primary.truncate(120);
    subagents.sort_by(|a, b| b.mtime.cmp(&a.mtime));
    subagents.truncate(MAX_HELPERS);

    let mut sessions = Vec::new();
    for c in primary.into_iter().chain(subagents) {
        let known_meta = Some((c.len, c.mtime));
        let cwd = c.fallback_cwd.as_deref();
        sessions.extend(read_transcript(&c.stem, &c.path, c.parent_id.as_deref(), known_meta, cwd, known_repos, now));
    }
    sessions.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    // A session that moved to another folder leaves its old transcript behind under the same id, and its helpers' too:
    // the one that says the newest thing is it, whichever file was touched last.
    let mut seen = std::collections::HashSet::new();
    sessions.retain(|s| seen.insert(s.id.clone()));
    sessions
}

/// How many helpers (subagents) are listed, the newest ones.
pub(crate) const MAX_HELPERS: usize = 40;

/// One transcript as a session. `parent`: the session it is a helper of, for `<parent>/subagents/agent-<id>.jsonl`.
pub(crate) fn read_transcript(
    id: &str,
    path: &Path,
    parent: Option<&str>,
    known_meta: Option<(u64, SystemTime)>,
    fallback_cwd: Option<&Path>,
    known_repos: &[KnownRepo],
    now: DateTime<Utc>,
) -> Option<SessionRecord> {
    let mut rec = parse_claude_jsonl_with_meta(id, path, known_meta, fallback_cwd, known_repos, now)?;
    if let Some(parent) = parent {
        rec.parent_session_id = Some(parent.to_string());
        apply_subagent_meta(&mut rec, path);
    }
    Some(rec)
}

/// A transcript found by [`scan_claude_sessions`]; `parent_id` is set for the current subagent layout.
struct Candidate {
    mtime: SystemTime,
    len: u64,
    stem: String,
    path: PathBuf,
    fallback_cwd: Option<PathBuf>,
    parent_id: Option<String>,
}

fn jsonl_candidate(
    entry: &std::fs::DirEntry,
    fallback_cwd: &Option<PathBuf>,
    parent_id: Option<&str>,
) -> Option<Candidate> {
    if !entry.file_type().is_ok_and(|ft| ft.is_file()) {
        return None;
    }
    let path = entry.path();
    if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
        return None;
    }
    let stem = path.file_stem()?.to_str()?.to_string();
    let meta = entry.metadata().ok();
    Some(Candidate {
        mtime: meta
            .as_ref()
            .and_then(|m| m.modified().ok())
            .unwrap_or(std::time::UNIX_EPOCH),
        len: meta.as_ref().map(|m| m.len()).unwrap_or(0),
        stem,
        path,
        fallback_cwd: fallback_cwd.clone(),
        parent_id: parent_id.map(str::to_string),
    })
}

/// `8-4-4-4-12` hex, the shape of Claude Code session ids.
pub(crate) fn is_uuid_like(name: &str) -> bool {
    name.len() == 36
        && name.char_indices().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => c == '-',
            _ => c.is_ascii_hexdigit(),
        })
}

/// Applies the sibling `agent-<id>.meta.json` Claude Code writes for a subagent: its `description` becomes the
/// title, and `finished: true` means it is done whatever the transcript's age suggests.
fn apply_subagent_meta(rec: &mut SessionRecord, transcript: &Path) {
    let Ok(raw) = std::fs::read_to_string(transcript.with_extension("meta.json")) else {
        return;
    };
    let Ok(meta) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return;
    };
    if let Some(desc) = meta.get("description").and_then(|d| d.as_str()) {
        let title = truncate_clean(desc, 72);
        if !title.is_empty() {
            rec.title = title;
        }
    }
    if meta.get("finished").and_then(|f| f.as_bool()) == Some(true) {
        rec.status = SessionStatus::Idle;
    }
}
