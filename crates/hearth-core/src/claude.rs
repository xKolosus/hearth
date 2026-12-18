use crate::db::{ns_to_system_time, system_time_to_ns, DbCachedSession, SessionSyncMeta};
use crate::model::{
    extract_png_paths, format_tokens, normalize_model_name, safe_prefix, truncate_clean,
    MessagePreview, Provider, QuestionPrompt, QuotaBucket, SessionRecord, SessionStatus,
    TokenUsage,
};
use crate::repo::{decode_claude_project_dir, resolve_repo_name, KnownRepo};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

#[derive(Clone, Default, Serialize, Deserialize)]
struct ClaudeStatusMeta {
    last_entry_type: String,
    last_stop_reason: Option<String>,
    last_tool_name: Option<String>,
    open_turn_start: Option<DateTime<Utc>>,
}

#[derive(Clone)]
struct CachedClaude {
    len: u64,
    mtime: SystemTime,
    record: SessionRecord,
    last_entry_type: String,
    last_stop_reason: Option<String>,
    last_tool_name: Option<String>,
    open_turn_start: Option<DateTime<Utc>>,
}

fn claude_cache() -> &'static Mutex<HashMap<PathBuf, CachedClaude>> {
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
    let mut primary: Vec<(std::time::SystemTime, u64, String, PathBuf, Option<PathBuf>)> = Vec::new();
    let mut subagents: Vec<(std::time::SystemTime, u64, String, PathBuf, Option<PathBuf>)> = Vec::new();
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

pub fn parse_claude_jsonl(
    fallback_id: &str,
    path: &Path,
    fallback_cwd: Option<&Path>,
    known_repos: &[KnownRepo],
    now: DateTime<Utc>,
) -> Option<SessionRecord> {
    parse_claude_jsonl_with_meta(fallback_id, path, None, fallback_cwd, known_repos, now)
}

fn parse_claude_jsonl_with_meta(
    fallback_id: &str,
    path: &Path,
    known_meta: Option<(u64, SystemTime)>,
    fallback_cwd: Option<&Path>,
    known_repos: &[KnownRepo],
    now: DateTime<Utc>,
) -> Option<SessionRecord> {
    // Fast path before opening the file (P4): if directory metadata already matches the cache, 0 syscalls!
    if let Some((file_len, raw_mtime)) = known_meta {
        if let Ok(guard) = claude_cache().lock() {
            if let Some(hit) = guard.get(path) {
                if hit.len == file_len && system_time_to_ns(hit.mtime) == system_time_to_ns(raw_mtime) {
                    let mut rec = hit.record.clone();
                    let age_secs = rec
                        .updated_at
                        .map(|t| (now - t).num_seconds().max(0))
                        .unwrap_or(9999);
                    rec.status = infer_claude_status(
                        &hit.last_entry_type,
                        hit.last_stop_reason.as_deref(),
                        hit.last_tool_name.as_deref(),
                        age_secs,
                    );
                    if !rec.pending_questions.is_empty() {
                        rec.status = SessionStatus::Waiting;
                    }
                    if rec.status.is_active() {
                        if let Some(start) = hit.open_turn_start {
                            rec.last_turn_secs = Some((now - start).num_milliseconds().max(0) as f64 / 1000.0);
                        }
                    }
                    return Some(rec);
                }
            }
        }
    }

    let mut file = File::open(path).ok()?;
    let meta = file.metadata().ok();
    let file_len = meta.as_ref().map(|m| m.len()).unwrap_or(0);
    let raw_mtime = meta
        .as_ref()
        .and_then(|m| m.modified().ok())
        .unwrap_or(SystemTime::UNIX_EPOCH);
    let file_mtime: Option<DateTime<Utc>> = meta
        .and_then(|m| m.modified().ok())
        .map(DateTime::<Utc>::from);

    // Fast path: reuse parsed record when (len, mtime) are unchanged (0 bytes read!), or
    // grab a cached snapshot to parse ONLY appended bytes when the file grew (P5 + C2).
    let mut incremental_base: Option<CachedClaude> = None;
    if let Ok(guard) = claude_cache().lock() {
        if let Some(hit) = guard.get(path) {
            if hit.len == file_len && system_time_to_ns(hit.mtime) == system_time_to_ns(raw_mtime) {
                let mut rec = hit.record.clone();
                let age_secs = rec
                    .updated_at
                    .map(|t| (now - t).num_seconds().max(0))
                    .unwrap_or(9999);
                rec.status = infer_claude_status(
                    &hit.last_entry_type,
                    hit.last_stop_reason.as_deref(),
                    hit.last_tool_name.as_deref(),
                    age_secs,
                );
                if !rec.pending_questions.is_empty() {
                    rec.status = SessionStatus::Waiting;
                }
                if rec.status.is_active() {
                    if let Some(start) = hit.open_turn_start {
                        rec.last_turn_secs =
                            Some((now - start).num_milliseconds().max(0) as f64 / 1000.0);
                    }
                }
                return Some(rec);
            }
            if hit.len > 0 && file_len > hit.len && !hit.record.id.is_empty() {
                incremental_base = Some(hit.clone());
            }
        }
    }

    // Read only appended bytes on growth (O(delta) live tracking + exact running totals past 2 MB).
    let mut parsed_len = file_len;
    let lines_to_parse: Vec<String> = if let Some(ref base) = incremental_base {
        if file.seek(SeekFrom::Start(base.len)).is_ok() {
            let mut delta = Vec::new();
            let _ = file.read_to_end(&mut delta);
            // Only consume up to the last newline so a half-flushed JSONL line waits for the next pass.
            let complete_end = delta
                .iter()
                .rposition(|&b| b == b'\n')
                .map(|i| i + 1)
                .unwrap_or(0);
            parsed_len = base.len + complete_end as u64;
            String::from_utf8_lossy(&delta[..complete_end])
                .lines()
                .map(str::to_string)
                .collect()
        } else {
            incremental_base = None;
            Vec::new()
        }
    } else if file_len > 2 * 1024 * 1024 {
        let mut head = vec![0u8; 32 * 1024];
        let n_head = file.read(&mut head).unwrap_or(0);
        head.truncate(n_head);
        let tail_len = 512 * 1024u64;
        let _ = file.seek(SeekFrom::End(-(tail_len as i64)));
        let mut tail = Vec::with_capacity(tail_len as usize);
        let _ = file.read_to_end(&mut tail);
        let mut combined = Vec::new();
        for l in String::from_utf8_lossy(&head).lines() {
            combined.push(l.to_string());
        }
        combined.push("__HEARTH_GAP__".to_string());
        // Skip first partial line of tail slice
        for l in String::from_utf8_lossy(&tail).lines().skip(1) {
            combined.push(l.to_string());
        }
        combined
    } else {
        BufReader::new(file)
            .lines()
            .map_while(Result::ok)
            .collect()
    };

    let (
        mut session_id,
        mut cwd,
        mut branch,
        mut model,
        mut summary_title,
        mut first_user_text,
        mut last_role,
        mut last_message,
        mut recent,
        mut tokens,
        mut images,
        mut started_at,
        mut updated_at,
        mut turn_start,
        mut active_secs,
        mut last_turn_secs,
        mut turn_count,
        mut last_entry_type,
        mut last_stop_reason,
        mut last_tool_name,
        mut saw_any_message,
        mut pending_questions,
        prev_repo,
    ) = if let Some(base) = incremental_base {
        let r = base.record;
        let existing_title = (!r.title.is_empty() && r.title != "(untitled)").then_some(r.title);
        (
            r.id,
            r.cwd,
            r.branch,
            r.model,
            existing_title,
            None,
            r.last_role,
            r.last_message,
            r.recent_messages,
            r.tokens,
            r.images,
            r.started_at,
            r.updated_at,
            base.open_turn_start,
            r.active_secs,
            r.last_turn_secs,
            r.turn_count,
            base.last_entry_type,
            base.last_stop_reason,
            base.last_tool_name,
            true,
            r.pending_questions,
            Some(r.repo),
        )
    } else {
        (
            fallback_id.to_string(),
            fallback_cwd.map(|p| p.to_path_buf()),
            None,
            String::new(),
            None,
            None,
            String::from("assistant"),
            String::new(),
            Vec::new(),
            TokenUsage::default(),
            Vec::new(),
            None,
            None,
            None,
            0.0_f64,
            None,
            0usize,
            String::new(),
            None,
            None,
            false,
            Vec::new(),
            None,
        )
    };
    let mut hint_buf = String::new();

    for line in lines_to_parse {
        if line == "__HEARTH_GAP__" {
            turn_start = None;
            continue;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };

        if let Some(sid) = v.get("sessionId").and_then(|x| x.as_str()) {
            if !sid.is_empty() {
                session_id = sid.to_string();
            }
        }
        if let Some(c) = v.get("cwd").and_then(|x| x.as_str()) {
            if !c.is_empty() {
                cwd = Some(PathBuf::from(c));
            }
        }
        if let Some(b) = v.get("gitBranch").and_then(|x| x.as_str()) {
            if !b.is_empty() {
                branch = Some(b.to_string());
            }
        }

        let ts = v
            .get("timestamp")
            .and_then(|x| x.as_str())
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|dt| dt.with_timezone(&Utc));
        if let Some(t) = ts {
            if started_at.is_none() {
                started_at = Some(t);
            }
            updated_at = Some(t);
        }

        let etype = v.get("type").and_then(|x| x.as_str()).unwrap_or("");
        if etype == "summary" {
            if let Some(sum) = v.get("summary").and_then(|x| x.as_str()) {
                if !sum.trim().is_empty() {
                    summary_title = Some(sum.trim().to_string());
                }
            }
            continue;
        }

        if etype != "user" && etype != "assistant" {
            continue;
        }
        saw_any_message = true;
        last_entry_type = etype.to_string();

        let msg = v.get("message");
        if etype == "user" {
            pending_questions.clear();
            let is_tool_result = msg
                .and_then(|m| m.get("content"))
                .and_then(|c| c.as_array())
                .map(|arr| {
                    arr.iter()
                        .any(|b| b.get("type").and_then(|x| x.as_str()) == Some("tool_result"))
                })
                .unwrap_or(false);

            let text = extract_claude_content_text(msg.and_then(|m| m.get("content")));
            if !text.is_empty() {
                for p in extract_png_paths(&text) {
                    if !images.contains(&p) {
                        images.push(p);
                    }
                }
                if hint_buf.len() < 4096 {
                    hint_buf.push(' ');
                    hint_buf.push_str(safe_prefix(&text, 400));
                }
            }

            if !is_tool_result {
                let clean_user = strip_system_tags(&text);
                if !clean_user.is_empty() {
                    if first_user_text.is_none() {
                        first_user_text = Some(clean_user.clone());
                    }
                    last_role = "user".to_string();
                    last_message = truncate_clean(&clean_user, 180);
                    push_recent(
                        &mut recent,
                        MessagePreview {
                            role: "user".to_string(),
                            text: truncate_clean(&clean_user, 400),
                            timestamp: ts,
                            tool_name: None,
                        },
                    );
                }
                turn_start = ts;
                turn_count += 1;
                last_stop_reason = None;
                last_tool_name = None;
            }
        } else if etype == "assistant" {
            if let Some(m) = msg.and_then(|m| m.get("model")).and_then(|x| x.as_str()) {
                let trimmed = m.trim();
                // Ignore synthetic system entries like `<synthetic>` so real model names stay intact.
                if !trimmed.is_empty() && !trimmed.starts_with('<') {
                    model = normalize_model_name(trimmed);
                }
            }
            if let Some(u) = msg.and_then(|m| m.get("usage")) {
                let inp = u.get("input_tokens").and_then(|x| x.as_u64()).unwrap_or(0);
                let out = u.get("output_tokens").and_then(|x| x.as_u64()).unwrap_or(0);
                let cr = u
                    .get("cache_read_input_tokens")
                    .and_then(|x| x.as_u64())
                    .unwrap_or(0);
                let cc = u
                    .get("cache_creation_input_tokens")
                    .and_then(|x| x.as_u64())
                    .unwrap_or(0);
                tokens.add(TokenUsage {
                    input: inp,
                    output: out,
                    thinking: 0,
                    cache_read: cr,
                    cache_creation: cc,
                });
            }

            let stop_reason = msg
                .and_then(|m| m.get("stop_reason"))
                .and_then(|x| x.as_str())
                .map(|s| s.to_string());
            last_stop_reason = stop_reason.clone();

            let (text, tool_names) =
                extract_claude_assistant_blocks(msg.and_then(|m| m.get("content")));
            pending_questions =
                extract_claude_ask_questions(msg.and_then(|m| m.get("content")));
            if !text.is_empty() {
                for p in extract_png_paths(&text) {
                    if !images.contains(&p) {
                        images.push(p);
                    }
                }
                if hint_buf.len() < 4096 {
                    hint_buf.push(' ');
                    hint_buf.push_str(safe_prefix(&text, 400));
                }
            }

            if !tool_names.is_empty() {
                last_tool_name = tool_names.last().cloned();
                if text.is_empty() {
                    last_role = "tool".to_string();
                    last_message = format!("Tool: {}", tool_names.join(", "));
                }
                push_recent(
                    &mut recent,
                    MessagePreview {
                        role: "tool".to_string(),
                        text: format!("Tool: {}", tool_names.join(", ")),
                        timestamp: ts,
                        tool_name: last_tool_name.clone(),
                    },
                );
            } else {
                last_tool_name = None;
            }

            if !text.is_empty() {
                last_role = "assistant".to_string();
                last_message = truncate_clean(&text, 180);
                push_recent(
                    &mut recent,
                    MessagePreview {
                        role: "assistant".to_string(),
                        text: truncate_clean(&text, 480),
                        timestamp: ts,
                        tool_name: None,
                    },
                );
            }

            if stop_reason.as_deref() == Some("end_turn") {
                if let (Some(start), Some(end)) = (turn_start.take(), ts) {
                    let secs = (end - start).num_milliseconds().max(0) as f64 / 1000.0;
                    if secs <= 3600.0 {
                        active_secs += secs;
                        last_turn_secs = Some(secs);
                    }
                }
            }
        }
    }

    if !saw_any_message {
        return None;
    }

    let updated = updated_at.or(file_mtime);
    let age_secs = updated
        .map(|t| (now - t).num_seconds().max(0))
        .unwrap_or(9999);

    let mut status = infer_claude_status(
        &last_entry_type,
        last_stop_reason.as_deref(),
        last_tool_name.as_deref(),
        age_secs,
    );
    if !pending_questions.is_empty() {
        status = SessionStatus::Waiting;
    }

    if status.is_active() {
        if let Some(start) = turn_start {
            let live = (now - start).num_milliseconds().max(0) as f64 / 1000.0;
            last_turn_secs = Some(live);
        }
    }

    if model.is_empty() {
        model = "Claude".to_string();
    }

    let title = summary_title
        .or(first_user_text)
        .as_deref()
        .map(|s| truncate_clean(s, 72))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "(untitled)".to_string());

    let repo = prev_repo
        .filter(|r| !r.is_empty() && r != "unassigned")
        .unwrap_or_else(|| resolve_repo_name(cwd.as_deref(), Some(&hint_buf), known_repos));

    let is_subagent = fallback_id.starts_with("agent-");
    let record = SessionRecord {
        id: session_id,
        provider: Provider::Anthropic,
        model,
        title,
        repo,
        cwd,
        branch,
        status,
        last_role,
        last_message,
        recent_messages: recent,
        started_at,
        updated_at: updated,
        last_turn_secs,
        active_secs,
        turn_count,
        tokens,
        images,
        source_path: Some(path.to_path_buf()),
        is_subagent,
        pending_questions,
        archived: false,
        pinned: false,
        notes: String::new(),
        parent_session_id: None,
    };

    if let Ok(mut guard) = claude_cache().lock() {
        // Bounded eviction (P3): drop oldest 25% by mtime instead of wiping the entire cache.
        if guard.len() >= 512 && !guard.contains_key(path) {
            let mut by_age: Vec<(PathBuf, SystemTime)> =
                guard.iter().map(|(k, v)| (k.clone(), v.mtime)).collect();
            by_age.sort_by_key(|(_, m)| *m);
            for (old_k, _) in by_age.into_iter().take(128) {
                guard.remove(&old_k);
            }
        }
        guard.insert(
            path.to_path_buf(),
            CachedClaude {
                len: parsed_len,
                mtime: raw_mtime,
                record: record.clone(),
                last_entry_type,
                last_stop_reason,
                last_tool_name,
                open_turn_start: turn_start,
            },
        );
    }

    Some(record)
}

fn infer_claude_status(
    last_type: &str,
    stop_reason: Option<&str>,
    last_tool: Option<&str>,
    age_secs: i64,
) -> SessionStatus {
    if age_secs <= 25 {
        if last_type == "user" {
            return SessionStatus::Answering;
        }
        if stop_reason == Some("tool_use") {
            return SessionStatus::ToolUse(last_tool.unwrap_or("tool").to_string());
        }
        if stop_reason.is_none() {
            return SessionStatus::Answering;
        }
    }
    SessionStatus::Idle
}

pub(crate) fn extract_claude_content_text(content: Option<&Value>) -> String {
    let Some(c) = content else {
        return String::new();
    };
    if let Some(s) = c.as_str() {
        return s.trim().to_string();
    }
    if let Some(arr) = c.as_array() {
        let mut parts = Vec::new();
        for item in arr {
            let kind = item.get("type").and_then(|x| x.as_str()).unwrap_or("");
            if kind == "text" {
                if let Some(t) = item.get("text").and_then(|x| x.as_str()) {
                    parts.push(t);
                }
            }
        }
        return parts.join("\n").trim().to_string();
    }
    String::new()
}

pub(crate) fn extract_claude_assistant_blocks(content: Option<&Value>) -> (String, Vec<String>) {
    let Some(c) = content else {
        return (String::new(), Vec::new());
    };
    if let Some(s) = c.as_str() {
        return (s.trim().to_string(), Vec::new());
    }
    let mut text_parts = Vec::new();
    let mut tools = Vec::new();
    if let Some(arr) = c.as_array() {
        for item in arr {
            let kind = item.get("type").and_then(|x| x.as_str()).unwrap_or("");
            match kind {
                "text" => {
                    if let Some(t) = item.get("text").and_then(|x| x.as_str()) {
                        text_parts.push(t);
                    }
                }
                "tool_use" => {
                    if let Some(name) = item.get("name").and_then(|x| x.as_str()) {
                        tools.push(name.to_string());
                    }
                }
                _ => {}
            }
        }
    }
    (text_parts.join("\n").trim().to_string(), tools)
}

pub(crate) fn strip_system_tags(s: &str) -> String {
    let mut cur = s.trim();
    loop {
        if let Some(rest) = cur.strip_prefix("<system-reminder>") {
            if let Some(end) = rest.find("</system-reminder>") {
                cur = rest[end + "</system-reminder>".len()..].trim();
                continue;
            }
            cur = rest.trim();
        }
        // Strip verbose cross-session boilerplate prefix so sidebar thread titles stay crisp
        if let Some(rest) = cur.strip_prefix("Background (from the session that started this one):") {
            cur = rest.trim();
            continue;
        }
        if let Some(rest) = cur.strip_prefix("<side-sessions-event>") {
            if let Some(end) = rest.find("</side-sessions-event>") {
                cur = rest[end + "</side-sessions-event>".len()..].trim();
                continue;
            }
            cur = rest.trim();
        }
        if let Some(rest) = cur.strip_prefix("Another Claude session sent a message:") {
            cur = rest.trim();
            continue;
        }
        break;
    }
    cur.to_string()
}

fn push_recent(list: &mut Vec<MessagePreview>, item: MessagePreview) {
    if list.len() >= 14 {
        list.remove(0);
    }
    list.push(item);
}

fn extract_claude_ask_questions(content: Option<&Value>) -> Vec<QuestionPrompt> {
    let mut out = Vec::new();
    let Some(arr) = content.and_then(|c| c.as_array()) else {
        return out;
    };
    for item in arr {
        if item.get("type").and_then(|x| x.as_str()) != Some("tool_use") {
            continue;
        }
        let name = item.get("name").and_then(|x| x.as_str()).unwrap_or("");
        if name != "AskUserQuestion" && name != "ask_question" {
            continue;
        }
        if let Some(qs) = item.pointer("/input/questions").and_then(|x| x.as_array()) {
            for q in qs {
                let q_text = q
                    .get("question")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let multi = q
                    .get("multiSelect")
                    .or_else(|| q.get("is_multi_select"))
                    .and_then(|x| x.as_bool())
                    .unwrap_or(false);
                let opts: Vec<String> = q
                    .get("options")
                    .and_then(|x| x.as_array())
                    .map(|oa| {
                        oa.iter()
                            .filter_map(|o| {
                                o.as_str()
                                    .or_else(|| o.get("label").and_then(|x| x.as_str()))
                                    .map(|s| s.trim().to_string())
                            })
                            .filter(|s| !s.is_empty())
                            .collect()
                    })
                    .unwrap_or_default();
                if !q_text.is_empty() && !opts.is_empty() {
                    out.push(QuestionPrompt {
                        question: q_text,
                        options: opts,
                        is_multi_select: multi,
                    });
                }
            }
        }
    }
    out
}

/// Build Anthropic Claude usage buckets (`5h` & `weekly`) matching Antigravity's `QuotaBucket`
/// model. Uses an optional `<hearth_state_dir>/claude-quota.json` snapshot when present and fresh,
/// otherwise computes accurate local rolling 5-hour and 7-day activity/token telemetry from the
/// scanned Claude JSONL sessions.
pub fn compute_claude_usage_buckets(
    sessions: &[SessionRecord],
    now: DateTime<Utc>,
    hearth_state_dir: &Path,
) -> Vec<QuotaBucket> {
    // 1. Optional exact rate-limit snapshot mirrored to ~/.hearth/claude-quota.json
    let quota_file = hearth_state_dir.join("claude-quota.json");
    if let Ok(raw) = std::fs::read_to_string(&quota_file) {
        if let Ok(v) = serde_json::from_str::<Value>(&raw) {
            let mut exact = Vec::new();
            for (key, id, name, window) in [
                ("five_hour", "claude-5h", "Claude 5-Hour Limit Remaining", "5h"),
                ("seven_day", "claude-weekly", "Claude 7-Day Limit Remaining", "weekly"),
            ] {
                if let Some(obj) = v.get(key) {
                    if let Some(used_pct) = obj.get("used_percentage").and_then(|x| x.as_f64()) {
                        let rem = ((100.0 - used_pct) / 100.0).clamp(0.0, 1.0);
                        let reset_time = obj.get("resets_at").and_then(|r| {
                            r.as_str()
                                .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                                .map(|dt| dt.with_timezone(&Utc))
                                .or_else(|| {
                                    r.as_i64().and_then(|n| {
                                        let secs = if n > 1_000_000_000_000 { n / 1000 } else { n };
                                        DateTime::from_timestamp(secs, 0)
                                    })
                                })
                        });
                        exact.push(QuotaBucket {
                            provider: Provider::Anthropic,
                            group: "Claude Models".to_string(),
                            id: id.to_string(),
                            name: name.to_string(),
                            window: window.to_string(),
                            remaining_fraction: rem,
                            reset_time,
                            description: Some(format!("{:.0}% used", used_pct.clamp(0.0, 100.0))),
                        });
                    }
                }
            }
            if !exact.is_empty() {
                return exact;
            }
        }
    }

    // 2. Local rolling 5h & 7d telemetry computed directly from scanned Claude sessions
    if !sessions.iter().any(|s| s.provider == Provider::Anthropic) {
        return Vec::new();
    }
    let cutoff_5h = now - Duration::hours(5);
    let cutoff_7d = now - Duration::days(7);
    let mut tok_5h = TokenUsage::default();
    let mut sess_5h = 0usize;
    let mut earliest_5h: Option<DateTime<Utc>> = None;
    let mut tok_7d = TokenUsage::default();
    let mut sess_7d = 0usize;

    for s in sessions {
        if s.provider != Provider::Anthropic {
            continue;
        }
        let Some(ts) = s.updated_at else {
            continue;
        };
        if ts >= cutoff_7d {
            tok_7d.add(s.tokens);
            sess_7d += 1;
        }
        if ts >= cutoff_5h {
            tok_5h.add(s.tokens);
            sess_5h += 1;
            if earliest_5h.is_none_or(|e| ts < e) {
                earliest_5h = Some(ts);
            }
        }
    }

    // Soft reference envelopes for local visual budget gauge (Pro/Max typical 5h & 7d output+input)
    let billable_5h = tok_5h.input + tok_5h.output + (tok_5h.cache_read / 10);
    let billable_7d = tok_7d.input + tok_7d.output + (tok_7d.cache_read / 10);
    let rem_5h = (1.0 - (billable_5h as f64 / 25_000_000.0)).clamp(0.05, 1.0);
    let rem_7d = (1.0 - (billable_7d as f64 / 180_000_000.0)).clamp(0.05, 1.0);

    let cache_total = tok_5h.input + tok_5h.cache_read + tok_5h.cache_creation;
    let cache_pct = if cache_total > 0 {
        ((tok_5h.cache_read as f64 / cache_total as f64) * 100.0).round() as u32
    } else {
        0
    };

    vec![
        QuotaBucket {
            provider: Provider::Anthropic,
            group: "Claude Models".to_string(),
            id: "claude-5h".to_string(),
            name: "Claude 5h Est.".to_string(),
            window: "5h".to_string(),
            remaining_fraction: rem_5h,
            reset_time: earliest_5h.map(|t| t + Duration::hours(5)),
            description: Some(format!(
                "{} tok · {} sess · {}% cache (est.)",
                format_tokens(tok_5h.total()),
                sess_5h,
                cache_pct
            )),
        },
        QuotaBucket {
            provider: Provider::Anthropic,
            group: "Claude Models".to_string(),
            id: "claude-weekly".to_string(),
            name: "Claude 7d Est.".to_string(),
            window: "weekly".to_string(),
            remaining_fraction: rem_7d,
            reset_time: None,
            description: Some(format!(
                "{} tok · {} sess (est.)",
                format_tokens(tok_7d.total()),
                sess_7d
            )),
        },
    ]
}
