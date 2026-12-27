//! What a phone may do to a session: send it a message, answer what it asks, stop it. Only a phone that the PC gave that
//! right ([`Level::Full`]), only over the encrypted connection, and only in a project it sees.

use super::http::Request;
use super::store::{Caller, Level};
use crate::runner::AskReply;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Acts of one phone in [`WINDOW`]: more than a person sends.
const MAX_ACTS: usize = 30;
const WINDOW: Duration = Duration::from_secs(60);
/// Answers kept for each phone, for when it asks again because the first answer got lost on the way: what it can send in
/// two minutes.
const KEPT: usize = 2 * MAX_ACTS;
const MAX_TEXT: usize = 4_000;
const MAX_ANSWERS: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    Say(String),
    Answer { ask: String, reply: AskReply },
    Stop,
    CleanWorktree { branch: String },
}

/// What became of it: a word for the person where there is one, or the status and why not.
pub type Done = Result<Option<String>, (u16, String)>;

pub(super) fn is_act(path: &str) -> bool {
    matches!(path, "/say" | "/answer" | "/stop" | "/worktree/clean")
}

#[derive(Default)]
pub(super) struct Acts {
    recent: Mutex<HashMap<String, VecDeque<Instant>>>,
    /// The phone, its own mark for the act, and the answer once there is one.
    kept: Mutex<VecDeque<(String, String, Option<(u16, Value)>)>>,
}

fn no(code: u16, why: &str) -> (u16, Value) {
    (code, json!({ "error": why }))
}

impl Acts {
    /// `carry_out` is given the session's id and the act, once for each mark.
    pub(super) fn take(&self, caller: &Caller, req: &Request, carry_out: impl FnOnce(&str, Act) -> Done) -> (u16, Value) {
        if !req.encrypted {
            return no(403, "only over the encrypted connection");
        }
        if caller.level != Level::Full {
            return no(403, "This phone may only watch. That is set on the PC, in Settings, Phones.");
        }
        let body: Value = serde_json::from_str(&req.body).unwrap_or(Value::Null);
        let text = |key: &str, max: usize| body[key].as_str().map(str::trim).filter(|t| !t.is_empty() && t.chars().count() <= max);
        let (Some(id), Some(mark)) = (text("id", 200), text("mark", 64)) else { return no(400, "which session, and which act") };
        let Some(act) = read_act(&req.path, &body) else { return no(400, "This cannot be sent.") };
        if let Some(said) = self.said_before(&caller.key, mark) {
            return said.unwrap_or_else(|| no(409, "This is being sent already."));
        }
        if self.is_too_much(&caller.key) {
            self.keep(&caller.key, mark, None);
            return no(429, "Too much at once. Try again in a minute.");
        }
        let answer = match carry_out(id, act) {
            Ok(note) => (200, json!({"done": true, "note": note})),
            Err((code, why)) => no(code, &why),
        };
        self.keep(&caller.key, mark, Some(answer.clone()));
        answer
    }

    /// `Some(None)` while the first of them is still on its way. Remembers the mark otherwise.
    fn said_before(&self, key: &str, mark: &str) -> Option<Option<(u16, Value)>> {
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, _, answer)) = kept.iter().find(|(k, m, _)| k == key && m == mark) {
            return Some(answer.clone());
        }
        kept.push_back((key.to_string(), mark.to_string(), None));
        if kept.iter().filter(|(k, ..)| k == key).count() > KEPT {
            let oldest = kept.iter().position(|(k, ..)| k == key);
            oldest.map(|at| kept.remove(at));
        }
        None
    }

    /// Without an answer the mark is free again.
    fn keep(&self, key: &str, mark: &str, answer: Option<(u16, Value)>) {
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        match kept.iter().position(|(k, m, _)| k == key && m == mark) {
            Some(at) if answer.is_some() => kept[at].2 = answer,
            Some(at) => drop(kept.remove(at)),
            None => {}
        }
    }

    fn is_too_much(&self, key: &str) -> bool {
        let mut recent = self.recent.lock().unwrap_or_else(PoisonError::into_inner);
        recent.retain(|_, times| {
            times.retain(|t| t.elapsed() < WINDOW);
            !times.is_empty()
        });
        let times = recent.entry(key.to_string()).or_default();
        let too_much = times.len() >= MAX_ACTS;
        if !too_much {
            times.push_back(Instant::now());
        }
        too_much
    }
}

fn read_act(path: &str, body: &Value) -> Option<Act> {
    let words = |v: &Value| {
        let text: String = v.as_str()?.chars().filter(|c| *c == '\n' || !super::store::is_unsafe_char(*c)).collect();
        let text = text.trim().to_string();
        (!text.is_empty() && text.chars().count() <= MAX_TEXT).then_some(text)
    };
    match path {
        "/say" => words(&body["text"]).map(Act::Say),
        "/stop" => Some(Act::Stop),
        "/worktree/clean" => body["branch"]
            .as_str()
            .map(str::trim)
            .filter(|b| !b.is_empty() && b.len() <= 200 && !b.chars().any(char::is_control))
            .map(|b| Act::CleanWorktree { branch: b.to_string() }),
        _ => {
            let ask = body["ask"].as_str().filter(|a| !a.is_empty() && a.len() <= 200)?.to_string();
            let reply = match body["reply"].as_str()? {
                "allow" => AskReply::Allow,
                "deny" => AskReply::Deny(words(&body["text"]).unwrap_or_default()),
                "answers" => {
                    let all = body["answers"].as_array().filter(|a| !a.is_empty() && a.len() <= MAX_ANSWERS)?;
                    AskReply::Answers(all.iter().map(words).collect::<Option<_>>()?)
                }
                _ => return None,
            };
            Some(Act::Answer { ask, reply })
        }
    }
}
