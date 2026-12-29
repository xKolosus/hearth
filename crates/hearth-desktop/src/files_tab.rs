//! All files of the chosen session's folder, in the Inspector's Changes tab in place of its changes: a filter, the folder
//! tree and, under it, the chosen file. The Project sheet's Files draws the same rows and reads the same way; this one
//! has a view of its own, so neither disturbs the other. The files are read when the tab comes into sight, when another
//! session is chosen and when a turn of the shown one ends, never on a clock.

use crate::patch_lines::{fit_list, show_wrap, wrap_button, wrap_code_lines, WrappedRows};
use crate::project_picker::plural;
use crate::syntax::SyntaxLang;
use crate::theme::{fonts, ghost_btn, Palette, RADII, TEXT_SECONDARY, TEXT_UI};
use crate::worktree_jobs::{run, WorktreeAnswer, WorktreeJob, WorktreeRequest, WorktreeWorker};
use crate::worktrees_panel::{
    bind_code_row, bind_tree_row, code_face, make_code_row, make_tree_row, preview_syntax_lang, set_notice_slot, CodeRowStore,
    FileTreeRow, WorktreesView, FILE_ROW_H, LINE_ROW_H,
};
use hearth_core::git::{is_in_repo, top_of};
use hyperpane::widgets::{Align, Ellipsis, Field, Id, Key, Kind, Label, Len, Style, Ui, UiEvent};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// The tree above the file is at most so many rows tall; the rest scrolls.
const TREE_ROWS: usize = 7;

/// A folder that is there and has no git: it has files to show and no changes.
pub(crate) fn without_git(folder: &Path) -> bool {
    folder.is_dir() && !is_in_repo(folder)
}

/// What the tab asks of the window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilesAction {
    /// Back to what the session changed.
    ShowChanges,
    /// Name this file in the message box.
    Ask { path: String },
    /// The same files and the same file in the Project sheet.
    Larger,
}

struct Widgets {
    count: Id,
    ask: Id,
    changed: Id,
    larger: Id,
    filter_row: Id,
    filter: Id,
    tree_notice: Id,
    tree: Id,
    tree_line: Id,
    file: Id,
    file_path: Id,
    wrap: Id,
    file_notice: Id,
    cut_bar: Id,
    cut_text: Id,
    preview: Id,
}

pub struct FilesTab {
    palette: Palette,
    /// The Project sheet's state of its Files, on one checkout.
    view: WorktreesView,
    tree_worker: WorktreeWorker,
    preview_worker: WorktreeWorker,
    /// Runs a job; tests pass their own.
    runner: fn(WorktreeJob) -> WorktreeAnswer,
    widgets: Option<Widgets>,
    pending: Option<FilesAction>,
    /// The session whose files these are.
    session: Option<String>,
    /// The tab was in sight at the last look, and that session at work.
    seen: bool,
    works: bool,
    /// The folder the arrow keys stand on: only files are chosen.
    on_folder: Option<String>,
    /// The next drawing brings the tree's marked row into view.
    reveal: bool,
    /// The file whose lines are shown: another one starts at its top.
    previewed: Option<String>,
    /// What the two lists draw, shared with their row binders.
    rows: Rc<RefCell<Vec<FileTreeRow>>>,
    lines: Rc<RefCell<Vec<String>>>,
    lang: Rc<RefCell<Option<SyntaxLang>>>,
    /// The file's rows: more than it has lines while long ones are wrapped.
    wrapped: Rc<RefCell<WrappedRows>>,
    wrap: bool,
}

impl FilesTab {
    pub fn new(palette: Palette) -> FilesTab {
        FilesTab::with_runner(palette, run)
    }

    fn with_runner(palette: Palette, runner: fn(WorktreeJob) -> WorktreeAnswer) -> FilesTab {
        FilesTab {
            palette,
            view: WorktreesView::default(),
            tree_worker: WorktreeWorker::default(),
            preview_worker: WorktreeWorker::default(),
            runner,
            widgets: None,
            pending: None,
            session: None,
            seen: false,
            works: false,
            on_folder: None,
            reveal: false,
            previewed: None,
            rows: Rc::new(RefCell::new(Vec::new())),
            lines: Rc::new(RefCell::new(Vec::new())),
            lang: Rc::new(RefCell::new(None)),
            wrapped: Rc::default(),
            wrap: true,
        }
    }

    /// Whether files are being read (the window polls quickly only then).
    pub fn is_waiting(&self) -> bool {
        self.tree_worker.is_waiting() || self.preview_worker.is_waiting()
    }

    pub fn take_action(&mut self) -> Option<FilesAction> {
        self.pending.take()
    }

    pub fn session(&self) -> Option<&str> {
        self.session.as_deref()
    }

    /// The checkout shown and the file chosen in it.
    pub fn shown(&self) -> Option<(PathBuf, Option<String>)> {
        Some((self.view.browse_path()?, self.view.selected_file.clone()))
    }

    /// The button back to the changes, once it is there.
    pub fn changed_files(&self) -> Option<Id> {
        self.widgets.as_ref().map(|w| w.changed)
    }

    /// Shows the files of `session`, at work in `folder`, in the tab's place `slot`.
    pub fn open(&mut self, ui: &mut Ui, slot: Id, session: String, folder: &Path, works: bool) {
        self.forget(ui, slot);
        (self.session, self.seen, self.works) = (Some(session), true, works);
        let request = self.view.open_checkout(top_of(folder));
        self.start(ui, Some(request));
    }

    /// No session with a folder is chosen.
    pub fn leave(&mut self, ui: &mut Ui, slot: Id) {
        if self.session.is_some() || self.widgets.is_none() {
            self.forget(ui, slot);
            self.render(ui);
        }
        self.seen = true;
    }

    /// The shown session is still the chosen one. Its files are read again when its turn has ended since the last look,
    /// or when the tab was out of sight. The window calls this after every frame, so the file also follows its width here.
    pub fn went_on(&mut self, ui: &mut Ui, works: bool) {
        let again = !self.seen || (self.works && !works);
        (self.seen, self.works) = (true, works);
        if again {
            self.read_again(ui);
        }
        self.fit_file(ui, false);
    }

    /// Wraps the file to the tab again when its lines `changed`, or the tab, the zoom or the Wrap button did.
    fn fit_file(&self, ui: &mut Ui, changed: bool) {
        let Some(w) = &self.widgets else { return };
        let lines = self.lines.borrow();
        fit_list(ui, w.preview, &self.wrapped, self.wrap, code_face(lines.len()), changed, |fit| wrap_code_lines(&lines, fit));
    }

    pub fn out_of_sight(&mut self) {
        self.seen = false;
    }

    /// A run of `session` ended. Out of sight nothing is read: coming back reads anyway.
    pub fn run_ended(&mut self, ui: &mut Ui, session: Option<&str>) {
        if self.seen && self.session.is_some() && self.session.as_deref() == session {
            self.works = false;
            self.read_again(ui);
        }
    }

    /// Reads the list and the chosen file again; what is on screen stays until the answers are there.
    fn read_again(&mut self, ui: &mut Ui) {
        if let Some(checkout) = self.view.browse_path() {
            self.view.not_git = without_git(&checkout);
        }
        let (list, file) = (self.view.request_files(), self.view.request_selected_preview());
        self.start(ui, list);
        self.start(ui, file);
    }

    /// Forgets the session shown before, and what is still on its way for it.
    fn forget(&mut self, ui: &mut Ui, slot: Id) {
        self.tree_worker.cancel();
        self.preview_worker.cancel();
        self.view.close();
        (self.session, self.on_folder, self.previewed, self.reveal) = (None, None, None, false);
        let w = self.widgets.get_or_insert_with(|| {
            build(ui, slot, &self.palette, self.rows.clone(), self.lines.clone(), self.lang.clone(), self.wrapped.clone(), self.wrap)
        });
        ui.set_field_text(w.filter, "");
        ui.scroll_to_row(w.tree, 0);
    }

    fn start(&mut self, ui: &mut Ui, request: Option<WorktreeRequest>) {
        if let Some(request) = request {
            match request.job {
                WorktreeJob::ListFiles { .. } => self.tree_worker.start_with(request, self.runner),
                _ => self.preview_worker.start_with(request, self.runner),
            }
        }
        self.render(ui);
    }

    /// Takes in what was read, if it has come. True when the tab changed. The view drops an answer to an older question.
    pub fn poll(&mut self, ui: &mut Ui) -> bool {
        let answers = [self.tree_worker.poll(), self.preview_worker.poll()];
        let mut changed = false;
        for (seq, answer) in answers.into_iter().flatten() {
            self.view.take(seq, answer);
            changed = true;
        }
        if changed {
            self.render(ui);
        }
        changed
    }

    /// The tree's keys while it has the keyboard: the arrows pass over folders without opening them; Enter, Right and
    /// Left open and close the one they stand on. True when it took the key; out of sight it takes none, though the tree
    /// may still have the keyboard.
    pub fn key(&mut self, ui: &mut Ui, key: Key) -> bool {
        if !self.seen {
            return false;
        }
        let Some(tree) = self.widgets.as_ref().map(|w| w.tree) else { return false };
        let rows = self.view.tree_rows.len();
        if ui.focused != Some(tree) || rows == 0 {
            return false;
        }
        let at = ui.virtual_selected(tree);
        let to = match key {
            Key::Down => at.map_or(0, |i| i + 1),
            Key::PageDown => at.map_or(0, |i| i + TREE_ROWS),
            Key::Up => at.map_or(0, |i| i.saturating_sub(1)),
            Key::PageUp => at.map_or(0, |i| i.saturating_sub(TREE_ROWS)),
            Key::Home => 0,
            Key::End => rows - 1,
            Key::Enter | Key::Left | Key::Right => {
                let Some(i) = at.filter(|&i| i < rows) else { return false };
                let row = self.view.tree_rows[i].clone();
                let turns = match key {
                    Key::Left => row.expanded,
                    Key::Right => !row.expanded,
                    _ => true,
                };
                if row.is_dir && turns {
                    self.on_folder = Some(row.path);
                    self.reveal = true;
                    let request = self.view.activate_tree_row(i);
                    self.start(ui, request);
                }
                return true;
            }
            _ => return false,
        };
        let to = to.min(rows - 1);
        self.reveal = true;
        let row = &self.view.tree_rows[to];
        if row.is_dir {
            self.on_folder = Some(row.path.clone());
            self.render(ui);
        } else {
            self.on_folder = None;
            let request = self.view.activate_tree_row(to);
            self.start(ui, request);
        }
        true
    }

    /// Takes in an event if it is the tab's. True when it was.
    pub fn handle(&mut self, ui: &mut Ui, ev: UiEvent) -> bool {
        let Some(w) = &self.widgets else { return false };
        let (ask, changed, larger, filter, tree, preview) = (w.ask, w.changed, w.larger, w.filter, w.tree, w.preview);
        let wrap = w.wrap;
        match ev {
            UiEvent::Clicked(id) if id == changed => self.pending = Some(FilesAction::ShowChanges),
            UiEvent::Clicked(id) if id == larger => self.pending = Some(FilesAction::Larger),
            UiEvent::Clicked(id) if id == wrap => {
                self.wrap = !self.wrap;
                show_wrap(ui, wrap, self.wrap, &self.palette);
                self.fit_file(ui, false);
            }
            UiEvent::Clicked(id) if id == ask => {
                self.pending = self.view.selected_file.clone().map(|path| FilesAction::Ask { path });
            }
            UiEvent::Changed(id) if id == filter => {
                self.on_folder = None;
                self.view.set_file_filter(ui.field_text(filter).to_string());
                ui.scroll_to_row(tree, 0);
                self.render(ui);
            }
            UiEvent::Submit(id) if id == filter => {
                self.on_folder = None;
                self.reveal = true;
                let request = self.view.select_first_visible_file();
                self.start(ui, request);
            }
            // A press on a row; the keys go through `key`.
            UiEvent::Changed(id) if id == tree => {
                if let Some(row) = ui.virtual_selected(tree) {
                    self.on_folder = None;
                    let request = self.view.activate_tree_row(row);
                    self.start(ui, request);
                }
            }
            UiEvent::Changed(id) if id == preview => {}
            UiEvent::Submit(id) if id == tree || id == preview => {}
            _ => return false,
        }
        true
    }

    /// Presses the row of `path`, as a mouse does.
    #[cfg(test)]
    pub fn press(&mut self, ui: &mut Ui, path: &str) {
        let rows = &self.view.tree_rows;
        let row = rows.iter().position(|r| r.path == path).unwrap_or_else(|| panic!("{path} is not in {rows:?}"));
        let tree = self.widgets.as_ref().unwrap().tree;
        ui.select_row(tree, Some(row));
        assert!(self.handle(ui, UiEvent::Changed(tree)));
    }

    /// Shows the view as it stands.
    fn render(&mut self, ui: &mut Ui) {
        let Some(w) = &self.widgets else { return };
        let (v, p) = (&self.view, self.palette);
        let (open, total, shown) = (v.is_open(), v.file_entries.len(), v.tree_rows.len());

        let count = if !v.files_loaded {
            String::new()
        } else if v.file_filter.trim().is_empty() {
            plural(total, "file")
        } else {
            format!("{shown} of {total}")
        };
        ui.set_text(w.count, &count);
        ui.set_visible(w.ask, v.selected_file.is_some());
        ui.set_visible(w.changed, !v.not_git);
        ui.set_visible(w.larger, open);
        ui.set_visible(w.filter_row, open);

        let notice = if !open {
            Some("Choose a session to see its files.".to_string())
        } else if let Some(error) = &v.files_error {
            Some(error.clone())
        } else if !v.files_loaded {
            Some("Reading the files\u{2026}".to_string())
        } else if total == 0 {
            Some("There are no files here.".to_string())
        } else if shown == 0 {
            Some("No file matches this filter.".to_string())
        } else if v.files_truncated {
            Some(format!("There are more files. The first {total} are listed."))
        } else {
            None
        };
        let ink = if v.files_error.is_some() { p.red } else { p.body };
        set_notice_slot(ui, w.tree_notice, notice.as_deref(), TEXT_SECONDARY, ink);

        self.rows.borrow_mut().clone_from(&v.tree_rows);
        ui.set_visible(w.tree, shown > 0);
        ui.set_visible(w.tree_line, shown > 0);
        let tall = Len::Px(shown.clamp(1, TREE_ROWS) as f32 * FILE_ROW_H);
        ui.nodes[w.tree].style.h = tall;
        ui.mark_dirty(w.tree);
        ui.set_virtual_count(w.tree, shown);
        ui.refresh_virtual(w.tree);
        // Marking a row also scrolls to it: a folder opened far from the chosen file must stay where it was pressed.
        let place = match &ui.nodes[w.tree].kind {
            Kind::List { scroll, .. } => *scroll,
            _ => 0.0,
        };
        let on_folder = self.on_folder.as_deref().and_then(|f| v.tree_rows.iter().position(|r| r.is_dir && r.path == f));
        ui.select_row(w.tree, on_folder.or_else(|| v.selected_tree_row_index()));
        if !std::mem::take(&mut self.reveal) {
            if let Kind::List { scroll, .. } = &mut ui.nodes[w.tree].kind {
                *scroll = place;
            }
        }

        let chosen = v.selected_file.as_deref();
        ui.set_visible(w.file, chosen.is_some());
        ui.set_text(w.file_path, chosen.unwrap_or(""));
        let nothing: &[String] = &[];
        // While the same file is read again, what was read before stays.
        let (notice, lines, cut) = match (chosen, &v.file_preview) {
            (None, _) if shown > 0 => (Some("Choose a file to read it here."), nothing, None),
            (None, _) => (None, nothing, None),
            (Some(_), Some(file)) => match file.notice.as_deref() {
                Some(why) => (Some(why), nothing, None),
                None if file.lines.is_empty() => (Some("This file is empty."), nothing, file.truncated_note.as_deref()),
                None => (None, file.lines.as_slice(), file.truncated_note.as_deref()),
            },
            (Some(_), None) => (Some(v.preview_error.as_deref().unwrap_or("Reading the file\u{2026}")), nothing, None),
        };
        let ink = if v.preview_error.is_some() { p.red } else { p.body };
        set_notice_slot(ui, w.file_notice, notice, TEXT_SECONDARY, ink);
        ui.set_text(w.cut_text, cut.unwrap_or(""));
        ui.set_visible(w.cut_bar, cut.is_some());
        let another = self.previewed.as_deref() != chosen;
        let same_lines = self.lines.borrow().as_slice() == lines;
        if another || !same_lines {
            *self.lang.borrow_mut() = chosen.and_then(preview_syntax_lang);
            *self.lines.borrow_mut() = lines.to_vec();
            self.fit_file(ui, true);
        }
        if another {
            ui.select_row(w.preview, None);
            ui.scroll_to_row(w.preview, 0);
            self.previewed = chosen.map(str::to_string);
        }
        ui.damage_all();
    }
}

#[allow(clippy::too_many_arguments)]
fn build(
    ui: &mut Ui,
    slot: Id,
    p: &Palette,
    rows: Rc<RefCell<Vec<FileTreeRow>>>,
    lines: Rc<RefCell<Vec<String>>>,
    lang: Rc<RefCell<Option<SyntaxLang>>>,
    wrapped: Rc<RefCell<WrappedRows>>,
    wrap: bool,
) -> Widgets {
    let f = fonts();
    let wide = || Style::new().w(Len::Fill(1.0));
    let line = |ui: &mut Ui, parent: Id| ui.column(parent, wide().h(Len::Px(1.0)).fill(p.line));
    let content = ui.column(slot, wide().h(Len::Fill(1.0)));

    // As tall as the changes' header, with its button where theirs is: pressed twice, it is there and back.
    let header = ui.row(content, wide().h(Len::Px(46.0)).pad(16.0, 0.0, 12.0, 0.0).gap(10.0).cross(Align::Center));
    let count = ui.text(header, Label::new("", f.tab, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End), wide());
    let mut button = |text: &str, name: &str| {
        let style = Style::new().h(Len::Px(26.0)).pad(10.0, 0.0, 10.0, 0.0).radius(RADII.control);
        let id = ui.button(header, ghost_btn(text, f.sans_med, TEXT_UI, p.body, p), style);
        ui.set_name(id, name);
        id
    };
    let ask = button("Ask", "Ask about this file: puts its name in the message");
    let changed = button("Changed files", "Show only the files this session changed");
    let larger = button("Larger", "Show the files large");
    line(ui, content);

    let filter_row = ui.row(content, wide().pad(12.0, 8.0, 12.0, 8.0));
    let mut field = Field::new("", f.sans, TEXT_SECONDARY, p.ink).placeholder("Filter files\u{2026}", p.muted);
    field.focus_ring = false;
    let boxed = wide().h(Len::Px(28.0)).pad(8.0, 0.0, 8.0, 0.0).radius(RADII.control).fill(p.surface).border(1.0, p.line);
    let filter = ui.field(filter_row, field, boxed);
    ui.set_name(filter, "Filter this session's files");

    let tree_notice = ui.column(content, wide().pad(16.0, 8.0, 16.0, 8.0));
    let tree = ui.virtual_list(content, 0, FILE_ROW_H, make_tree_row(*p), bind_tree_row(rows, *p), wide().h(Len::Px(FILE_ROW_H)).fill(p.bg));
    ui.set_name(tree, "Files of this session");
    let tree_line = line(ui, content);

    let below = ui.column(content, wide().h(Len::Fill(1.0)).fill(p.bg));
    let file = ui.row(below, wide().h(Len::Px(30.0)).pad(16.0, 0.0, 12.0, 0.0).gap(8.0).cross(Align::Center).fill(p.surface_alt));
    let file_path = ui.text(file, Label::new("", f.tab, TEXT_SECONDARY, p.ink).ellipsis(Ellipsis::Middle), wide());
    let wrap_style = Style::new().h(Len::Px(22.0)).pad(8.0, 0.0, 8.0, 0.0).radius(RADII.badge);
    let wrap = wrap_button(ui, file, TEXT_SECONDARY, wrap_style, wrap, p);
    let file_notice = ui.column(below, wide().pad(16.0, 12.0, 16.0, 12.0));
    let cut_bar = ui.row(below, wide().h(Len::Px(28.0)).pad(16.0, 0.0, 12.0, 0.0).cross(Align::Center).fill(p.surface_alt));
    let cut_text = ui.text(cut_bar, Label::new("", f.sans, TEXT_SECONDARY, p.amber).ellipsis(Ellipsis::End), wide());
    let store: CodeRowStore = Rc::new(RefCell::new(HashMap::new()));
    let preview = ui.virtual_list(
        below,
        0,
        LINE_ROW_H,
        make_code_row(*p, store.clone()),
        bind_code_row(lines, wrapped, lang, store, *p),
        wide().h(Len::Fill(1.0)).fill(p.bg),
    );
    ui.set_name(preview, "The chosen file");
    for id in [ask, tree, tree_line, file, cut_bar] {
        ui.set_visible(id, false);
    }
    Widgets { count, ask, changed, larger, filter_row, filter, tree_notice, tree, tree_line, file, file_path, wrap, file_notice, cut_bar, cut_text, preview }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{theme_for, DARK};
    use hearth_core::git::{is_sensitive_file, FilePreview, RepoDirListing, RepoEntry};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    fn entry(path: &str) -> RepoEntry {
        let name = path.rsplit('/').next().unwrap_or(path).to_string();
        RepoEntry { name, path: path.into(), is_dir: false, size: None, status: None, sensitive: is_sensitive_file(path) }
    }

    /// Every folder holds a file named after it; the folder "slow" takes its time.
    fn fake(job: WorktreeJob) -> WorktreeAnswer {
        let of = |c: &Path| c.file_name().unwrap().to_string_lossy().into_owned();
        match job {
            WorktreeJob::ListFiles { checkout } => {
                let own = of(&checkout);
                if own == "slow" {
                    std::thread::sleep(Duration::from_millis(150));
                }
                let mut entries: Vec<RepoEntry> = (0..20).map(|i| entry(&format!("many/file-{i:02}.rs"))).collect();
                entries.push(entry("a-folder-with-a-long-name/another-folder-with-a-long-name/and-a-file-whose-name-is-long-as-well.rs"));
                entries.push(entry(&format!("{own}.rs")));
                WorktreeAnswer::FilesListed { checkout, result: Ok(RepoDirListing { entries, truncated: false }) }
            }
            WorktreeJob::ReadFile { checkout, rel } => {
                if of(&checkout) == "slow" {
                    std::thread::sleep(Duration::from_millis(150));
                }
                let text = Some(format!("// {} of {}\nfn it() {{}}\n", rel, of(&checkout)));
                let result = Ok(FilePreview { path: rel.clone(), text, binary: false, sensitive: false, truncated: false, size: 20 });
                WorktreeAnswer::FileRead { checkout, rel, result }
            }
            other => panic!("the tab never asks for {other:?}"),
        }
    }

    fn tab(runner: fn(WorktreeJob) -> WorktreeAnswer) -> (Ui, Id, FilesTab) {
        let mut ui = Ui::new(theme_for(&DARK));
        ui.size = (1020.0, 640.0);
        let root = ui.root;
        let slot = ui.column(root, Style::new().size(360.0, 560.0));
        (ui, slot, FilesTab::with_runner(DARK, runner))
    }

    fn settle(ui: &mut Ui, tab: &mut FilesTab) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while tab.is_waiting() {
            assert!(Instant::now() < deadline, "the files were read");
            if !tab.poll(ui) {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        ui.layout();
    }

    fn names(tab: &FilesTab) -> Vec<String> {
        tab.view.tree_rows.iter().map(|r| r.path.clone()).collect()
    }

    fn press(ui: &mut Ui, tab: &mut FilesTab, path: &str) {
        tab.press(ui, path);
    }

    #[test]
    fn it_lists_the_files_shows_one_and_asks_the_window() {
        let (mut ui, slot, mut tab) = tab(fake);
        tab.open(&mut ui, slot, "s".into(), Path::new("D:/code/pear"), false);
        settle(&mut ui, &mut tab);
        assert_eq!(names(&tab), ["a-folder-with-a-long-name", "many", "pear.rs"]);
        let (ask, changed, larger, preview) = {
            let w = tab.widgets.as_ref().unwrap();
            (w.ask, w.changed, w.larger, w.preview)
        };
        assert!(!ui.nodes[ask].visible, "nothing to ask about yet");
        press(&mut ui, &mut tab, "pear.rs");
        settle(&mut ui, &mut tab);
        assert_eq!(tab.lines.borrow()[0], "// pear.rs of pear");
        assert_eq!(*tab.lang.borrow(), Some(SyntaxLang::Rust));
        assert!(ui.nodes[ask].visible && ui.nodes[preview].rect.h > 200.0, "{:?}", ui.nodes[preview].rect);
        for (button, action) in [(changed, FilesAction::ShowChanges), (ask, FilesAction::Ask { path: "pear.rs".into() }), (larger, FilesAction::Larger)] {
            assert!(ui.name(button).is_some());
            assert!(tab.handle(&mut ui, UiEvent::Clicked(button)));
            assert_eq!(tab.take_action(), Some(action));
        }
        let (checkout, file) = tab.shown().unwrap();
        assert_eq!((checkout, file.as_deref()), (PathBuf::from("D:/code/pear"), Some("pear.rs")));
        assert!(!tab.handle(&mut ui, UiEvent::Clicked(slot)), "other events are not its own");
    }

    #[test]
    fn a_late_answer_of_the_session_before_is_dropped() {
        let (mut ui, slot, mut tab) = tab(fake);
        tab.open(&mut ui, slot, "first".into(), Path::new("D:/code/slow"), false);
        let late = tab.view.request_files().unwrap();
        tab.open(&mut ui, slot, "second".into(), Path::new("D:/code/pear"), false);
        settle(&mut ui, &mut tab);
        assert_eq!(tab.session(), Some("second"));
        tab.view.take(late.seq, fake(late.job));
        std::thread::sleep(Duration::from_millis(200));
        tab.poll(&mut ui);
        assert!(names(&tab).contains(&"pear.rs".to_string()) && !names(&tab).contains(&"slow.rs".to_string()));

        // The same for a file: chosen in one session, read after another was opened.
        tab.open(&mut ui, slot, "first".into(), Path::new("D:/code/slow"), false);
        settle(&mut ui, &mut tab);
        press(&mut ui, &mut tab, "slow.rs");
        let late = tab.view.request_selected_preview().unwrap();
        tab.open(&mut ui, slot, "second".into(), Path::new("D:/code/pear"), false);
        settle(&mut ui, &mut tab);
        tab.view.take(late.seq, fake(late.job));
        tab.poll(&mut ui);
        assert_eq!((tab.shown().unwrap().1, tab.lines.borrow().len()), (None, 0));
    }

    #[test]
    fn files_are_read_when_shown_and_when_a_turn_ends_and_not_on_a_clock() {
        static LISTED: AtomicUsize = AtomicUsize::new(0);
        fn counting(job: WorktreeJob) -> WorktreeAnswer {
            if matches!(job, WorktreeJob::ListFiles { .. }) {
                LISTED.fetch_add(1, Ordering::SeqCst);
            }
            fake(job)
        }
        let (mut ui, slot, mut tab) = tab(counting);
        tab.open(&mut ui, slot, "s".into(), Path::new("D:/code/pear"), true);
        settle(&mut ui, &mut tab);
        let listed = || LISTED.load(Ordering::SeqCst);
        for _ in 0..50 {
            tab.went_on(&mut ui, true);
        }
        assert!(!tab.is_waiting() && listed() == 1);

        press(&mut ui, &mut tab, "pear.rs");
        settle(&mut ui, &mut tab);
        tab.went_on(&mut ui, false);
        assert!(tab.is_waiting() && !tab.lines.borrow().is_empty(), "what is shown stays while it is read again");
        settle(&mut ui, &mut tab);
        assert_eq!((listed(), tab.shown().unwrap().1.as_deref()), (2, Some("pear.rs")));

        tab.run_ended(&mut ui, Some("another"));
        assert!(!tab.is_waiting());
        tab.run_ended(&mut ui, Some("s"));
        settle(&mut ui, &mut tab);
        assert_eq!(listed(), 3);

        tab.out_of_sight();
        tab.run_ended(&mut ui, Some("s"));
        assert!(!tab.is_waiting(), "nothing is read that nobody sees");
        tab.went_on(&mut ui, false);
        settle(&mut ui, &mut tab);
        tab.went_on(&mut ui, false);
        assert!(!tab.is_waiting());
        assert_eq!(listed(), 4);
    }

    #[test]
    fn a_folder_opens_where_it_was_pressed_and_the_keys_pass_over_folders() {
        let (mut ui, slot, mut tab) = tab(fake);
        tab.open(&mut ui, slot, "s".into(), Path::new("D:/code/pear"), false);
        settle(&mut ui, &mut tab);
        let tree = tab.widgets.as_ref().unwrap().tree;
        press(&mut ui, &mut tab, "many");
        ui.layout();
        assert_eq!(tab.view.tree_rows.len(), 23);
        assert_eq!(ui.nodes[tree].rect.h, TREE_ROWS as f32 * FILE_ROW_H, "seven rows, and the rest scrolls");
        press(&mut ui, &mut tab, "pear.rs");
        settle(&mut ui, &mut tab);
        ui.scroll_to_row(tree, 0);
        let scroll = |ui: &Ui| match &ui.nodes[tree].kind {
            Kind::List { scroll, .. } => *scroll,
            _ => panic!("a list"),
        };
        press(&mut ui, &mut tab, "a-folder-with-a-long-name");
        ui.layout();
        assert_eq!(scroll(&ui), 0.0, "it did not jump to the chosen file");

        ui.focus(Some(tree), true);
        assert!(tab.key(&mut ui, Key::Home));
        assert_eq!((ui.virtual_selected(tree), tab.view.tree_rows[0].expanded), (Some(0), true), "standing on it changes nothing");
        assert!(tab.key(&mut ui, Key::Left) && !tab.view.tree_rows[0].expanded);
        assert!(tab.key(&mut ui, Key::Down) && tab.key(&mut ui, Key::Down));
        settle(&mut ui, &mut tab);
        assert_eq!(tab.shown().unwrap().1.as_deref(), Some("many/file-00.rs"));
        assert!(tab.key(&mut ui, Key::Up) && tab.key(&mut ui, Key::Enter));
        assert_eq!(names(&tab), ["a-folder-with-a-long-name", "many", "pear.rs"]);
        ui.focus(None, false);
        assert!(!tab.key(&mut ui, Key::Down), "the keys are the tree's only while it has the keyboard");
    }

    #[test]
    fn out_of_sight_the_tree_takes_no_key() {
        let (mut ui, slot, mut tab) = tab(fake);
        tab.open(&mut ui, slot, "s".into(), Path::new("D:/code/pear"), false);
        settle(&mut ui, &mut tab);
        let tree = tab.widgets.as_ref().unwrap().tree;
        ui.focus(Some(tree), true);
        assert!(tab.key(&mut ui, Key::Home));
        tab.out_of_sight();
        assert_eq!(ui.focused, Some(tree), "the tree still has the keyboard");
        for key in [Key::Down, Key::Up, Key::Enter, Key::Left, Key::Right] {
            assert!(!tab.key(&mut ui, key), "{key:?}");
        }
        assert_eq!((ui.virtual_selected(tree), tab.view.tree_rows[0].expanded), (Some(0), false), "nothing moved or opened");
        tab.went_on(&mut ui, false);
        assert!(tab.key(&mut ui, Key::Down), "in sight again it takes them");
    }

    #[test]
    fn the_filter_finds_and_enter_shows_the_first() {
        let (mut ui, slot, mut tab) = tab(fake);
        tab.open(&mut ui, slot, "s".into(), Path::new("D:/code/pear"), false);
        settle(&mut ui, &mut tab);
        let (filter, count) = {
            let w = tab.widgets.as_ref().unwrap();
            (w.filter, w.count)
        };
        assert_eq!(ui.nodes[count].text(), "22 files");
        ui.set_field_text(filter, "FILE-07");
        assert!(tab.handle(&mut ui, UiEvent::Changed(filter)));
        assert_eq!((names(&tab), ui.nodes[count].text()), (vec!["many/file-07.rs".to_string()], "1 of 22"));
        assert!(tab.handle(&mut ui, UiEvent::Submit(filter)));
        settle(&mut ui, &mut tab);
        assert_eq!(tab.lines.borrow()[0], "// many/file-07.rs of pear");
        // Another session starts without it.
        tab.open(&mut ui, slot, "t".into(), Path::new("D:/code/plum"), false);
        assert_eq!(ui.field_text(filter), "");
    }

    #[test]
    fn a_file_that_may_hold_secrets_is_named_and_not_shown() {
        let top = std::env::temp_dir().join(format!("hearth-files-tab-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        std::fs::create_dir_all(&top).unwrap();
        std::fs::write(top.join(".env"), "TOKEN=made-up\n").unwrap();
        std::fs::write(top.join("a.txt"), "hello\n").unwrap();
        let (mut ui, slot, mut tab) = tab(run);
        tab.open(&mut ui, slot, "s".into(), &top, false);
        settle(&mut ui, &mut tab);
        press(&mut ui, &mut tab, "a.txt");
        settle(&mut ui, &mut tab);
        assert_eq!(tab.lines.borrow().as_slice(), ["hello"]);
        press(&mut ui, &mut tab, ".env");
        settle(&mut ui, &mut tab);
        let w = tab.widgets.as_ref().unwrap();
        assert!(tab.lines.borrow().is_empty() && ui.nodes[w.file_notice].visible);
        assert!(!ui.nodes[w.changed].visible, "this folder has no git, so no changes to go back to");
        let _ = std::fs::remove_dir_all(&top);
    }

    /// A long line ran out of the tab at the right.
    #[test]
    fn a_long_line_wraps_to_the_narrowest_tab_and_its_button_turns_that_off() {
        fn wordy(job: WorktreeJob) -> WorktreeAnswer {
            match job {
                WorktreeJob::ReadFile { checkout, rel } => {
                    let text = Some(format!("fn it() {{\n    let all = \"{}\";\n}}\n", "some words ".repeat(12)));
                    let result = Ok(FilePreview { path: rel.clone(), text, binary: false, sensitive: false, truncated: false, size: 20 });
                    WorktreeAnswer::FileRead { checkout, rel, result }
                }
                other => fake(other),
            }
        }
        let (mut ui, slot, mut tab) = tab(wordy);
        tab.open(&mut ui, slot, "s".into(), Path::new("D:/code/pear"), false);
        settle(&mut ui, &mut tab);
        press(&mut ui, &mut tab, "pear.rs");
        settle(&mut ui, &mut tab);
        // The window looks after every frame.
        tab.went_on(&mut ui, false);
        ui.layout();
        assert!(!tab.is_waiting(), "wrapping reads nothing again");
        let (wrap, preview) = {
            let w = tab.widgets.as_ref().unwrap();
            (w.wrap, w.preview)
        };
        let rows = tab.wrapped.clone();
        assert!(rows.borrow().rows().len() > 4, "{:?}", rows.borrow().rows());
        assert!(rows.borrow().reach(code_face(3), false) <= ui.nodes[preview].rect.w);
        let numbers: Vec<usize> = rows.borrow().rows().iter().filter_map(|r| r.line_no).collect();
        assert_eq!(numbers, [1, 2, 3], "each line has its number once");
        assert!(ui.nodes[wrap].visible && ui.nodes[wrap].rect.right() <= ui.nodes[slot].rect.right());
        assert_eq!(ui.name(wrap), Some("Wrap long lines, on"));

        assert!(tab.handle(&mut ui, UiEvent::Clicked(wrap)));
        assert_eq!((rows.borrow().rows().len(), ui.name(wrap)), (3, Some("Wrap long lines, off")));
        assert_eq!(tab.shown().unwrap().1.as_deref(), Some("pear.rs"), "the file stays");
        assert!(tab.handle(&mut ui, UiEvent::Clicked(wrap)));
        assert!(rows.borrow().rows().len() > 4);
    }

    #[test]
    fn everything_fits_in_the_narrowest_tab() {
        let (mut ui, slot, mut tab) = tab(fake);
        tab.leave(&mut ui, slot);
        ui.layout();
        assert!(ui.nodes[tab.widgets.as_ref().unwrap().tree_notice].visible);
        tab.open(&mut ui, slot, "s".into(), Path::new("D:/code/pear"), false);
        settle(&mut ui, &mut tab);
        let folder = "a-folder-with-a-long-name";
        press(&mut ui, &mut tab, folder);
        press(&mut ui, &mut tab, &format!("{folder}/another-folder-with-a-long-name"));
        press(&mut ui, &mut tab, &format!("{folder}/another-folder-with-a-long-name/and-a-file-whose-name-is-long-as-well.rs"));
        settle(&mut ui, &mut tab);
        tab.went_on(&mut ui, false);
        ui.layout();
        let outer = ui.nodes[slot].rect;
        let mut look = vec![slot];
        while let Some(id) = look.pop() {
            let n = &ui.nodes[id];
            if !n.visible || n.rect.w <= 0.0 {
                continue;
            }
            assert!(n.rect.x >= outer.x - 0.6 && n.rect.right() <= outer.right() + 0.6, "{:?} {:?} leaves {outer:?}", n.text(), n.rect);
            look.extend(&n.children);
        }
        let w = tab.widgets.as_ref().unwrap();
        assert!(ui.nodes[w.count].rect.w >= 60.0, "the count keeps room beside the three buttons");
        assert!(ui.nodes[w.wrap].rect.w > 30.0 && ui.nodes[w.file_path].rect.w > 200.0, "and so does the file's name");
        assert!(ui.nodes[w.preview].rect.h > 200.0 && ui.nodes[w.preview].rect.bottom() <= outer.bottom() + 0.6);
    }
}
