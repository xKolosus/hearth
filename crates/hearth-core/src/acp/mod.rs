//! Antigravity at work for a person, or for an agent that gave it a task: `agy acp`, with its own tools. It asks the person
//! in Hearth before it uses one, as Claude does (`runner::ask`), or works without asking when the session that gave the
//! task does. Its program may stay for the next message (`live`).
//!
//! What agy does here was measured with 1.6.4 on 26 Dec 2026: after a no it ends its turn without an answer, so it is told
//! to go on; a chosen model does not outlive the program, so it is chosen again, while the mode a conversation was left in
//! may; `session/cancel` ends a running command. It takes no message into a turn: one waits and is the next prompt.

mod ask_first;
mod live;
mod talk;
#[cfg(all(test, windows))]
pub(crate) mod tests;

use crate::ledger::Ledger;
use crate::model::{extract_png_paths, normalize_model_name, truncate_clean, LedgerRun, SessionStatus, TokenUsage};
use crate::model_catalog::ModelOption;
use crate::model_lists::newest_model;
use crate::run_control::{RunControl, RunOutcome};
use crate::run_mode::RunMode;
use crate::runner::live_cli::Key;
use crate::runner::{classify_run_error, command_in, from_phone, is_slash_command, send, Ask, AskReply, RunEvent, RunRequest, RunResult, HAND_OVER_TAG};
use ask_first::{reads_inside, AskFirst, HELPERS};
use chrono::Utc;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::time::Instant;
use talk::{Broken, Heard, Talk};

pub(crate) use live::LiveAcp;

const TOO_OLD: &str = "It may be too old for this: Hearth needs one that has `agy acp`. Update Antigravity, then try again.";
const SAID_NO: &str = "The person said no to that. Go on without it.";
const NOT_MEANWHILE: &str = "A command cannot wait for the end of an answer, so Hearth did not send it. Send it now.";
const NO_HELPERS: &str = "There are no helper agents here. Go on by yourself.";

/// Commands of agy that start helpers, whose work nobody would be asked about ([`HELPERS`]).
const HELPER_COMMANDS: [&str; 4] = ["browser", "teamwork", "boost", "schedule"];

/// Runs `req` with the agy at `bin` to its end. In [`RunMode::Auto`] nothing makes it ask.
pub(crate) fn run(bin: &str, req: RunRequest, ledger: &Ledger, events: &Option<Sender<RunEvent>>, control: &RunControl) -> Result<RunResult, String> {
    let (run, outcome, reply, _) = turn(bin, req, &ledger.paths().hearth_state_dir, events, control, None, None)?;
    let _ = ledger.append_run(&run);
    send(events, RunEvent::Finished { run: run.clone(), outcome });
    Ok(RunResult { run, outcome, reply })
}

/// A program that has the conversation open, and what is known of it.
struct AtWork {
    talk: Talk,
    ask_first: Option<AskFirst>,
    session: String,
    settings: Settings,
    /// The model by the id that agy lists it under.
    model: Option<String>,
    /// The fewest processes it was seen with, from just before its first prompt on ([`live::lowered`]). Consoles are left
    /// out: one that is a moment late would look like something a turn left running. `None`: it cannot be told.
    processes: Option<u32>,
}

/// [`run`] up to its last event, which the caller sends once the run is written down. It goes on with `live` if that is
/// still as it was. With `room` the program may stay after this turn: it then comes back beside the run.
pub(crate) fn turn(
    bin: &str,
    req: RunRequest,
    state_dir: &Path,
    events: &Option<Sender<RunEvent>>,
    control: &RunControl,
    live: Option<LiveAcp>,
    room: Option<&dyn Fn() -> bool>,
) -> Result<(LedgerRun, RunOutcome, String, Option<LiveAcp>), String> {
    let started = Instant::now();
    send(events, RunEvent::Started { provider: req.provider, repo: req.repo.clone() });
    send(events, RunEvent::Status(SessionStatus::Answering));
    let cwd = req.cwd.as_deref().filter(|dir| dir.is_dir()).ok_or("The folder it was to work in is not there.")?;
    if let Some(why) = refused_command(&req.prompt, &req) {
        return Err(why);
    }
    let takes_messages = !is_hand_over(&req);
    let waited = live.and_then(|live| live.wakes(control, takes_messages));
    let is_new = waited.is_none();
    let mut at = match waited {
        Some(at) => at,
        None => start(bin, &req, cwd, state_dir, control, takes_messages)?,
    };
    if session_of(&req).is_none() {
        send(events, RunEvent::SessionKnown(at.session.clone()));
    }
    let model = at.model.as_deref().map(normalize_model_name);
    if let Some(model) = &model {
        send(events, RunEvent::Model(model.clone()));
    }
    control.stop_with(format!("{}\n", json!({ "jsonrpc": "2.0", "method": "session/cancel", "params": { "sessionId": at.session } })));

    let mut turn = Turn::new(events, control, at.ask_first.is_some(), read_unasked(&req, cwd), state_dir);
    if is_new {
        at.processes = control.active_non_console_processes();
    }
    let ended = work(&mut at, &mut turn, &req, control);
    control.takes_no_more();
    let stays = room.filter(|room| ended.is_ok() && turn.may_stay(&at.settings) && at.may_wait(control) && room());
    let session = at.session.clone();
    let (live, stderr) = match at.rests(stays.map(|_| Key::of(&req, bin)), control) {
        Ok(live) => (Some(live), String::new()),
        Err(stderr) => (None, stderr),
    };
    // A stop that came once it rested stopped nothing.
    let stopped = live.is_none() && control.is_stop_requested();
    let (outcome, status, preview) = match ended {
        _ if stopped => (RunOutcome::StoppedByUser, "STOPPED", turn.answer.clone()),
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
    Ok((run, outcome, turn.said, live))
}

fn is_hand_over(req: &RunRequest) -> bool {
    req.tag.as_deref() == Some(HAND_OVER_TAG)
}

/// The conversation to go on with.
fn session_of(req: &RunRequest) -> Option<&str> {
    req.session_id.as_deref().filter(|id| !id.trim().is_empty())
}

/// Why `text` is not given to it in this run: a command that starts helpers, and from a phone any command.
fn refused_command(text: &str, req: &RunRequest) -> Option<String> {
    let command = command_in(text)?;
    if from_phone(req) {
        return Some("From a phone, Antigravity takes no commands. Write it without the / at the start.".into());
    }
    let name: String = command.chars().take_while(|c| c.is_alphanumeric() || matches!(c, '-' | '_')).collect();
    let starts_helpers = HELPER_COMMANDS.contains(&name.to_lowercase().as_str());
    (req.mode != RunMode::Auto && starts_helpers).then(|| format!("/{name} starts helper agents, which would work without asking you. Hearth did not send it."))
}

/// The folders whose files it reads without asking in a turn like this. None for a task of another agent.
fn read_unasked(req: &RunRequest, cwd: &Path) -> Vec<PathBuf> {
    if is_hand_over(req) {
        return Vec::new();
    }
    let pasted = crate::pasted_dir();
    let named = !from_phone(req) && req.prompt.contains(&pasted.display().to_string());
    [cwd.to_path_buf()].into_iter().chain(named.then_some(pasted)).collect()
}

/// Starts a program and opens the conversation in it. What makes it ask is tried out before it runs.
fn start(bin: &str, req: &RunRequest, cwd: &Path, state_dir: &Path, control: &RunControl, takes_messages: bool) -> Result<AtWork, String> {
    let ask_first = match req.mode {
        RunMode::Auto => None,
        _ => Some(AskFirst::new(state_dir).and_then(|own| own.try_out().map(|()| own)).map_err(|e| cannot_ask(&e))?),
    };
    let mut talk = Talk::open(bin, ask_first.as_ref().map(AskFirst::dir), cwd, control, takes_messages)?;
    match begin(&mut talk, req, cwd, ask_first.is_some()) {
        Ok(Began { session, settings, model }) => Ok(AtWork { talk, ask_first, session, settings, model, processes: None }),
        Err(why) => {
            let stderr = talk.close();
            Err(if control.is_stop_requested() { "It was stopped before it began.".into() } else { why.in_words(&stderr) })
        }
    }
}

fn cannot_ask(why: &str) -> String {
    format!("Hearth could not make Antigravity ask first, so it did not let it work: {why}")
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

/// What a conversation is set to, as agy says it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Settings {
    /// Without its effort level. `None`: agy did not say.
    model: Option<String>,
    level: Option<String>,
    mode: Option<String>,
}

const ASKS: &str = "default";

impl Settings {
    /// From the `configOptions` of an answer or of an update.
    fn read(options: &Value) -> Settings {
        let now = |id: &str| {
            let option = options.as_array().into_iter().flatten().find(|o| o["id"] == id);
            option.and_then(|o| o["currentValue"].as_str()).map(str::to_string)
        };
        Settings { model: now("model"), level: now("thought_level"), mode: now("mode") }
    }

    /// The id under which agy lists the model with its level.
    fn full_id(&self) -> Option<String> {
        Some(format!("{}-{}", self.model.as_deref()?, self.level.as_deref()?))
    }

    fn runs(&self, id: &str) -> bool {
        self.model.as_deref() == Some(id) || self.full_id().as_deref() == Some(id)
    }
}

/// The question that sets one of them; its answer has them all.
fn setting(session: &str, what: &str, value: &str) -> Value {
    json!({ "sessionId": session, "configId": what, "value": value })
}

fn set(talk: &mut Talk, session: &str, what: &str, value: &str) -> Result<Settings, Why> {
    Ok(Settings::read(&talk.ask("session/set_config_option", setting(session, what, value))?["configOptions"]))
}

struct Began {
    session: String,
    settings: Settings,
    model: Option<String>,
}

/// Opens the conversation, or goes on with an earlier one, and chooses the model, its effort and, with `asks`, the mode in
/// which it asks. What agy did not take is no beginning: it would work otherwise than the person chose.
fn begin(talk: &mut Talk, req: &RunRequest, cwd: &Path, asks: bool) -> Result<Began, Why> {
    let hello = json!({ "protocolVersion": 1, "clientCapabilities": {}, "clientInfo": { "name": "hearth", "version": env!("CARGO_PKG_VERSION") } });
    // Whatever goes wrong here, it does not know `acp`, or not this one.
    let able = talk.ask("initialize", hello).map_err(|e| match e {
        Broken::Refused(_) | Broken::Closed => Why::Said(format!("Antigravity could not begin. {TOO_OLD}")),
        e => Why::Wire(e),
    })?;
    let goes_on = session_of(req);
    if able["protocolVersion"] != 1 || (goes_on.is_some() && able["agentCapabilities"]["sessionCapabilities"]["resume"].is_null()) {
        return Err(Why::Said(format!("Antigravity cannot do this. {TOO_OLD}")));
    }
    // Without `mcpServers` in it the question is not valid. Those of its own settings it has all the same.
    let mut place = json!({ "cwd": cwd.to_string_lossy(), "mcpServers": [] });
    let (session, there) = match goes_on {
        Some(id) => {
            place["sessionId"] = json!(id);
            (id.to_string(), talk.ask("session/resume", place)?)
        }
        None => {
            let there = talk.ask("session/new", place)?;
            let id = there["sessionId"].as_str().filter(|id| crate::runner::validate_session_id(id).is_ok());
            (id.ok_or_else(|| Why::Said("Antigravity gave its conversation no name.".into()))?.to_string(), there)
        }
    };
    let wish = |wish: &Option<String>| wish.as_deref().map(str::trim).filter(|w| !w.is_empty()).map(str::to_string);
    let listed: Vec<ModelOption> = there["models"]["availableModels"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| Some(ModelOption::new(m["modelId"].as_str()?, m["name"].as_str().unwrap_or_default())))
        .collect();
    let mut settings = Settings::read(&there["configOptions"]);
    let effort = wish(&req.effort);
    let mut chosen = None;
    if let Some(wanted) = wish(&req.model) {
        // A phone chose from a list of ids. One that is gone by now is not replaced by another that sounds like it.
        let found = if from_phone(req) {
            listed.iter().find(|m| m.id == wanted).map(|m| m.id.clone())
        } else {
            newest_model(&listed, &wanted, effort.as_deref())
        };
        let id = match found {
            Some(id) => id,
            None if listed.is_empty() => wanted,
            None => return Err(Why::Said(format!("Antigravity has no model called {wanted}."))),
        };
        settings = set(talk, &session, "model", &id)?;
        if !settings.runs(&id) {
            return Err(Why::Said(format!("Antigravity did not take the model {id}, so Hearth did not let it begin.")));
        }
        chosen = Some(id);
    }
    // One that offers no levels has a model without them.
    if let Some(effort) = effort.filter(|_| settings.level.is_some()) {
        if settings.level.as_deref() != Some(effort.as_str()) {
            settings = set(talk, &session, "thought_level", &effort)?;
        }
        if settings.level.as_deref() != Some(effort.as_str()) {
            return Err(Why::Said(format!("Antigravity did not take the effort {effort}, so Hearth did not let it begin.")));
        }
    }
    if asks {
        settings = set(talk, &session, "mode", ASKS)?;
        if settings.mode.as_deref() != Some(ASKS) {
            return Err(Why::Said("Antigravity stays in a mode where it does not ask before each change, so Hearth did not let it begin.".into()));
        }
    }
    let current = || there["models"]["currentModelId"].as_str().map(str::to_string);
    let model = settings.full_id().filter(|id| listed.iter().any(|m| m.id == *id)).or(chosen).or_else(current).or_else(|| settings.model.clone());
    Ok(Began { session, settings, model })
}

/// Gives it the task and sees it through, past every no, and then each message that came meanwhile.
fn work(at: &mut AtWork, turn: &mut Turn, req: &RunRequest, control: &RunControl) -> Result<(), Why> {
    let mut text = req.prompt.clone();
    let mut told_no_helpers = false;
    loop {
        if control.is_stop_requested() {
            return Ok(());
        }
        if let Some(own) = &at.ask_first {
            own.put_back().map_err(|e| Why::Said(cannot_ask(&e)))?;
        }
        turn.begins();
        let prompt = json!({ "sessionId": at.session, "prompt": [{ "type": "text", "text": text }] });
        let ended = at.talk.call("session/prompt", prompt, None, &mut |message| {
            at.processes = live::lowered(at.processes, control);
            turn.hear(message)
        });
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
        let answered = !turn.answer.trim().is_empty();
        let go_on = match refused {
            _ if answered => None,
            Some(note) if note.is_empty() => Some(SAID_NO.to_string()),
            Some(note) => Some(format!("{SAID_NO} They wrote: {note}")),
            None if turn.refused_helper && !told_no_helpers => {
                told_no_helpers = true;
                Some(NO_HELPERS.to_string())
            }
            None => None,
        };
        text = match go_on {
            Some(text) => text,
            None => match control.next_follow_up() {
                // None gets into the line (`RunControl::say`). Looked at again: this is the last place before agy.
                Some((_, said)) if is_slash_command(&said) => {
                    return Err(Why::Said(refused_command(&said, req).unwrap_or_else(|| NOT_MEANWHILE.into())));
                }
                Some((id, said)) => {
                    send(turn.events, RunEvent::Heard(id));
                    told_no_helpers = false;
                    said
                }
                None if answered => return Ok(()),
                None => return Err(Why::Said("Antigravity ended without an answer.".into())),
            },
        };
    }
}

/// The tools after which its program may stay: they end with their call. Any other may leave something behind, or change
/// how it works from then on.
const PASSING_TOOLS: [&str; 8] =
    ["read_file", "view_file", "edit_file", "write_file", "run_command", "search_web", "read_url_content", "call_mcp_tool"];

/// What came in so far.
struct Turn<'a> {
    events: &'a Option<Sender<RunEvent>>,
    control: &'a RunControl,
    /// Every tool must ask.
    ask_first: bool,
    /// The folders whose files it only has to ask Hearth for ([`reads_inside`]).
    reads: Vec<PathBuf>,
    /// Hearth's own folder, which is not read unasked.
    state_dir: &'a Path,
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
    /// Calls that have not ended, of all its turns in this run.
    unfinished: HashSet<String>,
    /// It used a tool that is none of [`PASSING_TOOLS`].
    lasting: bool,
    /// What it last said by itself that it is set to.
    told: Option<Settings>,
    tokens: TokenUsage,
    this_turn: TokenUsage,
}

impl<'a> Turn<'a> {
    fn new(events: &'a Option<Sender<RunEvent>>, control: &'a RunControl, ask_first: bool, reads: Vec<PathBuf>, state_dir: &'a Path) -> Turn<'a> {
        Turn {
            events,
            control,
            ask_first,
            reads,
            state_dir,
            said: String::new(),
            answer: String::new(),
            message: None,
            known: HashMap::new(),
            asked: HashMap::new(),
            unasked: None,
            refused_helper: false,
            unfinished: HashSet::new(),
            lasting: false,
            told: None,
            tokens: TokenUsage::default(),
            this_turn: TokenUsage::default(),
        }
    }

    fn begins(&mut self) {
        (self.answer, self.message, self.refused_helper) = (String::new(), None, false);
        self.known.clear();
        // What it left open nobody needs to answer any more.
        for ask in std::mem::take(&mut self.asked).into_values().flatten() {
            self.control.ask_withdrawn(&ask);
            send(self.events, RunEvent::AskWithdrawn(ask));
        }
    }

    /// Whether its program may wait after what it did: it answered, all it began has ended, and it still is what it was
    /// set to.
    fn may_stay(&self, settings: &Settings) -> bool {
        let answered = !self.answer.trim().is_empty();
        answered && self.unfinished.is_empty() && !self.lasting && self.told.as_ref().is_none_or(|told| told == settings)
    }

    /// Notes what this call may leave behind. `first`: it is seen for the first time, so it must say which tool it is.
    fn notes(&mut self, call: &Value, first: bool) {
        let name = call["name"].as_str().unwrap_or_default();
        let unknown = (first || !name.is_empty()) && !PASSING_TOOLS.contains(&name);
        let stays_on = ["rawInput", "args"].iter().any(|input| !matches!(call[input]["IsDaemon"], Value::Null | Value::Bool(false)));
        self.lasting |= unknown || stays_on;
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
            self.lasting = true;
            return Heard::Reply(ask.response(&AskReply::Deny(String::new())));
        }
        self.notes(call, true);
        if (self.only_reads(call) || ask.only_notes) && !call_id.is_empty() {
            let yes = ask.response(&AskReply::Allow);
            // One that offers no way to say yes is for the person.
            if yes["result"]["outcome"]["outcome"] == "selected" {
                self.asked.insert(call_id, None);
                return Heard::Reply(yes);
            }
        }
        // One without a name counts as unasked when it ends.
        if !call_id.is_empty() {
            self.unfinished.insert(call_id.clone());
            self.asked.insert(call_id, Some(ask.id.clone()));
        }
        // Before it shows: the answer may come at once.
        self.control.asked(&ask.id);
        send(self.events, RunEvent::Asked(Box::new(ask)));
        Heard::Later
    }

    fn only_reads(&self, call: &Value) -> bool {
        let input = match (&call["rawInput"], &call["args"]) {
            (Value::Null, input) | (input, Value::Null) => input,
            (raw, args) if raw == args => raw,
            // Which of the two it goes by nobody knows.
            _ => return false,
        };
        let tool = call["name"].as_str().unwrap_or_default();
        self.reads.iter().any(|folder| reads_inside(folder, self.state_dir, tool, input))
    }

    fn update(&mut self, update: &Value) {
        match update["sessionUpdate"].as_str() {
            Some("agent_message_chunk") => self.words(update),
            Some("tool_call" | "tool_call_update") => self.tool(update),
            Some("config_option_update") => self.told = Some(Settings::read(&update["configOptions"])),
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
        let first = !self.known.contains_key(&id);
        self.notes(update, first);
        if first {
            self.known.insert(id.clone(), label.to_string());
            self.unfinished.insert(id.clone());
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
        self.unfinished.remove(&id);
        match self.asked.get_mut(&id) {
            // Nobody needs to answer it any more, if nobody has.
            Some(ask) => {
                if let Some(ask) = ask.take() {
                    self.control.ask_withdrawn(&ask);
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

    #[test]
    fn reused_tool_call_id_on_next_turn_without_asking_is_caught_with_cached_name() {
        let control = RunControl::answering();
        let mut turn = Turn::new(&None, &control, true, Vec::new(), Path::new("state"));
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
