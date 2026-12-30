//! Local dev-server pages in the Inspector's Pages tab: a strip of open tabs, controls for the selected tab, and the slot
//! where `DevPages::placed` positions the WebView2 child window. Only plain `http://` loopback addresses belong here;
//! internet websites remain in `site.rs` (`OnlinePage`, human-only) and session HTML files remain in `artifact_preview.rs`.

use super::*;
use crate::controller::panels::PAGES;
use hearth_core::dev_pages::{Preset, TabId, TabRow, HUMAN};

/// Horizontal padding inside the tab strip row (100% logical px).
const STRIP_PAD_X: f32 = 8.0;
/// Gap between chips in the strip (100% logical px).
const CHIP_GAP: f32 = 4.0;
/// Smallest and widest chip in the strip before ellipsis cuts its label (100% logical px).
const CHIP_MIN_W: f32 = 76.0;
const CHIP_MAX_W: f32 = 148.0;
/// Extra width in a chip outside its label text: padding (6+4), dot (6), gaps (5+4), close button (16).
const CHIP_CHROME_W: f32 = 41.0;
/// Extra width in the `+N` overflow button outside its label text.
const MORE_CHROME_W: f32 = 14.0;
/// Maximum height of the `+N` vertical dropdown list.
const OVERFLOW_MAX_H: f32 = 220.0;

/// What the person asked for in the dev pages UI; the window drains `state.dev_pages.acts` after layout/clicks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DevPageAct {
    Open(String),
    Select(TabId),
    Close(TabId),
    Pin(TabId, bool),
    Viewport(TabId, Preset),
    Reload(TabId),
    OpenInBrowser(String),
}

#[derive(Debug, Default, Clone)]
pub struct DevPagesState {
    pub tabs: Vec<TabRow>,
    pub selected: Option<TabId>,
    /// Over the whole workspace instead of beside the conversation.
    pub large: bool,
    /// Whether the `+N` vertical tab list is open.
    pub overflow_open: bool,
    /// Last measured width of the Pages view (100% logical px).
    strip_w: f32,
    /// Actions waiting for the window to carry them out.
    pub acts: Vec<DevPageAct>,
}

impl DevPagesState {
    /// The selected tab if it is still open.
    pub fn selected_tab(&self) -> Option<&TabRow> {
        let sel = self.selected.as_ref()?;
        self.tabs.iter().find(|t| &t.id == sel)
    }

    /// Whether a dev page is currently open and selected in the Pages view.
    pub fn is_open(&self) -> bool {
        self.selected_tab().is_some()
    }
}

#[derive(Debug, Clone)]
pub struct DevPagesIds {
    pub(crate) strip_row: Id,
    pub(crate) overflow_list: Id,
    pub(crate) bar: Id,
    pub btn_all: Id,
    pub btn_reload: Id,
    pub btn_phone: Id,
    pub btn_desktop: Id,
    pub btn_large: Id,
    pub btn_close: Id,
    pub url: Id,
    pub btn_pin: Id,
    pub btn_browser: Id,
    pub(crate) status: Id,
    /// Where `DevPages::placed` places the WebView2 child window.
    pub slot: Id,
    pub btn_more: Option<Id>,
    pub(crate) chips: Vec<(Id, TabId)>,
    pub(crate) chip_closes: Vec<(Id, TabId)>,
    pub(crate) overflow_rows: Vec<(Id, TabId)>,
    pub(crate) overflow_closes: Vec<(Id, TabId)>,
    pub(crate) list_rows: Vec<(Id, TabId)>,
    pub(crate) list_closes: Vec<(Id, TabId)>,
}

/// Short display label for a dev tab chip or list row.
pub fn tab_label(tab: &TabRow) -> String {
    if let Some(label) = tab.label.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return label.to_string();
    }
    let title = tab.title.trim();
    if !title.is_empty() {
        return title.to_string();
    }
    let origin = tab.origin.trim();
    let short = origin.strip_prefix("http://").unwrap_or(origin);
    if !short.is_empty() {
        short.to_string()
    } else {
        tab.id.0.clone()
    }
}

/// Accessible name for a dev tab, including sleeping/loading/pinned/error state.
pub fn tab_accessible_name(tab: &TabRow) -> String {
    let mut parts = vec![tab_label(tab)];
    if tab.asleep {
        parts.push("asleep".to_string());
    } else if tab.busy {
        parts.push("loading".to_string());
    }
    if tab.pinned {
        parts.push("pinned".to_string());
    }
    if tab.errors > 0 {
        parts.push(if tab.errors == 1 { "1 error".to_string() } else { format!("{} errors", tab.errors) });
    }
    parts.join(", ")
}

/// Plain owner/project label for the quiet status line and list row.
fn owner_label(tab: &TabRow) -> String {
    if tab.owner_session.eq_ignore_ascii_case(HUMAN) {
        return match tab.project.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(proj) => format!("You \u{b7} {proj}"),
            None => "You".to_string(),
        };
    }
    if let Some(proj) = tab.project.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return proj.to_string();
    }
    let short: String = tab.owner_session.chars().take(8).collect();
    if short.is_empty() { "Agent".to_string() } else { short }
}

/// Status line below the URL bar: `"{owner/project} · {errors} · {blocked}"`, omitting zero counts.
pub fn status_line(tab: &TabRow) -> String {
    let mut parts = vec![owner_label(tab)];
    if tab.errors > 0 {
        parts.push(if tab.errors == 1 { "1 error".to_string() } else { format!("{} errors", tab.errors) });
    }
    let blocked = tab.blocked_hosts.len();
    if blocked > 0 {
        parts.push(format!("{blocked} blocked"));
    }
    parts.join(" \u{b7} ")
}

/// Orders tabs for the list view with the selected session's tabs first, preserving relative order otherwise.
pub(super) fn ordered_tabs<'a>(tabs: &'a [TabRow], selected_session: Option<&str>) -> Vec<&'a TabRow> {
    let mut mine = Vec::new();
    let mut others = Vec::new();
    for tab in tabs {
        if selected_session.is_some_and(|s| tab.owner_session == s) {
            mine.push(tab);
        } else {
            others.push(tab);
        }
    }
    mine.extend(others);
    mine
}

/// Pure chip-fitting algorithm for the dev tab strip.
/// Always keeps the selected tab (or tab 0 if none is selected) visible, and returns `(visible_indices, overflow_count)`.
fn fit_strip_chips(
    tabs: &[TabRow],
    selected: Option<&TabId>,
    strip_w: f32,
    chip_w: impl Fn(&TabRow) -> f32,
    more_w: f32,
) -> (Vec<usize>, usize) {
    if tabs.is_empty() {
        return (Vec::new(), 0);
    }
    let available = (strip_w - STRIP_PAD_X * 2.0).max(0.0);
    let widths: Vec<f32> = tabs.iter().map(chip_w).collect();
    let total_all: f32 = widths.iter().sum::<f32>() + CHIP_GAP * tabs.len().saturating_sub(1) as f32;
    if total_all <= available + 0.01 {
        return ((0..tabs.len()).collect(), 0);
    }

    let budget = (available - more_w - CHIP_GAP).max(0.0);
    let first = selected.and_then(|sel| tabs.iter().position(|t| &t.id == sel)).unwrap_or(0);
    let mut chosen = vec![first];
    let mut used = widths[first].min(budget);
    for (idx, &w) in widths.iter().enumerate() {
        if idx == first {
            continue;
        }
        let next = used + CHIP_GAP + w;
        if next <= budget + 0.01 {
            chosen.push(idx);
            used = next;
        } else {
            break;
        }
    }
    chosen.sort_unstable();
    let overflow = tabs.len().saturating_sub(chosen.len());
    (chosen, overflow)
}

fn dot_color(tab: &TabRow, p: &Palette) -> Color {
    if tab.asleep {
        p.muted.alpha(120)
    } else if tab.busy {
        p.amber
    } else {
        p.green
    }
}

fn draw_dot(ui: &mut Ui, parent: Id, color: Color) -> Id {
    ui.custom(
        parent,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            let side = r.w.min(r.h);
            let x = r.x + (r.w - side) / 2.0;
            let y = r.y + (r.h - side) / 2.0;
            c.fill_round_rect(Rect::new(x, y, side, side), side / 2.0, color);
        }),
        Style::new().size(6.0, 6.0),
    )
}

/// Builds the tab strip, overflow dropdown, and controls bar (with `slot`) inside `pages.view`.
pub(super) fn build_dev_pages(ui: &mut Ui, view: Id, p: &Palette, f: &crate::theme::Fonts) -> DevPagesIds {
    let strip_row = ui.row(
        view,
        Style::new().w(Len::Fill(1.0)).h(Len::Px(34.0)).pad(STRIP_PAD_X, 3.0, STRIP_PAD_X, 3.0).gap(CHIP_GAP).cross(Align::Center),
    );
    ui.set_name(strip_row, "Local pages");
    ui.set_visible(strip_row, false);

    let overflow_list = ui.list(
        view,
        Style::new().w(Len::Fill(1.0)).h(Len::Px(0.0)).pad(STRIP_PAD_X, 2.0, STRIP_PAD_X, 6.0).gap(2.0).fill(p.bar),
    );
    ui.set_name(overflow_list, "All local pages");
    ui.set_visible(overflow_list, false);

    let bar = ui.column(view, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)));
    ui.set_visible(bar, false);

    // Row 1: [Pages] [Reload] [Phone] [Desktop] [Larger] [×]
    let row1 = ui.row(bar, Style::new().w(Len::Fill(1.0)).h(Len::Px(36.0)).pad(6.0, 2.0, 6.0, 2.0).gap(3.0).cross(Align::Center));
    let ctl = |ui: &mut Ui, parent: Id, text: &str, name: &str, pad: f32| {
        let style = Style::new().h(Len::Px(CONTROL_H)).pad(pad, 0.0, pad, 0.0).radius(RADII.control).fill(p.surface);
        let b = ui.button(parent, ghost_btn(text, f.sans_med, TEXT_SECONDARY, p.body, p), style);
        ui.set_name(b, name);
        b
    };
    let btn_all = ctl(ui, row1, "Pages", "Close this local page view and list all pages", 5.0);
    let btn_reload = ctl(ui, row1, "Reload", "Load this local page again", 5.0);
    let btn_phone = ctl(ui, row1, "Phone", "Show this local page at phone size", 5.0);
    let btn_desktop = ctl(ui, row1, "Desktop", "Show this local page at desktop size", 5.0);
    let btn_large = ctl(ui, row1, "Larger", "Show this local page large, in the centre", 5.0);
    let btn_close = ctl(ui, row1, "\u{d7}", "Close this local page", 5.0);

    // Row 2: [ URL (ellipsis) ] [Pin / Pinned] [In browser]
    let row2 = ui.row(bar, Style::new().w(Len::Fill(1.0)).h(Len::Px(32.0)).pad(8.0, 0.0, 8.0, 2.0).gap(5.0).cross(Align::Center));
    let url = ui.text(
        row2,
        Label::new("", f.sans, TEXT_SECONDARY, p.ink).ellipsis(Ellipsis::Middle),
        Style::new().w(Len::Fill(1.0)).pad(4.0, 0.0, 4.0, 0.0),
    );
    ui.set_name(url, "Local page address");
    let btn_pin = ctl(ui, row2, "Pin", "Keep this local page open until you close it", 8.0);
    let btn_browser = ctl(ui, row2, "In browser", "Open this local page in your browser", 8.0);

    // Quiet status line below Row 2.
    let status = ui.text(
        bar,
        Label::new("", f.sans, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End),
        Style::new().w(Len::Fill(1.0)).pad(12.0, 0.0, 12.0, 6.0),
    );
    ui.column(bar, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));

    let slot = ui.column(bar, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)));
    ui.set_name(slot, "Local page");

    DevPagesIds {
        strip_row,
        overflow_list,
        bar,
        btn_all,
        btn_reload,
        btn_phone,
        btn_desktop,
        btn_large,
        btn_close,
        url,
        btn_pin,
        btn_browser,
        status,
        slot,
        btn_more: None,
        chips: Vec::new(),
        chip_closes: Vec::new(),
        overflow_rows: Vec::new(),
        overflow_closes: Vec::new(),
        list_rows: Vec::new(),
        list_closes: Vec::new(),
    }
}

impl RelayUiState {
    /// Whether the local dev page's WebView2 child window should be visible right now.
    pub fn dev_page_in_view(&self) -> bool {
        let beside = self.view == ViewMode::Focus && self.show_aux_pane && self.pages.on;
        self.dev_pages.is_open()
            && !self.lightbox_open
            && !self.artifact_preview.covers()
            && !self.site.open
            && (self.dev_pages.large || beside)
    }

    /// Whether the local dev page is on screen now (mutually exclusive with `WebPage` and `OnlinePage`).
    pub fn dev_page_on_screen(&self) -> bool {
        self.dev_page_in_view()
    }

    /// Replaces the list of open dev tabs without stealing focus or switching tabs/views.
    pub fn set_dev_tabs(&mut self, ui: &mut Ui, ids: &mut Ids, tabs: Vec<TabRow>) {
        self.dev_pages.tabs = tabs;
        if self.dev_pages.tabs.is_empty() {
            self.dev_pages.overflow_open = false;
        }
        if !self.dev_pages.is_open() && self.dev_pages.selected.is_some() {
            self.dev_pages.selected = None;
            if self.dev_pages.large {
                self.place_dev_page(ui, ids, false);
            }
        }
        self.render_dev_strip(ui, ids);
        self.render_dev_list_in_pages(ui, ids);
        self.sync_pages(ui, ids);
    }

    /// Selects a dev tab (opening it beside the conversation, or large if there is no room).
    /// Closes any open artifact preview or website so all three views stay mutually exclusive.
    pub fn select_dev_page(&mut self, ui: &mut Ui, ids: &mut Ids, tab_id: &TabId) {
        if !self.dev_pages.tabs.iter().any(|t| &t.id == tab_id) {
            return;
        }
        if self.lightbox_open {
            self.close_lightbox(ui, ids);
        }
        if self.artifact_preview.open {
            self.close_page(ui, ids);
            ui.set_visible(ids.workspace_body, true);
        }
        if self.site.open {
            self.close_site(ui, ids);
        }
        self.dev_pages.selected = Some(tab_id.clone());
        self.dev_pages.overflow_open = false;
        self.dev_pages.acts.push(DevPageAct::Select(tab_id.clone()));
        let large = self.dev_pages.large || !self.page_fits_beside(ui, ids);
        self.place_dev_page(ui, ids, large);
        self.render_dev_strip(ui, ids);
    }

    /// Leaves the active dev tab view and shows the Pages list again, without closing the tab itself.
    pub fn deselect_dev_page(&mut self, ui: &mut Ui, ids: &Ids) {
        let was_large = self.dev_pages.large;
        self.dev_pages.selected = None;
        self.dev_pages.overflow_open = false;
        if was_large {
            self.dev_pages.large = false;
            ui.set_visible(ids.workspace_body, true);
            ui.set_visible(ids.pages.site.overlay, false);
            super::pages::hang(ui, ids.pages.view, ids.aux_pane, usize::MAX);
        }
        for &(chip, _) in &ids.pages.dev_pages.chips {
            ui.set_fill(chip, Some(self.palette.surface));
        }
        self.sync_pages(ui, ids);
        ui.damage_all();
    }

    /// Moves `pages.view` between the Inspector and the centre overlay so the dev page never reloads.
    pub fn place_dev_page(&mut self, ui: &mut Ui, ids: &Ids, large: bool) {
        self.dev_pages.large = large;
        ui.set_visible(ids.workspace_body, !large);
        ui.set_visible(ids.pages.site.overlay, large);
        super::pages::hang(ui, ids.pages.view, if large { ids.pages.site.overlay } else { ids.aux_pane }, usize::MAX);
        if large {
            self.sync_pages(ui, ids);
        } else {
            self.show_pages_tab(ui, ids, self.pages.on || self.dev_pages.is_open());
        }
        ui.damage_all();
    }

    /// Rebuilds the tab strip chips and `+N` overflow dropdown to fit the current pane width.
    pub fn render_dev_strip(&mut self, ui: &mut Ui, ids: &mut Ids) {
        let measured = unzoom(ui.nodes[ids.pages.view].rect.w);
        if measured > 40.0 {
            self.dev_pages.strip_w = measured;
        }
        let strip_w = if self.dev_pages.strip_w > 40.0 { self.dev_pages.strip_w } else { PAGES.min };
        let (p, f) = (self.palette, fonts());
        let d = &mut ids.pages.dev_pages;

        ui.clear(d.strip_row);
        ui.clear(d.overflow_list);
        d.btn_more = None;
        d.chips.clear();
        d.chip_closes.clear();
        d.overflow_rows.clear();
        d.overflow_closes.clear();

        let tabs = &self.dev_pages.tabs;
        if tabs.is_empty() {
            return;
        }

        let more_sample = format!("+{}", tabs.len());
        let more_w = (unzoom(text::shape(f.sans_med, TEXT_SECONDARY, &more_sample).width) + MORE_CHROME_W).ceil();
        let chip_w = |t: &TabRow| {
            let label = tab_label(t);
            let tw = unzoom(text::shape(f.sans_med, TEXT_SECONDARY, &label).width);
            (tw + CHIP_CHROME_W).ceil().clamp(CHIP_MIN_W, CHIP_MAX_W)
        };
        let (visible, overflow) = fit_strip_chips(tabs, self.dev_pages.selected.as_ref(), strip_w, chip_w, more_w);
        let available = (strip_w - STRIP_PAD_X * 2.0).max(0.0);
        let room_for_chips = if overflow > 0 { (available - more_w - CHIP_GAP).max(48.0) } else { available };

        for &idx in &visible {
            let tab = &tabs[idx];
            let selected = self.dev_pages.selected.as_ref() == Some(&tab.id);
            let raw_w = chip_w(tab);
            let w = if visible.len() == 1 { raw_w.min(room_for_chips) } else { raw_w };
            let fill = if selected { p.selection } else { p.surface };
            let ink = if tab.asleep {
                p.muted.alpha(150)
            } else if selected {
                p.ink
            } else {
                p.body
            };
            let chip = ui.row(
                d.strip_row,
                Style::new().w(Len::Px(w)).h(Len::Px(CONTROL_H_SM)).pad(6.0, 0.0, 3.0, 0.0).gap(4.0).cross(Align::Center).radius(RADII.badge).fill(fill).clickable(),
            );
            ui.set_name(chip, &tab_accessible_name(tab));
            draw_dot(ui, chip, dot_color(tab, &p));
            let label = tab_label(tab);
            ui.text(chip, Label::new(&label, f.sans_med, TEXT_SECONDARY, ink).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
            let close = ui.button(
                chip,
                ghost_btn("\u{d7}", f.sans_med, TEXT_SECONDARY, p.muted, &p),
                Style::new().size(18.0, 18.0).radius(RADII.badge),
            );
            ui.set_name(close, &format!("Close {label}"));
            d.chips.push((chip, tab.id.clone()));
            d.chip_closes.push((close, tab.id.clone()));
        }

        if overflow > 0 {
            let more_text = format!("+{overflow}");
            let fill = if self.dev_pages.overflow_open { p.selection } else { p.surface };
            let b = ui.button(
                d.strip_row,
                ghost_btn(&more_text, f.sans_med, TEXT_SECONDARY, if self.dev_pages.overflow_open { p.ink } else { p.body }, &p),
                Style::new().h(Len::Px(CONTROL_H_SM)).pad(7.0, 0.0, 7.0, 0.0).radius(RADII.badge).fill(fill),
            );
            ui.set_name(b, &format!("Show {overflow} more local pages"));
            d.btn_more = Some(b);
        }

        if overflow > 0 {
            let list_h = (tabs.len() as f32 * (CONTROL_H + 2.0) + 8.0).min(OVERFLOW_MAX_H);
            ui.nodes[d.overflow_list].style.h = Len::Px(list_h);
            ui.mark_dirty(d.overflow_list);
            for tab in ordered_tabs(tabs, self.selected_session_id.as_deref()) {
                let selected = self.dev_pages.selected.as_ref() == Some(&tab.id);
                let fill = if selected { p.selection } else { p.surface };
                let ink = if tab.asleep {
                    p.muted.alpha(150)
                } else if selected {
                    p.ink
                } else {
                    p.body
                };
                let row = ui.row(
                    d.overflow_list,
                    Style::new().w(Len::Fill(1.0)).h(Len::Px(CONTROL_H)).pad(8.0, 0.0, 4.0, 0.0).gap(6.0).cross(Align::Center).radius(RADII.control).fill(fill).clickable(),
                );
                ui.set_name(row, &tab_accessible_name(tab));
                draw_dot(ui, row, dot_color(tab, &p));
                let label = tab_label(tab);
                ui.text(row, Label::new(&label, f.sans_med, TEXT_SECONDARY, ink).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
                ui.text(row, Label::new(&owner_label(tab), f.sans, TEXT_SECONDARY, p.muted), Style::new());
                let close = ui.button(
                    row,
                    ghost_btn("\u{d7}", f.sans_med, TEXT_SECONDARY, p.muted, &p),
                    Style::new().size(20.0, 20.0).radius(RADII.badge),
                );
                ui.set_name(close, &format!("Close {label}"));
                d.overflow_rows.push((row, tab.id.clone()));
                d.overflow_closes.push((close, tab.id.clone()));
            }
        }
    }

    /// Updates visibility and control text for the dev tab strip, overflow list, and active tab bar.
    pub(super) fn sync_dev_pages(&self, ui: &mut Ui, ids: &Ids) {
        let (p, d, s) = (&self.palette, &ids.pages.dev_pages, &self.dev_pages);
        let has_tabs = !s.tabs.is_empty();
        let in_artifact = self.artifact_preview.in_tab();
        let active = s.selected_tab();

        ui.set_visible(d.strip_row, has_tabs && !in_artifact);
        ui.set_visible(d.overflow_list, has_tabs && !in_artifact && s.overflow_open && d.btn_more.is_some());
        ui.set_visible(d.bar, active.is_some() && !in_artifact && !self.site.open);

        let Some(tab) = active else {
            return;
        };
        let phone = tab.viewport == Preset::Mobile;
        let desktop = tab.viewport == Preset::Desktop;
        for (btn, on, name) in [
            (d.btn_phone, phone, "Phone size"),
            (d.btn_desktop, desktop, "Desktop size"),
        ] {
            ui.set_fill(btn, Some(if on { p.selection } else { p.surface }));
            ui.set_color(btn, if on { p.ink } else { p.body });
            ui.set_name(btn, &format!("{name}{}", if on { ", selected" } else { "" }));
        }
        ui.set_text(d.btn_large, if s.large { "Smaller \u{b7} Esc" } else { "Larger" });
        ui.set_name(d.btn_large, if s.large { "Show this local page beside the conversation" } else { "Show this local page large, in the centre" });
        ui.set_text(d.url, &tab.url);
        let pin_text = if tab.pinned { "Pinned" } else { "Pin" };
        ui.set_text(d.btn_pin, pin_text);
        ui.set_fill(d.btn_pin, Some(if tab.pinned { p.selection } else { p.surface }));
        ui.set_color(d.btn_pin, if tab.pinned { p.ink } else { p.body });
        ui.set_name(d.btn_pin, if tab.pinned { "Unpin this local page" } else { "Keep this local page open until you close it" });
        ui.set_text(d.status, &status_line(tab));
    }

    /// Re-renders the Pages tab list if it contains local pages.
    fn render_dev_list_in_pages(&mut self, ui: &mut Ui, ids: &mut Ids) {
        self.rebuild_pages_list(ui, ids);
    }

    /// Handles clicks on the dev tab strip, overflow menu, active tab controls, and `"Local pages"` list rows.
    /// Returns `true` when `id` belonged to dev pages.
    pub fn handle_dev_pages_click(&mut self, ui: &mut Ui, ids: &mut Ids, id: Id) -> bool {
        let d = &ids.pages.dev_pages;
        if id == d.btn_all {
            self.deselect_dev_page(ui, ids);
            return true;
        }
        if d.btn_more == Some(id) {
            self.dev_pages.overflow_open = !self.dev_pages.overflow_open;
            self.sync_pages(ui, ids);
            return true;
        }
        if let Some((_, tab_id)) = d.chips.iter().chain(d.overflow_rows.iter()).chain(d.list_rows.iter()).find(|(n, _)| *n == id).cloned() {
            self.select_dev_page(ui, ids, &tab_id);
            return true;
        }
        if let Some((_, tab_id)) = d.chip_closes.iter().chain(d.overflow_closes.iter()).chain(d.list_closes.iter()).find(|(n, _)| *n == id).cloned() {
            self.dev_pages.acts.push(DevPageAct::Close(tab_id.clone()));
            if self.dev_pages.selected.as_ref() == Some(&tab_id) {
                self.deselect_dev_page(ui, ids);
            }
            return true;
        }

        let Some(active) = self.dev_pages.selected_tab().cloned() else {
            return false;
        };
        if id == d.btn_reload {
            self.dev_pages.acts.push(DevPageAct::Reload(active.id));
        } else if id == d.btn_phone {
            self.dev_pages.acts.push(DevPageAct::Viewport(active.id, Preset::Mobile));
        } else if id == d.btn_desktop {
            self.dev_pages.acts.push(DevPageAct::Viewport(active.id, Preset::Desktop));
        } else if id == d.btn_large {
            let large = !self.dev_pages.large;
            if !large && !self.page_fits_beside(ui, ids) {
                self.deselect_dev_page(ui, ids);
            } else {
                self.place_dev_page(ui, ids, large);
            }
        } else if id == d.btn_close {
            self.dev_pages.acts.push(DevPageAct::Close(active.id));
            self.deselect_dev_page(ui, ids);
        } else if id == d.btn_pin {
            self.dev_pages.acts.push(DevPageAct::Pin(active.id, !active.pinned));
        } else if id == d.btn_browser {
            self.dev_pages.acts.push(DevPageAct::OpenInBrowser(active.url));
        } else {
            return false;
        }
        true
    }
}

/// Appends the `"Local pages"` section to `pages.list`. Called from `pages.rs`.
pub(super) fn append_local_pages_list(
    ui: &mut Ui,
    ids: &mut Ids,
    list: Id,
    tabs: &[TabRow],
    selected_session: Option<&str>,
    p: Palette,
    f: &crate::theme::Fonts,
) {
    ids.pages.dev_pages.list_rows.clear();
    ids.pages.dev_pages.list_closes.clear();
    if tabs.is_empty() {
        return;
    }
    ui.text(
        list,
        Label::new("LOCAL PAGES", f.sans_semi, TEXT_HEADER, p.muted),
        Style::new().pad(6.0, 4.0, 6.0, 2.0),
    );
    for tab in ordered_tabs(tabs, selected_session) {
        let style = Style::new().w(Len::Fill(1.0)).h(Len::Px(32.0)).pad(10.0, 0.0, 6.0, 0.0).gap(8.0).cross(Align::Center);
        let row = ui.row(list, style.radius(RADII.control).fill(p.surface).clickable());
        ui.set_name(row, &tab_accessible_name(tab));
        draw_dot(ui, row, dot_color(tab, &p));
        let label = tab_label(tab);
        let ink = if tab.asleep { p.muted.alpha(150) } else { p.ink };
        ui.text(row, Label::new(&label, f.sans_med, TEXT_UI, ink).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
        ui.text(row, Label::new(&owner_label(tab), f.sans, TEXT_SECONDARY, p.muted), Style::new());
        let close = ui.button(
            row,
            ghost_btn("\u{d7}", f.sans_med, TEXT_SECONDARY, p.muted, &p),
            Style::new().size(20.0, 20.0).radius(RADII.badge),
        );
        ui.set_name(close, &format!("Close {label}"));
        ids.pages.dev_pages.list_rows.push((row, tab.id.clone()));
        ids.pages.dev_pages.list_closes.push((close, tab.id.clone()));
    }
}

#[cfg(test)]
mod tests {
    use super::tests_fixtures::*;
    use super::*;

    fn tab(id: &str, owner: &str, label: &str, asleep: bool) -> TabRow {
        TabRow {
            id: TabId(id.into()),
            owner_session: owner.into(),
            project: Some("hearth".into()),
            label: Some(label.into()),
            url: format!("http://localhost:3000/{id}"),
            origin: "http://localhost:3000".into(),
            title: format!("Title {id}"),
            viewport: Preset::Desktop,
            asleep,
            pinned: false,
            errors: 0,
            blocked_hosts: Vec::new(),
            busy: false,
            last_used_ms: 0,
        }
    }

    fn start() -> (Ui, Ids, RelayUiState) {
        let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
        state.switch_view(&mut ui, &mut ids, ViewMode::Focus);
        ui.size = (1420.0, 860.0);
        ui.layout();
        state.show_pages_tab(&mut ui, &ids, true);
        ui.layout();
        (ui, ids, state)
    }

    #[test]
    fn strip_fits_at_360px_and_1020x640_across_zoom_levels_with_overflow() {
        struct ResetZoom;
        impl Drop for ResetZoom {
            fn drop(&mut self) {
                crate::theme::set_zoom(1.0);
                hyperpane::text::set_text_scale(1.0);
            }
        }
        let _reset = ResetZoom;
        let (mut ui, mut ids, mut state) = start();
        let mut zoom_pass = crate::zoom::ZoomPass::default();
        let tabs: Vec<TabRow> = (1..=8)
            .map(|i| tab(&format!("t{i}"), "agent-1", &format!("Very Long Checkout Dashboard Page {i}"), i > 3))
            .collect();
        state.set_dev_tabs(&mut ui, &mut ids, tabs);
        state.select_dev_page(&mut ui, &mut ids, &TabId("t7".into()));

        for zoom in [0.8_f32, 1.0, 1.25, 1.5] {
            crate::theme::set_zoom(zoom);
            hyperpane::text::set_text_scale(zoom);
            ui.nodes[ids.aux_pane].style.w = Len::Px(PAGES.min);
            ui.mark_dirty(ids.aux_pane);
            ui.size = (1020.0 * zoom, 640.0 * zoom);
            zoom_pass.sync(&mut ui);
            ui.layout();
            state.place_dev_page(&mut ui, &ids, false);
            ui.nodes[ids.aux_pane].style.w = Len::Px(PAGES.min);
            ui.mark_dirty(ids.aux_pane);
            zoom_pass.sync(&mut ui);
            ui.layout();
            state.render_dev_strip(&mut ui, &mut ids);
            zoom_pass.sync(&mut ui);
            ui.layout();

            let strip = ui.nodes[ids.pages.dev_pages.strip_row].rect;
            let pane = ui.nodes[ids.pages.view].rect;
            assert!(strip.w > 0.0, "zoom {zoom}: strip has width");
            assert!(ids.pages.dev_pages.btn_more.is_some(), "zoom {zoom}: overflow chip expected");
            assert!(
                ids.pages.dev_pages.chips.iter().any(|(_, id)| id == &TabId("t7".into())),
                "zoom {zoom}: selected tab must stay visible"
            );
            for &child in &ui.nodes[ids.pages.dev_pages.strip_row].children {
                let r = ui.nodes[child].rect;
                assert!(
                    r.x >= pane.x - 1.0 && r.right() <= pane.right() + 1.0,
                    "zoom {zoom}: chip {r:?} overflows pane {pane:?}"
                );
            }
            for &btn in [
                ids.pages.dev_pages.btn_all,
                ids.pages.dev_pages.btn_reload,
                ids.pages.dev_pages.btn_phone,
                ids.pages.dev_pages.btn_desktop,
                ids.pages.dev_pages.btn_large,
                ids.pages.dev_pages.btn_close,
                ids.pages.dev_pages.btn_pin,
                ids.pages.dev_pages.btn_browser,
            ]
            .iter()
            {
                let r = ui.nodes[btn].rect;
                assert!(
                    r.x >= pane.x - 1.0 && r.right() <= pane.right() + 1.0,
                    "zoom {zoom}: bar button {:?} {r:?} overflows pane {pane:?}",
                    ui.nodes[btn].text()
                );
            }
        }
    }

    #[test]
    fn actions_emit_for_select_pin_viewport_reload_and_close() {
        let (mut ui, mut ids, mut state) = start();
        let mut t1 = tab("t1", "agent-1", "Home", false);
        t1.errors = 2;
        t1.blocked_hosts = vec!["cdn.example.com".into()];
        let t2 = tab("t2", "agent-2", "Settings", true);
        state.set_dev_tabs(&mut ui, &mut ids, vec![t1, t2]);
        assert!(ui.nodes[ids.pages.dev_pages.strip_row].visible);
        assert_eq!(ui.nodes[ids.pages.tab_pages].text(), "Pages 2");

        // Asleep chip carries "asleep" in its accessible name.
        let t2_chip = ids.pages.dev_pages.chips.iter().find(|(_, id)| id == &TabId("t2".into())).unwrap().0;
        assert!(ui.name(t2_chip).unwrap().contains("asleep"));

        // Select t1.
        let t1_chip = ids.pages.dev_pages.chips.iter().find(|(_, id)| id == &TabId("t1".into())).unwrap().0;
        assert!(state.handle_dev_pages_click(&mut ui, &mut ids, t1_chip));
        assert_eq!(state.dev_pages.acts.pop(), Some(DevPageAct::Select(TabId("t1".into()))));
        assert_eq!(ui.nodes[ids.pages.dev_pages.status].text(), "hearth \u{b7} 2 errors \u{b7} 1 blocked");

        // Pin, Phone, Desktop, Reload, Close.
        let d = ids.pages.dev_pages.clone();
        assert!(state.handle_dev_pages_click(&mut ui, &mut ids, d.btn_pin));
        assert_eq!(state.dev_pages.acts.pop(), Some(DevPageAct::Pin(TabId("t1".into()), true)));
        assert!(state.handle_dev_pages_click(&mut ui, &mut ids, d.btn_phone));
        assert_eq!(state.dev_pages.acts.pop(), Some(DevPageAct::Viewport(TabId("t1".into()), Preset::Mobile)));
        assert!(state.handle_dev_pages_click(&mut ui, &mut ids, d.btn_desktop));
        assert_eq!(state.dev_pages.acts.pop(), Some(DevPageAct::Viewport(TabId("t1".into()), Preset::Desktop)));
        assert!(state.handle_dev_pages_click(&mut ui, &mut ids, d.btn_reload));
        assert_eq!(state.dev_pages.acts.pop(), Some(DevPageAct::Reload(TabId("t1".into()))));
        assert!(state.handle_dev_pages_click(&mut ui, &mut ids, d.btn_close));
        assert_eq!(state.dev_pages.acts.pop(), Some(DevPageAct::Close(TabId("t1".into()))));
        assert!(!state.dev_pages.is_open());
    }

    #[test]
    fn agent_opening_tab_does_not_steal_focus_or_switch_view() {
        let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
        state.switch_view(&mut ui, &mut ids, ViewMode::Charts);
        state.pages.on = false;
        ui.focus(Some(ids.composer), true);

        state.set_dev_tabs(&mut ui, &mut ids, vec![tab("t1", "agent-1", "Preview", false)]);

        assert_eq!(state.view, ViewMode::Charts);
        assert!(!state.pages.on);
        assert_eq!(ui.focused, Some(ids.composer));
        assert!(!state.dev_pages.is_open());
        assert_eq!(ui.nodes[ids.pages.tab_pages].text(), "Pages 1");
    }

    #[test]
    fn typing_localhost_in_site_bar_queues_dev_page_open() {
        let (mut ui, ids, mut state) = start();
        for (typed, expected) in [
            ("localhost:3000", "http://localhost:3000/"),
            ("http://127.0.0.1:5173", "http://127.0.0.1:5173/"),
            ("[::1]:8080", "http://[::1]:8080/"),
        ] {
            ui.set_field_text(ids.pages.site.field, typed);
            state.submit_site(&mut ui, &ids);
            assert!(!state.site.open, "{typed} should not open OnlinePage");
            assert_eq!(state.dev_pages.acts.pop(), Some(DevPageAct::Open(expected.into())), "{typed}");
        }
    }
}
