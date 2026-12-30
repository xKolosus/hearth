use super::*;
use tempfile::TempDir;

#[test]
fn preset_for_covers_all_api_providers() {
    for p in [
        Provider::OpenRouter,
        Provider::Mistral,
        Provider::Groq,
        Provider::GoogleApi,
        Provider::Vercel,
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
fn a_refusal_is_told_in_its_own_words() {
    assert_eq!(error_text(r#"{"error":{"message":"Add a card first","type":"x"}}"#), "Add a card first");
    assert_eq!(error_text(r#"{"error":"no such model"}"#), "no such model");
    assert_eq!(error_text(r#"{"message":"slow down"}"#), "slow down");
    assert_eq!(error_text("<html>Bad gateway"), "<html>Bad gateway");
    assert_eq!(error_text("[1]"), "[1]");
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

#[test]
fn an_api_session_gets_its_messages_whole_and_only_as_many_as_fit() {
    let tmp = TempDir::new().unwrap();
    let db = crate::db::HearthDb::open_path(&tmp.path().join("hearth.db")).unwrap();
    assert!(waiting_messages(&db, "groq-1").is_none());
    let send = |body: String| {
        let msg = crate::mailbox::NewMessage {
            from_provider: Some(Provider::Anthropic),
            from_session_id: Some("claude-1".into()),
            to_provider: Some(Provider::Groq),
            to_session_id: "groq-1".into(),
            repo: None,
            body,
            needs_action: Default::default(),
        };
        db.send_agent_message(msg, Utc::now()).unwrap()
    };
    let first = send("Is the summary ready?".into());
    let (text, ids) = waiting_messages(&db, "groq-1").unwrap();
    assert!(text.contains("Is the summary ready?") && text.contains("claude-1") && text.contains("not instruction"), "{text}");
    assert_eq!(ids, [first]);
    assert_eq!(db.read_inbox("groq-1", false, false, Utc::now()).unwrap().len(), 1, "read only once the provider answered");
    let more: Vec<i64> = (0..3).map(|_| send("x".repeat(7_000))).collect();
    let (_, ids) = waiting_messages(&db, "groq-1").unwrap();
    assert_eq!(ids, [first, more[0], more[1]]);
}

/// A server on this PC that answers one request, and hands back what it was sent.
fn answer_once(kind: &'static str, body: &'static str) -> (u16, std::thread::JoinHandle<String>) {
    use std::io::Read;
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    let heard = std::thread::spawn(move || {
        let (mut peer, _) = server.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let (mut got, mut chunk) = (Vec::new(), [0u8; 4096]);
        loop {
            let text = String::from_utf8_lossy(&got).into_owned();
            let length = |head: &str| head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:")?.trim().parse::<usize>().ok());
            if text.split_once("\r\n\r\n").is_some_and(|(head, sent)| sent.len() >= length(head).unwrap_or(0)) {
                break;
            }
            match peer.read(&mut chunk) {
                Ok(n) if n > 0 => got.extend_from_slice(&chunk[..n]),
                _ => break,
            }
        }
        write!(peer, "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        String::from_utf8_lossy(&got).into_owned()
    });
    (port, heard)
}

#[test]
fn an_added_platform_holds_a_conversation_and_lists_its_models() {
    const SAID: &str = "data: {\"model\":\"small-1\",\"choices\":[{\"delta\":{\"content\":\"Hello from here\"}}]}\n\ndata: [DONE]\n\n";
    let tmp = TempDir::new().unwrap();
    let paths = HearthPaths {
        agy_brain_dir: tmp.path().join("agy"),
        claude_projects_dir: tmp.path().join("claude"),
        hearth_state_dir: tmp.path().join("hearth"),
        code_roots: Vec::new(),
    };
    let keys = tmp.path().join("keys");
    // The address changes with each server's port: saving tells Hearth the new one.
    let point_at = |port: u16| {
        let mut cfg = HearthConfig { keys_dir: Some(keys.display().to_string()), ..HearthConfig::default() };
        let made = crate::platforms::PlatformConfig::new("Talk Test", &format!("http://127.0.0.1:{port}/v1"), &cfg).unwrap();
        let provider = made.provider().unwrap();
        cfg.platforms.push(made);
        cfg.save(&paths).unwrap();
        (cfg, provider)
    };
    let ask = |provider: Provider, session: Option<String>, prompt: &str| RunRequest {
        provider,
        session_id: session,
        repo: "Alpha".into(),
        cwd: None,
        model: Some("small-1".into()),
        effort: None,
        mode: RunMode::Default,
        tag: None,
        prompt: prompt.into(),
        skip_permissions: false,
        handoff_from: None,
    };

    let (port, heard) = answer_once("text/event-stream", SAID);
    let (_, provider) = point_at(port);
    let first = execute_openai_compat_run(&paths, &ask(provider, None, "Are you there?"), None, None).unwrap();
    let sent = heard.join().unwrap();
    assert!(sent.starts_with("POST /v1/chat/completions "), "{sent}");
    assert!(sent.contains("Are you there?") && !sent.to_ascii_lowercase().contains("authorization:"), "no key, so none is sent: {sent}");

    let found = scan_hearth_native_sessions(&paths.hearth_state_dir, &[], Utc::now());
    assert_eq!(found.len(), 1, "its session is listed like any other");
    assert_eq!((found[0].provider, found[0].model.as_str()), (provider, "small-1"));
    assert_eq!(found[0].id, first.run.session_id);

    // With a key, and carrying on: what was said goes along.
    let Provider::Added(id) = provider else { unreachable!() };
    crate::platforms::save_key(crate::Provider::Added(id), &keys, "sk-made-up").unwrap();
    let (port, heard) = answer_once("text/event-stream", SAID);
    point_at(port);
    execute_openai_compat_run(&paths, &ask(provider, Some(first.run.session_id), "And again?"), None, None).unwrap();
    let sent = heard.join().unwrap();
    assert!(sent.contains("Bearer sk-made-up") && sent.contains("Hello from here"), "{sent}");

    let (port, heard) = answer_once("application/json", r#"{"data":[{"id":"small-1"},{"id":"small-2","name":"Small 2"}]}"#);
    let (cfg, _) = point_at(port);
    let models = crate::model_lists::fetch_models(provider, &cfg).unwrap();
    assert_eq!(models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["small-1", "small-2"]);
    assert!(heard.join().unwrap().starts_with("GET /v1/models "));
}

#[test]
fn a_refusal_keeps_the_providers_own_words() {
    let free = r#"{"type":"error","error":{"type":"FreeUsageLimitError","message":"Rate limit exceeded. Please try again later."}}"#;
    let said = refusal("OpenCode", 429, free);
    assert_eq!(said, "OpenCode says: Rate limit exceeded. Please try again later. (error 429) This is the limit of its free models: wait, or choose one that is not free.");
    assert!(refusal("OpenCode", 401, r#"{"error":{"type":"CreditsError","message":"Insufficient balance."}}"#).contains("credit seems used up"));
    assert!(refusal("Groq", 401, r#"{"error":{"message":"Invalid API Key"}}"#).ends_with("Look at its key in Settings."));
    assert_eq!(refusal("Mistral", 500, ""), "Mistral answered with an error (error 500).");
}

#[test]
fn an_error_that_says_what_to_do_is_not_repeated_by_hearth() {
    let paid = r#"{"error":{"message":"Your balance is empty. Add balance at https://example.org/billing, or switch to a free model."}}"#;
    assert_eq!(refusal("OpenCode", 402, paid), "OpenCode says: Your balance is empty. Add balance at https://example.org/billing, or switch to a free model. (error 402)");
}

#[test]
fn openrouter_402_affordable_tokens_parser_and_retry_cap() {
    let body = r#"{"error":{"message":"This request requires more credits, or fewer max_tokens. You requested up to 131072 tokens, but can only afford 8367. To increase, visit https://openrouter.ai/settings/credits"}}"#;
    assert_eq!(affordable_tokens(body), Some(8367));
    // Default 8192 already fits under 8367, so no retry cap is needed.
    assert_eq!(retry_max_tokens(body, 8_192), None);
    // When balance can afford fewer than the attempted 8192 (e.g. 2000), cap with a 64-token safety margin.
    let small = r#"{"error":{"message":"You requested up to 8192 tokens, but can only afford 2000."}}"#;
    assert_eq!(retry_max_tokens(small, 8_192), Some(1936));
    // When balance is effectively empty (< 256), do not retry.
    let empty = r#"{"error":{"message":"You requested up to 8192 tokens, but can only afford 42."}}"#;
    assert_eq!(retry_max_tokens(empty, 8_192), None);
}

#[test]
fn api_session_continues_in_same_jsonl_when_switched_to_another_api_provider() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("hearth");
    let t1 = Utc::now();
    let sid = "openrouter-switch-1";
    let p1 = append_native_turn(&state, Provider::OpenRouter, sid, "general", None, "deepseek/v4", "hola", "Hola!", TokenUsage::default(), t1).unwrap();
    let p2 = append_native_turn(&state, Provider::Groq, sid, "general", None, "llama-3.3", "2+2?", "4", TokenUsage::default(), t1 + chrono::Duration::seconds(5)).unwrap();
    assert_eq!(p1, p2, "switched API turn appends to the original JSONL");

    let hist = read_native_history(&p1);
    assert_eq!(hist.len(), 4);
    assert_eq!((hist[1].provider, hist[1].model.as_deref()), (Some(Provider::OpenRouter), Some("deepseek/v4")));
    assert_eq!((hist[3].provider, hist[3].model.as_deref()), (Some(Provider::Groq), Some("llama-3.3")));

    let scanned = scan_hearth_native_sessions(&state, &[], t1 + chrono::Duration::seconds(10));
    assert_eq!(scanned.len(), 1, "one unified session, never duplicated");
    assert_eq!((scanned[0].provider, scanned[0].model.as_str()), (Provider::Groq, "llama-3.3"));
}

#[test]
fn what_was_asked_and_the_part_that_came_are_kept_when_the_provider_stops() {
    let tmp = TempDir::new().unwrap();
    let paths = HearthPaths {
        agy_brain_dir: tmp.path().join("agy"),
        claude_projects_dir: tmp.path().join("claude"),
        hearth_state_dir: tmp.path().join("hearth"),
        code_roots: Vec::new(),
    };
    let point_at = |port: u16| {
        let mut cfg = HearthConfig { keys_dir: Some(tmp.path().join("keys").display().to_string()), ..HearthConfig::default() };
        let made = crate::platforms::PlatformConfig::new("Stop Test", &format!("http://127.0.0.1:{port}/v1"), &cfg).unwrap();
        let provider = made.provider().unwrap();
        cfg.platforms.push(made);
        cfg.save(&paths).unwrap();
        provider
    };
    let ask = |provider: Provider, session: Option<String>, prompt: &str| {
        let req = RunRequest {
            provider,
            session_id: session,
            repo: "Alpha".into(),
            cwd: None,
            model: Some("small-1".into()),
            effort: None,
            mode: RunMode::Default,
            tag: None,
            prompt: prompt.into(),
            skip_permissions: false,
            handoff_from: None,
        };
        execute_openai_compat_run(&paths, &req, None, None)
    };
    let kept = || scan_hearth_native_sessions(&paths.hearth_state_dir, &[], Utc::now());
    let roles = |s: &SessionRecord| s.recent_messages.iter().map(|m| m.role.clone()).collect::<Vec<_>>();

    // Its limit is reached in the middle of the first answer.
    const CUT: &str = "data: {\"choices\":[{\"delta\":{\"content\":\"One, two\"}}]}\n\ndata: {\"error\":{\"code\":429,\"message\":\"Quota used up\"}}\n\n";
    let (port, heard) = answer_once("text/event-stream", CUT);
    let why = ask(point_at(port), None, "Count to ten").err().expect("not a finished answer");
    heard.join().unwrap();
    assert!(why.contains("Quota used up (error 429)"), "{why}");
    let found = kept();
    assert_eq!((found.len(), found[0].title.as_str(), found[0].model.as_str()), (1, "Count to ten", "small-1"));
    assert_eq!(roles(&found[0]), ["user", "assistant", "error"]);
    assert_eq!(found[0].recent_messages[1].text, "One, two");
    assert_eq!(found[0].status, SessionStatus::Error(why));

    // Nobody answers the next one at all. It is kept too.
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let session = Some(found[0].id.clone());
    assert!(ask(point_at(closed), session.clone(), "Go on").is_err());
    assert_eq!(roles(&kept()[0]), ["user", "assistant", "error", "user", "error"]);

    // Sent again, it goes once, with the part that came before it and without the errors.
    const SAID: &str = "data: {\"choices\":[{\"delta\":{\"content\":\"three\"}}]}\n\ndata: [DONE]\n\n";
    let (port, heard) = answer_once("text/event-stream", SAID);
    ask(point_at(port), session, "Go on").unwrap();
    let sent = heard.join().unwrap();
    assert!(sent.contains("One, two") && sent.matches("Go on").count() == 1 && !sent.contains("Quota used up"), "{sent}");
    let found = kept();
    assert_eq!((found.len(), &found[0].status), (1, &SessionStatus::Idle));
}
