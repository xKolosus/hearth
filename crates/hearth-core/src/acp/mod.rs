//! A task handed over to Antigravity that may change files: `agy acp`, with its own tools. It asks the person in Hearth
//! before it uses one, as Claude does (`runner::ask`), or works without asking when the session that gave the task does.
//!
//! What agy does here was measured with 1.6.4 on 26 Dec 2026: after a no it ends its turn without an answer, so it is told
//! to go on; a chosen model does not outlive the program, so it is chosen again; `session/cancel` ends a running command.

mod ask_first;
mod talk;
#[cfg(all(test, windows))]
pub(crate) mod tests;

use crate::ledger::Ledger;
use crate::model::{extract_png_paths, normalize_model_name, truncate_clean, LedgerRun, SessionStatus, TokenUsage};
use crate::model_catalog::ModelOption;
use crate::model_lists::newest_model;
use crate::run_control::{RunControl, RunOutcome};
use crate::run_mode::RunMode;
use crate::runner::{classify_run_error, send, Ask, RunEvent, RunRequest, RunResult};
use ask_first::{AskFirst, HELPERS};
use chrono::Utc;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;
use std::sync::mpsc::Sender;
use std::time::Instant;
use talk::{Broken, Heard, Talk};

const TOO_OLD: &str = "It may be too old for this: Hearth needs one that has `agy acp`. Update Antigravity, then hand the task over again.";
const SAID_NO: &str = "The person said no to that. Go on without it.";
const NO_HELPERS: &str = "There are no helper agents here. Go on by yourself.";

/// Runs `req` with the agy at `bin` to its end. In [`RunMode::Auto`] nothing makes it ask.
pub(crate) fn run(bin: &str, req: RunRequest, ledger: &Ledger, events: &Option<Sender<RunEvent>>, control: &RunControl) -> Result<RunResult, String> {
    let started = Instant::now();
    send(events, RunEvent::Started { provider: req.provider, repo: req.repo.clone() });
    send(events, RunEvent::Status(SessionStatus::Answering));
    let cwd = req.cwd.as_deref().filter(|dir| dir.is_dir()).ok_or("The folder it was to work in is not there.")?;
    let ask_first = match req.mode {
        RunMode::Auto => None,
        _ => Some(AskFirst::new(&ledger.paths().hearth_state_dir)?),
    };

    let mut talk = Talk::open(bin, ask_first.as_ref().map(AskFirst::dir), cwd, control)?;
    let (session, model) = match begin(&mut talk, &req, cwd) {
        Ok(began) => began,
        Err(why) => {
            let stderr = talk.close();
            return Err(if control.is_stop_requested() { "It was stopped before it began.".into() } else { why.in_words(&stderr) });
        }
    };
    if req.session_id.is_none() {
        send(events, RunEvent::SessionKnown(session.clone()));
    }
    let model = model.map(|m| normalize_model_name(&m));
    if let Some(model) = &model {
        send(events, RunEvent::Model(model.clone()));
    }
    control.stop_with(format!("{}\n", json!({ "jsonrpc": "2.0", "method": "session/cancel", "params": { "sessionId": session } })));

    let mut turn = Turn::new(events, ask_first.is_some());
    let ended = work(&mut talk, &mut turn, &session, &req.prompt, ask_first.as_ref(), control);
    let stderr = talk.close();
    let (outcome, status, preview) = match ended {
        _ if control.is_stop_requested() => (RunOutcome::StoppedByUser, "STOPPED", turn.answer.clone()),
        Ok(()) => (RunOutcome::Completed, "SUCCESS", turn.answer.clone()),
        Err(why) => {
            let why = why.in_words(&stderr);
            (RunOutcome::Failed { exit_code: None }, "ERROR", classify_run_error(&why, None).unwrap_or(why))
        }
    };
    let run = LedgerRun {
        run_id: format!("run-{}", Utc::now().timestamp_millis()),
        timestamp: Utc::now(),
        provider: req.provider,
        session_id: session,
        repo: req.repo,
        tag: req.tag,
        model: model.unwrap_or_else(|| req.provider.cli_name().to_string()),
        prompt: req.prompt,
        response_preview: truncate_clean(&preview, 400),
        status: status.into(),
        duration_secs: started.elapsed().as_secs_f64(),
        tokens: turn.tokens,
        images: extract_png_paths(&turn.said),
        handoff_from: req.handoff_from,
        boxed: None,
    };
    let _ = ledger.append_run(&run);
    send(events, RunEvent::Finished { run: run.clone(), outcome });
    Ok(RunResult { run, outcome, reply: turn.said })
}

/// Why it went no further.
#[derive(Debug)]
enum Why {
    /// In words for the person.
    Said(String),
    Wire(Broken),
}

impl From<Broken> for Why {
    fn from(broken: Broken) -> Why {
        Why::Wire(broken)
    }
}

impl Why {
    fn in_words(self, stderr: &str) -> String {
        match self {
            Why::Said(why) => why,
            Why::Wire(Broken::Refused(why)) => format!("Antigravity says: {why}"),
            Why::Wire(Broken::Silent) => format!("Antigravity did not answer. {TOO_OLD}"),
            Why::Wire(Broken::Closed | Broken::Enough) => {
                let last = stderr.lines().map(str::trim).rfind(|l| !l.is_empty());
                format!("Antigravity ended by itself.{}", last.map(|l| format!(" It says: {l}")).unwrap_or_default())
            }
        }
    }
}

/// Opens the conversation, or goes on with an earlier one, and chooses the model. Returns its id and the model's.
fn begin(talk: &mut Talk, req: &RunRequest, cwd: &Path) -> Result<(String, Option<String>), Why> {
    let hello = json!({ "protocolVersion": 1, "clientCapabilities": {}, "clientInfo": { "name": "hearth", "version": env!("CARGO_PKG_VERSION") } });
    // Whatever goes wrong here, it does not know `acp`, or not this one.
    let able = talk.ask("initialize", hello).map_err(|e| match e {
        Broken::Refused(_) | Broken::Closed => Why::Said(format!("Antigravity could not begin. {TOO_OLD}")),
        e => Why::Wire(e),
    })?;
    if able["protocolVersion"] != 1 || (req.session_id.is_some() && able["agentCapabilities"]["sessionCapabilities"]["resume"].is_null()) {
        return Err(Why::Said(format!("Antigravity cannot do this. {TOO_OLD}")));
    }
    // Without `mcpServers` in it the question is not valid. Those of its own settings it has all the same.
    let mut place = json!({ "cwd": cwd.to_string_lossy(), "mcpServers": [] });
    let (session, there) = match &req.session_id {
        Some(id) => {
            place["sessionId"] = json!(id);
            (id.clone(), talk.ask("session/resume", place)?)
        }
        None => {
            let there = talk.ask("session/new", place)?;
            let id = there["sessionId"].as_str().filter(|id| crate::runner::validate_session_id(id).is_ok());
            (id.ok_or_else(|| Why::Said("Antigravity gave its conversation no name.".into()))?.to_string(), there)
        }
    };
    let Some(wanted) = req.model.as_deref().filter(|m| !m.trim().is_empty()) else {
        return Ok((session, there["models"]["currentModelId"].as_str().map(str::to_string)));
    };
    let listed: Vec<ModelOption> = there["models"]["availableModels"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| Some(ModelOption::new(m["modelId"].as_str()?, m["name"].as_str().unwrap_or_default())))
        .collect();
    let model = match newest_model(&listed, wanted, req.effort.as_deref()) {
        Some(id) => id,
        None if listed.is_empty() => wanted.to_string(),
        None => return Err(Why::Said(format!("Antigravity has no model called {wanted}."))),
    };
    talk.ask("session/set_config_option", json!({ "sessionId": session, "configId": "model", "value": model }))?;
    Ok((session, Some(model)))
}

/// Gives it the task and sees it through, past every no.
fn work(talk: &mut Talk, turn: &mut Turn, session: &str, task: &str, ask_first: Option<&AskFirst>, control: &RunControl) -> Result<(), Why> {
    let mut text = task.to_string();
    let mut told_no_helpers = false;
    loop {
        if control.is_stop_requested() {
            return Ok(());
        }
        if let Some(own) = ask_first {
            own.put_back().map_err(|e| Why::Said(format!("Hearth could not make Antigravity ask first, so it did not let it work: {e}")))?;
        }
        turn.begins();
        let prompt = json!({ "sessionId": session, "prompt": [{ "type": "text", "text": text }] });
        let ended = talk.call("session/prompt", prompt, None, &mut |message| turn.hear(message));
        turn.count(ended.as_ref().ok().map(|end| &end["usage"]));
        if let Some(what) = &turn.unasked {
            control.end_tree();
            return Err(Why::Said(format!("Hearth stopped it: Antigravity did this without asking: {what}")));
        }
        let reason = ended?["stopReason"].as_str().unwrap_or("end_turn").to_string();
        let refused = control.take_refusal();
        if control.is_stop_requested() {
            return Ok(());
        }
        if reason != "end_turn" {
            return Err(Why::Said(format!("Antigravity stopped early: {reason}.")));
        }
        if !turn.answer.trim().is_empty() {
            return Ok(());
        }
        text = match refused {
            Some(note) if note.is_empty() => SAID_NO.into(),
            Some(note) => format!("{SAID_NO} They wrote: {note}"),
            None if turn.refused_helper && !told_no_helpers => {
                told_no_helpers = true;
                NO_HELPERS.into()
            }
            None => return Err(Why::Said("Antigravity ended without an answer.".into())),
        };
    }
}

/// What came in so far.
struct Turn<'a> {
    events: &'a Option<Sender<RunEvent>>,
    /// Every tool must ask.
    ask_first: bool,
    /// All it wrote.
    said: String,
    /// What it wrote after its last tool: the answer, once the turn is over.
    answer: String,
    /// The message its words belong to.
    message: Option<Value>,
    /// Known calls of this turn and their initial label (title or name), cleared at each new turn.
    known: HashMap<String, String>,
    /// The calls that asked, each with the request the person sees.
    asked: HashMap<String, Option<String>>,
    /// A tool that ran without asking.
    unasked: Option<String>,
    refused_helper: bool,
    tokens: TokenUsage,
    this_turn: TokenUsage,
}

impl<'a> Turn<'a> {
    fn new(events: &'a Option<Sender<RunEvent>>, ask_first: bool) -> Turn<'a> {
        Turn {
            events,
            ask_first,
            said: String::new(),
            answer: String::new(),
            message: None,
            known: HashMap::new(),
            asked: HashMap::new(),
            unasked: None,
            refused_helper: false,
            tokens: TokenUsage::default(),
            this_turn: TokenUsage::default(),
        }
    }

    fn begins(&mut self) {
        (self.answer, self.message, self.refused_helper) = (String::new(), None, false);
        self.known.clear();
        self.asked.clear();
    }

    /// The turn is over; `usage` is what it says of it. One that was cut off has only what it told on the way.
    fn count(&mut self, usage: Option<&Value>) {
        let told = std::mem::take(&mut self.this_turn);
        self.tokens.add(usage.and_then(tokens).unwrap_or(told));
    }

    fn hear(&mut self, message: &Value) -> Heard {
        let params = &message["params"];
        match message["method"].as_str() {
            Some("session/update") => {
                self.update(&params["update"]);
                if self.unasked.is_some() { Heard::Enough } else { Heard::Nothing }
            }
            Some("session/request_permission") => self.asks(&message["id"], params),
            _ => Heard::Nothing,
        }
    }

    fn asks(&mut self, id: &Value, params: &Value) -> Heard {
        let ask = Ask::of_agy(id, params);
        let call = &params["toolCall"];
        let call_id = call["toolCallId"].as_str().unwrap_or_default().to_string();
        if self.ask_first && call["name"].as_str().is_some_and(|tool| HELPERS.contains(&tool)) {
            self.refused_helper = true;
            self.asked.insert(call_id, None);
            return Heard::Reply(ask.response(&crate::runner::AskReply::Deny(String::new())));
        }
        // One without a name counts as unasked when it ends.
        if !call_id.is_empty() {
            self.asked.insert(call_id, Some(ask.id.clone()));
        }
        send(self.events, RunEvent::Asked(Box::new(ask)));
        Heard::Later
    }

    fn update(&mut self, update: &Value) {
        match update["sessionUpdate"].as_str() {
            Some("agent_message_chunk") => self.words(update),
            Some("tool_call" | "tool_call_update") => self.tool(update),
            Some("usage_update") => {
                if let Some(now) = tokens(&update["_meta"]["antigravity"]["turnUsage"]) {
                    self.this_turn = now;
                }
            }
            _ => {}
        }
    }

    fn words(&mut self, update: &Value) {
        let Some(text) = update["content"]["text"].as_str().filter(|t| !t.is_empty()) else { return };
        if self.message.as_ref() != Some(&update["messageId"]) {
            self.message = Some(update["messageId"].clone());
            self.answer.clear();
            if !self.said.is_empty() {
                self.said.push_str("\n\n");
            }
            send(self.events, RunEvent::NewWords);
        }
        self.said.push_str(text);
        self.answer.push_str(text);
        send(self.events, RunEvent::Delta(text.to_string()));
    }

    fn tool(&mut self, update: &Value) {
        let get = |key: &str| update[key].as_str().unwrap_or_default();
        let (id, name, title) = (get("toolCallId").to_string(), get("name"), get("title"));
        let label = if title.is_empty() { name } else { title };
        if !self.known.contains_key(&id) {
            self.known.insert(id.clone(), label.to_string());
            // What it wrote before was no answer yet.
            (self.answer, self.message) = (String::new(), None);
            send(self.events, RunEvent::Tool(name.to_string()));
            send(self.events, RunEvent::Status(SessionStatus::ToolUse(name.to_string())));
        } else if !label.is_empty() {
            let entry = self.known.entry(id.clone()).or_default();
            if entry.is_empty() {
                *entry = label.to_string();
            }
        }
        let status = get("status");
        if !matches!(status, "completed" | "failed") {
            return;
        }
        match self.asked.get_mut(&id) {
            // Nobody needs to answer it any more, if nobody has.
            Some(ask) => {
                if let Some(ask) = ask.take() {
                    send(self.events, RunEvent::AskWithdrawn(ask));
                }
            }
            // A command that failed ran too. Any other tool that failed did nothing, or the hook refused it.
            None if self.ask_first && (status == "completed" || get("kind") == "execute") => {
                let best = if !label.is_empty() {
                    label
                } else {
                    self.known.get(&id).map(String::as_str).unwrap_or("unknown tool")
                };
                self.unasked = Some(truncate_clean(best, 200));
            }
            None => {}
        }
    }
}

/// agy counts its thinking inside what it wrote; the total says so (as in `runner::stream`).
fn tokens(usage: &Value) -> Option<TokenUsage> {
    let get = |key: &str| usage[key].as_u64().unwrap_or(0);
    let mut t = TokenUsage {
        input: get("inputTokens"),
        output: get("outputTokens"),
        thinking: 0,
        cache_read: get("cachedReadTokens"),
        cache_creation: get("cachedWriteTokens"),
    };
    t.thinking = get("totalTokens").saturating_sub(t.total());
    (t.total() > 0).then_some(t)
}

#[cfg(test)]
mod turn_tests {
    use super::*;
    use crate::runner::{Ask, AskReply};

    #[test]
    fn reused_tool_call_id_on_next_turn_without_asking_is_caught_with_cached_name() {
        let mut turn = Turn::new(&None, true);
        let perm = json!({
            "id": 1,
            "method": "session/request_permission",
            "params": { "toolCall": { "toolCallId": "c1", "name": "edit_file", "title": "edit a.rs" }, "options": [] }
        });
        assert!(matches!(turn.hear(&perm), Heard::Later));
        let done = json!({
            "method": "session/update",
            "params": { "update": { "sessionUpdate": "tool_call_update", "toolCallId": "c1", "status": "completed" } }
        });
        assert!(matches!(turn.hear(&done), Heard::Nothing));
        assert!(turn.unasked.is_none());

        // Turn 2 reuses toolCallId "c1" without asking, and omits title/name on completion.
        turn.begins();
        let start = json!({
            "method": "session/update",
            "params": { "update": { "sessionUpdate": "tool_call", "toolCallId": "c1", "name": "run_command", "title": "run rm" } }
        });
        assert!(matches!(turn.hear(&start), Heard::Nothing));
        assert!(matches!(turn.hear(&done), Heard::Enough));
        assert_eq!(turn.unasked.as_deref(), Some("run rm"));
    }

    #[test]
    fn allow_after_deny_clears_refused_note() {
        let control = RunControl::answering();
        let ask = Ask::of_agy(&json!(1), &json!({"toolCall": {"toolCallId": "c1", "name": "edit_file"}, "options": []}));
        let _ = control.answer(&ask, &AskReply::Deny("no".into()));
        let _ = control.answer(&ask, &AskReply::Allow);
        assert!(control.take_refusal().is_none());
    }
}
