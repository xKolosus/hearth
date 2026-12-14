//! The diff panel, like T3 Code's: a large dialog over the window with the per-turn filter on top, the session's
//! changed files on the left and the chosen file's patch on the right. It draws a [`DiffView`] and runs its git jobs
//! on a [`DiffWorker`]; the window only opens it, passes it events and polls it. Its widgets are made the first time
//! it opens, so a window that never shows a diff pays nothing for it.

use crate::diff_jobs::{run, Answer, DiffWorker, Job, Request};
use crate::diff_view::{CommitFilter, Counts, DiffTarget, DiffView, Files, Patch};
use crate::patch_lines::{LineKind, PatchLine};
use crate::theme::{btn, fonts, Palette};
use hearth_core::git::FileChange;
use hyperpane::canvas::Color;
use hyperpane::text::{register_font, Font};
use hyperpane::widgets::{
    Align, Choice, Ellipsis, Id, Label, Len, Overlay, Paragraph, RowBind, RowMake, Style, Ui, UiEvent,
};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::OnceLock;

/// Room left around the dialog, so it reads as over the window and not as a new view.
const MARGIN: f32 = 48.0;
const MIN_W: f32 = 720.0;
const MIN_H: f32 = 420.0;
const FILES_W: f32 = 300.0;
const FILTER_W: f32 = 380.0;
const FILE_ROW_H: f32 = 26.0;
const LINE_ROW_H: f32 = 18.0;
const PATCH_SIZE: f32 = 11.5;

struct Widgets {
    root: Id,
    subtitle: Id,
    close: Id,
    filter_slot: Id,
    /// The filter drop-down, rebuilt when the commits change (a Choice keeps the options it was made with).
    filter: Option<Id>,
    filter_labels: Vec<String>,
    notice: Id,
    body: Id,
    file_list: Id,
    patch_notice: Id,
    patch_list: Id,
    cut_bar: Id,
    cut_text: Id,
    show_all: Id,
}

pub struct DiffPanel {
    palette: Palette,
    view: DiffView,
    worker: DiffWorker,
    /// Runs a job with git; tests pass their own.
    runner: fn(Job) -> Answer,
    widgets: Option<Widgets>,
    /// The rows the two lists draw, shared with their row binders.
    files: Rc<RefCell<Vec<FileChange>>>,
    lines: Rc<RefCell<Vec<PatchLine>>>,
}

impl DiffPanel {
    pub fn new(palette: Palette) -> DiffPanel {
        DiffPanel::with_runner(palette, run)
    }

    fn with_runner(palette: Palette, runner: fn(Job) -> Answer) -> DiffPanel {
        DiffPanel {
            palette,
            view: DiffView::default(),
            worker: DiffWorker::default(),
            runner,
            widgets: None,
            files: Rc::new(RefCell::new(Vec::new())),
            lines: Rc::new(RefCell::new(Vec::new())),
        }
    }

    #[cfg(test)]
    pub fn is_open(&self) -> bool {
        self.view.is_open()
    }

    /// Whether git is running for the panel (the window polls quickly only then).
    pub fn is_waiting(&self) -> bool {
        self.worker.is_waiting()
    }

    /// Opens the panel on `target`, sized to the window, and reads its changes.
    pub fn open(&mut self, ui: &mut Ui, target: DiffTarget) {
        let root = self.ensure_widgets(ui);
        size_to_window(ui, root);
        let request = self.view.open(target);
        self.start(ui, Some(request));
        ui.open(root);
        // The file list takes the keyboard, so Up and Down move between files at once.
        if let Some(w) = &self.widgets {
            ui.focus(Some(w.file_list), false);
        }
    }

    /// Closes the panel (its Close button; Esc and a press outside close it through [`DiffPanel::handle`]).
    pub fn close(&mut self, ui: &mut Ui) {
        if let Some(w) = &self.widgets {
            ui.close(w.root);
        }
        self.closed(ui);
    }

    /// A run of `session_id` ended: read the changes again if the panel shows that session.
    pub fn run_ended(&mut self, ui: &mut Ui, session_id: Option<&str>) {
        let request = self.view.run_ended(session_id);
        if request.is_some() {
            self.start(ui, request);
        }
    }

    /// Takes in git's answer if it has come. True when the panel changed.
    pub fn poll(&mut self, ui: &mut Ui) -> bool {
        let Some((seq, answer)) = self.worker.poll() else { return false };
        let next = self.view.take(seq, answer);
        self.start(ui, next);
        true
    }

    /// Takes in an event if it is the panel's. True when it was.
    pub fn handle(&mut self, ui: &mut Ui, ev: UiEvent) -> bool {
        let Some(w) = &self.widgets else { return false };
        let (root, close, show_all, file_list, patch_list, filter) =
            (w.root, w.close, w.show_all, w.file_list, w.patch_list, w.filter);
        match ev {
            UiEvent::Closed(id) if id == root => self.closed(ui),
            UiEvent::Clicked(id) if id == close => self.close(ui),
            UiEvent::Clicked(id) if id == show_all => {
                if self.view.show_all() {
                    self.render(ui);
                }
            }
            UiEvent::Changed(id) if id == file_list => {
                if let Some(index) = ui.virtual_selected(file_list) {
                    let request = self.view.choose_file(index);
                    self.start(ui, request);
                }
            }
            UiEvent::Changed(id) if Some(id) == filter => {
                let request = self.view.choose_filter(ui.choice_selected(id));
                self.start(ui, request);
            }
            // Moving through the lists' rows with the keyboard, or a double click: nothing more to do.
            UiEvent::Changed(id) | UiEvent::Submit(id) if id == patch_list || id == file_list => {}
            _ => return false,
        }
        true
    }

    /// Starts the job an action needs, if any, and redraws.
    fn start(&mut self, ui: &mut Ui, request: Option<Request>) {
        if let Some(request) = request {
            self.worker.start_with(request, self.runner);
        }
        self.render(ui);
    }

    /// The panel was closed: forget what it showed and stop waiting for git.
    fn closed(&mut self, ui: &mut Ui) {
        self.view.close();
        self.worker.cancel();
        self.files.borrow_mut().clear();
        self.lines.borrow_mut().clear();
        if let Some(w) = &self.widgets {
            ui.set_virtual_count(w.file_list, 0);
            ui.set_virtual_count(w.patch_list, 0);
        }
    }

    fn ensure_widgets(&mut self, ui: &mut Ui) -> Id {
        if let Some(w) = &self.widgets {
            return w.root;
        }
        let w = build(ui, &self.palette, self.files.clone(), self.lines.clone());
        let root = w.root;
        self.widgets = Some(w);
        root
    }

    /// Shows the view as it stands.
    fn render(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let Some(w) = self.widgets.as_mut() else { return };
        ui.set_text(w.subtitle, &self.view.subtitle());

        let labels: Vec<String> = self.view.filters().iter().map(CommitFilter::label).collect();
        if labels != w.filter_labels || w.filter.is_none() {
            rebuild_filter(ui, w, labels, &p);
        }
        if let Some(choice) = w.filter {
            ui.set_choice_selected(choice, self.view.filter());
        }

        let notice = self.view.notice();
        ui.set_text(w.notice, notice.as_deref().unwrap_or(""));
        ui.set_visible(w.notice, notice.is_some());
        ui.set_visible(w.body, notice.is_none());

        let files = match self.view.files() {
            Files::Ready(files) => files.clone(),
            Files::Loading | Files::Failed(_) => Vec::new(),
        };
        let file_count = files.len();
        *self.files.borrow_mut() = files;
        ui.set_virtual_count(w.file_list, file_count);
        ui.refresh_virtual(w.file_list);
        ui.select_row(w.file_list, self.view.file());

        let (lines, cut_note) = match self.view.patch() {
            Patch::Ready(view) => (view.shown().to_vec(), view.cut_note()),
            Patch::None | Patch::Loading | Patch::Failed(_) => (Vec::new(), None),
        };
        let patch_notice = self.view.patch_notice();
        ui.set_text(w.patch_notice, patch_notice.as_deref().unwrap_or(""));
        ui.set_visible(w.patch_notice, patch_notice.is_some());
        let line_count = lines.len();
        *self.lines.borrow_mut() = lines;
        ui.set_virtual_count(w.patch_list, line_count);
        ui.refresh_virtual(w.patch_list);
        if !matches!(self.view.patch(), Patch::Ready(_)) {
            // A new patch starts at its top; "Show all" keeps the place.
            ui.scroll_to_row(w.patch_list, 0);
        }
        ui.set_text(w.cut_text, cut_note.as_deref().unwrap_or(""));
        ui.set_visible(w.cut_bar, cut_note.is_some());
    }
}

/// Makes the dialog as large as the window allows (the window may have been resized since it last opened).
fn size_to_window(ui: &mut Ui, root: Id) {
    let (width, height) = ui.size;
    let style = &mut ui.nodes[root].style;
    style.w = Len::Px((width - 2.0 * MARGIN).max(MIN_W));
    style.h = Len::Px((height - 2.0 * MARGIN).max(MIN_H));
    ui.mark_dirty(root);
}

fn rebuild_filter(ui: &mut Ui, w: &mut Widgets, labels: Vec<String>, p: &Palette) {
    ui.clear(w.filter_slot);
    let options: Vec<&str> = labels.iter().map(String::as_str).collect();
    let mut choice = Choice::new(&options, 0, fonts().sans, 12.0, p.body);
    choice.hover_fill = Some(p.surface_hover);
    choice.popup_fill = Some(p.surface);
    choice.popup_border = Some(p.line);
    let id = ui.choice(
        w.filter_slot,
        choice,
        Style::new()
            .w(Len::Px(FILTER_W))
            .h(Len::Px(24.0))
            .pad(8.0, 0.0, 8.0, 0.0)
            .radius(2.0)
            .fill(p.bg)
            .border(1.0, p.line),
    );
    ui.set_name(id, "Which turn's changes to show");
    w.filter = Some(id);
    w.filter_labels = labels;
}

fn build(ui: &mut Ui, p: &Palette, files: Rc<RefCell<Vec<FileChange>>>, lines: Rc<RefCell<Vec<PatchLine>>>) -> Widgets {
    let f = fonts();
    let mut overlay = Overlay::dialog();
    overlay.close_on_outside = true;
    let root = ui.overlay(overlay, Style::new().size(MIN_W, MIN_H).fill(p.surface).border(1.0, p.line).radius(4.0));
    ui.set_name(root, "Session changes");

    let header = ui.row(
        root,
        Style::new().w(Len::Fill(1.0)).h(Len::Px(44.0)).pad(16.0, 0.0, 10.0, 0.0).gap(10.0).cross(Align::Center),
    );
    ui.text(header, Label::new("Changes", f.sans_semi, 14.0, p.ink), Style::new());
    let subtitle = ui.text(
        header,
        Label::new("", f.tab, 11.5, p.muted).ellipsis(Ellipsis::Middle),
        Style::new().w(Len::Fill(1.0)),
    );
    let close = ui.button(
        header,
        btn("Close \u{b7} Esc", f.sans_med, 11.5, p.body, p.surface_hover),
        Style::new().h(Len::Px(26.0)).pad(10.0, 0.0, 10.0, 0.0).radius(2.0).border(1.0, p.line),
    );
    ui.set_name(close, "Close the changes");
    divider(ui, root, p);

    let filter_row = ui.row(
        root,
        Style::new().w(Len::Fill(1.0)).h(Len::Px(40.0)).pad(16.0, 0.0, 16.0, 0.0).gap(8.0).cross(Align::Center),
    );
    ui.text(filter_row, Label::new("Turn", f.sans_med, 11.5, p.muted), Style::new());
    let filter_slot = ui.row(filter_row, Style::new().cross(Align::Center));
    divider(ui, root, p);

    let notice = ui.paragraph(
        root,
        Paragraph::new("", f.sans, 12.5, p.body),
        Style::new().w(Len::Fill(1.0)).pad(16.0, 16.0, 16.0, 16.0),
    );

    let body = ui.row(root, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)));
    let file_list = ui.virtual_list(
        body,
        0,
        FILE_ROW_H,
        make_file_row(*p),
        bind_file_row(files, *p),
        Style::new().w(Len::Px(FILES_W)).h(Len::Fill(1.0)).fill(p.bg),
    );
    ui.set_name(file_list, "Changed files");
    ui.column(body, Style::new().w(Len::Px(1.0)).h(Len::Fill(1.0)).fill(p.line));
    let patch_col = ui.column(body, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)));
    let patch_notice = ui.text(
        patch_col,
        Label::new("", f.sans, 12.0, p.muted),
        Style::new().w(Len::Fill(1.0)).pad(14.0, 10.0, 14.0, 10.0),
    );
    let patch_list = ui.virtual_list(
        patch_col,
        0,
        LINE_ROW_H,
        make_line_row(*p),
        bind_line_row(lines, *p),
        Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).fill(p.bg),
    );
    ui.set_name(patch_list, "Patch");
    let cut_bar = ui.row(
        patch_col,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(36.0))
            .pad(14.0, 0.0, 14.0, 0.0)
            .gap(10.0)
            .cross(Align::Center)
            .fill(p.surface_alt),
    );
    let cut_text = ui.text(cut_bar, Label::new("", f.sans, 11.5, p.body), Style::new().w(Len::Fill(1.0)));
    let show_all = ui.button(
        cut_bar,
        btn("Show all", f.sans_semi, 11.5, p.on_accent, p.accent_hover),
        Style::new().h(Len::Px(24.0)).pad(10.0, 0.0, 10.0, 0.0).radius(2.0).fill(p.accent),
    );
    ui.set_name(show_all, "Show every line of the patch");

    ui.set_visible(notice, false);
    ui.set_visible(patch_notice, false);
    ui.set_visible(cut_bar, false);
    Widgets {
        root,
        subtitle,
        close,
        filter_slot,
        filter: None,
        filter_labels: Vec::new(),
        notice,
        body,
        file_list,
        patch_notice,
        patch_list,
        cut_bar,
        cut_text,
        show_all,
    }
}

fn divider(ui: &mut Ui, parent: Id, p: &Palette) {
    ui.column(parent, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));
}

/// A file row: its path, then its counts ("+3 −1", or "bin").
fn make_file_row(p: Palette) -> RowMake {
    Rc::new(move |ui: &mut Ui, row: Id| {
        let f = fonts();
        let inner = ui.row(
            row,
            Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).pad(14.0, 0.0, 12.0, 0.0).gap(8.0).cross(Align::Center),
        );
        ui.text(inner, Label::new("", f.sans, 12.0, p.body).ellipsis(Ellipsis::Middle), Style::new().w(Len::Fill(1.0)));
        ui.text(inner, Label::new("", f.tab_med, 11.0, p.green), Style::new());
        ui.text(inner, Label::new("", f.tab_med, 11.0, p.red), Style::new());
    })
}

fn bind_file_row(files: Rc<RefCell<Vec<FileChange>>>, p: Palette) -> RowBind {
    Rc::new(move |ui: &mut Ui, row: Id, index: usize| {
        let rows = files.borrow();
        let Some(file) = rows.get(index) else { return };
        let Some(&inner) = ui.nodes[row].children.first() else { return };
        let &[path, added, removed] = ui.nodes[inner].children.as_slice() else { return };
        ui.set_text(path, &file.path.to_string_lossy());
        match Counts::of(file) {
            Counts::Lines { added: a, removed: r } => {
                ui.set_text(added, &format!("+{a}"));
                ui.set_color(added, p.green);
                ui.set_text(removed, &format!("\u{2212}{r}"));
            }
            Counts::Binary => {
                ui.set_text(added, "bin");
                ui.set_color(added, p.muted);
                ui.set_text(removed, "");
            }
        }
    })
}

/// A patch line: one text, in a monospaced font when Windows has one, on its kind's colour.
fn make_line_row(p: Palette) -> RowMake {
    Rc::new(move |ui: &mut Ui, row: Id| {
        let inner = ui.row(
            row,
            Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).pad(12.0, 0.0, 12.0, 0.0).cross(Align::Center),
        );
        ui.text(
            inner,
            Label::new(" ", patch_font(), PATCH_SIZE, p.body).ellipsis(Ellipsis::None),
            Style::new().w(Len::Fill(1.0)),
        );
    })
}

fn bind_line_row(lines: Rc<RefCell<Vec<PatchLine>>>, p: Palette) -> RowBind {
    Rc::new(move |ui: &mut Ui, row: Id, index: usize| {
        let rows = lines.borrow();
        let Some(line) = rows.get(index) else { return };
        let Some(&inner) = ui.nodes[row].children.first() else { return };
        let Some(&text) = ui.nodes[inner].children.first() else { return };
        let (ink, fill) = line_colors(line.kind, &p);
        ui.set_text(text, &line.display());
        ui.set_color(text, ink);
        ui.set_fill(inner, fill);
    })
}

/// A line's ink and background, from the theme's tokens.
fn line_colors(kind: LineKind, p: &Palette) -> (Color, Option<Color>) {
    match kind {
        LineKind::Added => (p.green, Some(p.green_bg)),
        LineKind::Removed => (p.red, Some(p.red_bg)),
        LineKind::Hunk => (p.google, Some(p.google_soft)),
        LineKind::FileHeader => (p.muted, Some(p.surface_alt)),
        LineKind::Context => (p.body, None),
        LineKind::Note => (p.muted, None),
    }
}

/// Consolas when Windows has it, so a patch's columns line up; else the app's tabular font.
fn patch_font() -> Font {
    static FONT: OnceLock<Font> = OnceLock::new();
    *FONT.get_or_init(|| {
        std::fs::read(r"C:\Windows\Fonts\consola.ttf")
            .ok()
            .and_then(|bytes| register_font(Vec::leak(bytes)))
            .unwrap_or_else(|| fonts().tab)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff_jobs::{Loaded, Problem};
    use crate::theme::{theme_for, DARK};
    use hearth_core::git::{Commit, SessionChanges};
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    /// git as the tests see it: one session with two files and two turns.
    fn fake_git(job: Job) -> Answer {
        match job {
            Job::Changes { checkout } if checkout.ends_with("plain-folder") => Answer::Changes(Err(Problem::NotARepo)),
            Job::Changes { .. } => Answer::Changes(Ok(Loaded {
                base: "main".into(),
                changes: SessionChanges {
                    fork_point: "f0".into(),
                    files: vec![
                        FileChange { path: "src/a.rs".into(), added: Some(1), removed: Some(1) },
                        FileChange { path: "logo.png".into(), added: None, removed: None },
                    ],
                    commits: vec![
                        Commit { sha: "c2".into(), subject: "turn 2".into() },
                        Commit { sha: "c1".into(), subject: "turn 1".into() },
                    ],
                },
            })),
            Job::CommitFiles { .. } => Answer::CommitFiles(Ok(vec![FileChange {
                path: "src/a.rs".into(),
                added: Some(1),
                removed: Some(0),
            }])),
            Job::Patch { file, .. } => {
                Answer::Patch(Ok(format!("diff --git a/{0} b/{0}\n@@ -1 +1 @@\n-old\n+new", file.display())))
            }
        }
    }

    fn panel() -> (Ui, DiffPanel) {
        let ui = Ui::new(theme_for(&DARK));
        (ui, DiffPanel::with_runner(DARK, fake_git))
    }

    fn target(folder: &str) -> DiffTarget {
        DiffTarget { session_id: "s-1".into(), checkout: PathBuf::from(folder) }
    }

    /// Polls until git has answered everything asked.
    fn settle(ui: &mut Ui, panel: &mut DiffPanel) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while panel.is_waiting() && Instant::now() < deadline {
            if !panel.poll(ui) {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        assert!(!panel.is_waiting(), "git answered");
    }

    fn widgets(panel: &DiffPanel) -> &Widgets {
        panel.widgets.as_ref().expect("built on first open")
    }

    #[test]
    fn opening_shows_the_files_and_the_first_patch() {
        let (mut ui, mut panel) = panel();
        assert!(panel.widgets.is_none(), "nothing is built before it opens");
        panel.open(&mut ui, target("D:/code/demo"));
        let root = widgets(&panel).root;
        assert!(panel.is_open() && ui.is_open(root));
        assert!(ui.nodes[widgets(&panel).notice].visible, "says it is reading");

        settle(&mut ui, &mut panel);
        let w = widgets(&panel);
        assert!(!ui.nodes[w.notice].visible && ui.nodes[w.body].visible);
        assert_eq!(panel.files.borrow().len(), 2);
        let kinds: Vec<LineKind> = panel.lines.borrow().iter().map(|l| l.kind).collect();
        assert_eq!(kinds, [LineKind::FileHeader, LineKind::Hunk, LineKind::Removed, LineKind::Added]);
        assert_eq!(ui.nodes[w.filter.unwrap()].text(), "All changes");
        assert_eq!(w.filter_labels, ["All changes", "turn 2", "turn 1"]);
        assert_eq!(ui.nodes[w.subtitle].text(), "D:/code/demo \u{b7} against main");
        assert!(!ui.nodes[w.cut_bar].visible);
    }

    #[test]
    fn choosing_a_file_and_a_commit_follows_the_view() {
        let (mut ui, mut panel) = panel();
        panel.open(&mut ui, target("D:/code/demo"));
        settle(&mut ui, &mut panel);
        let (file_list, filter) = (widgets(&panel).file_list, widgets(&panel).filter.unwrap());

        ui.select_row(file_list, Some(1));
        assert!(panel.handle(&mut ui, UiEvent::Changed(file_list)));
        assert_eq!(panel.view.file(), Some(1));
        assert!(panel.is_waiting(), "asks for logo.png's patch");
        settle(&mut ui, &mut panel);
        assert!(panel.lines.borrow()[0].text.contains("logo.png"));

        ui.set_choice_selected(filter, 2);
        assert!(panel.handle(&mut ui, UiEvent::Changed(filter)));
        assert_eq!(panel.view.filter(), 2);
        settle(&mut ui, &mut panel);
        assert_eq!(panel.files.borrow().len(), 1, "turn 1 changed one file");
        assert_eq!(panel.view.file(), Some(0));
    }

    #[test]
    fn esc_or_close_closes_it() {
        let (mut ui, mut panel) = panel();
        panel.open(&mut ui, target("D:/code/demo"));
        let root = widgets(&panel).root;
        // Esc: Hyperpane closes the overlay and says so.
        ui.close(root);
        assert!(panel.handle(&mut ui, UiEvent::Closed(root)));
        assert!(!panel.is_open() && !panel.is_waiting());
        assert!(!panel.poll(&mut ui), "an answer on its way goes nowhere");

        panel.open(&mut ui, target("D:/code/demo"));
        let close = widgets(&panel).close;
        assert!(panel.handle(&mut ui, UiEvent::Clicked(close)));
        assert!(!panel.is_open() && !ui.is_open(root));
        assert!(panel.files.borrow().is_empty() && panel.lines.borrow().is_empty());
    }

    #[test]
    fn a_folder_outside_git_is_said_plainly() {
        let (mut ui, mut panel) = panel();
        panel.open(&mut ui, target("D:/notes/plain-folder"));
        settle(&mut ui, &mut panel);
        let w = widgets(&panel);
        assert!(ui.nodes[w.notice].visible && !ui.nodes[w.body].visible);
        assert!(ui.nodes[w.notice].text().contains("is not a git repository"));
    }

    #[test]
    fn a_run_ending_reads_the_shown_session_again() {
        let (mut ui, mut panel) = panel();
        panel.open(&mut ui, target("D:/code/demo"));
        settle(&mut ui, &mut panel);
        panel.run_ended(&mut ui, Some("s-other"));
        assert!(!panel.is_waiting());
        panel.run_ended(&mut ui, Some("s-1"));
        assert!(panel.is_waiting());
        settle(&mut ui, &mut panel);
        assert_eq!(panel.files.borrow().len(), 2);
    }

    #[test]
    fn other_events_are_not_the_panels() {
        let (mut ui, mut panel) = panel();
        let root = ui.root;
        assert!(!panel.handle(&mut ui, UiEvent::Clicked(root)), "nothing built yet");
        panel.open(&mut ui, target("D:/code/demo"));
        assert!(!panel.handle(&mut ui, UiEvent::Clicked(root)));
    }

    #[test]
    fn lines_take_the_themes_colours() {
        assert_eq!(line_colors(LineKind::Added, &DARK), (DARK.green, Some(DARK.green_bg)));
        assert_eq!(line_colors(LineKind::Removed, &DARK), (DARK.red, Some(DARK.red_bg)));
        assert_eq!(line_colors(LineKind::Context, &DARK).1, None);
    }
}
