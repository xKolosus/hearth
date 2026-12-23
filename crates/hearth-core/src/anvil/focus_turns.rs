//! How a focus orders the queue. Its project's jobs come first; inside the project, short checks go before long jobs.
//! The others use the room that is left when they are sure to be done before a waiting job of the project could start;
//! while none of the project's waits, they start only if they are short or leave half the PC to it, since its next job
//! may come any moment. Nothing that runs is stopped, and ids never change: when the focus ends, the old order is back
//! by itself.

use super::focus::{Focus, FocusBook, SlotProject, MAX_FOCUS_HOURS};
use super::scheduler::{Event, Room, Scheduler};
use super::budget::Load;
use super::slot::{Slot, SlotId, SlotState};
use chrono::{DateTime, Duration, Utc};
use std::collections::{HashMap, HashSet};

/// How many jobs of its own project may start ahead of a long one that waits.
pub const MOST_PASSES: u8 = 2;

impl Scheduler {
    /// The focus that is on, if any. One whose time has come is still here until [`Scheduler::expire_focus`].
    pub fn focus(&self) -> Option<&Focus> {
        self.focus.active.as_ref()
    }

    pub fn focus_book(&self) -> &FocusBook {
        &self.focus
    }

    /// Gives the scheduler its focus back (hearth.db, after a restart).
    pub fn set_focus_book(&mut self, book: FocusBook) {
        self.focus = book;
    }

    /// Puts a project first, in place of any focus that is on. One other waiting job is owed a start first when it
    /// already waited out an earlier focus, or when changing a focus keeps one on for more than a day on end.
    pub fn set_focus(&mut self, focus: Focus, now: DateTime<Utc>) {
        self.expire_focus(now);
        let book = &mut self.focus;
        if book.active.is_some() {
            if focus.until - book.since.unwrap_or(now) > Duration::hours(MAX_FOCUS_HOURS) {
                book.since = Some(now);
                book.owed_before.get_or_insert(now);
            }
        } else {
            book.since = Some(now);
            book.owed_before = book.ended_at;
        }
        book.active = Some(focus);
        self.let_through = self.owed_turn(now);
    }

    /// Ends the focus; returns it, or `None` when none was on.
    pub fn end_focus(&mut self, now: DateTime<Utc>) -> Option<Focus> {
        let ended = self.focus.active.take()?;
        self.focus = FocusBook { ended_at: Some(now), ..FocusBook::default() };
        self.let_through = None;
        Some(ended)
    }

    /// Ends the focus if its time has come; returns it then.
    pub fn expire_focus(&mut self, now: DateTime<Utc>) -> Option<Focus> {
        let until = self.focus.active.as_ref()?.until;
        if now < until {
            return None;
        }
        self.end_focus(until)
    }

    /// Records the main folder of the repository slot `id` runs in.
    pub fn set_folder(&mut self, id: SlotId, folder: Option<String>) {
        let project = SlotProject { folder: folder.filter(|f| !f.trim().is_empty()), ..self.project(id) };
        self.set_project(id, project);
    }

    /// Gives slot `id` its project back (hearth.db, after a restart).
    pub fn set_project(&mut self, id: SlotId, project: SlotProject) {
        if project.is_default() {
            self.projects.remove(&id);
        } else {
            self.projects.insert(id, project);
        }
    }

    pub fn project(&self, id: SlotId) -> SlotProject {
        self.projects.get(&id).cloned().unwrap_or_default()
    }

    /// Whether slot `id` is a job of the project that goes first.
    pub fn in_focus(&self, id: SlotId) -> bool {
        let (Some(focus), Some(slot)) = (self.focus(), self.get(id)) else { return false };
        focus.covers(self.projects.get(&id).and_then(|p| p.folder.as_deref()), &slot.repo)
    }

    /// Queued slots in the order they are considered.
    pub fn line(&self) -> Vec<SlotId> {
        let queued: Vec<SlotId> = self.queued().map(|s| s.id).collect();
        if self.focus().is_none() {
            return queued;
        }
        let first = self.let_through.filter(|id| queued.contains(id));
        let (ours, others): (Vec<SlotId>, Vec<SlotId>) =
            queued.into_iter().filter(|id| Some(*id) != first).partition(|id| self.in_focus(*id));
        first.into_iter().chain(self.turns(&ours)).chain(others).collect()
    }

    /// Whether slot `id`, of another project, may not start now even with room for it and none of the project's jobs
    /// waiting: with "only", always; otherwise when it could shut the project out for long. It needs the whole PC, or
    /// it is not short and either leans on the disk or would leave the project less than half the cores or half the
    /// memory, counting everything that runs for others. The job let through first is not bound by this.
    pub(super) fn shuts_out(&self, id: SlotId) -> bool {
        let (Some(focus), Some(slot)) = (self.focus(), self.get(id)) else { return false };
        if self.in_focus(id) || self.let_through == Some(id) {
            return false;
        }
        if focus.only || slot.weight.exclusive {
            return true;
        }
        #[cfg(test)]
        if let Some(most) = self.trial_minutes {
            let usual = slot.expected_secs.map(|secs| secs.div_ceil(60));
            return most != u32::MAX && self.cap(id).max_minutes.or(usual).is_none_or(|minutes| minutes > most);
        }
        if self.is_check(slot) {
            return false;
        }
        let mut others = Load::of(self.running().filter(|s| !self.in_focus(s.id)).map(|s| &s.weight));
        others.add(&slot.weight);
        slot.weight.is_disk_heavy() || others.cores * 2 > self.budget.cores || others.ram_mb * 2 > self.budget.ram_mb
    }

    /// "waits: Hearth goes first until 21:45", for a job the focus holds back: one of the project's waits, or this one
    /// could shut it out for long. A job that only waits for room is not held by it.
    pub(super) fn held_by_focus(&self, id: SlotId, now: DateTime<Utc>) -> Option<String> {
        let focus = self.focus().filter(|f| now < f.until)?;
        let slot = self.get(id).filter(|s| s.state == SlotState::Queued)?;
        let night_open = self.night.is_open(now);
        if self.in_focus(id) || self.let_through == Some(id) || self.deferred_now(slot, night_open) {
            return None;
        }
        let held = self.shuts_out(id)
            || self.queued().any(|s| self.in_focus(s.id) && !self.deferred_now(s, night_open));
        held.then(|| format!("waits: {}", focus.line(&self.night.local_time(focus.until).format("%H:%M").to_string())))
    }

    /// Whether slot `id` is a long job of the project that others were let past as often as they may.
    pub(super) fn passed_enough(&self, id: SlotId) -> bool {
        self.projects.get(&id).is_some_and(|p| p.passed >= MOST_PASSES) && self.in_focus(id)
    }

    /// A short check: a declared cap within the short limit. A job that needs the whole PC is not one.
    fn is_check(&self, slot: &Slot) -> bool {
        !slot.weight.exclusive && self.backfill.is_short(self.cap(slot.id).max_minutes)
    }

    /// The order of the project's own jobs `ours` (given oldest first): short checks before long jobs, the oldest first
    /// among equals. A long one is passed at most [`MOST_PASSES`] times; one that runs alone or holds the build lock,
    /// never.
    fn turns(&self, ours: &[SlotId]) -> Vec<SlotId> {
        let mut left: Vec<&Slot> = ours.iter().filter_map(|id| self.get(*id)).collect();
        let mut passed: HashMap<SlotId, u8> = left.iter().map(|s| (s.id, self.project(s.id).passed)).collect();
        let mut order = Vec::with_capacity(left.len());
        while !left.is_empty() {
            let may_pass = |s: &Slot| {
                !s.weight.exclusive && !self.order(s.id).strict && passed.get(&s.id).is_none_or(|n| *n < MOST_PASSES)
            };
            let next = left
                .iter()
                .position(|s| self.is_check(s) || !may_pass(s))
                .filter(|i| self.is_check(left[*i]))
                .unwrap_or(0);
            for s in &left[..next] {
                *passed.entry(s.id).or_default() += 1;
            }
            order.push(left.remove(next).id);
        }
        order
    }

    /// Counts the start of `started` against every older long job of the project that still waits.
    fn note_pass(&mut self, started: SlotId, ours: &[SlotId]) {
        for &id in ours.iter().filter(|id| **id < started) {
            let long = self.get(id).is_some_and(|s| s.state == SlotState::Queued && !self.is_check(s));
            if long {
                let entry = self.projects.entry(id).or_default();
                entry.passed = entry.passed.saturating_add(1);
            }
        }
    }

    /// The other project's job that goes before the focus, when one is owed: the oldest that has waited since before
    /// the debt. One that waits for the night is taken only when no other is there.
    fn owed_turn(&self, now: DateTime<Utc>) -> Option<SlotId> {
        let before = self.focus.owed_before?;
        let night_open = self.night.is_open(now);
        let owed = || self.queued().filter(|s| s.created_at <= before && !self.in_focus(s.id));
        owed().find(|s| !self.deferred_now(s, night_open)).or_else(|| owed().next()).map(|s| s.id)
    }

    /// Grants during a focus. `waiting`: the queued slots that may start at this hour, oldest first.
    pub(super) fn grant_in_focus(&mut self, waiting: &[SlotId], now: DateTime<Utc>, room: &mut Room) -> Vec<Event> {
        let mut events = Vec::new();
        let only = self.focus().is_some_and(|f| f.only);
        let (ours, others): (Vec<SlotId>, Vec<SlotId>) = waiting.iter().copied().partition(|id| self.in_focus(*id));

        self.let_through = self.owed_turn(now);
        if self.let_through.is_none() {
            self.focus.owed_before = None;
        }
        if let Some(first) = self.let_through.filter(|id| waiting.contains(id)) {
            if !self.fits(first, room) {
                // It holds the line for everyone, as any job does whose turn has come and is not passed.
                if self.backfill.enabled {
                    let mut behind = self.turns(&ours);
                    behind.extend(others.iter().copied().filter(|id| *id != first && !only));
                    self.fill_behind(first, &behind, &ours, now, room, &mut events);
                }
                return events;
            }
            events.push(self.start(first, now, room));
            self.focus.owed_before = None;
            self.let_through = None;
        }

        let mut tried: HashSet<SlotId> = HashSet::new();
        let mut head = None;
        while head.is_none() {
            let left: Vec<SlotId> = self.still_queued(&ours).into_iter().filter(|id| !tried.contains(id)).collect();
            let Some(&next) = self.turns(&left).first() else { break };
            if self.fits(next, room) {
                events.push(self.start(next, now, room));
                self.note_pass(next, &ours);
                // A long job that was just passed for the last time holds the line from here.
                head = tried.iter().copied().filter(|id| self.holds_line(*id, now)).min();
            } else if self.holds_line(next, now) {
                head = Some(next);
            } else {
                tried.insert(next);
            }
        }
        if let (true, Some(head)) = (self.backfill.enabled, head) {
            let behind = self.turns(&self.still_queued(&ours));
            let behind: Vec<SlotId> = behind.into_iter().filter(|id| *id != head).collect();
            self.fill_behind(head, &behind, &ours, now, room, &mut events);
        }

        if only {
            return events;
        }
        // One that could shut the project out waits for the end, or for less to run; it holds no place meanwhile.
        let others: Vec<SlotId> = self.still_queued(&others).into_iter().filter(|id| !self.shuts_out(*id)).collect();
        let ours_left = self.turns(&self.still_queued(&ours));
        let Some(&first) = ours_left.first() else {
            events.extend(self.grant_line(&others, now, room));
            return events;
        };
        // One of the project's waits for the whole PC: nothing may keep it a minute longer.
        if ours_left.iter().any(|id| self.get(*id).is_some_and(|s| s.weight.exclusive)) {
            return events;
        }
        let mut picks = self.backfill_behind(first, &others, now, *room);
        if !self.backfill.enabled {
            // A job that waits with the build lock is not passed by lighter ones of no focus.
            if let Some(strict) = others.iter().position(|id| self.order(*id).strict && !picks.contains(id)) {
                picks.retain(|id| others[..strict].contains(id));
            }
        }
        for id in picks {
            events.push(self.start_backfilled(id, now, room));
        }
        events
    }

    /// Backfill behind `head`, counting each start of the project's own jobs `ours` that passes a long one of them.
    fn fill_behind(
        &mut self,
        head: SlotId,
        behind: &[SlotId],
        ours: &[SlotId],
        now: DateTime<Utc>,
        room: &mut Room,
        events: &mut Vec<Event>,
    ) {
        for id in self.backfill_behind(head, behind, now, *room) {
            let mine = ours.contains(&id);
            if mine && self.still_queued(ours).iter().any(|older| *older < id && self.passed_enough(*older)) {
                continue;
            }
            events.push(self.start_backfilled(id, now, room));
            if mine {
                self.note_pass(id, ours);
            }
        }
    }

    fn still_queued(&self, ids: &[SlotId]) -> Vec<SlotId> {
        ids.iter().copied().filter(|id| self.get(*id).is_some_and(|s| s.state == SlotState::Queued)).collect()
    }
}
