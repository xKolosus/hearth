//! What a phone reads, over the wire, from made-up sessions in a temp folder.

use super::tests::{get, no_probes, pair, paths, project, raw, rec, up, up_with};
use super::*;
use crate::anvil::{DiskLoad, JobKind, SlotState, Weight};
use crate::db::HearthDb;
use crate::model::{QuestionPrompt, SessionRecord, SessionStatus, WorkspaceSnapshot};
use crate::paths::HearthPaths;
use crate::serve::{Request, Response, Service, SlotAsk, SystemRam};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tempfile::TempDir;

/// A gateway on real, empty stores: one project the phone may see, and one that is private.
pub(super) struct Desk {
    pub(super) tmp: TempDir,
    paths: HearthPaths,
    pub(super) addr: SocketAddr,
    pub(super) token: String,
    /// How often the gateway looked at the stored sessions, and the time that took.
    pub(super) looks: Arc<Mutex<Vec<Duration>>>,
    service: Arc<Mutex<Service>>,
}

pub(super) const OPEN: &str = "D:\\code\\open";
const PRIVATE: &str = "D:\\code\\vault";

/// The real source, with each look for changes timed.
struct Timed(Arc<LiveSource>, Arc<Mutex<Vec<Duration>>>);

impl GatewaySource for Timed {
    fn machine_name(&self) -> String {
        self.0.machine_name()
    }
    fn env(&self) -> Value {
        self.0.env()
    }
    fn sessions(&self) -> Value {
        self.0.sessions()
    }
    fn session(&self, id: &str, after: Option<u64>) -> Option<Value> {
        self.0.session(id, after)
    }
    fn anvil(&self) -> Value {
        self.0.anvil()
    }
    fn usage(&self) -> Value {
        self.0.usage()
    }
    fn stamps(&self) -> Stamps {
        let t = Instant::now();
        let stamps = self.0.stamps();
        self.1.lock().unwrap().push(t.elapsed());
        stamps
    }
}

impl Desk {
    pub(super) fn new() -> Desk {
        let tmp = TempDir::new().unwrap();
        let p = paths(&tmp);
        let mut cfg = crate::HearthConfig::default();
        let mut vault = project(PRIVATE, "vault");
        vault.private = true;
        cfg.machine.projects = vec![project(OPEN, "open"), vault];
        no_probes(&mut cfg);
        cfg.save(&p).unwrap();
        let sched = crate::anvil::Scheduler::new(crate::anvil::Budget::for_machine(4, 8000), crate::anvil::Policy::default());
        let db = HearthDb::open(&p).unwrap();
        let service = Service::new(sched, db, Box::new(crate::os::SystemProbe), Box::new(SystemRam), None).unwrap();
        let service = Arc::new(Mutex::new(service));
        let source = Arc::new(LiveSource::new(p.clone(), Arc::clone(&service)));
        let looks = Arc::default();
        let (addr, p) = up_with(&tmp, Arc::new(Timed(source, Arc::clone(&looks))));
        let token = pair(addr, &p, "phone");
        Desk { tmp, paths: p, addr, token, looks, service }
    }

    pub(super) fn store(&self) -> Store {
        super::tests::store(&self.paths)
    }

    fn get(&self, path: &str) -> (u16, Value) {
        get(self.addr, path, Some(&self.token))
    }

    pub(super) fn ok(&self, path: &str) -> Value {
        let (code, v) = self.get(path);
        assert_eq!(code, 200, "{path}: {v}");
        v
    }

    /// Stores `sessions` as serve's scan does.
    pub(super) fn scanned(&self, sessions: Vec<SessionRecord>) {
        let snap = WorkspaceSnapshot {
            generated_at: chrono::Utc::now(),
            repos: Vec::new(),
            all_sessions: sessions,
            quota: Vec::new(),
            claims: Vec::new(),
            overlaps: Vec::new(),
            build_lock: None,
            ledger_runs: Vec::new(),
            gallery: Vec::new(),
        };
        HearthDb::open(&self.paths).unwrap().sync_snapshot(&snap, &HashMap::new()).unwrap();
    }

    pub(super) fn transcript(&self, name: &str, lines: &[(&str, &str)]) -> PathBuf {
        let path = self.tmp.path().join(name);
        std::fs::write(&path, "").unwrap();
        say(&path, lines);
        path
    }
}

fn say(path: &Path, lines: &[(&str, &str)]) {
    let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
    for (who, text) in lines {
        let line = json!({"type": who, "timestamp": "2026-12-23T10:00:00Z", "message": {"role": who, "content": text}});
        writeln!(file, "{line}").unwrap();
    }
}

pub(super) fn session(id: &str, folder: &str, transcript: &Path) -> SessionRecord {
    SessionRecord { source_path: Some(transcript.to_path_buf()), ..rec(id, Some(folder), "open") }
}

pub(super) fn mark_of(v: &Value) -> String {
    v["mark"].as_str().unwrap().to_string()
}

#[test]
fn a_conversation_is_read_once_and_then_only_what_is_new() {
    let desk = Desk::new();
    let path = desk.transcript("a.jsonl", &[("user", "please look"), ("assistant", "I will")]);
    desk.scanned(vec![session("s-1", OPEN, &path)]);
    let v = desk.ok("/session?id=s-1");
    assert_eq!((v["id"].as_str(), v["project"].as_str(), v["provider"].as_str()), (Some("s-1"), Some("open"), Some("anthropic")));
    assert_eq!(v["items"][0], json!({"at": "2026-12-23T10:00:00+00:00", "who": "you", "text": "please look"}));
    assert_eq!(v["items"][1]["who"], "agent");
    assert_eq!((v["fresh"].as_bool(), v["older"].as_bool(), v["more"].as_bool()), (Some(true), Some(false), Some(false)));
    say(&path, &[("assistant", "done")]);
    let then = desk.ok(&format!("/session?id=s-1&after={}", v["next"]));
    assert_eq!(then["items"].as_array().unwrap().len(), 1);
    assert_eq!(then["items"][0]["text"], "done");
    assert!(!then.to_string().contains("a.jsonl"), "no path");
}

#[test]
fn secrets_never_leave_in_a_message_a_title_a_question_or_what_it_does() {
    let desk = Desk::new();
    let key = format!("ghp_{}", "Ab3dEf6hIj9kLm2nOp5qRs8t");
    let path = desk.transcript("a.jsonl", &[("user", &format!("use {key}\nDB_PASSWORD=hunter2 ok"))]);
    let mut s = session("s", OPEN, &path);
    s.custom_title = Some(format!("About {key}"));
    s.pending_questions =
        vec![QuestionPrompt { question: format!("Is {key} right?"), options: vec![format!("TOKEN={key}")], is_multi_select: false }];
    let mut busy = session("busy", OPEN, &path);
    busy.status = SessionStatus::Answering;
    busy.work.doing = Some(format!("Running curl -H 'Authorization: Bearer {}…", &key[..7]));
    desk.scanned(vec![s, busy]);
    for path in ["/session?id=s", "/session?id=busy", "/sessions"] {
        let text = desk.ok(path).to_string();
        assert!(!text.contains("Ab3") && !text.contains("hunter2") && text.contains("[hidden]"), "{path}: {text}");
    }
    let v = desk.ok("/session?id=s");
    assert_eq!(v["questions"][0]["text"], "Is [hidden] right?");
    assert_eq!(v["doing"], "Waiting for your answer");
}

#[test]
fn the_list_says_what_each_session_does_and_where_a_question_waits() {
    let desk = Desk::new();
    let mut working = rec("working", Some(OPEN), "open");
    working.status = SessionStatus::Answering;
    working.work.doing = Some("Reading b.rs".into());
    let mut thinking = rec("thinking", Some(OPEN), "open");
    thinking.status = SessionStatus::Answering;
    let mut asking = rec("asking", Some(OPEN), "open");
    asking.status = SessionStatus::Waiting;
    asking.pending_questions = vec![QuestionPrompt { question: "Which?".into(), options: vec![], is_multi_select: false }];
    let mut quiet = rec("quiet", Some(OPEN), "open");
    quiet.work.doing = Some("left over".into());
    desk.scanned(vec![working, thinking, asking, quiet]);
    let v = desk.ok("/sessions");
    let of = |id: &str| {
        let row = v["sessions"].as_array().unwrap().iter().find(|r| r["id"] == id).unwrap().clone();
        (row["doing"].as_str().map(str::to_string), row["question"].as_bool().unwrap())
    };
    assert_eq!(of("working"), (Some("Reading b.rs".into()), false));
    assert_eq!(of("thinking"), (Some("Thinking".into()), false));
    assert_eq!(of("asking"), (Some("Waiting for your answer".into()), true));
    assert_eq!(of("quiet"), (None, false));
}

#[test]
fn a_private_job_in_a_worktree_is_nameless_while_it_runs_and_long_after() {
    let desk = Desk::new();
    let ask = |repo: &str, folder: &str| SlotAsk {
        holder: format!("{repo} agent"),
        provider: None,
        repo: repo.into(),
        command: "cargo test".into(),
        kind: JobKind::Test,
        weight: Some(Weight::new(1, 100, DiskLoad::Light)),
        pid: std::process::id(),
        expected_secs: None,
        strict: false,
        priority: 0,
        after: None,
        max_minutes: None,
        now: false,
        client_token: None,
        session: None,
        name: None,
        folder: Some(folder.into()),
    };
    let request = |ask: SlotAsk| match desk.service.lock().unwrap().handle(Request::RequestSlot { ask }, chrono::Utc::now()) {
        Response::Slot { view, .. } => view.slot,
        other => panic!("{other:?}"),
    };
    // The private one gives the name of an allowed project.
    let (hush, ours) = (request(ask("open", PRIVATE)), request(ask("agent-a1b2", OPEN)));
    let names = |desk: &Desk| {
        let v = desk.ok("/anvil");
        let of = |id: u64| {
            let j = v["jobs"].as_array().unwrap().iter().find(|j| j["id"] == id).unwrap();
            (j["project"].as_str().unwrap().to_string(), j["private"].as_bool().unwrap())
        };
        [of(hush.id), of(ours.id)]
    };
    let expected = [(String::new(), true), ("open".to_string(), false)];
    assert_eq!(names(&desk), expected);
    // Ended an hour ago: the scheduler has forgotten both, and the store has been tidied.
    let db = HearthDb::open(&desk.paths).unwrap();
    let ended = chrono::Utc::now() - chrono::Duration::hours(1);
    for mut slot in [hush.clone(), ours.clone()] {
        (slot.state, slot.ended_at) = (SlotState::Done, Some(ended));
        db.save_anvil_slot(&slot).unwrap();
    }
    db.prune_anvil_projects().unwrap();
    let sched = crate::anvil::Scheduler::new(crate::anvil::Budget::for_machine(4, 8000), crate::anvil::Policy::default());
    *desk.service.lock().unwrap() = Service::new(sched, db, Box::new(crate::os::SystemProbe), Box::new(SystemRam), None).unwrap();
    std::thread::sleep(Duration::from_millis(2_100));
    assert_eq!(names(&desk), expected);
}

#[test]
fn only_the_sessions_a_phone_may_see_are_counted() {
    let desk = Desk::new();
    let busy = |id: &str, dir: &str| {
        let mut s = rec(id, Some(dir), "open");
        s.status = SessionStatus::Answering;
        s
    };
    desk.scanned(vec![busy("seen", OPEN), busy("hush", PRIVATE), busy("hush-2", PRIVATE), rec("quiet", Some(OPEN), "open")]);
    assert_eq!(desk.ok("/env")["sessions_running"], 1);
}

#[test]
fn a_private_session_answers_word_for_word_like_one_that_does_not_exist() {
    let desk = Desk::new();
    let path = desk.transcript("a.jsonl", &[("user", "private words")]);
    desk.scanned(vec![session("hush", PRIVATE, &path), session("seen", OPEN, &path)]);
    assert_eq!(desk.get("/session?id=hush"), desk.get("/session?id=nobody"));
    assert_eq!(desk.get("/session?id=hush&after=0"), (404, json!({"error": "not found"})));
    assert!(!desk.ok("/sessions").to_string().contains("hush"));
    assert_eq!(desk.get("/session?id=seen").0, 200);
    // Made private a moment ago: the next answer already keeps it back.
    let mut cfg = crate::HearthConfig::load(&desk.paths);
    cfg.machine.projects[0].private = true;
    cfg.save(&desk.paths).unwrap();
    assert_eq!(desk.get("/session?id=seen").0, 404);
}

#[test]
fn a_phone_sees_what_was_ticked_for_it_from_the_next_answer_on() {
    let desk = Desk::new();
    let path = desk.transcript("a.jsonl", &[("user", "hi")]);
    desk.scanned(vec![session("seen", OPEN, &path), session("hush", PRIVATE, &path)]);
    let tick = |path: &str, on| crate::gateway::Ticked { name: "x".into(), path: path.into(), on };
    let save = |list: &[crate::gateway::Ticked]| {
        let mut cfg = crate::HearthConfig::load(&desk.paths);
        cfg.set_phone_projects(list);
        cfg.save(&desk.paths).unwrap();
    };
    save(&[tick(OPEN, false)]);
    assert_eq!((desk.get("/session?id=seen").0, desk.ok("/sessions").to_string().contains("seen")), (404, false));
    save(&[tick(OPEN, true), tick(PRIVATE, true)]);
    assert_eq!((desk.get("/session?id=seen").0, desk.get("/session?id=hush").0), (200, 404), "private stays private");
}

#[test]
fn odd_ids_and_cursors_are_refused_and_never_become_a_path() {
    let desk = Desk::new();
    let path = desk.transcript("a.jsonl", &[("user", "hi")]);
    desk.scanned(vec![session("s 1/é", OPEN, &path)]);
    assert_eq!(desk.get("/session?id=s%201%2F%C3%A9").0, 200, "an id may hold anything once decoded");
    let whole = path.to_string_lossy().replace('\\', "%5C");
    for id in ["", "..%2F..%2Fa.jsonl", "a.jsonl", "%00", "%", "%zz", "s", "s%201", &whole, &"x".repeat(5_000)] {
        assert_eq!(desk.get(&format!("/session?id={id}")).0, 404, "{id}");
    }
    assert_eq!(desk.get("/session").0, 404);
    for after in ["-1", "x", "1.5", "99999999999999999999999"] {
        assert_eq!(desk.get(&format!("/session?id=s%201%2F%C3%A9&after={after}")).0, 400, "{after}");
    }
    let far = desk.ok(&format!("/session?id=s%201%2F%C3%A9&after={}", u64::MAX));
    assert_eq!((far["fresh"].as_bool(), far["items"].as_array().unwrap().len()), (Some(true), 1), "past the end: start over");
}

#[test]
fn a_conversation_without_a_readable_file_says_so() {
    let desk = Desk::new();
    let gone = desk.tmp.path().join("gone.jsonl");
    desk.scanned(vec![session("gone", OPEN, &gone), rec("elsewhere", Some(OPEN), "open")]);
    for id in ["gone", "elsewhere"] {
        let v = desk.ok(&format!("/session?id={id}"));
        assert!(v["note"].is_string() && v["items"].as_array().unwrap().is_empty() && v["next"].is_null(), "{v}");
        assert!(!v.to_string().contains("gone.jsonl"));
    }
}

#[test]
fn no_answer_is_over_its_size() {
    let desk = Desk::new();
    let path = desk.transcript("a.jsonl", &[]);
    let long = "\u{1}\"é\\".repeat(5_000);
    say(&path, &vec![("assistant", long.as_str()); 60]);
    let mut s = session("s", OPEN, &path);
    let option = "\u{1}".repeat(3_000);
    s.pending_questions = vec![QuestionPrompt { question: long.clone(), options: vec![option; 30], is_multi_select: false }; 30];
    desk.scanned(vec![s]);
    let v = desk.ok("/session?id=s");
    assert!(v["items"].as_array().unwrap().len() > 2 && v["older"] == true);
    assert!(v.to_string().len() <= 256 * 1024, "{}", v.to_string().len());
}

#[test]
fn changes_waits_and_then_names_the_session_that_changed() {
    let desk = Desk::new();
    let path = desk.transcript("a.jsonl", &[("user", "hi")]);
    let hush = session("hush", PRIVATE, &path);
    desk.scanned(vec![session("s", OPEN, &path), hush.clone()]);
    let first = desk.ok("/changes");
    assert_eq!((first["fresh"].as_bool(), &first["read"]), (Some(true), &json!(["sessions", "anvil"])));
    let t = Instant::now();
    std::thread::scope(|scope| {
        let wait = scope.spawn(|| desk.ok(&format!("/changes?since={}", mark_of(&first))));
        std::thread::sleep(Duration::from_millis(1_500));
        assert!(!wait.is_finished(), "nothing changed yet");
        assert_eq!(desk.get("/sessions").0, 200, "a waiting request holds up nothing");
        // The private one changes too, and is not named.
        let mut s = session("s", OPEN, &path);
        s.last_message = "new".into();
        let mut h = hush.clone();
        h.last_message = "new".into();
        desk.scanned(vec![s, h]);
        let v = wait.join().unwrap();
        assert_eq!(v["read"], json!(["s"]));
        assert_ne!(v["mark"], first["mark"]);
    });
    assert!(t.elapsed() < Duration::from_secs(6), "{:?}", t.elapsed());
}

/// The scan reads a session again only some seconds later. Its words are in the file at once.
#[test]
fn new_words_wake_a_waiting_phone_before_the_next_scan() {
    let desk = Desk::new();
    let at_work = desk.transcript("a.jsonl", &[("user", "hi")]);
    let (quiet, held) = (desk.transcript("b.jsonl", &[("user", "hi")]), desk.transcript("c.jsonl", &[("user", "hi")]));
    let hush = desk.transcript("d.jsonl", &[("user", "hi")]);
    let busy = |id: &str, folder: &str, path: &Path| SessionRecord { status: SessionStatus::Answering, ..session(id, folder, path) };
    desk.scanned(vec![busy("work", OPEN, &at_work), session("quiet", OPEN, &quiet), session("held", OPEN, &held), busy("hush", PRIVATE, &hush)]);
    let run = crate::holder::tests::StandIn::new(&desk.paths, "held");
    let first = desk.ok("/changes");
    let t = Instant::now();
    // Nobody looks at the files of the others: one is quiet, the other private.
    say(&quiet, &[("assistant", "late")]);
    say(&hush, &[("assistant", "private")]);
    say(&at_work, &[("assistant", "on it")]);
    let then = desk.ok(&format!("/changes?since={}", mark_of(&first)));
    assert_eq!(then["read"], json!(["work"]));
    // A run of Hearth's works for this one, though the scan calls it quiet.
    say(&held, &[("assistant", "me too")]);
    assert_eq!(desk.ok(&format!("/changes?since={}", mark_of(&then)))["read"], json!(["held"]));
    assert!(t.elapsed() < Duration::from_secs(6), "{:?}", t.elapsed());
    run.told();
}

#[test]
fn what_is_read_after_a_change_is_never_older_than_the_change() {
    let desk = Desk::new();
    let mut s = rec("s", Some(OPEN), "open");
    s.status = SessionStatus::Answering;
    let mut mark = mark_of(&desk.ok("/changes"));
    for n in 0..3 {
        desk.ok("/sessions");
        s.work.doing = Some(format!("step {n}"));
        s.updated_at = Some(chrono::Utc::now());
        desk.scanned(vec![s.clone()]);
        let v = desk.ok(&format!("/changes?since={mark}"));
        assert_eq!(v["read"], json!(["sessions", "s"]));
        assert_eq!(desk.ok("/sessions")["sessions"][0]["doing"], format!("step {n}"));
        mark = mark_of(&v);
    }
}

#[test]
fn the_new_requests_need_a_token_and_only_read() {
    let tmp = TempDir::new().unwrap();
    let (addr, p) = up(&tmp);
    let token = pair(addr, &p, "phone");
    for path in ["/session?id=one", "/changes", "/usage"] {
        assert_eq!(get(addr, path, None).0, 401, "{path}");
        assert_eq!(get(addr, path, Some("no")).0, 401, "{path}");
        assert_eq!(get(addr, path, Some(&token)).0, 200, "{path}");
        let post = format!("POST {path} HTTP/1.1\r\nAuthorization: Bearer {token}\r\nContent-Length: 0\r\n\r\n");
        assert_eq!(raw(addr, post.as_bytes()).0, 405, "{path}");
    }
    assert_eq!(get(addr, "/session?after=7&id=one&id=two", Some(&token)).1, json!({"id": "one", "next": 7, "may_act": false}));
}

#[test]
fn usage_comes_from_what_was_saved() {
    let desk = Desk::new();
    assert_eq!(desk.ok("/usage"), json!({"plans": []}));
}
