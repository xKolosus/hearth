use super::*;
use crate::model::SessionStatus;
use crate::repo::KnownRepo;
use chrono::Utc;
use std::path::PathBuf;

#[test]
fn subagent_transcript_is_tagged_titled_and_cached() {
    let dir = std::env::temp_dir().join(format!(
        "hearth_agy_subagent_test_{}",
        std::process::id()
    ));
    let brain = dir.join("brain");
    let conv = brain.join("sub-1234-5678");
    let logs = conv.join(".system_generated").join("logs");
    std::fs::create_dir_all(&logs).expect("mkdir logs");

    let transcript = logs.join("transcript.jsonl");
    let content = concat!(
        r#"{"index":0,"type":"SYSTEM_MESSAGE","status":"DONE","createdAt":"2026-12-12T10:00:00Z","content":"<SYSTEM_MESSAGE>\n[Message] sender=parent content=Inspect Hyperpane timer API and report back\n</SYSTEM_MESSAGE>"}"#,
        "\n",
        r#"{"index":1,"type":"PLANNER_RESPONSE","status":"DONE","createdAt":"2026-12-12T10:00:04Z","model":"gemini-4-neon","response":"Found set_timer and kill_timer in win32.rs."}"#,
        "\n"
    );
    std::fs::write(&transcript, content).expect("write transcript");

    let now = Utc::now();
    let first = scan_agy_sessions(&brain, &[], now);
    assert_eq!(first.len(), 1);
    assert!(
        first[0].is_subagent,
        "expected SYSTEM_MESSAGE-only session to be tagged as subagent"
    );
    assert!(
        first[0].title.starts_with("[sub] "),
        "expected [sub] title, got: {}",
        first[0].title
    );
    assert!(first[0].title.contains("Inspect Hyperpane timer"));

    // Second scan hits the (len, mtime) cache and preserves the parsed record
    let second = scan_agy_sessions(&brain, &[], now);
    assert_eq!(second.len(), 1);
    assert_eq!(second[0].id, first[0].id);
    assert_eq!(second[0].title, first[0].title);
    assert!(second[0].is_subagent);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn resolves_workspace_from_history_jsonl_and_parses_ask_question() {
    let dir = std::env::temp_dir().join(format!(
        "hearth_agy_ws_question_{}",
        std::process::id()
    ));
    let brain = dir.join("brain");
    let conv = brain.join("conv-ws-001");
    let logs = conv.join(".system_generated").join("logs");
    std::fs::create_dir_all(&logs).unwrap();

    std::fs::write(
        dir.join("history.jsonl"),
        r#"{"display":"hi","timestamp":1,"workspace":"D:\\code\\lore","conversationId":"conv-ws-001"}"#,
    )
    .unwrap();

    let content = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","status":"DONE","created_at":"2026-12-12T10:00:00Z","content":"<USER_REQUEST>\nHelp me pick an architecture\n</USER_REQUEST>"}"#,
        "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-12-12T10:00:04Z","model":"gemini-4-neon","tool_calls":[{"name":"ask_question","args":{"questions":[{"question":"Which transport?","options":["QUIC (Recommended)","WebSocket"],"is_multi_select":false}]}}]}"#,
        "\n"
    );
    std::fs::write(logs.join("transcript.jsonl"), content).unwrap();

    let known = vec![KnownRepo {
        name: "lore".into(),
        path: PathBuf::from(r"D:\code\lore"),
        remote: None,
    }];
    let list = scan_agy_sessions(&brain, &known, Utc::now());
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].repo, "lore");
    assert_eq!(list[0].status, SessionStatus::Waiting);
    assert_eq!(list[0].pending_questions.len(), 1);
    assert_eq!(list[0].pending_questions[0].question, "Which transport?");
    assert_eq!(list[0].pending_questions[0].options.len(), 2);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn overlays_conversation_summaries_titles_agent_name_and_parent_id() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = tmp.path();
    let brain = root.join("brain");

    // 1. Primary session with real generated title in conversation_summaries.db
    let main_logs = brain.join("conv-main-001").join(".system_generated").join("logs");
    std::fs::create_dir_all(&main_logs).unwrap();
    std::fs::write(
        main_logs.join("transcript.jsonl"),
        concat!(
            r#"{"step_index":0,"type":"USER_INPUT","status":"DONE","created_at":"2026-12-12T10:00:00Z","content":"<USER_REQUEST>\nPlease refactor the entire world generator pipeline carefully\n</USER_REQUEST>"}"#,
            "\n",
            r#"{"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-12-12T10:00:05Z","model":"gemini-4-neon","content":"Done."}"#,
            "\n"
        ),
    )
    .unwrap();

    // 2. Subagent session with empty title, agent_name, and parent_conversation_id
    let sub_logs = brain.join("conv-sub-002").join(".system_generated").join("logs");
    std::fs::create_dir_all(&sub_logs).unwrap();
    std::fs::write(
        sub_logs.join("transcript.jsonl"),
        concat!(
            r#"{"step_index":0,"type":"USER_INPUT","status":"DONE","created_at":"2026-12-12T10:01:00Z","content":"<USER_REQUEST>\nYou are working on D:\\code\\hearth strictly inside crates/hearth-core\n</USER_REQUEST>"}"#,
            "\n",
            r#"{"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-12-12T10:01:04Z","model":"gemini-4-neon","content":"Completed."}"#,
            "\n"
        ),
    )
    .unwrap();

    // 3. Create synthetic conversation_summaries.db beside brain_dir
    let db_path = root.join("conversation_summaries.db");
    let conn = rusqlite::Connection::open(&db_path).unwrap();
    conn.execute_batch(
        "CREATE TABLE conversation_summaries (
            conversation_id TEXT PRIMARY KEY,
            title TEXT,
            agent_name TEXT,
            parent_conversation_id TEXT
        );",
    )
    .unwrap();
    conn.execute(
        "INSERT INTO conversation_summaries (conversation_id, title, agent_name, parent_conversation_id)
         VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params!["conv-main-001", "Refactor World Generator", "", ""],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO conversation_summaries (conversation_id, title, agent_name, parent_conversation_id)
         VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params!["conv-sub-002", "", "Core Multi-Provider Engineer", "conv-main-001"],
    )
    .unwrap();
    drop(conn);

    let sessions = scan_agy_sessions(&brain, &[], Utc::now());
    assert_eq!(sessions.len(), 2);

    let main = sessions.iter().find(|s| s.id == "conv-main-001").unwrap();
    assert_eq!(main.title, "Refactor World Generator");
    assert!(!main.is_subagent);
    assert_eq!(main.parent_session_id, None);

    let sub = sessions.iter().find(|s| s.id == "conv-sub-002").unwrap();
    assert_eq!(sub.title, "Core Multi-Provider Engineer");
    assert!(sub.is_subagent);
    assert_eq!(sub.parent_session_id.as_deref(), Some("conv-main-001"));

    // Cache-hit scan should still reflect overlay cleanly
    let cached = scan_agy_sessions(&brain, &[], Utc::now());
    assert_eq!(cached.iter().find(|s| s.id == "conv-main-001").unwrap().title, "Refactor World Generator");
    assert_eq!(cached.iter().find(|s| s.id == "conv-sub-002").unwrap().title, "Core Multi-Provider Engineer");
}
