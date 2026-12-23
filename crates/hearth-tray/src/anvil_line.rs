//! Anvil's line in the tray menu: who holds the shared build lock and how many jobs run or wait. Read from the same
//! `Status` answer `hearth anvil` prints (hearth-tui's anvil_cmd.rs). Pure.

use hearth_core::anvil::SlotState;
use hearth_core::serve::SlotView;

/// How serve names the hold it takes for the shared build lock file (`parse_lock_line` in hearth-core's
/// serve/external_lock.rs): holder "<who> (build.lock)", with `<who>` alone in the slot's repo.
const BUILD_LOCK_SUFFIX: &str = " (build.lock)";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AnvilLine {
    pub lock_holder: Option<String>,
    /// Running jobs, the build lock's own hold not counted.
    pub running: u32,
    /// Queued, not deferred.
    pub queued: u32,
    /// Queued for the night window, and when it opens ("22:00").
    pub deferred: u32,
    pub deferred_until: Option<String>,
}

impl AnvilLine {
    /// `slots` holds live slots and recently finished ones; only the live ones count.
    pub fn from_slots(slots: &[SlotView]) -> AnvilLine {
        let mut line = AnvilLine::default();
        for view in slots {
            let slot = &view.slot;
            match slot.state {
                SlotState::Running if slot.holder.ends_with(BUILD_LOCK_SUFFIX) => {
                    line.lock_holder = Some(slot.repo.clone());
                }
                SlotState::Running => line.running += 1,
                SlotState::Queued => match &view.deferred {
                    Some(d) => {
                        line.deferred += 1;
                        line.deferred_until.get_or_insert_with(|| d.opens_at.clone());
                    }
                    None => line.queued += 1,
                },
                _ => {}
            }
        }
        line
    }

    pub fn label(&self) -> String {
        let mut parts = Vec::new();
        if self.running > 0 {
            parts.push(format!("{} running", self.running));
        }
        if self.queued > 0 {
            parts.push(format!("{} queued", self.queued));
        }
        if self.deferred > 0 {
            let to = self.deferred_until.as_deref().map_or(String::new(), |t| format!(" to {t}"));
            parts.push(format!("{} deferred{to}", self.deferred));
        }
        let jobs = (!parts.is_empty()).then(|| parts.join(", "));
        match (&self.lock_holder, jobs) {
            (None, None) => "Anvil: idle".into(),
            (Some(who), None) => format!("Anvil: build.lock held by {who}"),
            (None, Some(jobs)) => format!("Anvil: {jobs}"),
            (Some(who), Some(jobs)) => format!("Anvil: build.lock held by {who} · {jobs}"),
        }
    }
}

/// Unread agent mail over all sessions, from `StatusView::unread` (hearth.db's `unread_message_counts`).
pub fn unread_total(unread: &[(String, u32)]) -> u32 {
    unread.iter().map(|(_, n)| *n).fold(0, u32::saturating_add)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use hearth_core::anvil::{JobKind, Slot, Weight};
    use hearth_core::serve::parse_lock_line;

    fn slot(id: u64, holder: &str, repo: &str, state: SlotState) -> SlotView {
        let now = Utc::now();
        SlotView {
            slot: Slot {
                id,
                holder: holder.into(),
                provider: None,
                repo: repo.into(),
                command: "cargo build".into(),
                kind: JobKind::Build,
                weight: Weight::exclusive(),
                pid: 0,
                expected_secs: None,
                state,
                lease_expires_at: now,
                created_at: now,
                started_at: Some(now),
                ended_at: None,
                night_only: false,
                night_skip: false,
                failed: None,
                session: None,
                name: None,
            },
            position: None,
            deferred: None, waits_for: None,
        }
    }

    #[test]
    fn the_build_lock_hold_is_named_and_not_counted_as_a_job() {
        // Built from serve's own parser, so a change to how serve names the hold breaks this test, not the tray.
        let (hold, _) = parse_lock_line("parrots-ui 2026-12-13T19:03:28+01:00 cargo build, cap 15");
        let slots = vec![
            slot(1, &hold.holder, &hold.repo, SlotState::Running),
            slot(2, "hearth", "hearth", SlotState::Running),
            slot(3, "lore", "lore", SlotState::Queued),
            slot(4, "old", "old", SlotState::Done),
        ];
        let line = AnvilLine::from_slots(&slots);
        assert_eq!(line, AnvilLine { lock_holder: Some("parrots-ui".into()), running: 1, queued: 1, ..AnvilLine::default() });
        assert_eq!(line.label(), "Anvil: build.lock held by parrots-ui · 1 running, 1 queued");
    }

    #[test]
    fn labels_say_only_what_is_there() {
        assert_eq!(AnvilLine::default().label(), "Anvil: idle");
        assert_eq!(AnvilLine { running: 2, ..AnvilLine::default() }.label(), "Anvil: 2 running");
        assert_eq!(AnvilLine { queued: 3, ..AnvilLine::default() }.label(), "Anvil: 3 queued");
        let held = AnvilLine { lock_holder: Some("props".into()), ..AnvilLine::default() };
        assert_eq!(held.label(), "Anvil: build.lock held by props");
    }

    #[test]
    fn jobs_deferred_to_the_night_are_counted_apart_from_the_queue() {
        let mut deferred = slot(5, "hp", "hp", SlotState::Queued);
        deferred.deferred = Some(hearth_core::anvil::NightRule::default().deferral(JobKind::Bench));
        let slots = vec![slot(1, "a", "a", SlotState::Running), slot(2, "b", "b", SlotState::Queued), deferred];
        let line = AnvilLine::from_slots(&slots);
        assert_eq!((line.queued, line.deferred), (1, 1));
        assert_eq!(line.label(), "Anvil: 1 running, 1 queued, 1 deferred to 22:00");
        let only = AnvilLine { deferred: 2, deferred_until: Some("22:00".into()), ..AnvilLine::default() };
        assert_eq!(only.label(), "Anvil: 2 deferred to 22:00");
    }

    #[test]
    fn unread_mail_is_summed_over_sessions() {
        assert_eq!(unread_total(&[("a".into(), 2), ("b".into(), 1)]), 3);
        assert_eq!(unread_total(&[]), 0);
    }
}
