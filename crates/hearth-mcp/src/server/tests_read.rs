//! The read views (hearth_anvil, hearth_quota, hearth_route_list, hearth_triage, hearth_outbox, hearth_agents,
//! hearth_mail_log):
//! each against a temp state dir, never the real ~/.hearth.

use super::handle_request;
use super::tests::{call_tool, setup_fixture};
use hearth_core::serve::{Client, Request, Response};
use super::tests::TestFixture;
use hearth_core::{HearthConfig, Ledger, NeedsAction, NewMessage, Provider, QuotaBucket};
use serde_json::json;
use std::time::Duration;

/// A second Claude session in the fixture's repo: `id` and `title` as given, last entry a user turn just now
/// (so it reads as ANSWERING, urgency below the fixture's mid-tool-call session).
fn add_claude_session(fix: &TestFixture, id: &str, title: &str) {
    let parrots = fix.paths.code_roots[0].join("parrots");
    let cwd = parrots.to_string_lossy().replace('\\', "\\\\");
    let t = (chrono::Utc::now() - chrono::Duration::seconds(2)).to_rfc3339();
    let line = format!(
        "{{\"type\":\"user\",\"sessionId\":\"{id}\",\"cwd\":\"{cwd}\",\"gitBranch\":\"main\",\"timestamp\":\"{t}\",\"message\":{{\"role\":\"user\",\"content\":\"{title}\"}}}}\n"
    );
    std::fs::write(fix.paths.claude_projects_dir.join("D--code-parrots").join(format!("{id}.jsonl")), line).unwrap();
}

#[test]
fn tools_list_describes_the_seven_read_views() {
    let resp = handle_request(&setup_fixture().paths, json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})).unwrap();
    let tools = resp["result"]["tools"].as_array().unwrap();
    for name in ["hearth_anvil", "hearth_quota", "hearth_route_list", "hearth_triage", "hearth_outbox", "hearth_agents", "hearth_mail_log"] {
        let t = tools.iter().find(|t| t["name"] == name).unwrap_or_else(|| panic!("missing {name}"));
        assert!(t["description"].as_str().unwrap().len() > 40);
        assert_eq!(t["inputSchema"]["type"], "object");
    }
    let outbox = tools.iter().find(|t| t["name"] == "hearth_outbox").unwrap();
    assert_eq!(outbox["inputSchema"].get("required"), None, "yours is the default");
}

#[test]
fn mail_log_gives_one_line_per_message_without_bodies_and_takes_its_filters() {
    let fix = setup_fixture();
    let (t, err) = call_tool(&fix.paths, "hearth_mail_log", json!({}));
    assert!(!err && t == "No mail matches.", "{t}");
    // Read-only: where there is no database, none is made.
    let empty = tempfile::tempdir().unwrap();
    let mut bare = fix.paths.clone();
    bare.hearth_state_dir = empty.path().join("state");
    let (t, err) = call_tool(&bare, "hearth_mail_log", json!({}));
    assert!(!err && t == "No mail matches." && !bare.db_path().exists(), "{t}");
    let db = hearth_core::HearthDb::open(&fix.paths).unwrap();
    let now = chrono::Utc::now();
    let note = |to: &str| NewMessage {
        from_provider: None,
        from_session_id: Some("claude-7".into()),
        to_provider: None,
        to_session_id: to.into(),
        repo: None,
        body: "secret plan body".into(),
        needs_action: NeedsAction::None,
    };
    let a = db.send_agent_message(note("neon-2"), now - chrono::Duration::hours(3)).unwrap();
    let b = db.send_agent_message(note("neon-3"), now).unwrap();
    db.mark_delivered("neon-3", &[b], Some(hearth_core::mailbox::DeliveryRoute::Mcp), true, now).unwrap();
    let (t, err) = call_tool(&fix.paths, "hearth_mail_log", json!({"limit": 5}));
    assert!(!err && t.starts_with("Mail (2, newest first):"), "{t}");
    assert!(t.contains(&format!("- #{b} claude-7→neon-3")) && t.contains("mcp read +") && t.contains("read +"), "{t}");
    assert!(t.contains(&format!("- #{a} claude-7→neon-2")) && t.contains("waiting"), "{t}");
    assert!(!t.contains("secret plan body"), "no bodies: {t}");
    let (t, _) = call_tool(&fix.paths, "hearth_mail_log", json!({"since": "1h"}));
    assert!(t.contains(&format!("#{b} ")) && !t.contains(&format!("#{a} ")), "{t}");
    let (t, _) = call_tool(&fix.paths, "hearth_mail_log", json!({"session_id": "neon-2"}));
    assert!(t.contains(&format!("#{a} ")) && !t.contains(&format!("#{b} ")), "{t}");
    let (t, err) = call_tool(&fix.paths, "hearth_mail_log", json!({"since": "yesterday-ish"}));
    assert!(err && t.contains("--since"), "{t}");
}

#[test]
fn quota_reports_the_cache_age_flags_reset_windows_and_gives_the_repo_breakdown_only_on_request() {
    let fix = setup_fixture();
    let (t, err) = call_tool(&fix.paths, "hearth_quota", json!({}));
    assert!(!err, "{t}");
    assert!(t.starts_with("Quota cache read ") && !t.contains("STALE"), "{t}");
    assert!(t.contains("[Gemini Models]") && t.contains("5h") && t.contains("72% remaining"), "{t}");
    assert!(t.contains("claude-plan quota source:") && t.contains("claude-plan limits:"), "{t}");
    assert!(t.contains(hearth_core::agy_box::AGY_BOX_NOTE), "how agy runs are boxed: {t}");
    assert!(!t.contains("Tokens by repo"), "off by default: {t}");
    let (t, err) = call_tool(&fix.paths, "hearth_quota", json!({"by_repo": true, "limit": 5}));
    assert!(!err && t.contains("Tokens by repo") && t.contains("parrots"), "{t}");
    let (t, err) = call_tool(&fix.paths, "hearth_quota", json!({"by_repo": "yes"}));
    assert!(err && t.contains("by_repo"), "{t}");
    let (t, err) = call_tool(&fix.paths, "hearth_quota", json!({"limit": 0}));
    assert!(err && t.contains("limit"), "{t}");

    // A reading three hours old is stale, and a window that has since reset shows no figure.
    let ledger = Ledger::new(fix.paths.clone());
    ledger
        .write_cached_quota(&[QuotaBucket {
            provider: Provider::Google,
            group: "Gemini Models".into(),
            id: "gemini-5h".into(),
            name: "Five Hour Limit".into(),
            window: "5h".into(),
            remaining_fraction: 0.10,
            reset_time: Some(chrono::Utc::now() - chrono::Duration::hours(1)),
            description: None,
        }])
        .unwrap();
    let file = std::fs::File::options().write(true).open(fix.paths.quota_cache_path()).unwrap();
    file.set_modified(std::time::SystemTime::now() - Duration::from_secs(3 * 3600)).unwrap();
    drop(file);
    let (t, err) = call_tool(&fix.paths, "hearth_quota", json!({}));
    assert!(!err && t.contains("STALE"), "{t}");
    assert!(t.contains("window has reset since the reading (was 10% remaining)") && !t.contains("10% remaining, resets"), "{t}");
}

#[test]
fn route_list_is_the_cli_text_and_validates_role_and_project_like_pick() {
    let fix = setup_fixture();
    HearthConfig::default().save(&fix.paths).unwrap();
    let (t, err) = call_tool(&fix.paths, "hearth_route_list", json!({"role": "lead"}));
    assert!(!err, "{t}");
    let want = hearth_core::route::live::list_live(&fix.paths, Some("lead"), None).unwrap();
    assert_eq!(t, want.trim_end());
    assert!(t.starts_with("lead\n") && t.contains("claude-plan quota source:"), "{t}");
    let (t, err) = call_tool(&fix.paths, "hearth_route_list", json!({}));
    assert!(!err && t.contains("lead\n") && t.contains("chores\n"), "every role: {t}");
    assert!(t.contains(hearth_core::agy_box::AGY_BOX_NOTE), "chores routes to agy: {t}");
    let (t, err) = call_tool(&fix.paths, "hearth_route_list", json!({"role": "wizard"}));
    assert!(err && t.contains("wizard"), "{t}");
    let (t, err) = call_tool(&fix.paths, "hearth_route_list", json!({"role": "  "}));
    assert!(err && t.contains("role must not be empty"), "{t}");
    let (t, err) = call_tool(&fix.paths, "hearth_route_list", json!({"project": ""}));
    assert!(err && t.contains("project must not be empty"), "{t}");
    let (t, err) = call_tool(&fix.paths, "hearth_route_list", json!({"project": 3}));
    assert!(err && t.contains("must be a string"), "{t}");
    let (t, err) = call_tool(&fix.paths, "hearth_route_list", json!({"project": "nope"}));
    assert!(err && t.contains("not on this machine's list"), "{t}");
}

#[test]
fn triage_lists_sessions_by_urgency_overlaps_and_the_lock_within_the_limit() {
    let fix = setup_fixture();
    let (t, err) = call_tool(&fix.paths, "hearth_triage", json!({}));
    assert!(!err && t.starts_with("HEARTH TRIAGE |") && t.contains("lock FREE"), "{t}");
    assert!(t.contains("SESSIONS:") && t.contains("TOOL:Edit"), "the fixture's Claude session is mid tool call: {t}");

    // A newer ANSWERING session with a non-ASCII id and a long non-ASCII title: lower urgency, so it lists after.
    let long = "\u{f1}and\u{fa} ".repeat(30);
    add_claude_session(&fix, "\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}-session", &long);
    let ledger = Ledger::new(fix.paths.clone());
    ledger.add_claim("parrots", "src/", Provider::Anthropic, None, "a").unwrap();
    ledger.add_claim("parrots", "src/ui", Provider::Google, None, "b").unwrap();
    ledger.add_claim("parrots", "src/ui/x", Provider::OpenCode, None, "c").unwrap();
    ledger.acquire_build_lock("tester", Some(Provider::Anthropic), "parrots", &"cargo test ".repeat(30), 0).unwrap();

    let (t, err) = call_tool(&fix.paths, "hearth_triage", json!({}));
    assert!(!err, "{t}");
    assert!(t.contains("2 attention session(s)") && t.contains("lock HELD") && t.contains("BUILD LOCK HELD: tester"), "{t}");
    let tool = t.find("TOOL:Edit").expect("tool-use session");
    let answering = t.find("ANSWERING").expect("answering session");
    assert!(tool < answering, "most urgent first, though the other is newer: {t}");
    assert!(t.contains("\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9} ANSWERING"), "short id is eight characters: {t}");
    assert!(!t.contains(&"cargo test ".repeat(10)), "lock command is clipped: {t}");

    let (t, err) = call_tool(&fix.paths, "hearth_triage", json!({"limit": 1}));
    assert!(!err, "{t}");
    assert!(t.contains("TOOL:Edit") && !t.contains("ANSWERING"), "one session only: {t}");
    assert!(t.matches("... and 1 more").count() >= 1, "{t}");
    let overlaps = t.lines().filter(|l| l.trim_start().starts_with("! ")).count();
    assert_eq!(overlaps, 1, "overlaps are capped by the limit too: {t}");
    let (t, err) = call_tool(&fix.paths, "hearth_triage", json!({"limit": "x"}));
    assert!(err && t.contains("limit"), "{t}");
}

#[test]
fn agents_names_live_sessions_states_ids_and_the_more_line() {
    let fix = setup_fixture();
    // The list comes from the stored snapshot: nothing stored yet.
    let (t, err) = call_tool(&fix.paths, "hearth_agents", json!({}));
    assert!(!err && t.starts_with("No live sessions"), "{t}");
    // A scan stores it (this is what serve does).
    let snap = hearth_core::build_snapshot(&fix.paths);
    assert_eq!(snap.all_sessions.len(), 2);
    let (t, err) = call_tool(&fix.paths, "hearth_agents", json!({}));
    assert!(!err, "{t}");
    assert!(t.starts_with("Live sessions (2); write to NAME or ID:"), "{t}");
    let lines: Vec<&str> = t.lines().filter(|l| l.starts_with("- ")).collect();
    assert_eq!(lines.len(), 2, "{t}");
    for id in ["agy-1111-aaaa", "cl-9999-zzzz"] {
        let l = lines.iter().find(|l| l.contains(id)).unwrap_or_else(|| panic!("{id} in {t}"));
        let name = l[2..].split(" | ").next().unwrap();
        assert!(name.starts_with("parrots"), "name from repo and title: {l}");
        assert!(l.contains("| closed |"), "no live process known: {l}");
    }
    assert!(lines.iter().any(|l| l.contains("| claude |")) && lines.iter().any(|l| l.contains("| agy |")), "{t}");
    let (t, err) = call_tool(&fix.paths, "hearth_agents", json!({"limit": 1}));
    assert!(!err, "{t}");
    assert_eq!(t.lines().filter(|l| l.starts_with("- ")).count(), 1, "{t}");
    assert!(t.contains("... and 1 more"), "{t}");

    // A `claude --print` call of half an hour ago is counted, not listed.
    let at = (chrono::Utc::now() - chrono::Duration::minutes(30)).to_rfc3339();
    let line = format!(r#"{{"type":"user","sessionId":"cl-0000-prnt","timestamp":"{at}","message":{{"role":"user","content":"The refund is retried"}}}}"#);
    let dir = fix.paths.claude_projects_dir.join("D--code-payments");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("cl-0000-prnt.jsonl"), line).unwrap();
    hearth_core::build_snapshot(&fix.paths);
    let (t, err) = call_tool(&fix.paths, "hearth_agents", json!({}));
    assert!(!err && t.starts_with("Live sessions (2)") && !t.contains("cl-0000-prnt"), "{t}");
    assert!(t.ends_with("Not listed: 1 closed short run(s) (`hearth agents --all`)."), "{t}");
}

#[test]
fn anvil_and_outbox_never_start_serve() {
    let fix = setup_fixture();
    let (t, err) = call_tool(&fix.paths, "hearth_anvil", json!({}));
    assert!(!err && t.starts_with("hearth serve is not running: nothing queued or running"), "{t}");
    let (t, err) = call_tool(&fix.paths, "hearth_outbox", json!({"session_id": "claude-7"}));
    assert!(!err && t.contains("has sent nothing yet"), "the mailbox is read directly: {t}");
    for tool in ["hearth_quota", "hearth_triage", "hearth_agents"] {
        let (_, err) = call_tool(&fix.paths, tool, json!({}));
        assert!(!err, "{tool}");
    }
    assert!(Client::connect(&fix.paths).is_err(), "nothing is listening");
    assert!(!fix.paths.hearth_state_dir.join("serve.json").exists(), "no serve was started");
}

/// Anvil reads through a real serve; outbox reads the database it writes.
#[test]
fn anvil_and_outbox_read_a_running_serve_and_its_mailbox() {
    let fix = setup_fixture();
    let p = fix.paths.clone();
    let serve_paths = p.clone();
    std::thread::spawn(move || hearth_core::serve::serve(&serve_paths));
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while Client::connect(&p).is_err() {
        assert!(std::time::Instant::now() < deadline, "serve did not start");
        std::thread::sleep(Duration::from_millis(50));
    }

    let (t, err) = call_tool(&p, "hearth_anvil", json!({}));
    assert!(!err && t.starts_with("ANVIL |") && t.contains("Nothing queued or running."), "{t}");

    let ask = hearth_core::serve::SlotAsk {
        holder: "tester".into(),
        provider: None,
        repo: "hearth".into(),
        command: "cargo test -p hearth-core".into(),
        kind: hearth_core::anvil::JobKind::Test,
        weight: None,
        pid: std::process::id(),
        expected_secs: Some(600),
        strict: false,
        priority: 0,
        after: None,
        max_minutes: None,
        now: false,
        client_token: None,
        session: None,
        name: None,
        folder: None,
    };
    let Response::Slot { view, .. } = Client::connect(&p).unwrap().call(Request::RequestSlot { ask }).unwrap() else { panic!() };
    let (t, err) = call_tool(&p, "hearth_anvil", json!({"limit": 5}));
    assert!(!err, "{t}");
    assert!(t.contains(&format!("slot {} RUNNING | tester | test", view.slot.id)) && t.contains("cargo test -p hearth-core"), "{t}");
    assert!(t.contains("1 running"), "{t}");
    // What the person set shows on top, and no tool of an agent's sets it.
    let focus = hearth_core::anvil::Focus {
        project: "hearth".into(),
        folder: None,
        until: chrono::Utc::now() + chrono::Duration::hours(1),
        only: false,
        why: Some("the release".into()),
        set_by: Some("ana".into()),
    };
    let set = Client::connect(&p).unwrap().call(Request::SetFocus { focus }).unwrap();
    assert!(matches!(set, Response::Focus { focus: Some(_) }), "{set:?}");
    let (t, err) = call_tool(&p, "hearth_anvil", json!({}));
    assert!(!err && t.starts_with("FOCUS | Hearth goes first until ") && t.contains(" | set by ana | the release\nANVIL |"), "{t}");
    assert_eq!(Client::connect(&p).unwrap().call(Request::EndFocus).unwrap(), Response::Focus { focus: None });
    let (t, err) = call_tool(&p, "hearth_anvil", json!({}));
    assert!(!err && t.starts_with("ANVIL |"), "{t}");
    let (t, err) = call_tool(&p, "hearth_anvil", json!({"limit": -1}));
    assert!(err && t.contains("limit"), "{t}");

    let (t, err) = call_tool(&p, "hearth_outbox", json!({"session_id": "claude-7"}));
    assert!(!err && t.contains("has sent nothing yet"), "{t}");
    let note = NewMessage {
        from_provider: None,
        from_session_id: Some("claude-7".into()),
        to_provider: None,
        to_session_id: "neon-2".into(),
        repo: None,
        body: "please review".into(),
        needs_action: NeedsAction::None,
    };
    Client::connect(&p).unwrap().call(Request::Send { message: note, key: None }).unwrap();
    let (t, err) = call_tool(&p, "hearth_outbox", json!({"session_id": "claude-7"}));
    assert!(!err && t.contains("to neon-2") && t.contains("unread"), "{t}");
    let db = hearth_core::HearthDb::open(&p).unwrap();
    let ids: Vec<i64> = db.sent_messages("claude-7", 5).unwrap().iter().map(|m| m.id).collect();
    db.note_held("neon-2", &ids, hearth_core::mailbox::HELD_PUT_AWAY, None, chrono::Utc::now()).unwrap();
    let (away, _) = call_tool(&p, "hearth_outbox", json!({"session_id": "claude-7"}));
    assert!(away.contains("| put away: the session stayed closed") && !away.contains("| unread"), "{away}");
    assert!(t.contains(hearth_core::mailbox::NOTICE) && t.contains("<<< Hearth message #") && t.contains("please review"), "framed: {t}");
    let (t, err) = call_tool(&p, "hearth_outbox", json!({}));
    assert!(err && t.contains("session_id"), "{t}");

    // No Shutdown: serve exits the whole process on it (it is built for a daemon), which would end the test binary.
    // The thread dies with the test process; its state dir is temporary.
}
