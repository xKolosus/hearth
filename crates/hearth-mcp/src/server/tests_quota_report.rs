//! `hearth_quota_report`: stores the reading `hearth quota report claude-plan` stores, in a temp state dir, and
//! refuses bad input without writing anything.

use super::handle_request;
use super::tests::{call_tool, setup_fixture};
use hearth_core::claude::PLAN_READING_FILE;
use hearth_core::route::live::read_claude;
use serde_json::{json, Value};

#[test]
fn the_tool_is_listed_with_a_strict_schema() {
    let resp = handle_request(&setup_fixture().paths, json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})).unwrap();
    let t = resp["result"]["tools"].as_array().unwrap().iter().find(|t| t["name"] == "hearth_quota_report").unwrap().clone();
    assert_eq!(t["inputSchema"]["required"], json!(["route", "five_hour_used", "weekly_used", "five_hour_resets", "weekly_resets"]));
    // The thresholds are the config's: the description gives them as defaults, not as fixed numbers.
    assert!(t["description"].as_str().unwrap().contains("defaults 120 min and 80%"));
    assert_eq!(t["inputSchema"]["additionalProperties"], false);
    assert_eq!(t["inputSchema"]["properties"]["route"]["enum"], json!(["claude-plan"]));
}

#[test]
fn a_good_report_is_stored_and_read_back_by_route_picking() {
    let fix = setup_fixture();
    let state = &fix.paths.hearth_state_dir;
    let five = (chrono::Utc::now() + chrono::Duration::minutes(43)).to_rfc3339();
    let (text, is_err) = call_tool(
        &fix.paths,
        "hearth_quota_report",
        json!({"route": "claude-plan", "five_hour_used": 84, "weekly_used": 40.5, "five_hour_resets": five, "weekly_resets": "Fri 10:00", "source": "hub"}),
    );
    assert!(!is_err, "{text}");
    let got: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(got["stored"], state.join(PLAN_READING_FILE).display().to_string());
    let on_disk: Value = serde_json::from_str(&std::fs::read_to_string(state.join(PLAN_READING_FILE)).unwrap()).unwrap();
    assert_eq!(got["reading"], on_disk);
    assert_eq!(on_disk["five_hour"]["used_percentage"], 84.0);
    assert_eq!(on_disk["seven_day"]["used_percentage"], 40.5);
    assert!(on_disk["seven_day"]["resets_at"].is_string());
    let r = read_claude(state, chrono::Utc::now()).unwrap();
    assert_eq!(r.source.as_deref(), Some("hub"));
    // hearth_quota shows it, and that route picking treats it as uncertain (84% > 80%).
    let (t, err) = call_tool(&fix.paths, "hearth_quota", json!({}));
    assert!(!err && t.contains("Claude plan (reported by hub, 0 min ago): 5h 84% used, resets "), "{t}");
    assert!(t.contains("claude-plan for route pick: uncertain (5h 84% used at "), "{t}");
    // Without a source it is the MCP server's.
    let (text, is_err) = call_tool(
        &fix.paths,
        "hearth_quota_report",
        json!({"route": "claude-plan", "five_hour_used": 0, "weekly_used": 100, "five_hour_resets": five, "weekly_resets": "Fri 10:00"}),
    );
    assert!(!is_err, "{text}");
    assert_eq!(read_claude(state, chrono::Utc::now()).unwrap().source.as_deref(), Some("mcp"));
}

#[test]
fn bad_input_is_refused_and_nothing_is_written() {
    let fix = setup_fixture();
    let five = (chrono::Utc::now() + chrono::Duration::minutes(43)).to_rfc3339();
    let ok = json!({"route": "claude-plan", "five_hour_used": 50, "weekly_used": 20, "five_hour_resets": five, "weekly_resets": "Fri 10:00"});
    let with = |k: &str, v: Value| {
        let mut a = ok.clone();
        a[k] = v;
        a
    };
    let without = |k: &str| {
        let mut a = ok.clone();
        a.as_object_mut().unwrap().remove(k);
        a
    };
    for (args, want) in [
        (without("route"), "'route'"),
        (with("route", json!("agy")), "only claude-plan"),
        (with("route", json!(3)), "must be a string"),
        (without("five_hour_used"), "'five_hour_used'"),
        (without("weekly_used"), "'weekly_used'"),
        (with("five_hour_used", json!("93")), "not text"),
        (with("five_hour_used", json!(100.5)), "from 0 to 100"),
        (with("weekly_used", json!(-1)), "from 0 to 100"),
        (with("five_hour_resets", json!("soon")), "five_hour_resets: 'soon' is not a reset time"),
        (with("five_hour_resets", json!("2001-01-01T00:00:00Z")), "already passed"),
        (with("weekly_resets", json!("2099-01-01T00:00:00Z")), "more than"),
        (with("weekly_resets", json!(12)), "must be a string"),
        (with("source", json!("")), "must not be empty"),
        (with("source", json!("x".repeat(41))), "at most 40"),
        (with("source", json!("hub\u{202E}evil")), "bidi"),
        (without("five_hour_resets"), "'five_hour_resets'"),
        (without("weekly_resets"), "'weekly_resets'"),
        (with("five_hour_remaining", json!(7)), "Unknown argument 'five_hour_remaining'"),
    ] {
        let (text, is_err) = call_tool(&fix.paths, "hearth_quota_report", args.clone());
        assert!(is_err && text.contains(want), "{args}: {text}");
    }
    assert!(!fix.paths.hearth_state_dir.join(PLAN_READING_FILE).exists());
}
