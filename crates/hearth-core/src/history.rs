use crate::agy::extract_user_request;
use crate::claude::{
    extract_claude_assistant_blocks, extract_claude_content_text, strip_system_tags,
};
use crate::model::Provider;
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

const CHUNK_BYTES: usize = 128 * 1024;
const MAX_LINE_BYTES: usize = 4 * 1024 * 1024;
const MAX_MSG_CHARS: usize = 4_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryMessage {
    pub byte_start: u64,
    pub byte_end: u64,
    pub role: String,
    pub text: String,
    pub timestamp: Option<DateTime<Utc>>,
    pub tool_name: Option<String>,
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
                let msgs = parse_history_line(
                    provider,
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
            let mut msgs =
                parse_history_line(provider, &raw_line, abs_start, abs_end, include_tools);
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

fn parse_history_line(
    provider: Provider,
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
        Provider::Google => parse_agy_history_value(&v, byte_start, byte_end, include_tools),
        Provider::Anthropic => parse_claude_history_value(&v, byte_start, byte_end, include_tools),
        Provider::OpenCode
        | Provider::OpenRouter
        | Provider::Mistral
        | Provider::Groq
        | Provider::GoogleApi => crate::openai_compat::parse_native_history_value(&v, byte_start, byte_end)
            .into_iter()
            .collect(),
    }
}

fn parse_agy_history_value(
    v: &Value,
    byte_start: u64,
    byte_end: u64,
    include_tools: bool,
) -> Vec<HistoryMessage> {
    let mut out = Vec::new();
    let ts = v
        .get("created_at")
        .or_else(|| v.get("createdAt"))
        .and_then(|x| x.as_str())
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&Utc));

    let step_type = v.get("type").and_then(|x| x.as_str()).unwrap_or("");
    let content = v
        .get("content")
        .or_else(|| v.get("response"))
        .and_then(|x| x.as_str())
        .unwrap_or("");

    match step_type {
        "USER_INPUT" => {
            let req = extract_user_request(content);
            if !req.is_empty() {
                out.push(HistoryMessage {
                    byte_start,
                    byte_end,
                    role: "user".to_string(),
                    text: truncate_readable(&req, MAX_MSG_CHARS),
                    timestamp: ts,
                    tool_name: None,
                });
            }
        }
        "PLANNER_RESPONSE" => {
            if include_tools {
                if let Some(arr) = v.get("tool_calls").and_then(|x| x.as_array()) {
                    let names: Vec<String> = arr
                        .iter()
                        .filter_map(|tc| tc.get("name").and_then(|x| x.as_str()))
                        .map(String::from)
                        .collect();
                    if !names.is_empty() {
                        out.push(HistoryMessage {
                            byte_start,
                            byte_end,
                            role: "tool".to_string(),
                            text: format!("Tool: {}", names.join(", ")),
                            timestamp: ts,
                            tool_name: names.last().cloned(),
                        });
                    }
                }
            }
            if !content.trim().is_empty() {
                out.push(HistoryMessage {
                    byte_start,
                    byte_end,
                    role: "assistant".to_string(),
                    text: truncate_readable(content, MAX_MSG_CHARS),
                    timestamp: ts,
                    tool_name: None,
                });
            }
        }
        _ => {}
    }
    out
}

fn parse_claude_history_value(
    v: &Value,
    byte_start: u64,
    byte_end: u64,
    include_tools: bool,
) -> Vec<HistoryMessage> {
    let mut out = Vec::new();
    let etype = v.get("type").and_then(|x| x.as_str()).unwrap_or("");
    if etype != "user" && etype != "assistant" {
        return out;
    }
    let ts = v
        .get("timestamp")
        .and_then(|x| x.as_str())
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&Utc));
    let msg = v.get("message");

    if etype == "user" {
        let is_tool_result = msg
            .and_then(|m| m.get("content"))
            .and_then(|c| c.as_array())
            .map(|arr| {
                arr.iter()
                    .any(|b| b.get("type").and_then(|x| x.as_str()) == Some("tool_result"))
            })
            .unwrap_or(false);
        if is_tool_result {
            return out;
        }
        let text = extract_claude_content_text(msg.and_then(|m| m.get("content")));
        let clean_user = strip_system_tags(&text);
        if !clean_user.is_empty() {
            out.push(HistoryMessage {
                byte_start,
                byte_end,
                role: "user".to_string(),
                text: truncate_readable(&clean_user, MAX_MSG_CHARS),
                timestamp: ts,
                tool_name: None,
            });
        }
    } else if etype == "assistant" {
        let (text, tool_names) =
            extract_claude_assistant_blocks(msg.and_then(|m| m.get("content")));
        if include_tools && !tool_names.is_empty() {
            out.push(HistoryMessage {
                byte_start,
                byte_end,
                role: "tool".to_string(),
                text: format!("Tool: {}", tool_names.join(", ")),
                timestamp: ts,
                tool_name: tool_names.last().cloned(),
            });
        }
        if !text.trim().is_empty() {
            out.push(HistoryMessage {
                byte_start,
                byte_end,
                role: "assistant".to_string(),
                text: truncate_readable(&text, MAX_MSG_CHARS),
                timestamp: ts,
                tool_name: None,
            });
        }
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
}
