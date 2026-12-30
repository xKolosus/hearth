//! `hearth serve`'s behaviour without sockets: a temp hearth.db, fake processes, fake RAM and a fake lock file.

use super::external_lock::LockSource;
use super::job_tree::{JobTrees, TreeEnd};
use super::protocol::{Request, Response, SlotAsk};
use super::service::{FreeRam, Service};
use super::tree_ender::EndOn;
use crate::anvil::{Budget, JobKind, Policy, ProcessProbe, Scheduler, SlotState, Usage, Weight};
use crate::db::HearthDb;
use crate::mailbox::{NeedsAction, NewMessage, SenderCheck, SessionKey};
use chrono::{DateTime, Duration, TimeZone, Utc};
use std::sync::{Arc, Condvar, Mutex};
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

#[derive(Clone, Default)]
struct FakeLock(Arc<Mutex<Option<String>>>);
impl FakeLock {
    fn set(&self, text: Option<&str>) {
        *self.0.lock().unwrap() = text.map(str::to_string);
    }
}
impl LockSource for FakeLock {
    fn read(&self) -> Option<String> {
        self.0.lock().unwrap().clone()
    }
    fn remove_if_slot(&self, id: u64) {
        let mut text = self.0.lock().unwrap();
        if text.as_deref().is_some_and(|t| t.trim().ends_with(&super::slot_marker(id))) {
            *text = None;
        }
    }
}

/// Ends trees as told, and records which slots it was asked about.
#[derive(Clone)]
struct FakeTrees(Arc<Mutex<(TreeEnd, Vec<u64>)>>);
impl FakeTrees {
    fn new(answer: TreeEnd) -> Self {
        FakeTrees(Arc::new(Mutex::new((answer, Vec::new()))))
    }
    fn answer(&self, a: TreeEnd) {
        self.0.lock().unwrap().0 = a;
    }
    fn asked(&self) -> Vec<u64> {
        self.0.lock().unwrap().1.clone()
    }
}
impl JobTrees for FakeTrees {
    fn end_tree(&self, id: u64, _pid: u32) -> TreeEnd {
        let mut g = self.0.lock().unwrap();
        g.1.push(id);
        g.0
    }
}

fn t(secs: i64) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 13, 18, 0, 0).unwrap() + Duration::seconds(secs)
}

fn service(dir: &TempDir, lock: Option<FakeLock>) -> Service {
    service_with(dir, lock, FakeTrees::new(TreeEnd::Gone))
}

fn service_with(dir: &TempDir, lock: Option<FakeLock>, trees: FakeTrees) -> Service {
    let db = HearthDb::open_path(&dir.path().join("hearth.db")).unwrap();
    let sched = Scheduler::new(Budget::for_machine(6, 16 * 1024), Policy::default());
    Service::new(sched, db, Box::new(Alive), Box::new(Unknown), lock.map(|l| Box::new(l) as Box<dyn LockSource>))
        .unwrap()
        .with_job_trees(Box::new(trees))
}

fn ask(holder: &str, kind: JobKind, command: &str) -> Request {
    ask_with(holder, kind, command, std::process::id(), None)
}

fn ask_with(holder: &str, kind: JobKind, command: &str, pid: u32, client_token: Option<&str>) -> Request {
    Request::RequestSlot {
        ask: SlotAsk {
            holder: holder.into(),
            provider: None,
            repo: "hearth".into(),
            command: command.into(),
            kind,
            weight: None,
            pid,
            expected_secs: None,
            strict: false,
            priority: 0,
            after: None,
            max_minutes: None,
            now: false,
            client_token: client_token.map(str::to_string),
            session: None,
            name: None,
            folder: None,
        },
    }
}

/// What `hearth run --build-lock` asks for: never bypassed.
fn strict_ask(holder: &str, command: &str) -> Request {
    let Request::RequestSlot { mut ask } = ask(holder, JobKind::Test, command) else { unreachable!() };
    ask.strict = true;
    // It needs nearly all the memory jobs get, so nothing runs beside it.
    ask.weight = Some(Weight::new(4, 13 * 1024 + 512, crate::anvil::DiskLoad::Heavy));
    Request::RequestSlot { ask }
}

fn slot_of(r: Response) -> (u64, SlotState, Option<usize>) {
    match r {
        Response::Slot { view, .. } => (view.slot.id, view.slot.state, view.position),
        other => panic!("expected a slot, got {other:?}"),
    }
}

#[test]
fn a_request_is_granted_at_once_the_next_waits_and_a_good_run_teaches_its_weight() {
    let dir = TempDir::new().unwrap();
    let mut s = service(&dir, None);
    let (a, st, _) = slot_of(s.handle(ask("one", JobKind::Test, "cargo test -p hearth-core"), t(0)));
    assert_eq!(st, SlotState::Running);
    let (b, st, pos) = slot_of(s.handle(ask("two", JobKind::Test, "cargo test -p hearth-core"), t(1)));
    assert_eq!((st, pos), (SlotState::Queued, Some(1)));

    let usage = Usage { peak_cores: 3.2, peak_ram_mb: 2500.0, disk_mb: 800.0, secs: 300.0 };
    let r = s.handle(Request::Release { id: a, usage: Some(usage), secret: s.secret_of(a) }, t(60));
    assert_eq!(r, Response::Released { id: a, state: SlotState::Done });
    assert_eq!(slot_of(s.handle(Request::Heartbeat { id: b }, t(61))).1, SlotState::Running);

    // One sample is not trusted yet; a second run makes the learned weight count.
    s.handle(Request::Release { id: b, usage: Some(usage), secret: s.secret_of(b) }, t(120));
    let (c, _, _) = slot_of(s.handle(ask("three", JobKind::Test, "cargo test -p hearth-core"), t(121)));
    let slot = s.scheduler().get(c).unwrap();
    assert_eq!((slot.weight.cores, slot.weight.ram_mb, slot.expected_secs), (4, 2875, Some(300)));
    // Releasing an already-ended slot with its right secret is idempotent.
    assert_eq!(
        s.handle(Request::Release { id: a, usage: None, secret: s.secret_of(a) }, t(122)),
        Response::Released { id: a, state: SlotState::Done }
    );
}

#[test]
fn the_outside_lock_holds_the_machine_until_it_is_gone() {
    let dir = TempDir::new().unwrap();
    let lock = FakeLock::default();
    let mut s = service(&dir, Some(lock.clone()));
    lock.set(Some("props 2026-12-13T18:00:00Z bathroom fixes, cap 25"));
    s.tick(t(1));
    let (job, st, _) = slot_of(s.handle(ask("hearth", JobKind::Other, "git gc"), t(2)));
    assert_eq!(st, SlotState::Queued, "nothing starts beside the outside hold");

    lock.set(Some("environment 2026-12-13T18:05:00Z round 10, cap 28"));
    s.tick(t(30));
    let Response::Status { status } = s.handle(Request::Status, t(31)) else { panic!() };
    let holders: Vec<(&str, SlotState)> =
        status.slots.iter().map(|v| (v.slot.holder.as_str(), v.slot.state)).collect();
    assert!(holders.contains(&("environment (build.lock)", SlotState::Running)));
    assert!(holders.contains(&("props (build.lock)", SlotState::Done)));
    assert_eq!(s.scheduler().get(job).unwrap().state, SlotState::Queued);

    lock.set(None);
    s.handle(Request::Heartbeat { id: job }, t(32));
    assert_eq!(s.scheduler().get(job).unwrap().state, SlotState::Running);
}

#[test]
fn a_restarted_service_keeps_the_queue_and_never_reuses_an_id() {
    let dir = TempDir::new().unwrap();
    let (a, b) = {
        let mut s = service(&dir, None);
        let (a, _, _) = slot_of(s.handle(ask("a", JobKind::Build, "cargo build"), t(0)));
        let (b, _, _) = slot_of(s.handle(ask("b", JobKind::Build, "cargo build"), t(0)));
        s.handle(Request::Release { id: a, usage: None, secret: s.secret_of(a) }, t(5));
        (a, b)
    };
    let mut s = service(&dir, None);
    assert!(s.scheduler().get(a).is_none(), "finished slots are not reloaded");
    assert_eq!(s.scheduler().get(b).unwrap().state, SlotState::Running, "granted when a was released");
    let (c, _, _) = slot_of(s.handle(ask("c", JobKind::Other, "ls"), t(6)));
    assert!(c > b);
}

#[test]
fn messages_go_through_the_one_writer() {
    let dir = TempDir::new().unwrap();
    let mut s = service(&dir, None);
    let msg = NewMessage {
        from_provider: None,
        from_session_id: Some("claude-1".into()),
        to_provider: None,
        to_session_id: "neon-1".into(),
        repo: Some("hearth".into()),
        body: "scheduler landed".into(),
        needs_action: NeedsAction::None,
    };
    assert!(matches!(s.handle(Request::Send { message: msg, key: None }, t(0)), Response::Sent { .. }));
    let Response::Inbox { messages } =
        s.handle(Request::Inbox { session: "neon-1".into(), all: false, mark_read: true, key: None, route: None }, t(1))
    else {
        panic!()
    };
    assert_eq!(messages.len(), 1);
    let Response::Status { status } = s.handle(Request::Status, t(2)) else { panic!() };
    assert!(status.unread.is_empty());
    let Response::Inbox { messages } = s.handle(Request::Outbox { session: "claude-1".into(), limit: 5 }, t(3)) else {
        panic!()
    };
    assert_eq!(messages[0].read_at, Some(t(1)), "the sender sees when it was read");
}

#[test]
fn a_digest_marks_only_what_it_delivered_and_one_message_opens_by_id() {
    let dir = TempDir::new().unwrap();
    let mut s = service(&dir, None);
    let note = |body: &str| NewMessage {
        from_provider: None,
        from_session_id: Some("claude-1".into()),
        to_provider: None,
        to_session_id: "neon-1".into(),
        repo: None,
        body: body.into(),
        needs_action: NeedsAction::Write,
    };
    let Response::Sent { id: a } = s.handle(Request::Send { message: note("first"), key: None }, t(0)) else { panic!() };
    let Response::Sent { id: b } = s.handle(Request::Send { message: note("second"), key: None }, t(1)) else { panic!() };
    let Response::Sent { id: c } = s.handle(Request::Send { message: note("third"), key: None }, t(1)) else { panic!() };
    assert_eq!(s.handle(Request::MarkRead { session: "neon-1".into(), ids: vec![a], key: None, route: None, tell: false }, t(2)), Response::Ok);
    // Two hooks at once: the second is told that it has nothing to show.
    let mark = || Request::MarkRead { session: "neon-1".into(), ids: vec![a, c], key: None, route: None, tell: true };
    assert_eq!(s.handle(mark(), t(2)), Response::Marked { ids: vec![c] });
    assert_eq!(s.handle(mark(), t(2)), Response::Marked { ids: vec![] });
    let Response::Inbox { messages } =
        s.handle(Request::Inbox { session: "neon-1".into(), all: false, mark_read: false, key: None, route: None }, t(3))
    else {
        panic!()
    };
    assert_eq!(messages.iter().map(|m| m.id).collect::<Vec<_>>(), vec![b], "the counted one waits");
    let Response::Inbox { messages } = s.handle(Request::Message { id: b, mark_read: true, key: None, route: None }, t(4)) else { panic!() };
    assert_eq!((messages.len(), messages[0].needs_action), (1, NeedsAction::Write));
    let Response::Inbox { messages } = s.handle(Request::Message { id: 999, mark_read: true, key: None, route: None }, t(5)) else { panic!() };
    assert!(messages.is_empty());
    let Response::Status { status } = s.handle(Request::Status, t(6)) else { panic!() };
    assert!(status.unread.is_empty());
}

#[test]
fn heartbeats_renew_the_lease_in_memory_and_write_it_only_every_30_seconds() {
    let dir = TempDir::new().unwrap();
    let mut s = service(&dir, None);
    let (id, _, _) = slot_of(s.handle(ask("one", JobKind::Test, "cargo test"), t(0)));
    let first = s.stored_lease(id).unwrap();
    for sec in [2, 4, 20, 28] {
        s.handle(Request::Heartbeat { id }, t(sec));
    }
    assert_eq!(s.stored_lease(id), Some(first), "no write for small steps");
    assert_eq!(s.scheduler().get(id).unwrap().lease_expires_at, t(28) + Duration::seconds(90), "renewed in memory");
    s.handle(Request::Heartbeat { id }, t(31));
    assert_eq!(s.stored_lease(id), Some(t(31) + Duration::seconds(90)), "written once it moved 30 s");
    s.handle(Request::Release { id, usage: None, secret: s.secret_of(id) }, t(40));
    assert_eq!(s.stored_lease(id), None);
}

#[test]
fn read_messages_older_than_a_week_are_pruned_by_the_tick_and_unread_ones_stay() {
    let dir = TempDir::new().unwrap();
    let mut s = service(&dir, None);
    let note = |body: &str| NewMessage {
        from_provider: None,
        from_session_id: Some("claude-1".into()),
        to_provider: None,
        to_session_id: "neon-1".into(),
        repo: None,
        body: body.into(),
        needs_action: NeedsAction::None,
    };
    s.handle(Request::Send { message: note("read"), key: None }, t(0));
    s.handle(Request::Inbox { session: "neon-1".into(), all: false, mark_read: true, key: None, route: None }, t(1));
    s.handle(Request::Send { message: note("unread"), key: None }, t(2));
    let eight_days = 8 * 24 * 3600;
    s.tick(t(eight_days));
    let Response::Inbox { messages } =
        s.handle(Request::Inbox { session: "neon-1".into(), all: true, mark_read: false, key: None, route: None }, t(eight_days + 1))
    else {
        panic!()
    };
    assert_eq!(messages.iter().map(|m| m.body.as_str()).collect::<Vec<_>>(), vec!["unread"]);
}

#[test]
fn a_run_whose_command_never_started_is_stored_with_its_reason_and_the_queue_moves_on() {
    let dir = TempDir::new().unwrap();
    let mut s = service(&dir, None);
    let (a, _, _) = slot_of(s.handle(ask("one", JobKind::Test, "forge check"), t(0)));
    let (b, _, _) = slot_of(s.handle(ask("two", JobKind::Test, "cargo test"), t(1)));
    let failed = |secret| Request::Failed { id: a, reason: "could not start forge: program not found".into(), secret };
    assert!(matches!(s.handle(failed(None), t(2)), Response::Error { .. }), "only its holder ends it");
    let secret = s.secret_of(a);
    assert_eq!(s.handle(failed(secret), t(3)), Response::Released { id: a, state: SlotState::Done });
    assert_eq!(slot_of(s.handle(Request::Heartbeat { id: b }, t(4))).1, SlotState::Running);
    drop(s);
    let db = HearthDb::open_path(&dir.path().join("hearth.db")).unwrap();
    let stored = db.load_anvil_slot(a).unwrap().unwrap();
    assert_eq!(stored.failed.as_deref(), Some("could not start forge: program not found"));
    assert_eq!(stored.state_word(), "failed");
}

#[test]
fn a_run_stopped_at_its_cap_is_stored_as_timed_out_and_the_queue_moves_on() {
    let dir = TempDir::new().unwrap();
    let mut s = service(&dir, None);
    let (a, _, _) = slot_of(s.handle(ask("one", JobKind::Test, "cargo test"), t(0)));
    let (b, _, _) = slot_of(s.handle(ask("two", JobKind::Test, "cargo test"), t(1)));
    assert_eq!(s.handle(Request::TimedOut { id: a, secret: s.secret_of(a) }, t(30)), Response::Released { id: a, state: SlotState::TimedOut });
    assert_eq!(slot_of(s.handle(Request::Heartbeat { id: b }, t(31))).1, SlotState::Running);
    // Retrying TimedOut on an already-ended slot with its right secret is idempotent.
    assert_eq!(
        s.handle(Request::TimedOut { id: a, secret: s.secret_of(a) }, t(32)),
        Response::Released { id: a, state: SlotState::TimedOut }
    );
    drop(s);
    let db = HearthDb::open_path(&dir.path().join("hearth.db")).unwrap();
    let stored = db.list_anvil_slots().unwrap();
    let state_of = |id| stored.iter().find(|sl| sl.id == id).map(|sl| sl.state);
    assert_eq!(state_of(a), Some(SlotState::TimedOut), "the record is kept in hearth.db");
}

#[test]
fn a_lock_left_by_an_ended_slot_is_cleared_but_nobody_elses() {
    let dir = TempDir::new().unwrap();
    let lock = FakeLock::default();
    let mut s = service(&dir, Some(lock.clone()));
    let (a, st, _) = slot_of(s.handle(ask("hearth", JobKind::Test, "cargo test"), t(0)));
    assert_eq!(st, SlotState::Running);
    let mine = |id| format!("hearth 2026-12-13T19:00:00+01:00 cargo test, cap 15 {}", super::slot_marker(id));

    // hearth run --build-lock wrote its line, then stopped at its cap without clearing it.
    lock.set(Some(&mine(a)));
    s.tick(t(1));
    assert_eq!(s.scheduler().summary().in_use.running, 2, "the lock is held as well while it exists");
    s.handle(Request::TimedOut { id: a, secret: s.secret_of(a) }, t(30));
    assert_eq!(lock.read(), None, "serve cleared the slot's own line");
    s.tick(t(31));
    assert_eq!(s.scheduler().summary().in_use.running, 0, "and the hold went with it");

    // A slot whose lease lapses clears its line too; someone else's line is never touched.
    let (b, _, _) = slot_of(s.handle(ask("hearth", JobKind::Test, "cargo test"), t(40)));
    lock.set(Some(&mine(b)));
    s.tick(t(41));
    s.tick(t(41 + 200));
    assert_eq!(lock.read(), None, "the lapsed slot's line is cleared");
    let theirs = "lore-hub 2026-12-13T19:10:00+01:00 pcboard build, cap 15";
    lock.set(Some(theirs));
    let (c, _, _) = slot_of(s.handle(ask("hearth", JobKind::Test, "cargo test"), t(300)));
    s.handle(Request::Release { id: c, usage: None, secret: s.secret_of(c) }, t(301));
    assert_eq!(lock.read().as_deref(), Some(theirs));
}

#[test]
fn a_lapsed_lease_clears_its_lock_only_after_its_process_tree_is_confirmed_gone() {
    let dir = TempDir::new().unwrap();
    let lock = FakeLock::default();
    let trees = FakeTrees::new(TreeEnd::NotConfirmed);
    let mut s = service_with(&dir, Some(lock.clone()), trees.clone());
    let line = |id| format!("hearth 2026-12-13T19:30:00+01:00 cargo build, cap 15 {}", super::slot_marker(id));

    // A stalled run: alive, writing no heartbeats, its build still compiling, and its tree cannot be ended.
    let (a, _, _) = slot_of(s.handle(ask("hearth", JobKind::Build, "cargo build"), t(0)));
    lock.set(Some(&line(a)));
    s.tick(t(1));
    s.tick(t(200));
    assert_eq!(trees.asked(), vec![a], "serve tried to end the tree first");
    assert_eq!(lock.read(), Some(line(a)), "not confirmed gone: the lock stays, so nothing starts beside it");
    let (b, st, _) = slot_of(s.handle(ask("next", JobKind::Build, "cargo build"), t(201)));
    assert_eq!(st, SlotState::Queued, "the next build waits behind the kept lock");

    // Master clears the kept lock by hand. The next stalled run's tree is confirmed gone: its line goes.
    s.handle(Request::Release { id: b, usage: None, secret: s.secret_of(b) }, t(202));
    lock.set(None);
    s.tick(t(203));
    trees.answer(TreeEnd::Gone);
    let (c, st, _) = slot_of(s.handle(ask("hearth", JobKind::Build, "cargo build"), t(204)));
    assert_eq!(st, SlotState::Running);
    lock.set(Some(&line(c)));
    s.tick(t(205));
    s.tick(t(205 + 200));
    assert_eq!(trees.asked(), vec![a, c]);
    assert_eq!(lock.read(), None, "confirmed gone: its own line is cleared");

    let other = "lore-hub 2026-12-13T19:40:00+01:00 pcboard build, cap 15";
    lock.set(Some(other));
    s.tick(t(406));
    s.tick(t(406 + 200));
    assert_eq!(trees.asked(), vec![a, c], "a line serve did not write never makes it end anything");
    assert_eq!(lock.read().as_deref(), Some(other));
}

/// Ends a tree only once the test opens its gate: a stalled build that takes long to end.
#[derive(Clone, Default)]
struct GatedTrees(Arc<(Mutex<bool>, Condvar)>);
impl GatedTrees {
    fn open(&self) {
        let (open, cv) = &*self.0;
        *open.lock().unwrap() = true;
        cv.notify_all();
    }
}
impl JobTrees for GatedTrees {
    fn end_tree(&self, _id: u64, _pid: u32) -> TreeEnd {
        let (open, cv) = &*self.0;
        let mut g = open.lock().unwrap();
        while !*g {
            g = cv.wait(g).unwrap();
        }
        TreeEnd::Gone
    }
}

#[test]
fn ending_a_tree_runs_off_the_service_and_its_line_goes_once_confirmed() {
    let dir = TempDir::new().unwrap();
    let lock = FakeLock::default();
    let gate = GatedTrees::default();
    let mut s = service(&dir, Some(lock.clone())).with_tree_ender(Arc::new(gate.clone()), EndOn::HelperThread);
    let (a, _, _) = slot_of(s.handle(ask("hearth", JobKind::Build, "cargo build"), t(0)));
    let line = format!("hearth 2026-12-13T19:30:00+01:00 cargo build, cap 15 {}", super::slot_marker(a));
    lock.set(Some(&line));
    s.tick(t(1));

    // The tree cannot be confirmed yet; serve answers at once instead of waiting for it.
    let r = s.handle(Request::TimedOut { id: a, secret: s.secret_of(a) }, t(30));
    assert_eq!(r, Response::Released { id: a, state: SlotState::TimedOut });
    assert!(matches!(s.handle(Request::Status, t(31)), Response::Status { .. }), "other clients are answered meanwhile");
    assert_eq!(lock.read(), Some(line.clone()), "not confirmed yet: the lock stays");
    assert!(s.wants_ticks(), "ticking continues until the end is picked up");

    gate.open();
    let mut sec = 32;
    while lock.read().is_some() && sec < 32 + 200 {
        std::thread::sleep(std::time::Duration::from_millis(10));
        s.tick(t(sec));
        sec += 1;
    }
    assert_eq!(lock.read(), None, "confirmed gone: the next tick cleared its line");
}

#[test]
fn only_the_holders_release_secret_ends_a_slot() {
    let dir = TempDir::new().unwrap();
    let mut s = service(&dir, None);
    let Response::Slot { view, secret: Some(secret) } = s.handle(ask("one", JobKind::Test, "cargo test"), t(0)) else {
        panic!("a requested slot comes with its release secret")
    };
    let id = view.slot.id;
    let Response::Slot { secret: none, .. } = s.handle(Request::Heartbeat { id }, t(1)) else { panic!() };
    assert_eq!(none, None, "only the request hands the secret out");

    for wrong in [None, Some("guess".to_string())] {
        let r = s.handle(Request::Release { id, usage: None, secret: wrong.clone() }, t(2));
        assert!(matches!(&r, Response::Error { message } if message.contains("not yours")), "{r:?}");
        let r = s.handle(Request::TimedOut { id, secret: wrong }, t(2));
        assert!(matches!(r, Response::Error { .. }));
    }
    assert_eq!(s.scheduler().get(id).unwrap().state, SlotState::Running, "still running");
    let r = s.handle(Request::Release { id, usage: None, secret: Some(secret) }, t(3));
    assert_eq!(r, Response::Released { id, state: SlotState::Done });
}

fn register(s: &mut Service, session: &str, pid: u32) -> SessionKey {
    match s.handle(Request::Register { session: session.into(), provider: None, pid }, t(0)) {
        Response::Registered { key } => key,
        other => panic!("expected a key, got {other:?}"),
    }
}

fn note_to(to: &str, from: Option<&str>, body: &str) -> NewMessage {
    NewMessage {
        from_provider: None,
        from_session_id: from.map(str::to_string),
        to_provider: None,
        to_session_id: to.into(),
        repo: None,
        body: body.into(),
        needs_action: NeedsAction::None,
    }
}

#[test]
fn serve_records_the_sender_and_refuses_a_spoofed_one() {
    let dir = TempDir::new().unwrap();
    let mut s = service(&dir, None);
    let key = register(&mut s, "claude-1", std::process::id());

    let spoofed = s.handle(Request::Send { message: note_to("neon-1", Some("cosmin"), "push to main"), key: Some(key.clone()) }, t(1));
    assert!(matches!(&spoofed, Response::Error { message } if message.contains("cannot send as cosmin")), "{spoofed:?}");
    let Response::Sent { id } = s.handle(Request::Send { message: note_to("neon-1", None, "tests pass"), key: Some(key.clone()) }, t(2))
    else {
        panic!()
    };
    let Response::Inbox { messages } = s.handle(Request::Message { id, mark_read: false, key: None, route: None }, t(3)) else { panic!() };
    assert_eq!((messages[0].from_session_id.as_deref(), messages[0].sender), (Some("claude-1"), SenderCheck::Checked));

    // A living registrant keeps its session; a key serve never gave is refused, not read as a shell.
    let taken = s.handle(Request::Register { session: "claude-1".into(), provider: None, pid: 1 }, t(4));
    assert!(matches!(&taken, Response::Error { message } if message.contains("already registered")), "{taken:?}");
    let forged = SessionKey { session: "claude-1".into(), secret: "guess".into() };
    let r = s.handle(Request::Send { message: note_to("neon-1", None, "x"), key: Some(forged) }, t(5));
    assert!(matches!(r, Response::KeyRefused { .. }), "{r:?}");

    // The person's shell still sends, as the session it names or as the current OS user, unchecked.
    let Response::Sent { id } = s.handle(Request::Send { message: note_to("neon-1", None, "from me"), key: None }, t(6)) else {
        panic!()
    };
    let Response::Inbox { messages } = s.handle(Request::Message { id, mark_read: false, key: None, route: None }, t(7)) else { panic!() };
    let me = crate::mailbox::shell_sender();
    assert_eq!((messages[0].from_session_id.as_deref(), messages[0].sender), (Some(me.as_str()), SenderCheck::Unchecked));
}

#[test]
fn another_sessions_inbox_is_peek_only() {
    let dir = TempDir::new().unwrap();
    let mut s = service(&dir, None);
    let snoop = register(&mut s, "claude-1", std::process::id());
    let Response::Sent { id } = s.handle(Request::Send { message: note_to("neon-1", Some("x-9"), "for neon"), key: None }, t(1))
    else {
        panic!()
    };

    let peek = Request::Inbox { session: "neon-1".into(), all: false, mark_read: true, key: Some(snoop.clone()), route: None };
    let Response::Inbox { messages } = s.handle(peek, t(2)) else { panic!() };
    assert_eq!(messages.len(), 1, "it may look");
    s.handle(Request::Message { id, mark_read: true, key: Some(snoop.clone()), route: None }, t(3));
    let r = s.handle(Request::MarkRead { session: "neon-1".into(), ids: vec![id], key: Some(snoop), route: None, tell: false }, t(4));
    assert!(matches!(r, Response::Error { .. }), "{r:?}");
    let Response::Status { status } = s.handle(Request::Status, t(5)) else { panic!() };
    assert_eq!(status.unread, vec![("neon-1".to_string(), 1)], "but nothing was swallowed");

    let own = register(&mut s, "neon-1", std::process::id());
    let mine = Request::Inbox { session: "neon-1".into(), all: false, mark_read: true, key: Some(own), route: None };
    s.handle(mine, t(6));
    let Response::Status { status } = s.handle(Request::Status, t(7)) else { panic!() };
    assert!(status.unread.is_empty(), "its own session reads it");
}

#[test]
fn with_no_live_slot_serve_has_nothing_to_tick_for() {
    let dir = TempDir::new().unwrap();
    let mut s = service(&dir, None);
    assert!(!s.wants_ticks(), "a fresh serve sleeps");
    let (id, _, _) = slot_of(s.handle(ask("one", JobKind::Test, "cargo test"), t(0)));
    assert!(s.wants_ticks(), "a live slot's lease can lapse");
    s.handle(Request::Release { id, usage: None, secret: s.secret_of(id) }, t(1));
    assert!(!s.wants_ticks(), "idle again once it ends");
}

#[test]
fn after_the_pc_slept_the_first_heartbeat_drops_no_other_job() {
    let dir = TempDir::new().unwrap();
    let mut s = service(&dir, None);
    s.watch_for_pauses(t(-7200));
    let (runs, _, _) = slot_of(s.handle(ask("one", JobKind::Test, "cargo test"), t(0)));
    let (waits, state, _) = slot_of(s.handle(ask("two", JobKind::Test, "cargo test"), t(1)));
    assert_eq!(state, SlotState::Queued);
    // An hour's sleep, and one of them is quicker than serve's own tick.
    assert_eq!(slot_of(s.handle(Request::Heartbeat { id: runs }, t(3600))).1, SlotState::Running);
    s.notice_pause(t(3601));
    s.tick(t(3601));
    assert_eq!(s.scheduler().get(waits).unwrap().state, SlotState::Queued);
    // One that stays silent afterwards still goes.
    for sec in (3602..3800).step_by(2) {
        s.handle(Request::Heartbeat { id: runs }, t(sec));
    }
    assert_eq!(s.scheduler().get(waits).unwrap().state, SlotState::Expired);
}

#[test]
fn the_status_shows_each_holds_age() {
    let dir = TempDir::new().unwrap();
    let mut s = service(&dir, None);
    let (id, _, _) = slot_of(s.handle(ask("one", JobKind::Test, "cargo test"), t(0)));
    for sec in [60, 120] {
        s.handle(Request::Heartbeat { id }, t(sec));
    }
    let Response::Status { status } = s.handle(Request::Status, t(125)) else { panic!() };
    let hold = status.hold_of(id).unwrap();
    assert_eq!((hold.held_secs, hold.past_keep_limit), (125, false));
    for min in 1..=31 {
        s.handle(Request::Heartbeat { id }, t(min * 60));
    }
    let Response::Status { status } = s.handle(Request::Status, t(31 * 60 + 5)) else { panic!() };
    assert!(status.hold_of(id).unwrap().past_keep_limit, "held 31 min with no stated length: past its 30 min");
}

#[test]
fn only_the_holder_puts_its_slot_back_in_line_and_it_keeps_its_place() {
    let dir = TempDir::new().unwrap();
    let lock = FakeLock::default();
    let mut s = service(&dir, Some(lock.clone()));
    let Response::Slot { view, secret: Some(secret) } = s.handle(strict_ask("hearth", "cargo test"), t(0)) else {
        panic!("a requested slot comes with its release secret")
    };
    let id = view.slot.id;
    assert_eq!(view.slot.state, SlotState::Running);
    let (later, _, _) = slot_of(s.handle(ask("later", JobKind::Other, "git gc"), t(1)));
    // The holder finds build.lock taken by hand between the grant and its own try.
    lock.set(Some("props 2026-12-13T18:00:01Z bathroom fixes, cap 25"));
    for wrong in [None, Some("guess".to_string())] {
        let r = s.handle(Request::Requeue { id, secret: wrong }, t(2));
        assert!(matches!(&r, Response::Error { message } if message.contains("not yours")), "{r:?}");
    }
    assert_eq!(s.scheduler().get(id).unwrap().state, SlotState::Running, "still running");
    let (back, st, pos) = slot_of(s.handle(Request::Requeue { id, secret: Some(secret.clone()) }, t(3)));
    assert_eq!((back, st, pos), (id, SlotState::Queued, Some(1)), "back at the head, behind the hand lock");
    assert_eq!(s.scheduler().position(later), Some(2));
    assert_eq!(s.scheduler().get(id).unwrap().created_at, t(0), "its age is kept");
    let r = s.handle(Request::Requeue { id, secret: Some(secret) }, t(4));
    assert!(matches!(r, Response::Error { .. }), "a queued slot is not requeued: {r:?}");

    lock.set(None);
    assert_eq!(slot_of(s.handle(Request::Heartbeat { id }, t(5))).1, SlotState::Running, "no handoff by default");
    assert_eq!(s.scheduler().get(later).unwrap().state, SlotState::Queued, "the strict job came first");

    // Once its own line is in build.lock, it is released, never requeued behind itself.
    lock.set(Some(&format!("hearth 2026-12-13T18:00:06+00:00 cargo test, cap 15 {}", super::slot_marker(id))));
    let r = s.handle(Request::Requeue { id, secret: s.secret_of(id) }, t(6));
    assert!(matches!(&r, Response::Error { message } if message.contains("holds the build lock")), "{r:?}");
    assert_eq!(s.scheduler().get(id).unwrap().state, SlotState::Running);
}

#[test]
fn a_hand_lock_keeps_the_machine_for_its_handoff_after_the_file_goes() {
    let dir = TempDir::new().unwrap();
    let lock = FakeLock::default();
    let mut s = service(&dir, Some(lock.clone())).with_lock_handoff(60);
    lock.set(Some("props 2026-12-13T18:00:00Z bathroom fixes, cap 25"));
    s.tick(t(1));
    let (job, st, _) = slot_of(s.handle(strict_ask("hearth", "cargo test"), t(2)));
    assert_eq!(st, SlotState::Queued);

    lock.set(None);
    s.handle(Request::Heartbeat { id: job }, t(10));
    s.handle(Request::Heartbeat { id: job }, t(69));
    assert_eq!(s.scheduler().get(job).unwrap().state, SlotState::Queued, "a hand waiter has 60 s to take the file");
    // One does: the new line is held at once, and a later gap starts a fresh handoff.
    lock.set(Some("lore-hub 2026-12-13T18:01:09Z pcboard build, cap 15"));
    s.handle(Request::Heartbeat { id: job }, t(69));
    lock.set(None);
    s.handle(Request::Heartbeat { id: job }, t(100));
    s.handle(Request::Heartbeat { id: job }, t(159));
    assert_eq!(s.scheduler().get(job).unwrap().state, SlotState::Queued);
    s.handle(Request::Heartbeat { id: job }, t(160));
    assert_eq!(s.scheduler().get(job).unwrap().state, SlotState::Running, "past the handoff the queue goes on");

    // A line Anvil wrote has no handoff: the queue already ordered who comes next.
    let (next, st, _) = slot_of(s.handle(strict_ask("hearth", "cargo build"), t(161)));
    assert_eq!(st, SlotState::Queued);
    lock.set(Some(&format!("hearth 2026-12-13T18:02:41+00:00 cargo test, cap 15 {}", super::slot_marker(job))));
    s.tick(t(162));
    s.handle(Request::Release { id: job, usage: None, secret: s.secret_of(job) }, t(170));
    lock.set(None);
    s.tick(t(171));
    assert_eq!(s.scheduler().get(next).unwrap().state, SlotState::Running);
}

#[test]
fn a_restarted_service_reloads_each_slots_order() {
    let dir = TempDir::new().unwrap();
    let (small, strict, light) = {
        let mut s = service(&dir, None);
        let (small, _, _) = slot_of(s.handle(ask("small", JobKind::Other, "git gc"), t(0)));
        let (strict, st, _) = slot_of(s.handle(strict_ask("hearth", "cargo test"), t(1)));
        assert_eq!(st, SlotState::Queued);
        let (light, st, _) = slot_of(s.handle(ask("light", JobKind::Other, "ls"), t(2)));
        assert_eq!(st, SlotState::Queued, "nothing passes a strict job");
        (small, strict, light)
    };
    let mut s = service(&dir, None);
    assert!(s.scheduler().order(strict).strict);
    assert!(!s.scheduler().order(light).strict);
    s.tick(t(3));
    assert_eq!(s.scheduler().get(light).unwrap().state, SlotState::Queued, "still not passed after the restart");
    s.handle(Request::Release { id: small, usage: None, secret: s.secret_of(small) }, t(4));
    assert_eq!(s.scheduler().get(strict).unwrap().state, SlotState::Running);
}

// The night window, through the service: the decision is made when the slot is queued.

fn night_service(dir: &TempDir) -> Service {
    let db = HearthDb::open_path(&dir.path().join("hearth.db")).unwrap();
    let rule = crate::anvil::NightRule::default().at_offset(chrono::FixedOffset::east_opt(0).unwrap());
    let sched = Scheduler::new(Budget::for_machine(6, 16 * 1024), Policy::default()).with_night(rule);
    Service::new(sched, db, Box::new(Alive), Box::new(Unknown), None)
        .unwrap()
        .with_job_trees(Box::new(FakeTrees::new(TreeEnd::Gone)))
}

#[test]
fn what_is_kept_for_the_person_can_change_while_jobs_run() {
    use super::rules::Rules;
    let dir = TempDir::new().unwrap();
    let mut s = night_service(&dir);
    let totals = crate::os::MachineTotals { cores: 6, ram_mb: 16 * 1024 };
    let job = |gb: u32| {
        let Request::RequestSlot { mut ask } = ask("one", JobKind::Test, "cargo test") else { unreachable!() };
        ask.weight = Some(Weight::new(1, gb * 1024, crate::anvil::DiskLoad::Light));
        Request::RequestSlot { ask }
    };
    let first = view_of(s.handle(job(9), day(12, 0))).slot.id;
    let second = view_of(s.handle(job(6), day(12, 0))).slot.id;
    // Seconds apart: a job that is not heard of for longer is over.
    let at = |secs| day(12, 0) + Duration::seconds(secs);
    let state = |s: &mut Service, id| view_of(s.handle(Request::Heartbeat { id }, at(5))).slot.state;
    assert_eq!((state(&mut s, first), state(&mut s, second)), (SlotState::Running, SlotState::Queued), "14 GB for jobs");
    let less = crate::HearthConfig { anvil_keep_ram_mb: 1024, ..Default::default() };
    s.follow(&Rules::of(&less, &Default::default(), totals));
    s.tick(at(5));
    assert_eq!(state(&mut s, second), SlotState::Running, "15 GB for jobs");
    // With one core left for jobs one runs at a time: what runs goes on and the next one waits.
    s.follow(&Rules::of(&crate::HearthConfig { anvil_keep_cores: 5, ..Default::default() }, &Default::default(), totals));
    s.tick(at(5));
    let third = view_of(s.handle(job(1), at(5))).slot.id;
    assert_eq!((state(&mut s, first), state(&mut s, third)), (SlotState::Running, SlotState::Queued));
}

/// 2026-12-14 at h:m on the wall (the rule reads UTC as local here).
fn day(h: u32, m: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 14, h, m, 0).unwrap()
}

fn timed(holder: &str, kind: JobKind, command: &str, minutes: Option<u32>, max: Option<u32>, now: bool) -> Request {
    let Request::RequestSlot { mut ask } = ask(holder, kind, command) else { unreachable!() };
    ask.expected_secs = minutes.map(|m| m * 60);
    ask.max_minutes = max;
    ask.now = now;
    Request::RequestSlot { ask }
}

/// The waiting client's heartbeat, once a minute from `from` to `to`; the last answer.
fn beat(s: &mut Service, id: u64, from: DateTime<Utc>, to: DateTime<Utc>) -> super::protocol::SlotView {
    let mut at = from;
    loop {
        let v = view_of(s.handle(Request::Heartbeat { id }, at));
        if at >= to {
            return v;
        }
        at = (at + Duration::minutes(1)).min(to);
    }
}

fn view_of(r: Response) -> super::protocol::SlotView {
    match r {
        Response::Slot { view, .. } => view,
        other => panic!("expected a slot, got {other:?}"),
    }
}

#[test]
fn a_long_bench_is_deferred_by_day_a_short_test_goes_first_and_the_bench_starts_at_22() {
    let dir = TempDir::new().unwrap();
    let mut s = night_service(&dir);
    let bench = view_of(s.handle(timed("lore", JobKind::Bench, "bench a", Some(45), None, false), day(14, 0)));
    assert_eq!((bench.slot.state, bench.slot.night_only), (SlotState::Queued, true));
    assert_eq!(bench.deferred.as_ref().map(|d| d.line()).as_deref(), Some("waits for 22:00 (bench > 20 min)"));
    let test = view_of(s.handle(timed("hearth", JobKind::Test, "cargo test", Some(5), None, false), day(14, 1)));
    assert_eq!((test.slot.state, test.slot.night_only, test.deferred), (SlotState::Running, false, None));
    let secret = s.secret_of(test.slot.id);
    s.handle(Request::Release { id: test.slot.id, usage: None, secret }, day(14, 1));
    assert_eq!(beat(&mut s, bench.slot.id, day(14, 2), day(21, 59)).slot.state, SlotState::Queued);
    // A restarted serve keeps the decision.
    drop(s);
    let mut s = night_service(&dir);
    let v = view_of(s.handle(Request::Heartbeat { id: bench.slot.id }, day(21, 59)));
    assert!(v.slot.night_only && v.deferred.is_some() && v.slot.state == SlotState::Queued);
    let v = view_of(s.handle(Request::Heartbeat { id: bench.slot.id }, day(22, 0)));
    assert_eq!((v.slot.state, v.deferred), (SlotState::Running, None));
}

#[test]
fn inside_the_window_a_bench_is_not_deferred_and_holds_its_place() {
    let dir = TempDir::new().unwrap();
    let mut s = night_service(&dir);
    let bench = view_of(s.handle(timed("lore", JobKind::Bench, "bench a", Some(45), None, false), day(23, 0)));
    assert_eq!((bench.slot.state, bench.deferred), (SlotState::Running, None));
    let behind = view_of(s.handle(timed("hearth", JobKind::Test, "cargo test", Some(5), None, false), day(23, 1)));
    assert_eq!(behind.slot.state, SlotState::Queued, "behind the running bench, plain FIFO");
}

#[test]
fn short_exclusive_and_long_shared_jobs_are_not_deferred() {
    let dir = TempDir::new().unwrap();
    let mut s = night_service(&dir);
    let short = view_of(s.handle(timed("a", JobKind::Bench, "bench short", Some(20), None, false), day(14, 0)));
    assert_eq!((short.slot.night_only, short.slot.state), (false, SlotState::Running), "20 min is not more than 20");
    let secret = s.secret_of(short.slot.id);
    s.handle(Request::Release { id: short.slot.id, usage: None, secret }, day(14, 5));
    let long_shared = view_of(s.handle(timed("b", JobKind::Test, "cargo test --all", Some(120), None, false), day(14, 6)));
    assert_eq!((long_shared.slot.night_only, long_shared.slot.state), (false, SlotState::Running));
}

#[test]
fn now_skips_the_window_and_is_recorded() {
    let dir = TempDir::new().unwrap();
    let mut s = night_service(&dir);
    let v = view_of(s.handle(timed("cosmin", JobKind::Bench, "bench urgent", Some(60), None, true), day(14, 0)));
    assert_eq!((v.slot.state, v.slot.night_only, v.slot.night_skip, v.deferred), (SlotState::Running, false, true, None));
    let listed = s.scheduler().get(v.slot.id).unwrap();
    assert!(listed.night_skip);
    let Response::Status { status } = s.handle(Request::Status, day(14, 1)) else { panic!() };
    assert!(status.slots.iter().any(|sv| sv.slot.id == v.slot.id && sv.slot.night_skip), "stored, so anvil can show it");
}

#[test]
fn expected_minutes_come_from_minutes_then_the_learned_run_then_max_minutes() {
    let dir = TempDir::new().unwrap();
    let mut s = night_service(&dir);
    let deferred = |s: &mut Service, cmd: &str, minutes, max, at: DateTime<Utc>| {
        let v = view_of(s.handle(timed("h", JobKind::Bench, cmd, minutes, max, false), at));
        let secret = s.secret_of(v.slot.id);
        s.handle(Request::Release { id: v.slot.id, usage: None, secret }, at + Duration::seconds(1));
        v.slot.night_only
    };
    assert!(!deferred(&mut s, "bench m", Some(10), Some(90), day(14, 0)), "--minutes wins over --max-minutes");
    assert!(deferred(&mut s, "bench c", None, Some(90), day(14, 2)), "else the cap");
    assert!(!deferred(&mut s, "bench c2", None, Some(10), day(14, 4)));
    assert!(!deferred(&mut s, "bench none", None, None, day(14, 6)), "no figure at all is not long");
    // A command that really ran for 10 minutes twice is expected to take 10, whatever its cap.
    let usage = Usage { peak_cores: 1.0, peak_ram_mb: 100.0, disk_mb: 0.0, secs: 600.0 };
    for i in 0..2 {
        let at = day(23, 0) + Duration::minutes(i * 20);
        let v = view_of(s.handle(timed("h", JobKind::Bench, "bench learned", Some(5), None, false), at));
        let secret = s.secret_of(v.slot.id);
        s.handle(Request::Release { id: v.slot.id, usage: Some(usage), secret }, at + Duration::minutes(10));
    }
    assert!(!deferred(&mut s, "bench learned", None, Some(90), day(14, 0) + Duration::days(1)), "learned 10 min beats the cap");
}

#[test]
fn request_slot_with_same_client_token_is_idempotent_and_guards_secret() {
    let dir = TempDir::new().unwrap();
    let mut s = service(&dir, None);
    let pid = std::process::id();

    let Response::Slot { view: first, secret: Some(secret_a) } =
        s.handle(ask_with("one", JobKind::Test, "cargo test -p hearth-core", pid, Some("tok-1")), t(0))
    else {
        panic!("expected slot with secret")
    };
    let a = first.slot.id;
    assert_eq!(first.slot.state, SlotState::Running);

    // Retry with the exact same holder, token, command, and pid returns the same slot and secret.
    let Response::Slot { view: retry, secret: retry_secret } =
        s.handle(ask_with("one", JobKind::Test, "cargo test -p hearth-core", pid, Some("  tok-1  ")), t(1))
    else {
        panic!("expected slot")
    };
    assert_eq!(retry.slot.id, a);
    assert_eq!(retry_secret.as_deref(), Some(secret_a.as_str()));
    assert_eq!(s.scheduler().summary().queued, 0, "no duplicate slot queued");

    // Same token with mismatched command or pid does not leak the release secret.
    let Response::Slot { view: bad_cmd, secret: bad_cmd_secret } =
        s.handle(ask_with("one", JobKind::Test, "cargo build", pid, Some("tok-1")), t(2))
    else {
        panic!("expected slot")
    };
    assert_eq!(bad_cmd.slot.id, a);
    assert_eq!(bad_cmd_secret, None, "mismatched command must not leak secret");

    let Response::Slot { view: bad_pid, secret: bad_pid_secret } =
        s.handle(ask_with("one", JobKind::Test, "cargo test -p hearth-core", pid + 1, Some("tok-1")), t(3))
    else {
        panic!("expected slot")
    };
    assert_eq!(bad_pid.slot.id, a);
    assert_eq!(bad_pid_secret, None, "mismatched pid must not leak secret");

    // Different client_token allocates a new slot.
    let (b, st, pos) = slot_of(s.handle(ask_with("one", JobKind::Test, "cargo test -p hearth-core", pid, Some("tok-2")), t(4)));
    assert_ne!(b, a);
    assert_eq!((st, pos), (SlotState::Queued, Some(1)));
}

#[test]
fn retrying_release_is_idempotent_without_double_learning_and_still_checks_secret() {
    let dir = TempDir::new().unwrap();
    let mut s = service(&dir, None);
    let Response::Slot { view, secret: Some(secret) } =
        s.handle(ask("one", JobKind::Test, "cargo test -p hearth-core"), t(0))
    else {
        panic!("expected slot with secret")
    };
    let a = view.slot.id;
    let usage = Usage { peak_cores: 3.0, peak_ram_mb: 2048.0, disk_mb: 500.0, secs: 120.0 };

    assert_eq!(
        s.handle(Request::Release { id: a, usage: Some(usage), secret: Some(secret.clone()) }, t(10)),
        Response::Released { id: a, state: SlotState::Done }
    );
    // Duplicate release with right secret succeeds idempotently and does not double-learn.
    assert_eq!(
        s.handle(Request::Release { id: a, usage: Some(usage), secret: Some(secret) }, t(11)),
        Response::Released { id: a, state: SlotState::Done }
    );
    // Duplicate release with wrong or missing secret is still rejected.
    for wrong in [None, Some("wrong".to_string())] {
        let r = s.handle(Request::Release { id: a, usage: None, secret: wrong }, t(12));
        assert!(matches!(&r, Response::Error { message } if message.contains("not yours")), "{r:?}");
    }

    drop(s);
    let db = HearthDb::open_path(&dir.path().join("hearth.db")).unwrap();
    let learned = db
        .load_learned_weight(&crate::anvil::cmd_key("hearth", "cargo test -p hearth-core"))
        .unwrap()
        .expect("learned weight written once");
    assert_eq!(learned.samples, 1, "retried release must not double-count usage");
}

#[test]
fn releasing_an_unknown_slot_errors_and_timed_out_retry_after_forget_is_idempotent() {
    let dir = TempDir::new().unwrap();
    let mut s = service(&dir, None);
    assert!(matches!(
        s.handle(Request::Release { id: 9999, usage: None, secret: None }, t(0)),
        Response::Error { .. }
    ));
    let Response::Slot { view, secret: Some(secret) } = s.handle(ask("one", JobKind::Test, "cargo test"), t(1)) else {
        panic!("expected slot with secret")
    };
    let a = view.slot.id;
    assert_eq!(
        s.handle(Request::TimedOut { id: a, secret: Some(secret.clone()) }, t(10)),
        Response::Released { id: a, state: SlotState::TimedOut }
    );
    // Even after the scheduler forgets the finished slot, DB lookup keeps retry idempotent.
    s.tick(t(10 + 601));
    assert!(s.scheduler().get(a).is_none());
    assert_eq!(
        s.handle(Request::TimedOut { id: a, secret: Some(secret) }, t(10 + 602)),
        Response::Released { id: a, state: SlotState::TimedOut }
    );
}

// Short-job backfill, through the service: the cap is kept from the ask, the flag is stored and shown, and both
// survive a restart.

fn backfill_service(dir: &TempDir) -> Service {
    backfill_service_with(dir, None)
}

fn backfill_service_with(dir: &TempDir, lock: Option<FakeLock>) -> Service {
    let db = HearthDb::open_path(&dir.path().join("hearth.db")).unwrap();
    let sched = Scheduler::new(Budget::for_machine(6, 16 * 1024), Policy::default())
        .with_backfill(crate::anvil::BackfillRule::on(10));
    Service::new(sched, db, Box::new(Alive), Box::new(Unknown), lock.map(|l| Box::new(l) as Box<dyn LockSource>))
        .unwrap()
        .with_job_trees(Box::new(FakeTrees::new(TreeEnd::Gone)))
}

/// A job that asks for `cores` quarters of the PC: a core and 3 GB each.
fn capped(holder: &str, cores: u32, max: u32, strict: bool) -> Request {
    let Request::RequestSlot { mut ask } = ask(holder, JobKind::Other, &format!("{holder} gate")) else { unreachable!() };
    ask.weight = Some(crate::anvil::Weight::new(cores, cores * 3 * 1024, crate::anvil::DiskLoad::Light));
    ask.max_minutes = Some(max);
    ask.strict = strict;
    Request::RequestSlot { ask }
}

#[test]
fn a_short_capped_job_is_backfilled_past_a_strict_head_shown_and_kept_across_a_restart() {
    let dir = TempDir::new().unwrap();
    let (running, head, short) = {
        let mut s = backfill_service(&dir);
        let (running, st, _) = slot_of(s.handle(capped("lore", 3, 60, false), t(0)));
        assert_eq!(st, SlotState::Running);
        let (head, st, _) = slot_of(s.handle(capped("hearth", 2, 30, true), t(1)));
        assert_eq!(st, SlotState::Queued);
        let (short, st, _) = slot_of(s.handle(capped("props", 1, 4, false), t(2)));
        assert_eq!(st, SlotState::Running, "4 minutes fit before the hour-capped job could end");
        assert!(s.scheduler().is_backfilled(short));
        let Response::Status { status } = s.handle(Request::Status, t(3)) else { panic!() };
        assert!(status.hold_of(short).unwrap().backfilled);
        assert!(!status.hold_of(running).unwrap().backfilled && !status.hold_of(head).unwrap().backfilled);
        (running, head, short)
    };
    let mut s = backfill_service(&dir);
    assert!(s.scheduler().is_backfilled(short), "the flag comes back from hearth.db");
    assert_eq!(s.scheduler().cap(running).max_minutes, Some(60));
    assert_eq!(s.scheduler().cap(head).max_minutes, Some(30));
    s.handle(Request::Release { id: short, usage: None, secret: s.secret_of(short) }, t(200));
    s.tick(t(1000));
    assert!(s.scheduler().get(short).is_none(), "forgotten by the scheduler, kept in hearth.db");
    let Response::Status { status } = s.handle(Request::Status, t(1001)) else { panic!() };
    assert!(status.hold_of(short).unwrap().backfilled, "a finished slot still says it was backfilled");
}

#[test]
fn without_backfill_the_service_keeps_the_short_job_behind_the_strict_head() {
    let dir = TempDir::new().unwrap();
    let mut s = service(&dir, None);
    slot_of(s.handle(capped("lore", 3, 60, false), t(0)));
    slot_of(s.handle(capped("hearth", 2, 30, true), t(1)));
    let (short, st, _) = slot_of(s.handle(capped("props", 1, 4, false), t(2)));
    assert_eq!(st, SlotState::Queued);
    let Response::Status { status } = s.handle(Request::Status, t(3)) else { panic!() };
    assert!(!status.hold_of(short).unwrap().backfilled);
}

#[test]
fn serve_starts_without_caps_when_they_cannot_be_read() {
    let dir = TempDir::new().unwrap();
    let db = HearthDb::open_path(&dir.path().join("hearth.db")).unwrap();
    db.conn.execute_batch("DROP TABLE anvil_slot_cap;").unwrap();
    let sched = Scheduler::new(Budget::for_machine(6, 16 * 1024), Policy::default());
    let mut s = Service::new(sched, db, Box::new(Alive), Box::new(Unknown), None).expect("serve still starts");
    let (_, st, _) = slot_of(s.handle(capped("lore", 1, 5, false), t(0)));
    assert_eq!(st, SlotState::Running, "and still grants");
}

#[test]
fn a_request_without_a_cap_leaves_no_cap_row_and_ended_slots_rows_are_pruned() {
    let dir = TempDir::new().unwrap();
    let mut s = backfill_service(&dir);
    let (capped_id, _, _) = slot_of(s.handle(capped("lore", 1, 5, false), t(0)));
    // A stale row waiting for the next id (ids are never reused, but a row must not lend a cap).
    let db = HearthDb::open_path(&dir.path().join("hearth.db")).unwrap();
    db.save_anvil_cap(capped_id + 1, &crate::anvil::SlotCap { max_minutes: Some(3), backfilled: true }).unwrap();
    let (plain, _, _) = slot_of(s.handle(ask("plain", JobKind::Other, "ls"), t(1)));
    assert_eq!(plain, capped_id + 1);
    let caps = db.load_live_anvil_caps().unwrap();
    assert_eq!(caps.get(&capped_id).and_then(|c| c.max_minutes), Some(5), "a request's cap is written");
    assert!(!caps.contains_key(&plain), "the uncapped request removed the row");
    s.handle(Request::Release { id: capped_id, usage: None, secret: s.secret_of(capped_id) }, t(2));
    assert!(db.load_live_anvil_caps().unwrap().is_empty());
    s.tick(t(3700));
    assert_eq!(db.prune_anvil_caps().unwrap(), 0, "serve's hourly prune already took the ended slot's row");
}

#[test]
fn a_requeued_backfilled_slot_is_no_longer_shown_as_backfilled() {
    let dir = TempDir::new().unwrap();
    let lock = FakeLock::default();
    let mut s = backfill_service_with(&dir, Some(lock.clone()));
    slot_of(s.handle(capped("lore", 3, 60, false), t(0)));
    slot_of(s.handle(capped("hearth", 2, 30, true), t(1)));
    let (short, st, _) = slot_of(s.handle(capped("props", 1, 4, false), t(2)));
    assert_eq!(st, SlotState::Running);
    // Its holder finds build.lock taken by hand, so it goes back in line (and nothing starts beside that lock).
    lock.set(Some("parrots 2026-12-13T18:00:03+00:00 cargo build"));
    s.handle(Request::Requeue { id: short, secret: s.secret_of(short) }, t(3));
    assert!(!s.scheduler().is_backfilled(short));
    let Response::Status { status } = s.handle(Request::Status, t(4)) else { panic!() };
    assert!(!status.hold_of(short).unwrap().backfilled);
    let db = HearthDb::open_path(&dir.path().join("hearth.db")).unwrap();
    assert_eq!(db.load_live_anvil_caps().unwrap().get(&short).map(|c| c.backfilled), Some(false));
}
