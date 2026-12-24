use super::tests::{scripted, view};
use super::wait::{parse_wait_for, wait_with, UntilArg, WaitFor};
use super::*;
use chrono::TimeZone;
use hearth_core::mailbox::{DeliveryRoute, NeedsAction, SenderCheck, NOTICE};
use hearth_core::serve::StatusView;

const TICK: Duration = Duration::from_millis(1);

fn waiting(what: Option<WaitFor>) -> WaitArgs {
    WaitArgs { what, slot: None, until: None, session: None, done: false }
}

fn stop_message() -> AgentMessage {
    AgentMessage {
        id: 31,
        from_provider: Some(Provider::Anthropic),
        from_session_id: Some("lead-1".into()),
        to_provider: None,
        to_session_id: "me-1".into(),
        repo: None,
        body: "Please stop, the PC is needed".into(),
        created_at: Utc.with_ymd_and_hms(2026, 12, 23, 17, 0, 0).unwrap(),
        read_at: None,
        needs_action: NeedsAction::None,
        depth: 0,
        sender: SenderCheck::Checked,
        from_person: false,
    }
}

fn mail(n: usize) -> Result<Response, String> {
    Ok(Response::Inbox { messages: vec![stop_message(); n] })
}

fn status(slots: Vec<SlotView>) -> Result<Response, String> {
    let summary = serde_json::json!({
        "budget": { "cores": 4, "ram_mb": 1024 },
        "in_use": { "cores": 0, "ram_mb": 0, "disk_heavy": 0, "exclusive": false, "running": 0 },
        "queued": 0, "free_cores": 4, "free_ram_mb": 1024
    });
    let summary = serde_json::from_value(summary).unwrap();
    Ok(Response::Status { status: StatusView { summary, slots, unread: vec![], holds: vec![] } })
}

fn reads(asked: &[Request]) -> Vec<&Request> {
    asked.iter().filter(|r| matches!(r, Request::Inbox { mark_read: true, .. })).collect()
}

#[test]
fn a_time_has_a_unit_and_a_bare_number_is_a_slot() {
    let secs = |n| Ok(WaitFor::Time(Duration::from_secs(n)));
    assert_eq!(parse_wait_for("7m"), secs(420));
    assert_eq!(parse_wait_for("90s"), secs(90));
    assert_eq!(parse_wait_for("1H"), secs(3600));
    assert_eq!(parse_wait_for("12"), Ok(WaitFor::Slot(12)));
    for bad in ["", "m", "0m", "7d", "-3m", "25h", "99999999999999999999m", "soon"] {
        assert!(parse_wait_for(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn a_message_ends_a_timed_wait_and_is_shown_framed_and_read() {
    let mut looks = 0;
    let mut srv = scripted(|req| match req {
        Request::Status => status(vec![view(12, SlotState::Running, None)]),
        Request::Inbox { session, .. } => {
            assert_eq!(session, "me-1");
            looks += 1;
            mail(usize::from(looks >= 3))
        }
        other => Err(format!("unexpected {other:?}")),
    });
    let args = WaitArgs { slot: Some(12), ..waiting(Some(WaitFor::Time(Duration::from_secs(420)))) };
    let mut out = Vec::new();
    assert_eq!(wait_with(&mut srv, &args, Some("me-1".into()), TICK, &mut out), Ok(0));
    let read = reads(&srv.asked);
    assert!(matches!(read[..], [Request::Inbox { all: false, key: None, route: Some(DeliveryRoute::Cli), .. }]), "{read:?}");
    assert!(srv.asked.iter().all(|r| matches!(r, Request::Status | Request::Inbox { .. })), "the job goes on: {:?}", srv.asked);
    let text = String::from_utf8(out).unwrap();
    assert!(text.starts_with("A message ") && text.contains("slot 12 is still running"), "{text}");
    assert!(text.contains("session me-1: if you are its subagent, pass it on"), "{text}");
    assert!(text.contains(NOTICE) && text.contains("Please stop, the PC is needed"), "{text}");
}

#[test]
fn the_time_or_the_slots_end_is_said_and_no_mail_is_read() {
    let mut srv = scripted(|_| mail(0));
    let mut out = Vec::new();
    let args = WaitArgs { session: Some("me-1".into()), ..waiting(Some(WaitFor::Time(Duration::from_millis(20)))) };
    assert_eq!(wait_with(&mut srv, &args, None, TICK, &mut out), Ok(0));
    assert!(reads(&srv.asked).is_empty());
    assert!(String::from_utf8(out).unwrap().ends_with("the time is up.\n"));

    let mut srv = scripted(|req| match req {
        Request::Status => {
            let mut v = view(12, SlotState::Done, None);
            v.slot.failed = Some("exit code 101".into());
            status(vec![v])
        }
        _ => mail(0),
    });
    let mut out = Vec::new();
    let args = WaitArgs { slot: Some(12), ..waiting(None) };
    assert_eq!(wait_with(&mut srv, &args, Some("me-1".into()), TICK, &mut out), Ok(0));
    assert_eq!(String::from_utf8(out).unwrap(), "Slot 12 failed: exit code 101\n");
}

#[test]
fn with_no_session_known_it_says_so_and_never_asks_for_mail() {
    let mut srv = scripted(|req| Err(format!("unexpected {req:?}")));
    let mut out = Vec::new();
    let args = waiting(Some(WaitFor::Time(Duration::from_millis(5))));
    assert_eq!(wait_with(&mut srv, &args, None, TICK, &mut out), Ok(0));
    assert!(String::from_utf8(out).unwrap().starts_with("No session known, so no message can end this wait"));
}

#[test]
fn a_message_before_the_turn_exits_75_so_the_job_after_it_does_not_start() {
    let mut srv = scripted(|req| match req {
        Request::Heartbeat { id: 12 } => Ok(Response::Slot { view: view(12, SlotState::Queued, Some(1)), secret: None }),
        _ => mail(1),
    });
    let mut out = Vec::new();
    let turn = waiting(Some(WaitFor::Slot(12)));
    assert_eq!(wait_with(&mut srv, &turn, Some("me-1".into()), TICK, &mut out), Ok(75));
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("Please stop") && text.contains("run `hearth wait 12` again"), "{text}");
    assert!(!srv.asked.iter().any(|r| matches!(r, Request::Release { .. })), "it keeps its place: {:?}", srv.asked);

    // Its turn is there: 0, and the message is left for the hooks.
    let mut srv = scripted(|req| match req {
        Request::Heartbeat { id: 12 } => Ok(Response::Slot { view: view(12, SlotState::Running, None), secret: None }),
        _ => mail(1),
    });
    assert_eq!(wait_with(&mut srv, &turn, Some("me-1".into()), TICK, &mut Vec::<u8>::new()), Ok(0));
    assert!(reads(&srv.asked).is_empty());
}

#[test]
fn a_slot_that_ended_before_its_turn_is_an_error_unless_its_end_was_awaited() {
    let ended = || {
        scripted(|req| match req {
            Request::Heartbeat { .. } => Ok(Response::error("slot 12 is cancelled")),
            Request::Status => status(vec![view(12, SlotState::Cancelled, None)]),
            _ => mail(0),
        })
    };
    let turn = waiting(Some(WaitFor::Slot(12)));
    let err = wait_with(&mut ended(), &turn, None, TICK, &mut Vec::<u8>::new()).unwrap_err();
    assert_eq!(err, "slot 12 ended without running");
    let done = WaitArgs { done: true, ..turn };
    assert_eq!(wait_with(&mut ended(), &done, None, TICK, &mut Vec::<u8>::new()), Ok(0));
}

#[test]
fn arguments_that_do_not_go_together_are_refused() {
    let minute = Some(WaitFor::Time(Duration::from_secs(60)));
    for args in [
        WaitArgs { slot: Some(3), ..waiting(Some(WaitFor::Slot(12))) },
        WaitArgs { until: Some(UntilArg::Ended), ..waiting(minute) },
        WaitArgs { done: true, ..waiting(minute) },
    ] {
        let mut srv = scripted(|req| Err(format!("unexpected {req:?}")));
        assert!(wait_with(&mut srv, &args, None, TICK, &mut Vec::<u8>::new()).is_err(), "{args:?}");
        assert!(srv.asked.is_empty());
    }
}
