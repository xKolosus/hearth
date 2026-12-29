//! The Anvil scheduler: pure state, no clock and no OS. The caller passes the time, a way to ask whether a process
//! is alive, and the RAM free right now; the scheduler grants, queues and reaps slots against the budget.

use super::backfill::{BackfillRule, SlotCap, HEAD_AGING_MINUTES, LONG_HEAD_MINUTES};
use super::budget::{Budget, Load};
use super::focus::{FocusBook, SlotProject};
use super::night::{Deferral, NightRule};
use super::order::Order;
use super::slot::{Slot, SlotId, SlotRequest, SlotState};
use super::weight::Weight;
use chrono::{DateTime, Duration, Utc};
use std::collections::{HashMap, HashSet};
use std::fmt;

/// Asks the OS whether a process still runs. The real one lives with `hearth serve`; tests pass a fake.
pub trait ProcessProbe {
    fn is_alive(&self, pid: u32) -> bool;
}

/// How long a job takes, at most, to use the memory it needs. Until then all of it is kept for the job, however much it
/// uses already: Windows still calls the rest free, and a build may take most of it only at its end, when it links.
const SETTLES_IN_SECS: i64 = 180;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    /// How long a slot lives without a heartbeat.
    pub lease: Duration,
    /// How long a job that doesn't fit lets lighter jobs queued after it start first. Past this, it holds the line
    /// until the machine has room for it, so heavy jobs are never starved by a stream of light ones.
    pub max_bypass: Duration,
}

impl Default for Policy {
    fn default() -> Self {
        Self { lease: Duration::seconds(90), max_bypass: Duration::minutes(10) }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReapReason {
    ProcessGone,
    LeaseExpired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Granted(SlotId),
    Reaped(SlotId, ReapReason),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchedError {
    UnknownSlot(SlotId),
    NotLive(SlotId, SlotState),
}

impl fmt::Display for SchedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SchedError::UnknownSlot(id) => write!(f, "no slot {id}"),
            SchedError::NotLive(id, st) => write!(f, "slot {id} is already {}", st.as_str()),
        }
    }
}

impl std::error::Error for SchedError {}

/// The machine at a glance, for the tray, the desktop top bar and `hearth wait`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BudgetSummary {
    pub budget: Budget,
    pub in_use: Load,
    /// Queued slots, those deferred to the night included.
    pub queued: u32,
    pub free_cores: u32,
    pub free_ram_mb: u32,
}

#[derive(Debug, Clone)]
pub struct Scheduler {
    pub(super) budget: Budget,
    /// Memory that must stay free whatever took the rest.
    keep_ram_mb: u32,
    policy: Policy,
    pub(super) slots: Vec<Slot>,
    next_id: SlotId,
    /// Each slot's order, when it asked for one other than the default.
    orders: HashMap<SlotId, Order>,
    /// The night window and the length that counts as long.
    pub(super) night: NightRule,
    /// Short-job backfill: off unless anvil.json turns it on.
    pub(super) backfill: BackfillRule,
    /// Each slot's declared cap and whether it was backfilled, when either is known.
    caps: HashMap<SlotId, SlotCap>,
    /// Heads an idle machine already let one short job pass (at most once each). Kept in memory only, not in
    /// hearth.db: after a restart a head could be passed once more, which aging bounds (only a head that has waited
    /// less than [`HEAD_AGING_MINUTES`] is ever passed), so a long job is never starved.
    passed_heads: HashSet<SlotId>,
    /// Memory the OS could still lend to jobs after the last tick, the reserve kept. `None` when it is not known.
    spare_ram_mb: Option<u32>,
    /// The project that goes first, and what is owed to the others (`focus`; how it orders the queue: `focus_turns`).
    pub(super) focus: FocusBook,
    /// Each slot's repository folder and how often it was passed during a focus, when either is known.
    pub(super) projects: HashMap<SlotId, SlotProject>,
    /// During a focus: the other project's job that goes before it, when one is owed (found again on each tick).
    pub(super) let_through: Option<SlotId>,
    /// The replay's comparison: other limits than [`Scheduler::shuts_out`]'s own. A job of another project may start
    /// when its cap or usual length is at most this many minutes; at `u32::MAX`, any may.
    #[cfg(test)]
    pub(super) trial_minutes: Option<u32>,
}

/// What is left of the machine while jobs are started in one tick.
#[derive(Debug, Clone, Copy)]
pub(super) struct Room {
    pub(super) load: Load,
    /// RAM the OS can still give jobs started this tick, keeping the reserve. `None` when it is not known.
    spare_ram: Option<u32>,
}

impl Room {
    pub(super) fn takes(&self, w: &Weight, budget: &Budget) -> bool {
        let ram_ok = self.load.running == 0 || self.spare_ram.is_none_or(|spare| w.ram_mb <= spare);
        self.load.admits(w, budget) && ram_ok
    }

    /// Whether `w` would fit but for the disk, which another job uses heavily.
    fn takes_but_for_the_disk(&self, w: &Weight, budget: &Budget) -> bool {
        let busy = w.is_disk_heavy() && self.load.disk_heavy > 0;
        busy && self.load.has_place(w, budget) && self.spare_ram.is_none_or(|spare| w.ram_mb <= spare)
    }

    fn add(&mut self, w: &Weight) {
        self.load.add(w);
        self.spare_ram = self.spare_ram.map(|s| s.saturating_sub(w.ram_mb));
    }

    /// Keeps the memory of a job that waits only for the disk. Not a place among the jobs: it gets the one of the job that
    /// uses the disk now.
    fn keep_memory(&mut self, w: &Weight) {
        self.load.ram_mb += w.ram_mb;
        self.spare_ram = self.spare_ram.map(|s| s.saturating_sub(w.ram_mb));
    }
}

impl Scheduler {
    pub fn new(budget: Budget, policy: Policy) -> Self {
        Self::from_slots(budget, policy, Vec::new())
    }

    /// Rebuilds the scheduler from stored slots (hearth.db), keeping ids unique.
    pub fn from_slots(budget: Budget, policy: Policy, mut slots: Vec<Slot>) -> Self {
        slots.sort_by_key(|s| s.id);
        let next_id = slots.last().map_or(1, |s| s.id + 1);
        Self {
            budget,
            keep_ram_mb: super::budget::RESERVE_RAM_MB,
            policy,
            slots,
            next_id,
            orders: HashMap::new(),
            night: NightRule::default(),
            backfill: BackfillRule::default(),
            caps: HashMap::new(),
            passed_heads: HashSet::new(),
            spare_ram_mb: None,
            focus: FocusBook::default(),
            projects: HashMap::new(),
            let_through: None,
            #[cfg(test)]
            trial_minutes: None,
        }
    }

    /// Makes every later id larger than `id`: a restarted serve passes the highest id hearth.db has seen, finished
    /// slots included, so history rows are never overwritten.
    pub fn reserve_ids_through(&mut self, id: SlotId) {
        self.next_id = self.next_id.max(id + 1);
    }

    /// Sets the night window (serve passes the Hearth config's).
    pub fn with_night(mut self, night: NightRule) -> Self {
        self.night = night;
        self
    }

    /// Takes the settings as they are now: the night and what is kept for the person. Running jobs go on; a waiting one
    /// that asks for more than there is now runs alone.
    pub fn set_rules(&mut self, night: NightRule, budget: Budget, keep_ram_mb: u32, backfill: BackfillRule) {
        (self.night, self.budget, self.keep_ram_mb, self.backfill) = (night, budget, keep_ram_mb, backfill);
    }

    pub fn night(&self) -> NightRule {
        self.night
    }

    /// Sets the backfill rule (serve passes anvil.json's).
    pub fn with_backfill(mut self, rule: BackfillRule) -> Self {
        self.backfill = rule;
        self
    }

    pub fn backfill(&self) -> BackfillRule {
        self.backfill
    }

    /// Records slot `id`'s declared cap (`hearth run --max-minutes`).
    pub fn set_max_minutes(&mut self, id: SlotId, max_minutes: Option<u32>) {
        let cap = SlotCap { max_minutes, ..self.cap(id) };
        self.set_cap(id, cap);
    }

    /// Gives slot `id` its cap back (hearth.db, after a restart).
    pub fn set_cap(&mut self, id: SlotId, cap: SlotCap) {
        if cap.is_default() {
            self.caps.remove(&id);
        } else {
            self.caps.insert(id, cap);
        }
    }

    pub fn cap(&self, id: SlotId) -> SlotCap {
        self.caps.get(&id).copied().unwrap_or_default()
    }

    /// Whether slot `id` started ahead of the head of the queue by the backfill rule.
    pub fn is_backfilled(&self, id: SlotId) -> bool {
        self.cap(id).backfilled
    }

    pub fn budget(&self) -> Budget {
        self.budget
    }

    pub fn policy(&self) -> Policy {
        self.policy
    }

    pub fn slots(&self) -> &[Slot] {
        &self.slots
    }

    pub fn get(&self, id: SlotId) -> Option<&Slot> {
        self.slots.iter().find(|s| s.id == id)
    }

    pub fn live(&self) -> impl Iterator<Item = &Slot> {
        self.slots.iter().filter(|s| s.state.is_live())
    }

    pub fn running(&self) -> impl Iterator<Item = &Slot> {
        self.slots.iter().filter(|s| s.state == SlotState::Running)
    }

    /// Queued slots, oldest first: the order they are considered in, unless a focus is on ([`Scheduler::line`]).
    pub fn queued(&self) -> impl Iterator<Item = &Slot> {
        self.slots.iter().filter(|s| s.state == SlotState::Queued)
    }

    /// 1 for the next in line, `None` once it is not queued. During a focus its project's jobs come first.
    pub fn position(&self, id: SlotId) -> Option<usize> {
        self.line().iter().position(|s| *s == id).map(|i| i + 1)
    }

    /// Queues a job. Its weight is cut to what the budget can ever give, so it can always run, alone if need be.
    /// Call [`Scheduler::tick`] to grant it.
    pub fn request(&mut self, req: SlotRequest, now: DateTime<Utc>) -> SlotId {
        let id = self.next_id;
        self.next_id += 1;
        self.slots.push(Slot {
            id,
            holder: req.holder,
            provider: req.provider,
            repo: req.repo,
            command: req.command,
            kind: req.kind,
            weight: self.budget.clamp(req.weight),
            pid: req.pid,
            expected_secs: req.expected_secs,
            state: SlotState::Queued,
            lease_expires_at: now + self.policy.lease,
            created_at: now,
            started_at: None,
            ended_at: None,
            night_only: false,
            night_skip: false,
            failed: None,
            session: None,
            name: None,
        });
        id
    }

    /// Records a hold Anvil did not grant, such as another tool's lock file: running from `since` (or now), with no
    /// admission check, because the holder already has the machine. It ends like any slot (release, lease, process).
    pub fn hold_external(&mut self, req: SlotRequest, since: Option<DateTime<Utc>>, now: DateTime<Utc>) -> SlotId {
        let id = self.request(req, now);
        if let Some(slot) = self.slots.iter_mut().find(|s| s.id == id) {
            slot.state = SlotState::Running;
            slot.started_at = Some(since.unwrap_or(now));
        }
        id
    }

    /// Records which session asked for slot `id`.
    pub fn set_session(&mut self, id: SlotId, session: Option<String>) {
        if let Some(slot) = self.slots.iter_mut().find(|s| s.id == id) {
            slot.session = session.filter(|s| !s.trim().is_empty() && s.len() <= 128);
        }
    }

    /// Records what slot `id` is for, in the asker's words.
    pub fn set_name(&mut self, id: SlotId, name: Option<&str>) {
        if let Some(slot) = self.slots.iter_mut().find(|s| s.id == id) {
            slot.name = name.and_then(super::slot::job_name);
        }
    }

    /// Records the night decision made when slot `id` was queued: it waits for the window (`only`), or it asked to
    /// skip the window (`skip`, `hearth run --now`).
    pub fn set_night(&mut self, id: SlotId, only: bool, skip: bool) {
        if let Some(slot) = self.slots.iter_mut().find(|s| s.id == id) {
            slot.night_only = only;
            slot.night_skip = skip;
        }
    }

    /// Why slot `id` waits for the night, while it does: queued, night-only, and the window shut.
    pub fn deferral(&self, id: SlotId, now: DateTime<Utc>) -> Option<Deferral> {
        let slot = self.get(id)?;
        (slot.state == SlotState::Queued && slot.night_only && !self.night.is_open(now))
            .then(|| self.night.deferral(slot.kind))
    }

    /// Sets how slot `id` asked to be ordered (from its request, or hearth.db after a restart).
    pub fn set_order(&mut self, id: SlotId, order: Order) {
        if order.is_default() {
            self.orders.remove(&id);
        } else {
            self.orders.insert(id, order);
        }
    }

    pub fn order(&self, id: SlotId) -> Order {
        self.orders.get(&id).copied().unwrap_or_default()
    }

    /// Puts a running slot back in line, keeping its id and age, so it waits ahead of everything queued after it
    /// (its holder found the build lock taken by hand after the grant). The lease is renewed.
    pub fn requeue(&mut self, id: SlotId, now: DateTime<Utc>) -> Result<(), SchedError> {
        let lease = self.policy.lease;
        let slot = self.live_mut(id)?;
        if slot.state != SlotState::Running {
            return Err(SchedError::NotLive(id, slot.state));
        }
        slot.state = SlotState::Queued;
        slot.started_at = None;
        slot.lease_expires_at = now + lease;
        // Back in line it waits as any slot does; if it starts again by backfill it is marked again.
        let cap = SlotCap { backfilled: false, ..self.cap(id) };
        self.set_cap(id, cap);
        Ok(())
    }

    /// Keeps a live slot's lease; returns the new expiry.
    pub fn heartbeat(&mut self, id: SlotId, now: DateTime<Utc>) -> Result<DateTime<Utc>, SchedError> {
        let lease = self.policy.lease;
        let slot = self.live_mut(id)?;
        slot.lease_expires_at = now + lease;
        Ok(slot.lease_expires_at)
    }

    /// Ends a slot by its holder's choice: a running one is done, a queued one cancelled. Returns the end state.
    pub fn release(&mut self, id: SlotId, now: DateTime<Utc>) -> Result<SlotState, SchedError> {
        self.finish(id, now, SlotState::Done)
    }

    /// Ends a slot whose holder stopped the job at its time cap: a running one is timed out, a queued one
    /// cancelled. Returns the end state.
    pub fn time_out(&mut self, id: SlotId, now: DateTime<Utc>) -> Result<SlotState, SchedError> {
        self.finish(id, now, SlotState::TimedOut)
    }

    /// Ends a slot whose command could not start or did not succeed, keeping why. Returns the end state.
    pub fn fail(&mut self, id: SlotId, why: &str, now: DateTime<Utc>) -> Result<SlotState, SchedError> {
        let end = self.finish(id, now, SlotState::Done)?;
        if let Some(slot) = self.slots.iter_mut().find(|s| s.id == id && end == SlotState::Done) {
            slot.failed = Some(why.chars().take(300).collect());
        }
        Ok(end)
    }

    fn finish(&mut self, id: SlotId, now: DateTime<Utc>, running_end: SlotState) -> Result<SlotState, SchedError> {
        let slot = self.live_mut(id)?;
        let end = if slot.state == SlotState::Running { running_end } else { SlotState::Cancelled };
        slot.state = end;
        slot.ended_at = Some(now);
        Ok(end)
    }

    /// Reaps dead and lapsed slots, then grants whatever fits, oldest first. `free_ram_mb` is the RAM the OS reports
    /// free now (`None` if unknown): a job only starts beside others if it also fits in that, less the reserve.
    pub fn tick(&mut self, now: DateTime<Utc>, probe: &dyn ProcessProbe, free_ram_mb: Option<u32>) -> Vec<Event> {
        let mut events = self.reap(now, probe);
        events.extend(self.grant(now, free_ram_mb));
        events
    }

    fn reap(&mut self, now: DateTime<Utc>, probe: &dyn ProcessProbe) -> Vec<Event> {
        let mut events = Vec::new();
        for slot in self.slots.iter_mut().filter(|s| s.state.is_live()) {
            let reason = if slot.pid != 0 && !probe.is_alive(slot.pid) {
                ReapReason::ProcessGone
            } else if now > slot.lease_expires_at {
                ReapReason::LeaseExpired
            } else {
                continue;
            };
            slot.state = SlotState::Expired;
            slot.ended_at = Some(now);
            events.push(Event::Reaped(slot.id, reason));
        }
        events
    }

    fn grant(&mut self, now: DateTime<Utc>, free_ram_mb: Option<u32>) -> Vec<Event> {
        let mut room = Room {
            load: Load::of(self.running().map(|s| &s.weight)),
            spare_ram: free_ram_mb.map(|f| f.saturating_sub(self.keep_ram_mb).saturating_sub(self.still_to_take_mb(now))),
        };
        self.expire_focus(now);
        // Deferred to the night, a job holds no place: the ones behind it are admitted as if it were absent.
        let waiting = self.waiting(now);
        let events = if self.focus().is_some() {
            self.grant_in_focus(&waiting, now, &mut room)
        } else {
            self.grant_line(&waiting, now, &mut room)
        };
        self.spare_ram_mb = room.spare_ram;
        events
    }

    /// The memory kept for jobs that just started: all each of them needs until [`SETTLES_IN_SECS`] have passed, then none.
    fn still_to_take_mb(&self, now: DateTime<Utc>) -> u32 {
        let settles = |s: &&Slot| s.started_at.is_some_and(|at| (now - at).num_seconds() < SETTLES_IN_SECS);
        self.running().filter(settles).map(|s| s.weight.ram_mb).sum()
    }

    /// The queued slots that may start at this hour, oldest first.
    pub(super) fn waiting(&self, now: DateTime<Utc>) -> Vec<SlotId> {
        let night_open = self.night.is_open(now);
        self.queued().filter(|s| !self.deferred_now(s, night_open)).map(|s| s.id).collect()
    }

    /// Starts what fits of `line`, in its order: the usual rules.
    pub(super) fn grant_line(&mut self, line: &[SlotId], now: DateTime<Utc>, room: &mut Room) -> Vec<Event> {
        let mut events = Vec::new();
        // The first job that could not start and that nothing behind may pass, if any.
        let mut head = None;
        // What the jobs that wait only for the disk will need: their place is kept, and others may go past.
        let mut kept: Option<(SlotId, Weight)> = None;
        if self.backfill.enabled && room.load.running == 0 {
            if let Some((long, short)) = self.short_before_long_head(line, now) {
                events.push(self.start_backfilled(short, now, room));
                // The long head now holds the line for the rest of this tick: only what is sure to end before the
                // short job does (below) may pass it, never a job that could keep it waiting.
                head = Some(long);
            }
        }
        if head.is_none() {
            for &id in line {
                if self.shuts_out(id) {
                    // Held by the focus once what just started is counted: it holds no place.
                    continue;
                }
                let mut beside = *room;
                if let Some((_, w)) = &kept {
                    beside.add(w);
                }
                if self.fits(id, &beside) {
                    events.push(self.start(id, now, room));
                } else if self.waits_only_for_the_disk(id, room) {
                    if kept.is_none() && self.holds_line(id, now) {
                        kept = self.get(id).map(|s| (id, s.weight));
                    }
                } else if self.holds_line(id, now) {
                    // Nothing behind it may start first...
                    head = Some(id);
                    break;
                }
            }
            head = head.or(kept.map(|(id, _)| id));
        }
        // ...unless backfill is on and it is short enough to be done before the head could start.
        if let (true, Some(head)) = (self.backfill.enabled, head) {
            let behind: Vec<SlotId> = line.iter().copied().skip_while(|id| *id != head).skip(1).collect();
            // One further ahead that waits for the disk keeps its memory (`backfill_behind` keeps the head's own).
            let mut beside = *room;
            if let Some((_, w)) = kept.filter(|(id, _)| *id != head) {
                beside.keep_memory(&w);
            }
            for id in self.backfill_behind(head, &behind, now, beside) {
                events.push(self.start_backfilled(id, now, room));
            }
        }
        events
    }

    pub(super) fn fits(&self, id: SlotId, room: &Room) -> bool {
        self.get(id).is_some_and(|s| room.takes(&s.weight, &self.budget))
    }

    /// Whether a disk-heavy slot has all it needs but the disk: a job that leaves its place free cannot delay it. Not one
    /// that asked to be passed by nobody.
    fn waits_only_for_the_disk(&self, id: SlotId, room: &Room) -> bool {
        !self.order(id).strict && self.get(id).is_some_and(|s| room.takes_but_for_the_disk(&s.weight, &self.budget))
    }

    /// Whether queued slot `id`, which does not fit now, keeps the jobs behind it from starting first.
    pub(super) fn holds_line(&self, id: SlotId, now: DateTime<Utc>) -> bool {
        self.get(id).is_some_and(|s| s.weight.exclusive || now - s.created_at >= self.policy.max_bypass)
            || self.order(id).strict
            // A head an idle machine let one short job pass is passed by nothing else but backfill.
            || self.passed_heads.contains(&id)
            || self.passed_enough(id)
    }

    /// What a queued job waits for, in words: the focus that holds it back, the job ahead that nothing may pass, or the room
    /// it needs. `None` when it can start at the next tick, and for a job put off to the night ([`Scheduler::deferral`]
    /// says that).
    pub fn waits_for(&self, id: SlotId, now: DateTime<Utc>) -> Option<String> {
        if let Some(focus) = self.held_by_focus(id, now) {
            return Some(focus);
        }
        let night_open = self.night.is_open(now);
        let may_start = |s: &Slot| !self.deferred_now(s, night_open) && self.held_by_focus(s.id, now).is_none();
        let waits = self.get(id).filter(|s| s.state == SlotState::Queued && may_start(s))?;
        let load = Load::of(self.running().map(|s| &s.weight));
        let sum = self.summary();
        let w = waits.weight;
        let line = self.line();
        let before = line.iter().take_while(|other| **other != id).enumerate();
        let mut before = before.filter_map(|(i, other)| Some((i + 1, self.get(*other)?))).filter(|(_, s)| may_start(s));
        let room = Room { load, spare_ram: self.spare_ram_mb };
        let mut kept = None;
        let head = before.find(|(place, s)| {
            let holds = self.holds_line(s.id, now) || self.let_through == Some(s.id);
            // As `grant_line` does it, also during a focus. The project's own jobs and the one let through first keep the
            // whole line (`grant_in_focus`).
            let in_turn = self.let_through != Some(s.id) && !self.in_focus(s.id);
            let lets_by = holds && in_turn && self.waits_only_for_the_disk(s.id, &room);
            if lets_by && kept.is_none() {
                kept = Some((*place, s.weight));
            }
            holds && !lets_by
        });
        let gb = Budget::gb_text;
        if load.running == 0 {
            None
        } else if load.exclusive {
            Some("waits for a job that has the whole machine".to_string())
        } else if let Some((place, head)) = head {
            let why = if head.weight.exclusive {
                "runs alone and "
            } else if now - head.created_at >= self.policy.max_bypass {
                "has waited long and "
            } else {
                ""
            };
            Some(format!("waits behind #{place} in line, which {why}goes next"))
        } else if w.exclusive {
            Some("waits for the running jobs to end: it runs alone".to_string())
        } else if w.is_disk_heavy() && load.disk_heavy > 0 {
            Some("waits for the disk: another job is using it heavily".to_string())
        } else if load.running >= self.budget.jobs() {
            let most = self.budget.jobs();
            Some(format!("waits for a place: {most} job{} at once", if most == 1 { "" } else { "s" }))
        } else if w.ram_mb > sum.free_ram_mb {
            let planned = self.budget.ram_mb.saturating_sub(load.ram_mb);
            if self.spare_ram_mb.is_some_and(|spare| spare < planned) {
                Some(format!(
                    "waits for memory: needs {} GB, the PC can give {} GB ({} GB is kept free)",
                    gb(w.ram_mb),
                    gb(sum.free_ram_mb),
                    gb(self.keep_ram_mb),
                ))
            } else {
                Some(format!("waits for memory: needs {} GB, the running jobs leave {} GB", gb(w.ram_mb), gb(planned)))
            }
        } else if let Some((place, _)) = kept.filter(|(_, k)| {
            let mut beside = room;
            beside.add(k);
            !beside.takes(&w, &self.budget)
        }) {
            Some(format!("waits behind #{place} in line, whose place is kept until the disk is free"))
        } else {
            None
        }
    }

    /// Starts queued slot `id` now, taking its weight from `room`.
    pub(super) fn start(&mut self, id: SlotId, now: DateTime<Utc>, room: &mut Room) -> Event {
        if let Some(slot) = self.slots.iter_mut().find(|s| s.id == id) {
            slot.state = SlotState::Running;
            slot.started_at = Some(now);
            room.add(&slot.weight);
        }
        Event::Granted(id)
    }

    /// Starts queued slot `id` now, ahead of the head; it is marked backfilled.
    pub(super) fn start_backfilled(&mut self, id: SlotId, now: DateTime<Utc>, room: &mut Room) -> Event {
        let cap = SlotCap { backfilled: true, ..self.cap(id) };
        self.set_cap(id, cap);
        self.start(id, now, room)
    }

    /// Whether `slot` waits for the night right now (it then holds no place in line).
    pub(super) fn deferred_now(&self, slot: &Slot, night_open: bool) -> bool {
        slot.night_only && !night_open
    }

    /// When a running slot will have ended at the latest it is expected to: the earlier of its stated length
    /// (`--minutes`, or the learned one) and its cap (`--max-minutes`). `None` when neither is known.
    fn projected_end(&self, slot: &Slot) -> Option<DateTime<Utc>> {
        let by_cap = slot
            .started_at
            .zip(self.cap(slot.id).max_minutes)
            .map(|(start, m)| start + Duration::minutes(i64::from(m)));
        match (by_cap, slot.expected_end()) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// The earliest time a running job is projected to free its room: a head waiting for room can start no sooner.
    /// `None` when nothing runs or any running job's end cannot be projected (it could end at any moment).
    fn earliest_projected_end(&self) -> Option<DateTime<Utc>> {
        let mut earliest: Option<DateTime<Utc>> = None;
        for slot in self.running() {
            let end = self.projected_end(slot)?;
            earliest = Some(earliest.map_or(end, |e| e.min(end)));
        }
        earliest
    }

    /// The earliest time `head` could start: for a disk-heavy head blocked on the disk, ending a disk-light job
    /// frees nothing, so every running disk-heavy job must end first; otherwise, the earliest projected end of any
    /// running job. `None` when nothing runs or any blocking job's end cannot be projected.
    fn head_earliest_start(&self, head: &Slot, load: &Load) -> Option<DateTime<Utc>> {
        if head.weight.is_disk_heavy() && load.disk_heavy > 0 {
            let mut latest: Option<DateTime<Utc>> = None;
            for slot in self.running().filter(|s| s.weight.is_disk_heavy()) {
                let end = self.projected_end(slot)?;
                latest = Some(latest.map_or(end, |e| e.max(end)));
            }
            return latest;
        }
        self.earliest_projected_end()
    }

    /// The slots of `behind` that may start now by backfill ahead of `head`, in that order. Each must (a) declare a cap
    /// of at most the short threshold, (b) fit the room free now, less the memory kept for a head that waits only for the
    /// disk (its job may end early, and the head then starts at once), (c) start while no exclusive job runs, (d) not be
    /// exclusive itself, and (e) be sure to end, at its cap, before the earliest projected end of the running jobs,
    /// which is when the head could start at the soonest; if that cannot be projected, nothing is backfilled.
    ///
    /// An exclusive head (a benchmark) is never backfilled past: the running jobs may end well before their
    /// projected end, and a bench must then start at once, not wait even a few minutes for a backfilled job.
    pub(super) fn backfill_behind(
        &self,
        head: SlotId,
        behind: &[SlotId],
        now: DateTime<Utc>,
        mut room: Room,
    ) -> Vec<SlotId> {
        // (c) An exclusive job, a bench or the build lock, stays alone.
        if room.load.exclusive {
            return Vec::new();
        }
        // An exclusive head waits for nobody it did not have to.
        let Some(head_slot) = self.get(head) else { return Vec::new() };
        if head_slot.weight.exclusive {
            return Vec::new();
        }
        // (e) Unknown when the head could start: no backfill.
        let Some(head_could_start) = self.head_earliest_start(head_slot, &room.load) else { return Vec::new() };
        if room.takes_but_for_the_disk(&head_slot.weight, &self.budget) {
            room.keep_memory(&head_slot.weight);
        }
        let mut picked = Vec::new();
        for slot in behind.iter().filter_map(|id| self.get(*id)).filter(|s| s.state == SlotState::Queued) {
            let max = self.cap(slot.id).max_minutes;
            let w = slot.weight;
            // (a) short, (d) not exclusive.
            let Some(max) = max.filter(|_| self.backfill.is_short(max) && !w.exclusive) else { continue };
            // (e) done, at its cap, before the head could start.
            if now + Duration::minutes(i64::from(max)) > head_could_start {
                continue;
            }
            // (b) fits the room free now, beside what runs and what was just picked.
            if !room.takes(&w, &self.budget) {
                continue;
            }
            room.add(&w);
            picked.push(slot.id);
        }
        picked
    }

    /// On an idle machine: a short job that may start before a long head; returns (head, short job). The head (the
    /// first of `line`) must be neither exclusive nor strict (`--build-lock`), be
    /// expected to run more than [`LONG_HEAD_MINUTES`], have waited less than [`HEAD_AGING_MINUTES`], and not have
    /// been passed this way before. The short job must not be exclusive, must not be able to run beside the head
    /// anyway, and its cap must be at most a quarter of the head's expected length. Marks the head as passed.
    fn short_before_long_head(&mut self, line: &[SlotId], now: DateTime<Utc>) -> Option<(SlotId, SlotId)> {
        let mut queued = line.iter().filter_map(|id| self.get(*id));
        let head = queued.next()?;
        if head.weight.exclusive || self.order(head.id).strict {
            return None;
        }
        let head_secs = head.expected_secs.or_else(|| self.cap(head.id).max_minutes.map(|m| m.saturating_mul(60)))?;
        let long = u64::from(head_secs) > u64::from(LONG_HEAD_MINUTES) * 60;
        let fresh = now - head.created_at < Duration::minutes(HEAD_AGING_MINUTES);
        if !long || !fresh || self.passed_heads.contains(&head.id) {
            return None;
        }
        let beside_head = Load::of([&head.weight]);
        let short = queued.find(|s| {
            let max = self.cap(s.id).max_minutes;
            self.backfill.is_short(max)
                && max.is_some_and(|m| u64::from(m) * 60 * 4 <= u64::from(head_secs))
                && !s.weight.exclusive
                && !beside_head.admits(&s.weight, &self.budget)
        })?;
        let (head, short) = (head.id, short.id);
        self.passed_heads.insert(head);
        Some((head, short))
    }

    /// After the PC slept or serve stalled, no holder could heartbeat: every live lease moves forward by the time
    /// lost, so no slot lapses for a pause that was not its holder's. Returns the slots moved.
    pub fn forgive_pause(&mut self, lost: Duration) -> Vec<SlotId> {
        let mut moved = Vec::new();
        for slot in self.slots.iter_mut().filter(|s| s.state.is_live()) {
            slot.lease_expires_at += lost;
            moved.push(slot.id);
        }
        moved
    }

    /// Forgets finished slots that ended before `before` (they stay in hearth.db's history).
    pub fn forget_finished(&mut self, before: DateTime<Utc>) {
        self.slots.retain(|s| s.state.is_live() || s.ended_at.is_none_or(|e| e >= before));
        let kept: Vec<SlotId> = self.slots.iter().map(|s| s.id).collect();
        self.orders.retain(|id, _| kept.contains(id));
        self.caps.retain(|id, _| kept.contains(id));
        self.passed_heads.retain(|id| kept.contains(id));
        self.projects.retain(|id, _| kept.contains(id));
    }

    pub fn summary(&self) -> BudgetSummary {
        let in_use = Load::of(self.running().map(|s| &s.weight));
        // An exclusive job holds the whole machine whatever its own figures say.
        let (free_cores, free_ram_mb) = if in_use.exclusive {
            (0, 0)
        } else {
            // What the plan leaves, or less when the PC has less to give: other programs use it, or it is kept for jobs that
            // just started.
            let planned = self.budget.ram_mb.saturating_sub(in_use.ram_mb);
            let free_ram = self.spare_ram_mb.map_or(planned, |spare| spare.min(planned));
            (self.budget.cores.saturating_sub(in_use.cores), free_ram)
        };
        BudgetSummary { budget: self.budget, in_use, queued: self.queued().count() as u32, free_cores, free_ram_mb }
    }

    fn live_mut(&mut self, id: SlotId) -> Result<&mut Slot, SchedError> {
        let slot = self.slots.iter_mut().find(|s| s.id == id).ok_or(SchedError::UnknownSlot(id))?;
        if slot.state.is_live() {
            Ok(slot)
        } else {
            Err(SchedError::NotLive(id, slot.state))
        }
    }
}
