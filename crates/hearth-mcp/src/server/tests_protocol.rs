use super::tests::{call_tool, setup_fixture};
use super::{
    handle_request, parse_error_response, process_stream, DEFAULT_PROTOCOL_VERSION,
    ERR_INVALID_PARAMS, ERR_INVALID_REQUEST, ERR_METHOD_NOT_FOUND, ERR_PARSE, SERVER_NAME,
    SERVER_VERSION,
};
use serde_json::{json, Value};
use std::io::Cursor;

#[test]
fn initialize_ping_and_notifications_follow_mcp_protocol() {
    let fix = setup_fixture();

    let init = handle_request(
        &fix.paths,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": { "name": "test-client", "version": "1.0" }
            }
        }),
    )
    .expect("initialize response");
    assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(init["result"]["serverInfo"]["name"], "hearth-mcp");
    assert_eq!(init["result"]["serverInfo"]["version"], "0.1.0");
    assert!(init["result"]["capabilities"]["tools"].is_object());
    assert!(init["result"]["instructions"].as_str().unwrap().contains("hearth_plan"));

    // Notification produces no response
    let notif = handle_request(
        &fix.paths,
        json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }),
    );
    assert!(notif.is_none());

    // Ping returns empty object
    let ping = handle_request(
        &fix.paths,
        json!({ "jsonrpc": "2.0", "id": "p1", "method": "ping" }),
    )
    .expect("ping response");
    assert_eq!(ping["id"], "p1");
    assert_eq!(ping["result"], json!({}));
}

#[test]
fn tools_list_exposes_every_tool_by_name_and_count() {
    let fix = setup_fixture();
    let resp = handle_request(
        &fix.paths,
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
    )
    .expect("tools/list response");

    let tools = resp["result"]["tools"].as_array().expect("tools array");
    let names: Vec<&str> = tools
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    for expected in [
        "hearth_status",
        "hearth_claim",
        "hearth_unclaim",
        "hearth_claims",
        "hearth_lock_status",
        "hearth_lock_acquire",
        "hearth_lock_release",
        "hearth_handoff_context",
        "hearth_gallery",
        "hearth_route_pick",
        "hearth_artifacts",
        "hearth_request_slot",
        "hearth_release_slot",
        "hearth_renew_slot",
        "hearth_send_message",
        "hearth_read_inbox",
        "hearth_wait",
        "hearth_anvil",
        "hearth_quota",
        "hearth_route_list",
        "hearth_triage",
        "hearth_outbox",
        "hearth_agents",
        "hearth_mail_log",
        "hearth_quota_report",
    ] {
        assert!(names.contains(&expected), "missing tool {expected}");
    }
    assert_eq!(tools.len(), 26);
}

#[test]
fn malformed_requests_and_bad_args_never_panic() {
    let fix = setup_fixture();

    // Non-object JSON
    let r1 = handle_request(&fix.paths, json!(12345)).unwrap();
    assert_eq!(r1["error"]["code"], ERR_INVALID_REQUEST);

    // Unknown method
    let r2 = handle_request(
        &fix.paths,
        json!({ "jsonrpc": "2.0", "id": 9, "method": "nonexistent/method" }),
    )
    .unwrap();
    assert_eq!(r2["error"]["code"], ERR_METHOD_NOT_FOUND);

    // Unknown tool
    let (t3, e3) = call_tool(&fix.paths, "unknown_tool", json!({}));
    assert!(e3);
    assert!(t3.contains("Unknown tool"));

    // Invalid provider & non-object arguments
    let (t4, e4) = call_tool(
        &fix.paths,
        "hearth_claim",
        json!({
            "repo": "parrots",
            "area": "src",
            "provider": "openai",
            "purpose": "test"
        }),
    );
    assert!(e4);
    assert!(t4.contains("Invalid provider"));

    let r5 = handle_request(
        &fix.paths,
        json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "tools/call",
            "params": { "name": "hearth_status", "arguments": "not-an-object" }
        }),
    )
    .unwrap();
    assert_eq!(r5["result"]["isError"], true);
}

#[test]
fn initialize_negotiates_supported_and_unknown_protocol_versions() {
    let fix = setup_fixture();

    for (requested, expected) in [
        (Some("2024-11-05"), "2024-11-05"),
        (Some("2025-03-26"), "2025-03-26"),
        (Some("2099-12-31"), DEFAULT_PROTOCOL_VERSION),
        (None, DEFAULT_PROTOCOL_VERSION),
    ] {
        let params = match requested {
            Some(ver) => json!({ "protocolVersion": ver }),
            None => json!({}),
        };
        let resp = handle_request(
            &fix.paths,
            json!({
                "jsonrpc": "2.0",
                "id": format!("init-{}", requested.unwrap_or("none")),
                "method": "initialize",
                "params": params,
            }),
        )
        .expect("initialize must return a response");

        assert_eq!(resp["jsonrpc"], "2.0");
        assert!(resp.get("error").is_none());
        assert_eq!(resp["result"]["protocolVersion"], expected);
        assert_eq!(resp["result"]["serverInfo"]["name"], SERVER_NAME);
        assert_eq!(resp["result"]["serverInfo"]["version"], SERVER_VERSION);
        assert!(resp["result"]["capabilities"]["tools"].is_object());
    }
}

#[test]
fn unknown_method_and_invalid_request_preserve_id_and_codes() {
    let fix = setup_fixture();

    // Unknown method with numeric id
    let r_num = handle_request(
        &fix.paths,
        json!({ "jsonrpc": "2.0", "id": 77, "method": "resources/list" }),
    )
    .expect("unknown method error response");
    assert_eq!(r_num["jsonrpc"], "2.0");
    assert_eq!(r_num["id"], 77);
    assert_eq!(r_num["error"]["code"], ERR_METHOD_NOT_FOUND);
    assert!(r_num["error"]["message"]
        .as_str()
        .unwrap()
        .contains("resources/list"));

    // Unknown method with string id
    let r_str = handle_request(
        &fix.paths,
        json!({ "jsonrpc": "2.0", "id": "req-abc", "method": "prompts/get" }),
    )
    .expect("unknown method error response");
    assert_eq!(r_str["id"], "req-abc");
    assert_eq!(r_str["error"]["code"], ERR_METHOD_NOT_FOUND);

    // Missing method preserves id with -32600
    let r_missing = handle_request(
        &fix.paths,
        json!({ "jsonrpc": "2.0", "id": "bad-req-1" }),
    )
    .expect("missing method error response");
    assert_eq!(r_missing["id"], "bad-req-1");
    assert_eq!(r_missing["error"]["code"], ERR_INVALID_REQUEST);

    // Missing id (implicit notification) yields None
    let notif = handle_request(
        &fix.paths,
        json!({ "jsonrpc": "2.0", "method": "ping" }),
    );
    assert!(notif.is_none());
}

#[test]
fn parse_error_response_returns_jsonrpc_parse_error_payload() {
    let resp = parse_error_response("expected value at line 1 column 1");
    assert_eq!(resp["jsonrpc"], "2.0");
    assert!(resp["id"].is_null());
    assert!(resp.get("result").is_none());
    assert_eq!(resp["error"]["code"], ERR_PARSE);
    let msg = resp["error"]["message"].as_str().expect("error message");
    assert!(msg.starts_with("Parse error: "));
    assert!(msg.contains("expected value at line 1 column 1"));
}

#[test]
fn tools_call_rejects_missing_name_bad_params_and_unknown_tool() {
    let fix = setup_fixture();

    // Missing `name` -> -32602 invalid params with preserved id
    let missing_name = handle_request(
        &fix.paths,
        json!({
            "jsonrpc": "2.0",
            "id": "call-no-name",
            "method": "tools/call",
            "params": { "arguments": {} }
        }),
    )
    .expect("missing name error");
    assert_eq!(missing_name["id"], "call-no-name");
    assert_eq!(missing_name["error"]["code"], ERR_INVALID_PARAMS);

    // Non-object `params` -> -32602 invalid params with preserved id
    let bad_params = handle_request(
        &fix.paths,
        json!({
            "jsonrpc": "2.0",
            "id": 19,
            "method": "tools/call",
            "params": "not-an-object"
        }),
    )
    .expect("bad params error");
    assert_eq!(bad_params["id"], 19);
    assert_eq!(bad_params["error"]["code"], ERR_INVALID_PARAMS);

    // Unknown tool name -> tool result with isError: true
    let (unknown_text, unknown_err) = call_tool(&fix.paths, "hearth_nonexistent", json!({}));
    assert!(unknown_err);
    assert!(unknown_text.contains("Unknown tool: hearth_nonexistent"));

    // Omitted `arguments` defaults to empty object and succeeds
    let no_args = handle_request(
        &fix.paths,
        json!({
            "jsonrpc": "2.0",
            "id": 20,
            "method": "tools/call",
            "params": { "name": "hearth_lock_status" }
        }),
    )
    .expect("omitted arguments response");
    assert_eq!(no_args["id"], 20);
    assert_eq!(no_args["result"]["isError"], false);
    assert!(no_args["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("FREE"));
}

#[test]
fn a_wait_holds_up_no_other_call_and_ends_unanswered_when_the_client_leaves() {
    let fix = setup_fixture();
    let input = [
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"hearth_wait","arguments":{"minutes":10}}}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#,
    ]
    .join("\n");
    let started = std::time::Instant::now();
    let mut output: Vec<u8> = Vec::new();
    process_stream(&fix.paths, Cursor::new(input.as_bytes()), &mut output);
    assert!(started.elapsed() < std::time::Duration::from_secs(30), "ten minutes were asked for");
    let answers = String::from_utf8(output).unwrap();
    let answers: Vec<Value> = answers.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(answers.len(), 1, "{answers:?}");
    assert_eq!(answers[0]["id"], 2);
}

#[test]
fn process_stream_handles_multi_message_stdio_roundtrip_and_framing() {
    let fix = setup_fixture();

    let input = [
        "   ",
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{}}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"hearth_lock_status","arguments":{}}}"#,
        "{not valid json at all",
        r#"{"jsonrpc":"2.0","id":"final-ping","method":"ping"}"#,
        "",
    ]
    .join("\n");

    let mut output: Vec<u8> = Vec::new();
    process_stream(&fix.paths, Cursor::new(input.as_bytes()), &mut output);

    let raw_out = String::from_utf8(output).expect("valid utf-8 stdout");
    let lines: Vec<&str> = raw_out.lines().collect();
    // 6 non-empty input lines minus 1 notification = 5 response lines
    assert_eq!(
        lines.len(),
        5,
        "expected exactly 5 response lines, got:\n{raw_out}"
    );

    let resps: Vec<Value> = lines
        .iter()
        .map(|l| serde_json::from_str(l).expect("valid json-rpc line"))
        .collect();

    // 1. initialize
    assert_eq!(resps[0]["jsonrpc"], "2.0");
    assert_eq!(resps[0]["id"], 1);
    assert_eq!(resps[0]["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(resps[0]["result"]["serverInfo"]["name"], SERVER_NAME);

    // 2. tools/list (notifications/initialized produced no line)
    assert_eq!(resps[1]["id"], 2);
    assert_eq!(resps[1]["result"]["tools"].as_array().unwrap().len(), 26, "11 hearth tools, 5 Anvil tools, the wait, 7 read views, the quota report and the plan");

    // 3. tools/call -> hearth_lock_status
    assert_eq!(resps[2]["id"], 3);
    assert_eq!(resps[2]["result"]["isError"], false);
    assert!(resps[2]["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("Build lock is FREE."));

    // 4. invalid JSON line -> -32700 parse error
    assert!(resps[3]["id"].is_null());
    assert_eq!(resps[3]["error"]["code"], ERR_PARSE);
    assert!(resps[3]["error"]["message"]
        .as_str()
        .unwrap()
        .starts_with("Parse error: "));

    // 5. ping
    assert_eq!(resps[4]["id"], "final-ping");
    assert_eq!(resps[4]["result"], json!({}));
}
