//! The service behind `hearth serve`: one scheduler, one writer to hearth.db. It answers requests and ticks once a
//! second (reap, grant, follow the outside lock). No sockets and no clock here, so it is tested directly.

use super::external_lock::{parse_lock_line, LockSource};
use super::job_tree::{JobTrees, SystemJobTrees, TreeEnd};
use super::protocol::{Request, Response, SlotAsk, SlotView, StatusView};
use crate::anvil::{
    cmd_key, resolve_weight, Event, LearnedWeight, ProcessProbe, Scheduler, SlotId, SlotRequest, SlotState, Usage,
};
use crate::db::HearthDb;
use chrono::{DateTime, Duration, Utc};
use std::cell::RefCell;
use std::collections::HashMap;

/// How long finished slots stay in memory (they stay in hearth.db).
const KEEP_FINISHED: i64 = 10 * 60;
/// A renewed lease is written to hearth.db only once it has moved this far: heartbeats come every few seconds, and
/// a 90 s lease saved every 30 s still outlives a restart.
const LEASE_SAVE_STEP: i64 = 30;
/// Read messages are kept this long (unread ones forever), checked once an hour.
const KEEP_READ_MESSAGES_DAYS: i64 = 7;
const PRUNE_EVERY_SECS: i64 = 3600;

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
    /// The lease each live slot last had in hearth.db, so heartbeats write only now and then.
    saved_lease: RefCell<HashMap<SlotId, DateTime<Utc>>>,
    /// Ends a slot's process tree before its lock line is cleared.
    trees: Box<dyn JobTrees>,
    /// When read messages were last pruned.
    pruned_at: Option<DateTime<Utc>>,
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
        sched = rebuilt;
        Ok(Self {
            sched,
            db,
            probe,
            ram,
            lock_source,
            outside: None,
            saved_lease: RefCell::new(HashMap::new()),
            pruned_at: None,
            trees: Box::new(SystemJobTrees),
        })
    }

    /// Replaces how process trees are ended (tests).
    pub fn with_job_trees(mut self, trees: Box<dyn JobTrees>) -> Self {
        self.trees = trees;
        self
    }

    pub fn scheduler(&self) -> &Scheduler {
        &self.sched
    }

    pub fn handle(&mut self, req: Request, now: DateTime<Utc>) -> Response {
        match req {
            Request::RequestSlot { ask } => {
                let id = self.request(ask, now);
                self.tick(now);
                self.view(id)
            }
            Request::Heartbeat { id } => match self.sched.heartbeat(id, now) {
                Ok(_) => {
                    self.save_lease_if_due(id);
                    self.tick(now);
                    self.view(id)
                }
                Err(e) => Response::error(e.to_string()),
            },
            Request::Release { id, usage } => match self.sched.release(id, now) {
                Ok(state) => {
                    self.save(id);
                    self.clear_lock_of(id);
                    if let (SlotState::Done, Some(u)) = (state, usage) {
                        self.learn(id, u, now);
                    }
                    self.tick(now);
                    Response::Released { id, state }
                }
                Err(e) => Response::error(e.to_string()),
            },
            Request::TimedOut { id } => match self.sched.time_out(id, now) {
                Ok(state) => {
                    self.save(id);
                    self.clear_lock_of(id);
                    self.tick(now);
                    Response::Released { id, state }
                }
                Err(e) => Response::error(e.to_string()),
            },
            Request::Status => self.status(),
            Request::Send { message } => match self.db.send_agent_message(message, now) {
                Ok(id) => Response::Sent { id },
                Err(e) => Response::error(e.to_string()),
            },
            Request::Inbox { session, all, mark_read } => match self.db.read_inbox(&session, all, mark_read, now) {
                Ok(messages) => Response::Inbox { messages },
                Err(e) => Response::error(e),
            },
            Request::Outbox { session, limit } => match self.db.sent_messages(&session, limit) {
                Ok(messages) => Response::Inbox { messages },
                Err(e) => Response::error(e),
            },
            Request::Ping | Request::Shutdown => Response::Ok,
            // Answered by the scan board in the connection loop, so a long poll never holds the service.
            Request::Snapshot { .. } => Response::error("snapshot requests go to serve's scan board"),
        }
    }

    /// Follows the outside lock, reaps, grants, and writes every slot that changed.
    pub fn tick(&mut self, now: DateTime<Utc>) {
        self.follow_outside_lock(now);
        let events = self.sched.tick(now, self.probe.as_ref(), self.ram.free_ram_mb());
        for e in events {
            if let Event::Reaped(id, _) = e {
                self.clear_lock_of(id);
            }
            let (Event::Granted(id) | Event::Reaped(id, _)) = e;
            self.save(id);
            if self.outside.as_ref().is_some_and(|(o, _)| *o == id) && !self.is_live(id) {
                self.outside = None;
            }
        }
        self.sched.forget_finished(now - Duration::seconds(KEEP_FINISHED));
        if self.pruned_at.is_none_or(|t| now - t >= Duration::seconds(PRUNE_EVERY_SECS)) {
            self.pruned_at = Some(now);
            let _ = self.db.prune_read_messages(now - Duration::days(KEEP_READ_MESSAGES_DAYS));
        }
    }

    /// After the PC slept or serve stalled for `lost`, moves every live lease past the pause before anything is
    /// reaped (and saves them, so a restart right after keeps them). Called by serve's ticker, which knows a pause.
    pub fn forgive_pause(&mut self, lost: Duration) {
        for id in self.sched.forgive_pause(lost) {
            self.save(id);
        }
    }

    fn request(&mut self, ask: SlotAsk, now: DateTime<Utc>) -> SlotId {
        let learned = self.db.load_learned_weight(&cmd_key(&ask.repo, &ask.command)).ok().flatten();
        let weight = resolve_weight(ask.weight, learned.as_ref(), ask.kind);
        let expected_secs =
            ask.expected_secs.or_else(|| learned.as_ref().filter(|l| l.is_trusted()).map(LearnedWeight::expected_secs));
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

    /// A slot that ended may have left the lock it wrote. Its own line is cleared, and only once its whole process
    /// tree is confirmed gone; otherwise the lock stays, so nothing starts beside a build that is still running.
    fn clear_lock_of(&self, id: SlotId) {
        let Some(src) = &self.lock_source else { return };
        if !src.held_by_slot(id) {
            return;
        }
        let pid = self.sched.get(id).map_or(0, |s| s.pid);
        if self.trees.end_tree(id, pid) == TreeEnd::Gone {
            src.remove_if_slot(id);
        }
    }

    fn follow_outside_lock(&mut self, now: DateTime<Utc>) {
        let Some(src) = &self.lock_source else { return };
        let text = src.read().map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
        let same = matches!((&self.outside, &text), (Some((_, old)), Some(new)) if old == new);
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
        if let Some((id, _)) = self.outside.take() {
            if self.sched.release(id, now).is_ok() {
                self.save(id);
            }
        }
        if let Some(t) = text {
            let (req, since) = parse_lock_line(&t);
            let id = self.sched.hold_external(req, since, now);
            self.save(id);
            self.outside = Some((id, t));
        }
    }

    fn status(&self) -> Response {
        let slots = match self.db.list_anvil_slots() {
            Ok(s) => s,
            Err(e) => return Response::error(e),
        };
        let slots = slots.into_iter().map(|slot| SlotView { position: self.sched.position(slot.id), slot }).collect();
        Response::Status {
            status: StatusView {
                summary: self.sched.summary(),
                slots,
                unread: self.db.unread_message_counts().unwrap_or_default(),
            },
        }
    }

    fn view(&self, id: SlotId) -> Response {
        match self.sched.get(id) {
            Some(slot) => Response::Slot { view: SlotView { slot: slot.clone(), position: self.sched.position(id) } },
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
}
