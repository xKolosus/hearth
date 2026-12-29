//! What a phone may do, and who tries it without the right. Over the wire and inside TLS, but where a test says otherwise.

use super::doors::start;
use super::tests::{get, no_probes, pair, paths, project, raw, rec, store, up};
use super::tests_tls::{a_certificate, ask, connect, get as get_tls, paired};
use super::tests_watch::OPEN;
use super::*;
use crate::db::{HearthDb, WorktreeStatus};
use crate::git::{create_task_worktree, git, with_cap, SessionWorktree};
use crate::holder::tests::StandIn;
use crate::holder::HeldTask;
use crate::model::{Provider, SessionRecord, WorkspaceSnapshot};
use crate::model_catalog::ModelOption;
use crate::paths::HearthPaths;
use crate::run_mode::RunMode;
use crate::runner::{sample_ask, RunEvent, RunRequest};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tempfile::TempDir;

/// Notes what it was told to do. It can not do "not yet" the first time.
#[derive(Default)]
struct Told(Mutex<Vec<(String, Act)>>);

impl GatewaySource for Told {
    fn machine_name(&self) -> String {
        "test-box".into()
    }
    fn env(&self) -> Value {
        json!({})
    }
    fn sessions(&self) -> Value {
        json!({})
    }
    fn session(&self, _: &str, _: Option<u64>) -> Option<Value> {
        Some(json!({}))
    }
    fn anvil(&self) -> Value {
        json!({})
    }
    fn usage(&self) -> Value {
        json!({})
    }
    fn stamps(&self) -> Stamps {
        HashMap::new()
    }
    fn act(&self, id: &str, act: Act) -> Done {
        if id != "one" {
            return Err((404, "not found".into()));
        }
        let mut told = self.0.lock().unwrap();
        let is_early = act == Act::Say("not yet".into()) && !told.iter().any(|(_, a)| *a == act);
        told.push((id.into(), act));
        if is_early { Err((503, "busy".into())) } else { Ok(None) }
    }
}

struct Pc {
    _tmp: TempDir,
    p: HearthPaths,
    addr: SocketAddr,
    pin: String,
    token: String,
}

impl Pc {
    fn new(source: impl FnOnce(&HearthPaths) -> Arc<dyn GatewaySource>) -> Pc {
        let tmp = TempDir::new().unwrap();
        let (p, c) = (paths(&tmp), a_certificate());
        let source = source(&p);
        let addr = start("127.0.0.1:0".parse().unwrap(), Gateway::new(store(&p), source), Some(&c)).unwrap();
        let token = paired(addr, &c.fingerprint, &p);
        Pc { _tmp: tmp, p, addr, pin: c.fingerprint, token }
    }
    fn allow(self) -> Pc {
        assert!(store(&self.p).set_level("phone", Level::Full).unwrap());
        self
    }
    fn post_as(&self, token: &str, path: &str, body: &Value) -> (u16, Value) {
        let body = body.to_string();
        let request = format!("POST {path} HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {token}\r\nContent-Length: {}\r\n\r\n{body}", body.len());
        ask(&mut connect(self.addr, &self.pin).unwrap(), &request)
    }
    fn post(&self, path: &str, body: Value) -> (u16, Value) {
        self.post_as(&self.token, path, &body)
    }
    fn page(&self, id: &str) -> Value {
        get_tls(self.addr, &self.pin, &format!("/session?id={id}"), &self.token).1
    }
}

fn say(mark: &str, text: &str) -> Value {
    json!({"id": "one", "mark": mark, "text": text})
}

#[test]
fn only_a_phone_with_the_right_acts_and_only_encrypted() {
    let told = Arc::new(Told::default());
    let pc = Pc::new(|_| told.clone());
    let all = ["/say", "/answer", "/stop", "/worktree/clean", "/worktree/plan", "/worktree/land", "/session/new"];
    for path in all {
        assert_eq!(pc.post(path, say("a", "hello")).0, 403, "{path}: a new phone watches");
        assert_eq!(pc.post_as("not-a-token", path, &say("a", "hello")).0, 401, "{path}");
        assert_eq!(get_tls(pc.addr, &pc.pin, path, &pc.token).0, 405, "{path}");
    }
    // Saying so itself gives it no right.
    assert_eq!(pc.post("/say", json!({"id": "one", "mark": "a", "text": "x", "level": "full"})).0, 403);
    assert_eq!(pc.page("one")["may_act"], false);
    let changes = |pc: &Pc| get_tls(pc.addr, &pc.pin, "/changes", &pc.token).1;
    assert_eq!(changes(&pc)["may_act"], false);
    let pc = pc.allow();
    assert_eq!(pc.page("one")["may_act"], true);
    assert_eq!(changes(&pc)["may_act"], true, "a phone knows it before it opens a conversation");
    assert_eq!(pc.post("/say", say("b", "hello")).0, 200);
    // Taken back on the PC, it is gone at once.
    store(&pc.p).set_level("phone", Level::Watch).unwrap();
    assert_eq!(pc.post("/say", say("c", "hello")).0, 403);
    assert_eq!(told.0.lock().unwrap().len(), 1);

    // Without encryption nobody acts, with the right or not.
    let tmp = TempDir::new().unwrap();
    let (addr, p) = up(&tmp);
    let token = pair(addr, &p, "phone");
    store(&p).set_level("phone", Level::Full).unwrap();
    let body = say("a", "hello").to_string();
    for path in all {
        let (code, v) = raw(addr, format!("POST {path} HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {token}\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes());
        assert_eq!((code, v["error"].as_str()), (403, Some("only over the encrypted connection")), "{path}");
    }
    assert_eq!(get(addr, "/session?id=one", Some(&token)).1["may_act"], false);
}

#[test]
fn what_got_lost_on_the_way_is_not_done_twice() {
    let told = Arc::new(Told::default());
    let pc = Pc::new(|_| told.clone()).allow();
    let first = pc.post("/say", say("same", "hello"));
    assert_eq!((first.0, pc.post("/say", say("same", "hello"))), (200, first.clone()));
    assert_eq!(told.0.lock().unwrap().len(), 1);
    assert_eq!(pc.post("/say", say("other", "hello")).0, 200);
    assert_eq!(told.0.lock().unwrap().len(), 2);
}

#[test]
fn a_mark_stands_for_one_act_and_is_free_again_when_the_pc_could_not_do_it() {
    let told = Arc::new(Told::default());
    let pc = Pc::new(|_| told.clone()).allow();
    assert_eq!(pc.post("/say", say("same", "hello")).0, 200);
    assert_eq!(pc.post("/stop", say("same", "hello")).0, 200);
    assert_eq!(told.0.lock().unwrap()[1].1, Act::Stop, "it was not answered with what became of the message");

    assert_eq!(pc.post("/say", say("early", "not yet")).0, 503);
    let done = pc.post("/say", say("early", "not yet"));
    assert_eq!((done.0, pc.post("/say", say("early", "not yet"))), (200, done.clone()));
    assert_eq!(told.0.lock().unwrap().len(), 4, "tried again once, and not once more");
}

#[test]
fn nonsense_is_refused_and_a_flood_ends() {
    let told = Arc::new(Told::default());
    let pc = Pc::new(|_| told.clone()).allow();
    let long = "x".repeat(4_001);
    for (path, body) in [
        ("/say", json!({})),
        ("/say", json!({"id": "one", "text": "no mark"})),
        ("/say", json!({"id": "one", "mark": "1", "text": "  \u{202e} "})),
        ("/say", json!({"id": "one", "mark": "2", "text": long})),
        ("/say", json!({"id": ["one"], "mark": "3", "text": "x"})),
        ("/answer", json!({"id": "one", "mark": "4", "ask": "r", "reply": "allow_for_ever"})),
        ("/answer", json!({"id": "one", "mark": "5", "ask": "r", "reply": "AllowForTurn"})),
        ("/answer", json!({"id": "one", "mark": "6", "reply": "allow"})),
        ("/answer", json!({"id": "one", "mark": "7", "ask": "r", "reply": "answers", "answers": []})),
        ("/answer", json!({"id": "one", "mark": "8", "ask": "r", "reply": "answers", "answers": ["a", 2]})),
    ] {
        assert_eq!(pc.post(path, body.clone()).0, 400, "{path} {body}");
    }
    assert_eq!(pc.post("/say", json!({"id": "another's", "mark": "9", "text": "x"})), (404, json!({"error": "not found"})));
    assert!(told.0.lock().unwrap().is_empty());
    let codes: Vec<u16> = (0..40).map(|n| pc.post("/say", say(&format!("m{n}"), "hi")).0).collect();
    let done = codes.iter().filter(|c| **c == 200).count();
    assert_eq!((done, codes[39]), (29, 429), "thirty in a minute, the unknown session's among them");
    assert_eq!(told.0.lock().unwrap().len(), done);
    // Hidden marks that turn the reading around do not reach the agent.
    assert!(!format!("{:?}", told.0.lock().unwrap()).contains("202e"));
}

struct NoQueue;

impl QueueSource for NoQueue {
    fn queue(&self, _: bool) -> Option<QueueView> {
        None
    }
}

/// Stores `all_sessions` as serve's scan does.
fn scanned(p: &HearthPaths, all_sessions: Vec<SessionRecord>) {
    let snap = WorkspaceSnapshot {
        generated_at: chrono::Utc::now(),
        repos: Vec::new(),
        all_sessions,
        quota: Vec::new(),
        claims: Vec::new(),
        overlaps: Vec::new(),
        build_lock: None,
        ledger_runs: Vec::new(),
        gallery: Vec::new(),
    };
    HearthDb::open(p).unwrap().sync_snapshot(&snap, &HashMap::new()).unwrap();
}

/// The real source: one session the phone may see, one of a private project.
fn desk() -> Pc {
    desk_with(|_| {})
}

fn desk_with(change: impl Fn(&mut crate::model::SessionRecord)) -> Pc {
    Pc::new(|p| {
        let mut cfg = crate::HearthConfig::default();
        let mut vault = project("D:\\code\\vault", "vault");
        vault.private = true;
        cfg.machine.projects = vec![project(OPEN, "open"), vault];
        no_probes(&mut cfg);
        cfg.save(p).unwrap();
        let mut open = rec("s-open", Some(OPEN), "open");
        change(&mut open);
        scanned(p, vec![open, rec("s-vault", Some("D:\\code\\vault"), "vault")]);
        Arc::new(LiveSource::new(p.clone(), NoQueue))
    })
    .allow()
}

fn until(what: &str, mut there: impl FnMut() -> bool) {
    let t = Instant::now();
    while !there() {
        assert!(t.elapsed() < Duration::from_secs(10), "never came: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_question_is_answered_from_the_phone_once() {
    let pc = desk();
    let run = StandIn::new(&pc.p, "s-open");
    let hidden = StandIn::new(&pc.p, "s-vault");
    let wants = sample_ask("Bash", json!({"command": "cargo test"}), json!([]));
    run.say.send(RunEvent::Asked(Box::new(wants.clone()))).unwrap();
    hidden.say.send(RunEvent::Asked(Box::new(wants.clone()))).unwrap();
    until("the question", || pc.page("s-open")["ask"]["id"] == wants.id.as_str());
    let page = pc.page("s-open");
    assert!(page["ask"]["kind"] == "permission" && page["ask"]["whole"] == true && page["ask"]["detail"].as_str().unwrap().contains("cargo test"), "{page}");
    let list = get_tls(pc.addr, &pc.pin, "/sessions", &pc.token).1;
    assert!(list["sessions"].as_array().unwrap().len() == 1 && list["sessions"][0]["needs_you"] == true, "{list}");

    let allow = |id: &str, mark: &str, ask: &str| pc.post("/answer", json!({"id": id, "mark": mark, "ask": ask, "reply": "allow"})).0;
    assert_eq!(allow("s-vault", "1", &wants.id), 404, "a private project's session is not there");
    assert_eq!(allow("s-open", "2", "another"), 409);
    let wrong = json!({"id": "s-open", "mark": "3", "ask": wants.id, "reply": "answers", "answers": ["yes"]});
    assert_eq!(pc.post("/answer", wrong).0, 400, "words are no permission");
    assert_eq!(allow("s-open", "4", &wants.id), 200);
    assert_eq!(allow("s-open", "5", &wants.id), 409, "once");
    assert_eq!(pc.post("/say", json!({"id": "s-open", "mark": "6", "text": "and the docs"})).0, 200);
    assert_eq!(pc.post("/stop", json!({"id": "s-vault", "mark": "7"})).0, 404);
    assert_eq!(pc.post("/stop", json!({"id": "s-open", "mark": "8"})).0, 200);
    let told = run.told();
    assert!(told.matches("\"behavior\":\"allow\"").count() == 1 && told.contains("and the docs"), "{told}");
    assert_eq!(hidden.told(), "", "nothing reached the private one");
    assert_eq!(pc.post("/stop", json!({"id": "s-open", "mark": "9"})).0, 409);
}

#[test]
fn what_was_stopped_no_longer_looks_at_work() {
    // The record ends with the person's words, which reads like a turn that goes on.
    let pc = desk_with(|s| s.status = crate::model::SessionStatus::Answering);
    let run = StandIn::new(&pc.p, "s-open");
    until("the turn", || pc.page("s-open")["runs_here"] == true);
    assert_eq!(pc.page("s-open")["doing"], "Thinking");
    assert_eq!(pc.post("/stop", json!({"id": "s-open", "mark": "1"})).0, 200);
    drop(run);
    until("its end", || pc.page("s-open")["runs_here"] == false);
    assert_eq!(pc.page("s-open")["doing"], Value::Null);
    let list = get_tls(pc.addr, &pc.pin, "/sessions", &pc.token).1;
    assert_eq!(list["sessions"][0]["doing"], Value::Null, "{list}");
}

#[test]
fn what_the_phone_cannot_show_whole_is_not_allowed_there() {
    let pc = desk();
    let run = StandIn::new(&pc.p, "s-open");
    let long = sample_ask("Bash", json!({"command": format!("echo {} & del x", "a".repeat(7_000))}), json!([]));
    run.say.send(RunEvent::Asked(Box::new(long.clone()))).unwrap();
    until("the question", || pc.page("s-open")["ask"]["whole"] == false);
    let answer = |mark: &str, reply: &str| pc.post("/answer", json!({"id": "s-open", "mark": mark, "ask": long.id, "reply": reply, "text": "no"})).0;
    assert_eq!(answer("1", "allow"), 409);
    assert_eq!(answer("2", "deny"), 200);
    let several = sample_ask("AskUserQuestion", json!({"questions": [
        {"question": "Colour?", "options": [{"label": "Red", "description": "Warm"}, {"label": "Blue", "description": ""}]},
        {"question": "Size?", "options": [{"label": "S", "description": ""}]}]}), json!([]));
    run.say.send(RunEvent::Asked(Box::new(several.clone()))).unwrap();
    until("the questions", || pc.page("s-open")["ask"]["questions"][0]["options"][0]["means"] == "Warm");
    let give = |mark: &str, all: Value| pc.post("/answer", json!({"id": "s-open", "mark": mark, "ask": several.id, "reply": "answers", "answers": all})).0;
    assert_eq!(give("3", json!(["Red"])), 400, "an answer for each");
    assert_eq!(give("4", json!(["Red", "S"])), 200);
    let told = run.told();
    assert!(!told.contains("\"behavior\":\"allow\",\"updatedInput\":{\"command\"") && told.contains("Red"), "{told}");
}

#[test]
fn a_turn_that_does_not_ask_first_takes_words_from_a_phone_that_may_answer() {
    let pc = desk();
    let run = StandIn::in_mode(&pc.p, "s-open", crate::run_mode::RunMode::Auto);
    let (code, v) = pc.post("/say", json!({"id": "s-open", "mark": "1", "text": "And the tests"}));
    assert_eq!(code, 200, "{v}");
    assert_eq!(pc.post("/stop", json!({"id": "s-open", "mark": "2"})).0, 200);
    let told = run.told();
    assert!(told.contains("And the tests"), "{told}");
}

#[test]
fn what_a_request_allows_besides_is_shown_with_it() {
    let pc = desk();
    let run = StandIn::new(&pc.p, "s-open");
    let ask = sample_ask("Bash", json!({"command": "ls", "description": "List", "dangerouslyDisableSandbox": true, "run_in_background": false}), json!([]));
    run.say.send(RunEvent::Asked(Box::new(ask))).unwrap();
    until("the question", || pc.page("s-open")["ask"]["whole"] == true);
    assert_eq!(pc.page("s-open")["ask"]["detail"], "ls\n\ndangerouslyDisableSandbox: true");
    pc.post("/stop", json!({"id": "s-open", "mark": "1"}));
    run.told();
}

/// A link inside a project the phone may see, to the private one.
#[cfg(windows)]
#[test]
fn a_link_into_a_private_project_opens_no_way_there() {
    let tmp = TempDir::new().unwrap();
    let (open, vault) = (tmp.path().join("open"), tmp.path().join("vault"));
    std::fs::create_dir_all(&open).unwrap();
    std::fs::create_dir_all(vault.join("notes")).unwrap();
    let made = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).args([open.join("in"), vault.clone()]).output().unwrap();
    assert!(made.status.success());
    let text = |p: &std::path::Path| p.to_string_lossy().to_string();
    let mut private = project(&text(&vault), "vault");
    private.private = true;
    let projects = [project(&text(&open), "open"), private];
    let all = [rec("s1", Some(&text(&open)), "open"), rec("s2", Some(&text(&open.join("in").join("notes"))), "open"), rec("s3", None, "vault")];
    let rows = session_rows(&all, &projects, chrono::Utc::now());
    let seen: Vec<&str> = rows["sessions"].as_array().unwrap().iter().filter_map(|s| s["id"].as_str()).collect();
    assert_eq!(seen, ["s1"]);
}

#[test]
fn a_session_in_use_elsewhere_gets_the_message_in_its_inbox() {
    let record = TempDir::new().unwrap();
    let record = record.path().join("s-open.jsonl");
    let works_in = |mode: &str| std::fs::write(&record, format!("{}\n", json!({"type": "user", "permissionMode": mode}))).unwrap();
    works_in("default");
    let pc = desk_with(|s| s.source_path = Some(record.clone()));
    // Another Hearth run has it.
    let me = std::process::id();
    let _lock = crate::session_guard::try_lock(&pc.p.hearth_state_dir, "s-open", (me, crate::os::process_started_filetime(me))).unwrap();
    let (code, v) = pc.post("/say", json!({"id": "s-open", "mark": "1", "text": "How far is it?"}));
    assert!(code == 200 && v["note"].as_str().unwrap().contains("open in another app"), "{code} {v}");
    let mail = HearthDb::open(&pc.p).unwrap().read_inbox("s-open", true, false, chrono::Utc::now()).unwrap();
    assert!(mail.len() == 1 && mail[0].body.contains("How far is it?"));
    assert!(!pc.p.hearth_state_dir.join("held").exists(), "no second copy was started");
    // One that goes ahead without asking takes them too: its person let this phone answer.
    works_in("auto");
    let (code, v) = pc.post("/say", json!({"id": "s-open", "mark": "2", "text": "And the rest?"}));
    assert_eq!(code, 200, "{v}");
    assert_eq!(HearthDb::open(&pc.p).unwrap().read_inbox("s-open", true, false, chrono::Utc::now()).unwrap().len(), 2);
}

#[test]
fn a_phones_words_wait_for_antigravity_that_is_open_elsewhere_as_the_pcs_do() {
    let pc = desk_with(|s| s.provider = crate::model::Provider::Google);
    let me = std::process::id();
    let _lock = crate::session_guard::try_lock(&pc.p.hearth_state_dir, "s-open", (me, crate::os::process_started_filetime(me))).unwrap();
    assert_eq!(pc.post("/say", json!({"id": "s-open", "mark": "1", "text": "How far is it?"})).0, 200);
    assert_eq!(HearthDb::open(&pc.p).unwrap().read_inbox("s-open", true, false, chrono::Utc::now()).unwrap().len(), 1);
    assert!(!pc.p.hearth_state_dir.join("held").exists(), "no second copy was started");
}

/// However much other phones send meanwhile, and however much of it is refused.
#[test]
fn a_retry_is_done_once_whatever_other_phones_send() {
    let told = Arc::new(Told::default());
    let pc = Pc::new(|_| told.clone()).allow();
    let others: Vec<String> = (2..=3)
        .map(|n| {
            let token = paired(pc.addr, &pc.pin, &pc.p);
            assert!(store(&pc.p).set_level(&format!("phone-{n}"), Level::Full).unwrap());
            token
        })
        .collect();
    assert_eq!(pc.post("/say", say("same", "send the invoice")).0, 200);
    for (n, token) in others.iter().enumerate() {
        for m in 0..30 {
            assert_eq!(pc.post_as(token, "/stop", &json!({"id": "no-such", "mark": format!("{n}-{m}")})).0, 404);
        }
    }
    for m in 0..4 {
        assert_eq!(pc.post("/stop", json!({"id": "no-such", "mark": format!("own-{m}")})).0, 404);
    }
    assert_eq!(pc.post("/say", say("same", "send the invoice")).0, 200);
    assert_eq!(told.0.lock().unwrap().len(), 1);
}

/// Two projects with a git repository each: the phone sees one, but for a folder in it, and the other is private. What
/// a run would do, the test does.
struct Shop {
    pc: Pc,
    root: PathBuf,
    vault: PathBuf,
    begun: Arc<Mutex<Vec<RunRequest>>>,
}

fn git_in(at: &Path, args: &[&str]) -> String {
    git(at, args).unwrap()
}

fn commit(at: &Path, file: &str, text: &str) {
    std::fs::create_dir_all(at.join(file).parent().unwrap()).unwrap();
    std::fs::write(at.join(file), text).unwrap();
    git_in(at, &["add", "-A"]);
    git_in(at, &["commit", "-q", "-m", "work"]);
}

fn repo(at: &Path) {
    std::fs::create_dir_all(at).unwrap();
    git_in(at, &["init", "-q", "-b", "main"]);
    for (key, value) in [("user.name", "t"), ("user.email", "t@t"), ("core.autocrlf", "false")] {
        git_in(at, &["config", key, value]);
    }
    commit(at, "app.rs", "one\ntwo\nthree\n");
    commit(at, "diary/old.txt", "a day at sea, in enough words to be known again when it is moved\n");
}

fn known_as(id: &str) -> Vec<RunEvent> {
    vec![RunEvent::Started { provider: Provider::Anthropic, repo: "shop".into() }, RunEvent::SessionKnown(id.into())]
}

impl Shop {
    fn new() -> Shop {
        Shop::with(|_| known_as("new-1"))
    }

    fn with(run: impl Fn(&RunRequest) -> Vec<RunEvent> + Send + Sync + 'static) -> Shop {
        let begun: Arc<Mutex<Vec<RunRequest>>> = Arc::default();
        let noted = Arc::clone(&begun);
        let pc = Pc::new(|p| {
            let top = p.hearth_state_dir.parent().unwrap();
            let at = |name: &str| top.join(name).to_string_lossy().to_string();
            repo(&top.join("shop"));
            repo(&top.join("vault"));
            let private = |path: &str, name: &str| crate::machine::MachineProject { private: true, ..project(path, name) };
            let mut cfg = crate::HearthConfig::default();
            cfg.machine.projects = vec![
                project(&at("shop"), "shop"),
                private(&at("shop/diary"), "diary"),
                private(&at("vault"), "vault"),
                project(&at("shop"), "twin"),
                project(&at("elsewhere"), "twin"),
            ];
            no_probes(&mut cfg);
            cfg.google.enabled = true;
            for provider in [&mut cfg.google, &mut cfg.anthropic] {
                provider.binary_path = "no-such-program-of-hearths-tests".into();
            }
            cfg.save(p).unwrap();
            std::fs::write(top.join(".credentials.json"), "SIGN-IN-MARK").unwrap();
            let large = ModelOption { efforts: Some(vec!["low".into(), "high".into(), "odd".into()]), ..ModelOption::new("test-large", "Test Large") };
            let small = ModelOption { efforts: Some(Vec::new()), older: true, ..ModelOption::new("test-small", "Test Small") };
            crate::save_models(&p.hearth_state_dir, Provider::Anthropic, &[large, small], chrono::Utc::now()).unwrap();
            let live = LiveSource::new(p.clone(), NoQueue).beginning_with(move |_, task| {
                let (tx, events) = channel();
                for event in run(&task.request) {
                    tx.send(event).unwrap();
                }
                noted.lock().unwrap().push(task.request);
                Ok(events)
            });
            Arc::new(live)
        })
        .allow();
        let top = pc.p.hearth_state_dir.parent().unwrap().to_path_buf();
        Shop { root: top.join("shop"), vault: top.join("vault"), pc, begun }
    }

    /// No answer, a refusal least of all, may name a folder of this PC or pass on what git said.
    fn post(&self, path: &str, body: Value) -> (u16, Value) {
        let (code, v) = self.pc.post(path, body);
        let (text, tmp) = (v.to_string(), self.root.parent().unwrap().file_name().unwrap().to_string_lossy().to_string());
        for leak in [tmp.as_str(), "worktrees", ":\\\\", ":/", "fatal", "git ", "diary", "old.txt"] {
            assert!(!text.contains(leak), "{path} tells {leak}: {text}");
        }
        (code, v)
    }

    fn copy_of(&self, project: &Path, title: &str) -> SessionWorktree {
        create_task_worktree(&self.pc.p.hearth_state_dir.join("worktrees"), "hearth/", project, title).unwrap().1
    }

    fn copy(&self, title: &str) -> SessionWorktree {
        self.copy_of(&self.root, title)
    }

    fn plan(&self, branch: &str) -> (u16, Value) {
        self.post("/worktree/plan", json!({"id": "shop", "branch": branch}))
    }

    /// Brings `branch` in as `plan` showed it.
    fn land(&self, mark: &str, branch: &str, plan: &Value) -> (u16, Value) {
        self.post("/worktree/land", json!({"id": "shop", "mark": mark, "branch": branch, "expected_head": plan["head"], "expected_base_head": plan["base_head"]}))
    }

    /// The two commits as they are, for one that was given no plan.
    fn heads(&self, copy: &SessionWorktree) -> Value {
        json!({"head": git_in(&copy.path, &["rev-parse", "HEAD"]), "base_head": git_in(&self.root, &["rev-parse", "main"])})
    }

    fn branches(&self) -> String {
        git_in(&self.root, &["branch", "--list", "hearth/*"])
    }
}

#[test]
fn a_phone_that_only_watches_reads_the_models_and_nothing_of_where_they_are() {
    let shop = Shop::new();
    let pc = &shop.pc;
    store(&pc.p).set_level("phone", Level::Watch).unwrap();
    let (code, v) = get_tls(pc.addr, &pc.pin, "/models", &pc.token);
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["providers"].as_array().unwrap().len(), 2, "those that are on, and Claude: {v}");
    let of = |name: &str| v["providers"].as_array().unwrap().iter().find(|p| p["provider"] == name).unwrap().clone();
    assert_eq!(
        of("anthropic"),
        json!({
            "provider": "anthropic", "label": "Claude", "startable": true, "installed": false, "logged_in": true, "stale": false,
            "efforts": ["low", "medium", "high", "xhigh", "max"],
            "models": [
                {"id": "test-large", "label": "Test Large", "efforts": ["low", "high"], "older": false},
                {"id": "test-small", "label": "Test Small", "efforts": [], "older": true},
            ],
        })
    );
    let google = of("google");
    assert_eq!((&google["startable"], &google["stale"], &google["models"]), (&json!(false), &json!(true), &json!([])));
    assert!(!v.to_string().contains("SIGN-IN-MARK") && !v.to_string().contains("no-such-program"), "{v}");
    assert_eq!(get_tls(pc.addr, &pc.pin, "/models", "not-a-token").0, 401);
    assert_eq!(pc.post("/models", json!({})).0, 405);

    // A day later the list counts as old. It is told all the same.
    let long_ago = chrono::Utc::now() - chrono::Duration::hours(30);
    let key = format!("ghp_{}", "Ab3dEf6hIj9kLm2nOp5qRs8t");
    crate::save_models(&pc.p.hearth_state_dir, Provider::Anthropic, &[ModelOption::new("test-next", &key)], long_ago).unwrap();
    crate::save_models(&pc.p.hearth_state_dir, Provider::Google, &[ModelOption::new("test-other", "Test Other")], chrono::Utc::now()).unwrap();
    let v = get_tls(pc.addr, &pc.pin, "/models", &pc.token).1;
    let google = v["providers"].as_array().unwrap().iter().find(|p| p["provider"] == "google").unwrap();
    assert_eq!((&google["stale"], &google["models"]), (&json!(false), &json!([])), "a list that no phone can choose from is not sent");
    let claude = v["providers"].as_array().unwrap().iter().find(|p| p["provider"] == "anthropic").unwrap();
    assert_eq!((&claude["stale"], &claude["models"][0]["id"], &claude["models"][0]["label"]), (&json!(true), &json!("test-next"), &json!("[hidden]")));
    assert_eq!(claude["models"][0]["efforts"], claude["efforts"], "the list says nothing of its levels");
}

#[test]
fn a_new_session_begins_once_and_always_asks_before_it_acts() {
    let shop = Shop::new();
    let wanted = json!({
        "id": "shop", "mark": "one", "provider": "anthropic", "model": "test-large", "effort": "high", "worktree": true,
        "prompt": "Fix the\u{202e} till\nand the door", "skip_permissions": true, "mode": "auto", "tag": "mine", "session_id": "s", "cwd": "C:\\",
    });
    let first = shop.post("/session/new", wanted.clone());
    assert_eq!(first.0, 200, "{first:?}");
    assert_eq!((&first.1["done"], &first.1["session_id"], &first.1["branch"]), (&json!(true), &json!("new-1"), &json!("hearth/fix-the-till")));
    assert_eq!(shop.post("/session/new", wanted), first, "the same mark: the same answer");
    let begun = shop.begun.lock().unwrap().clone();
    assert_eq!(begun.len(), 1, "and no second session");
    let run = &begun[0];
    assert!(!run.skip_permissions, "whatever the phone says");
    assert_eq!((run.provider, run.mode, run.session_id.as_deref()), (Provider::Anthropic, RunMode::Default, None));
    assert_eq!(run.tag.as_deref(), Some(crate::runner::PHONE_TAG));
    assert_eq!((run.model.as_deref(), run.effort.as_deref(), run.prompt.as_str(), run.repo.as_str()), (Some("test-large"), Some("high"), "Fix the till\nand the door", "shop"));
    let place = run.cwd.clone().unwrap();
    assert_eq!(git_in(&place, &["branch", "--show-current"]), "hearth/fix-the-till");
    let kept = HearthDb::open(&shop.pc.p).unwrap().find_worktree_by_path(&place).unwrap().unwrap();
    assert_eq!((kept.session_id.as_deref(), kept.status), (Some("new-1"), WorktreeStatus::Active));
    let projects = get_tls(shop.pc.addr, &shop.pc.pin, "/projects", &shop.pc.token).1;
    assert!(projects.to_string().contains("hearth/fix-the-till"), "{projects}");

    // Without a copy it works in the project's folder, with what the program takes by itself.
    let (code, v) = shop.post("/session/new", json!({"id": "shop", "mark": "two", "prompt": "Look around"}));
    assert_eq!((code, &v["session_id"], &v["branch"]), (200, &json!("new-1"), &Value::Null), "{v}");
    let run = shop.begun.lock().unwrap()[1].clone();
    assert_eq!((run.cwd, run.model, run.effort, run.skip_permissions), (Some(shop.root.clone()), None, None, false));
}

#[test]
fn a_new_session_that_may_not_begin_leaves_nothing_behind() {
    let shop = Shop::new();
    let mut mark = 0;
    let mut ask = |change: Value| {
        mark += 1;
        let mut body = json!({"id": "shop", "mark": format!("m{mark}"), "prompt": "Fix the till", "worktree": true});
        body.as_object_mut().unwrap().extend(change.as_object().unwrap().clone());
        shop.post("/session/new", body)
    };
    for id in ["vault", "diary", "twin", "nobody's", "..", "shop/diary"] {
        assert_eq!(ask(json!({"id": id})), (404, json!({"error": "not found"})), "{id}");
    }
    for provider in ["google", "openrouter", "claude", "nonsense"] {
        assert_eq!(ask(json!({"provider": provider})).0, 409, "{provider}");
    }
    for odd in [
        json!({"model": "test"}),
        json!({"model": "TEST-LARGE"}),
        json!({"model": " test-large"}),
        json!({"model": "--dangerously-skip-permissions"}),
        json!({"model": 7}),
        json!({"model": "test-large", "effort": "max"}),
        json!({"model": "test-large", "effort": "odd"}),
        json!({"model": "test-small", "effort": "low"}),
        json!({"effort": "none"}),
        json!({"effort": ["high"]}),
        json!({"provider": 7}),
        json!({"worktree": "yes"}),
        json!({"prompt": ""}),
        json!({"prompt": " \u{202e}\u{200b} "}),
        json!({"prompt": "x".repeat(4_001)}),
        json!({"prompt": ["x"]}),
        json!({"mark": ""}),
        json!({"id": ""}),
    ] {
        assert_eq!(ask(odd.clone()).0, 400, "{odd}");
    }
    assert!(shop.begun.lock().unwrap().is_empty());
    assert_eq!(shop.branches(), "", "no copy was made for any of them");

    // It counts with all else that a phone does.
    let shop = Shop::new();
    for n in 0..30 {
        assert_eq!(shop.pc.post("/stop", json!({"id": "no-such", "mark": format!("s{n}")})).0, 404);
    }
    assert_eq!(shop.post("/session/new", json!({"id": "shop", "mark": "late", "prompt": "Hello"})).0, 429);
    assert!(shop.begun.lock().unwrap().is_empty());
}

/// Its first question comes within seconds, and the next scan may come later.
#[test]
fn a_new_session_is_there_and_is_answered_before_any_scan() {
    let shop = Shop::new();
    let pc = &shop.pc;
    let read = |path: &str| get_tls(pc.addr, &pc.pin, path, &pc.token);
    let listed = || -> Vec<String> {
        let all = read("/sessions").1;
        all["sessions"].as_array().unwrap().iter().map(|s| format!("{} {}", s["id"].as_str().unwrap(), s["title"].as_str().unwrap())).collect()
    };
    assert_eq!(read("/session?id=new-1").0, 404);
    let begun = shop.post("/session/new", json!({"id": "shop", "mark": "1", "prompt": "Fix the till\nand the door"}));
    assert_eq!((begun.0, &begun.1["session_id"]), (200, &json!("new-1")));
    let (code, page) = read("/session?id=new-1");
    assert_eq!((code, &page["title"], &page["project"], &page["doing"], &page["items"]), (200, &json!("Fix the till"), &json!("shop"), &json!("Thinking"), &json!([])), "{page}");
    assert_eq!(listed(), ["new-1 Fix the till"]);

    let run = StandIn::new(&pc.p, "new-1");
    let wants = sample_ask("Bash", json!({"command": "cargo test"}), json!([]));
    run.say.send(RunEvent::Asked(Box::new(wants.clone()))).unwrap();
    until("the question", || pc.page("new-1")["ask"]["id"] == wants.id.as_str());
    assert_eq!(read("/sessions").1["sessions"][0]["needs_you"], true);

    // Made private on the PC, it is gone from the next answer, and so is every way to it.
    let set_private = |private: bool| {
        let mut cfg = crate::HearthConfig::load(&pc.p);
        cfg.machine.projects.iter_mut().filter(|p| Path::new(&p.path) == shop.root).for_each(|p| p.private = private);
        cfg.save(&pc.p).unwrap();
    };
    let allow = |mark: &str| shop.post("/answer", json!({"id": "new-1", "mark": mark, "ask": wants.id, "reply": "allow"})).0;
    set_private(true);
    assert_eq!((read("/session?id=new-1").0, read("/diff?id=new-1").0, allow("2")), (404, 404, 404));
    assert_eq!(shop.post("/stop", json!({"id": "new-1", "mark": "3"})).0, 404);
    assert!(listed().is_empty());
    set_private(false);

    assert_eq!(allow("4"), 200);
    assert_eq!(shop.post("/stop", json!({"id": "new-1", "mark": "5"})).0, 200);
    let told = run.told();
    assert_eq!(told.matches("\"behavior\":\"allow\"").count(), 1, "{told}");

    // From the first scan on, that is what is shown.
    scanned(&pc.p, vec![rec("new-1", Some(&shop.root.to_string_lossy()), "shop")]);
    until("the scan", || listed() == ["new-1 Fix the shop"]);
}

#[test]
fn a_phone_begins_only_so_many_sessions_in_a_minute() {
    let shop = Shop::new();
    let ask = |mark: &str, id: &str| shop.post("/session/new", json!({"id": id, "mark": mark, "prompt": "Hello"}));
    for n in 0..6 {
        assert_eq!(ask(&format!("none-{n}"), "vault").0, 404, "what never began does not count");
    }
    for n in 0..5 {
        assert_eq!(ask(&format!("m{n}"), "shop").0, 200);
    }
    let (code, v) = ask("late", "shop");
    assert!(code == 429 && v["error"].as_str().unwrap().contains("new sessions"), "{code} {v}");
    assert_eq!(shop.begun.lock().unwrap().len(), 5);
    assert_eq!(shop.post("/stop", json!({"id": "no-such", "mark": "s"})).0, 404, "all else goes on");
    let other = paired(shop.pc.addr, &shop.pc.pin, &shop.pc.p);
    assert!(store(&shop.pc.p).set_level("phone-2", Level::Full).unwrap());
    assert_eq!(shop.pc.post_as(&other, "/session/new", &json!({"id": "shop", "mark": "m0", "prompt": "Hello"})).0, 200, "each phone for itself");
}

#[test]
fn a_phone_begins_no_session_while_three_runs_of_phones_go_on() {
    let shop = Shop::new();
    let p = &shop.pc.p;
    let ask = |mark: &str| shop.post("/session/new", json!({"id": "shop", "mark": mark, "prompt": "Hello"}));
    let mut runs: Vec<StandIn> = ["a", "b", "c"].iter().map(|id| StandIn::new(p, id)).collect();
    assert_eq!(ask("1").0, 200, "those that the person began on the PC do not count");
    for dir in std::fs::read_dir(p.hearth_state_dir.join("held")).unwrap().flatten() {
        let task = dir.path().join("task.json");
        let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&task).unwrap()).unwrap();
        v["request"]["tag"] = json!(crate::runner::PHONE_TAG);
        std::fs::write(&task, v.to_string()).unwrap();
    }
    let (code, v) = ask("2");
    assert!(code == 429 && v["error"].as_str().unwrap().contains("Wait for one to end"), "{code} {v}");
    assert_eq!(shop.begun.lock().unwrap().len(), 1);
    runs.pop().unwrap().told();
    assert_eq!(ask("2").0, 200, "with the same mark, once there is room");
    runs.into_iter().for_each(|run| drop(run.told()));
}

/// Hearth's own program waits with the conversation open: the message is for that one, not for the inbox.
#[test]
fn a_message_goes_to_the_program_that_waits_for_it() {
    let shop = Shop::new();
    let p = &shop.pc.p;
    scanned(p, vec![rec("s-warm", Some(&shop.root.to_string_lossy()), "shop")]);
    let me = std::process::id();
    let _lock = crate::session_guard::try_lock(&p.hearth_state_dir, "s-warm", (me, crate::os::process_started_filetime(me))).unwrap();
    let seat = p.hearth_state_dir.join("warm").join("one");
    std::fs::create_dir_all(&seat).unwrap();
    std::fs::write(seat.join("seat.json"), json!({"session": "s-warm", "cwd": shop.root, "pids": [], "since": chrono::Utc::now()}).to_string()).unwrap();
    let alive = std::fs::File::create(seat.join("alive.lock")).unwrap();
    alive.lock().unwrap();
    let (code, v) = shop.post("/say", json!({"id": "s-warm", "mark": "1", "text": "And the tests"}));
    assert_eq!((code, &v["note"]), (200, &Value::Null), "{v}");
    let begun = shop.begun.lock().unwrap().clone();
    assert_eq!((begun.len(), begun[0].session_id.as_deref(), begun[0].prompt.as_str()), (1, Some("s-warm"), "And the tests"));
    assert!(HearthDb::open(p).unwrap().read_inbox("s-warm", true, false, chrono::Utc::now()).unwrap().is_empty());
}

#[test]
fn a_copy_goes_again_when_its_session_does_not_begin_unless_something_was_done_there() {
    let shop = Shop::with(|run| {
        if run.prompt.contains("write") {
            std::fs::write(run.cwd.as_ref().unwrap().join("new.txt"), "not to be lost").unwrap();
        }
        vec![RunEvent::Failed(format!("fatal: could not start in {}", run.cwd.as_ref().unwrap().display()))]
    });
    let ask = |mark: &str, prompt: &str| shop.post("/session/new", json!({"id": "shop", "mark": mark, "prompt": prompt, "worktree": true}));
    let failed = ask("1", "Fix the till");
    assert_eq!(failed.0, 409);
    assert_eq!(ask("1", "Fix the till"), failed, "it is not tried again by itself");
    let place = shop.begun.lock().unwrap()[0].cwd.clone().unwrap();
    assert!(!place.exists() && shop.branches().is_empty());
    assert_eq!(HearthDb::open(&shop.pc.p).unwrap().find_worktree_by_path(&place).unwrap().unwrap().status, WorktreeStatus::Cleaned);

    assert_eq!(ask("2", "write it down").0, 409);
    let place = shop.begun.lock().unwrap()[1].cwd.clone().unwrap();
    assert!(place.join("new.txt").exists() && shop.branches().contains("hearth/write-it-down"));
}

#[test]
fn work_is_brought_into_main_once_and_as_it_was_shown() {
    let shop = Shop::new();
    let copy = shop.copy("Fix the till");
    commit(&copy.path, "till.rs", "till\n");
    let (code, plan) = shop.plan(&copy.branch);
    assert_eq!(code, 200, "{plan}");
    let heads = shop.heads(&copy);
    assert_eq!(
        plan,
        json!({
            "project": "shop", "branch": "hearth/fix-the-till", "into": "main", "head": heads["head"], "base_head": heads["base_head"],
            "commits": 1, "newer": 0, "uncommitted": 0, "files": [{"path": "till.rs", "added": 1, "removed": 0}], "total_files": 1,
            "clashes": [], "blocked": null, "ready": true,
        })
    );
    assert!(!shop.root.join("till.rs").exists(), "looking changes nothing");

    let without = json!({"id": "shop", "mark": "0", "branch": copy.branch, "expected_head": plan["head"]});
    assert_eq!(shop.post("/worktree/land", without).0, 400, "both commits, or it does not begin");
    let done = shop.land("1", &copy.branch, &plan);
    assert_eq!((done.0, &done.1["done"], &done.1["into"], &done.1["note"]), (200, &json!(true), &json!("main"), &json!("Brought 1 file into main.")), "{done:?}");
    assert!(shop.root.join("till.rs").exists());
    assert_eq!(shop.land("1", &copy.branch, &plan), done, "the same mark: the same answer");
    assert_eq!(shop.land("2", &copy.branch, &plan).0, 409, "main has moved since");
    let (_, again) = shop.plan(&copy.branch);
    assert_eq!((&again["ready"], &again["total_files"]), (&json!(false), &json!(0)));
    assert_eq!(shop.land("3", &copy.branch, &again).0, 409, "nothing is left");
    let left = std::fs::read_dir(&shop.pc.p.hearth_state_dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("phone-landing"));
    assert_eq!(left.count(), 0, "what git wrote to look is gone");
}

#[test]
fn a_second_branch_is_refused_and_not_waited_for_while_one_is_brought_in() {
    let shop = Shop::new();
    let live = LiveSource::new(shop.pc.p.clone(), NoQueue);
    let wanted = Landable { branch: "hearth/x".into(), head: "a".repeat(40), base_head: "b".repeat(40) };
    let first = live.landing_now();
    let refused = live.land_worktree("shop", wanted.clone());
    assert_eq!(refused, Err((409, "Another branch is being brought in right now. Try again in a moment.".into())));
    drop(first);
    assert_eq!(live.land_worktree("shop", wanted).unwrap_err().0, 404);
}

/// It said that main stayed as it was, while main's folder was half merged.
#[test]
fn a_merge_that_was_stopped_halfway_is_told_as_that_and_names_no_folder() {
    let shop = Shop::new();
    let copy = shop.copy("Fix the till");
    commit(&copy.path, "till.rs", "till\n");
    commit(&shop.root, "main.rs", "main\n");
    // git cannot take the merge back when it is stopped in this hook.
    let hooks = shop.root.join(".git").join("hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    std::fs::write(hooks.join("pre-merge-commit"), "#!/bin/sh\nsleep 60\n").unwrap();
    let heads = shop.heads(&copy);
    let at = |key: &str| heads[key].as_str().unwrap().to_string();
    let wanted = Landable { branch: copy.branch.clone(), head: at("head"), base_head: at("base_head") };
    let live = LiveSource::new(shop.pc.p.clone(), NoQueue);
    let refused = with_cap("merge", Duration::from_secs(5), || live.land_worktree("shop", wanted));
    assert_eq!(refused, Err((409, "The merge was stopped halfway. Look at main on the PC.".into())));
}

#[test]
fn what_a_program_left_behind_that_was_ended_goes_at_the_next_start() {
    let tmp = TempDir::new().unwrap();
    let p = paths(&tmp);
    // The first number is one that no process has.
    let names = ["phone-landing-4294967292-0", "phone-landing-", "phone-landings", "held"];
    for name in names {
        std::fs::create_dir_all(p.hearth_state_dir.join(name).join("ab")).unwrap();
    }
    let _live = LiveSource::new(p.clone(), NoQueue);
    assert_eq!(names.map(|name| p.hearth_state_dir.join(name).exists()), [false, false, true, true]);
}

#[test]
fn what_is_not_committed_is_never_committed_from_a_phone() {
    let shop = Shop::new();
    let copy = shop.copy("Fix the till");
    commit(&copy.path, "till.rs", "till\n");
    let (_, plan) = shop.plan(&copy.branch);
    std::fs::write(copy.path.join("half.rs"), "not done\n").unwrap();
    assert_eq!(shop.plan(&copy.branch).0, 409);
    assert_eq!(shop.land("1", &copy.branch, &plan).0, 409);
    assert_eq!(shop.heads(&copy), json!({"head": plan["head"], "base_head": plan["base_head"]}), "neither branch moved");
    assert_eq!(git_in(&copy.path, &["status", "--porcelain"]), "?? half.rs");
    assert!(!shop.root.join("till.rs").exists());
}

#[test]
fn only_hearths_own_worktrees_of_a_project_the_phone_sees_are_there() {
    let shop = Shop::new();
    let hidden = shop.copy_of(&shop.vault, "Fix the lock");
    commit(&hidden.path, "lock.rs", "lock\n");
    let mine = shop.root.parent().unwrap().join("mine");
    git_in(&shop.root, &["worktree", "add", "-q", "-b", "mine", mine.to_str().unwrap()]);
    commit(&mine, "mine.rs", "mine\n");
    let heads = json!({"head": "a".repeat(40), "base_head": "b".repeat(40)});
    let missing = shop.plan("hearth/no-such");
    assert_eq!(missing.0, 404);
    for branch in ["mine", "main", hidden.branch.as_str()] {
        assert_eq!(shop.plan(branch), missing, "{branch}");
        assert_eq!(shop.land(&format!("m-{branch}"), branch, &heads).0, 404, "{branch}");
    }
    let of_vault = |id: &str| shop.post("/worktree/plan", json!({"id": id, "branch": hidden.branch}));
    assert_eq!(of_vault("vault"), of_vault("nobody's"));
    assert_eq!(of_vault("vault").0, 404);
    assert_eq!(shop.post("/worktree/plan", json!({"id": "shop"})).0, 400);
    assert!(!shop.root.join("mine.rs").exists() && !shop.vault.join("lock.rs").exists());
}

#[test]
fn work_is_not_brought_in_while_an_agent_is_there() {
    let shop = Shop::new();
    let copy = shop.copy("Fix the till");
    commit(&copy.path, "src/till.rs", "till\n");
    let (_, plan) = shop.plan(&copy.branch);
    let inside = copy.path.join("src").to_string_lossy().to_string();
    let p = &shop.pc.p;

    // A session at work in a folder of it.
    let mut busy = rec("s-busy", Some(&inside), "shop");
    busy.status = crate::model::SessionStatus::Answering;
    scanned(p, vec![busy]);
    until("the session", || shop.plan(&copy.branch).0 == 409);
    assert_eq!(shop.land("1", &copy.branch, &plan).0, 409);

    // One that the scan calls quiet, but a run works for it.
    scanned(p, vec![rec("s-busy", Some(&inside), "shop")]);
    until("its end", || shop.plan(&copy.branch).0 == 200);
    let run = StandIn::new(p, "s-busy");
    until("the run", || shop.plan(&copy.branch).0 == 409);
    assert_eq!(shop.land("2", &copy.branch, &plan).0, 409);
    run.told();
    until("the run's end", || shop.plan(&copy.branch).0 == 200);

    // A run that began a moment ago and has no session yet.
    let held = p.hearth_state_dir.join("held").join("just-begun");
    std::fs::create_dir_all(&held).unwrap();
    let began = |sent_at| {
        let request = RunRequest {
            provider: Provider::Anthropic,
            session_id: None,
            repo: "shop".into(),
            cwd: Some(copy.path.clone()),
            model: None,
            effort: None,
            mode: RunMode::Default,
            tag: None,
            prompt: "Go on".into(),
            skip_permissions: false,
            handoff_from: None,
        };
        let task = HeldTask { request, answers: true, sent_at, model_shown: None };
        std::fs::write(held.join("task.json"), serde_json::to_string(&task).unwrap()).unwrap();
    };
    began(chrono::Utc::now());
    assert_eq!(shop.plan(&copy.branch).0, 409);
    began(chrono::Utc::now() - chrono::Duration::minutes(5));
    assert_eq!(shop.plan(&copy.branch).0, 200, "one that never began holds up nothing");
    assert!(!shop.root.join("src").exists());
    assert_eq!(shop.land("3", &copy.branch, &plan).0, 200);
}

#[test]
fn a_clash_or_unsaved_work_on_the_pc_stops_it() {
    let shop = Shop::new();
    let copy = shop.copy("Fix the till");
    commit(&copy.path, "app.rs", "ONE\ntwo\nthree\n");
    std::fs::write(shop.root.join("app.rs"), "uno\ntwo\nthree\n").unwrap();
    let (code, plan) = shop.plan(&copy.branch);
    assert_eq!((code, &plan["ready"]), (200, &json!(false)));
    assert!(plan["blocked"].as_str().unwrap().contains("app.rs has unsaved work"), "{plan}");
    assert_eq!(shop.land("1", &copy.branch, &plan).0, 409);

    commit(&shop.root, "app.rs", "uno\ntwo\nthree\n");
    let (_, plan) = shop.plan(&copy.branch);
    assert_eq!((&plan["clashes"], &plan["ready"], &plan["newer"], &plan["blocked"]), (&json!(["app.rs"]), &json!(false), &json!(1), &Value::Null));
    assert_eq!(shop.land("2", &copy.branch, &plan).0, 409);
    assert_eq!(shop.heads(&copy), json!({"head": plan["head"], "base_head": plan["base_head"]}));
    assert_eq!(std::fs::read_to_string(shop.root.join("app.rs")).unwrap(), "uno\ntwo\nthree\n");
}

#[test]
fn what_changed_since_the_phone_looked_is_not_brought_in() {
    let shop = Shop::new();
    let copy = shop.copy("Fix the till");
    commit(&copy.path, "till.rs", "till\n");
    let (_, seen) = shop.plan(&copy.branch);
    commit(&copy.path, "more.rs", "more\n");
    assert_eq!(shop.land("1", &copy.branch, &seen).0, 409, "the branch has a commit more");
    let (_, seen) = shop.plan(&copy.branch);
    commit(&shop.root, "main.rs", "main\n");
    assert_eq!(shop.land("2", &copy.branch, &seen).0, 409, "main has a commit more");
    assert!(!shop.root.join("till.rs").exists());
    let (_, seen) = shop.plan(&copy.branch);
    assert_eq!((&seen["newer"], &seen["commits"], &seen["ready"]), (&json!(1), &json!(2), &json!(true)));
    assert_eq!(shop.land("3", &copy.branch, &seen).0, 200);
    assert!(["till.rs", "more.rs", "main.rs"].iter().all(|f| shop.root.join(f).exists()));
}

/// The same for what a phone reads: the changes of a session there, and the count beside the worktree.
#[test]
fn a_private_folder_is_not_in_the_changes_of_a_worktree() {
    let shop = Shop::new();
    let pc = &shop.pc;
    let mut cfg = crate::HearthConfig::load(&pc.p);
    for name in ["notes/own", "pack/own"] {
        let path = shop.root.join(name).to_string_lossy().to_string();
        cfg.machine.projects.push(crate::machine::MachineProject { private: true, ..project(&path, "own") });
    }
    cfg.save(&pc.p).unwrap();
    commit(&shop.root, "pack/own/key.txt", "k\n");
    let copy = shop.copy("Fix the till");
    let write = |file: &str, text: &str| {
        std::fs::create_dir_all(copy.path.join(file).parent().unwrap()).unwrap();
        std::fs::write(copy.path.join(file), text).unwrap();
    };
    write("till.rs", "till\n");
    write("diary/new.txt", "a new day\n");
    write("diary/old.txt", "a day at sea, in enough words to be known again when it is moved\nand one more\n");
    // git names this new folder, and not the private one in it.
    write("notes/own/x.txt", "x\n");
    scanned(&pc.p, vec![rec("s-copy", Some(&copy.path.to_string_lossy()), "shop")]);
    let read = |path: &str| {
        let (code, v) = get_tls(pc.addr, &pc.pin, path, &pc.token);
        let text = v.to_string();
        assert!(!["diary", "old.txt", "own/", "key.txt", "notes"].iter().any(|leak| text.contains(leak)), "{path}: {text}");
        (code, v)
    };
    until("the session", || read("/diff?id=s-copy").0 == 200);
    let v = read("/diff?id=s-copy").1;
    assert_eq!((&v["files"], &v["total_files"]), (&json!([{"path": "till.rs", "added": 1, "removed": 0}]), &json!(1)));
    for file in ["diary/new.txt", "diary/old.txt", "notes/own/x.txt"] {
        assert_eq!(read(&format!("/diff?id=s-copy&file={file}")).0, 404, "{file}");
    }
    assert!(read("/diff?id=s-copy&file=till.rs").1["patch"].as_str().unwrap().contains("+till"));
    let all = read("/projects").1;
    let dirty: Vec<&Value> = all["projects"].as_array().unwrap().iter().flat_map(|p| p["worktrees"].as_array().unwrap()).map(|w| &w["dirty"]).collect();
    assert!(!dirty.is_empty() && dirty.iter().all(|n| **n == json!(1)), "only the file that the phone may see counts: {all}");

    // A file that was moved out of it is told without its old name, and a file in the place of a folder without what was in that.
    git_in(&copy.path, &["mv", "diary/old.txt", "moved.txt"]);
    std::fs::remove_dir_all(copy.path.join("pack")).unwrap();
    write("pack", "flat\n");
    git_in(&copy.path, &["add", "-A"]);
    let v = read("/diff?id=s-copy").1;
    let listed: Vec<&str> = v["files"].as_array().unwrap().iter().filter_map(|f| f["path"].as_str()).collect();
    assert_eq!(listed, ["moved.txt", "pack", "till.rs"]);
    assert_eq!(read("/diff?id=s-copy&file=moved.txt").0, 200);
    let (code, v) = read("/diff?id=s-copy&file=pack");
    assert_eq!((code, &v["patch"]), (200, &Value::Null));
    assert!(v["note"].as_str().unwrap().contains("not shown to this phone"), "{v}");
}

/// The private folder is the project's own: in a worktree the same files lie elsewhere.
#[test]
fn a_branch_that_touches_a_private_folder_is_not_brought_in_and_names_nothing_of_it() {
    let shop = Shop::new();
    let not_shown = json!("This branch touches files not shown to this phone. Bring it in on the PC.");
    // Written, deleted, and moved out of it: git calls the last one by its new name alone.
    let works: [(&str, fn(&Path)); 3] = [
        ("Write", |at| commit(at, "diary/new.txt", "a new day\n")),
        ("Delete", |at| drop(git_in(at, &["rm", "-q", "diary/old.txt"]))),
        ("Move", |at| drop(git_in(at, &["mv", "diary/old.txt", "moved.txt"]))),
    ];
    for (title, work) in works {
        let copy = shop.copy(title);
        work(&copy.path);
        commit(&copy.path, "till.rs", "till\n");
        // `post` looks for the folder's name in every answer.
        let (code, plan) = shop.plan(&copy.branch);
        assert_eq!((code, &plan["blocked"], &plan["ready"]), (200, &not_shown, &json!(false)), "{title}: {plan}");
        let listed: Vec<&str> = plan["files"].as_array().unwrap().iter().filter_map(|f| f["path"].as_str()).collect();
        assert!(listed.contains(&"till.rs") && plan["total_files"] == listed.len(), "{title}: {plan}");
        assert_eq!(shop.land(title, &copy.branch, &plan), (409, json!({"error": not_shown})), "{title}");
    }
    assert!(!shop.root.join("till.rs").exists() && shop.root.join("diary/old.txt").exists());

    // A file that anybody may see can be deleted from there.
    let copy = shop.copy("Tidy");
    git_in(&copy.path, &["rm", "-q", "app.rs"]);
    git_in(&copy.path, &["commit", "-q", "-m", "tidy"]);
    let (_, plan) = shop.plan(&copy.branch);
    assert_eq!((&plan["ready"], &plan["total_files"]), (&json!(true), &json!(1)), "{plan}");
    assert_eq!(shop.land("tidy", &copy.branch, &plan).0, 200);
    assert!(!shop.root.join("app.rs").exists());
}

/// A shop whose PC has Antigravity: one model with two levels, and one without. No program of it is started.
fn shop_with_agy() -> Shop {
    let shop = Shop::with(|_| vec![RunEvent::Started { provider: Provider::Google, repo: "shop".into() }, RunEvent::SessionKnown("new-1".into())]);
    let p = &shop.pc.p;
    let program = p.hearth_state_dir.join("agy-of-the-test.txt");
    std::fs::write(&program, "no program").unwrap();
    let mut cfg = crate::HearthConfig::load(p);
    cfg.google.binary_path = program.to_string_lossy().into_owned();
    cfg.save(p).unwrap();
    let models = [("fig-9-high", "Fig 9 (High)"), ("fig-9-low", "Fig 9 (Low)"), ("fig-plain", "Fig Plain")].map(|(id, label)| ModelOption::new(id, label));
    crate::save_models(&p.hearth_state_dir, Provider::Google, &models, chrono::Utc::now()).unwrap();
    shop
}

/// A conversation of Antigravity in the shop, found by a scan.
fn agys_session(shop: &Shop, source_path: Option<PathBuf>) {
    let session = SessionRecord { provider: Provider::Google, source_path, ..rec("s-agy", Some(&shop.root.to_string_lossy()), "shop") };
    scanned(&shop.pc.p, vec![session]);
}

#[test]
fn a_phone_gets_each_antigravity_model_once_with_its_levels() {
    let shop = shop_with_agy();
    let google = || {
        let v = get_tls(shop.pc.addr, &shop.pc.pin, "/models", &shop.pc.token).1;
        v["providers"].as_array().unwrap().iter().find(|p| p["provider"] == "google").cloned()
    };
    let row = google().unwrap();
    assert_eq!((&row["startable"], &row["installed"], &row["efforts"]), (&json!(true), &json!(true), &json!(["low", "high"])), "{row}");
    assert_eq!(
        row["models"],
        json!([
            {"id": "fig-9", "label": "Fig 9", "efforts": ["low", "high"], "older": false},
            {"id": "fig-plain", "label": "Fig Plain", "efforts": [], "older": false},
        ])
    );
    let mut cfg = crate::HearthConfig::load(&shop.pc.p);
    cfg.google.enabled = false;
    cfg.save(&shop.pc.p).unwrap();
    assert!(google().is_none(), "switched off");
    assert_eq!(shop.post("/session/new", json!({"id": "shop", "mark": "1", "provider": "google", "prompt": "Hello"})).0, 409);
    assert!(shop.begun.lock().unwrap().is_empty());
}

#[test]
fn antigravity_begins_from_a_phone_and_always_asks() {
    let shop = shop_with_agy();
    let ask = |mark: &str, more: Value| {
        let mut body = json!({"id": "shop", "mark": mark, "provider": "google", "prompt": "Fix the till", "skip_permissions": true, "mode": "auto"});
        body.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        shop.post("/session/new", body)
    };
    for (n, odd) in [
        json!({"model": "fig-9-high"}),
        json!({"model": "fig-9", "effort": "medium"}),
        json!({"model": "fig-plain", "effort": "low"}),
        json!({"model": "test-large"}),
        json!({"effort": "xhigh"}),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(ask(&format!("odd-{n}"), odd.clone()).0, 400, "{odd}");
    }
    assert!(shop.begun.lock().unwrap().is_empty());

    for (mark, wanted, model, effort) in [
        ("1", json!({"model": "fig-9", "effort": "low"}), Some("fig-9-low"), Some("low")),
        ("2", json!({"model": "fig-9"}), Some("fig-9-high"), Some("high")),
        ("3", json!({"model": "fig-plain"}), Some("fig-plain"), None),
        ("4", json!({}), None, None),
    ] {
        let (code, v) = ask(mark, wanted);
        assert_eq!((code, &v["session_id"]), (200, &json!("new-1")), "{v}");
        let run = shop.begun.lock().unwrap().last().unwrap().clone();
        assert_eq!((run.model.as_deref(), run.effort.as_deref()), (model, effort));
        assert_eq!((run.provider, run.mode, run.skip_permissions), (Provider::Google, RunMode::Default, false), "whatever the phone says");
        assert_eq!(run.tag.as_deref(), Some(crate::runner::PHONE_TAG));
    }
}

#[test]
fn a_phone_sends_antigravity_no_command_and_no_plan() {
    let shop = shop_with_agy();
    agys_session(&shop, None);
    let begins = |mark: &str, text: &str| shop.post("/session/new", json!({"id": "shop", "mark": mark, "provider": "google", "prompt": text})).0;
    let says = |mark: &str, text: &str| shop.post("/say", json!({"id": "s-agy", "mark": mark, "text": text}));
    for (n, command) in ["/browser look", "\u{200b} /help", "/", "\u{feff}/teamwork"].iter().enumerate() {
        assert_eq!(begins(&format!("b{n}"), command), 400, "{command:?}");
        assert_eq!(says(&format!("s{n}"), command).0, 400, "{command:?}");
    }
    let choose = |choice: crate::RunChoice| HearthDb::open(&shop.pc.p).unwrap().save_session_run_prefs("s-agy", &choice, chrono::Utc::now()).unwrap();
    choose(crate::RunChoice { model: None, effort: None, mode: RunMode::Plan });
    let (code, v) = says("p", "Look around");
    assert!(code == 409 && v["error"].as_str().unwrap().contains("plan only"), "{code} {v}");
    assert!(shop.begun.lock().unwrap().is_empty());

    // Looser on the PC, from a phone it asks.
    choose(crate::RunChoice { model: Some("fig-9-low".into()), effort: Some("high".into()), mode: RunMode::Auto });
    assert_eq!(says("a", "Look around").0, 200);
    let run = shop.begun.lock().unwrap().remove(0);
    assert_eq!((run.provider, run.mode, run.skip_permissions, run.session_id.as_deref()), (Provider::Google, RunMode::Default, false, Some("s-agy")));
    assert_eq!((run.model.as_deref(), run.effort.as_deref(), run.tag.as_deref()), (Some("fig-9-high"), Some("high"), Some(crate::runner::PHONE_TAG)));

    // While it works a command is refused too, and a message waits for the end of the answer.
    let working = StandIn::new(&shop.pc.p, "s-agy");
    until("the turn", || shop.pc.page("s-agy")["runs_here"] == true);
    assert_eq!(says("c", "/browser look").0, 400);
    let (code, v) = says("d", "And the door");
    assert_eq!((code, v["note"].as_str()), (200, Some("It reads this when this answer is over.")));
    assert_eq!(shop.post("/stop", json!({"id": "s-agy", "mark": "e"})).0, 200);
    let told = working.told();
    assert!(told.contains("And the door") && !told.contains("browser"), "{told}");
}

fn agys_transcript(at: &Path) {
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    let lines = [
        json!({"step_index": 0, "source": "USER_EXPLICIT", "type": "USER_INPUT", "status": "DONE", "created_at": "2026-12-27T10:00:00Z", "content": "<USER_REQUEST>\nFix the till\n</USER_REQUEST>"}),
        json!({"step_index": 1, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE", "created_at": "2026-12-27T10:00:05Z", "model": "fig-9-low", "content": "The drawer was stuck."}),
    ];
    std::fs::write(at, lines.map(|l| format!("{l}\n")).concat()).unwrap();
}

#[test]
fn a_new_antigravity_session_shows_its_words_before_a_scan() {
    let shop = shop_with_agy();
    assert_eq!(shop.post("/session/new", json!({"id": "shop", "mark": "1", "provider": "google", "prompt": "Fix the till"})).0, 200);
    assert_eq!(shop.pc.page("new-1")["items"], json!([]), "nothing is written down yet");
    agys_transcript(&crate::session_guard::agy_transcript(&shop.pc.p, "new-1"));
    until("its words", || shop.pc.page("new-1")["items"].to_string().contains("The drawer was stuck."));
}

#[test]
fn antigravity_goes_on_with_the_model_its_conversation_had() {
    let shop = shop_with_agy();
    let transcript = crate::session_guard::agy_transcript(&shop.pc.p, "s-agy");
    agys_transcript(&transcript);
    agys_session(&shop, Some(transcript));
    assert_eq!(shop.post("/say", json!({"id": "s-agy", "mark": "1", "text": "And the door"})).0, 200);
    let run = shop.begun.lock().unwrap()[0].clone();
    assert_eq!((run.model.as_deref(), run.effort.as_deref()), (Some("fig-9-low"), Some("low")), "it forgets it by itself");
}
