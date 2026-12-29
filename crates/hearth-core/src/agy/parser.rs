use super::state::{extract_ask_questions, infer_agy_status, AgyParseState};
use super::workspace::{
    collect_dir_pngs, extract_prompt_workspace, extract_system_sender_id,
    extract_system_task_title, extract_user_request, push_recent,
};
use super::{agy_cache, CachedAgy};
use crate::db::system_time_to_ns;
use crate::history::format_tool_target;
use crate::model::{
    extract_png_paths, normalize_model_name, safe_prefix, truncate_clean, MessagePreview, Provider,
    SessionRecord, SessionStatus, TokenUsage,
};
use crate::repo::{resolve_repo_name, settled_repo_name, KnownRepo};
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub fn parse_agy_transcript(
    id: &str,
    conv_dir: &Path,
    transcript_path: &Path,
    known_repos: &[KnownRepo],
    now: DateTime<Utc>,
) -> Option<SessionRecord> {
    parse_agy_transcript_with_meta(id, conv_dir, transcript_path, None, None, known_repos, now)
}

pub fn parse_agy_transcript_with_workspace(
    id: &str,
    conv_dir: &Path,
    transcript_path: &Path,
    workspace_hint: Option<&Path>,
    known_repos: &[KnownRepo],
    now: DateTime<Utc>,
) -> Option<SessionRecord> {
    parse_agy_transcript_with_meta(
        id,
        conv_dir,
        transcript_path,
        None,
        workspace_hint,
        known_repos,
        now,
    )
}

fn refresh_cached_agy(hit: &CachedAgy, now: DateTime<Utc>) -> SessionRecord {
    let mut rec = hit.record.clone();
    let age_secs = rec
        .updated_at
        .map(|t| (now - t).num_seconds().max(0))
        .unwrap_or(9999);
    rec.status = infer_agy_status(
        &hit.last_step_type,
        &hit.last_step_status,
        hit.last_planner_had_tools,
        hit.last_tool_name.as_deref(),
        age_secs,
    );
    if !rec.pending_questions.is_empty() {
        rec.status = SessionStatus::Waiting;
    }
    if rec.status.is_active() {
        if let Some(start) = hit.open_turn_start {
            // `active_secs` holds the closed turns plus the open one: swap the open one's time for the new one.
            let closed = (rec.active_secs - rec.last_turn_secs.unwrap_or(0.0)).max(0.0);
            let secs = turn_secs(start, now);
            rec.last_turn_secs = Some(secs);
            rec.active_secs = closed + secs;
        }
    }
    rec
}

fn secs_between(start: DateTime<Utc>, end: DateTime<Utc>) -> f64 {
    (end - start).num_milliseconds().max(0) as f64 / 1000.0
}

/// No turn counts for more than an hour: a turn agy left open (a crash, a lost connection, a session left
/// "running" overnight) would otherwise fill the active time with hours nobody worked.
const TURN_CAP_SECS: f64 = 3600.0;

/// A turn's length, capped at [`TURN_CAP_SECS`].
fn turn_secs(start: DateTime<Utc>, end: DateTime<Utc>) -> f64 {
    secs_between(start, end).min(TURN_CAP_SECS)
}

/// Whether a step is the agent's own work and so moves its turn's end: its replies and plans (PLANNER_RESPONSE),
/// and its tool steps and errors, which agy writes as GENERIC or ERROR_MESSAGE with `source: "MODEL"`. The user's
/// input opens a turn; whatever the system or the user writes (`source` SYSTEM, SYSTEM_SDK or USER: a subagent's
/// report, a reminder, a checkpoint) arrives on its own clock and never stretches the turn before it.
pub(super) fn extends_turn(step_type: &str, source: &str) -> bool {
    match step_type {
        "" | "USER_INPUT" | "SYSTEM_MESSAGE" | "CHECKPOINT" => false,
        // Older transcripts name no source on the planner's steps.
        "PLANNER_RESPONSE" => source.is_empty() || source == "MODEL",
        _ => source == "MODEL",
    }
}

/// When a turn that is no longer running ended. agy writes each step's line when the step is done but stamps it
/// with the time the step started, so the last step's stamp falls short by however long that step took (a
/// Claude reply that thought for 40 s is stamped 2 s into the turn). The transcript's last write is the true end
/// of the last turn; it counts only when it comes soon after the last stamp, so a file touched days later does
/// not stretch the turn.
fn turn_end(last_step: DateTime<Utc>, file_written: Option<DateTime<Utc>>) -> DateTime<Utc> {
    const MAX_STEP_SECS: i64 = 15 * 60;
    match file_written {
        Some(w) if w > last_step && (w - last_step).num_seconds() <= MAX_STEP_SECS => w,
        _ => last_step,
    }
}

/// True when Antigravity's compact `transcript.jsonl` shortened this step's `content` field.
pub(crate) fn has_truncated_content(v: &Value) -> bool {
    v.get("truncated_fields")
        .and_then(Value::as_array)
        .is_some_and(|arr| arr.iter().any(|f| f.as_str() == Some("content")))
}

/// Reads the untruncated `content` for `step_index` from sibling `transcript_full.jsonl`, if present.
/// Bounded to 5,000 lines and 512 KB per line so a giant transcript never stalls scanning.
pub(crate) fn read_full_step_content(transcript_path: &Path, step_index: u64) -> Option<String> {
    if transcript_path.file_name().and_then(|n| n.to_str()) != Some("transcript.jsonl") {
        return None;
    }
    let full_path = transcript_path.with_file_name("transcript_full.jsonl");
    let file = File::open(&full_path).ok()?;
    let mut reader = BufReader::with_capacity(32 * 1024, file);
    let mut line_buf: Vec<u8> = Vec::with_capacity(8192);
    const MAX_SCAN_LINES: usize = 5000;
    const MAX_FULL_LINE_BYTES: usize = 512 * 1024;
    for _ in 0..MAX_SCAN_LINES {
        line_buf.clear();
        let n = reader.read_until(b'\n', &mut line_buf).ok()?;
        if n == 0 {
            break;
        }
        if n > MAX_FULL_LINE_BYTES {
            continue;
        }
        let Ok(raw) = std::str::from_utf8(&line_buf) else {
            continue;
        };
        let Ok(v) = serde_json::from_str::<Value>(raw.trim()) else {
            continue;
        };
        if v.get("step_index").and_then(Value::as_u64) == Some(step_index) {
            return v.get("content").and_then(Value::as_str).map(str::to_string);
        }
    }
    None
}

/// A message without the line T3 Code puts before what another agent sent (`[T3 Code: the agent in T3 thread "…" sent this
/// message, not the user.]`). All of it when nothing else is there. For titles only: the history keeps the line.
pub(super) fn strip_t3_banner(text: &str) -> &str {
    let whole = text.trim();
    let Some(line) = whole.strip_prefix("[T3 Code:").map(|rest| rest.lines().next().unwrap_or_default()) else { return whole };
    // A thread's title stands in quotes and may hold a bracket.
    let mut quoted = false;
    let end = line.char_indices().find(|(_, c)| {
        quoted ^= *c == '"';
        *c == ']' && !quoted
    });
    let after = end.map_or("", |(at, _)| whole["[T3 Code:".len() + at + 1..].trim_start());
    if after.is_empty() { whole } else { after }
}

fn read_transcript_lines(
    file: &mut File,
    file_len: u64,
    incremental_base: &mut Option<CachedAgy>,
) -> (u64, Vec<String>) {
    if let Some(ref base) = incremental_base {
        if file.seek(SeekFrom::Start(base.len)).is_ok() {
            let mut delta = Vec::new();
            let _ = file.read_to_end(&mut delta);
            let complete_end = delta
                .iter()
                .rposition(|&b| b == b'\n')
                .map(|i| i + 1)
                .unwrap_or(0);
            let parsed_len = base.len + complete_end as u64;
            let lines = String::from_utf8_lossy(&delta[..complete_end])
                .lines()
                .map(str::to_string)
                .collect();
            return (parsed_len, lines);
        }
        *incremental_base = None;
        return (file_len, Vec::new());
    }

    if file_len > 2 * 1024 * 1024 {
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

pub(super) fn parse_agy_transcript_with_meta(
    id: &str,
    conv_dir: &Path,
    transcript_path: &Path,
    known_meta: Option<(u64, SystemTime)>,
    workspace_hint: Option<&Path>,
    known_repos: &[KnownRepo],
    now: DateTime<Utc>,
) -> Option<SessionRecord> {
    // Fast path before File::open (P4): if stat metadata already matches cache, zero open/read!
    if let Some((file_len, raw_mtime)) = known_meta {
        if let Ok(guard) = agy_cache().lock() {
            if let Some(hit) = guard.get(transcript_path) {
                if hit.len == file_len && system_time_to_ns(hit.mtime) == system_time_to_ns(raw_mtime) {
                    return Some(refresh_cached_agy(hit, now));
                }
            }
        }
    }

    let mut file = File::open(transcript_path).ok()?;
    let meta = file.metadata().ok();
    let file_len = meta.as_ref().map(|m| m.len()).unwrap_or(0);
    let raw_mtime = meta
        .as_ref()
        .and_then(|m| m.modified().ok())
        .unwrap_or(SystemTime::UNIX_EPOCH);
    let file_mtime: Option<DateTime<Utc>> = meta
        .and_then(|m| m.modified().ok())
        .map(DateTime::<Utc>::from);

    // Fast path: reuse parsed record when unchanged, or grab cached state for incremental append (P5 + C2).
    let mut incremental_base: Option<CachedAgy> = None;
    if let Ok(guard) = agy_cache().lock() {
        if let Some(hit) = guard.get(transcript_path) {
            if hit.len == file_len && system_time_to_ns(hit.mtime) == system_time_to_ns(raw_mtime) {
                return Some(refresh_cached_agy(hit, now));
            }
            if hit.len > 0 && file_len > hit.len && !hit.record.id.is_empty() {
                incremental_base = Some(hit.clone());
            }
        }
    }

    let (parsed_len, lines_to_parse) =
        read_transcript_lines(&mut file, file_len, &mut incremental_base);
    let mut st = AgyParseState::from_base(incremental_base);
    let mut hint_buf = String::new();
    let mut path_hints = String::new();
    let mut prompt_workspace: Option<PathBuf> = None;

    for line in lines_to_parse {
        if line == "__HEARTH_GAP__" {
            st.turn_start = None;
            st.turn_last = None;
            // Its size at the start says nothing of the end.
            st.work.context = None;
            continue;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };

        let ts = v
            .get("created_at")
            .or_else(|| v.get("createdAt"))
            .and_then(|x| x.as_str())
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|dt| dt.with_timezone(&Utc));

        if let Some(t) = ts {
            if st.started_at.is_none() {
                st.started_at = Some(t);
            }
            st.updated_at = Some(t);
        }

        let step_type = v.get("type").and_then(|x| x.as_str()).unwrap_or("");
        let status = v.get("status").and_then(|x| x.as_str()).unwrap_or("");
        let source = v.get("source").and_then(|x| x.as_str()).unwrap_or("");
        // The agent's steps move the turn's end; the turn runs until the next user input.
        st.last_step_extends = extends_turn(step_type, source);
        if let (Some(t), Some(_)) = (ts, st.turn_start) {
            if st.last_step_extends {
                st.turn_last = Some(t);
            }
        }
        st.last_step_type = step_type.to_string();
        st.last_step_status = status.to_string();

        if let Some(m) = v.get("model").and_then(|x| x.as_str()) {
            if !m.is_empty() {
                st.model = normalize_model_name(m);
            }
        }

        let used = TokenUsage {
            input: v.get("input_tokens").and_then(|x| x.as_u64()).unwrap_or(0),
            output: v.get("output_tokens").and_then(|x| x.as_u64()).unwrap_or(0),
            thinking: v.get("thinking_tokens").and_then(|x| x.as_u64()).unwrap_or(0),
            cache_read: v.get("cache_read_tokens").and_then(|x| x.as_u64()).unwrap_or(0),
            cache_creation: 0,
        };
        st.work.model_read(&used, ts.or(st.updated_at));
        st.tokens.add(used);

        let content = v.get("content").and_then(|x| x.as_str()).unwrap_or("");
        if !content.is_empty() {
            for p in extract_png_paths(content) {
                if !st.images.contains(&p) {
                    st.images.push(p);
                }
            }
            if step_type != "USER_INPUT" && hint_buf.len() < 4096 {
                hint_buf.push(' ');
                hint_buf.push_str(safe_prefix(content, 600));
            }
        }

        match step_type {
            "USER_INPUT" => {
                st.saw_user_input = true;
                st.pending_questions.clear();
                st.work.asked(ts);
                let full_owned = if has_truncated_content(&v)
                    && (st.first_user_text.is_none()
                        || content.trim_start().starts_with("<USER_REQUEST>")
                        || content.trim_start().starts_with("<t3_code_instructions>"))
                {
                    v.get("step_index")
                        .and_then(Value::as_u64)
                        .and_then(|idx| read_full_step_content(transcript_path, idx))
                } else {
                    None
                };
                let user_content = full_owned.as_deref().unwrap_or(content);
                if prompt_workspace.is_none() && st.prev_cwd.is_none() {
                    prompt_workspace = extract_prompt_workspace(user_content);
                }
                let req = extract_user_request(user_content);
                if !req.is_empty() {
                    if hint_buf.len() < 4096 {
                        hint_buf.push(' ');
                        hint_buf.push_str(safe_prefix(&req, 600));
                    }
                    if st.first_user_text.is_none() {
                        st.first_user_text = Some(req.clone());
                    }
                    st.last_role = "user".to_string();
                    st.last_message = truncate_clean(&req, 180);
                    push_recent(
                        &mut st.recent,
                        MessagePreview {
                            role: "user".to_string(),
                            text: truncate_clean(&req, 400),
                            timestamp: ts,
                            tool_name: None,
                        },
                    );
                }
                // The previous turn is over: it ran from its input to its last step.
                // (Its last step's own length is not in the transcript: agy stamps steps when they begin, and only
                // the file's last write tells when the newest one ended. So a closed turn ends at its last stamp.)
                if let (Some(start), Some(end)) = (st.turn_start, st.turn_last) {
                    st.active_secs += turn_secs(start, end);
                }
                st.turn_start = ts;
                st.turn_last = ts;
                st.turn_count += 1;
                st.last_planner_had_tools = false;
                st.last_tool_name = None;
            }
            "PLANNER_RESPONSE" => {
                st.pending_questions.clear();
                // Keep thinking blocks out of the short `recent_messages` preview ring so they
                // do not evict user/assistant/tool entries; full feed paging reads them in `history.rs`.
                let mut tool_names = Vec::new();
                let mut tool_details = Vec::new();
                if let Some(arr) = v.get("tool_calls").and_then(|x| x.as_array()) {
                    for tc in arr {
                        let Some(name) = tc.get("name").and_then(|x| x.as_str()) else {
                            continue;
                        };
                        st.work.tool_call(name, tc.get("args"), None, ts);
                        tool_names.push(name.to_string());
                        tool_details.push(format_tool_target(name, tc.get("args")));
                        if name == "ask_question" {
                            extract_ask_questions(tc, &mut st.pending_questions);
                        } else if let Some(args) = tc.get("args") {
                            let s = args.to_string();
                            if name == "invoke_subagent"
                                && (s.to_ascii_lowercase().contains("image-generator")
                                    || s.to_ascii_lowercase().contains("nano banana"))
                            {
                                st.saw_image_gen = true;
                            }
                            for p in extract_png_paths(&s) {
                                if !st.images.contains(&p) {
                                    st.images.push(p);
                                }
                            }
                            let cap = if name == "invoke_subagent" { 400 } else { 300 };
                            if path_hints.len() < 8192 {
                                path_hints.push(' ');
                                path_hints.push_str(safe_prefix(&s, cap));
                            }
                        }
                    }
                }

                if !tool_names.is_empty() {
                    st.last_planner_had_tools = true;
                    st.last_tool_name = tool_names.last().cloned();
                    if content.is_empty() {
                        st.last_role = "tool".to_string();
                        st.last_message = format!("Calling {}", tool_names.join(", "));
                    }
                    push_recent(
                        &mut st.recent,
                        MessagePreview {
                            role: "tool".to_string(),
                            text: if tool_details.len() == 1 {
                                tool_details[0].clone()
                            } else {
                                truncate_clean(&format!("Tool: {}", tool_details.join(", ")), 240)
                            },
                            timestamp: ts,
                            tool_name: st.last_tool_name.clone(),
                        },
                    );
                } else {
                    st.last_planner_had_tools = false;
                    st.last_tool_name = None;
                    st.work.idle(ts);
                }

                if !content.is_empty() {
                    if st.first_assistant_title.is_none() {
                        let cleaned = truncate_clean(content, 72);
                        if !cleaned.is_empty() {
                            st.first_assistant_title = Some(cleaned);
                        }
                    }
                    st.last_role = "assistant".to_string();
                    st.last_message = truncate_clean(content, 180);
                    push_recent(
                        &mut st.recent,
                        MessagePreview {
                            role: "assistant".to_string(),
                            text: truncate_clean(content, 480),
                            timestamp: ts,
                            tool_name: None,
                        },
                    );
                }
            }
            "SYSTEM_MESSAGE" => {
                st.saw_system_message = true;
                if !st.saw_user_input && st.parent_session_id.is_none() && !content.is_empty() {
                    if let Some(pid) = extract_system_sender_id(content) {
                        if pid != id {
                            st.parent_session_id = Some(pid);
                        }
                    }
                }
                if st.first_system_title.is_none() && !content.is_empty() {
                    let extracted = extract_system_task_title(content);
                    if !extracted.is_empty() {
                        st.first_system_title = Some(extracted);
                    }
                }
                st.last_planner_had_tools = false;
            }
            _ => {
                st.pending_questions.clear();
                // A tool's own step: it is still at work until the step says it is done.
                if !matches!(status.to_ascii_uppercase().as_str(), "RUNNING" | "IN_PROGRESS" | "PENDING") {
                    st.work.tool_result(None, ts);
                }
                st.last_planner_had_tools = false;
            }
        }
    }

    collect_dir_pngs(conv_dir, &mut st.images);

    let updated = st.updated_at.or(file_mtime);
    let age_secs = updated.map(|t| (now - t).num_seconds().max(0)).unwrap_or(9999);
    let status = infer_agy_status(
        &st.last_step_type,
        &st.last_step_status,
        st.last_planner_had_tools,
        st.last_tool_name.as_deref(),
        age_secs,
    );

    st.work.turn_began = st.turn_start.or(st.work.turn_began);
    // The last turn stays open (a follow-up may still come): `active_secs` is the closed turns plus this one.
    let mut active_secs = st.active_secs;
    if let Some(start) = st.turn_start {
        let last = st.turn_last.unwrap_or(start);
        // The file's last write ends the turn only when the newest step was the agent's: a system report or a
        // reminder written later would otherwise stretch the turn to its own time.
        let end = match (status.is_active(), st.last_step_extends) {
            (true, _) => now,
            (false, true) => turn_end(last, file_mtime),
            (false, false) => last,
        };
        let secs = turn_secs(start, end);
        st.last_turn_secs = Some(secs);
        active_secs += secs;
    }

    if st.model.is_empty() {
        st.model = if st.saw_image_gen {
            "Nano Banana".to_string()
        } else {
            "Antigravity".to_string()
        };
    } else if st.saw_image_gen && !st.model.contains("Nano Banana") {
        st.model = format!("{} + Nano Banana", st.model);
    }

    let is_subagent = !st.saw_user_input && st.saw_system_message;
    let title = st
        .first_user_text
        .as_deref()
        .map(|s| truncate_clean(strip_t3_banner(s), 72))
        .filter(|s| !s.is_empty())
        .or_else(|| {
            st.first_system_title
                .as_deref()
                .map(|s| truncate_clean(s, 72))
                .filter(|s| !s.is_empty())
        })
        .or_else(|| st.first_assistant_title.clone())
        .unwrap_or_else(|| "(untitled)".to_string());

    let combined_hints = if path_hints.is_empty() {
        hint_buf
    } else {
        format!("{path_hints} {hint_buf}")
    };
    // Until agy notes the folder, the project is a guess from the words of the conversation: the folder's own project
    // takes the guess's place as soon as it is known.
    let effective_ws = workspace_hint.or(prompt_workspace.as_deref());
    let of_folder = effective_ws
        .map(|dir| resolve_repo_name(Some(dir), None, known_repos))
        .filter(|name| known_repos.iter().any(|r| r.name == *name));
    let repo = of_folder.unwrap_or_else(|| settled_repo_name(st.prev_repo, effective_ws, Some(&combined_hints), known_repos));
    let cwd = effective_ws
        .map(Path::to_path_buf)
        .or(st.prev_cwd)
        .or_else(|| known_repos.iter().find(|r| r.name == repo).map(|r| r.path.clone()));

    let record = SessionRecord {
        id: id.to_string(),
        provider: Provider::Google,
        model: st.model,
        title,
        repo,
        cwd,
        branch: None,
        status,
        last_role: st.last_role,
        last_message: st.last_message,
        recent_messages: st.recent,
        started_at: st.started_at,
        updated_at: updated,
        last_turn_secs: st.last_turn_secs,
        active_secs,
        turn_count: st.turn_count,
        tokens: st.tokens,
        images: st.images,
        source_path: Some(transcript_path.to_path_buf()),
        is_subagent,
        pending_questions: st.pending_questions,
        work: st.work,
        archived: false,
        pinned: false,
        notes: String::new(),
        parent_session_id: st.parent_session_id.filter(|pid| pid != id && is_subagent),
        custom_title: None,
        live: None,
    };

    if let Ok(mut guard) = agy_cache().lock() {
        if guard.len() >= 512 && !guard.contains_key(transcript_path) {
            let mut by_age: Vec<(PathBuf, SystemTime)> =
                guard.iter().map(|(k, v)| (k.clone(), v.mtime)).collect();
            by_age.sort_by_key(|(_, m)| *m);
            for (old_k, _) in by_age.into_iter().take(128) {
                guard.remove(&old_k);
            }
        }
        guard.insert(
            transcript_path.to_path_buf(),
            CachedAgy {
                len: parsed_len,
                mtime: raw_mtime,
                record: record.clone(),
                last_step_type: st.last_step_type,
                last_step_status: st.last_step_status,
                last_planner_had_tools: st.last_planner_had_tools,
                last_tool_name: st.last_tool_name,
                open_turn_start: st.turn_start,
                open_turn_last: st.turn_last,
                last_step_extends: st.last_step_extends,
            },
        );
    }

    Some(record)
}
