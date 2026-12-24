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
    (start(any_port(), gw).unwrap(), p)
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
fn with_the_gateway_off_nothing_listens() {
    let tmp = TempDir::new().unwrap();
    let p = paths(&tmp);
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let off = GatewayConfig { enabled: false, port, bind: Some("127.0.0.1".into()), tls: false };
    assert_eq!(start_if_enabled(&off, &p, Arc::new(Fake)).unwrap(), None);
    assert!(TcpStream::connect(("127.0.0.1", port)).is_err());
    let on = |bind: &str| GatewayConfig { enabled: true, port: 0, bind: Some(bind.into()), tls: false };
    assert!(start_if_enabled(&on("127.0.0.1"), &p, Arc::new(Fake)).unwrap().is_some());
    // An address of the documentation's own network: binding it would fail, so what listens is this PC's own.
    let old = start_if_enabled(&on("192.0.2.7"), &p, Arc::new(Fake)).unwrap().unwrap();
    assert!(old.ip().is_loopback() && TcpStream::connect(old).is_ok());
    for open in ["0.0.0.0:0", "[::]:0", "192.0.2.7:0"] {
        let refused = start(open.parse().unwrap(), Gateway::new(store(&p), Arc::new(Fake))).unwrap_err();
        assert!(refused.contains("not encrypted"), "{refused}");
    }
}

#[test]
fn machines_add_stores_the_token_and_probe_works() {
    let tmp = TempDir::new().unwrap();
    let (addr, p) = up(&tmp);
    let code = store(&p).create_code("", now()).unwrap();
    let mine = TempDir::new().unwrap();
    let mp = paths(&mine);
    let name = add_machine(&mp, &addr.to_string(), &code, "Client PC").unwrap();
    assert_eq!(name, "test-box");
    let list = list_machines(&mp).unwrap();
    assert_eq!(list.len(), 1);
    assert!(!format!("{:?}", list[0]).contains(&list[0].token));
    let (env, _) = probe(&list[0]).unwrap();
    assert_eq!(env["name"], "test-box");
    assert_eq!(store(&p).list(now()).unwrap()[0].device, "client-pc");
    // The same name (any case) from a different address is refused, not silently replaced.
    let (addr2, p2) = up(&TempDir::new().unwrap());
    let code2 = store(&p2).create_code("x", now()).unwrap();
    let err = add_machine(&mp, &addr2.to_string(), &code2, "Client PC").unwrap_err();
    assert!(err.contains("already saved"), "{err}");
    remove_machine(&mp, "TEST-BOX").unwrap();
    assert!(list_machines(&mp).unwrap().is_empty());
}

#[test]
fn a_damaged_machines_file_is_an_error_not_an_empty_list() {
    let tmp = TempDir::new().unwrap();
    let (addr, p) = up(&tmp);
    let mine = TempDir::new().unwrap();
    let mp = paths(&mine);
    std::fs::create_dir_all(&mp.hearth_state_dir).unwrap();
    std::fs::write(mp.hearth_state_dir.join("machines.json"), "{ not json").unwrap();
    assert!(list_machines(&mp).is_err());
    let code = store(&p).create_code("", now()).unwrap();
    assert!(add_machine(&mp, &addr.to_string(), &code, "me").is_err());
    assert_eq!(std::fs::read_to_string(mp.hearth_state_dir.join("machines.json")).unwrap(), "{ not json");
    assert!(remove_machine(&mp, "x").is_err());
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

/// Run once with `--ignored --nocapture`: loopback numbers for the report.
#[test]
#[ignore]
fn measured_pairing_and_latency() {
    let tmp = TempDir::new().unwrap();
    let (addr, p) = up(&tmp);
    let t = Instant::now();
    let code = store(&p).create_code("bench", now()).unwrap();
    let mine = TempDir::new().unwrap();
    let mp = paths(&mine);
    add_machine(&mp, &addr.to_string(), &code, "bench-client").unwrap();
    let pairing = t.elapsed();
    let m = list_machines(&mp).unwrap().remove(0);
    let mut times: Vec<f64> = (0..200).map(|_| probe(&m).unwrap().1.as_secs_f64() * 1000.0).collect();
    times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    println!(
        "MEASURED pairing {:.1} ms; GET /env x200 p50 {:.2} ms p95 {:.2} ms",
        pairing.as_secs_f64() * 1000.0,
        times[100],
        times[190]
    );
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
