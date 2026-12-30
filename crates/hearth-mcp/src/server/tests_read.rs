//! The read views (hearth_anvil, hearth_quota, hearth_agents):
//! each against a temp state dir, never the real ~/.hearth.

use super::handle_request;
use super::tests::{call_tool, setup_fixture};
use hearth_core::serve::{Client, Request, Response};
use hearth_core::{Ledger, Provider, QuotaBucket};
use serde_json::{json, Value};
use std::time::Duration;

#[test]
fn tools_list_describes_the_read_views() {
    let resp = handle_request(&setup_fixture().paths, json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})).unwrap();
    let tools = resp["result"]["tools"].as_array().unwrap();
    for name in ["hearth_anvil", "hearth_quota", "hearth_agents"] {
        let t = tools.iter().find(|t| t["name"] == name).unwrap_or_else(|| panic!("missing {name}"));
        assert!(t["description"].as_str().unwrap().len() > 40);
        assert_eq!(t["inputSchema"]["type"], "object");
    }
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
    assert!(t.starts_with("Live sessions (1); write to NAME or ID:\n- ") && t.contains("\nClosed (1); mail waits until they run again:\n- "), "{t}");
    let lines: Vec<&str> = t.lines().filter(|l| l.starts_with("- ")).collect();
    assert_eq!(lines.len(), 2, "{t}");
    // The Claude one is in the middle of a tool: at work, though no registry lists it.
    for (id, state) in [("agy-1111-aaaa", "| closed |"), ("cl-9999-zzzz", "| busy |")] {
        let l = lines.iter().find(|l| l.contains(id)).unwrap_or_else(|| panic!("{id} in {t}"));
        let name = l[2..].split(" | ").next().unwrap();
        assert!(name.starts_with("parrots"), "name from repo and title: {l}");
        assert!(l.contains(state), "{l}");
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
    assert!(!err && t.contains("Closed (1)") && !t.contains("cl-0000-prnt"), "{t}");
    assert!(t.ends_with("Not listed: 1 closed short run(s) (`hearth agents --all`)."), "{t}");
}

#[test]
fn anvil_never_starts_serve() {
    let fix = setup_fixture();
    let (t, err) = call_tool(&fix.paths, "hearth_anvil", json!({}));
    assert!(!err && t.starts_with("hearth serve is not running: nothing queued or running"), "{t}");
    for tool in ["hearth_quota", "hearth_agents"] {
        let (_, err) = call_tool(&fix.paths, tool, json!({}));
        assert!(!err, "{tool}");
    }
    assert!(Client::connect(&fix.paths).is_err(), "nothing is listening");
    assert!(!fix.paths.hearth_state_dir.join("serve.json").exists(), "no serve was started");
}

#[test]
fn anvil_reads_a_running_serve() {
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
    assert!(t.contains("ANVIL | 1 of ") && t.contains(" jobs running"), "{t}");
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

    // No Shutdown: serve exits the whole process on it (it is built for a daemon), which would end the test binary.
    // The thread dies with the test process; its state dir is temporary.
}

#[test]
fn a_handed_over_task_goes_to_the_named_model_and_its_answer_to_the_asker() {
    let fix = setup_fixture();
    let folder = fix.paths.hearth_state_dir.to_string_lossy().into_owned();
    std::fs::create_dir_all(&folder).unwrap();
    let plan = |v: Value| crate::hand_over::plan(&fix.paths, v.as_object().unwrap());
    let (h, who) = plan(json!({"task": "Review it", "provider": "claude", "model": "m-1", "folder": folder, "session_id": "asker-1"})).unwrap();
    assert_eq!((h.provider, h.model.as_deref(), h.asker.as_str()), (Provider::Anthropic, Some("m-1"), "asker-1"));
    assert!(!h.write && !h.unasked && who.contains("m-1"), "it only reads, and asks: {h:?}");
    assert!(plan(json!({"task": "x", "provider": "claude", "for": "deep"})).is_err());
    assert!(plan(json!({"provider": "claude"})).is_err());
}

#[test]
fn a_second_task_goes_to_an_agent_the_asker_gave_one_before() {
    let fix = setup_fixture();
    let plan = |v: Value| crate::hand_over::plan(&fix.paths, v.as_object().unwrap());
    let child = "5747cee4-ef4c-4285-b84d-27dcefa0b650";
    let refused = plan(json!({"task": "Go on", "again": child, "session_id": "asker-1"})).unwrap_err();
    assert!(refused.contains("gave that agent no task"), "{refused}");

    let kept = fix.paths.hearth_state_dir.join("hand-overs");
    std::fs::create_dir_all(&kept).unwrap();
    let place = fix.paths.hearth_state_dir.to_string_lossy().into_owned();
    let note = json!({"provider": "google", "model": "m-1", "effort": null, "task": "", "write": true, "folder": place, "repo": "parrots",
        "asker": "asker-1", "unasked": true, "earlier": {"session": child, "place": place, "branch": "hearth/x"}});
    std::fs::write(kept.join(format!("{child}.json")), note.to_string()).unwrap();
    let (h, _) = plan(json!({"task": "Go on", "again": child})).unwrap();
    assert_eq!((h.provider, h.task.as_str(), h.earlier.unwrap().session.as_str()), (Provider::Google, "Go on", child));
    assert!(h.write && !h.unasked, "its leave is what the asker has now");
    let both = plan(json!({"task": "Go on", "again": child, "write": true})).unwrap_err();
    assert!(both.contains("leave out `write`"), "{both}");
}
