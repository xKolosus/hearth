//! Hearth's one picker: every place a value is chosen from a list (the composer's model and effort, the Settings
//! selects, the Claims provider) uses it, so they all look and behave like the Calm Charcoal context menus.
//!
//! - **Trigger**: a control-height button (radius 7, `surface` fill, hairline border, hover fill) showing the
//!   current value's display name and a chevron.
//! - **List**: a popover under the trigger (above it when there is no room) with the context menus' radius,
//!   border and shadow; rows with a hover fill, a check on the current value, optional section headers and an
//!   optional one-line description; scrolls past [`LIST_MAX_H`].
//! - **Long list**: past [`SEARCH_FROM`] rows (OpenRouter alone has hundreds of models) the popover gets a search
//!   field, only the rows in view have nodes, and it keeps its size while the search narrows it.
//! - **Owners**: a list may have a column at its left for whose items it shows (the providers beside their models). A
//!   press there shows that one's items and changes nothing; the list keeps its size, and its search.
//! - **Keys**: Enter, Space, F4, Up or Down on the trigger open it; Up and Down move, Enter picks, Esc closes,
//!   letters jump to the next row starting with them (type-ahead), Home and End go to the ends.
//! - **Closes** on a press outside, on Esc, on a view switch and when the command palette opens.
//!
//! The list's nodes are built when it opens and freed when it closes, so a closed picker costs one button and
//! two children, and nothing runs per frame.

use crate::theme::{
    fonts, Palette, CONTROL_H, MENU_ROW_H, POPOVER_BG, POPOVER_BORDER, RADII, TEXT_HEADER, TEXT_SECONDARY, TEXT_UI,
};
use hearth_core::Provider;
use hyperpane::canvas::{Canvas, Color, Path, Rect};
use hyperpane::text::shape;
use hyperpane::widgets::{Align, Button, Ellipsis, Field, Id, Key, Kind, Label, Len, Overlay, RowBind, RowMake, Style, Ui, UiEvent};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// The list scrolls beyond this height.
pub const LIST_MAX_H: f32 = 340.0;
/// A row with a description line.
const DETAIL_ROW_H: f32 = 44.0;
const SECTION_H: f32 = 26.0;
const POP_PAD: f32 = 5.0;
const ROW_PAD_X: f32 = 10.0;
const CHECK_W: f32 = 16.0;
const ROW_GAP: f32 = 8.0;
const POP_MAX_W: f32 = 380.0;
const TYPE_AHEAD: Duration = Duration::from_millis(1000);
/// A list with more rows than this is searched.
pub const SEARCH_FROM: usize = 12;
const SEARCH_H: f32 = 30.0;
/// Between a long row's label and its description, which share a line.
const DETAIL_GAP: f32 = 12.0;
/// The column of owners beside a list, and the lines such a list always has room for.
const OWNERS_W: f32 = 156.0;
const OWNED_W: f32 = 312.0;
const OWNED_ROWS: f32 = 9.0;
const OWNER_ROW_H: f32 = 32.0;
/// How many labels are measured to size a list or a trigger: the ones with the most characters.
const MEASURED: usize = 6;

/// One row of a picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickItem {
    pub label: String,
    /// A one-line description under the label.
    pub detail: Option<String>,
    /// The section header the row sits under; rows of one section must be next to each other.
    pub section: Option<String>,
}

impl PickItem {
    pub fn new(label: impl Into<String>) -> PickItem {
        PickItem { label: label.into(), detail: None, section: None }
    }

    pub fn detail(mut self, detail: impl Into<String>) -> PickItem {
        self.detail = Some(detail.into());
        self
    }

    #[cfg(test)]
    pub fn section(mut self, section: impl Into<String>) -> PickItem {
        self.section = Some(section.into());
        self
    }

    /// Plain rows from labels.
    pub fn plain(labels: &[&str]) -> Vec<PickItem> {
        labels.iter().map(|l| PickItem::new(*l)).collect()
    }
}

/// What [`Pickers::handle`] made of an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerOutcome {
    /// Not a picker's event.
    Ignored,
    /// A picker's event with nothing more to do (opened, closed).
    Consumed,
    /// The value of the picker with this trigger changed.
    Changed(Id),
    /// An owner was pressed: its items are to be shown ([`Pickers::show_items`]).
    Owner(Id, usize),
    /// An item of an owner other than the current one was picked: the owner, then the item.
    ChangedOwner(Id, usize, usize),
    /// The last row of the owners was pressed ("Set up more…").
    More(Id),
}

/// Whose items a list may show, and whose it shows first.
pub struct Owners {
    pub providers: Vec<Provider>,
    /// What each has left (0 to 1), where it says so.
    pub left: Vec<Option<f64>>,
    pub current: usize,
}

struct Entry {
    items: Vec<PickItem>,
    selected: usize,
    /// The trigger's text node.
    label: Id,
    owners: Option<Owners>,
}

struct OpenList {
    trigger: Id,
    overlay: Id,
    /// Row button per item, in item order.
    rows: Vec<Id>,
    typed: String,
    typed_at: Option<Instant>,
    /// Set for a searched list, whose `rows` stay empty.
    long: Option<LongList>,
}

/// The parts of a searched list.
struct LongList {
    search: Id,
    list: Id,
    notice: Id,
    items: Vec<PickItem>,
    /// The item with the check.
    chosen: Option<usize>,
    /// The owners' rows, whose items are shown, and the row under them.
    owners: Vec<Id>,
    shown: usize,
    more: Option<Id>,
    /// Every item as it is searched, in item order.
    haystack: Vec<String>,
    /// The lines the search leaves.
    lines: Rc<RefCell<Vec<Line>>>,
    /// The line Enter picks, and the same for the rows to be painted by.
    at: Option<usize>,
    lit: Rc<Cell<Option<usize>>>,
}

/// One line of a searched list.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Line {
    Head(String),
    Item { index: usize, label: String, detail: Option<String>, current: bool },
}

impl Line {
    fn item(&self) -> Option<usize> {
        match self {
            Line::Head(_) => None,
            Line::Item { index, .. } => Some(*index),
        }
    }
}

/// Every picker in the window, and the one list that may be open.
pub struct Pickers {
    palette: Palette,
    entries: HashMap<Id, Entry>,
    open: Option<OpenList>,
}

impl Pickers {
    pub fn new(palette: Palette) -> Pickers {
        Pickers { palette, entries: HashMap::new(), open: None }
    }

    /// Adds a picker's trigger to `parent`: `width` wide, showing `items[selected]`. Returns the trigger's id,
    /// which is the picker's id everywhere else.
    pub fn add(&mut self, ui: &mut Ui, parent: Id, items: Vec<PickItem>, selected: usize, width: Len, name: &str) -> Id {
        self.add_sized(ui, parent, items, selected, width, CONTROL_H, name)
    }

    /// [`Pickers::add`] with a height other than [`CONTROL_H`] (the composer's compact toolbar).
    #[allow(clippy::too_many_arguments)]
    pub fn add_sized(
        &mut self,
        ui: &mut Ui,
        parent: Id,
        items: Vec<PickItem>,
        selected: usize,
        width: Len,
        height: f32,
        name: &str,
    ) -> Id {
        let p = self.palette;
        let f = fonts();
        let selected = selected.min(items.len().saturating_sub(1));
        let trigger = ui.button(
            parent,
            Button {
                label: Label::new("", f.sans, TEXT_UI, p.ink),
                icon: None,
                hover_fill: p.surface_hover,
                press_fill: p.selection,
                hover_ink: None,
                focusable: true,
            },
            Style::new()
                .w(width)
                .h(Len::Px(height))
                .radius(RADII.control)
                .fill(p.surface)
                .border(1.0, p.line)
                .main(Align::Center),
        );
        ui.set_name(trigger, name);
        let row = ui.row(
            trigger,
            Style::new().w(Len::Fill(1.0)).h(Len::Px(height)).pad(10.0, 0.0, 8.0, 0.0).gap(6.0).cross(Align::Center),
        );
        let text = items.get(selected).map_or("", |i| i.label.as_str());
        let label = ui.text(
            row,
            Label::new(text, f.sans, TEXT_UI, p.ink).ellipsis(Ellipsis::End),
            Style::new().w(Len::Fill(1.0)),
        );
        let ink = p.muted;
        ui.custom(row, Rc::new(move |c: &mut dyn Canvas, r: Rect| draw_chevron_down(c, r, ink)), Style::new().size(10.0, 10.0));
        self.entries.insert(trigger, Entry { items, selected, label, owners: None });
        trigger
    }

    /// Puts a column with `owners` beside a picker's list; its items are the current one's.
    pub fn set_owners(&mut self, trigger: Id, owners: Owners) {
        if let Some(e) = self.entries.get_mut(&trigger) {
            e.owners = Some(owners);
        }
    }

    /// The width a trigger needs to show the longest of `items` whole, clamped to `[min, max]`.
    pub fn fit_width(items: &[PickItem], min: f32, max: f32) -> f32 {
        let f = fonts();
        let widest = widest(items.iter().map(|i| i.label.as_str()), |s| shape(f.sans, TEXT_UI, s).width);
        let widest = crate::theme::unzoom(widest);
        // Text, the two paddings, the gap and the chevron.
        (widest + 10.0 + 8.0 + 6.0 + 10.0 + 2.0).ceil().clamp(min, max)
    }

    /// Replaces a picker's rows (closing its list if open).
    pub fn set_items(&mut self, ui: &mut Ui, trigger: Id, items: Vec<PickItem>, selected: usize) {
        if self.open.as_ref().is_some_and(|o| o.trigger == trigger) {
            self.close(ui);
        }
        if let Some(e) = self.entries.get_mut(&trigger) {
            e.items = items;
            e.selected = selected.min(e.items.len().saturating_sub(1));
            let text = e.items.get(e.selected).map_or("", |i| i.label.as_str()).to_string();
            ui.set_text(e.label, &text);
        }
    }

    /// The selected row of a picker (0 for an unknown one).
    pub fn selected(&self, trigger: Id) -> usize {
        self.entries.get(&trigger).map_or(0, |e| e.selected)
    }

    /// The shown text of a picker.
    #[cfg(test)]
    pub fn selected_label(&self, trigger: Id) -> Option<&str> {
        self.entries.get(&trigger).and_then(|e| e.items.get(e.selected)).map(|i| i.label.as_str())
    }

    #[cfg(test)]
    pub fn items(&self, trigger: Id) -> &[PickItem] {
        self.entries.get(&trigger).map_or(&[], |e| e.items.as_slice())
    }

    /// Selects row `i` without telling anyone (filling a form).
    pub fn set_selected(&mut self, ui: &mut Ui, trigger: Id, i: usize) {
        if let Some(e) = self.entries.get_mut(&trigger) {
            if i < e.items.len() && i != e.selected {
                e.selected = i;
                let text = e.items[i].label.clone();
                ui.set_text(e.label, &text);
            }
        }
    }

    /// Whether `id` is a picker's trigger.
    pub fn is_trigger(&self, id: Id) -> bool {
        self.entries.contains_key(&id)
    }

    /// Lets go of a picker whose trigger is about to be removed from the tree.
    pub fn forget(&mut self, ui: &mut Ui, trigger: Id) {
        if self.open.as_ref().is_some_and(|o| o.trigger == trigger) {
            self.close(ui);
        }
        self.entries.remove(&trigger);
    }

    /// The trigger whose list is open, if one is.
    #[cfg(test)]
    pub fn open_trigger(&self) -> Option<Id> {
        self.open.as_ref().map(|o| o.trigger)
    }

    /// The open list's row buttons, in item order.
    #[cfg(test)]
    pub fn open_rows(&self) -> &[Id] {
        self.open.as_ref().map_or(&[], |o| o.rows.as_slice())
    }

    /// The open list's overlay root.
    pub fn open_overlay(&self) -> Option<Id> {
        self.open.as_ref().map(|o| o.overlay)
    }

    /// Opens `trigger`'s list, focused on the current value.
    pub fn open(&mut self, ui: &mut Ui, trigger: Id) {
        self.close(ui);
        let Some(entry) = self.entries.get(&trigger) else { return };
        if entry.items.len() > SEARCH_FROM || entry.owners.is_some() {
            self.open_long(ui, trigger);
            return;
        }
        let p = self.palette;
        let f = fonts();
        // Headers only help when there is more than one section.
        let has_sections = entry.items.windows(2).any(|w| w[0].section != w[1].section);
        let text_w = |font, size, s: &str| crate::theme::unzoom(shape(font, size, s).width);
        let mut content_h = 0.0;
        let mut wide: f32 = 0.0;
        let mut last_section: Option<&str> = None;
        for item in &entry.items {
            if has_sections && item.section.as_deref() != last_section {
                content_h += SECTION_H;
                last_section = item.section.as_deref();
            }
            content_h += if item.detail.is_some() { DETAIL_ROW_H } else { MENU_ROW_H } + 1.0;
            wide = wide.max(text_w(f.sans, TEXT_UI, &item.label));
            if let Some(d) = &item.detail {
                wide = wide.max(text_w(f.sans, TEXT_SECONDARY, d));
            }
        }
        let scrolls = content_h > LIST_MAX_H;
        let list_h = content_h.min(LIST_MAX_H);
        let trigger_w = crate::theme::unzoom(ui.nodes[trigger].rect.w);
        let row_w = ROW_PAD_X * 2.0 + CHECK_W + ROW_GAP + wide + if scrolls { crate::theme::SCROLL_CLEARANCE } else { 0.0 };
        let pop_w = (row_w + POP_PAD * 2.0 + 2.0).ceil().max(trigger_w).clamp(120.0, POP_MAX_W);

        let overlay = ui.overlay(
            Overlay::popup(trigger),
            Style::new()
                .w(Len::Px(pop_w))
                .pad_all(POP_PAD)
                .radius(RADII.card)
                .fill(POPOVER_BG)
                .border(1.0, POPOVER_BORDER),
        );
        let name = ui.name(trigger).unwrap_or("Picker").to_string();
        ui.set_name(overlay, &name);
        let list = ui.list(
            overlay,
            Style::new()
                .w(Len::Fill(1.0))
                .h(Len::Px(list_h))
                .gap(1.0)
                .pad(0.0, 0.0, if scrolls { crate::theme::SCROLL_CLEARANCE } else { 0.0 }, 0.0),
        );
        let mut rows = Vec::with_capacity(entry.items.len());
        let mut last_section: Option<&str> = None;
        // Where the current row starts in the list (100% units), so the list opens scrolled to it: the rows have
        // no rects until the next layout, so `scroll_into_view` alone would leave a long list at its top.
        let mut selected_top = 0.0;
        let mut y = 0.0;
        for (i, item) in entry.items.iter().enumerate() {
            if has_sections && item.section.as_deref() != last_section {
                y += SECTION_H + 1.0;
                last_section = item.section.as_deref();
                let head = last_section.unwrap_or("Other").to_uppercase();
                ui.text(
                    list,
                    Label::new(&head, f.sans_semi, TEXT_HEADER, p.muted),
                    Style::new().w(Len::Fill(1.0)).h(Len::Px(SECTION_H)).pad(ROW_PAD_X, 8.0, ROW_PAD_X, 2.0),
                );
            }
            if i == entry.selected {
                selected_top = y;
            }
            y += if item.detail.is_some() { DETAIL_ROW_H } else { MENU_ROW_H } + 1.0;
            rows.push(add_row(ui, list, item, i == entry.selected, &p));
        }
        ui.open(overlay);
        if let Some(&row) = rows.get(entry.selected) {
            ui.focus(Some(row), false);
        }
        // Last: opening and focusing scroll by the rows' stale (unlaid) rects.
        let row_h = entry.items.get(entry.selected).map_or(MENU_ROW_H, |i| if i.detail.is_some() { DETAIL_ROW_H } else { MENU_ROW_H });
        let scroll = if scrolls { open_scroll(selected_top, row_h, list_h, content_h) } else { 0.0 };
        if let Kind::List { scroll: s, .. } = &mut ui.nodes[list].kind {
            *s = scroll * crate::theme::zoom();
        }
        self.open = Some(OpenList { trigger, overlay, rows, typed: String::new(), typed_at: None, long: None });
    }

    /// [`Pickers::open`] for a list too long to read through: a search over the rows in view.
    fn open_long(&mut self, ui: &mut Ui, trigger: Id) {
        let Some(entry) = self.entries.get(&trigger) else { return };
        let p = self.palette;
        let f = fonts();
        let owned = entry.owners.is_some();
        let haystack = haystack_of(&entry.items);
        let chosen = Some(entry.selected);
        let lines = long_lines(&entry.items, chosen, &haystack, "");
        let labels = widest(entry.items.iter().filter(|i| i.detail.is_none()).map(|i| i.label.as_str()), |s| shape(f.sans_med, TEXT_UI, s).width);
        let pairs = entry.items.iter().filter_map(|i| i.detail.as_deref().map(|d| (i.label.as_str(), d)));
        let described = pairs
            .take(MEASURED * 4)
            .map(|(l, d)| shape(f.sans_med, TEXT_UI, l).width + shape(f.sans, TEXT_SECONDARY, d).width + DETAIL_GAP * crate::theme::zoom())
            .fold(0.0, f32::max);
        let wide = crate::theme::unzoom(labels.max(described));
        let trigger_w = crate::theme::unzoom(ui.nodes[trigger].rect.w);
        let row_w = ROW_PAD_X * 2.0 + CHECK_W + ROW_GAP + wide + crate::theme::SCROLL_CLEARANCE;
        let pop_w = if owned { OWNERS_W + OWNED_W } else { (row_w + POP_PAD * 2.0 + 4.0).ceil().max(trigger_w).clamp(200.0, POP_MAX_W) };
        let content_h = lines.len() as f32 * MENU_ROW_H;
        // Beside its owners a list keeps one size, whoever's items it shows.
        let list_h = if owned { OWNED_ROWS * MENU_ROW_H } else { content_h.min(LIST_MAX_H) };

        let overlay = ui.overlay(
            Overlay::popup(trigger),
            Style::new().w(Len::Px(pop_w)).pad_all(POP_PAD).gap(POP_PAD).radius(RADII.card).fill(POPOVER_BG).border(1.0, POPOVER_BORDER),
        );
        let name = ui.name(trigger).unwrap_or("Picker").to_string();
        ui.set_name(overlay, &name);
        let (mut owners, mut shown, mut more) = (Vec::new(), 0, None);
        let side = match &entry.owners {
            None => overlay,
            Some(o) => {
                shown = o.current;
                let both = ui.row(overlay, Style::new().w(Len::Fill(1.0)).h(Len::Px(SEARCH_H + POP_PAD + list_h)).gap(POP_PAD));
                let rail = ui.column(both, Style::new().w(Len::Px(OWNERS_W - POP_PAD)).h(Len::Fill(1.0)).gap(2.0));
                let rows = ui.list(rail, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).gap(2.0));
                owners = o.providers.iter().enumerate().map(|(i, prov)| add_owner(ui, rows, *prov, o.left.get(i).copied().flatten(), i == shown, &p)).collect();
                let last = ui.button(
                    rail,
                    Button { label: Label::new("Set up more\u{2026}", f.sans, TEXT_UI, p.muted), icon: None, hover_fill: p.surface_hover, press_fill: p.selection, hover_ink: None, focusable: true },
                    Style::new().w(Len::Fill(1.0)).h(Len::Px(OWNER_ROW_H)).pad(ROW_PAD_X, 0.0, ROW_PAD_X, 0.0).radius(RADII.badge),
                );
                more = Some(last);
                ui.column(both, Style::new().w(Len::Px(1.0)).h(Len::Fill(1.0)).fill(POPOVER_BORDER));
                ui.column(both, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).gap(POP_PAD))
            }
        };
        let hint = if owned { "Search models".to_string() } else { format!("Type to search {}", entry.items.len()) };
        let items = entry.items.clone();
        let mut field = Field::new("", f.sans, TEXT_UI, p.ink).placeholder(&hint, p.muted);
        // It always has the keyboard: an accent ring would say nothing.
        field.focus_ring = false;
        let search = ui.field(
            side,
            field,
            Style::new().w(Len::Fill(1.0)).h(Len::Px(SEARCH_H)).pad(ROW_PAD_X, 0.0, ROW_PAD_X, 0.0).radius(RADII.badge).fill(p.bg).border(1.0, p.line),
        );
        ui.set_name(search, &format!("Search: {name}"));
        let current = lines.iter().position(|l| l.item() == Some(entry.selected));
        let count = lines.len();
        let lines = Rc::new(RefCell::new(lines));
        let lit = Rc::new(Cell::new(None));
        let side_w = if owned { OWNED_W - 1.0 - POP_PAD * 2.0 } else { pop_w } - POP_PAD * 2.0;
        let room = side_w - ROW_PAD_X * 2.0 - CHECK_W - ROW_GAP * 2.0 - crate::theme::SCROLL_CLEARANCE;
        let list = ui.virtual_list(
            side,
            count,
            MENU_ROW_H,
            make_line(p),
            bind_line(lines.clone(), lit.clone(), p.surface_hover, room),
            Style::new().w(Len::Fill(1.0)).h(Len::Px(list_h)).pad(0.0, 0.0, crate::theme::SCROLL_CLEARANCE, 0.0),
        );
        ui.set_name(list, &name);
        ui.set_controls(search, list);
        let notice = ui.text(
            side,
            Label::new("", f.sans, TEXT_UI, p.muted).ellipsis(Ellipsis::End),
            Style::new().w(Len::Fill(1.0)).h(Len::Px(list_h)).pad(ROW_PAD_X, 8.0, ROW_PAD_X, 0.0),
        );
        ui.set_visible(notice, false);
        ui.open(overlay);
        ui.focus(Some(search), false);
        let long = LongList { search, list, notice, items, chosen, owners, shown, more, haystack, lines, at: None, lit };
        self.open = Some(OpenList { trigger, overlay, rows: Vec::new(), typed: String::new(), typed_at: None, long: Some(long) });
        self.choose_line(ui, current);
        // Last, as in a short list: nothing is laid out yet, so choosing a line cannot scroll to it right.
        let top = current.unwrap_or(0) as f32 * MENU_ROW_H;
        if let Kind::List { scroll, .. } = &mut ui.nodes[list].kind {
            *scroll = open_scroll(top, MENU_ROW_H, list_h, content_h) * crate::theme::zoom();
        }
    }

    /// Makes `at` the line Enter picks, and shows it.
    fn choose_line(&mut self, ui: &mut Ui, at: Option<usize>) {
        let Some(long) = self.open.as_mut().and_then(|o| o.long.as_mut()) else { return };
        long.at = at;
        long.lit.set(at);
        ui.select_row(long.list, at);
        // The first item's header comes along.
        if at == Some(1) && matches!(long.lines.borrow().first(), Some(Line::Head(_))) {
            ui.scroll_to_row(long.list, 0);
        }
    }

    /// Narrows a searched list to what its field says.
    fn search(&mut self, ui: &mut Ui) {
        let Some(long) = self.open.as_ref().and_then(|o| o.long.as_ref()) else { return };
        let query = ui.field_text(long.search).trim().to_string();
        let lines = long_lines(&long.items, long.chosen, &long.haystack, &query);
        // The current value when nothing is typed, else the first hit.
        let wanted = |l: &Line| if query.is_empty() && long.chosen.is_some() { l.item() == long.chosen } else { l.item().is_some() };
        let at = lines.iter().position(wanted);
        let (list, notice, count) = (long.list, long.notice, lines.len());
        *long.lines.borrow_mut() = lines;
        ui.set_virtual_count(list, count);
        ui.refresh_virtual(list);
        ui.set_visible(list, count > 0);
        ui.set_visible(notice, count == 0);
        let said = if query.is_empty() { "Nothing listed yet.".to_string() } else { format!("Nothing matches \u{201c}{query}\u{201d}.") };
        ui.set_text(notice, &said);
        // Never the hidden one: what a screen reader is sent to has to be there, or the program stops.
        ui.set_controls(long.search, if count > 0 { list } else { notice });
        if let Kind::List { scroll, .. } = &mut ui.nodes[list].kind {
            *scroll = 0.0;
        }
        self.choose_line(ui, at);
    }

    /// Shows another owner's `items` in the open list, `chosen` checked.
    pub fn show_items(&mut self, ui: &mut Ui, owner: usize, items: Vec<PickItem>, chosen: usize) {
        let p = self.palette;
        let Some(long) = self.open.as_mut().and_then(|o| o.long.as_mut()) else { return };
        long.haystack = haystack_of(&items);
        long.items = items;
        long.chosen = Some(chosen);
        long.shown = owner;
        for (i, &row) in long.owners.iter().enumerate() {
            ui.set_fill(row, (i == owner).then_some(p.selection));
        }
        let search = long.search;
        ui.set_field_text(search, "");
        self.search(ui);
        ui.focus(Some(search), false);
    }

    /// Whose items the open list shows; `None` with none open, or no owners.
    pub fn shown_owner(&self) -> Option<usize> {
        self.open.as_ref()?.long.as_ref().filter(|l| !l.owners.is_empty()).map(|l| l.shown)
    }

    /// Moves `by` items along a searched list, over the headers and never past its ends.
    fn step_line(&mut self, ui: &mut Ui, by: isize) {
        let Some(long) = self.open.as_ref().and_then(|o| o.long.as_ref()) else { return };
        let stops: Vec<usize> = long.lines.borrow().iter().enumerate().filter(|(_, l)| l.item().is_some()).map(|(i, _)| i).collect();
        let now = long.at.and_then(|at| stops.iter().position(|&s| s == at));
        let to = match now {
            Some(i) => i.saturating_add_signed(by).min(stops.len().saturating_sub(1)),
            None => 0,
        };
        self.choose_line(ui, stops.get(to).copied());
    }

    /// Picks item `i` of the open list and closes it.
    fn pick(&mut self, ui: &mut Ui, i: usize) -> PickerOutcome {
        let Some(trigger) = self.open.as_ref().map(|o| o.trigger) else { return PickerOutcome::Consumed };
        let current = self.entries.get(&trigger).and_then(|e| e.owners.as_ref()).map(|o| o.current);
        let shown = self.shown_owner();
        self.close(ui);
        if let Some(owner) = shown.filter(|_| shown != current) {
            return PickerOutcome::ChangedOwner(trigger, owner, i);
        }
        let changed = self.entries.get(&trigger).is_some_and(|e| e.selected != i);
        self.set_selected(ui, trigger, i);
        ui.focus(Some(trigger), false);
        if changed {
            PickerOutcome::Changed(trigger)
        } else {
            PickerOutcome::Consumed
        }
    }

    /// A searched list's own events; `None` when `ev` is not one.
    fn handle_long(&mut self, ui: &mut Ui, ev: &UiEvent) -> Option<PickerOutcome> {
        let long = self.open.as_ref()?.long.as_ref()?;
        let (search, list) = (long.search, long.list);
        match *ev {
            UiEvent::Changed(id) if id == search => self.search(ui),
            UiEvent::Submit(id) if id == search || id == list => {
                let item = long.at.and_then(|at| long.lines.borrow().get(at).and_then(Line::item));
                return Some(item.map_or(PickerOutcome::Consumed, |i| self.pick(ui, i)));
            }
            // A press on a header, which is no choice.
            UiEvent::Changed(id) if id == list => {
                let at = long.at;
                self.choose_line(ui, at);
                ui.focus(Some(search), false);
            }
            UiEvent::Clicked(id) if long.more == Some(id) => {
                let trigger = self.open.as_ref()?.trigger;
                self.close(ui);
                return Some(PickerOutcome::More(trigger));
            }
            UiEvent::Clicked(id) if long.owners.contains(&id) => {
                let owner = long.owners.iter().position(|&o| o == id)?;
                return Some(PickerOutcome::Owner(self.open.as_ref()?.trigger, owner));
            }
            UiEvent::Clicked(id) => {
                let row = ui.nodes[id].parent?;
                let line = ui.virtual_rows(list).into_iter().find(|r| r.0 == row)?.1?;
                let item = long.lines.borrow().get(line).and_then(Line::item)?;
                return Some(self.pick(ui, item));
            }
            _ => return None,
        }
        Some(PickerOutcome::Consumed)
    }

    /// The searched list's field, list and shown labels (headers as they read).
    #[cfg(test)]
    fn long_parts(&self) -> Option<(Id, Id, Vec<String>)> {
        let long = self.open.as_ref()?.long.as_ref()?;
        let said = |l: &Line| match l {
            Line::Head(h) => h.clone(),
            Line::Item { label, .. } => label.clone(),
        };
        Some((long.search, long.list, long.lines.borrow().iter().map(said).collect()))
    }

    /// The open list's owners, and the row under them.
    #[cfg(test)]
    pub fn owner_rows(&self) -> (Vec<Id>, Option<Id>) {
        self.open.as_ref().and_then(|o| o.long.as_ref()).map_or((Vec::new(), None), |l| (l.owners.clone(), l.more))
    }

    /// Closes the open list when another overlay (the palette, a menu, a dialog, another picker's list) opened
    /// above it. True when it closed one.
    pub fn close_if_covered(&mut self, ui: &mut Ui) -> bool {
        match self.open_overlay() {
            Some(o) if !ui.is_open(o) || ui.top_overlay() != Some(o) => {
                self.close(ui);
                true
            }
            _ => false,
        }
    }

    /// Closes the open list, if any, and frees its nodes.
    pub fn close(&mut self, ui: &mut Ui) {
        if let Some(open) = self.open.take() {
            ui.remove_overlay(open.overlay);
        }
    }

    /// Takes in an event: opens a list from its trigger, picks a row, or tidies up after the list closed itself.
    pub fn handle(&mut self, ui: &mut Ui, ev: &UiEvent) -> PickerOutcome {
        if let Some(outcome) = self.handle_long(ui, ev) {
            return outcome;
        }
        match *ev {
            UiEvent::Clicked(id) => {
                if let Some(i) = self.open.as_ref().and_then(|o| o.rows.iter().position(|&r| r == id)) {
                    return self.pick(ui, i);
                }
                if self.entries.contains_key(&id) {
                    if self.open.as_ref().is_some_and(|o| o.trigger == id) {
                        self.close(ui);
                    } else {
                        self.open(ui, id);
                    }
                    return PickerOutcome::Consumed;
                }
                // The mouse closes the list before it presses anything else. A screen reader presses without a mouse.
                if self.open_overlay().is_some_and(|list| !is_in(ui, id, list)) {
                    self.close(ui);
                }
                PickerOutcome::Ignored
            }
            UiEvent::Closed(id) if self.open.as_ref().is_some_and(|o| o.overlay == id) => {
                self.close(ui);
                PickerOutcome::Consumed
            }
            _ => PickerOutcome::Ignored,
        }
    }

    /// Keys the list or a focused trigger takes; true when taken.
    pub fn key(&mut self, ui: &mut Ui, key: Key) -> bool {
        self.key_at(ui, key, Instant::now())
    }

    fn key_at(&mut self, ui: &mut Ui, key: Key, now: Instant) -> bool {
        if self.open.as_ref().is_some_and(|o| o.long.is_some()) {
            // Everything else is the search field's: its caret, Enter (which picks) and Esc.
            let page = (LIST_MAX_H / MENU_ROW_H) as isize - 1;
            match key {
                Key::Up => self.step_line(ui, -1),
                Key::Down => self.step_line(ui, 1),
                Key::PageUp => self.step_line(ui, -page),
                Key::PageDown => self.step_line(ui, page),
                _ => return false,
            }
            return true;
        }
        if let Some(open) = &self.open {
            // Space is part of a search under way ("claude o…"); with nothing typed it picks the focused row.
            if key == Key::Space {
                let typing = !open.typed.is_empty() && open.typed_at.is_some_and(|t| now.duration_since(t) <= TYPE_AHEAD);
                return typing && self.typed_at(ui, " ", now);
            }
            let target = match key {
                Key::Home => open.rows.first().copied(),
                Key::End => open.rows.last().copied(),
                _ => None,
            };
            if let Some(row) = target {
                ui.focus(Some(row), true);
                ui.scroll_into_view(row);
                return true;
            }
            return false;
        }
        match (ui.focused, key) {
            (Some(id), Key::Down | Key::Up | Key::F4) if self.entries.contains_key(&id) => {
                self.open(ui, id);
                true
            }
            _ => false,
        }
    }

    /// Type-ahead while a list is open: focuses the next row whose label starts with what was typed in the last
    /// second. True when a list is open (the text is the picker's either way).
    pub fn typed(&mut self, ui: &mut Ui, text: &str) -> bool {
        self.typed_at(ui, text, Instant::now())
    }

    fn typed_at(&mut self, ui: &mut Ui, text: &str, now: Instant) -> bool {
        let Some(open) = self.open.as_mut() else { return false };
        // The search missed it (the list had the keyboard): it goes there all the same.
        if let Some(search) = open.long.as_ref().map(|l| l.search) {
            ui.focus(Some(search), false);
            ui.insert_text(text);
            self.search(ui);
            return true;
        }
        if open.typed_at.is_none_or(|t| now.duration_since(t) > TYPE_AHEAD) {
            open.typed.clear();
        }
        open.typed.push_str(&text.to_lowercase());
        open.typed_at = Some(now);
        let Some(entry) = self.entries.get(&open.trigger) else { return true };
        let n = entry.items.len();
        let from = ui.focused.and_then(|f| open.rows.iter().position(|&r| r == f)).unwrap_or(entry.selected);
        // A fresh single letter moves on from the current row; a longer search may stay on it.
        let start = if open.typed.chars().count() == 1 { 1 } else { 0 };
        let hit = (start..n + start)
            .map(|k| (from + k) % n.max(1))
            .find(|&i| entry.items[i].label.to_lowercase().starts_with(&open.typed));
        if let Some(i) = hit {
            let row = open.rows[i];
            ui.focus(Some(row), true);
            ui.scroll_into_view(row);
        }
        true
    }
}

/// The scroll (100% units) that opens a list of `content_h` in a `list_h` view with the row at `top` (`row_h`
/// tall) in sight: unscrolled when it already shows, else the row centred, never past either end.
fn open_scroll(top: f32, row_h: f32, list_h: f32, content_h: f32) -> f32 {
    if top + row_h <= list_h {
        return 0.0;
    }
    (top - (list_h - row_h) * 0.5).clamp(0.0, (content_h - list_h).max(0.0)).round()
}

/// The widest of `texts` by `measure`, measuring only those with the most characters: shaping hundreds of labels
/// takes longer than drawing the list.
fn widest<'a>(texts: impl Iterator<Item = &'a str>, measure: impl Fn(&str) -> f32) -> f32 {
    let mut by_len: Vec<(usize, &str)> = texts.map(|t| (t.chars().count(), t)).collect();
    by_len.sort_unstable_by_key(|t| std::cmp::Reverse(t.0));
    by_len.iter().take(MEASURED).map(|t| measure(t.1)).fold(0.0, f32::max)
}

/// Every item as it is searched.
fn haystack_of(items: &[PickItem]) -> Vec<String> {
    let said = |i: &PickItem| [Some(i.label.as_str()), i.section.as_deref(), i.detail.as_deref()].into_iter().flatten().collect::<Vec<_>>().join(" ").to_lowercase();
    items.iter().map(said).collect()
}

/// The lines of a searched list: the items holding every word of `query`, each section under its header.
fn long_lines(items: &[PickItem], chosen: Option<usize>, haystack: &[String], query: &str) -> Vec<Line> {
    let query = query.to_lowercase();
    let words: Vec<&str> = query.split_whitespace().collect();
    let has_sections = items.windows(2).any(|w| w[0].section != w[1].section);
    let mut lines = Vec::with_capacity(items.len());
    let mut last: Option<Option<&str>> = None;
    for (index, item) in items.iter().enumerate() {
        if !words.iter().all(|w| haystack.get(index).is_some_and(|h| h.contains(w))) {
            continue;
        }
        let section = item.section.as_deref();
        if has_sections && last != Some(section) {
            // Rows before the first section need no header.
            if section.is_some() || last.is_some() {
                lines.push(Line::Head(section.unwrap_or("Other").to_uppercase()));
            }
            last = Some(section);
        }
        lines.push(Line::Item { index, label: item.label.clone(), detail: item.detail.clone(), current: Some(index) == chosen });
    }
    lines
}

/// A pooled line: a header text, and a row with the check, the label and the description. One of the two shows.
fn make_line(p: Palette) -> RowMake {
    Rc::new(move |ui: &mut Ui, row: Id| {
        let f = fonts();
        // Hyperpane fills the chosen row in the blue of selected text; rounder than the button over it, none shows.
        ui.nodes[row].style.radius = RADII.badge + 2.0;
        ui.text(
            row,
            Label::new("", f.sans_semi, TEXT_HEADER, p.muted).ellipsis(Ellipsis::End),
            Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).pad(ROW_PAD_X, 10.0, ROW_PAD_X, 2.0),
        );
        let hit = ui.button(
            row,
            Button {
                label: Label::new("", f.sans, TEXT_UI, p.ink),
                icon: None,
                hover_fill: p.surface_hover,
                press_fill: p.selection,
                hover_ink: None,
                // The search keeps the keyboard.
                focusable: false,
            },
            Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).radius(RADII.badge).main(Align::Center),
        );
        let inner = ui.row(
            hit,
            Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).pad(ROW_PAD_X, 0.0, ROW_PAD_X, 0.0).gap(ROW_GAP).cross(Align::Center),
        );
        let slot = ui.column(inner, Style::new().size(CHECK_W, CHECK_W));
        let ink = p.accent;
        ui.custom(slot, Rc::new(move |c: &mut dyn Canvas, r: Rect| draw_check(c, r, ink)), Style::new().size(CHECK_W, CHECK_W));
        ui.text(inner, Label::new("", f.sans, TEXT_UI, p.body).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
        ui.text(inner, Label::new("", f.sans, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End), Style::new());
    })
}

/// How wide the words beside a name are, in what a name of `label_w` leaves of `room`: the name comes first, and few
/// words are better none.
fn beside(room: f32, label_w: f32, about_w: f32) -> Option<Len> {
    let left = room - label_w;
    if about_w <= left {
        Some(Len::Auto)
    } else {
        (left >= 60.0).then_some(Len::Px(left))
    }
}

/// `room`: for a name and the words beside it.
fn bind_line(lines: Rc<RefCell<Vec<Line>>>, lit: Rc<Cell<Option<usize>>>, fill: Color, room: f32) -> RowBind {
    Rc::new(move |ui: &mut Ui, row: Id, at: usize| {
        let lines = lines.borrow();
        let Some(line) = lines.get(at) else { return };
        let &[head, hit] = ui.nodes[row].children.as_slice() else { return };
        ui.set_visible(head, matches!(line, Line::Head(_)));
        ui.set_visible(hit, matches!(line, Line::Item { .. }));
        ui.set_fill(hit, (lit.get() == Some(at)).then_some(fill));
        match line {
            Line::Head(text) => ui.set_text(head, text),
            Line::Item { label, detail, current, .. } => {
                let Some(&inner) = ui.nodes[hit].children.first() else { return };
                let &[slot, text, about] = ui.nodes[inner].children.as_slice() else { return };
                if let Some(&check) = ui.nodes[slot].children.first() {
                    ui.set_visible(check, *current);
                }
                ui.set_name(hit, label);
                ui.set_text(text, label);
                let f = fonts();
                let width = |font, size, s: &str| crate::theme::unzoom(shape(font, size, s).width);
                let fits = detail.as_deref().and_then(|d| beside(room, width(f.sans, TEXT_UI, label), width(f.sans, TEXT_SECONDARY, d)));
                ui.set_text(about, detail.as_deref().unwrap_or(""));
                ui.nodes[about].style.w = fits.unwrap_or(Len::Auto);
                ui.set_visible(about, fits.is_some());
            }
        }
    })
}

/// One owner: its logo, its name and what it has left.
fn add_owner(ui: &mut Ui, rows: Id, provider: Provider, left: Option<f64>, shown: bool, p: &Palette) -> Id {
    let f = fonts();
    let mut style = Style::new().w(Len::Fill(1.0)).h(Len::Px(OWNER_ROW_H)).radius(RADII.badge).main(Align::Center);
    if shown {
        style = style.fill(p.selection);
    }
    let row = ui.button(
        rows,
        Button { label: Label::new("", f.sans, TEXT_UI, p.ink), icon: None, hover_fill: p.surface_hover, press_fill: p.selection, hover_ink: None, focusable: true },
        style,
    );
    let name = crate::ui::provider_display_name(provider);
    ui.set_name(row, name);
    let inner = ui.row(
        row,
        Style::new().w(Len::Fill(1.0)).h(Len::Px(OWNER_ROW_H)).pad(ROW_PAD_X, 0.0, ROW_PAD_X, 0.0).gap(ROW_GAP).cross(Align::Center),
    );
    ui.custom(inner, Rc::new(move |c: &mut dyn Canvas, r: Rect| crate::logos::draw_provider_logo(c, r, provider)), Style::new().size(15.0, 15.0));
    ui.text(inner, Label::new(name, f.sans_med, TEXT_UI, p.ink).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
    if let Some(left) = left {
        let (n, word) = crate::theme::plan_percent(left);
        // Alone it is what is left, as everywhere; what is used says so.
        let percent = if crate::theme::shows_used() { format!("{n}% {word}") } else { format!("{n}%") };
        ui.text(inner, Label::new(&percent, f.tab, TEXT_SECONDARY, crate::theme::quota_tone_color(left, false, p)), Style::new());
        ui.set_name(row, &format!("{name}, {n}% {word}"));
    }
    row
}

fn add_row(ui: &mut Ui, list: Id, item: &PickItem, current: bool, p: &Palette) -> Id {
    let f = fonts();
    let h = if item.detail.is_some() { DETAIL_ROW_H } else { MENU_ROW_H };
    let row = ui.button(
        list,
        Button {
            label: Label::new("", f.sans, TEXT_UI, p.ink),
            icon: None,
            hover_fill: p.surface_hover,
            press_fill: p.selection,
            hover_ink: None,
            focusable: true,
        },
        Style::new().w(Len::Fill(1.0)).h(Len::Px(h)).radius(RADII.badge).main(Align::Center),
    );
    ui.set_name(row, &item.label);
    let inner = ui.row(
        row,
        Style::new().w(Len::Fill(1.0)).h(Len::Px(h)).pad(ROW_PAD_X, 0.0, ROW_PAD_X, 0.0).gap(ROW_GAP).cross(Align::Center),
    );
    let check_ink = p.accent;
    ui.custom(
        inner,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            if current {
                draw_check(c, r, check_ink);
            }
        }),
        Style::new().size(CHECK_W, CHECK_W),
    );
    let ink = if current { p.ink } else { p.body };
    let font = if current { f.sans_med } else { f.sans };
    match &item.detail {
        None => {
            ui.text(inner, Label::new(&item.label, font, TEXT_UI, ink).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
        }
        Some(detail) => {
            let col = ui.column(inner, Style::new().w(Len::Fill(1.0)).gap(1.0));
            ui.text(col, Label::new(&item.label, font, TEXT_UI, ink).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
            ui.text(col, Label::new(detail, f.sans, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
        }
    }
    row
}

/// Whether `id` is `within` or something in it.
fn is_in(ui: &Ui, id: Id, within: Id) -> bool {
    std::iter::successors(Some(id), |&i| ui.nodes.get(i).and_then(|n| n.parent)).any(|i| i == within)
}

/// The trigger's chevron, pointing down.
pub(crate) fn draw_chevron_down(c: &mut dyn Canvas, r: Rect, ink: Color) {
    let s = r.w.min(r.h);
    let (x, y) = (r.x + (r.w - s) * 0.5, r.y + (r.h - s) * 0.5);
    let mut path = Path::new();
    path.move_to(x + s * 0.2, y + s * 0.38);
    path.line_to(x + s * 0.5, y + s * 0.66);
    path.line_to(x + s * 0.8, y + s * 0.38);
    c.stroke_path(&path, ink, (s * 0.15).max(1.25));
}

/// The current value's check mark.
pub(crate) fn draw_check(c: &mut dyn Canvas, r: Rect, ink: Color) {
    let s = r.w.min(r.h);
    let (x, y) = (r.x + (r.w - s) * 0.5, r.y + (r.h - s) * 0.5);
    let mut path = Path::new();
    path.move_to(x + s * 0.18, y + s * 0.52);
    path.line_to(x + s * 0.42, y + s * 0.74);
    path.line_to(x + s * 0.84, y + s * 0.28);
    c.stroke_path(&path, ink, (s * 0.12).max(1.5));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{theme_for, DARK};
    use hyperpane::widgets::Mods;

    struct NoClip;
    impl hyperpane::widgets::Clipboard for NoClip {
        fn get(&mut self) -> Option<String> {
            None
        }
        fn set(&mut self, _: &str) {}
    }

    fn setup(items: Vec<PickItem>, selected: usize) -> (Ui, Pickers, Id) {
        let mut ui = Ui::new(theme_for(&DARK));
        ui.size = (800.0, 600.0);
        let parent = ui.row(ui.root, Style::new().w(Len::Fill(1.0)).pad_all(20.0));
        let mut pickers = Pickers::new(DARK);
        let trigger = pickers.add(&mut ui, parent, items, selected, Len::Px(160.0), "Model");
        ui.layout();
        (ui, pickers, trigger)
    }

    fn models() -> Vec<PickItem> {
        vec![
            PickItem::new("Gemini 4 Neon (High)").section("Gemini"),
            PickItem::new("Gemini 4 Carbon (High)").section("Gemini"),
            PickItem::new("Claude Opus 5.5 (High)").section("Claude").detail("Default for new sessions"),
            PickItem::new("Claude Sonnet 5.5 (Medium)").section("Claude"),
        ]
    }

    #[test]
    fn a_click_opens_the_list_on_the_current_value_and_a_row_picks() {
        let (mut ui, mut pickers, trigger) = setup(models(), 2);
        assert_eq!(ui.nodes[pickers.entries[&trigger].label].text(), "Claude Opus 5.5 (High)");
        assert_eq!(pickers.handle(&mut ui, &UiEvent::Clicked(trigger)), PickerOutcome::Consumed);
        let overlay = pickers.open_overlay().expect("open");
        assert!(ui.is_open(overlay));
        assert_eq!(pickers.open_rows().len(), 4);
        assert_eq!(ui.focused, Some(pickers.open_rows()[2]), "focus starts on the current value");
        let row = pickers.open_rows()[3];
        assert_eq!(pickers.handle(&mut ui, &UiEvent::Clicked(row)), PickerOutcome::Changed(trigger));
        assert_eq!(pickers.selected(trigger), 3);
        assert_eq!(pickers.selected_label(trigger), Some("Claude Sonnet 5.5 (Medium)"));
        assert!(!ui.is_open(overlay));
        assert!(pickers.open_trigger().is_none());
        assert_eq!(ui.focused, Some(trigger), "the keyboard goes back to the trigger");
    }

    #[test]
    fn the_list_has_section_headers_a_check_and_menu_styling() {
        let (mut ui, mut pickers, trigger) = setup(models(), 0);
        pickers.open(&mut ui, trigger);
        ui.layout();
        let overlay = pickers.open_overlay().unwrap();
        let st = &ui.nodes[overlay].style;
        assert_eq!(st.radius, RADII.card);
        assert_eq!(st.fill, Some(POPOVER_BG));
        assert_eq!(st.border, Some((1.0, POPOVER_BORDER)));
        let list = ui.nodes[overlay].children[0];
        let texts: Vec<String> = ui.nodes[list]
            .children
            .iter()
            .filter(|&&c| matches!(ui.nodes[c].kind, hyperpane::widgets::Kind::Text(_)))
            .map(|&c| ui.nodes[c].text().to_string())
            .collect();
        assert_eq!(texts, ["GEMINI", "CLAUDE"]);
        // The row with a description is taller.
        assert_eq!(ui.nodes[pickers.open_rows()[2]].style.h, Len::Px(DETAIL_ROW_H));
        assert_eq!(ui.nodes[pickers.open_rows()[0]].style.h, Len::Px(MENU_ROW_H));
        assert!(ui.nodes[overlay].rect.w >= 160.0, "never narrower than its trigger");
    }

    #[test]
    fn esc_closes_without_changing_and_the_nodes_are_freed() {
        let (mut ui, mut pickers, trigger) = setup(models(), 1);
        let live = ui.live_nodes();
        pickers.open(&mut ui, trigger);
        let overlay = pickers.open_overlay().unwrap();
        let events = ui.key(Key::Escape, Mods::default(), &mut NoClip);
        assert!(events.contains(&UiEvent::Closed(overlay)));
        for ev in events {
            pickers.handle(&mut ui, &ev);
        }
        assert!(pickers.open_trigger().is_none());
        assert_eq!(pickers.selected(trigger), 1);
        assert_eq!(ui.live_nodes(), live, "the list's nodes went back to the pool");
    }

    #[test]
    fn a_press_outside_closes_the_list() {
        let (mut ui, mut pickers, trigger) = setup(models(), 0);
        pickers.open(&mut ui, trigger);
        ui.layout();
        let overlay = pickers.open_overlay().unwrap();
        ui.mouse_down(790.0, 590.0, false, false);
        let mut events = ui.take_events();
        events.extend(ui.mouse_up(790.0, 590.0));
        assert!(events.contains(&UiEvent::Closed(overlay)), "{events:?}");
        for ev in events {
            pickers.handle(&mut ui, &ev);
        }
        assert!(pickers.open_trigger().is_none());
    }

    #[test]
    fn clicking_the_trigger_again_closes_and_close_is_idempotent() {
        let (mut ui, mut pickers, trigger) = setup(models(), 0);
        pickers.handle(&mut ui, &UiEvent::Clicked(trigger));
        assert!(pickers.open_trigger().is_some());
        pickers.handle(&mut ui, &UiEvent::Clicked(trigger));
        assert!(pickers.open_trigger().is_none());
        pickers.close(&mut ui);
        let root = ui.root;
        assert_eq!(pickers.handle(&mut ui, &UiEvent::Clicked(root)), PickerOutcome::Ignored);
    }

    #[test]
    fn arrows_open_a_focused_trigger_and_letters_jump() {
        let (mut ui, mut pickers, trigger) = setup(models(), 0);
        ui.focus(Some(trigger), true);
        assert!(pickers.key(&mut ui, Key::Down));
        assert!(pickers.open_trigger().is_some());
        let t0 = Instant::now();
        assert!(pickers.typed_at(&mut ui, "c", t0));
        assert_eq!(ui.focused, Some(pickers.open_rows()[2]));
        assert!(pickers.typed_at(&mut ui, "laude s", t0 + Duration::from_millis(200)));
        assert_eq!(ui.focused, Some(pickers.open_rows()[3]));
        assert!(pickers.key(&mut ui, Key::Home));
        assert_eq!(ui.focused, Some(pickers.open_rows()[0]));
        pickers.close(&mut ui);
        assert!(!pickers.typed(&mut ui, "x"), "text with no list open is not the picker's");
    }

    /// A short list that still scrolls: every row has a description.
    fn tall() -> Vec<PickItem> {
        (0..12).map(|i| PickItem::new(format!("Model {i:02}")).detail("About it")).collect()
    }

    #[test]
    fn a_tall_list_scrolls_with_clearance() {
        let (mut ui, mut pickers, trigger) = setup(tall(), 10);
        pickers.open(&mut ui, trigger);
        let overlay = pickers.open_overlay().unwrap();
        let list = ui.nodes[overlay].children[0];
        assert_eq!(ui.nodes[list].style.h, Len::Px(LIST_MAX_H));
        assert_eq!(ui.nodes[list].style.pad[2], crate::theme::SCROLL_CLEARANCE);
    }

    #[test]
    fn a_tall_list_opens_scrolled_to_the_current_value() {
        let (mut ui, mut pickers, trigger) = setup(tall(), 10);
        pickers.open(&mut ui, trigger);
        ui.layout();
        let overlay = pickers.open_overlay().unwrap();
        let list = ui.nodes[overlay].children[0];
        let (view, row) = (ui.nodes[list].rect, ui.nodes[pickers.open_rows()[10]].rect);
        assert!(row.y >= view.y - 0.5 && row.bottom() <= view.bottom() + 0.5, "row 10 {row:?} shows in {view:?}");
        // A current value near the top leaves the list unscrolled.
        pickers.close(&mut ui);
        pickers.set_selected(&mut ui, trigger, 1);
        pickers.open(&mut ui, trigger);
        let list = ui.nodes[pickers.open_overlay().unwrap()].children[0];
        assert!(matches!(ui.nodes[list].kind, Kind::List { scroll, .. } if scroll == 0.0));
        assert_eq!(open_scroll(0.0, 30.0, 300.0, 900.0), 0.0);
        assert_eq!(open_scroll(850.0, 30.0, 300.0, 900.0), 600.0, "never past the end");
        assert_eq!(open_scroll(400.0, 30.0, 300.0, 900.0), 265.0, "centred");
    }

    /// As many rows as a big model provider sends, in sections.
    fn many(n: usize) -> Vec<PickItem> {
        (0..n).map(|i| PickItem::new(format!("Maker {:02}: model {i:04}", i / 40)).section(format!("Maker {:02}", i / 40))).collect()
    }

    /// The row node showing `label` in the open searched list.
    fn line_node(ui: &Ui, list: Id, label: &str) -> Option<Id> {
        ui.virtual_rows(list).into_iter().filter(|r| r.1.is_some()).map(|r| ui.nodes[r.0].children[1]).find(|&b| ui.nodes[b].visible && ui.name(b) == Some(label))
    }

    fn type_in(ui: &mut Ui, pickers: &mut Pickers, text: &str) -> Vec<String> {
        let (search, ..) = pickers.long_parts().expect("a searched list");
        ui.set_field_text(search, text);
        assert_eq!(pickers.handle(ui, &UiEvent::Changed(search)), PickerOutcome::Consumed);
        ui.layout();
        pickers.long_parts().unwrap().2
    }

    #[test]
    fn five_thousand_rows_open_with_the_nodes_of_a_few_and_go_when_it_closes() {
        let (mut ui, mut pickers, trigger) = setup(many(5000), 4321);
        let closed = ui.live_nodes();
        let t0 = Instant::now();
        pickers.open(&mut ui, trigger);
        ui.layout();
        let opened = t0.elapsed();
        assert!(ui.live_nodes() - closed < 150, "{} nodes for the list", ui.live_nodes() - closed);
        let (_, list, _) = pickers.long_parts().unwrap();
        let row = line_node(&ui, list, "Maker 108: model 4321").expect("opens on the current value");
        let (view, row) = (ui.nodes[list].rect, ui.nodes[row].rect);
        assert!(row.y >= view.y - 0.5 && row.bottom() <= view.bottom() + 0.5, "{row:?} shows in {view:?}");
        let t0 = Instant::now();
        for text in ["m", "mo", "mod", "model 49", "model 4999"] {
            type_in(&mut ui, &mut pickers, text);
        }
        let typed = t0.elapsed() / 5;
        let t0 = Instant::now();
        let w = Pickers::fit_width(&many(5000), 100.0, 200.0);
        println!("5,000 rows: opened in {opened:?}, a letter {typed:?}, sizing the trigger {:?} ({w} px)", t0.elapsed());
        // A busy PC is slow now and then, a slow list each time: a new one is tried before it counts.
        let again = (0..4).map(|_| {
            let (mut ui, mut pickers, trigger) = setup(many(5000), 4321);
            let t0 = Instant::now();
            pickers.open(&mut ui, trigger);
            ui.layout();
            t0.elapsed()
        });
        let in_time = std::iter::once(opened).chain(again).any(|t| t < Duration::from_millis(120));
        assert!(in_time && typed < Duration::from_millis(60), "opened in {opened:?}, a letter {typed:?}");
        pickers.close(&mut ui);
        assert_eq!(ui.live_nodes(), closed, "the list's nodes went back to the pool");
    }

    #[test]
    fn a_long_list_is_searched_by_words_and_keeps_its_size() {
        let (mut ui, mut pickers, trigger) = setup(many(487), 0);
        pickers.open(&mut ui, trigger);
        ui.layout();
        let (search, list, all) = pickers.long_parts().unwrap();
        assert_eq!((all.len(), all[0].as_str()), (487 + 13, "MAKER 00"), "a header for each section");
        assert_eq!(ui.focused, Some(search));
        let size = |ui: &Ui, pickers: &Pickers| (ui.nodes[pickers.open_overlay().unwrap()].rect.w, ui.nodes[pickers.open_overlay().unwrap()].rect.h);
        let before = size(&ui, &pickers);
        assert_eq!(type_in(&mut ui, &mut pickers, "0044 maker"), ["MAKER 01", "Maker 01: model 0044"], "every word, in any order");
        assert_eq!(size(&ui, &pickers), before);
        assert!(type_in(&mut ui, &mut pickers, "nothing like it").is_empty());
        assert_eq!(size(&ui, &pickers), before, "nor does it shrink when nothing matches");
        assert!(!ui.nodes[list].visible);
        assert_eq!(pickers.handle(&mut ui, &UiEvent::Submit(search)), PickerOutcome::Consumed, "Enter has nothing to pick");
        assert!(pickers.open_trigger().is_some());
        type_in(&mut ui, &mut pickers, "0044");
        assert_eq!(pickers.handle(&mut ui, &UiEvent::Submit(search)), PickerOutcome::Changed(trigger));
        assert_eq!((pickers.selected(trigger), ui.focused), (44, Some(trigger)));
        assert!(pickers.open_trigger().is_none());
    }

    #[test]
    fn arrows_step_over_headers_and_stop_at_the_ends() {
        let (mut ui, mut pickers, trigger) = setup(many(100), 39);
        pickers.open(&mut ui, trigger);
        ui.layout();
        let at = |pickers: &Pickers| pickers.open.as_ref().unwrap().long.as_ref().unwrap().at.unwrap();
        assert_eq!(at(&pickers), 40, "row 39 under one header");
        assert!(pickers.key(&mut ui, Key::Down));
        assert_eq!(at(&pickers), 42, "over the next section's header");
        assert!(pickers.key(&mut ui, Key::Up));
        for _ in 0..12 {
            assert!(pickers.key(&mut ui, Key::PageUp));
        }
        ui.layout();
        assert_eq!(at(&pickers), 1);
        let (_, list, _) = pickers.long_parts().unwrap();
        assert!(matches!(ui.nodes[list].kind, Kind::List { scroll, .. } if scroll == 0.0), "with its header in view");
        for _ in 0..30 {
            assert!(pickers.key(&mut ui, Key::PageDown));
        }
        ui.layout();
        assert_eq!(at(&pickers), 102, "the last row, and no further");
        assert!(line_node(&ui, list, "Maker 02: model 0099").is_some());
        let Kind::List { scroll, content, .. } = ui.nodes[list].kind else { unreachable!() };
        assert!((scroll + LIST_MAX_H - content).abs() < 1.0, "scrolled to the end: {scroll} of {content}");
        assert!(!pickers.key(&mut ui, Key::Enter) && !pickers.key(&mut ui, Key::Space), "the search field's own");
    }

    #[test]
    fn a_click_picks_a_row_a_header_does_nothing_and_stray_text_is_searched() {
        let (mut ui, mut pickers, trigger) = setup(many(100), 0);
        pickers.open(&mut ui, trigger);
        ui.layout();
        let (search, list, _) = pickers.long_parts().unwrap();
        let click = |ui: &mut Ui, pickers: &mut Pickers, r: Rect| {
            ui.mouse_down(r.x + 40.0, r.y + r.h / 2.0, false, false);
            let mut events = ui.take_events();
            events.extend(ui.mouse_up(r.x + 40.0, r.y + r.h / 2.0));
            events.iter().map(|ev| pickers.handle(ui, ev)).collect::<Vec<_>>()
        };
        let head = ui.nodes[ui.virtual_rows(list)[0].0].rect;
        click(&mut ui, &mut pickers, head);
        assert!(pickers.open_trigger().is_some(), "a header is no choice");
        assert_eq!(ui.focused, Some(search));
        ui.focus(Some(list), false);
        assert!(pickers.typed(&mut ui, "0007"));
        assert_eq!(pickers.long_parts().unwrap().2.len(), 2);
        ui.layout();
        let row = line_node(&ui, list, "Maker 00: model 0007").unwrap();
        let row = ui.nodes[row].rect;
        assert_eq!(click(&mut ui, &mut pickers, row).last(), Some(&PickerOutcome::Changed(trigger)));
        assert_eq!(pickers.selected(trigger), 7);
    }

    #[test]
    fn a_list_closes_when_any_overlay_opens_above_it() {
        let (mut ui, mut pickers, trigger) = setup(models(), 0);
        let mut other = Pickers::new(DARK);
        let parent = ui.row(ui.root, Style::new());
        let other_trigger = other.add(&mut ui, parent, models(), 0, Len::Px(120.0), "Filter");
        ui.layout();
        pickers.open(&mut ui, trigger);
        assert!(!pickers.close_if_covered(&mut ui), "on top: stays");
        // Another panel's list (or the palette, a menu, a dialog) opens above.
        other.open(&mut ui, other_trigger);
        assert!(pickers.close_if_covered(&mut ui));
        assert!(pickers.open_trigger().is_none());
        assert!(!other.close_if_covered(&mut ui), "the newest stays");
        let dialog = ui.overlay(Overlay::dialog(), Style::new().size(200.0, 100.0));
        ui.open(dialog);
        assert!(other.close_if_covered(&mut ui));
    }

    #[test]
    fn space_types_while_a_search_is_under_way_and_picks_otherwise() {
        let items = vec![PickItem::new("Claude Opus"), PickItem::new("Claude Sonnet"), PickItem::new("Claude Opus Fast")];
        let (mut ui, mut pickers, trigger) = setup(items, 0);
        pickers.open(&mut ui, trigger);
        let t0 = Instant::now();
        assert!(!pickers.key_at(&mut ui, Key::Space, t0), "nothing typed: Space is left to pick the focused row");
        assert!(pickers.typed_at(&mut ui, "claude", t0));
        assert!(pickers.key_at(&mut ui, Key::Space, t0 + Duration::from_millis(100)), "Space joins the search");
        assert!(pickers.typed_at(&mut ui, "s", t0 + Duration::from_millis(200)));
        assert_eq!(ui.focused, Some(pickers.open_rows()[1]), "\"claude s\" finds Sonnet");
        assert!(!pickers.key_at(&mut ui, Key::Space, t0 + Duration::from_secs(5)), "a stale search: Space picks");
    }

    #[test]
    fn set_items_and_forget() {
        let (mut ui, mut pickers, trigger) = setup(models(), 0);
        pickers.set_items(&mut ui, trigger, PickItem::plain(&["Low", "High"]), 1);
        assert_eq!(pickers.selected_label(trigger), Some("High"));
        pickers.open(&mut ui, trigger);
        pickers.forget(&mut ui, trigger);
        assert!(pickers.open_trigger().is_none());
        assert!(!pickers.is_trigger(trigger));
    }

    /// Whatever one part says it controls has to be in the tree a screen reader is given: it stops the program if not.
    fn controlled_parts_are_there(ui: &Ui) -> bool {
        let tree = hyperpane::access::tree_update(ui, 1.0, "Hearth");
        let mut said = tree.nodes.iter().flat_map(|(_, n)| n.controls()).peekable();
        assert!(said.peek().is_some(), "the open list is one");
        said.all(|id| tree.nodes.iter().any(|(at, _)| at == id))
    }

    #[test]
    fn a_list_with_nothing_to_show_does_not_stop_the_program_for_a_screen_reader() {
        let (mut ui, mut pickers, trigger) = setup(many(40), 0);
        pickers.open(&mut ui, trigger);
        ui.layout();
        assert!(controlled_parts_are_there(&ui));
        type_in(&mut ui, &mut pickers, "nothing like it");
        assert!(controlled_parts_are_there(&ui));
        type_in(&mut ui, &mut pickers, "");
        assert!(controlled_parts_are_there(&ui));
        // Another provider that has said nothing yet.
        pickers.show_items(&mut ui, 0, Vec::new(), 0);
        ui.layout();
        assert!(controlled_parts_are_there(&ui));
        let notice = pickers.open.as_ref().unwrap().long.as_ref().unwrap().notice;
        assert_eq!(ui.nodes[notice].text(), "Nothing listed yet.");
    }

    #[test]
    fn a_press_elsewhere_without_the_mouse_closes_the_list() {
        let (mut ui, mut pickers, trigger) = setup(many(40), 0);
        let elsewhere = ui.column(ui.root, Style::new());
        pickers.open(&mut ui, trigger);
        ui.layout();
        let search = pickers.open.as_ref().unwrap().long.as_ref().unwrap().search;
        assert_eq!(pickers.handle(&mut ui, &UiEvent::Clicked(search)), PickerOutcome::Ignored);
        assert_eq!(pickers.open_trigger(), Some(trigger), "a press in the list keeps it");
        assert_eq!(pickers.handle(&mut ui, &UiEvent::Clicked(elsewhere)), PickerOutcome::Ignored, "still a press for others");
        assert_eq!(pickers.open_trigger(), None);
    }

    #[test]
    fn a_name_is_never_cut_for_the_words_beside_it() {
        assert_eq!(beside(200.0, 90.0, 100.0), Some(Len::Auto));
        assert_eq!(beside(200.0, 90.0, 150.0), Some(Len::Px(110.0)));
        assert_eq!(beside(200.0, 180.0, 150.0), None);
    }
}
