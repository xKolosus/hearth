use super::*;
use crate::model::{SessionStatus, TokenUsage};
use chrono::{DateTime, Duration, Utc};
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
        work: Default::default(),
        archived: false,
        pinned: false,
        notes: String::new(),
        parent_session_id: None,
        custom_title: None,
        live: None,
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

#[test]
fn title_event_priority_custom_over_agent_over_summary_over_prompt() {
    let tmp = TempDir::new().unwrap();
    let now = Utc::now();

    // 1. Only user prompt
    let p1 = tmp.path().join("title-1.jsonl");
    std::fs::write(
        &p1,
        r#"{"type":"user","sessionId":"t-1","timestamp":"2026-12-12T10:00:00Z","message":{"role":"user","content":"First user prompt"}}"#,
    )
    .unwrap();
    let r1 = parse_claude_jsonl("t-1", &p1, None, &[], now).unwrap();
    assert_eq!(r1.title, "First user prompt");

    // 2. Summary overrides user prompt
    let p2 = tmp.path().join("title-2.jsonl");
    std::fs::write(
        &p2,
        concat!(
            r#"{"type":"user","sessionId":"t-2","timestamp":"2026-12-12T10:00:00Z","message":{"role":"user","content":"First user prompt"}}"#,
            "\n",
            r#"{"type":"summary","summary":"Summary Title"}"#,
            "\n"
        ),
    )
    .unwrap();
    let r2 = parse_claude_jsonl("t-2", &p2, None, &[], now).unwrap();
    assert_eq!(r2.title, "Summary Title");

    // 3. agent-name overrides summary even if summary appears later
    let p3 = tmp.path().join("title-3.jsonl");
    std::fs::write(
        &p3,
        concat!(
            r#"{"type":"user","sessionId":"t-3","timestamp":"2026-12-12T10:00:00Z","message":{"role":"user","content":"First user prompt"}}"#,
            "\n",
            r#"{"type":"agent-name","agentName":"Agent Role Title"}"#,
            "\n",
            r#"{"type":"summary","summary":"Summary Title"}"#,
            "\n"
        ),
    )
    .unwrap();
    let r3 = parse_claude_jsonl("t-3", &p3, None, &[], now).unwrap();
    assert_eq!(r3.title, "Agent Role Title");

    // 4. custom-title overrides agent-name and summary even when followed by lower-priority events
    let p4 = tmp.path().join("title-4.jsonl");
    std::fs::write(
        &p4,
        concat!(
            r#"{"type":"user","sessionId":"t-4","timestamp":"2026-12-12T10:00:00Z","message":{"role":"user","content":"First user prompt"}}"#,
            "\n",
            r#"{"type":"custom-title","customTitle":"Hearth: Anvil queue, serve, mailbox, tray"}"#,
            "\n",
            r#"{"type":"agent-name","agentName":"Agent Role Title"}"#,
            "\n",
            r#"{"type":"summary","summary":"Summary Title"}"#,
            "\n"
        ),
    )
    .unwrap();
    let r4 = parse_claude_jsonl("t-4", &p4, None, &[], now).unwrap();
    assert_eq!(r4.title, "Hearth: Anvil queue, serve, mailbox, tray");

    // 5. Incremental append of a lower-priority summary keeps custom-title intact
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new().append(true).open(&p4).unwrap();
    writeln!(f, r#"{{"type":"summary","summary":"Later Auto Summary"}}"#).unwrap();
    drop(f);
    let r4_inc = parse_claude_jsonl("t-4", &p4, None, &[], now).unwrap();
    assert_eq!(r4_inc.title, "Hearth: Anvil queue, serve, mailbox, tray");

    // 6. Later custom-title replaces earlier custom-title
    let mut f = std::fs::OpenOptions::new().append(true).open(&p4).unwrap();
    writeln!(f, r#"{{"type":"custom-title","customTitle":"Updated Custom Title"}}"#).unwrap();
    drop(f);
    let r4_upd = parse_claude_jsonl("t-4", &p4, None, &[], now).unwrap();
    assert_eq!(r4_upd.title, "Updated Custom Title");
}

#[test]
fn a_session_has_the_title_claude_gave_it_and_never_a_task_report() {
    let tmp = TempDir::new().unwrap();
    let user = |text: &str| {
        serde_json::json!({"type": "user", "sessionId": "t-5", "timestamp": "2026-12-12T10:00:00Z", "message": {"role": "user", "content": text}}).to_string()
    };
    let title = |name: &str, lines: &[String]| {
        let path = tmp.path().join(name);
        std::fs::write(&path, lines.join("\n") + "\n").unwrap();
        parse_claude_jsonl("t-5", &path, None, &[], Utc::now()).unwrap().title
    };
    let report = user("<task-notification>\n<task-id>b1</task-id>\n<status>completed</status>\n</task-notification>");
    let summary = user("This session is being continued from a previous conversation that ran out of context.");
    let prompt = user("Read and follow the brief at D:\\notes\\brief.md");
    let own = r#"{"type":"ai-title","aiTitle":"Product research brief"}"#.to_string();
    let given = r#"{"type":"custom-title","customTitle":"Research"}"#.to_string();
    assert_eq!(title("a.jsonl", &[report.clone(), summary, prompt.clone()]), "Read and follow the brief at D:\\notes\\brief.md");
    assert_eq!(title("b.jsonl", &[prompt.clone(), own.clone(), report]), "Product research brief");
    assert_eq!(title("c.jsonl", &[given, prompt, own]), "Research", "a name somebody gave it stays");
}

#[test]
fn cold_start_reparses_rows_saved_before_title_events_were_tracked() {
    use crate::db::{system_time_to_ns, DbCachedSession};
    let tmp = TempDir::new().unwrap();
    let now = Utc::now();
    let content = concat!(
        r#"{"type":"user","sessionId":"seed-1","timestamp":"2026-12-12T10:00:00Z","message":{"role":"user","content":"First user prompt"}}"#,
        "\n",
        r#"{"type":"custom-title","customTitle":"Named By User"}"#,
        "\n"
    );
    let old_row = tmp.path().join("seed-old.jsonl");
    let new_row = tmp.path().join("seed-new.jsonl");
    std::fs::write(&old_row, content).unwrap();
    std::fs::write(&new_row, content).unwrap();

    // A row as an older build persisted it: the prompt as title, no title events, no version.
    let row = |path: &std::path::Path, meta_json: &str| {
        let mut record = parse_claude_jsonl("seed-1", path, None, &[], now).unwrap();
        record.title = "First user prompt".into();
        claude_cache().lock().unwrap().remove(path);
        let fs_meta = std::fs::metadata(path).unwrap();
        let entry = DbCachedSession {
            source_path: path.to_path_buf(),
            file_len: fs_meta.len(),
            mtime_ns: system_time_to_ns(fs_meta.modified().unwrap()),
            record,
            last_meta_json: meta_json.to_string(),
        };
        (path.to_path_buf(), entry)
    };
    let legacy = r#"{"last_entry_type":"user","last_stop_reason":null,"last_tool_name":null,"open_turn_start":null}"#;
    let unread = r#"{"last_entry_type":"user","last_stop_reason":null,"last_tool_name":null,"open_turn_start":null,"title_events_v":1}"#;
    let current = r#"{"last_entry_type":"user","last_stop_reason":null,"last_tool_name":null,"open_turn_start":null,"title_events_v":1,"own_title_read":true,"stopped_turns_timed":true}"#;
    let unread_row = tmp.path().join("seed-unread.jsonl");
    std::fs::write(&unread_row, content).unwrap();
    let entries: HashMap<_, _> = [row(&old_row, legacy), row(&unread_row, unread), row(&new_row, current)].into_iter().collect();
    seed_claude_cache(&entries);

    {
        let cache = claude_cache().lock().unwrap();
        assert!(!cache.contains_key(&old_row), "a legacy row must not be trusted");
        assert!(!cache.contains_key(&unread_row), "Claude's own title was never looked for");
        assert!(cache.contains_key(&new_row));
    }
    let reparsed = parse_claude_jsonl("seed-1", &old_row, None, &[], now).unwrap();
    assert_eq!(reparsed.title, "Named By User");
    // A current row is trusted as saved (zero reads), so its stored title stands.
    let trusted = parse_claude_jsonl("seed-1", &new_row, None, &[], now).unwrap();
    assert_eq!(trusted.title, "First user prompt");

    // What is exported for the next cold start carries the version.
    let exported = export_claude_sync_meta(|_| true);
    assert!(exported[&old_row].last_meta_json.contains("\"title_events_v\":1"));
}

#[test]
fn of_two_transcripts_with_one_id_the_newest_is_the_session() {
    let tmp = TempDir::new().unwrap();
    let id = "4bef60c1-ff97-5158-ad16-d101579d3c79";
    // The folder read last must not win: the newest file does, whichever folder it is in.
    for (newest, oldest) in [("D--code-a", "D--code-b"), ("D--code-d", "D--code-c")] {
        let root = tmp.path().join(newest);
        for (folder, said, age) in [(newest, "the newest", 0), (oldest, "the oldest", 3)] {
            let dir = root.join(folder);
            std::fs::create_dir_all(&dir).unwrap();
            let file = dir.join(format!("{id}.jsonl"));
            let line = format!(r#"{{"type":"user","sessionId":"{id}","timestamp":"2026-12-2{}T10:00:00Z","message":{{"role":"user","content":"{said}"}}}}"#, 4 - age);
            std::fs::write(&file, line).unwrap();
            let at = std::time::SystemTime::now() - std::time::Duration::from_secs(age * 86_400);
            std::fs::File::options().write(true).open(&file).unwrap().set_modified(at).unwrap();
        }
        let sessions = scan_claude_sessions(&root, &[], Utc::now());
        assert_eq!(sessions.iter().map(|s| s.title.as_str()).collect::<Vec<_>>(), ["the newest"]);
    }
}

#[test]
fn finds_subagents_in_the_session_folder_layout() {
    let tmp = TempDir::new().unwrap();
    let now = Utc::now();
    let parent_id = "39ed8f4d-6f11-4417-bf89-b6d959225055";
    let proj = tmp.path().join("D--code-hearth");
    let sub_dir = proj.join(parent_id).join("subagents");
    std::fs::create_dir_all(&sub_dir).unwrap();
    std::fs::write(
        proj.join(format!("{parent_id}.jsonl")),
        format!(
            r#"{{"type":"user","sessionId":"{parent_id}","timestamp":"2026-12-12T10:00:00Z","message":{{"role":"user","content":"Parent prompt"}}}}"#
        ),
    )
    .unwrap();
    std::fs::write(
        sub_dir.join("agent-a0001.jsonl"),
        format!(
            r#"{{"type":"user","isSidechain":true,"agentId":"a0001","sessionId":"{parent_id}","timestamp":"{}","message":{{"role":"user","content":"You are fixing review findings"}}}}"#,
            now.to_rfc3339()
        ),
    )
    .unwrap();
    std::fs::write(
        sub_dir.join("agent-a0001.meta.json"),
        r#"{"agentType":"general-purpose","description":"Review fixes   C7\nC8","toolUseId":"toolu_x","spawnDepth":1,"model":"opus","finished":true}"#,
    )
    .unwrap();
    std::fs::write(sub_dir.join("agent-a0001.prefix.json"), "{}").unwrap();
    // A folder that is not a session id is not searched.
    std::fs::create_dir_all(proj.join("memory").join("subagents")).unwrap();
    std::fs::write(
        proj.join("memory").join("subagents").join("agent-zzz.jsonl"),
        r#"{"type":"user","sessionId":"x","timestamp":"2026-12-12T10:00:00Z","message":{"role":"user","content":"no"}}"#,
    )
    .unwrap();

    let sessions = scan_claude_sessions(tmp.path(), &[], now);
    assert_eq!(sessions.len(), 2, "{:?}", sessions.iter().map(|s| &s.id).collect::<Vec<_>>());
    let parent = sessions.iter().find(|s| s.id == parent_id).unwrap();
    assert!(!parent.is_subagent);
    assert_eq!(parent.parent_session_id, None);

    let sub = sessions.iter().find(|s| s.id == "agent-a0001").unwrap();
    assert!(sub.is_subagent);
    assert_eq!(sub.parent_session_id.as_deref(), Some(parent_id));
    assert_eq!(sub.title, "Review fixes C7 C8");
    // Its last line is a fresh user turn, which reads as live, but meta.json says it finished.
    assert_eq!(sub.status, SessionStatus::Idle);
    assert_eq!(sub.repo, parent.repo);
}

#[test]
fn a_subagent_that_handed_back_shows_its_report_not_the_handback_tool() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("agent-a0002.jsonl");
    let content = concat!(
        r#"{"type":"user","sessionId":"p","timestamp":"2026-12-12T10:00:00Z","message":{"role":"user","content":"Remove the fake keygen"}}"#,
        "\n",
        r#"{"type":"assistant","sessionId":"p","timestamp":"2026-12-12T10:05:00Z","message":{"role":"assistant","content":[{"type":"tool_use","name":"SubagentHandback","input":{"message":"  Removed it; 9 files, tests green.  "}}],"usage":{"input_tokens":10,"output_tokens":5}}}"#,
        "\n"
    );
    std::fs::write(&path, content).unwrap();
    let rec = parse_claude_jsonl("agent-a0002", &path, None, &[], Utc::now()).expect("parse");
    assert_eq!(rec.last_message, "Removed it; 9 files, tests green.");
    assert_eq!(rec.last_role, "assistant");
    assert!(rec.recent_messages.iter().all(|m| !m.text.contains("SubagentHandback")), "{:?}", rec.recent_messages);

    // Any other tool still reads as a tool call.
    let path2 = tmp.path().join("plain.jsonl");
    std::fs::write(&path2, content.replace("SubagentHandback", "Bash")).unwrap();
    let rec2 = parse_claude_jsonl("plain", &path2, None, &[], Utc::now()).expect("parse");
    assert_eq!(rec2.last_message, "Tool: Bash");
}

#[test]
fn extracts_rate_limits_across_resets_at_formats_and_ignores_missing() {
    let now = DateTime::parse_from_rfc3339("2026-12-19T12:00:00Z")
        .unwrap()
        .with_timezone(&Utc);

    // Nested rate_limits with Unix seconds and Unix ms
    let nested = br#"{
        "model": { "id": "claude-opus-5-5", "display_name": "Opus 5.5" },
        "rate_limits": {
            "five_hour": { "used_percentage": 32.0, "resets_at": 1797697200 },
            "seven_day": { "used_percentage": 14.5, "resets_at": 1798280000000 }
        }
    }"#;
    let extracted = extract_claude_rate_limits(nested, now).expect("nested rate_limits");
    assert_eq!(extracted["captured_at"], now.to_rfc3339());
    assert_eq!(extracted["five_hour"]["used_percentage"], 32.0);
    assert_eq!(extracted["five_hour"]["resets_at"], 1797697200);
    assert_eq!(extracted["seven_day"]["used_percentage"], 14.5);
    assert_eq!(extracted["seven_day"]["resets_at"], 1798280000000i64);

    // RFC3339 resets_at with top-level fallback
    let top_level = br#"{
        "five_hour": { "used_percentage": 41.0, "resets_at": "2026-12-19T17:00:00Z" }
    }"#;
    let extracted_top = extract_claude_rate_limits(top_level, now).expect("top-level rate_limits");
    assert_eq!(extracted_top["five_hour"]["used_percentage"], 41.0);
    assert_eq!(extracted_top["five_hour"]["resets_at"], "2026-12-19T17:00:00Z");
    assert!(extracted_top.get("seven_day").is_none());

    // Missing rate_limits or non-numeric used_percentage
    assert!(extract_claude_rate_limits(br#"{"model":{"id":"opus"}}"#, now).is_none());
    assert!(extract_claude_rate_limits(
        br#"{"rate_limits":{"five_hour":{"used_percentage":"bad"}}}"#,
        now
    )
    .is_none());
    assert!(extract_claude_rate_limits(b"not json", now).is_none());
}

#[test]
fn writes_quota_snapshot_atomically_preserves_existing_and_round_trips() {
    let tmp = TempDir::new().unwrap();
    let now = DateTime::parse_from_rfc3339("2026-12-19T12:00:00Z")
        .unwrap()
        .with_timezone(&Utc);
    let reset_secs = 1_797_697_200i64;
    let payload = format!(
        r#"{{"model":{{"id":"claude-opus-5-5"}},"rate_limits":{{"five_hour":{{"used_percentage":32.0,"resets_at":{reset_secs}}},"seven_day":{{"used_percentage":14.0,"resets_at":"2026-12-26T00:00:00Z"}}}}}}"#
    );

    assert!(write_claude_quota_snapshot(tmp.path(), payload.as_bytes(), now).unwrap());
    let temp_leftover = tmp
        .path()
        .join(format!("claude-quota.json.tmp.{}", std::process::id()));
    assert!(!temp_leftover.exists());

    // Payload lacking rate_limits must not overwrite existing snapshot
    let before = std::fs::read_to_string(tmp.path().join("claude-quota.json")).unwrap();
    assert!(!write_claude_quota_snapshot(tmp.path(), br#"{"model":{"id":"opus"}}"#, now).unwrap());
    let after = std::fs::read_to_string(tmp.path().join("claude-quota.json")).unwrap();
    assert_eq!(before, after);

    // Round-trip through compute_claude_usage_buckets
    let buckets = compute_claude_usage_buckets(&[], now, tmp.path());
    assert_eq!(buckets.len(), 2);
    assert_eq!(buckets[0].id, "claude-5h");
    assert!((buckets[0].remaining_fraction - 0.68).abs() < 1e-6);
    assert_eq!(
        buckets[0].reset_time,
        DateTime::from_timestamp(reset_secs, 0)
    );
    assert_eq!(buckets[1].id, "claude-weekly");
    assert!((buckets[1].remaining_fraction - 0.86).abs() < 1e-6);
    assert_eq!(
        buckets[1].reset_time,
        DateTime::parse_from_rfc3339("2026-12-26T00:00:00Z")
            .ok()
            .map(|dt| dt.with_timezone(&Utc))
    );
}

#[test]
fn discards_expired_five_hour_snapshot_only_with_captured_at_and_newer_activity() {
    let tmp = TempDir::new().unwrap();
    let reset_at = DateTime::parse_from_rfc3339("2026-12-19T10:00:00Z")
        .unwrap()
        .with_timezone(&Utc);
    let captured_at = reset_at - chrono::Duration::hours(1);
    let now = reset_at + chrono::Duration::minutes(10);

    let payload = format!(
        r#"{{"rate_limits":{{"five_hour":{{"used_percentage":80.0,"resets_at":"{}"}}}}}}"#,
        reset_at.to_rfc3339()
    );
    assert!(write_claude_quota_snapshot(tmp.path(), payload.as_bytes(), captured_at).unwrap());

    let newer_session = SessionRecord {
        id: "cl-new".into(),
        provider: Provider::Anthropic,
        model: "Claude Opus".into(),
        title: "New turn".into(),
        repo: "hearth".into(),
        cwd: None,
        branch: None,
        status: SessionStatus::Idle,
        last_role: "assistant".into(),
        last_message: "ok".into(),
        recent_messages: Vec::new(),
        started_at: Some(now),
        updated_at: Some(reset_at + chrono::Duration::minutes(2)),
        last_turn_secs: None,
        active_secs: 0.0,
        turn_count: 1,
        tokens: TokenUsage {
            input: 1000,
            output: 500,
            thinking: 0,
            cache_read: 0,
            cache_creation: 0,
        },
        images: Vec::new(),
        source_path: None,
        is_subagent: false,
        pending_questions: Vec::new(),
        work: Default::default(),
        archived: false,
        pinned: false,
        notes: String::new(),
        parent_session_id: None,
        custom_title: None,
        live: None,
    };

    // With no newer activity, snapshot is still returned
    let kept = compute_claude_usage_buckets(&[], now, tmp.path());
    assert_eq!(kept.len(), 1);
    assert!((kept[0].remaining_fraction - 0.20).abs() < 1e-6);

    // With captured_at present, reset_at > 5m in the past, and newer Anthropic session activity,
    // fall back to rolling local estimate
    let fallback = compute_claude_usage_buckets(&[newer_session], now, tmp.path());
    assert_eq!(fallback.len(), 2);
    assert_eq!(fallback[0].name, "Claude 5h Est.");
}

#[test]
fn a_reported_plan_reading_is_shown_until_each_windows_reset_and_never_as_an_estimate() {
    let tmp = tempfile::tempdir().unwrap();
    let now = Utc::now();
    let report = |used: f64, at: DateTime<Utc>| {
        let r = PlanReport::new(used, 88.0, at + Duration::hours(2), at + Duration::days(3), "hub", at).unwrap();
        write_plan_reading(tmp.path(), &r, at).unwrap();
    };
    report(22.0, now);
    let shown = compute_claude_usage_buckets(&[], now, tmp.path());
    let left: Vec<(String, i64)> =
        shown.iter().map(|b| (b.window.clone(), (b.remaining_fraction * 100.0).round() as i64)).collect();
    assert_eq!(left, vec![("5h".to_string(), 78), ("weekly".to_string(), 12)]);
    assert_eq!(shown[1].description.as_deref(), Some("88% used, reported by hub"));
    assert!(shown.iter().all(|b| !crate::quota_policy::is_estimated_bucket(b)));
    // Three hours later the 5-hour window has reset: its old figure is gone, the weekly one stays.
    let later = compute_claude_usage_buckets(&[], now + Duration::hours(3), tmp.path());
    assert_eq!(later.iter().map(|b| b.window.as_str()).collect::<Vec<_>>(), vec!["weekly"]);
}

#[test]
fn a_transcript_gives_the_plan_and_what_the_session_does_now() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("work-1.jsonl");
    let line = |kind: &str, secs: u32, content: &str| {
        format!(r#"{{"type":"{kind}","sessionId":"work-1","timestamp":"2026-12-12T10:00:{secs:02}Z","message":{{"role":"{kind}","content":{content}}}}}"#) + "\n"
    };
    let tool = |id: &str, name: &str, input: &str| format!(r#"[{{"type":"tool_use","id":"{id}","name":"{name}","input":{input}}}]"#);
    let plan = r#"{"items":[{"content":"Look","status":"in_progress"},{"content":"Fix","status":"pending"}]}"#;
    let mut text = line("user", 1, r#""go""#)
        + &line("assistant", 2, &tool("p1", "mcp__ccd_turn__update_plan", plan))
        + &line("assistant", 3, &tool("b1", "Bash", r#"{"command":"ls","description":"List the files"}"#))
        + &line("user", 4, r#"[{"type":"tool_result","tool_use_id":"p1","content":"ok"}]"#);
    std::fs::write(&path, &text).unwrap();
    let read = || parse_claude_jsonl("work-1", &path, None, &[], Utc::now()).expect("parse").work;
    let w = read();
    assert_eq!((w.plan.len(), w.current_step().unwrap().1.text.as_str()), (2, "Look"));
    assert_eq!(w.doing.as_deref(), Some("List the files"), "the plan's own result does not end the command");

    // The rest of the file is read on its own, on top of what is known.
    text += &line("user", 5, r#"[{"type":"tool_result","tool_use_id":"b1","content":"ok"}]"#);
    text += &line("assistant", 6, &tool("p2", "mcp__ccd_turn__update_plan", r#"{"advance":true}"#));
    std::fs::write(&path, &text).unwrap();
    let w = read();
    assert_eq!((w.current_step().unwrap().0, w.done_count(), w.doing), (2, 1, None));
}

#[test]
fn a_long_transcript_keeps_a_plan_written_before_its_tail() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("long-1.jsonl");
    let call = |input: &str| {
        format!(r#"{{"type":"assistant","sessionId":"long-1","timestamp":"2026-12-12T10:00:02Z","message":{{"role":"assistant","content":[{{"type":"tool_use","id":"p","name":"mcp__ccd_turn__update_plan","input":{input}}}],"usage":{{"input_tokens":7}}}}}}"#) + "\n"
    };
    let filler = |n: usize| {
        let l = format!(r#"{{"type":"user","sessionId":"long-1","message":{{"role":"user","content":[{{"type":"tool_result","content":"{}"}}]}}}}"#, "x".repeat(2000)) + "\n";
        l.repeat(n)
    };
    let text = filler(600)
        + &call(r#"{"items":[{"content":"One","status":"in_progress"},{"content":"Two","status":"pending"},{"content":"Three","status":"pending"}]}"#)
        + &filler(200)
        + &call(r#"{"advance":true}"#)
        // The app's copy of the same message.
        + &call(r#"{"advance":true}"#).replacen(r#""type":"assistant""#, r#""type":"api-request-blob""#, 1)
        + &filler(500)
        + &call(r#"{"advance":true}"#);
    assert!(text.len() > 2 * 1024 * 1024);
    std::fs::write(&path, &text).unwrap();
    let rec = parse_claude_jsonl("long-1", &path, None, &[], Utc::now()).expect("parse");
    assert_eq!((rec.work.current_step().map(|(n, _)| n), rec.work.plan.len()), (Some(3), 3));
    assert_eq!(rec.tokens.input, 7, "the skipped part counts for its plan only");
}

#[test]
fn a_long_sessions_saved_row_gains_its_plan_and_keeps_its_totals() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("kept-1.jsonl");
    let call = |input: &str| {
        format!(r#"{{"type":"assistant","sessionId":"kept-1","timestamp":"2026-12-12T10:00:02Z","message":{{"role":"assistant","content":[{{"type":"tool_use","id":"p","name":"mcp__ccd_turn__update_plan","input":{input}}}],"usage":{{"input_tokens":7}}}}}}"#) + "\n"
    };
    let filler = (r#"{"type":"progress","data":""#.to_string() + &"x".repeat(2000) + "\"}\n").repeat(1200);
    let mut text = filler.clone()
        + &call(r#"{"items":[{"content":"One","status":"in_progress"},{"content":"Two","status":"pending"},{"content":"Three","status":"pending"}]}"#)
        + &filler
        + r#"{"type":"user","sessionId":"kept-1","timestamp":"2026-12-12T10:00:03Z","message":{"role":"user","content":"go on"}}"#
        + "\n";
    std::fs::write(&path, &text).unwrap();

    // As the build before plans saved it, with totals that only the whole transcript gives.
    let mut record = parse_claude_jsonl("kept-1", &path, None, &[], Utc::now()).unwrap();
    record.tokens.input = 900_000;
    record.turn_count = 263;
    record.work = Default::default();
    claude_cache().lock().unwrap().remove(&path);
    let fs_meta = std::fs::metadata(&path).unwrap();
    let entry = DbCachedSession {
        source_path: path.clone(),
        file_len: fs_meta.len(),
        mtime_ns: system_time_to_ns(fs_meta.modified().unwrap()),
        record,
        last_meta_json: r#"{"last_entry_type":"assistant","last_stop_reason":null,"last_tool_name":null,"open_turn_start":null,"title_events_v":1,"own_title_read":true}"#.into(),
    };
    seed_claude_cache(&[(path.clone(), entry)].into_iter().collect());

    let read = || parse_claude_jsonl("kept-1", &path, None, &[], Utc::now()).unwrap();
    let step = |r: &SessionRecord| r.work.current_step().map(|(n, _)| n);
    let r = read();
    assert_eq!((step(&r), r.tokens.input, r.turn_count), (Some(1), 900_000, 263), "the plan is found, nothing else is counted again");
    text += &call(r#"{"advance":true}"#);
    std::fs::write(&path, &text).unwrap();
    let r = read();
    assert_eq!((step(&r), r.tokens.input, r.turn_count), (Some(2), 900_007, 263));
    assert_eq!(step(&read()), Some(2), "an unchanged file is not applied twice");
}

#[test]
fn the_size_of_the_conversation_is_what_its_last_call_read() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("size-1.jsonl");
    let call = |at: &str, helper: bool, usage: &str| {
        format!(r#"{{"type":"assistant","isSidechain":{helper},"sessionId":"size-1","timestamp":"2026-12-29T{at}Z","message":{{"role":"assistant","content":"ok","usage":{usage}}}}}"#) + "\n"
    };
    let parse = |path: &std::path::Path| {
        let r = parse_claude_jsonl("size-1", path, None, &[], Utc::now()).unwrap();
        (r.work.context.map(|c| (c.tokens, c.at.format("%H:%M:%S").to_string())), r.tokens.input)
    };
    let read = |text: &str| {
        std::fs::write(&path, text).unwrap();
        parse(&path)
    };
    let mut text = r#"{"type":"user","isSidechain":false,"sessionId":"size-1","timestamp":"2026-12-29T10:00:00Z","message":{"role":"user","content":"go"}}"#.to_string() + "\n";
    assert_eq!(read(&text), (None, 0));
    text += &call("10:00:05", false, r#"{"input_tokens":3,"cache_read_input_tokens":140000,"cache_creation_input_tokens":2000,"output_tokens":700}"#);
    assert_eq!(read(&text), (Some((142_003, "10:00:05".into())), 3));
    text += &call("10:00:09", false, r#"{"input_tokens":4,"cache_read_input_tokens":142003,"cache_creation_input_tokens":500,"output_tokens":90}"#);
    // A helper reads its own conversation, and a line without figures is no call.
    text += &call("10:00:12", true, r#"{"input_tokens":9000,"output_tokens":10}"#);
    text += &call("10:00:15", false, r#"{"input_tokens":0,"output_tokens":0}"#);
    assert_eq!(read(&text), (Some((142_507, "10:00:09".into())), 9_007), "in the last one's place, never added to it");

    text += r#"{"type":"system","subtype":"compact_boundary","isSidechain":false,"sessionId":"size-1","timestamp":"2026-12-29T10:01:00Z"}"#;
    text += "\n";
    assert_eq!(read(&text), (None, 9_007), "a summary took its place");
    text += &call("10:02:00", false, r#"{"input_tokens":5,"cache_creation_input_tokens":20000}"#);
    let last = read(&text);
    assert_eq!(last, (Some((20_005, "10:02:00".into())), 9_012));
    // Read at once, it says the same.
    let whole = tmp.path().join("size-2.jsonl");
    std::fs::write(&whole, &text).unwrap();
    assert_eq!(parse(&whole), last);
}

#[test]
fn the_size_at_the_start_of_a_long_transcript_is_not_taken_for_its_size_now() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("size-3.jsonl");
    let first = r#"{"type":"assistant","sessionId":"size-3","timestamp":"2026-12-29T10:00:05Z","message":{"role":"assistant","content":"ok","usage":{"input_tokens":190000}}}"#;
    let skipped = (r#"{"type":"progress","data":""#.to_string() + &"x".repeat(2000) + "\"}\n").repeat(1200);
    std::fs::write(&path, format!("{first}\n{skipped}")).unwrap();
    assert!(std::fs::metadata(&path).unwrap().len() > 2 * 1024 * 1024);
    let r = parse_claude_jsonl("size-3", &path, None, &[], Utc::now()).unwrap();
    assert_eq!((r.work.context, r.tokens.input), (None, 190_000));
}

#[test]
fn a_stopped_turn_counts_in_the_active_time() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("timed-1.jsonl");
    let line = |role: &str, at: &str, stop: &str| {
        format!(r#"{{"type":"{role}","sessionId":"timed-1","timestamp":"2026-12-26T{at}Z","message":{{"role":"{role}","content":"words","stop_reason":{stop}}}}}"#) + "\n"
    };
    let done = r#""end_turn""#;
    let mut text = line("user", "10:00:00", "null") + &line("assistant", "10:00:03", done);
    // Stopped after 12 s, and the next one an hour later: the hour between is nobody's work.
    text += &(line("user", "10:01:00", "null") + &line("assistant", "10:01:12", "null"));
    let began = std::cell::Cell::new(None);
    let read = |text: &str| {
        std::fs::write(&path, text).unwrap();
        let r = parse_claude_jsonl("timed-1", &path, None, &[], Utc::now()).unwrap();
        began.set(r.work.turn_began.map(|t| t.format("%H:%M:%S").to_string()));
        (r.active_secs, r.last_turn_secs)
    };
    assert_eq!(read(&text), (15.0, Some(12.0)));
    text += &(line("user", "11:01:12", "null") + &line("assistant", "11:01:20", "null"));
    assert_eq!(read(&text), (23.0, Some(8.0)), "read on from where it was");
    text += &line("assistant", "11:01:29", done);
    assert_eq!(read(&text), (32.0, Some(17.0)), "the open turn is not counted twice");
    assert_eq!(began.take().as_deref(), Some("11:01:12"), "the list counts from here");
}

#[test]
fn login_error_is_a_short_notice_not_an_answer_about_the_command() {
    let notice = "Failed to authenticate: this login reached its time limit and cannot be renewed. Run `claude auth login` to sign in again, or use `claude setup-token` for a long-lived token.";
    assert!(is_login_error(notice));
    assert!(is_login_error("Please run claude auth login."));
    assert!(is_login_error("Failed to authenticate"));
    assert!(!is_login_error("Here is the fix for the shader."));
    let essay = format!("To sign in, run `claude auth login`. {}", "It opens a browser and stores a token. ".repeat(20));
    assert!(essay.len() >= 600);
    assert!(!is_login_error(&essay), "a long answer discussing the command is the model's");
}
