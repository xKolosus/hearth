//! What a session's line in the list says of it, in words, and where the line stands.

use super::*;

/// What someone wants to know of a session without opening it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum RowState {
    /// It waits for the person.
    Asks,
    Failed,
    /// It works, since then: by its own notes, or when Hearth saw it begin.
    Works(Option<DateTime<Utc>>),
    Stopping,
    /// Its turn ended, and a job of it is in the build queue.
    Job { runs: bool },
    /// Its answer has not been read.
    New,
    /// Nor has this one, and it ends with a question.
    Asked,
}

/// Where a session's line stands: by when its last turn began.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Place {
    at: DateTime<Utc>,
    /// Hearth saw it begin.
    seen_begin: bool,
    last_active: DateTime<Utc>,
}

/// A session of another app can look idle for a moment. After this long it is a new turn, and its line moves up.
const SAME_TURN: chrono::Duration = chrono::Duration::minutes(10);

/// A turn's first line is in the session's notes this soon after Hearth sees it at work.
const NOTED_WITHIN: chrono::Duration = chrono::Duration::seconds(5);

/// "26s", "4m 09s", "1h 05m": under an hour it moves each second, so nobody wonders whether it stands still.
fn working_for(since: DateTime<Utc>, now: DateTime<Utc>) -> String {
    match (now - since).num_seconds().max(0) {
        s @ 0..60 => format!("{s}s"),
        s @ 60..3600 => format!("{}m {:02}s", s / 60, s % 60),
        s => format!("{}h {:02}m", s / 3600, s % 3600 / 60),
    }
}

/// "26s", "4m", "1h 05m", for a time that is written again only now and then: with seconds it would jump.
pub(super) fn roughly(secs: f64) -> String {
    match secs.max(0.0) as u64 {
        s @ 0..60 => format!("{s}s"),
        s @ 60..3600 => format!("{}m", s / 60),
        s => format!("{}h {:02}m", s / 3600, s % 3600 / 60),
    }
}

impl RelayUiState {
    pub(super) fn row_state(&self, s: &SessionRecord) -> Option<RowState> {
        let run = self.runs.for_session(&s.id);
        if run.is_some_and(|r| r.is_stopping()) {
            return Some(RowState::Stopping);
        }
        if run.is_some_and(|r| !r.asks.is_empty()) || (run.is_none() && matches!(s.status, SessionStatus::Waiting)) {
            return Some(RowState::Asks);
        }
        if let Some(run) = run {
            return Some(RowState::Works(Some(run.sent_at)));
        }
        if s.status.is_active() {
            let seen = || self.places.get(&s.id).filter(|p| p.seen_begin).map(|p| p.at);
            // Seen at work after the last thing it noted: a new turn, whose start is not in its notes yet.
            let not_noted = seen().filter(|at| s.updated_at.is_some_and(|noted| *at - noted > NOTED_WITHIN));
            return Some(RowState::Works(not_noted.or(s.work.turn_began).or_else(seen)));
        }
        if self.failed_unseen.contains(&s.id) || matches!(s.status, SessionStatus::Error(_)) {
            return Some(RowState::Failed);
        }
        if let Some(&runs) = self.jobs_of.get(&s.id) {
            return Some(RowState::Job { runs });
        }
        self.finished_unseen.get(&s.id).map(|asks| if *asks { RowState::Asked } else { RowState::New })
    }

    /// Whether its project stays open in the list. A failure may be old: the project's own line says it.
    pub(super) fn keeps_open(&self, s: &SessionRecord) -> bool {
        self.row_state(s).is_some_and(|state| state != RowState::Failed)
    }

    /// The right end of a session's line.
    pub(super) fn add_row_state(&self, ui: &mut Ui, row: Id, state: RowState, now: DateTime<Utc>) {
        let (p, f) = (&self.palette, fonts());
        let words = |ui: &mut Ui, at: Id, text: &str, ink: Color| ui.text(at, Label::new(text, f.tab_med, TEXT_SECONDARY, ink), Style::new());
        let part = |ui: &mut Ui, gap: f32| ui.row(row, Style::new().h(Len::Px(20.0)).pad(4.0, 0.0, 8.0, 0.0).gap(gap).cross(Align::Center));
        match state {
            RowState::Asks => {
                let at = part(ui, 0.0);
                pill(ui, at, Tone::Amber, "Asks you", p);
            }
            RowState::Failed => {
                let at = part(ui, 0.0);
                pill(ui, at, Tone::Red, "Failed", p);
            }
            RowState::Stopping => {
                let at = part(ui, 0.0);
                words(ui, at, "Stopping", p.muted);
            }
            RowState::New | RowState::Asked => {
                let (word, ink) = if state == RowState::New { ("Answer", p.google) } else { ("Question", p.amber) };
                let at = part(ui, 5.0);
                ui.column(at, Style::new().size(7.0, 7.0).radius(3.5).fill(ink));
                words(ui, at, word, ink);
            }
            RowState::Job { runs } => {
                let at = part(ui, 0.0);
                words(ui, at, if runs { "Job runs" } else { "In queue" }, p.green);
            }
            RowState::Works(since) => {
                let at = part(ui, 5.0);
                let dots = ui.row(at, Style::new().gap(2.0).cross(Align::Center));
                for strength in [100, 180, 255] {
                    ui.column(dots, Style::new().size(4.0, 4.0).radius(2.0).fill(p.green.alpha(strength)));
                }
                let say = move |now: DateTime<Utc>| since.map_or_else(|| "Working".to_string(), |t| working_for(t, now));
                let now = clocks::shown(now);
                let label = words(ui, at, &say(now), p.green);
                clocks::keep(label, now, say);
            }
        }
    }

    /// How many of a project's sessions are in each state worth a look, at the right end of its line.
    pub(super) fn add_project_states(&self, ui: &mut Ui, row: Id, sessions: &[&SessionRecord]) -> Vec<String> {
        let (p, f) = (&self.palette, fonts());
        let states: Vec<RowState> = sessions.iter().filter(|s| !s.is_subagent).filter_map(|s| self.row_state(s)).collect();
        let kinds: [(fn(&RowState) -> bool, Color, &str); 4] = [
            (|s| matches!(s, RowState::Asks), p.amber, "waiting for you"),
            (|s| matches!(s, RowState::Failed), p.red, "failed"),
            (|s| matches!(s, RowState::Works(_) | RowState::Stopping | RowState::Job { .. }), p.green, "working"),
            (|s| matches!(s, RowState::New | RowState::Asked), p.google, "with a new answer"),
        ];
        let mut said = Vec::new();
        for (is, ink, what) in kinds {
            let n = states.iter().filter(|s| is(s)).count();
            if n > 0 {
                let at = ui.row(row, Style::new().gap(4.0).cross(Align::Center));
                ui.column(at, Style::new().size(6.0, 6.0).radius(3.0).fill(ink));
                ui.text(at, Label::new(&n.to_string(), f.tab_med, TEXT_SECONDARY, ink), Style::new());
                said.push(format!("{n} {what}"));
            }
        }
        said
    }

    /// Pinned first, then by when the last turn began, the newest first. So a line moves when a turn begins in it, and
    /// not with each word it writes, nor when it asks or ends. While the pointer is on the list, none moves.
    pub(super) fn order_sessions(&mut self) {
        let now = Utc::now();
        // What works already when the window opens began at a time nobody knows.
        let first_look = !std::mem::replace(&mut self.looked, true);
        // From the last to the first, so that those that work already keep the order they came in.
        for (i, s) in self.snapshot.all_sessions.iter().rev().filter(|s| s.status.is_active()).enumerate() {
            let begins = Place { at: now + chrono::Duration::microseconds(i as i64), seen_begin: !first_look, last_active: now };
            let place = self.places.entry(s.id.clone()).or_insert(begins);
            if now - place.last_active > SAME_TURN {
                *place = begins;
            }
            place.last_active = now;
        }
        let (places, held) = (&self.places, self.list_held.as_ref());
        self.snapshot.all_sessions.sort_by_cached_key(|s| {
            let at = places.get(&s.id).map(|p| p.at).or(s.updated_at);
            let was = held.map(|ranks| ranks.get(&s.id).copied().unwrap_or(usize::MAX));
            (was, !s.pinned, !s.status.is_active() && s.is_archived_or_old(now), std::cmp::Reverse(at))
        });
    }

    /// Runs after every event: holds the order while the pointer is on the list, and lets go once it left.
    pub fn hold_list(&mut self, ui: &mut Ui, ids: &mut Ids) {
        let on_list = |id: Option<Id>| is_within(ui, id, ids.sidebar_threads_list);
        let (over, pressing) = (on_list(ui.hovered), on_list(ui.pressed));
        if over && self.list_held.is_none() {
            self.list_held = Some(self.snapshot.all_sessions.iter().enumerate().map(|(i, s)| (s.id.clone(), i)).collect());
        } else if !over && !pressing && self.list_held.take().is_some() {
            self.order_sessions();
            self.list_waits = true;
        }
        if self.list_waits && !pressing {
            self.list_waits = false;
            self.refresh_sidebar_threads(ui, ids);
        }
    }
}

/// Whether `id` is `of` or in it.
pub(super) fn is_within(ui: &Ui, id: Option<Id>, of: Id) -> bool {
    std::iter::successors(id, |&n| ui.nodes.get(n).and_then(|n| n.parent)).any(|n| n == of)
}
