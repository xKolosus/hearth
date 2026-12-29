//! A focus through the service: set, shown, ended and kept across a restart, and what the agents are told.

use super::protocol::{Request, Response, SlotAsk, SlotView};
use super::service::{FreeRam, Service};
use crate::anvil::{Budget, DiskLoad, Focus, JobKind, NightRule, Policy, ProcessProbe, Scheduler, SlotState, Weight};
use crate::db::HearthDb;
use crate::mailbox::AgentMessage;
use chrono::{DateTime, Duration, FixedOffset, TimeZone, Utc};
use tempfile::TempDir;

struct Alive;
impl ProcessProbe for Alive {
    fn is_alive(&self, _: u32) -> bool {
        true
    }
}

struct Unknown;
impl FreeRam for Unknown {
    fn free_ram_mb(&self) -> Option<u32> {
        None
    }
}

/// Seconds after 18:00.
fn t(secs: i64) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 23, 18, 0, 0).unwrap() + Duration::seconds(secs)
}

fn service(dir: &TempDir) -> Service {
    let db = HearthDb::open_path(&dir.path().join("hearth.db")).unwrap();
    let night = NightRule::default().at_offset(FixedOffset::east_opt(0).unwrap());
    let sched = Scheduler::new(Budget::for_machine(6, 16 * 1024), Policy::default()).with_night(night);
    Service::new(sched, db, Box::new(Alive), Box::new(Unknown), None).unwrap()
}

/// A 4-core job of `repo`, asked for by `session`.
fn ask(s: &mut Service, repo: &str, session: Option<&str>, at: DateTime<Utc>) -> SlotView {
    let ask = SlotAsk {
        holder: format!("{repo} agent"),
        provider: None,
        repo: repo.into(),
        command: "cargo test".into(),
        kind: JobKind::Test,
        weight: Some(Weight::new(4, 12 * 1024, DiskLoad::Light)),
        pid: 1,
        expected_secs: None,
        strict: false,
        priority: 0,
        after: None,
        max_minutes: None,
        now: false,
        client_token: None,
        session: session.map(str::to_string),
        name: None,
        folder: None,
    };
    match s.handle(Request::RequestSlot { ask }, at) {
        Response::Slot { view, .. } => view,
        other => panic!("{other:?}"),
    }
}

fn hearth_until(until: DateTime<Utc>) -> Focus {
    Focus {
        project: "hearth".into(),
        folder: None,
        until,
        only: false,
        why: Some("the release is tonight".into()),
        set_by: Some("cosmin".into()),
    }
}

fn set(s: &mut Service, focus: Focus, at: DateTime<Utc>) {
    match s.handle(Request::SetFocus { focus: focus.clone() }, at) {
        Response::Focus { focus: Some(kept) } => assert_eq!(kept, focus),
        other => panic!("{other:?}"),
    }
}

fn mail(s: &mut Service, session: &str, at: DateTime<Utc>) -> Vec<AgentMessage> {
    let all = Request::Inbox { session: session.into(), all: true, mark_read: false, key: None, route: None };
    match s.handle(all, at) {
        Response::Inbox { messages } => messages,
        other => panic!("{other:?}"),
    }
}

fn release(s: &mut Service, id: u64, at: DateTime<Utc>) {
    let secret = s.secret_of(id);
    assert!(matches!(s.handle(Request::Release { id, usage: None, secret }, at), Response::Released { .. }));
}

#[test]
fn a_focus_is_set_shown_and_ended_and_a_bad_one_is_refused() {
    let dir = TempDir::new().unwrap();
    let mut s = service(&dir);
    assert_eq!(s.handle(Request::Focus, t(0)), Response::Focus { focus: None });
    assert!(matches!(s.handle(Request::EndFocus, t(0)), Response::Error { .. }), "none is on");
    for until in [t(0), t(-5), t(25 * 3600)] {
        assert!(matches!(s.handle(Request::SetFocus { focus: hearth_until(until) }, t(0)), Response::Error { .. }));
    }
    let running = ask(&mut s, "lore", None, t(1));
    let lore = ask(&mut s, "lore", None, t(2)).slot.id;
    let hearth = ask(&mut s, "hearth", None, t(3)).slot.id;
    let before = s.queue_stamp();
    set(&mut s, hearth_until(t(3600)), t(4));
    assert_ne!(s.queue_stamp(), before, "the front ends look again");
    assert_eq!(s.handle(Request::Focus, t(5)), Response::Focus { focus: Some(hearth_until(t(3600))) });
    let Response::Status { status } = s.handle(Request::Status, t(5)) else { panic!() };
    let view = |id| status.slots.iter().find(|v| v.slot.id == id).unwrap();
    assert_eq!(view(lore).waits_for.as_deref(), Some("waits: Hearth goes first until 19:00"));
    assert_eq!((view(hearth).position, view(lore).position), (Some(1), Some(2)));
    assert_eq!(s.handle(Request::EndFocus, t(6)), Response::Focus { focus: None });
    release(&mut s, running.slot.id, t(7));
    assert_eq!(s.scheduler().get(lore).unwrap().state, SlotState::Running, "the oldest again");
}

#[test]
fn each_session_with_a_waiting_job_gets_one_message_when_it_is_set_and_one_when_it_ends() {
    let dir = TempDir::new().unwrap();
    let mut s = service(&dir);
    ask(&mut s, "gatafy", Some("runs"), t(0));
    ask(&mut s, "lore", Some("two-jobs"), t(1));
    ask(&mut s, "lore", Some("two-jobs"), t(2));
    ask(&mut s, "hearth", Some("ours"), t(3));
    ask(&mut s, "lore", None, t(4));
    set(&mut s, hearth_until(t(600)), t(5));
    let told = mail(&mut s, "two-jobs", t(6));
    assert_eq!(told.len(), 1, "one, for both jobs: {told:?}");
    let body = &told[0].body;
    assert!(body.starts_with("In the build queue, Hearth goes first until 18:10.\n"), "{body}");
    assert!(body.contains("slot 2 (cargo test) and slot 3 (cargo test) wait until then"), "{body}");
    assert!(body.contains("Why: the release is tonight"), "{body}");
    assert_eq!(told[0].from_session_id.as_deref(), Some("anvil"));
    let ours = mail(&mut s, "ours", t(6));
    assert!(ours.len() == 1 && ours[0].body.contains("slot 4 (cargo test) goes ahead of the others"), "{ours:?}");
    assert!(mail(&mut s, "runs", t(6)).is_empty(), "its job is not waiting");
    for secs in (60..=540).step_by(60) {
        for id in 1..=5 {
            s.handle(Request::Heartbeat { id }, t(secs));
        }
        s.tick(t(secs));
    }
    assert_eq!(mail(&mut s, "two-jobs", t(541)).len(), 1, "no more while it is on");
    s.tick(t(600));
    s.tick(t(601));
    let told = mail(&mut s, "two-jobs", t(602));
    assert_eq!(told.len(), 2);
    assert!(told[1].body.contains("Hearth no longer goes first"), "{}", told[1].body);
    assert!(mail(&mut s, "runs", t(602)).is_empty());
}

#[test]
fn a_focus_outlives_a_restart_and_ends_on_time_after_one() {
    let dir = TempDir::new().unwrap();
    let (running, lore, folder) = {
        let mut s = service(&dir);
        let running = ask(&mut s, "lore", None, t(0)).slot.id;
        let lore = ask(&mut s, "lore", Some("lore-1"), t(1)).slot.id;
        let Response::Slot { view, .. } = s.handle(
            Request::RequestSlot {
                ask: SlotAsk {
                    holder: "agent".into(),
                    provider: None,
                    repo: "agent-a290".into(),
                    command: "cargo test".into(),
                    kind: JobKind::Test,
                    weight: Some(Weight::new(4, 12 * 1024, DiskLoad::Light)),
                    pid: 1,
                    expected_secs: None,
                    strict: false,
                    priority: 0,
                    after: None,
                    max_minutes: None,
                    now: false,
                    client_token: None,
                    session: None,
                    name: None,
                    folder: Some("/code/hearth".into()),
                },
            },
            t(2),
        ) else {
            panic!()
        };
        set(&mut s, Focus { folder: Some("/code/hearth".into()), ..hearth_until(t(60)) }, t(3));
        (running, lore, view.slot.id)
    };
    let mut s = service(&dir);
    assert!(s.scheduler().in_focus(folder), "its folder is remembered");
    assert_eq!(s.scheduler().position(folder), Some(1));
    // Serve was not there when it ended: it ends at the first look, and says so then.
    assert_eq!(s.handle(Request::Focus, t(61)), Response::Focus { focus: None });
    assert_eq!(mail(&mut s, "lore-1", t(61)).len(), 2);
    release(&mut s, running, t(62));
    assert_eq!(s.scheduler().get(lore).unwrap().state, SlotState::Running);
    let again = service(&dir);
    assert!(again.scheduler().focus().is_none(), "the end was kept too");
}

#[test]
fn a_focus_that_cannot_be_read_does_not_keep_serve_from_starting() {
    let dir = TempDir::new().unwrap();
    let db = HearthDb::open_path(&dir.path().join("hearth.db")).unwrap();
    db.conn.execute_batch("INSERT INTO anvil_focus (id, book) VALUES (1, 'not json');").unwrap();
    let mut s = service(&dir);
    assert_eq!(s.handle(Request::Focus, t(0)), Response::Focus { focus: None });
    assert_eq!(ask(&mut s, "lore", None, t(1)).slot.state, SlotState::Running);
}
