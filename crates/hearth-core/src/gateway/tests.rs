use super::doors::start;
use super::job_projects::JobProjects;
use super::*;
use crate::anvil::{BudgetSummary, JobKind, Slot, SlotState, Weight};
use crate::machine::{MachineProject, SpawnMode};
use crate::model::{Provider, SessionRecord, SessionStatus, TokenUsage};
use crate::paths::HearthPaths;
use crate::serve::{SlotView, StatusView};
use crate::HearthEngine;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tempfile::TempDir;

const MARKER: &str = "SECRET-TRANSCRIPT-MARKER-91f3";

pub(super) struct Fake;
impl GatewaySource for Fake {
    fn machine_name(&self) -> String {
        "test-box".into()
    }
    fn env(&self) -> Value {
        json!({"name": "test-box"})
    }
    fn sessions(&self) -> Value {
        json!({"sessions": []})
    }
    fn anvil(&self) -> Value {
        json!({"running": 0})
    }
    fn session(&self, id: &str, after: Option<u64>) -> Option<Value> {
        (id == "one").then(|| json!({"id": id, "next": after}))
    }
    fn usage(&self) -> Value {
        json!({"plans": []})
    }
    fn stamps(&self) -> Stamps {
        HashMap::from([(Thing::Sessions, 1), (Thing::Anvil, 1)])
    }
}

pub(super) fn paths(tmp: &TempDir) -> HearthPaths {
    HearthPaths {
        agy_brain_dir: tmp.path().join("brain"),
        claude_projects_dir: tmp.path().join("projects"),
        hearth_state_dir: tmp.path().join("state"),
        code_roots: vec![],
    }
}

pub(super) fn store(p: &HearthPaths) -> Store {
    Store::open(p).unwrap()
}

fn any_port() -> SocketAddr {
    "127.0.0.1:0".parse().unwrap()
}

pub(super) fn up_with(tmp: &TempDir, source: Arc<dyn GatewaySource>) -> (SocketAddr, HearthPaths) {
    let p = paths(tmp);
    let gw = Gateway::new(store(&p), source);
    (start(any_port(), gw, None).unwrap(), p)
}

pub(super) fn up(tmp: &TempDir) -> (SocketAddr, HearthPaths) {
    up_with(tmp, Arc::new(Fake))
}

/// Sends raw bytes, then half-closes; returns (status, body JSON). Status 0: no answer (reset or closed).
pub(super) fn raw(addr: SocketAddr, bytes: &[u8]) -> (u16, Value) {
    let mut s = TcpStream::connect(addr).unwrap();
    // Longer than the longest wait for a change.
    s.set_read_timeout(Some(Duration::from_secs(35))).unwrap();
    let _ = s.write_all(bytes);
    let _ = s.shutdown(Shutdown::Write);
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    let text = String::from_utf8_lossy(&out).into_owned();
    let status = text.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    let body = text.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
    (status, serde_json::from_str(body).unwrap_or(Value::Null))
}

pub(super) fn get(addr: SocketAddr, path: &str, token: Option<&str>) -> (u16, Value) {
    let auth = token.map(|t| format!("Authorization: Bearer {t}\r\n")).unwrap_or_default();
    raw(addr, format!("GET {path} HTTP/1.1\r\nHost: x\r\n{auth}\r\n").as_bytes())
}

pub(super) fn post_pair(addr: SocketAddr, code: &str, name: &str) -> (u16, Value) {
    let body = json!({"code": code, "name": name}).to_string();
    raw(addr, format!("POST /pair HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes())
}

pub(super) fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

pub(super) fn pair(addr: SocketAddr, p: &HearthPaths, name: &str) -> String {
    let code = store(p).create_code(name, now()).unwrap();
    let (st, v) = post_pair(addr, &code, "");
    assert_eq!(st, 200, "{v}");
    v["token"].as_str().unwrap().to_string()
}

pub(super) fn token_in(s: &Store, name: &str, at: i64) -> String {
    let code = s.create_code(name, at).unwrap();
    s.redeem(&code, "", at).unwrap().unwrap().1
}

#[test]
fn nothing_answers_without_a_valid_token() {
    let tmp = TempDir::new().unwrap();
    let (addr, p) = up(&tmp);
    for path in ["/env", "/sessions", "/anvil"] {
        assert_eq!(get(addr, path, None).0, 401, "{path} open");
        assert_eq!(get(addr, path, Some("not-a-token")).0, 401, "{path} took a bad token");
        assert_eq!(get(addr, path, Some("")).0, 401);
    }
    let token = pair(addr, &p, "phone");
    for path in ["/env", "/sessions", "/anvil"] {
        assert_eq!(get(addr, path, Some(&token)).0, 200, "{path}");
    }
    assert_eq!(get(addr, "/nothing", Some(&token)).0, 404);
}

#[test]
fn a_code_works_once_and_a_code_in_the_body_is_enough() {
    let tmp = TempDir::new().unwrap();
    let (addr, p) = up(&tmp);
    let code = store(&p).create_code("tablet", now()).unwrap();
    assert_eq!(post_pair(addr, &code, "").0, 200);
    assert_eq!(post_pair(addr, &code, "").0, 403);
}

#[test]
fn a_code_ends_after_ten_minutes() {
    let tmp = TempDir::new().unwrap();
    let s = store(&paths(&tmp));
    let code = s.create_code("old", 1_000).unwrap();
    assert!(s.redeem(&code, "", 1_000 + CODE_TTL_SECS + 1).unwrap().is_none());
    let fresh = s.create_code("fresh", 1_000).unwrap();
    assert!(s.redeem(&fresh, "", 1_000 + CODE_TTL_SECS - 1).unwrap().is_some());
}

#[test]
fn revoked_and_idle_tokens_are_refused() {
    let tmp = TempDir::new().unwrap();
    let s = store(&paths(&tmp));
    let t = token_in(&s, "a", 100);
    assert!(s.authorize(&t, 200).unwrap());
    assert!(s.revoke("a").unwrap());
    assert!(!s.authorize(&t, 201).unwrap());

    let t = token_in(&s, "b", 100);
    assert!(!s.authorize(&t, 100 + TOKEN_IDLE_SECS + 1).unwrap(), "idle 30 days");
    assert!(s.list(100 + TOKEN_IDLE_SECS + 1).unwrap().is_empty(), "pruned");
    // Use keeps a token alive.
    let t = token_in(&s, "c", 100);
    assert!(s.authorize(&t, 100 + TOKEN_IDLE_SECS - 10).unwrap());
    assert!(s.authorize(&t, 100 + TOKEN_IDLE_SECS + 1000).unwrap());
}

#[test]
fn revoking_a_device_also_drops_its_pending_codes() {
    let tmp = TempDir::new().unwrap();
    let s = store(&paths(&tmp));
    let code = s.create_code("lost", 10).unwrap();
    assert!(!s.revoke("lost").unwrap(), "no token yet");
    assert!(s.redeem(&code, "", 11).unwrap().is_none());
}

#[test]
fn idle_expiry_over_the_wire() {
    let tmp = TempDir::new().unwrap();
    let (addr, p) = up(&tmp);
    // A token last used 31 days ago.
    let old = now() - TOKEN_IDLE_SECS - 3600;
    let t = token_in(&store(&p), "stale", old);
    assert_eq!(get(addr, "/env", Some(&t)).0, 401);
    let fresh = pair(addr, &p, "fresh");
    assert_eq!(get(addr, "/env", Some(&fresh)).0, 200);
}

#[test]
fn tokens_are_stored_only_as_hashes() {
    let tmp = TempDir::new().unwrap();
    let p = paths(&tmp);
    let s = store(&p);
    let code = s.create_code("d", 0).unwrap();
    let token = s.redeem(&code, "", 0).unwrap().unwrap().1;
    let db = crate::db::HearthDb::open(&p).unwrap();
    let hashes: Vec<String> = db
        .conn
        .prepare("SELECT hash FROM gateway_tokens UNION ALL SELECT hash FROM gateway_codes")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    assert!(hashes.contains(&sha256_hex(&token)));
    assert!(hashes.iter().all(|h| *h != token && *h != code));
}

#[test]
fn a_revoked_token_stays_dead_while_authorize_races_it() {
    let tmp = TempDir::new().unwrap();
    let p = paths(&tmp);
    let (a, b) = (store(&p), store(&p));
    let t = token_in(&a, "racer", 0);
    let tok = t.clone();
    let h = std::thread::spawn(move || {
        // Each call is 100 s later than the last, so each one also rewrites last_used.
        for i in 1..=300 {
            let _ = a.authorize(&tok, i * 100);
        }
    });
    std::thread::sleep(Duration::from_millis(5));
    b.revoke("racer").unwrap();
    h.join().unwrap();
    assert!(!b.authorize(&t, 1).unwrap());
    assert!(b.list(1).unwrap().is_empty());
}

#[test]
fn concurrent_redeem_of_one_code_succeeds_exactly_once() {
    let tmp = TempDir::new().unwrap();
    let p = paths(&tmp);
    let code = store(&p).create_code("once", 5).unwrap();
    let handles: Vec<_> = (0..8)
        .map(|_| {
            let (p, code) = (p.clone(), code.clone());
            std::thread::spawn(move || store(&p).redeem(&code, "", 6).map(|r| r.is_some()).unwrap_or(false))
        })
        .collect();
    let wins = handles.into_iter().map(|h| h.join().unwrap()).filter(|w| *w).count();
    assert_eq!(wins, 1);
}

pub(super) fn project(path: &str, name: &str) -> MachineProject {
    MachineProject { path: path.into(), name: Some(name.into()), private: false, spawn: SpawnMode::Worktree }
}

/// A session as Hearth stores it, quiet and with no transcript.
pub(super) fn rec(id: &str, cwd: Option<&str>, repo: &str) -> SessionRecord {
    let now = chrono::Utc::now();
    SessionRecord {
        id: id.into(),
        provider: Provider::Anthropic,
        model: "m".into(),
        title: "Fix the shop".into(),
        repo: repo.into(),
        cwd: cwd.map(Into::into),
        branch: None,
        status: SessionStatus::Idle,
        last_role: "assistant".into(),
        last_message: MARKER.into(),
        recent_messages: Vec::new(),
        started_at: Some(now),
        updated_at: Some(now),
        last_turn_secs: None,
        active_secs: 0.0,
        turn_count: 2,
        tokens: TokenUsage::default(),
        images: Vec::new(),
        source_path: None,
        is_subagent: false,
        pending_questions: Vec::new(),
        work: Default::default(),
        archived: false,
        pinned: false,
        notes: String::new(),
        parent_session_id: None,
        custom_title: None,
        live: None,
    }
}

fn rows(sessions: &[SessionRecord], projects: &[MachineProject]) -> Vec<Value> {
    session_rows(sessions, projects, chrono::Utc::now())["sessions"].as_array().unwrap().clone()
}

#[test]
fn sessions_carry_a_title_but_no_message_and_only_allowed_projects() {
    // No folder: the project name decides (the folder rules have their own tests).
    let mut all = vec![rec("0123456789-a", None, "shop"), rec("b", None, "shop"), rec("c", None, "other")];
    let projects = vec![project("D:/nowhere", "shop")];
    let v = rows(&all, &projects);
    let text = Value::from(v.clone()).to_string();
    assert!(!text.contains(MARKER), "{text}");
    assert!(text.contains("Fix the shop") && text.contains("needs_you") && text.contains("last_activity"));
    assert_eq!(v.len(), 2);
    assert!(v.iter().all(|r| r["project"] == "shop"));
    assert_eq!(v[0]["id"], "0123456789-a", "whole, so that the phone can ask for it");
    assert!(rows(&all, &[]).is_empty(), "an empty allow-list shows nothing");
    all[0].custom_title = Some("My own title".into());
    all[1].title = format!("{} A_KEY=abc", "t".repeat(60));
    let v = rows(&all, &projects);
    assert_eq!(v[0]["title"], "My own title", "the user's own comes first");
    assert_eq!(v[1]["title"], format!("{} A_KEY=[hidd…", "t".repeat(60)));
}

/// With every provider off, `/env` starts none of their programs.
pub(super) fn no_probes(cfg: &mut crate::HearthConfig) {
    for pc in [&mut cfg.google, &mut cfg.anthropic, &mut cfg.opencode, &mut cfg.openrouter, &mut cfg.mistral, &mut cfg.groq, &mut cfg.google_api, &mut cfg.vercel] {
        pc.enabled = false;
    }
}

fn listed(cwd: Option<&str>, repo: &str, projects: &[MachineProject]) -> usize {
    rows(&[rec("a", cwd, repo)], projects).len()
}

#[test]
fn the_allow_list_matches_whole_path_components_only() {
    let api = vec![project("D:\\code\\api", "api")];
    assert_eq!(listed(Some("D:\\code\\api"), "api", &api), 1);
    assert_eq!(listed(Some("D:\\code\\api\\sub\\dir"), "api", &api), 1);
    assert_eq!(listed(Some("d:/CODE/Api"), "other", &api), cfg!(windows) as usize, "case folds on Windows only");
    // Same project name, another place: not exposed.
    assert_eq!(listed(Some("D:\\clients\\acme\\api"), "api", &api), 0);
    // A string prefix is not a path prefix.
    assert_eq!(listed(Some("D:\\code\\api-old"), "api-old", &api), 0);
    assert_eq!(listed(Some("D:\\code\\api\\..\\secret"), "api", &api), 0);
    // The name decides only when the session has no folder at all.
    assert_eq!(listed(None, "api", &api), 1);
    // A name that a private project has too may mean that one.
    let mut twin = project("D:\\clients\\api", "API");
    twin.private = true;
    for both in [[api[0].clone(), twin.clone()], [twin, api[0].clone()]] {
        assert_eq!(listed(None, "api", &both), 0);
        assert_eq!(listed(Some("D:\\code\\api"), "api", &both), 1, "its folder tells");
    }
    // A project with no path exposes nothing by folder, and nothing at all with a folder-less name match by path.
    let blank = vec![project("", "api")];
    assert_eq!(listed(Some("D:\\anything"), "api", &blank), 0);
    assert_eq!(listed(Some(""), "api", &blank), 0);
}

#[test]
fn a_private_project_is_named_nowhere() {
    let base = HearthEngine::demo_snapshot(Vec::new());
    let mut private = project("D:\\code\\vault", "vault");
    private.private = true;
    let projects = vec![project("D:\\code", "code"), private];
    assert_eq!(listed(Some("D:\\code\\vault\\x"), "vault", &projects), 0, "the longest match is private");
    assert_eq!(listed(Some("D:\\code\\other"), "other", &projects), 1);
    let mut cfg = crate::HearthConfig::default();
    cfg.machine.projects = projects;
    let d = crate::machine::descriptor(&cfg, crate::machine::local_os(), Vec::new(), &base, None);
    let env = gateway_env(&d, true).to_string();
    assert!(env.contains("\"code\"") && !env.contains("vault") && !env.contains("\"private\":true"), "{env}");
    assert!(!env.contains("D:\\\\code"), "{env}");
}

#[test]
fn live_env_has_no_project_paths_and_live_sessions_start_empty() {
    use crate::serve::{Service, SystemRam};
    let tmp = TempDir::new().unwrap();
    let p = paths(&tmp);
    let repo = tmp.path().join("PATHMARK-secret-folder").join("proj");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    let mut cfg = crate::HearthConfig::default();
    cfg.machine.add_project(&repo, false, false).unwrap();
    no_probes(&mut cfg);
    cfg.save(&p).unwrap();
    let db = crate::db::HearthDb::open(&p).unwrap();
    let sched = crate::anvil::Scheduler::new(
        crate::anvil::Budget::for_machine(4, 8000),
        crate::anvil::Policy::default(),
    );
    let service = Service::new(sched, db, Box::new(crate::os::SystemProbe), Box::new(SystemRam), None).unwrap();
    let live = LiveSource::new(p, Arc::new(std::sync::Mutex::new(service)));
    let env = live.env().to_string();
    assert!(!env.contains("PATHMARK"), "{env}");
    assert!(env.contains("\"proj\""), "{env}");
    assert!(["ready", "unknown"].contains(&live.env()["providers_state"].as_str().unwrap()));
    assert!(live.sessions()["sessions"].as_array().unwrap().is_empty());
    assert!(live.anvil().get("running").is_some());
}

#[test]
fn write_methods_are_refused() {
    let tmp = TempDir::new().unwrap();
    let (addr, p) = up(&tmp);
    let token = pair(addr, &p, "phone");
    for m in ["POST", "PUT", "DELETE", "PATCH"] {
        let req = format!("{m} /env HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {token}\r\nContent-Length: 0\r\n\r\n");
        assert_eq!(raw(addr, req.as_bytes()).0, 405, "{m}");
    }
    assert_eq!(raw(addr, b"GET /pair HTTP/1.1\r\n\r\n").0, 405);
}

#[test]
fn oversized_and_malformed_requests_are_refused_and_serve_survives() {
    let tmp = TempDir::new().unwrap();
    let (addr, _p) = up(&tmp);
    // A reset can eat the answer on Windows (status 0); either way it is refused.
    let big = format!("GET /env HTTP/1.1\r\nX-Pad: {}\r\n\r\n", "a".repeat(MAX_REQUEST + 100));
    assert!(matches!(raw(addr, big.as_bytes()).0, 431 | 0));
    let body = format!("POST /pair HTTP/1.1\r\nContent-Length: {}\r\n\r\n", MAX_REQUEST * 2);
    assert!(matches!(raw(addr, body.as_bytes()).0, 413 | 0));
    // Content-Length near usize::MAX must not wrap into a slice panic.
    for len in ["18446744073709551615", "18446744073709551610", "99999999999999999999999", "-1", "abc"] {
        let req = format!("POST /pair HTTP/1.1\r\nContent-Length: {len}\r\n\r\n");
        assert!(matches!(raw(addr, req.as_bytes()).0, 413 | 400), "{len}");
    }
    // Garbage, and serve's control-protocol envelope.
    assert_eq!(raw(addr, &[0xff, 0xfe, 0x00, 0x80, b'\r', b'\n', b'\r', b'\n']).0, 400);
    assert_eq!(raw(addr, b"\xf0\x28\x8c\x28 \r\n\r\n").0, 400);
    assert_eq!(raw(addr, b"{\"token\":\"x\",\"request\":{\"kind\":\"status\"}}\n").0, 400);
    assert_eq!(raw(addr, b"GET\r\n\r\n").0, 400);
    // Still alive.
    assert_eq!(get(addr, "/env", None).0, 401);
}

#[test]
fn a_slow_client_gets_a_total_deadline_not_a_per_read_one() {
    let tmp = TempDir::new().unwrap();
    let (addr, _p) = up(&tmp);
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
    let t = Instant::now();
    let mut closed_at = None;
    // One byte a second: every read would succeed within a 5 s per-read timeout.
    for b in b"GET /env HTTP/1.1\r\nX: aaaaaaaaaaaaaaaaaaaaa".iter() {
        if s.write_all(&[*b]).is_err() {
            closed_at = Some(t.elapsed());
            break;
        }
        let mut buf = [0u8; 512];
        match s.read(&mut buf) {
            Ok(0) => {
                closed_at = Some(t.elapsed());
                break;
            }
            Ok(_) => {
                closed_at = Some(t.elapsed());
                break;
            }
            Err(_) => {}
        }
        if t.elapsed() > Duration::from_secs(9) {
            break;
        }
    }
    let at = closed_at.expect("the server never gave up on a slow client");
    assert!(at < Duration::from_secs(8), "{at:?}");
    assert!(at >= Duration::from_secs(3), "{at:?}");
}

#[test]
fn old_config_loads_with_the_gateway_off() {
    let cfg: crate::HearthConfig = serde_json::from_str(r#"{"poll_interval_secs": 5}"#).unwrap();
    assert!(!cfg.gateway.enabled);
    assert_eq!(cfg.gateway.port, 7480);
}

#[test]
fn without_encryption_no_door_opens_on_a_network() {
    let tmp = TempDir::new().unwrap();
    let p = paths(&tmp);
    for open in ["0.0.0.0:0", "[::]:0", "192.0.2.7:0"] {
        let refused = start(open.parse().unwrap(), Gateway::new(store(&p), Arc::new(Fake)), None).unwrap_err();
        assert!(refused.contains("not encrypted"), "{refused}");
    }
}

#[test]
fn the_code_is_taken_from_the_body_never_the_url() {
    let tmp = TempDir::new().unwrap();
    let (addr, p) = up(&tmp);
    let code = store(&p).create_code("phone", now()).unwrap();
    let req = format!("POST /pair?code={code}&name=phone HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\n\r\n");
    assert_eq!(raw(addr, req.as_bytes()).0, 403);
    assert_eq!(post_pair(addr, &code, "").0, 200, "the code was not spent by the URL attempt");
}

#[test]
fn a_name_that_is_taken_gets_a_suffix_and_never_replaces_a_token() {
    let tmp = TempDir::new().unwrap();
    let s = store(&paths(&tmp));
    let first = token_in(&s, "laptop", 10);
    let c2 = s.create_code("laptop", 11).unwrap();
    let (name, second) = s.redeem(&c2, "", 12).unwrap().unwrap();
    assert_eq!(name, "laptop-2");
    assert!(s.authorize(&first, 13).unwrap(), "the first laptop is untouched");
    assert!(s.authorize(&second, 13).unwrap());
    let c3 = s.create_code("laptop", 14).unwrap();
    assert_eq!(s.redeem(&c3, "", 15).unwrap().unwrap().0, "laptop-3");
}

#[test]
fn machine_names_from_a_server_are_cleaned() {
    assert_eq!(machines_sanitize("bad\u{1b}[31mname\n", "x"), "bad[31mname");
    assert_eq!(machines_sanitize(&"a".repeat(100), "x").len(), 40);
    assert_eq!(machines_sanitize("\u{7}\n", "1.2.3.4:7480"), "1.2.3.4:7480");
    assert_eq!(machines_sanitize("ev\u{202e}il\u{200b}\u{feff}\u{2066}box", "x"), "evilbox");
    assert_eq!(clean_device("lap\u{202e}top\u{200d}"), Ok("laptop".to_string()));
}

fn machines_sanitize(raw: &str, fb: &str) -> String {
    super::machines::sanitize_name(raw, fb)
}

/// A job of `shop` that waits since 30 minutes, runs since 10, or ended 4 minutes ago.
pub(super) fn job(id: u64, state: SlotState, position: Option<usize>) -> SlotView {
    let now = chrono::Utc::now();
    let ago = |m: i64| now - chrono::Duration::minutes(m);
    SlotView {
        slot: Slot {
            id,
            holder: format!("lead-{id}"),
            provider: None,
            repo: r"D:\code\SECRETDIR\shop".into(),
            command: format!("cargo test {MARKER}"),
            kind: JobKind::Test,
            weight: Weight::exclusive(),
            pid: 4242,
            expected_secs: Some(900),
            state,
            lease_expires_at: now,
            created_at: ago(30),
            started_at: (state != SlotState::Queued).then(|| ago(10)),
            ended_at: (!state.is_live()).then(|| ago(4)),
            night_only: false,
            night_skip: false,
            failed: None,
            session: None,
            name: None,
        },
        position,
        deferred: None,
        waits_for: None,
    }
}

#[test]
fn the_queue_names_jobs_but_never_their_commands_or_folders() {
    let slot = job;
    let mut slots = vec![slot(1, SlotState::Queued, Some(2)), slot(2, SlotState::Queued, Some(1)), slot(3, SlotState::Running, None)];
    slots.extend((10..70).map(|i| slot(i, SlotState::Queued, Some(i as usize))));
    slots.extend((80..99).map(|i| slot(i, SlotState::Done, None)));
    let sched = crate::anvil::Scheduler::new(crate::anvil::Budget::for_machine(4, 8000), crate::anvil::Policy::default());
    let summary: BudgetSummary = sched.summary();
    let view = StatusView { summary, slots, unread: vec![], holds: vec![] };
    let now = chrono::Utc::now();
    let anvil_view = |view: &StatusView, projects: &[MachineProject]| {
        super::live::anvil_view(view, &JobProjects::new(projects, HashMap::new()), now)
    };
    let v = anvil_view(&view, &[project(r"D:\code\SECRETDIR", "shops")]);
    let jobs = v["jobs"].as_array().unwrap();
    let ids: Vec<u64> = jobs.iter().map(|j| j["id"].as_u64().unwrap()).collect();
    assert_eq!(ids[..3], [3, 2, 1], "running first, then in the queue's order");
    assert_eq!(jobs.len(), 46, "40 live and 6 ended");
    assert_eq!((jobs[0]["secs"].as_i64(), jobs[1]["secs"].as_i64(), jobs[45]["secs"].as_i64()), (Some(600), Some(1800), Some(360)));
    assert_eq!((jobs[0]["who"].as_str(), jobs[0]["project"].as_str(), jobs[0]["kind"].as_str()), (Some("lead-3"), Some("shops"), Some("test")), "the project's name in the settings");
    let text = v.to_string();
    assert!(!text.contains(MARKER) && !text.contains("SECRETDIR") && !text.contains("4242"), "{text}");

    // The same jobs of a private project, of no known one, and by a bare name.
    let mut private = project(r"D:\code\SECRETDIR\shop", "shop");
    private.private = true;
    let hidden = anvil_view(&view, &[project(r"D:\code", "code"), private.clone()]);
    assert_eq!(hidden, anvil_view(&view, &[]), "private and unknown look the same");
    assert_eq!(hidden["jobs"].as_array().unwrap().len(), 46, "the jobs still count");
    assert!(hidden["jobs"].as_array().unwrap().iter().all(|j| j["who"] == "" && j["project"] == "" && j["private"] == true));
    let mut bare = view.clone();
    bare.slots.iter_mut().for_each(|s| s.slot.repo = "Shop".into());
    let first = |projects: &[MachineProject]| anvil_view(&bare, projects)["jobs"][0]["project"].clone();
    let open = project(r"D:\elsewhere\shop", "shop");
    assert_eq!(first(std::slice::from_ref(&open)), "shop");
    assert_eq!(first(&[open.clone(), private.clone()]), "", "a name that a private project also has is not shown");

    // The change stamp: a private job that ends, or starts, changes nothing.
    let stamp = |slots: &[SlotView], projects: &[MachineProject]| {
        let jobs: Vec<_> = slots.iter().map(|v| (v.slot.clone(), v.position)).collect();
        super::live::queue_stamp(&jobs, &JobProjects::new(projects, HashMap::new()))
    };
    let hush = |mut v: SlotView| {
        v.slot.repo = r"D:\elsewhere\vault".into();
        v
    };
    let mut vault = project(r"D:\elsewhere\vault", "vault");
    vault.private = true;
    let projects = [private, open, vault, project(r"D:\code", "code")];
    let ours = |mut v: SlotView| {
        v.slot.repo = r"D:\code\x".into();
        v
    };
    let before = stamp(&[ours(slot(1, SlotState::Running, None)), hush(slot(2, SlotState::Queued, Some(1)))], &projects);
    assert_eq!(before, stamp(&[ours(slot(1, SlotState::Running, None))], &projects));
    assert_eq!(before, stamp(&[ours(slot(1, SlotState::Running, None)), hush(slot(2, SlotState::Running, None))], &projects));
    assert_ne!(before, stamp(&[ours(slot(1, SlotState::Queued, Some(1))), hush(slot(2, SlotState::Queued, Some(2)))], &projects));
    assert_ne!(before, stamp(&[], &projects));
}

#[test]
fn session_rows_mark_ended_turns_and_keep_quiet_builds_open() {
    use crate::gateway::changes::Thing;
    use crate::model::{LiveState, LiveStatus, Provider, SessionRecord, SessionStatus};
    use std::path::PathBuf;

    let now = chrono::Utc::now();
    let projects = [project(r"D:\code\hearth", "hearth")];
    let mut s = SessionRecord {
        id: "s-ended-1".into(),
        provider: Provider::Anthropic,
        model: "Claude".into(),
        title: "Build check".into(),
        repo: "hearth".into(),
        cwd: Some(PathBuf::from(r"D:\code\hearth")),
        branch: None,
        status: SessionStatus::Idle,
        last_role: "tool".into(),
        last_message: String::new(),
        recent_messages: vec![],
        started_at: Some(now),
        updated_at: Some(now),
        last_turn_secs: None,
        active_secs: 0.0,
        turn_count: 1,
        tokens: Default::default(),
        images: vec![],
        source_path: None,
        is_subagent: false,
        pending_questions: vec![],
        work: Default::default(),
        archived: false,
        pinned: false,
        notes: String::new(),
        parent_session_id: None,
        custom_title: None,
        live: None,
    };

    // Quiet mid-turn after a tool call (no live registry entry): not marked ended.
    let quiet = super::live::session_rows(std::slice::from_ref(&s), &projects, now);
    assert_eq!(quiet["sessions"][0]["ended"], json!(false));
    let stamp_quiet = super::live::session_stamps(std::slice::from_ref(&s), &projects);

    // Assistant replied: marked ended, and the Sessions change stamp moves so waiting phones wake up.
    s.last_role = "assistant".into();
    let done = super::live::session_rows(std::slice::from_ref(&s), &projects, now);
    assert_eq!(done["sessions"][0]["ended"], json!(true));
    let stamp_done = super::live::session_stamps(std::slice::from_ref(&s), &projects);
    assert_ne!(stamp_quiet.get(&Thing::Sessions), stamp_done.get(&Thing::Sessions));

    // A live registry entry that explicitly reports Idle also marks ended even if last_role is "tool".
    s.last_role = "tool".into();
    s.live = Some(LiveState { status: LiveStatus::Idle, since: Some(now), name: None, asks: false });
    let live_idle = super::live::session_rows(std::slice::from_ref(&s), &projects, now);
    assert_eq!(live_idle["sessions"][0]["ended"], json!(true));

    // While live Busy or Waiting, never marked ended.
    s.live = Some(LiveState { status: LiveStatus::Busy, since: Some(now), name: None, asks: false });
    assert_eq!(super::live::session_rows(std::slice::from_ref(&s), &projects, now)["sessions"][0]["ended"], json!(false));
}

#[test]
fn projects_and_diff_hide_private_projects_and_refuse_traversal() {
    use crate::model::{Provider, SessionRecord, SessionStatus};
    use std::path::PathBuf;

    let tmp = TempDir::new().unwrap();
    let open = tmp.path().join("open-shop");
    let secret = tmp.path().join("secret-vault");
    for repo in [&open, &secret] {
        std::fs::create_dir_all(repo).unwrap();
        let g = |args: &[&str]| crate::git::git(repo, args).unwrap();
        g(&["init", "-q", "-b", "main"]);
        for (k, v) in [("user.name", "t"), ("user.email", "t@t")] {
            g(&["config", k, v]);
        }
        std::fs::write(repo.join("app.rs"), "fn main() {}\n").unwrap();
        g(&["add", "app.rs"]);
        g(&["commit", "-q", "-m", "init"]);
    }
    // Create one Hearth worktree with a change on `open-shop`.
    let copies = tmp.path().join("copies");
    let (_, wt) = crate::git::create_task_worktree(&copies, "hearth/", &open, "Phone diff").unwrap();
    std::fs::write(wt.path.join("app.rs"), "fn main() { println!(\"hi\"); }\n").unwrap();

    let mut priv_proj = project(&secret.to_string_lossy(), "secret-vault");
    priv_proj.private = true;
    let projects = [project(&open.to_string_lossy(), "open-shop"), priv_proj];

    // 1. projects_view exposes only allowed projects, with worktree health, matched session_id, and zero absolute paths.
    let make_sess = |id: &str, repo: &str, cwd: PathBuf| SessionRecord {
        id: id.into(),
        provider: Provider::Anthropic,
        model: "Claude".into(),
        title: "Work".into(),
        repo: repo.into(),
        cwd: Some(cwd),
        branch: None,
        status: SessionStatus::Idle,
        last_role: "assistant".into(),
        last_message: String::new(),
        recent_messages: vec![],
        started_at: None,
        updated_at: None,
        last_turn_secs: None,
        active_secs: 0.0,
        turn_count: 1,
        tokens: Default::default(),
        images: vec![],
        source_path: None,
        is_subagent: false,
        pending_questions: vec![],
        work: Default::default(),
        archived: false,
        pinned: false,
        notes: String::new(),
        parent_session_id: None,
        custom_title: None,
        live: None,
    };
    let sessions = [
        make_sess("s-open", "open-shop", wt.path.clone()),
        make_sess("s-priv", "secret-vault", secret.clone()),
    ];
    let pv = super::live::projects_view(&projects, &[], &sessions);
    let open_name = open.file_name().unwrap().to_string_lossy().to_string();
    let serialized = pv.to_string();
    assert!(!serialized.contains("secret-vault"), "{serialized}");
    // Verify no parsed string anywhere in /projects holds a drive letter or full local folder path (L1).
    fn check_no_paths(v: &Value, forbidden: &str) {
        match v {
            Value::String(s) => assert!(!s.contains(forbidden) && !s.contains(":\\") && !s.contains(":/"), "leaked path: {s}"),
            Value::Array(a) => a.iter().for_each(|x| check_no_paths(x, forbidden)),
            Value::Object(m) => m.values().for_each(|x| check_no_paths(x, forbidden)),
            _ => {}
        }
    }
    check_no_paths(&pv, &tmp.path().file_name().unwrap().to_string_lossy());
    assert_eq!(pv["projects"].as_array().unwrap().len(), 1);
    assert_eq!(pv["projects"][0]["name"], open_name);
    assert_eq!(pv["projects"][0]["worktrees"][0]["branch"], "hearth/phone-diff");
    assert_eq!(pv["projects"][0]["worktrees"][0]["dirty"], 1);
    assert_eq!(pv["projects"][0]["worktrees"][0]["session_id"], "s-open");

    // 2. session_diff returns changed files + unified patch for worktree of allowed project, None for private project.
    assert!(super::live::session_diff(&sessions, &projects, "s-priv", None).is_none());
    let d = super::live::session_diff(&sessions, &projects, "s-open", Some("app.rs")).unwrap();
    assert_eq!(d["branch"], "hearth/phone-diff");
    assert_eq!(d["files"][0]["path"], "app.rs");
    assert!(d["patch"].as_str().unwrap().contains("println!"));

    // 2b. Private subfolder inside an allowed repo is excluded from counts, file lists, and patches (B1),
    //     and a session in an allowed subfolder inside a private parent only sees its own subfolder (B1 + M2).
    let diary = open.join("diary");
    std::fs::create_dir_all(&diary).unwrap();
    std::fs::write(diary.join("note.txt"), "top secret diary\n").unwrap();
    let sub_pub = secret.join("public");
    std::fs::create_dir_all(&sub_pub).unwrap();
    std::fs::write(sub_pub.join("ok.rs"), "pub fn ok() {}\n").unwrap();
    std::fs::write(secret.join("vault.rs"), "const VAULT: &str = \"x\";\n").unwrap();

    let mut priv_diary = project(&diary.to_string_lossy(), "diary");
    priv_diary.private = true;
    let nested_projects = [
        project(&open.to_string_lossy(), "open-shop"),
        priv_diary,
        project(&sub_pub.to_string_lossy(), "public"),
        projects[1].clone(),
    ];
    let nested_sessions = [
        make_sess("s-main", "open-shop", open.clone()),
        make_sess("s-sub", "public", sub_pub.clone()),
    ];
    let main_diff = super::live::session_diff(&nested_sessions, &nested_projects, "s-main", None).unwrap();
    assert_eq!(main_diff["total_files"], 0, "private subfolder file must not be counted");
    assert!(super::live::session_diff(&nested_sessions, &nested_projects, "s-main", Some("diary/note.txt")).is_none());
    let pv_nested = super::live::projects_view(&nested_projects, &[], &nested_sessions);
    assert_eq!(pv_nested["projects"][0]["main_dirty"], 0, "private subfolder must not count in main_dirty");

    let sub_diff = super::live::session_diff(&nested_sessions, &nested_projects, "s-sub", Some("public/ok.rs")).unwrap();
    assert_eq!(sub_diff["total_files"], 1, "only allowed subfolder file counted");
    assert_eq!(sub_diff["files"][0]["path"], "public/ok.rs");
    assert!(sub_diff["patch"].as_str().unwrap().contains("pub fn ok"), "subfolder session resolves patch from repo top");
    assert!(super::live::session_diff(&nested_sessions, &nested_projects, "s-sub", Some("vault.rs")).is_none());

    // 2c. Sensitive files (.env) have their patch hidden, and secrets across the 64KB cut are hidden before truncation (B3).
    std::fs::write(wt.path.join(".env"), "API_KEY=sk-test1234567890\n").unwrap();
    let env_d = super::live::session_diff(&sessions, &projects, "s-open", Some(".env")).unwrap();
    assert!(env_d["patch"].is_null());
    assert!(env_d["note"].as_str().unwrap().contains("hidden"));

    let big = format!("{}key=sk-1234567890abcdef123456\n", "x\n".repeat(33_000));
    std::fs::write(wt.path.join("big.txt"), big).unwrap();
    let big_d = super::live::session_diff(&sessions, &projects, "s-open", Some("big.txt")).unwrap();
    assert_eq!(big_d["truncated"], true);
    assert!(!big_d["patch"].as_str().unwrap().contains("sk-1234"));

    // 3. Gateway refuses path traversal and Windows alias spellings in /diff, /project/files, /project/file, /project/diff.
    let (addr, p) = up(&tmp);
    let token = pair(addr, &p, "phone");
    assert_eq!(get(addr, "/diff?id=s-open&file=../secret.txt", Some(&token)).0, 400);
    assert_eq!(get(addr, "/diff?id=s-open&file=C:/Windows/win.ini", Some(&token)).0, 400);
    assert_eq!(get(addr, "/project/files?project=open-shop&path=../secret", Some(&token)).0, 400);
    assert_eq!(get(addr, "/project/file?project=open-shop&path=.git/config", Some(&token)).0, 400);
    assert_eq!(get(addr, "/project/file?project=open-shop&path=.git./config", Some(&token)).0, 400);
    assert_eq!(get(addr, "/project/file?project=open-shop&path=server.key.", Some(&token)).0, 400);
    assert_eq!(get(addr, "/project/diff?project=open-shop&file=../secret", Some(&token)).0, 400);
    assert_eq!(get(addr, "/projects", Some(&token)).0, 200);
    // Unencrypted POST /worktree/clean is refused (403, M8).
    let unenc_body = json!({"id":"open-shop","branch":"hearth/done","mark":"m1"}).to_string();
    let (code_unenc, _) = raw(
        addr,
        format!(
            "POST /worktree/clean HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {token}\r\nContent-Length: {}\r\n\r\n{unenc_body}",
            unenc_body.len()
        )
        .as_bytes(),
    );
    assert_eq!(code_unenc, 403);

    // 4. Direct project files, file preview, project diff, and safe worktree clean enforce privacy & clean+merged guards.
    let pf = super::live::project_files_view(&nested_projects, "open-shop", "").unwrap();
    let names: Vec<&str> = pf["entries"].as_array().unwrap().iter().filter_map(|e| e["name"].as_str()).collect();
    assert!(names.contains(&"app.rs") && !names.contains(&"diary"), "private subfolder excluded: {names:?}");
    assert!(super::live::project_files_view(&nested_projects, "secret-vault", "").is_none());
    assert!(super::live::project_file_view(&nested_projects, "open-shop", "diary/note.txt").is_none());
    // Folder status rollup excludes changes inside private subfolders (M3).
    std::fs::create_dir_all(open.join("wrap/priv")).unwrap();
    std::fs::write(open.join("wrap/ok.rs"), "pub fn ok() {}\n").unwrap();
    std::fs::write(open.join("wrap/priv/secret.txt"), "top secret\n").unwrap();
    crate::git::git(&open, &["add", "wrap/ok.rs"]).unwrap();
    crate::git::git(&open, &["commit", "-q", "-m", "add wrap/ok"]).unwrap();
    let mut priv_sub = project(&open.join("wrap/priv").to_string_lossy(), "priv");
    priv_sub.private = true;
    let m3_projects = [project(&open.to_string_lossy(), "open-shop"), priv_sub];
    let pf_m3 = super::live::project_files_view(&m3_projects, "open-shop", "").unwrap();
    let wrap_entry = pf_m3["entries"].as_array().unwrap().iter().find(|e| e["name"] == "wrap").unwrap();
    assert!(wrap_entry["status"].is_null(), "private subfolder dirty file must not mark parent folder: {wrap_entry}");

    let app_file = super::live::project_file_view(&nested_projects, "open-shop", "app.rs").unwrap();
    assert!(app_file["text"].as_str().unwrap().contains("fn main"));
    std::fs::write(open.join(".env"), "TOKEN=sk-secret1234567890\n").unwrap();
    let env_file = super::live::project_file_view(&nested_projects, "open-shop", ".env").unwrap();
    assert_eq!(env_file["sensitive"], true);
    assert!(env_file["text"].is_null());

    // Direct project diff without any session id.
    std::fs::write(open.join("app.rs"), "fn main() { /* main edit */ }\n").unwrap();
    let pd = super::live::project_diff_view(&nested_projects, "open-shop", Some("app.rs")).unwrap();
    assert!(pd["patch"].as_str().unwrap().contains("main edit"));
    assert!(super::live::project_diff_view(&nested_projects, "secret-vault", None).is_none());

    // Ambiguous project names are refused (M4).
    let open2 = tmp.path().join("open-shop-2");
    std::fs::create_dir_all(&open2).unwrap();
    let ambig = [project(&open.to_string_lossy(), "open-shop"), project(&open2.to_string_lossy(), "open-shop")];
    assert!(super::live::project_files_view(&ambig, "open-shop", "").is_none());

    // Safe phone clean: refuses dirty/unmerged/live-session worktree, succeeds on clean + merged Hearth worktree.
    let empty_busy = std::collections::HashSet::new();
    let dirty_err = super::live::clean_project_worktree(&projects, &sessions, &empty_busy, "open-shop", &wt.branch, |_| panic!("it stays")).unwrap_err();
    assert_eq!(dirty_err.0, 409);
    // Reset open/app.rs so merge works cleanly, create a clean+merged worktree, test live-session guard (B3), then clean it.
    let _ = crate::git::git(&open, &["checkout", "--", "app.rs"]);
    let (_, done_wt) = crate::git::create_task_worktree(&copies, "hearth/", &open, "Done task").unwrap();
    std::fs::create_dir_all(done_wt.path.join("sub")).unwrap();
    std::fs::write(done_wt.path.join("sub/done.txt"), "ok\n").unwrap();
    crate::git::git(&done_wt.path, &["add", "sub/done.txt"]).unwrap();
    crate::git::git(&done_wt.path, &["commit", "-q", "-m", "done"]).unwrap();
    crate::git::git(&open, &["merge", "--no-ff", "-q", "-m", "merge done", &done_wt.branch]).unwrap();

    // Live session inside a subfolder of the worktree blocks Clean (B3).
    let mut live_sub = make_sess("s-live-sub", "open-shop", done_wt.path.join("sub"));
    live_sub.live = Some(crate::model::LiveState { status: crate::model::LiveStatus::Idle, since: None, name: None, asks: false });
    let live_err = super::live::clean_project_worktree(&projects, &[live_sub], &empty_busy, "open-shop", &done_wt.branch, |_| panic!("it stays")).unwrap_err();
    assert_eq!(live_err.0, 409);

    // Route-level TLS test: Watch -> 403, Full + encrypted -> 200, private -> 404, repeated mark -> idempotent 200 (M8).
    struct CleanStub {
        projects: Vec<MachineProject>,
        /// The folders from which waiting programs were sent away.
        freed: std::sync::Arc<std::sync::Mutex<Vec<PathBuf>>>,
    }
    impl GatewaySource for CleanStub {
        fn machine_name(&self) -> String { "pc".into() }
        fn env(&self) -> Value { json!({}) }
        fn sessions(&self) -> Value { json!({"sessions": []}) }
        fn session(&self, _: &str, _: Option<u64>) -> Option<Value> { None }
        fn anvil(&self) -> Value { json!({}) }
        fn usage(&self) -> Value { json!({}) }
        fn stamps(&self) -> super::changes::Stamps { Default::default() }
        fn clean_worktree(&self, project: &str, branch: &str) -> super::acts::Done {
            let free = |folder: &std::path::Path| {
                assert!(folder.is_dir(), "before it goes, not after");
                self.freed.lock().unwrap().push(folder.to_path_buf());
            };
            let (_, msg) = super::live::clean_project_worktree(&self.projects, &[], &Default::default(), project, branch, free)?;
            Ok(Some(msg))
        }
    }
    let freed = std::sync::Arc::<std::sync::Mutex<Vec<PathBuf>>>::default();
    let tls_tmp = TempDir::new().unwrap();
    let tls_paths = paths(&tls_tmp);
    let cert = super::tests_tls::a_certificate();
    let tls_addr = super::doors::start(
        "127.0.0.1:0".parse().unwrap(),
        super::answers::Gateway::new(store(&tls_paths), std::sync::Arc::new(CleanStub { projects: projects.to_vec(), freed: freed.clone() })),
        Some(&cert),
    )
    .unwrap();
    let tok = super::tests_tls::paired(tls_addr, &cert.fingerprint, &tls_paths);
    let post_tls = |body: Value| {
        let s = body.to_string();
        let req = format!(
            "POST /worktree/clean HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {tok}\r\nContent-Length: {}\r\n\r\n{s}",
            s.len()
        );
        super::tests_tls::ask(&mut super::tests_tls::connect(tls_addr, &cert.fingerprint).unwrap(), &req)
    };
    let clean_body = json!({"id": "open-shop", "branch": done_wt.branch, "mark": "clean-m1"});
    assert_eq!(post_tls(clean_body.clone()).0, 403, "Watch phone refused");
    assert!(store(&tls_paths).set_level("phone", super::store::Level::Full).unwrap());
    assert_eq!(post_tls(json!({"id": "secret-vault", "branch": done_wt.branch, "mark": "clean-priv"})).0, 404);
    let (c1, b1) = post_tls(clean_body.clone());
    assert_eq!(c1, 200, "{b1}");
    assert!(!done_wt.path.exists());
    let (c2, _) = post_tls(clean_body);
    assert_eq!(c2, 200, "repeated mark replays cached 200 idempotently");
    let freed = freed.lock().unwrap();
    assert_eq!(freed.iter().map(|f| f.file_name()).collect::<Vec<_>>(), [done_wt.path.file_name()], "once, and only that one");
}
