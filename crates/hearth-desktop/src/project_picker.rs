//! Which projects Hearth's lists show. On a first start it fills the window under the title bar, with everything
//! already on; later the same list opens as a dialog, from Settings and from the sidebar. It is only a filter: it hands
//! the names to hide back to the window, which saves them, and no transcript is ever touched.

use crate::theme::{btn, fonts, ghost_btn, Palette, RADII, TEXT_DISPLAY, TEXT_SECONDARY, TEXT_UI};
use crate::ui::draw_tick_box;
use chrono::{DateTime, Duration, Utc};
use hearth_core::model::format_ago;
use hyperpane::canvas::{Canvas, Rect};
use hyperpane::widgets::{Align, Button, Ellipsis, Field, Id, Key, Label, Len, Mods, Style, Ui, UiEvent};
use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;

const WIDTH: f32 = 600.0;
const DIALOG_PAD: f32 = 22.0;
const ROW_H: f32 = 34.0;
/// Rows on screen before the list scrolls.
const ROWS_SHOWN: usize = 8;
/// More projects than this get the search and the buttons that tick many at once.
const FEW: usize = 8;
const LIST_PAD: f32 = 5.0;
/// "Active this month".
const RECENT_DAYS: i64 = 30;

/// One project in the list.
#[derive(Debug, Clone, PartialEq)]
pub struct Project {
    pub name: String,
    pub sessions: usize,
    pub last: Option<DateTime<Utc>>,
    /// A temp or scratch folder, listed behind the "Other folders" line.
    pub other: bool,
}

/// Where Hearth looks for sessions, for someone who has none yet.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub tool: &'static str,
    pub folder: String,
    pub installed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// The first start: the whole window, no way out but opening Hearth.
    First,
    /// Opened later: a dialog; Esc leaves everything as it was.
    Edit,
    /// Which projects a phone shows. `adding`: the code to scan comes next.
    Phone { adding: bool },
    /// Which projects are private.
    Private,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// Not the picker's.
    Ignored,
    Handled,
    /// Closed: hide these projects (lowercase names) and show every other.
    Done(Vec<String>),
    /// Closed: a phone shows every project but these (lowercase names).
    Phone { off: Vec<String>, adding: bool },
    /// Closed: every project is private but these (lowercase names).
    Private { off: Vec<String> },
    /// Closed on a first start with nothing to list: begin a session.
    StartSession,
    /// Look for sessions once more.
    LookAgain,
}

struct Row {
    button: Id,
    name: Id,
    project: usize,
    on: Rc<Cell<bool>>,
}

struct Widgets {
    /// The dialog, or the first start's column in the window.
    root: Id,
    /// What a redraw fills again.
    body: Id,
    search: Option<Id>,
    summary: Option<Id>,
    list: Option<Id>,
    rows: Vec<Row>,
    fold: Option<Id>,
    all: Option<Id>,
    none: Option<Id>,
    recent: Option<Id>,
    go: Option<Id>,
    cancel: Option<Id>,
    again: Option<Id>,
    start: Option<Id>,
}

pub struct ProjectPicker {
    palette: Palette,
    mode: Mode,
    projects: Vec<Project>,
    places: Vec<Place>,
    /// The first scan has not answered yet.
    looking: bool,
    hidden: HashSet<String>,
    query: String,
    show_other: bool,
    widgets: Option<Widgets>,
}

pub fn plural(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

impl ProjectPicker {
    pub fn new(palette: Palette) -> ProjectPicker {
        ProjectPicker {
            palette,
            mode: Mode::Edit,
            projects: Vec::new(),
            places: Vec::new(),
            looking: false,
            hidden: HashSet::new(),
            query: String::new(),
            show_other: false,
            widgets: None,
        }
    }

    pub fn is_open(&self, ui: &Ui) -> bool {
        self.widgets.as_ref().is_some_and(|w| match self.mode {
            Mode::First => ui.nodes[w.root].visible,
            Mode::Edit | Mode::Phone { .. } | Mode::Private => ui.is_open(w.root),
        })
    }

    /// Whether the first start's screen is up.
    pub fn is_first(&self, ui: &Ui) -> bool {
        self.mode == Mode::First && self.is_open(ui)
    }

    /// The first start: fills `host`, the window under its title bar.
    pub fn open_first(&mut self, ui: &mut Ui, host: Id, places: Vec<Place>) {
        self.mode = Mode::First;
        self.places = places;
        self.looking = true;
        let p = self.palette;
        let root = ui.column(
            host,
            Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).fill(p.bg).main(Align::Center).cross(Align::Center),
        );
        ui.set_name(root, "Choose your projects");
        let body = ui.column(root, Style::new().w(Len::Px(WIDTH)).gap(14.0));
        self.widgets = Some(Widgets::empty(root, body));
        self.render(ui);
        self.focus_first(ui);
    }

    /// The dialog, with what is hidden now unticked.
    pub fn open_edit(&mut self, ui: &mut Ui, projects: Vec<Project>, hidden: &HashSet<String>) {
        self.open_dialog(ui, Mode::Edit, projects, hidden);
    }

    /// The same list for a phone. `off`: the projects without a tick, in lowercase.
    pub fn open_phone(&mut self, ui: &mut Ui, projects: Vec<Project>, off: &HashSet<String>, adding: bool) {
        self.open_dialog(ui, Mode::Phone { adding }, projects, off);
    }

    /// The same list for the private marks. `off`: the projects without one, in lowercase.
    pub fn open_private(&mut self, ui: &mut Ui, projects: Vec<Project>, off: &HashSet<String>) {
        self.open_dialog(ui, Mode::Private, projects, off);
    }

    fn open_dialog(&mut self, ui: &mut Ui, mode: Mode, projects: Vec<Project>, hidden: &HashSet<String>) {
        if self.is_open(ui) {
            return;
        }
        let p = self.palette;
        let root = match &self.widgets {
            Some(w) if self.mode != Mode::First => w.root,
            _ => {
                let root = ui.overlay(
                    crate::theme::modal_overlay(),
                    Style::new().w(Len::Px(WIDTH + 2.0 * DIALOG_PAD)).pad_all(DIALOG_PAD).fill(p.surface).border(1.0, p.line).radius(RADII.card),
                );
                let body = ui.column(root, Style::new().w(Len::Fill(1.0)).gap(14.0));
                self.widgets = Some(Widgets::empty(root, body));
                root
            }
        };
        self.mode = mode;
        ui.set_name(root, self.title());
        self.looking = false;
        self.query.clear();
        self.projects = projects;
        self.hidden = hidden.clone();
        // A hidden folder is not left behind a closed line.
        self.show_other = self.projects.iter().any(|q| q.other && self.is_hidden(&q.name) == (mode == Mode::Edit));
        self.render(ui);
        ui.open(root);
        self.focus_first(ui);
    }

    /// New counts while the first start's screen is up; what was unticked stays so.
    pub fn found(&mut self, ui: &mut Ui, projects: Vec<Project>) {
        if !self.is_first(ui) || (!self.looking && self.projects == projects) {
            return;
        }
        let at = self.focused_name(ui);
        let was_empty = self.projects.is_empty();
        self.looking = false;
        self.projects = projects;
        self.render(ui);
        match at {
            Some(name) if !was_empty => self.focus_name(ui, &name),
            _ => self.focus_first(ui),
        }
    }

    pub fn close(&mut self, ui: &mut Ui) {
        let Some(w) = &self.widgets else { return };
        match self.mode {
            Mode::First => ui.set_visible(w.root, false),
            Mode::Edit | Mode::Phone { .. } | Mode::Private => ui.close(w.root),
        }
    }

    fn is_hidden(&self, name: &str) -> bool {
        self.hidden.contains(&name.to_lowercase())
    }

    fn title(&self) -> &'static str {
        match self.mode {
            Mode::First => "Your projects are already here",
            Mode::Edit => "Choose your projects",
            Mode::Phone { .. } => "What should your phone show?",
            Mode::Private => "Which projects are private?",
        }
    }

    fn done(&mut self, ui: &mut Ui) -> Outcome {
        // A phone that shows nothing is no use to anyone.
        if self.mode == (Mode::Phone { adding: true }) && self.projects.iter().all(|q| self.is_hidden(&q.name)) {
            if let Some(id) = self.widgets.as_ref().and_then(|w| w.summary) {
                ui.set_text(id, "Tick at least one project for the phone to show.");
                ui.set_color(id, self.palette.amber);
            }
            return Outcome::Handled;
        }
        self.close(ui);
        let mut hidden: Vec<String> = self.hidden.iter().cloned().collect();
        hidden.sort_unstable();
        match self.mode {
            Mode::Phone { adding } => Outcome::Phone { off: hidden, adding },
            Mode::Private => Outcome::Private { off: hidden },
            _ => Outcome::Done(hidden),
        }
    }

    /// Arrows move between the rows; Enter opens Hearth from the search or a row, where it would otherwise untick.
    pub fn key(&mut self, ui: &mut Ui, key: Key, mods: Mods) -> Outcome {
        if !self.is_open(ui) || mods != Mods::NONE {
            return Outcome::Ignored;
        }
        let Some(w) = &self.widgets else { return Outcome::Ignored };
        let on_row = ui.focused.and_then(|f| w.rows.iter().position(|r| r.button == f));
        let on_fold = ui.focused.is_some() && ui.focused == w.fold;
        let in_search = ui.focused.is_some() && ui.focused == w.search;
        match key {
            Key::Enter if on_row.is_some() || in_search || ui.focused.is_none() => {
                if self.projects.is_empty() {
                    return Outcome::Handled;
                }
                self.done(ui)
            }
            Key::Up | Key::Down if on_row.is_some() || on_fold || in_search => {
                let mut stops: Vec<Id> = w.rows.iter().map(|r| r.button).collect();
                if let Some(fold) = w.fold {
                    // The line sits after the projects and before the folders it opens.
                    let at = w.rows.iter().position(|r| self.projects[r.project].other).unwrap_or(stops.len());
                    stops.insert(at, fold);
                }
                let at = ui.focused.and_then(|f| stops.iter().position(|&s| s == f));
                let to = match (key, at) {
                    (Key::Down, None) => Some(0),
                    (Key::Down, Some(i)) => Some(i + 1),
                    (_, Some(i)) if i > 0 => Some(i - 1),
                    (_, Some(_)) => {
                        if let Some(s) = w.search {
                            ui.focus(Some(s), true);
                        }
                        None
                    }
                    _ => None,
                };
                if let Some(&id) = to.and_then(|i| stops.get(i)) {
                    ui.focus(Some(id), true);
                    ui.scroll_into_view(id);
                }
                Outcome::Handled
            }
            _ => Outcome::Ignored,
        }
    }

    /// Typed text that no field took goes to the search.
    pub fn typed(&mut self, ui: &mut Ui, text: &str) -> Outcome {
        if !self.is_open(ui) {
            return Outcome::Ignored;
        }
        if let Some(search) = self.widgets.as_ref().and_then(|w| w.search) {
            ui.focus(Some(search), false);
            ui.insert_text(text);
            self.search(ui);
        }
        Outcome::Handled
    }

    pub fn handle(&mut self, ui: &mut Ui, ev: UiEvent) -> Outcome {
        let Some(w) = &self.widgets else { return Outcome::Ignored };
        match ev {
            UiEvent::Closed(id) if id == w.root => Outcome::Handled,
            UiEvent::Changed(id) if Some(id) == w.search => {
                self.search(ui);
                Outcome::Handled
            }
            UiEvent::Clicked(id) => {
                let id = Some(id);
                if let Some(i) = w.rows.iter().position(|r| Some(r.button) == id) {
                    self.toggle(ui, i);
                } else if id == w.fold {
                    self.show_other = !self.show_other;
                    self.render(ui);
                    let fold = self.widgets.as_ref().and_then(|w| w.fold);
                    ui.focus(fold, false);
                } else if id == w.all {
                    self.tick_shown(ui, |_| true);
                } else if id == w.none {
                    self.tick_shown(ui, |_| false);
                } else if id == w.recent {
                    let since = Utc::now() - Duration::days(RECENT_DAYS);
                    self.tick_shown(ui, move |q| q.last.is_some_and(|t| t >= since));
                } else if id == w.go {
                    return self.done(ui);
                } else if id == w.cancel {
                    self.close(ui);
                } else if id == w.again {
                    self.looking = true;
                    self.render(ui);
                    return Outcome::LookAgain;
                } else if id == w.start {
                    self.close(ui);
                    return Outcome::StartSession;
                } else {
                    return Outcome::Ignored;
                }
                Outcome::Handled
            }
            _ => Outcome::Ignored,
        }
    }

    fn toggle(&mut self, ui: &mut Ui, row: usize) {
        let Some(name) = self.widgets.as_ref().and_then(|w| w.rows.get(row)).map(|r| self.projects[r.project].name.to_lowercase()) else { return };
        if !self.hidden.remove(&name) {
            self.hidden.insert(name);
        }
        self.sync_ticks(ui);
    }

    /// Ticks or unticks the projects the search leaves, by `on`.
    fn tick_shown(&mut self, ui: &mut Ui, on: impl Fn(&Project) -> bool) {
        for i in self.matching() {
            let q = &self.projects[i];
            let (name, on) = (q.name.to_lowercase(), on(q));
            if on {
                self.hidden.remove(&name);
            } else {
                self.hidden.insert(name);
            }
        }
        self.sync_ticks(ui);
    }

    fn matching(&self) -> Vec<usize> {
        let query = self.query.trim().to_lowercase();
        (0..self.projects.len()).filter(|&i| self.projects[i].name.to_lowercase().contains(&query)).collect()
    }

    fn search(&mut self, ui: &mut Ui) {
        let Some((search, list)) = self.widgets.as_ref().and_then(|w| Some((w.search?, w.list?))) else { return };
        self.query = ui.field_text(search).to_string();
        self.fill_list(ui, list);
    }

    /// The projects first, then the folders behind the "Other folders" line. A search looks through both.
    fn fill_list(&mut self, ui: &mut Ui, list: Id) {
        let p = self.palette;
        ui.clear(list);
        let shown = self.matching();
        let searching = !self.query.trim().is_empty();
        let (others, main): (Vec<usize>, Vec<usize>) = shown.into_iter().partition(|&i| self.projects[i].other);
        // The list clips at its content's edge: the padding is in here, so a row's focus ring shows whole.
        let list = ui.column(list, Style::new().w(Len::Fill(1.0)).pad_all(LIST_PAD));
        let mut rows: Vec<Row> = main.iter().map(|&i| self.row(ui, list, i)).collect();
        let mut fold = None;
        if !others.is_empty() {
            if !searching {
                if !main.is_empty() {
                    let line = ui.column(list, Style::new().w(Len::Fill(1.0)).pad(10.0, 5.0, 10.0, 5.0));
                    ui.column(line, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));
                }
                fold = Some(self.fold_line(ui, list, &others));
            }
            if searching || self.show_other {
                rows.extend(others.iter().map(|&i| self.row(ui, list, i)));
            }
        }
        if rows.is_empty() && fold.is_none() {
            ui.text(list, Label::new("No project has that name.", fonts().sans, TEXT_UI, p.muted), Style::new().pad(10.0, 9.0, 10.0, 9.0));
        }
        if let Some(w) = self.widgets.as_mut() {
            w.rows = rows;
            w.fold = fold;
        }
    }

    fn fold_line(&self, ui: &mut Ui, list: Id, others: &[usize]) -> Id {
        let p = self.palette;
        let sessions = others.iter().map(|&i| self.projects[i].sessions).sum();
        let label = format!("Other folders: {} in temp and scratch folders", plural(sessions, "session"));
        let row = ui.button(list, row_button(&p), Style::new().w(Len::Fill(1.0)).h(Len::Px(ROW_H)).pad(10.0, 0.0, 10.0, 0.0).radius(7.0));
        ui.set_name(row, &format!("{}, {}", label, if self.show_other { "open" } else { "closed" }));
        let inner = ui.row(row, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).gap(10.0).cross(Align::Center));
        let arrow = if self.show_other { "\u{25be}" } else { "\u{25b8}" };
        ui.text(inner, Label::new(arrow, fonts().sans, TEXT_SECONDARY, p.muted).align(Align::Center), Style::new().w(Len::Px(16.0)));
        ui.text(inner, Label::new(&label, fonts().sans, TEXT_UI, p.muted).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
        row
    }

    fn row(&self, ui: &mut Ui, list: Id, project: usize) -> Row {
        let (p, f) = (self.palette, fonts());
        let q = &self.projects[project];
        let on = Rc::new(Cell::new(!self.is_hidden(&q.name)));
        let button = ui.button(list, row_button(&p), Style::new().w(Len::Fill(1.0)).h(Len::Px(ROW_H)).pad(10.0, 0.0, 10.0, 0.0).radius(7.0));
        let inner = ui.row(button, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).gap(10.0).cross(Align::Center));
        let ticked = on.clone();
        ui.custom(inner, Rc::new(move |c: &mut dyn Canvas, r: Rect| draw_tick_box(c, r, ticked.get(), &p)), Style::new().size(16.0, 16.0));
        let ink = if on.get() { p.ink } else { p.muted };
        let name = ui.text(inner, Label::new(&q.name, f.sans_med, TEXT_UI, ink).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
        let quiet = |t: &str| Label::new(t, f.tab, TEXT_SECONDARY, p.muted).align(Align::End);
        ui.text(inner, quiet(&plural(q.sessions, "session")), Style::new().w(Len::Px(104.0)));
        ui.text(inner, quiet(&format_ago(q.last, Utc::now())), Style::new().w(Len::Px(82.0)));
        ui.set_name(button, &row_name(q, on.get()));
        Row { button, name, project, on }
    }

    /// Repaints the ticks and the summary in place: the list keeps its scroll and its focus.
    fn sync_ticks(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let summary = self.summary();
        let Some(w) = &self.widgets else { return };
        for r in &w.rows {
            let q = &self.projects[r.project];
            let on = !self.is_hidden(&q.name);
            if r.on.replace(on) != on {
                ui.set_color(r.name, if on { p.ink } else { p.muted });
                ui.set_name(r.button, &row_name(q, on));
            }
        }
        if let Some(id) = w.summary {
            ui.set_text(id, &summary);
            ui.set_color(id, p.body);
        }
        ui.damage_all();
    }

    fn summary(&self) -> String {
        let on = self.projects.iter().filter(|q| !self.is_hidden(&q.name)).count();
        if self.mode == Mode::Private {
            return format!("{on} of {} ticked. No phone shows these, and no free model is given work there.", self.projects.len());
        }
        if let Mode::Phone { .. } = self.mode {
            return format!("{on} of {} ticked. The phone reads their sessions and can change nothing.", self.projects.len());
        }
        let projects: Vec<&Project> = self.projects.iter().filter(|q| !q.other).collect();
        let sessions = self.projects.iter().map(|q| q.sessions).sum();
        let found = format!("Hearth found {} in {}.", plural(sessions, "session"), plural(projects.len(), "project"));
        let off = projects.iter().filter(|q| self.is_hidden(&q.name)).count();
        match off {
            0 => format!("{found} Untick any you don't want in your lists."),
            _ => format!("{found} {} on.", match projects.len() - off { 1 => "1 is".to_string(), n => format!("{n} are") }),
        }
    }

    fn render(&mut self, ui: &mut Ui) {
        let Some(body) = self.widgets.as_ref().map(|w| w.body) else { return };
        ui.clear(body);
        if let Some(w) = self.widgets.as_mut() {
            *w = Widgets::empty(w.root, body);
        }
        if self.projects.is_empty() {
            self.render_none(ui, body);
        } else {
            self.render_projects(ui, body);
        }
        ui.damage_all();
    }

    fn heading(&self, ui: &mut Ui, body: Id, title: &str, text: &str) -> Id {
        let (p, f) = (self.palette, fonts());
        let head = ui.column(body, Style::new().w(Len::Fill(1.0)).gap(5.0));
        ui.text(head, Label::new(title, f.sans_semi, TEXT_DISPLAY, p.ink), Style::new());
        ui.text(head, Label::new(text, f.sans, TEXT_UI, p.body).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)))
    }

    /// The last line: what to know on the left, the buttons on the right.
    fn footer(&self, ui: &mut Ui, body: Id, lines: [&str; 2]) -> Id {
        let (p, f) = (self.palette, fonts());
        let row = ui.row(body, Style::new().w(Len::Fill(1.0)).gap(8.0).cross(Align::Center));
        let col = ui.column(row, Style::new().w(Len::Fill(1.0)).gap(2.0));
        for line in lines {
            ui.text(col, Label::new(line, f.sans, TEXT_UI, p.muted).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
        }
        row
    }

    fn render_projects(&mut self, ui: &mut Ui, body: Id) {
        let (p, f) = (self.palette, fonts());
        let summary = self.heading(ui, body, self.title(), &self.summary());
        let mut tools = [None; 4];
        if self.projects.len() > FEW {
            let row = ui.row(body, Style::new().w(Len::Fill(1.0)).gap(8.0).cross(Align::Center));
            let main = self.projects.iter().filter(|q| !q.other).count();
            let hint = format!("Search {}{}", plural(main, "project"), if main < self.projects.len() { " and other folders" } else { "" });
            let search = ui.field(
                row,
                Field::new("", f.sans, TEXT_UI, p.ink).placeholder(&hint, p.muted),
                Style::new().w(Len::Fill(1.0)).h(Len::Px(28.0)).pad(10.0, 0.0, 10.0, 0.0).radius(RADII.control).fill(p.bg).border(1.0, p.line),
            );
            ui.set_name(search, "Search projects");
            ui.set_field_text(search, &self.query);
            let small = Style::new().h(Len::Px(28.0)).pad(11.0, 0.0, 11.0, 0.0).radius(RADII.control);
            let all = ui.button(row, ghost_btn("All", f.sans_med, TEXT_UI, p.body, &p), small.clone());
            ui.set_name(all, "Tick all");
            let none = ui.button(row, ghost_btn("None", f.sans_med, TEXT_UI, p.body, &p), small);
            ui.set_name(none, "Untick all");
            let recent = plain_button(ui, row, "Active this month", &p);
            ui.set_name(recent, "Tick only those active this month");
            tools = [Some(search), Some(all), Some(none), Some(recent)];
        }
        let others = self.projects.iter().filter(|q| q.other).count();
        let main = self.projects.len() - others;
        let open_others = if self.show_other { others } else { 0 };
        let tall = (main + open_others).min(ROWS_SHOWN) as f32 * ROW_H
            + if others > 0 && main < ROWS_SHOWN { ROW_H + 11.0 } else { 0.0 }
            + 2.0 * LIST_PAD;
        let list = ui.list(
            body,
            Style::new().w(Len::Fill(1.0)).h(Len::Px(tall)).radius(10.0).fill(if self.mode == Mode::First { p.surface } else { p.bg }).border(1.0, p.line),
        );
        ui.set_name(list, "Projects");
        let lines = match self.mode {
            Mode::First => ["You can change this later in Settings.", "Nothing is moved or deleted."],
            Mode::Edit => ["Unticked projects stay out of your lists.", "Nothing is moved or deleted."],
            Mode::Phone { .. } => ["You can change this later in Settings.", "Private projects are never shown."],
            Mode::Private => ["Your own plans still work there.", "Free models may work in unticked ones."],
        };
        let foot = self.footer(ui, body, lines);
        let (cancel, go) = match self.mode {
            Mode::First => (None, primary_button(ui, foot, "Open Hearth", &p)),
            Mode::Phone { adding: true } => (Some(plain_button(ui, foot, "Cancel", &p)), primary_button(ui, foot, "Show the Code", &p)),
            _ => (Some(plain_button(ui, foot, "Cancel", &p)), primary_button(ui, foot, "Done", &p)),
        };
        if let Some(w) = self.widgets.as_mut() {
            [w.search, w.all, w.none, w.recent] = tools;
            w.summary = Some(summary);
            w.list = Some(list);
            w.cancel = cancel;
            w.go = Some(go);
        }
        self.fill_list(ui, list);
    }

    fn render_none(&mut self, ui: &mut Ui, body: Id) {
        let (p, f) = (self.palette, fonts());
        if self.looking {
            self.heading(ui, body, "Looking for your sessions", "Hearth reads what the AI tools on this PC have already saved.");
            return;
        }
        self.heading(ui, body, "No sessions yet", "Hearth shows the work of the AI tools on this PC. It looked here:");
        let frame = ui.column(body, Style::new().w(Len::Fill(1.0)).pad_all(LIST_PAD).radius(10.0).fill(p.surface).border(1.0, p.line));
        for place in &self.places {
            let row = ui.row(frame, Style::new().w(Len::Fill(1.0)).h(Len::Px(ROW_H)).pad(10.0, 0.0, 10.0, 0.0).gap(10.0).cross(Align::Center));
            ui.text(row, Label::new(place.tool, f.sans_med, TEXT_UI, p.ink), Style::new().w(Len::Fill(1.0)));
            ui.text(row, Label::new(&place.folder, f.tab, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::Middle), Style::new());
            let (text, ink) = if place.installed { ("no sessions yet", p.body) } else { ("not installed", p.muted) };
            ui.text(row, Label::new(text, f.sans, TEXT_SECONDARY, ink), Style::new().pad(7.0, 2.0, 7.0, 2.0).radius(RADII.badge).fill(p.surface_alt));
        }
        let foot = self.footer(ui, body, ["Work you start in any of them", "appears here by itself."]);
        let again = plain_button(ui, foot, "Look again", &p);
        let start = primary_button(ui, foot, "Start a session", &p);
        if let Some(w) = self.widgets.as_mut() {
            w.again = Some(again);
            w.start = Some(start);
        }
    }

    fn focus_first(&self, ui: &mut Ui) {
        let Some(w) = &self.widgets else { return };
        let id = w.rows.first().map(|r| r.button).or(w.start).or(w.go);
        // Marked as the keyboard's place only for someone who uses the keyboard.
        let keys = ui.focus_visible;
        ui.focus(id, keys);
    }

    fn focused_name(&self, ui: &Ui) -> Option<String> {
        let w = self.widgets.as_ref()?;
        let row = w.rows.iter().find(|r| Some(r.button) == ui.focused)?;
        self.projects.get(row.project).map(|q| q.name.clone())
    }

    fn focus_name(&self, ui: &mut Ui, name: &str) {
        let Some(w) = &self.widgets else { return };
        match w.rows.iter().find(|r| self.projects[r.project].name == name) {
            Some(r) => {
                let keys = ui.focus_visible;
                ui.focus(Some(r.button), keys);
            }
            None => self.focus_first(ui),
        }
    }
}

impl Widgets {
    fn empty(root: Id, body: Id) -> Widgets {
        Widgets {
            root,
            body,
            search: None,
            summary: None,
            list: None,
            rows: Vec::new(),
            fold: None,
            all: None,
            none: None,
            recent: None,
            go: None,
            cancel: None,
            again: None,
            start: None,
        }
    }
}

/// What a screen reader says for a row.
fn row_name(q: &Project, on: bool) -> String {
    format!("{}, {}, {}, {}", q.name, plural(q.sessions, "session"), format_ago(q.last, Utc::now()), if on { "shown" } else { "hidden" })
}

/// A row is a button, so Tab, Space and screen readers reach it; its content is drawn inside.
fn row_button(p: &Palette) -> Button {
    ghost_btn("", fonts().sans, TEXT_UI, p.ink, p)
}

pub(crate) fn plain_button(ui: &mut Ui, parent: Id, text: &str, p: &Palette) -> Id {
    ui.button(
        parent,
        btn(text, fonts().sans_med, TEXT_UI, p.ink, p.surface_hover),
        Style::new().h(Len::Px(28.0)).pad(12.0, 0.0, 12.0, 0.0).radius(RADII.control).fill(p.surface_alt).border(1.0, p.line),
    )
}

pub(crate) fn primary_button(ui: &mut Ui, parent: Id, text: &str, p: &Palette) -> Id {
    ui.button(
        parent,
        btn(text, fonts().sans_semi, TEXT_UI, p.on_accent, p.accent_hover),
        Style::new().h(Len::Px(28.0)).pad(14.0, 0.0, 14.0, 0.0).radius(RADII.control).fill(p.accent),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{theme_for, DARK};

    fn project(name: &str, sessions: usize, days: i64, other: bool) -> Project {
        Project { name: name.into(), sessions, last: Some(Utc::now() - Duration::days(days)), other }
    }

    fn few() -> Vec<Project> {
        vec![project("Orchard", 142, 0, false), project("lantern-api", 1, 2, false), project("scratch", 9, 3, true)]
    }

    #[test]
    fn five_hundred_projects_open_and_search_quickly_and_scroll_to_the_end() {
        let (mut ui, mut picker) = (Ui::new(theme_for(&DARK)), ProjectPicker::new(DARK));
        ui.size = (1420.0, 860.0);
        let all = (0..500).map(|i| project(&format!("project-{i:03}"), i + 1, i as i64, false)).collect();
        let t0 = std::time::Instant::now();
        picker.open_edit(&mut ui, all, &HashSet::new());
        ui.layout();
        let opened = t0.elapsed();
        let list = picker.widgets.as_ref().unwrap().list.unwrap();
        let r = ui.nodes[list].rect;
        assert!(r.bottom() <= 860.0, "the dialog fits the window");
        for _ in 0..2000 {
            ui.wheel(r.x + 50.0, r.y + 50.0, -10.0);
        }
        ui.layout();
        let last = ui.nodes[*ui.nodes[list].children.last().unwrap()].rect;
        assert!(last.bottom() <= r.bottom() + 1.0, "{last:?} in {r:?}");
        let t0 = std::time::Instant::now();
        assert_eq!(picker.typed(&mut ui, "49"), Outcome::Handled);
        ui.layout();
        println!("500 projects: opened in {opened:?}, searched in {:?}", t0.elapsed());
        assert_eq!(picker.matching().len(), 15, "049, 149, 249, 349, 449 and 490 to 499");
        // About 0.55 s and 0.03 s in a test build on its own; the slack is for a busy PC, so this catches only real trouble.
        assert!(opened.as_secs() < 3 && t0.elapsed().as_secs() < 1, "opened in {opened:?}");
    }

    fn many() -> Vec<Project> {
        (0..55).map(|i| project(&format!("project-{i:02}"), i + 1, i as i64 * 3, false)).collect()
    }

    fn window() -> Ui {
        let mut ui = Ui::new(theme_for(&DARK));
        ui.size = (1020.0, 640.0);
        ui
    }

    fn first(projects: Vec<Project>) -> (Ui, ProjectPicker) {
        let mut ui = window();
        let mut picker = ProjectPicker::new(DARK);
        let host = ui.root;
        let place = Place { tool: "Claude Code", folder: "~/.claude/projects".into(), installed: true };
        picker.open_first(&mut ui, host, vec![place]);
        picker.found(&mut ui, projects);
        ui.layout();
        (ui, picker)
    }

    fn edit(projects: Vec<Project>, hidden: &[&str]) -> (Ui, ProjectPicker) {
        let mut ui = window();
        let mut picker = ProjectPicker::new(DARK);
        picker.open_edit(&mut ui, projects, &hidden.iter().map(|h| h.to_string()).collect());
        ui.layout();
        (ui, picker)
    }

    fn w(picker: &ProjectPicker) -> &Widgets {
        picker.widgets.as_ref().expect("built")
    }

    fn click(ui: &mut Ui, picker: &mut ProjectPicker, id: Option<Id>) -> Outcome {
        picker.handle(ui, UiEvent::Clicked(id.expect("a button to click")))
    }

    fn summary(ui: &Ui, picker: &ProjectPicker) -> String {
        ui.nodes[w(picker).summary.unwrap()].text().to_string()
    }

    #[test]
    fn a_first_start_has_everything_on_and_enter_opens_it() {
        let (mut ui, mut picker) = first(few());
        assert!(picker.is_first(&ui));
        assert_eq!(w(&picker).rows.len(), 2, "scratch folders wait behind their line");
        assert!(w(&picker).rows.iter().all(|r| r.on.get()));
        assert_eq!(summary(&ui, &picker), "Hearth found 152 sessions in 2 projects. Untick any you don't want in your lists.");
        assert_eq!(ui.focused, Some(w(&picker).rows[0].button));
        assert_eq!(picker.key(&mut ui, Key::Enter, Mods::NONE), Outcome::Done(vec![]));
        assert!(!picker.is_open(&ui));
        assert_eq!(picker.key(&mut ui, Key::Enter, Mods::NONE), Outcome::Ignored, "closed: not its key");
    }

    #[test]
    fn the_first_rows_focus_ring_has_room_inside_the_list() {
        let (ui, picker) = edit(many(), &[]);
        let list = ui.nodes[w(&picker).list.unwrap()].rect;
        let row = ui.nodes[w(&picker).rows[0].button].rect;
        assert!(row.y >= list.y + LIST_PAD && row.x >= list.x + LIST_PAD && row.right() <= list.right() - LIST_PAD, "{row:?} in {list:?}");
        assert_eq!(ui.nodes[w(&picker).list.unwrap()].style.pad, [0.0; 4], "a list clips at its padding");
    }

    #[test]
    fn unticking_hides_a_project_and_says_so() {
        let (mut ui, mut picker) = first(few());
        let row = w(&picker).rows[0].button;
        assert_eq!(click(&mut ui, &mut picker, Some(row)), Outcome::Handled);
        assert!(!w(&picker).rows[0].on.get());
        assert_eq!(summary(&ui, &picker), "Hearth found 152 sessions in 2 projects. 1 is on.");
        assert_eq!(w(&picker).rows[0].button, row, "the row is repainted, not made again");
        assert_eq!(click(&mut ui, &mut picker, Some(row)), Outcome::Handled);
        assert!(w(&picker).rows[0].on.get());
        click(&mut ui, &mut picker, Some(row));
        let go = w(&picker).go;
        assert_eq!(click(&mut ui, &mut picker, go), Outcome::Done(vec!["orchard".into()]));
    }

    #[test]
    fn arrows_walk_the_rows_and_the_line_of_other_folders() {
        let (mut ui, mut picker) = first(few());
        for _ in 0..2 {
            assert_eq!(picker.key(&mut ui, Key::Down, Mods::NONE), Outcome::Handled);
        }
        assert_eq!(ui.focused, w(&picker).fold);
        assert_eq!(picker.key(&mut ui, Key::Enter, Mods::NONE), Outcome::Ignored, "Enter opens the line");
        let fold = w(&picker).fold;
        click(&mut ui, &mut picker, fold);
        assert_eq!(w(&picker).rows.len(), 3);
        assert_eq!(ui.focused, w(&picker).fold);
        picker.key(&mut ui, Key::Down, Mods::NONE);
        assert_eq!(ui.focused, Some(w(&picker).rows[2].button));
        picker.key(&mut ui, Key::Up, Mods::NONE);
        assert_eq!(ui.focused, w(&picker).fold);
    }

    #[test]
    fn many_projects_can_be_searched_and_ticked_at_once() {
        let (mut ui, mut picker) = edit(many(), &["project-01"]);
        assert_eq!(summary(&ui, &picker), "Hearth found 1540 sessions in 55 projects. 54 are on.");
        let none = w(&picker).none;
        click(&mut ui, &mut picker, none);
        assert!(summary(&ui, &picker).ends_with("0 are on."));
        // A search narrows what All and None reach.
        assert_eq!(picker.typed(&mut ui, "project-1"), Outcome::Handled);
        assert_eq!(w(&picker).rows.len(), 10);
        let all = w(&picker).all;
        click(&mut ui, &mut picker, all);
        assert!(summary(&ui, &picker).ends_with("10 are on."));
        picker.typed(&mut ui, "zzz");
        assert!(w(&picker).rows.is_empty());
        let search = w(&picker).search.unwrap();
        ui.set_field_text(search, "");
        picker.handle(&mut ui, UiEvent::Changed(search));
        let recent = w(&picker).recent;
        click(&mut ui, &mut picker, recent);
        assert!(summary(&ui, &picker).ends_with("10 are on."), "0, 3, ... 27 days ago: {}", summary(&ui, &picker));
    }

    #[test]
    fn few_projects_need_no_search() {
        let (_, picker) = first(few());
        assert!(w(&picker).search.is_none() && w(&picker).all.is_none());
    }

    #[test]
    fn the_dialog_starts_from_what_is_hidden_and_cancel_changes_nothing() {
        let (mut ui, mut picker) = edit(few(), &["orchard", "scratch"]);
        assert!(!picker.is_first(&ui) && picker.is_open(&ui));
        assert_eq!(w(&picker).rows.len(), 3, "a hidden folder is not left behind its closed line");
        assert_eq!(w(&picker).rows.iter().map(|r| r.on.get()).collect::<Vec<_>>(), [false, true, false]);
        let cancel = w(&picker).cancel;
        assert_eq!(click(&mut ui, &mut picker, cancel), Outcome::Handled);
        assert!(!picker.is_open(&ui));
        // Open again: the same dialog, filled anew.
        let root = w(&picker).root;
        picker.open_edit(&mut ui, few(), &HashSet::new());
        assert_eq!(w(&picker).root, root);
        assert!(w(&picker).rows.iter().all(|r| r.on.get()));
        assert_eq!(picker.key(&mut ui, Key::Enter, Mods::NONE), Outcome::Done(vec![]));
    }

    #[test]
    fn nothing_found_says_where_hearth_looked() {
        let (mut ui, mut picker) = first(Vec::new());
        assert!(w(&picker).list.is_none());
        assert_eq!(ui.focused, w(&picker).start);
        let again = w(&picker).again;
        assert_eq!(click(&mut ui, &mut picker, again), Outcome::LookAgain);
        assert!(w(&picker).again.is_none(), "it says it is looking");
        picker.found(&mut ui, Vec::new());
        assert!(w(&picker).again.is_some());
        let start = w(&picker).start;
        assert_eq!(click(&mut ui, &mut picker, start), Outcome::StartSession);
        assert!(!picker.is_open(&ui));
    }

    #[test]
    fn a_later_scan_keeps_what_was_unticked_and_the_place_in_the_list() {
        let (mut ui, mut picker) = first(few());
        picker.key(&mut ui, Key::Down, Mods::NONE);
        let row = w(&picker).rows[1].button;
        click(&mut ui, &mut picker, Some(row));
        let mut more = few();
        more.insert(0, project("tidepool", 3, 0, false));
        picker.found(&mut ui, more);
        assert_eq!(w(&picker).rows.len(), 3);
        assert_eq!(w(&picker).rows.iter().map(|r| r.on.get()).collect::<Vec<_>>(), [true, true, false]);
        assert_eq!(ui.focused, Some(w(&picker).rows[2].button));
    }

    #[test]
    fn it_fits_the_smallest_window_in_every_state() {
        for (ui, picker) in [first(few()), first(many()), first(Vec::new()), edit(many(), &["project-01"])] {
            let body = ui.nodes[w(&picker).body].rect;
            assert!(body.y >= 0.0 && body.bottom() <= 640.0 && body.x >= 0.0 && body.right() <= 1020.0, "{body:?}");
            if let Some(go) = w(&picker).go {
                let r = ui.nodes[go].rect;
                assert!(r.w > 40.0 && r.bottom() <= 640.0, "{r:?}");
            }
        }
    }
}
