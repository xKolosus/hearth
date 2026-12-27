//! Lightweight modal sheet for viewing and managing a project's git worktrees.
//!
//! Opens from the sidebar repo header context menu or subtle header button. All git operations run on
//! [`WorktreeWorker`] off the UI thread; the controller only opens the sheet, polls it, and executes emitted
//! [`WorktreesAction`]s.

use crate::project_picker::plural;
use crate::theme::{
    btn, fonts, ghost_btn, leading, pill, Palette, Tone, CONTROL_H_SM, LINE_UI, RADII, SCROLL_CLEARANCE,
    TEXT_SECONDARY, TEXT_TITLE, TEXT_UI,
};
use crate::worktree_jobs::{match_session, run, SessionRef, WorktreeAnswer, WorktreeJob, WorktreeRequest, WorktreeWorker};
use chrono::{DateTime, Utc};
use hearth_core::git::{CleanOutcome, Landing, WorktreeHealth};
use hearth_core::TrackedWorktree;
use hyperpane::widgets::{Align, Ellipsis, Id, Label, Len, Overlay, Paragraph, Style, Ui, UiEvent};
use std::path::PathBuf;

const MARGIN: f32 = 48.0;
const MIN_W: f32 = 580.0;
const MAX_W: f32 = 760.0;
const MIN_H: f32 = 340.0;
const MAX_H: f32 = 560.0;

/// Actions raised by the Worktrees sheet for the controller to carry out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorktreesAction {
    /// Open the existing diff panel on `checkout` (optionally focused on `file`).
    OpenChanges {
        repo_name: String,
        session_id: Option<String>,
        checkout: PathBuf,
        begun: Option<DateTime<Utc>>,
        file: Option<PathBuf>,
    },
    /// Jump to `session_id` and close the sheet.
    SelectSession(String),
    /// Start drafting a new worktree session in `repo_name`.
    NewWorktree { repo_name: String },
    /// Ask the controller to refresh the list with current DB tracked worktrees and sessions.
    Refresh { repo_root: PathBuf },
    /// Ask the controller to plan bringing `branch` from `worktree` into the default branch.
    PlanLand { worktree: PathBuf, branch: String },
    /// Ask the controller to merge `branch` from `worktree` into the default branch.
    ConfirmLand { worktree: PathBuf, branch: String, title: String },
    /// Notify the controller that a cleanup finished so it can mark SQLite, toast, and refresh.
    AfterClean { branch: String, requested_delete: bool, result: Result<CleanOutcome, String> },
    /// Notify the controller that a landing finished so it can toast and refresh.
    AfterLand { branch: String, result: Result<Landing, String> },
}

/// Concise status pill descriptor for one worktree row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusPill {
    pub text: String,
    pub tone: Tone,
}

/// Enriched row shown inside the Worktrees sheet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeRow {
    pub path: PathBuf,
    pub slug: String,
    pub branch: String,
    pub own: bool,
    pub dirty: Option<usize>,
    pub ahead: Option<usize>,
    pub behind: Option<usize>,
    pub merged: bool,
    pub linked_session_id: Option<String>,
    pub linked_session_title: Option<String>,
    pub linked_started_at: Option<DateTime<Utc>>,
    pub linked_session_active: bool,
}

impl WorktreeRow {
    pub fn from_health(w: &WorktreeHealth, sessions: &[SessionRef]) -> Self {
        let linked = match_session(w, sessions);
        Self {
            path: w.path.clone(),
            slug: w.slug.clone(),
            branch: w.branch.clone(),
            own: w.own,
            dirty: w.dirty,
            ahead: w.ahead,
            behind: w.behind,
            merged: w.merged,
            linked_session_id: linked.map(|s| s.id.clone()),
            linked_session_title: linked.map(|s| s.title.clone()),
            linked_started_at: linked.and_then(|s| s.started_at),
            linked_session_active: linked.is_some_and(|s| s.active),
        }
    }

    pub fn pills(&self) -> Vec<StatusPill> {
        status_pills(self.dirty, self.ahead, self.behind, self.merged, self.own)
    }

    pub fn can_bring_into(&self, default_branch: Option<&str>) -> bool {
        default_branch.is_some() && (self.ahead.unwrap_or(0) > 0 || self.dirty.unwrap_or(0) > 0)
    }

    pub fn land_title(&self) -> String {
        self.linked_session_title.clone().unwrap_or_else(|| self.slug.clone())
    }
}

/// Builds the concise status pills for a worktree row.
pub fn status_pills(
    dirty: Option<usize>,
    ahead: Option<usize>,
    behind: Option<usize>,
    merged: bool,
    own: bool,
) -> Vec<StatusPill> {
    let mut pills = Vec::new();
    match dirty {
        None => pills.push(StatusPill { text: "unknown".into(), tone: Tone::Idle }),
        Some(0) => {}
        Some(n) => pills.push(StatusPill { text: format!("dirty ({n})"), tone: Tone::Amber }),
    }
    if let Some(n) = ahead.filter(|&n| n > 0) {
        pills.push(StatusPill { text: format!("{n} ahead"), tone: Tone::Ember });
    }
    if let Some(n) = behind.filter(|&n| n > 0) {
        pills.push(StatusPill { text: format!("{n} behind"), tone: Tone::Neutral });
    }
    if merged {
        pills.push(StatusPill { text: "merged".into(), tone: Tone::Green });
    }
    if dirty == Some(0) && ahead == Some(0) && behind == Some(0) && !merged {
        pills.push(StatusPill { text: "clean".into(), tone: Tone::Green });
    }
    if !own {
        pills.push(StatusPill { text: "external".into(), tone: Tone::Idle });
    }
    pills
}

/// Plain summary text and pill for the project's main checkout.
pub fn main_summary(default_branch: Option<&str>, main_dirty: Option<usize>) -> (String, StatusPill) {
    let branch = default_branch.unwrap_or("Main checkout");
    let pill = match main_dirty {
        None => StatusPill { text: "unknown".into(), tone: Tone::Idle },
        Some(0) => StatusPill { text: "clean".into(), tone: Tone::Green },
        Some(n) => StatusPill { text: format!("{n} uncommitted"), tone: Tone::Amber },
    };
    (branch.to_string(), pill)
}

/// Plain explanation shown when Clean is blocked because a worktree has uncommitted changes.
pub fn dirty_clean_reason(dirty: usize) -> String {
    let what = plural(dirty, "uncommitted change");
    format!("Not cleaned: this worktree has {what}. Commit or discard them first.")
}

/// Plain toast/status message after a worktree cleanup succeeds.
pub fn format_clean_done(branch: &str, branch_deleted: bool, requested_delete: bool) -> String {
    if branch_deleted {
        format!("Cleaned worktree and deleted merged branch {branch}.")
    } else if requested_delete {
        format!("Cleaned worktree (branch {branch} kept: not merged into current checkout).")
    } else {
        format!("Cleaned worktree (branch {branch} kept).")
    }
}

/// State of the inline "Bring into <base>" preview/merge card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LandCard {
    Looking { worktree: PathBuf, branch: String },
    Planned { worktree: PathBuf, branch: String, title: String, plan: Landing },
    Bringing { worktree: PathBuf, branch: String },
    Failed { branch: String, message: String },
}

/// Pure view state for the Worktrees sheet, testable without Hyperpane.
#[derive(Default)]
pub struct WorktreesView {
    pub repo_name: String,
    pub repo_root: Option<PathBuf>,
    pub loading: bool,
    pub busy_label: Option<String>,
    pub error: Option<String>,
    pub notice: Option<String>,
    pub default_branch: Option<String>,
    pub main_dirty: Option<usize>,
    pub rows: Vec<WorktreeRow>,
    pub land_card: Option<LandCard>,
    sessions: Vec<SessionRef>,
    seq: u64,
    waiting: Option<u64>,
}

impl WorktreesView {
    pub fn is_open(&self) -> bool {
        self.repo_root.is_some()
    }

    /// True while a clean, landing preview, or merge is actively running (blocks overlapping actions).
    pub fn is_busy(&self) -> bool {
        self.busy_label.is_some()
            || matches!(self.land_card, Some(LandCard::Looking { .. } | LandCard::Bringing { .. }))
    }

    #[cfg(test)]
    pub fn is_waiting(&self) -> bool {
        self.waiting.is_some()
    }

    pub fn open(
        &mut self,
        repo_name: String,
        repo_root: PathBuf,
        tracked: Vec<TrackedWorktree>,
        sessions: Vec<SessionRef>,
    ) -> WorktreeRequest {
        self.repo_name = repo_name;
        self.repo_root = Some(repo_root.clone());
        self.loading = true;
        self.busy_label = None;
        self.error = None;
        self.notice = None;
        self.default_branch = None;
        self.main_dirty = None;
        self.rows.clear();
        self.land_card = None;
        self.sessions = sessions;
        self.request(WorktreeJob::List { repo_root, tracked })
    }

    pub fn refresh(&mut self, tracked: Vec<TrackedWorktree>, sessions: Vec<SessionRef>) -> Option<WorktreeRequest> {
        if self.is_busy() {
            return None;
        }
        let repo_root = self.repo_root.clone()?;
        self.loading = true;
        self.error = None;
        self.sessions = sessions;
        Some(self.request(WorktreeJob::List { repo_root, tracked }))
    }

    pub fn start_clean(&mut self, branch: &str) -> Option<WorktreeRequest> {
        if self.is_busy() {
            return None;
        }
        let repo_root = self.repo_root.clone()?;
        let row = self.rows.iter().find(|r| r.branch == branch)?.clone();
        if !row.own {
            self.notice = Some("Only Hearth worktrees can be cleaned from here.".into());
            return None;
        }
        if row.linked_session_active {
            self.notice = Some("Stop or wait for the active session before cleaning this worktree.".into());
            return None;
        }
        match row.dirty {
            None => {
                self.notice = Some("Could not check uncommitted files in this worktree.".into());
                return None;
            }
            Some(0) => {}
            Some(n) => {
                self.notice = Some(dirty_clean_reason(n));
                return None;
            }
        }
        self.notice = None;
        self.error = None;
        self.land_card = None;
        self.busy_label = Some(format!("Cleaning {}\u{2026}", row.branch));
        Some(self.request(WorktreeJob::Clean {
            repo_root,
            branch: row.branch,
            delete_branch: row.merged,
            force: false,
        }))
    }

    pub fn start_plan_land(&mut self, worktree: PathBuf, branch: String, store: PathBuf) -> Option<WorktreeRequest> {
        if self.is_busy() {
            return None;
        }
        self.notice = None;
        self.error = None;
        self.land_card = Some(LandCard::Looking { worktree: worktree.clone(), branch: branch.clone() });
        Some(self.request(WorktreeJob::PlanLand { worktree, store, branch }))
    }

    pub fn start_land(
        &mut self,
        worktree: PathBuf,
        branch: String,
        title: String,
        store: PathBuf,
    ) -> Option<WorktreeRequest> {
        if self.is_busy() {
            return None;
        }
        self.notice = None;
        self.error = None;
        self.land_card = Some(LandCard::Bringing { worktree: worktree.clone(), branch: branch.clone() });
        Some(self.request(WorktreeJob::Land { worktree, store, title, branch }))
    }

    pub fn dismiss_land_card(&mut self) {
        if !matches!(self.land_card, Some(LandCard::Bringing { .. })) {
            self.land_card = None;
        }
    }

    pub fn close(&mut self) {
        let seq = self.seq;
        *self = WorktreesView { seq, ..WorktreesView::default() };
    }

    pub fn take(&mut self, seq: u64, answer: WorktreeAnswer) -> Option<WorktreesAction> {
        // Mutating answers (Clean/Land) must still emit their follow-up action even if the sheet was closed.
        let is_mutating = matches!(answer, WorktreeAnswer::Cleaned { .. } | WorktreeAnswer::Landed { .. });
        if !is_mutating && (self.waiting != Some(seq) || self.repo_root.is_none()) {
            return None;
        }
        if self.waiting == Some(seq) {
            self.waiting = None;
            self.loading = false;
            self.busy_label = None;
        }
        match answer {
            WorktreeAnswer::Listed(Ok(data)) => {
                self.error = None;
                self.default_branch = data.default_branch;
                self.main_dirty = data.main_dirty;
                self.rows = data.worktrees.iter().map(|w| WorktreeRow::from_health(w, &self.sessions)).collect();
                None
            }
            WorktreeAnswer::Listed(Err(e)) => {
                self.error = Some(format!("Could not read worktrees: {e}"));
                None
            }
            WorktreeAnswer::Cleaned { branch, delete_branch, result } => {
                if self.repo_root.is_some() {
                    match &result {
                        Ok(out) => self.notice = Some(format_clean_done(&branch, out.branch_deleted, delete_branch)),
                        Err(e) => self.notice = Some(format!("Could not clean {branch}: {e}")),
                    }
                }
                Some(WorktreesAction::AfterClean { branch, requested_delete: delete_branch, result })
            }
            WorktreeAnswer::LandPlanned { branch, result } => {
                let Some(LandCard::Looking { worktree, .. }) = self.land_card.clone() else {
                    return None;
                };
                let title = self
                    .rows
                    .iter()
                    .find(|r| r.branch == branch)
                    .map(WorktreeRow::land_title)
                    .unwrap_or_else(|| branch.clone());
                self.land_card = Some(match result {
                    Ok(plan) => LandCard::Planned { worktree, branch, title, plan },
                    Err(message) => LandCard::Failed { branch, message },
                });
                None
            }
            WorktreeAnswer::Landed { branch, result } => {
                if self.repo_root.is_some() {
                    match &result {
                        Ok(plan) => {
                            self.land_card = None;
                            self.notice = Some(format!("Brought {branch} into {}.", plan.into));
                        }
                        Err(message) => {
                            self.land_card = Some(LandCard::Failed { branch: branch.clone(), message: message.clone() });
                        }
                    }
                }
                Some(WorktreesAction::AfterLand { branch, result })
            }
        }
    }

    fn request(&mut self, job: WorktreeJob) -> WorktreeRequest {
        self.seq = self.seq.wrapping_add(1);
        self.waiting = Some(self.seq);
        WorktreeRequest { seq: self.seq, job }
    }
}

/// Interactive button binding inside the dynamic body of the Worktrees sheet.
enum RowClick {
    Session(String),
    Changes(usize),
    Bring(usize),
    Clean(usize),
    LandConfirm,
    LandSeeChanges,
    LandDismiss,
}

struct Widgets {
    root: Id,
    subtitle: Id,
    refresh: Id,
    new_worktree: Id,
    close: Id,
    main_label: Id,
    main_pill_slot: Id,
    count_label: Id,
    main_changes: Id,
    notice_slot: Id,
    land_slot: Id,
    list: Id,
    clicks: Vec<(Id, RowClick)>,
}

pub struct WorktreesPanel {
    palette: Palette,
    view: WorktreesView,
    /// Read-only jobs (`List`, `PlanLand`), cancelled when the sheet closes.
    worker: WorktreeWorker,
    /// Mutating jobs (`Clean`, `Land`), kept alive even if the sheet is closed so results are never lost.
    mutating: WorktreeWorker,
    runner: fn(WorktreeJob) -> WorktreeAnswer,
    widgets: Option<Widgets>,
    pending_action: Option<WorktreesAction>,
}

impl WorktreesPanel {
    pub fn new(palette: Palette) -> Self {
        Self::with_runner(palette, run)
    }

    fn with_runner(palette: Palette, runner: fn(WorktreeJob) -> WorktreeAnswer) -> Self {
        Self {
            palette,
            view: WorktreesView::default(),
            worker: WorktreeWorker::default(),
            mutating: WorktreeWorker::default(),
            runner,
            widgets: None,
            pending_action: None,
        }
    }

    #[cfg(test)]
    pub fn is_open(&self) -> bool {
        self.view.is_open()
    }

    pub fn is_waiting(&self) -> bool {
        self.worker.is_waiting() || self.mutating.is_waiting()
    }

    pub fn repo_root(&self) -> Option<PathBuf> {
        self.view.repo_root.clone()
    }

    pub fn take_action(&mut self) -> Option<WorktreesAction> {
        self.pending_action.take()
    }

    /// Opens the sheet for `repo_name` at `repo_root` and loads its worktrees off the UI thread.
    pub fn open(
        &mut self,
        ui: &mut Ui,
        repo_name: String,
        repo_root: PathBuf,
        tracked: Vec<TrackedWorktree>,
        sessions: Vec<SessionRef>,
    ) {
        let root = self.ensure_widgets(ui);
        size_to_window(ui, root);
        let req = self.view.open(repo_name, repo_root, tracked, sessions);
        self.start(ui, Some(req));
        ui.open(root);
        if let Some(w) = &self.widgets {
            ui.focus(Some(w.close), false);
        }
    }

    /// Refreshes the open sheet's list off the UI thread.
    pub fn refresh(&mut self, ui: &mut Ui, tracked: Vec<TrackedWorktree>, sessions: Vec<SessionRef>) {
        if self.mutating.is_waiting() {
            return;
        }
        if let Some(req) = self.view.refresh(tracked, sessions) {
            self.start(ui, Some(req));
        }
    }

    /// Starts a landing preview for `worktree` off the UI thread.
    pub fn start_plan_land(&mut self, ui: &mut Ui, worktree: PathBuf, branch: String, store: PathBuf) {
        if self.mutating.is_waiting() {
            return;
        }
        let req = self.view.start_plan_land(worktree, branch, store);
        self.start(ui, req);
    }

    /// Commits and merges `branch` from `worktree` off the UI thread.
    pub fn start_land(&mut self, ui: &mut Ui, worktree: PathBuf, branch: String, title: String, store: PathBuf) {
        if self.mutating.is_waiting() {
            return;
        }
        let req = self.view.start_land(worktree, branch, title, store);
        self.start_mutating(ui, req);
    }

    /// Closes the sheet and stops waiting for read-only background git work (in-flight cleans/merges keep running).
    pub fn close(&mut self, ui: &mut Ui) {
        if let Some(w) = &self.widgets {
            ui.close(w.root);
        }
        self.closed();
    }

    /// Polls background workers (including any mutating job still finishing after the sheet closed).
    pub fn poll(&mut self, ui: &mut Ui) -> bool {
        let mut changed = false;
        if let Some((seq, answer)) = self.mutating.poll() {
            if let Some(action) = self.view.take(seq, answer) {
                self.pending_action = Some(action);
            }
            if self.view.is_open() {
                self.render(ui);
            }
            changed = true;
        }
        if let Some((seq, answer)) = self.worker.poll() {
            if let Some(action) = self.view.take(seq, answer) {
                self.pending_action = Some(action);
            }
            if self.view.is_open() {
                self.render(ui);
            }
            changed = true;
        }
        changed
    }

    /// Handles an event if it belongs to the Worktrees sheet.
    pub fn handle(&mut self, ui: &mut Ui, ev: UiEvent) -> bool {
        if !self.view.is_open() {
            return false;
        }
        let Some(w) = &self.widgets else {
            return false;
        };
        let (root, close, refresh, new_worktree, main_changes) =
            (w.root, w.close, w.refresh, w.new_worktree, w.main_changes);
        match ev {
            UiEvent::Closed(id) if id == root => {
                self.closed();
                true
            }
            UiEvent::Clicked(id) if id == close => {
                self.close(ui);
                true
            }
            UiEvent::Clicked(id) if id == refresh => {
                if !self.view.is_busy() && !self.mutating.is_waiting() {
                    if let Some(repo_root) = self.view.repo_root.clone() {
                        self.pending_action = Some(WorktreesAction::Refresh { repo_root });
                    }
                }
                true
            }
            UiEvent::Clicked(id) if id == new_worktree => {
                let repo_name = self.view.repo_name.clone();
                self.close(ui);
                self.pending_action = Some(WorktreesAction::NewWorktree { repo_name });
                true
            }
            UiEvent::Clicked(id) if id == main_changes => {
                if let Some(repo_root) = self.view.repo_root.clone() {
                    let repo_name = self.view.repo_name.clone();
                    self.close(ui);
                    self.pending_action = Some(WorktreesAction::OpenChanges {
                        repo_name,
                        session_id: None,
                        checkout: repo_root,
                        begun: None,
                        file: None,
                    });
                }
                true
            }
            UiEvent::Clicked(id) => {
                let Some(click) = w.clicks.iter().find(|(bid, _)| *bid == id).map(|(_, c)| match c {
                    RowClick::Session(sid) => RowClick::Session(sid.clone()),
                    RowClick::Changes(i) => RowClick::Changes(*i),
                    RowClick::Bring(i) => RowClick::Bring(*i),
                    RowClick::Clean(i) => RowClick::Clean(*i),
                    RowClick::LandConfirm => RowClick::LandConfirm,
                    RowClick::LandSeeChanges => RowClick::LandSeeChanges,
                    RowClick::LandDismiss => RowClick::LandDismiss,
                }) else {
                    return false;
                };
                self.handle_row_click(ui, click);
                true
            }
            _ => false,
        }
    }

    fn handle_row_click(&mut self, ui: &mut Ui, click: RowClick) {
        match click {
            RowClick::Session(sid) => {
                self.close(ui);
                self.pending_action = Some(WorktreesAction::SelectSession(sid));
            }
            RowClick::Changes(i) => {
                let Some(row) = self.view.rows.get(i).cloned() else { return };
                let repo_name = self.view.repo_name.clone();
                self.close(ui);
                self.pending_action = Some(WorktreesAction::OpenChanges {
                    repo_name,
                    session_id: row.linked_session_id,
                    checkout: row.path,
                    begun: row.linked_started_at,
                    file: None,
                });
            }
            RowClick::Bring(i) => {
                if self.view.is_busy() || self.mutating.is_waiting() {
                    return;
                }
                let Some(row) = self.view.rows.get(i).cloned() else { return };
                self.pending_action = Some(WorktreesAction::PlanLand {
                    worktree: row.path,
                    branch: row.branch,
                });
            }
            RowClick::Clean(i) => {
                if self.view.is_busy() || self.mutating.is_waiting() {
                    return;
                }
                let Some(branch) = self.view.rows.get(i).map(|r| r.branch.clone()) else { return };
                let req = self.view.start_clean(&branch);
                self.start_mutating(ui, req);
            }
            RowClick::LandConfirm => {
                if self.view.is_busy() || self.mutating.is_waiting() {
                    return;
                }
                if let Some(LandCard::Planned { worktree, branch, title, plan }) = self.view.land_card.clone() {
                    if plan.is_ready() {
                        self.pending_action = Some(WorktreesAction::ConfirmLand { worktree, branch, title });
                    }
                }
            }
            RowClick::LandSeeChanges => {
                let Some(LandCard::Planned { worktree, branch, plan, .. }) = self.view.land_card.clone() else {
                    return;
                };
                let linked = self.view.rows.iter().find(|r| r.branch == branch).cloned();
                let file = plan.clashes.first().map(|f| worktree.join(f));
                let repo_name = self.view.repo_name.clone();
                self.close(ui);
                self.pending_action = Some(WorktreesAction::OpenChanges {
                    repo_name,
                    session_id: linked.as_ref().and_then(|r| r.linked_session_id.clone()),
                    checkout: worktree,
                    begun: linked.and_then(|r| r.linked_started_at),
                    file,
                });
            }
            RowClick::LandDismiss => {
                self.view.dismiss_land_card();
                self.render(ui);
            }
        }
    }

    fn closed(&mut self) {
        self.worker.cancel();
        self.view.close();
        if let Some(w) = &mut self.widgets {
            w.clicks.clear();
        }
    }

    fn start(&mut self, ui: &mut Ui, request: Option<WorktreeRequest>) {
        if let Some(request) = request {
            self.worker.start_with(request, self.runner);
        }
        self.render(ui);
    }

    fn start_mutating(&mut self, ui: &mut Ui, request: Option<WorktreeRequest>) {
        if let Some(request) = request {
            self.mutating.start_with(request, self.runner);
        }
        self.render(ui);
    }

    fn ensure_widgets(&mut self, ui: &mut Ui) -> Id {
        if let Some(w) = &self.widgets {
            return w.root;
        }
        let w = build(ui, &self.palette);
        let root = w.root;
        self.widgets = Some(w);
        root
    }

    fn render(&mut self, ui: &mut Ui) {
        let Some(w) = self.widgets.as_mut() else { return };
        let p = self.palette;
        let f = fonts();
        w.clicks.clear();

        let sub = match self.view.default_branch.as_deref() {
            Some(base) => format!("{} \u{b7} {base}", self.view.repo_name),
            None => self.view.repo_name.clone(),
        };
        ui.set_text(w.subtitle, &sub);

        let (main_branch, main_pill) = main_summary(self.view.default_branch.as_deref(), self.view.main_dirty);
        ui.set_text(w.main_label, &main_branch);
        ui.clear(w.main_pill_slot);
        if !self.view.loading && self.view.error.is_none() {
            pill(ui, w.main_pill_slot, main_pill.tone, &main_pill.text, &p);
        }
        let count_text = if self.view.loading {
            "Checking\u{2026}".to_string()
        } else if self.view.rows.is_empty() {
            "No extra worktrees".to_string()
        } else {
            plural(self.view.rows.len(), "worktree")
        };
        ui.set_text(w.count_label, &count_text);

        let notice = self
            .view
            .busy_label
            .as_deref()
            .or(self.view.error.as_deref())
            .or(self.view.notice.as_deref());
        ui.clear(w.notice_slot);
        ui.set_visible(w.notice_slot, notice.is_some());
        if let Some(text) = notice {
            let color = if self.view.error.is_some() {
                p.red
            } else if self.view.notice.is_some() {
                p.amber
            } else {
                p.muted
            };
            ui.paragraph(
                w.notice_slot,
                Paragraph::new(text, f.sans, TEXT_SECONDARY, color).leading(leading(f.sans, LINE_UI)),
                Style::new().w(Len::Fill(1.0)),
            );
        }

        ui.clear(w.land_slot);
        let has_land = self.view.land_card.is_some();
        ui.set_visible(w.land_slot, has_land);
        if let Some(card) = &self.view.land_card {
            render_land_card(ui, w.land_slot, card, &mut w.clicks, &p);
        }

        ui.clear(w.list);
        if self.view.loading && self.view.rows.is_empty() {
            ui.text(
                w.list,
                Label::new("Checking worktrees\u{2026}", f.sans, TEXT_UI, p.muted),
                Style::new().pad(12.0, 14.0, 12.0, 14.0),
            );
            ui.damage_all();
            return;
        }
        if self.view.rows.is_empty() && self.view.error.is_none() {
            let msg = format!(
                "No extra worktrees for {}. Use New worktree to run another task in its own folder.",
                self.view.repo_name
            );
            ui.paragraph(
                w.list,
                Paragraph::new(&msg, f.sans, TEXT_UI, p.muted).leading(leading(f.sans, LINE_UI)),
                Style::new().w(Len::Fill(1.0)).pad(12.0, 16.0, 12.0, 16.0),
            );
            ui.damage_all();
            return;
        }

        let base = self.view.default_branch.as_deref();
        let busy = self.view.is_busy() || self.mutating.is_waiting();
        for (idx, row) in self.view.rows.iter().enumerate() {
            let card = ui.column(
                w.list,
                Style::new()
                    .w(Len::Fill(1.0))
                    .pad(12.0, 10.0, 12.0, 10.0)
                    .gap(6.0)
                    .radius(RADII.control)
                    .fill(p.bg)
                    .border(1.0, p.line),
            );

            // Row 1: slug, branch (when distinct), status pills.
            let top = ui.row(
                card,
                Style::new().w(Len::Fill(1.0)).gap(8.0).cross(Align::Center),
            );
            ui.text(
                top,
                Label::new(&row.slug, f.sans_semi, TEXT_UI, p.ink).ellipsis(Ellipsis::End),
                Style::new(),
            );
            if row.branch != row.slug {
                ui.text(
                    top,
                    Label::new(&row.branch, f.tab, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::Middle),
                    Style::new().w(Len::Fill(1.0)),
                );
            } else {
                ui.row(top, Style::new().w(Len::Fill(1.0)));
            }
            for sp in row.pills() {
                pill(ui, top, sp.tone, &sp.text, &p);
            }

            // Row 2: linked session link on left, per-row actions on right.
            let bottom = ui.row(
                card,
                Style::new().w(Len::Fill(1.0)).gap(8.0).cross(Align::Center),
            );
            if let (Some(sid), Some(title)) = (&row.linked_session_id, &row.linked_session_title) {
                let mut ses_btn = ghost_btn(title, f.sans, TEXT_SECONDARY, p.accent, &p);
                ses_btn.label = ses_btn.label.align(Align::Start).ellipsis(Ellipsis::End);
                let btn_id = ui.button(
                    bottom,
                    ses_btn,
                    Style::new()
                        .w(Len::Fill(1.0))
                        .h(Len::Px(CONTROL_H_SM))
                        .pad(4.0, 0.0, 6.0, 0.0)
                        .radius(RADII.badge),
                );
                ui.set_name(btn_id, &format!("Open session {title}"));
                w.clicks.push((btn_id, RowClick::Session(sid.clone())));
            } else {
                ui.text(
                    bottom,
                    Label::new("No linked session", f.sans, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End),
                    Style::new().w(Len::Fill(1.0)),
                );
            }

            let actions = ui.row(bottom, Style::new().gap(6.0).cross(Align::Center));
            let changes_btn = ui.button(
                actions,
                btn("Changes", f.sans_med, TEXT_SECONDARY, p.body, p.surface_hover),
                Style::new()
                    .h(Len::Px(CONTROL_H_SM))
                    .pad(10.0, 0.0, 10.0, 0.0)
                    .radius(RADII.badge)
                    .fill(p.surface)
                    .border(1.0, p.line),
            );
            ui.set_name(changes_btn, &format!("Show changes in {}", row.slug));
            w.clicks.push((changes_btn, RowClick::Changes(idx)));

            if row.can_bring_into(base) && !busy {
                if let Some(into) = base {
                    let label = format!("Bring into {into}");
                    let bring_btn = ui.button(
                        actions,
                        btn(&label, f.sans_med, TEXT_SECONDARY, p.on_accent, p.accent_hover),
                        Style::new()
                            .h(Len::Px(CONTROL_H_SM))
                            .pad(10.0, 0.0, 10.0, 0.0)
                            .radius(RADII.badge)
                            .fill(p.accent),
                    );
                    ui.set_name(bring_btn, &format!("{label} from {}", row.slug));
                    w.clicks.push((bring_btn, RowClick::Bring(idx)));
                }
            }

            if row.own && !busy {
                let blocked_reason = if row.linked_session_active {
                    Some("A session is running in this worktree.".to_string())
                } else {
                    match row.dirty {
                        None => Some("Could not check uncommitted files.".to_string()),
                        Some(0) => None,
                        Some(n) => Some(dirty_clean_reason(n)),
                    }
                };
                let clean_btn = ui.button(
                    actions,
                    ghost_btn("Clean", f.sans_med, TEXT_SECONDARY, if blocked_reason.is_some() { p.muted } else { p.body }, &p),
                    Style::new()
                        .h(Len::Px(CONTROL_H_SM))
                        .pad(10.0, 0.0, 10.0, 0.0)
                        .radius(RADII.badge)
                        .border(1.0, p.line),
                );
                let name = if let Some(ref why) = blocked_reason {
                    format!("Clean {} blocked: {why}", row.slug)
                } else if row.merged {
                    format!("Clean {} and delete merged branch", row.slug)
                } else {
                    format!("Clean {} and keep branch", row.slug)
                };
                ui.set_name(clean_btn, &name);
                w.clicks.push((clean_btn, RowClick::Clean(idx)));
            }

            if row.own {
                let inline_hint = if row.linked_session_active {
                    Some("Stop or wait for the active session before cleaning.")
                } else if row.dirty.is_none() {
                    Some("Could not check uncommitted files in this worktree.")
                } else if row.dirty.is_some_and(|n| n > 0) {
                    Some("Commit or discard uncommitted changes before cleaning.")
                } else {
                    None
                };
                if let Some(hint) = inline_hint {
                    ui.text(
                        card,
                        Label::new(hint, f.sans, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End),
                        Style::new().w(Len::Fill(1.0)),
                    );
                }
            }
        }
        ui.damage_all();
    }
}

fn render_land_card(ui: &mut Ui, parent: Id, card: &LandCard, clicks: &mut Vec<(Id, RowClick)>, p: &Palette) {
    let f = fonts();
    let box_id = ui.column(
        parent,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(12.0, 10.0, 12.0, 10.0)
            .gap(6.0)
            .radius(RADII.control)
            .fill(p.surface_alt)
            .border(1.0, p.line),
    );
    match card {
        LandCard::Looking { branch, .. } => {
            ui.text(
                box_id,
                Label::new(&format!("Checking what {branch} would change\u{2026}"), f.sans, TEXT_UI, p.muted),
                Style::new(),
            );
        }
        LandCard::Bringing { branch, .. } => {
            ui.text(
                box_id,
                Label::new(&format!("Bringing {branch} in\u{2026}"), f.sans, TEXT_UI, p.muted),
                Style::new(),
            );
        }
        LandCard::Failed { branch, message } => {
            ui.text(
                box_id,
                Label::new(&format!("Could not bring in {branch}"), f.sans_semi, TEXT_UI, p.red),
                Style::new(),
            );
            ui.paragraph(
                box_id,
                Paragraph::new(message, f.sans, TEXT_SECONDARY, p.body).leading(leading(f.sans, LINE_UI)),
                Style::new().w(Len::Fill(1.0)),
            );
            let row = ui.row(box_id, Style::new().w(Len::Fill(1.0)).main(Align::End));
            let close = ui.button(
                row,
                ghost_btn("Close", f.sans_med, TEXT_SECONDARY, p.body, p),
                Style::new().h(Len::Px(CONTROL_H_SM)).pad(10.0, 0.0, 10.0, 0.0).radius(RADII.badge).border(1.0, p.line),
            );
            ui.set_name(close, "Dismiss merge notice");
            clicks.push((close, RowClick::LandDismiss));
        }
        LandCard::Planned { branch, plan, .. } => {
            ui.text(
                box_id,
                Label::new(&format!("Bring {branch} into {}?", plan.into), f.sans_semi, TEXT_UI, p.ink),
                Style::new(),
            );
            let mut summary = vec![plural(plan.files.len(), "file")];
            if plan.uncommitted > 0 {
                summary.push(format!("{} will be committed first", plural(plan.uncommitted, "uncommitted file")));
            }
            if plan.commits > 0 {
                summary.push(format!("{} ahead", plural(plan.commits, "commit")));
            }
            if plan.newer > 0 {
                summary.push(format!("{} newer on {}", plan.newer, plan.into));
            }
            ui.paragraph(
                box_id,
                Paragraph::new(&summary.join(" \u{b7} "), f.sans, TEXT_SECONDARY, p.body).leading(leading(f.sans, LINE_UI)),
                Style::new().w(Len::Fill(1.0)),
            );
            if let Some(why) = &plan.blocked {
                ui.paragraph(
                    box_id,
                    Paragraph::new(why, f.sans, TEXT_SECONDARY, p.amber).leading(leading(f.sans, LINE_UI)),
                    Style::new().w(Len::Fill(1.0)),
                );
            }
            if !plan.clashes.is_empty() {
                let clash_msg = format!("Changes clash in: {}", plan.clashes.join(", "));
                ui.paragraph(
                    box_id,
                    Paragraph::new(&clash_msg, f.sans, TEXT_SECONDARY, p.red).leading(leading(f.sans, LINE_UI)),
                    Style::new().w(Len::Fill(1.0)),
                );
            }
            let row = ui.row(box_id, Style::new().w(Len::Fill(1.0)).gap(8.0).main(Align::End).cross(Align::Center));
            let see = ui.button(
                row,
                ghost_btn("See changes", f.sans_med, TEXT_SECONDARY, p.body, p),
                Style::new().h(Len::Px(CONTROL_H_SM)).pad(10.0, 0.0, 10.0, 0.0).radius(RADII.badge).border(1.0, p.line),
            );
            ui.set_name(see, "See changes before merging");
            clicks.push((see, RowClick::LandSeeChanges));
            let cancel = ui.button(
                row,
                ghost_btn("Not now", f.sans_med, TEXT_SECONDARY, p.body, p),
                Style::new().h(Len::Px(CONTROL_H_SM)).pad(10.0, 0.0, 10.0, 0.0).radius(RADII.badge),
            );
            ui.set_name(cancel, "Cancel bringing in");
            clicks.push((cancel, RowClick::LandDismiss));
            if plan.is_ready() {
                let label = format!("Bring into {}", plan.into);
                let confirm = ui.button(
                    row,
                    btn(&label, f.sans_semi, TEXT_SECONDARY, p.on_accent, p.accent_hover),
                    Style::new().h(Len::Px(CONTROL_H_SM)).pad(12.0, 0.0, 12.0, 0.0).radius(RADII.badge).fill(p.accent),
                );
                ui.set_name(confirm, &format!("Confirm {label}"));
                clicks.push((confirm, RowClick::LandConfirm));
            }
        }
    }
}

fn size_to_window(ui: &mut Ui, root: Id) {
    let width = crate::theme::unzoom(ui.size.0);
    let height = crate::theme::unzoom(ui.size.1);
    let style = &mut ui.nodes[root].style;
    style.w = Len::Px((width - 2.0 * MARGIN).clamp(MIN_W, MAX_W));
    style.h = Len::Px((height - 2.0 * MARGIN).clamp(MIN_H, MAX_H));
    ui.mark_dirty(root);
}

fn divider(ui: &mut Ui, parent: Id, p: &Palette) {
    ui.column(parent, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));
}

fn build(ui: &mut Ui, p: &Palette) -> Widgets {
    let f = fonts();
    let mut overlay = Overlay::dialog();
    overlay.close_on_outside = true;
    let root = ui.overlay(
        overlay,
        Style::new().size(MAX_W, MAX_H).fill(p.surface).border(1.0, p.line).radius(RADII.composer),
    );
    ui.set_name(root, "Project worktrees");

    // Header
    let header = ui.row(
        root,
        Style::new().w(Len::Fill(1.0)).h(Len::Px(46.0)).pad(16.0, 0.0, 12.0, 0.0).gap(8.0).cross(Align::Center),
    );
    ui.text(header, Label::new("Worktrees", f.sans_semi, TEXT_TITLE, p.ink), Style::new());
    let subtitle = ui.text(
        header,
        Label::new("", f.tab, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End),
        Style::new().w(Len::Fill(1.0)),
    );
    let refresh = ui.button(
        header,
        ghost_btn("Refresh", f.sans_med, TEXT_SECONDARY, p.body, p),
        Style::new().h(Len::Px(CONTROL_H_SM)).pad(10.0, 0.0, 10.0, 0.0).radius(RADII.control).border(1.0, p.line),
    );
    ui.set_name(refresh, "Refresh worktrees");
    let new_worktree = ui.button(
        header,
        btn("New worktree", f.sans_med, TEXT_SECONDARY, p.on_accent, p.accent_hover),
        Style::new().h(Len::Px(CONTROL_H_SM)).pad(10.0, 0.0, 10.0, 0.0).radius(RADII.control).fill(p.accent),
    );
    ui.set_name(new_worktree, "New worktree in this project");
    let close = ui.button(
        header,
        btn("Close \u{b7} Esc", f.sans_med, TEXT_UI, p.body, p.surface_hover),
        Style::new().h(Len::Px(CONTROL_H_SM)).pad(10.0, 0.0, 10.0, 0.0).radius(RADII.control).border(1.0, p.line),
    );
    ui.set_name(close, "Close worktrees");
    divider(ui, root, p);

    // Summary row for main checkout
    let summary = ui.row(
        root,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(40.0))
            .pad(16.0, 0.0, 16.0, 0.0)
            .gap(8.0)
            .cross(Align::Center)
            .fill(p.surface_alt),
    );
    ui.text(summary, Label::new("Main", f.sans_med, TEXT_SECONDARY, p.muted), Style::new());
    let main_label = ui.text(summary, Label::new("", f.tab, TEXT_UI, p.ink), Style::new());
    let main_pill_slot = ui.row(summary, Style::new().cross(Align::Center));
    let count_label = ui.text(
        summary,
        Label::new("", f.sans, TEXT_SECONDARY, p.muted).align(Align::End),
        Style::new().w(Len::Fill(1.0)),
    );
    let main_changes = ui.button(
        summary,
        btn("Changes", f.sans_med, TEXT_SECONDARY, p.body, p.surface_hover),
        Style::new()
            .h(Len::Px(CONTROL_H_SM))
            .pad(10.0, 0.0, 10.0, 0.0)
            .radius(RADII.badge)
            .fill(p.surface)
            .border(1.0, p.line),
    );
    ui.set_name(main_changes, "Show changes in main checkout");
    divider(ui, root, p);

    let notice_slot = ui.column(
        root,
        Style::new().w(Len::Fill(1.0)).pad(16.0, 8.0, 16.0, 0.0),
    );

    let land_slot = ui.column(
        root,
        Style::new().w(Len::Fill(1.0)).pad(16.0, 10.0, 16.0, 0.0),
    );

    let list = ui.list(
        root,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Fill(1.0))
            .pad(16.0, 12.0, 16.0 + SCROLL_CLEARANCE, 12.0)
            .gap(8.0),
    );
    ui.set_name(list, "Worktrees list");

    Widgets {
        root,
        subtitle,
        refresh,
        new_worktree,
        close,
        main_label,
        main_pill_slot,
        count_label,
        main_changes,
        notice_slot,
        land_slot,
        list,
        clicks: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{theme_for, DARK};
    use hearth_core::git::ProjectWorktrees;
    use std::time::{Duration, Instant};

    fn sample_session(id: &str, cwd: &str, title: &str, ts: i64, active: bool) -> SessionRef {
        let at = DateTime::<Utc>::from_timestamp(ts, 0);
        SessionRef {
            id: id.into(),
            title: title.into(),
            cwd: Some(PathBuf::from(cwd)),
            started_at: at,
            updated_at: at,
            active,
        }
    }

    fn wt(
        slug: &str,
        own: bool,
        dirty: Option<usize>,
        ahead: Option<usize>,
        behind: Option<usize>,
        merged: bool,
    ) -> WorktreeHealth {
        WorktreeHealth {
            path: PathBuf::from(format!("D:/wt/{slug}")),
            slug: slug.into(),
            branch: if own { format!("hearth/{slug}") } else { slug.into() },
            own,
            dirty,
            ahead,
            behind,
            merged,
            session_id: None,
        }
    }

    #[test]
    fn status_pills_and_main_summary_read_plainly() {
        let clean = status_pills(Some(0), Some(0), Some(0), false, true);
        assert_eq!(clean, vec![StatusPill { text: "clean".into(), tone: Tone::Green }]);

        let unknown = status_pills(None, None, None, false, true);
        assert_eq!(unknown, vec![StatusPill { text: "unknown".into(), tone: Tone::Idle }]);

        let mixed = status_pills(Some(2), Some(3), Some(1), false, false);
        let texts: Vec<&str> = mixed.iter().map(|p| p.text.as_str()).collect();
        assert_eq!(texts, vec!["dirty (2)", "3 ahead", "1 behind", "external"]);

        let merged = status_pills(Some(0), Some(0), Some(0), true, true);
        assert_eq!(merged, vec![StatusPill { text: "merged".into(), tone: Tone::Green }]);

        let (label, pill) = main_summary(Some("main"), Some(0));
        assert_eq!(label, "main");
        assert_eq!(pill, StatusPill { text: "clean".into(), tone: Tone::Green });

        let (label, pill) = main_summary(None, Some(4));
        assert_eq!(label, "Main checkout");
        assert_eq!(pill, StatusPill { text: "4 uncommitted".into(), tone: Tone::Amber });

        let (_, unk_pill) = main_summary(Some("main"), None);
        assert_eq!(unk_pill, StatusPill { text: "unknown".into(), tone: Tone::Idle });
    }

    #[test]
    fn clean_guards_dirty_active_and_external_and_deletes_only_merged_branches() {
        let mut view = WorktreesView::default();
        let req = view.open(
            "demo".into(),
            PathBuf::from("D:/code/demo"),
            Vec::new(),
            vec![
                sample_session("s1", "D:/wt/merged-wt", "Merged task", 10, false),
                sample_session("s2", "D:/wt/live-wt", "Running task", 20, true),
            ],
        );
        view.take(
            req.seq,
            WorktreeAnswer::Listed(Ok(ProjectWorktrees {
                default_branch: Some("main".into()),
                main_dirty: Some(0),
                worktrees: vec![
                    wt("dirty-wt", true, Some(3), Some(1), Some(0), false),
                    wt("live-wt", true, Some(0), Some(0), Some(0), false),
                    wt("ext-wt", false, Some(0), Some(0), Some(0), false),
                    wt("unmerged-wt", true, Some(0), Some(2), Some(0), false),
                    wt("merged-wt", true, Some(0), Some(0), Some(0), true),
                ],
            })),
        );

        assert!(view.start_clean("hearth/dirty-wt").is_none());
        assert!(view.notice.as_deref().is_some_and(|n| n.contains("3 uncommitted changes")));

        assert!(view.start_clean("hearth/live-wt").is_none());
        assert!(view.notice.as_deref().is_some_and(|n| n.contains("active session")));

        assert!(view.start_clean("ext-wt").is_none());
        assert!(view.notice.as_deref().is_some_and(|n| n.contains("Only Hearth worktrees")));

        let keep_req = view.start_clean("hearth/unmerged-wt").expect("unmerged clean allowed");
        assert!(view.is_busy(), "busy while cleaning blocks overlapping actions");
        assert!(view.start_clean("hearth/merged-wt").is_none(), "cannot overlap two cleans");
        match keep_req.job {
            WorktreeJob::Clean { delete_branch, force, .. } => {
                assert!(!delete_branch);
                assert!(!force);
            }
            other => panic!("unexpected job: {other:?}"),
        }
        // Finish first clean before starting second.
        view.busy_label = None;
        view.waiting = None;

        let del_req = view.start_clean("hearth/merged-wt").expect("merged clean allowed");
        match del_req.job {
            WorktreeJob::Clean { delete_branch, force, .. } => {
                assert!(delete_branch);
                assert!(!force);
            }
            other => panic!("unexpected job: {other:?}"),
        }

        assert!(format_clean_done("hearth/merged-wt", true, true).contains("deleted merged branch"));
        assert!(format_clean_done("hearth/merged-wt", false, true).contains("not merged into current checkout"));
        assert!(format_clean_done("hearth/unmerged-wt", false, false).contains("kept"));
    }

    #[test]
    fn stale_answers_are_ignored_and_bring_into_requires_base_and_changes() {
        let mut view = WorktreesView::default();
        let req1 = view.open("demo".into(), PathBuf::from("D:/code/demo"), Vec::new(), Vec::new());
        let req2 = view.refresh(Vec::new(), Vec::new()).expect("refresh");
        assert!(view.take(req1.seq, WorktreeAnswer::Listed(Err("stale".into()))).is_none());
        assert!(view.is_waiting());

        view.take(
            req2.seq,
            WorktreeAnswer::Listed(Ok(ProjectWorktrees {
                default_branch: Some("main".into()),
                main_dirty: Some(0),
                worktrees: vec![
                    wt("idle", true, Some(0), Some(0), Some(0), false),
                    wt("ahead", true, Some(0), Some(2), Some(0), false),
                ],
            })),
        );
        assert!(!view.is_waiting());
        assert!(!view.rows[0].can_bring_into(view.default_branch.as_deref()));
        assert!(view.rows[1].can_bring_into(view.default_branch.as_deref()));
        assert!(!view.rows[1].can_bring_into(None));
    }

    #[test]
    fn panel_opens_polls_worker_and_closes_cleanly() {
        fn fake_runner(job: WorktreeJob) -> WorktreeAnswer {
            match job {
                WorktreeJob::List { .. } => WorktreeAnswer::Listed(Ok(ProjectWorktrees {
                    default_branch: Some("main".into()),
                    main_dirty: Some(1),
                    worktrees: vec![wt("feat", true, Some(0), Some(1), Some(0), false)],
                })),
                other => WorktreeAnswer::Listed(Err(format!("unexpected: {other:?}"))),
            }
        }

        let mut ui = Ui::new(theme_for(&DARK));
        ui.size = (1020.0, 640.0);
        let mut panel = WorktreesPanel::with_runner(DARK, fake_runner);
        panel.open(
            &mut ui,
            "demo".into(),
            PathBuf::from("D:/code/demo"),
            Vec::new(),
            vec![sample_session("s1", "D:/wt/feat", "Build feature", 50, false)],
        );
        assert!(panel.is_open());
        assert!(panel.is_waiting());

        let deadline = Instant::now() + Duration::from_secs(5);
        while !panel.poll(&mut ui) {
            assert!(Instant::now() < deadline, "worker did not answer");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!panel.is_waiting());
        assert_eq!(panel.view.rows.len(), 1);
        assert_eq!(panel.view.rows[0].linked_session_id.as_deref(), Some("s1"));

        panel.close(&mut ui);
        assert!(!panel.is_open());
    }
}
