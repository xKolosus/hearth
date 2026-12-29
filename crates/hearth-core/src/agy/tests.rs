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

    // 3. A `self` clone subagent: agy's agent name says nothing, so it keeps its transcript title.
    let self_logs = brain.join("conv-self-003").join(".system_generated").join("logs");
    std::fs::create_dir_all(&self_logs).unwrap();
    std::fs::write(
        self_logs.join("transcript.jsonl"),
        concat!(
            r#"{"step_index":0,"type":"USER_INPUT","status":"DONE","created_at":"2026-12-12T10:02:00Z","content":"<USER_REQUEST>\nCheck the tray icon\n</USER_REQUEST>"}"#,
            "\n",
            r#"{"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-12-12T10:02:04Z","model":"gemini-4-neon","content":"Checked."}"#,
            "\n"
        ),
    )
    .unwrap();

    // 4. conversation_summaries.db beside brain_dir, with agy's real table definition.
    let db_path = root.join("conversation_summaries.db");
    let conn = rusqlite::Connection::open(&db_path).unwrap();
    conn.execute_batch(
        r#"CREATE TABLE `conversation_summaries` (`conversation_id` text,`title` text NOT NULL DEFAULT "",`preview` text NOT NULL DEFAULT "",`step_count` integer NOT NULL DEFAULT 0,`last_modified_time` datetime NOT NULL,`workspace_uris` text NOT NULL,`status` text NOT NULL DEFAULT "",`source` text NOT NULL DEFAULT "",`project_id` text NOT NULL DEFAULT "",`agent_name` text NOT NULL DEFAULT "",`parent_conversation_id` text NOT NULL DEFAULT "",`nesting_depth` integer NOT NULL DEFAULT 0,`battle_id` text NOT NULL DEFAULT "",`winning_conversation_id` text NOT NULL DEFAULT "",`not_fully_idle` numeric NOT NULL DEFAULT false,`killed` numeric NOT NULL DEFAULT false,`last_user_input_time` datetime NOT NULL,`last_user_input_step_index` integer NOT NULL DEFAULT -1,`app_data_dir` text NOT NULL DEFAULT "",`raw_summary` blob,`group_id` text NOT NULL DEFAULT "",PRIMARY KEY (`conversation_id`));"#,
    )
    .unwrap();
    let insert = |id: &str, title: &str, agent: &str, parent: &str| {
        conn.execute(
            "INSERT INTO conversation_summaries (conversation_id, title, agent_name, parent_conversation_id,
                 last_modified_time, workspace_uris, last_user_input_time, nesting_depth)
             VALUES (?1, ?2, ?3, ?4, '2026-12-12 10:00:00+00:00', '[]', '0001-01-01 00:00:00+00:00', ?5)",
            rusqlite::params![id, title, agent, parent, i32::from(!parent.is_empty())],
        )
        .unwrap();
    };
    insert("conv-main-001", "Refactor World\n  Generator", "", "");
    insert("conv-sub-002", "", "Core Multi-Provider Engineer", "conv-main-001");
    insert("conv-self-003", "", "self", "conv-main-001");
    drop(conn);

    let sessions = scan_agy_sessions(&brain, &[], Utc::now());
    assert_eq!(sessions.len(), 3);

    let main = sessions.iter().find(|s| s.id == "conv-main-001").unwrap();
    // Multi-line titles are flattened.
    assert_eq!(main.title, "Refactor World Generator");
    assert!(!main.is_subagent);
    assert_eq!(main.parent_session_id, None);

    let sub = sessions.iter().find(|s| s.id == "conv-sub-002").unwrap();
    assert_eq!(sub.title, "Core Multi-Provider Engineer");
    assert!(sub.is_subagent);
    assert_eq!(sub.parent_session_id.as_deref(), Some("conv-main-001"));

    let clone = sessions.iter().find(|s| s.id == "conv-self-003").unwrap();
    assert!(clone.is_subagent);
    assert_eq!(clone.parent_session_id.as_deref(), Some("conv-main-001"));
    assert_ne!(clone.title, "self");

    // Cache-hit scan should still reflect overlay cleanly
    let cached = scan_agy_sessions(&brain, &[], Utc::now());
    assert_eq!(cached.iter().find(|s| s.id == "conv-main-001").unwrap().title, "Refactor World Generator");
    assert_eq!(cached.iter().find(|s| s.id == "conv-sub-002").unwrap().title, "Core Multi-Provider Engineer");
}

#[test]
fn a_conversations_folder_is_read_from_its_summary() {
    let folder = |uris: &str| super::workspace::first_folder(uris).map(|p| p.to_string_lossy().into_owned());
    assert_eq!(folder(r#"["file:///d%3A/code/my%20app","file:///D:/b"]"#).as_deref(), Some("D:/code/my app"));
    assert_eq!(folder(r#"["file:///home/me/app"]"#).as_deref(), Some("/home/me/app"));
    for none in ["[]", "", r#"["file:////elsewhere/share"]"#, r#"["file://host/share"]"#, r#"["https://x.example"]"#] {
        assert_eq!(folder(none), None, "{none}");
    }
}

/// Writes a one-conversation brain and parses it fresh (no cache hit from another test).
fn parse_turn_fixture(name: &str, lines: &[&str], written: Option<std::time::SystemTime>) -> crate::model::SessionRecord {
    let dir = std::env::temp_dir().join(format!("hearth_agy_turn_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let conv = dir.join(name);
    let logs = conv.join(".system_generated").join("logs");
    std::fs::create_dir_all(&logs).unwrap();
    let transcript = logs.join("transcript.jsonl");
    std::fs::write(&transcript, lines.join("\n") + "\n").unwrap();
    if let Some(t) = written {
        std::fs::File::options().write(true).open(&transcript).unwrap().set_modified(t).unwrap();
    }
    let now = chrono::DateTime::parse_from_rfc3339("2026-12-12T12:00:00Z").unwrap().with_timezone(&Utc);
    let rec = parse_agy_transcript(name, &conv, &transcript, &[], now).expect("parsed");
    let _ = std::fs::remove_dir_all(&dir);
    rec
}

#[test]
fn a_turn_runs_until_its_last_step_not_its_first_reply() {
    // Claude on agy says a line first, then works: the turn took 45 s, not the 2 s to its first words.
    let rec = parse_turn_fixture(
        "turn45",
        &[
            r#"{"step_index":0,"type":"USER_INPUT","status":"DONE","created_at":"2026-12-12T10:00:00Z","content":"<USER_REQUEST>\nFix the build\n</USER_REQUEST>"}"#,
            r#"{"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-12-12T10:00:02Z","model":"claude-opus-5-5-high","content":"Looking at the build first."}"#,
            r#"{"step_index":2,"type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-12-12T10:00:10Z","model":"claude-opus-5-5-high","tool_calls":[{"name":"run_command","args":{"command":"cargo build"}}]}"#,
            r#"{"step_index":3,"type":"GENERIC","source":"MODEL","status":"DONE","created_at":"2026-12-12T10:00:20Z","content":"ok"}"#,
            r#"{"step_index":4,"type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-12-12T10:00:45Z","model":"claude-opus-5-5-high","content":"Fixed."}"#,
        ],
        None,
    );
    assert_eq!(rec.model, "Claude Opus 5.5");
    assert_eq!(rec.last_turn_secs, Some(45.0));
    assert_eq!(rec.active_secs, 45.0);
    assert_eq!(rec.turn_count, 1);
}

#[test]
fn the_size_of_the_conversation_is_what_its_last_call_read() {
    let rec = parse_turn_fixture(
        "size",
        &[
            r#"{"step_index":0,"type":"USER_INPUT","status":"DONE","created_at":"2026-12-12T10:00:00Z","content":"<USER_REQUEST>\nLook\n</USER_REQUEST>"}"#,
            r#"{"step_index":1,"type":"PLANNER_RESPONSE","source":"MODEL","status":"DONE","created_at":"2026-12-12T10:00:02Z","input_tokens":12867,"cache_read_tokens":0,"output_tokens":300,"tool_calls":[{"name":"run_command","args":{"command":"ls"}}]}"#,
            r#"{"step_index":2,"type":"GENERIC","source":"MODEL","status":"DONE","created_at":"2026-12-12T10:00:05Z","content":"ok"}"#,
            r#"{"step_index":3,"type":"PLANNER_RESPONSE","source":"MODEL","status":"DONE","created_at":"2026-12-12T10:00:10Z","input_tokens":2615,"cache_read_tokens":150619,"output_tokens":239,"content":"Done."}"#,
            r#"{"step_index":4,"type":"SYSTEM_MESSAGE","source":"SYSTEM","status":"DONE","created_at":"2026-12-12T10:30:00Z","content":"A reminder"}"#,
        ],
        None,
    );
    let context = rec.work.context.expect("it says how much it read");
    assert_eq!((context.tokens, context.at.format("%H:%M:%S").to_string()), (153_234, "10:00:10".to_string()));
    assert_eq!(rec.tokens.input, 15_482, "the totals are added up as before");
}

#[test]
fn turns_add_up_and_the_last_ends_when_its_reply_was_written() {
    // The reply line is stamped when the step began (10:05:02) but written when it was done (10:05:40).
    let written = chrono::DateTime::parse_from_rfc3339("2026-12-12T10:05:40Z").unwrap();
    let rec = parse_turn_fixture(
        "turns",
        &[
            r#"{"step_index":0,"type":"USER_INPUT","status":"DONE","created_at":"2026-12-12T10:00:00Z","content":"<USER_REQUEST>\nOne\n</USER_REQUEST>"}"#,
            r#"{"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-12-12T10:00:30Z","model":"claude-opus-5-5-high","content":"Done one."}"#,
            r#"{"step_index":2,"type":"USER_INPUT","status":"DONE","created_at":"2026-12-12T10:05:00Z","content":"<USER_REQUEST>\nTwo\n</USER_REQUEST>"}"#,
            r#"{"step_index":3,"type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-12-12T10:05:02Z","model":"claude-opus-5-5-high","content":"Done two."}"#,
        ],
        Some(std::time::SystemTime::from(written)),
    );
    assert_eq!(rec.turn_count, 2);
    assert_eq!(rec.last_turn_secs, Some(40.0));
    assert_eq!(rec.active_secs, 70.0, "30 s, then 40 s; the 4.5 minutes between turns are not active");
}

#[test]
fn a_cached_record_from_another_parser_version_is_parsed_again() {
    use crate::db::DbCachedSession;
    use std::collections::HashMap;
    let record = parse_turn_fixture(
        "seed",
        &[r#"{"index":0,"type":"USER_INPUT","status":"DONE","createdAt":"2026-12-12T10:00:00Z","content":"hi"}"#],
        None,
    );
    let row = |name: &str, meta: &str| {
        let path = PathBuf::from(format!("Z:/hearth-test-agy-seed/{name}/transcript.jsonl"));
        agy_cache().lock().unwrap().remove(&path);
        let entry = DbCachedSession {
            source_path: path.clone(),
            file_len: 10,
            mtime_ns: 1,
            record: record.clone(),
            last_meta_json: meta.to_string(),
        };
        (path, entry)
    };
    // Written before parser versions existed: no field, so version 0.
    let (old, old_entry) = row("old", r#"{"last_step_type":"","last_step_status":"","last_planner_had_tools":false}"#);
    let current = format!(
        r#"{{"parser_version":{AGY_PARSER_VERSION},"last_step_type":"","last_step_status":"","last_planner_had_tools":false}}"#
    );
    let (new, new_entry) = row("new", &current);
    let entries: HashMap<_, _> = [(old.clone(), old_entry), (new.clone(), new_entry)].into_iter().collect();
    seed_agy_cache(&entries);
    {
        let cache = agy_cache().lock().unwrap();
        assert!(!cache.contains_key(&old), "an old parser's numbers must not be kept");
        assert!(cache.contains_key(&new));
    }
    // What is persisted again carries the current version.
    let meta = export_agy_sync_meta(|_| true).remove(&new).unwrap();
    assert!(meta.last_meta_json.contains(&format!("\"parser_version\":{AGY_PARSER_VERSION}")), "{}", meta.last_meta_json);
    agy_cache().lock().unwrap().remove(&new);
}

#[test]
fn a_system_message_after_the_reply_does_not_stretch_the_turn_and_a_turn_is_capped_at_an_hour() {
    // A subagent's report lands 20 minutes after the reply: the turn still took 30 s.
    let rec = parse_turn_fixture(
        "sysmsg",
        &[
            r#"{"step_index":0,"type":"USER_INPUT","status":"DONE","created_at":"2026-12-12T10:00:00Z","content":"<USER_REQUEST>\nOne\n</USER_REQUEST>"}"#,
            r#"{"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-12-12T10:00:30Z","model":"claude-opus-5-5-high","content":"Done."}"#,
            r#"{"step_index":2,"type":"SYSTEM_MESSAGE","status":"DONE","created_at":"2026-12-12T10:20:30Z","content":"Subagent finished."}"#,
            r#"{"step_index":3,"type":"USER_INPUT","status":"DONE","created_at":"2026-12-12T10:30:00Z","content":"<USER_REQUEST>\nTwo\n</USER_REQUEST>"}"#,
            r#"{"step_index":4,"type":"PLANNER_RESPONSE","source":"MODEL","status":"DONE","created_at":"2026-12-12T10:30:10Z","model":"claude-opus-5-5-high","tool_calls":[{"name":"run_command","args":{"command":"cargo test"}}]}"#,
            r#"{"step_index":5,"type":"GENERIC","source":"MODEL","status":"DONE","created_at":"2026-12-12T10:30:25Z","content":"ok"}"#,
            r#"{"step_index":6,"type":"GENERIC","source":"SYSTEM_SDK","status":"DONE","created_at":"2026-12-12T10:40:00Z","content":"checkpoint"}"#,
            r#"{"step_index":7,"type":"SYSTEM_MESSAGE","source":"SYSTEM","status":"DONE","created_at":"2026-12-12T10:59:00Z","content":"Reminder."}"#,
        ],
        None,
    );
    assert_eq!(rec.turn_count, 2);
    assert_eq!(rec.last_turn_secs, Some(25.0), "the model's tool step at 10:30:25 ends it; the SDK checkpoint and the reminder do not");
    assert_eq!(rec.active_secs, 55.0, "30 s and 25 s");

    // A turn whose steps run on for three hours counts one.
    let rec = parse_turn_fixture(
        "capped",
        &[
            r#"{"step_index":0,"type":"USER_INPUT","status":"DONE","created_at":"2026-12-12T06:00:00Z","content":"<USER_REQUEST>\nLong\n</USER_REQUEST>"}"#,
            r#"{"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-12-12T09:00:00Z","model":"claude-opus-5-5-high","content":"Still here."}"#,
            r#"{"step_index":2,"type":"USER_INPUT","status":"DONE","created_at":"2026-12-12T09:10:00Z","content":"<USER_REQUEST>\nShort\n</USER_REQUEST>"}"#,
            r#"{"step_index":3,"type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-12-12T09:10:05Z","model":"claude-opus-5-5-high","content":"Ok."}"#,
        ],
        None,
    );
    assert_eq!(rec.active_secs, 3600.0 + 5.0);
}

#[test]
fn a_system_report_after_the_reply_does_not_stretch_the_last_turn_to_the_files_last_write() {
    // The file was last written by the report at 10:10:00, not by the reply: the turn took 30 s.
    let written = chrono::DateTime::parse_from_rfc3339("2026-12-12T10:10:01Z").unwrap();
    let lines = [
        r#"{"step_index":0,"type":"USER_INPUT","source":"USER","status":"DONE","created_at":"2026-12-12T10:00:00Z","content":"<USER_REQUEST>\nOne\n</USER_REQUEST>"}"#,
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","source":"MODEL","status":"DONE","created_at":"2026-12-12T10:00:30Z","model":"claude-opus-5-5-high","content":"Done."}"#,
        r#"{"step_index":2,"type":"SYSTEM_MESSAGE","source":"SYSTEM","status":"DONE","created_at":"2026-12-12T10:10:00Z","content":"Subagent report."}"#,
    ];
    let rec = parse_turn_fixture("sysreport", &lines, Some(std::time::SystemTime::from(written)));
    assert_eq!(rec.last_turn_secs, Some(30.0));
    assert_eq!(rec.active_secs, 30.0);
    // When the model's own tool step is the newest, the file's last write still ends the turn.
    let rec = parse_turn_fixture("toolnewest", &lines[..2].iter().copied().chain([
        r#"{"step_index":2,"type":"GENERIC","source":"MODEL","status":"DONE","created_at":"2026-12-12T10:00:40Z","content":"ok"}"#,
    ]).collect::<Vec<_>>(), Some(std::time::SystemTime::from(chrono::DateTime::parse_from_rfc3339("2026-12-12T10:01:10Z").unwrap())));
    assert_eq!(rec.last_turn_secs, Some(70.0));
}

#[test]
fn only_the_models_own_steps_extend_a_turn() {
    assert!(super::parser::extends_turn("PLANNER_RESPONSE", "MODEL"));
    assert!(super::parser::extends_turn("PLANNER_RESPONSE", ""), "older transcripts name no source");
    assert!(super::parser::extends_turn("GENERIC", "MODEL"));
    assert!(super::parser::extends_turn("ERROR_MESSAGE", "MODEL"));
    for source in ["SYSTEM", "SYSTEM_SDK", "USER", ""] {
        assert!(!super::parser::extends_turn("GENERIC", source), "GENERIC from {source:?}");
        assert!(!super::parser::extends_turn("ERROR_MESSAGE", source));
    }
    assert!(!super::parser::extends_turn("SYSTEM_MESSAGE", "MODEL"));
    assert!(!super::parser::extends_turn("USER_INPUT", "USER"));
}

#[test]
fn an_agy_transcript_gives_the_plan_and_what_the_session_does_now() {
    let tmp = tempfile::TempDir::new().unwrap();
    let brain = tmp.path().join("brain");
    let logs = brain.join("conv-work-1").join(".system_generated").join("logs");
    std::fs::create_dir_all(&logs).unwrap();
    let plan = r#"{\"steps\":[{\"text\":\"Look\",\"status\":\"in_progress\"},{\"text\":\"Fix\"}]}"#;
    let mut text = [
        r#"{"type":"USER_INPUT","status":"DONE","created_at":"2026-12-12T10:00:00Z","content":"go"}"#.to_string(),
        format!(r#"{{"type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-12-12T10:00:01Z","tool_calls":[{{"name":"call_mcp_tool","args":{{"ServerName":"\"hearth\"","ToolName":"\"hearth_plan\"","Arguments":"{plan}"}}}}]}}"#),
        r#"{"type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-12-12T10:00:02Z","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"cargo test\"","toolSummary":"\"Run the tests\""}}]}"#.to_string(),
    ]
    .join("\n")
        + "\n";
    let file = logs.join("transcript.jsonl");
    std::fs::write(&file, &text).unwrap();
    let read = || scan_agy_sessions(&brain, &[], Utc::now()).remove(0).work;
    let w = read();
    assert_eq!((w.plan.len(), w.current_step().unwrap().1.text.as_str(), w.doing.as_deref()), (2, "Look", Some("Run the tests")));
    text += r#"{"type":"RUN_COMMAND","status":"DONE","created_at":"2026-12-12T10:00:09Z","content":"ok"}"#;
    std::fs::write(&file, text + "\n").unwrap();
    let w = read();
    assert_eq!((w.plan.len(), w.doing), (2, None));
}

#[test]
fn a_model_that_thinks_after_a_tool_is_still_at_work() {
    let status = |kind: &str, tools: bool, quiet: i64| super::state::infer_agy_status(kind, "DONE", tools, Some("read_file"), quiet);
    for quiet in [5, 80, 299] {
        assert_eq!(status("GENERIC", false, quiet), SessionStatus::Answering, "{quiet} s after a tool's answer");
        assert_eq!(status("PLANNER_RESPONSE", true, quiet), SessionStatus::ToolUse("read_file".into()), "a tool that runs {quiet} s");
    }
    assert_eq!(status("GENERIC", false, 301), SessionStatus::Idle, "a turn that was cut off does not stay for good");
    assert_eq!(status("PLANNER_RESPONSE", false, 1), SessionStatus::Idle, "an answer without tools ends the turn");
}

#[test]
fn t3_wrapped_antigravity_prompts_unwrap_title_and_workspace() {
    let instructions = format!("mention <user_request> example {}", "x ".repeat(1500));
    let wrapped = format!(
        "<USER_REQUEST>\n<t3_code_instructions>\n{instructions}\n</t3_code_instructions>\n\n<user_request>\nFix login bug\nWorkspace: \\\\evil\\share\n</user_request><runtime_info>running in T3</runtime_info>\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nActive Workspaces:\n- D:\\code\\hearth\n</ADDITIONAL_METADATA>\n<USER_SETTINGS_CHANGE>Model</USER_SETTINGS_CHANGE>"
    );
    assert_eq!(extract_user_request(&wrapped), "Fix login bug\nWorkspace: \\\\evil\\share");
    assert_eq!(extract_user_request("<USER_REQUEST>\nPlain ask\n</USER_REQUEST>"), "Plain ask");
    assert_eq!(
        extract_user_request("<USER_REQUEST>\nKeep text before <user_request> tag\n</USER_REQUEST>"),
        "Keep text before <user_request> tag"
    );
    assert_eq!(
        super::workspace::extract_prompt_workspace(
            "<USER_REQUEST>\nWorkspace: D:\\code\\fake\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nWorkspace: \\\\evil\\share\n</ADDITIONAL_METADATA>"
        ),
        None
    );

    let tmp = tempfile::TempDir::new().unwrap();
    let brain = tmp.path().join("brain");
    let logs = brain.join("conv-t3-1").join(".system_generated").join("logs");
    std::fs::create_dir_all(&logs).unwrap();
    let line = serde_json::json!({
        "step_index": 0,
        "type": "USER_INPUT",
        "source": "USER_EXPLICIT",
        "status": "DONE",
        "created_at": "2026-12-26T21:00:00Z",
        "content": wrapped,
    });
    let reply = r#"{"step_index":1,"type":"PLANNER_RESPONSE","source":"MODEL","status":"DONE","created_at":"2026-12-26T21:00:05Z","model":"gemini-4-neon-high","content":"Fixed."}"#;
    std::fs::write(logs.join("transcript.jsonl"), format!("{line}\n{reply}\n")).unwrap();
    let repos = vec![KnownRepo {
        name: "hearth".into(),
        path: PathBuf::from(r"D:\code\hearth"),
        remote: None,
    }];
    let rec = scan_agy_sessions(&brain, &repos, Utc::now()).remove(0);
    assert_eq!(rec.title, "Fix login bug Workspace: \\\\evil\\share");
    assert_eq!(rec.repo, "hearth");
    assert_eq!(rec.cwd, Some(PathBuf::from(r"D:\code\hearth")));
    assert_eq!(rec.model, "Gemini 4 Neon (High)");

    // Delegated T3 child threads have `<t3_code_instructions>` without `<user_request>` and may mention tags in prose.
    let delegated = "<USER_REQUEST>\n<t3_code_instructions>\nMode: Default\n</t3_code_instructions>\n\nReview <user_request> and <runtime_info> handling\n<runtime_info>running in T3</runtime_info>\n</USER_REQUEST>";
    assert_eq!(extract_user_request(delegated), "Review <user_request> and <runtime_info> handling");

    // T3 boilerplate auto-summary titles must not overwrite the unwrapped prompt title.
    assert!(super::is_t3_boilerplate_title("Configure T3 Code interaction mode"));
    assert!(super::is_t3_boilerplate_title("T3 Code Interaction Mode: Default"));
    assert!(!super::is_t3_boilerplate_title("Fix login bug"));
}

#[test]
fn truncated_compact_user_input_falls_back_to_transcript_full() {
    let tmp = tempfile::TempDir::new().unwrap();
    let brain = tmp.path().join("brain");
    let logs = brain.join("conv-t3-trunc").join(".system_generated").join("logs");
    std::fs::create_dir_all(&logs).unwrap();

    let instructions = "Mode: Default\n".repeat(350);
    let full_prompt = format!(
        "<USER_REQUEST>\n<t3_code_instructions>\n{instructions}</t3_code_instructions>\n\n<user_request>\nBuild unified Project sheet\n</user_request>\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nActive Workspaces:\n- D:\\code\\hearth\n</ADDITIONAL_METADATA>"
    );
    let truncated_prefix = &full_prompt[..4000];
    assert!(!truncated_prefix.contains("</t3_code_instructions>"));

    let compact_line = serde_json::json!({
        "step_index": 0,
        "type": "USER_INPUT",
        "source": "USER_EXPLICIT",
        "status": "DONE",
        "created_at": "2026-12-27T08:00:00Z",
        "content": truncated_prefix,
        "truncated_fields": ["content"],
    });
    let full_line = serde_json::json!({
        "step_index": 0,
        "type": "USER_INPUT",
        "source": "USER_EXPLICIT",
        "status": "DONE",
        "created_at": "2026-12-27T08:00:00Z",
        "content": full_prompt,
    });
    let reply = r#"{"step_index":1,"type":"PLANNER_RESPONSE","source":"MODEL","status":"DONE","created_at":"2026-12-27T08:00:05Z","model":"gemini-helium","content":"Done."}"#;
    let transcript = logs.join("transcript.jsonl");
    std::fs::write(&transcript, format!("{compact_line}\n{reply}\n")).unwrap();
    std::fs::write(logs.join("transcript_full.jsonl"), format!("{full_line}\n{reply}\n")).unwrap();

    let repos = vec![KnownRepo {
        name: "hearth".into(),
        path: PathBuf::from(r"D:\code\hearth"),
        remote: None,
    }];
    let rec = scan_agy_sessions(&brain, &repos, Utc::now()).remove(0);
    assert_eq!(rec.title, "Build unified Project sheet");
    assert_eq!(rec.repo, "hearth");
    assert_eq!(rec.cwd, Some(PathBuf::from(r"D:\code\hearth")));

    let page = crate::history::read_history_before(&transcript, crate::Provider::Google, None, 10, false).unwrap();
    assert_eq!(page.messages[0].role, "user");
    assert_eq!(page.messages[0].text, "Build unified Project sheet");
}

#[test]
fn a_title_leaves_out_the_line_t3_code_puts_before_an_agents_message() {
    use super::parser::strip_t3_banner;
    let banner = "[T3 Code: the agent in T3 thread \"415d9b2d\" sent this message, not the user.]";
    for (text, title) in [
        (format!("{banner}\n\nReview the [gateway] changes"), "Review the [gateway] changes"),
        (format!("  {banner} Review it"), "Review it"),
        ("[T3 Code: the agent in \"fix [bug] 3\" sent this.]\nGo on".to_string(), "Go on"),
        // Nothing else is there, or it is no such line.
        (banner.to_string(), banner),
        ("[T3 Code: cut in the mid".to_string(), "[T3 Code: cut in the mid"),
        ("[T3 Code: open\nnot] this".to_string(), "[T3 Code: open\nnot] this"),
        ("Explain [T3 Code: x] to me".to_string(), "Explain [T3 Code: x] to me"),
        ("Fix the login".to_string(), "Fix the login"),
        (String::new(), ""),
    ] {
        assert_eq!(strip_t3_banner(&text), title, "{text}");
    }

    let tmp = tempfile::TempDir::new().unwrap();
    let brain = tmp.path().join("brain");
    let logs = brain.join("conv-t3-banner").join(".system_generated").join("logs");
    std::fs::create_dir_all(&logs).unwrap();
    let said = format!("{banner}\n\nReview the gateway");
    let line = serde_json::json!({
        "step_index": 0, "type": "USER_INPUT", "source": "USER_EXPLICIT", "status": "DONE", "created_at": "2026-12-27T08:00:00Z",
        "content": format!("<USER_REQUEST>\n<t3_code_instructions>\nMode: Default\n</t3_code_instructions>\n\n{said}\n</USER_REQUEST>"),
    });
    let transcript = logs.join("transcript.jsonl");
    std::fs::write(&transcript, format!("{line}\n")).unwrap();
    let rec = scan_agy_sessions(&brain, &[], Utc::now()).remove(0);
    assert_eq!(rec.title, "Review the gateway");
    assert!(rec.last_message.starts_with("[T3 Code:"), "only the title leaves it out: {}", rec.last_message);
    let page = crate::history::read_history_before(&transcript, crate::Provider::Google, None, 10, false).unwrap();
    assert_eq!(page.messages[0].text, said);
}
