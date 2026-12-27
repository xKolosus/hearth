use super::handle_request;
use chrono::{Duration, Utc};
use hearth_core::{HearthPaths, Ledger, Provider, QuotaBucket};
use serde_json::{json, Value};
use std::fs;
use tempfile::TempDir;

pub(super) struct TestFixture {
    _tmp: TempDir,
    pub(super) paths: HearthPaths,
}

pub(super) fn setup_fixture() -> TestFixture {
    // Not `TempDir::new()`: the artifacts index refuses files under dot-folders such as `.tmpXXXX`.
    let tmp = tempfile::Builder::new().prefix("hearth-mcp-").tempdir().unwrap();
    let root = tmp.path();

    let parrots = root.join("code").join("parrots");
    fs::create_dir_all(parrots.join(".git")).unwrap();
    let image_path = parrots.join("hero_tree.png");
    fs::write(&image_path, b"\x89PNG\r\n\x1a\n").unwrap();

    let now = Utc::now();
    let t0 = (now - Duration::seconds(40)).to_rfc3339();
    let t1 = (now - Duration::seconds(5)).to_rfc3339();

    // Fake Antigravity (Google) session with generated PNG
    let agy_logs = root
        .join("agy")
        .join("agy-1111-aaaa")
        .join(".system_generated")
        .join("logs");
    fs::create_dir_all(&agy_logs).unwrap();
    let img_escaped = image_path.to_string_lossy().replace('\\', "\\\\");
    let agy_lines = format!(
        "{{\"step_index\":0,\"source\":\"USER_EXPLICIT\",\"type\":\"USER_INPUT\",\"status\":\"DONE\",\"created_at\":\"{t0}\",\"content\":\"<USER_REQUEST>\\nGenerate hero_tree concept for parrots\\n</USER_REQUEST>\"}}\n\
         {{\"step_index\":1,\"source\":\"MODEL\",\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\",\"created_at\":\"{t1}\",\"model\":\"gemini-4-neon-high\",\"input_tokens\":1000,\"cache_read_tokens\":200,\"output_tokens\":300,\"content\":\"Saved {img_escaped}\"}}\n"
    );
    fs::write(agy_logs.join("transcript.jsonl"), agy_lines).unwrap();

    // Fake Claude (Anthropic) session
    let claude_proj = root.join("claude").join("D--code-parrots");
    fs::create_dir_all(&claude_proj).unwrap();
    let cwd_escaped = parrots.to_string_lossy().replace('\\', "\\\\");
    let claude_lines = format!(
        "{{\"type\":\"user\",\"sessionId\":\"cl-9999-zzzz\",\"cwd\":\"{cwd_escaped}\",\"gitBranch\":\"main\",\"timestamp\":\"{t0}\",\"message\":{{\"role\":\"user\",\"content\":\"Wire foliage wind shader\"}}}}\n\
         {{\"type\":\"assistant\",\"sessionId\":\"cl-9999-zzzz\",\"cwd\":\"{cwd_escaped}\",\"gitBranch\":\"main\",\"timestamp\":\"{t1}\",\"message\":{{\"role\":\"assistant\",\"model\":\"claude-opus-4-6\",\"stop_reason\":\"tool_use\",\"content\":[{{\"type\":\"tool_use\",\"name\":\"Edit\"}}],\"usage\":{{\"input_tokens\":4000,\"output_tokens\":600,\"cache_read_input_tokens\":10000}}}}}}\n"
    );
    fs::write(claude_proj.join("cl-9999-zzzz.jsonl"), claude_lines).unwrap();

    let paths = HearthPaths {
        agy_brain_dir: root.join("agy"),
        claude_projects_dir: root.join("claude"),
        hearth_state_dir: root.join("relay"),
        code_roots: vec![root.join("code")],
    };

    // Seed cached quota
    let ledger = Ledger::new(paths.clone());
    ledger
        .write_cached_quota(&[QuotaBucket {
            provider: Provider::Google,
            group: "Gemini Models".into(),
            id: "gemini-5h".into(),
            name: "Five Hour Limit".into(),
            window: "5h".into(),
            remaining_fraction: 0.72,
            reset_time: Some(now + Duration::hours(2)),
            description: None,
        }])
        .unwrap();

    TestFixture {
        _tmp: tmp,
        paths,
    }
}

pub(super) fn call_tool(paths: &HearthPaths, name: &str, arguments: Value) -> (String, bool) {
    let req = json!({
        "jsonrpc": "2.0",
        "id": 42,
        "method": "tools/call",
        "params": {
            "name": name,
            "arguments": arguments
        }
    });
    let resp = handle_request(paths, req).expect("tools/call must return a response");
    assert_eq!(resp["jsonrpc"], "2.0");
    assert_eq!(resp["id"], 42);
    let result = &resp["result"];
    let text = result["content"][0]["text"]
        .as_str()
        .expect("text content")
        .to_string();
    let is_error = result["isError"].as_bool().expect("isError bool");
    (text, is_error)
}

#[test]
fn total_mcp_tool_schema_stays_compact() {
    let fix = setup_fixture();
    let resp = handle_request(
        &fix.paths,
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}}),
    )
    .unwrap();
    let tools = resp["result"]["tools"].to_string();
    let chars = tools.chars().count();
    assert!(
        chars <= 9_200,
        "MCP tool schemas are paid on every session turn; got {chars} chars (cap 9,200)"
    );
}

