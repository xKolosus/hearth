use super::*;
use crate::model::{
    GalleryImage, QuotaBucket, RepoGroup, SessionLifecycle, SessionStatus, TokenUsage,
    WorkspaceSnapshot,
};
use chrono::Utc;
use std::collections::HashMap;
use tempfile::TempDir;

fn sample_rec(id: &str, age_days: i64) -> SessionRecord {
    let now = Utc::now();
    SessionRecord {
        id: id.to_string(),
        provider: Provider::Google,
        model: "Gemini 4 Neon".into(),
        title: "Build SQLite store".into(),
        repo: "hearth".into(),
        cwd: Some(PathBuf::from(r"D:\code\hearth")),
        branch: Some("main".into()),
        status: SessionStatus::Idle,
        last_role: "assistant".into(),
        last_message: "Done".into(),
        recent_messages: Vec::new(),
        started_at: Some(now - chrono::Duration::days(age_days)),
        updated_at: Some(now - chrono::Duration::days(age_days)),
        last_turn_secs: Some(4.5),
        active_secs: 20.0,
        turn_count: 2,
        tokens: TokenUsage {
            input: 1000,
            output: 400,
            thinking: 0,
            cache_read: 2000,
            cache_creation: 0,
        },
        images: Vec::new(),
        source_path: Some(PathBuf::from(format!(r"D:\tmp\{id}.jsonl"))),
        is_subagent: false,
        pending_questions: Vec::new(),
        work: Default::default(),
        archived: false,
        pinned: false,
        notes: String::new(),
        parent_session_id: None,
        custom_title: None,
        live: None,
    }
}

#[test]
fn sqlite_sync_preserves_user_prefs_persists_queue_and_loads_fast_snapshot() {
    let tmp = TempDir::new().unwrap();
    let paths = HearthPaths {
        agy_brain_dir: tmp.path().join("agy"),
        claude_projects_dir: tmp.path().join("claude"),
        hearth_state_dir: tmp.path().join("hearth"),
        code_roots: Vec::new(),
    };

    let mut db = HearthDb::open(&paths).expect("open sqlite");
    assert_eq!(db.schema_version(), SCHEMA_VERSION);

    let fresh = sample_rec("sess-fresh-001", 0);
    let stale = sample_rec("sess-stale-002", 5);
    let old = sample_rec("sess-old-003", 45);
    let now = Utc::now();
    assert_eq!(fresh.lifecycle(now), SessionLifecycle::Fresh);
    assert_eq!(stale.lifecycle(now), SessionLifecycle::Stale);
    assert_eq!(old.lifecycle(now), SessionLifecycle::Archived);

    let snap = WorkspaceSnapshot {
        generated_at: now,
        repos: vec![RepoGroup {
            name: "hearth".into(),
            path: Some(PathBuf::from(r"D:\code\hearth")),
            google_sessions: vec![fresh.clone(), stale.clone(), old.clone()],
            anthropic_sessions: Vec::new(),
            other_sessions: Vec::new(),
            claims: Vec::new(),
            google_tokens: fresh.tokens,
            anthropic_tokens: TokenUsage::default(),
            other_tokens: TokenUsage::default(),
            active_google: 0,
            active_anthropic: 0,
            active_other: 0,
        }],
        all_sessions: vec![fresh.clone(), stale.clone(), old.clone()],
        quota: Vec::new(),
        claims: Vec::new(),
        overlaps: Vec::new(),
        build_lock: None,
        ledger_runs: Vec::new(),
        gallery: Vec::new(),
    };

    let mut meta = HashMap::new();
    meta.insert(
        fresh.source_path.clone().unwrap(),
        SessionSyncMeta {
            file_len: 4096,
            mtime_ns: 1_700_000_000_000_000_000,
            last_meta_json: r#"{"last_step_type":"PLANNER_RESPONSE"}"#.into(),
        },
    );
    db.sync_snapshot(&snap, &meta).expect("sync 1");

    // User pins, archives, attaches notes, and sets a custom title
    db.set_session_pinned("sess-fresh-001", true).unwrap();
    db.set_session_notes("sess-fresh-001", "Check WAL checkpoint speed").unwrap();
    db.set_session_title("sess-fresh-001", "  WAL Index Polish  ").unwrap();
    db.set_session_archived("sess-stale-002", true).unwrap();

    // Re-syncing raw scanner data MUST preserve user prefs!
    db.sync_snapshot(&snap, &meta).expect("sync 2");
    let prefs = db.load_user_session_prefs();
    assert!(prefs["sess-fresh-001"].pinned);
    assert_eq!(prefs["sess-fresh-001"].notes, "Check WAL checkpoint speed");
    assert_eq!(
        prefs["sess-fresh-001"].custom_title.as_deref(),
        Some("WAL Index Polish")
    );
    assert!(prefs["sess-stale-002"].archived);

    // An idle front end rescans every few seconds: an unchanged scan must write no row at all, and a changed
    // session exactly its own.
    let total = |db: &HearthDb| -> i64 {
        db.conn.query_row("SELECT total_changes()", [], |r| r.get(0)).unwrap()
    };
    let bucket = |provider, id: &str, reset_in_days| QuotaBucket {
        provider,
        group: "g".into(),
        id: id.into(),
        name: id.into(),
        window: "7d".into(),
        remaining_fraction: 0.5,
        reset_time: Some(Utc::now() + chrono::Duration::days(reset_in_days)),
        description: None,
    };
    let mut snap = snap;
    snap.gallery.push(GalleryImage {
        path: PathBuf::from("C:/shots/a.png"),
        name: "a.png".into(),
        repo: "hearth".into(),
        provider: Provider::Google,
        session_id: "sess-fresh-001".into(),
        prompt: "a fox".into(),
        modified_at: None,
    });
    snap.quota = vec![
        bucket(Provider::Google, "pro", 1),
        bucket(Provider::Anthropic, "weekly", 7),
    ];
    snap.quota[1].description = Some("3 sess (est.)".into());
    db.sync_snapshot(&snap, &meta).expect("gallery and quota");
    let before = total(&db);
    // The next scan's Anthropic estimate resets "7 days from now" again: that is no change.
    snap.quota[1].reset_time =
        Some(Utc::now() + chrono::Duration::days(7) + chrono::Duration::seconds(3));
    db.sync_snapshot(&snap, &meta).expect("unchanged rescan");
    assert_eq!(
        total(&db) - before,
        0,
        "an unchanged scan rewrites nothing, gallery and quota included"
    );
    snap.quota[0].remaining_fraction = 0.4;
    let before = total(&db);
    db.sync_snapshot(&snap, &meta).expect("quota moved");
    assert_eq!(total(&db) - before, 1, "a real quota change is written");
    // The same share of a new week, as the provider says it: its reset is news.
    snap.quota[1].description = Some("50% used".into());
    db.sync_snapshot(&snap, &meta).expect("reported");
    snap.quota[1].reset_time = Some(Utc::now() + chrono::Duration::days(14));
    let before = total(&db);
    db.sync_snapshot(&snap, &meta).expect("a new week");
    assert_eq!(total(&db) - before, 1, "or the week would look over for good");
    let mut moved = snap.clone();
    moved.all_sessions[1].last_message = "a new turn".into();
    let before = total(&db);
    db.sync_snapshot(&moved, &meta).expect("one session moved");
    assert_eq!(total(&db) - before, 1, "only the session that changed is written");
    db.sync_snapshot(&snap, &meta).expect("back to the first scan");

    // Fast snapshot loads straight from SQLite with user prefs intact
    let loaded = db.load_fast_snapshot(&paths).unwrap().expect("fast snap");
    assert_eq!(loaded.all_sessions.len(), 3);
    let s1 = loaded.find_session("sess-fresh-001").unwrap();
    assert!(s1.pinned);
    assert_eq!(s1.notes, "Check WAL checkpoint speed");
    assert_eq!(s1.custom_title.as_deref(), Some("WAL Index Polish"));
    assert_eq!(s1.display_title(), "WAL Index Polish");
    assert_eq!(loaded.all_sessions[0].id, "sess-fresh-001"); // pinned first

    // File cache roundtrip
    let fcache = db.load_session_file_cache();
    let hit = fcache.get(fresh.source_path.as_ref().unwrap()).unwrap();
    assert_eq!(hit.file_len, 4096);

    // Persisted message queue roundtrip across reopen
    let q = db
        .enqueue_message(
            Provider::Anthropic,
            Some("sess-fresh-001"),
            "hearth",
            Some(Path::new(r"D:\code\hearth")),
            "Run clippy after build",
            &[PathBuf::from(r"D:\code\hearth\README.md")],
        )
        .unwrap();
    drop(db);

    let db2 = HearthDb::open(&paths).expect("reopen sqlite");
    let listed = db2.list_queued_messages();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, q.id);
    assert_eq!(listed[0].prompt, "Run clippy after build");
    assert_eq!(listed[0].attachments.len(), 1);
    db2.delete_queued_message(q.id).unwrap();
    assert!(db2.list_queued_messages().is_empty());
}

#[test]
fn migrate_upgrades_legacy_sessions_table_without_custom_title_column() {
    let tmp = TempDir::new().unwrap();
    let db_path = tmp.path().join("legacy.db");
    {
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE sessions (
                id TEXT PRIMARY KEY, provider TEXT NOT NULL, model TEXT NOT NULL,
                title TEXT NOT NULL, repo_name TEXT NOT NULL, cwd TEXT, branch TEXT,
                status_json TEXT NOT NULL, last_role TEXT NOT NULL, last_message TEXT NOT NULL,
                recent_messages_json TEXT NOT NULL, started_at TEXT, updated_at TEXT,
                last_turn_secs REAL, active_secs REAL NOT NULL DEFAULT 0.0,
                turn_count INTEGER NOT NULL DEFAULT 0, tokens_json TEXT NOT NULL,
                images_json TEXT NOT NULL, source_path TEXT,
                source_len INTEGER NOT NULL DEFAULT 0, source_mtime_ns INTEGER NOT NULL DEFAULT 0,
                is_subagent INTEGER NOT NULL DEFAULT 0, parent_session_id TEXT,
                last_meta_json TEXT NOT NULL DEFAULT '{}', archived INTEGER NOT NULL DEFAULT 0,
                pinned INTEGER NOT NULL DEFAULT 0, notes TEXT NOT NULL DEFAULT '',
                pending_questions_json TEXT NOT NULL DEFAULT '[]'
            );
            INSERT INTO sessions (
                id, provider, model, title, repo_name, status_json, last_role, last_message,
                recent_messages_json, tokens_json, images_json
            ) VALUES (
                'legacy-1', 'google', 'Gemini', 'Old title', 'hearth',
                '{\"kind\":\"idle\"}', 'assistant', 'ok', '[]', '{}', '[]'
            );",
        )
        .unwrap();
    }
    let paths = HearthPaths {
        agy_brain_dir: tmp.path().join("agy"),
        claude_projects_dir: tmp.path().join("claude"),
        hearth_state_dir: tmp.path().join("hearth"),
        code_roots: Vec::new(),
    };
    let db = HearthDb::open_path(&db_path).expect("upgrade legacy db");
    let snap = db.load_fast_snapshot(&paths).unwrap().expect("legacy row preserved");
    let rec = snap.find_session("legacy-1").unwrap();
    assert_eq!(rec.title, "Old title");
    assert_eq!(rec.custom_title, None);
    db.set_session_title("legacy-1", "Renamed legacy").unwrap();
    let prefs = db.load_user_session_prefs();
    assert_eq!(prefs["legacy-1"].custom_title.as_deref(), Some("Renamed legacy"));
}

#[test]
fn live_states_are_kept_apart_from_scans_written_only_on_change_and_cleared() {
    use crate::model::{LiveState, LiveStatus};
    let tmp = TempDir::new().unwrap();
    let paths = HearthPaths {
        agy_brain_dir: tmp.path().join("agy"),
        claude_projects_dir: tmp.path().join("claude"),
        hearth_state_dir: tmp.path().join("hearth"),
        code_roots: Vec::new(),
    };
    let mut db = HearthDb::open(&paths).expect("open sqlite");
    // An answering session whose transcript went quiet a minute ago, and an idle one.
    let mut quiet = sample_rec("busy-1", 0);
    quiet.provider = Provider::Anthropic;
    quiet.status = SessionStatus::ToolUse("Bash".into());
    quiet.updated_at = Some(Utc::now() - chrono::Duration::seconds(60));
    let idle = sample_rec("idle-2", 0);
    let snap = WorkspaceSnapshot {
        generated_at: Utc::now(),
        repos: Vec::new(),
        all_sessions: vec![quiet.clone(), idle.clone()],
        quota: Vec::new(),
        claims: Vec::new(),
        overlaps: Vec::new(),
        build_lock: None,
        ledger_runs: Vec::new(),
        gallery: Vec::new(),
    };
    db.sync_snapshot(&snap, &HashMap::new()).unwrap();
    let state = |status| LiveState { status, since: Some(Utc::now()), name: Some("Named".into()), asks: false };
    let live = vec![("busy-1".to_string(), state(LiveStatus::Busy)), ("idle-2".to_string(), state(LiveStatus::Idle))];
    assert_eq!(db.set_live_sessions(&live).unwrap(), 2);
    assert_eq!(db.set_live_sessions(&live).unwrap(), 0, "unchanged states write nothing");
    // A scan that knows nothing of live processes leaves them alone.
    db.sync_snapshot(&snap, &HashMap::new()).unwrap();
    let loaded = db.load_fast_snapshot(&paths).unwrap().unwrap();
    let busy = loaded.find_session("busy-1").unwrap();
    assert_eq!(busy.live.as_ref().map(|l| l.status), Some(LiveStatus::Busy));
    assert_eq!(busy.status, SessionStatus::ToolUse("Bash".into()), "a busy process keeps its quiet session active");
    assert_eq!(loaded.find_session("idle-2").unwrap().live.as_ref().and_then(|l| l.name.as_deref()), Some("Named"));
    // The busy one's process ended: only the idle one stays live.
    assert_eq!(db.set_live_sessions(&live[1..]).unwrap(), 1);
    let loaded = db.load_fast_snapshot(&paths).unwrap().unwrap();
    let ended = loaded.find_session("busy-1").unwrap();
    assert_eq!(ended.live, None);
    assert_eq!(ended.status, SessionStatus::Idle, "without a live process the quiet session turns idle");
    assert!(loaded.find_session("idle-2").unwrap().live.is_some());
    // A serve that stopped reading the registry 31 s ago: its live states no longer count.
    let old = (Utc::now() - chrono::Duration::seconds(super::sessions::LIVE_FRESH_SECS + 1)).to_rfc3339();
    db.conn.execute("UPDATE schema_meta SET value = ?1 WHERE key = 'live_checked_at'", [old]).unwrap();
    let loaded = db.load_fast_snapshot(&paths).unwrap().unwrap();
    assert_eq!(loaded.find_session("idle-2").unwrap().live, None, "a stale live state is ignored");
    db.set_live_sessions(&live[1..]).unwrap();
    assert!(db.load_fast_snapshot(&paths).unwrap().unwrap().find_session("idle-2").unwrap().live.is_some());
    // One whose transcript was stored as idle is at work while its program says so, and no longer.
    let status = |db: &HearthDb, id: &str| db.load_fast_snapshot(&paths).unwrap().unwrap().find_session(id).unwrap().status.clone();
    db.set_live_sessions(&[("idle-2".to_string(), state(LiveStatus::Busy))]).unwrap();
    assert_eq!(status(&db, "idle-2"), SessionStatus::Answering);
    db.set_live_sessions(&live[1..]).unwrap();
    assert_eq!(status(&db, "idle-2"), SessionStatus::Idle);
    // It waits for leave in the middle of its turn. It was told as idle, and nothing said that it needs the person.
    let asks = LiveState { asks: true, ..state(LiveStatus::Busy) };
    db.set_live_sessions(&[("idle-2".to_string(), asks)]).unwrap();
    assert_eq!(status(&db, "idle-2"), SessionStatus::Waiting);
    db.set_live_sessions(&live[1..]).unwrap();
    // Its last line is a tool call of a moment ago, but its program waits for the next message.
    quiet.updated_at = Some(Utc::now() - chrono::Duration::seconds(5));
    // Antigravity has no such list of programs: a quiet minute is not its end yet.
    let mut agy = sample_rec("agy", 0);
    (agy.status, agy.updated_at) = (SessionStatus::Answering, Some(Utc::now() - chrono::Duration::seconds(60)));
    db.sync_snapshot(&WorkspaceSnapshot { all_sessions: vec![quiet, agy], ..snap }, &HashMap::new()).unwrap();
    assert!(status(&db, "busy-1").is_active() && status(&db, "agy").is_active());
    db.set_live_sessions(&[("busy-1".to_string(), state(LiveStatus::Idle)), live[1].clone()]).unwrap();
    assert_eq!(status(&db, "busy-1"), SessionStatus::Idle);
    // A live session hearth.db has no row for yet changes nothing.
    assert_eq!(db.set_live_sessions(&[("unknown".to_string(), state(LiveStatus::Busy))]).unwrap(), 2, "both cleared");
}

#[test]
fn age_archives_a_session_after_a_week_but_never_one_that_waits_for_an_answer() {
    let (six, mut week) = (sample_rec("six", 6), sample_rec("week", 7));
    let now = Utc::now();
    assert_eq!(six.lifecycle(now), SessionLifecycle::Stale);
    assert_eq!(week.lifecycle(now), SessionLifecycle::Archived);
    week.pending_questions = vec![a_question()];
    assert_eq!(week.lifecycle(now), SessionLifecycle::Stale);
    week.pending_questions.clear();
    week.status = SessionStatus::Answering;
    assert_eq!(week.lifecycle(now), SessionLifecycle::Live);
    // The person's own number of days.
    let month = sample_rec("month", 29);
    crate::model::set_archive_after_days(30);
    assert_eq!(month.lifecycle(now), SessionLifecycle::Stale);
    crate::model::set_archive_after_days(3);
    assert_eq!(six.lifecycle(now), SessionLifecycle::Archived);
}

#[test]
fn a_one_off_run_is_a_finished_single_turn_nobody_marked() {
    let now = Utc::now();
    let run = || {
        let mut s = sample_rec("run", 1);
        s.turn_count = 1;
        s
    };
    assert!(run().is_one_off(now));
    type Change = fn(&mut SessionRecord);
    let kept: [Change; 7] = [
        |s| s.turn_count = 2,
        |s| s.pinned = true,
        |s| s.custom_title = Some("Keep".into()),
        |s| s.notes = "why".into(),
        |s| s.status = SessionStatus::Answering,
        |s| s.pending_questions = vec![a_question()],
        |s| s.updated_at = Some(Utc::now() - chrono::Duration::minutes(5)),
    ];
    for (i, change) in kept.iter().enumerate() {
        let mut s = run();
        change(&mut s);
        assert!(!s.is_one_off(now), "case {i}");
    }
}

fn a_question() -> crate::model::QuestionPrompt {
    crate::model::QuestionPrompt { question: "Which one?".into(), options: vec!["A".into()], is_multi_select: false }
}

#[test]
fn a_busy_day_of_subagents_does_not_push_a_conversation_out_of_the_list() {
    let tmp = TempDir::new().unwrap();
    let paths = HearthPaths {
        agy_brain_dir: tmp.path().join("agy"),
        claude_projects_dir: tmp.path().join("claude"),
        hearth_state_dir: tmp.path().join("hearth"),
        code_roots: Vec::new(),
    };
    let mut db = HearthDb::open(&paths).expect("open sqlite");
    let mut all: Vec<SessionRecord> = (0..230)
        .map(|i| SessionRecord { is_subagent: true, ..sample_rec(&format!("sub-{i:03}"), 0) })
        .collect();
    all.push(sample_rec("talk", 5));
    all.push(sample_rec("old-talk", 20));
    all.push(SessionRecord { turn_count: 1, ..sample_rec("run", 5) });
    let snap = WorkspaceSnapshot { all_sessions: all, ..empty_snapshot() };
    db.sync_snapshot(&snap, &HashMap::new()).expect("sync");
    let shown = db.load_fast_snapshot(&paths).unwrap().expect("a snapshot").all_sessions;
    let has = |id: &str| shown.iter().any(|s| s.id == id);
    assert!(has("talk"), "a conversation of this week stays");
    assert!(!has("old-talk") && !has("run"), "older ones and single runs still make room");
    assert_eq!(shown.len(), 201);
    // A search and the archive reach them.
    let all = db.all_conversations().unwrap();
    assert_eq!(all.iter().map(|s| s.id.as_str()).filter(|id| *id != "old-talk").count(), 2);
    assert!(all.iter().any(|s| s.id == "old-talk"));
    // Kept longer by the settings, they are read too.
    crate::HearthConfig { archive_after_days: 30, ..Default::default() }.save(&paths).unwrap();
    let shown = db.load_fast_snapshot(&paths).unwrap().expect("a snapshot").all_sessions;
    assert!(shown.iter().any(|s| s.id == "old-talk"));
}

fn empty_snapshot() -> WorkspaceSnapshot {
    WorkspaceSnapshot {
        generated_at: Utc::now(),
        repos: Vec::new(),
        all_sessions: Vec::new(),
        quota: Vec::new(),
        claims: Vec::new(),
        overlaps: Vec::new(),
        build_lock: None,
        ledger_runs: Vec::new(),
        gallery: Vec::new(),
    }
}

#[test]
fn project_rows_count_every_conversation_newest_project_first() {
    let tmp = TempDir::new().unwrap();
    let paths = HearthPaths {
        agy_brain_dir: tmp.path().join("agy"),
        claude_projects_dir: tmp.path().join("claude"),
        hearth_state_dir: tmp.path().join("hearth"),
        code_roots: Vec::new(),
    };
    let mut db = HearthDb::open(&paths).expect("open sqlite");
    assert_eq!(db.project_rows().unwrap(), []);
    let rec = |id: &str, repo: &str, days: i64| SessionRecord { repo: repo.into(), ..sample_rec(id, days) };
    let mut all: Vec<SessionRecord> = (0..240).map(|i| rec(&format!("o-{i}"), "orchard", 40)).collect();
    all.push(rec("t-1", "tidepool", 3));
    all.push(SessionRecord { is_subagent: true, ..rec("t-2", "tidepool", 1) });
    db.sync_snapshot(&WorkspaceSnapshot { all_sessions: all, ..empty_snapshot() }, &HashMap::new()).expect("sync");
    let rows = db.project_rows().unwrap();
    let short: Vec<_> = rows.iter().map(|r| (r.name.as_str(), r.sessions)).collect();
    assert_eq!(short, [("tidepool", 1), ("orchard", 240)], "past the lists' limit, without subagents");
    assert!(rows[0].last > rows[1].last);
}
