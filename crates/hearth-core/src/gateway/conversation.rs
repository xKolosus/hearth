//! A conversation as the phone reads it: the newest items first time, then only what was written after its cursor.
//! The cursor is a place in the transcript, always after a whole line, so one file is read from where it was left.

use super::secrets::hide;
use super::store::is_unsafe_char;
use super::transcript::{Transcript, MAX_BACK};
use crate::history::HistoryMessage;
use crate::model::Provider;
use serde_json::{json, Value};
use std::path::Path;

/// Items in a first answer. Its thoughts are counted apart: they take no room from what was said and done.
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

/// The items after `after`, or the newest ones without it. `thoughts`: include redacted thinking items (only when asked).
pub fn read(path: &Path, provider: Provider, after: Option<u64>, thoughts: bool) -> Result<Page, String> {
    let page = Transcript::open(path, provider).and_then(|mut t| match after {
        Some(at) if at <= t.end => newer(&mut t, at, thoughts),
        _ => newest(&mut t, thoughts),
    });
    page.map_err(|e| format!("read {}: {e}", path.display()))
}

/// The newest items: as many as an answer holds, or as were found in [`MAX_BACK`] of the transcript.
fn newest(t: &mut Transcript, thoughts: bool) -> std::io::Result<Page> {
    let mut kept: Vec<Value> = Vec::new();
    let (mut before, mut read, mut bytes, mut full) = (t.end, 0, 0, false);
    let mut count = [0; 2];
    while before > 0 && read < MAX_BACK && !full {
        let part = t.before(before, &mut read)?;
        for item in part.messages.iter().rev().filter_map(|m| item(m, thoughts)) {
            let size = item.to_string().len();
            let of_its_kind = &mut count[usize::from(item["who"] == THOUGHT)];
            if *of_its_kind == NEWEST || bytes + size > MAX_ITEMS_BYTES {
                full = true;
                break;
            }
            *of_its_kind += 1;
            bytes += size;
            kept.push(item);
        }
        before = part.at;
    }
    kept.reverse();
    Ok(Page { items: kept, next: t.end, more: false, older: full || before > 0, fresh: true })
}

fn newer(t: &mut Transcript, after: u64, thoughts: bool) -> std::io::Result<Page> {
    let part = t.after(after, NEWER)?;
    let mut page = Page { next: part.at, ..Page::default() };
    let mut bytes = 0;
    // One line can hold several messages: a line goes out whole or waits for the next request.
    for line in part.messages.chunk_by(|a, b| a.byte_start == b.byte_start) {
        let items: Vec<Value> = line.iter().filter_map(|m| item(m, thoughts)).collect();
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
    page.more = page.next < t.end;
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

/// Who an item with the agent's thinking is of, and the field its words are in. They are not in `text`: an older phone, or
/// an older Hearth that watches this PC, takes a `who` it does not know for the agent and would show them as its answer.
const THOUGHT: &str = "thought";

/// `None` for what the phone does not show: notes of a program, thinking when not asked for, and a thought without words.
fn item(m: &HistoryMessage, thoughts: bool) -> Option<Value> {
    let notice = (m.role == "user").then(|| crate::harness_notice(&m.text)).flatten();
    let who = match m.role.as_str() {
        // The agent's own program says that a task ended: a step of the work, not the person's words.
        "user" if notice.is_some() => "tool",
        "user" => "you",
        "assistant" => "agent",
        "tool" => "tool",
        "thinking" if thoughts => THOUGHT,
        _ => return None,
    };
    let (text, cut) = shown(notice.as_deref().unwrap_or(&m.text), MAX_ITEM_CHARS);
    if who == THOUGHT && text.trim().is_empty() {
        return None;
    }
    let mut v = json!({"at": m.timestamp.map(|t| t.to_rfc3339()), "who": who});
    v[if who == THOUGHT { THOUGHT } else { "text" }] = json!(text);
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
    // What a person cannot see can make the rest read as something else.
    let odd = |c: char| !matches!(c, '\n' | '\t' | '\r') && is_unsafe_char(c);
    let clean = if clean.contains(odd) { clean.replace(odd, "\u{FFFD}") } else { clean };
    let clean = without_long_gaps(clean);
    match clean.char_indices().nth(max) {
        Some((end, _)) => (format!("{}…", &clean[..end]), true),
        None => (clean, was_cut),
    }
}

/// Nothing for screens on end hides what comes after it: a long gap is told instead of shown.
fn without_long_gaps(text: String) -> String {
    const LINES: usize = 6;
    const SPACES: usize = 200;
    let mut out = String::new();
    let mut done = 0;
    let mut from = None;
    for (i, c) in text.char_indices().chain([(text.len(), 'x')]) {
        match (c.is_whitespace(), from) {
            (true, None) => from = Some(i),
            (false, Some(start)) => {
                let gap = &text[start..i];
                let lines = gap.matches('\n').count();
                let told = match lines {
                    LINES.. => format!("\n… {} empty lines …\n", lines - 1),
                    _ if gap.chars().count() > SPACES => " … a long gap … ".to_string(),
                    _ => String::new(),
                };
                // At its end there is nothing left to hide.
                if !told.is_empty() && i < text.len() {
                    out.push_str(&text[done..start]);
                    out.push_str(&told);
                    done = i;
                }
                from = None;
            }
            _ => {}
        }
    }
    if done == 0 {
        return text;
    }
    out.push_str(&text[done..]);
    out
}

#[cfg(test)]
mod tests {
    use super::super::transcript::MAX_LINE;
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

    #[test]
    fn a_gap_that_would_hide_what_follows_is_told() {
        let lines = |n: usize| "\n".repeat(n);
        let hidden = format!("npm test{}del /s x{}echo done", lines(1_900), " ".repeat(900));
        let (seen, cut) = shown(&hidden, 4_000);
        assert_eq!((seen.as_str(), cut), ("npm test\n… 1899 empty lines …\ndel /s x … a long gap … echo done", false));
        // Spaces, tabs and returns between the lines make no difference.
        assert!(shown(&format!("a{}b", "\r\n \t ".repeat(50)), 4_000).0.starts_with("a\n… 49 empty lines"));
        for usual in ["fn a() {}\n\n\n    fn b() {}\n", "\n\nx", "é\n\u{a0}日本", ""] {
            assert_eq!(shown(usual, 4_000).0, usual);
        }
    }

    fn texts(p: &Page) -> Vec<&str> {
        p.items.iter().map(|i| i["text"].as_str().unwrap()).collect()
    }

    fn get(path: &Path, after: Option<u64>) -> Page {
        read(path, Provider::Anthropic, after, true).unwrap()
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
    fn a_program_s_notice_is_a_step_and_not_the_person_s_words() {
        let tmp = TempDir::new().unwrap();
        let note = "<task-notification><task-id>b1</task-id><status>completed</status><summary>Run the tests</summary></task-notification>";
        let path = file(&tmp, &[line("user", "go on"), line("user", note)]);
        let page = get(&path, None);
        let said: Vec<_> = page.items.iter().map(|i| (i["who"].as_str().unwrap(), i["text"].as_str().unwrap())).collect();
        assert_eq!(said, [("you", "go on"), ("tool", "Task finished: Run the tests · completed")]);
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
    fn a_huge_line_is_passed_over_a_bounded_part_at_a_time() {
        let tmp = TempDir::new().unwrap();
        let huge = line("assistant", &"x".repeat(MAX_LINE as usize * 2));
        let path = file(&tmp, &[line("user", "before"), huge, line("user", "after")]);
        let (mut at, mut seen, mut asked) = (0, Vec::new(), 0);
        loop {
            let page = get(&path, Some(at));
            asked += 1;
            assert!(page.next > at && page.next - at <= MAX_LINE, "{at} -> {}", page.next);
            seen.extend(texts(&page).iter().map(|t| t.to_string()));
            at = page.next;
            if !page.more {
                break;
            }
        }
        assert_eq!((seen, asked), (vec!["before".to_string(), "after".to_string()], 4));
        assert_eq!(texts(&get(&path, None)), ["before", "after"]);
        // The same line while it is still being written: what comes before it is read, and nothing of it is.
        let whole = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, whole.trim_end_matches(&line("user", "after")).trim_end()).unwrap();
        let first = get(&path, None);
        assert_eq!((texts(&first), first.more), (vec!["before"], false));
        assert!(get(&path, Some(first.next)).items.is_empty());
        add(&path, &format!("\n{}", line("user", "after")));
        let (mut at, mut seen) = (first.next, Vec::new());
        while at < std::fs::metadata(&path).unwrap().len() {
            let page = get(&path, Some(at));
            seen.extend(texts(&page).iter().map(|t| t.to_string()));
            at = page.next;
        }
        assert_eq!(seen, ["after"]);
    }

    #[test]
    fn the_look_back_ends_after_its_share_of_the_file_and_says_so() {
        let tmp = TempDir::new().unwrap();
        let note = json!({"type": "progress", "data": "z".repeat(100_000)}).to_string() + "\n";
        let count = MAX_BACK as usize / note.len() + 5;
        let mut lines = vec![line("user", "far back")];
        lines.extend((0..count).map(|_| note.clone()));
        let path = file(&tmp, &lines);
        let first = get(&path, None);
        assert!(first.items.is_empty() && first.older && !first.more);
        add(&path, &line("user", "new"));
        let page = get(&path, None);
        assert_eq!((texts(&page), page.older), (vec!["new"], true));
        // From the start, one part of it at a time.
        let page = get(&path, Some(0));
        assert_eq!((texts(&page), page.more), (vec!["far back"], true));
        assert!(page.next <= MAX_LINE);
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
        assert!(read(&tmp.path().join("gone.jsonl"), Provider::Anthropic, None, false).is_err());
    }

    #[test]
    fn a_thought_is_told_apart_from_an_answer_and_tools_are_named() {
        let tmp = TempDir::new().unwrap();
        let content = json!([{"type": "thinking", "thinking": "hmm"}, {"type": "tool_use", "name": "Bash", "input": {"command": "cargo test"}}]);
        let path = file(&tmp, &[json!({"type": "assistant", "message": {"role": "assistant", "content": content}}).to_string() + "\n"]);
        // Without opting in, older clients and watching PCs see only the tool step.
        let without = [json!({"at": null, "who": "tool", "text": "Bash · cargo test"})];
        assert_eq!(read(&path, Provider::Anthropic, None, false).unwrap().items, without);
        assert_eq!(read(&path, Provider::Anthropic, Some(0), false).unwrap().items, without);
        // No `text` in the thought: an older phone would show that as the agent's answer.
        let want = [json!({"at": null, "who": "thought", "thought": "hmm"}), json!({"at": null, "who": "tool", "text": "Bash · cargo test"})];
        assert_eq!(get(&path, None).items, want);
        assert_eq!(get(&path, Some(0)).items, want, "after a cursor too");
    }

    fn thinks(text: &str) -> String {
        json!({"type": "assistant", "message": {"role": "assistant", "content": [{"type": "thinking", "thinking": text}]}}).to_string() + "\n"
    }

    #[test]
    fn a_thought_has_its_secrets_hidden_and_its_length_bounded() {
        let tmp = TempDir::new().unwrap();
        let key = format!("sk-{}", "Ab3dEf6hIj9kLm2nOp5qRs8t");
        let long = format!("{} {key} end", "y".repeat(MAX_ITEM_CHARS - 10));
        let path = file(&tmp, &[thinks(&format!("The key is {key}, so\u{202E} I use it.")), thinks(" \n\t "), thinks(&long)]);
        let page = get(&path, None);
        assert_eq!(page.items.len(), 2, "one without words is left out");
        assert!(!Value::from(page.items.clone()).to_string().contains("Ab3d"));
        assert_eq!(page.items[0]["thought"], "The key is [hidden], so\u{FFFD} I use it.");
        assert!(page.items[0]["cut"].is_null() && page.items[1]["cut"] == true);
        assert_eq!(page.items[1]["thought"].as_str().unwrap().chars().count(), MAX_ITEM_CHARS + 1);
    }

    #[test]
    fn thoughts_take_no_room_from_what_was_said_and_have_a_limit_of_their_own() {
        let tmp = TempDir::new().unwrap();
        let count = |p: &Page, who: &str| p.items.iter().filter(|i| i["who"] == who).count();
        let pairs = |n: usize| (0..n).flat_map(|i| [thinks("so"), line("assistant", &format!("m{i}"))]).collect::<Vec<_>>();
        let page = get(&file(&tmp, &pairs(60)), None);
        assert_eq!((count(&page, "agent"), count(&page, "thought"), page.older), (NEWEST, NEWEST, true));
        let page = get(&file(&tmp, &vec![thinks("so"); 100]), None);
        assert_eq!((page.items.len(), page.older), (NEWEST, true));
        // Long ones do not make an answer longer than any other.
        let page = get(&file(&tmp, &vec![thinks(&"\"é".repeat(9_000)); 60]), None);
        assert!(page.older && Value::from(page.items).to_string().len() < 200 * 1024);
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
