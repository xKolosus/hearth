//! Delivery records against a temp hearth.db.

use super::*;
use crate::mailbox::NewMessage;
use chrono::TimeZone;
use tempfile::TempDir;

fn t(secs: i64) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 20, 9, 0, 0).unwrap() + Duration::seconds(secs)
}

fn note(from: &str, to: &str, body: &str) -> NewMessage {
    NewMessage {
        from_provider: Some(Provider::Anthropic),
        from_session_id: Some(from.into()),
        to_provider: None,
        to_session_id: to.into(),
        repo: None,
        body: body.into(),
        needs_action: NeedsAction::None,
    }
}

fn open(dir: &TempDir) -> HearthDb {
    HearthDb::open_path(&dir.path().join("hearth.db")).unwrap()
}

fn all(db: &HearthDb) -> Vec<DeliveryRecord> {
    db.delivery_records(&DeliveryFilter { limit: 50, ..Default::default() }).unwrap()
}

fn record(db: &HearthDb, id: i64) -> DeliveryRecord {
    all(db).into_iter().find(|r| r.id == id).unwrap()
}

const LONG: &str = "Please look at the scan planner.\nIt drops a generation when two folders change at once.";

#[test]
fn a_digest_delivers_by_its_route_and_a_full_read_later_counts_as_read() {
    let dir = TempDir::new().unwrap();
    let db = open(&dir);
    let id = db.send_agent_message(note("lead", "kid", LONG), t(0)).unwrap();
    assert_eq!(record(&db, id).state, DeliveryState::Waiting);

    assert_eq!(db.mark_delivered("kid", &[id], Some(DeliveryRoute::StopHook), false, t(30)).unwrap(), 1);
    let r = record(&db, id);
    assert_eq!((r.delivered_at, r.route, r.read_at, r.state), (Some(t(30)), Some(DeliveryRoute::StopHook), None, DeliveryState::Delivered));

    // `hearth inbox --id N` afterwards: the body was opened, the first delivery stands.
    assert_eq!(db.mark_delivered("kid", &[id], Some(DeliveryRoute::Cli), true, t(90)).unwrap(), 0);
    let r = record(&db, id);
    assert_eq!((r.delivered_at, r.route, r.read_at, r.state), (Some(t(30)), Some(DeliveryRoute::StopHook), Some(t(90)), DeliveryState::Read));
    db.mark_delivered("kid", &[id], Some(DeliveryRoute::Cli), true, t(200)).unwrap();
    assert_eq!(record(&db, id).read_at, Some(t(90)), "read once");
    // Someone else's id marks nothing.
    assert_eq!(db.mark_delivered("other", &[id], None, true, t(300)).unwrap(), 0);
}

#[test]
fn a_one_line_message_is_read_when_its_digest_line_is_shown() {
    let dir = TempDir::new().unwrap();
    let db = open(&dir);
    let short = db.send_agent_message(note("lead", "kid", "Build is green."), t(0)).unwrap();
    db.mark_delivered("kid", &[short], Some(DeliveryRoute::ToolHook), false, t(5)).unwrap();
    assert_eq!(record(&db, short).read_at, Some(t(5)));
    // The person's comes whole, however long.
    let theirs = db.send_person_message(note("lead", "kid", LONG), t(6)).unwrap();
    db.mark_delivered("kid", &[theirs], Some(DeliveryRoute::ToolHook), false, t(7)).unwrap();
    assert_eq!(record(&db, theirs).read_at, Some(t(7)));
}

#[test]
fn reading_the_inbox_marks_and_records_by_route_and_a_peek_records_nothing() {
    let dir = TempDir::new().unwrap();
    let db = open(&dir);
    let a = db.send_agent_message(note("lead", "kid", LONG), t(0)).unwrap();
    db.read_inbox("kid", false, false, t(1)).unwrap();
    assert_eq!(record(&db, a).state, DeliveryState::Waiting, "a peek");
    db.read_inbox_via("kid", false, true, Some(DeliveryRoute::Mcp), t(2)).unwrap();
    let r = record(&db, a);
    assert_eq!((r.route, r.delivered_at, r.read_at), (Some(DeliveryRoute::Mcp), Some(t(2)), Some(t(2))));
}

#[test]
fn an_answer_is_the_recipients_next_message_back_within_the_reply_window() {
    let dir = TempDir::new().unwrap();
    let db = open(&dir);
    let q1 = db.send_agent_message(note("lead", "kid", "first question"), t(0)).unwrap();
    let q2 = db.send_agent_message(note("lead", "kid", "second question"), t(1)).unwrap();
    // Sent back before the questions reached it: not an answer to them.
    let early = db.send_agent_message(note("kid", "lead", "unrelated"), t(5)).unwrap();
    db.mark_delivered("kid", &[q1, q2], Some(DeliveryRoute::PromptHook), false, t(10)).unwrap();
    // To someone else: not an answer either.
    db.send_agent_message(note("kid", "third", "fyi"), t(20)).unwrap();
    let answer = db.send_agent_message(note("kid", "lead", "both answered"), t(40)).unwrap();
    for q in [q1, q2] {
        let r = record(&db, q);
        assert_eq!((r.answer_id, r.answered_at, r.state), (Some(answer), Some(t(40)), DeliveryState::Answered), "#{q}");
    }
    assert_eq!(record(&db, answer).depth, 1, "the store's own reply rule agrees");
    assert_eq!(record(&db, early).answer_id, None, "never delivered, never answered");

    // Delivered, then the reply comes after the window: no answer.
    let late = db.send_agent_message(note("lead", "kid", "third question"), t(100)).unwrap();
    db.mark_delivered("kid", &[late], Some(DeliveryRoute::ToolHook), false, t(110)).unwrap();
    db.send_agent_message(note("kid", "lead", "much later"), t(110 + REPLY_WINDOW_SECS + 1)).unwrap();
    assert_eq!(record(&db, late).answer_id, None);
    assert_eq!(record(&db, late).state, DeliveryState::Read, "one line, so read on delivery");
}

#[test]
fn holds_are_noted_once_per_reason_and_only_for_unread_mail() {
    let dir = TempDir::new().unwrap();
    let db = open(&dir);
    let id = db.send_agent_message(note("lead", "kid", LONG), t(0)).unwrap();
    assert_eq!(db.note_all_unread_held("auto_off", t(1)).unwrap(), 1);
    assert_eq!(db.note_all_unread_held("auto_off", t(61)).unwrap(), 0, "already noted");
    assert_eq!(db.note_held("kid", &[id], HELD_SUBAGENT, None, t(70)).unwrap(), 1);
    assert_eq!(db.note_held("kid", &[id], HELD_SUBAGENT, None, t(80)).unwrap(), 0);
    assert_eq!(db.note_all_unread_held("auto_off", t(85)).unwrap(), 0, "noted before, though not last");
    assert_eq!(db.note_held("other", &[id], "session_open", None, t(80)).unwrap(), 0, "not their mail");
    let r = record(&db, id);
    assert_eq!(r.state, DeliveryState::Held);
    assert_eq!(r.held, vec![
        HeldNote { reason: "auto_off".into(), at: t(1), why: None },
        HeldNote { reason: HELD_SUBAGENT.into(), at: t(70), why: None },
    ]);
    db.mark_delivered("kid", &[id], Some(DeliveryRoute::ToolHook), false, t(90)).unwrap();
    assert_eq!(db.note_held("kid", &[id], "auto_off", None, t(95)).unwrap(), 0, "delivered mail is not held");
    let r = record(&db, id);
    assert_eq!((r.state, r.held.len()), (DeliveryState::Delivered, 2), "the holds stay as why it waited");
}

#[test]
fn a_failed_wake_puts_the_mail_back_and_says_so() {
    let dir = TempDir::new().unwrap();
    let db = open(&dir);
    let id = db.send_agent_message(note("lead", "kid", LONG), t(0)).unwrap();
    db.mark_delivered("kid", &[id], Some(DeliveryRoute::Wake), false, t(10)).unwrap();
    db.return_messages(&[id], HELD_WAKE_FAILED, None, t(12)).unwrap();
    let r = record(&db, id);
    assert_eq!((r.delivered_at, r.route, r.state), (None, None, DeliveryState::Held));
    assert_eq!(r.held, vec![HeldNote { reason: HELD_WAKE_FAILED.into(), at: t(12), why: None }]);
    assert_eq!(db.read_inbox("kid", false, false, t(13)).unwrap().len(), 1, "back in the inbox");
    db.mark_delivered("kid", &[id], Some(DeliveryRoute::ToolHook), false, t(20)).unwrap();
    let r = record(&db, id);
    assert_eq!((r.delivered_at, r.route), (Some(t(20)), Some(DeliveryRoute::ToolHook)));
}

#[test]
fn records_filter_by_time_and_session_newest_first_and_go_when_their_message_is_pruned() {
    let dir = TempDir::new().unwrap();
    let db = open(&dir);
    let a = db.send_agent_message(note("lead", "kid", "a"), t(0)).unwrap();
    let b = db.send_agent_message(note("kid", "lead", "b"), t(100)).unwrap();
    let c = db.send_agent_message(note("lead", "other", "c"), t(200)).unwrap();
    let ids = |f: DeliveryFilter| db.delivery_records(&f).unwrap().iter().map(|r| r.id).collect::<Vec<_>>();
    assert_eq!(ids(DeliveryFilter { limit: 10, ..Default::default() }), vec![c, b, a]);
    assert_eq!(ids(DeliveryFilter { limit: 2, ..Default::default() }), vec![c, b]);
    assert_eq!(ids(DeliveryFilter { since: Some(t(100)), limit: 10, ..Default::default() }), vec![c, b]);
    assert_eq!(ids(DeliveryFilter { session: Some("kid".into()), limit: 10, ..Default::default() }), vec![b, a]);

    db.mark_delivered("kid", &[a], Some(DeliveryRoute::Cli), true, t(300)).unwrap();
    db.note_held("other", &[c], "auto_off", None, t(300)).unwrap();
    assert_eq!(db.prune_read_messages(t(400)).unwrap(), 1);
    let left: i64 = db.conn.query_row("SELECT COUNT(*) FROM mail_events WHERE message_id = ?1", [a], |r| r.get(0)).unwrap();
    assert_eq!(left, 0, "a pruned message's records go with it");
    assert_eq!(record(&db, c).held.len(), 1, "others stay");
}

#[test]
fn every_route_round_trips_and_hold_labels_read_plainly() {
    for r in DeliveryRoute::ALL {
        assert_eq!(DeliveryRoute::from_db_text(r.db_text()), Some(r));
        assert_eq!(serde_json::to_value(r).unwrap(), serde_json::json!(r.db_text()));
    }
    assert_eq!(DeliveryRoute::from_db_text("carrier_pigeon"), None);
    assert_eq!(held_label("auto_off"), "auto off");
    assert_eq!(held_label("session_open"), "session open");
    assert_eq!(held_label("open_unknown"), "open state unknown");
    assert_eq!(held_label(HELD_SUBAGENT), "subagent context");
    assert_eq!(held_label(HELD_WAKE_FAILED), "wake failed");
    assert_eq!(held_label(HELD_NO_SESSION), "session unknown");
}

#[test]
fn since_takes_an_age_a_date_or_a_time() {
    let now = t(0);
    assert_eq!(parse_since("90s", now).unwrap(), now - Duration::seconds(90));
    assert_eq!(parse_since("30m", now).unwrap(), now - Duration::minutes(30));
    assert_eq!(parse_since("2h", now).unwrap(), now - Duration::hours(2));
    assert_eq!(parse_since(" 1d ", now).unwrap(), now - Duration::days(1));
    assert_eq!(parse_since("1w", now).unwrap(), now - Duration::weeks(1));
    assert_eq!(parse_since("2026-12-20T08:00:00Z", now).unwrap(), t(-3600));
    let midnight = parse_since("2026-12-19", now).unwrap();
    assert_eq!(midnight.with_timezone(&Local).format("%Y-%m-%d %H:%M").to_string(), "2026-12-19 00:00");
    for bad in ["", "h", "2x", "yesterday", "-5m", "99999999999999999999d", "9999999999999s", "300000000d"] {
        assert!(parse_since(bad, now).is_err(), "{bad:?}");
    }
}

#[test]
fn a_record_line_says_route_read_answer_and_holds_compactly() {
    let dir = TempDir::new().unwrap();
    let db = open(&dir);
    let q = db.send_agent_message(note("lead-0001-aaaa", "kid-0002-bbbb", LONG), t(0)).unwrap();
    db.note_all_unread_held("auto_off", t(5)).unwrap();
    db.mark_delivered("kid-0002-bbbb", &[q], Some(DeliveryRoute::ToolHook), false, t(45)).unwrap();
    db.mark_delivered("kid-0002-bbbb", &[q], Some(DeliveryRoute::Cli), true, t(123)).unwrap();
    let a = db.send_agent_message(note("kid-0002-bbbb", "lead-0001-aaaa", "done"), t(300)).unwrap();
    let line = format_record(&record(&db, q), t(400));
    assert!(line.starts_with(&format!("#{q} lead-000→kid-0002 sent ")), "{line}");
    assert!(line.ends_with(&format!("· tool hook +45s · read +2m 03s · answered +5m 00s (#{a}) · waited: auto off")), "{line}");
    let waiting = format_record(&record(&db, a), t(400));
    assert!(waiting.contains("kid-0002→lead-000 d1 sent") && waiting.ends_with("· waiting +1m 40s"), "{waiting}");
}

#[test]
fn a_v7_database_gains_the_records_table_and_its_old_reads_show_without_a_route() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("hearth.db");
    let (q, at) = {
        let db = HearthDb::open_path(&path).unwrap();
        let q = db.send_agent_message(note("lead", "kid", LONG), t(0)).unwrap();
        // As a v7 build left it: read, with no records, and the version said 7.
        db.conn.execute("DROP TABLE mail_events", []).unwrap();
        db.conn.execute("UPDATE agent_messages SET read_at = ?1 WHERE id = ?2", params![t(9).to_rfc3339(), q]).unwrap();
        db.conn.execute("UPDATE schema_meta SET value = '7' WHERE key = 'schema_version'", []).unwrap();
        (q, t(9))
    };
    let db = HearthDb::open_path(&path).unwrap();
    assert_eq!(db.schema_version(), crate::db::SCHEMA_VERSION);
    let r = record(&db, q);
    assert_eq!((r.delivered_at, r.route, r.state), (Some(at), None, DeliveryState::Delivered));
    assert!(format_record(&r, t(60)).contains("delivered +9.0s"), "{}", format_record(&r, t(60)));
}

#[test]
fn reasons_that_take_turns_are_noted_once_each_until_the_mail_is_delivered() {
    let dir = TempDir::new().unwrap();
    let db = open(&dir);
    let id = db.send_agent_message(note("lead", "kid", LONG), t(0)).unwrap();
    // The waker says "session open" every pass while the subagent hook says its piece every minute.
    for minute in 0..30 {
        db.note_held("kid", &[id], "session_open", None, t(minute * 60)).unwrap();
        db.note_held("kid", &[id], HELD_SUBAGENT, None, t(minute * 60 + 30)).unwrap();
        db.note_all_unread_held("auto_off", t(minute * 60 + 40)).unwrap();
    }
    let rows = |db: &HearthDb| -> i64 {
        db.conn.query_row("SELECT COUNT(*) FROM mail_events WHERE message_id = ?1", [id], |r| r.get(0)).unwrap()
    };
    assert_eq!(rows(&db), 3, "one note per reason, not one per pass");
    // Delivered, put back by a refused wake: the same reasons may be noted again, once.
    db.mark_delivered("kid", &[id], Some(DeliveryRoute::Wake), false, t(2000)).unwrap();
    db.return_messages(&[id], "session_open", Some("Desk is open in another process (pid 4242); not sent"), t(2001)).unwrap();
    for minute in 0..5 {
        db.note_held("kid", &[id], "session_open", None, t(2100 + minute * 60)).unwrap();
    }
    assert_eq!(rows(&db), 6, "delivered, returned, one fresh note");
}

#[test]
fn a_message_put_back_is_neither_delivered_nor_read_and_says_who_refused() {
    let dir = TempDir::new().unwrap();
    let db = open(&dir);
    let id = db.send_agent_message(note("lead", "kid", "short note"), t(0)).unwrap();
    db.mark_delivered("kid", &[id], Some(DeliveryRoute::Wake), false, t(10)).unwrap();
    assert_eq!(record(&db, id).read_at, Some(t(10)), "a one-line digest reads it");
    let refusal = "Desk is open in another process (pid 4242); not sent";
    db.return_messages(&[id], "session_open", Some(refusal), t(11)).unwrap();
    let r = record(&db, id);
    assert_eq!((r.delivered_at, r.read_at, r.state), (None, None, DeliveryState::Held));
    assert_eq!(r.held, vec![HeldNote { reason: "session_open".into(), at: t(11), why: Some(refusal.into()) }]);
    // Delivered again later: read again then, not before.
    db.mark_delivered("kid", &[id], Some(DeliveryRoute::StopHook), false, t(50)).unwrap();
    let r = record(&db, id);
    assert_eq!((r.delivered_at, r.read_at), (Some(t(50)), Some(t(50))));
}

#[test]
fn an_unknown_open_state_keeps_what_could_not_be_read() {
    let dir = TempDir::new().unwrap();
    let db = open(&dir);
    let id = db.send_agent_message(note("lead", "kid", LONG), t(0)).unwrap();
    db.note_held("kid", &[id], "open_unknown", Some("powershell for command lines took over 15 s"), t(5)).unwrap();
    let line = format_record(&record(&db, id), t(60));
    assert!(line.contains("held: open state unknown (powershell for command lines took over 15 s)"), "{line}");
}

#[test]
fn a_read_only_viewer_of_a_v7_database_sees_its_mail_without_records() {
    let dir = TempDir::new().unwrap();
    let db = open(&dir);
    let id = db.send_agent_message(note("lead", "kid", LONG), t(0)).unwrap();
    db.conn.execute("DROP TABLE mail_events", []).unwrap();
    assert_eq!(record(&db, id).state, DeliveryState::Waiting);
}

#[test]
fn each_return_is_its_own_event_never_folded_into_an_older_hold() {
    let dir = TempDir::new().unwrap();
    let db = open(&dir);
    let id = db.send_agent_message(note("lead", "kid", LONG), t(0)).unwrap();
    db.note_held("kid", &[id], "session_open", None, t(5)).unwrap();
    db.mark_delivered("kid", &[id], Some(DeliveryRoute::Wake), false, t(10)).unwrap();
    let fork = "pids 100, 300 held it at once; ours was stopped";
    db.return_messages(&[id], "session_open", Some(fork), t(20)).unwrap();
    db.mark_delivered("kid", &[id], Some(DeliveryRoute::Wake), false, t(30)).unwrap();
    db.return_messages(&[id], "session_open", Some(fork), t(40)).unwrap();
    let r = record(&db, id);
    assert_eq!(r.held, vec![
        HeldNote { reason: "session_open".into(), at: t(5), why: None },
        HeldNote { reason: "session_open".into(), at: t(20), why: Some(fork.into()) },
        HeldNote { reason: "session_open".into(), at: t(40), why: Some(fork.into()) },
    ]);
    assert!(format_record(&r, t(60)).contains(fork), "{}", format_record(&r, t(60)));
}

#[test]
fn a_delivery_says_which_messages_it_marked_and_a_fork_that_ran_is_a_note() {
    let dir = TempDir::new().unwrap();
    let db = open(&dir);
    let a = db.send_agent_message(note("lead", "kid", LONG), t(0)).unwrap();
    let b = db.send_agent_message(note("lead", "kid", LONG), t(1)).unwrap();
    db.mark_delivered("kid", &[a], Some(DeliveryRoute::PromptHook), false, t(5)).unwrap();
    assert_eq!(db.mark_delivered_ids("kid", &[a, b], Some(DeliveryRoute::Wake), false, t(6)).unwrap(), vec![b]);
    assert!(db.mark_delivered_ids("kid", &[a, b], Some(DeliveryRoute::Wake), false, t(7)).unwrap().is_empty());
    db.note_mail(&[b], NOTED_FORKED, Some("pids 1, 2 held it at once"), t(9)).unwrap();
    let r = record(&db, b);
    assert_eq!((r.state, r.held.len(), r.notes.len()), (DeliveryState::Delivered, 0, 1));
    let line = format_record(&r, t(60));
    assert!(line.contains("note: ran beside another process (pids 1, 2 held it at once)"), "{line}");
}

#[test]
fn an_abandoned_turn_puts_back_the_mail_its_wake_delivered_and_only_that() {
    use crate::mailbox::{Decision, NewAutoTurn, TurnMode, TurnOutcome};
    let dir = TempDir::new().unwrap();
    let db = open(&dir);
    let woken = db.send_agent_message(note("lead", "kid", LONG), t(0)).unwrap();
    let hooked = db.send_agent_message(note("lead", "kid", LONG), t(1)).unwrap();
    let turn = NewAutoTurn {
        session_id: "kid".into(),
        provider: Provider::Anthropic,
        message_ids: vec![woken, hooked],
        depth: 0,
        decision: Decision::Deliver { mode: TurnMode::AnswerOnly },
    };
    db.start_auto_turn(&turn, t(2)).unwrap();
    db.mark_delivered("kid", &[hooked], Some(DeliveryRoute::ToolHook), false, t(3)).unwrap();
    db.mark_delivered("kid", &[woken], Some(DeliveryRoute::Wake), false, t(4)).unwrap();
    assert_eq!(db.abandon_open_auto_turns(t(100)).unwrap(), 1);
    assert_eq!(record(&db, woken).delivered_at, None, "the wake's mail is back");
    assert_eq!(record(&db, hooked).route, Some(DeliveryRoute::ToolHook), "the hook's stays delivered");
    assert_eq!(db.recent_auto_turns(1).unwrap()[0].outcome, Some(TurnOutcome::Abandoned));
    assert_eq!(db.abandon_open_auto_turns(t(101)).unwrap(), 0, "once");
}

/// Makes SQLite refuse some mail event writes, as a store that fails partway would (tests).
fn refuse(db: &HearthDb, when: &str) {
    db.conn
        .execute_batch(&format!(
            "CREATE TRIGGER refuse BEFORE INSERT ON mail_events WHEN {when} BEGIN SELECT RAISE(ABORT, 'refused'); END;"
        ))
        .unwrap();
}

fn allow(db: &HearthDb) {
    db.conn.execute_batch("DROP TRIGGER refuse;").unwrap();
}

#[test]
fn a_sweep_that_fails_partway_leaves_the_turn_whole_and_the_retry_returns_its_mail_once() {
    use crate::mailbox::{Decision, NewAutoTurn, TurnMode, TurnOutcome};
    let dir = TempDir::new().unwrap();
    let db = open(&dir);
    let a = db.send_agent_message(note("lead", "kid", LONG), t(0)).unwrap();
    let b = db.send_agent_message(note("lead", "kid", LONG), t(1)).unwrap();
    let turn = NewAutoTurn {
        session_id: "kid".into(),
        provider: Provider::Anthropic,
        message_ids: vec![a, b],
        depth: 0,
        decision: Decision::Deliver { mode: TurnMode::AnswerOnly },
    };
    db.start_auto_turn(&turn, t(2)).unwrap();
    db.mark_delivered("kid", &[a, b], Some(DeliveryRoute::Wake), false, t(3)).unwrap();
    // The second message's return is refused: nothing of the turn's sweep stays, its row still running.
    refuse(&db, &format!("NEW.kind = 'returned' AND NEW.message_id = {b}"));
    assert!(db.abandon_open_auto_turns(t(100)).is_err());
    assert_eq!(db.recent_auto_turns(1).unwrap()[0].outcome, Some(TurnOutcome::Running));
    assert!(record(&db, a).delivered_at.is_some(), "the first message's return was undone with the rest");
    allow(&db);
    assert_eq!(db.abandon_open_auto_turns(t(101)).unwrap(), 1);
    assert_eq!(db.recent_auto_turns(1).unwrap()[0].outcome, Some(TurnOutcome::Abandoned));
    for id in [a, b] {
        let r = record(&db, id);
        assert_eq!(r.delivered_at, None);
        assert_eq!(r.held.iter().filter(|h| h.reason == HELD_WAKE_FAILED).count(), 1, "returned once: {:?}", r.held);
    }
    assert_eq!(db.abandon_open_auto_turns(t(102)).unwrap(), 0);
}

#[test]
fn notes_are_written_all_or_none_so_a_retry_never_doubles_them() {
    let dir = TempDir::new().unwrap();
    let db = open(&dir);
    let a = db.send_agent_message(note("lead", "kid", LONG), t(0)).unwrap();
    let b = db.send_agent_message(note("lead", "kid", LONG), t(1)).unwrap();
    db.mark_delivered("kid", &[a, b], Some(DeliveryRoute::Wake), false, t(3)).unwrap();
    refuse(&db, &format!("NEW.kind = 'noted' AND NEW.message_id = {b}"));
    assert!(db.note_mail(&[a, b], NOTED_FORKED, Some("pids 1, 2"), t(4)).is_err());
    assert!(record(&db, a).notes.is_empty(), "the first note went with the failed second");
    allow(&db);
    db.note_mail(&[a, b], NOTED_FORKED, Some("pids 1, 2"), t(5)).unwrap();
    assert_eq!((record(&db, a).notes.len(), record(&db, b).notes.len()), (1, 1));
}
