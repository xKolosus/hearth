//! What a page is made of, and how each part is drawn.
//!
//! A page is a list of [`Part`]s. When new data comes, [`Pages::show`] compares the parts with those on the screen and
//! touches only what differs: a finger on a row, and the place the list was scrolled to, are not disturbed.

use crate::data::{DiffFile, Job, Line, Question, RepoEntry, Session, Want, WantKind, Window, WorktreeInfo};
use crate::marks::{self, Sign};
use crate::prose::{blocks, Block};
use crate::words::{ago, file_size, many, now, running, to_go};
use hyperpane::canvas::{Canvas, Color, Image, Path, Rect};
use hyperpane::text::{register_font, shape, Font};
use hyperpane::theme::Theme;
use hyperpane::widgets::{Align, Button, Id, Kind, Label, Len, Paragraph, Style, Ui};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::OnceLock;

pub const ALL: Len = Len::Fill(1.0);
pub const SIDE: f32 = 16.0;
/// The least a finger needs.
pub const TOUCH: f32 = 48.0;

/// Hearth's colours, as in the window on the PC (`theme.rs`, `DARK`). Muted text is a step lighter: a phone is read outdoors.
pub mod ink {
    use hyperpane::canvas::Color;
    pub const BG: Color = Color::hex(0x141518);
    pub const BAR: Color = Color::hex(0x101114);
    pub const SURFACE: Color = Color::hex(0x1B1C21);
    pub const ALT: Color = Color::hex(0x22242B);
    pub const HOVER: Color = Color::hex(0x292C34);
    pub const CODE: Color = Color::hex(0x0F1014);
    pub const LINE: Color = Color::WHITE.alpha(20);
    pub const INK: Color = Color::hex(0xE6E7EC);
    pub const BODY: Color = Color::hex(0xB4B8C5);
    pub const MUTED: Color = Color::hex(0x9499A8);
    pub const ACCENT: Color = Color::hex(0xE27D3E);
    pub const ACCENT_PRESS: Color = Color::hex(0xEE8E52);
    pub const ON_ACCENT: Color = Color::hex(0x111215);
    pub const EMBER_SOFT: Color = Color::hex(0x281D17);
    pub const EMBER: Color = Color::hex(0xF0AE62);
    pub const GREEN: Color = Color::hex(0x4CC88E);
    pub const AMBER: Color = Color::hex(0xE5B45B);
    pub const AMBER_BG: Color = Color::hex(0x272015);
    pub const RED: Color = Color::hex(0xE56F72);
    /// Of what an agent thinks.
    pub const THOUGHT: Color = Color::hex(0x9B8AFB);
}
use ink::*;

#[derive(Clone, Copy)]
pub struct Fonts {
    pub sans: Font,
    pub medium: Font,
    pub semi: Font,
    /// Its digits are all as wide: for what counts.
    pub digits: Font,
    /// Every letter as wide, for code: the system's own, else as other text.
    pub mono: Font,
}

pub fn fonts() -> Fonts {
    static F: OnceLock<Fonts> = OnceLock::new();
    *F.get_or_init(|| {
        let r = |b: &'static [u8]| register_font(b).expect("a font of the app");
        let sans = r(include_bytes!("../../assets/fonts/figtree/Figtree-Regular.ttf"));
        let mono = ["/system/fonts/DroidSansMono.ttf", "C:/Windows/Fonts/consola.ttf"].into_iter().find_map(|p| std::fs::read(p).ok()).and_then(|b| register_font(b.leak()));
        Fonts {
            mono: mono.unwrap_or(sans),
            sans,
            medium: r(include_bytes!("../../assets/fonts/figtree/Figtree-Medium.ttf")),
            semi: r(include_bytes!("../../assets/fonts/figtree/Figtree-SemiBold.ttf")),
            digits: r(include_bytes!("../../assets/fonts/figtree-tab/FigtreeTab-Medium.ttf")),
        }
    })
}

pub fn theme() -> Theme {
    let mut t = Theme::dark(fonts().sans);
    (t.bg, t.ink, t.muted, t.accent) = (BG, INK, MUTED, ACCENT);
    // A finger moves the page itself, so nothing at its side is needed.
    t.scrollbar = Color::hex(0x9AA0A8).alpha(0);
    t
}

/// What a tap does.
#[derive(Clone, Debug, PartialEq)]
pub enum Do {
    Tab(Tab),
    /// A conversation: the PC it is on, and its id.
    Open(String, String),
    /// Shows another of the PCs.
    Use(String),
    Back,
    Show(Filter),
    /// More rows of a long list.
    More,
    /// The page about the PC.
    Pc,
    Pair,
    /// Looks for the PC again.
    TryAgain,
    Disconnect,
    /// Sends what is written.
    Send,
    /// Ends what works in the conversation.
    Stop,
    /// Each with the id of the request it was drawn for: another one may have taken its place since.
    Allow(String),
    Deny(String),
    /// An option of a question, by their numbers.
    Pick(usize, usize),
    /// Folds the steps that begin at this item, or the thought that it is, out or in.
    Steps(usize),
    /// Shows the projects, asked for anew.
    Projects,
    /// Shows what the open session changed, asked for anew.
    Changes,
    /// Shows the lines of this file of it, asked for anew.
    Diff(String),
    /// A project's own screen: the PC it is on, and its name.
    Project(String, String),
    Segment(Segment),
    /// A folder of the project on the screen.
    Folder(String),
    /// A file of it, to read.
    ReadFile(String),
    /// The changed lines of the open file, or all of it.
    Side(Side),
    /// Reads anew what the project's screen shows.
    Refresh,
    /// Removes the copy with this branch.
    Clean(String),
    /// Opens the new session screen.
    NewSession,
    /// Selects a project on the new session screen.
    PickProject(String),
    /// Selects a provider (and optional model) on the new session screen.
    PickModel(String, Option<String>),
    /// Expands or collapses older models on the new session screen.
    ToggleOlderModels,
    /// Selects or clears an effort level on the new session screen.
    PickEffort(String),
    /// Toggles creating a new worktree on the new session screen.
    ToggleWorktree,
    /// Submits the new session form.
    StartSession,
    /// Opens the landing plan screen for this branch.
    PlanLand(String),
    /// Refreshes the open landing plan.
    RefreshLand,
    /// Confirms bringing the planned branch in (guarded by expected SHAs and UNREAD).
    ConfirmLand(String, String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Red,
    Amber,
}

/// What a project's screen shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Segment {
    #[default]
    Changes,
    Files,
    Worktrees,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Side {
    #[default]
    Diff,
    File,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Now,
    Sessions,
    Queue,
    Usage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    All,
    Working,
    NeedsYou,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    Head { text: String, more: Option<(String, Do)> },
    /// A project's name beside its tile, tapped to open it.
    Title { text: String, act: Do },
    Group { rows: Vec<Row>, ember: bool },
    Calm { title: String, text: String },
    Press { text: String, act: Do, main: bool },
    Plan { provider: String, name: String },
    Mine(String),
    Prose(Block),
    /// What the agent did between two answers; `first` is the number of its first item.
    Steps { first: usize, all: Vec<String>, open: bool },
    /// What the agent thought: one line until it is tapped. `at` is the number of its item.
    Thought { at: usize, text: String, open: bool },
    Doing(String),
    /// Room under the last part of a page.
    End,
    Asks { question: Question, may_act: bool },
    /// What a turn waits for, answered here. `picked`: the options chosen so far, for each question.
    Want { want: Want, picked: Vec<Vec<usize>>, may_act: bool, sending: bool },
    Note(String),
    /// Why something was not done.
    Failed(String),
    /// Lines of a patch that are of one kind.
    Diff { kind: Line, text: String },
    /// A warning or blocking notice card.
    Alert { tone: Tone, title: String, lines: Vec<String> },
    /// Selectable chips (e.g. effort levels).
    Chips { items: Vec<(String, Do, bool)> },
    /// A selectable option row with a dot indicator.
    Option { title: String, detail: String, on: bool, act: Do },
    /// An on/off toggle row.
    Toggle { title: String, on: bool, act: Do },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Session(Session),
    Running(Job),
    Waiting(Job),
    Queued { n: usize, next: String },
    Left { title: String, window: Window },
    Fact { name: String, value: String },
    /// A PC to choose, and how it is there.
    Pc { key: String, name: String, value: String, there: bool, shown: bool },
    /// The main folder of a project.
    Main { branch: Option<String>, dirty: Option<u64>, open: Option<Do> },
    /// A copy beside it; `open`: the PC and the session a tap goes to, when the phone knows it. `clean`: it can be
    /// removed from here, and whether that is being done. `land`: it can be brought into the main branch.
    Tree { tree: WorktreeInfo, open: Option<(String, String)>, clean: Option<bool>, land: bool },
    /// A changed file.
    File(DiffFile),
    /// A folder or a file of a project.
    Entry(RepoEntry),
}

impl Row {
    /// What stays the same while the rest of the row changes.
    fn is_same_thing(&self, other: &Row) -> bool {
        match (self, other) {
            (Row::Session(a), Row::Session(b)) => a.id == b.id && a.pc == b.pc,
            (Row::Running(a), Row::Running(b)) => a.who == b.who && (a.since - b.since).abs() < 5,
            (Row::Waiting(a), Row::Waiting(b)) => a.who == b.who && (a.since - b.since).abs() < 5,
            (Row::Queued { .. }, Row::Queued { .. }) => true,
            (Row::Left { title: a, .. }, Row::Left { title: b, .. }) => a == b,
            (Row::Fact { name: a, .. }, Row::Fact { name: b, .. }) => a == b,
            (Row::Pc { key: a, .. }, Row::Pc { key: b, .. }) => a == b,
            (Row::Main { open: x, .. }, Row::Main { open: y, .. }) => x == y,
            // Whether it can be tapped is set when the row is made.
            (Row::Tree { tree: a, open: x, .. }, Row::Tree { tree: b, open: y, .. }) => a.slug == b.slug && a.branch == b.branch && x == y,
            (Row::File(a), Row::File(b)) => a.path == b.path,
            (Row::Entry(a), Row::Entry(b)) => a.path == b.path && a.is_dir == b.is_dir,
            _ => false,
        }
    }
}

/// A text that moves with the time.
#[derive(Clone, Copy)]
enum Moves {
    Ago(i64),
    ToGo(i64),
    RunningFor(i64),
    WaitingFor(i64),
    /// A drawing.
    Drawn,
}

impl Moves {
    fn say(self) -> String {
        match self {
            Moves::Ago(t) => ago(now() - t),
            Moves::ToGo(t) => format!("Starts again in {}", to_go(t - now())),
            Moves::RunningFor(t) => format!("Running for {}", running(now() - t)),
            Moves::WaitingFor(t) => ago(now() - t),
            Moves::Drawn => String::new(),
        }
    }
}

/// The parts on the screen, and what a tap on each of their nodes does.
#[derive(Default)]
pub struct Pages {
    shown: Vec<(Part, Id)>,
    acts: HashMap<Id, Do>,
    moves: HashMap<Id, Moves>,
}

impl Pages {
    pub fn act(&self, id: Id) -> Option<&Do> {
        self.acts.get(&id)
    }

    /// The card of what a turn waits for.
    pub fn wanting(&self) -> Option<Id> {
        self.shown.iter().rev().find(|(part, _)| matches!(part, Part::Want { .. })).map(|s| s.1)
    }

    /// The list was cleared or is another one.
    pub fn forget(&mut self) {
        *self = Pages::default();
    }

    /// The times on the screen, as they are now.
    pub fn tick(&self, ui: &mut Ui) {
        for (&id, m) in &self.moves {
            let text = m.say();
            if text.is_empty() {
                ui.mark_dirty(id);
            } else if ui.nodes[id].text() != text {
                ui.set_text(id, &text);
            }
        }
    }

    /// Puts `parts` into `list`, which only this function fills.
    pub fn show(&mut self, ui: &mut Ui, list: Id, parts: Vec<Part>) {
        let view = ui.nodes[list].rect;
        let on_screen = |r: Rect| r.h > 0.0 && r.bottom() > view.y && r.y < view.bottom();
        let read: Vec<(usize, Part, Id, f32)> = self.shown.iter().enumerate().map(|(i, (part, node))| (i, part, *node, ui.nodes[*node].rect)).filter(|(.., r)| on_screen(*r)).map(|(i, part, node, r)| (i, part.clone(), node, r.y)).collect();
        self.change(ui, list, parts);
        // Something above went or came: what was being read stays where it was. At the top of a page, what is new is seen.
        let at_top = matches!(&ui.nodes[list].kind, Kind::List { scroll, .. } if *scroll < 1.0);
        if at_top || read.first().is_none_or(|(i, _, node, _)| self.shown.get(*i).is_some_and(|s| s.1 == *node)) {
            return;
        }
        ui.layout();
        let same = |i: usize, part: &Part| {
            let (before, after) = self.shown.split_at((i + 1).min(self.shown.len()));
            before.iter().rev().chain(after).find(|s| s.0 == *part).map(|s| s.1)
        };
        if let Some((node, was)) = read.iter().find_map(|(i, part, _, y)| Some((same(*i, part)?, *y))) {
            let by = ui.nodes[node].rect.y - was;
            if let Kind::List { scroll, .. } = &mut ui.nodes[list].kind {
                *scroll = (*scroll + by).max(0.0);
            }
            ui.layout();
        }
    }

    fn change(&mut self, ui: &mut Ui, list: Id, parts: Vec<Part>) {
        let mut parts = parts.into_iter().chain([Part::End]);
        let mut kept = 0;
        for part in parts.by_ref() {
            let same = match self.shown.get(kept) {
                Some((old, node)) => {
                    let node = *node;
                    *old == part || self.update(ui, kept, node, &part)
                }
                None => false,
            };
            if !same {
                self.cut(ui, kept);
                self.add(ui, list, part);
            }
            kept += 1;
        }
        self.cut(ui, kept);
    }

    /// Changes the rows of a group that differ, when it holds the same things in the same order; or folds a thought in its
    /// place, so that nothing around it is made anew.
    fn update(&mut self, ui: &mut Ui, at: usize, node: Id, part: &Part) -> bool {
        if let (Part::Thought { at: a, text: old, .. }, Part::Thought { at: b, text, open }) = (&self.shown[at].0, part) {
            if a != b || old != text {
                return false;
            }
            for child in ui.nodes[node].children.clone() {
                self.drop_node(ui, child);
            }
            self.thought(ui, node, *b, text, *open);
            self.shown[at].0 = part.clone();
            return true;
        }
        let (Part::Group { rows: old, ember: a }, Part::Group { rows: new, ember: b }) = (&self.shown[at].0, part) else { return false };
        if a != b || old.len() != new.len() || !old.iter().zip(new).all(|(a, b)| a.is_same_thing(b)) {
            return false;
        }
        let changed: Vec<usize> = (0..new.len()).filter(|&i| old[i] != new[i]).collect();
        for i in changed {
            // Rows alternate with the lines between them.
            let row = ui.nodes[node].children[i * 2];
            for child in ui.nodes[row].children.clone() {
                self.drop_node(ui, child);
            }
            self.fill_row(ui, row, &new[i], *b);
        }
        self.shown[at].0 = part.clone();
        true
    }

    fn cut(&mut self, ui: &mut Ui, from: usize) {
        for (_, node) in self.shown.split_off(from.min(self.shown.len())) {
            self.drop_node(ui, node);
        }
    }

    fn drop_node(&mut self, ui: &mut Ui, node: Id) {
        let mut all = vec![node];
        while let Some(n) = all.pop() {
            self.acts.remove(&n);
            self.moves.remove(&n);
            all.extend(&ui.nodes[n].children);
        }
        ui.remove(node);
    }

    fn moving(&mut self, ui: &mut Ui, parent: Id, m: Moves, font: Font, size: f32, color: Color, style: Style) -> Id {
        let id = ui.text(parent, Label::new(&m.say(), font, size, color), style);
        self.moves.insert(id, m);
        id
    }

    fn add(&mut self, ui: &mut Ui, list: Id, part: Part) {
        let f = fonts();
        let node = match &part {
            Part::Head { text, more } => {
                let row = ui.row(list, Style::new().w(ALL).pad(4.0, if self.shown.is_empty() { 4.0 } else { 22.0 }, 0.0, 8.0).cross(Align::Center));
                ui.text(row, Label::new(text, f.medium, 14.0, MUTED), Style::new().w(ALL));
                if let Some((words, act)) = more {
                    let b = ui.button(row, press(words, f.medium, 14.0, BODY, HOVER), Style::new().pad(10.0, 6.0, 10.0, 6.0).radius(10.0));
                    self.acts.insert(b, act.clone());
                }
                row
            }
            Part::Title { text, act } => {
                let row = ui.row(list, Style::new().w(ALL).h(Len::Px(TOUCH)).pad(4.0, if self.shown.is_empty() { 0.0 } else { 14.0 }, 4.0, 0.0).radius(10.0).gap(10.0).cross(Align::Center).clickable());
                project_tile(ui, row, text, 26.0);
                ui.text(row, Label::new(text, f.medium, 15.0, BODY), Style::new().w(ALL));
                ui.custom(row, Rc::new(move |c: &mut dyn Canvas, r: Rect| chevron(c, r, false)), Style::new().size(12.0, 12.0));
                ui.set_name(row, &format!("Open {text}"));
                self.acts.insert(row, act.clone());
                row
            }
            Part::Group { rows, ember } => {
                let group = ui.column(list, Style::new().w(ALL).radius(14.0).fill(if *ember { EMBER_SOFT } else { SURFACE }));
                for (i, row) in rows.iter().enumerate() {
                    if i > 0 {
                        // It begins where the words of the rows do.
                        let from = match row {
                            Row::Left { .. } | Row::Fact { .. } | Row::Main { .. } | Row::Tree { .. } | Row::File(_) | Row::Entry(_) => 14.0,
                            Row::Pc { .. } => 34.0,
                            _ => 58.0,
                        };
                        let line = ui.row(group, Style::new().w(ALL).pad(from, 0.0, 0.0, 0.0));
                        ui.column(line, Style::new().w(ALL).h(Len::Px(1.0)).fill(LINE));
                    }
                    let mut style = Style::new().w(ALL).radius(14.0).pad(14.0, 11.0, 14.0, 12.0).gap(12.0).cross(Align::Center);
                    let act = match row {
                        Row::Session(s) => Some(Do::Open(s.pc.clone(), s.id.clone())),
                        Row::Pc { key, .. } => Some(Do::Use(key.clone())),
                        Row::Queued { .. } => Some(Do::Tab(Tab::Queue)),
                        Row::Tree { open, .. } => open.as_ref().map(|(pc, id)| Do::Open(pc.clone(), id.clone())),
                        Row::File(f) => Some(Do::Diff(f.path.clone())),
                        Row::Main { open, .. } => open.clone(),
                        Row::Entry(e) if e.is_dir => Some(Do::Folder(e.path.clone())),
                        Row::Entry(e) => Some(Do::ReadFile(e.path.clone())),
                        _ => None,
                    };
                    if act.is_some() {
                        style = style.clickable();
                    }
                    let node = ui.row(group, style);
                    if let Some(act) = act {
                        self.acts.insert(node, act);
                    }
                    self.fill_row(ui, node, row, *ember);
                }
                group
            }
            Part::Calm { title, text } => {
                let box_ = ui.column(list, Style::new().w(ALL).radius(14.0).fill(SURFACE).pad_all(16.0).gap(2.0));
                if !title.is_empty() {
                    ui.text(box_, Label::new(title, f.medium, 16.0, INK), Style::new().w(ALL));
                }
                ui.paragraph(box_, Paragraph::new(text, f.sans, 15.0, BODY).leading(1.3), Style::new().w(ALL));
                box_
            }
            Part::Press { text, act, main } => {
                let around = ui.column(list, Style::new().w(ALL).pad(0.0, 16.0, 0.0, 0.0));
                let (ink, fill, pressed) = if *main { (ON_ACCENT, ACCENT, ACCENT_PRESS) } else if matches!(act, Do::Disconnect) { (RED, SURFACE, HOVER) } else { (INK, SURFACE, HOVER) };
                let b = ui.button(around, press(text, f.semi, 16.0, ink, pressed), Style::new().w(ALL).h(Len::Px(52.0)).radius(14.0).fill(fill));
                self.acts.insert(b, act.clone());
                around
            }
            Part::Plan { provider, name } => {
                let row = ui.row(list, Style::new().w(ALL).pad(0.0, if self.shown.is_empty() { 4.0 } else { 24.0 }, 0.0, 10.0).gap(12.0).cross(Align::Center));
                mark(ui, row, provider, name, ALT);
                ui.text(row, Label::new(name, f.medium, 17.0, INK), Style::new().w(ALL));
                row
            }
            Part::Mine(text) => {
                let row = ui.row(list, Style::new().w(ALL).pad(0.0, 14.0, 0.0, 6.0).main(Align::End));
                let most = (ui.size.0 - 2.0 * SIDE).max(200.0) * 0.86;
                let one_line = if text.len() > 120 || text.contains('\n') { most } else { shape(f.sans, 16.0, text).width.ceil() + 29.0 };
                ui.paragraph(row, Paragraph::new(text, f.sans, 16.0, INK).leading(1.3), Style::new().w(Len::Px(one_line.min(most))).pad(14.0, 9.0, 14.0, 10.0).radius(18.0).fill(ALT));
                row
            }
            Part::Prose(block) => prose(ui, list, block),
            Part::Steps { first, all, open } => {
                let box_ = ui.column(list, Style::new().w(ALL).pad(0.0, 4.0, 0.0, 4.0));
                let head = ui.row(box_, Style::new().w(ALL).pad(0.0, 8.0, 0.0, 8.0).gap(10.0).cross(Align::Center).clickable());
                self.acts.insert(head, Do::Steps(*first));
                let turned = *open;
                ui.custom(head, Rc::new(move |c: &mut dyn Canvas, r: Rect| chevron(c, r, turned)), Style::new().size(12.0, 12.0));
                let words = if *open || all.len() > 1 { many(all.len(), "step", "steps") } else { first_line(&all[0]).to_string() };
                ui.text(head, Label::new(&words, f.medium, 14.0, MUTED), Style::new().w(if *open || all.len() == 1 { ALL } else { Len::Auto }));
                if !*open && all.len() > 1 {
                    ui.text(head, Label::new(first_line(all.last().expect("a step")), f.sans, 14.0, MUTED), Style::new().w(ALL));
                }
                if *open {
                    let steps = ui.column(box_, Style::new().w(ALL).pad(22.0, 0.0, 0.0, 6.0).gap(8.0));
                    for step in all {
                        ui.paragraph(steps, Paragraph::new(&up_to(step, 400), f.sans, 14.0, BODY).leading(1.3), Style::new().w(ALL));
                    }
                }
                box_
            }
            Part::Thought { at, text, open } => {
                let box_ = ui.column(list, Style::new().w(ALL));
                self.thought(ui, box_, *at, text, *open);
                box_
            }
            Part::Doing(what) => {
                let row = ui.row(list, Style::new().w(ALL).pad(0.0, 14.0, 0.0, 6.0).gap(9.0).cross(Align::Center));
                dot(ui, row, ACCENT);
                ui.text(row, Label::new(what, f.medium, 15.0, BODY), Style::new().w(ALL));
                row
            }
            Part::Failed(text) => ui.paragraph(list, Paragraph::new(text, f.sans, 15.0, AMBER).leading(1.3), Style::new().w(ALL).pad(4.0, 14.0, 4.0, 6.0)),
            Part::Want { want, picked, may_act, sending } => self.want(ui, list, want, picked, *may_act, *sending),
            Part::Asks { question: q, may_act } => {
                let around = ui.column(list, Style::new().w(ALL).pad(0.0, 14.0, 0.0, 0.0));
                let box_ = ui.column(around, Style::new().w(ALL).radius(14.0).fill(EMBER_SOFT).pad_all(16.0).gap(10.0));
                ui.text(box_, Label::new("Waiting for your answer", f.medium, 14.0, EMBER), Style::new().w(ALL));
                ui.paragraph(box_, Paragraph::new(&q.text, f.medium, 16.0, INK).leading(1.3), Style::new().w(ALL));
                for o in &q.options {
                    point(ui, box_, "•", o);
                }
                ui.paragraph(box_, Paragraph::new(if *may_act { "It asks this in another app on the PC. Answer it there." } else { "Answer it on the PC: this phone may only watch." }, f.sans, 14.0, BODY).leading(1.3), Style::new().w(ALL));
                around
            }
            Part::End => ui.column(list, Style::new().w(ALL).h(Len::Px(24.0))),
            Part::Diff { kind, text } => {
                let (ink, fill) = match kind {
                    Line::Added => (INK, GREEN.alpha(34)),
                    Line::Removed => (INK, RED.alpha(34)),
                    Line::Place => (ACCENT.alpha(190), CODE),
                    Line::About => (MUTED, CODE),
                    Line::Same => (BODY, CODE),
                };
                ui.paragraph(list, Paragraph::new(text, f.mono, 12.5, ink).leading(1.35), Style::new().w(ALL).pad(8.0, 1.0, 8.0, 1.0).fill(fill))
            }
            Part::Note(text) => ui.paragraph(list, Paragraph::new(text, f.sans, 14.0, MUTED).leading(1.3), Style::new().w(ALL).pad(4.0, 14.0, 4.0, 6.0)),
            Part::Alert { tone, title, lines } => {
                let (title_ink, fill) = match tone {
                    Tone::Red => (RED, RED.alpha(28)),
                    Tone::Amber => (AMBER, AMBER_BG),
                };
                let around = ui.column(list, Style::new().w(ALL).pad(0.0, 12.0, 0.0, 0.0));
                let box_ = ui.column(around, Style::new().w(ALL).radius(14.0).fill(fill).pad_all(16.0).gap(6.0));
                if !title.is_empty() {
                    ui.text(box_, Label::new(title, f.medium, 15.0, title_ink), Style::new().w(ALL));
                }
                for line in lines {
                    ui.paragraph(box_, Paragraph::new(line, f.sans, 14.0, INK).leading(1.3), Style::new().w(ALL));
                }
                around
            }
            Part::Chips { items } => {
                let wrap = ui.column(list, Style::new().w(ALL).pad(0.0, 4.0, 0.0, 4.0).gap(8.0));
                for chunk in items.chunks(4) {
                    let row = ui.row(wrap, Style::new().w(ALL).gap(8.0));
                    for (words, act, on) in chunk {
                        let style = Style::new().h(Len::Px(40.0)).pad(14.0, 0.0, 14.0, 0.0).radius(12.0).fill(if *on { HOVER } else { SURFACE });
                        let chip = ui.button(row, press(words, f.medium, 14.5, if *on { INK } else { MUTED }, HOVER), style);
                        if *on {
                            ui.set_name(chip, &format!("{words}, chosen"));
                        }
                        self.acts.insert(chip, act.clone());
                    }
                }
                wrap
            }
            Part::Option { title, detail, on, act } => {
                let around = ui.column(list, Style::new().w(ALL).pad(0.0, 3.0, 0.0, 3.0));
                let h = if detail.is_empty() { TOUCH } else { 56.0 };
                let row = ui.row(around, Style::new().w(ALL).h(Len::Px(h)).radius(12.0).pad(14.0, 0.0, 14.0, 0.0).gap(12.0).cross(Align::Center).fill(if *on { HOVER } else { SURFACE }).clickable());
                ui.set_name(row, &if *on { format!("{title}, chosen") } else { title.clone() });
                dot(ui, row, if *on { ACCENT } else { LINE });
                let words = ui.column(row, Style::new().w(ALL).gap(1.0));
                ui.text(words, Label::new(title, f.medium, 15.5, INK), Style::new().w(ALL));
                if !detail.is_empty() {
                    ui.text(words, Label::new(detail, f.sans, 13.5, MUTED), Style::new().w(ALL));
                }
                self.acts.insert(row, act.clone());
                around
            }
            Part::Toggle { title, on, act } => {
                let around = ui.column(list, Style::new().w(ALL).pad(0.0, 8.0, 0.0, 4.0));
                let row = ui.row(around, Style::new().w(ALL).h(Len::Px(TOUCH)).radius(12.0).pad(14.0, 0.0, 14.0, 0.0).gap(12.0).cross(Align::Center).fill(SURFACE).clickable());
                ui.set_name(row, &if *on { format!("{title}, on") } else { format!("{title}, off") });
                ui.text(row, Label::new(title, f.medium, 15.5, INK), Style::new().w(ALL));
                pill(ui, row, if *on { "On" } else { "Off" }, if *on { ACCENT } else { MUTED });
                self.acts.insert(row, act.clone());
                around
            }
        };
        self.shown.push((part, node));
    }

    /// The line of a thought, and under it all of the thought once it is open.
    fn thought(&mut self, ui: &mut Ui, box_: Id, at: usize, text: &str, open: bool) {
        let f = fonts();
        let hint = thought_hint(text);
        let line = ui.row(box_, Style::new().w(ALL).h(Len::Px(TOUCH)).radius(10.0).gap(9.0).cross(Align::Center).clickable());
        ui.set_name(line, &if open { "Fold the thought".to_string() } else { format!("Show the thought: {hint}") });
        self.acts.insert(line, Do::Steps(at));
        dot(ui, line, THOUGHT);
        ui.custom(line, Rc::new(move |c: &mut dyn Canvas, r: Rect| chevron(c, r, open)), Style::new().size(12.0, 12.0));
        let words = if open || hint.is_empty() { "Thought".to_string() } else { format!("Thought · {hint}") };
        ui.text(line, Label::new(&words, f.medium, 14.0, MUTED), Style::new().w(ALL));
        if open {
            let body = ui.row(box_, Style::new().w(ALL).pad(3.0, 0.0, 0.0, 10.0).gap(14.0));
            ui.column(body, Style::new().w(Len::Px(2.0)).h(ALL).radius(1.0).fill(THOUGHT.alpha(110)));
            ui.paragraph(body, Paragraph::new(text.trim(), f.sans, 14.5, BODY).leading(1.35), Style::new().w(ALL));
        }
    }

    /// The card of what a turn waits for.
    fn want(&mut self, ui: &mut Ui, list: Id, want: &Want, picked: &[Vec<usize>], may_act: bool, sending: bool) -> Id {
        let f = fonts();
        let around = ui.column(list, Style::new().w(ALL).pad(0.0, 14.0, 0.0, 0.0));
        let box_ = ui.column(around, Style::new().w(ALL).radius(14.0).fill(EMBER_SOFT).pad_all(16.0).gap(12.0));
        ui.text(box_, Label::new("Waiting for your answer", f.medium, 14.0, EMBER), Style::new().w(ALL));
        let mut buttons = vec![];
        match &want.kind {
            WantKind::Questions(all) => {
                for (q, choice) in all.iter().enumerate() {
                    ui.paragraph(box_, Paragraph::new(&choice.text, f.medium, 16.0, INK).leading(1.3), Style::new().w(ALL));
                    for (o, (label, means)) in choice.options.iter().enumerate() {
                        let on = picked.get(q).is_some_and(|p| p.contains(&o));
                        let style = Style::new().w(ALL).radius(12.0).pad(14.0, 12.0, 14.0, 12.0).gap(12.0).cross(Align::Center).fill(if on { HOVER } else { SURFACE });
                        let row = ui.row(box_, if may_act { style.clickable() } else { style });
                        ui.set_name(row, &if on { format!("{label}, chosen") } else { label.clone() });
                        dot(ui, row, if on { ACCENT } else { LINE });
                        let words = ui.column(row, Style::new().w(ALL).gap(2.0));
                        ui.paragraph(words, Paragraph::new(label, f.medium, 15.5, INK).leading(1.25), Style::new().w(ALL));
                        if !means.is_empty() {
                            ui.paragraph(words, Paragraph::new(means, f.sans, 14.0, BODY).leading(1.3), Style::new().w(ALL));
                        }
                        if may_act {
                            self.acts.insert(row, Do::Pick(q, o));
                        }
                    }
                }
                buttons.push(("Send the answer", Do::Allow(want.id.clone()), true));
            }
            kind => {
                let is_plan = *kind == WantKind::Plan;
                let says = if is_plan { "It has a plan and asks to start on it.".to_string() } else { format!("It wants to {}", want.wants) };
                ui.paragraph(box_, Paragraph::new(&says, f.medium, 16.0, INK).leading(1.3), Style::new().w(ALL));
                // As it was written, a plan too: a link's target or a dropped line can be what matters.
                if !want.detail.is_empty() {
                    let (font, size) = if is_plan { (f.sans, 15.0) } else { (f.mono, 13.5) };
                    ui.paragraph(box_, Paragraph::new(&want.detail, font, size, BODY).leading(1.35), Style::new().w(ALL).pad(12.0, 10.0, 12.0, 10.0).radius(10.0).fill(CODE));
                }
                if want.whole {
                    buttons.push((if is_plan { "Start" } else { "Allow" }, Do::Allow(want.id.clone()), true));
                } else {
                    ui.paragraph(box_, Paragraph::new("Not all of it can be shown here. Allow it on the PC.", f.sans, 14.0, BODY).leading(1.3), Style::new().w(ALL));
                }
                buttons.push((if is_plan { "Not yet" } else { "Do not allow" }, Do::Deny(want.id.clone()), false));
            }
        }
        if !may_act {
            ui.paragraph(box_, Paragraph::new("Answer it on the PC: this phone may only watch.", f.sans, 14.0, BODY).leading(1.3), Style::new().w(ALL));
            return around;
        }
        if sending {
            ui.text(box_, Label::new("Sending…", f.medium, 15.0, BODY), Style::new().w(ALL).pad(0.0, 14.0, 0.0, 14.0));
            return around;
        }
        let says = if matches!(want.kind, WantKind::Questions(_)) { "Or write your own answer below." } else { "What you write below goes along with a no." };
        ui.paragraph(box_, Paragraph::new(says, f.sans, 14.0, BODY).leading(1.3), Style::new().w(ALL));
        let row = ui.row(box_, Style::new().w(ALL).gap(10.0));
        for (words, act, main) in buttons {
            let (ink, fill, pressed) = if main { (ON_ACCENT, ACCENT, ACCENT_PRESS) } else { (INK, HOVER, SURFACE) };
            let b = ui.button(row, press(words, f.semi, 16.0, ink, pressed), Style::new().w(ALL).h(Len::Px(TOUCH)).radius(12.0).fill(fill));
            self.acts.insert(b, act);
        }
        around
    }

    fn fill_row(&mut self, ui: &mut Ui, node: Id, row: &Row, ember: bool) {
        let f = fonts();
        match row {
            Row::Session(s) => {
                ui.set_name(node, &s.title);
                mark(ui, node, &s.provider, crate::data::provider_name(&s.provider), if ember { ACCENT.alpha(43) } else { ALT });
                let text = ui.column(node, Style::new().w(ALL).gap(1.0));
                ui.text(text, Label::new(&s.title, f.medium, 16.0, INK), Style::new().w(ALL));
                let under = ui.row(text, Style::new().w(ALL).gap(7.0).cross(Align::Center));
                if s.mixed && !s.project.is_empty() {
                    let tile = project_tile(ui, under, &s.project, 18.0);
                    // At rest, the words beside it name the project.
                    if s.needs_you || s.doing.is_some() {
                        ui.set_name(tile, &s.project);
                    }
                }
                let with_pc = |words: &str| s.on.iter().map(String::as_str).chain([words]).filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" · ");
                match &s.doing {
                    _ if s.needs_you => {
                        ui.text(under, Label::new(&with_pc("Waiting for your answer"), f.sans, 14.0, EMBER), Style::new().w(ALL));
                    }
                    Some(what) => {
                        dot(ui, under, ACCENT);
                        ui.text(under, Label::new(&with_pc(what), f.sans, 14.0, BODY), Style::new().w(ALL));
                    }
                    None => {
                        let of = [s.project.as_str(), crate::data::provider_name(&s.provider)].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" · ");
                        ui.text(under, Label::new(&with_pc(&of), f.sans, 14.0, MUTED), Style::new().w(ALL));
                    }
                }
                self.moving(ui, node, Moves::Ago(s.last), f.sans, 14.0, MUTED, Style::new());
            }
            Row::Running(j) => {
                let (since, expected) = (j.since, j.expected);
                let ring = ui.custom(node, Rc::new(move |c: &mut dyn Canvas, r: Rect| job_ring(c, r, since, expected)), Style::new().size(76.0, 76.0));
                ui.set_name(ring, &format!("{} runs", j.who));
                self.moves.insert(ring, Moves::Drawn);
                let text = ui.column(node, Style::new().w(ALL).pad(4.0, 0.0, 0.0, 0.0).gap(1.0));
                ui.text(text, Label::new(&j.who, f.medium, 17.0, INK), Style::new().w(ALL));
                ui.text(text, Label::new(&of_job(j), f.sans, 14.0, MUTED), Style::new().w(ALL));
                self.moving(ui, text, Moves::RunningFor(j.since), f.digits, 14.0, MUTED, Style::new().w(ALL));
            }
            Row::Waiting(j) => {
                number(ui, node, &if j.position > 0 { j.position.to_string() } else { "–".into() });
                let text = ui.column(node, Style::new().w(ALL).gap(1.0));
                ui.text(text, Label::new(&j.who, f.medium, 16.0, INK), Style::new().w(ALL));
                ui.text(text, Label::new(&of_job(j), f.sans, 14.0, MUTED), Style::new().w(ALL));
                self.moving(ui, node, Moves::WaitingFor(j.since), f.sans, 14.0, MUTED, Style::new());
            }
            Row::Queued { n, next } => {
                ui.set_name(node, "The build queue");
                number(ui, node, &n.to_string());
                let text = ui.column(node, Style::new().w(ALL).gap(1.0));
                ui.text(text, Label::new(if *n == 1 { "job waiting" } else { "jobs waiting" }, f.medium, 16.0, INK), Style::new().w(ALL));
                if !next.is_empty() {
                    ui.text(text, Label::new(&format!("Next: {next}"), f.sans, 14.0, MUTED), Style::new().w(ALL));
                }
            }
            Row::Left { title, window: w } => {
                let column = ui.column(node, Style::new().w(ALL).pad(0.0, 3.0, 0.0, 3.0).gap(8.0));
                let top = ui.row(column, Style::new().w(ALL).gap(12.0).cross(Align::Center));
                ui.text(top, Label::new(title, f.medium, 16.0, INK), Style::new().w(ALL));
                // The same steps as the gauges on the PC: amber from half used, red for the last 15 %.
                let tone = if w.over { MUTED } else if w.left > 50 { GREEN } else if w.left > 15 { AMBER } else { RED };
                let words = if w.over { "Not read yet".to_string() } else if w.left == 0 { "Used up".to_string() } else { format!("{}% left", w.left) };
                ui.text(top, Label::new(&words, f.digits, 15.0, if tone == GREEN { INK } else { tone }), Style::new());
                let part = if w.over { 0.0 } else if w.left == 0 { 1.0 } else { w.left as f32 / 100.0 };
                ui.custom(column, Rc::new(move |c: &mut dyn Canvas, r: Rect| {
                    c.fill_round_rect(r, 3.0, HOVER);
                    if part > 0.0 {
                        c.fill_round_rect(Rect::new(r.x, r.y, (r.w * part).max(6.0), r.h), 3.0, tone);
                    }
                }), Style::new().w(ALL).h(Len::Px(6.0)));
                match w.resets {
                    Some(t) if !w.over => {
                        self.moving(ui, column, Moves::ToGo(t), f.sans, 14.0, MUTED, Style::new().w(ALL));
                    }
                    _ if w.over => {
                        ui.text(column, Label::new("It has started again since the last reading", f.sans, 14.0, MUTED), Style::new().w(ALL));
                    }
                    _ => {}
                }
            }
            Row::Pc { name, value, there, shown, .. } => {
                ui.set_name(node, &format!("{name}, {value}"));
                dot(ui, node, if *there { GREEN } else { AMBER });
                ui.text(node, Label::new(name, if *shown { f.semi } else { f.sans }, 16.0, INK), Style::new().w(ALL).pad(0.0, 6.0, 0.0, 6.0));
                ui.text(node, Label::new(value, f.sans, 15.0, MUTED), Style::new());
            }
            Row::Fact { name, value } => {
                ui.text(node, Label::new(name, f.sans, 16.0, INK), Style::new().w(ALL).pad(0.0, 3.0, 0.0, 3.0));
                ui.text(node, Label::new(value, f.sans, 15.0, MUTED), Style::new());
            }
            Row::Main { branch, dirty, .. } => {
                ui.text(node, Label::new("Main checkout", f.sans, 16.0, INK), Style::new().w(ALL).pad(0.0, 3.0, 0.0, 3.0));
                if let Some(branch) = branch {
                    pill(ui, node, branch, BODY);
                }
                let (words, ink) = match *dirty {
                    None => ("unknown".to_string(), MUTED),
                    Some(0) => ("clean".to_string(), MUTED),
                    Some(n) => (format!("{n} uncommitted"), AMBER),
                };
                ui.text(node, Label::new(&words, f.sans, 15.0, ink), Style::new());
            }
            Row::Tree { tree: w, open, clean, land } => {
                if open.is_some() {
                    ui.set_name(node, &w.slug);
                }
                let column = ui.column(node, Style::new().w(ALL).gap(4.0));
                ui.text(column, Label::new(&w.slug, f.medium, 16.0, INK), Style::new().w(ALL));
                if !w.branch.is_empty() {
                    ui.text(column, Label::new(&w.branch, f.sans, 13.5, MUTED), Style::new().w(ALL));
                }
                let pills = ui.row(column, Style::new().w(ALL).gap(6.0));
                match w.dirty {
                    None => pill(ui, pills, "unknown", MUTED),
                    Some(0) => pill(ui, pills, "clean", MUTED),
                    Some(n) => pill(ui, pills, &format!("dirty ({n})"), AMBER),
                }
                if let Some(n) = w.ahead.filter(|&n| n > 0) {
                    pill(ui, pills, &format!("{n} ahead"), GREEN);
                }
                if let Some(n) = w.behind.filter(|&n| n > 0) {
                    pill(ui, pills, &format!("{n} behind"), BODY);
                }
                if w.merged {
                    pill(ui, pills, "merged", BODY);
                }
                if !w.own {
                    pill(ui, pills, "external", MUTED);
                }
                match (clean, land) {
                    (Some(true), _) => {
                        ui.text(node, Label::new("Cleaning…", f.medium, 14.0, MUTED), Style::new());
                    }
                    (Some(false), _) => {
                        let b = ui.button(node, press("Clean", f.medium, 14.0, INK, SURFACE), Style::new().h(Len::Px(TOUCH)).pad(14.0, 0.0, 14.0, 0.0).radius(12.0).fill(HOVER));
                        self.acts.insert(b, Do::Clean(w.branch.clone()));
                    }
                    (None, true) => {
                        let b = ui.button(node, press("Bring in", f.medium, 14.0, INK, SURFACE), Style::new().h(Len::Px(TOUCH)).pad(14.0, 0.0, 14.0, 0.0).radius(12.0).fill(HOVER));
                        self.acts.insert(b, Do::PlanLand(w.branch.clone()));
                    }
                    (None, false) => {}
                }
            }
            Row::Entry(e) => {
                ui.set_name(node, &e.path);
                if e.is_dir {
                    ui.custom(node, Rc::new(move |c: &mut dyn Canvas, r: Rect| chevron(c, r, false)), Style::new().size(12.0, 12.0));
                }
                let name = if e.is_dir { format!("{}/", e.name) } else { e.name.clone() };
                ui.paragraph(node, Paragraph::new(&name, if e.is_dir { f.medium } else { f.sans }, 15.0, INK).leading(1.25), Style::new().w(ALL).pad(0.0, 3.0, 0.0, 3.0));
                if let Some(status) = &e.status {
                    let ink = match status.as_str() {
                        "M" => AMBER,
                        "A" => GREEN,
                        _ => MUTED,
                    };
                    pill(ui, node, status, ink);
                }
                if e.sensitive {
                    pill(ui, node, "hidden", MUTED);
                } else if let Some(size) = e.size.filter(|_| !e.is_dir) {
                    ui.text(node, Label::new(&file_size(size), f.digits, 13.5, MUTED), Style::new());
                }
            }
            Row::File(file) => {
                ui.set_name(node, &file.path);
                ui.paragraph(node, Paragraph::new(&file.path, f.sans, 15.0, INK).leading(1.25), Style::new().w(ALL).pad(0.0, 3.0, 0.0, 3.0));
                if file.added.is_none() && file.removed.is_none() {
                    ui.text(node, Label::new("binary", f.sans, 13.5, MUTED), Style::new());
                } else {
                    if let Some(a) = file.added {
                        ui.text(node, Label::new(&format!("+{a}"), f.digits, 14.0, GREEN), Style::new());
                    }
                    if let Some(r) = file.removed {
                        ui.text(node, Label::new(&format!("-{r}"), f.digits, 14.0, RED), Style::new());
                    }
                }
            }
        }
    }
}

pub fn press(label: &str, font: Font, size: f32, ink: Color, pressed: Color) -> Button {
    Button { label: Label::new(label, font, size, ink).align(Align::Center), icon: None, hover_fill: pressed, press_fill: pressed, hover_ink: None, focusable: true }
}

pub fn dot(ui: &mut Ui, parent: Id, color: Color) -> Id {
    ui.column(parent, Style::new().size(8.0, 8.0).radius(4.0).fill(color))
}

pub fn sign(ui: &mut Ui, parent: Id, what: Sign, ink: Color, size: f32) -> Id {
    ui.custom(parent, Rc::new(move |c: &mut dyn Canvas, r: Rect| marks::sign(c, r, what, ink)), Style::new().size(size, size))
}

/// Who a thing is of: the provider's logo, or the first letter of its name.
fn mark(ui: &mut Ui, parent: Id, provider: &str, name: &str, tile: Color) {
    let (provider, letter) = (provider.to_string(), name.chars().next().unwrap_or('?').to_uppercase().to_string());
    let id = ui.custom(parent, Rc::new(move |c: &mut dyn Canvas, r: Rect| {
        c.fill_round_rect(r, 9.0, tile);
        if !marks::provider(c, r.inset(7.0, 7.0, 7.0, 7.0), &provider) {
            centred(c, r, &letter, fonts().semi, 15.0, BODY, 0.0);
        }
    }), Style::new().size(32.0, 32.0));
    ui.set_name(id, name);
}

/// The small picture of a project. It says nothing to a screen reader where the project's name stands beside it.
fn project_tile(ui: &mut Ui, parent: Id, name: &str, size: f32) -> Id {
    let name = name.to_string();
    ui.custom(parent, Rc::new(move |c: &mut dyn Canvas, r: Rect| draw_project_tile(c, r, &name)), Style::new().size(size, size))
}

/// The tones of the PC's `project_icons.rs`, in its order: a project looks the same on both.
const TONES: [(u32, u32); 8] = [
    (0x2A2F3A, 0xA9B8D6),
    (0x2B3331, 0xA3C4B4),
    (0x352E29, 0xD2B096),
    (0x322B36, 0xC0A9CF),
    (0x34322A, 0xC9C08F),
    (0x28323A, 0x98BFD0),
    (0x36292D, 0xD3A3AD),
    (0x2C2C34, 0xB4B7C4),
];

/// Always the same for a name, here and on every PC.
fn tone(name: &str) -> (u32, u32) {
    let hash = name.to_lowercase().bytes().fold(0x811C_9DC5_u32, |h, b| (h ^ b as u32).wrapping_mul(0x0100_0193));
    TONES[(hash >> 16) as usize % TONES.len()]
}

/// The first letters of the first two words of a name, as on the PC: "kolosus-site" is KS, "hearth" is H.
fn initials(name: &str) -> String {
    let mut found = String::new();
    let mut before = ' ';
    for c in name.chars() {
        let begins = c.is_alphanumeric() && (!before.is_alphanumeric() || (before.is_lowercase() && c.is_uppercase()));
        if begins && found.chars().count() < 2 {
            found.extend(c.to_uppercase().next());
        }
        before = c;
    }
    if found.is_empty() { "?".into() } else { found }
}

/// A project's initials on a calm tile of its own tone; Hearth's own mark for Hearth.
pub fn draw_project_tile(c: &mut dyn Canvas, r: Rect, name: &str) {
    // Under 64 the mark is drawn without the fine lines that would only blur here.
    const MARK: u32 = 60;
    thread_local! {
        static HEARTH: Image = Image::premultiplied(MARK, MARK, hearth_icon::raster(MARK));
    }
    if name.eq_ignore_ascii_case("hearth") {
        HEARTH.with(|mark| c.draw_image(mark, r));
        return;
    }
    let (fill, ink) = tone(name);
    let (radius, ink) = (r.h * 0.25, Color::hex(ink));
    c.fill_round_rect(r, radius, Color::hex(fill));
    c.stroke_round_rect(r, radius, ink.alpha(44), 1.0);
    let letters = initials(name);
    let shown: String = if r.w <= 20.0 { letters.chars().take(1).collect() } else { letters };
    let mut run = shape(fonts().semi, r.h * 0.5, &shown);
    // With large text the second letter may not fit.
    if run.width > r.w * 0.88 {
        run = shape(fonts().semi, r.h * 0.5, &shown.chars().take(1).collect::<String>());
    }
    // Capitals stand 0.7 of the size high.
    c.draw_text(&run, r.x + (r.w - run.width) / 2.0, r.y + r.h / 2.0 + run.size * 0.35, ink);
}

/// A short word about a thing.
fn pill(ui: &mut Ui, parent: Id, text: &str, ink: Color) {
    ui.text(parent, Label::new(text, fonts().medium, 12.5, ink), Style::new().pad(8.0, 3.0, 8.0, 3.0).radius(8.0).fill(ALT));
}

fn number(ui: &mut Ui, parent: Id, text: &str) {
    ui.text(parent, Label::new(text, fonts().digits, 15.0, BODY).align(Align::Center), Style::new().size(32.0, 32.0).radius(9.0).fill(ALT));
}

fn centred(c: &mut dyn Canvas, r: Rect, text: &str, font: Font, size: f32, ink: Color, down: f32) {
    let run = shape(font, size, text);
    c.draw_text(&run, r.x + (r.w - run.width) / 2.0, r.y + (r.h - font.line_height(size)) / 2.0 + font.ascent(size) + down, ink);
}

fn of_job(j: &Job) -> String {
    let tonight = if j.tonight { "tonight" } else { "" };
    [j.project.as_str(), j.kind.as_str(), tonight].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" · ")
}

/// How far a job is by what such a job usually takes. Over that time it turns amber: it may still be right.
fn job_ring(c: &mut dyn Canvas, r: Rect, since: i64, expected: Option<i64>) {
    let secs = (now() - since).max(0);
    let (part, ink, big, small) = match expected {
        Some(e) if secs > e => (1.0, AMBER, format!("+{}", ((secs - e) / 60).max(1)), "min over"),
        Some(e) => (secs as f32 / e as f32, ACCENT, ((e - secs + 59) / 60).max(1).to_string(), "min left"),
        None => (0.25, ACCENT, ago(secs), "so far"),
    };
    marks::ring(c, r, part, HOVER, ink);
    centred(c, r, &big, fonts().digits, 20.0, INK, -6.0);
    centred(c, r, small, fonts().sans, 11.0, MUTED, 11.0);
}

fn chevron(c: &mut dyn Canvas, r: Rect, open: bool) {
    let (x, y) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
    let mut p = Path::new();
    if open {
        p.move_to(x - 4.0, y - 2.0).line_to(x, y + 2.0).line_to(x + 4.0, y - 2.0);
    } else {
        p.move_to(x - 2.0, y - 4.0).line_to(x + 2.0, y).line_to(x - 2.0, y + 4.0);
    }
    c.stroke_path(&p, MUTED, 1.6);
}

fn point(ui: &mut Ui, parent: Id, sign: &str, text: &str) -> Id {
    let row = ui.row(parent, Style::new().w(ALL).gap(8.0));
    let leading = Paragraph::new(sign, fonts().sans, 16.0, MUTED).leading(1.35);
    // Numbers with as many digits take the same room, and those up to 99 too, so that their texts stand in one line.
    let eights: String = sign.chars().map(|c| if c.is_ascii_digit() { '8' } else { c }).collect();
    let wide = |s: &str| shape(fonts().sans, 16.0, s).width.ceil() + 1.0;
    let room = if sign == "•" { 18.0 } else { wide("88.").max(wide(&eights)) };
    ui.paragraph(row, leading, Style::new().w(Len::Px(room)));
    ui.paragraph(row, Paragraph::new(text, fonts().sans, 16.0, INK).leading(1.35), Style::new().w(ALL));
    row
}

fn prose(ui: &mut Ui, list: Id, block: &Block) -> Id {
    let f = fonts();
    match block {
        Block::Text(t) => ui.paragraph(list, Paragraph::new(t, f.sans, 16.0, INK).leading(1.35), Style::new().w(ALL).pad(0.0, 6.0, 0.0, 6.0)),
        Block::Heading(t) => ui.paragraph(list, Paragraph::new(t, f.semi, 17.0, INK).leading(1.25), Style::new().w(ALL).pad(0.0, 14.0, 0.0, 4.0)),
        Block::Point(sign, t) => {
            let around = ui.column(list, Style::new().w(ALL).pad(0.0, 3.0, 0.0, 3.0));
            point(ui, around, sign, t);
            around
        }
        Block::Code(t) => {
            let around = ui.column(list, Style::new().w(ALL).pad(0.0, 6.0, 0.0, 6.0));
            ui.paragraph(around, Paragraph::new(t, f.mono, 13.5, BODY).leading(1.35), Style::new().w(ALL).pad(12.0, 10.0, 12.0, 10.0).radius(10.0).fill(CODE));
            around
        }
    }
}

fn first_line(t: &str) -> &str {
    t.lines().find(|l| !l.trim().is_empty()).unwrap_or(t).trim()
}

/// How a thought begins, without the signs of Markdown.
fn thought_hint(text: &str) -> String {
    match blocks(first_line(text)).first() {
        Some(Block::Text(t) | Block::Heading(t) | Block::Point(_, t)) => up_to(t, 40),
        _ => String::new(),
    }
}

fn up_to(t: &str, most: usize) -> String {
    match t.char_indices().nth(most) {
        Some((end, _)) => format!("{}…", t[..end].trim_end()),
        None => t.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_has_the_letters_and_the_tone_it_has_on_the_pc() {
        for (name, want) in [("hearth", "H"), ("kolosus-site", "KS"), ("loreDesign", "LD"), ("a_b_c", "AB"), ("árbol", "Á"), ("--", "?"), ("", "?"), ("3d.viewer", "3V")] {
            assert_eq!(initials(name), want, "{name}");
        }
        assert_eq!(tone("Harbour"), tone("harbour"));
        // Worked out apart from this code: another way to choose would part the phone from the PC.
        assert_eq!([tone("harbour"), tone("lighthouse"), tone("tidepool-shop"), tone("lore")], [TONES[6], TONES[3], TONES[5], TONES[2]]);
    }

    #[test]
    fn a_thought_is_hinted_at_by_how_it_begins() {
        assert_eq!(thought_hint("\n## Look at the **borders**\nThen the rest."), "Look at the borders");
        assert_eq!(thought_hint("- first `a.rs`"), "first a.rs");
        assert_eq!(thought_hint("```\ncode\n```"), "");
        assert_eq!(thought_hint(&"ñ".repeat(60)), format!("{}…", "ñ".repeat(40)));
    }
}
