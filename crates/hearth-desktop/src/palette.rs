//! The command palette (Ctrl+K): a dialog with a search field over the keymap's commands. It draws a
//! [`PaletteView`] and hands the chosen command back to the window, which runs it (`HearthApp::run_command`), so
//! the palette knows nothing of what commands do. Its widgets are made the first time it opens.

use crate::theme::{TEXT_UI, TEXT_SECONDARY};
use crate::palette_view::{PaletteRow, PaletteView, Step};
use crate::theme::{fonts, Palette};
use hearth_core::keymap::Command;
use hyperpane::widgets::{
    Align, Field, Id, Key, Label, Len, Mods, RowBind, RowMake, Style, Ui, UiEvent,
};
use std::cell::RefCell;
use std::rc::Rc;

const WIDTH: f32 = 560.0;
const HEIGHT: f32 = 400.0;
const ROW_H: f32 = 30.0;

/// What the palette made of a key or an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Not the palette's.
    Ignored,
    Handled,
    /// The palette closed itself; run this command.
    Run(Command),
}

struct Widgets {
    root: Id,
    search: Id,
    notice: Id,
    list: Id,
}

pub struct CommandPalette {
    palette: Palette,
    view: PaletteView,
    widgets: Option<Widgets>,
    /// The rows the list draws, shared with its row binder.
    rows: Rc<RefCell<Vec<PaletteRow>>>,
}

impl CommandPalette {
    pub fn new(palette: Palette) -> CommandPalette {
        CommandPalette { palette, view: PaletteView::default(), widgets: None, rows: Rc::new(RefCell::new(Vec::new())) }
    }

    pub fn is_open(&self, ui: &Ui) -> bool {
        self.widgets.as_ref().is_some_and(|w| ui.is_open(w.root))
    }

    /// Opens on every command, with the search field taking the keyboard.
    pub fn open(&mut self, ui: &mut Ui) {
        if self.is_open(ui) {
            return;
        }
        let root = self.ensure_widgets(ui);
        let Some(search) = self.widgets.as_ref().map(|w| w.search) else { return };
        ui.set_field_text(search, "");
        self.view.search("");
        self.render(ui);
        ui.open(root);
        ui.focus(Some(search), false);
    }

    pub fn close(&mut self, ui: &mut Ui) {
        if let Some(w) = &self.widgets {
            ui.close(w.root);
        }
    }

    /// Up, Down and Enter while open; they come before the search field sees them, which would move its caret.
    pub fn key(&mut self, ui: &mut Ui, key: Key, mods: Mods) -> Outcome {
        if !self.is_open(ui) || mods != Mods::NONE {
            return Outcome::Ignored;
        }
        match key {
            Key::Up => self.step(ui, Step::Up),
            Key::Down => self.step(ui, Step::Down),
            Key::Enter => self.run_chosen(ui),
            _ => Outcome::Ignored,
        }
    }

    /// Typed text that reached the window while the palette is open (the list had the keyboard after a click):
    /// it goes to the search, where the user meant it.
    pub fn typed(&mut self, ui: &mut Ui, text: &str) -> Outcome {
        let Some(search) = self.widgets.as_ref().filter(|w| ui.is_open(w.root)).map(|w| w.search) else {
            return Outcome::Ignored;
        };
        ui.focus(Some(search), false);
        ui.insert_text(text);
        self.search(ui);
        Outcome::Handled
    }

    /// Takes in an event if it is the palette's.
    pub fn handle(&mut self, ui: &mut Ui, ev: UiEvent) -> Outcome {
        let Some(w) = &self.widgets else { return Outcome::Ignored };
        let (root, search, list) = (w.root, w.search, w.list);
        match ev {
            // Esc, or a press outside: Hyperpane has closed it already.
            UiEvent::Closed(id) if id == root => Outcome::Handled,
            UiEvent::Changed(id) if id == search => {
                self.search(ui);
                Outcome::Handled
            }
            UiEvent::Changed(id) if id == list => {
                // A click chooses a row; Enter or a double click runs it.
                self.view.select(ui.virtual_selected(list));
                Outcome::Handled
            }
            UiEvent::Submit(id) if id == search || id == list => self.run_chosen(ui),
            _ => Outcome::Ignored,
        }
    }

    fn search(&mut self, ui: &mut Ui) {
        let Some(search) = self.widgets.as_ref().map(|w| w.search) else { return };
        let query = ui.field_text(search).to_string();
        self.view.search(&query);
        self.render(ui);
    }

    fn step(&mut self, ui: &mut Ui, step: Step) -> Outcome {
        self.view.step(step);
        if let Some(w) = &self.widgets {
            ui.select_row(w.list, self.view.selected());
        }
        Outcome::Handled
    }

    /// Closes first, so the command finds the window as it was (the focus back where it was before Ctrl+K).
    fn run_chosen(&mut self, ui: &mut Ui) -> Outcome {
        match self.view.chosen() {
            Some(command) => {
                self.close(ui);
                Outcome::Run(command)
            }
            None => Outcome::Handled,
        }
    }

    fn ensure_widgets(&mut self, ui: &mut Ui) -> Id {
        if let Some(w) = &self.widgets {
            return w.root;
        }
        let w = build(ui, &self.palette, self.rows.clone());
        let root = w.root;
        self.widgets = Some(w);
        root
    }

    fn render(&mut self, ui: &mut Ui) {
        let Some(w) = &self.widgets else { return };
        let notice = self.view.notice();
        ui.set_text(w.notice, notice.as_deref().unwrap_or(""));
        ui.set_visible(w.notice, notice.is_some());
        let rows = self.view.rows().to_vec();
        let count = rows.len();
        *self.rows.borrow_mut() = rows;
        ui.set_virtual_count(w.list, count);
        ui.refresh_virtual(w.list);
        ui.select_row(w.list, self.view.selected());
    }
}

fn build(ui: &mut Ui, p: &Palette, rows: Rc<RefCell<Vec<PaletteRow>>>) -> Widgets {
    let f = fonts();
    let mut overlay = crate::theme::modal_overlay();
    overlay.close_on_outside = true;
    let root = ui.overlay(overlay, Style::new().size(WIDTH, HEIGHT).fill(p.surface).border(1.0, p.line).radius(4.0));
    ui.set_name(root, "Command palette");

    let top = ui.row(
        root,
        Style::new().w(Len::Fill(1.0)).h(Len::Px(52.0)).pad(12.0, 10.0, 12.0, 10.0).cross(Align::Center),
    );
    let mut field = Field::new("", f.sans, TEXT_UI, p.ink).placeholder("Type a command", p.muted);
    // The field draws its own frame below; the accent ring would double it.
    field.focus_ring = false;
    let search = ui.field(
        top,
        field,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(32.0))
            .pad(10.0, 0.0, 10.0, 0.0)
            .radius(2.0)
            .fill(p.bg)
            .border(1.0, p.accent.alpha(140)),
    );
    ui.set_name(search, "Search commands");
    ui.column(root, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));

    let notice = ui.text(
        root,
        Label::new("", f.sans, TEXT_SECONDARY, p.muted),
        Style::new().w(Len::Fill(1.0)).pad(16.0, 14.0, 16.0, 14.0),
    );
    let list = ui.virtual_list(
        root,
        0,
        ROW_H,
        make_row(*p),
        bind_row(rows),
        Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).pad(0.0, 4.0, 0.0, 4.0),
    );
    ui.set_name(list, "Commands");
    ui.set_controls(search, list);

    ui.column(root, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));
    ui.text(
        root,
        Label::new("\u{2191}\u{2193} move \u{b7} Enter run \u{b7} Esc close", f.sans, TEXT_SECONDARY, p.muted),
        Style::new().w(Len::Fill(1.0)).h(Len::Px(28.0)).pad(14.0, 7.0, 14.0, 0.0),
    );
    ui.set_visible(notice, false);
    Widgets { root, search, notice, list }
}

/// A row: the command's label, then its key on the right.
fn make_row(p: Palette) -> RowMake {
    Rc::new(move |ui: &mut Ui, row: Id| {
        let f = fonts();
        let inner = ui.row(
            row,
            Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).pad(16.0, 0.0, 16.0, 0.0).gap(10.0).cross(Align::Center),
        );
        ui.text(inner, Label::new("", f.sans, TEXT_UI, p.body), Style::new().w(Len::Fill(1.0)));
        ui.text(inner, Label::new("", f.tab_med, TEXT_SECONDARY, p.muted), Style::new());
    })
}

fn bind_row(rows: Rc<RefCell<Vec<PaletteRow>>>) -> RowBind {
    Rc::new(move |ui: &mut Ui, row: Id, index: usize| {
        let rows = rows.borrow();
        let Some(command) = rows.get(index) else { return };
        let Some(&inner) = ui.nodes[row].children.first() else { return };
        let &[label, key] = ui.nodes[inner].children.as_slice() else { return };
        ui.set_text(label, command.label);
        ui.set_text(key, &command.key);
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{theme_for, DARK};

    fn palette() -> (Ui, CommandPalette) {
        (Ui::new(theme_for(&DARK)), CommandPalette::new(DARK))
    }

    fn widgets(palette: &CommandPalette) -> &Widgets {
        palette.widgets.as_ref().expect("built on first open")
    }

    fn type_query(ui: &mut Ui, palette: &mut CommandPalette, query: &str) {
        let search = widgets(palette).search;
        ui.set_field_text(search, query);
        assert_eq!(palette.handle(ui, UiEvent::Changed(search)), Outcome::Handled);
    }

    #[test]
    fn opening_lists_every_command_with_the_search_focused() {
        let (mut ui, mut palette) = palette();
        assert!(palette.widgets.is_none(), "nothing is built before it opens");
        palette.open(&mut ui);
        let w = widgets(&palette);
        assert!(palette.is_open(&ui));
        assert_eq!(ui.focused, Some(w.search));
        assert!(palette.rows.borrow().len() > 5);
        assert_eq!(ui.virtual_selected(w.list), Some(0));
        assert!(!ui.nodes[w.notice].visible);
    }

    #[test]
    fn typing_filters_and_enter_runs_the_chosen_command() {
        let (mut ui, mut palette) = palette();
        palette.open(&mut ui);
        type_query(&mut ui, &mut palette, "stop");
        assert_eq!(palette.rows.borrow()[0].command, Command::StopRun);
        assert_eq!(palette.key(&mut ui, Key::Enter, Mods::NONE), Outcome::Run(Command::StopRun));
        assert!(!palette.is_open(&ui), "it closes before the command runs");
        assert_eq!(palette.key(&mut ui, Key::Enter, Mods::NONE), Outcome::Ignored, "closed: not its key");
    }

    #[test]
    fn up_and_down_move_the_choice() {
        let (mut ui, mut palette) = palette();
        palette.open(&mut ui);
        type_query(&mut ui, &mut palette, "session");
        let list = widgets(&palette).list;
        assert_eq!(palette.key(&mut ui, Key::Down, Mods::NONE), Outcome::Handled);
        assert_eq!(ui.virtual_selected(list), Some(1));
        let second = palette.rows.borrow()[1].command;
        let search = widgets(&palette).search;
        assert_eq!(palette.handle(&mut ui, UiEvent::Submit(search)), Outcome::Run(second));
    }

    #[test]
    fn nothing_matching_says_so_and_enter_does_nothing() {
        let (mut ui, mut palette) = palette();
        palette.open(&mut ui);
        type_query(&mut ui, &mut palette, "zzz");
        let notice = widgets(&palette).notice;
        assert!(ui.nodes[notice].visible);
        assert!(ui.nodes[notice].text().contains("zzz"));
        assert_eq!(palette.key(&mut ui, Key::Enter, Mods::NONE), Outcome::Handled);
        assert!(palette.is_open(&ui));
    }

    #[test]
    fn esc_closes_it_and_it_opens_fresh() {
        let (mut ui, mut palette) = palette();
        palette.open(&mut ui);
        type_query(&mut ui, &mut palette, "stop");
        let root = widgets(&palette).root;
        // Esc: Hyperpane closes the overlay and says so.
        ui.close(root);
        assert_eq!(palette.handle(&mut ui, UiEvent::Closed(root)), Outcome::Handled);
        assert!(!palette.is_open(&ui));
        palette.open(&mut ui);
        assert_eq!(ui.field_text(widgets(&palette).search), "", "a new search each time");
        assert!(palette.rows.borrow().len() > 5);
    }

    #[test]
    fn a_click_chooses_and_stray_text_goes_to_the_search() {
        let (mut ui, mut palette) = palette();
        palette.open(&mut ui);
        let list = widgets(&palette).list;
        ui.select_row(list, Some(2));
        assert_eq!(palette.handle(&mut ui, UiEvent::Changed(list)), Outcome::Handled);
        assert_eq!(palette.view.selected(), Some(2));
        ui.focus(Some(list), false);
        assert_eq!(palette.typed(&mut ui, "hand"), Outcome::Handled);
        assert_eq!(ui.field_text(widgets(&palette).search), "hand");
        assert_eq!(palette.view.chosen(), Some(Command::Handoff));
    }

    #[test]
    fn other_events_and_keys_are_not_the_palettes() {
        let (mut ui, mut palette) = palette();
        let root = ui.root;
        assert_eq!(palette.handle(&mut ui, UiEvent::Clicked(root)), Outcome::Ignored, "nothing built yet");
        assert_eq!(palette.key(&mut ui, Key::Down, Mods::NONE), Outcome::Ignored);
        assert_eq!(palette.typed(&mut ui, "d"), Outcome::Ignored);
        palette.open(&mut ui);
        assert_eq!(palette.handle(&mut ui, UiEvent::Clicked(root)), Outcome::Ignored);
        assert_eq!(palette.key(&mut ui, Key::Down, Mods::CTRL), Outcome::Ignored);
    }
}
