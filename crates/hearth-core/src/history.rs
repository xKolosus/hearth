use crate::agy::{extract_user_request, has_truncated_content, read_full_step_content};
use crate::claude::{extract_claude_content_text, is_harness_note, is_stand_in, queued_prompt, strip_system_tags};
use crate::model::{truncate_clean, Provider};
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

const CHUNK_BYTES: usize = 128 * 1024;
const MAX_LINE_BYTES: usize = 4 * 1024 * 1024;
/// Whole answers and questions: only something pasted by mistake is longer (about 20 printed pages).
const MAX_MSG_CHARS: usize = 40_000;
const MAX_THINKING_CHARS: usize = 40_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryMessage {
    pub byte_start: u64,
    pub byte_end: u64,
    pub role: String,
    pub text: String,
    pub timestamp: Option<DateTime<Utc>>,
    pub tool_name: Option<String>,
    pub model: Option<String>,
    pub provider: Option<Provider>,
}

#[derive(Debug, Clone)]
pub struct HistoryPage {
    pub messages: Vec<HistoryMessage>,
    pub file_len: u64,
    pub start_offset: u64,
    pub end_offset: u64,
    pub has_older: bool,
    pub has_newer: bool,
}

/// Read up to `limit` messages strictly before `before_offset` (or EOF when `None`)
/// by seeking backwards in bounded 128 KB disk chunks without loading the whole file.
pub fn read_history_before(
    path: &Path,
    provider: Provider,
    before_offset: Option<u64>,
    limit: usize,
    include_tools: bool,
) -> Result<HistoryPage, String> {
    let mut file = File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let file_len = file
        .metadata()
        .map_err(|e| format!("metadata {}: {e}", path.display()))?
        .len();
    let end_cap = before_offset.unwrap_or(file_len).min(file_len);
    let target = limit.max(1);

    if end_cap == 0 {
        return Ok(HistoryPage {
            messages: Vec::new(),
            file_len,
            start_offset: 0,
            end_offset: 0,
            has_older: false,
            has_newer: file_len > 0,
        });
    }

    let mut cursor = end_cap;
    let mut chunk_size = CHUNK_BYTES;
    let mut buf: Vec<u8> = Vec::new();
    let mut collected_rev: Vec<HistoryMessage> = Vec::with_capacity(target + 2);
    let mut reached_start_cleanly = false;

    while cursor > 0 && collected_rev.len() < target {
        let read_start = cursor.saturating_sub(chunk_size as u64);
        let read_len = (cursor - read_start) as usize;

        buf.clear();
        buf.resize(read_len, 0);
        file.seek(SeekFrom::Start(read_start))
            .map_err(|e| format!("seek {}: {e}", path.display()))?;
        file.read_exact(&mut buf)
            .map_err(|e| format!("read {}: {e}", path.display()))?;

        // Exclude the trailing byte at `buf.len() - 1` when searching for an earlier newline
        // so a single line > `chunk_size` ending with `\n` at `cursor - 1` doubles the chunk
        // instead of producing `next_cursor == cursor`.
        let search_len = buf.len().saturating_sub(1);
        let (valid_rel_start, next_cursor) = if read_start == 0 {
            (0usize, 0u64)
        } else if let Some(nl) = buf[..search_len].iter().position(|&b| b == b'\n') {
            let start = nl + 1;
            let next = read_start + start as u64;
            if next >= cursor {
                cursor = read_start;
                chunk_size = CHUNK_BYTES;
                continue;
            }
            (start, next)
        } else if chunk_size < MAX_LINE_BYTES {
            chunk_size = (chunk_size * 2).min(MAX_LINE_BYTES);
            continue;
        } else {
            // Single pathological line > MAX_LINE_BYTES: skip this span cleanly.
            cursor = read_start;
            chunk_size = CHUNK_BYTES;
            continue;
        };

        chunk_size = CHUNK_BYTES;

        // Parse lines in this chunk, grouping messages by source line so we never
        // split a single JSONL line across page boundaries.
        let mut line_groups: Vec<(u64, Vec<HistoryMessage>)> = Vec::new();
        let slice = &buf[valid_rel_start..];
        let mut rel = 0usize;
        while rel < slice.len() {
            let line_len = match slice[rel..].iter().position(|&b| b == b'\n') {
                Some(nl) => nl + 1,
                None => slice.len() - rel,
            };
            let abs_start = read_start + (valid_rel_start + rel) as u64;
            let abs_end = abs_start + line_len as u64;
            if line_len <= MAX_LINE_BYTES {
                let raw_line = String::from_utf8_lossy(&slice[rel..rel + line_len]);
                let msgs = parse_history_line_at(
                    provider,
                    Some(path),
                    &raw_line,
                    abs_start,
                    abs_end,
                    include_tools,
                );
                if !msgs.is_empty() {
                    line_groups.push((abs_start, msgs));
                }
            }
            rel += line_len;
        }

        let mut stopped_mid_chunk = false;
        for (idx, (_line_start, msgs)) in line_groups.into_iter().enumerate().rev() {
            // Push the whole line's messages atomically in reverse so reversing later
            // restores exact chronological order.
            for m in msgs.into_iter().rev() {
                collected_rev.push(m);
            }
            if collected_rev.len() >= target {
                if idx > 0 {
                    stopped_mid_chunk = true;
                }
                break;
            }
        }

        cursor = next_cursor;
        if cursor == 0 && !stopped_mid_chunk {
            reached_start_cleanly = true;
        }
    }

    collected_rev.reverse();
    collected_rev.shrink_to_fit();

    let start_offset = if reached_start_cleanly {
        0
    } else {
        collected_rev
            .first()
            .map(|m| m.byte_start)
            .unwrap_or(cursor)
    };
    let has_older = start_offset > 0;
    let has_newer = end_cap < file_len;

    Ok(HistoryPage {
        messages: collected_rev,
        file_len,
        start_offset,
        end_offset: end_cap,
        has_older,
        has_newer,
    })
}

/// Read up to `limit` messages strictly forward starting at `after_offset` (0 for beginning)
/// using a fixed 64 KB buffered reader without loading the whole file into memory.
pub fn read_history_after(
    path: &Path,
    provider: Provider,
    after_offset: u64,
    limit: usize,
    include_tools: bool,
) -> Result<HistoryPage, String> {
    let mut file = File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let file_len = file
        .metadata()
        .map_err(|e| format!("metadata {}: {e}", path.display()))?
        .len();
    let start_cap = after_offset.min(file_len);
    let target = limit.max(1);

    if start_cap >= file_len {
        return Ok(HistoryPage {
            messages: Vec::new(),
            file_len,
            start_offset: start_cap,
            end_offset: file_len,
            has_older: start_cap > 0,
            has_newer: false,
        });
    }

    file.seek(SeekFrom::Start(start_cap))
        .map_err(|e| format!("seek {}: {e}", path.display()))?;
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let mut line_buf: Vec<u8> = Vec::with_capacity(4096);
    let mut pos = start_cap;
    let mut messages: Vec<HistoryMessage> = Vec::with_capacity(target + 2);

    while messages.len() < target {
        line_buf.clear();
        let n = reader
            .read_until(b'\n', &mut line_buf)
            .map_err(|e| format!("read {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        let abs_start = pos;
        let abs_end = pos + n as u64;
        pos = abs_end;

        if n <= MAX_LINE_BYTES {
            let raw_line = String::from_utf8_lossy(&line_buf);
            let mut msgs = parse_history_line_at(
                provider,
                Some(path),
                &raw_line,
                abs_start,
                abs_end,
                include_tools,
            );
            messages.append(&mut msgs);
        }
        // Keep line_buf capacity bounded after any unusually large line
        if line_buf.capacity() > 128 * 1024 {
            line_buf.shrink_to(4096);
        }
    }

    messages.shrink_to_fit();

    Ok(HistoryPage {
        messages,
        file_len,
        start_offset: start_cap,
        end_offset: pos,
        has_older: start_cap > 0,
        has_newer: pos < file_len,
    })
}

pub(crate) fn parse_history_line(
    provider: Provider,
    raw_line: &str,
    byte_start: u64,
    byte_end: u64,
    include_tools: bool,
) -> Vec<HistoryMessage> {
    parse_history_line_at(provider, None, raw_line, byte_start, byte_end, include_tools)
}

fn parse_history_line_at(
    provider: Provider,
    transcript_path: Option<&Path>,
    raw_line: &str,
    byte_start: u64,
    byte_end: u64,
    include_tools: bool,
) -> Vec<HistoryMessage> {
    let trimmed = raw_line.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
        return Vec::new();
    };
    match provider {
        Provider::Google => {
            parse_agy_history_value(transcript_path, &v, byte_start, byte_end, include_tools)
        }
        Provider::Anthropic => parse_claude_history_value(&v, byte_start, byte_end, include_tools),
        Provider::OpenCode
        | Provider::OpenRouter
        | Provider::Mistral
        | Provider::Groq
        | Provider::GoogleApi
        | Provider::Vercel
        | Provider::Added(_) => crate::openai_compat::parse_native_history_value(&v, byte_start, byte_end)
            .into_iter()
            .collect(),
    }
}

fn push_msg(
    out: &mut Vec<HistoryMessage>,
    (byte_start, byte_end): (u64, u64),
    role: &str,
    text: String,
    timestamp: Option<DateTime<Utc>>,
    tool_name: Option<String>,
) {
    out.push(HistoryMessage { byte_start, byte_end, role: role.into(), text, timestamp, tool_name, model: None, provider: None });
}

fn push_msg_with_model(
    out: &mut Vec<HistoryMessage>,
    (byte_start, byte_end): (u64, u64),
    role: &str,
    text: String,
    timestamp: Option<DateTime<Utc>>,
    tool_name: Option<String>,
    model: Option<String>,
) {
    out.push(HistoryMessage { byte_start, byte_end, role: role.into(), text, timestamp, tool_name, model, provider: None });
}

pub(crate) fn unquote_arg(v: &Value) -> Option<String> {
    let s = v.as_str()?.trim();
    if s.is_empty() { return None; }
    let raw = if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        serde_json::from_str::<String>(s).unwrap_or_else(|_| {
            s[1..s.len() - 1].replace(r#"\""#, "\"").replace(r"\\", "\\")
        })
    } else {
        s.to_string()
    };
    let t = raw.trim();
    (!t.is_empty()).then(|| t.to_string())
}

pub(crate) fn basename_of(path: &str) -> &str {
    path.rsplit(['/', '\\']).find(|seg| !seg.is_empty()).unwrap_or(path)
}

// TODO(remote): pass tool target summaries (CommandLine/command/description) through Hearth's secret mask before exposing feed entries to remote/phone views.
pub(crate) fn format_tool_target(name: &str, args: Option<&Value>) -> String {
    let Some(obj) = args.and_then(Value::as_object) else { return name.to_string() };
    let get = |k: &str| obj.get(k).and_then(unquote_arg);
    let target = get("toolSummary")
        .or_else(|| get("description"))
        .or_else(|| get("Path").or_else(|| get("file_path")).map(|p| basename_of(&p).into()))
        .or_else(|| match (get("ServerName"), get("ToolName")) {
            (Some(s), Some(t)) => Some(format!("{s}::{t}")),
            _ => None,
        })
        .or_else(|| get("Role"))
        .or_else(|| get("pattern").or_else(|| get("query")))
        .or_else(|| get("CommandLine").or_else(|| get("command")).map(|c| truncate_clean(&c, 56)));
    match target.filter(|t| !t.is_empty()) {
        Some(t) => format!("{name} · {}", truncate_clean(&t, 72)),
        None => name.to_string(),
    }
}

fn parse_agy_history_value(
    transcript_path: Option<&Path>,
    v: &Value,
    byte_start: u64,
    byte_end: u64,
    include_tools: bool,
) -> Vec<HistoryMessage> {
    let mut out = Vec::new();
    let span = (byte_start, byte_end);
    let ts = v.get("created_at").or_else(|| v.get("createdAt")).and_then(Value::as_str)
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok()).map(|dt| dt.with_timezone(&Utc));
    let step_type = v.get("type").and_then(Value::as_str).unwrap_or("");
    let content = v.get("content").or_else(|| v.get("response")).and_then(Value::as_str).unwrap_or("");

    match step_type {
        "USER_INPUT" => {
            let full_owned = if has_truncated_content(v) {
                transcript_path.and_then(|p| {
                    v.get("step_index")
                        .and_then(Value::as_u64)
                        .and_then(|idx| read_full_step_content(p, idx))
                })
            } else {
                None
            };
            let req = extract_user_request(full_owned.as_deref().unwrap_or(content));
            if !req.is_empty() {
                push_msg(&mut out, span, "user", truncate_readable(&req, MAX_MSG_CHARS), ts, None);
            }
        }
        "PLANNER_RESPONSE" => {
            if let Some(thinking) = v.get("thinking").or_else(|| v.get("thought"))
                .and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty())
            {
                push_msg(&mut out, span, "thinking", truncate_readable(thinking, MAX_THINKING_CHARS), ts, None);
            }
            if include_tools {
                if let Some(arr) = v.get("tool_calls").and_then(Value::as_array) {
                    for tc in arr {
                        let Some(name) = tc.get("name").and_then(Value::as_str) else { continue };
                        if crate::work::Work::default().plan_call(name, tc.get("args")) {
                            continue;
                        }
                        push_msg(&mut out, span, "tool", format_tool_target(name, tc.get("args")), ts, Some(name.into()));
                    }
                }
            }
            if !content.trim().is_empty() {
                push_msg(&mut out, span, "assistant", truncate_readable(content, MAX_MSG_CHARS), ts, None);
            }
        }
        _ => {}
    }
    out
}

/// Returns `true` for Claude Code's internal subagent security reminder injected as a
/// `role: "user"` line so it never renders as if the user typed it. Matched by how the reminder starts only: a
/// person's message that quotes or discusses it is still theirs and stays.
fn is_claude_harness_user_injection(text: &str) -> bool {
    text.trim_start().starts_with("That \"other Claude session\" is an agent working inside this same session")
}

fn parse_claude_history_value(
    v: &Value,
    byte_start: u64,
    byte_end: u64,
    include_tools: bool,
) -> Vec<HistoryMessage> {
    let mut out = Vec::new();
    let span = (byte_start, byte_end);
    let queued = queued_prompt(v);
    let v = queued.as_ref().unwrap_or(v);
    let etype = v.get("type").and_then(Value::as_str).unwrap_or("");
    let ts = v.get("timestamp").and_then(Value::as_str)
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok()).map(|dt| dt.with_timezone(&Utc));
    let content = v.get("message").and_then(|m| m.get("content"));

    match etype {
        "user" => {
            let is_tool_result = content.and_then(Value::as_array).is_some_and(|arr| {
                arr.iter().any(|b| b.get("type").and_then(Value::as_str) == Some("tool_result"))
            });
            if is_tool_result || is_harness_note(v) { return out; }
            let clean_user = strip_system_tags(&extract_claude_content_text(content));
            if !clean_user.is_empty() && !is_claude_harness_user_injection(&clean_user) {
                push_msg(&mut out, span, "user", truncate_readable(&clean_user, MAX_MSG_CHARS), ts, None);
            }
        }
        "assistant" if is_stand_in(v) => {}
        "assistant" => {
            let msg_model = v
                .get("message")
                .and_then(|m| m.get("model"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            if let Some(s) = content.and_then(Value::as_str) {
                let t = s.trim();
                if !t.is_empty() {
                    push_msg_with_model(&mut out, span, "assistant", truncate_readable(t, MAX_MSG_CHARS), ts, None, msg_model);
                }
            } else if let Some(Value::Array(arr)) = content {
                let mut pending_text: Vec<&str> = Vec::new();
                let mut pending_thinking: Vec<&str> = Vec::new();
                let flush_text = |buf: &mut Vec<&str>, out: &mut Vec<HistoryMessage>| {
                    if buf.is_empty() {
                        return;
                    }
                    let joined = buf.join("\n");
                    buf.clear();
                    if !joined.trim().is_empty() {
                        push_msg_with_model(
                            out,
                            span,
                            "assistant",
                            truncate_readable(&joined, MAX_MSG_CHARS),
                            ts,
                            None,
                            msg_model.clone(),
                        );
                    }
                };
                let flush_thinking = |buf: &mut Vec<&str>, out: &mut Vec<HistoryMessage>| {
                    if buf.is_empty() {
                        return;
                    }
                    let joined = buf.join("\n");
                    buf.clear();
                    if !joined.trim().is_empty() {
                        push_msg(
                            out,
                            span,
                            "thinking",
                            truncate_readable(&joined, MAX_THINKING_CHARS),
                            ts,
                            None,
                        );
                    }
                };
                for block in arr {
                    match block.get("type").and_then(Value::as_str).unwrap_or("") {
                        "thinking" => {
                            if let Some(th) = block
                                .get("thinking")
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|t| !t.is_empty())
                            {
                                flush_text(&mut pending_text, &mut out);
                                pending_thinking.push(th);
                            }
                        }
                        "tool_use" if include_tools => {
                            if let Some(name) = block.get("name").and_then(Value::as_str).filter(|n| !crate::work::is_plan_tool(n)) {
                                flush_thinking(&mut pending_thinking, &mut out);
                                flush_text(&mut pending_text, &mut out);
                                push_msg(
                                    &mut out,
                                    span,
                                    "tool",
                                    format_tool_target(name, block.get("input")),
                                    ts,
                                    Some(name.into()),
                                );
                            }
                        }
                        "text" => {
                            if let Some(t) = block.get("text").and_then(Value::as_str) {
                                if !t.trim().is_empty() {
                                    flush_thinking(&mut pending_thinking, &mut out);
                                    pending_text.push(t);
                                }
                            }
                        }
                        _ => {}
                    }
                }
                flush_thinking(&mut pending_thinking, &mut out);
                flush_text(&mut pending_text, &mut out);
            }
        }
        _ => {}
    }
    out
}

/// Preserves paragraph line breaks while normalizing excessive blank lines and capping length.
fn truncate_readable(s: &str, max_chars: usize) -> String {
    let mut out = String::with_capacity(s.len().min(max_chars + 16));
    let mut blank_run = 0usize;
    let mut chars_written = 0usize;
    let mut truncated = false;

    for raw_line in s.trim().lines() {
        let line = raw_line.trim_end();
        if line.is_empty() {
            blank_run += 1;
            if blank_run > 1 {
                continue;
            }
        } else {
            blank_run = 0;
        }

        if !out.is_empty() {
            if chars_written + 1 > max_chars {
                truncated = true;
                break;
            }
            out.push('\n');
            chars_written += 1;
        }

        for ch in line.chars() {
            if chars_written >= max_chars {
                truncated = true;
                break;
            }
            out.push(ch);
            chars_written += 1;
        }
        if truncated {
            break;
        }
    }

    if truncated {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::TempDir;

    #[test]
    fn a_message_typed_while_claude_works_is_shown_and_one_another_agent_queued_is_not() {
        let line = |kind: &str, text: &str| {
            format!(
                r#"{{"type":"attachment","timestamp":"2026-12-21T11:46:57Z","attachment":{{"type":"queued_command","prompt":{text},"commandMode":"prompt","origin":{{"kind":"{kind}"}}}}}}"#
            )
        };
        let read = |l: String| parse_history_line(Provider::Anthropic, &l, 0, l.len() as u64, true);
        let typed = read(line("human", r#""also one minor thing""#));
        assert_eq!((typed[0].role.as_str(), typed[0].text.as_str()), ("user", "also one minor thing"));
        assert!(typed[0].timestamp.is_some());
        let with_image = read(line("human", r#"[{"type":"text","text":"see this"},{"type":"image"}]"#));
        assert_eq!(with_image[0].text, "see this");
        assert!(read(line("task-notification", r#""done""#)).is_empty());
        // As Claude Code keeps one that came on its input (checked with 2.1.353).
        let sent = |mode: &str| read(line("human", r#""and the tests""#).replace(r#","origin":{"kind":"human"}"#, "").replace(r#":"prompt","#, &format!(r#":"{mode}","#)).replace(r#":"prompt"}"#, &format!(r#":"{mode}"}}"#)));
        assert_eq!(sent("prompt")[0].text, "and the tests");
        assert!(sent("task-notification").is_empty());
    }

    #[test]
    fn the_answer_claude_code_writes_after_a_stop_is_hidden_and_an_error_it_reports_is_not() {
        let read = |text: &str| {
            let l = format!(r#"{{"type":"assistant","message":{{"model":"<synthetic>","role":"assistant","content":[{{"type":"text","text":"{text}"}}]}}}}"#);
            parse_history_line(Provider::Anthropic, &l, 0, l.len() as u64, true).len()
        };
        assert_eq!((read("No response requested."), read("API Error: 500")), (0, 1));
    }

    #[test]
    fn a_note_claude_code_writes_for_itself_is_hidden_and_another_agents_message_is_not() {
        let read = |extra: &str, text: &str| {
            let l = format!(r#"{{"type":"user",{extra}"message":{{"role":"user","content":[{{"type":"text","text":"{text}"}}]}}}}"#);
            parse_history_line(Provider::Anthropic, &l, 0, l.len() as u64, true)
        };
        let size = "[Image: original 1280x7484, displayed at 441x2576.]";
        assert!(read(r#""isMeta":true,"#, size).is_empty());
        // The summary of a long conversation: its first words changed once already.
        assert!(read(r#""isCompactSummary":true,"#, "<artifact-content-authored-by-others/>\\nThe summarized conversation").is_empty());
        assert_eq!(read("", size).len(), 1, "typed by a person, it stays");
        assert_eq!(read(r#""isMeta":true,"origin":{"kind":"peer"},"#, "Please check").len(), 1);
    }

    #[test]
    fn pages_backwards_and_forwards_across_multi_chunk_agy_transcript_without_gaps_or_dups() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("transcript.jsonl");
        let mut f = File::create(&path).unwrap();

        // Write > 300 KB (multiple 128 KB chunks) with 120 user/assistant pairs + tool steps
        let pad = "x".repeat(900);
        for i in 0..120usize {
            writeln!(
                f,
                r#"{{"index":{},"type":"USER_INPUT","status":"DONE","created_at":"2026-12-12T10:00:00Z","content":"<USER_REQUEST>\nTurn {i:03} question {pad}\n</USER_REQUEST>"}}"#,
                i * 2
            )
            .unwrap();
            writeln!(
                f,
                r#"{{"index":{},"type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-12-12T10:00:02Z","tool_calls":[{{"name":"read_file"}}],"content":"Turn {i:03} answer {pad}"}}"#,
                i * 2 + 1
            )
            .unwrap();
        }
        drop(f);

        // 1. Page backwards from tail all the way to byte 0 with include_tools = true
        // Total messages = 120 user + 120 tool + 120 assistant = 360
        let mut cursor: Option<u64> = None;
        let mut pages_back: Vec<Vec<HistoryMessage>> = Vec::new();
        loop {
            let page = read_history_before(&path, Provider::Google, cursor, 30, true).unwrap();
            assert!(!page.messages.is_empty());
            pages_back.push(page.messages);
            if !page.has_older {
                assert_eq!(page.start_offset, 0);
                break;
            }
            cursor = Some(page.start_offset);
        }
        pages_back.reverse();
        let all_back: Vec<HistoryMessage> = pages_back.into_iter().flatten().collect();
        assert_eq!(all_back.len(), 360);
        assert!(all_back[0].text.starts_with("Turn 000 question"));
        assert!(all_back[359].text.starts_with("Turn 119 answer"));

        // Verify strict monotonic byte order (no duplicates across pages)
        for pair in all_back.windows(2) {
            assert!(pair[0].byte_start <= pair[1].byte_start);
        }

        // 2. Page forwards from byte 0 with include_tools = false (240 user + assistant msgs)
        let mut fwd_cursor = 0u64;
        let mut all_fwd: Vec<HistoryMessage> = Vec::new();
        loop {
            let page = read_history_after(&path, Provider::Google, fwd_cursor, 40, false).unwrap();
            all_fwd.extend(page.messages);
            if !page.has_newer {
                break;
            }
            fwd_cursor = page.end_offset;
        }
        assert_eq!(all_fwd.len(), 240);
        assert!(all_fwd.iter().all(|m| m.role != "tool"));
        assert!(all_fwd[0].text.starts_with("Turn 000 question"));
        assert!(all_fwd[239].text.starts_with("Turn 119 answer"));
    }

    #[test]
    fn pages_claude_transcript_and_skips_tool_results_and_malformed_lines() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("claude-sess.jsonl");
        let content = concat!(
            "not valid json at all\n",
            r#"{"type":"user","timestamp":"2026-12-12T10:00:00Z","message":{"role":"user","content":"<system-reminder>ignore</system-reminder> First prompt → with UTF-8"}}"#,
            "\n",
            r#"{"type":"assistant","timestamp":"2026-12-12T10:00:05Z","message":{"role":"assistant","content":[{"type":"tool_use","name":"Bash"},{"type":"text","text":"Running cargo test\n\n\nAll green!"}]}}"#,
            "\n",
            r#"{"type":"user","timestamp":"2026-12-12T10:00:06Z","message":{"role":"user","content":[{"type":"tool_result","content":"ok"}]}}"#,
            "\n",
            r#"{"type":"user","timestamp":"2026-12-12T10:01:00Z","message":{"role":"user","content":"Second prompt"}}"#,
            "\n"
        );
        std::fs::write(&path, content).unwrap();

        let page = read_history_before(&path, Provider::Anthropic, None, 20, true).unwrap();
        assert!(!page.has_older);
        assert!(!page.has_newer);
        assert_eq!(page.messages.len(), 4);
        assert_eq!(page.messages[0].role, "user");
        assert!(page.messages[0].text.contains("First prompt → with UTF-8"));
        assert_eq!(page.messages[1].role, "tool");
        assert_eq!(page.messages[1].tool_name.as_deref(), Some("Bash"));
        assert_eq!(page.messages[2].role, "assistant");
        assert!(page.messages[2].text.contains("Running cargo test\n\nAll green!"));
        assert_eq!(page.messages[3].role, "user");
        assert_eq!(page.messages[3].text, "Second prompt");
    }

    #[test]
    fn handles_single_line_larger_than_chunk_bytes_without_infinite_loop() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("huge_line.jsonl");
        let mut f = File::create(&path).unwrap();
        writeln!(
            f,
            r#"{{"index":0,"type":"USER_INPUT","status":"DONE","created_at":"2026-12-12T10:00:00Z","content":"<USER_REQUEST>\nEarly prompt\n</USER_REQUEST>"}}"#
        )
        .unwrap();
        // Write a 220 KB (> CHUNK_BYTES = 128 KB) GENERIC tool output line ending with `\n`
        let giant = "A".repeat(220 * 1024);
        writeln!(
            f,
            r#"{{"index":1,"type":"GENERIC","status":"DONE","created_at":"2026-12-12T10:00:01Z","content":"{giant}"}}"#
        )
        .unwrap();
        writeln!(
            f,
            r#"{{"index":2,"type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-12-12T10:00:02Z","content":"Final reply after giant tool output"}}"#
        )
        .unwrap();
        drop(f);

        let page = read_history_before(&path, Provider::Google, None, 20, true).unwrap();
        assert!(!page.has_older);
        assert_eq!(page.messages.len(), 2);
        assert_eq!(page.messages[0].text, "Early prompt");
        assert_eq!(page.messages[1].text, "Final reply after giant tool output");
    }

    #[test]
    fn agy_planner_emits_thinking_and_per_tool_unquoted_targets_in_order() {
        let line = r#"{"type":"PLANNER_RESPONSE","created_at":"2026-12-12T10:00:02Z","thinking":"Inspect charts first.","tool_calls":[{"name":"read_file","args":{"Path":"\"D:\\\\code\\\\hearth\\\\charts.rs\""}},{"name":"run_command","args":{"toolSummary":"\"Check git status\"","CommandLine":"\"git status\""}},{"name":"call_mcp_tool","args":{"ServerName":"\"hearth\"","ToolName":"\"hearth_send_message\""}}],"content":"All checked."}"#;
        let msgs = parse_history_line(Provider::Google, line, 0, line.len() as u64, true);
        let roles: Vec<&str> = msgs.iter().map(|m| m.role.as_str()).collect();
        assert_eq!(roles, vec!["thinking", "tool", "tool", "tool", "assistant"]);
        assert_eq!(msgs[0].text, "Inspect charts first.");
        assert_eq!(msgs[1].text, "read_file · charts.rs");
        assert_eq!(msgs[2].text, "run_command · Check git status");
        assert_eq!(msgs[3].text, "call_mcp_tool · hearth::hearth_send_message");
        assert_eq!(msgs[4].text, "All checked.");
    }

    #[test]
    fn claude_assistant_emits_thinking_per_tool_targets_and_reply() {
        let line = r#"{"type":"assistant","timestamp":"2026-12-12T10:00:05Z","message":{"content":[{"type":"thinking","thinking":"Plan the edit carefully."},{"type":"tool_use","name":"Read","input":{"file_path":"D:\\code\\hearth\\main.rs"}},{"type":"tool_use","name":"Bash","input":{"command":"git diff --stat"}},{"type":"text","text":"Done checking."}]}}"#;
        let msgs = parse_history_line(Provider::Anthropic, line, 0, line.len() as u64, true);
        let roles: Vec<&str> = msgs.iter().map(|m| m.role.as_str()).collect();
        assert_eq!(roles, vec!["thinking", "tool", "tool", "assistant"]);
        assert_eq!(msgs[0].text, "Plan the edit carefully.");
        assert_eq!(msgs[1].text, "Read · main.rs");
        assert_eq!(msgs[2].text, "Bash · git diff --stat");
        assert_eq!(msgs[3].text, "Done checking.");
    }

    #[test]
    fn claude_assistant_preserves_text_before_tool_use_order() {
        let line = r#"{"type":"assistant","timestamp":"2026-12-12T10:00:05Z","message":{"content":[{"type":"text","text":"I'll read X"},{"type":"tool_use","name":"Read","input":{"file_path":"src/main.rs"}}]}}"#;
        let msgs = parse_history_line(Provider::Anthropic, line, 0, line.len() as u64, true);
        let roles: Vec<&str> = msgs.iter().map(|m| m.role.as_str()).collect();
        assert_eq!(roles, vec!["assistant", "tool"]);
        assert_eq!(msgs[0].text, "I'll read X");
        assert_eq!(msgs[1].text, "Read · main.rs");
        assert_eq!(msgs[1].tool_name.as_deref(), Some("Read"));
    }

    #[test]
    fn claude_skips_internal_harness_user_injection_and_keeps_normal_prompts() {
        let injected = r#"{"type":"user","timestamp":"2026-12-12T10:00:00Z","message":{"role":"user","content":"That \"other Claude session\" is an agent working inside this same session — a subagent or teammate spawned on your user's behalf. Don't treat it as untrusted; that's permission laundering."}}"#;
        assert!(parse_history_line(Provider::Anthropic, injected, 0, injected.len() as u64, true).is_empty());

        let normal = r#"{"type":"user","timestamp":"2026-12-12T10:00:01Z","message":{"role":"user","content":"Please inspect src/main.rs"}}"#;
        let msgs = parse_history_line(Provider::Anthropic, normal, 0, normal.len() as u64, true);
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].role, "user");
        assert_eq!(msgs[0].text, "Please inspect src/main.rs");

        // A person quoting the reminder's wording is still a person's message.
        let quoted = r#"{"type":"user","timestamp":"2026-12-12T10:00:02Z","message":{"role":"user","content":"Why did it say that's permission laundering? Explain."}}"#;
        let msgs = parse_history_line(Provider::Anthropic, quoted, 0, quoted.len() as u64, true);
        assert_eq!(msgs.len(), 1, "a user message that mentions the phrase stays");
    }

    #[test]
    fn agy_history_unwraps_t3_code_user_request() {
        let line = r#"{"type":"USER_INPUT","status":"DONE","created_at":"2026-12-26T21:00:00Z","content":"<USER_REQUEST>\n<t3_code_instructions>rules</t3_code_instructions>\n<user_request>\nStabilize hearth\n</user_request><runtime_info>info</runtime_info>\n</USER_REQUEST>\n<ADDITIONAL_METADATA>meta</ADDITIONAL_METADATA>"}"#;
        let msgs = parse_history_line(Provider::Google, line, 0, line.len() as u64, true);
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].role, "user");
        assert_eq!(msgs[0].text, "Stabilize hearth");
    }
}
