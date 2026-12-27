//! What a phone may do: send a session a message, answer what it asks, stop it, start a new one, clean a worktree or bring
//! its work in. Only a phone that the PC gave that right ([`Level::Full`]), only over the encrypted connection, and only in a
//! project it sees.

use super::http::Request;
use super::store::{Caller, Level};
use crate::model::Provider;
use crate::runner::AskReply;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Acts of one phone in [`WINDOW`]: more than a person sends.
const MAX_ACTS: usize = 30;
/// New sessions of one phone in [`WINDOW`]: each starts a program, and can make a copy of the project.
const MAX_NEW: usize = 5;
const WINDOW: Duration = Duration::from_secs(60);
/// Answers kept for each phone, for when it asks again because the first answer got lost on the way: what it can send in
/// two minutes.
const KEPT: usize = 2 * MAX_ACTS;
const MAX_TEXT: usize = 4_000;
const MAX_ANSWERS: usize = 8;
/// The longest session id, project name, branch, model or effort that is looked at.
const MAX_NAME: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    Say(String),
    Answer { ask: String, reply: AskReply },
    Stop,
    CleanWorktree { branch: String },
}

/// What became of it: a word for the person where there is one, or the status and why not.
pub type Done = Result<Option<String>, (u16, String)>;

/// The same for what is answered with more than a word.
pub type DoneWith = Result<Value, (u16, String)>;

/// A conversation that a phone wants to begin. What it may not choose is not in here: whatever else the request says, the
/// run asks before it acts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewSession {
    pub provider: Provider,
    /// `None`: what the program itself takes.
    pub model: Option<String>,
    pub effort: Option<String>,
    pub prompt: String,
    /// In a copy of its own instead of the project's folder.
    pub worktree: bool,
}

/// Work that a phone wants in the main branch, and the two commits it was shown: nothing else is brought in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Landable {
    pub branch: String,
    pub head: String,
    pub base_head: String,
}

pub(super) fn is_act(path: &str) -> bool {
    matches!(path, "/say" | "/answer" | "/stop" | "/worktree/clean" | "/worktree/land" | "/session/new")
}

/// When each phone did something in the last [`WINDOW`].
#[derive(Default)]
struct Pace(Mutex<HashMap<String, VecDeque<Instant>>>);

impl Pace {
    /// Counts one more. `None`: there were `max` already.
    fn count(&self, key: &str, max: usize) -> Option<Instant> {
        let mut recent = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        recent.retain(|_, times| {
            times.retain(|t| t.elapsed() < WINDOW);
            !times.is_empty()
        });
        let times = recent.entry(key.to_string()).or_default();
        let now = Instant::now();
        (times.len() < max).then(|| {
            times.push_back(now);
            now
        })
    }

    /// The one counted at `at` came to nothing.
    fn take_back(&self, key: &str, at: Instant) {
        let mut recent = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(times) = recent.get_mut(key) {
            times.iter().position(|t| *t == at).map(|n| times.remove(n));
        }
    }
}

/// An act that was sent. One mark stands for one act at one address: the same mark elsewhere is another act.
struct Sent {
    key: String,
    path: String,
    mark: String,
    /// `None` while it is still on its way.
    answer: Option<(u16, Value)>,
}

impl Sent {
    fn is(&self, key: &str, path: &str, mark: &str) -> bool {
        self.key == key && self.path == path && self.mark == mark
    }
}

#[derive(Default)]
pub(super) struct Acts {
    recent: Pace,
    begun: Pace,
    kept: Mutex<VecDeque<Sent>>,
}

fn no(code: u16, why: &str) -> (u16, Value) {
    (code, json!({ "error": why }))
}

/// Why this caller may do nothing by this request; `None` when it may.
pub(super) fn refused(caller: &Caller, req: &Request) -> Option<(u16, Value)> {
    if !req.encrypted {
        return Some(no(403, "only over the encrypted connection"));
    }
    (caller.level != Level::Full).then(|| no(403, "This phone may only watch. That is set on the PC, in Settings, Phones."))
}

fn body_of(req: &Request) -> Value {
    serde_json::from_str(&req.body).unwrap_or(Value::Null)
}

fn text_in<'a>(body: &'a Value, key: &str, max: usize) -> Option<&'a str> {
    body[key].as_str().map(str::trim).filter(|t| !t.is_empty() && t.chars().count() <= max)
}

impl Acts {
    /// `carry_out` is given the session's id and the act, once for each mark.
    pub(super) fn take(&self, caller: &Caller, req: &Request, carry_out: impl FnOnce(&str, Act) -> Done) -> (u16, Value) {
        let read = |body: &Value| read_act(&req.path, body).ok_or_else(|| no(400, "This cannot be sent."));
        self.take_json(caller, req, read, |id, act| carry_out(id, act).map(|note| json!({"done": true, "note": note})))
    }

    /// The same for what has an answer of its own, which is kept and given again as it was.
    pub(super) fn take_json<T>(
        &self,
        caller: &Caller,
        req: &Request,
        read: impl FnOnce(&Value) -> Result<T, (u16, Value)>,
        carry_out: impl FnOnce(&str, T) -> DoneWith,
    ) -> (u16, Value) {
        if let Some(refused) = refused(caller, req) {
            return refused;
        }
        let body = body_of(req);
        let (Some(id), Some(mark)) = (text_in(&body, "id", MAX_NAME), text_in(&body, "mark", 64)) else {
            return no(400, "which session, and which act");
        };
        let wanted = match read(&body) {
            Ok(wanted) => wanted,
            Err(refused) => return refused,
        };
        let (key, path) = (caller.key.as_str(), req.path.as_str());
        if let Some(said) = self.said_before(key, path, mark) {
            return said.unwrap_or_else(|| no(409, "This is being sent already."));
        }
        let answer = self.carry_out_in_time(key, path, || carry_out(id, wanted));
        // What the PC could not do now, it may do when it is asked again.
        let is_final = answer.0 != 429 && answer.0 < 500;
        self.keep(key, path, mark, is_final.then(|| answer.clone()));
        answer
    }

    /// Carries it out unless this phone does too much.
    fn carry_out_in_time(&self, key: &str, path: &str, carry_out: impl FnOnce() -> DoneWith) -> (u16, Value) {
        if self.recent.count(key, MAX_ACTS).is_none() {
            return no(429, "Too much at once. Try again in a minute.");
        }
        let begins = path == "/session/new";
        let counted = if begins { self.begun.count(key, MAX_NEW) } else { None };
        if begins && counted.is_none() {
            return no(429, "Too many new sessions at once. Try again in a minute.");
        }
        match carry_out() {
            Ok(answer) => (200, answer),
            Err((code, why)) => {
                // Refused before anything was started.
                if let Some(at) = counted.filter(|_| matches!(code, 400 | 404 | 429)) {
                    self.begun.take_back(key, at);
                }
                no(code, &why)
            }
        }
    }

    /// `Some(None)` while the first of them is still on its way. Remembers the mark otherwise.
    fn said_before(&self, key: &str, path: &str, mark: &str) -> Option<Option<(u16, Value)>> {
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(sent) = kept.iter().find(|s| s.is(key, path, mark)) {
            return Some(sent.answer.clone());
        }
        kept.push_back(Sent { key: key.to_string(), path: path.to_string(), mark: mark.to_string(), answer: None });
        if kept.iter().filter(|s| s.key == key).count() > KEPT {
            let oldest = kept.iter().position(|s| s.key == key);
            oldest.map(|at| kept.remove(at));
        }
        None
    }

    /// Without an answer the mark is free again.
    fn keep(&self, key: &str, path: &str, mark: &str, answer: Option<(u16, Value)>) {
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        match kept.iter().position(|s| s.is(key, path, mark)) {
            Some(at) if answer.is_some() => kept[at].answer = answer,
            Some(at) => drop(kept.remove(at)),
            None => {}
        }
    }
}

/// What a person wrote, without what cannot be seen.
fn words(v: &Value) -> Option<String> {
    let text: String = v.as_str()?.chars().filter(|c| *c == '\n' || !super::store::is_unsafe_char(*c)).collect();
    let text = text.trim().to_string();
    (!text.is_empty() && text.chars().count() <= MAX_TEXT).then_some(text)
}

fn branch_in(body: &Value) -> Option<String> {
    let branch = body["branch"].as_str().map(str::trim)?;
    (!branch.is_empty() && branch.len() <= MAX_NAME && !branch.chars().any(char::is_control)).then(|| branch.to_string())
}

/// Said of any other assistant than those of [`asks_from_afar`].
pub(super) const NOT_FROM_A_PHONE: &str = "From a phone, only Claude and Antigravity can begin for now.";

/// Whether this assistant asks before it acts when nobody sits at the PC.
pub(super) fn asks_from_afar(provider: Provider) -> bool {
    matches!(provider, Provider::Anthropic | Provider::Google)
}

/// What `POST /session/new` asks for. Whether this PC has that model is looked at later.
pub(super) fn read_new_session(body: &Value) -> Result<NewSession, (u16, Value)> {
    let odd = || no(400, "This cannot be sent.");
    let choice = |key: &str| match &body[key] {
        Value::Null => Ok(None),
        Value::String(s) if s.len() <= MAX_NAME => Ok(Some(s.clone()).filter(|s| !s.is_empty())),
        _ => Err(odd()),
    };
    // These two ask before they act when nobody sits at the PC.
    let provider = match choice("provider")? {
        None => Provider::Anthropic,
        Some(name) => Provider::from_db_text(&name)
            .filter(|p| asks_from_afar(*p))
            .ok_or_else(|| no(409, NOT_FROM_A_PHONE))?,
    };
    let worktree = match &body["worktree"] {
        Value::Null => false,
        Value::Bool(own) => *own,
        _ => return Err(odd()),
    };
    let prompt = words(&body["prompt"]).ok_or_else(odd)?;
    Ok(NewSession { provider, model: choice("model")?, effort: choice("effort")?, prompt, worktree })
}

/// What `POST /worktree/land` asks for. Without the commits the phone was shown it is not even looked at.
pub(super) fn read_landable(body: &Value) -> Result<Landable, (u16, Value)> {
    let commit = |key: &str| {
        let id = body[key].as_str().filter(|id| matches!(id.len(), 40 | 64) && id.bytes().all(|b| b.is_ascii_hexdigit()))?;
        Some(id.to_ascii_lowercase())
    };
    match (branch_in(body), commit("expected_head"), commit("expected_base_head")) {
        (Some(branch), Some(head), Some(base_head)) => Ok(Landable { branch, head, base_head }),
        _ => Err(no(400, "which branch, and which two commits you looked at")),
    }
}

/// The project and the branch that `POST /worktree/plan` asks about. It changes nothing, so it needs no mark.
pub(super) fn read_plan(req: &Request) -> Result<(String, String), (u16, Value)> {
    let body = body_of(req);
    let project = text_in(&body, "id", MAX_NAME).map(str::to_string);
    project.zip(branch_in(&body)).ok_or_else(|| no(400, "which project, and which branch"))
}

fn read_act(path: &str, body: &Value) -> Option<Act> {
    match path {
        "/say" => words(&body["text"]).map(Act::Say),
        "/stop" => Some(Act::Stop),
        "/worktree/clean" => branch_in(body).map(|branch| Act::CleanWorktree { branch }),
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
