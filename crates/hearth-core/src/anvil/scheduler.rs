//! The Anvil scheduler: pure state, no clock and no OS. The caller passes the time, a way to ask whether a process
//! is alive, and the RAM free right now; the scheduler grants, queues and reaps slots against the budget.

use super::budget::{Budget, Load};
use super::night::{Deferral, NightRule};
use super::order::Order;
use super::slot::{Slot, SlotId, SlotRequest, SlotState};
use chrono::{DateTime, Duration, Utc};
use std::collections::HashMap;
use std::fmt;

/// Asks the OS whether a process still runs. The real one lives with `hearth serve`; tests pass a fake.
pub trait ProcessProbe {
    fn is_alive(&self, pid: u32) -> bool;
}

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
    budget: Budget,
    policy: Policy,
    slots: Vec<Slot>,
    next_id: SlotId,
    /// Each slot's order, when it asked for one other than the default.
    orders: HashMap<SlotId, Order>,
    /// The night window and the length that counts as long.
    night: NightRule,
}

impl Scheduler {
    pub fn new(budget: Budget, policy: Policy) -> Self {
        Self { budget, policy, slots: Vec::new(), next_id: 1, orders: HashMap::new(), night: NightRule::default() }
    }

    /// Rebuilds the scheduler from stored slots (hearth.db), keeping ids unique.
    pub fn from_slots(budget: Budget, policy: Policy, mut slots: Vec<Slot>) -> Self {
        slots.sort_by_key(|s| s.id);
        let next_id = slots.last().map_or(1, |s| s.id + 1);
        Self { budget, policy, slots, next_id, orders: HashMap::new(), night: NightRule::default() }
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

    pub fn night(&self) -> NightRule {
        self.night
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

    /// Queued slots in the order they will be considered.
    pub fn queued(&self) -> impl Iterator<Item = &Slot> {
        self.slots.iter().filter(|s| s.state == SlotState::Queued)
    }

    /// 1 for the next in line, `None` once it is not queued.
    pub fn position(&self, id: SlotId) -> Option<usize> {
        self.queued().position(|s| s.id == id).map(|i| i + 1)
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
        let budget = self.budget;
        let mut load = Load::of(self.running().map(|s| &s.weight));
        // RAM the OS can still give jobs started this tick, keeping the reserve.
        let mut spare_ram = free_ram_mb.map(|f| f.saturating_sub(super::budget::RESERVE_RAM_MB));
        let mut events = Vec::new();
        let night_open = self.night.is_open(now);
        for slot in self.slots.iter_mut().filter(|s| s.state == SlotState::Queued) {
            if slot.night_only && !night_open {
                // Deferred to the night: it holds no place, so the jobs behind it are admitted as if it were absent.
                continue;
            }
            let w = slot.weight;
            let ram_ok = load.running == 0 || spare_ram.is_none_or(|spare| w.ram_mb <= spare);
            if load.admits(&w, &budget) && ram_ok {
                slot.state = SlotState::Running;
                slot.started_at = Some(now);
                load.add(&w);
                spare_ram = spare_ram.map(|s| s.saturating_sub(w.ram_mb));
                events.push(Event::Granted(slot.id));
            } else if w.exclusive
                || self.orders.get(&slot.id).is_some_and(|o| o.strict)
                || now - slot.created_at >= self.policy.max_bypass
            {
                // Nothing behind it may start first.
                break;
            }
        }
        events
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
    }

    pub fn summary(&self) -> BudgetSummary {
        let in_use = Load::of(self.running().map(|s| &s.weight));
        // An exclusive job holds the whole machine whatever its own figures say.
        let (free_cores, free_ram_mb) = if in_use.exclusive {
            (0, 0)
        } else {
            (self.budget.cores.saturating_sub(in_use.cores), self.budget.ram_mb.saturating_sub(in_use.ram_mb))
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
