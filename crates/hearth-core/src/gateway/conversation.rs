//! A conversation as the phone reads it: the newest items first time, then only what was written after its cursor.
//! The cursor is a place in the transcript, always after a whole line, so one file is read from where it was left.

use super::secrets::hide;
use crate::history::{read_history_after, read_history_before, HistoryMessage};
use crate::model::Provider;
use serde_json::{json, Value};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// Items in a first answer.
pub const NEWEST: usize = 40;
/// Messages read in one answer to a cursor.
const NEWER: usize = 100;
pub const MAX_ITEM_CHARS: usize = 8_000;
/// What the items of one answer may take, as written. The rest of the answer has the remainder of its 256 KB.
const MAX_ITEMS_BYTES: usize = 192 * 1024;
/// `history` cuts longer messages at this length, which can be in the middle of a key.
const HISTORY_CUT: usize = 40_000;

#[derive(Debug, Default)]
pub struct Page {
    pub items: Vec<Value>,
    /// The cursor for the next request.
    pub next: u64,
    /// There is more to read after `next` now.
    pub more: bool,
    /// There is something before the first item that was left out.
    pub older: bool,
    /// These items replace what the phone had: its first request, or a transcript that was written anew.
    pub fresh: bool,
}

/// The items after `after`, or the newest ones without it.
pub fn read(path: &Path, provider: Provider, after: Option<u64>) -> Result<Page, String> {
    let end = whole_lines_end(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    match after {
        Some(at) if at <= end => newer(path, provider, at, end),
        _ => newest(path, provider, end),
    }
}

/// Where the last whole line ends. A line still being written is left for the next request.
fn whole_lines_end(path: &Path) -> std::io::Result<u64> {
    const STEP: u64 = 64 * 1024;
    let mut file = File::open(path)?;
    let mut end = file.metadata()?.len();
    let mut buf = Vec::new();
    while end > 0 {
        let start = end.saturating_sub(STEP);
        buf.resize((end - start) as usize, 0);
        file.seek(SeekFrom::Start(start))?;
        file.read_exact(&mut buf)?;
        if let Some(n) = buf.iter().rposition(|b| *b == b'\n') {
            return Ok(start + n as u64 + 1);
        }
        end = start;
    }
    Ok(0)
}

fn newest(path: &Path, provider: Provider, end: u64) -> Result<Page, String> {
    let mut kept: Vec<Value> = Vec::new();
    let (mut before, mut bytes, mut older) = (end, 0, false);
    while before > 0 && !older {
        let page = read_history_before(path, provider, Some(before), NEWEST, true)?;
        for item in page.messages.iter().rev().filter_map(item) {
            let size = item.to_string().len();
            if kept.len() == NEWEST || bytes + size > MAX_ITEMS_BYTES {
                older = true;
                break;
            }
            bytes += size;
            kept.push(item);
        }
        if !page.has_older || page.start_offset >= before {
            break;
        }
        before = page.start_offset;
    }
    kept.reverse();
    Ok(Page { items: kept, next: end, more: false, older, fresh: true })
}

fn newer(path: &Path, provider: Provider, after: u64, end: u64) -> Result<Page, String> {
    if after == end {
        return Ok(Page { next: end, ..Page::default() });
    }
    let read = read_history_after(path, provider, after, NEWER, true)?;
    let mut page = Page { next: read.end_offset.min(end), ..Page::default() };
    let mut bytes = 0;
    let messages: Vec<HistoryMessage> = read.messages.into_iter().filter(|m| m.byte_end <= end).collect();
    // One line can hold several messages: a line goes out whole or waits for the next request.
    for line in messages.chunk_by(|a, b| a.byte_start == b.byte_start) {
        let items: Vec<Value> = line.iter().filter_map(item).collect();
        let size: usize = items.iter().map(|i| i.to_string().len()).sum();
        if bytes + size > MAX_ITEMS_BYTES {
            if page.items.is_empty() {
                page.items = what_fits(items);
                page.next = line[0].byte_end;
            } else {
                page.next = line[0].byte_start;
            }
            break;
        }
        bytes += size;
        page.items.extend(items);
    }
    page.more = page.next < end;
    Ok(page)
}

/// The first items of a line that is too long for any answer. The last one says that something is missing.
fn what_fits(items: Vec<Value>) -> Vec<Value> {
    let mut bytes = 0;
    let mut kept: Vec<Value> = items
        .into_iter()
        .take_while(|i| {
            bytes += i.to_string().len();
            bytes <= MAX_ITEMS_BYTES
        })
        .collect();
    if let Some(last) = kept.last_mut() {
        last["cut"] = json!(true);
    }
    kept
}

/// `None` for what the phone does not show: the agent's thinking, and notes of a program.
fn item(m: &HistoryMessage) -> Option<Value> {
    let who = match m.role.as_str() {
        "user" => "you",
        "assistant" => "agent",
        "tool" => "tool",
        _ => return None,
    };
    let (text, cut) = shown(&m.text, MAX_ITEM_CHARS);
    let mut v = json!({"at": m.timestamp.map(|t| t.to_rfc3339()), "who": who, "text": text});
    if cut {
        v["cut"] = json!(true);
    }
    Some(v)
}

/// A text without its secrets, then cut to `max` characters; and whether anything was cut.
pub fn shown(text: &str, max: usize) -> (String, bool) {
    let was_cut = text.ends_with('…') && text.chars().count() >= HISTORY_CUT;
    let whole = if was_cut { text.rfind(char::is_whitespace).map_or("", |n| &text[..n]) } else { text };
    let clean = hide(whole);
    match clean.char_indices().nth(max) {
        Some((end, _)) => (format!("{}…", &clean[..end]), true),
        None => (clean, was_cut),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::TempDir;

    fn line(who: &str, text: &str) -> String {
        json!({"type": who, "timestamp": "2026-12-23T10:00:00Z", "message": {"role": who, "content": text}}).to_string() + "\n"
    }

    fn file(tmp: &TempDir, lines: &[String]) -> std::path::PathBuf {
        let path = tmp.path().join("t.jsonl");
        std::fs::write(&path, lines.concat()).unwrap();
        path
    }

    fn add(path: &Path, text: &str) {
        std::fs::OpenOptions::new().append(true).open(path).unwrap().write_all(text.as_bytes()).unwrap();
    }

    fn texts(p: &Page) -> Vec<&str> {
        p.items.iter().map(|i| i["text"].as_str().unwrap()).collect()
    }

    fn get(path: &Path, after: Option<u64>) -> Page {
        read(path, Provider::Anthropic, after).unwrap()
    }

    #[test]
    fn the_newest_forty_come_first_and_then_only_what_is_new() {
        let tmp = TempDir::new().unwrap();
        let path = file(&tmp, &(0..100).map(|i| line(if i % 2 == 0 { "user" } else { "assistant" }, &format!("m{i}"))).collect::<Vec<_>>());
        let first = get(&path, None);
        assert_eq!((first.items.len(), texts(&first)[0], texts(&first)[39]), (40, "m60", "m99"));
        assert_eq!((first.items[0]["who"].as_str(), first.items[39]["who"].as_str()), (Some("you"), Some("agent")));
        assert!(first.older && first.fresh && !first.more);
        let same = get(&path, Some(first.next));
        assert!(same.items.is_empty() && !same.more && !same.fresh && same.next == first.next);
        add(&path, &line("assistant", "new"));
        let then = get(&path, Some(first.next));
        assert_eq!(texts(&then), ["new"]);
        assert!(get(&path, Some(then.next)).items.is_empty());
    }

    #[test]
    fn a_line_still_being_written_is_neither_lost_nor_shown_twice() {
        let tmp = TempDir::new().unwrap();
        let path = file(&tmp, &[line("user", "one")]);
        let whole = line("assistant", "two");
        let (half, rest) = whole.split_at(whole.len() / 2);
        add(&path, half);
        let first = get(&path, None);
        assert_eq!(texts(&first), ["one"]);
        assert!(get(&path, Some(first.next)).items.is_empty());
        add(&path, rest);
        assert_eq!(texts(&get(&path, Some(first.next))), ["two"]);
    }

    #[test]
    fn long_texts_are_cut_and_no_answer_is_over_its_size() {
        let tmp = TempDir::new().unwrap();
        // Quotes take two bytes each as written.
        let path = file(&tmp, &(0..60).map(|i| line("assistant", &format!("{i} {}", "\"é".repeat(9_000)))).collect::<Vec<_>>());
        let first = get(&path, None);
        assert!(first.older && first.items.len() < 40);
        assert!(first.items.iter().all(|i| i["cut"] == true && i["text"].as_str().unwrap().chars().count() == MAX_ITEM_CHARS + 1));
        let (mut at, mut seen) = (0, Vec::new());
        loop {
            let page = get(&path, Some(at));
            assert!(Value::from(page.items.clone()).to_string().len() < 200 * 1024);
            seen.extend(texts(&page).iter().map(|t| t.split(' ').next().unwrap().to_string()));
            assert!(page.next > at);
            at = page.next;
            if !page.more {
                break;
            }
        }
        assert_eq!(seen, (0..60).map(|i| i.to_string()).collect::<Vec<_>>(), "every item once, in order");
    }

    #[test]
    fn one_line_longer_than_an_answer_does_not_hold_up_the_rest() {
        let tmp = TempDir::new().unwrap();
        let block = json!({"type": "text", "text": "x".repeat(9_000)});
        let tool = json!({"type": "tool_use", "name": "Read", "input": {}});
        let blocks: Vec<Value> = (0..80).flat_map(|_| [block.clone(), tool.clone()]).collect();
        let big = json!({"type": "assistant", "message": {"role": "assistant", "content": blocks}}).to_string() + "\n";
        let path = file(&tmp, &[big, line("user", "after")]);
        let first = get(&path, Some(0));
        assert!(first.more && first.items.last().unwrap()["cut"] == true);
        assert_eq!(texts(&get(&path, Some(first.next))), ["after"]);
    }

    #[test]
    fn a_shorter_file_starts_over_and_a_cursor_inside_a_line_does_no_harm() {
        let tmp = TempDir::new().unwrap();
        let path = file(&tmp, &[line("user", "one"), line("user", "two")]);
        let next = get(&path, None).next;
        assert_eq!(texts(&get(&path, Some(5))), ["two"], "the rest of a line is not a message");
        file(&tmp, &[line("user", "anew")]);
        let again = get(&path, Some(next));
        assert!(again.fresh);
        assert_eq!(texts(&again), ["anew"]);
        file(&tmp, &[]);
        assert_eq!(get(&path, None).next, 0);
        assert!(read(&tmp.path().join("gone.jsonl"), Provider::Anthropic, None).is_err());
    }

    #[test]
    fn thinking_stays_on_the_pc_and_tools_are_named() {
        let tmp = TempDir::new().unwrap();
        let content = json!([{"type": "thinking", "thinking": "hmm"}, {"type": "tool_use", "name": "Bash", "input": {"command": "cargo test"}}]);
        let path = file(&tmp, &[json!({"type": "assistant", "message": {"role": "assistant", "content": content}}).to_string() + "\n"]);
        let page = get(&path, None);
        assert_eq!(texts(&page), ["Bash · cargo test"]);
        assert_eq!(page.items[0]["who"], "tool");
        assert_eq!(page.items[0]["at"], Value::Null);
    }

    #[test]
    fn secrets_are_hidden_before_the_cut() {
        let key = format!("sk-{}", "Ab3dEf6hIj9kLm2nOp5qRs8t");
        let text = format!("{} {key} end", "y".repeat(MAX_ITEM_CHARS - 10));
        let (seen, cut) = shown(&text, MAX_ITEM_CHARS);
        assert!(!seen.contains("sk-") && !seen.contains("Ab3d"), "{}", &seen[MAX_ITEM_CHARS - 20..]);
        assert!(cut);
        // What `history` cut in the middle of a word goes without that word.
        let long = format!("{} {}…", "A_KEY=x ".repeat(HISTORY_CUT / 8), &key[2..12]);
        let (seen, cut) = shown(&long, HISTORY_CUT * 2);
        assert!(cut && !seen.contains("Ab3d"));
    }
}
