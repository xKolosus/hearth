//! The diff panel, like T3 Code's: a large dialog over the window with the per-turn filter on top, the session's
//! changed files on the left, the chosen file's syntax-colored patch on the right, and an interactive review bar
//! at the bottom to send line-pinned feedback back to the ongoing session, copy the path, or revert the file.
//! It draws a [`DiffView`] and runs its git jobs on a [`DiffWorker`]; the window only opens it, passes it events,
//! polls it, and drains [`DiffPanel::take_action`]. Its widgets are made the first time it opens, so a window that
//! never shows a diff pays nothing for it.

use crate::theme::{TEXT_TITLE, TEXT_UI, TEXT_SECONDARY};
use crate::diff_jobs::{run, run_revert, Answer, DiffWorker, Job, Request, RevertAnswer, RevertJob};
use crate::pickers::{PickItem, PickerOutcome, Pickers};
use crate::diff_view::{CommitFilter, Counts, DiffTarget, DiffView, Files, Patch};
use crate::patch_lines::{LineKind, PatchLine};
use crate::syntax::{detect_language, highlight_line, token_color, SyntaxLang};
use crate::theme::{btn, fonts, ghost_btn, Palette, RADII};
use hearth_core::git::{FileChange, Reverted, Unsaved};
use hyperpane::canvas::{Canvas, Color, Rect};
use hyperpane::text::{register_font, shape, Font, TextRun};
use hyperpane::widgets::{
    Align, Ellipsis, Field, Id, Label, Len, Paragraph, RowBind, RowMake, Split, Style, Ui, UiEvent,
};
use crate::controller::panels::DIFF_FILES;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::OnceLock;

/// Room left around the dialog, so it reads as over the window and not as a new view.
const MARGIN: f32 = 48.0;
const MIN_W: f32 = 760.0;
const MIN_H: f32 = 460.0;
/// What the changes keep beside the file list, however wide that is dragged.
const PATCH_MIN: f32 = 360.0;
const FILTER_W: f32 = 380.0;
const FILE_ROW_H: f32 = 26.0;
const LINE_ROW_H: f32 = 18.0;
/// Diff lines: code at the secondary size keeps long patches dense.
const PATCH_SIZE: f32 = TEXT_SECONDARY;
const REVIEW_CONTEXT_LINES: usize = 30;
const REVIEW_BEFORE_SELECTED: usize = 10;

/// Actions raised by the diff panel's review bar for the host window to execute.
#[derive(Debug, Clone, PartialEq)]
pub enum DiffAction {
    /// The file list was dragged to this width.
    SaveFilesWidth(f32),
    SendReview { prompt: String },
    CopyPath(PathBuf),
}

/// What the bar under the filter says about taking a file back.
#[derive(Debug, Clone, PartialEq, Default)]
enum RevertBar {
    #[default]
    Hidden,
    Ask { file: PathBuf, unsaved: Unsaved },
    /// Kept while Hearth runs, also when the panel is closed: it holds the only copy of what was thrown away.
    Done(Reverted),
    Told(String),
}

impl RevertBar {
    fn text(&self) -> String {
        match self {
            RevertBar::Hidden => String::new(),
            RevertBar::Ask { file, unsaved } => {
                let lost = match (unsaved.added, unsaved.removed) {
                    (Some(a), Some(r)) => format!("{a} added and {r} removed lines that are not committed"),
                    _ => "what is not committed".into(),
                };
                format!("Take {} back to its last commit? This throws away {lost}. You can undo it until Hearth closes.", file.display())
            }
            RevertBar::Done(done) => format!("{} is back at its last commit.", done.file.display()),
            RevertBar::Told(words) => words.clone(),
        }
    }

    /// The words on its two buttons: the one that acts, if any, and the one that only closes it.
    fn buttons(&self) -> (Option<&'static str>, &'static str) {
        match self {
            RevertBar::Ask { .. } => (Some("Revert"), "Keep my changes"),
            RevertBar::Done(_) => (Some("Undo"), "Close"),
            RevertBar::Hidden | RevertBar::Told(_) => (None, "Close"),
        }
    }
}

/// Pre-shaped syntax-colored payload for one pooled patch row canvas.
struct LineRowData {
    kind: LineKind,
    selected: bool,
    prefix: Option<(TextRun, Color)>,
    spans: Vec<(TextRun, Color)>,
}

type RowStore = Rc<RefCell<HashMap<Id, Rc<RefCell<LineRowData>>>>>;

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
    files_edge: Id,
    patch_notice: Id,
    patch_list: Id,
    cut_bar: Id,
    cut_text: Id,
    show_all: Id,
    review_hint: Id,
    review_field: Id,
    send_review: Id,
    copy_path: Id,
    revert_file: Id,
    revert_bar: Id,
    revert_text: Id,
    revert_act: Id,
    revert_close: Id,
}

pub struct DiffPanel {
    palette: Palette,
    /// The file list's chosen width, the one on screen, and the one a drag began at.
    files_w: f32,
    files_shown: f32,
    files_from: Option<f32>,
    /// How far the pointer has taken the edge since the last frame.
    files_moved: Option<f32>,
    view: DiffView,
    worker: DiffWorker,
    /// Runs a job with git; tests pass their own.
    runner: fn(Job) -> Answer,
    reverter: fn(RevertJob) -> RevertAnswer,
    reverting: Option<Receiver<RevertAnswer>>,
    revert: RevertBar,
    widgets: Option<Widgets>,
    /// The rows the two lists draw, shared with their row binders.
    files: Rc<RefCell<Vec<FileChange>>>,
    lines: Rc<RefCell<Vec<PatchLine>>>,
    active_lang: Rc<RefCell<SyntaxLang>>,
    selected_line: Rc<RefCell<Option<usize>>>,
    pending_action: Option<DiffAction>,
    /// The turn filter's list (the app's shared picker, over the dialog).
    pickers: Pickers,
}

impl DiffPanel {
    pub fn new(palette: Palette, files_w: f32) -> DiffPanel {
        DiffPanel { files_w: DIFF_FILES.clamp(files_w), ..DiffPanel::with_runner(palette, run) }
    }

    fn with_runner(palette: Palette, runner: fn(Job) -> Answer) -> DiffPanel {
        DiffPanel {
            palette,
            files_w: DIFF_FILES.default,
            files_shown: DIFF_FILES.default,
            files_from: None,
            files_moved: None,
            view: DiffView::default(),
            worker: DiffWorker::default(),
            runner,
            reverter: run_revert,
            reverting: None,
            revert: RevertBar::Hidden,
            widgets: None,
            files: Rc::new(RefCell::new(Vec::new())),
            lines: Rc::new(RefCell::new(Vec::new())),
            active_lang: Rc::new(RefCell::new(SyntaxLang::Fallback)),
            selected_line: Rc::new(RefCell::new(None)),
            pending_action: None,
            pickers: Pickers::new(palette),
        }
    }

    /// A key for the turn filter's open list (Up, Down, Enter, Home, End). True when it took the key.
    pub fn picker_key(&mut self, ui: &mut Ui, key: hyperpane::widgets::Key) -> bool {
        self.pickers.key(ui, key)
    }

    /// Closes the turn filter's list if it is open.
    pub fn close_picker(&mut self, ui: &mut Ui) {
        self.pickers.close(ui);
    }

    /// Closes the turn filter's list when another overlay opened above it.
    pub fn close_picker_if_covered(&mut self, ui: &mut Ui) -> bool {
        self.pickers.close_if_covered(ui)
    }

    /// Type-ahead in the turn filter's open list.
    pub fn picker_typed(&mut self, ui: &mut Ui, text: &str) -> bool {
        self.pickers.typed(ui, text)
    }

    #[cfg(test)]
    pub fn is_open(&self) -> bool {
        self.view.is_open()
    }

    /// Whether git is running for the panel (the window polls quickly only then).
    pub fn is_waiting(&self) -> bool {
        self.worker.is_waiting() || self.reverting.is_some()
    }

    /// Returns the next pending review/file action, if any.
    pub fn take_action(&mut self) -> Option<DiffAction> {
        self.pending_action.take()
    }

    /// Opens the panel on `target`, sized to the window, and reads its changes.
    pub fn open(&mut self, ui: &mut Ui, target: DiffTarget) {
        let root = self.ensure_widgets(ui);
        size_to_window(ui, root);
        self.set_files_width(ui, self.files_w);
        *self.selected_line.borrow_mut() = None;
        let request = self.view.open(target);
        self.forget_question();
        self.start(ui, Some(request));
        ui.open(root);
        // The file list takes the keyboard, so Up and Down move between files at once.
        if let Some(w) = &self.widgets {
            ui.focus(Some(w.file_list), false);
        }
    }

    /// Has the panel that was just opened show `path`, or say that it has no changes.
    pub fn show_file(&mut self, path: &Path) {
        self.view.show_file(path);
    }

    /// Has the panel that was just opened show what one answer changed.
    pub fn show_turn(&mut self, turn: crate::turn_log::TurnTrees) {
        self.view.show_turn(turn);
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
        let reverted = self.poll_revert(ui);
        let Some((seq, answer)) = self.worker.poll() else { return reverted };
        let next = self.view.take(seq, answer);
        self.start(ui, next);
        true
    }

    fn start_revert(&mut self, job: RevertJob) {
        if self.reverting.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let work = self.reverter;
        std::thread::spawn(move || drop(tx.send(work(job))));
        self.reverting = Some(rx);
    }

    fn poll_revert(&mut self, ui: &mut Ui) -> bool {
        let answer = match self.reverting.as_ref().map(Receiver::try_recv) {
            None | Some(Err(TryRecvError::Empty)) => return false,
            Some(Ok(answer)) => answer,
            Some(Err(TryRecvError::Disconnected)) => RevertAnswer::Refused("git ended without an answer".into()),
        };
        self.reverting = None;
        let wrote = matches!(answer, RevertAnswer::Went(_) | RevertAnswer::Undone { .. });
        self.revert = match answer {
            // Another file was chosen meanwhile, or the panel closed: the question is no longer about what is shown.
            RevertAnswer::Looked { file, .. } if self.view.chosen_path().as_ref() != Some(&file) => RevertBar::Hidden,
            RevertAnswer::Looked { file, unsaved } => RevertBar::Ask { file, unsaved },
            RevertAnswer::Went(done) => RevertBar::Done(done),
            RevertAnswer::Undone { file } => RevertBar::Told(format!("Your changes in {} are back.", file.display())),
            RevertAnswer::Refused(why) => RevertBar::Told(why),
        };
        let request = if wrote { self.view.reload() } else { None };
        self.start(ui, request);
        true
    }

    /// The bar goes, unless it holds something that can be undone here.
    fn forget_question(&mut self) {
        let undoable = matches!(&self.revert, RevertBar::Done(d) if self.view.checkout().is_none_or(|top| top == d.top));
        if !undoable {
            self.revert = RevertBar::Hidden;
        }
    }

    fn press_revert_bar(&mut self) {
        match self.revert.clone() {
            RevertBar::Ask { file, .. } => {
                if let Some(checkout) = self.view.checkout() {
                    self.start_revert(RevertJob::Go { checkout, file });
                }
            }
            RevertBar::Done(done) => self.start_revert(RevertJob::Undo(done)),
            RevertBar::Hidden | RevertBar::Told(_) => {}
        }
    }

    /// Makes the file list `w` wide, as far as its limits and the changes beside it allow.
    fn set_files_width(&mut self, ui: &mut Ui, w: f32) {
        let Some(widgets) = &self.widgets else { return };
        let dialog = (crate::theme::unzoom(ui.size.0) - 2.0 * MARGIN).max(MIN_W);
        let w = DIFF_FILES.clamp(w).min(dialog - PATCH_MIN);
        ui.nodes[widgets.file_list].style.w = Len::Px(w);
        ui.mark_dirty(widgets.file_list);
        self.files_shown = w;
    }

    /// Moves the file list's edge to where the pointer is now, once per frame while it is held.
    pub fn step_drag(&mut self, ui: &mut Ui) {
        if let Some(by) = self.files_moved.take() {
            let from = *self.files_from.get_or_insert(self.files_shown);
            self.set_files_width(ui, (from + crate::theme::unzoom(by)).max(DIFF_FILES.min));
        }
    }

    /// The file list's edge: true when the event was its.
    fn drag_files(&mut self, ui: &mut Ui, ev: UiEvent) -> bool {
        let edge = self.widgets.as_ref().map(|w| w.files_edge);
        match ev {
            UiEvent::Dragged { id, by } if Some(id) == edge => {
                self.files_moved = Some(by);
                return true;
            }
            UiEvent::DragEnded(id) if Some(id) == edge => {
                self.step_drag(ui);
                self.files_from = None;
            }
            UiEvent::Clicked(id) if Some(id) == edge => self.set_files_width(ui, DIFF_FILES.default),
            _ => return false,
        }
        self.files_w = self.files_shown;
        self.pending_action = Some(DiffAction::SaveFilesWidth(self.files_w));
        true
    }

    /// Takes in an event if it is the panel's. True when it was.
    pub fn handle(&mut self, ui: &mut Ui, ev: UiEvent) -> bool {
        if self.drag_files(ui, ev) {
            return true;
        }
        let Some(w) = &self.widgets else { return false };
        let (root, close, show_all, file_list, patch_list, filter) =
            (w.root, w.close, w.show_all, w.file_list, w.patch_list, w.filter);
        let (review_field, send_review, copy_path, revert_file) =
            (w.review_field, w.send_review, w.copy_path, w.revert_file);
        let (revert_act, revert_close) = (w.revert_act, w.revert_close);
        match self.pickers.handle(ui, &ev) {
            PickerOutcome::Changed(id) if Some(id) == filter => {
                let request = self.view.choose_filter(self.pickers.selected(id));
                if request.is_some() {
                    self.forget_question();
                    *self.selected_line.borrow_mut() = None;
                }
                self.start(ui, request);
                return true;
            }
            PickerOutcome::Ignored => {}
            _ => return true,
        }
        match ev {
            UiEvent::Closed(id) if id == root => self.closed(ui),
            UiEvent::Clicked(id) if id == close => self.close(ui),
            UiEvent::Clicked(id) if id == show_all => {
                if self.view.show_all() {
                    self.render(ui);
                }
            }
            UiEvent::Clicked(id) if id == send_review => self.submit_review(ui),
            UiEvent::Submit(id) if id == review_field => self.submit_review(ui),
            UiEvent::Clicked(id) if id == copy_path => {
                if let (Some(checkout), Some(file)) = (self.view.checkout(), self.view.chosen_path()) {
                    self.pending_action = Some(DiffAction::CopyPath(checkout.join(file)));
                }
            }
            UiEvent::Clicked(id) if id == revert_file => {
                if let (Some(checkout), Some(file)) = (self.view.checkout(), self.view.chosen_path()) {
                    self.start_revert(RevertJob::Look { checkout, file });
                }
            }
            UiEvent::Clicked(id) if id == revert_act => self.press_revert_bar(),
            UiEvent::Clicked(id) if id == revert_close => {
                if self.reverting.is_none() {
                    self.revert = RevertBar::Hidden;
                    self.render(ui);
                }
            }
            UiEvent::Changed(id) if id == file_list => {
                if let Some(index) = ui.virtual_selected(file_list) {
                    let request = self.view.choose_file(index);
                    if request.is_some() {
                        self.forget_question();
                        *self.selected_line.borrow_mut() = None;
                    }
                    self.start(ui, request);
                }
            }
            UiEvent::Changed(id) if id == patch_list => {
                self.set_selected_line(ui, ui.virtual_selected(patch_list));
            }
            UiEvent::Changed(id) if id == review_field => {}
            UiEvent::Submit(id) if id == patch_list || id == file_list => {}
            _ => return false,
        }
        true
    }

    fn set_selected_line(&mut self, ui: &mut Ui, line: Option<usize>) {
        *self.selected_line.borrow_mut() = line;
        if let Some(w) = &self.widgets {
            ui.set_text(w.review_hint, &review_hint_text(line, self.view.chosen_path().as_deref()));
            ui.refresh_virtual(w.patch_list);
        }
    }

    fn submit_review(&mut self, ui: &mut Ui) {
        let Some(file) = self.view.chosen_path() else { return };
        let Some(review_field) = self.widgets.as_ref().map(|w| w.review_field) else { return };
        let comment = ui.field_text(review_field).to_string();
        let prompt = build_review_prompt(&file, &self.lines.borrow(), *self.selected_line.borrow(), &comment);
        ui.set_field_text(review_field, "");
        self.pending_action = Some(DiffAction::SendReview { prompt });
        self.close(ui);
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
        self.pickers.close(ui);
        self.view.close();
        self.forget_question();
        self.worker.cancel();
        self.files.borrow_mut().clear();
        self.lines.borrow_mut().clear();
        *self.active_lang.borrow_mut() = SyntaxLang::Fallback;
        *self.selected_line.borrow_mut() = None;
        if let Some(w) = &self.widgets {
            ui.set_virtual_count(w.file_list, 0);
            ui.set_virtual_count(w.patch_list, 0);
            ui.set_text(w.review_hint, &review_hint_text(None, None));
        }
    }

    fn ensure_widgets(&mut self, ui: &mut Ui) -> Id {
        if let Some(w) = &self.widgets {
            return w.root;
        }
        let w = build(
            ui,
            &self.palette,
            self.files.clone(),
            self.lines.clone(),
            self.active_lang.clone(),
            self.selected_line.clone(),
        );
        let root = w.root;
        self.widgets = Some(w);
        root
    }

    /// Shows the view as it stands.
    fn render(&mut self, ui: &mut Ui) {
        let Some(w) = self.widgets.as_mut() else { return };
        ui.set_text(w.subtitle, &self.view.subtitle());

        let labels: Vec<String> = self.view.filters().iter().map(CommitFilter::label).collect();
        if labels != w.filter_labels || w.filter.is_none() {
            rebuild_filter(ui, w, &mut self.pickers, labels);
        }
        if let Some(filter) = w.filter {
            self.pickers.set_selected(ui, filter, self.view.filter());
        }

        let (act, close) = self.revert.buttons();
        ui.set_text(w.revert_text, &self.revert.text());
        ui.set_text(w.revert_act, act.unwrap_or(""));
        ui.set_visible(w.revert_act, act.is_some());
        ui.set_text(w.revert_close, close);
        ui.set_visible(w.revert_bar, self.revert != RevertBar::Hidden);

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

        let chosen_path = self.view.chosen_path();
        *self.active_lang.borrow_mut() = chosen_path.as_deref().map(detect_language).unwrap_or(SyntaxLang::Fallback);

        let (lines, cut_note) = match self.view.patch() {
            // The notice says it in words; git's own lines about a picture say nothing more.
            Patch::Ready(view) if view.is_binary() => (Vec::new(), None),
            Patch::Ready(view) => (view.shown().to_vec(), view.cut_note()),
            Patch::None | Patch::Loading | Patch::Failed(_) | Patch::Unchanged(_) => (Vec::new(), None),
        };
        let patch_notice = self.view.patch_notice();
        ui.set_text(w.patch_notice, patch_notice.as_deref().unwrap_or(""));
        ui.set_visible(w.patch_notice, patch_notice.is_some());
        let line_count = lines.len();
        *self.lines.borrow_mut() = lines;
        if self.selected_line.borrow().is_some_and(|i| i >= line_count) {
            *self.selected_line.borrow_mut() = None;
        }
        ui.set_virtual_count(w.patch_list, line_count);
        ui.refresh_virtual(w.patch_list);
        if !matches!(self.view.patch(), Patch::Ready(_)) {
            // A new patch starts at its top with no pinned line; "Show all" keeps the place.
            *self.selected_line.borrow_mut() = None;
            ui.select_row(w.patch_list, None);
            ui.scroll_to_row(w.patch_list, 0);
        }
        ui.set_text(w.cut_text, cut_note.as_deref().unwrap_or(""));
        ui.set_visible(w.cut_bar, cut_note.is_some());
        ui.set_text(w.review_hint, &review_hint_text(*self.selected_line.borrow(), chosen_path.as_deref()));
    }
}

fn review_hint_text(selected: Option<usize>, file: Option<&Path>) -> String {
    match (selected, file) {
        (Some(idx), Some(path)) => format!("Line {} selected \u{b7} {}", idx + 1, path.display()),
        (Some(idx), None) => format!("Line {} selected", idx + 1),
        (None, Some(path)) => format!("Click any line to pin context \u{b7} {}", path.display()),
        (None, None) => "Click any line to pin review context".into(),
    }
}

fn build_review_prompt(file: &Path, lines: &[PatchLine], selected: Option<usize>, comment: &str) -> String {
    let trimmed = comment.trim();
    let mut out = if trimmed.is_empty() {
        format!("Please review and refine the changes in `{}`.", file.display())
    } else {
        format!("Diff review comment for `{}`:\n{trimmed}", file.display())
    };
    if lines.is_empty() {
        return out;
    }
    let (start, end) = match selected {
        Some(idx) if idx < lines.len() => {
            out.push_str(&format!("\n\nSelected line ({}): `{}`", idx + 1, lines[idx].text));
            let start = idx.saturating_sub(REVIEW_BEFORE_SELECTED);
            let end = (start + REVIEW_CONTEXT_LINES).min(lines.len());
            (start, end)
        }
        _ => {
            let start = lines.iter().position(|l| l.kind == LineKind::Hunk).unwrap_or(0);
            let end = (start + REVIEW_CONTEXT_LINES).min(lines.len());
            (start, end)
        }
    };
    let snippet: Vec<&str> = lines[start..end].iter().map(|l| l.text.as_str()).collect();
    if !snippet.is_empty() {
        out.push_str("\n\n```diff\n");
        out.push_str(&snippet.join("\n"));
        out.push_str("\n```");
    }
    out
}

/// Makes the dialog as large as the window allows (the window may have been resized since it last opened).
fn size_to_window(ui: &mut Ui, root: Id) {
    let (width, height) = (crate::theme::unzoom(ui.size.0), crate::theme::unzoom(ui.size.1));
    let style = &mut ui.nodes[root].style;
    style.w = Len::Px((width - 2.0 * MARGIN).max(MIN_W));
    style.h = Len::Px((height - 2.0 * MARGIN).max(MIN_H));
    ui.mark_dirty(root);
}

/// The turn filter: one trigger, made the first time, whose rows follow the session's commits.
fn rebuild_filter(ui: &mut Ui, w: &mut Widgets, pickers: &mut Pickers, labels: Vec<String>) {
    let items: Vec<PickItem> = labels.iter().map(PickItem::new).collect();
    match w.filter {
        Some(filter) => pickers.set_items(ui, filter, items, 0),
        None => {
            let id = pickers.add(ui, w.filter_slot, items, 0, Len::Px(FILTER_W), "Which turn's changes to show");
            w.filter = Some(id);
        }
    }
    w.filter_labels = labels;
}

fn build(
    ui: &mut Ui,
    p: &Palette,
    files: Rc<RefCell<Vec<FileChange>>>,
    lines: Rc<RefCell<Vec<PatchLine>>>,
    active_lang: Rc<RefCell<SyntaxLang>>,
    selected_line: Rc<RefCell<Option<usize>>>,
) -> Widgets {
    let f = fonts();
    let mut overlay = crate::theme::modal_overlay();
    overlay.close_on_outside = true;
    let root = ui.overlay(
        overlay,
        Style::new().size(MIN_W, MIN_H).fill(p.surface).border(1.0, p.line).radius(RADII.composer),
    );
    ui.set_name(root, "Session changes");

    let header = ui.row(
        root,
        Style::new().w(Len::Fill(1.0)).h(Len::Px(46.0)).pad(16.0, 0.0, 12.0, 0.0).gap(10.0).cross(Align::Center),
    );
    ui.text(header, Label::new("Changes", f.sans_semi, TEXT_TITLE, p.ink), Style::new());
    let subtitle = ui.text(
        header,
        Label::new("", f.tab, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::Middle),
        Style::new().w(Len::Fill(1.0)),
    );
    let close = ui.button(
        header,
        btn("Close \u{b7} Esc", f.sans_med, TEXT_UI, p.body, p.surface_hover),
        Style::new().h(Len::Px(26.0)).pad(10.0, 0.0, 10.0, 0.0).radius(RADII.control).border(1.0, p.line),
    );
    ui.set_name(close, "Close the changes");
    divider(ui, root, p);

    let filter_row = ui.row(
        root,
        Style::new().w(Len::Fill(1.0)).h(Len::Px(42.0)).pad(16.0, 0.0, 16.0, 0.0).gap(8.0).cross(Align::Center),
    );
    ui.text(filter_row, Label::new("Turn", f.sans_med, TEXT_UI, p.muted), Style::new());
    let filter_slot = ui.row(filter_row, Style::new().cross(Align::Center));
    divider(ui, root, p);

    let revert_bar = ui.row(
        root,
        Style::new().w(Len::Fill(1.0)).pad(16.0, 8.0, 12.0, 8.0).gap(8.0).cross(Align::Center).fill(p.surface_alt),
    );
    let revert_text = ui.paragraph(revert_bar, Paragraph::new("", f.sans, TEXT_UI, p.body), Style::new().w(Len::Fill(1.0)));
    let bar_btn = Style::new().h(Len::Px(26.0)).pad(10.0, 0.0, 10.0, 0.0).radius(RADII.control).border(1.0, p.line);
    let revert_act = ui.button(revert_bar, btn("Revert", f.sans_semi, TEXT_UI, p.ink, p.surface_hover), bar_btn.clone());
    let revert_close = ui.button(revert_bar, ghost_btn("Close", f.sans_med, TEXT_UI, p.body, p), bar_btn);

    let notice = ui.paragraph(
        root,
        Paragraph::new("", f.sans, TEXT_UI, p.body),
        Style::new().w(Len::Fill(1.0)).pad(16.0, 16.0, 16.0, 16.0),
    );

    let body = ui.row(root, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)));
    let file_list = ui.virtual_list(
        body,
        0,
        FILE_ROW_H,
        make_file_row(*p),
        bind_file_row(files, *p),
        Style::new().w(Len::Px(DIFF_FILES.default)).h(Len::Fill(1.0)).fill(p.bg),
    );
    ui.set_name(file_list, "Changed files");
    let files_edge = ui.splitter(body, Split::Vertical, p.line);
    ui.set_name(files_edge, "Resize the file list");
    let patch_col = ui.column(body, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).fill(p.bg));
    let patch_notice = ui.text(
        patch_col,
        Label::new("", f.sans, TEXT_SECONDARY, p.muted),
        Style::new().w(Len::Fill(1.0)).pad(14.0, 10.0, 14.0, 10.0),
    );
    let row_store: RowStore = Rc::new(RefCell::new(HashMap::new()));
    let patch_list = ui.virtual_list(
        patch_col,
        0,
        LINE_ROW_H,
        make_line_row(*p, row_store.clone()),
        bind_line_row(lines, active_lang, selected_line, row_store, *p),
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
    let cut_text = ui.text(cut_bar, Label::new("", f.sans, TEXT_SECONDARY, p.body), Style::new().w(Len::Fill(1.0)));
    let show_all = ui.button(
        cut_bar,
        btn("Show all", f.sans_semi, TEXT_UI, p.on_accent, p.accent_hover),
        Style::new().h(Len::Px(24.0)).pad(10.0, 0.0, 10.0, 0.0).radius(RADII.control).fill(p.accent),
    );
    ui.set_name(show_all, "Show every line of the patch");

    let review_wrap = ui.column(patch_col, Style::new().w(Len::Fill(1.0)).pad(12.0, 8.0, 12.0, 12.0));
    let review_bar = ui.column(
        review_wrap,
        Style::new().w(Len::Fill(1.0)).pad(12.0, 8.0, 12.0, 8.0).gap(8.0).radius(RADII.control).fill(p.surface).border(1.0, p.line),
    );
    let review_top = ui.row(review_bar, Style::new().w(Len::Fill(1.0)).gap(8.0).cross(Align::Center));
    let review_hint = ui.text(
        review_top,
        Label::new("Click any line to pin review context", f.sans, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::Middle),
        Style::new().w(Len::Fill(1.0)),
    );
    let ghost_style = Style::new().h(Len::Px(24.0)).pad(8.0, 0.0, 8.0, 0.0).radius(RADII.control);
    let copy_path = ui.button(review_top, ghost_btn("Copy Path", f.sans_med, TEXT_UI, p.body, p), ghost_style.clone());
    ui.set_name(copy_path, "Copy the full path of this file");
    let revert_file = ui.button(review_top, ghost_btn("Revert File", f.sans_med, TEXT_UI, p.red, p), ghost_style);
    ui.set_name(revert_file, "Revert changes to this file");

    let review_row = ui.row(review_bar, Style::new().w(Len::Fill(1.0)).gap(8.0).cross(Align::Center));
    let mut field = Field::new("", f.sans, TEXT_UI, p.ink)
        .placeholder("Review this diff or selected line to send back to the session\u{2026}", p.muted);
    field.focus_ring = false;
    let review_field = ui.field(
        review_row,
        field,
        Style::new().w(Len::Fill(1.0)).h(Len::Px(32.0)).pad(10.0, 0.0, 10.0, 0.0).radius(RADII.control).fill(p.bg).border(1.0, p.line),
    );
    ui.set_name(review_field, "Diff review comment");
    let send_review = ui.button(
        review_row,
        btn("Send to Session", f.sans_semi, TEXT_UI, p.on_accent, p.accent_hover),
        Style::new().h(Len::Px(32.0)).pad(12.0, 0.0, 12.0, 0.0).radius(RADII.control).fill(p.accent),
    );
    ui.set_name(send_review, "Send diff review back to the session");

    ui.set_visible(notice, false);
    ui.set_visible(revert_bar, false);
    ui.set_visible(patch_notice, false);
    ui.set_visible(cut_bar, false);
    Widgets {
        root, subtitle, close, filter_slot, filter: None, filter_labels: Vec::new(), notice, body, file_list, files_edge,
        patch_notice, patch_list, cut_bar, cut_text, show_all, review_hint, review_field, send_review, copy_path, revert_file,
        revert_bar, revert_text, revert_act, revert_close,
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
        ui.text(inner, Label::new("", f.sans, TEXT_SECONDARY, p.body).ellipsis(Ellipsis::Middle), Style::new().w(Len::Fill(1.0)));
        ui.text(inner, Label::new("", f.tab_med, TEXT_SECONDARY, p.green), Style::new());
        ui.text(inner, Label::new("", f.tab_med, TEXT_SECONDARY, p.red), Style::new());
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

/// A patch line rendered on a Hyperpane canvas with translucent diff tint and syntax-colored spans.
fn make_line_row(p: Palette, store: RowStore) -> RowMake {
    Rc::new(move |ui: &mut Ui, row: Id| {
        let data = Rc::new(RefCell::new(LineRowData {
            kind: LineKind::Context,
            selected: false,
            prefix: None,
            spans: Vec::new(),
        }));
        store.borrow_mut().insert(row, data.clone());
        let paint = Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            let state = data.borrow();
            let fill = match state.kind {
                LineKind::Added => Some(p.green_bg.alpha(165)),
                LineKind::Removed => Some(p.red_bg.alpha(165)),
                LineKind::Hunk => Some(p.google_soft),
                LineKind::FileHeader => Some(p.surface_alt),
                LineKind::Context | LineKind::Note => None,
            };
            if let Some(bg) = fill {
                c.fill_rect(r, bg);
            }
            if state.selected {
                c.fill_rect(r, p.selection.alpha(150));
                c.fill_rect(Rect::new(r.x, r.y, 3.0 * crate::theme::zoom(), r.h), p.accent);
            }
            let font = patch_font();
            let baseline = r.y + (r.h - font.line_height(PATCH_SIZE)) * 0.5 + font.ascent(PATCH_SIZE);
            let mut x = r.x + 12.0 * crate::theme::zoom();
            if let Some((ref run, color)) = state.prefix {
                c.draw_text(run, x, baseline, color);
                x += run.width;
            }
            for (run, color) in &state.spans {
                c.draw_text(run, x, baseline, *color);
                x += run.width;
            }
        });
        ui.custom(row, paint, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)));
    })
}

fn bind_line_row(
    lines: Rc<RefCell<Vec<PatchLine>>>,
    active_lang: Rc<RefCell<SyntaxLang>>,
    selected_line: Rc<RefCell<Option<usize>>>,
    store: RowStore,
    p: Palette,
) -> RowBind {
    Rc::new(move |ui: &mut Ui, row: Id, index: usize| {
        let rows = lines.borrow();
        let Some(line) = rows.get(index) else { return };
        let Some(data) = store.borrow().get(&row).cloned() else { return };
        let display = line.display();
        let font = patch_font();
        let (prefix, spans) = match line.kind {
            LineKind::Added | LineKind::Removed | LineKind::Context => {
                let (prefix_str, rest, prefix_color) = match line.kind {
                    LineKind::Added if display.starts_with('+') => (Some("+"), &display[1..], p.green),
                    LineKind::Removed if display.starts_with('-') => (Some("-"), &display[1..], p.red),
                    LineKind::Context if display.starts_with(' ') => (Some(" "), &display[1..], p.muted),
                    _ => (None, display.as_str(), p.muted),
                };
                let prefix = prefix_str.map(|s| (shape(font, PATCH_SIZE, s), prefix_color));
                let lang = *active_lang.borrow();
                let spans = highlight_line(lang, rest)
                    .into_iter()
                    .filter(|s| !s.text.is_empty())
                    .map(|s| (shape(font, PATCH_SIZE, &s.text), token_color(s.kind, &p)))
                    .collect();
                (prefix, spans)
            }
            LineKind::Hunk | LineKind::FileHeader | LineKind::Note => {
                let (ink, _) = line_colors(line.kind, &p);
                (None, vec![(shape(font, PATCH_SIZE, &display), ink)])
            }
        };
        let mut state = data.borrow_mut();
        state.kind = line.kind;
        state.selected = *selected_line.borrow() == Some(index);
        state.prefix = prefix;
        state.spans = spans;
        drop(state);
        if let Some(&paint_id) = ui.nodes[row].children.first() {
            ui.mark_dirty(paint_id);
        }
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
#[path = "diff_panel_tests.rs"]
mod tests;
