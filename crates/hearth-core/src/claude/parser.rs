use super::content::{
    extract_claude_ask_questions, extract_claude_assistant_blocks, extract_claude_content_text, queued_prompt,
    infer_claude_status, is_automated_text, is_harness_note, is_stand_in, push_recent, strip_system_tags,
};
use super::{claude_cache, CachedClaude};
use crate::db::system_time_to_ns;
use crate::model::{
    extract_png_paths, normalize_model_name, safe_prefix, truncate_clean, MessagePreview, Provider,
    QuestionPrompt, SessionRecord, SessionStatus, TokenUsage,
};
use crate::repo::{settled_repo_name, KnownRepo};
use crate::work::Work;
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Transcripts up to this size are read whole; of longer ones, only the two ends.
pub(super) const READ_WHOLE_MAX: u64 = 2 * 1024 * 1024;

pub fn parse_claude_jsonl(
    fallback_id: &str,
    path: &Path,
    fallback_cwd: Option<&Path>,
    known_repos: &[KnownRepo],
    now: DateTime<Utc>,
) -> Option<SessionRecord> {
    parse_claude_jsonl_with_meta(fallback_id, path, None, fallback_cwd, known_repos, now)
}

/// The time of a turn from its first line to its last; a longer one counts as an hour, since the PC may have slept.
fn turn_secs(start: Option<DateTime<Utc>>, end: Option<DateTime<Utc>>) -> Option<f64> {
    Some(((end? - start?).num_milliseconds().max(0) as f64 / 1000.0).min(3600.0))
}

fn refresh_cached_claude(hit: &CachedClaude, now: DateTime<Utc>) -> SessionRecord {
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
    rec
}

/// Marks a line whose plan calls count though the rest of it is skipped.
const PLAN_MARK: &str = "__HEARTH_PLAN__";
/// How far before a long transcript's tail its plan calls are looked for.
const PLAN_LOOKBACK: u64 = 6 * 1024 * 1024;

/// The plan calls just before `end`, where the rest of a transcript is read from: a plan is often written once and then
/// only advanced. `finish_line`: the reader drops the line `end` falls in, so it is read here.
/// Only for a transcript written in the last day; an older one's plan is over.
fn earlier_plan_calls(file: &mut File, end: u64, finish_line: bool) -> Vec<String> {
    let recent = file
        .metadata()
        .and_then(|m| m.modified())
        .is_ok_and(|t| t.elapsed().map_or(true, |age| age.as_secs() < 24 * 3600));
    let start = end.saturating_sub(PLAN_LOOKBACK);
    if !recent || file.seek(SeekFrom::Start(start)).is_err() {
        return Vec::new();
    }
    let mut part = Vec::new();
    let _ = Read::by_ref(file).take(end - start).read_to_end(&mut part);
    if finish_line {
        let _ = BufReader::new(file).read_until(b'\n', &mut part);
    }
    String::from_utf8_lossy(&part)
        .lines()
        .skip(usize::from(start > 0))
        .filter(|l| l.contains("\"tool_use\"") && (PLAN_NAMES.iter().any(|n| l.contains(n)) || writes_a_page(l)))
        .map(|l| format!("{PLAN_MARK}{l}"))
        .collect()
}

const PLAN_NAMES: [&str; 6] = ["update_plan\"", "wrap_up\"", "TodoWrite\"", "TaskCreate\"", "TaskUpdate\"", "hearth_plan\""];

fn writes_a_page(line: &str) -> bool {
    line.contains("\"Write\"") && (line.contains(".html\"") || line.contains(".htm\""))
}

/// Each tool call of a message: its name, input and id.
fn tool_uses(content: Option<&Value>) -> Vec<(&str, Option<&Value>, Option<&str>)> {
    content
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|b| b.get("type").and_then(Value::as_str) == Some("tool_use"))
        .filter_map(|b| Some((b.get("name")?.as_str()?, b.get("input"), b.get("id").and_then(Value::as_str))))
        .collect()
}

fn read_jsonl_lines(
    file: &mut File,
    file_len: u64,
    incremental_base: &mut Option<CachedClaude>,
) -> (u64, Vec<String>) {
    if let Some(ref base) = incremental_base {
        let mut lines = if base.plan_read { Vec::new() } else { earlier_plan_calls(file, base.len, false) };
        if file.seek(SeekFrom::Start(base.len)).is_ok() {
            let mut delta = Vec::new();
            let _ = file.read_to_end(&mut delta);
            let complete_end = delta
                .iter()
                .rposition(|&b| b == b'\n')
                .map(|i| i + 1)
                .unwrap_or(0);
            let parsed_len = base.len + complete_end as u64;
            lines.extend(String::from_utf8_lossy(&delta[..complete_end]).lines().map(str::to_string));
            return (parsed_len, lines);
        }
        *incremental_base = None;
        return (file_len, Vec::new());
    }

    if file_len > READ_WHOLE_MAX {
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
        combined.extend(earlier_plan_calls(file, file_len - tail_len, true));
        for l in String::from_utf8_lossy(&tail).lines().skip(1) {
            combined.push(l.to_string());
        }
        return (file_len, combined);
    }

    let lines = BufReader::new(file)
        .lines()
        .map_while(Result::ok)
        .collect();
    (file_len, lines)
}

struct ClaudeParseState {
    session_id: String,
    cwd: Option<PathBuf>,
    branch: Option<String>,
    model: String,
    custom_title_event: Option<String>,
    agent_name_event: Option<String>,
    summary_event: Option<String>,
    prev_title: Option<String>,
    first_user_text: Option<String>,
    last_role: String,
    last_message: String,
    recent: Vec<MessagePreview>,
    tokens: TokenUsage,
    images: Vec<PathBuf>,
    started_at: Option<DateTime<Utc>>,
    updated_at: Option<DateTime<Utc>>,
    turn_start: Option<DateTime<Utc>>,
    /// The last line of the turn that is open. A stopped turn never says that it ended.
    turn_end: Option<DateTime<Utc>>,
    /// Of the turns before the open one.
    active_secs: f64,
    last_turn_secs: Option<f64>,
    turn_count: usize,
    last_entry_type: String,
    last_stop_reason: Option<String>,
    last_tool_name: Option<String>,
    saw_any_message: bool,
    pending_questions: Vec<QuestionPrompt>,
    work: Work,
    prev_repo: Option<String>,
}

impl ClaudeParseState {
    fn from_base(
        base: Option<CachedClaude>,
        fallback_id: &str,
        fallback_cwd: Option<&Path>,
    ) -> Self {
        if let Some(base) = base {
            let r = base.record;
            let existing_title = (!r.title.is_empty() && r.title != "(untitled)").then_some(r.title);
            Self {
                session_id: r.id,
                cwd: r.cwd,
                branch: r.branch,
                model: r.model,
                custom_title_event: base.custom_title_event,
                agent_name_event: base.agent_name_event,
                summary_event: base.summary_event,
                prev_title: existing_title,
                first_user_text: None,
                last_role: r.last_role,
                last_message: r.last_message,
                recent: r.recent_messages,
                tokens: r.tokens,
                images: r.images,
                started_at: r.started_at,
                updated_at: r.updated_at,
                turn_start: base.open_turn_start,
                turn_end: base.open_turn_end,
                active_secs: (r.active_secs - turn_secs(base.open_turn_start, base.open_turn_end).unwrap_or(0.0)).max(0.0),
                last_turn_secs: r.last_turn_secs,
                turn_count: r.turn_count,
                last_entry_type: base.last_entry_type,
                last_stop_reason: base.last_stop_reason,
                last_tool_name: base.last_tool_name,
                saw_any_message: true,
                pending_questions: r.pending_questions,
                work: r.work,
                prev_repo: Some(r.repo),
            }
        } else {
            Self {
                session_id: fallback_id.to_string(),
                cwd: fallback_cwd.map(|p| p.to_path_buf()),
                branch: None,
                model: String::new(),
                custom_title_event: None,
                agent_name_event: None,
                summary_event: None,
                prev_title: None,
                first_user_text: None,
                last_role: String::from("assistant"),
                last_message: String::new(),
                recent: Vec::new(),
                tokens: TokenUsage::default(),
                images: Vec::new(),
                started_at: None,
                updated_at: None,
                turn_start: None,
                turn_end: None,
                active_secs: 0.0,
                last_turn_secs: None,
                turn_count: 0,
                last_entry_type: String::new(),
                last_stop_reason: None,
                last_tool_name: None,
                saw_any_message: false,
                pending_questions: Vec::new(),
                work: Work::default(),
                prev_repo: None,
            }
        }
    }

    /// Counts the open turn, if there is one, up to its last line.
    fn close_turn(&mut self) {
        if let Some(secs) = turn_secs(self.turn_start.take(), self.turn_end.take()) {
            self.active_secs += secs;
            self.last_turn_secs = Some(secs);
        }
    }
}

pub(super) fn parse_claude_jsonl_with_meta(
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
                    return Some(refresh_cached_claude(hit, now));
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

    let mut incremental_base: Option<CachedClaude> = None;
    if let Ok(guard) = claude_cache().lock() {
        if let Some(hit) = guard.get(path) {
            let unchanged = hit.len == file_len && system_time_to_ns(hit.mtime) == system_time_to_ns(raw_mtime);
            if unchanged && hit.plan_read {
                return Some(refresh_cached_claude(hit, now));
            }
            if hit.len > 0 && (unchanged || file_len > hit.len) && !hit.record.id.is_empty() {
                incremental_base = Some(hit.clone());
            }
        }
    }

    let (parsed_len, lines_to_parse) = read_jsonl_lines(&mut file, file_len, &mut incremental_base);
    let mut st = ClaudeParseState::from_base(incremental_base, fallback_id, fallback_cwd);
    let mut hint_buf = String::new();

    for line in lines_to_parse {
        if line == "__HEARTH_GAP__" {
            (st.turn_start, st.turn_end) = (None, None);
            // Its size at the start says nothing of the end.
            st.work.context = None;
            continue;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(earlier) = trimmed.strip_prefix(PLAN_MARK) {
            // From the part of a long transcript that is skipped: only its plan calls and the pages it wrote count. The app also keeps copies
            // of a message in rows of another type (`api-request-blob`); counting those would advance a plan twice.
            if let Some(v) = serde_json::from_str::<Value>(earlier).ok().filter(|v| v["type"] == "assistant") {
                for (name, input, _) in tool_uses(v.pointer("/message/content")) {
                    st.work.kept_call(name, input);
                }
            }
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        // Typed while a turn runs: a message of the person's, but not a new turn.
        let queued = queued_prompt(&v);
        let mid_turn = queued.is_some();
        let v = queued.unwrap_or(v);

        if let Some(sid) = v.get("sessionId").and_then(|x| x.as_str()).filter(|s| !s.is_empty()) {
            st.session_id = sid.to_string();
        }
        if let Some(c) = v.get("cwd").and_then(|x| x.as_str()).filter(|s| !s.is_empty()) {
            st.cwd = Some(PathBuf::from(c));
        }
        // "HEAD" is what Claude Code writes for a folder with no branch, or no Git at all.
        if let Some(b) = v.get("gitBranch").and_then(|x| x.as_str()).filter(|s| !s.is_empty() && *s != "HEAD") {
            st.branch = Some(b.to_string());
        }

        let ts = v
            .get("timestamp")
            .and_then(|x| x.as_str())
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|dt| dt.with_timezone(&Utc));
        if let Some(t) = ts {
            if st.started_at.is_none() {
                st.started_at = Some(t);
            }
            st.updated_at = Some(t);
        }

        let etype = v.get("type").and_then(|x| x.as_str()).unwrap_or("");
        match etype {
            "custom-title" => {
                if let Some(t) = v.get("customTitle").and_then(|x| x.as_str()) {
                    let t = t.trim();
                    if !t.is_empty() {
                        st.custom_title_event = Some(t.to_string());
                    }
                }
                continue;
            }
            "agent-name" => {
                if let Some(t) = v.get("agentName").and_then(|x| x.as_str()) {
                    let t = t.trim();
                    if !t.is_empty() {
                        st.agent_name_event = Some(t.to_string());
                    }
                }
                continue;
            }
            // The title Claude Code gives a session by itself, under its old name and its present one.
            "summary" | "ai-title" => {
                if let Some(sum) = v.get("summary").or_else(|| v.get("aiTitle")).and_then(|x| x.as_str()) {
                    let sum = sum.trim();
                    if !sum.is_empty() {
                        st.summary_event = Some(sum.to_string());
                    }
                }
                continue;
            }
            // A summary took the place of what was said: the next call says how long the conversation is now.
            "system" if v["subtype"] == "compact_boundary" && v["isSidechain"] != true => {
                st.work.context = None;
                continue;
            }
            "user" | "assistant" => {}
            _ => continue,
        }
        st.saw_any_message = true;
        st.last_entry_type = etype.to_string();

        let msg = v.get("message");
        if etype == "user" {
            st.pending_questions.clear();
            for b in msg.and_then(|m| m.get("content")).and_then(Value::as_array).into_iter().flatten() {
                if b.get("type").and_then(Value::as_str) == Some("tool_result") {
                    st.work.tool_result(b.get("tool_use_id").and_then(Value::as_str), ts);
                }
            }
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
                    if !st.images.contains(&p) {
                        st.images.push(p);
                    }
                }
                if hint_buf.len() < 4096 {
                    hint_buf.push(' ');
                    hint_buf.push_str(safe_prefix(&text, 400));
                }
            }

            if !is_tool_result {
                let clean_user = strip_system_tags(&text);
                if !clean_user.is_empty() && !is_harness_note(&v) {
                    st.work.asked(ts);
                    if st.first_user_text.is_none() && !is_automated_text(&clean_user) {
                        st.first_user_text = Some(clean_user.clone());
                    }
                    st.last_role = "user".to_string();
                    st.last_message = truncate_clean(&clean_user, 180);
                    push_recent(
                        &mut st.recent,
                        MessagePreview {
                            role: "user".to_string(),
                            text: truncate_clean(&clean_user, 400),
                            timestamp: ts,
                            tool_name: None,
                        },
                    );
                }
                if !mid_turn {
                    st.work.idle(ts);
                    st.close_turn();
                    st.turn_start = ts;
                    st.turn_count += 1;
                    st.last_stop_reason = None;
                    st.last_tool_name = None;
                }
            }
            st.turn_end = ts.or(st.turn_end);
        } else {
            if let Some(m) = msg.and_then(|m| m.get("model")).and_then(|x| x.as_str()) {
                let trimmed = m.trim();
                if !trimmed.is_empty() && !trimmed.starts_with('<') {
                    st.model = normalize_model_name(trimmed);
                }
            }
            if let Some(u) = msg.and_then(|m| m.get("usage")) {
                let used = TokenUsage {
                    input: u.get("input_tokens").and_then(|x| x.as_u64()).unwrap_or(0),
                    output: u.get("output_tokens").and_then(|x| x.as_u64()).unwrap_or(0),
                    thinking: 0,
                    cache_read: u
                        .get("cache_read_input_tokens")
                        .and_then(|x| x.as_u64())
                        .unwrap_or(0),
                    cache_creation: u
                        .get("cache_creation_input_tokens")
                        .and_then(|x| x.as_u64())
                        .unwrap_or(0),
                };
                // A helper's call reads its own conversation, not this one.
                if v["isSidechain"] != true {
                    st.work.model_read(&used, ts.or(st.updated_at));
                }
                st.tokens.add(used);
            }

            let stop_reason = msg
                .and_then(|m| m.get("stop_reason"))
                .and_then(|x| x.as_str())
                .map(|s| s.to_string());
            st.last_stop_reason = stop_reason.clone();

            if is_stand_in(&v) {
                continue;
            }
            st.turn_end = ts.or(st.turn_end);

            let (text, tool_names) =
                extract_claude_assistant_blocks(msg.and_then(|m| m.get("content")));
            st.pending_questions =
                extract_claude_ask_questions(msg.and_then(|m| m.get("content")));
            if !text.is_empty() {
                for p in extract_png_paths(&text) {
                    if !st.images.contains(&p) {
                        st.images.push(p);
                    }
                }
                if hint_buf.len() < 4096 {
                    hint_buf.push(' ');
                    hint_buf.push_str(safe_prefix(&text, 400));
                }
            }

            let tools = tool_uses(msg.and_then(|m| m.get("content")));
            for (name, input, id) in &tools {
                st.work.tool_call(name, *input, *id, ts);
            }
            if tools.is_empty() && (!text.is_empty() || stop_reason.as_deref() == Some("end_turn")) {
                st.work.idle(ts);
            }

            let handback = handback_report(msg.and_then(|m| m.get("content")));
            if let Some(report) = handback.as_deref().filter(|_| text.is_empty()) {
                // A subagent's last turn is its report to the lead, sent as a tool call: show the report.
                st.last_tool_name = None;
                st.last_role = "assistant".to_string();
                st.last_message = truncate_clean(report, 180);
                push_recent(
                    &mut st.recent,
                    MessagePreview {
                        role: "assistant".to_string(),
                        text: truncate_clean(report, 480),
                        timestamp: ts,
                        tool_name: None,
                    },
                );
            } else if !tool_names.is_empty() {
                st.last_tool_name = tool_names.last().cloned();
                if text.is_empty() {
                    st.last_role = "tool".to_string();
                    st.last_message = format!("Tool: {}", tool_names.join(", "));
                }
                push_recent(
                    &mut st.recent,
                    MessagePreview {
                        role: "tool".to_string(),
                        text: format!("Tool: {}", tool_names.join(", ")),
                        timestamp: ts,
                        tool_name: st.last_tool_name.clone(),
                    },
                );
            } else {
                st.last_tool_name = None;
            }

            if !text.is_empty() {
                st.last_role = "assistant".to_string();
                st.last_message = truncate_clean(&text, 180);
                push_recent(
                    &mut st.recent,
                    MessagePreview {
                        role: "assistant".to_string(),
                        text: truncate_clean(&text, 480),
                        timestamp: ts,
                        tool_name: None,
                    },
                );
            }

            if stop_reason.as_deref() == Some("end_turn") {
                st.close_turn();
            }
        }
    }

    if !st.saw_any_message {
        return None;
    }

    let updated = st.updated_at.or(file_mtime);
    let age_secs = updated.map(|t| (now - t).num_seconds().max(0)).unwrap_or(9999);

    let mut status = infer_claude_status(
        &st.last_entry_type,
        st.last_stop_reason.as_deref(),
        st.last_tool_name.as_deref(),
        age_secs,
    );
    if !st.pending_questions.is_empty() {
        status = SessionStatus::Waiting;
    }

    st.work.turn_began = st.turn_start.or(st.work.turn_began);
    let open_secs = turn_secs(st.turn_start, st.turn_end);
    st.last_turn_secs = open_secs.or(st.last_turn_secs);
    if status.is_active() {
        if let Some(start) = st.turn_start {
            st.last_turn_secs = Some((now - start).num_milliseconds().max(0) as f64 / 1000.0);
        }
    }

    if st.model.is_empty() {
        st.model = "Claude".to_string();
    }

    let title = st
        .custom_title_event
        .as_deref()
        .or(st.agent_name_event.as_deref())
        .or(st.summary_event.as_deref())
        .or(st.prev_title.as_deref())
        .or(st.first_user_text.as_deref())
        .map(|s| truncate_clean(s, 72))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "(untitled)".to_string());

    let repo = settled_repo_name(st.prev_repo, st.cwd.as_deref(), Some(&hint_buf), known_repos);

    // A subagent's lines carry its parent's `sessionId`: keep the file's own id and link the parent.
    let is_subagent = fallback_id.starts_with("agent-");
    let (id, parent_session_id) = if is_subagent {
        let parent = Some(st.session_id).filter(|sid| !sid.is_empty() && sid != fallback_id);
        (fallback_id.to_string(), parent)
    } else {
        (st.session_id, None)
    };
    let record = SessionRecord {
        id,
        provider: Provider::Anthropic,
        model: st.model,
        title,
        repo,
        cwd: st.cwd,
        branch: st.branch,
        status,
        last_role: st.last_role,
        last_message: st.last_message,
        recent_messages: st.recent,
        started_at: st.started_at,
        updated_at: updated,
        last_turn_secs: st.last_turn_secs,
        active_secs: st.active_secs + open_secs.unwrap_or(0.0),
        turn_count: st.turn_count,
        tokens: st.tokens,
        images: st.images,
        source_path: Some(path.to_path_buf()),
        is_subagent,
        pending_questions: st.pending_questions,
        work: st.work,
        archived: false,
        pinned: false,
        notes: String::new(),
        parent_session_id,
        custom_title: None,
        live: None,
    };

    if let Ok(mut guard) = claude_cache().lock() {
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
                last_entry_type: st.last_entry_type,
                last_stop_reason: st.last_stop_reason,
                last_tool_name: st.last_tool_name,
                open_turn_start: st.turn_start,
                open_turn_end: st.turn_end,
                custom_title_event: st.custom_title_event,
                agent_name_event: st.agent_name_event,
                summary_event: st.summary_event,
                plan_read: true,
            },
        );
    }

    Some(record)
}

/// The report a Claude subagent hands back to its lead. Its last turn is a `SubagentHandback` tool call carrying
/// the report as `input.message`, not text.
fn handback_report(content: Option<&serde_json::Value>) -> Option<String> {
    content?
        .as_array()?
        .iter()
        .rev()
        .filter(|b| b.get("type").and_then(|t| t.as_str()) == Some("tool_use"))
        .find(|b| b.get("name").and_then(|n| n.as_str()) == Some("SubagentHandback"))
        .and_then(|b| b.get("input")?.get("message")?.as_str())
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(str::to_string)
}
