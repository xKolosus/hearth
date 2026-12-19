use super::*;
use crate::model::{SessionStatus, TokenUsage};
use chrono::Utc;
use tempfile::TempDir;

#[test]
fn strips_system_tags_and_extracts_ask_user_question() {
    assert_eq!(
        strip_system_tags("<system-reminder>ignore</system-reminder> Fix shader"),
        "Fix shader"
    );

    let tmp = TempDir::new().unwrap();
    let proj = tmp.path().join("D--code-hearth");
    std::fs::create_dir_all(&proj).unwrap();
    let path = proj.join("sess-q-1.jsonl");
    let content = concat!(
        r#"{"type":"user","sessionId":"sess-q-1","cwd":"D:\\code\\hearth","timestamp":"2026-12-12T10:00:00Z","message":{"role":"user","content":"Pick a database"}}"#,
        "\n",
        r#"{"type":"assistant","sessionId":"sess-q-1","cwd":"D:\\code\\hearth","timestamp":"2026-12-12T10:00:04Z","message":{"role":"assistant","model":"claude-opus-4-6","stop_reason":"tool_use","content":[{"type":"tool_use","name":"AskUserQuestion","input":{"questions":[{"question":"Which store?","options":[{"label":"SQLite"},{"label":"Postgres"}],"multiSelect":false}]}}],"usage":{"input_tokens":100,"output_tokens":50}}}"#,
        "\n"
    );
    std::fs::write(&path, content).unwrap();

    let rec = parse_claude_jsonl("sess-q-1", &path, None, &[], Utc::now()).expect("parse");
    assert_eq!(rec.id, "sess-q-1");
    assert_eq!(rec.status, SessionStatus::Waiting);
    assert_eq!(rec.pending_questions.len(), 1);
    assert_eq!(rec.pending_questions[0].question, "Which store?");
    assert_eq!(rec.pending_questions[0].options, vec!["SQLite", "Postgres"]);
    assert_eq!(rec.tokens.total(), 150);
}

#[test]
fn computes_claude_quota_from_file_or_local_sessions() {
    let tmp = TempDir::new().unwrap();
    let now = Utc::now();

    // Local rolling estimate when no quota file exists
    let rec = SessionRecord {
        id: "cl-1".into(),
        provider: Provider::Anthropic,
        model: "Claude Opus 4.6".into(),
        title: "Test".into(),
        repo: "hearth".into(),
        cwd: None,
        branch: None,
        status: SessionStatus::Idle,
        last_role: "assistant".into(),
        last_message: "ok".into(),
        recent_messages: Vec::new(),
        started_at: Some(now),
        updated_at: Some(now),
        last_turn_secs: None,
        active_secs: 0.0,
        turn_count: 1,
        tokens: TokenUsage {
            input: 1000,
            output: 500,
            thinking: 0,
            cache_read: 5000,
            cache_creation: 0,
        },
        images: Vec::new(),
        source_path: None,
        is_subagent: false,
        pending_questions: Vec::new(),
        archived: false,
        pinned: false,
        notes: String::new(),
        parent_session_id: None,
        custom_title: None,
    };
    let est = compute_claude_usage_buckets(&[rec], now, tmp.path());
    assert_eq!(est.len(), 2);
    assert_eq!(est[0].id, "claude-5h");
    assert_eq!(est[1].id, "claude-weekly");

    // Exact quota snapshot overrides estimate
    std::fs::write(
        tmp.path().join("claude-quota.json"),
        r#"{"five_hour":{"used_percentage":25.0,"resets_at":"2026-12-18T22:00:00Z"}}"#,
    )
    .unwrap();
    let exact = compute_claude_usage_buckets(&[], now, tmp.path());
    assert_eq!(exact.len(), 1);
    assert!((exact[0].remaining_fraction - 0.75).abs() < 1e-6);
}
