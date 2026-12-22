//! `hearth_route_pick` answers exactly what the CLI prints with `--json`: both call `route::pick_live`.
//! Hermetic: a dummy file stands in for the claude program, every other provider is disabled, the key folder is a
//! temp dir and the quota is a statusline cache written here.

use super::tests::call_tool;
use hearth_core::route::{pick_live, RoleEntry, RoleList, Route};
use hearth_core::{HearthConfig, HearthPaths};
use serde_json::{json, Value};
use tempfile::TempDir;

fn fixture(five_hour_used: f64) -> (TempDir, HearthPaths) {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let paths = HearthPaths {
        agy_brain_dir: root.join("agy"),
        claude_projects_dir: root.join("claude"),
        hearth_state_dir: root.join("state"),
        code_roots: vec![],
    };
    std::fs::create_dir_all(&paths.hearth_state_dir).unwrap();
    std::fs::create_dir_all(root.join("keys")).unwrap();
    let bin = root.join("fake-claude");
    std::fs::write(&bin, b"").unwrap();
    let mut c = HearthConfig::default();
    for p in [&mut c.google, &mut c.opencode, &mut c.openrouter, &mut c.mistral, &mut c.groq, &mut c.google_api, &mut c.vercel] {
        p.enabled = false;
    }
    c.anthropic.binary_path = bin.to_string_lossy().to_string();
    c.keys_dir = Some(root.join("keys").to_string_lossy().to_string());
    c.routes.roles = vec![RoleList {
        role: "lead".into(),
        entries: vec![RoleEntry::new("claude-opus-5-5", Route::ClaudePlan, Some("high")), RoleEntry::new("x", Route::OpenRouter, None)],
    }];
    c.save(&paths).unwrap();
    let cache = json!({
        "captured_at": chrono::Utc::now().to_rfc3339(),
        "five_hour": {"used_percentage": five_hour_used},
        "seven_day": {"used_percentage": 30.0},
    });
    std::fs::write(paths.hearth_state_dir.join("claude-quota.json"), cache.to_string()).unwrap();
    (tmp, paths)
}

#[test]
fn the_tool_returns_the_same_json_as_the_cli_function() {
    let (_tmp, paths) = fixture(20.0);
    let (text, is_err) = call_tool(&paths, "hearth_route_pick", json!({"role": "lead"}));
    assert!(!is_err, "{text}");
    let got: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(got, pick_live(&paths, "lead", None).unwrap().to_json());
    assert_eq!(got["pick"]["route"], "claude-plan");
}

#[test]
fn nothing_qualifying_is_the_same_json_with_is_error() {
    let (_tmp, paths) = fixture(95.0);
    let (text, is_err) = call_tool(&paths, "hearth_route_pick", json!({"role": "lead"}));
    assert!(is_err, "{text}");
    let got: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(got, pick_live(&paths, "lead", None).unwrap().to_json());
    assert!(got["pick"].is_null());
    assert_eq!(got["skipped"][0]["reason"], "claude-plan: 5h 5% < floor 15%");
    // No project: the third-party entry is refused for that reason.
    assert!(got["skipped"][1]["reason"].as_str().unwrap().contains("no project given: third-party routes refused (pass --project)"));
}

#[test]
fn the_tool_reports_bad_requests_as_errors() {
    let (_tmp, paths) = fixture(20.0);
    let (text, is_err) = call_tool(&paths, "hearth_route_pick", json!({"role": "wizard"}));
    assert!(is_err && text.contains("no role named 'wizard'"), "{text}");
    let (text, is_err) = call_tool(&paths, "hearth_route_pick", json!({}));
    assert!(is_err && text.contains("role"), "{text}");
    let (text, is_err) = call_tool(&paths, "hearth_route_pick", json!({"role": "lead", "project": "nope"}));
    assert!(is_err && text.contains("not on this machine's list"), "{text}");
    // An empty project is an error, as in the CLI, not "no project".
    let (text, is_err) = call_tool(&paths, "hearth_route_pick", json!({"role": "lead", "project": ""}));
    assert!(is_err && text.contains("project must not be empty"), "{text}");
    let (text, is_err) = call_tool(&paths, "hearth_route_pick", json!({"role": "lead", "project": 3}));
    assert!(is_err && text.contains("must be a string"), "{text}");
}
