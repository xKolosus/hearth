//! The right inspector's collapsible sections: the TEAM summary, the one-line summaries that stay visible when a
//! section is closed, and the clicks that fold the sections and the Team block.

use crate::theme::{TEXT_SECONDARY, TEXT_HEADER};
use super::subagents::row_title;
use super::team_icons::{draw_gauge, draw_status_icon};
use super::team_tree::{compact_ago, is_live_status, own_queued_slot, row_status, team_counts, tokens_cell, RowStatus};
use super::{
    draw_provider_logo, format_duration, format_tokens, get_list_scroll, set_list_scroll,
    summarize_provider_quota, truncate_clean, Align, AuxSection, Canvas, DateTime, Ellipsis, Id, Ids, Label, Len,
    Palette, Provider, QuotaBucket, Rc, Rect, RelayUiState, SessionRecord, Style, TeamClick, Ui, Utc, RADII,
};
use hearth_core::delegation::{lead_tree, LeadTree, DEFAULT_MAX_DEPTH};

const MAX_INSPECTOR_COMPLETED: usize = 6;

/// A provider's quota as a gauge: how full the bar is and what to write beside it.
pub(super) struct QuotaView {
    pub fraction: f32,
    pub label: String,
    /// What is left (0..1) and whether it is a guess: the gauge's tone (provider hue stays in marks).
    pub left: f64,
    pub estimate: bool,
}

impl QuotaView {
    pub fn ink(&self, p: &Palette) -> hyperpane::canvas::Color {
        crate::theme::quota_tone_color(self.left, self.estimate, p)
    }
}

/// What the provider's governing window has left, as the titlebar says it: "Wk 10%", with "~" for a guess. `None`
/// means the provider has no quota to show (a local model): the UI says "free" and draws no gauge.
pub(super) fn team_quota(buckets: &[QuotaBucket], provider: Provider) -> Option<QuotaView> {
    let s = summarize_provider_quota(buckets, provider);
    let label = super::titlebar::plan_label(&s).trim_end_matches(" left").to_string();
    s.remaining_fraction.map(|f| QuotaView { fraction: crate::theme::plan_share(f) as f32, label, left: f, estimate: s.is_estimate })
}

/// What stands where a provider has no number: a plan has limits though none of its readings holds now.
pub(super) fn no_number(provider: Provider) -> &'static str {
    if matches!(provider, Provider::Google | Provider::Anthropic) { "--" } else { "free" }
}

impl RelayUiState {
    /// The selected session with everything under it, or `None` when nothing is selected.
    pub(super) fn selected_team(&self) -> Option<LeadTree<'_>> {
        let sel = self.selected_session_id.as_deref()?;
        let tree = lead_tree(&self.snapshot.all_sessions, &self.team.delegations, sel, DEFAULT_MAX_DEPTH);
        (!tree.rows.is_empty()).then_some(tree)
    }

    /// Keeps the delegation links read from hearth.db. A changed map forces the next snapshot to redraw the feed.
    pub fn set_delegations(&mut self, links: std::collections::HashMap<String, String>) {
        if links != self.team.delegations {
            self.team.delegations = links;
            self.selected_sig = 0;
        }
    }

    pub fn set_started(&mut self, links: std::collections::HashMap<String, String>) {
        if links != self.team.started {
            self.team.started = links;
            self.threads_sig = 0;
        }
    }

    /// Shows or hides the TEAM section and fills it: provider rollups, who needs you, and clickable active/completed rows.
    pub(super) fn refresh_team_section(&self, ui: &mut Ui, ids: &mut Ids) {
        let p = self.palette;
        let f = super::fonts();
        let now = Utc::now();
        ui.clear(ids.aux_team_body);
        ids.prune_context_targets(ui);
        ids.subagent_open_buttons.retain(|(id, _)| ui.nodes.get(*id).is_some_and(|n| n.parent.is_some()));
        ids.team_clicks.retain(|(id, _)| ui.nodes.get(*id).is_some_and(|n| n.parent.is_some()));
        let Some(team) = ids.aux_sections.iter().find(|s| s.kind == AuxSection::Team) else { return };
        let tree = self.selected_team().filter(|t| t.descendants() > 0);
        for id in [Some(team.card), team.after].into_iter().flatten() {
            ui.set_visible(id, tree.is_some());
        }
        let Some(tree) = tree else { return };
        let (agents, working) = team_counts(&tree);
        let summary = if working > 0 {
            format!("{} · {working} working", crate::project_picker::plural(agents, "agent"))
        } else {
            format!("{} completed", tree.descendants())
        };
        ui.set_text(team.summary, &summary);
        let counting = self.counting_quota();
        for tot in &tree.totals {
            let prov = tot.provider;
            let row = ui.row(ids.aux_team_body, Style::new().w(Len::Fill(1.0)).h(Len::Px(30.0)).cross(Align::Center).gap(8.0));
            ui.custom(row, Rc::new(move |c: &mut dyn Canvas, r: Rect| draw_provider_logo(c, r, prov)), Style::new().size(16.0, 16.0));
            ui.text(row, Label::new(&format!("{}", tot.running), f.tab_bold, TEXT_SECONDARY, p.ink), Style::new());
            let rest = format!("of {} · {}", tot.agents, format_tokens(tot.tokens));
            // The counts give way, so the gauges line up and the last word stays inside.
            ui.text(row, Label::new(&rest, f.tab, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
            let quota = team_quota(&counting, prov);
            if let Some(q) = &quota {
                let (frac, fill, track) = (q.fraction, q.ink(&p), p.surface_alt);
                ui.custom(row, Rc::new(move |c: &mut dyn Canvas, r: Rect| draw_gauge(c, r, frac, fill, track)), Style::new().size(44.0, 4.0));
            }
            let label = quota.map_or_else(|| no_number(prov).to_string(), |q| q.label);
            ui.text(row, Label::new(&label, f.sans, TEXT_SECONDARY, p.muted.alpha(190)).align(Align::End).ellipsis(Ellipsis::End), Style::new().w(Len::Px(52.0)));
        }
        needs_you_line(ui, ids.aux_team_body, &p, &f, &tree);

        let lead_id = tree.rows.first().map(|r| r.session.id.clone()).unwrap_or_default();
        let mut active_rows = Vec::new();
        let mut completed_rows = Vec::new();
        for r in tree.rows.iter().skip(1) {
            let s = r.session;
            let status = row_status(s, own_queued_slot(s, self.anvil_status.as_ref()));
            if is_live_status(status) {
                active_rows.push((s, status));
            } else {
                completed_rows.push(s);
            }
        }
        completed_rows.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));

        ui.column(ids.aux_team_body, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));

        for (s, status) in active_rows {
            render_inspector_active_row(ui, ids, &p, &f, now, s, status);
        }

        if !completed_rows.is_empty() {
            let hdr = ui.row(
                ids.aux_team_body,
                Style::new().w(Len::Fill(1.0)).pad(6.0, 4.0, 6.0, 0.0).cross(Align::Center),
            );
            ui.text(
                hdr,
                Label::new(&format!("COMPLETED ({})", completed_rows.len()), f.sans_semi, TEXT_HEADER, p.muted),
                Style::new(),
            );
            let open = self.team.finished_open.contains(&lead_id);
            let shown = if open { completed_rows.len() } else { completed_rows.len().min(MAX_INSPECTOR_COMPLETED) };
            for s in &completed_rows[..shown] {
                render_inspector_completed_row(ui, ids, &p, &f, now, s);
            }
            if completed_rows.len() > MAX_INSPECTOR_COMPLETED {
                let label = if open {
                    "Show fewer".to_string()
                } else {
                    format!("+{} older completed", completed_rows.len() - MAX_INSPECTOR_COMPLETED)
                };
                let toggle = ui.row(
                    ids.aux_team_body,
                    Style::new().w(Len::Fill(1.0)).h(Len::Px(24.0)).pad(6.0, 0.0, 6.0, 0.0).radius(RADII.badge).cross(Align::Center).clickable(),
                );
                ui.set_name(toggle, &label);
                ui.text(toggle, Label::new(&label, f.sans_med, TEXT_SECONDARY, p.muted), Style::new());
                ids.team_clicks.push((toggle, TeamClick::Finished(lead_id)));
            }
        }
    }

    /// Opens or closes each section's body and writes the summaries that need the selected session.
    pub(super) fn sync_aux_sections(&self, ui: &mut Ui, ids: &Ids, sel: Option<&SessionRecord>) {
        for sec in &ids.aux_sections {
            let open = self.team.is_open(sec.kind);
            ui.mark_dirty(sec.chevron);
            let body: Vec<Id> = ui.nodes[sec.card].children.iter().copied().skip(1).collect();
            for id in body {
                let own = id == ids.btn_clean_worktree;
                let show = open && (!own || sel.and_then(|s| s.branch.as_deref()).is_some_and(|b| self.config.is_own_branch(b)));
                ui.set_visible(id, show);
            }
            match sec.kind {
                AuxSection::Session => {
                    ui.set_text(sec.summary, &session_summary(sel, &self.snapshot.ledger_runs));
                    // The status badge would crowd the summary out of a closed header.
                    if !open {
                        ui.set_visible(ids.aux_status_badge, false);
                    }
                }
                AuxSection::Notes => ui.set_text(sec.summary, &notes_summary(sel)),
                _ => {}
            }
        }
    }

    /// Handles a click on a section header or inside the Team block. Returns whether it was one of those.
    pub fn handle_team_click(&mut self, ui: &mut Ui, ids: &mut Ids, id: Id) -> bool {
        if let Some(kind) = ids.aux_sections.iter().find(|s| s.header == id).map(|s| s.kind) {
            self.team.toggle(kind);
            self.refresh_aux_pane(ui, ids);
            ui.damage_all();
            return true;
        }
        let Some(click) = ids.team_clicks.iter().find(|(cid, _)| *cid == id).map(|(_, c)| c.clone()) else {
            return false;
        };
        let set = match click {
            TeamClick::Fold(sid) => (&mut self.team.folded, sid),
            TeamClick::Finished(sid) => (&mut self.team.finished_open, sid),
        };
        if !set.0.remove(&set.1) {
            set.0.insert(set.1);
        }
        let prev_scroll = get_list_scroll(ui, ids.insp_messages_list);
        self.selected_sig = 0;
        self.refresh_inspector(ui, ids);
        self.refresh_aux_pane(ui, ids);
        set_list_scroll(ui, ids.insp_messages_list, prev_scroll);
        ui.damage_all();
        true
    }
}

fn session_summary(sel: Option<&SessionRecord>, runs: &[hearth_core::LedgerRun]) -> String {
    sel.map_or_else(String::new, |s| format!("{} · {} active", crate::project_picker::plural(s.turn_count as usize, "turn"), format_duration(super::inspector::session_times(s, runs).1)))
}

fn notes_summary(sel: Option<&SessionRecord>) -> String {
    let notes = sel.map_or("", |s| s.notes.trim());
    if notes.is_empty() {
        "empty".to_string()
    } else {
        truncate_clean(notes, 48)
    }
}

/// The red line under the provider rows: how many need the person, and the first title.
fn needs_you_line(ui: &mut Ui, body: Id, p: &Palette, f: &crate::theme::Fonts, tree: &LeadTree<'_>) {
    let asking: Vec<&SessionRecord> =
        tree.rows.iter().skip(1).map(|r| r.session).filter(|s| !s.pending_questions.is_empty()).collect();
    let Some(first) = asking.first() else { return };
    let row = ui.row(
        body,
        Style::new().w(Len::Fill(1.0)).h(Len::Px(30.0)).pad(8.0, 0.0, 8.0, 0.0).radius(RADII.control).fill(p.red_bg).cross(Align::Center).gap(8.0),
    );
    ui.set_name(row, "Team needs you");
    let pal = *p;
    ui.custom(row, Rc::new(move |c: &mut dyn Canvas, r: Rect| draw_status_icon(c, r, RowStatus::Needs, &pal)), Style::new().size(15.0, 15.0));
    let text = format!("{} needs you · {}", asking.len(), truncate_clean(&row_title(first), 80));
    ui.text(row, Label::new(&text, f.sans, TEXT_SECONDARY, p.red).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
}

fn render_inspector_active_row(
    ui: &mut Ui,
    ids: &mut Ids,
    p: &Palette,
    f: &crate::theme::Fonts,
    now: DateTime<Utc>,
    s: &SessionRecord,
    status: RowStatus,
) {
    let title = row_title(s);
    let row = ui.row(
        ids.aux_team_body,
        Style::new().w(Len::Fill(1.0)).h(Len::Px(28.0)).pad(6.0, 0.0, 6.0, 0.0).radius(RADII.badge).cross(Align::Center).gap(6.0).clickable(),
    );
    ui.set_name(row, &format!("Inspector team {title}"));
    ids.subagent_open_buttons.push((row, s.id.clone()));
    ids.set_context_target(
        row,
        super::ContextMenuTarget::TeamRow {
            session_id: s.id.clone(),
            parent_id: s.parent_session_id.clone(),
            has_children: false,
            is_folded: false,
            is_running: matches!(status, RowStatus::Running),
            last_output: s.last_message.clone(),
        },
    );
    let pal = *p;
    ui.custom(row, Rc::new(move |c: &mut dyn Canvas, r: Rect| draw_status_icon(c, r, status, &pal)), Style::new().size(13.0, 13.0));
    let prov = s.provider;
    ui.custom(row, Rc::new(move |c: &mut dyn Canvas, r: Rect| draw_provider_logo(c, r, prov)), Style::new().size(13.0, 13.0));
    ui.text(row, Label::new(&title, f.sans_med, TEXT_SECONDARY, p.ink).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
    let ago = compact_ago(s.updated_at, now);
    let tok = s.tokens.total();
    let meta = match (ago.is_empty(), tok > 0) {
        (false, true) => format!("{ago} · {}", tokens_cell(tok)),
        (false, false) => ago,
        (true, true) => tokens_cell(tok),
        (true, false) => String::new(),
    };
    if !meta.is_empty() {
        ui.text(row, Label::new(&meta, f.tab, TEXT_SECONDARY, p.muted), Style::new());
    }
}

fn render_inspector_completed_row(
    ui: &mut Ui,
    ids: &mut Ids,
    p: &Palette,
    f: &crate::theme::Fonts,
    now: DateTime<Utc>,
    s: &SessionRecord,
) {
    let title = row_title(s);
    let row = ui.row(
        ids.aux_team_body,
        Style::new().w(Len::Fill(1.0)).h(Len::Px(26.0)).pad(6.0, 0.0, 6.0, 0.0).radius(RADII.badge).cross(Align::Center).gap(6.0).clickable(),
    );
    ui.set_name(row, &format!("Inspector completed {title}"));
    ids.subagent_open_buttons.push((row, s.id.clone()));
    ids.set_context_target(
        row,
        super::ContextMenuTarget::TeamRow {
            session_id: s.id.clone(),
            parent_id: s.parent_session_id.clone(),
            has_children: false,
            is_folded: false,
            is_running: false,
            last_output: s.last_message.clone(),
        },
    );
    let pal = *p;
    ui.custom(row, Rc::new(move |c: &mut dyn Canvas, r: Rect| draw_status_icon(c, r, RowStatus::Done, &pal)), Style::new().size(12.0, 12.0));
    let prov = s.provider;
    ui.custom(row, Rc::new(move |c: &mut dyn Canvas, r: Rect| draw_provider_logo(c, r, prov)), Style::new().size(12.0, 12.0));
    ui.text(row, Label::new(&title, f.sans, TEXT_SECONDARY, p.body).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
    let ago = compact_ago(s.updated_at, now);
    if !ago.is_empty() {
        ui.text(row, Label::new(&ago, f.tab, TEXT_SECONDARY, p.muted), Style::new());
    }
}
