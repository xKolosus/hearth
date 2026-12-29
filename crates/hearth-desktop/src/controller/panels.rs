//! The side panels' widths: dragged by their edge, kept to what the window has room for, and saved. All widths are in
//! 100% units, so they follow the zoom.

use super::{save_config_guarded, HearthApp};
use crate::theme::{fonts, para_height, prose, unzoom};
use crate::ui::{FeedPlace, ViewMode};
use hyperpane::widgets::{Len, Paragraph, Ui, UiEvent};

/// How narrow and how wide a panel can be, and its width when nothing was chosen.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub min: f32,
    pub default: f32,
    pub max: f32,
}

pub const SIDEBAR: Limits = Limits { min: 220.0, default: 248.0, max: 420.0 };
/// At its narrowest its four tabs fit.
pub const INSPECTOR: Limits = Limits { min: 264.0, default: 276.0, max: 520.0 };
/// The Inspector while it shows a page, which needs more room than its lists.
pub const PAGES: Limits = Limits { min: 360.0, default: 560.0, max: 1000.0 };
pub const DIFF_FILES: Limits = Limits { min: 200.0, default: 300.0, max: 480.0 };
/// The conversation always keeps this much.
pub const CENTRE_MIN: f32 = 480.0;
/// The icon rail and its line.
pub const RAIL: f32 = 49.0;
/// How tall the message box's text is when there is little of it, and at most; the conversation above keeps `FEED_MIN`.
const COMPOSER_H: f32 = 60.0;
const COMPOSER_MAX_H: f32 = 240.0;
const FEED_MIN: f32 = 140.0;

impl Limits {
    /// `w` within the limits, in whole units; the default for a width that is none (a config edited by hand).
    pub fn clamp(self, w: f32) -> f32 {
        if w.is_finite() && w > 0.0 { w.round().clamp(self.min, self.max) } else { self.default }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Panel {
    Sidebar,
    Inspector,
}

impl Panel {
    fn limits(self, page: bool) -> Limits {
        match self {
            Panel::Sidebar => SIDEBAR,
            Panel::Inspector if page => PAGES,
            Panel::Inspector => INSPECTOR,
        }
    }

    /// Which of the chosen widths is its own now.
    fn own(self, page: bool) -> usize {
        match self {
            Panel::Sidebar => 0,
            Panel::Inspector => 1 + usize::from(page),
        }
    }
}

/// A drag in progress: the width it began at, the chosen one to go back to, and where the reader was.
#[derive(Clone, Copy, Debug)]
struct Grab {
    panel: Panel,
    from: f32,
    chosen: f32,
    place: FeedPlace,
}

/// The sidebar's and the Inspector's widths, in that order.
#[derive(Debug)]
pub(crate) struct Panels {
    /// What the person chose: the sidebar, the Inspector, and the Inspector with a page.
    chosen: [f32; 3],
    /// What is on screen: less when the window has no room.
    shown: [f32; 2],
    grab: Option<Grab>,
    /// Where the pointer has taken an edge since the last frame.
    moved: Option<(Panel, f32)>,
    /// The conversation's width and height in the last frame, and where the reader was in it.
    seen: Option<([f32; 2], FeedPlace)>,
    /// The message box's height, and what it was last measured for.
    composer_h: f32,
    written: Option<Written>,
}

/// A text in the message box and how tall it stands at a width and a letter size.
#[derive(Debug)]
struct Written {
    text: String,
    at: [f32; 2],
    h: f32,
}

impl Panels {
    pub(crate) fn new(sidebar: f32, inspector: f32, page: f32) -> Panels {
        Panels { chosen: [SIDEBAR.clamp(sidebar), INSPECTOR.clamp(inspector), PAGES.clamp(page)], shown: [SIDEBAR.default, INSPECTOR.default], grab: None, moved: None, seen: None, composer_h: COMPOSER_H, written: None }
    }
}

/// The room both panels may take together in a window `window_w` wide with these ones open.
fn room(open: [bool; 2], window_w: f32) -> f32 {
    let lines = open.iter().filter(|&&o| o).count() as f32;
    window_w - RAIL - lines - CENTRE_MIN
}

/// The widths the window has room for: the Inspector gives way first, then the sidebar, down to their minimums.
fn fit(chosen: [f32; 2], open: [bool; 2], window_w: f32) -> [f32; 2] {
    let [mut side, mut inspector] = chosen;
    if window_w <= 1.0 {
        return chosen;
    }
    let room = room(open, window_w);
    let used = |side: f32, inspector: f32| (if open[0] { side } else { 0.0 }) + (if open[1] { inspector } else { 0.0 });
    if open[1] {
        inspector -= (used(side, inspector) - room).max(0.0);
        inspector = inspector.floor().max(INSPECTOR.min);
    }
    if open[0] {
        side -= (used(side, inspector) - room).max(0.0);
        side = side.floor().max(SIDEBAR.min);
    }
    [side, inspector]
}

impl HearthApp {
    /// Takes in what a panel's edge sends. True when the event was one. A move is only noted: a mouse can send a
    /// thousand a second, and the frame clock takes the last one once per frame ([`Self::step_panels`]).
    pub(crate) fn on_panel_event(&mut self, ui: &mut Ui, ev: UiEvent) -> bool {
        let (UiEvent::Dragged { id, .. } | UiEvent::DragEnded(id) | UiEvent::Clicked(id)) = ev else { return false };
        let panel = match id {
            _ if id == self.ids.side_edge => Panel::Sidebar,
            _ if id == self.ids.aux_divider => Panel::Inspector,
            _ => return false,
        };
        match ev {
            UiEvent::Dragged { by, .. } => self.panels.moved = Some((panel, by)),
            UiEvent::DragEnded(_) => {
                self.step_panels(ui);
                if let Some(grab) = self.panels.grab.take() {
                    self.state.wrap_seen_only = false;
                    self.rewrap(ui, grab.place);
                }
                self.save_panels(ui);
            }
            _ => {
                let page = self.state.page_beside();
                self.panels.chosen[panel.own(page)] = panel.limits(page).default;
                self.fit_panels(ui);
                self.save_panels(ui);
            }
        }
        true
    }

    /// Moves the edge to where the pointer is now.
    pub(crate) fn step_panels(&mut self, ui: &mut Ui) {
        if let Some((panel, by)) = self.panels.moved.take() {
            self.drag_panel(ui, panel, by);
        }
    }

    fn panels_open(&self) -> [bool; 2] {
        [!self.state.sidebar_hidden_manual, self.state.show_aux_pane]
    }

    fn drag_panel(&mut self, ui: &mut Ui, panel: Panel, by: f32) {
        let page = self.state.page_beside();
        let (i, own, limits) = (panel as usize, panel.own(page), panel.limits(page));
        let fresh = Grab { panel, from: self.panels.shown[i], chosen: self.panels.chosen[own], place: self.state.feed_place(ui, &self.ids) };
        let grab = self.panels.grab.filter(|g| g.panel == panel).unwrap_or(fresh);
        self.panels.grab = Some(grab);
        // Until the edge is let go; the window also asks for a rewrap after each frame it shows.
        self.state.wrap_seen_only = true;
        // The Inspector's edge is its left one: it grows as the edge moves left.
        let by = unzoom(if panel == Panel::Sidebar { by } else { -by });
        let to = grab.from + by;
        // Pulled well past its minimum, the panel closes; it comes back at the width it had.
        let hide = to < limits.min / 2.0;
        let mut open = self.panels_open();
        open[i] = true;
        let other = if open[1 - i] { self.panels.shown[1 - i] } else { 0.0 };
        let most = (room(open, unzoom(ui.size.0)) - other).floor().clamp(limits.min, limits.max);
        self.panels.chosen[own] = if hide || by == 0.0 { grab.chosen } else { to.round().clamp(limits.min, most) };
        if hide == self.panels_open()[i] {
            match panel {
                Panel::Sidebar => self.state.toggle_sidebar_drawer(ui, &mut self.ids),
                Panel::Inspector => self.state.toggle_aux_pane(ui, &self.ids),
            }
            self.rewrap(ui, grab.place);
        }
        self.fit_panels(ui);
    }

    /// Gives the panels their widths for this window. A comparison and nothing more while they have them.
    pub(crate) fn fit_panels(&mut self, ui: &mut Ui) {
        let chosen = [self.panels.chosen[0], self.panels.chosen[Panel::Inspector.own(self.state.page_beside())]];
        let want = fit(chosen, self.panels_open(), unzoom(ui.size.0));
        let old = std::mem::replace(&mut self.panels.shown, want);
        if want == old {
            return;
        }
        let place = self.panels.grab.map_or_else(|| self.state.feed_place(ui, &self.ids), |g| g.place);
        for (id, w) in [(self.ids.side, want[0]), (self.ids.aux_pane, want[1])] {
            ui.nodes[id].style.w = Len::Px(w);
            ui.mark_dirty(id);
        }
        if want[0] != old[0] && !self.ids.filters.chip_buttons.is_empty() {
            self.zoom_pass.sync(ui);
            ui.layout();
            self.state.sync_filters(ui, &mut self.ids);
        }
        // Only an open queue job has text measured for the width.
        if want[1] != old[1] && self.state.show_aux_pane && !self.state.open_jobs.is_empty() {
            self.zoom_pass.sync(ui);
            ui.layout();
            self.state.refresh_aux_pane(ui, &mut self.ids);
        }
        self.rewrap(ui, place);
    }

    /// After each frame: a conversation that got another size, with the window or by what opened under it, is wrapped for it
    /// and keeps the reader where they were. At its end, that is still its end.
    pub(crate) fn follow_feed_size(&mut self, ui: &mut Ui) {
        self.fit_composer(ui);
        let wrapped = self.state.sync_feed_width_if_resized(ui, &mut self.ids);
        let list = self.ids.insp_messages_list;
        let size = [ui.nodes[list].rect.w, ui.nodes[list].rect.h];
        if self.state.view != ViewMode::Focus || size[1] < 1.0 {
            self.panels.seen = None;
            return;
        }
        let before = self.panels.seen.filter(|(was, _)| *was != size && self.panels.grab.is_none());
        if let Some((_, place)) = before {
            if wrapped {
                self.zoom_pass.sync(ui);
                ui.layout();
            }
            self.state.restore_feed_place(ui, &self.ids, place);
            ui.layout();
            ui.damage_all();
        }
        self.panels.seen = Some((size, self.state.feed_place(ui, &self.ids)));
    }

    /// The message box grows with what is written in it.
    fn fit_composer(&mut self, ui: &mut Ui) {
        let (field, list) = (self.ids.composer, self.ids.insp_messages_list);
        let (wide, feed) = (unzoom(ui.nodes[field].rect.w) - 10.0, unzoom(ui.nodes[list].rect.h));
        if self.state.view != ViewMode::Focus || wide < 60.0 {
            return;
        }
        let text = ui.field_text(field);
        let known = self.panels.written.as_ref().is_some_and(|w| w.text == text && w.at == [wide, prose()]);
        if !known {
            // So much text fills the box whatever its width. A field sets its lines without the room a paragraph gives them.
            let h = if text.len() > 8000 { COMPOSER_MAX_H } else { para_height(&Paragraph::new(text, fonts().sans, prose(), self.state.palette.ink).leading(1.0), wide) };
            self.panels.written = Some(Written { text: text.to_string(), at: [wide, prose()], h: h.ceil() + 4.0 });
        }
        let now = self.panels.composer_h;
        let most = (feed + now - FEED_MIN).clamp(COMPOSER_H, COMPOSER_MAX_H);
        let want = self.panels.written.as_ref().map_or(COMPOSER_H, |w| w.h).clamp(COMPOSER_H, most).round();
        if (want - now).abs() < 1.0 {
            return;
        }
        self.panels.composer_h = want;
        ui.nodes[field].style.h = Len::Px(want);
        ui.mark_dirty(field);
        self.zoom_pass.sync(ui);
        ui.layout();
        ui.damage_all();
    }

    /// Lays the window out and wraps the conversation at its new width, with the reader kept at `place`. During a drag
    /// only the messages near the view are wrapped; the rest follow when the edge is let go.
    fn rewrap(&mut self, ui: &mut Ui, place: FeedPlace) {
        self.zoom_pass.sync(ui);
        ui.layout();
        // A second pass when the new width brought a message into view that the first had left out.
        for _ in 0..2 {
            let wrapped = self.state.sync_feed_width_if_resized(ui, &mut self.ids);
            if wrapped {
                self.zoom_pass.sync(ui);
                ui.layout();
                self.state.restore_feed_place(ui, &self.ids, place);
                ui.layout();
            }
            if !self.state.feed_needs_wrap(ui, &self.ids) {
                break;
            }
            self.state.last_feed_w = 0.0;
        }
        ui.damage_all();
    }

    fn save_panels(&mut self, ui: &mut Ui) {
        let [side, inspector, page] = self.panels.chosen;
        if [self.config.ui_sidebar_w, self.config.ui_inspector_w, self.config.ui_pages_w] == [side, inspector, page] {
            return;
        }
        let saved = save_config_guarded(&self.base_paths, |cfg| {
            cfg.ui_sidebar_w = side;
            cfg.ui_inspector_w = inspector;
            cfg.ui_pages_w = page;
        });
        match saved {
            Ok(_) => {
                for cfg in [&mut self.config, &mut self.state.config] {
                    cfg.ui_sidebar_w = side;
                    cfg.ui_inspector_w = inspector;
                    cfg.ui_pages_w = page;
                }
            }
            Err(err) => self.state.set_config_parse_error(ui, &self.ids, Some(err)),
        }
    }

    /// Opens or closes "How it works" on Anvil's page, and remembers it.
    pub(crate) fn show_anvil_help(&mut self, ui: &mut Ui, open: bool) {
        if !self.state.show_anvil_help(ui, &mut self.ids, open) {
            return;
        }
        self.config.ui_anvil_help = open;
        if let Err(err) = save_config_guarded(&self.base_paths, |cfg| cfg.ui_anvil_help = open) {
            self.state.set_config_parse_error(ui, &self.ids, Some(err));
        }
    }

    pub(crate) fn save_diff_files_width(&mut self, ui: &mut Ui, w: f32) {
        match save_config_guarded(&self.base_paths, |cfg| cfg.ui_diff_files_w = w) {
            Ok(_) => {
                self.config.ui_diff_files_w = w;
                self.state.config.ui_diff_files_w = w;
            }
            Err(err) => self.state.set_config_parse_error(ui, &self.ids, Some(err)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_inspector_gives_way_first_and_the_centre_keeps_its_room() {
        let both = [true, true];
        assert_eq!(fit([248.0, 276.0], both, 1420.0), [248.0, 276.0]);
        // The smallest window: the Inspector at its minimum, and a sidebar that gave way a little.
        assert_eq!(fit([248.0, 276.0], both, 1020.0), [225.0, 264.0]);
        assert_eq!(fit([420.0, 520.0], both, 1020.0), [225.0, 264.0]);
        assert_eq!(fit([420.0, 520.0], [true, false], 1020.0), [420.0, 520.0]);
        for w in (1020..2200).step_by(7) {
            let w = w as f32;
            for chosen in [[220.0, 264.0], [420.0, 520.0], [300.0, 520.0], [420.0, 264.0]] {
                let [s, i] = fit(chosen, both, w);
                assert!(w - RAIL - 2.0 - s - i >= CENTRE_MIN, "{w}: {s} {i}");
                assert!(s >= SIDEBAR.min && i >= INSPECTOR.min && s <= chosen[0] && i <= chosen[1]);
            }
        }
        assert_eq!(SIDEBAR.clamp(f32::NAN), 248.0);
        assert_eq!(INSPECTOR.clamp(9000.0), 520.0);
    }
}
