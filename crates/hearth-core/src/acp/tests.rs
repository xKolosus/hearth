//! Against a stand-in that speaks as agy 1.6.4 did in the trial of 26 Dec 2026: it is this test program, started once more
//! by a small script ([`stand_in`]). What it is asked to do stands in the prompt, one step after each `;`.

use super::*;
use crate::model::Provider;
use crate::paths::HearthPaths;
use crate::runner::{AskReply, WhenOpen};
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
    let mut it = StandIn { mode, own, log: std::env::var(LOG).unwrap().into(), next: 0 };
    it.note(&args);
    // The test program has begun a line of its own.
    println!();
    while let Some(asked) = it.read() {
        let (id, method) = (asked["id"].clone(), asked["method"].as_str().unwrap_or_default().to_string());
        let models = json!({ "currentModelId": "fig-1-low", "availableModels": [{"modelId": "fig-1-low", "name": "Fig 1 (Low)"}, {"modelId": "fig-1-high", "name": "Fig 1 (High)"}] });
        let result = match method.as_str() {
            "initialize" => json!({ "protocolVersion": 1, "agentCapabilities": { "sessionCapabilities": if it.mode == "no-resume" { json!({}) } else { json!({ "resume": {} }) } } }),
            "session/new" => json!({ "sessionId": SESSION, "models": models }),
            "session/resume" => json!({ "models": models }),
            "session/set_config_option" => json!({ "configOptions": [] }),
            "session/prompt" => {
                let reason = it.turn(asked["params"]["prompt"][0]["text"].as_str().unwrap());
                json!({ "stopReason": reason, "usage": { "inputTokens": 100, "outputTokens": 20, "cachedReadTokens": 30, "cachedWriteTokens": 0, "thoughtTokens": 5, "totalTokens": 150 } })
            }
            _ => continue,
        };
        it.send(json!({ "id": id, "result": result }));
    }
}

struct StandIn {
    mode: String,
    own: Option<PathBuf>,
    log: PathBuf,
    next: u32,
}

impl StandIn {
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
        self.next += 1;
        let id = format!("call_{}", self.next);
        let call = |status: &str| {
            json!({ "toolCallId": id, "name": name, "title": format!("write {file}"), "status": status,
                    "kind": if name == "run_command" { "execute" } else { "other" }, "rawInput": { "CommandLine": format!("write {file}") } })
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
        std::fs::write(file, "x").unwrap();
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
    let methods: Vec<String> = home.told().lines().filter_map(|l| Some(serde_json::from_str::<Value>(l).ok()?["method"].as_str()?.to_string())).collect();
    let each = |open: &str| ["initialize", open, "session/set_config_option", "session/prompt"].map(String::from);
    assert_eq!(methods, [each("session/new"), each("session/resume")].concat());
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
