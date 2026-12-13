//! `hearth serve`'s behaviour without sockets: a temp hearth.db, fake processes, fake RAM and a fake lock file.

use super::external_lock::LockSource;
use super::job_tree::{JobTrees, TreeEnd};
use super::protocol::{Request, Response, SlotAsk};
use super::service::{FreeRam, Service};
use crate::anvil::{Budget, JobKind, Policy, ProcessProbe, Scheduler, SlotState, Usage};
use crate::db::HearthDb;
use crate::mailbox::NewMessage;
use chrono::{DateTime, Duration, TimeZone, Utc};
use std::sync::{Arc, Mutex};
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
    Request::RequestSlot {
        ask: SlotAsk {
            holder: holder.into(),
            provider: None,
            repo: "hearth".into(),
            command: command.into(),
            kind,
            weight: None,
            pid: std::process::id(),
            expected_secs: None,
        },
    }
}

fn slot_of(r: Response) -> (u64, SlotState, Option<usize>) {
    match r {
        Response::Slot { view } => (view.slot.id, view.slot.state, view.position),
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
    let r = s.handle(Request::Release { id: a, usage: Some(usage) }, t(60));
    assert_eq!(r, Response::Released { id: a, state: SlotState::Done });
    assert_eq!(slot_of(s.handle(Request::Heartbeat { id: b }, t(61))).1, SlotState::Running);

    // One sample is not trusted yet; a second run makes the learned weight count.
    s.handle(Request::Release { id: b, usage: Some(usage) }, t(120));
    let (c, _, _) = slot_of(s.handle(ask("three", JobKind::Test, "cargo test -p hearth-core"), t(121)));
    let slot = s.scheduler().get(c).unwrap();
    assert_eq!((slot.weight.cores, slot.weight.ram_mb, slot.expected_secs), (4, 2875, Some(300)));
    assert!(matches!(s.handle(Request::Release { id: a, usage: None }, t(122)), Response::Error { .. }));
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
        s.handle(Request::Release { id: a, usage: None }, t(5));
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
    };
    assert!(matches!(s.handle(Request::Send { message: msg }, t(0)), Response::Sent { .. }));
    let Response::Inbox { messages } =
        s.handle(Request::Inbox { session: "neon-1".into(), all: false, mark_read: true }, t(1))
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
    s.handle(Request::Release { id, usage: None }, t(40));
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
    };
    s.handle(Request::Send { message: note("read") }, t(0));
    s.handle(Request::Inbox { session: "neon-1".into(), all: false, mark_read: true }, t(1));
    s.handle(Request::Send { message: note("unread") }, t(2));
    let eight_days = 8 * 24 * 3600;
    s.tick(t(eight_days));
    let Response::Inbox { messages } =
        s.handle(Request::Inbox { session: "neon-1".into(), all: true, mark_read: false }, t(eight_days + 1))
    else {
        panic!()
    };
    assert_eq!(messages.iter().map(|m| m.body.as_str()).collect::<Vec<_>>(), vec!["unread"]);
}

#[test]
fn a_run_stopped_at_its_cap_is_stored_as_timed_out_and_the_queue_moves_on() {
    let dir = TempDir::new().unwrap();
    let mut s = service(&dir, None);
    let (a, _, _) = slot_of(s.handle(ask("one", JobKind::Test, "cargo test"), t(0)));
    let (b, _, _) = slot_of(s.handle(ask("two", JobKind::Test, "cargo test"), t(1)));
    assert_eq!(s.handle(Request::TimedOut { id: a }, t(30)), Response::Released { id: a, state: SlotState::TimedOut });
    assert_eq!(slot_of(s.handle(Request::Heartbeat { id: b }, t(31))).1, SlotState::Running);
    assert!(matches!(s.handle(Request::TimedOut { id: a }, t(32)), Response::Error { .. }));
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
    s.handle(Request::TimedOut { id: a }, t(30));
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
    s.handle(Request::Release { id: c, usage: None }, t(301));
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
    s.handle(Request::Release { id: b, usage: None }, t(202));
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
