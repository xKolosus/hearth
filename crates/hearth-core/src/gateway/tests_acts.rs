//! What a phone may do, and who tries it without the right. Over the wire and inside TLS, but where a test says otherwise.

use super::doors::start;
use super::tests::{get, no_probes, pair, paths, project, raw, rec, store, up};
use super::tests_tls::{a_certificate, ask, connect, get as get_tls, paired};
use super::tests_watch::OPEN;
use super::*;
use crate::db::HearthDb;
use crate::holder::tests::StandIn;
use crate::model::WorkspaceSnapshot;
use crate::paths::HearthPaths;
use crate::runner::{sample_ask, RunEvent};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tempfile::TempDir;

/// Notes what it was told to do.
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
        self.0.lock().unwrap().push((id.into(), act));
        Ok(None)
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
    for path in ["/say", "/answer", "/stop"] {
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
    let (code, v) = raw(addr, format!("POST /say HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {token}\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes());
    assert_eq!((code, v["error"].as_str()), (403, Some("only over the encrypted connection")));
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
        let all_sessions = vec![open, rec("s-vault", Some("D:\\code\\vault"), "vault")];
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
        struct NoQueue;
        impl QueueSource for NoQueue {
            fn queue(&self, _: bool) -> Option<QueueView> {
                None
            }
        }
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
fn a_turn_that_does_not_ask_first_takes_no_words_from_a_phone() {
    let pc = desk();
    let run = StandIn::in_mode(&pc.p, "s-open", crate::run_mode::RunMode::Auto);
    let (code, v) = pc.post("/say", json!({"id": "s-open", "mark": "1", "text": "delete the rest"}));
    assert!(code == 409 && v["error"].as_str().unwrap().contains("without asking"), "{code} {v}");
    // To end it is always allowed.
    assert_eq!(pc.post("/stop", json!({"id": "s-open", "mark": "2"})).0, 200);
    assert_eq!(run.told(), "");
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
    // One that goes ahead without asking takes no words from a phone, as one that runs in Hearth does not.
    works_in("auto");
    let (code, v) = pc.post("/say", json!({"id": "s-open", "mark": "2", "text": "Delete the rest"}));
    assert!(code == 409 && v["error"].as_str().unwrap().contains("without asking"), "{code} {v}");
    assert_eq!(HearthDb::open(&pc.p).unwrap().read_inbox("s-open", true, false, chrono::Utc::now()).unwrap().len(), 1);
}

/// Nor does an assistant of which Hearth cannot tell.
#[test]
fn a_phones_words_never_reach_antigravity_that_is_open_elsewhere() {
    let pc = desk_with(|s| s.provider = crate::model::Provider::Google);
    let me = std::process::id();
    let _lock = crate::session_guard::try_lock(&pc.p.hearth_state_dir, "s-open", (me, crate::os::process_started_filetime(me))).unwrap();
    assert_eq!(pc.post("/say", json!({"id": "s-open", "mark": "1", "text": "Delete the rest"})).0, 409);
    assert!(HearthDb::open(&pc.p).unwrap().read_inbox("s-open", true, false, chrono::Utc::now()).unwrap().is_empty());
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
