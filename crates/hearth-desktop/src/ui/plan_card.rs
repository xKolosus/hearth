//! What the selected session is working on: its plan as a card at the end of the feed, and the step it is on in the
//! strip above the composer, whether Hearth runs the session or another app does (`hearth_core::work`).

use super::team_icons::{draw_chevron, draw_status_icon};
use super::team_tree::RowStatus;
use super::*;
use hearth_core::model::{format_duration, LiveStatus};
use hearth_core::work::{StepState, Work};

const HEADER_H: f32 = 28.0;
const STEP_H: f32 = 26.0;
/// How much of what the session does fits in the header.
const STATE_CHARS: usize = 32;
/// And in the Inspector, where the state shares its line with the section's name; a longer one is "Working" there.
const PANEL_CHARS: usize = 22;
/// One pulse of the live strip's dots.
const PULSE_MS: i64 = 1_400;

/// The card's one-line summary: the current step while there is one.
fn summary(work: &Work) -> String {
    let total = work.plan.len();
    match work.current_step() {
        Some((n, _)) => format!("Step {n} of {total}"),
        None => format!("{} of {total} done", work.done_count()),
    }
}

/// Seconds as a clock that does not jitter while it runs: whole seconds, never tenths.
pub(super) fn elapsed(since: Option<DateTime<Utc>>, now: DateTime<Utc>) -> String {
    since.map(|t| format_duration((now - t).num_seconds().max(0) as f64)).map_or(String::new(), |s| s.replace(".0s", "s"))
}

impl RelayUiState {
    /// Whether the session is in a turn, in Hearth or in another app. One that waits for an answer is not.
    pub(super) fn is_working(&self, s: &SessionRecord) -> bool {
        if !s.pending_questions.is_empty() || matches!(s.status, SessionStatus::Waiting) {
            return false;
        }
        let busy = s.live.as_ref().is_some_and(|l| l.status == LiveStatus::Busy);
        busy || matches!(s.status, SessionStatus::Answering | SessionStatus::ToolUse(_)) || self.runs.shown_for(Some(&s.id)).is_some()
    }

    pub fn selected_is_working(&self) -> bool {
        self.selected_session().is_some_and(|s| self.is_working(s))
    }

    /// The selected session while another app runs its turn.
    pub fn working_elsewhere(&self) -> Option<&SessionRecord> {
        self.selected_session().filter(|s| self.shown_run().is_none() && self.is_working(s))
    }

    fn plan_expanded(&self, s: &SessionRecord) -> bool {
        self.plan_open.unwrap_or_else(|| self.is_working(s))
    }

    /// Draws the plan at the end of the feed. A finished plan stays only while its turn runs.
    pub(super) fn render_plan(&self, ui: &mut Ui, ids: &mut Ids, s: &SessionRecord) {
        ids.btn_toggle_plan = None;
        let work = &s.work;
        if work.plan.is_empty() || (work.is_plan_finished() && !self.is_working(s)) {
            return;
        }
        let (p, f) = (self.palette, fonts());
        let open = self.plan_expanded(s);
        let card = ui.column(
            ids.insp_messages_list,
            Style::new().w(Len::Fill(1.0)).radius(RADII.card).fill(p.surface).border(1.0, p.line).pad(6.0, 6.0, 6.0, 6.0),
        );
        ui.set_name(card, "Plan");
        let hdr = ui.row(
            card,
            Style::new().w(Len::Fill(1.0)).h(Len::Px(HEADER_H)).pad(10.0, 0.0, 10.0, 0.0).cross(Align::Center).gap(10.0).clickable(),
        );
        ui.set_name(hdr, if open { "Collapse plan" } else { "Expand plan" });
        let ink = p.muted;
        ui.custom(hdr, Rc::new(move |c: &mut dyn Canvas, r: Rect| draw_chevron(c, r, open, ink)), Style::new().size(14.0, 14.0));
        ui.text(hdr, Label::new("Plan", f.sans_semi, TEXT_UI, p.ink), Style::new());
        ui.text(hdr, Label::new(&summary(work), f.tab, TEXT_SECONDARY, p.muted), Style::new());
        let current = work.current_step().filter(|_| !open).map(|(_, s)| s.text.as_str()).unwrap_or_default();
        ui.text(hdr, Label::new(current, f.sans, TEXT_SECONDARY, p.body).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
        ids.btn_toggle_plan = Some(hdr);
        if !open {
            return;
        }
        for step in &work.plan {
            let (mark, ink, face) = match step.state {
                StepState::Done => (RowStatus::Done, p.muted, f.sans),
                StepState::Active => (RowStatus::Running, p.ink, f.sans_med),
                StepState::Pending => (RowStatus::Queued, p.body, f.sans),
            };
            let row = ui.row(
                card,
                Style::new().w(Len::Fill(1.0)).h(Len::Px(STEP_H)).pad(9.0, 0.0, 10.0, 0.0).cross(Align::Center).gap(10.0),
            );
            ui.custom(row, Rc::new(move |c: &mut dyn Canvas, r: Rect| draw_status_icon(c, r, mark, &p)), Style::new().size(16.0, 16.0));
            ui.text(row, Label::new(&step.text, face, TEXT_UI, ink).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
        }
    }

    pub fn toggle_plan(&mut self, ui: &mut Ui, ids: &mut Ids) {
        let Some(open) = self.selected_session().map(|s| self.plan_expanded(s)) else { return };
        let prev_scroll = get_list_scroll(ui, ids.insp_messages_list);
        self.plan_open = Some(!open);
        self.selected_sig = 0;
        self.refresh_inspector(ui, ids);
        set_list_scroll(ui, ids.insp_messages_list, prev_scroll);
        let card = ids.btn_toggle_plan.and_then(|header| ui.nodes[header].parent);
        if let Some(card) = card.filter(|_| !open) {
            // It is the last thing of the feed: its steps open below the edge of the window.
            ui.layout();
            show_whole(ui, ids.insp_messages_list, card);
        }
        ui.damage_all();
    }

    /// What the selected session does now, while it is in a turn.
    fn state_word(&self) -> Option<String> {
        let doing = self.selected_session().and_then(|s| s.work.doing.clone());
        match self.shown_run() {
            Some(run) if run.is_stopping() => Some(run.strip_text()),
            Some(run) if !run.asks.is_empty() => Some("Waiting for your answer".to_string()),
            Some(run) if run.retrying.is_some() => Some(run.strip_text()),
            Some(run) => Some(doing.unwrap_or_else(|| run.strip_text())),
            None => self.working_elsewhere().map(|_| doing.unwrap_or_else(|| "Thinking".to_string())),
        }
    }

    /// The state in the conversation's header and in the Inspector: the words of the strip above the composer, while it shows.
    pub(super) fn refresh_state_word(&self, ui: &mut Ui, ids: &Ids) {
        let Some(sel) = self.selected_session() else { return };
        let word = self.state_word();
        // The strip above the message box says it while it works: once is enough.
        let works = word.is_some();
        // Another app's session may be at work while its transcript is quiet.
        let shown = if works && !sel.status.is_active() { &SessionStatus::Answering } else { &sel.status };
        let (ink, fill) = calm_status_colors(shown, &self.palette);
        let word = truncate_clean(&word.unwrap_or_else(|| sel.status.human_label()), STATE_CHARS);
        let brief = if word.chars().count() > PANEL_CHARS { "Working" } else { &word };
        for (badge, word) in [(ids.insp_status_badge, word.as_str()), (ids.aux_status_badge, brief)] {
            ui.set_visible(badge, !word.is_empty() && !(works && badge == ids.insp_status_badge));
            ui.set_text(badge, word);
            ui.set_color(badge, ink);
            ui.set_fill(badge, Some(fill));
        }
    }

    /// The strip above the composer: what the session does now, for how long, and the step of its plan that is for.
    pub fn refresh_live_strip(&self, ui: &mut Ui, ids: &Ids) {
        self.refresh_state_word(ui, ids);
        let run = self.shown_run();
        let word = self.state_word();
        ui.set_visible(ids.live_run_strip, word.is_some());
        let Some(label) = word else { return };
        let work = self.selected_session().map(|s| &s.work);
        ui.set_text(ids.live_run_label, &label);
        // A run of Hearth's own counts from the moment its message was sent, whatever it does meanwhile.
        let waits = run.is_some_and(|r| r.is_stopping() || !r.asks.is_empty());
        let since = run.map_or_else(|| work.and_then(|w| w.since), |r| Some(r.sent_at));
        let clock = if waits { String::new() } else { elapsed(since, Utc::now()) };
        ui.set_text(ids.live_run_time, &clock);
        ui.set_visible(ids.btn_stop_run, run.is_some());
        if let Some(run) = run {
            let stop = if run.is_stopping() { "Stopping…".to_string() } else { crate::stop_key::stop_button_label() };
            ui.set_text(ids.btn_stop_run, &stop);
        }

        let step = work.and_then(Work::current_step).map(|(n, s)| format!("Step {n} of {} · {}", work.map_or(0, |w| w.plan.len()), s.text));
        ui.set_visible(ids.live_run_preview, step.is_some());
        if let Some(below) = step {
            ui.set_text(ids.live_run_preview, &below);
        }
    }

    pub fn tick_live_animation(&self, ui: &mut Ui, ids: &Ids) {
        let working = self.shown_run().is_some() || self.working_elsewhere().is_some();
        if working && self.view == ViewMode::Focus && !self.lightbox_open {
            self.refresh_live_strip(ui, ids);
        }
    }

    /// Once a second: every time on screen moves on, and the charts when a minute has passed.
    pub fn tick_clocks(&self, ui: &mut Ui, ids: &Ids) {
        let now = Utc::now();
        clocks::tick(ui, now);
        self.refresh_banner(ui, ids);
        self.tick_elsewhere(ui, ids, now);
        let drawn = self.chart_data.borrow().now;
        if now.timestamp() / 60 != drawn.timestamp() / 60 {
            // A limit may have started over since.
            self.refresh_kpis(ui, ids);
            if self.view == ViewMode::Charts {
                self.refresh_charts_view(ui, ids);
            }
        }
    }

    /// Moves the dots on. Their place comes from the clock, so a late tick changes how smooth they are, never how fast.
    /// They rest while the run waits for an answer: nothing is going on.
    pub fn tick_live_dots(&self, ui: &mut Ui, ids: &Ids) {
        let run = self.shown_run();
        let going = run.map_or_else(|| self.working_elsewhere().is_some(), |r| r.asks.is_empty());
        if going && self.view == ViewMode::Focus && !self.lightbox_open {
            let at = Utc::now().timestamp_millis().rem_euclid(PULSE_MS) as f32 / PULSE_MS as f32;
            self.live_anim_phase.set(at * std::f32::consts::TAU);
            ui.mark_dirty(ids.live_run_dots);
        }
    }
}
