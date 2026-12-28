use super::keys::{
    build_handoff_request, build_new_session_request, build_send_request, dispatch_send,
    handle_key, parse_composer_slash, SlashCmd,
};
use super::tests::empty_state;
use crate::state::TuiState;
use crossterm::event::{KeyCode, KeyModifiers};
use hearth_core::{
    build_handoff_prompt, EnginePaths, HearthEngine, HearthPaths, Provider, SessionRecord,
};
use std::sync::mpsc;
use tempfile::TempDir;

#[test]
fn build_send_request_covers_all_targets_and_guards() {
    let mut st = TuiState::new(HearthEngine::demo_snapshot(Vec::new()));

    // Whitespace-only prompt is ignored
    st.composer = "   ".into();
    assert!(build_send_request(&mut st).is_none());
    assert!(!st.busy);

    // Target 0 (Reply Selected): resumes first demo session (Anthropic)
    st.composer = "Check LOD1 normals".into();
    st.composing = true;
    let req0 = build_send_request(&mut st).expect("reply send req");
    assert_eq!(req0.provider, Provider::Anthropic);
    assert_eq!(
        req0.resume_session_id.as_deref(),
        Some("e9d04e41-harbour-claude")
    );
    assert_eq!(req0.repo_name, "harbour");
    assert_eq!(req0.prompt, "Check LOD1 normals");
    assert!(st.composer.is_empty());
    assert!(!st.composing);
    assert!(st.busy);

    // While busy, further sends are blocked
    st.composer = "Second prompt".into();
    assert!(build_send_request(&mut st).is_none());
    st.busy = false;

    // Target 1 (Anthropic · Claude): new Claude session
    st.target = 1;
    st.composer = "Audit shader".into();
    let req1 = build_send_request(&mut st).expect("claude send req");
    assert_eq!(req1.provider, Provider::Anthropic);
    assert!(req1.resume_session_id.is_none());
    assert!(req1.model.is_none());
    st.busy = false;

    // Target 2 (Google · Antigravity): the default model
    st.target = 2;
    st.composer = "Draft plan".into();
    let req2 = build_send_request(&mut st).expect("neon send req");
    assert_eq!(req2.provider, Provider::Google);
    assert!(req2.model.is_none(), "no model name is typed in the app");
    st.busy = false;

    // Target 3 (Google · Nano Banana): wraps prompt for image-generator subagent
    st.target = 3;
    st.composer = "Valencian tile texture".into();
    let req3 = build_send_request(&mut st).expect("nano banana send req");
    assert_eq!(req3.provider, Provider::Google);
    assert!(req3
        .prompt
        .starts_with("Use your image-generator (Nano Banana) subagent:\n"));
    assert!(req3.prompt.ends_with("Valencian tile texture"));

    // Empty snapshot fallback uses Google + "general"
    let mut empty = empty_state();
    empty.composer = "Start fresh".into();
    let req_empty = build_send_request(&mut empty).expect("empty send req");
    assert_eq!(req_empty.provider, Provider::Google);
    assert_eq!(req_empty.repo_name, "general");
    assert!(req_empty.resume_session_id.is_none());
}

#[test]
fn build_handoff_request_targets_other_provider_and_instructions() {
    // Empty snapshot -> None
    let mut empty = empty_state();
    assert!(build_handoff_request(&mut empty).is_none());

    let mut st = TuiState::new(HearthEngine::demo_snapshot(Vec::new()));
    // Index 0 is Anthropic -> handoff targets Google with default instruction
    let h1 = build_handoff_request(&mut st).expect("handoff from anthropic");
    assert_eq!(h1.source.provider, Provider::Anthropic);
    assert_eq!(h1.target_provider, Provider::Google);
    assert!(h1.attach_artifacts);
    assert!(h1.instruction.contains("Review the previous output"));
    assert!(st.busy);
    assert!(st.status_line.contains("Relaying CLAUDE -> Google"));

    // Blocked while busy
    assert!(build_handoff_request(&mut st).is_none());
    st.busy = false;

    // Index 1 is Google -> handoff targets Anthropic with custom composer instruction
    st.session_idx = 1;
    st.composing = true;
    st.composer = "  Wire panot texture into shader  ".into();
    let h2 = build_handoff_request(&mut st).expect("handoff from google");
    assert_eq!(h2.source.provider, Provider::Google);
    assert_eq!(h2.target_provider, Provider::Anthropic);
    assert_eq!(h2.instruction, "Wire panot texture into shader");
    assert!(st.composer.is_empty());
    assert!(!st.composing);
    assert!(st.status_line.contains("Relaying AGY -> Anthropic"));

    // Verify handoff prompt built from source session carries provider + instruction
    let rec = SessionRecord {
        id: h2.source.id.clone(),
        provider: h2.source.provider,
        model: h2.source.model.clone(),
        title: h2.source.title.clone(),
        custom_title: None,
        live: None,
        repo: h2.source.repo_name.clone(),
        cwd: h2.source.cwd.clone(),
        branch: h2.source.branch.clone(),
        status: h2.source.status.clone(),
        last_role: h2.source.last_role.clone(),
        last_message: h2.source.last_message.clone(),
        recent_messages: Vec::new(),
        started_at: Some(h2.source.updated_at),
        updated_at: Some(h2.source.updated_at),
        last_turn_secs: h2.source.last_turn_secs,
        active_secs: h2.source.active_secs,
        turn_count: h2.source.turn_count,
        tokens: h2.source.tokens,
        images: h2.source.artifacts.iter().map(|a| a.path.clone()).collect(),
        source_path: None,
        is_subagent: false,
        pending_questions: Vec::new(),
        work: Default::default(),
        archived: false,
        pinned: false,
        notes: String::new(),
        parent_session_id: None,
    };
    let rendered_prompt = build_handoff_prompt(&rec, &h2.instruction);
    assert!(rendered_prompt.contains("Google (Antigravity)"));
    assert!(rendered_prompt.contains("Wire panot texture into shader"));
    assert!(rendered_prompt.contains(&h2.source.last_message));
}

#[test]
fn parse_composer_slash_handles_all_commands_and_normal_text() {
    assert_eq!(
        parse_composer_slash("/handoff"),
        Some(SlashCmd::Handoff { instruction: None })
    );
    assert_eq!(
        parse_composer_slash("  /handoff   verify shader edge cases  "),
        Some(SlashCmd::Handoff {
            instruction: Some("verify shader edge cases".into()),
        })
    );
    assert_eq!(
        parse_composer_slash("/new google Generate Moncada cypress"),
        Some(SlashCmd::New {
            provider: Provider::Google,
            prompt: "Generate Moncada cypress".into(),
        })
    );
    assert_eq!(
        parse_composer_slash("/new claude Audit reranker p95"),
        Some(SlashCmd::New {
            provider: Provider::Anthropic,
            prompt: "Audit reranker p95".into(),
        })
    );
    assert_eq!(
        parse_composer_slash("/new agy Quick check"),
        Some(SlashCmd::New {
            provider: Provider::Google,
            prompt: "Quick check".into(),
        })
    );
    assert_eq!(
        parse_composer_slash("/new oc Refactor parser"),
        Some(SlashCmd::New {
            provider: Provider::OpenCode,
            prompt: "Refactor parser".into(),
        })
    );
    assert_eq!(
        parse_composer_slash("/new openrouter Summarize diff"),
        Some(SlashCmd::New {
            provider: Provider::OpenRouter,
            prompt: "Summarize diff".into(),
        })
    );
    assert_eq!(
        parse_composer_slash("/new aistudio Draft tests"),
        Some(SlashCmd::New {
            provider: Provider::GoogleApi,
            prompt: "Draft tests".into(),
        })
    );
    assert_eq!(
        parse_composer_slash("/claim crates/world wind sway shader"),
        Some(SlashCmd::Claim {
            area: "crates/world".into(),
            purpose: "wind sway shader".into(),
        })
    );
    assert_eq!(
        parse_composer_slash("/claim crates/world"),
        Some(SlashCmd::Claim {
            area: "crates/world".into(),
            purpose: "active work".into(),
        })
    );
    assert_eq!(parse_composer_slash("/unlock"), Some(SlashCmd::Unlock));
    assert_eq!(parse_composer_slash("/usage"), Some(SlashCmd::Usage));
    assert_eq!(parse_composer_slash("/help"), Some(SlashCmd::Help));

    // Normal text & invalid / incomplete slash commands return None
    assert_eq!(parse_composer_slash("Check LOD1 normals"), None);
    assert_eq!(parse_composer_slash("   "), None);
    assert_eq!(parse_composer_slash("/new google"), None);
    assert_eq!(parse_composer_slash("/new unknown hello"), None);
    assert_eq!(parse_composer_slash("/claim"), None);
    assert_eq!(parse_composer_slash("/doesnotexist"), None);
}

#[test]
fn slash_commands_execute_claim_unlock_help_usage_and_new() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let engine = HearthEngine {
        paths: EnginePaths {
            raw: HearthPaths {
                agy_brain_dir: root.join("agy"),
                claude_projects_dir: root.join("claude"),
                hearth_state_dir: root.join("state"),
                code_roots: vec![root.join("code")],
            },
            agy_bin: None,
            claude_bin: None,
        },
    };
    let mut st = TuiState::new(HearthEngine::demo_snapshot(Vec::new()));
    let (tx, _rx) = mpsc::channel();

    // /help opens overlay without setting busy
    st.composing = true;
    st.composer = "/help".into();
    dispatch_send(&engine, &mut st, &tx, true);
    assert!(st.show_help);
    assert!(!st.composing);
    assert!(st.composer.is_empty());
    assert!(!st.busy);
    st.show_help = false;

    // /claim persists claim via engine and updates status
    st.composing = true;
    st.target = 1; // Anthropic
    st.composer = "/claim crates/world foliage shader".into();
    dispatch_send(&engine, &mut st, &tx, true);
    assert!(st.status_line.contains("Claimed harbour:crates/world"));
    assert!(st.status_line.contains("CLAUDE"));
    assert_eq!(engine.ledger().list_claims().len(), 1);

    // /unlock releases held build lock
    engine
        .acquire_lock("harbour", Provider::Anthropic, "cargo test")
        .unwrap();
    st.composing = true;
    st.composer = "/unlock".into();
    dispatch_send(&engine, &mut st, &tx, true);
    assert!(st.status_line.contains("Released Anvil build lock"));
    assert!(engine.current_lock().is_none());

    // /usage in demo mode updates status cleanly
    st.composing = true;
    st.composer = "/usage".into();
    dispatch_send(&engine, &mut st, &tx, true);
    assert!(st.status_line.contains("Demo mode"));

    // /new builds fresh session request for target provider in active repo
    let req = build_new_session_request(
        &engine,
        &mut st,
        Provider::Google,
        "Generate cypress".into(),
    )
    .expect("new session request");
    assert_eq!(req.provider, Provider::Google);
    assert!(req.resume_session_id.is_none());
    assert_eq!(req.repo_name, "harbour");
    assert_eq!(req.prompt, "Generate cypress");
    st.busy = false;

    // Unknown slash command refuses safely without dispatching
    st.composer = "/bogus".into();
    dispatch_send(&engine, &mut st, &tx, true);
    assert!(!st.busy);
    assert!(st.status_line.contains("Unknown slash cmd"));
}

#[test]
fn search_typing_backspace_esc_arrows_and_slash_handoff_instruction() {
    let mut st = TuiState::new(HearthEngine::demo_snapshot(Vec::new()));

    // Enter search mode, type "harbour", navigate with Down/Up, backspace, and Esc-clear
    handle_key(&mut st, KeyCode::Char('/'), KeyModifiers::NONE, false);
    for ch in "harbour".chars() {
        handle_key(&mut st, KeyCode::Char(ch), KeyModifiers::NONE, false);
    }
    assert_eq!(st.visible_sessions().len(), 2);
    handle_key(&mut st, KeyCode::Down, KeyModifiers::NONE, false);
    assert_eq!(st.session_idx, 1);
    handle_key(&mut st, KeyCode::Up, KeyModifiers::NONE, false);
    assert_eq!(st.session_idx, 0);
    handle_key(&mut st, KeyCode::Backspace, KeyModifiers::NONE, false);
    assert_eq!(st.search_query, "harbou");
    handle_key(&mut st, KeyCode::Esc, KeyModifiers::NONE, false);
    assert!(!st.search_active);
    assert!(st.search_query.is_empty());
    assert_eq!(st.visible_sessions().len(), 4);

    // Verify /handoff instruction parses and feeds cleanly into build_handoff_request
    let cmd = parse_composer_slash("/handoff Check foliage LODs").unwrap();
    match cmd {
        SlashCmd::Handoff { instruction } => {
            st.composer = instruction.unwrap_or_default();
            let req = build_handoff_request(&mut st).expect("handoff req");
            assert_eq!(req.instruction, "Check foliage LODs");
            assert_eq!(req.target_provider, Provider::Google);
        }
        other => panic!("unexpected slash cmd: {other:?}"),
    }
}
