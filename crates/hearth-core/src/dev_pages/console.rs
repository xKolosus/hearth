//! What a page wrote in its console, and which places outside this PC it was kept from reaching: the newest of it, with keys
//! hidden before anything is cut.

use super::snap::shown;
use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};

const MAX_ENTRIES: usize = 100;
const MAX_TEXT: usize = 500;
const MAX_HOSTS: usize = 64;
/// A longer event is not read: only that it came is noted.
const MAX_EVENT: usize = 64 * 1024;
/// What may wait to be taken over.
const MAX_WAITING: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Error,
    /// An error of the page's program that nothing caught.
    Exception,
    Warning,
    Info,
    /// A box with a message that the page wanted to show.
    Dialog,
}

impl Level {
    pub fn word(self) -> &'static str {
        match self {
            Level::Error => "error",
            Level::Exception => "exception",
            Level::Warning => "warning",
            Level::Info => "log",
            Level::Dialog => "dialog",
        }
    }

    fn is_error(self) -> bool {
        matches!(self, Level::Error | Level::Exception)
    }
}

/// Something the browser told about a page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConsoleEvent {
    /// `Runtime.consoleAPICalled`, `Runtime.exceptionThrown` or `Log.entryAdded`, with its parameters as they came.
    Cdp { method: String, params: String },
    /// A dialog (`alert`, `confirm`, `prompt`, `beforeunload`) that was closed without an answer.
    Dialog { kind: String, message: String },
}

/// Where a browser's side keeps what it hears until it is taken over. It has room for so much and no more, so a page that
/// never stops talking costs nothing.
#[derive(Debug, Default)]
pub struct Waiting {
    events: VecDeque<ConsoleEvent>,
    hosts: VecDeque<String>,
}

impl Waiting {
    pub fn event(&mut self, method: &str, params: &str) {
        let params = if params.len() > MAX_EVENT { String::new() } else { params.to_string() };
        self.add(ConsoleEvent::Cdp { method: method.to_string(), params });
    }

    pub fn dialog(&mut self, kind: &str, message: &str) {
        let message = if message.len() > MAX_EVENT { String::new() } else { message.to_string() };
        self.add(ConsoleEvent::Dialog { kind: kind.to_string(), message });
    }

    /// A request to `host` was stopped.
    pub fn blocked(&mut self, host: &str) {
        if self.hosts.len() == MAX_WAITING {
            self.hosts.pop_front();
        }
        self.hosts.push_back(host.chars().take(300).collect());
    }

    pub fn drain_console(&mut self) -> Vec<ConsoleEvent> {
        self.events.drain(..).collect()
    }

    pub fn drain_blocked(&mut self) -> Vec<String> {
        self.hosts.drain(..).collect()
    }

    fn add(&mut self, event: ConsoleEvent) {
        if self.events.len() == MAX_WAITING {
            self.events.pop_front();
        }
        self.events.push_back(event);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub level: Level,
    pub text: String,
}

/// One page's console.
#[derive(Debug, Default)]
pub struct ConsoleLog {
    entries: VecDeque<Entry>,
    errors: usize,
    blocked: BTreeMap<String, usize>,
}

impl ConsoleLog {
    pub fn take_in(&mut self, event: &ConsoleEvent) {
        match event {
            ConsoleEvent::Cdp { method, params } => self.cdp(method, &serde_json::from_str(params).unwrap_or(Value::Null)),
            ConsoleEvent::Dialog { kind, message } => self.dialog(kind, message),
        }
    }

    /// One event of the browser's. Those that are not about the console are passed over.
    pub fn cdp(&mut self, method: &str, params: &Value) {
        let (level, text) = match method {
            "Runtime.consoleAPICalled" => {
                let level = match params["type"].as_str().unwrap_or_default() {
                    "error" | "assert" => Level::Error,
                    "warning" => Level::Warning,
                    _ => Level::Info,
                };
                let words: Vec<String> = params["args"].as_array().into_iter().flatten().map(in_words).collect();
                (level, words.join(" "))
            }
            "Runtime.exceptionThrown" => {
                let details = &params["exceptionDetails"];
                let text = details["exception"]["description"].as_str().or(details["text"].as_str()).unwrap_or_default();
                (Level::Exception, text.to_string())
            }
            "Log.entryAdded" => {
                let entry = &params["entry"];
                let level = match entry["level"].as_str().unwrap_or_default() {
                    "error" => Level::Error,
                    "warning" => Level::Warning,
                    _ => Level::Info,
                };
                let (text, url) = (entry["text"].as_str().unwrap_or_default(), entry["url"].as_str().unwrap_or_default());
                (level, if url.is_empty() { text.to_string() } else { format!("{text} ({url})") })
            }
            _ => return,
        };
        self.note(level, if params.is_null() { "(too long to show)" } else { &text });
    }

    pub fn dialog(&mut self, kind: &str, message: &str) {
        self.note(Level::Dialog, &format!("{kind}: {message} (closed without an answer)"));
    }

    pub fn note(&mut self, level: Level, text: &str) {
        self.errors += usize::from(level.is_error());
        if self.entries.len() == MAX_ENTRIES {
            self.entries.pop_front();
        }
        self.entries.push_back(Entry { level, text: shown(text, MAX_TEXT) });
    }

    pub fn block(&mut self, host: &str) {
        // Only what a host's name is made of: this line stands outside the frame of the page's words.
        let host: String = host.chars().filter(|c| c.is_ascii_alphanumeric() || ".-:[]".contains(*c)).take(100).collect::<String>().to_ascii_lowercase();
        if host.is_empty() || (self.blocked.len() == MAX_HOSTS && !self.blocked.contains_key(&host)) {
            return;
        }
        *self.blocked.entry(host).or_default() += 1;
    }

    /// Empties it, the blocked places too.
    pub fn clear(&mut self) {
        *self = ConsoleLog::default();
    }

    /// Errors since it was last emptied, those that no longer fit in it too.
    pub fn errors(&self) -> usize {
        self.errors
    }

    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter()
    }

    pub fn blocked(&self) -> Vec<(String, usize)> {
        self.blocked.iter().map(|(host, times)| (host.clone(), *times)).collect()
    }

    /// The newest entries that fit in `max` characters, oldest first, one a line.
    pub(super) fn newest(&self, max: usize) -> String {
        lines(self.entries.iter(), max)
    }

    /// The newest `count` errors, the same way.
    pub(super) fn newest_errors(&self, count: usize) -> String {
        let errors: Vec<&Entry> = self.entries.iter().filter(|e| e.level.is_error()).collect();
        lines(errors[errors.len().saturating_sub(count)..].iter().copied(), usize::MAX)
    }
}

fn lines<'a>(entries: impl DoubleEndedIterator<Item = &'a Entry>, max: usize) -> String {
    let mut left = max;
    let mut lines: Vec<String> = Vec::new();
    for e in entries.rev() {
        let line = format!("{}: {}", e.level.word(), e.text);
        let length = line.chars().count() + 1;
        if length > left {
            break;
        }
        left -= length;
        lines.push(line);
    }
    lines.reverse();
    lines.join("\n")
}

/// A value the page gave to its console, as a person would see it there.
fn in_words(arg: &Value) -> String {
    match &arg["value"] {
        Value::String(s) => return s.clone(),
        Value::Null => {}
        other => return other.to_string(),
    }
    if let Some(special) = arg["unserializableValue"].as_str() {
        return special.to_string();
    }
    if let Some(inside) = arg["preview"]["properties"].as_array().filter(|p| !p.is_empty()) {
        let each = |p: &Value| format!("{}: {}", p["name"].as_str().unwrap_or("?"), p["value"].as_str().unwrap_or("…"));
        return format!("{{{}}}", inside.iter().map(each).collect::<Vec<_>>().join(", "));
    }
    let kind = if arg["subtype"] == "null" { Some("null") } else { arg["type"].as_str() };
    arg["description"].as_str().or(kind).unwrap_or_default().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn said(log: &ConsoleLog) -> Vec<(Level, &str)> {
        log.entries().map(|e| (e.level, e.text.as_str())).collect()
    }

    #[test]
    fn the_browsers_events_become_lines() {
        let mut log = ConsoleLog::default();
        log.cdp("Runtime.consoleAPICalled", &json!({ "type": "log", "args": [{ "type": "string", "value": "count" }, { "type": "number", "value": 3 }, { "type": "undefined" }] }));
        log.cdp("Runtime.consoleAPICalled", &json!({ "type": "error", "args": [{ "type": "object", "description": "Error: no\n    at a.js:1" }] }));
        log.cdp("Runtime.consoleAPICalled", &json!({ "type": "warning", "args": [{ "type": "object", "description": "Object", "preview": { "properties": [{ "name": "a", "value": "1" }] } }] }));
        log.cdp("Runtime.exceptionThrown", &json!({ "exceptionDetails": { "text": "Uncaught", "exception": { "description": "TypeError: x is undefined" } } }));
        log.cdp("Log.entryAdded", &json!({ "entry": { "level": "error", "text": "404 (Not Found)", "url": "http://localhost:3000/a.png" } }));
        log.cdp("Page.loadEventFired", &json!({}));
        log.dialog("alert", "Hello");
        assert_eq!(
            said(&log),
            [
                (Level::Info, "count 3 undefined"),
                (Level::Error, "Error: no at a.js:1"),
                (Level::Warning, "{a: 1}"),
                (Level::Exception, "TypeError: x is undefined"),
                (Level::Error, "404 (Not Found) (http://localhost:3000/a.png)"),
                (Level::Dialog, "alert: Hello (closed without an answer)"),
            ]
        );
        assert_eq!(log.errors(), 3);
        log.clear();
        assert_eq!((log.errors(), log.entries().count(), log.blocked().len()), (0, 0, 0));
    }

    #[test]
    fn a_key_is_hidden_before_the_line_is_cut() {
        for before in 470..500 {
            let mut log = ConsoleLog::default();
            log.note(Level::Info, &format!("{} sk-abcdefghijklmnop1234567890", "x".repeat(before)));
            let text = &log.entries().next().unwrap().text;
            assert!(!text.contains("sk-") && text.chars().count() <= MAX_TEXT, "{before}: {text}");
        }
    }

    #[test]
    fn only_the_newest_hundred_stay_but_every_error_counts() {
        let mut log = ConsoleLog::default();
        for n in 0..150 {
            log.note(Level::Error, &format!("e{n}"));
        }
        assert_eq!((log.entries().count(), log.errors()), (MAX_ENTRIES, 150));
        assert_eq!(log.entries().next().unwrap().text, "e50");
        assert_eq!(log.newest_errors(2), "error: e148\nerror: e149");
        assert_eq!(log.newest(25), "error: e148\nerror: e149", "whole lines, the newest");
    }

    #[test]
    fn blocked_hosts_are_counted_up_to_a_number_of_them() {
        let mut log = ConsoleLog::default();
        for n in 0..100 {
            log.block(&format!("h{n:02}.example"));
        }
        log.block("H00.example\n");
        log.block("h99.example");
        log.block("\u{202e} ()");
        assert_eq!(log.blocked().len(), MAX_HOSTS);
        assert_eq!(log.blocked()[0], ("h00.example".to_string(), 2));
    }

    #[test]
    fn what_waits_to_be_taken_over_has_an_end() {
        let mut waiting = Waiting::default();
        for n in 0..300 {
            waiting.dialog("alert", &n.to_string());
            waiting.blocked("a.example");
        }
        waiting.event("Runtime.exceptionThrown", &"x".repeat(MAX_EVENT + 1));
        let events = waiting.drain_console();
        assert_eq!((events.len(), waiting.drain_blocked().len()), (MAX_WAITING, MAX_WAITING));
        let mut log = ConsoleLog::default();
        log.take_in(events.last().unwrap());
        assert_eq!(said(&log), [(Level::Exception, "(too long to show)")]);
        assert!(waiting.drain_console().is_empty());
    }
}
