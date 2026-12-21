use super::*;
use tempfile::TempDir;

#[test]
fn preset_for_covers_all_api_providers() {
    for p in [
        Provider::OpenRouter,
        Provider::Mistral,
        Provider::Groq,
        Provider::GoogleApi,
        Provider::OpenCode,
    ] {
        let preset = preset_for(p).expect("preset");
        assert_eq!(preset.provider, p);
        assert!(preset.base_url.starts_with("https://"));
        assert!(preset.models_url().starts_with("https://") && preset.models_url().ends_with("/models"));
    }
    assert!(preset_for(Provider::Google).is_none());
    assert!(preset_for(Provider::Anthropic).is_none());
}

#[test]
fn parse_sse_line_handles_deltas_usage_and_done() {
    assert!(parse_sse_line(": keepalive").is_none());
    assert!(parse_sse_line("event: message").is_none());

    let chunk = r#"data: {"model":"gpt-4.1","choices":[{"delta":{"content":"Hello "}}]}"#;
    let d = parse_sse_line(chunk).expect("delta");
    assert_eq!(d.content.as_deref(), Some("Hello "));
    assert_eq!(d.model.as_deref(), Some("gpt-4.1"));
    assert!(!d.done);

    let usage = r#"data: {"usage":{"prompt_tokens":120,"completion_tokens":45},"choices":[]}"#;
    let u = parse_sse_line(usage).expect("usage");
    assert_eq!(u.input_tokens, 120);
    assert_eq!(u.output_tokens, 45);
    assert!(!u.done);

    let done = parse_sse_line("data: [DONE]").expect("done");
    assert!(done.done);
}

#[test]
fn native_jsonl_append_scan_and_resume_history() {
    let tmp = TempDir::new().unwrap();
    let state_dir = tmp.path().join("state");
    let now = Utc::now();
    let tok = TokenUsage {
        input: 100,
        output: 50,
        ..TokenUsage::default()
    };
    let path = append_native_turn(
        &state_dir,
        Provider::OpenRouter,
        "or-sess-1",
        "hearth",
        Some(tmp.path()),
        "anthropic/claude-sonnet-4",
        "Explain hexagonal ports",
        "Ports decouple domain logic from adapters.",
        tok,
        now,
    )
    .expect("append turn");
    assert!(path.is_file());

    let scanned = scan_hearth_native_sessions(&state_dir, &[], now);
    assert_eq!(scanned.len(), 1);
    assert_eq!(scanned[0].id, "or-sess-1");
    assert_eq!(scanned[0].provider, Provider::OpenRouter);
    assert_eq!(scanned[0].repo, "hearth");
    assert_eq!(scanned[0].tokens.total(), 150);
    assert_eq!(scanned[0].turn_count, 1);

    let history = read_native_history(&path);
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].role, "user");
    assert_eq!(history[1].role, "assistant");
    assert!(history[1].text.contains("decouple domain logic"));
}
