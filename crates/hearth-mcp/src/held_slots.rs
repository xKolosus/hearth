//! The Anvil slots this MCP server holds for its agent: each one's release secret, and until when the keeper
//! renews its lease. An agent that forgets `hearth_release_slot` used to hold its slot for as long as its session
//! lived; now the keeper stops at max(2 × the stated length, 30 min) after the request or the last
//! `hearth_renew_slot`, and serve reaps the slot once its lease lapses. Only slots held here can be released or
//! renewed from here. Pure: the clock is passed in.

use chrono::{DateTime, Utc};
use hearth_core::anvil::{keep_limit, SlotState};
use hearth_core::serve::Response;
use std::collections::{BTreeMap, VecDeque};

const MAX_RELEASED: usize = 64;
/// Safety ceiling on renewing a slot that stays queued without ever running (6 hours).
const MAX_QUEUE_RENEW_HOURS: i64 = 6;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hold {
    pub secret: String,
    pub expected_secs: Option<u32>,
    pub taken_at: DateTime<Utc>,
    /// True while the slot is still waiting in the queue; the run keep limit begins once it starts running.
    pub queued: bool,
    /// The keeper renews the lease until then (once running).
    pub keep_until: DateTime<Utc>,
}

#[derive(Debug, Default)]
pub struct HeldSlots {
    holds: BTreeMap<u64, Hold>,
    released: BTreeMap<u64, SlotState>,
    released_order: VecDeque<u64>,
}

impl HeldSlots {
    pub const fn new() -> Self {
        HeldSlots {
            holds: BTreeMap::new(),
            released: BTreeMap::new(),
            released_order: VecDeque::new(),
        }
    }

    /// A slot serve just granted or queued for this agent.
    pub fn take(&mut self, id: u64, secret: String, expected_secs: Option<u32>, now: DateTime<Utc>) -> &Hold {
        self.take_with_state(id, secret, expected_secs, false, now)
    }

    /// A slot serve just granted (`queued = false`) or queued (`queued = true`).
    pub fn take_with_state(
        &mut self,
        id: u64,
        secret: String,
        expected_secs: Option<u32>,
        queued: bool,
        now: DateTime<Utc>,
    ) -> &Hold {
        let keep_until = now + keep_limit(expected_secs);
        self.holds.entry(id).or_insert(Hold { secret, expected_secs, taken_at: now, queued, keep_until })
    }

    /// Transitions a queued slot to running so its keep limit starts from when execution began, not queue time.
    pub fn mark_running(&mut self, id: u64, now: DateTime<Utc>) {
        if let Some(hold) = self.holds.get_mut(&id) {
            if hold.queued {
                hold.queued = false;
                hold.taken_at = now;
                hold.keep_until = now + keep_limit(hold.expected_secs);
            }
        }
    }

    /// What serve said to a renewal. Only its own no ends the hold: one that could not be asked, such as while it starts
    /// again, still has the slot, and is asked again at the next turn.
    pub fn heard(&mut self, id: u64, answer: &Result<Response, String>, now: DateTime<Utc>) {
        match answer {
            Ok(Response::Slot { view, .. }) if view.slot.state == SlotState::Running => self.mark_running(id, now),
            Ok(Response::Slot { .. }) | Err(_) => {}
            Ok(_) => self.forget(id),
        }
    }

    /// Peeks the release secret for `id` without dropping the hold (so a failed release can be retried).
    pub fn secret(&self, id: u64) -> Option<String> {
        self.holds.get(&id).map(|h| h.secret.clone())
    }

    /// An explicit renewal by the agent: kept for another full limit from now. `None` if this server does not
    /// hold `id`.
    pub fn renew(&mut self, id: u64, now: DateTime<Utc>) -> Option<&Hold> {
        let hold = self.holds.get_mut(&id)?;
        hold.keep_until = now + keep_limit(hold.expected_secs);
        Some(hold)
    }

    pub fn holds(&self, id: u64) -> bool {
        self.holds.contains_key(&id)
    }

    /// Removes `id` for release, with the secret serve wants; `None` if this server does not hold it.
    pub fn release(&mut self, id: u64) -> Option<Hold> {
        self.holds.remove(&id)
    }

    /// Remembers a slot this server released so a duplicate release gets an idempotent reply.
    pub fn record_released(&mut self, id: u64, state: SlotState) {
        if self.released.insert(id, state).is_some() {
            self.released_order.retain(|&existing| existing != id);
        }
        self.released_order.push_back(id);
        while self.released_order.len() > MAX_RELEASED {
            if let Some(oldest) = self.released_order.pop_front() {
                self.released.remove(&oldest);
            }
        }
    }

    /// Final state of a slot recently released by this server, if still remembered.
    pub fn was_released(&self, id: u64) -> Option<SlotState> {
        self.released.get(&id).copied()
    }

    /// Forgets a slot serve no longer knows as live.
    pub fn forget(&mut self, id: u64) {
        self.holds.remove(&id);
    }

    /// The slots whose leases the keeper renews now. Queued holds keep renewing up to the queue safety cap;
    /// running holds past their keep limit are dropped so their leases lapse and serve ends them.
    pub fn to_renew(&mut self, now: DateTime<Utc>) -> Vec<u64> {
        let max_queue = chrono::Duration::hours(MAX_QUEUE_RENEW_HOURS);
        self.holds.retain(|_, h| {
            if h.queued {
                now < h.taken_at + max_queue
            } else {
                now < h.keep_until
            }
        });
        self.holds.keys().copied().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, TimeZone};

    fn t(mins: i64) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 14, 9, 0, 0).unwrap() + Duration::minutes(mins)
    }

    #[test]
    fn a_renewal_that_did_not_reach_serve_keeps_the_slot() {
        let now = Utc::now();
        let mut held = HeldSlots::default();
        held.take(7, "s".into(), None, now);
        held.heard(7, &Err("serve is starting again".into()), now);
        assert!(held.holds(7), "it can still be released");
        held.heard(7, &Ok(Response::Error { message: "no such slot".into() }), now);
        assert!(!held.holds(7));
    }

    #[test]
    fn a_hold_lapses_after_its_keep_limit_unless_renewed() {
        let mut held = HeldSlots::new();
        held.take(1, "a".into(), None, t(0));
        held.take(2, "b".into(), Some(40 * 60), t(0));
        assert_eq!(held.to_renew(t(29)), vec![1, 2]);
        assert_eq!(held.to_renew(t(30)), vec![2], "30 min without a stated length: no longer renewed");
        assert_eq!(held.to_renew(t(80)), Vec::<u64>::new(), "twice its 40 min");

        held.take(3, "c".into(), None, t(100));
        assert!(held.renew(3, t(125)).is_some());
        assert_eq!(held.to_renew(t(150)), vec![3], "renewed by a tool call: kept 30 min from then");
        assert_eq!(held.to_renew(t(155)), Vec::<u64>::new());
        assert!(held.renew(3, t(156)).is_none(), "a lapsed hold cannot be renewed");
    }

    #[test]
    fn only_a_slot_held_here_is_released_from_here() {
        let mut held = HeldSlots::new();
        held.take(7, "s7".into(), None, t(0));
        assert_eq!(held.release(8), None, "another agent's slot");
        assert_eq!(held.release(7).map(|h| h.secret), Some("s7".to_string()));
        assert_eq!(held.release(7), None, "released once");
    }

    #[test]
    fn released_slots_are_remembered_in_a_bounded_ring() {
        let mut held = HeldSlots::new();
        for id in 1..=64 {
            held.record_released(id, SlotState::Done);
        }
        assert_eq!(held.was_released(1), Some(SlotState::Done));
        assert_eq!(held.was_released(64), Some(SlotState::Done));

        // Recording an existing id refreshes it without evicting id 1 prematurely.
        held.record_released(2, SlotState::Cancelled);
        assert_eq!(held.was_released(1), Some(SlotState::Done));
        assert_eq!(held.was_released(2), Some(SlotState::Cancelled));

        // Adding a 65th id evicts the oldest (id 1), keeping id 2.
        held.record_released(65, SlotState::Done);
        assert_eq!(held.was_released(1), None);
        assert_eq!(held.was_released(2), Some(SlotState::Cancelled));
        assert_eq!(held.was_released(65), Some(SlotState::Done));
    }

    #[test]
    fn queued_slot_does_not_spend_keep_limit_until_it_runs() {
        let mut held = HeldSlots::new();
        held.take_with_state(10, "s10".into(), Some(10 * 60), true, t(0));
        // Still queued after 45 min (past the 30 min run limit): keeps renewing.
        assert_eq!(held.to_renew(t(45)), vec![10]);
        // Starts running at t(45): gets a fresh 30 min run keep limit until t(75).
        held.mark_running(10, t(45));
        assert_eq!(held.to_renew(t(74)), vec![10]);
        assert_eq!(held.to_renew(t(75)), Vec::<u64>::new());
    }
}
