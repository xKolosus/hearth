//! The service behind `hearth serve`: one scheduler, one writer to hearth.db. It answers requests and ticks while
//! a slot is live (reap, grant, follow the outside lock). No sockets and no clock here, so it is tested directly.
//! Mailbox requests are answered by `mail_desk`; process trees are ended off its lock by `tree_ender`.

use super::build_lock::written_by_anvil;
use super::external_lock::{parse_lock_line, LockSource};
use super::focus_notes::{self, Moment};
use super::job_tree::{JobTrees, SystemJobTrees, TreeEnd};
use super::mail_desk;
use super::phone_lease::PhoneLeaseBook;
use super::protocol::{HoldAge, Request, Response, SlotAsk, SlotView, StatusView};
use super::tree_ender::{EndOn, TreeEnder};
use crate::anvil::{
    check_release, cmd_key, expected_run_secs, resolve_weight, Event, Focus, FocusBook, LearnedWeight, ProcessProbe,
    ReleaseCheck, SchedError, Scheduler, SlotId, SlotRequest, SlotState, Usage,
};
use crate::db::HearthDb;
use crate::gateway::QueueView;
use crate::mailbox::{SenderCheck, SenderRegistry};
use crate::os::{pid_state, random_token};
use chrono::{DateTime, Duration, Utc};
use std::cell::RefCell;
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// How long finished slots stay in memory (they stay in hearth.db).
const KEEP_FINISHED: i64 = 10 * 60;
/// A renewed lease is written to hearth.db only once it has moved this far: heartbeats come every few seconds, and
/// a 90 s lease saved every 30 s still outlives a restart.
const LEASE_SAVE_STEP: i64 = 30;
/// Read messages are kept this long (unread ones forever), checked once an hour.
const KEEP_READ_MESSAGES_DAYS: i64 = 7;
const PRUNE_EVERY_SECS: i64 = 3600;
/// With a live slot serve ticks every second: silence longer than this means the PC slept or serve stalled.
const PAUSE_SECS: i64 = 5;

/// The RAM the OS reports free, for the scheduler's side-by-side check.
pub trait FreeRam: Send {
    fn free_ram_mb(&self) -> Option<u32>;
}

pub struct SystemRam;

impl FreeRam for SystemRam {
    fn free_ram_mb(&self) -> Option<u32> {
        crate::os::free_ram_mb()
    }
}

pub struct Service {
    sched: Scheduler,
    db: HearthDb,
    probe: Box<dyn ProcessProbe + Send>,
    ram: Box<dyn FreeRam>,
    lock_source: Option<Box<dyn LockSource>>,
    /// The slot standing for the outside lock, and the lock text it was made from.
    outside: Option<(SlotId, String)>,
    /// When a hand-written outside lock was last seen gone, while its hold is kept for the handoff.
    outside_gone_at: Option<DateTime<Utc>>,
    /// How long a hand-written lock's hold outlives its file (anvil.json's `lock_handoff_secs`; none by default).
    lock_handoff: Duration,
    /// The lease each live slot last had in hearth.db, so heartbeats write only now and then.
    saved_lease: RefCell<HashMap<SlotId, DateTime<Utc>>>,
    /// Ends a slot's process tree, off the service's lock, before its lock line is cleared.
    ender: TreeEnder,
    /// Which agent process speaks for which session (mailbox senders).
    senders: SenderRegistry,
    /// When read messages were last pruned.
    pruned_at: Option<DateTime<Utc>>,
    /// Slots that started by backfill, live or recently finished, for `hearth anvil`: loaded once at start from
    /// hearth.db, then kept here, so a status never reads the table.
    backfilled: HashSet<SlotId>,
    /// Rises when mail was sent or read.
    mail_moves: u64,
    /// The focus as hearth.db has it, so a tick writes it only when it changed.
    saved_focus: FocusBook,
    /// When the ticker or a request last came. `None` until something ticks this service.
    awake_at: Option<DateTime<Utc>>,
    /// A job came to wait or to run since this was last asked for: programs that only wait for a message are in its way.
    needs_room: bool,
    /// Which session uses which phone. Only in memory, and no reason to tick: a lease outlives no restart.
    phone_leases: PhoneLeaseBook,
}

impl Service {
    /// Rebuilds the scheduler from hearth.db's live slots; ids continue past every stored one.
    pub fn new(
        mut sched: Scheduler,
        db: HearthDb,
        probe: Box<dyn ProcessProbe + Send>,
        ram: Box<dyn FreeRam>,
        lock_source: Option<Box<dyn LockSource>>,
    ) -> Result<Self, String> {
        let live = db.load_live_anvil_slots()?;
        let mut rebuilt = Scheduler::from_slots(sched.budget(), sched.policy(), live);
        rebuilt.reserve_ids_through(db.max_anvil_slot_id());
        for (id, order) in db.load_live_anvil_orders()? {
            rebuilt.set_order(id, order);
        }
        // Caps only refine backfill: one that cannot be read must not keep serve from starting.
        let caps = db.load_live_anvil_caps().unwrap_or_else(|e| {
            eprintln!("hearth serve: slot caps not loaded, starting without them: {e}");
            HashMap::new()
        });
        let backfilled = caps.iter().filter(|(_, c)| c.backfilled).map(|(id, _)| *id).collect();
        for (id, cap) in caps {
            rebuilt.set_cap(id, cap);
        }
        // A focus that cannot be read must not keep serve from starting either: the queue is then as without one.
        let book = db.load_anvil_focus().unwrap_or_else(|e| {
            eprintln!("hearth serve: the focus was not loaded, starting without it: {e}");
            FocusBook::default()
        });
        let projects = db.load_live_anvil_projects().unwrap_or_else(|e| {
            eprintln!("hearth serve: the slots' projects were not loaded: {e}");
            HashMap::new()
        });
        for (id, project) in projects {
            rebuilt.set_project(id, project);
        }
        rebuilt.set_focus_book(book.clone());
        sched = rebuilt.with_night(sched.night()).with_backfill(sched.backfill());
        Ok(Self {
            sched,
            db,
            probe,
            ram,
            lock_source,
            outside: None,
            outside_gone_at: None,
            lock_handoff: Duration::zero(),
            saved_lease: RefCell::new(HashMap::new()),
            pruned_at: None,
            mail_moves: 0,
            awake_at: None,
            needs_room: false,
            phone_leases: PhoneLeaseBook::default(),
            saved_focus: book,
            backfilled,
            ender: TreeEnder::new(Arc::new(SystemJobTrees), EndOn::HelperThread),
            senders: SenderRegistry::default(),
        })
    }

    /// Takes the settings as they are now; the next tick grants by them.
    pub(super) fn follow(&mut self, rules: &super::rules::Rules) {
        self.sched.set_rules(rules.night, rules.budget, rules.keep_ram_mb, rules.backfill);
    }

    /// Keeps a hand-written lock's hold `secs` after its file goes (serve passes anvil.json's `lock_handoff_secs`).
    pub fn with_lock_handoff(mut self, secs: u32) -> Self {
        self.lock_handoff = Duration::seconds(i64::from(secs));
        self
    }

    /// Replaces how process trees are ended, on the caller's thread so tests see a fixed order.
    pub fn with_job_trees(self, trees: Box<dyn JobTrees>) -> Self {
        self.with_tree_ender(Arc::from(trees), EndOn::CallerThread)
    }

    /// Replaces how and where process trees are ended (tests).
    pub fn with_tree_ender(mut self, trees: Arc<dyn JobTrees>, on: EndOn) -> Self {
        self.ender = TreeEnder::new(trees, on);
        self
    }

    pub fn scheduler(&self) -> &Scheduler {
        &self.sched
    }

    pub fn handle(&mut self, req: Request, now: DateTime<Utc>) -> Response {
        self.notice_pause(now);
        // First: a job asked for after the end was never held by it.
        self.end_focus_when_due(now);
        match req {
            Request::RequestSlot { ask } => {
                let client_token = ask
                    .client_token
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                if let Some(ref tok) = client_token {
                    if let Some(existing_id) =
                        self.db.slot_by_request_token(&ask.holder, tok).ok().flatten()
                    {
                        let existing = self
                            .sched
                            .get(existing_id)
                            .cloned()
                            .or_else(|| self.db.load_anvil_slot(existing_id).ok().flatten());
                        if let Some(slot) = existing {
                            let within_window = slot.state.is_live()
                                || slot
                                    .ended_at
                                    .is_none_or(|e| now - e <= Duration::seconds(KEEP_FINISHED));
                            if within_window {
                                self.tick(now);
                                let slot = self
                                    .sched
                                    .get(existing_id)
                                    .cloned()
                                    .or_else(|| self.db.load_anvil_slot(existing_id).ok().flatten())
                                    .unwrap_or(slot);
                                let secret = if slot.holder == ask.holder
                                    && slot.command == ask.command
                                    && slot.pid == ask.pid
                                {
                                    self.db.release_secret(existing_id).ok().flatten()
                                } else {
                                    None
                                };
                                return Response::Slot {
                                    view: SlotView {
                                        slot,
                                        position: self.sched.position(existing_id),
                                        deferred: self.sched.deferral(existing_id, now),
                                        waits_for: self.sched.waits_for(existing_id, now),
                                    },
                                    secret,
                                };
                            }
                        }
                    }
                }
                // Made first: a slot is never granted that its holder could not end.
                let secret = match random_token() {
                    Ok(s) => s,
                    Err(e) => return Response::error(e),
                };
                let holder = ask.holder.clone();
                let id = self.request(ask, now);
                if let Err(e) = self.db.save_release_secret(id, &secret) {
                    let _ = self.sched.release(id, now);
                    self.save(id);
                    return Response::error(e);
                }
                if let Some(ref tok) = client_token {
                    if let Err(e) = self.db.save_request_token(&holder, tok, id) {
                        let _ = self.sched.release(id, now);
                        self.save(id);
                        return Response::error(e);
                    }
                }
                self.tick(now);
                match self.view(id, now) {
                    Response::Slot { view, .. } => Response::Slot { view, secret: Some(secret) },
                    other => other,
                }
            }
            Request::Heartbeat { id } => match self.sched.heartbeat(id, now) {
                Ok(_) => {
                    self.save_lease_if_due(id);
                    self.tick(now);
                    self.view(id, now)
                }
                Err(e) => Response::error(e.to_string()),
            },
            Request::Release { id, usage, secret } => {
                if let Err(refused) = self.check_holder(id, secret.as_deref()) {
                    return refused;
                }
                match self.sched.release(id, now) {
                    Ok(state) => {
                        self.save(id);
                        self.clear_lock_of(id);
                        if let (SlotState::Done, Some(u)) = (state, usage) {
                            self.learn(id, u, now);
                        }
                        self.tick(now);
                        Response::Released { id, state }
                    }
                    Err(SchedError::NotLive(id, existing_state)) => {
                        Response::Released { id, state: existing_state }
                    }
                    Err(SchedError::UnknownSlot(id)) => {
                        match self.db.load_anvil_slot(id).ok().flatten() {
                            Some(slot) if !slot.state.is_live() => {
                                Response::Released { id, state: slot.state }
                            }
                            _ => Response::error(format!("no slot {id}")),
                        }
                    }
                }
            }
            Request::TimedOut { id, ref secret } | Request::Failed { id, ref secret, .. } => {
                if let Err(refused) = self.check_holder(id, secret.as_deref()) {
                    return refused;
                }
                let ended = match &req {
                    Request::Failed { reason, .. } => self.sched.fail(id, reason, now),
                    _ => self.sched.time_out(id, now),
                };
                match ended {
                    Ok(state) => {
                        self.save(id);
                        self.clear_lock_of(id);
                        self.tick(now);
                        Response::Released { id, state }
                    }
                    Err(SchedError::NotLive(id, existing_state)) => {
                        Response::Released { id, state: existing_state }
                    }
                    Err(SchedError::UnknownSlot(id)) => {
                        match self.db.load_anvil_slot(id).ok().flatten() {
                            Some(slot) if !slot.state.is_live() => {
                                Response::Released { id, state: slot.state }
                            }
                            _ => Response::error(format!("no slot {id}")),
                        }
                    }
                }
            }
            Request::Requeue { id, secret } => {
                if let Err(refused) = self.check_holder(id, secret.as_deref()) {
                    return refused;
                }
                // Its own line in build.lock would hold the machine against it: it must release instead.
                if self.lock_source.as_ref().is_some_and(|src| src.held_by_slot(id)) {
                    return Response::error(format!("slot {id} holds the build lock: release it, not requeue"));
                }
                match self.sched.requeue(id, now) {
                    Ok(()) => {
                        self.save(id);
                        // Back in line it is no longer backfilled (the scheduler cleared its flag).
                        if self.backfilled.remove(&id) {
                            let _ = self.db.save_anvil_cap(id, &self.sched.cap(id));
                        }
                        self.tick(now);
                        self.view(id, now)
                    }
                    Err(e) => Response::error(e.to_string()),
                }
            }
            Request::Status => {
                // An idle serve does not tick, so the outside lock is looked at when someone asks.
                self.follow_outside_lock(now);
                self.status(now)
            }
            Request::SetFocus { focus } => match focus.checked(now) {
                Ok(focus) => {
                    self.sched.set_focus(focus.clone(), now);
                    self.tell_waiting(Moment::Set, &focus, now);
                    self.tick(now);
                    Response::Focus { focus: Some(focus) }
                }
                Err(why) => Response::error(why),
            },
            Request::EndFocus => match self.sched.end_focus(now) {
                Some(focus) => {
                    self.tell_waiting(Moment::Ended, &focus, now);
                    self.tick(now);
                    Response::Focus { focus: None }
                }
                None => Response::error("no project goes first right now"),
            },
            Request::Focus => Response::Focus { focus: self.sched.focus().cloned() },
            req @ (Request::Send { .. } | Request::MarkRead { .. }) => {
                self.mail_moves += 1;
                mail_desk::handle(&self.db, &mut self.senders, self.probe.as_ref(), req, now)
            }
            req @ (Request::Register { .. }
            | Request::Inbox { .. }
            | Request::Message { .. }
            | Request::Outbox { .. }) => mail_desk::handle(&self.db, &mut self.senders, self.probe.as_ref(), req, now),
            // Token-only by design: only Cosmin's own CLI holds the token (`hearth serve --stop`).
            Request::Ping | Request::Shutdown => Response::Ok,
            // Answered by the scan board in the connection loop, so a long poll never holds the service.
            Request::Snapshot { .. } => Response::error("snapshot requests go to serve's scan board"),
            // The loop answers these two as well: they ask for nothing that changes the queue.
            Request::ReadQueue { all } => match self.read_queue(all, now) {
                Some(queue) => Response::Queue { queue: Box::new(queue) },
                None => Response::error("the queue cannot be read now"),
            },
            Request::Gateway { .. } => Response::error("the gateway is not the queue's"),
            Request::PhoneAcquire { device, holder, seconds } => {
                match self.phone_leases.acquire(&device, holder, seconds, now, pid_state) {
                    Ok((lease, yours)) => Response::PhoneLease { lease, yours },
                    Err(why) => Response::error(why),
                }
            }
            Request::PhoneRelease { device, holder } => match self.phone_leases.release(&device, holder, now, pid_state) {
                Ok(()) => Response::Ok,
                Err(why) => Response::error(why),
            },
            Request::PhoneLeases => Response::PhoneLeases { leases: self.phone_leases.leases(now, pid_state) },
        }
    }

    /// Follows the outside lock, reaps, grants, and writes every slot that changed.
    pub fn tick(&mut self, now: DateTime<Utc>) {
        self.clear_ended_trees();
        self.end_focus_when_due(now);
        self.follow_outside_lock(now);
        let events = self.sched.tick(now, self.probe.as_ref(), self.ram.free_ram_mb());
        self.save_focus(&events);
        for e in events {
            if let Event::Reaped(id, _) = e {
                self.clear_lock_of(id);
            }
            if let Event::Granted(id) = e {
                self.needs_room = true;
                if self.sched.is_backfilled(id) {
                    self.backfilled.insert(id);
                    let _ = self.db.save_anvil_cap(id, &self.sched.cap(id));
                }
            }
            let (Event::Granted(id) | Event::Reaped(id, _)) = e;
            self.save(id);
            if self.outside.as_ref().is_some_and(|(o, _)| *o == id) && !self.is_live(id) {
                self.outside = None;
            }
        }
        self.clear_ended_trees();
        self.sched.forget_finished(now - Duration::seconds(KEEP_FINISHED));
        if self.pruned_at.is_none_or(|t| now - t >= Duration::seconds(PRUNE_EVERY_SECS)) {
            self.pruned_at = Some(now);
            let _ = self.db.prune_read_messages(now - Duration::days(KEEP_READ_MESSAGES_DAYS));
            let keep_since = now - Duration::seconds(KEEP_FINISHED);
            let _ = self.db.prune_release_secrets_before(keep_since);
            let _ = self.db.prune_request_tokens_before(keep_since);
            let _ = self.db.prune_anvil_orders();
            let _ = self.db.prune_anvil_caps();
            let _ = self.db.prune_anvil_projects();
            // Remembered as long as `hearth anvil` lists the slot.
            if let Ok(listed) = self.db.list_anvil_slots() {
                let listed: HashSet<SlotId> = listed.iter().map(|s| s.id).collect();
                self.backfilled.retain(|id| listed.contains(id));
            }
        }
    }

    /// Ends the focus once its time has come, and says so to the sessions with a waiting job.
    fn end_focus_when_due(&mut self, now: DateTime<Utc>) {
        if let Some(over) = self.sched.expire_focus(now) {
            self.tell_waiting(Moment::Ended, &over, now);
            self.save_focus(&[]);
        }
    }

    /// One message in the agents' own chat to each session with a waiting job.
    fn tell_waiting(&mut self, moment: Moment, focus: &Focus, now: DateTime<Utc>) {
        let ends_at = self.sched.night().local_time(focus.until).format("%H:%M").to_string();
        for note in focus_notes::notes(moment, focus, &ends_at, &self.sched) {
            // A full inbox refuses it: the queue still shows the same to whoever looks.
            if self.db.send_agent_message_as(note, SenderCheck::Checked, now).is_ok() {
                self.mail_moves += 1;
            }
        }
    }

    /// Writes the focus when it changed, and how often each waiting job was passed when some started in one.
    fn save_focus(&mut self, events: &[Event]) {
        if self.sched.focus_book() != &self.saved_focus && self.db.save_anvil_focus(self.sched.focus_book()).is_ok() {
            self.saved_focus = self.sched.focus_book().clone();
        }
        if self.sched.focus().is_some() && events.iter().any(|e| matches!(e, Event::Granted(_))) {
            for slot in self.sched.queued() {
                let project = self.sched.project(slot.id);
                if project.passed > 0 {
                    let _ = self.db.save_anvil_project(slot.id, &project);
                }
            }
        }
    }

    /// Whether a job came since this was last asked. The ticker then makes room for it (`holder::warm`), as that means
    /// talking to other programs.
    pub(super) fn take_needs_room(&mut self) -> bool {
        std::mem::take(&mut self.needs_room)
    }

    /// The folder hearth.db is in: Hearth's own.
    pub(super) fn state_dir(&self) -> Option<PathBuf> {
        self.db.conn.path().and_then(|db| Path::new(db).parent()).filter(|dir| !dir.as_os_str().is_empty()).map(Path::to_path_buf)
    }

    /// Whether anything can change with time alone: a live slot (its lease, its process, the queue) or a tree
    /// still being ended. Without either, serve's ticker sleeps until a request or the lock file wakes it.
    pub fn wants_ticks(&self) -> bool {
        self.sched.live().next().is_some() || self.ender.is_busy()
    }

    /// Whether a running slot asked for the whole machine (a benchmark): background chores wait for it.
    pub fn exclusive_running(&self) -> bool {
        self.sched.running().any(|s| s.weight.exclusive)
    }

    /// Only the holder ends a slot: the secret `RequestSlot` handed it must match.
    fn check_holder(&self, id: SlotId, presented: Option<&str>) -> Result<(), Response> {
        let stored = self.db.release_secret(id).map_err(Response::error)?;
        match check_release(stored.as_deref(), presented) {
            ReleaseCheck::Allowed => Ok(()),
            ReleaseCheck::WrongSecret => {
                Err(Response::error(format!("slot {id} is not yours: only the holder's release secret ends it")))
            }
        }
    }

    /// From now on this service is ticked every second while a slot is live, so silence means a pause.
    pub(super) fn watch_for_pauses(&mut self, now: DateTime<Utc>) {
        self.awake_at = Some(now);
    }

    /// After the PC slept or serve stalled, moves every live lease past the pause (and saves them, so a restart right
    /// after keeps them). Whoever comes first calls it, the ticker or a request, before anything is reaped. After an
    /// idle time no slot is live, so nothing moves.
    pub(super) fn notice_pause(&mut self, now: DateTime<Utc>) {
        let Some(last) = self.awake_at else { return };
        self.awake_at = Some(now.max(last));
        if now - last > Duration::seconds(PAUSE_SECS) {
            for id in self.sched.forgive_pause(now - last) {
                self.save(id);
            }
        }
    }

    fn request(&mut self, ask: SlotAsk, now: DateTime<Utc>) -> SlotId {
        self.needs_room = true;
        let learned = self.db.load_learned_weight(&cmd_key(&ask.repo, &ask.command)).ok().flatten();
        let weight = resolve_weight(ask.weight, learned.as_ref(), ask.kind);
        let expected_secs =
            ask.expected_secs.or_else(|| learned.as_ref().filter(|l| l.is_trusted()).map(LearnedWeight::expected_secs));
        let order = ask.order();
        // The night decision is made once, now, and kept on the slot: queued jobs keep it whatever the config says later.
        let night = self.sched.night();
        let long = night.is_long_exclusive(&weight, expected_run_secs(ask.expected_secs, learned.as_ref(), ask.max_minutes));
        let (night_only, night_skip) = (long && !ask.now, ask.now);
        let max_minutes = ask.max_minutes;
        let (session, name, folder) = (ask.session, ask.name, ask.folder);
        let id = self.sched.request(
            SlotRequest {
                holder: ask.holder,
                provider: ask.provider,
                repo: ask.repo,
                command: ask.command,
                kind: ask.kind,
                weight,
                pid: ask.pid,
                expected_secs,
            },
            now,
        );
        self.sched.set_session(id, session);
        self.sched.set_name(id, name.as_deref());
        self.sched.set_order(id, order);
        self.sched.set_night(id, night_only, night_skip);
        self.sched.set_max_minutes(id, max_minutes);
        self.sched.set_folder(id, folder);
        let project = self.sched.project(id);
        if !project.is_default() {
            let _ = self.db.save_anvil_project(id, &project);
        }
        if !order.is_default() {
            let _ = self.db.save_anvil_order(id, &order);
        }
        // Ids are never reused, but a stale row for this id must not lend it a cap it did not ask for.
        let _ = match max_minutes {
            Some(_) => self.db.save_anvil_cap(id, &self.sched.cap(id)),
            None => self.db.delete_anvil_cap(id),
        };
        self.save(id);
        id
    }

    fn learn(&mut self, id: SlotId, u: Usage, now: DateTime<Utc>) {
        let Some(slot) = self.sched.get(id) else { return };
        let key = cmd_key(&slot.repo, &slot.command);
        let next = match self.db.load_learned_weight(&key).ok().flatten() {
            Some(mut l) => {
                l.observe(u, now);
                l
            }
            None => LearnedWeight::first(&key, u, now),
        };
        let _ = self.db.save_learned_weight(&next);
    }

    /// A slot that ended may have left the lock it wrote. Its tree is ended on a helper thread; its own line is
    /// cleared once that tree is confirmed gone (see [`Service::clear_ended_trees`]). Until then, and if it is never
    /// confirmed, the lock stays, so nothing starts beside a build that is still running.
    fn clear_lock_of(&mut self, id: SlotId) {
        let Some(src) = &self.lock_source else { return };
        if !src.held_by_slot(id) {
            return;
        }
        let pid = self.sched.get(id).map_or(0, |s| s.pid);
        self.ender.begin(id, pid);
        self.clear_ended_trees();
    }

    /// Clears the lock line of every slot whose tree was confirmed gone since last time.
    fn clear_ended_trees(&mut self) {
        let Some(src) = &self.lock_source else { return };
        for ended in self.ender.finished() {
            if ended.end == TreeEnd::Gone {
                src.remove_if_slot(ended.id);
            }
        }
    }

    fn follow_outside_lock(&mut self, now: DateTime<Utc>) {
        let Some(src) = &self.lock_source else { return };
        let text = src.read().map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
        let same = matches!((&self.outside, &text), (Some((_, old)), Some(new)) if old == new);
        if text.is_some() {
            self.outside_gone_at = None;
        }
        if same {
            if let Some((id, _)) = &self.outside {
                let id = *id;
                if self.sched.heartbeat(id, now).is_ok() {
                    self.save_lease_if_due(id);
                    return;
                }
                // Its slot was reaped (a restart): hold it again below.
            }
        }
        if text.is_none() && self.in_handoff(now) {
            return;
        }
        self.outside_gone_at = None;
        if let Some((id, _)) = self.outside.take() {
            if self.sched.release(id, now).is_ok() {
                self.save(id);
            }
        }
        if let Some(t) = text {
            let (req, since) = parse_lock_line(&t);
            let id = self.sched.hold_external(req, since, now);
            self.needs_room = true;
            self.save(id);
            // A secret nobody is given: the lock file's hold ends only when the file does.
            if let Ok(secret) = random_token() {
                let _ = self.db.save_release_secret(id, &secret);
            }
            self.outside = Some((id, t));
        }
    }

    /// Whether a hand-written lock that just went still holds the machine for its handoff: a session waiting on the
    /// file by hand gets the time to take it before a queued `--build-lock` run is granted. A line Anvil wrote has
    /// no handoff; its slot's queue already ordered who comes next.
    fn in_handoff(&mut self, now: DateTime<Utc>) -> bool {
        let Some((id, old)) = &self.outside else { return false };
        if self.lock_handoff <= Duration::zero() || written_by_anvil(old) {
            return false;
        }
        let id = *id;
        let gone_at = *self.outside_gone_at.get_or_insert(now);
        if now - gone_at >= self.lock_handoff || self.sched.heartbeat(id, now).is_err() {
            return false;
        }
        self.save_lease_if_due(id);
        true
    }

    /// Anvil's status without side effects (no outside-lock following): for read-only observers such as the gateway.
    pub fn read_status(&self, now: DateTime<Utc>) -> Option<StatusView> {
        match self.status(now) {
            Response::Status { status } => Some(status),
            _ => None,
        }
    }

    /// The queue for the gateway, read as [`Service::read_status`] does. Without `all`, only what tells whether it changed.
    pub fn read_queue(&self, all: bool, now: DateTime<Utc>) -> Option<QueueView> {
        let status = if all { Some(self.read_status(now)?) } else { None };
        let live = self.sched.live().map(|slot| (slot.clone(), self.sched.position(slot.id))).collect();
        Some(QueueView { status, live, folders: self.job_folders().ok()?.into_iter().collect() })
    }

    /// Another number whenever a job joined, started, moved in line or ended, a focus was set or ended, or mail was
    /// sent or read.
    pub fn queue_stamp(&self) -> u64 {
        let mut h = DefaultHasher::new();
        self.mail_moves.hash(&mut h);
        self.sched.focus().map(|f| (&f.project, f.until, f.only)).hash(&mut h);
        for slot in self.sched.live() {
            (slot.id, slot.state, self.sched.position(slot.id)).hash(&mut h);
        }
        h.finish()
    }

    /// The main folder of the repository each job runs in, where known: of the live jobs and the last finished ones.
    fn job_folders(&self) -> Result<HashMap<SlotId, String>, String> {
        let mut folders = self.db.load_anvil_folders()?;
        folders.extend(self.sched.slots().iter().filter_map(|s| Some((s.id, self.sched.project(s.id).folder?))));
        Ok(folders)
    }

    fn status(&self, now: DateTime<Utc>) -> Response {
        let slots = match self.db.list_anvil_slots() {
            Ok(s) => s,
            Err(e) => return Response::error(e),
        };
        let holds = slots
            .iter()
            .map(|slot| HoldAge { backfilled: self.backfilled.contains(&slot.id), ..HoldAge::of(slot, now) })
            .collect();
        let slots = slots
            .into_iter()
            .map(|slot| {
                let position = self.sched.position(slot.id);
                let deferred = self.sched.deferral(slot.id, now);
                let waits_for = self.sched.waits_for(slot.id, now);
                SlotView { slot, position, deferred, waits_for }
            })
            .collect();
        Response::Status {
            status: StatusView {
                summary: self.sched.summary(),
                slots,
                unread: self.db.unread_message_counts().unwrap_or_default(),
                holds,
            },
        }
    }

    fn view(&self, id: SlotId, now: DateTime<Utc>) -> Response {
        match self.sched.get(id) {
            Some(slot) => Response::Slot {
                view: SlotView {
                    slot: slot.clone(),
                    position: self.sched.position(id),
                    deferred: self.sched.deferral(id, now),
                    waits_for: self.sched.waits_for(id, now),
                },
                secret: None,
            },
            None => Response::error(format!("no slot {id}")),
        }
    }

    fn is_live(&self, id: SlotId) -> bool {
        self.sched.get(id).is_some_and(|s| s.state.is_live())
    }

    fn save(&self, id: SlotId) {
        if let Some(slot) = self.sched.get(id) {
            if self.db.save_anvil_slot(slot).is_ok() {
                let mut saved = self.saved_lease.borrow_mut();
                if slot.state.is_live() {
                    saved.insert(id, slot.lease_expires_at);
                } else {
                    saved.remove(&id);
                }
            }
        }
    }

    /// Writes a renewed lease only once it has moved [`LEASE_SAVE_STEP`] past the stored one.
    fn save_lease_if_due(&self, id: SlotId) {
        let Some(slot) = self.sched.get(id) else { return };
        let stored = self.saved_lease.borrow().get(&id).copied();
        if stored.is_none_or(|t| slot.lease_expires_at - t >= Duration::seconds(LEASE_SAVE_STEP)) {
            self.save(id);
        }
    }

    /// Writes to hearth.db so far, for tests: (slot id, lease stored).
    #[cfg(test)]
    pub(crate) fn stored_lease(&self, id: SlotId) -> Option<DateTime<Utc>> {
        self.saved_lease.borrow().get(&id).copied()
    }

    /// The release secret `RequestSlot` handed slot `id`'s holder (tests).
    #[cfg(test)]
    pub(crate) fn secret_of(&self, id: SlotId) -> Option<String> {
        self.db.release_secret(id).ok().flatten()
    }
}
