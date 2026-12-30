//! Against a stand-in that speaks as Claude Code 2.1.354 did on 27 Dec 2026: it is this test program, started once more by a
//! small script ([`stand_in`]). What it is asked to do stands in the message, one step after each `;`. Its answer names its
//! process, so a test can tell which program gave it.

use super::follow::{follow, LogReader};
use super::launch::new_held_dir;
use super::warm::{builds_need_mb, hand_to, need_of, warm_dir, World, SEAT};
use super::*;
use crate::config::HearthConfig;
use crate::mailbox::{RunningProcess, SessionProbe};
use crate::model::{LedgerRun, Provider};
use crate::run_control::RunOutcome;
use crate::run_mode::RunMode;
use crate::runner::shown_in::NOTE;
use crate::runner::{HAND_OVER_TAG, PHONE_TAG};
use serde_json::{json, Value};
use std::io::BufRead;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::channel;
use std::thread::JoinHandle;
use std::time::Instant;

const SESSION: &str = "0f9d3c1e-7a52-4a43-9a2e-5b8f3f1d6c01";
const OTHER: &str = "0f9d3c1e-7a52-4a43-9a2e-5b8f3f1d6c02";
const THIRD: &str = "0f9d3c1e-7a52-4a43-9a2e-5b8f3f1d6c03";
/// Antigravity's conversation.
const AGYS: &str = "0f9d3c1e-7a52-4a43-9a2e-5b8f3f1d6c04";
const HOME: &str = "HEARTH_WARM_STAND_IN";
const ARGS: &str = "HEARTH_WARM_STAND_IN_ARGS";

/// No test: the program that the others here talk to.
#[test]
fn stand_in() {
    let Ok(home) = std::env::var(HOME) else { return };
    let args = std::env::var(ARGS).unwrap().replace('"', "");
    let session = args.split_once("--resume ").and_then(|(_, rest)| rest.split(' ').next()).unwrap_or(SESSION);
    let mut it = StandIn { home: home.into(), session: session.into(), mode: "default".into(), model: "fig-1".into(), hook: false, asked: 0 };
    let entry = it.home.join("claude").join("sessions").join(format!("{}.json", std::process::id()));
    std::fs::write(&entry, json!({ "pid": std::process::id(), "sessionId": it.session, "status": "idle" }).to_string()).unwrap();
    it.note(&format!("args {args}"));
    // The test program has begun a line of its own.
    println!();
    while let Some(told) = it.read() {
        match told["type"].as_str() {
            Some("control_request") => {
                it.note("hello");
                it.hook = told["request"]["hooks"].is_object();
            }
            Some("user") => {
                if !it.turn(told["message"]["content"].as_str().unwrap()) {
                    break;
                }
            }
            _ => {}
        }
    }
    let _ = std::fs::remove_file(entry);
    it.note("bye");
}

struct StandIn {
    home: PathBuf,
    session: String,
    mode: String,
    model: String,
    hook: bool,
    asked: u32,
}

impl StandIn {
    fn note(&self, text: &str) {
        let mut log = OpenOptions::new().create(true).append(true).open(self.home.join("told.txt")).unwrap();
        log.write_all(format!("{} {text}\n", std::process::id()).as_bytes()).unwrap();
    }

    fn read(&self) -> Option<Value> {
        let mut line = String::new();
        if std::io::stdin().lock().read_line(&mut line).unwrap() == 0 {
            return None;
        }
        serde_json::from_str(&line).ok()
    }

    fn send(&self, message: Value) {
        let mut out = std::io::stdout().lock();
        writeln!(out, "{message}").unwrap();
        out.flush().unwrap();
    }

    /// Sends a request and gives back its answer.
    fn ask(&mut self, request: Value) -> String {
        self.asked += 1;
        self.send(json!({ "type": "control_request", "request_id": format!("ask-{}", self.asked), "request": request }));
        self.read().map(|v| v.to_string()).unwrap_or_default()
    }

    fn write_down(&self, line: Value) {
        write_down(&self.home, &self.session, &line);
    }

    /// False when it ends by itself after it.
    fn turn(&mut self, message: &str) -> bool {
        self.note(&format!("user {message}"));
        if self.hook {
            let answer = self.ask(json!({ "subtype": "hook_callback", "callback_id": "hearth-shown-in" }));
            self.note(if answer.contains(NOTE) { "was told" } else { "was told nothing" });
            if answer.contains(NOTE) {
                self.write_down(json!({ "type": "attachment", "attachment": { "type": "hook_additional_context", "content": [NOTE] } }));
            }
        }
        self.send(json!({ "type": "system", "subtype": "init", "session_id": self.session, "permissionMode": self.mode, "model": self.model }));
        let (mut failed, mut after) = (false, "");
        for step in message.split(';').map(str::trim) {
            match step.split_once(' ').unwrap_or((step, "")) {
                ("tool", name) => self.send(json!({ "type": "assistant", "message": { "content": [{ "type": "tool_use", "id": "t1", "name": name, "input": {} }] } })),
                ("ask", _) => {
                    let answer = self.ask(json!({ "subtype": "can_use_tool", "tool_name": "Bash", "input": { "command": "ls" } }));
                    self.note(&format!("answer {answer}"));
                }
                ("wait", _) => std::thread::sleep(Duration::from_secs(120)),
                ("fail", _) => failed = true,
                ("mode", mode) => self.mode = mode.into(),
                ("model", model) => self.model = model.into(),
                ("background", _) => {
                    self.send(json!({ "type": "system", "subtype": "background_tasks_changed", "tasks": [{ "task_id": "b1" }] }));
                    after = "end";
                }
                ("chatter", _) => after = "chatter",
                ("late", _) => after = "late",
                _ => {}
            }
        }
        self.write_down(json!({ "type": "user", "message": { "content": message } }));
        let result = format!("{message} by {}", std::process::id());
        self.send(json!({
            "type": "result", "subtype": "success", "is_error": failed, "result": result, "session_id": self.session,
            "usage": { "input_tokens": 10, "output_tokens": 5 }
        }));
        match after {
            "chatter" => {
                std::thread::sleep(Duration::from_secs(1));
                self.send(json!({ "type": "assistant", "message": { "content": [{ "type": "text", "text": "One more thing" }] } }));
            }
            "late" => {
                std::thread::sleep(Duration::from_millis(100));
                self.write_down(json!({ "type": "last-prompt" }));
                self.note("wrote late");
            }
            _ => {}
        }
        after != "end"
    }
}

/// Adds a line to a conversation, as Claude Code does.
fn write_down(home: &Path, session: &str, line: &Value) {
    let file = home.join("claude").join("projects").join("reef").join(format!("{session}.jsonl"));
    OpenOptions::new().create(true).append(true).open(file).unwrap().write_all(format!("{line}\n").as_bytes()).unwrap();
}

/// What the PC says when a holder asks; a test changes it on the way.
struct Pc {
    free_ram_mb: AtomicU32,
    builds_need_mb: AtomicU32,
}

/// A PC on which nobody else has a conversation open. The real one takes seconds to list its processes, and another agent
/// that works on it is no business of a test.
struct NobodyElse;

impl SessionProbe for NobodyElse {
    fn processes(&self) -> Result<Vec<RunningProcess>, String> {
        Ok(Vec::new())
    }

    fn written_at(&self, _: &Path) -> Result<Option<chrono::DateTime<Utc>>, String> {
        Ok(None)
    }

    fn holders(&self, _: &Path) -> Result<Vec<u32>, String> {
        Ok(Vec::new())
    }
}

struct Home {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    paths: HearthPaths,
    pc: Arc<Pc>,
    stays: Duration,
    look_every: Duration,
    settles_within: Duration,
    holders: Mutex<Vec<JoinHandle<()>>>,
}

/// A turn that is over.
struct Turn {
    dir: PathBuf,
    /// It went to a program that waited.
    warm: bool,
    events: Vec<RunEvent>,
    run: LedgerRun,
    outcome: RunOutcome,
}

impl Turn {
    /// The process that answered.
    fn pid(&self) -> u32 {
        self.run.response_preview.rsplit_once(" by ").and_then(|(_, pid)| pid.parse().ok()).unwrap_or_else(|| panic!("{:?}", self.run))
    }
}

impl Home {
    fn new() -> Home {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        for dir in ["project/sub", "elsewhere", "claude/sessions", "claude/projects/reef", "state"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        let paths = HearthPaths {
            agy_brain_dir: root.join("agy"),
            claude_projects_dir: root.join("claude").join("projects"),
            hearth_state_dir: root.join("state"),
            code_roots: Vec::new(),
        };
        let me = std::env::current_exe().unwrap();
        let script = format!(
            "@echo off\r\nset \"{HOME}={}\"\r\nset \"{ARGS}=%*\"\r\n\"{}\" --exact holder::tests_warm::stand_in --nocapture --test-threads=1\r\n",
            root.display(),
            me.display()
        );
        std::fs::write(root.join("claude.cmd"), script).unwrap();
        std::fs::create_dir(root.join("agys")).unwrap();
        crate::acp::tests::agy(&root.join("agys"), "");
        Home {
            _tmp: tmp,
            root,
            paths,
            pc: Arc::new(Pc { free_ram_mb: AtomicU32::new(64_000), builds_need_mb: AtomicU32::new(0) }),
            stays: Duration::from_secs(120),
            look_every: Duration::from_secs(30),
            settles_within: Duration::from_secs(2),
            holders: Mutex::new(Vec::new()),
        }
    }

    fn keep(&self, warm_sessions: u8) {
        let mut config = HearthConfig::load(&self.paths);
        config.warm_sessions = warm_sessions;
        config.save(&self.paths).unwrap();
    }

    fn world(&self) -> World {
        let (root, ram, builds) = (self.root.clone(), Arc::clone(&self.pc), Arc::clone(&self.pc));
        World {
            bin: Box::new(move |provider| {
                let program = if provider == Provider::Google { root.join("agys").join("agy.cmd") } else { root.join("claude.cmd") };
                program.to_string_lossy().into_owned()
            }),
            free_ram_mb: Box::new(move || Some(ram.free_ram_mb.load(Ordering::SeqCst))),
            builds_need_mb: Box::new(move || Some(builds.builds_need_mb.load(Ordering::SeqCst))),
            probe: Box::new(NobodyElse),
            stays: self.stays,
            look_every: self.look_every,
            settles_within: self.settles_within,
        }
    }

    fn request(&self, session: &str, prompt: &str) -> RunRequest {
        RunRequest {
            provider: Provider::Anthropic,
            session_id: Some(session.into()),
            repo: "tide".into(),
            cwd: Some(self.root.join("project")),
            model: None,
            effort: None,
            mode: RunMode::Default,
            tag: None,
            prompt: prompt.into(),
            skip_permissions: false,
            handoff_from: None,
        }
    }

    /// For Antigravity, which answers with its process ("pid").
    fn agy(&self, prompt: &str) -> RunRequest {
        RunRequest { provider: Provider::Google, ..self.request(AGYS, prompt) }
    }

    /// The folders that make an Antigravity ask.
    fn hooks(&self) -> usize {
        std::fs::read_dir(self.paths.hearth_state_dir.join("agy-asks")).into_iter().flatten().count()
    }

    fn task(&self, request: RunRequest) -> HeldTask {
        HeldTask { request, answers: true, sent_at: Utc::now(), model_shown: None }
    }

    /// Sends a message as `start_held` does, with a holder on a thread. True when a program that waited took it.
    fn begin(&self, request: RunRequest) -> (PathBuf, bool) {
        let dir = new_held_dir(&self.paths).unwrap();
        let task = self.task(request);
        let warm = hand_to(&self.paths, &dir, &task);
        if !warm {
            std::fs::write(dir.join(OFFERED), serde_json::to_string(&task).unwrap()).unwrap();
            let (paths, id, world) = (self.paths.clone(), name(&dir), self.world());
            let holder = std::thread::spawn(move || warm::hold(&paths, &id, &world).unwrap());
            self.holders.lock().unwrap().push(holder);
        }
        wait_for("its door", || dir.join(DOOR).exists());
        (dir, warm)
    }

    /// Follows a turn to its end; each question gets `reply`.
    fn end(&self, (dir, warm): (PathBuf, bool), reply: &AskReply) -> Turn {
        let (tx, rx) = channel();
        let at = dir.clone();
        std::thread::spawn(move || follow(&at, LogReader::new(&at), &tx));
        let mut events = Vec::new();
        for event in rx {
            if let RunEvent::Asked(ask) = &event {
                assert!(answer(&dir, &ask.id, reply));
            }
            events.push(event);
        }
        match events.last().cloned() {
            Some(RunEvent::Finished { run, outcome }) => Turn { dir, warm, events, run, outcome },
            other => panic!("it ended with {other:?}; {}", self.told()),
        }
    }

    fn send(&self, request: RunRequest) -> Turn {
        self.end(self.begin(request), &AskReply::Allow)
    }

    fn say(&self, session: &str, prompt: &str) -> Turn {
        self.send(self.request(session, prompt))
    }

    fn told(&self) -> String {
        std::fs::read_to_string(self.root.join("told.txt")).unwrap_or_default()
    }

    /// How often the stand-ins noted this.
    fn count(&self, what: &str) -> usize {
        self.told().lines().filter(|l| l.split_once(' ').is_some_and(|(_, said)| said.starts_with(what))).count()
    }

    fn waits(&self, session: &str) -> bool {
        has_seat(&self.paths, session)
    }

    /// The folder of the only seat.
    fn seat(&self) -> PathBuf {
        let all: Vec<_> = std::fs::read_dir(warm_dir(&self.paths.hearth_state_dir)).unwrap().flatten().map(|e| e.path()).filter(|p| p.join(SEAT).exists()).collect();
        assert_eq!(all.len(), 1, "{all:?}");
        all[0].clone()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        leave_all(&self.paths);
        if std::thread::panicking() {
            return;
        }
        for holder in self.holders.get_mut().unwrap().drain(..) {
            holder.join().unwrap();
        }
    }
}

fn name(dir: &Path) -> String {
    dir.file_name().unwrap().to_string_lossy().into_owned()
}

fn wait_for(what: &str, mut there: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(20);
    while !there() {
        assert!(Instant::now() < until, "never came: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn gone(pid: u32) -> bool {
    !crate::os::is_pid_alive(pid)
}

#[test]
fn the_next_message_goes_to_the_program_that_gave_the_last_answer() {
    let home = Home::new();
    let first = home.say(SESSION, "Sort the shells");
    assert!(!first.warm && home.waits(SESSION), "it waits before the end is told");
    // At once, as somebody does who has the next one ready.
    let second = home.say(SESSION, "And the pearls");
    assert!(second.warm);
    assert_eq!((second.pid(), second.outcome), (first.pid(), RunOutcome::Completed));
    assert!(second.run.response_preview.starts_with("And the pearls"));
    let third = home.say(SESSION, "And the \"rest\"\nof them");
    assert_eq!(third.pid(), first.pid(), "and so on");

    // To everyone else they are three runs, each over.
    assert!(first.dir != second.dir && second.dir != third.dir);
    assert_eq!(second.events.iter().filter(|e| matches!(e, RunEvent::Started { .. })).count(), 1);
    assert_eq!(first.run.tokens.total(), second.run.tokens.total(), "each counts its own tokens");
    wait_for("the last one let go", || held_count(&home.paths) == 0);
    assert!(home.waits(SESSION), "one that waits is no agent at work");
    assert_eq!((home.count("args"), home.count("hello"), home.count("user")), (1, 1, 3));
    assert_eq!((home.count("was told nothing"), home.count("was told")), (2, 3), "about Hearth, once");

    assert!(leave_session(&home.paths, SESSION) && !home.waits(SESSION));
    assert_eq!(home.count("bye"), 1, "it may end by itself");
    assert!(gone(first.pid()) && !leave_session(&home.paths, SESSION));
}

#[test]
fn a_message_that_needs_another_program_gets_a_new_one() {
    let home = Home::new();
    let next = || home.request(SESSION, "And the pearls");
    for other in [
        RunRequest { model: Some("fig-2".into()), ..next() },
        RunRequest { effort: Some("low".into()), ..next() },
        RunRequest { mode: RunMode::Auto, ..next() },
        RunRequest { mode: RunMode::Plan, ..next() },
        RunRequest { cwd: Some(home.root.join("elsewhere")), ..next() },
        RunRequest { tag: Some(PHONE_TAG.into()), ..next() },
        RunRequest { tag: Some(HAND_OVER_TAG.into()), ..next() },
        RunRequest { skip_permissions: true, ..next() },
        RunRequest { prompt: "/model fig-2".into(), ..next() },
    ] {
        let first = home.say(SESSION, "Sort the shells");
        assert!(!first.warm && home.waits(SESSION), "{other:?}");
        let second = home.send(other.clone());
        assert!(!second.warm && second.pid() != first.pid(), "{other:?}");
        assert!(gone(first.pid()), "never two at once: {other:?}");
        leave_all(&home.paths);
    }
    home.say(SESSION, "Sort the shells");
    assert!(!home.say(OTHER, "Another conversation").warm);
}

#[test]
fn a_program_ends_after_a_turn_that_would_go_on_into_the_next() {
    let home = Home::new();
    let does_not_stay = |request: RunRequest, reply: AskReply| {
        let shown = format!("{request:?} {reply:?}");
        let turn = home.end(home.begin(request), &reply);
        assert!(!home.waits(SESSION), "{shown}");
        turn
    };
    for prompt in ["fail", "tool ExitPlanMode", "tool EnterPlanMode", "tool CronCreate", "tool ScheduleWakeup", "tool Monitor", "background"] {
        does_not_stay(home.request(SESSION, prompt), AskReply::Allow);
    }
    does_not_stay(home.request(SESSION, "ask"), AskReply::AllowForTurn);
    for request in [
        RunRequest { mode: RunMode::Plan, ..home.request(SESSION, "x") },
        RunRequest { skip_permissions: true, ..home.request(SESSION, "x") },
        RunRequest { tag: Some(HAND_OVER_TAG.into()), ..home.request(SESSION, "x") },
        home.request(SESSION, "/compact"),
    ] {
        does_not_stay(request, AskReply::Allow);
    }

    let working = home.begin(home.request(SESSION, "wait"));
    wait_for("it works", || home.count("user wait") == 1);
    stop(&working.0);
    assert_eq!(home.end(working, &AskReply::Allow).outcome, RunOutcome::StoppedByUser);
    assert!(!home.waits(SESSION));

    // These leave nothing behind.
    assert_eq!(home.end(home.begin(home.request(SESSION, "ask; tool Read")), &AskReply::Allow).outcome, RunOutcome::Completed);
    assert!(home.waits(SESSION));
}

#[test]
fn a_program_that_comes_back_with_other_permissions_is_ended_before_it_does_anything() {
    let home = Home::new();
    let first = home.say(SESSION, "mode bypassPermissions");
    assert!(home.waits(SESSION));
    let second = home.say(SESSION, "tool Bash");
    assert!(second.warm && matches!(second.outcome, RunOutcome::Failed { .. }), "{:?}", second.outcome);
    assert!(second.run.response_preview.contains("other permissions"), "{:?}", second.run);
    assert!(!second.events.iter().any(|e| matches!(e, RunEvent::Tool(_))));
    assert!(!home.waits(SESSION));
    wait_for("its end", || gone(first.pid()));
    assert_ne!(home.say(SESSION, "Again").pid(), first.pid());
}

#[test]
fn a_program_that_comes_back_with_another_model_is_ended_before_it_does_anything() {
    let home = Home::new();
    let first = home.say(SESSION, "model fig-2");
    assert!(home.waits(SESSION));
    let second = home.say(SESSION, "tool Bash");
    assert!(second.warm && matches!(second.outcome, RunOutcome::Failed { .. }), "{:?}", second.outcome);
    assert!(second.run.response_preview.contains("another model"), "{:?}", second.run);
    assert!(!second.events.iter().any(|e| matches!(e, RunEvent::Tool(_))));
    assert!(!home.waits(SESSION));
    wait_for("its end", || gone(first.pid()));
}

#[test]
fn a_task_runs_once_whatever_becomes_of_the_seats_answer() {
    let home = Home::new();
    let seat = warm_dir(&home.paths.hearth_state_dir).join("fake");
    std::fs::create_dir_all(&seat).unwrap();
    let _holder = claim_alive(&seat).unwrap().unwrap();
    std::fs::write(seat.join(SEAT), json!({ "session": SESSION, "cwd": null, "pids": [], "since": Utc::now() }).to_string()).unwrap();
    let task = home.task(home.request(SESSION, "Sort the shells"));

    // Nobody listens there.
    let dir = new_held_dir(&home.paths).unwrap();
    assert!(!hand_to(&home.paths, &dir, &task));
    assert!(!dir.join(OFFERED).exists() && dir.join(TAKEN_BACK).exists());
    assert!(claim_task(&home.paths, &name(&dir)).is_err(), "it cannot be taken any more");

    // It took the task, and its yes was lost.
    let paths = home.paths.clone();
    let _door = door::open(&seat, move |order| {
        if let Order::Next { run, .. } = order {
            claim_task(&paths, &run).unwrap();
        }
        false
    })
    .unwrap();
    let dir = new_held_dir(&home.paths).unwrap();
    assert!(hand_to(&home.paths, &dir, &task), "nobody else may start it");
    assert!(dir.join(TASK).exists() && !dir.join(TAKEN_BACK).exists());
}

#[test]
fn what_runs_is_what_the_order_says_and_not_what_the_folder_does() {
    let home = Home::new();
    let first = home.say(SESSION, "Sort the shells");
    let dir = new_held_dir(&home.paths).unwrap();
    let changed = home.task(home.request(SESSION, "Empty the reef"));
    std::fs::write(dir.join(OFFERED), serde_json::to_string(&changed).unwrap()).unwrap();
    let task = Box::new(home.task(home.request(SESSION, "And the pearls")));
    assert_eq!(door::tell_within(&home.seat(), Order::Next { run: name(&dir), task }, Duration::from_secs(5)), Some(true));
    wait_for("its door", || dir.join(DOOR).exists());
    let second = home.end((dir, true), &AskReply::Allow);
    assert_eq!(second.pid(), first.pid());
    assert!(second.run.response_preview.starts_with("And the pearls") && home.count("user Empty") == 0);
}

#[test]
fn each_door_takes_its_own_orders_with_its_own_secret() {
    let home = Home::new();
    home.say(SESSION, "Sort the shells");
    let seat = home.seat();
    let next = |run: &str| Order::Next { run: run.into(), task: Box::new(home.task(home.request(SESSION, "And the pearls"))) };
    for order in [
        Order::Stop,
        Order::Say { id: "m1".into(), text: "and this".into() },
        Order::Answer { ask: "ask-1".into(), reply: AskReply::Allow },
        next("../held/other"),
        next("never-offered"),
    ] {
        assert_eq!(door::tell(&seat, order.clone()), Some(false), "{order:?}");
        assert!(home.waits(SESSION), "{order:?}");
    }
    let secret = |dir: &Path| serde_json::from_str::<Value>(&std::fs::read_to_string(dir.join(DOOR)).unwrap()).unwrap()["token"].clone();
    let own = secret(&seat);

    let door = std::fs::read_to_string(seat.join(DOOR)).unwrap();
    std::fs::write(seat.join(DOOR), door.replace(own.as_str().unwrap(), &"0".repeat(64))).unwrap();
    assert_eq!(door::tell(&seat, Order::Leave), Some(false), "without the secret");
    std::fs::write(seat.join(DOOR), door).unwrap();
    assert!(home.waits(SESSION));

    let working = home.begin(home.request(SESSION, "wait"));
    assert!(working.1);
    wait_for("it works", || home.count("user wait") == 1);
    assert_ne!(secret(&working.0), own, "a turn's secret is a new one");
    assert_eq!(door::tell(&working.0, Order::Leave), Some(false));
    assert_eq!(door::tell(&working.0, next("another")), Some(false));
    assert!(!home.waits(SESSION) && !leave_session(&home.paths, SESSION), "a working turn stays");
    stop(&working.0);
    assert_eq!(home.end(working, &AskReply::Allow).outcome, RunOutcome::StoppedByUser);
}

#[test]
fn a_program_that_begins_something_while_it_waits_is_ended_at_once() {
    let home = Home::new();
    let first = home.say(SESSION, "chatter");
    assert!(home.waits(SESSION));
    wait_for("its end", || !home.waits(SESSION) && gone(first.pid()));
    assert_eq!(home.count("bye"), 0, "it was not asked");
    assert_ne!(home.say(SESSION, "And the pearls").pid(), first.pid());
}

#[test]
fn no_more_programs_wait_than_the_settings_allow_and_the_oldest_goes_first() {
    let home = Home::new();
    home.say(SESSION, "One");
    home.say(OTHER, "Two");
    wait_for("the first one gone", || !home.waits(SESSION));
    assert!(home.waits(OTHER));

    home.keep(2);
    home.say(SESSION, "Three");
    home.say(THIRD, "Four");
    wait_for("the oldest gone", || !home.waits(OTHER));
    assert!(home.waits(SESSION) && home.waits(THIRD));

    leave_all(&home.paths);
    assert!(![SESSION, OTHER, THIRD].iter().any(|s| home.waits(s)));
    home.keep(0);
    home.say(SESSION, "Five");
    assert!(!home.waits(SESSION));
}

#[test]
fn a_program_leaves_when_nobody_writes_and_when_the_pc_needs_the_room() {
    let mut short = Home::new();
    short.stays = Duration::from_millis(300);
    let first = short.say(SESSION, "Sort the shells");
    wait_for("its time over", || !short.waits(SESSION));
    assert!(short.count("bye") == 1 && gone(first.pid()));

    let mut home = Home::new();
    home.look_every = Duration::from_millis(50);
    home.say(SESSION, "Sort the shells");
    std::thread::sleep(Duration::from_millis(200));
    assert!(home.waits(SESSION), "it stays while there is room");
    // Just under what builds leave free and a half gigabyte more.
    home.pc.free_ram_mb.store(HearthConfig::default().anvil_keep_ram_mb + 511, Ordering::SeqCst);
    wait_for("memory got short", || !home.waits(SESSION));
    home.say(SESSION, "And the pearls");
    assert!(!home.waits(SESSION), "nor does it begin to wait then");

    home.pc.free_ram_mb.store(64_000, Ordering::SeqCst);
    home.say(SESSION, "And the rest");
    assert!(home.waits(SESSION));
    // A build that leaves enough for both changes nothing; one that needs the room gets it.
    let spare = 64_000 - HearthConfig::default().anvil_keep_ram_mb - 512;
    home.pc.builds_need_mb.store(spare, Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(200));
    assert!(home.waits(SESSION));
    home.pc.builds_need_mb.store(spare + 1, Ordering::SeqCst);
    wait_for("a large build came", || !home.waits(SESSION));
    home.say(SESSION, "Once more");
    assert!(!home.waits(SESSION));
}

#[test]
fn a_conversation_that_went_on_elsewhere_gets_a_new_program() {
    let mut home = Home::new();
    home.settles_within = Duration::ZERO;
    let first = home.say(SESSION, "Sort the shells");
    write_down(&home.root, SESSION, &json!({ "type": "user", "message": { "content": "from a terminal" } }));
    let second = home.say(SESSION, "And the pearls");
    assert!(!second.warm && gone(first.pid()));

    // Somebody has it open beside this one: this test, says the registry.
    assert!(home.waits(SESSION));
    let me = std::process::id();
    let entry = home.root.join("claude").join("sessions").join(format!("{me}.json"));
    std::fs::write(&entry, json!({ "pid": me, "sessionId": SESSION, "status": "idle" }).to_string()).unwrap();
    let dir = new_held_dir(&home.paths).unwrap();
    assert!(!hand_to(&home.paths, &dir, &home.task(home.request(SESSION, "And the rest"))));
    assert!(!home.waits(SESSION));
    std::fs::remove_file(entry).unwrap();
}

#[test]
fn a_program_leaves_by_itself_once_somebody_else_went_on_with_its_conversation() {
    let mut home = Home::new();
    home.settles_within = Duration::ZERO;
    home.look_every = Duration::from_millis(50);
    let first = home.say(SESSION, "Sort the shells");
    std::thread::sleep(Duration::from_millis(200));
    assert!(home.waits(SESSION), "it stays while nobody does");
    write_down(&home.root, SESSION, &json!({ "type": "user", "message": { "content": "from a terminal" } }));
    wait_for("it saw the new line", || !home.waits(SESSION));
    assert!(gone(first.pid()) && home.count("bye") == 1);

    home.say(SESSION, "And the pearls");
    let me = std::process::id();
    let entry = home.root.join("claude").join("sessions").join(format!("{me}.json"));
    std::fs::write(&entry, json!({ "pid": me, "sessionId": SESSION, "status": "idle" }).to_string()).unwrap();
    wait_for("it saw the other one", || !home.waits(SESSION));
    std::fs::remove_file(entry).unwrap();
}

#[test]
fn what_the_program_itself_writes_down_last_is_no_sign_of_somebody_else() {
    let home = Home::new();
    let first = home.say(SESSION, "late");
    wait_for("its last line", || home.count("wrote late") == 1);
    assert_eq!(home.say(SESSION, "And the pearls").pid(), first.pid());
}

#[test]
fn a_program_that_waits_gives_the_conversation_up_and_one_that_works_does_not() {
    use crate::session_guard::claim;
    let home = Home::new();
    let first = home.say(SESSION, "Sort the shells");
    let lock = claim(&home.paths, Provider::Anthropic, SESSION).unwrap_or_else(|busy| panic!("{}", busy.message(false)));
    assert!(!home.waits(SESSION) && gone(first.pid()));
    drop(lock);

    let working = home.begin(home.request(SESSION, "wait"));
    wait_for("it works", || home.count("user wait") == 1);
    assert!(claim(&home.paths, Provider::Anthropic, SESSION).is_err());
    assert!(is_alive(&working.0), "it goes on");
    stop(&working.0);
    home.end(working, &AskReply::Allow);
}

#[test]
fn a_folder_that_is_to_go_is_left_with_all_below_it() {
    let home = Home::new();
    home.send(RunRequest { cwd: Some(home.root.join("project").join("sub")), ..home.request(SESSION, "Sort the shells") });
    leave_under(&home.paths, &home.root.join("elsewhere"));
    leave_under(&home.paths, &home.root.join("proj"));
    assert!(home.waits(SESSION));
    leave_under(&home.paths, &home.root.join("PROJECT"));
    assert!(!home.waits(SESSION));
    std::fs::remove_dir_all(home.root.join("project")).unwrap();
}

#[test]
fn a_queue_that_does_not_answer_counts_as_full_and_none_at_all_as_empty() {
    let home = Home::new();
    assert_eq!(builds_need_mb(&home.paths), Some(0));
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    crate::serve::Endpoint { port, token: "t".into(), pid: std::process::id() }.write(&home.paths).unwrap();
    assert_eq!(builds_need_mb(&home.paths), None);
    // Those that run need all of theirs; of those that wait, one starts at a time.
    assert_eq!(need_of([(true, 3000), (false, 500), (true, 1000), (false, 2000)].into_iter()), 6000);
}

#[test]
fn antigravity_stays_for_the_next_message_too_and_its_hook_goes_only_with_it() {
    let home = Home::new();
    let first = home.send(home.agy("tool run_command a.txt; pid"));
    assert!(!first.warm && home.waits(AGYS) && home.hooks() == 1, "its hook is there while it waits");
    let second = home.send(home.agy("pid"));
    assert!(second.warm && second.outcome == RunOutcome::Completed);
    assert_eq!(second.pid(), first.pid());
    assert!(home.waits(AGYS) && leave_session(&home.paths, AGYS));
    assert!(!home.waits(AGYS));
    wait_for("its end", || gone(first.pid()) && home.hooks() == 0);
}

#[test]
fn a_message_for_antigravity_that_needs_another_program_gets_a_new_one() {
    let home = Home::new();
    for other in [
        RunRequest { model: Some("fig-1".into()), ..home.agy("pid") },
        RunRequest { effort: Some("high".into()), ..home.agy("pid") },
        RunRequest { cwd: Some(home.root.join("elsewhere")), ..home.agy("pid") },
        RunRequest { tag: Some(PHONE_TAG.into()), ..home.agy("pid") },
        RunRequest { tag: Some(HAND_OVER_TAG.into()), ..home.agy("pid") },
    ] {
        let first = home.send(home.agy("pid"));
        assert!(!first.warm && home.waits(AGYS), "{other:?}");
        let second = home.send(other.clone());
        assert!(!second.warm && second.pid() != first.pid(), "{other:?}");
        wait_for("the first one's end", || gone(first.pid()));
        leave_all(&home.paths);
        wait_for("the end of its hook", || home.hooks() == 0);
    }
}

#[test]
fn antigravity_and_claude_share_the_places_to_wait_in() {
    let home = Home::new();
    home.say(SESSION, "Sort the shells");
    home.send(home.agy("pid"));
    wait_for("the first one gone", || !home.waits(SESSION));
    assert!(home.waits(AGYS));
}

#[test]
fn an_antigravity_does_not_wait_when_somebody_else_has_its_conversation_even_alone() {
    let home = Home::new();
    let working = home.begin(home.agy("tool run_command a.txt; pid"));
    // From here on it waits for an answer, which only `end` gives.
    let told = home.root.join("agys").join("told.txt");
    wait_for("it works", || std::fs::read_to_string(&told).is_ok_and(|all| all.contains("session/prompt")));
    // Another one opens the conversation: this test holds its presence lock, and nobody else does.
    let lock = crate::session_guard::agy_presence_lock(&home.paths, AGYS);
    std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
    let held = File::create(&lock).unwrap();
    let me = std::process::id();
    assert_eq!(crate::session_guard::agy_holders(&home.paths, AGYS), Ok(vec![me]));
    let first = home.end(working, &AskReply::Allow);
    assert_eq!(first.outcome, RunOutcome::Completed);
    assert!(!home.waits(AGYS) && parked_pids(&home.paths).is_empty());
    wait_for("its end", || gone(first.pid()) && home.hooks() == 0);
    drop(held);

    home.send(home.agy("pid"));
    let parked = parked_pids(&home.paths);
    assert!(home.waits(AGYS) && parked.len() == 1 && !parked.contains(&me), "{parked:?}");
}

#[test]
fn an_antigravity_that_begins_something_while_it_waits_is_ended_at_once() {
    let home = Home::new();
    let first = home.send(home.agy("later tool; pid"));
    assert!(home.waits(AGYS));
    wait_for("its end", || !home.waits(AGYS) && gone(first.pid()));
    assert_eq!(home.hooks(), 0);
}

#[test]
fn an_antigravity_whose_conversation_went_on_elsewhere_gets_a_new_program() {
    let mut home = Home::new();
    home.settles_within = Duration::ZERO;
    home.look_every = Duration::from_millis(100);
    let first = home.send(home.agy("pid"));
    std::thread::sleep(Duration::from_millis(400));
    assert!(home.waits(AGYS), "it stays while nobody does");
    let transcript = crate::session_guard::agy_transcript(&home.paths, AGYS);
    std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
    std::fs::write(&transcript, "{}\n").unwrap();
    wait_for("it saw the new line", || !home.waits(AGYS));
    assert!(gone(first.pid()));

    // Another one opens it: this test holds its presence lock.
    home.send(home.agy("pid"));
    assert!(home.waits(AGYS));
    let lock = crate::session_guard::agy_presence_lock(&home.paths, AGYS);
    std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
    let held = File::create(&lock).unwrap();
    wait_for("it saw the other one", || !home.waits(AGYS));
    drop(held);
}
