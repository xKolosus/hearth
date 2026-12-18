use crate::db::{ns_to_system_time, system_time_to_ns, DbCachedSession, SessionSyncMeta};
use crate::model::{
    extract_png_paths, hide_console_window, normalize_model_name, safe_prefix, truncate_clean,
    MessagePreview, Provider, QuestionPrompt, QuotaBucket, SessionRecord, SessionStatus,
    TokenUsage,
};
use crate::repo::{resolve_repo_name, KnownRepo};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

#[derive(Clone, Default, Serialize, Deserialize)]
struct AgyStatusMeta {
    last_step_type: String,
    last_step_status: String,
    last_planner_had_tools: bool,
    last_tool_name: Option<String>,
    open_turn_start: Option<DateTime<Utc>>,
}

#[derive(Clone)]
struct CachedAgy {
    len: u64,
    mtime: SystemTime,
    record: SessionRecord,
    last_step_type: String,
    last_step_status: String,
    last_planner_had_tools: bool,
    last_tool_name: Option<String>,
    open_turn_start: Option<DateTime<Utc>>,
}

fn agy_cache() -> &'static Mutex<HashMap<PathBuf, CachedAgy>> {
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
            },
        );
    }
}

/// Export current in-memory file cache metadata so `HearthDb::sync_snapshot` can persist it.
pub(crate) fn export_agy_sync_meta() -> HashMap<PathBuf, SessionSyncMeta> {
    let Ok(guard) = agy_cache().lock() else {
        return HashMap::new();
    };
    guard
        .iter()
        .map(|(path, hit)| {
            let meta = AgyStatusMeta {
                last_step_type: hit.last_step_type.clone(),
                last_step_status: hit.last_step_status.clone(),
                last_planner_had_tools: hit.last_planner_had_tools,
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

#[derive(Default)]
struct CachedHistoryMap {
    path: PathBuf,
    len: u64,
    mtime: Option<SystemTime>,
    workspaces: HashMap<String, PathBuf>,
}

fn load_agy_history_workspaces(brain_dir: &Path) -> HashMap<String, PathBuf> {
    static HIST_CACHE: OnceLock<Mutex<CachedHistoryMap>> = OnceLock::new();
    let Some(parent) = brain_dir.parent() else {
        return HashMap::new();
    };
    let hist_path = parent.join("history.jsonl");
    let Ok(meta) = std::fs::metadata(&hist_path) else {
        return HashMap::new();
    };
    let len = meta.len();
    let mtime = meta.modified().ok();

    let lock = HIST_CACHE.get_or_init(|| Mutex::new(CachedHistoryMap::default()));
    if let Ok(guard) = lock.lock() {
        if guard.path == hist_path && guard.len == len && guard.mtime == mtime {
            return guard.workspaces.clone();
        }
    }

    let mut workspaces = HashMap::new();
    if let Ok(file) = File::open(&hist_path) {
        for line in BufReader::new(file).lines().map_while(Result::ok) {
            let trimmed = line.trim();
            if trimmed.is_empty() || !trimmed.contains("workspace") {
                continue;
            }
            if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
                let cid = v
                    .get("conversationId")
                    .or_else(|| v.get("conversation_id"))
                    .and_then(|x| x.as_str());
                let ws = v.get("workspace").and_then(|x| x.as_str());
                if let (Some(cid), Some(ws)) = (cid, ws) {
                    if !cid.is_empty() && !ws.is_empty() {
                        workspaces.insert(cid.to_string(), PathBuf::from(ws));
                    }
                }
            }
        }
    }

    if let Ok(mut guard) = lock.lock() {
        guard.path = hist_path;
        guard.len = len;
        guard.mtime = mtime;
        guard.workspaces = workspaces.clone();
    }
    workspaces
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
    let mut candidates: Vec<(std::time::SystemTime, u64, String, PathBuf, PathBuf)> = Vec::new();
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
    let mut sessions = Vec::new();
    for (mtime, file_len, id, dir, transcript) in candidates {
        let ws = workspaces.get(&id).map(|p| p.as_path());
        if let Some(rec) = parse_agy_transcript_with_meta(
            &id,
            &dir,
            &transcript,
            Some((file_len, mtime)),
            ws,
            known_repos,
            now,
        ) {
            sessions.push(rec);
        }
    }
    sessions.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    sessions
}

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

fn parse_agy_transcript_with_meta(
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
                            rec.last_turn_secs = Some((now - start).num_milliseconds().max(0) as f64 / 1000.0);
                        }
                    }
                    return Some(rec);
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

    // Fast path: if (file_len, mtime) are unchanged, reuse the parsed record (0 bytes read!).
    // If the file grew, grab cached state to parse ONLY appended bytes (P5 + C2).
    let mut incremental_base: Option<CachedAgy> = None;
    if let Ok(guard) = agy_cache().lock() {
        if let Some(hit) = guard.get(transcript_path) {
            if hit.len == file_len && system_time_to_ns(hit.mtime) == system_time_to_ns(raw_mtime) {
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

    let mut parsed_len = file_len;
    let lines_to_parse: Vec<String> = if let Some(ref base) = incremental_base {
        if file.seek(SeekFrom::Start(base.len)).is_ok() {
            let mut delta = Vec::new();
            let _ = file.read_to_end(&mut delta);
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
        mut started_at,
        mut updated_at,
        mut model,
        mut first_user_text,
        mut first_system_title,
        mut first_assistant_title,
        mut saw_user_input,
        mut saw_system_message,
        mut last_role,
        mut last_message,
        mut recent,
        mut tokens,
        mut images,
        mut pending_questions,
        mut parent_session_id,
        mut turn_start,
        mut active_secs,
        mut last_turn_secs,
        mut turn_count,
        mut last_step_type,
        mut last_step_status,
        mut last_tool_name,
        mut last_planner_had_tools,
        mut saw_image_gen,
        prev_repo,
        prev_cwd,
    ) = if let Some(base) = incremental_base {
        let r = base.record;
        let existing_title = (!r.title.is_empty() && r.title != "(untitled)").then_some(r.title);
        let had_nb = r.model.contains("Nano Banana");
        (
            r.started_at,
            r.updated_at,
            r.model,
            if !r.is_subagent { existing_title.clone() } else { None },
            if r.is_subagent { existing_title } else { None },
            None,
            !r.is_subagent,
            r.is_subagent,
            r.last_role,
            r.last_message,
            r.recent_messages,
            r.tokens,
            r.images,
            r.pending_questions,
            r.parent_session_id,
            base.open_turn_start,
            r.active_secs,
            r.last_turn_secs,
            r.turn_count,
            base.last_step_type,
            base.last_step_status,
            base.last_tool_name,
            base.last_planner_had_tools,
            had_nb,
            Some(r.repo),
            r.cwd,
        )
    } else {
        (
            None,
            None,
            String::new(),
            None,
            None,
            None,
            false,
            false,
            String::from("assistant"),
            String::new(),
            Vec::new(),
            TokenUsage::default(),
            Vec::new(),
            Vec::new(),
            None,
            None,
            0.0_f64,
            None,
            0usize,
            String::new(),
            String::new(),
            None,
            false,
            false,
            None,
            None,
        )
    };
    let mut hint_buf = String::new();
    let mut path_hints = String::new();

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

        let ts = v
            .get("created_at")
            .and_then(|x| x.as_str())
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|dt| dt.with_timezone(&Utc));

        if let Some(t) = ts {
            if started_at.is_none() {
                started_at = Some(t);
            }
            updated_at = Some(t);
        }

        let step_type = v.get("type").and_then(|x| x.as_str()).unwrap_or("");
        let status = v.get("status").and_then(|x| x.as_str()).unwrap_or("");
        last_step_type = step_type.to_string();
        last_step_status = status.to_string();

        if let Some(m) = v.get("model").and_then(|x| x.as_str()) {
            if !m.is_empty() {
                model = normalize_model_name(m);
            }
        }

        // Token accounting
        let inp = v.get("input_tokens").and_then(|x| x.as_u64()).unwrap_or(0);
        let out = v.get("output_tokens").and_then(|x| x.as_u64()).unwrap_or(0);
        let cache = v
            .get("cache_read_tokens")
            .and_then(|x| x.as_u64())
            .unwrap_or(0);
        let think = v
            .get("thinking_tokens")
            .and_then(|x| x.as_u64())
            .unwrap_or(0);
        tokens.add(TokenUsage {
            input: inp,
            output: out,
            thinking: think,
            cache_read: cache,
            cache_creation: 0,
        });

        let content = v.get("content").and_then(|x| x.as_str()).unwrap_or("");
        if !content.is_empty() {
            for p in extract_png_paths(content) {
                if !images.contains(&p) {
                    images.push(p);
                }
            }
            if hint_buf.len() < 4096 {
                hint_buf.push(' ');
                hint_buf.push_str(safe_prefix(content, 600));
            }
        }

        match step_type {
            "USER_INPUT" => {
                saw_user_input = true;
                pending_questions.clear();
                let req = extract_user_request(content);
                if !req.is_empty() {
                    if first_user_text.is_none() {
                        first_user_text = Some(req.clone());
                    }
                    last_role = "user".to_string();
                    last_message = truncate_clean(&req, 180);
                    push_recent(
                        &mut recent,
                        MessagePreview {
                            role: "user".to_string(),
                            text: truncate_clean(&req, 400),
                            timestamp: ts,
                            tool_name: None,
                        },
                    );
                }
                turn_start = ts;
                turn_count += 1;
                last_planner_had_tools = false;
                last_tool_name = None;
            }
            "PLANNER_RESPONSE" => {
                pending_questions.clear();
                let tools = v.get("tool_calls").and_then(|x| x.as_array());
                let mut tool_names = Vec::new();
                if let Some(arr) = tools {
                    for tc in arr {
                        if let Some(name) = tc.get("name").and_then(|x| x.as_str()) {
                            tool_names.push(name.to_string());
                            if name == "ask_question" {
                                if let Some(qs) =
                                    tc.pointer("/args/questions").and_then(|x| x.as_array())
                                {
                                    for q in qs {
                                        let q_text = q
                                            .get("question")
                                            .and_then(|x| x.as_str())
                                            .unwrap_or("")
                                            .trim()
                                            .to_string();
                                        let opts: Vec<String> = q
                                            .get("options")
                                            .and_then(|x| x.as_array())
                                            .map(|arr| {
                                                arr.iter()
                                                    .filter_map(|o| o.as_str())
                                                    .map(|s| s.trim().to_string())
                                                    .filter(|s| !s.is_empty())
                                                    .collect()
                                            })
                                            .unwrap_or_default();
                                        let multi = q
                                            .get("is_multi_select")
                                            .and_then(|x| x.as_bool())
                                            .unwrap_or(false);
                                        if !q_text.is_empty() && !opts.is_empty() {
                                            pending_questions.push(QuestionPrompt {
                                                question: q_text,
                                                options: opts,
                                                is_multi_select: multi,
                                            });
                                        }
                                    }
                                }
                            } else if name == "invoke_subagent" {
                                if let Some(args) = tc.get("args") {
                                    let s = args.to_string();
                                    if s.to_ascii_lowercase().contains("image-generator")
                                        || s.to_ascii_lowercase().contains("nano banana")
                                    {
                                        saw_image_gen = true;
                                    }
                                    for p in extract_png_paths(&s) {
                                        if !images.contains(&p) {
                                            images.push(p);
                                        }
                                    }
                                    if path_hints.len() < 8192 {
                                        path_hints.push(' ');
                                        path_hints.push_str(safe_prefix(&s, 400));
                                    }
                                }
                            } else if let Some(args) = tc.get("args") {
                                let s = args.to_string();
                                for p in extract_png_paths(&s) {
                                    if !images.contains(&p) {
                                        images.push(p);
                                    }
                                }
                                if path_hints.len() < 8192 {
                                    path_hints.push(' ');
                                    path_hints.push_str(safe_prefix(&s, 300));
                                }
                            }
                        }
                    }
                }

                if !tool_names.is_empty() {
                    last_planner_had_tools = true;
                    last_tool_name = tool_names.last().cloned();
                    if content.is_empty() {
                        last_role = "tool".to_string();
                        last_message = format!("Calling {}", tool_names.join(", "));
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
                    last_planner_had_tools = false;
                    last_tool_name = None;
                }

                if !content.is_empty() {
                    if first_assistant_title.is_none() {
                        let cleaned = truncate_clean(content, 72);
                        if !cleaned.is_empty() {
                            first_assistant_title = Some(cleaned);
                        }
                    }
                    last_role = "assistant".to_string();
                    last_message = truncate_clean(content, 180);
                    push_recent(
                        &mut recent,
                        MessagePreview {
                            role: "assistant".to_string(),
                            text: truncate_clean(content, 480),
                            timestamp: ts,
                            tool_name: None,
                        },
                    );
                    // Final response closes the current turn timer
                    if tool_names.is_empty() {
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
            "SYSTEM_MESSAGE" => {
                saw_system_message = true;
                if parent_session_id.is_none() && !content.is_empty() {
                    parent_session_id = extract_system_sender_id(content);
                }
                if first_system_title.is_none() && !content.is_empty() {
                    let extracted = extract_system_task_title(content);
                    if !extracted.is_empty() {
                        first_system_title = Some(extracted);
                    }
                }
                last_planner_had_tools = false;
            }
            _ => {
                // Tool output / generic step — if a tool output arrived, previous question was answered
                pending_questions.clear();
                last_planner_had_tools = false;
            }
        }
    }

    // Also scan PNGs saved directly inside the conversation brain directory (Nano Banana outputs).
    collect_dir_pngs(conv_dir, &mut images);

    let updated = updated_at.or(file_mtime);
    let age_secs = updated
        .map(|t| (now - t).num_seconds().max(0))
        .unwrap_or(9999);

    let status = infer_agy_status(
        &last_step_type,
        &last_step_status,
        last_planner_had_tools,
        last_tool_name.as_deref(),
        age_secs,
    );

    // If a turn is currently running, expose its live elapsed time
    if status.is_active() {
        if let Some(start) = turn_start {
            let live = (now - start).num_milliseconds().max(0) as f64 / 1000.0;
            last_turn_secs = Some(live);
        }
    }

    if model.is_empty() {
        model = if saw_image_gen {
            "Nano Banana".to_string()
        } else {
            "Antigravity".to_string()
        };
    } else if saw_image_gen && !model.contains("Nano Banana") {
        model = format!("{model} + Nano Banana");
    }

    let is_subagent = !saw_user_input && saw_system_message;
    let title = first_user_text
        .as_deref()
        .map(|s| truncate_clean(s, 72))
        .filter(|s| !s.is_empty())
        .or_else(|| first_system_title.as_deref().map(|s| truncate_clean(s, 72)).filter(|s| !s.is_empty()))
        .or_else(|| first_assistant_title.clone())
        .unwrap_or_else(|| "(untitled)".to_string());

    let combined_hints = if path_hints.is_empty() {
        hint_buf
    } else {
        format!("{path_hints} {hint_buf}")
    };
    let repo = prev_repo
        .filter(|r| !r.is_empty() && r != "unassigned")
        .unwrap_or_else(|| resolve_repo_name(workspace_hint, Some(&combined_hints), known_repos));
    let cwd = workspace_hint
        .map(Path::to_path_buf)
        .or(prev_cwd)
        .or_else(|| {
            known_repos
                .iter()
                .find(|r| r.name == repo)
                .map(|r| r.path.clone())
        });

    let record = SessionRecord {
        id: id.to_string(),
        provider: Provider::Google,
        model,
        title,
        repo,
        cwd,
        branch: None,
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
        source_path: Some(transcript_path.to_path_buf()),
        is_subagent,
        pending_questions,
        archived: false,
        pinned: false,
        notes: String::new(),
        parent_session_id,
    };

    if let Ok(mut guard) = agy_cache().lock() {
        // Bounded eviction (P3): drop oldest 25% by mtime instead of wiping the entire cache.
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
                last_step_type,
                last_step_status,
                last_planner_had_tools,
                last_tool_name,
                open_turn_start: turn_start,
            },
        );
    }

    Some(record)
}

fn extract_system_sender_id(raw: &str) -> Option<String> {
    let pos = raw.find("sender=")?;
    let rest = &raw[pos + "sender=".len()..];
    let token: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    if token.len() >= 8 {
        Some(token)
    } else {
        None
    }
}

fn extract_system_task_title(raw: &str) -> String {
    // Subagent transcripts begin with `<SYSTEM_MESSAGE> ... content=<task>`
    if let Some(pos) = raw.find("content=") {
        let after = &raw[pos + "content=".len()..];
        let body = after
            .split("</SYSTEM_MESSAGE>")
            .next()
            .unwrap_or(after)
            .trim();
        // Pick first meaningful line (skipping blank or markdown heading noise)
        for line in body.lines() {
            let t = line.trim().trim_start_matches('#').trim();
            if t.len() >= 6 && !t.starts_with("The following is a") {
                return format!("[sub] {}", truncate_clean(t, 64));
            }
        }
    }
    for line in raw.lines() {
        let t = line.trim();
        if t.len() >= 6
            && !t.starts_with("The following is a")
            && !t.starts_with("<SYSTEM_MESSAGE>")
            && !t.starts_with("[Message]")
        {
            return format!("[sub] {}", truncate_clean(t, 64));
        }
    }
    String::new()
}

fn infer_agy_status(
    last_type: &str,
    last_status: &str,
    planner_had_tools: bool,
    last_tool: Option<&str>,
    age_secs: i64,
) -> SessionStatus {
    let st_upper = last_status.to_ascii_uppercase();
    if st_upper == "ERROR" || st_upper == "FAILED" {
        return SessionStatus::Error("step failed".to_string());
    }
    if last_tool == Some("ask_question") && planner_had_tools {
        return SessionStatus::Waiting;
    }
    if matches!(st_upper.as_str(), "RUNNING" | "IN_PROGRESS" | "PENDING") {
        if let Some(t) = last_tool {
            return SessionStatus::ToolUse(t.to_string());
        }
        return SessionStatus::Answering;
    }
    // Freshness heuristic for live in-progress turns written between steps
    if age_secs <= 25 {
        if last_type == "USER_INPUT" || last_type == "GENERIC" {
            return SessionStatus::Answering;
        }
        if last_type == "PLANNER_RESPONSE" && planner_had_tools {
            return SessionStatus::ToolUse(
                last_tool.unwrap_or("tool").to_string(),
            );
        }
    }
    SessionStatus::Idle
}

pub fn extract_user_request(raw: &str) -> String {
    if let Some(start) = raw.find("<USER_REQUEST>") {
        let after = &raw[start + "<USER_REQUEST>".len()..];
        if let Some(end) = after.find("</USER_REQUEST>") {
            return after[..end].trim().to_string();
        }
        return after.trim().to_string();
    }
    raw.trim().to_string()
}

fn is_image_ext(p: &Path) -> bool {
    p.extension()
        .and_then(|s| s.to_str())
        .map(|ext| {
            ext.eq_ignore_ascii_case("png")
                || ext.eq_ignore_ascii_case("jpg")
                || ext.eq_ignore_ascii_case("jpeg")
                || ext.eq_ignore_ascii_case("webp")
        })
        .unwrap_or(false)
}

fn collect_dir_pngs(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_file() && is_image_ext(&p) && !out.contains(&p) {
            out.push(p);
        }
    }
}

fn push_recent(list: &mut Vec<MessagePreview>, item: MessagePreview) {
    if list.len() >= 14 {
        list.remove(0);
    }
    list.push(item);
}

/// Parse `agy usage --json` output into structured QuotaBuckets.
pub fn parse_agy_usage_json(raw: &str) -> Result<Vec<QuotaBucket>, String> {
    let v: Value = serde_json::from_str(raw.trim()).map_err(|e| format!("invalid usage json: {e}"))?;
    let mut out = Vec::new();
    let Some(groups) = v
        .pointer("/command/data/groups")
        .and_then(|x| x.as_array())
    else {
        return Ok(out);
    };
    for g in groups {
        let group_name = g
            .get("name")
            .and_then(|x| x.as_str())
            .unwrap_or("Unknown")
            .to_string();
        let Some(buckets) = g.get("buckets").and_then(|x| x.as_array()) else {
            continue;
        };
        for b in buckets {
            let id = b.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let name = b.get("name").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let window = b.get("window").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let remaining_fraction = b
                .get("remaining_fraction")
                .and_then(|x| x.as_f64())
                .unwrap_or(0.0);
            let reset_time = b
                .get("reset_time")
                .and_then(|x| x.as_str())
                .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                .map(|dt| dt.with_timezone(&Utc));
            let description = b
                .get("description")
                .and_then(|x| x.as_str())
                .map(|s| s.to_string());
            out.push(QuotaBucket {
                provider: Provider::Google,
                group: group_name.clone(),
                id,
                name,
                window,
                remaining_fraction,
                reset_time,
                description,
            });
        }
    }
    Ok(out)
}

/// Invoke `agy.exe usage --json` with a 15s timeout (C11) and return parsed quota buckets.
pub fn fetch_agy_usage() -> Result<Vec<QuotaBucket>, String> {
    use std::io::Read;
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let bin = crate::config::resolve_binary("agy")
        .unwrap_or_else(|| if cfg!(windows) { "agy.exe".into() } else { "agy".into() });
    let mut cmd = Command::new(&bin);
    cmd.args(["usage", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    hide_console_window(&mut cmd);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to run {bin} usage --json: {e}"))?;

    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();
    let stdout_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut s) = stdout_pipe.take() {
            let _ = s.read_to_end(&mut buf);
        }
        buf
    });
    let stderr_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut s) = stderr_pipe.take() {
            let _ = s.read_to_end(&mut buf);
        }
        buf
    });

    let deadline = Instant::now() + Duration::from_secs(15);
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("{bin} usage --json timed out after 15s"));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => {
                let _ = child.kill();
                return Err(format!("failed waiting on {bin} usage: {e}"));
            }
        }
    };

    let stdout_bytes = stdout_handle.join().unwrap_or_default();
    let stderr_bytes = stderr_handle.join().unwrap_or_default();
    if !status.success() {
        let stderr = String::from_utf8_lossy(&stderr_bytes);
        return Err(format!("{bin} usage exited {}: {}", status, stderr.trim()));
    }
    let stdout = String::from_utf8_lossy(&stdout_bytes);
    parse_agy_usage_json(&stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subagent_transcript_is_tagged_titled_and_cached() {
        let dir = std::env::temp_dir().join(format!(
            "hearth_agy_subagent_test_{}",
            std::process::id()
        ));
        let brain = dir.join("brain");
        let conv = brain.join("sub-1234-5678");
        let logs = conv.join(".system_generated").join("logs");
        std::fs::create_dir_all(&logs).expect("mkdir logs");

        let transcript = logs.join("transcript.jsonl");
        let content = concat!(
            r#"{"index":0,"type":"SYSTEM_MESSAGE","status":"DONE","createdAt":"2026-12-12T10:00:00Z","content":"<SYSTEM_MESSAGE>\n[Message] sender=parent content=Inspect Hyperpane timer API and report back\n</SYSTEM_MESSAGE>"}"#,
            "\n",
            r#"{"index":1,"type":"PLANNER_RESPONSE","status":"DONE","createdAt":"2026-12-12T10:00:04Z","model":"gemini-4-neon","response":"Found set_timer and kill_timer in win32.rs."}"#,
            "\n"
        );
        std::fs::write(&transcript, content).expect("write transcript");

        let now = Utc::now();
        let first = scan_agy_sessions(&brain, &[], now);
        assert_eq!(first.len(), 1);
        assert!(first[0].is_subagent, "expected SYSTEM_MESSAGE-only session to be tagged as subagent");
        assert!(
            first[0].title.starts_with("[sub] "),
            "expected [sub] title, got: {}",
            first[0].title
        );
        assert!(first[0].title.contains("Inspect Hyperpane timer"));

        // Second scan hits the (len, mtime) cache and preserves the parsed record
        let second = scan_agy_sessions(&brain, &[], now);
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].id, first[0].id);
        assert_eq!(second[0].title, first[0].title);
        assert!(second[0].is_subagent);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolves_workspace_from_history_jsonl_and_parses_ask_question() {
        let dir = std::env::temp_dir().join(format!(
            "hearth_agy_ws_question_{}",
            std::process::id()
        ));
        let brain = dir.join("brain");
        let conv = brain.join("conv-ws-001");
        let logs = conv.join(".system_generated").join("logs");
        std::fs::create_dir_all(&logs).unwrap();

        std::fs::write(
            dir.join("history.jsonl"),
            r#"{"display":"hi","timestamp":1,"workspace":"D:\\code\\lore","conversationId":"conv-ws-001"}"#,
        )
        .unwrap();

        let content = concat!(
            r#"{"step_index":0,"type":"USER_INPUT","status":"DONE","created_at":"2026-12-12T10:00:00Z","content":"<USER_REQUEST>\nHelp me pick an architecture\n</USER_REQUEST>"}"#,
            "\n",
            r#"{"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-12-12T10:00:04Z","model":"gemini-4-neon","tool_calls":[{"name":"ask_question","args":{"questions":[{"question":"Which transport?","options":["QUIC (Recommended)","WebSocket"],"is_multi_select":false}]}}]}"#,
            "\n"
        );
        std::fs::write(logs.join("transcript.jsonl"), content).unwrap();

        let known = vec![KnownRepo {
            name: "lore".into(),
            path: PathBuf::from(r"D:\code\lore"),
            remote: None,
        }];
        let list = scan_agy_sessions(&brain, &known, Utc::now());
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].repo, "lore");
        assert_eq!(list[0].status, SessionStatus::Waiting);
        assert_eq!(list[0].pending_questions.len(), 1);
        assert_eq!(list[0].pending_questions[0].question, "Which transport?");
        assert_eq!(list[0].pending_questions[0].options.len(), 2);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
