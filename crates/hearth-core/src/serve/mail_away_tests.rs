//! Which old mail is put away, and what that changes, with the waker's tests' fake machine.

use super::mail_away::put_away;
use super::mail_waker_tests::{desktop_line, desktop_registry, now, rig_with, session, FakeProbe, Rig, CLAUDE};
use crate::mailbox::{build_digest, AutoSwitch, DeliveryFilter, DeliveryRoute, NewMessage, PUT_AWAY_LABEL};
use crate::model::Provider;
use chrono::Duration;

const GONE: &str = "0f0e0d0c-1111-4222-8333-444455556666";

fn quiet() -> FakeProbe {
    FakeProbe::lines(vec![])
}

fn rig(probe: &FakeProbe) -> Rig {
    rig_with(AutoSwitch::Off, None, probe.clone())
}

/// Mail left for `to` that many hours ago.
fn left(r: &Rig, to: &str, hours: i64) -> i64 {
    let msg = NewMessage {
        from_provider: None,
        from_session_id: Some("lead-1".into()),
        to_provider: None,
        to_session_id: to.into(),
        repo: None,
        body: "Please stop the job".into(),
        needs_action: Default::default(),
    };
    r.db().send_agent_message(msg, now() - Duration::hours(hours)).unwrap()
}

#[test]
fn old_mail_of_a_closed_session_leaves_the_counts_and_comes_back_when_it_opens() {
    let probe = quiet();
    let r = rig(&probe);
    let sessions = [session(CLAUDE, Provider::Anthropic, 9_000)];
    let old = left(&r, CLAUDE, 73);
    let young = left(&r, CLAUDE, 71);
    let db = r.db();
    assert_eq!(put_away(&r.paths, &db, &sessions, &probe, now()), 1);
    assert_eq!(put_away(&r.paths, &db, &sessions, &probe, now()), 0, "once");
    assert_eq!(db.unread_message_counts().unwrap(), vec![(CLAUDE.to_string(), 1)], "the younger one");
    assert_eq!(db.chat_threads(5).unwrap()[0].unread, 1);
    assert_eq!(db.put_away_among([old, young]).unwrap().into_iter().collect::<Vec<_>>(), vec![old]);

    // Still in its record, and handed over with its age when the session opens again.
    let record = |id| {
        let all = db.delivery_records(&DeliveryFilter { limit: 5, ..Default::default() }).unwrap();
        all.into_iter().find(|r| r.id == id).unwrap()
    };
    assert_eq!(record(old).held[0].reason, "put_away");
    let line = crate::mailbox::format_record(&record(old), now());
    assert!(line.contains(PUT_AWAY_LABEL), "{line}");
    let inbox = db.read_inbox(CLAUDE, false, false, now()).unwrap();
    assert_eq!(inbox.iter().map(|m| m.id).collect::<Vec<_>>(), vec![old, young]);
    assert!(build_digest(CLAUDE, &inbox, now()).unwrap().text.contains("3 days old: Please stop the job"));
    db.mark_delivered(CLAUDE, &[old], Some(DeliveryRoute::PromptHook), false, now()).unwrap();
    assert!(db.put_away_among([old]).unwrap().is_empty(), "read, so no longer put away");
    assert_eq!(record(old).route, Some(DeliveryRoute::PromptHook));

    // Given back after that, it is unread again like any other.
    db.return_messages(&[old], "wake_failed", None, now()).unwrap();
    assert_eq!(db.unread_message_counts().unwrap(), vec![(CLAUDE.to_string(), 2)]);
}

#[test]
fn nothing_is_put_away_of_a_session_that_is_open_or_cannot_be_told() {
    let mut told = session(CLAUDE, Provider::Anthropic, 9_000);
    told.source_path = Some("bbbb2222.jsonl".into());
    let cases = [
        ("open in the Claude app", FakeProbe { alive: vec![(4242, Some(true))], ..FakeProbe::lines(vec![desktop_line()]) }),
        ("its process cannot be asked about", FakeProbe { alive: vec![(4242, None)], ..quiet() }),
        ("resumed in a terminal", FakeProbe::lines(vec![format!("claude.exe --resume {CLAUDE}")])),
        ("no process list", FakeProbe { lines: Err("no CIM".into()), ..quiet() }),
        ("written a moment ago", FakeProbe { written: Some(now() - Duration::seconds(30)), ..quiet() }),
    ];
    for (what, probe) in cases {
        let r = rig(&probe);
        desktop_registry(&r, 4242, CLAUDE);
        left(&r, CLAUDE, 200);
        assert_eq!(put_away(&r.paths, &r.db(), std::slice::from_ref(&told), &probe, now()), 0, "{what}");
        assert_eq!(r.db().unread_message_counts().unwrap().len(), 1, "{what}");
    }
    // Open in Hearth.
    let r = rig(&quiet());
    left(&r, CLAUDE, 200);
    let held = crate::session_guard::try_lock(&r.paths.hearth_state_dir, CLAUDE, (777, None)).unwrap();
    assert_eq!(put_away(&r.paths, &r.db(), std::slice::from_ref(&told), &quiet(), now()), 0);
    drop(held);
    assert_eq!(put_away(&r.paths, &r.db(), std::slice::from_ref(&told), &quiet(), now()), 1, "closed now");
}

#[test]
fn mail_for_a_session_that_is_gone_goes_and_mail_for_a_name_or_for_opencode_stays() {
    let r = rig(&quiet());
    for to in [GONE, "cosmin", "ses_1"] {
        left(&r, to, 200);
    }
    let sessions = [session("ses_1", Provider::OpenCode, 9_000)];
    assert_eq!(put_away(&r.paths, &r.db(), &sessions, &quiet(), now()), 1);
    let mut left_over: Vec<String> = r.db().unread_message_counts().unwrap().into_iter().map(|(to, _)| to).collect();
    left_over.sort();
    assert_eq!(left_over, ["cosmin", "ses_1"]);

    // Unlisted but open: an interactive agy that names no conversation could hold it.
    let probe = FakeProbe::lines(vec!["agy.exe".into()]);
    let r = rig(&probe);
    left(&r, GONE, 200);
    assert_eq!(put_away(&r.paths, &r.db(), &[], &probe, now()), 0);
}

#[test]
fn without_a_stored_list_of_sessions_nothing_is_put_away() {
    let mut r = rig(&quiet());
    left(&r, GONE, 200);
    r.waker.put_away_old_mail(now());
    assert_eq!(r.db().unread_message_counts().unwrap().len(), 1);
}
