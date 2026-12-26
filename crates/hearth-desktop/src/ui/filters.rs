//! What the sessions list shows: one button beside the search opens a panel (what to show, whose, in which order), and
//! what is on stands under the search, each with its own way out. The Board and the Gallery follow it.

use super::ids::SidebarGrouping;
use super::titlebar::{pop_body, pop_overlay, pop_sep, text_w};
#[allow(unused_imports)]
use super::*;
use crate::theme::MENU_ROW_H;
use hyperpane::widgets::UiEvent;

const POP_W: f32 = 236.0;
const HEAD_H: f32 = 26.0;
const SEP_H: f32 = 9.0;
const PAD_X: f32 = 8.0;
const CHIP_H: f32 = 22.0;
const CHIP_GAP: f32 = 5.0;

/// Which sessions are listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SessionShow {
    Recent,
    Working,
    Waiting,
    Archived,
}

impl SessionShow {
    const ALL: [SessionShow; 4] = [SessionShow::Recent, SessionShow::Working, SessionShow::Waiting, SessionShow::Archived];

    fn label(self) -> &'static str {
        match self {
            SessionShow::Recent => "Recent sessions",
            SessionShow::Working => "Working now",
            SessionShow::Waiting => "Waiting for you",
            SessionShow::Archived => "Archived",
        }
    }

    /// What an empty list says.
    pub fn nothing(self) -> &'static str {
        match self {
            SessionShow::Working => "No agent is working right now.",
            SessionShow::Waiting => "Nothing waits for you.",
            SessionShow::Archived => "Nothing is archived.",
            SessionShow::Recent => "No matching sessions.",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterAct {
    Show(SessionShow),
    Assistant(Provider),
    Arrange(SidebarGrouping),
    /// The sessions of another PC, or of this one.
    Pc(Option<u64>),
    /// The chosen project no longer limits the list.
    AllProjects,
    Clear,
}

pub struct FilterIds {
    pub button: Id,
    face: Id,
    /// How many filters are on, and whether the panel is open.
    look: Rc<Cell<(usize, bool)>>,
    chips: Id,
    pub chip_buttons: Vec<(Id, FilterAct)>,
    pub open: Option<OpenFilters>,
}

pub struct OpenFilters {
    pub overlay: Id,
    pub rows: Vec<(Id, FilterAct)>,
}

pub(super) fn build_button(ui: &mut Ui, row: Id, p: Palette) -> (Id, Id, Rc<Cell<(usize, bool)>>) {
    let button = ui.button(
        row,
        ghost_btn("", fonts().sans, TEXT_UI, p.body, &p),
        Style::new().size(CONTROL_H + 2.0, CONTROL_H).radius(RADII.control).fill(p.surface).border(1.0, p.line),
    );
    ui.set_name(button, "Filters");
    let look = Rc::new(Cell::new((0usize, false)));
    let of = Rc::clone(&look);
    let face = ui.custom(
        button,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            let (on, open) = of.get();
            let k = r.h / CONTROL_H;
            let ink = if on > 0 { p.accent } else if open { p.ink } else { p.body };
            let (cx, cy) = (r.x + (CONTROL_H + 2.0) / 2.0 * k, r.y + r.h / 2.0);
            for (dy, knob) in [(-3.0, 2.0), (3.0, -2.0)] {
                let (y, kx, kr) = (cy + dy * k, cx + knob * k, 1.9 * k);
                c.line(cx - 6.5 * k, y, kx - kr, y, ink, 1.4 * k);
                c.line(kx + kr, y, cx + 6.5 * k, y, ink, 1.4 * k);
                c.stroke_round_rect(Rect::new(kx - kr, y - kr, kr * 2.0, kr * 2.0), kr, ink, 1.4 * k);
            }
            if on > 0 {
                let d = 15.0 * k;
                let at = Rect::new(r.right() - d - 6.0 * k, cy - d / 2.0, d, d);
                c.fill_round_rect(at, d / 2.0, p.accent);
                // Shaping scales by the zoom, which the box has already.
                let n = text::shape(fonts().sans_semi, 10.0 * k / crate::theme::zoom(), &on.to_string());
                c.draw_text(&n, at.x + (d - n.width) / 2.0, at.y + d * 0.74, p.on_accent);
            }
        }),
        Style::new().w(Len::Fill(1.0)).h(Len::Px(CONTROL_H)),
    );
    (button, face, look)
}

pub(super) fn build_chips(ui: &mut Ui, side_top: Id) -> Id {
    let chips = ui.column(side_top, Style::new().w(Len::Fill(1.0)).gap(CHIP_GAP));
    ui.set_visible(chips, false);
    chips
}

impl FilterIds {
    pub(super) fn new((button, face, look): (Id, Id, Rc<Cell<(usize, bool)>>), chips: Id) -> FilterIds {
        FilterIds { button, face, look, chips, chip_buttons: Vec::new(), open: None }
    }
}

impl RelayUiState {
    /// Whether the assistant filter lets this one through.
    pub fn shows_provider(&self, provider: Provider) -> bool {
        self.only.is_empty() || self.only.contains(&provider)
    }

    pub(super) fn filtering(&self) -> bool {
        self.show != SessionShow::Recent || !self.only.is_empty()
    }

    pub(super) fn waits_for_person(&self, s: &SessionRecord) -> bool {
        matches!(s.status, SessionStatus::Waiting) || !s.pending_questions.is_empty() || self.runs.for_session(&s.id).is_some_and(|r| !r.asks.is_empty())
    }

    pub(super) fn fits_show(&self, s: &SessionRecord, show: SessionShow, now: DateTime<Utc>) -> bool {
        let archived = s.archived || (!s.pinned && s.is_archived_or_old(now));
        match show {
            SessionShow::Recent => !archived,
            SessionShow::Working => !archived && (s.status.is_active() || self.runs.for_session(&s.id).is_some()),
            SessionShow::Waiting => !archived && self.waits_for_person(s),
            SessionShow::Archived => archived,
        }
    }

    /// The conversation on screen keeps its line when its agent ends and "Working now" is on.
    pub(super) fn stays_listed(&self, s: &SessionRecord) -> bool {
        matches!(self.show, SessionShow::Working | SessionShow::Waiting) && !s.archived && self.selected_session_id.as_deref() == Some(s.id.as_str())
    }

    /// Whether this subagent does what `show` asks for while its session does not: then it is listed itself.
    pub(super) fn alone_for(&self, s: &SessionRecord, show: SessionShow, now: DateTime<Utc>) -> bool {
        matches!(show, SessionShow::Working | SessionShow::Waiting)
            && s.is_subagent
            && self.fits_show(s, show, now)
            && s.parent_session_id.as_deref().and_then(|id| self.snapshot.find_session(id)).is_none_or(|up| !self.fits_show(up, show, now))
    }

    pub fn set_show(&mut self, ui: &mut Ui, ids: &mut Ids, show: SessionShow) {
        self.show = show;
        self.filters_changed(ui, ids);
    }

    /// Only these assistants' sessions; none of them is all.
    #[cfg(test)]
    pub fn set_only(&mut self, ui: &mut Ui, ids: &mut Ids, only: Vec<Provider>) {
        self.only = only;
        self.filters_changed(ui, ids);
    }

    pub(super) fn filters_changed(&mut self, ui: &mut Ui, ids: &mut Ids) {
        self.expanded_repos.remove(super::sidebar::MORE_KEY);
        self.threads_sig = 0;
        self.sync_filters(ui, ids);
        self.refresh_repo_sidebar(ui, ids);
        self.refresh_sidebar_threads(ui, ids);
        match self.view {
            ViewMode::Fleet => self.refresh_fleet_view(ui, ids),
            ViewMode::Gallery => self.refresh_gallery_view(ui, ids),
            _ => {}
        }
        ui.damage_all();
    }

    /// Takes away what would keep `session` out of the list it is about to be opened in.
    pub(super) fn let_through(&mut self, session: &SessionRecord) {
        if !self.shows_provider(session.provider) {
            self.only.clear();
        }
        if matches!(self.show, SessionShow::Working | SessionShow::Waiting) && !self.fits_show(session, self.show, Utc::now()) {
            self.show = SessionShow::Recent;
        }
        self.other.shown = None;
    }

    fn act_on_filter(&mut self, ui: &mut Ui, ids: &mut Ids, act: FilterAct) {
        match act {
            FilterAct::Show(show) => self.show = show,
            FilterAct::Assistant(p) => match self.only.iter().position(|o| *o == p) {
                Some(i) => {
                    self.only.remove(i);
                }
                None => {
                    self.only.push(p);
                    // All of them is no filter.
                    if self.filter_providers().iter().all(|p| self.only.contains(p)) {
                        self.only.clear();
                    }
                }
            },
            FilterAct::Arrange(grouping) => self.sidebar_grouping = grouping,
            FilterAct::Pc(key) => self.other.shown = key,
            FilterAct::AllProjects => return self.set_repo_filter(ui, ids, None),
            FilterAct::Clear => {
                self.show = SessionShow::Recent;
                self.only.clear();
                self.other.shown = None;
                if self.repo_limits_list() {
                    self.set_repo_filter(ui, ids, None);
                }
            }
        }
        self.filters_changed(ui, ids);
    }

    /// By project the tree marks the chosen one; the list by time shows only that project's.
    fn repo_limits_list(&self) -> bool {
        self.sidebar_grouping == SidebarGrouping::Inbox && self.selected_repo.is_some() && self.other.shown.is_none()
    }

    /// The assistants this PC can use, and any other that has a session here.
    fn filter_providers(&self) -> Vec<Provider> {
        let mut found = self.offered_providers();
        for s in &self.snapshot.all_sessions {
            if !found.contains(&s.provider) && !self.is_hidden_project(&s.repo) {
                found.push(s.provider);
            }
        }
        for s in self.other_pc().iter().flat_map(|pc| &pc.sessions) {
            if !found.contains(&s.provider) {
                found.push(s.provider);
            }
        }
        found
    }

    /// The button's number and the row of what is on.
    pub fn sync_filters(&self, ui: &mut Ui, ids: &mut Ids) {
        let p = &self.palette;
        let f = fonts();
        let mut on: Vec<(String, FilterAct)> = self.other_pc().map(|pc| (pc.name.clone(), FilterAct::Pc(None))).into_iter().collect();
        on.extend(self.only.iter().map(|p| (provider_display_short(*p).to_string(), FilterAct::Assistant(*p))));
        if self.show != SessionShow::Recent {
            on.push((self.show.label().to_string(), FilterAct::Show(SessionShow::Recent)));
        }
        if let Some(repo) = self.selected_repo.as_ref().filter(|_| self.repo_limits_list()) {
            on.push((repo.clone(), FilterAct::AllProjects));
        }
        let open = ids.filters.open.is_some();
        ids.filters.look.set((on.len(), open));
        ui.set_fill(ids.filters.button, Some(if open { p.surface_hover } else if on.is_empty() { p.surface } else { p.ember_soft }));
        ui.set_name(ids.filters.button, &if on.is_empty() { "Filters".to_string() } else { format!("Filters, {} on", on.len()) });
        ui.nodes[ids.filters.button].style.w = Len::Px(CONTROL_H + if on.is_empty() { 2.0 } else { 20.0 });
        ui.mark_dirty(ids.filters.button);
        ui.mark_dirty(ids.filters.face);

        let chips = ids.filters.chips;
        ui.clear(chips);
        ids.filters.chip_buttons.clear();
        ui.set_visible(chips, !on.is_empty());
        let several = on.len() > 1;
        let room = match ui.nodes[chips].rect.w.max(ui.nodes[ids.btn_new_session].rect.w) {
            w if w > 0.0 => unzoom(w),
            _ => crate::controller::panels::SIDEBAR.default - 22.0,
        };
        let new_row = |ui: &mut Ui| ui.row(chips, Style::new().w(Len::Fill(1.0)).h(Len::Px(CHIP_H)).gap(CHIP_GAP).cross(Align::Center));
        let mut row = None;
        let mut used = 0.0;
        for (label, act) in on {
            let w = (text_w(f.sans, TEXT_SECONDARY, &label) + 28.0).min(room);
            let line = match row {
                Some(line) if used + CHIP_GAP + w <= room => line,
                _ => {
                    used = -CHIP_GAP;
                    new_row(ui)
                }
            };
            row = Some(line);
            used += CHIP_GAP + w;
            let chip = ui.button(line, ghost_btn("", f.sans, TEXT_SECONDARY, p.ink, p), Style::new().w(Len::Px(w)).h(Len::Px(CHIP_H)).radius(5.0).fill(p.surface_alt));
            ui.set_name(chip, &format!("Remove the filter {label}"));
            let inner = ui.row(chip, Style::new().w(Len::Fill(1.0)).h(Len::Px(CHIP_H)).pad(7.0, 0.0, 6.0, 0.0).gap(4.0).cross(Align::Center));
            ui.text(inner, Label::new(&label, f.sans, TEXT_SECONDARY, p.ink).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
            ui.text(inner, Label::new("×", f.sans, TEXT_SECONDARY, p.muted), Style::new());
            ids.filters.chip_buttons.push((chip, act));
        }
        if let Some(line) = row.filter(|_| several) {
            let w = text_w(f.sans, TEXT_SECONDARY, "Clear") + 8.0;
            let line = if used + CHIP_GAP + w <= room { line } else { new_row(ui) };
            ui.column(line, Style::new().w(Len::Fill(1.0)));
            let clear = ui.button(line, ghost_btn("Clear", f.sans, TEXT_SECONDARY, p.muted, p), Style::new().w(Len::Px(w)).h(Len::Px(CHIP_H)).radius(5.0));
            ui.set_name(clear, "Clear the filters");
            ids.filters.chip_buttons.push((clear, FilterAct::Clear));
        }
        self.sync_board_columns(ui, ids);
    }

    /// Opens the panel beside the list, or closes it.
    pub fn toggle_filters(&mut self, ui: &mut Ui, ids: &mut Ids) {
        if !self.close_filters(ui, ids) {
            self.open_filters(ui, ids);
        }
    }

    pub fn close_filters(&mut self, ui: &mut Ui, ids: &mut Ids) -> bool {
        let Some(open) = ids.filters.open.take() else { return false };
        ui.remove_overlay(open.overlay);
        self.sync_filters(ui, ids);
        true
    }

    pub(super) fn open_filters(&mut self, ui: &mut Ui, ids: &mut Ids) {
        let p = self.palette;
        let f = fonts();
        let now = Utc::now();
        let z = crate::theme::zoom();
        let at = ui.nodes[ids.filters.button].rect;
        // Beside the drawer, level with its button, and inside a small window too.
        let left = (at.right() + 18.0 * z).min(ui.size.0 - (POP_W + 8.0) * z).max(4.0 * z);
        let providers = self.filter_providers();
        // Only somebody who watches another PC has a choice there.
        let pcs: Vec<(u64, String)> = self.connected_pcs().map(|pc| (pc.key, pc.name.clone())).collect();
        let pcs_h = if pcs.is_empty() { 0.0 } else { HEAD_H + MENU_ROW_H * (pcs.len() + 1) as f32 + SEP_H };
        let content_h = pcs_h + HEAD_H * 3.0 + MENU_ROW_H * (SessionShow::ALL.len() + providers.len() + 1) as f32 + SEP_H * 2.0 + 4.0;
        let max_h = (ui.size.1 - at.y) / z - 8.0 - 15.0;
        let overlay = pop_overlay(ui, (left, at.y), POP_W, "Filters");
        let (body, _) = pop_body(ui, overlay, content_h, max_h);
        ui.set_name(body, "Filters");

        let head = |ui: &mut Ui, text: &str| {
            let row = ui.row(body, Style::new().w(Len::Fill(1.0)).h(Len::Px(HEAD_H)).pad(PAD_X, 0.0, PAD_X, 0.0).cross(Align::Center));
            ui.text(row, Label::new(text, f.sans_semi, TEXT_HEADER, p.muted), Style::new().w(Len::Fill(1.0)));
        };
        let option = |ui: &mut Ui, label: &str, count: usize, on: bool, logo: Option<Provider>| {
            let b = ui.button(body, ghost_btn("", f.sans, TEXT_UI, p.ink, &p), Style::new().w(Len::Fill(1.0)).h(Len::Px(MENU_ROW_H)).radius(RADII.badge).main(Align::Center));
            ui.set_name(b, &format!("{label}, {count}{}", if on { ", on" } else { "" }));
            let row = ui.row(b, Style::new().w(Len::Fill(1.0)).h(Len::Px(MENU_ROW_H)).pad(PAD_X, 0.0, PAD_X, 0.0).gap(8.0).cross(Align::Center));
            ui.custom(row, Rc::new(move |c: &mut dyn Canvas, r: Rect| if on { crate::pickers::draw_check(c, r, p.accent) }), Style::new().size(13.0, 13.0));
            if let Some(of) = logo {
                ui.custom(row, Rc::new(move |c: &mut dyn Canvas, r: Rect| draw_provider_logo(c, r, of)), Style::new().size(14.0, 14.0));
            }
            ui.text(row, Label::new(label, f.sans, TEXT_UI, if on { p.ink } else { p.body }).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
            ui.text(row, Label::new(&count.to_string(), f.tab, TEXT_SECONDARY, p.muted).align(Align::End), Style::new());
            b
        };

        // Each number is what the list would hold with that choice.
        let mut by_show = [0usize; SessionShow::ALL.len()];
        let mut by_provider: HashMap<Provider, usize> = HashMap::new();
        let mut here = 0;
        for s in &self.snapshot.all_sessions {
            if self.is_hidden_project(&s.repo) {
                continue;
            }
            let listed = |show| if s.is_subagent { self.alone_for(s, show, now) } else { self.fits_show(s, show, now) };
            here += usize::from(self.shows_provider(s.provider) && listed(self.show));
            if self.other_pc().is_some() {
                continue;
            }
            if self.shows_provider(s.provider) {
                for (n, show) in by_show.iter_mut().zip(SessionShow::ALL) {
                    *n += usize::from(listed(show));
                }
            }
            if listed(self.show) {
                *by_provider.entry(s.provider).or_default() += 1;
            }
        }
        for s in self.other_pc().iter().flat_map(|pc| &pc.sessions) {
            if self.shows_provider(s.provider) {
                for (n, show) in by_show.iter_mut().zip(SessionShow::ALL) {
                    *n += usize::from(self.other_fits(s, show));
                }
            }
            if self.other_fits(s, self.show) {
                *by_provider.entry(s.provider).or_default() += 1;
            }
        }
        let mut rows = Vec::new();
        if !pcs.is_empty() {
            head(ui, "PC");
            rows.push((option(ui, "This PC", here, self.other.shown.is_none(), None), FilterAct::Pc(None)));
            for pc in self.connected_pcs() {
                let n = pc.sessions.iter().filter(|s| self.shows_provider(s.provider) && self.other_fits(s, self.show)).count();
                rows.push((option(ui, &pc.name, n, self.other.shown == Some(pc.key), None), FilterAct::Pc(Some(pc.key))));
            }
            pop_sep(ui, body, &p);
        }
        head(ui, "Show");
        for (n, show) in by_show.into_iter().zip(SessionShow::ALL) {
            rows.push((option(ui, show.label(), n, self.show == show, None), FilterAct::Show(show)));
        }
        pop_sep(ui, body, &p);
        head(ui, "Assistant");
        for of in providers {
            let n = by_provider.get(&of).copied().unwrap_or(0);
            rows.push((option(ui, provider_display_short(of), n, self.shows_provider(of), Some(of)), FilterAct::Assistant(of)));
        }
        pop_sep(ui, body, &p);
        head(ui, "Arrange by");
        let track = ui.row(body, Style::new().w(Len::Fill(1.0)).h(Len::Px(MENU_ROW_H)).pad_all(2.0).gap(2.0).cross(Align::Center).radius(RADII.control).fill(p.bg));
        for (label, grouping) in [("Project", SidebarGrouping::ByRepo), ("Latest first", SidebarGrouping::Inbox)] {
            let on = self.sidebar_grouping == grouping;
            let mut style = Style::new().w(Len::Fill(1.0)).h(Len::Px(MENU_ROW_H - 4.0)).radius(5.0);
            if on {
                style = style.fill(p.surface_hover);
            }
            let b = ui.button(track, ghost_btn(label, f.sans_med, TEXT_UI, if on { p.ink } else { p.muted }, &p), style);
            rows.push((b, FilterAct::Arrange(grouping)));
        }
        ui.open(overlay);
        ids.filters.open = Some(OpenFilters { overlay, rows });
        self.sync_filters(ui, ids);
    }

    /// Takes the clicks of the button, the panel and the row of what is on.
    pub fn handle_filter_event(&mut self, ui: &mut Ui, ids: &mut Ids, ev: &UiEvent) -> bool {
        match *ev {
            UiEvent::Closed(id) if ids.filters.open.as_ref().is_some_and(|o| o.overlay == id) => self.close_filters(ui, ids),
            UiEvent::Clicked(id) if id == ids.filters.button => {
                self.toggle_filters(ui, ids);
                true
            }
            UiEvent::Clicked(id) => {
                let picked = ids.filters.open.as_ref().and_then(|o| o.rows.iter().position(|(b, _)| *b == id).map(|i| (i, o.rows[i].1)));
                if let Some((i, act)) = picked {
                    // It stays open: one often sets two of them.
                    self.act_on_filter(ui, ids, act);
                    self.close_filters(ui, ids);
                    self.open_filters(ui, ids);
                    let row = ids.filters.open.as_ref().and_then(|o| o.rows.get(i)).map(|(b, _)| *b);
                    ui.focus(row, false);
                    return true;
                }
                let Some((_, act)) = ids.filters.chip_buttons.iter().find(|(b, _)| *b == id).copied() else { return false };
                self.act_on_filter(ui, ids, act);
                true
            }
            _ => false,
        }
    }
}
