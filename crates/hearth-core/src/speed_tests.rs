//! What the parts that run again and again cost, on made-up data of a heavy user's size: 3,000 stored sessions, 300 of them
//! listed, and a transcript of 50 MB. They check nothing about time, as a shared PC is noisy: they print what they measured,
//! or add it to the file that `SPEED_OUT` names.

use crate::db::{HearthDb, SessionSyncMeta};
use crate::model::{LiveState, LiveStatus, MessagePreview, Provider, SessionRecord, SessionStatus, WorkspaceSnapshot};
use crate::paths::HearthPaths;
use crate::refresh::{refresh_files, settle_stored_agy};
use crate::repo::KnownRepo;
use chrono::{DateTime, Duration, Utc};
use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::time::Instant;
use tempfile::TempDir;

pub(crate) fn say(line: &str) {
    println!("MEASURED {line}");
    let Some(file) = std::env::var_os("SPEED_OUT") else { return };
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(file) {
        let build = if cfg!(debug_assertions) { "test build" } else { "release" };
        let _ = writeln!(f, "[{build}] {line}");
    }
}

/// Runs `work` `n` times and says the median, the quickest and the slowest, in milliseconds.
pub(crate) fn measure(what: &str, n: usize, mut work: impl FnMut()) -> f64 {
    let mut ms: Vec<f64> = (0..n)
        .map(|_| {
            let t = Instant::now();
            work();
            t.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    ms.sort_by(f64::total_cmp);
    say(&format!("{what}: {:.2} ms ({:.2} to {:.2}, {n} times)", ms[n / 2], ms[0], ms[n - 1]));
    ms[n / 2]
}

fn paths(tmp: &TempDir) -> HearthPaths {
    let p = HearthPaths {
        agy_brain_dir: tmp.path().join("agy").join("brain"),
        claude_projects_dir: tmp.path().join("projects"),
        hearth_state_dir: tmp.path().join("state"),
        code_roots: Vec::new(),
    };
    std::fs::create_dir_all(p.claude_projects_dir.join("D--code-a")).unwrap();
    std::fs::create_dir_all(&p.agy_brain_dir).unwrap();
    p
}

/// A session as the scan stores it: fourteen lines of what was said last, a few pictures.
fn session(p: &HearthPaths, n: usize, now: DateTime<Utc>) -> SessionRecord {
    let at = now - Duration::minutes(5 + 20 * n as i64);
    let text = format!("Line {n}: the change is in, the tests of that part pass, and what is left is written below. ").repeat(5);
    let id = format!("speed-{n:05}");
    let path = p.claude_projects_dir.join("D--code-a").join(format!("{id}.jsonl"));
    let json = serde_json::json!({
        "id": id, "provider": Provider::Anthropic, "model": "Some Model 4", "title": format!("Session number {n} about the build"),
        "repo": format!("project-{:02}", n % 40), "cwd": format!("D:/code/project-{:02}", n % 40), "branch": "main", "status": SessionStatus::Idle,
        "last_role": "assistant", "last_message": &text[..170],
        "recent_messages": (0..14).map(|i| MessagePreview { role: if i % 2 == 0 { "user" } else { "assistant" }.into(), text: text.clone(), timestamp: Some(at), tool_name: None }).collect::<Vec<_>>(),
        "started_at": at - Duration::hours(1), "updated_at": at, "last_turn_secs": 30.0, "active_secs": 900.0, "turn_count": 12,
        "tokens": {"input": 1000, "output": 2000, "thinking": 0, "cache_read": 90000, "cache_creation": 400},
        "images": (0..3).map(|i| format!("D:/code/project/out/shot-{n}-{i}.png")).collect::<Vec<_>>(),
        "source_path": path,
    });
    let s: SessionRecord = serde_json::from_value(json).unwrap();
    assert_eq!(s.status, SessionStatus::Idle);
    s
}

fn snapshot(sessions: Vec<SessionRecord>, now: DateTime<Utc>) -> WorkspaceSnapshot {
    WorkspaceSnapshot {
        generated_at: now,
        repos: Vec::new(),
        all_sessions: sessions,
        quota: Vec::new(),
        claims: Vec::new(),
        overlaps: Vec::new(),
        build_lock: None,
        ledger_runs: Vec::new(),
        gallery: Vec::new(),
    }
}

/// hearth.db with `n` sessions, each with what the parsers keep of its transcript.
fn store(p: &HearthPaths, n: usize, now: DateTime<Utc>) -> (HearthDb, Vec<SessionRecord>) {
    let sessions: Vec<SessionRecord> = (0..n).map(|i| session(p, i, now)).collect();
    let meta: HashMap<PathBuf, SessionSyncMeta> = sessions
        .iter()
        .map(|s| {
            let kept = r#"{"last_entry_type":"assistant","last_stop_reason":"end_turn","last_tool_name":null,"open_turn_start":null,"summary_event":"A title","title_events_v":1,"plan_read":true,"own_title_read":true,"stopped_turns_timed":true}"#;
            (s.source_path.clone().unwrap(), SessionSyncMeta { file_len: 1000, mtime_ns: 1, last_meta_json: kept.into() })
        })
        .collect();
    let mut db = HearthDb::open(p).unwrap();
    db.sync_snapshot(&snapshot(sessions.clone(), now), &meta).unwrap();
    (db, sessions)
}

fn line(role: &str, n: usize, at: DateTime<Utc>) -> String {
    let content = serde_json::json!([{"type": "text", "text": format!("Message {n}. {}", "It says a few things about the work, as most of them do. ".repeat(12))}]);
    serde_json::json!({"type": role, "sessionId": "speed-live", "cwd": "D:/code/project-01", "timestamp": at, "message": {"role": role, "content": content, "stop_reason": "end_turn"}}).to_string() + "\n"
}

#[test]
fn speed_of_the_stored_sessions() {
    let (tmp, now) = (TempDir::new().unwrap(), Utc::now());
    let p = paths(&tmp);
    let (mut db, _) = store(&p, 3000, now);
    let size = std::fs::metadata(p.db_path()).unwrap().len() / 1024;
    let shown = db.load_fast_snapshot(&p).unwrap().unwrap().all_sessions.len();
    measure(&format!("the window's list from hearth.db, 3,000 stored, {shown} shown, {size} KB"), 21, || drop(db.load_fast_snapshot(&p)));
    measure("pins, notes and titles of 3,000 stored", 21, || drop(db.load_user_session_prefs()));
    let live = [("speed-00001".to_string(), LiveState { status: LiveStatus::Busy, since: None, name: None, asks: false })];
    measure("which sessions have a process, 3,000 stored, nothing new", 21, || drop(db.set_live_sessions(&live)));
}

/// Each second, while one phone waits for news.
#[test]
fn speed_of_one_waiting_phone() {
    let (tmp, now) = (TempDir::new().unwrap(), Utc::now());
    let p = paths(&tmp);
    let mut cfg = crate::HearthConfig::default();
    cfg.machine.projects = vec![crate::machine::MachineProject { path: "D:/code".into(), ..Default::default() }];
    cfg.save(&p).unwrap();
    drop(store(&p, 3000, now));
    let look = crate::gateway::speed_look(&p);
    assert!(look() > 100, "the phone may see them");
    measure("a look for changes while a phone waits, 3,000 stored, nothing new", 21, || drop(look()));
}

/// One line more in a transcript, while the service knows 300 sessions: every two seconds while an agent works.
#[test]
fn speed_of_one_new_line_in_the_service() {
    let (tmp, now) = (TempDir::new().unwrap(), Utc::now());
    let p = paths(&tmp);
    let (db, mut sessions) = store(&p, 3000, now);
    drop(db);
    let mut db = crate::snapshot::open_seeded(&p).unwrap();
    sessions.truncate(300);
    let live = p.claude_projects_dir.join("D--code-a").join("speed-live.jsonl");
    std::fs::write(&live, (0..400).map(|i| line(if i % 2 == 0 { "user" } else { "assistant" }, i, now)).collect::<String>()).unwrap();
    let repos: Vec<KnownRepo> = (0..40).map(|i| KnownRepo { name: format!("project-{i:02}"), path: PathBuf::from(format!("D:/code/project-{i:02}")), remote: None }).collect();
    let mut snap = refresh_files(&p, Some(&mut db), &repos, &snapshot(sessions, now), std::slice::from_ref(&live), now);
    let mut n = 400;
    measure("one new line in a transcript, 300 listed, 3,000 stored, in the service", 21, || {
        n += 1;
        std::fs::OpenOptions::new().append(true).open(&live).unwrap().write_all(line("assistant", n, now).as_bytes()).unwrap();
        snap = refresh_files(&p, Some(&mut db), &repos, &snap, std::slice::from_ref(&live), now);
    });
    assert_eq!(snap.all_sessions.len(), 301);
    let stored = db.load_fast_snapshot(&p).unwrap().unwrap();
    let kept = stored.all_sessions.iter().find(|s| s.id == "speed-live").unwrap();
    assert!(kept.last_message.contains(&format!("Message {n}.")), "{}", kept.last_message);
}

/// Antigravity's own notes: `n` conversations `conv-00000`..., each with a title and a folder.
fn agy_notes(tmp: &TempDir, n: usize) -> rusqlite::Connection {
    let notes = rusqlite::Connection::open(tmp.path().join("agy").join("conversation_summaries.db")).unwrap();
    notes
        .execute_batch(
            "PRAGMA synchronous = OFF;
             CREATE TABLE conversation_summaries (conversation_id text, title text NOT NULL DEFAULT '',
               agent_name text NOT NULL DEFAULT '', parent_conversation_id text NOT NULL DEFAULT '',
               last_modified_time datetime NOT NULL, workspace_uris text NOT NULL DEFAULT '');
             BEGIN;",
        )
        .unwrap();
    for i in 0..n {
        let folder = format!("[\"file:///d%3A/code/project-{:02}\"]", i % 40);
        let row = rusqlite::params![format!("conv-{i:05}"), format!("Title number {i}"), folder];
        notes.execute("INSERT INTO conversation_summaries VALUES (?1, ?2, '', '', '2026-12-26', ?3)", row).unwrap();
    }
    notes.execute_batch("COMMIT;").unwrap();
    notes
}

/// The same for an Antigravity conversation, which also writes into its notes as it works.
#[test]
fn speed_of_one_new_line_in_an_antigravity_conversation() {
    let (tmp, now) = (TempDir::new().unwrap(), Utc::now());
    let p = paths(&tmp);
    let (mut db, mut sessions) = store(&p, 3000, now);
    sessions.truncate(300);
    let notes = agy_notes(&tmp, 400);
    let logs = p.agy_brain_dir.join("conv-00001").join(".system_generated").join("logs");
    std::fs::create_dir_all(&logs).unwrap();
    let live = logs.join("transcript.jsonl");
    let step = |n: usize| {
        let kind = if n == 0 { "USER_INPUT" } else { "PLANNER_RESPONSE" };
        serde_json::json!({"step_index": n, "type": kind, "source": "MODEL", "status": "DONE", "created_at": now, "content": format!("Step {n} of the work.")}).to_string() + "\n"
    };
    std::fs::write(&live, (0..400).map(step).collect::<String>()).unwrap();
    let repos: Vec<KnownRepo> = (0..40).map(|i| KnownRepo { name: format!("project-{i:02}"), path: PathBuf::from(format!("D:/code/project-{i:02}")), remote: None }).collect();
    let mut snap = refresh_files(&p, Some(&mut db), &repos, &snapshot(sessions, now), std::slice::from_ref(&live), now);
    let mut n = 400;
    measure("one new line in an Antigravity transcript, 300 listed, 3,000 stored, 400 noted", 21, || {
        n += 1;
        std::fs::OpenOptions::new().append(true).open(&live).unwrap().write_all(step(n).as_bytes()).unwrap();
        notes.execute("UPDATE conversation_summaries SET last_modified_time = ?1 WHERE conversation_id = 'conv-00001'", [n.to_string()]).unwrap();
        snap = refresh_files(&p, Some(&mut db), &repos, &snap, std::slice::from_ref(&live), now);
    });
    assert_eq!(snap.all_sessions.len(), 301);

    // Sessions stored before their title and folder were taken in.
    let bare = |i: usize| SessionRecord { id: format!("conv-{i:05}"), provider: Provider::Google, repo: "(unassigned)".into(), cwd: None, source_path: None, ..session(&p, i, now) };
    db.sync_snapshot(&snapshot((0..400).map(bare).collect(), now), &HashMap::new()).unwrap();
    measure("400 stored Antigravity sessions get their title and folder", 1, || assert_eq!(settle_stored_agy(&p, &mut db, &repos).unwrap(), 400));
    measure("the same once they have them", 21, || assert_eq!(settle_stored_agy(&p, &mut db, &repos).unwrap(), 0));
}

/// What a program of an agent's own pays to look at all sessions by itself (`hearth_status`), instead of reading what the
/// service stored: once it fills its own memory with every stored session, and then again for each question.
#[test]
fn speed_of_a_walk_of_its_own() {
    let (tmp, now) = (TempDir::new().unwrap(), Utc::now());
    let p = paths(&tmp);
    let (db, sessions) = store(&p, 3000, now);
    for s in &sessions[..300] {
        let text: String = (0..60).map(|i| line(if i % 2 == 0 { "user" } else { "assistant" }, i, now).replace("speed-live", &s.id)).collect();
        std::fs::write(s.source_path.as_ref().unwrap(), text).unwrap();
    }
    measure("the first walk of an agent's program, 300 transcripts, 3,000 stored", 1, || drop(crate::build_snapshot(&p)));
    measure("each walk after it", 11, || drop(crate::build_snapshot(&p)));
    drop(db);
    measure("the same from what the service stored", 11, || drop(crate::load_fast_snapshot(&p)));
}

#[test]
fn speed_of_a_huge_conversation() {
    let (tmp, now) = (TempDir::new().unwrap(), Utc::now());
    let path = tmp.path().join("huge.jsonl");
    let mut f = std::io::BufWriter::new(std::fs::File::create(&path).unwrap());
    let (mut n, mut size) = (0, 0);
    while size < 50 * 1024 * 1024 {
        let l = line(if n % 2 == 0 { "user" } else { "assistant" }, n, now);
        size += l.len();
        n += 1;
        f.write_all(l.as_bytes()).unwrap();
    }
    drop(f);
    measure("the newest 30 messages of 50 MB", 11, || drop(crate::history::read_history_before(&path, Provider::Anthropic, None, 30, true).unwrap()));
    let page = crate::gateway::speed_page(&path, None);
    measure("the first page of 50 MB for a phone", 11, || drop(crate::gateway::speed_page(&path, None)));
    measure("a phone asks 50 MB for what is new, and nothing is", 11, || drop(crate::gateway::speed_page(&path, Some(page))));
}

/// The list is found through its indexes: a read of the whole table for it would grow with every session ever stored.
#[test]
fn the_list_is_found_without_reading_every_stored_session() {
    let (tmp, now) = (TempDir::new().unwrap(), Utc::now());
    let p = paths(&tmp);
    let (db, _) = store(&p, 20, now);
    for part in [
        "SELECT id FROM sessions ORDER BY pinned DESC, (live_json IS NOT NULL) DESC, updated_at DESC LIMIT 200",
        "SELECT id FROM sessions WHERE is_subagent = 0 AND turn_count > 1 AND updated_at >= '2026' ORDER BY updated_at DESC LIMIT 300",
    ] {
        let plan: Vec<String> =
            db.conn.prepare(&format!("EXPLAIN QUERY PLAN {part}")).unwrap().query_map([], |r| r.get(3)).unwrap().flatten().collect();
        assert!(plan.iter().all(|step| step.contains("INDEX")), "{plan:?}");
    }
}

#[test]
fn a_waiting_phone_sees_what_another_program_writes_and_reads_nothing_again_without_it() {
    let (tmp, now) = (TempDir::new().unwrap(), Utc::now());
    let p = paths(&tmp);
    let (mut db, mut sessions) = store(&p, 5, now);
    let watcher = HearthDb::open(&p).unwrap();
    let first = watcher.written();
    assert!(first.is_some());
    assert_eq!(watcher.written(), first, "nothing was written");
    sessions[0].last_message = "Something new".into();
    db.sync_snapshot(&snapshot(sessions, now), &HashMap::new()).unwrap();
    let second = watcher.written();
    assert_ne!(second, first, "another program wrote");
    watcher.set_session_pinned("speed-00001", true).unwrap();
    assert_ne!(watcher.written(), second, "it wrote itself");
}
