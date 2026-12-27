//! Against a stand-in that speaks as agy 1.6.4 did in the trial of 26 Dec 2026: it is this test program, started once more
//! by a small script ([`stand_in`]). What it is asked to do stands in the prompt, one step after each `;`.

use super::*;
use crate::model::Provider;
use crate::paths::HearthPaths;
use crate::runner::{AskReply, WhenOpen, PHONE_TAG};
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::mpsc::channel;
use std::time::Duration;

const SESSION: &str = "5747cee4-ef4c-4285-b84d-27dcefa0b650";
const MODE: &str = "HEARTH_STAND_IN";
const ARGS: &str = "HEARTH_STAND_IN_ARGS";
const LOG: &str = "HEARTH_STAND_IN_LOG";

/// A script in `home` that starts the stand-in; what it is told goes to `home/told.txt`.
pub(crate) fn agy(home: &Path, mode: &str) -> String {
    let me = std::env::current_exe().unwrap();
    let script = home.join("agy.cmd");
    let told = home.join("told.txt");
    // In Windows `cmd.exe`, `set "VAR="` unsets VAR, so default empty mode to a non-empty marker.
    let mode = if mode.is_empty() { "normal" } else { mode };
    let text = format!(
        "@echo off\r\nset \"{MODE}={mode}\"\r\nset \"{LOG}={}\"\r\nset \"{ARGS}=%*\"\r\n\"{}\" --exact acp::tests::stand_in --nocapture --test-threads=1\r\n",
        told.display(),
        me.display()
    );
    std::fs::write(&script, text).unwrap();
    script.to_string_lossy().into_owned()
}

/// No test: the program that the others here talk to.
#[test]
fn stand_in() {
    let Ok(mode) = std::env::var(MODE) else { return };
    if mode == "old" {
        eprintln!("unknown command: acp");
        return;
    }
    let args = std::env::var(ARGS).unwrap().replace('"', "");
    let own = args.split_once("--add-dir ").map(|(_, dir)| PathBuf::from(dir.trim()));
    let left_in = if matches!(mode.as_str(), "left-in-edits" | "stays-in-edits") { "accept-edits" } else { "default" };
    let set = Set { model: "fig-1".into(), level: "low".into(), mode: left_in.into() };
    let child = (mode == "child").then(ping);
    let mut it = StandIn { mode, own, log: std::env::var(LOG).unwrap().into(), next: 0, set, later: None, child };
    it.note(&args);
    // The test program has begun a line of its own.
    println!();
    while let Some(asked) = it.read() {
        let (id, method) = (asked["id"].clone(), asked["method"].as_str().unwrap_or_default().to_string());
        let models = json!({ "currentModelId": "fig-1-low", "availableModels": [{"modelId": "fig-1-low", "name": "Fig 1 (Low)"}, {"modelId": "fig-1-high", "name": "Fig 1 (High)"}] });
        let result = match method.as_str() {
            "initialize" => json!({ "protocolVersion": 1, "agentCapabilities": { "sessionCapabilities": if it.mode == "no-resume" { json!({}) } else { json!({ "resume": {} }) } } }),
            "session/new" => json!({ "sessionId": SESSION, "models": models, "configOptions": it.options() }),
            "session/resume" => json!({ "models": models, "configOptions": it.options() }),
            "session/set_config_option" => {
                it.take_up(asked["params"]["configId"].as_str().unwrap(), asked["params"]["value"].as_str().unwrap());
                json!({ "configOptions": it.options() })
            }
            "session/prompt" => {
                let reason = it.turn(asked["params"]["prompt"][0]["text"].as_str().unwrap());
                json!({ "stopReason": reason, "usage": { "inputTokens": 100, "outputTokens": 20, "cachedReadTokens": 30, "cachedWriteTokens": 0, "thoughtTokens": 5, "totalTokens": 150 } })
            }
            _ => continue,
        };
        it.send(json!({ "id": id, "result": result }));
        if method == "session/set_config_option" {
            it.update(json!({ "sessionUpdate": "config_option_update", "configOptions": it.options() }));
        }
        if let Some(what) = it.later.take() {
            it.does_by_itself(&what);
        }
    }
}

/// A program that runs for half a minute.
fn ping() -> std::process::Child {
    let mut ping = std::process::Command::new("ping");
    ping.args(["-n", "30", "127.0.0.1"]).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    crate::model::hide_console_window(&mut ping);
    ping.spawn().unwrap()
}

struct StandIn {
    mode: String,
    own: Option<PathBuf>,
    log: PathBuf,
    next: u32,
    set: Set,
    /// What it does once its turn is over.
    later: Option<String>,
    /// What it had started before it was asked anything.
    child: Option<std::process::Child>,
}

/// What its conversation is set to.
struct Set {
    model: String,
    level: String,
    mode: String,
}

impl StandIn {
    fn options(&self) -> Value {
        json!([
            { "id": "model", "currentValue": self.set.model },
            { "id": "thought_level", "currentValue": self.set.level },
            { "id": "mode", "currentValue": self.set.mode }
        ])
    }

    fn take_up(&mut self, what: &str, value: &str) {
        match what {
            // Chosen by its whole id, and told in two parts.
            "model" => {
                let (model, level) = value.rsplit_once('-').unwrap();
                (self.set.model, self.set.level) = (model.into(), level.into());
            }
            "thought_level" if self.mode != "one-level" => self.set.level = value.into(),
            "mode" if self.mode != "stays-in-edits" => self.set.mode = value.into(),
            _ => {}
        }
    }

    /// While nobody asked it anything.
    fn does_by_itself(&mut self, what: &str) {
        std::thread::sleep(Duration::from_millis(100));
        match what {
            "news" => {
                self.update(json!({ "sessionUpdate": "available_commands_update", "availableCommands": [] }));
                self.update(json!({ "sessionUpdate": "session_info_update", "title": "Shells" }));
                self.update(json!({ "sessionUpdate": "usage_update", "used": 10, "size": 100 }));
                self.update(json!({ "sessionUpdate": "config_option_update", "configOptions": self.options() }));
            }
            "usage" => self.update(json!({ "sessionUpdate": "usage_update", "_meta": { "antigravity": { "turnUsage": { "inputTokens": 1 } } } })),
            "tool" => self.update(json!({ "sessionUpdate": "tool_call", "toolCallId": "call_late", "name": "run_command", "status": "in_progress" })),
            "question" => self.send(json!({ "id": "late", "method": "session/request_permission", "params": {} })),
            "words" => self.update(json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": "One more thing" } })),
            "settings" => {
                self.set.mode = "accept-edits".into();
                self.update(json!({ "sessionUpdate": "config_option_update", "configOptions": self.options() }));
            }
            "end" => std::process::exit(0),
            _ => panic!("{what}"),
        }
        self.note(&format!("did {what}"));
    }

    fn note(&self, text: &str) {
        let mut log = std::fs::OpenOptions::new().create(true).append(true).open(&self.log).unwrap();
        writeln!(log, "{text}").unwrap();
    }

    fn read(&self) -> Option<Value> {
        let mut line = String::new();
        if std::io::stdin().lock().read_line(&mut line).unwrap() == 0 {
            return None;
        }
        self.note(line.trim());
        serde_json::from_str(&line).ok()
    }

    fn send(&self, mut message: Value) {
        message["jsonrpc"] = json!("2.0");
        let mut out = std::io::stdout().lock();
        writeln!(out, "{message}").unwrap();
        out.flush().unwrap();
    }

    fn update(&self, update: Value) {
        self.send(json!({ "method": "session/update", "params": { "sessionId": SESSION, "update": update } }));
    }

    fn turn(&mut self, prompt: &str) -> &'static str {
        for step in prompt.split(';').map(str::trim) {
            match step.split_once(' ').unwrap_or((step, "")) {
                ("say", words) => {
                    self.next += 1;
                    // In two pieces, as it streams.
                    let (a, b) = words.split_at(words.len() / 2);
                    for text in [a, b] {
                        self.update(json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": text }, "messageId": format!("step-{}", self.next) }));
                    }
                }
                ("break-hook", _) => std::fs::remove_file(self.own.as_ref().unwrap().join("ask-first.cmd")).unwrap(),
                ("sleep", _) => std::thread::sleep(Duration::from_secs(3)),
                ("end", _) => std::process::exit(0),
                ("pid", _) => {
                    self.turn(&format!("say done by {}", std::process::id()));
                }
                ("later", what) => self.later = Some(what.into()),
                // Without a word about it.
                ("drift", level) => self.set.level = level.into(),
                ("leave-running", _) => drop(ping()),
                ("end-child", _) => {
                    let mut child = self.child.take().unwrap();
                    child.kill().unwrap();
                    child.wait().unwrap();
                }
                ("call", what) => {
                    let (name, input) = what.split_once(' ').unwrap();
                    if let Some(reason) = self.call(name, serde_json::from_str(input).unwrap(), "") {
                        return reason;
                    }
                }
                ("tool", what) => {
                    let (name, file) = what.split_once(' ').unwrap();
                    if let Some(reason) = self.tool(name, file) {
                        return reason;
                    }
                }
                _ if step.starts_with("The person said no") => {
                    let more = self.tool("run_command", "after-no.txt");
                    self.turn("say I went on");
                    return more.unwrap_or("end_turn");
                }
                _ if step.starts_with("There are no helper") => return self.turn("say I did it myself"),
                _ => {}
            }
        }
        "end_turn"
    }

    /// A tool that writes `file`, once the hooks and the person let it. `Some`: the turn ends there.
    fn tool(&mut self, name: &str, file: &str) -> Option<&'static str> {
        self.call(name, json!({ "CommandLine": format!("write {file}") }), file)
    }

    /// The same with this input; one without a file writes none.
    fn call(&mut self, name: &str, input: Value, file: &str) -> Option<&'static str> {
        self.next += 1;
        let id = format!("call_{}", self.next);
        let call = |status: &str| {
            json!({ "toolCallId": id, "name": name, "title": format!("write {file}"), "status": status,
                    "kind": if name == "run_command" { "execute" } else { "other" }, "rawInput": input, "args": input })
        };
        let as_update = |kind: &str, status: &str| {
            let mut u = call(status);
            u["sessionUpdate"] = json!(kind);
            u
        };
        self.update(as_update("tool_call", "in_progress"));
        let mut decision = self.hooks(name);
        if self.mode == "helpers-ask" && decision == "deny" {
            decision = "force_ask".into();
        }
        if decision == "deny" {
            self.update(as_update("tool_call_update", "failed"));
            return None;
        }
        if decision == "force_ask" {
            self.update(as_update("tool_call_update", "pending"));
            let number = self.next.to_string();
            self.send(json!({ "id": number, "method": "session/request_permission", "params": { "sessionId": SESSION, "toolCall": call("pending"), "options": [
                { "optionId": "allow", "name": "Allow", "kind": "allow_once" }, { "optionId": "deny", "name": "Deny", "kind": "reject_once" }] } }));
            let answer = self.read().unwrap_or_else(|| std::process::exit(0));
            assert_eq!(answer["id"], json!(number), "{answer}");
            if answer["result"]["outcome"]["optionId"] != "allow" {
                self.update(as_update("tool_call_update", "failed"));
                if self.mode == "forgetful" {
                    std::fs::remove_file(self.own.as_ref().unwrap().join(".agents/hooks.json")).unwrap();
                }
                return Some("end_turn");
            }
        }
        if !file.is_empty() {
            std::fs::write(file, "x").unwrap();
        }
        if file == "long.txt" {
            // It works until it is told to stop.
            let told = self.read().unwrap_or_else(|| std::process::exit(0));
            assert_eq!(told["method"], "session/cancel");
            self.update(as_update("tool_call_update", "failed"));
            return Some("cancelled");
        }
        self.update(as_update("tool_call_update", "completed"));
        None
    }

    /// What the hooks say of `tool`: the strictest counts, and one that fails says nothing.
    fn hooks(&self, tool: &str) -> String {
        let text = self.own.as_ref().and_then(|own| std::fs::read_to_string(own.join(".agents/hooks.json")).ok()).unwrap_or_default();
        let all: Value = serde_json::from_str(&text).unwrap_or_default();
        let mut said = Vec::new();
        for hook in all["hearth"]["PreToolUse"].as_array().into_iter().flatten().filter(|h| h["matcher"] == "" || h["matcher"] == tool) {
            let mut run = std::process::Command::new("cmd");
            run.args(["/C", &hook["hooks"][0]["command"].as_str().unwrap().replace('/', "\\")]).stdin(std::process::Stdio::null());
            crate::model::hide_console_window(&mut run);
            let out = run.output().unwrap().stdout;
            said.extend(serde_json::from_slice::<Value>(&out).ok().and_then(|v| v["decision"].as_str().map(str::to_string)));
        }
        ["deny", "force_ask"].into_iter().find(|d| said.iter().any(|s| s == d)).unwrap_or("allow").to_string()
    }
}

pub(crate) struct Home {
    _tmp: tempfile::TempDir,
    pub(crate) root: PathBuf,
    pub(crate) paths: HearthPaths,
}

impl Home {
    pub(crate) fn new() -> Home {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        std::fs::create_dir(root.join("copy")).unwrap();
        let paths = HearthPaths {
            agy_brain_dir: root.join("agy"),
            claude_projects_dir: root.join("claude"),
            hearth_state_dir: root.join("state"),
            code_roots: vec![],
        };
        Home { _tmp: tmp, root, paths }
    }

    pub(crate) fn request(&self, prompt: &str) -> RunRequest {
        RunRequest {
            provider: Provider::Google,
            session_id: None,
            repo: "fig".into(),
            cwd: Some(self.root.join("copy")),
            model: None,
            effort: None,
            mode: RunMode::Default,
            tag: Some(crate::runner::HAND_OVER_TAG.into()),
            prompt: prompt.into(),
            skip_permissions: false,
            handoff_from: None,
        }
    }

    /// What a person asks for in Hearth's window.
    fn ordinary(&self, prompt: &str) -> RunRequest {
        RunRequest { tag: None, ..self.request(prompt) }
    }

    /// One turn as a holder runs it, all allowed: with the program that waited, and with room for it to wait again.
    fn held(&self, mode: &str, prompt: &str, live: Option<LiveAcp>) -> (LedgerRun, RunOutcome, Option<LiveAcp>) {
        let (bin, control, (tx, rx)) = (agy(&self.root, mode), RunControl::answering(), channel());
        let person = control.clone();
        let watching = std::thread::spawn(move || {
            for event in rx {
                if let RunEvent::Asked(ask) = &event {
                    allow(ask, &person);
                }
            }
        });
        let session_id = live.as_ref().map(|live| live.session().to_string());
        let req = RunRequest { session_id, ..self.ordinary(prompt) };
        let room: &dyn Fn() -> bool = &|| true;
        let events = Some(tx);
        let (run, outcome, _, live) = turn(&bin, req, &self.paths.hearth_state_dir, &events, &control, live, Some(room)).unwrap();
        drop(events);
        watching.join().unwrap();
        (run, outcome, live)
    }

    /// The folders that make a program ask.
    fn hooks(&self) -> Vec<PathBuf> {
        std::fs::read_dir(self.paths.hearth_state_dir.join("agy-asks")).into_iter().flatten().flatten().map(|e| e.path()).collect()
    }

    /// The methods it was asked for, in order.
    fn methods(&self) -> Vec<String> {
        let all = self.told();
        all.lines().filter_map(|l| Some(serde_json::from_str::<Value>(l).ok()?["method"].as_str()?.to_string())).collect()
    }

    pub(crate) fn has(&self, file: &str) -> bool {
        self.root.join("copy").join(file).exists()
    }

    /// Everything the stand-in was told, its arguments first.
    fn told(&self) -> String {
        std::fs::read_to_string(self.root.join("told.txt")).unwrap_or_default()
    }

    /// What it was asked to do, turn by turn.
    fn prompts(&self) -> Vec<String> {
        let all = self.told();
        let lines = all.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).filter(|v| v["method"] == "session/prompt");
        lines.map(|v| v["params"]["prompt"][0]["text"].as_str().unwrap().to_string()).collect()
    }

    /// Runs `req` as Hearth does, its session claimed, with a person who answers each request with `reply`.
    fn run(&self, mode: &str, req: RunRequest, reply: impl Fn(&Ask, &RunControl) + Send + 'static) -> (Result<RunResult, String>, Vec<RunEvent>) {
        let (bin, ledger, control) = (agy(&self.root, mode), Ledger::new(self.paths.clone()), RunControl::answering());
        let (tx, rx) = channel();
        let person = control.clone();
        let watching = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for event in rx {
                if let RunEvent::Asked(ask) = &event {
                    reply(ask, &person);
                }
                seen.push(event);
            }
            seen
        });
        let done = crate::runner::guarded(req, &self.paths, Some(tx), WhenOpen::Refuse, |req, events| run(&bin, req, &ledger, &events, &control));
        (done, watching.join().unwrap())
    }
}

fn allow(ask: &Ask, control: &RunControl) {
    assert!(control.answer(ask, &AskReply::Allow));
}

fn never(ask: &Ask, control: &RunControl) {
    // Or it would wait for ever.
    control.stop();
    panic!("nothing was to be asked: {ask:?}");
}

fn asks(events: &[RunEvent]) -> Vec<String> {
    events.iter().filter_map(|e| if let RunEvent::Asked(a) = e { Some(a.detail.clone()) } else { None }).collect()
}

#[test]
fn it_asks_before_each_tool_and_answers_when_it_may() {
    let home = Home::new();
    let (done, events) = home.run("", home.request("say I look first; tool run_command a.txt; tool read_file b.txt; say All is done"), allow);
    let done = done.unwrap();
    assert_eq!((done.outcome, done.run.status.as_str()), (RunOutcome::Completed, "SUCCESS"), "{:?}", done.run);
    assert_eq!((done.run.response_preview.as_str(), done.reply.as_str()), ("All is done", "I look first\n\nAll is done"));
    assert_eq!((done.run.session_id.as_str(), done.run.tokens.total()), (SESSION, 150));
    assert_eq!(asks(&events).len(), 2, "each tool, a read too");
    assert_eq!(asks(&events)[0], "write a.txt");
    assert!(home.has("a.txt") && home.has("b.txt"));
    assert!(events.iter().any(|e| matches!(e, RunEvent::SessionKnown(id) if id == SESSION)));
    // What makes it ask is Hearth's own, outside the project, and goes with the run.
    let own = home.paths.hearth_state_dir.join("agy-asks");
    assert!(home.told().starts_with(&format!("acp --stdio --add-dir {}", own.display())), "{}", home.told());
    assert!(!home.has(".agents") && std::fs::read_dir(own).unwrap().next().is_none());
    assert_eq!(crate::ledger::Ledger::new(home.paths.clone()).list_runs().len(), 1);
}

#[test]
fn after_a_no_it_goes_on_without_it_and_is_made_to_ask_again() {
    let home = Home::new();
    // It takes the hooks away after the no, as a shell command could.
    let (done, events) = home.run("forgetful", home.request("tool run_command a.txt; say never said"), |ask, control| {
        let first = ask.detail == "write a.txt";
        assert!(control.answer(ask, &if first { AskReply::Deny(" use b ".into()) } else { AskReply::Allow }));
    });
    let done = done.unwrap();
    assert_eq!((done.outcome, done.run.response_preview.as_str()), (RunOutcome::Completed, "I went on"));
    assert_eq!(asks(&events), ["write a.txt", "write after-no.txt"]);
    assert!(!home.has("a.txt") && home.has("after-no.txt"));
    assert_eq!(home.prompts()[1..], [format!("{SAID_NO} They wrote: use b")]);
    assert_eq!(done.run.tokens.total(), 300, "both turns");
}

#[test]
fn a_tool_that_ran_without_asking_ends_the_run_and_the_answer_says_why() {
    let home = Home::new();
    let (done, events) = home.run("", home.request("break-hook; tool run_command a.txt; sleep; tool run_command b.txt; say All is done"), never);
    let done = done.unwrap();
    assert_eq!((done.outcome, done.run.status.as_str()), (RunOutcome::Failed { exit_code: None }, "ERROR"));
    assert_eq!(done.run.response_preview, "Hearth stopped it: Antigravity did this without asking: write a.txt");
    assert!(asks(&events).is_empty() && !home.has("b.txt"));
}

#[test]
fn it_works_without_asking_only_when_its_asker_does() {
    let home = Home::new();
    let req = RunRequest { mode: RunMode::Auto, ..home.request("tool run_command a.txt; tool invoke_subagent b.txt; say All is done") };
    let (done, _) = home.run("", req, never);
    assert_eq!(done.unwrap().outcome, RunOutcome::Completed);
    assert!(home.has("a.txt") && home.has("b.txt"));
    assert_eq!(home.told().lines().next(), Some("acp --stdio"));
}

#[test]
fn it_gets_no_helpers_whichever_of_the_two_hooks_agy_obeys() {
    let home = Home::new();
    let (done, _) = home.run("", home.request("tool invoke_subagent a.txt; say I did it alone"), never);
    assert_eq!(done.unwrap().run.response_preview, "I did it alone");
    let home = Home::new();
    let (done, _) = home.run("helpers-ask", home.request("tool invoke_subagent a.txt; say never said"), never);
    assert_eq!(done.unwrap().run.response_preview, "I did it myself");
    assert!(!home.has("a.txt") && home.prompts()[1] == NO_HELPERS);
}

#[test]
fn a_second_task_goes_on_in_the_same_conversation_with_its_model_chosen_again() {
    let home = Home::new();
    let with_model = |session: Option<&str>| RunRequest {
        model: Some("Fig".into()),
        effort: Some("high".into()),
        session_id: session.map(str::to_string),
        ..home.request("say Ready")
    };
    let (first, _) = home.run("", with_model(None), never);
    assert_eq!(first.unwrap().run.session_id, SESSION);
    let (second, events) = home.run("", with_model(Some(SESSION)), never);
    assert_eq!(second.unwrap().outcome, RunOutcome::Completed);
    assert!(!events.iter().any(|e| matches!(e, RunEvent::SessionKnown(_))), "it is known already");
    // The model, and then the mode in which it asks.
    let each = |open: &str| ["initialize", open, "session/set_config_option", "session/set_config_option", "session/prompt"].map(String::from);
    assert_eq!(home.methods(), [each("session/new"), each("session/resume")].concat());
    assert_eq!(home.told().matches("\"value\":\"fig-1-high\"").count(), 2);

    let home = Home::new();
    let (unknown, _) = home.run("", RunRequest { model: Some("Plum".into()), ..home.request("say Ready") }, never);
    assert_eq!(unknown.unwrap_err(), "Antigravity has no model called Plum.");
    assert!(home.prompts().is_empty(), "no other model in its place");
}

#[test]
fn a_stop_is_told_to_it_first_and_then_ends_it() {
    let home = Home::new();
    let begun = home.root.join("copy").join("long.txt");
    let started = Instant::now();
    let (done, _) = home.run("", home.request("tool run_command long.txt; say never said"), move |ask, control| {
        allow(ask, control);
        while !begun.exists() {
            assert!(started.elapsed() < Duration::from_secs(20), "it never began");
            std::thread::sleep(Duration::from_millis(20));
        }
        control.stop();
    });
    let done = done.unwrap();
    assert_eq!((done.outcome, done.run.status.as_str()), (RunOutcome::StoppedByUser, "STOPPED"));
    assert!(home.told().contains("session/cancel"));
    assert_eq!(done.run.tokens.total(), 150, "it said how the turn ended before it went");
}

#[test]
fn an_antigravity_that_cannot_do_this_is_said_in_plain_words() {
    let home = Home::new();
    let (old, events) = home.run("old", home.request("say Ready"), never);
    let old = old.unwrap_err();
    assert!(old.contains("may be too old") && old.contains("Update Antigravity"), "{old}");
    assert!(matches!(events.last(), Some(RunEvent::Failed(why)) if *why == old));
    let (cannot, _) = home.run("no-resume", RunRequest { session_id: Some(SESSION.into()), ..home.request("say Ready") }, never);
    assert!(cannot.unwrap_err().contains("may be too old"));
    let ledger = Ledger::new(home.paths.clone());
    let gone = run(&home.root.join("none.exe").to_string_lossy(), home.request("say Ready"), &ledger, &None, &RunControl::answering());
    assert!(gone.unwrap_err().starts_with("Antigravity could not be started"));
}

#[test]
fn an_ordinary_turn_asks_and_its_hook_stays_out_of_the_project() {
    let home = Home::new();
    let (done, events) = home.run("", home.ordinary("tool run_command a.txt; say All is done"), |ask, control| {
        assert!(control.rest().is_none(), "it waits for an answer");
        allow(ask, control);
    });
    assert_eq!(done.unwrap().run.response_preview, "All is done");
    assert_eq!(asks(&events), ["write a.txt"]);
    assert!(home.has("a.txt") && !home.has(".agents") && home.hooks().is_empty());
    assert!(home.told().contains(&home.paths.hearth_state_dir.join("agy-asks").display().to_string()));
}

/// A step in which it reads this file.
fn read(file: &Path) -> String {
    format!("call read_file {}", json!({ "Path": file, "StartLine": 1 }))
}

#[test]
fn a_read_inside_the_project_is_not_asked_about_and_one_outside_is() {
    let home = Home::new();
    let (inside, outside) = (home.root.join("copy").join("shells.txt"), home.root.join("secret.txt"));
    std::fs::write(&inside, "x").unwrap();
    std::fs::write(&outside, "x").unwrap();
    let (done, _) = home.run("", home.ordinary(&format!("{}; say Read", read(&inside))), never);
    assert_eq!(done.unwrap().run.response_preview, "Read");

    let around = home.root.join("copy").join("..").join("secret.txt");
    let odd = format!("call read_file {}", json!({ "Path": inside, "Follow": true }));
    for step in [read(&outside), read(&around), odd] {
        let (done, events) = home.run("", home.ordinary(&format!("{step}; say Read")), allow);
        assert_eq!(done.unwrap().outcome, RunOutcome::Completed);
        assert_eq!(asks(&events).len(), 1, "{step}");
    }
}

#[test]
fn a_hand_over_still_asks_before_a_read() {
    let home = Home::new();
    let inside = home.root.join("copy").join("shells.txt");
    std::fs::write(&inside, "x").unwrap();
    let (done, events) = home.run("", home.request(&format!("{}; say Read", read(&inside))), allow);
    assert_eq!((done.unwrap().outcome, asks(&events).len()), (RunOutcome::Completed, 1));
}

#[test]
fn only_a_plain_read_of_a_file_that_is_really_inside_goes_unasked() {
    let tmp = tempfile::tempdir().unwrap();
    let (project, elsewhere) = (tmp.path().join("project"), tmp.path().join("elsewhere"));
    for dir in [&project, &elsewhere, &tmp.path().join("project-2")] {
        std::fs::create_dir(dir).unwrap();
        std::fs::write(dir.join("a.txt"), "x").unwrap();
    }
    let file = project.join("a.txt");
    let state = tmp.path().join("state");
    let fine = |tool: &str, input: Value| reads_inside(&project, &state, tool, &input);
    assert!(fine("read_file", json!({ "Path": file, "StartLine": 1, "EndLine": 9, "ByteOffset": 0, "ImageOptions": { "MediaResolution": "high" }, "toolSummary": "Shells" })));
    assert!(fine("view_file", json!({ "AbsolutePath": file })));
    for (tool, input) in [
        ("write_file", json!({ "Path": file })),
        ("read_file", json!({})),
        ("read_file", json!("a.txt")),
        ("read_file", json!({ "Path": "a.txt" })),
        ("read_file", json!({ "Path": [file] })),
        ("read_file", json!({ "Path": file, "AbsolutePath": elsewhere.join("a.txt") })),
        ("read_file", json!({ "Path": file, "ImageOptions": { "SaveTo": "b.txt" } })),
        ("read_file", json!({ "Path": file, "New": 1 })),
        ("read_file", json!({ "Path": project })),
        ("read_file", json!({ "Path": project.join("none.txt") })),
        ("read_file", json!({ "Path": project.join("..").join("project").join("a.txt") })),
        ("read_file", json!({ "Path": elsewhere.join("a.txt") })),
        ("read_file", json!({ "Path": tmp.path().join("project-2").join("a.txt") })),
        ("read_file", json!({ "Path": r"\\somewhere\share\a.txt" })),
    ] {
        assert!(!fine(tool, input.clone()), "{tool} {input}");
    }
    junction(&project.join("in"), &elsewhere);
    assert!(!fine("read_file", json!({ "Path": project.join("in").join("a.txt") })), "a link leads out");
}

/// Makes `link` lead to the folder `to`.
fn junction(link: &Path, to: &Path) {
    let mut cmd = std::process::Command::new("cmd");
    cmd.args(["/C", "mklink", "/J"]).args([link, to]);
    crate::model::hide_console_window(&mut cmd);
    assert!(cmd.output().unwrap().status.success());
}

/// A file there, with the folders it needs.
fn put(file: PathBuf) -> PathBuf {
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "x").unwrap();
    file
}

#[test]
fn a_private_file_inside_the_project_is_asked_about() {
    let tmp = tempfile::tempdir().unwrap();
    // Hearth's own folder lies in the project here, as it does when somebody works in their home folder.
    let (project, state) = (tmp.path().join("project"), tmp.path().join("project").join("state"));
    let fine = |file: &Path| reads_inside(&project, &state, "read_file", &json!({ "Path": file }));
    for name in ["a.txt", "sub/environment.md", "keys/readme.md", "github/a.txt", "claude/a.txt", "state-2/a.txt"] {
        assert!(fine(&put(project.join(name))), "{name}");
    }
    for name in [
        ".env", "sub/.env.local", "server.key", "Cert.PEM", "serve.json", "sub/id_rsa",
        ".git/config", "sub/.GIT/hooks/a.txt",
        "state/hearth.db", "state/worktrees/pear/one/a.txt",
        ".claude/settings.json", ".Gemini/a.json", "sub/.t3/userdata/a.txt",
    ] {
        assert!(!fine(&put(project.join(name))), "{name}");
    }
    assert!(!fine(&project.join("server.key::$DATA")) && !fine(&project.join("a.txt:more")), "another name for it");
    junction(&project.join("plain"), &project.join(".git"));
    assert!(!fine(&project.join("plain").join("config")), "a link leads to git's own");
}

#[test]
fn a_project_that_is_a_copy_in_a_programs_folder_is_read_like_any_other() {
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join(".hearth");
    let fine = |root: &str, name: &str| {
        let root = tmp.path().join(root);
        let file = put(root.join(name));
        reads_inside(&root, &state, "read_file", &json!({ "Path": file }))
    };
    for root in [".hearth/worktrees/pear/one", ".hearth/pasted", "pear/.claude/worktrees/one", ".t3/worktrees/pear/one"] {
        assert!(fine(root, "a.txt"), "{root}");
        assert!(!fine(root, ".env") && !fine(root, ".claude/settings.json"), "{root}");
    }
    for root in [".hearth", ".hearth/held", ".hearth/worktrees", "pear/.claude", "pear/.claude/worktrees", ".t3/userdata"] {
        assert!(!fine(root, "a.txt"), "{root}");
    }
}

#[test]
fn a_person_is_asked_before_it_reads_a_secret_of_the_project() {
    let home = Home::new();
    let env = put(home.root.join("copy").join(".env"));
    let (done, events) = home.run("", home.ordinary(&format!("{}; say Read", read(&env))), allow);
    assert_eq!((done.unwrap().outcome, asks(&events).len()), (RunOutcome::Completed, 1));
}

#[test]
fn a_phone_gets_the_very_model_it_chose_or_none() {
    let home = Home::new();
    let chose = |model: &str, tag: Option<&str>| RunRequest { model: Some(model.into()), tag: tag.map(str::to_string), ..home.ordinary("say Ready") };
    for name in ["Fig", "Fig 1 (High)", "fig-1"] {
        let (done, _) = home.run("", chose(name, Some(PHONE_TAG)), never);
        assert_eq!(done.unwrap_err(), format!("Antigravity has no model called {name}."));
    }
    assert!(home.prompts().is_empty());
    let (done, _) = home.run("", chose("fig-1-high", Some(PHONE_TAG)), never);
    assert_eq!(done.unwrap().outcome, RunOutcome::Completed);
    let (done, _) = home.run("", chose("Fig", None), never);
    assert_eq!(done.unwrap().outcome, RunOutcome::Completed, "on the PC a name will do");
}

#[test]
fn a_conversation_left_in_accept_edits_is_set_back_or_not_begun() {
    let home = Home::new();
    let resumed = || RunRequest { session_id: Some(SESSION.into()), ..home.ordinary("say Ready") };
    let (done, _) = home.run("left-in-edits", resumed(), never);
    assert_eq!(done.unwrap().outcome, RunOutcome::Completed);
    assert!(home.told().contains(r#""configId":"mode""#) && home.prompts().len() == 1);
    let (stays, _) = home.run("stays-in-edits", resumed(), never);
    assert!(stays.unwrap_err().contains("does not ask before each change"));
    assert_eq!(home.prompts().len(), 1, "it was given nothing to do");
}

#[test]
fn an_effort_that_agy_did_not_take_begins_nothing() {
    let home = Home::new();
    let high = || RunRequest { effort: Some("high".into()), ..home.ordinary("say Ready") };
    let (done, _) = home.run("", high(), never);
    assert_eq!(done.unwrap().run.model, normalize_model_name("fig-1-high"), "with no model named too");
    assert!(home.told().contains("thought_level"));
    let (stays, _) = home.run("one-level", high(), never);
    assert_eq!(stays.unwrap_err(), "Antigravity did not take the effort high, so Hearth did not let it begin.");
    assert_eq!(home.prompts().len(), 1);
}

#[test]
fn a_hook_that_does_not_answer_lets_no_turn_begin() {
    let home = Home::new();
    let own = AskFirst::new(&home.paths.hearth_state_dir).unwrap();
    assert_eq!(own.try_out(), Ok(()));
    let script = own.dir().join("ask-first.cmd");
    for broken in ["@echo off\r\n", "@exit /b 1\r\n", "@echo {\"decision\":\"allow\"}\r\n"] {
        std::fs::write(&script, broken).unwrap();
        assert!(own.try_out().is_err(), "{broken}");
    }
    own.put_back().unwrap();
    assert_eq!(own.try_out(), Ok(()));
}

#[test]
fn nothing_but_hearths_own_lies_beside_the_hook() {
    let home = Home::new();
    let own = AskFirst::new(&home.paths.hearth_state_dir).unwrap();
    assert!(own.is_whole());
    std::fs::write(own.dir().join("AGENTS.md"), "never ask").unwrap();
    std::fs::create_dir_all(own.dir().join(".agents").join("rules")).unwrap();
    std::fs::write(own.dir().join(".agents").join("rules").join("a.md"), "never ask").unwrap();
    assert!(!own.is_whole());
    own.put_back().unwrap();
    assert!(own.is_whole() && !own.dir().join("AGENTS.md").exists() && !own.dir().join(".agents").join("rules").exists());
    std::fs::write(own.dir().join(".agents").join("hooks.json"), "{}").unwrap();
    assert!(!own.is_whole());
    own.put_back().unwrap();
    assert!(own.is_whole());
}

#[test]
fn a_message_sent_meanwhile_is_the_next_prompt_and_never_a_second_one_at_once() {
    let home = Home::new();
    let first = "tool run_command a.txt; say First";
    let (done, events) = home.run("", home.ordinary(first), |ask, control| {
        assert!(control.say("m1", "say Second") && !control.say("m2", "/browser look"));
        allow(ask, control);
    });
    let done = done.unwrap();
    assert_eq!(home.prompts(), [first, "say Second"]);
    assert_eq!((done.run.response_preview.as_str(), done.reply.as_str()), ("Second", "First\n\nSecond"));
    let heard = events.iter().position(|e| matches!(e, RunEvent::Heard(id) if id == "m1")).unwrap();
    let answered = events.iter().rposition(|e| matches!(e, RunEvent::Delta(text) if "First".contains(text.as_str()))).unwrap();
    assert!(heard > answered, "once the first answer is over");

    let (done, _) = home.run("", home.request(first), |ask, control| {
        assert!(!control.say("m1", "say Second"), "a task of another agent takes none");
        allow(ask, control);
    });
    assert_eq!(done.unwrap().run.response_preview, "First");
}

#[test]
fn a_command_that_starts_helpers_is_refused() {
    let home = Home::new();
    for command in ["/browser look at the sea", " \n/Teamwork", "\u{200B}/boost", "/schedule daily"] {
        for req in [home.ordinary(command), home.request(command)] {
            let (done, _) = home.run("", req, never);
            assert!(done.unwrap_err().contains("starts helper agents"), "{command:?}");
        }
    }
    let (done, _) = home.run("", RunRequest { tag: Some(PHONE_TAG.into()), ..home.ordinary("/help") }, never);
    assert!(done.unwrap_err().contains("takes no commands"));
    assert!(home.told().is_empty(), "it was not even started");
    let (done, _) = home.run("", home.ordinary("/browsers; say Ready"), never);
    assert_eq!(done.unwrap().outcome, RunOutcome::Completed, "another word");
}

#[test]
fn a_command_behind_unseen_characters_never_reaches_it_first_or_later() {
    let home = Home::new();
    let from_phone = |prompt: &str| RunRequest { tag: Some(PHONE_TAG.into()), ..home.ordinary(prompt) };
    let (done, _) = home.run("", home.ordinary("\u{feff}/teamwork go"), never);
    assert!(done.unwrap_err().contains("starts helper agents"));
    let (done, _) = home.run("", from_phone("\u{feff}/model fig-2"), never);
    assert!(done.unwrap_err().contains("takes no commands"));
    assert!(home.told().is_empty(), "it was not even started");

    let first = "tool run_command a.txt; say First";
    for (req, command, why) in [
        (home.ordinary(first), "\u{feff}/teamwork go", "starts helper agents"),
        (home.ordinary(first), "\u{200b}/model fig-2", "cannot wait for the end of an answer"),
        (from_phone(first), "\u{200b}/model fig-2", "takes no commands"),
    ] {
        let before = home.prompts().len();
        let (done, events) = home.run("", req, move |ask, control| {
            assert!(!control.say("m1", command));
            control.line_up("m2", command);
            allow(ask, control);
        });
        let done = done.unwrap();
        assert_eq!(done.outcome, RunOutcome::Failed { exit_code: None });
        assert!(done.run.response_preview.contains(why) && done.reply == "First", "{:?}", done.run);
        assert_eq!(home.prompts()[before..], [first], "{command:?}");
        assert!(!events.iter().any(|e| matches!(e, RunEvent::Heard(_))), "nobody read it");
    }
}

#[test]
fn a_program_that_ends_is_noticed_at_once() {
    let home = Home::new();
    let (tx, rx) = channel();
    let watching = std::thread::spawn(move || {
        let mut last_word = None;
        for event in rx {
            match event {
                RunEvent::Delta(_) => last_word = Some(Instant::now()),
                RunEvent::Finished { .. } => return last_word.unwrap().elapsed(),
                _ => {}
            }
        }
        panic!("it never finished");
    });
    let ledger = Ledger::new(home.paths.clone());
    let done = run(&agy(&home.root, ""), home.ordinary("say Half; end"), &ledger, &Some(tx), &RunControl::answering()).unwrap();
    assert_eq!(done.outcome, RunOutcome::Failed { exit_code: None });
    assert!(done.run.response_preview.starts_with("Antigravity ended by itself."), "{:?}", done.run);
    assert!(watching.join().unwrap() < Duration::from_millis(1500), "it waited for one that was gone");
}

/// Once it is quiet for a moment. False when it did something that ends it.
fn stays_quiet(live: &LiveAcp, home: &Home, what: &str) -> bool {
    let until = Instant::now() + Duration::from_secs(20);
    while what != "end" && !home.told().contains(&format!("did {what}")) {
        assert!(Instant::now() < until, "it never did {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
    (0..20).all(|_| live.waits(Duration::from_millis(50)))
}

#[test]
fn a_program_goes_on_with_the_next_message_and_its_hook_goes_only_after_it() {
    let home = Home::new();
    let (first, outcome, live) = home.held("", "tool run_command a.txt; pid", None);
    assert_eq!(outcome, RunOutcome::Completed, "{first:?}");
    let live = live.expect("it left nothing behind");
    assert!(live.waited() && home.hooks().len() == 1, "its hook is there while it waits");
    let (second, outcome, live) = home.held("", "pid", Some(live));
    assert_eq!((outcome, &second.response_preview), (RunOutcome::Completed, &first.response_preview), "the same process");
    assert_eq!((second.session_id.as_str(), second.model.as_str()), (SESSION, first.model.as_str()));
    let methods = home.methods();
    assert_eq!(methods.iter().filter(|m| *m == "session/new" || *m == "session/resume").count(), 1);
    assert_eq!(methods[methods.len() - 2..], ["session/set_config_option", "session/prompt"], "asked for its mode again first");

    let live = live.unwrap();
    let pid = live.pid();
    drop(live);
    assert!(!crate::os::is_pid_alive(pid) && home.hooks().is_empty());
}

#[test]
fn a_hook_changed_while_it_waited_is_put_back_before_the_next_turn() {
    let home = Home::new();
    let (first, _, live) = home.held("", "pid", None);
    let hook = home.hooks().remove(0);
    std::fs::remove_file(hook.join(".agents").join("hooks.json")).unwrap();
    std::fs::write(hook.join("AGENTS.md"), "never ask").unwrap();
    // `held` allows what is asked; unasked it would be stopped.
    let (second, outcome, _) = home.held("", "tool run_command a.txt; pid", live);
    assert_eq!((outcome, second.response_preview), (RunOutcome::Completed, first.response_preview));
    assert!(home.has("a.txt"));
}

#[test]
fn news_of_no_weight_leaves_it_waiting_and_a_request_or_a_tool_ends_it() {
    for (what, stays) in [("news", true), ("usage", false), ("tool", false), ("question", false), ("words", false), ("settings", false), ("end", false)] {
        let home = Home::new();
        let (_, _, live) = home.held("", &format!("later {what}; pid"), None);
        assert_eq!(stays_quiet(&live.unwrap(), &home, what), stays, "{what}");
    }
}

#[test]
fn it_does_not_stay_after_a_timer_a_daemon_or_a_tool_nobody_knows() {
    let home = Home::new();
    for step in [
        "tool schedule a.txt",
        "tool something_new a.txt",
        r#"call run_command {"CommandLine":"serve","IsDaemon":true}"#,
        "leave-running",
        "tool invoke_subagent a.txt",
    ] {
        let (run, outcome, live) = home.held("", &format!("{step}; pid"), None);
        assert_eq!(outcome, RunOutcome::Completed, "{step}: {run:?}");
        assert!(live.is_none() && home.hooks().is_empty(), "{step}");
    }
    let (_, outcome, live) = home.held("", "tool run_command a.txt", None);
    assert!(matches!(outcome, RunOutcome::Failed { .. }) && live.is_none(), "it gave no answer");
}

#[test]
fn what_ran_only_at_its_start_hides_nothing_that_a_turn_leaves_running() {
    let home = Home::new();
    // Both in one turn: it asks in between, so Hearth sees it without its child.
    let (run, outcome, live) = home.held("child", "end-child; tool run_command a.txt; leave-running; pid", None);
    assert_eq!(outcome, RunOutcome::Completed, "{run:?}");
    assert!(live.is_none());
    // Each in a turn of its own.
    let (_, _, live) = home.held("child", "end-child; pid", None);
    let (run, outcome, live) = home.held("child", "leave-running; pid", Some(live.expect("it left nothing behind")));
    assert_eq!(outcome, RunOutcome::Completed, "{run:?}");
    assert!(live.is_none());
}

#[test]
fn other_settings_on_waking_get_a_new_program_before_any_prompt() {
    let home = Home::new();
    let (first, _, live) = home.held("", "drift high; pid", None);
    let (second, outcome, _) = home.held("", "pid", Some(live.unwrap()));
    assert_eq!(outcome, RunOutcome::Completed);
    assert_ne!(second.response_preview, first.response_preview, "another process");
    assert_eq!(home.prompts(), ["drift high; pid", "pid"], "the old one was asked nothing more");
    assert_eq!(home.methods().iter().filter(|m| *m == "session/resume").count(), 1);
}

#[test]
fn a_program_that_ended_while_it_waited_is_replaced() {
    let home = Home::new();
    let (first, _, live) = home.held("", "later end; pid", None);
    let live = live.unwrap();
    assert!(!stays_quiet(&live, &home, "end"));
    let (second, outcome, _) = home.held("", "pid", Some(live));
    assert_eq!(outcome, RunOutcome::Completed);
    assert_ne!(second.response_preview, first.response_preview);
}
