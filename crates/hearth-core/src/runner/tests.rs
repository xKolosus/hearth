use super::stream::StreamAccumulator;
use super::*;

fn request(provider: Provider, mode: RunMode, skip_permissions: bool) -> RunRequest {
    RunRequest {
        provider,
        session_id: Some("sid-1".into()),
        repo: "hearth".into(),
        cwd: None,
        model: Some("opus".into()),
        effort: Some("high".into()),
        mode,
        tag: None,
        prompt: "hello".into(),
        skip_permissions,
        handoff_from: None,
    }
}

fn args(req: &RunRequest) -> Vec<String> {
    cli_args(req)
}

fn has_pair(args: &[String], a: &str, b: &str) -> bool {
    args.windows(2).any(|w| w[0] == a && w[1] == b)
}

#[test]
fn claude_plan_mode_adds_permission_mode_plan() {
    let a = args(&request(Provider::Anthropic, RunMode::Plan, false));
    assert!(has_pair(&a, "--permission-mode", "plan"), "{a:?}");
    assert!(!a.iter().any(|x| x == "--mode"));
}

#[test]
fn agy_plan_mode_adds_mode_plan() {
    let a = args(&request(Provider::Google, RunMode::Plan, false));
    assert!(has_pair(&a, "--mode", "plan"), "{a:?}");
    assert!(!a.iter().any(|x| x == "--permission-mode"));
}

#[test]
fn the_default_mode_adds_no_mode_flag() {
    for provider in [Provider::Anthropic, Provider::Google] {
        let a = args(&request(provider, RunMode::Default, false));
        assert!(
            !a.iter().any(|x| x == "--mode" || x == "--permission-mode"),
            "{a:?}"
        );
    }
}

#[test]
fn plan_mode_never_skips_permissions_even_when_auto_approve_is_on() {
    for provider in [Provider::Anthropic, Provider::Google] {
        let plan = args(&request(provider, RunMode::Plan, true));
        assert!(
            !plan.iter().any(|x| x == "--dangerously-skip-permissions"),
            "{plan:?}"
        );
        let default = args(&request(provider, RunMode::Default, true));
        assert!(default.iter().any(|x| x == "--dangerously-skip-permissions"));
        let ask = args(&request(provider, RunMode::Default, false));
        assert!(!ask.iter().any(|x| x == "--dangerously-skip-permissions"));
    }
}

#[test]
fn model_effort_and_resume_reach_each_cli() {
    let claude = args(&request(Provider::Anthropic, RunMode::Default, false));
    assert_eq!(
        &claude[..6],
        &[
            "-p",
            "hello",
            "--output-format",
            "stream-json",
            "--verbose",
            "--include-partial-messages"
        ]
    );
    assert!(has_pair(&claude, "--resume", "sid-1"));
    assert!(has_pair(&claude, "--model", "opus"));
    assert!(has_pair(&claude, "--effort", "high"));

    let agy = args(&request(Provider::Google, RunMode::Default, false));
    assert_eq!(&agy[..4], &["-p", "hello", "--output-format", "stream-json"]);
    assert!(has_pair(&agy, "-r", "sid-1"));
    assert!(has_pair(&agy, "--model", "opus"));
    assert!(has_pair(&agy, "--effort", "high"));

    // Large prompts (>12 KB) omit the inline prompt arg and pipe via stdin (S8).
    let mut big = request(Provider::Anthropic, RunMode::Default, false);
    big.prompt = "x".repeat(15_000);
    let big_args = args(&big);
    assert_eq!(big_args[0], "-p");
    assert_eq!(big_args[1], "--output-format");
}

#[test]
fn blank_model_effort_and_session_add_no_flags() {
    let mut req = request(Provider::Anthropic, RunMode::Default, false);
    req.session_id = Some(String::new());
    req.model = None;
    req.effort = Some(String::new());
    let a = args(&req);
    assert!(
        !a.iter()
            .any(|x| x == "--resume" || x == "--model" || x == "--effort"),
        "{a:?}"
    );
}

#[test]
fn session_id_validation_blocks_flags_and_shell_metacharacters() {
    assert!(validate_session_id("a3ea2d32-4f48-41c9-84d4-047ef816f03d").is_ok());
    assert!(validate_session_id("local_933d60f0").is_ok());
    assert!(validate_session_id("").is_err());
    assert!(validate_session_id("--dangerously-skip-permissions").is_err());
    assert!(validate_session_id("abc; calc").is_err());
    assert!(validate_session_id("id\nwhoami").is_err());
}

#[test]
fn stream_accumulator_parses_deltas_tools_and_usage() {
    let (tx, rx) = std::sync::mpsc::channel();
    let events = Some(tx);
    let mut acc = StreamAccumulator::new(String::new(), String::new());
    acc.ingest_line(
        r#"{"session_id":"sess-42","model":"claude-opus-4-6","type":"stream_event","event":{"type":"content_block_delta","delta":{"text":"Hi "}}}"#,
        &events,
    );
    acc.ingest_line(
        r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Hi "},{"type":"tool_use","name":"Read"}],"usage":{"input_tokens":100,"output_tokens":20}}}"#,
        &events,
    );
    acc.ingest_line(r#"{"result":"Done","status":"SUCCESS"}"#, &events);

    assert_eq!(acc.session_id, "sess-42");
    assert_eq!(acc.model, "Claude Opus 4.6");
    assert_eq!(acc.streamed_text, "Hi ");
    assert_eq!(acc.final_response, "Done");
    assert_eq!(acc.tokens.total(), 120);

    let collected: Vec<RunEvent> = rx.try_iter().collect();
    assert!(collected
        .iter()
        .any(|e| matches!(e, RunEvent::SessionKnown(id) if id == "sess-42")));
    assert!(collected
        .iter()
        .any(|e| matches!(e, RunEvent::Tool(name) if name == "Read")));
}

#[test]
fn classify_run_error_detects_quota_and_rate_limit_signatures() {
    for sig in [
        "Error: rate limit exceeded",
        "rate_limit_error from API",
        "You hit your weekly limit",
        "Usage limit reached; resets at 18:00",
        "You have hit your limit for today",
        "HTTP 429 Too Many Requests",
        "API overloaded, please retry",
        "Your credit balance is too low",
        "insufficient_quota: upgrade plan",
    ] {
        assert!(classify_run_error(sig, None).is_some(), "missed: {sig}");
    }
    assert!(classify_run_error("ok stderr", Some("429 Too Many Requests")).is_some());
    assert!(classify_run_error("syntax error on line 3", None).is_none());
    assert!(classify_run_error("", None).is_none());
}
