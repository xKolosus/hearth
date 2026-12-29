//! Unified modal **Project** sheet (`Files` | `Changes` | `Worktrees`) for one repository.
//!
//! Opens from the sidebar repo header (`⎇` button) or context menu (`Project & Worktrees…`). All git and file IO
//! runs on [`WorktreeWorker`] threads off the UI thread; the controller only opens the sheet, polls it, and
//! executes emitted [`WorktreesAction`]s.

use crate::patch_lines::{
    classify, fit_list, show_wrap, wrap_button, wrap_code_lines, wrap_patch_lines, CodeFace, LineKind, PatchLine, WrappedRows,
};
use crate::project_picker::plural;
use crate::syntax::{detect_language, token_color, SyntaxLang};
use crate::theme::{
    btn, fonts, ghost_btn, leading, modal_overlay, pill, Palette, Tone, CONTROL_H_SM, LINE_UI, RADII,
    SCROLL_CLEARANCE, TEXT_SECONDARY, TEXT_TITLE, TEXT_UI,
};
use crate::worktree_jobs::{
    match_session, run, ChangeChecks, LoadedChanges, SessionRef, WorktreeAnswer, WorktreeJob, WorktreeRequest, WorktreeWorker,
    DESKTOP_PREVIEW_BYTES,
};
use chrono::{DateTime, Utc};
use hearth_core::git::{
    is_in_repo, CleanOutcome, FileChange, FilePreview, FileStatus, Landing, ProjectWorktrees, RepoEntry, WorktreeHealth,
};
use hearth_core::{HearthPaths, TrackedWorktree};
use hyperpane::canvas::{Canvas, Color, Rect};
use hyperpane::text::{register_font, shape, Font, TextRun};
use hyperpane::widgets::{
    Align, Ellipsis, Field, Id, Label, Len, Paragraph, RowBind, RowMake, Split, Style, Ui, UiEvent,
};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::OnceLock;

const STILL_CHECKING: &str = "Hearth still looks for uncommitted files here.";
const MARGIN: f32 = 44.0;
const MIN_W: f32 = 680.0;
const MAX_W: f32 = 1480.0;
const MIN_H: f32 = 420.0;
const MAX_H: f32 = 920.0;
const LEFT_PANE_W: f32 = 280.0;
const LEFT_PANE_MIN: f32 = 200.0;
const LEFT_PANE_MAX: f32 = 540.0;
const RIGHT_PANE_MIN: f32 = 320.0;
pub(crate) const FILE_ROW_H: f32 = 26.0;
pub(crate) const LINE_ROW_H: f32 = 18.0;
const CODE_SIZE: f32 = TEXT_SECONDARY;
/// What a line of code keeps free at its left, after the line numbers if it has them.
const CODE_LEFT: f32 = 12.0;
const TAB_SPACES: &str = "    ";
/// Maximum lines rendered in the read-only file preview (covers all normal files inside 512 KB).
pub const MAX_PREVIEW_LINES: usize = 20_000;
/// Maximum characters shaped per single line so minified JS/JSON bundles cannot stall layout.
pub const MAX_CODE_LINE_CHARS: usize = 2_000;
/// Maximum lines rendered in the inline unified diff preview so layout stays instant.
pub const MAX_DIFF_LINES: usize = 2_000;

/// Active preview mode on the `Files` right pane when the selected file has git changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PreviewMode {
    #[default]
    File,
    Diff,
}

/// Picks syntax highlighting for a repo-relative path; returns `None` for plain prose/markup where
/// the generic fallback tokenizer would color `#` headings or quotes awkwardly.
pub fn preview_syntax_lang(rel: &str) -> Option<SyntaxLang> {
    let ext = Path::new(rel).extension().and_then(|e| e.to_str())?.to_ascii_lowercase();
    match ext.as_str() {
        "txt" | "md" | "markdown" | "log" | "csv" | "tsv" | "css" | "scss" | "html" | "htm" | "xml" | "svg"
        | "mermaid" | "lock" => None,
        _ => Some(detect_language(Path::new(rel))),
    }
}

fn cap_code_line(raw: &str) -> String {
    let expanded = raw.replace('\t', TAB_SPACES);
    let mut chars = expanded.chars();
    let prefix: String = chars.by_ref().take(MAX_CODE_LINE_CHARS).collect();
    if chars.next().is_some() {
        format!("{prefix}\u{2026}")
    } else {
        prefix
    }
}

/// Active tab of the unified Project sheet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProjectTab {
    Files,
    Changes,
    #[default]
    Worktrees,
}

/// Which checkout the `Files` and `Changes` tabs are inspecting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowseCheckout {
    pub path: PathBuf,
    /// `None` when browsing the project's main checkout; `Some(slug)` when browsing a worktree.
    pub worktree_slug: Option<String>,
    pub branch: Option<String>,
    pub session_id: Option<String>,
    pub started_at: Option<DateTime<Utc>>,
}

impl BrowseCheckout {
    pub fn main(repo_root: PathBuf) -> Self {
        Self { path: repo_root, worktree_slug: None, branch: None, session_id: None, started_at: None }
    }

    pub fn is_main(&self) -> bool {
        self.worktree_slug.is_none()
    }
}

/// Actions raised by the Project sheet for the controller to carry out.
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
    /// Copy a full path to the clipboard.
    CopyPath(PathBuf),
    /// Close the sheet, insert `@<rel-path> ` into the composer, and focus it.
    AskAboutFile { path: String },
}

/// Concise status pill descriptor for one worktree row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusPill {
    pub text: String,
    pub tone: Tone,
}

/// Formatted read-only preview ready for display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewDisplay {
    pub notice: Option<String>,
    pub lines: Vec<String>,
    pub truncated_note: Option<String>,
}

/// Enriched row shown inside the Worktrees tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeRow {
    pub path: PathBuf,
    pub slug: String,
    pub branch: String,
    pub own: bool,
    pub dirty: Option<usize>,
    /// Its files are being looked at; `dirty` is what was known before.
    pub checking: bool,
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
            checking: false,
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
        let mut pills = status_pills(self.dirty, self.ahead, self.behind, self.merged, self.own);
        if self.dirty.is_none() && self.checking {
            pills[0].text = "checking\u{2026}".into();
        }
        pills
    }

    pub fn can_bring_into(&self, default_branch: Option<&str>) -> bool {
        default_branch.is_some() && (self.ahead.unwrap_or(0) > 0 || self.dirty.unwrap_or(0) > 0)
    }

    pub fn land_title(&self) -> String {
        self.linked_session_title.clone().unwrap_or_else(|| self.slug.clone())
    }
}

/// Label for one segmented tab in the Project header.
pub fn tab_label(tab: ProjectTab, changes_count: Option<usize>, worktrees_count: Option<usize>) -> String {
    match tab {
        ProjectTab::Files => "Files".into(),
        ProjectTab::Changes => match changes_count {
            Some(n) => format!("Changes ({n})"),
            None => "Changes".into(),
        },
        ProjectTab::Worktrees => match worktrees_count {
            Some(n) => format!("Worktrees ({n})"),
            None => "Worktrees".into(),
        },
    }
}

/// One visible row in the `Files` virtual list: either a collapsible directory or a file.
/// What Changes and Worktrees say for a folder without git.
const NO_GIT: &str = "This folder is not a git repository, so it has no changes or worktrees to show. Its files are under Files.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileTreeRow {
    pub path: String,
    pub label: String,
    pub depth: usize,
    pub is_dir: bool,
    pub expanded: bool,
    pub status: Option<FileStatus>,
    pub sensitive: bool,
}

fn merge_status(a: Option<FileStatus>, b: Option<FileStatus>) -> Option<FileStatus> {
    fn rank(s: FileStatus) -> u8 {
        match s {
            FileStatus::Modified => 3,
            FileStatus::Added => 2,
            FileStatus::Untracked => 1,
        }
    }
    match (a, b) {
        (Some(x), Some(y)) => Some(if rank(x) >= rank(y) { x } else { y }),
        (Some(x), None) | (None, Some(x)) => Some(x),
        (None, None) => None,
    }
}

/// Builds the visible rows for the `Files` tab:
/// - When `query` is empty: a collapsible directory tree (folders first, files second, alphabetical,
///   with git status rolled up onto ancestor directories).
/// - When `query` is non-empty: a flat instant search over all matching file paths.
pub fn build_file_tree_rows(
    entries: &[RepoEntry],
    expanded: &HashSet<String>,
    query: &str,
) -> Vec<FileTreeRow> {
    let needle = query.trim().to_ascii_lowercase();
    if !needle.is_empty() {
        return entries
            .iter()
            .filter(|e| !e.is_dir && e.path.to_ascii_lowercase().contains(&needle))
            .map(|e| FileTreeRow {
                path: e.path.clone(),
                label: e.path.clone(),
                depth: 0,
                is_dir: false,
                expanded: false,
                status: e.status,
                sensitive: e.sensitive,
            })
            .collect();
    }

    // Only what can be seen is gathered: a folder that is shut costs one look for each file in it.
    let mut dir_children: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut file_children: HashMap<&str, Vec<&RepoEntry>> = HashMap::new();
    let mut dir_status: HashMap<&str, Option<FileStatus>> = HashMap::new();
    let mut seen_dirs: HashSet<&str> = HashSet::new();

    for entry in entries {
        let norm = entry.path.trim_matches('/');
        if norm.is_empty() {
            continue;
        }
        if !entry.is_dir && entry.status.is_some() {
            let mut cur = norm;
            while let Some((parent, _)) = cur.rsplit_once('/') {
                let slot = dir_status.entry(parent).or_insert(None);
                *slot = merge_status(*slot, entry.status);
                cur = parent;
            }
        }
        let (mut parent, mut from, mut is_seen) = ("", 0, true);
        while let Some(at) = norm[from..].find('/').map(|i| from + i).or((entry.is_dir && from < norm.len()).then_some(norm.len())) {
            let dir = &norm[..at];
            if seen_dirs.insert(dir) {
                dir_children.entry(parent).or_default().push(dir);
            }
            if !expanded.contains(dir) {
                is_seen = false;
                break;
            }
            (parent, from) = (dir, (at + 1).min(norm.len()));
        }
        if is_seen && !entry.is_dir {
            file_children.entry(parent).or_default().push(entry);
        }
    }

    fn walk(
        parent: &str,
        depth: usize,
        dir_children: &HashMap<&str, Vec<&str>>,
        file_children: &HashMap<&str, Vec<&RepoEntry>>,
        dir_status: &HashMap<&str, Option<FileStatus>>,
        expanded: &HashSet<String>,
        out: &mut Vec<FileTreeRow>,
    ) {
        if let Some(dirs) = dir_children.get(parent) {
            let mut sorted: Vec<&str> = dirs.clone();
            sorted.sort_by(|a, b| {
                let na = a.rsplit('/').next().unwrap_or(a);
                let nb = b.rsplit('/').next().unwrap_or(b);
                na.to_ascii_lowercase().cmp(&nb.to_ascii_lowercase()).then_with(|| na.cmp(nb))
            });
            for dir in sorted {
                let is_open = expanded.contains(dir);
                let name = dir.rsplit('/').next().unwrap_or(dir);
                out.push(FileTreeRow {
                    path: dir.to_string(),
                    label: format!("{name}/"),
                    depth,
                    is_dir: true,
                    expanded: is_open,
                    status: dir_status.get(dir).copied().flatten(),
                    sensitive: false,
                });
                if is_open {
                    walk(dir, depth + 1, dir_children, file_children, dir_status, expanded, out);
                }
            }
        }
        if let Some(files) = file_children.get(parent) {
            let mut sorted: Vec<&RepoEntry> = files.clone();
            sorted.sort_by(|a, b| {
                let na = a.path.rsplit('/').next().unwrap_or(&a.path);
                let nb = b.path.rsplit('/').next().unwrap_or(&b.path);
                na.to_ascii_lowercase().cmp(&nb.to_ascii_lowercase()).then_with(|| na.cmp(nb))
            });
            for f in sorted {
                let name = f.path.rsplit('/').next().unwrap_or(&f.path);
                out.push(FileTreeRow {
                    path: f.path.clone(),
                    label: name.to_string(),
                    depth,
                    is_dir: false,
                    expanded: false,
                    status: f.status,
                    sensitive: f.sensitive,
                });
            }
        }
    }

    let mut out = Vec::new();
    walk("", 0, &dir_children, &file_children, &dir_status, expanded, &mut out);
    out
}

/// Filters cached repository entries in memory by case-insensitive substring of their relative path.
pub fn filter_entries(entries: &[RepoEntry], query: &str) -> Vec<usize> {
    let needle = query.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return (0..entries.len()).collect();
    }
    entries
        .iter()
        .enumerate()
        .filter(|(_, e)| e.path.to_ascii_lowercase().contains(&needle))
        .map(|(i, _)| i)
        .collect()
}

/// Badge code and tone for a repository file's git status.
pub fn status_badge(status: FileStatus) -> (&'static str, Tone) {
    match status {
        FileStatus::Modified => (status.code(), Tone::Amber),
        FileStatus::Added => (status.code(), Tone::Green),
        FileStatus::Untracked => (status.code(), Tone::Green),
    }
}

/// Formats a byte count plainly (`342 B`, `1.2 KB`, `64 KB`, `2.4 MB`).
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        let kb = bytes as f64 / KB;
        if kb >= 10.0 || (kb.fract() < 0.05) {
            format!("{kb:.0} KB")
        } else {
            format!("{kb:.1} KB")
        }
    } else {
        format!("{:.1} MB", bytes as f64 / MB)
    }
}

/// Formats a `FilePreview` into display lines and calm notices for sensitive, binary, or truncated files.
pub fn format_file_preview(preview: &FilePreview) -> PreviewDisplay {
    if preview.sensitive {
        return PreviewDisplay {
            notice: Some(
                "Hidden: this file may contain private keys or environment secrets, so Hearth does not preview it here."
                    .into(),
            ),
            lines: Vec::new(),
            truncated_note: None,
        };
    }
    if preview.binary {
        return PreviewDisplay {
            notice: Some(format!("Binary file ({}) \u{2014} preview is not available.", format_bytes(preview.size))),
            lines: Vec::new(),
            truncated_note: None,
        };
    }
    let Some(ref text) = preview.text else {
        return PreviewDisplay {
            notice: Some("No text preview available for this file.".into()),
            lines: Vec::new(),
            truncated_note: None,
        };
    };
    let all_lines: Vec<&str> = text.lines().collect();
    let total_lines = all_lines.len();
    let line_capped = total_lines > MAX_PREVIEW_LINES;
    let lines: Vec<String> = all_lines
        .into_iter()
        .take(MAX_PREVIEW_LINES)
        .map(cap_code_line)
        .collect();
    let truncated_note = if preview.truncated && line_capped {
        Some(format!(
            "Showing first {MAX_PREVIEW_LINES} lines (preview capped at {} of {}).",
            format_bytes(DESKTOP_PREVIEW_BYTES as u64),
            format_bytes(preview.size)
        ))
    } else if preview.truncated {
        Some(format!(
            "Showing first {} of {}.",
            format_bytes(DESKTOP_PREVIEW_BYTES as u64),
            format_bytes(preview.size)
        ))
    } else if line_capped {
        Some(format!("Showing first {MAX_PREVIEW_LINES} of {total_lines} lines."))
    } else {
        None
    };
    PreviewDisplay { notice: None, lines, truncated_note }
}

/// Formats inserting `@<rel-path> ` into the composer text.
pub fn format_ask_mention(existing: &str, rel_path: &str) -> String {
    let mention = format!("@{rel_path} ");
    if existing.is_empty() {
        mention
    } else if existing.ends_with(char::is_whitespace) {
        format!("{existing}{mention}")
    } else {
        format!("{existing} {mention}")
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

/// Pure view state for the unified Project sheet, testable without Hyperpane.
#[derive(Default)]
pub struct WorktreesView {
    pub repo_name: String,
    pub repo_root: Option<PathBuf>,
    pub tab: ProjectTab,
    pub browse: Option<BrowseCheckout>,
    /// The folder has no git: it has files to show, and neither changes nor worktrees.
    pub not_git: bool,
    // Worktrees tab state
    pub loading: bool,
    pub worktrees_loaded: bool,
    pub busy_label: Option<String>,
    pub error: Option<String>,
    pub notice: Option<String>,
    pub default_branch: Option<String>,
    pub main_dirty: Option<usize>,
    pub rows: Vec<WorktreeRow>,
    pub land_card: Option<LandCard>,
    // Files tab state
    pub files_loading: bool,
    /// There are more files than are listed.
    pub files_truncated: bool,
    pub files_loaded: bool,
    pub files_error: Option<String>,
    pub file_entries: Vec<RepoEntry>,
    pub file_filter: String,
    pub filtered_indices: Vec<usize>,
    pub expanded_dirs: HashSet<String>,
    pub tree_rows: Vec<FileTreeRow>,
    pub selected_file: Option<String>,
    pub preview_mode: PreviewMode,
    pub preview_loading: bool,
    pub preview_error: Option<String>,
    pub file_preview: Option<PreviewDisplay>,
    pub file_diff_loading: bool,
    pub file_diff_loaded: bool,
    pub file_diff_error: Option<String>,
    pub file_diff_lines: Vec<PatchLine>,
    pub file_diff_truncated: Option<String>,
    // Changes tab state
    pub changes_loading: bool,
    pub changes_loaded: bool,
    pub changes_error: Option<String>,
    pub changes_data: Option<LoadedChanges>,
    pub selected_change: Option<usize>,
    pub patch_loading: bool,
    pub patch_error: Option<String>,
    pub change_patch_lines: Vec<PatchLine>,
    pub change_patch_truncated: Option<String>,
    main_checking: bool,
    /// What each project showed last, so that it shows at once when it is opened again.
    known: HashMap<PathBuf, ProjectWorktrees>,
    // Bookkeeping
    sessions: Vec<SessionRef>,
    seq: u64,
    /// Worktree list/clean/land wait (kept named `waiting` for existing tests).
    waiting: Option<u64>,
    waiting_files: Option<u64>,
    waiting_preview: Option<u64>,
    waiting_file_diff: Option<u64>,
    waiting_changes: Option<u64>,
    waiting_patch: Option<u64>,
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
            || self.waiting_files.is_some()
            || self.waiting_preview.is_some()
            || self.waiting_file_diff.is_some()
            || self.waiting_changes.is_some()
            || self.waiting_patch.is_some()
    }

    pub fn browse_path(&self) -> Option<PathBuf> {
        self.browse.as_ref().map(|b| b.path.clone()).or_else(|| self.repo_root.clone())
    }

    pub fn open(
        &mut self,
        repo_name: String,
        repo_root: PathBuf,
        tracked: Vec<TrackedWorktree>,
        sessions: Vec<SessionRef>,
    ) -> WorktreeRequest {
        let seq = self.seq;
        let not_git = repo_root.is_dir() && !is_in_repo(&repo_root);
        *self = WorktreesView {
            seq,
            known: std::mem::take(&mut self.known),
            repo_name,
            repo_root: Some(repo_root.clone()),
            tab: if not_git { ProjectTab::Files } else { ProjectTab::Worktrees },
            browse: Some(BrowseCheckout::main(repo_root.clone())),
            not_git,
            loading: !not_git,
            sessions,
            ..WorktreesView::default()
        };
        if not_git {
            self.files_loading = true;
            return self.request_files_job(WorktreeJob::ListFiles { checkout: repo_root });
        }
        if let Some(known) = self.known.get(&repo_root).cloned() {
            self.show_listed(&known);
        }
        self.request(WorktreeJob::List { repo_root, tracked })
    }

    /// Opens the sheet on the files of `browse`, a checkout of the project, with `file` chosen. What there is to read:
    /// the worktrees, the files and that file.
    pub fn open_files(
        &mut self,
        repo_name: String,
        repo_root: PathBuf,
        tracked: Vec<TrackedWorktree>,
        sessions: Vec<SessionRef>,
        browse: BrowseCheckout,
        file: Option<String>,
    ) -> Vec<WorktreeRequest> {
        let mut requests = vec![self.open(repo_name, repo_root, tracked, sessions)];
        self.browse = Some(browse);
        self.tab = ProjectTab::Files;
        // Without git, opening it asked for the files already.
        if !self.not_git {
            requests.extend(self.request_files());
        }
        if let Some(rel) = file {
            self.expand_to(&rel);
            requests.extend(self.select_file_by_path(rel));
        }
        requests
    }

    /// Opens on the files of `checkout` and nothing else: the Inspector's tab has no worktrees to list.
    pub fn open_checkout(&mut self, checkout: PathBuf) -> WorktreeRequest {
        self.close();
        self.not_git = checkout.is_dir() && !is_in_repo(&checkout);
        self.repo_root = Some(checkout.clone());
        self.tab = ProjectTab::Files;
        self.browse = Some(BrowseCheckout::main(checkout.clone()));
        self.files_loading = true;
        self.request_files_job(WorktreeJob::ListFiles { checkout })
    }

    /// Opens every folder above `rel` in the tree.
    fn expand_to(&mut self, rel: &str) {
        let mut cur = rel;
        while let Some((parent, _)) = cur.rsplit_once('/') {
            self.expanded_dirs.insert(parent.to_string());
            cur = parent;
        }
    }

    fn show_listed(&mut self, data: &ProjectWorktrees) {
        self.default_branch.clone_from(&data.default_branch);
        self.main_dirty = data.main_dirty;
        self.main_checking = data.main_dirty.is_none();
        let row = |w: &WorktreeHealth| WorktreeRow { checking: w.dirty.is_none(), ..WorktreeRow::from_health(w, &self.sessions) };
        self.rows = data.worktrees.iter().map(row).collect();
    }

    /// The checkouts whose changes the list did not tell. Until they are known again, what was known stands.
    pub fn start_checks(&mut self) -> Vec<PathBuf> {
        let Some(known) = self.repo_root.as_ref().and_then(|r| self.known.get(r)) else { return Vec::new() };
        self.main_checking = known.main_dirty.is_none();
        let mut todo: Vec<PathBuf> = self.repo_root.iter().filter(|_| self.main_checking).cloned().collect();
        for (row, w) in self.rows.iter_mut().zip(&known.worktrees) {
            row.checking = w.dirty.is_none();
            todo.extend(row.checking.then(|| row.path.clone()));
        }
        todo
    }

    pub fn take_check(&mut self, checkout: &Path, dirty: Option<usize>) {
        let Some(root) = &self.repo_root else { return };
        let known = self.known.get_mut(root);
        if root == checkout {
            (self.main_dirty, self.main_checking) = (dirty, false);
            if let Some(known) = known {
                known.main_dirty = dirty;
            }
        } else if let Some(i) = self.rows.iter().position(|r| r.path == checkout) {
            (self.rows[i].dirty, self.rows[i].checking) = (dirty, false);
            if let Some(w) = known.and_then(|k| k.worktrees.iter_mut().find(|w| w.path == checkout)) {
                w.dirty = dirty;
            }
        }
    }

    pub fn refresh(&mut self, tracked: Vec<TrackedWorktree>, sessions: Vec<SessionRef>) -> Option<WorktreeRequest> {
        if self.is_busy() || self.not_git {
            return None;
        }
        let repo_root = self.repo_root.clone()?;
        self.loading = true;
        self.error = None;
        self.sessions = sessions;
        Some(self.request(WorktreeJob::List { repo_root, tracked }))
    }

    /// Switches to `tab` and returns a background request if that tab's data has not been loaded yet.
    pub fn set_tab(&mut self, tab: ProjectTab) -> Option<WorktreeRequest> {
        self.tab = tab;
        match tab {
            ProjectTab::Worktrees => None,
            ProjectTab::Files => {
                if !self.files_loaded && !self.files_loading {
                    self.request_files()
                } else {
                    None
                }
            }
            ProjectTab::Changes => {
                if !self.changes_loaded && !self.changes_loading {
                    self.request_changes()
                } else {
                    None
                }
            }
        }
    }

    /// Requests a fresh file tree listing for the current browse checkout.
    pub fn request_files(&mut self) -> Option<WorktreeRequest> {
        let checkout = self.browse_path()?;
        self.files_loading = true;
        self.files_error = None;
        Some(self.request_files_job(WorktreeJob::ListFiles { checkout }))
    }

    /// Requests a fresh preview for the currently selected file, if any.
    pub fn request_selected_preview(&mut self) -> Option<WorktreeRequest> {
        let checkout = self.browse_path()?;
        let rel = self.selected_file.clone()?;
        self.preview_loading = true;
        self.preview_error = None;
        Some(self.request_preview_job(WorktreeJob::ReadFile { checkout, rel }))
    }

    /// Requests fresh git changes for the current browse checkout.
    pub fn request_changes(&mut self) -> Option<WorktreeRequest> {
        if self.not_git {
            return None;
        }
        let checkout = self.browse_path()?;
        self.changes_loading = true;
        self.changes_error = None;
        Some(self.request_changes_job(WorktreeJob::LoadChanges { checkout }))
    }

    /// Filters cached `file_entries` in memory on the UI thread (zero disk IO).
    pub fn set_file_filter(&mut self, query: String) {
        self.file_filter = query;
        self.filtered_indices = filter_entries(&self.file_entries, &self.file_filter);
        self.tree_rows = build_file_tree_rows(&self.file_entries, &self.expanded_dirs, &self.file_filter);
    }

    /// Returns the visible tree row index matching `self.selected_file`, if currently visible.
    pub fn selected_tree_row_index(&self) -> Option<usize> {
        let sel = self.selected_file.as_deref()?;
        self.tree_rows.iter().position(|r| !r.is_dir && r.path == sel)
    }

    /// Activates a row in `self.tree_rows`: toggles folder expansion if it is a directory,
    /// or selects the file and returns a `ReadFile` job.
    pub fn activate_tree_row(&mut self, row_idx: usize) -> Option<WorktreeRequest> {
        let row = self.tree_rows.get(row_idx)?.clone();
        if row.is_dir {
            if !self.expanded_dirs.remove(&row.path) {
                self.expanded_dirs.insert(row.path);
            }
            self.tree_rows = build_file_tree_rows(&self.file_entries, &self.expanded_dirs, &self.file_filter);
            return None;
        }
        self.select_file_by_path(row.path)
    }

    /// Selects the first visible file row (used when pressing Enter in the filter box).
    pub fn select_first_visible_file(&mut self) -> Option<WorktreeRequest> {
        let path = self.tree_rows.iter().find(|r| !r.is_dir).map(|r| r.path.clone())?;
        self.select_file_by_path(path)
    }

    fn select_file_by_path(&mut self, rel: String) -> Option<WorktreeRequest> {
        self.selected_file = Some(rel.clone());
        self.preview_mode = PreviewMode::File;
        self.preview_loading = true;
        self.preview_error = None;
        self.file_preview = None;
        self.clear_file_diff();
        let checkout = self.browse_path()?;
        Some(self.request_preview_job(WorktreeJob::ReadFile { checkout, rel }))
    }

    fn clear_file_diff(&mut self) {
        self.file_diff_loading = false;
        self.file_diff_loaded = false;
        self.file_diff_error = None;
        self.file_diff_lines.clear();
        self.file_diff_truncated = None;
        self.waiting_file_diff = None;
    }

    /// Switches the `Files` preview pane between full `File` and inline `Diff`, lazily loading the
    /// diff patch for the selected file when needed.
    pub fn set_preview_mode(&mut self, mode: PreviewMode) -> Option<WorktreeRequest> {
        if mode == PreviewMode::Diff && self.selected_entry().is_some_and(|e| e.sensitive) {
            self.preview_mode = PreviewMode::File;
            return None;
        }
        self.preview_mode = mode;
        if mode != PreviewMode::Diff {
            return None;
        }
        if self.file_diff_loaded || self.file_diff_loading {
            return None;
        }
        self.request_selected_file_diff(true)
    }

    /// Requests a fresh inline diff patch for the currently selected file on the `Files` tab.
    /// Pass `reuse_cached_fork = false` on explicit Refresh so an older cached `fork_point` is never reused.
    pub fn request_selected_file_diff(&mut self, reuse_cached_fork: bool) -> Option<WorktreeRequest> {
        let checkout = self.browse_path()?;
        let rel = self.selected_file.clone()?;
        if self.selected_entry().is_some_and(|e| e.sensitive) {
            return None;
        }
        let fork_point = if reuse_cached_fork {
            self.changes_data
                .as_ref()
                .filter(|d| d.checkout == checkout)
                .map(|d| d.changes.fork_point.clone())
        } else {
            None
        };
        self.file_diff_loading = true;
        self.file_diff_error = None;
        Some(self.request_file_diff_job(WorktreeJob::LoadFileDiff {
            checkout,
            fork_point,
            rel: PathBuf::from(rel),
        }))
    }

    /// Jumps from the currently selected changed file in `Changes` straight to that file in `Files`,
    /// expanding all ancestor directories and returning any needed `ListFiles` / `ReadFile` jobs.
    pub fn open_selected_change_in_files(&mut self) -> (Option<WorktreeRequest>, Option<WorktreeRequest>) {
        let Some(path) = self.selected_change_path() else { return (None, None) };
        let rel = path.to_string_lossy().replace('\\', "/");
        self.expand_to(&rel);
        self.file_filter.clear();
        self.tab = ProjectTab::Files;
        self.tree_rows = build_file_tree_rows(&self.file_entries, &self.expanded_dirs, &self.file_filter);
        let list_req = if !self.files_loaded && !self.files_loading {
            self.request_files()
        } else {
            None
        };
        let preview_req = self.select_file_by_path(rel);
        (list_req, preview_req)
    }

    /// Returns the currently selected `RepoEntry`, if still present in `file_entries`.
    pub fn selected_entry(&self) -> Option<&RepoEntry> {
        let sel = self.selected_file.as_deref()?;
        self.file_entries.iter().find(|e| e.path == sel)
    }

    /// True if the currently selected file has uncommitted or branch changes.
    pub fn selected_file_has_changes(&self) -> bool {
        let Some(rel) = self.selected_file.as_deref() else { return false };
        if self.selected_entry().is_some_and(|e| e.status.is_some()) {
            return true;
        }
        self.changes_data.as_ref().is_some_and(|data| {
            data.changes
                .files
                .iter()
                .any(|f| f.path.to_string_lossy().replace('\\', "/") == rel)
        })
    }

    /// Selects a changed file by index and returns a `LoadPatch` job.
    pub fn select_change(&mut self, index: usize) -> Option<WorktreeRequest> {
        let data = self.changes_data.as_ref()?;
        let file = data.changes.files.get(index)?;
        let rel = file.path.clone();
        let fork_point = data.changes.fork_point.clone();
        let checkout = data.checkout.clone();
        self.selected_change = Some(index);
        self.patch_loading = true;
        self.patch_error = None;
        self.change_patch_lines.clear();
        self.change_patch_truncated = None;
        Some(self.request_patch_job(WorktreeJob::LoadPatch { checkout, fork_point, rel }))
    }

    /// Returns the path of the currently selected changed file, if any.
    pub fn selected_change_path(&self) -> Option<PathBuf> {
        let idx = self.selected_change?;
        self.changes_data
            .as_ref()
            .and_then(|d| d.changes.files.get(idx))
            .map(|f| f.path.clone())
    }

    /// Switches browsing to the worktree at `index`, clears checkout caches, switches to `Files`,
    /// and returns the `ListFiles` request for that worktree.
    pub fn switch_to_worktree_files(&mut self, index: usize) -> Option<WorktreeRequest> {
        let row = self.rows.get(index)?.clone();
        self.browse = Some(BrowseCheckout {
            path: row.path,
            worktree_slug: Some(row.slug),
            branch: Some(row.branch),
            session_id: row.linked_session_id,
            started_at: row.linked_started_at,
        });
        self.clear_checkout_caches();
        self.tab = ProjectTab::Files;
        self.request_files()
    }

    /// Switches browsing back to the project's main checkout, clears checkout caches, and returns
    /// a reload request for the active tab (`Files` or `Changes`).
    pub fn switch_to_main_checkout(&mut self) -> Option<WorktreeRequest> {
        let repo_root = self.repo_root.clone()?;
        self.browse = Some(BrowseCheckout::main(repo_root));
        self.clear_checkout_caches();
        match self.tab {
            ProjectTab::Files => self.request_files(),
            ProjectTab::Changes => self.request_changes(),
            ProjectTab::Worktrees => None,
        }
    }

    fn clear_checkout_caches(&mut self) {
        self.files_loading = false;
        self.files_loaded = false;
        self.files_truncated = false;
        self.files_error = None;
        self.file_entries.clear();
        self.file_filter.clear();
        self.filtered_indices.clear();
        self.expanded_dirs.clear();
        self.tree_rows.clear();
        self.selected_file = None;
        self.preview_mode = PreviewMode::File;
        self.preview_loading = false;
        self.preview_error = None;
        self.file_preview = None;
        self.clear_file_diff();
        self.changes_loading = false;
        self.changes_loaded = false;
        self.changes_error = None;
        self.changes_data = None;
        self.selected_change = None;
        self.patch_loading = false;
        self.patch_error = None;
        self.change_patch_lines.clear();
        self.change_patch_truncated = None;
        self.waiting_files = None;
        self.waiting_preview = None;
        self.waiting_file_diff = None;
        self.waiting_changes = None;
        self.waiting_patch = None;
    }

    pub fn start_clean(&mut self, branch: &str, paths: &HearthPaths) -> Option<WorktreeRequest> {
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
                self.notice = Some(if row.checking { STILL_CHECKING } else { "Could not check uncommitted files in this worktree." }.into());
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
            paths: paths.clone(),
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
        *self = WorktreesView { seq, known: std::mem::take(&mut self.known), ..WorktreesView::default() };
    }

    pub fn take(&mut self, seq: u64, answer: WorktreeAnswer) -> Option<WorktreesAction> {
        match answer {
            WorktreeAnswer::Listed(res) => {
                if self.waiting != Some(seq) || self.repo_root.is_none() {
                    return None;
                }
                self.waiting = None;
                self.loading = false;
                self.busy_label = None;
                match res {
                    Ok(data) => {
                        self.error = None;
                        self.worktrees_loaded = true;
                        let before: HashMap<PathBuf, usize> = self.rows.iter().filter_map(|r| Some((r.path.clone(), r.dirty?))).collect();
                        let main_before = self.main_dirty;
                        self.show_listed(&data);
                        self.main_dirty = self.main_dirty.or(main_before);
                        for row in &mut self.rows {
                            row.dirty = row.dirty.or(before.get(&row.path).copied());
                        }
                        self.known.extend(self.repo_root.clone().map(|root| (root, data)));
                    }
                    Err(e) => {
                        self.error = Some(format!("Could not read worktrees: {e}"));
                    }
                }
                None
            }
            WorktreeAnswer::Cleaned { branch, delete_branch, result } => {
                // Mutating answer: always emit AfterClean even if the sheet was closed.
                if self.waiting == Some(seq) {
                    self.waiting = None;
                    self.loading = false;
                    self.busy_label = None;
                }
                if self.repo_root.is_some() {
                    match &result {
                        Ok(out) => self.notice = Some(format_clean_done(&branch, out.branch_deleted, delete_branch)),
                        Err(e) => self.notice = Some(format!("Could not clean {branch}: {e}")),
                    }
                }
                Some(WorktreesAction::AfterClean { branch, requested_delete: delete_branch, result })
            }
            WorktreeAnswer::LandPlanned { branch, result } => {
                if self.waiting != Some(seq) || self.repo_root.is_none() {
                    return None;
                }
                self.waiting = None;
                self.loading = false;
                self.busy_label = None;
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
                // Mutating answer: always emit AfterLand even if the sheet was closed.
                if self.waiting == Some(seq) {
                    self.waiting = None;
                    self.loading = false;
                    self.busy_label = None;
                }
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
            WorktreeAnswer::FilesListed { result, .. } => {
                if self.waiting_files != Some(seq) || self.repo_root.is_none() {
                    return None;
                }
                self.waiting_files = None;
                self.files_loading = false;
                match result {
                    Ok(listing) => {
                        self.files_loaded = true;
                        self.files_error = None;
                        self.files_truncated = listing.truncated;
                        self.file_entries = listing.entries;
                        self.filtered_indices = filter_entries(&self.file_entries, &self.file_filter);
                        self.tree_rows =
                            build_file_tree_rows(&self.file_entries, &self.expanded_dirs, &self.file_filter);
                        if self.selected_file.as_deref().is_some_and(|sel| {
                            !self.file_entries.iter().any(|e| e.path == sel) && !self.selected_file_has_changes()
                        }) {
                            self.selected_file = None;
                            self.preview_mode = PreviewMode::File;
                            self.file_preview = None;
                            self.preview_error = None;
                            self.clear_file_diff();
                        }
                    }
                    Err(e) => {
                        self.files_error = Some(format!("Could not list files: {e}"));
                    }
                }
                None
            }
            WorktreeAnswer::FileRead { rel, result, .. } => {
                if self.waiting_preview != Some(seq) || self.repo_root.is_none() {
                    return None;
                }
                self.waiting_preview = None;
                self.preview_loading = false;
                if self.selected_file.as_deref() != Some(rel.as_str()) {
                    return None;
                }
                match result {
                    Ok(preview) => {
                        self.preview_error = None;
                        self.file_preview = Some(format_file_preview(&preview));
                    }
                    Err(e) => {
                        self.file_preview = None;
                        self.preview_error = Some(format!("Could not read file: {e}"));
                    }
                }
                None
            }
            WorktreeAnswer::FileDiffLoaded { rel, result, .. } => {
                if self.waiting_file_diff != Some(seq) || self.repo_root.is_none() {
                    return None;
                }
                self.waiting_file_diff = None;
                self.file_diff_loading = false;
                let rel_posix = rel.to_string_lossy().replace('\\', "/");
                if self.selected_file.as_deref() != Some(rel_posix.as_str()) {
                    return None;
                }
                match result {
                    Ok(raw) => {
                        self.file_diff_loaded = true;
                        self.file_diff_error = None;
                        let all = classify(&raw);
                        let total = all.len();
                        if total > MAX_DIFF_LINES {
                            self.file_diff_lines = all.into_iter().take(MAX_DIFF_LINES).collect();
                            self.file_diff_truncated = Some(format!(
                                "Showing first {MAX_DIFF_LINES} of {total} lines. Use Full diff for the rest."
                            ));
                        } else {
                            self.file_diff_lines = all;
                            self.file_diff_truncated = None;
                        }
                    }
                    Err(e) => {
                        self.file_diff_loaded = false;
                        self.file_diff_lines.clear();
                        self.file_diff_truncated = None;
                        self.file_diff_error = Some(format!("Could not read diff: {e}"));
                    }
                }
                None
            }
            WorktreeAnswer::ChangesLoaded { result, .. } => {
                if self.waiting_changes != Some(seq) || self.repo_root.is_none() {
                    return None;
                }
                self.waiting_changes = None;
                self.changes_loading = false;
                match result {
                    Ok(loaded) => {
                        let prev_path = self.selected_change_path();
                        self.changes_loaded = true;
                        self.changes_error = None;
                        let count = loaded.changes.files.len();
                        let next_sel = prev_path
                            .and_then(|p| loaded.changes.files.iter().position(|f| f.path == p))
                            .or(if count > 0 { Some(0) } else { None });
                        self.changes_data = Some(loaded);
                        self.selected_change = next_sel;
                        if next_sel.is_none() {
                            self.change_patch_lines.clear();
                            self.change_patch_truncated = None;
                            self.patch_error = None;
                        }
                    }
                    Err(e) => {
                        self.changes_error = Some(format!("Could not read changes: {e}"));
                    }
                }
                None
            }
            WorktreeAnswer::PatchLoaded { result, .. } => {
                if self.waiting_patch != Some(seq) || self.repo_root.is_none() {
                    return None;
                }
                self.waiting_patch = None;
                self.patch_loading = false;
                match result {
                    Ok(raw) => {
                        self.patch_error = None;
                        let all = classify(&raw);
                        let total = all.len();
                        if total > MAX_DIFF_LINES {
                            self.change_patch_lines = all.into_iter().take(MAX_DIFF_LINES).collect();
                            self.change_patch_truncated = Some(format!(
                                "Showing first {MAX_DIFF_LINES} of {total} lines. Use Full diff panel for the rest."
                            ));
                        } else {
                            self.change_patch_lines = all;
                            self.change_patch_truncated = None;
                        }
                    }
                    Err(e) => {
                        self.change_patch_lines.clear();
                        self.change_patch_truncated = None;
                        self.patch_error = Some(format!("Could not read diff: {e}"));
                    }
                }
                None
            }
        }
    }

    fn next_seq(&mut self) -> u64 {
        self.seq = self.seq.wrapping_add(1);
        self.seq
    }

    fn request(&mut self, job: WorktreeJob) -> WorktreeRequest {
        let seq = self.next_seq();
        self.waiting = Some(seq);
        WorktreeRequest { seq, job }
    }

    fn request_files_job(&mut self, job: WorktreeJob) -> WorktreeRequest {
        let seq = self.next_seq();
        self.waiting_files = Some(seq);
        WorktreeRequest { seq, job }
    }

    fn request_preview_job(&mut self, job: WorktreeJob) -> WorktreeRequest {
        let seq = self.next_seq();
        self.waiting_preview = Some(seq);
        WorktreeRequest { seq, job }
    }

    fn request_file_diff_job(&mut self, job: WorktreeJob) -> WorktreeRequest {
        let seq = self.next_seq();
        self.waiting_file_diff = Some(seq);
        WorktreeRequest { seq, job }
    }

    fn request_changes_job(&mut self, job: WorktreeJob) -> WorktreeRequest {
        let seq = self.next_seq();
        self.waiting_changes = Some(seq);
        WorktreeRequest { seq, job }
    }

    fn request_patch_job(&mut self, job: WorktreeJob) -> WorktreeRequest {
        let seq = self.next_seq();
        self.waiting_patch = Some(seq);
        WorktreeRequest { seq, job }
    }
}

/// Interactive button binding inside the dynamic body of the Worktrees tab.
enum RowClick {
    Session(String),
    Files(usize),
    Changes(usize),
    Bring(usize),
    Clean(usize),
    LandConfirm,
    LandSeeChanges,
    LandDismiss,
}

/// Shared backing store for pooled syntax-colored monospace code preview rows.
pub(crate) struct CodeLineData {
    num: Option<TextRun>,
    spans: Vec<(TextRun, Color)>,
    gutter_w: f32,
}
pub(crate) type CodeRowStore = Rc<RefCell<HashMap<Id, Rc<RefCell<CodeLineData>>>>>;

/// Shared backing store for pooled syntax-colored unified diff rows.
struct DiffLineData {
    kind: LineKind,
    prefix: Option<(TextRun, Color)>,
    spans: Vec<(TextRun, Color)>,
}
type DiffRowStore = Rc<RefCell<HashMap<Id, Rc<RefCell<DiffLineData>>>>>;

struct Widgets {
    root: Id,
    // Header
    title: Id,
    subtitle: Id,
    tab_files: Id,
    tab_changes: Id,
    tab_worktrees: Id,
    wrap: Id,
    refresh: Id,
    new_worktree: Id,
    close: Id,
    // Browse checkout banner (visible only when browsing a worktree on Files or Changes)
    browse_bar: Id,
    browse_label: Id,
    browse_back_main: Id,
    // Worktrees tab body
    worktrees_body: Id,
    main_bar: Id,
    main_label: Id,
    main_pill_slot: Id,
    count_label: Id,
    main_changes: Id,
    notice_slot: Id,
    land_slot: Id,
    list: Id,
    clicks: Vec<(Id, RowClick)>,
    // Files tab body
    files_body: Id,
    files_left: Id,
    files_edge: Id,
    files_filter: Id,
    files_count: Id,
    files_list: Id,
    files_list_notice: Id,
    preview_header: Id,
    preview_path: Id,
    preview_mode_track: Id,
    preview_mode_file: Id,
    preview_mode_diff: Id,
    file_view_diff: Id,
    file_copy_path: Id,
    file_ask_agent: Id,
    preview_notice: Id,
    preview_cut_bar: Id,
    preview_cut_text: Id,
    preview_list: Id,
    file_diff_list: Id,
    // Changes tab body
    changes_body: Id,
    changes_left: Id,
    changes_edge: Id,
    changes_base_label: Id,
    changes_list: Id,
    changes_list_notice: Id,
    diff_path: Id,
    changes_open_file: Id,
    changes_full_diff: Id,
    diff_notice: Id,
    diff_cut_bar: Id,
    diff_cut_text: Id,
    diff_list: Id,
}

pub struct WorktreesPanel {
    palette: Palette,
    view: WorktreesView,
    /// Read-only worktree jobs (`List`, `PlanLand`), cancelled when the sheet closes.
    worker: WorktreeWorker,
    /// What is not committed in each checkout of the list.
    checks: ChangeChecks,
    /// Some of it is known and not shown yet.
    checks_wait: bool,
    /// Mutating jobs (`Clean`, `Land`), kept alive even if the sheet is closed so results are never lost.
    mutating: WorktreeWorker,
    /// Read-only `Files` tree listing worker.
    tree_worker: WorktreeWorker,
    /// Read-only `Files` content preview worker.
    preview_worker: WorktreeWorker,
    /// Read-only `Files` inline diff worker (for the `File | Diff` toggle).
    file_diff_worker: WorktreeWorker,
    /// Read-only `Changes` file list worker.
    changes_worker: WorktreeWorker,
    /// Read-only `Changes` patch worker.
    patch_worker: WorktreeWorker,
    runner: fn(WorktreeJob) -> WorktreeAnswer,
    paths: HearthPaths,
    widgets: Option<Widgets>,
    pending_action: Option<WorktreesAction>,
    // Shared buffers for virtual lists
    visible_tree_rows: Rc<RefCell<Vec<FileTreeRow>>>,
    preview_lines: Rc<RefCell<Vec<String>>>,
    file_diff_lines: Rc<RefCell<Vec<PatchLine>>>,
    active_file_lang: Rc<RefCell<Option<SyntaxLang>>>,
    change_files: Rc<RefCell<Vec<FileChange>>>,
    diff_lines: Rc<RefCell<Vec<PatchLine>>>,
    active_diff_lang: Rc<RefCell<Option<SyntaxLang>>>,
    /// The rows those three lists of lines draw: more than there are lines while long ones are wrapped.
    preview_rows: Rc<RefCell<WrappedRows>>,
    file_diff_rows: Rc<RefCell<WrappedRows>>,
    diff_rows: Rc<RefCell<WrappedRows>>,
    wrap: bool,
    // Draggable left-pane width shared between Files and Changes tabs
    left_w: f32,
    left_from: Option<f32>,
    left_moved: Option<f32>,
}

impl WorktreesPanel {
    pub fn new(palette: Palette, paths: HearthPaths) -> Self {
        Self::with_runner(palette, paths, run)
    }

    fn with_runner(palette: Palette, paths: HearthPaths, runner: fn(WorktreeJob) -> WorktreeAnswer) -> Self {
        Self {
            palette,
            view: WorktreesView::default(),
            worker: WorktreeWorker::default(),
            checks: ChangeChecks::default(),
            checks_wait: false,
            mutating: WorktreeWorker::default(),
            tree_worker: WorktreeWorker::default(),
            preview_worker: WorktreeWorker::default(),
            file_diff_worker: WorktreeWorker::default(),
            changes_worker: WorktreeWorker::default(),
            patch_worker: WorktreeWorker::default(),
            runner,
            paths,
            widgets: None,
            pending_action: None,
            visible_tree_rows: Rc::new(RefCell::new(Vec::new())),
            preview_lines: Rc::new(RefCell::new(Vec::new())),
            file_diff_lines: Rc::new(RefCell::new(Vec::new())),
            active_file_lang: Rc::new(RefCell::new(None)),
            change_files: Rc::new(RefCell::new(Vec::new())),
            diff_lines: Rc::new(RefCell::new(Vec::new())),
            active_diff_lang: Rc::new(RefCell::new(None)),
            preview_rows: Rc::default(),
            file_diff_rows: Rc::default(),
            diff_rows: Rc::default(),
            wrap: true,
            left_w: LEFT_PANE_W,
            left_from: None,
            left_moved: None,
        }
    }

    #[cfg(test)]
    pub fn is_open(&self) -> bool {
        self.view.is_open()
    }

    pub fn is_waiting(&self) -> bool {
        self.worker.is_waiting()
            || self.checks.is_waiting()
            || self.checks_wait
            || self.mutating.is_waiting()
            || self.tree_worker.is_waiting()
            || self.preview_worker.is_waiting()
            || self.file_diff_worker.is_waiting()
            || self.changes_worker.is_waiting()
            || self.patch_worker.is_waiting()
    }

    pub fn repo_root(&self) -> Option<PathBuf> {
        self.view.repo_root.clone()
    }

    pub fn take_action(&mut self) -> Option<WorktreesAction> {
        self.pending_action.take()
    }

    /// Keeps the open sheet sized cleanly when the main window is resized, and long lines wrapped to its panes. The
    /// window calls it after every frame.
    pub fn fit_to_window(&mut self, ui: &mut Ui) {
        if !self.view.is_open() {
            return;
        }
        let Some(w) = &self.widgets else { return };
        let root = w.root;
        if size_to_window(ui, root) {
            self.set_left_width(ui, self.left_w);
        }
        self.fit_lines(ui);
    }

    /// Wraps what is shown again where a pane, the zoom or the Wrap button changed.
    fn fit_lines(&self, ui: &mut Ui) {
        self.fit_preview(ui, false);
        self.fit_file_diff(ui, false);
        self.fit_diff(ui, false);
    }

    fn fit_preview(&self, ui: &mut Ui, changed: bool) {
        let Some(w) = &self.widgets else { return };
        let lines = self.preview_lines.borrow();
        fit_list(ui, w.preview_list, &self.preview_rows, self.wrap, code_face(lines.len()), changed, |fit| wrap_code_lines(&lines, fit));
    }

    fn fit_file_diff(&self, ui: &mut Ui, changed: bool) {
        let Some(w) = &self.widgets else { return };
        let lines = self.file_diff_lines.borrow();
        fit_list(ui, w.file_diff_list, &self.file_diff_rows, self.wrap, diff_face(), changed, |fit| wrap_patch_lines(&lines, fit));
    }

    fn fit_diff(&self, ui: &mut Ui, changed: bool) {
        let Some(w) = &self.widgets else { return };
        let lines = self.diff_lines.borrow();
        fit_list(ui, w.diff_list, &self.diff_rows, self.wrap, diff_face(), changed, |fit| wrap_patch_lines(&lines, fit));
    }

    /// Moves the Files/Changes pane divider once per display frame while dragged.
    pub fn step_drag(&mut self, ui: &mut Ui) {
        if let Some(by) = self.left_moved.take() {
            let from = *self.left_from.get_or_insert(self.left_w);
            self.set_left_width(ui, from + crate::theme::unzoom(by));
        }
    }

    fn set_left_width(&mut self, ui: &mut Ui, desired: f32) {
        let Some(w) = &self.widgets else { return };
        let dialog_w = dialog_size(ui).0;
        let max_left = (dialog_w - RIGHT_PANE_MIN).clamp(LEFT_PANE_MIN, LEFT_PANE_MAX);
        let next = desired.clamp(LEFT_PANE_MIN, max_left);
        self.left_w = next;
        for pane in [w.files_left, w.changes_left] {
            if ui.nodes[pane].style.w != Len::Px(next) {
                ui.nodes[pane].style.w = Len::Px(next);
                ui.mark_dirty(pane);
            }
        }
    }

    fn drag_left(&mut self, ui: &mut Ui, ev: UiEvent) -> bool {
        let edges = self.widgets.as_ref().map(|w| (w.files_edge, w.changes_edge));
        let is_edge = |id| edges.is_some_and(|(a, b)| id == a || id == b);
        match ev {
            UiEvent::Dragged { id, by } if is_edge(id) => {
                self.left_moved = Some(by);
                true
            }
            UiEvent::DragEnded(id) if is_edge(id) => {
                self.step_drag(ui);
                self.left_from = None;
                true
            }
            UiEvent::Clicked(id) if is_edge(id) => {
                self.set_left_width(ui, LEFT_PANE_W);
                true
            }
            _ => false,
        }
    }

    /// Opens the Project sheet for `repo_name` at `repo_root` and loads its worktrees off the UI thread.
    pub fn open(
        &mut self,
        ui: &mut Ui,
        repo_name: String,
        repo_root: PathBuf,
        tracked: Vec<TrackedWorktree>,
        sessions: Vec<SessionRef>,
    ) {
        let root = self.ensure_widgets(ui);
        let _ = size_to_window(ui, root);
        self.set_left_width(ui, self.left_w);
        self.cancel_browse_workers();
        let req = self.view.open(repo_name, repo_root, tracked, sessions);
        if let Some(w) = &self.widgets {
            ui.set_field_text(w.files_filter, "");
        }
        self.start_browse_req(Some(req));
        self.render(ui);
        ui.open(root);
        if let Some(w) = &self.widgets {
            ui.focus(Some(w.close), false);
        }
    }

    /// Opens the sheet on the files of `browse`, with `file` chosen: what the Inspector's tab showed, large.
    #[allow(clippy::too_many_arguments)]
    pub fn open_files(
        &mut self,
        ui: &mut Ui,
        repo_name: String,
        repo_root: PathBuf,
        tracked: Vec<TrackedWorktree>,
        sessions: Vec<SessionRef>,
        browse: BrowseCheckout,
        file: Option<String>,
    ) {
        let root = self.ensure_widgets(ui);
        let _ = size_to_window(ui, root);
        self.set_left_width(ui, self.left_w);
        self.cancel_browse_workers();
        for request in self.view.open_files(repo_name, repo_root, tracked, sessions, browse, file) {
            self.start_browse_req(Some(request));
        }
        if let Some(w) = &self.widgets {
            ui.set_field_text(w.files_filter, "");
        }
        self.render(ui);
        ui.open(root);
        if let Some(w) = &self.widgets {
            ui.focus(Some(w.files_filter), false);
        }
    }

    /// The checkout whose files are shown, and the one chosen.
    #[cfg(test)]
    pub fn files_shown(&self) -> Option<(BrowseCheckout, Option<String>)> {
        let on_files = self.view.tab == ProjectTab::Files;
        self.view.browse.clone().filter(|_| on_files).map(|b| (b, self.view.selected_file.clone()))
    }

    /// Refreshes the open sheet off the UI thread (worktrees, plus files/changes if active or loaded).
    pub fn refresh(&mut self, ui: &mut Ui, tracked: Vec<TrackedWorktree>, sessions: Vec<SessionRef>) {
        if self.mutating.is_waiting() {
            return;
        }
        if let Some(req) = self.view.refresh(tracked, sessions) {
            self.worker.start_with(req, self.runner);
        }
        if self.view.tab == ProjectTab::Files || self.view.files_loaded {
            if let Some(req) = self.view.request_files() {
                self.tree_worker.start_with(req, self.runner);
            }
            if let Some(req) = self.view.request_selected_preview() {
                self.preview_worker.start_with(req, self.runner);
            }
            // Always drop cached inline diffs on refresh so stale patches/fork points are never reused.
            self.file_diff_worker.cancel();
            self.view.clear_file_diff();
            if self.view.preview_mode == PreviewMode::Diff {
                if let Some(req) = self.view.request_selected_file_diff(false) {
                    self.file_diff_worker.start_with(req, self.runner);
                }
            }
        }
        if self.view.tab == ProjectTab::Changes || self.view.changes_loaded {
            if let Some(req) = self.view.request_changes() {
                self.changes_worker.start_with(req, self.runner);
            }
        }
        self.render(ui);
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

    /// Closes the sheet and stops waiting for read-only background work (in-flight cleans/merges keep running).
    pub fn close(&mut self, ui: &mut Ui) {
        if let Some(w) = &self.widgets {
            ui.close(w.root);
        }
        self.closed();
    }

    /// Polls all background workers (including any mutating job still finishing after the sheet closed).
    pub fn poll(&mut self, ui: &mut Ui) -> bool {
        let mut changed = false;
        if let Some((seq, answer)) = self.mutating.poll() {
            if let Some(action) = self.view.take(seq, answer) {
                self.pending_action = Some(action);
            }
            if self.view.is_open() {
                self.render(ui);
            }
            // Return immediately so a pending mutating action cannot be overwritten in the same tick.
            if self.pending_action.is_some() {
                return true;
            }
            changed = true;
        }
        if let Some((seq, answer)) = self.worker.poll() {
            let listed = matches!(answer, WorktreeAnswer::Listed(Ok(_)));
            if let Some(action) = self.view.take(seq, answer) {
                self.pending_action = Some(action);
            }
            if listed && self.view.is_open() {
                self.checks.start(self.view.start_checks());
            }
            if self.view.is_open() {
                self.render(ui);
            }
            changed = true;
        }
        let checked = self.checks.poll();
        for (checkout, dirty) in &checked {
            self.view.take_check(checkout, *dirty);
        }
        self.checks_wait |= !checked.is_empty();
        // A button pressed now must still be there when it is let go.
        if self.checks_wait && ui.pressed.is_none() {
            self.checks_wait = false;
            if self.view.is_open() {
                self.render(ui);
            }
            changed = true;
        }
        if let Some((seq, answer)) = self.tree_worker.poll() {
            self.view.take(seq, answer);
            if self.view.is_open() {
                self.render(ui);
            }
            changed = true;
        }
        if let Some((seq, answer)) = self.preview_worker.poll() {
            self.view.take(seq, answer);
            if self.view.is_open() {
                self.render(ui);
            }
            changed = true;
        }
        if let Some((seq, answer)) = self.file_diff_worker.poll() {
            self.view.take(seq, answer);
            if self.view.is_open() {
                self.render(ui);
            }
            changed = true;
        }
        if let Some((seq, answer)) = self.changes_worker.poll() {
            self.view.take(seq, answer);
            // Reload the patch for the preserved (or auto-selected first) changed file once changes finish loading.
            if self.view.is_open() {
                if let Some(idx) = self.view.selected_change {
                    if let Some(req) = self.view.select_change(idx) {
                        self.patch_worker.start_with(req, self.runner);
                    }
                }
            }
            if self.view.is_open() {
                self.render(ui);
            }
            changed = true;
        }
        if let Some((seq, answer)) = self.patch_worker.poll() {
            self.view.take(seq, answer);
            if self.view.is_open() {
                self.render(ui);
            }
            changed = true;
        }
        changed
    }

    /// Handles an event if it belongs to the Project sheet.
    pub fn handle(&mut self, ui: &mut Ui, ev: UiEvent) -> bool {
        if !self.view.is_open() {
            return false;
        }
        if self.drag_left(ui, ev) {
            return true;
        }
        let Some(w) = &self.widgets else {
            return false;
        };
        let (
            root,
            close,
            wrap,
            refresh,
            new_worktree,
            tab_files,
            tab_changes,
            tab_worktrees,
            browse_back_main,
            main_changes,
            files_filter,
            files_list,
            preview_mode_file,
            preview_mode_diff,
            file_view_diff,
            file_copy_path,
            file_ask_agent,
            preview_list,
            file_diff_list,
            changes_list,
            changes_open_file,
            changes_full_diff,
            diff_list,
        ) = (
            w.root,
            w.close,
            w.wrap,
            w.refresh,
            w.new_worktree,
            w.tab_files,
            w.tab_changes,
            w.tab_worktrees,
            w.browse_back_main,
            w.main_changes,
            w.files_filter,
            w.files_list,
            w.preview_mode_file,
            w.preview_mode_diff,
            w.file_view_diff,
            w.file_copy_path,
            w.file_ask_agent,
            w.preview_list,
            w.file_diff_list,
            w.changes_list,
            w.changes_open_file,
            w.changes_full_diff,
            w.diff_list,
        );
        match ev {
            UiEvent::Closed(id) if id == root => {
                self.closed();
                true
            }
            UiEvent::Clicked(id) if id == close => {
                self.close(ui);
                true
            }
            UiEvent::Clicked(id) if id == wrap => {
                self.wrap = !self.wrap;
                show_wrap(ui, wrap, self.wrap, &self.palette);
                self.fit_lines(ui);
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
            UiEvent::Clicked(id) if id == tab_files => {
                self.switch_tab(ui, ProjectTab::Files);
                true
            }
            UiEvent::Clicked(id) if id == tab_changes => {
                self.switch_tab(ui, ProjectTab::Changes);
                true
            }
            UiEvent::Clicked(id) if id == tab_worktrees => {
                self.switch_tab(ui, ProjectTab::Worktrees);
                true
            }
            UiEvent::Clicked(id) if id == browse_back_main => {
                self.cancel_browse_workers();
                ui.set_field_text(files_filter, "");
                let req = self.view.switch_to_main_checkout();
                self.start_browse_req(req);
                self.render(ui);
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
            UiEvent::Changed(id) if id == files_filter => {
                let q = ui.field_text(files_filter).to_string();
                self.view.set_file_filter(q);
                self.render_files(ui);
                true
            }
            UiEvent::Submit(id) if id == files_filter => {
                if let Some(req) = self.view.select_first_visible_file() {
                    self.file_diff_worker.cancel();
                    self.preview_worker.start_with(req, self.runner);
                    self.render_files(ui);
                }
                true
            }
            UiEvent::Changed(id) if id == files_list => {
                if let Some(idx) = ui.virtual_selected(files_list) {
                    if let Some(req) = self.view.activate_tree_row(idx) {
                        self.file_diff_worker.cancel();
                        self.preview_worker.start_with(req, self.runner);
                    }
                    self.render_files(ui);
                }
                true
            }
            UiEvent::Clicked(id) if id == preview_mode_file => {
                let _ = self.view.set_preview_mode(PreviewMode::File);
                self.render_files(ui);
                true
            }
            UiEvent::Clicked(id) if id == preview_mode_diff => {
                if let Some(req) = self.view.set_preview_mode(PreviewMode::Diff) {
                    self.file_diff_worker.start_with(req, self.runner);
                }
                self.render_files(ui);
                true
            }
            UiEvent::Clicked(id) if id == file_view_diff => {
                if let (Some(browse), Some(rel)) = (self.view.browse.clone(), self.view.selected_file.clone()) {
                    let repo_name = self.view.repo_name.clone();
                    let file = Some(browse.path.join(&rel));
                    self.close(ui);
                    self.pending_action = Some(WorktreesAction::OpenChanges {
                        repo_name,
                        session_id: browse.session_id,
                        checkout: browse.path,
                        begun: browse.started_at,
                        file,
                    });
                }
                true
            }
            UiEvent::Clicked(id) if id == file_copy_path => {
                if let (Some(checkout), Some(rel)) = (self.view.browse_path(), self.view.selected_file.clone()) {
                    self.pending_action = Some(WorktreesAction::CopyPath(checkout.join(rel)));
                }
                true
            }
            UiEvent::Clicked(id) if id == file_ask_agent => {
                if let Some(rel) = self.view.selected_file.clone() {
                    self.close(ui);
                    self.pending_action = Some(WorktreesAction::AskAboutFile { path: rel });
                }
                true
            }
            UiEvent::Changed(id) if id == changes_list => {
                if let Some(idx) = ui.virtual_selected(changes_list) {
                    if let Some(req) = self.view.select_change(idx) {
                        self.patch_worker.start_with(req, self.runner);
                        self.render_changes(ui);
                    }
                }
                true
            }
            UiEvent::Clicked(id) if id == changes_open_file => {
                self.file_diff_worker.cancel();
                ui.set_field_text(files_filter, "");
                let (list_req, preview_req) = self.view.open_selected_change_in_files();
                self.start_browse_req(list_req);
                self.start_browse_req(preview_req);
                self.render(ui);
                ui.focus(Some(files_list), false);
                true
            }
            UiEvent::Clicked(id) if id == changes_full_diff => {
                if let Some(browse) = self.view.browse.clone() {
                    let repo_name = self.view.repo_name.clone();
                    let file = self.view.selected_change_path().map(|p| browse.path.join(p));
                    self.close(ui);
                    self.pending_action = Some(WorktreesAction::OpenChanges {
                        repo_name,
                        session_id: browse.session_id,
                        checkout: browse.path,
                        begun: browse.started_at,
                        file,
                    });
                }
                true
            }
            UiEvent::Submit(id)
                if id == files_list
                    || id == preview_list
                    || id == file_diff_list
                    || id == changes_list
                    || id == diff_list =>
            {
                true
            }
            UiEvent::Changed(id) if id == preview_list || id == file_diff_list || id == diff_list => true,
            UiEvent::Clicked(id) => {
                let Some(click) = w.clicks.iter().find(|(bid, _)| *bid == id).map(|(_, c)| match c {
                    RowClick::Session(sid) => RowClick::Session(sid.clone()),
                    RowClick::Files(i) => RowClick::Files(*i),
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

    fn switch_tab(&mut self, ui: &mut Ui, tab: ProjectTab) {
        let req = self.view.set_tab(tab);
        self.start_browse_req(req);
        self.render(ui);
        if let Some(w) = &self.widgets {
            match tab {
                ProjectTab::Files => ui.focus(Some(w.files_filter), false),
                ProjectTab::Changes => ui.focus(Some(w.changes_list), false),
                ProjectTab::Worktrees => {}
            }
        }
    }

    fn start_browse_req(&mut self, req: Option<WorktreeRequest>) {
        let Some(req) = req else { return };
        match &req.job {
            WorktreeJob::ListFiles { .. } => self.tree_worker.start_with(req, self.runner),
            WorktreeJob::ReadFile { .. } => self.preview_worker.start_with(req, self.runner),
            WorktreeJob::LoadFileDiff { .. } => self.file_diff_worker.start_with(req, self.runner),
            WorktreeJob::LoadChanges { .. } => self.changes_worker.start_with(req, self.runner),
            WorktreeJob::LoadPatch { .. } => self.patch_worker.start_with(req, self.runner),
            _ => self.worker.start_with(req, self.runner),
        }
    }

    fn handle_row_click(&mut self, ui: &mut Ui, click: RowClick) {
        match click {
            RowClick::Session(sid) => {
                self.close(ui);
                self.pending_action = Some(WorktreesAction::SelectSession(sid));
            }
            RowClick::Files(i) => {
                self.cancel_browse_workers();
                if let Some(w) = &self.widgets {
                    ui.set_field_text(w.files_filter, "");
                }
                let req = self.view.switch_to_worktree_files(i);
                self.start_browse_req(req);
                self.render(ui);
                if let Some(w) = &self.widgets {
                    ui.focus(Some(w.files_filter), false);
                }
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
                let req = self.view.start_clean(&branch, &self.paths);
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

    fn cancel_browse_workers(&mut self) {
        self.tree_worker.cancel();
        self.preview_worker.cancel();
        self.file_diff_worker.cancel();
        self.changes_worker.cancel();
        self.patch_worker.cancel();
    }

    fn closed(&mut self) {
        self.worker.cancel();
        self.checks.cancel();
        self.checks_wait = false;
        self.cancel_browse_workers();
        self.view.close();
        self.visible_tree_rows.borrow_mut().clear();
        self.preview_lines.borrow_mut().clear();
        self.file_diff_lines.borrow_mut().clear();
        self.change_files.borrow_mut().clear();
        self.diff_lines.borrow_mut().clear();
        for rows in [&self.preview_rows, &self.file_diff_rows, &self.diff_rows] {
            rows.borrow_mut().clear();
        }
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
        let w = build(
            ui,
            &self.palette,
            self.visible_tree_rows.clone(),
            self.preview_lines.clone(),
            self.file_diff_lines.clone(),
            self.active_file_lang.clone(),
            self.change_files.clone(),
            self.diff_lines.clone(),
            self.active_diff_lang.clone(),
            [&self.preview_rows, &self.file_diff_rows, &self.diff_rows].map(Rc::clone),
            self.wrap,
        );
        let root = w.root;
        self.widgets = Some(w);
        root
    }

    fn render(&mut self, ui: &mut Ui) {
        if self.widgets.is_none() {
            return;
        }
        self.render_header(ui);
        self.render_worktrees(ui);
        self.render_files(ui);
        self.render_changes(ui);
        ui.damage_all();
    }

    fn render_header(&mut self, ui: &mut Ui) {
        let Some(w) = self.widgets.as_ref() else { return };
        let p = self.palette;

        ui.set_text(w.title, &self.view.repo_name);
        let sub = match self.view.default_branch.as_deref() {
            Some(base) => format!("\u{b7} {base}"),
            None => String::new(),
        };
        ui.set_text(w.subtitle, &sub);
        ui.set_visible(w.subtitle, !sub.is_empty());

        let changes_count = self.view.changes_data.as_ref().map(|d| d.changes.files.len());
        let wt_count = self.view.worktrees_loaded.then_some(self.view.rows.len());

        let tabs = [
            (w.tab_files, ProjectTab::Files, tab_label(ProjectTab::Files, changes_count, wt_count)),
            (w.tab_changes, ProjectTab::Changes, tab_label(ProjectTab::Changes, changes_count, wt_count)),
            (w.tab_worktrees, ProjectTab::Worktrees, tab_label(ProjectTab::Worktrees, changes_count, wt_count)),
        ];
        for (id, tab, label) in tabs {
            let active = self.view.tab == tab;
            ui.set_text(id, &label);
            ui.set_fill(id, active.then_some(p.surface_alt));
            ui.set_border(id, active.then_some((1.0, p.line)));
            ui.set_color(id, if active { p.ink } else { p.muted });
        }

        let show_browse = self.view.tab != ProjectTab::Worktrees
            && self.view.browse.as_ref().is_some_and(|b| !b.is_main());
        ui.set_visible(w.browse_bar, show_browse);
        if show_browse {
            if let Some(b) = &self.view.browse {
                let slug = b.worktree_slug.as_deref().unwrap_or("worktree");
                let text = match b.branch.as_deref().filter(|br| *br != slug) {
                    Some(br) => format!("Browsing {slug} ({br})"),
                    None => format!("Browsing {slug}"),
                };
                ui.set_text(w.browse_label, &text);
            }
        }

        ui.set_visible(w.wrap, self.view.tab != ProjectTab::Worktrees);
        ui.set_visible(w.new_worktree, !self.view.not_git);
        ui.set_visible(w.files_body, self.view.tab == ProjectTab::Files);
        ui.set_visible(w.changes_body, self.view.tab == ProjectTab::Changes);
        ui.set_visible(w.worktrees_body, self.view.tab == ProjectTab::Worktrees);
        ui.set_visible(w.main_bar, !self.view.not_git);
    }

    fn render_worktrees(&mut self, ui: &mut Ui) {
        let Some(w) = self.widgets.as_mut() else { return };
        let p = self.palette;
        let f = fonts();
        w.clicks.clear();
        if self.view.not_git {
            for slot in [w.notice_slot, w.land_slot, w.list] {
                ui.clear(slot);
            }
            ui.paragraph(
                w.list,
                Paragraph::new(NO_GIT, f.sans, TEXT_UI, p.muted).leading(leading(f.sans, LINE_UI)),
                Style::new().w(Len::Fill(1.0)).pad(12.0, 16.0, 12.0, 16.0),
            );
            return;
        }

        let (main_branch, main_pill) = main_summary(self.view.default_branch.as_deref(), self.view.main_dirty);
        ui.set_text(w.main_label, &main_branch);
        ui.clear(w.main_pill_slot);
        if self.view.main_dirty.is_none() && self.view.main_checking {
            pill(ui, w.main_pill_slot, Tone::Idle, "checking\u{2026}", &p);
        } else if (!self.view.loading || self.view.main_dirty.is_some()) && self.view.error.is_none() {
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
            let top = ui.row(card, Style::new().w(Len::Fill(1.0)).gap(8.0).cross(Align::Center));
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
            let bottom = ui.row(card, Style::new().w(Len::Fill(1.0)).gap(8.0).cross(Align::Center));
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
            let files_btn = ui.button(
                actions,
                ghost_btn("Files", f.sans_med, TEXT_SECONDARY, p.body, &p),
                Style::new()
                    .h(Len::Px(CONTROL_H_SM))
                    .pad(10.0, 0.0, 10.0, 0.0)
                    .radius(RADII.badge)
                    .border(1.0, p.line),
            );
            ui.set_name(files_btn, &format!("Browse files in {}", row.slug));
            w.clicks.push((files_btn, RowClick::Files(idx)));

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
                        None if row.checking || self.view.loading => Some(STILL_CHECKING.to_string()),
                        None => Some("Could not check uncommitted files.".to_string()),
                        Some(0) => None,
                        Some(n) => Some(dirty_clean_reason(n)),
                    }
                };
                let clean_btn = ui.button(
                    actions,
                    ghost_btn(
                        "Clean",
                        f.sans_med,
                        TEXT_SECONDARY,
                        if blocked_reason.is_some() { p.muted } else { p.body },
                        &p,
                    ),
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
                } else if row.dirty.is_none() && (row.checking || self.view.loading) {
                    None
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
    }

    fn render_files(&mut self, ui: &mut Ui) {
        let Some(w) = self.widgets.as_ref() else { return };

        let visible_rows = self.view.tree_rows.clone();
        let shown = visible_rows.len();
        let total = self.view.file_entries.len();
        let filtering = !self.view.file_filter.trim().is_empty();
        let count_text = if self.view.files_loading && total == 0 {
            "Loading\u{2026}".to_string()
        } else if filtering {
            format!("{shown} of {total}")
        } else if self.view.files_loaded {
            plural(total, "file")
        } else {
            String::new()
        };
        ui.set_text(w.files_count, &count_text);

        let list_notice = if self.view.files_loading && total == 0 {
            Some("Listing repository files\u{2026}".to_string())
        } else if let Some(err) = &self.view.files_error {
            Some(err.clone())
        } else if self.view.files_loaded && total == 0 {
            Some("No files found in this checkout.".to_string())
        } else if self.view.files_loaded && shown == 0 {
            Some("No files match this filter.".to_string())
        } else if self.view.files_truncated {
            Some(format!("There are more files. The first {total} are listed."))
        } else {
            None
        };
        ui.set_text(w.files_list_notice, list_notice.as_deref().unwrap_or(""));
        ui.set_visible(w.files_list_notice, list_notice.is_some());
        ui.set_color(w.files_list_notice, if self.view.files_error.is_some() { self.palette.red } else { self.palette.muted });

        *self.visible_tree_rows.borrow_mut() = visible_rows;
        ui.set_virtual_count(w.files_list, shown);
        ui.refresh_virtual(w.files_list);
        ui.select_row(w.files_list, self.view.selected_tree_row_index());
        ui.mark_dirty(w.files_list);
        ui.damage_all();

        let has_sel = self.view.selected_file.is_some();
        let is_sensitive = self.view.selected_entry().is_some_and(|e| e.sensitive);
        let can_show_diff = self.view.selected_file_has_changes() && !is_sensitive;
        let p = self.palette;
        ui.set_visible(w.preview_header, has_sel);
        if let Some(rel) = &self.view.selected_file {
            ui.set_text(w.preview_path, rel);
            *self.active_file_lang.borrow_mut() = preview_syntax_lang(rel);
            ui.set_visible(w.preview_mode_track, can_show_diff);
            ui.set_visible(w.file_view_diff, can_show_diff);
            for (id, active) in [
                (w.preview_mode_file, self.view.preview_mode == PreviewMode::File),
                (w.preview_mode_diff, self.view.preview_mode == PreviewMode::Diff),
            ] {
                ui.set_fill(id, active.then_some(p.surface_alt));
                ui.set_border(id, active.then_some((1.0, p.line)));
                ui.set_color(id, if active { p.ink } else { p.muted });
            }
        } else {
            *self.active_file_lang.borrow_mut() = None;
        }

        let in_diff_mode = has_sel && can_show_diff && self.view.preview_mode == PreviewMode::Diff;
        if in_diff_mode {
            let (notice, lines, cut_note, is_err) = if self.view.file_diff_loading {
                (Some("Loading diff\u{2026}".to_string()), Vec::new(), None, false)
            } else if let Some(err) = &self.view.file_diff_error {
                (Some(err.clone()), Vec::new(), None, true)
            } else if self.view.file_diff_lines.is_empty() {
                (
                    Some("No unified diff lines (new or binary file). Use Full diff to inspect.".to_string()),
                    Vec::new(),
                    None,
                    false,
                )
            } else {
                (None, self.view.file_diff_lines.clone(), self.view.file_diff_truncated.clone(), false)
            };
            set_notice_slot(ui, w.preview_notice, notice.as_deref(), TEXT_UI, if is_err { p.red } else { p.muted });
            let lines_changed = *self.file_diff_lines.borrow() != lines;
            let line_count = lines.len();
            *self.file_diff_lines.borrow_mut() = lines;
            ui.set_visible(w.preview_list, false);
            ui.set_visible(w.file_diff_list, true);
            self.fit_file_diff(ui, lines_changed);
            ui.refresh_virtual(w.file_diff_list);
            if lines_changed && line_count > 0 {
                ui.scroll_to_row(w.file_diff_list, 0);
            }
            ui.mark_dirty(w.file_diff_list);
            ui.set_text(w.preview_cut_text, cut_note.as_deref().unwrap_or(""));
            ui.set_visible(w.preview_cut_bar, cut_note.is_some());
        } else {
            let (preview_notice, lines, cut_note) = if !has_sel {
                (Some("Select a file to preview it here.".to_string()), Vec::new(), None)
            } else if self.view.preview_loading {
                (Some("Loading preview\u{2026}".to_string()), Vec::new(), None)
            } else if let Some(err) = &self.view.preview_error {
                (Some(err.clone()), Vec::new(), None)
            } else if let Some(disp) = &self.view.file_preview {
                if let Some(n) = &disp.notice {
                    (Some(n.clone()), Vec::new(), None)
                } else if disp.lines.is_empty() {
                    (Some("Empty file.".to_string()), Vec::new(), disp.truncated_note.clone())
                } else {
                    (None, disp.lines.clone(), disp.truncated_note.clone())
                }
            } else {
                (None, Vec::new(), None)
            };

            let preview_color = if self.view.preview_error.is_some() { p.red } else { p.muted };
            set_notice_slot(ui, w.preview_notice, preview_notice.as_deref(), TEXT_UI, preview_color);

            let lines_changed = *self.preview_lines.borrow() != lines;
            let line_count = lines.len();
            *self.preview_lines.borrow_mut() = lines;
            ui.set_visible(w.file_diff_list, false);
            ui.set_visible(w.preview_list, true);
            self.fit_preview(ui, lines_changed);
            ui.refresh_virtual(w.preview_list);
            if lines_changed && line_count > 0 {
                ui.scroll_to_row(w.preview_list, 0);
            }
            ui.mark_dirty(w.preview_list);

            ui.set_text(w.preview_cut_text, cut_note.as_deref().unwrap_or(""));
            ui.set_visible(w.preview_cut_bar, cut_note.is_some());
        }
    }

    fn render_changes(&mut self, ui: &mut Ui) {
        let Some(w) = self.widgets.as_ref() else { return };

        let files: Vec<FileChange> = self
            .view
            .changes_data
            .as_ref()
            .map(|d| d.changes.files.clone())
            .unwrap_or_default();
        let count = files.len();

        let base_text = match &self.view.changes_data {
            Some(d) if d.branch.as_deref() == Some(d.base.as_str()) => {
                format!("{} \u{b7} {}", plural(count, "file"), d.base)
            }
            Some(d) => format!("{} \u{b7} vs {}", plural(count, "file"), d.base),
            None if self.view.changes_loading => "Checking changes\u{2026}".to_string(),
            None => String::new(),
        };
        ui.set_text(w.changes_base_label, &base_text);

        let list_notice = if self.view.not_git {
            Some(NO_GIT.to_string())
        } else if self.view.changes_loading && count == 0 {
            Some("Loading changed files\u{2026}".to_string())
        } else if let Some(err) = &self.view.changes_error {
            Some(err.clone())
        } else if self.view.changes_loaded && count == 0 {
            let where_label = self
                .view
                .browse
                .as_ref()
                .and_then(|b| b.worktree_slug.as_deref())
                .unwrap_or("this checkout");
            Some(format!("No uncommitted or branch changes in {where_label}."))
        } else {
            None
        };
        let list_color = if self.view.changes_error.is_some() { self.palette.red } else { self.palette.muted };
        set_notice_slot(ui, w.changes_list_notice, list_notice.as_deref(), TEXT_SECONDARY, list_color);

        *self.change_files.borrow_mut() = files;
        ui.set_virtual_count(w.changes_list, count);
        ui.refresh_virtual(w.changes_list);
        ui.select_row(w.changes_list, self.view.selected_change);
        ui.mark_dirty(w.changes_list);
        ui.damage_all();

        let sel_path = self.view.selected_change_path();
        let sel_str = sel_path.as_ref().map(|p| p.to_string_lossy().into_owned());
        ui.set_text(w.diff_path, sel_str.as_deref().unwrap_or(""));
        *self.active_diff_lang.borrow_mut() = sel_str.as_deref().and_then(preview_syntax_lang);
        ui.set_visible(w.changes_open_file, sel_path.is_some());
        ui.set_visible(w.changes_full_diff, self.view.changes_data.is_some() && count > 0);

        let (diff_notice, lines, cut_note) = if count == 0 {
            (
                Some(if self.view.changes_loading {
                    "Checking changes\u{2026}".to_string()
                } else {
                    "No changes to show.".to_string()
                }),
                Vec::new(),
                None,
            )
        } else if sel_path.is_none() {
            (Some("Select a changed file to view its diff.".to_string()), Vec::new(), None)
        } else if self.view.patch_loading {
            (Some("Loading diff\u{2026}".to_string()), Vec::new(), None)
        } else if let Some(err) = &self.view.patch_error {
            (Some(err.clone()), Vec::new(), None)
        } else if self.view.change_patch_lines.is_empty() {
            (
                Some("No unified diff lines (new or binary file). Use Full diff panel to inspect.".to_string()),
                Vec::new(),
                None,
            )
        } else {
            (None, self.view.change_patch_lines.clone(), self.view.change_patch_truncated.clone())
        };

        let diff_color = if self.view.patch_error.is_some() { self.palette.red } else { self.palette.muted };
        set_notice_slot(ui, w.diff_notice, diff_notice.as_deref(), TEXT_UI, diff_color);

        let diff_changed = *self.diff_lines.borrow() != lines;
        let line_count = lines.len();
        *self.diff_lines.borrow_mut() = lines;
        self.fit_diff(ui, diff_changed);
        ui.refresh_virtual(w.diff_list);
        if diff_changed && line_count > 0 {
            ui.scroll_to_row(w.diff_list, 0);
        }

        ui.set_text(w.diff_cut_text, cut_note.as_deref().unwrap_or(""));
        ui.set_visible(w.diff_cut_bar, cut_note.is_some());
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

pub(crate) fn set_notice_slot(ui: &mut Ui, slot: Id, text: Option<&str>, size: f32, color: Color) {
    ui.clear(slot);
    ui.set_visible(slot, text.is_some());
    if let Some(msg) = text {
        let f = fonts();
        ui.paragraph(
            slot,
            Paragraph::new(msg, f.sans, size, color).leading(leading(f.sans, LINE_UI)),
            Style::new().w(Len::Fill(1.0)),
        );
    }
}

fn dialog_size(ui: &Ui) -> (f32, f32) {
    let width = crate::theme::unzoom(ui.size.0);
    let height = crate::theme::unzoom(ui.size.1);
    (
        (width - 2.0 * MARGIN).clamp(MIN_W, MAX_W),
        (height - 2.0 * MARGIN).clamp(MIN_H, MAX_H),
    )
}

fn size_to_window(ui: &mut Ui, root: Id) -> bool {
    let (w, h) = dialog_size(ui);
    let style = &mut ui.nodes[root].style;
    let next_w = Len::Px(w);
    let next_h = Len::Px(h);
    if style.w == next_w && style.h == next_h {
        return false;
    }
    style.w = next_w;
    style.h = next_h;
    ui.mark_dirty(root);
    true
}

fn divider(ui: &mut Ui, parent: Id, p: &Palette) {
    ui.column(parent, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));
}

/// How the lines of a file of `total` lines are drawn: beside their numbers.
pub(crate) fn code_face(total: usize) -> CodeFace {
    CodeFace { font: mono_font(), size: CODE_SIZE, left: gutter_w(total) + CODE_LEFT }
}

fn diff_face() -> CodeFace {
    CodeFace { font: mono_font(), size: CODE_SIZE, left: CODE_LEFT }
}

/// The column of the line numbers, as wide as the last one needs.
fn gutter_w(total: usize) -> f32 {
    if total >= 10_000 {
        62.0
    } else if total >= 1_000 {
        54.0
    } else {
        44.0
    }
}

fn mono_font() -> Font {
    static FONT: OnceLock<Font> = OnceLock::new();
    *FONT.get_or_init(|| {
        std::fs::read(r"C:\Windows\Fonts\consola.ttf")
            .ok()
            .and_then(|bytes| register_font(Vec::leak(bytes)))
            .unwrap_or_else(|| fonts().tab)
    })
}

pub(crate) fn make_tree_row(p: Palette) -> RowMake {
    Rc::new(move |ui: &mut Ui, row: Id| {
        let f = fonts();
        let inner = ui.row(
            row,
            Style::new()
                .w(Len::Fill(1.0))
                .h(Len::Fill(1.0))
                .pad(10.0, 0.0, 10.0, 0.0)
                .gap(5.0)
                .cross(Align::Center),
        );
        ui.text(inner, Label::new("", f.sans, TEXT_SECONDARY, p.muted), Style::new().w(Len::Px(12.0)));
        ui.text(
            inner,
            Label::new("", f.sans, TEXT_SECONDARY, p.body).ellipsis(Ellipsis::Middle),
            Style::new().w(Len::Fill(1.0)),
        );
        ui.text(inner, Label::new("", f.sans_med, TEXT_SECONDARY, p.muted), Style::new());
        ui.text(inner, Label::new("", f.tab_med, TEXT_SECONDARY, p.amber), Style::new());
    })
}

pub(crate) fn bind_tree_row(entries: Rc<RefCell<Vec<FileTreeRow>>>, p: Palette) -> RowBind {
    Rc::new(move |ui: &mut Ui, row: Id, index: usize| {
        let rows = entries.borrow();
        let Some(entry) = rows.get(index) else { return };
        let Some(&inner) = ui.nodes[row].children.first() else { return };
        let &[chev_id, path_id, hidden_id, status_id] = ui.nodes[inner].children.as_slice() else { return };
        let z = crate::theme::zoom();
        ui.nodes[inner].style.pad = [(10.0 + entry.depth as f32 * 14.0) * z, 0.0, 10.0 * z, 0.0];
        ui.mark_dirty(inner);
        let chev = if entry.is_dir {
            if entry.expanded { "\u{25be}" } else { "\u{25b8}" }
        } else {
            ""
        };
        ui.set_text(chev_id, chev);
        ui.set_text(path_id, &entry.label);
        let ink = if entry.is_dir {
            p.ink
        } else if entry.sensitive {
            p.muted
        } else {
            p.body
        };
        ui.set_color(path_id, ink);
        ui.set_text(hidden_id, if entry.sensitive { "hidden" } else { "" });
        if let Some(st) = entry.status {
            let (code, tone) = status_badge(st);
            let (st_ink, _) = tone.colors(&p);
            ui.set_text(status_id, code);
            ui.set_color(status_id, st_ink);
        } else {
            ui.set_text(status_id, "");
        }
    })
}

pub(crate) fn make_code_row(p: Palette, store: CodeRowStore) -> RowMake {
    Rc::new(move |ui: &mut Ui, row: Id| {
        let data = Rc::new(RefCell::new(CodeLineData { num: None, spans: Vec::new(), gutter_w: gutter_w(0) }));
        store.borrow_mut().insert(row, data.clone());
        let paint = Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            let state = data.borrow();
            let font = mono_font();
            let z = crate::theme::zoom();
            let baseline = r.y + (r.h - font.line_height(CODE_SIZE)) * 0.5 + font.ascent(CODE_SIZE);
            let gw = state.gutter_w * z;
            if let Some(ref num) = state.num {
                let x = (r.x + gw - num.width).max(r.x + 6.0 * z);
                c.draw_text(num, x, baseline, p.muted);
            }
            let mut x = r.x + gw + CODE_LEFT * z;
            for (run, color) in &state.spans {
                c.draw_text(run, x, baseline, *color);
                x += run.width;
            }
        });
        ui.custom(row, paint, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)));
    })
}

pub(crate) fn bind_code_row(
    lines: Rc<RefCell<Vec<String>>>,
    rows: Rc<RefCell<WrappedRows>>,
    active_lang: Rc<RefCell<Option<SyntaxLang>>>,
    store: CodeRowStore,
    p: Palette,
) -> RowBind {
    Rc::new(move |ui: &mut Ui, row: Id, index: usize| {
        let mut wrapped = rows.borrow_mut();
        let Some(piece) = wrapped.get(index).cloned() else { return };
        let lines = lines.borrow();
        let Some(line) = lines.get(piece.source_index) else { return };
        let Some(data) = store.borrow().get(&row).cloned() else { return };
        let font = mono_font();
        let lang = *active_lang.borrow();
        let tokens = wrapped.tokens(piece.source_index, lang, || line.clone());
        let rest = if lang.is_some() { p.muted } else { p.body };
        let mut state = data.borrow_mut();
        // A row that goes on with the line above has no number.
        state.num = piece.line_no.map(|n| shape(font, CODE_SIZE, &n.to_string()));
        state.spans = piece
            .pieces(&tokens)
            .into_iter()
            .map(|(text, kind)| (shape(font, CODE_SIZE, text), kind.map_or(rest, |k| token_color(k, &p))))
            .collect();
        state.gutter_w = gutter_w(lines.len());
        drop(state);
        if let Some(&paint_id) = ui.nodes[row].children.first() {
            ui.mark_dirty(paint_id);
        }
    })
}

fn make_change_row(p: Palette) -> RowMake {
    Rc::new(move |ui: &mut Ui, row: Id| {
        let f = fonts();
        let inner = ui.row(
            row,
            Style::new()
                .w(Len::Fill(1.0))
                .h(Len::Fill(1.0))
                .pad(12.0, 0.0, 10.0, 0.0)
                .gap(8.0)
                .cross(Align::Center),
        );
        ui.text(
            inner,
            Label::new("", f.sans, TEXT_SECONDARY, p.body).ellipsis(Ellipsis::Middle),
            Style::new().w(Len::Fill(1.0)),
        );
        ui.text(inner, Label::new("", f.tab_med, TEXT_SECONDARY, p.green), Style::new());
        ui.text(inner, Label::new("", f.tab_med, TEXT_SECONDARY, p.red), Style::new());
    })
}

fn bind_change_row(files: Rc<RefCell<Vec<FileChange>>>, p: Palette) -> RowBind {
    Rc::new(move |ui: &mut Ui, row: Id, index: usize| {
        let rows = files.borrow();
        let Some(file) = rows.get(index) else { return };
        let Some(&inner) = ui.nodes[row].children.first() else { return };
        let &[path_id, added_id, removed_id] = ui.nodes[inner].children.as_slice() else { return };
        ui.set_text(path_id, &file.path.to_string_lossy());
        match (file.added, file.removed) {
            (Some(a), Some(r)) => {
                ui.set_text(added_id, &format!("+{a}"));
                ui.set_color(added_id, p.green);
                ui.set_text(removed_id, &format!("\u{2212}{r}"));
            }
            _ => {
                ui.set_text(added_id, "bin");
                ui.set_color(added_id, p.muted);
                ui.set_text(removed_id, "");
            }
        }
    })
}

fn make_diff_row(p: Palette, store: DiffRowStore) -> RowMake {
    Rc::new(move |ui: &mut Ui, row: Id| {
        let data = Rc::new(RefCell::new(DiffLineData { kind: LineKind::Context, prefix: None, spans: Vec::new() }));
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
            let font = mono_font();
            let baseline = r.y + (r.h - font.line_height(CODE_SIZE)) * 0.5 + font.ascent(CODE_SIZE);
            let mut x = r.x + CODE_LEFT * crate::theme::zoom();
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

fn bind_diff_row(
    lines: Rc<RefCell<Vec<PatchLine>>>,
    rows: Rc<RefCell<WrappedRows>>,
    active_lang: Rc<RefCell<Option<SyntaxLang>>>,
    store: DiffRowStore,
    p: Palette,
) -> RowBind {
    Rc::new(move |ui: &mut Ui, row: Id, index: usize| {
        let mut wrapped = rows.borrow_mut();
        let Some(piece) = wrapped.get(index).cloned() else { return };
        let lines = lines.borrow();
        let Some(line) = lines.get(piece.source_index) else { return };
        let Some(data) = store.borrow().get(&row).cloned() else { return };
        let font = mono_font();
        let sign = line.prefix();
        let lang = active_lang.borrow().filter(|_| line.is_code());
        let tokens = wrapped.tokens(piece.source_index, lang, || line.code());
        let ink = match line.kind {
            LineKind::Added => p.green,
            LineKind::Removed => p.red,
            LineKind::Context => p.body,
            LineKind::Hunk => p.google,
            LineKind::FileHeader | LineKind::Note => p.muted,
        };
        // In a highlighted line only the mark of a line cut short has no colour of its own.
        let rest = if lang.is_some() { p.muted } else { ink };
        let mut state = data.borrow_mut();
        state.kind = line.kind;
        // The rows below the first leave the sign's place empty, so the code stays in its column.
        state.prefix = sign.map(|s| (shape(font, CODE_SIZE, if piece.continuation { " " } else { s }), ink));
        state.spans = piece
            .pieces(&tokens)
            .into_iter()
            .map(|(text, kind)| (shape(font, CODE_SIZE, text), kind.map_or(rest, |k| token_color(k, &p))))
            .collect();
        drop(state);
        if let Some(&paint_id) = ui.nodes[row].children.first() {
            ui.mark_dirty(paint_id);
        }
    })
}

fn build_tab_btn(ui: &mut Ui, parent: Id, text: &str, name: &str, p: &Palette) -> Id {
    let f = fonts();
    let id = ui.button(
        parent,
        ghost_btn(text, f.sans_med, TEXT_SECONDARY, p.muted, p),
        Style::new()
            .h(Len::Px(22.0))
            .pad(10.0, 0.0, 10.0, 0.0)
            .radius(RADII.badge)
            .border(1.0, Color::TRANSPARENT),
    );
    ui.set_name(id, name);
    id
}

#[allow(clippy::too_many_arguments)]
fn build(
    ui: &mut Ui,
    p: &Palette,
    visible_tree_rows: Rc<RefCell<Vec<FileTreeRow>>>,
    preview_lines: Rc<RefCell<Vec<String>>>,
    file_diff_lines: Rc<RefCell<Vec<PatchLine>>>,
    active_file_lang: Rc<RefCell<Option<SyntaxLang>>>,
    change_files: Rc<RefCell<Vec<FileChange>>>,
    diff_lines: Rc<RefCell<Vec<PatchLine>>>,
    active_diff_lang: Rc<RefCell<Option<SyntaxLang>>>,
    [preview_rows, file_diff_rows, diff_rows]: [Rc<RefCell<WrappedRows>>; 3],
    wrap: bool,
) -> Widgets {
    let f = fonts();
    let mut overlay = modal_overlay();
    overlay.close_on_outside = true;
    let root = ui.overlay(
        overlay,
        Style::new().size(MAX_W, MAX_H).fill(p.surface).border(1.0, p.line).radius(RADII.composer),
    );
    ui.set_name(root, "Project");

    // Header
    let header = ui.row(
        root,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(46.0))
            .pad(16.0, 0.0, 12.0, 0.0)
            .gap(8.0)
            .cross(Align::Center),
    );
    let title_box = ui.row(header, Style::new().w(Len::Fill(1.0)).gap(6.0).cross(Align::Center));
    let title = ui.text(
        title_box,
        Label::new("", f.sans_semi, TEXT_TITLE, p.ink).ellipsis(Ellipsis::End),
        Style::new(),
    );
    let subtitle = ui.text(
        title_box,
        Label::new("", f.tab, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End),
        Style::new().w(Len::Fill(1.0)),
    );

    // Left of the tabs, so they stay where they are when it goes.
    let wrap_style = Style::new().h(Len::Px(CONTROL_H_SM)).pad(8.0, 0.0, 8.0, 0.0).radius(RADII.control);
    let wrap = wrap_button(ui, header, TEXT_SECONDARY, wrap_style, wrap, p);

    // Segmented tabs: Files | Changes (N) | Worktrees (N)
    let tab_track = ui.row(
        header,
        Style::new()
            .pad(2.0, 2.0, 2.0, 2.0)
            .gap(2.0)
            .cross(Align::Center)
            .radius(RADII.control)
            .fill(p.bg)
            .border(1.0, p.line),
    );
    let tab_files = build_tab_btn(ui, tab_track, "Files", "Project files tab", p);
    let tab_changes = build_tab_btn(ui, tab_track, "Changes", "Project changes tab", p);
    let tab_worktrees = build_tab_btn(ui, tab_track, "Worktrees", "Project worktrees tab", p);

    let refresh = ui.button(
        header,
        ghost_btn("Refresh", f.sans_med, TEXT_SECONDARY, p.body, p),
        Style::new().h(Len::Px(CONTROL_H_SM)).pad(10.0, 0.0, 10.0, 0.0).radius(RADII.control).border(1.0, p.line),
    );
    ui.set_name(refresh, "Refresh project");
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
    ui.set_name(close, "Close project sheet");
    divider(ui, root, p);

    // Optional banner when browsing a worktree instead of main checkout
    let browse_bar = ui.row(
        root,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(34.0))
            .pad(16.0, 0.0, 12.0, 0.0)
            .gap(8.0)
            .cross(Align::Center)
            .fill(p.ember_soft),
    );
    let browse_label = ui.text(
        browse_bar,
        Label::new("", f.sans_med, TEXT_SECONDARY, p.ember_bright).ellipsis(Ellipsis::Middle),
        Style::new().w(Len::Fill(1.0)),
    );
    let browse_back_main = ui.button(
        browse_bar,
        ghost_btn("Back to main", f.sans_med, TEXT_SECONDARY, p.ink, p),
        Style::new().h(Len::Px(22.0)).pad(8.0, 0.0, 8.0, 0.0).radius(RADII.badge).border(1.0, p.line),
    );
    ui.set_name(browse_back_main, "Switch back to main checkout");
    ui.set_visible(browse_bar, false);

    // ── Worktrees tab body ──────────────────────────────────────────────────────────────────────────────
    let worktrees_body = ui.column(root, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)));

    let summary = ui.row(
        worktrees_body,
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
    divider(ui, worktrees_body, p);

    let notice_slot = ui.column(worktrees_body, Style::new().w(Len::Fill(1.0)).pad(16.0, 8.0, 16.0, 0.0));
    let land_slot = ui.column(worktrees_body, Style::new().w(Len::Fill(1.0)).pad(16.0, 10.0, 16.0, 0.0));
    let list = ui.list(
        worktrees_body,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Fill(1.0))
            .pad(16.0, 12.0, 16.0 + SCROLL_CLEARANCE, 12.0)
            .gap(8.0),
    );
    ui.set_name(list, "Worktrees list");

    // ── Files tab body ──────────────────────────────────────────────────────────────────────────────────
    let files_body = ui.row(
        root,
        Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).pad(1.0, 0.0, 1.0, 8.0),
    );
    let files_left = ui.column(files_body, Style::new().w(Len::Px(LEFT_PANE_W)).h(Len::Fill(1.0)).fill(p.bg));
    let filter_wrap = ui.column(
        files_left,
        Style::new().w(Len::Fill(1.0)).pad(10.0, 10.0, 10.0, 6.0).gap(4.0),
    );
    let mut filter_field = Field::new("", f.sans, TEXT_SECONDARY, p.ink).placeholder("Filter files\u{2026}", p.muted);
    filter_field.focus_ring = false;
    let files_filter = ui.field(
        filter_wrap,
        filter_field,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(28.0))
            .pad(8.0, 0.0, 8.0, 0.0)
            .radius(RADII.control)
            .fill(p.surface)
            .border(1.0, p.line),
    );
    ui.set_name(files_filter, "Filter repository files");
    let files_count = ui.text(
        filter_wrap,
        Label::new("", f.sans, TEXT_SECONDARY, p.muted),
        Style::new().pad(2.0, 0.0, 2.0, 0.0),
    );
    let files_list_notice = ui.text(
        files_left,
        Label::new("", f.sans, TEXT_SECONDARY, p.muted),
        Style::new().w(Len::Fill(1.0)).pad(12.0, 8.0, 12.0, 8.0),
    );
    let files_list = ui.virtual_list(
        files_left,
        0,
        FILE_ROW_H,
        make_tree_row(*p),
        bind_tree_row(visible_tree_rows, *p),
        Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).fill(p.bg),
    );
    ui.set_name(files_list, "Repository files");
    let files_edge = ui.splitter(files_body, Split::Vertical, p.line);
    ui.set_name(files_edge, "Resize the file tree");

    let files_right = ui.column(files_body, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).fill(p.bg));
    let preview_header = ui.row(
        files_right,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(38.0))
            .pad(12.0, 0.0, 10.0, 0.0)
            .gap(6.0)
            .cross(Align::Center)
            .fill(p.surface_alt),
    );
    let preview_path = ui.text(
        preview_header,
        Label::new("", f.tab, TEXT_SECONDARY, p.ink).ellipsis(Ellipsis::Middle),
        Style::new().w(Len::Fill(1.0)),
    );
    let preview_mode_track = ui.row(
        preview_header,
        Style::new()
            .pad(2.0, 2.0, 2.0, 2.0)
            .gap(2.0)
            .cross(Align::Center)
            .radius(RADII.badge)
            .fill(p.bg)
            .border(1.0, p.line),
    );
    let preview_mode_file = build_tab_btn(ui, preview_mode_track, "File", "Show full file content", p);
    let preview_mode_diff = build_tab_btn(ui, preview_mode_track, "Diff", "Show inline file diff", p);
    let file_view_diff = ui.button(
        preview_header,
        ghost_btn("Full diff", f.sans_med, TEXT_SECONDARY, p.body, p),
        Style::new().h(Len::Px(CONTROL_H_SM)).pad(8.0, 0.0, 8.0, 0.0).radius(RADII.badge).border(1.0, p.line),
    );
    ui.set_name(file_view_diff, "Open full interactive diff for this file");
    let file_copy_path = ui.button(
        preview_header,
        ghost_btn("Copy path", f.sans_med, TEXT_SECONDARY, p.body, p),
        Style::new().h(Len::Px(CONTROL_H_SM)).pad(8.0, 0.0, 8.0, 0.0).radius(RADII.badge).border(1.0, p.line),
    );
    ui.set_name(file_copy_path, "Copy full file path");
    let file_ask_agent = ui.button(
        preview_header,
        btn("Ask agent", f.sans_med, TEXT_SECONDARY, p.on_accent, p.accent_hover),
        Style::new().h(Len::Px(CONTROL_H_SM)).pad(10.0, 0.0, 10.0, 0.0).radius(RADII.badge).fill(p.accent),
    );
    ui.set_name(file_ask_agent, "Ask agent about this file");
    divider(ui, files_right, p);

    let preview_notice = ui.column(
        files_right,
        Style::new().w(Len::Fill(1.0)).pad(14.0, 14.0, 14.0, 14.0),
    );
    let preview_cut_bar = ui.row(
        files_right,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(28.0))
            .pad(14.0, 0.0, 14.0, 0.0)
            .cross(Align::Center)
            .fill(p.surface_alt),
    );
    let preview_cut_text = ui.text(
        preview_cut_bar,
        Label::new("", f.sans, TEXT_SECONDARY, p.amber),
        Style::new().w(Len::Fill(1.0)),
    );
    let code_store: CodeRowStore = Rc::new(RefCell::new(HashMap::new()));
    let preview_list = ui.virtual_list(
        files_right,
        0,
        LINE_ROW_H,
        make_code_row(*p, code_store.clone()),
        bind_code_row(preview_lines, preview_rows, active_file_lang.clone(), code_store, *p),
        Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).fill(p.bg),
    );
    ui.set_name(preview_list, "File preview");
    let file_diff_store: DiffRowStore = Rc::new(RefCell::new(HashMap::new()));
    let file_diff_list = ui.virtual_list(
        files_right,
        0,
        LINE_ROW_H,
        make_diff_row(*p, file_diff_store.clone()),
        bind_diff_row(file_diff_lines, file_diff_rows, active_file_lang, file_diff_store, *p),
        Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).fill(p.bg),
    );
    ui.set_name(file_diff_list, "Inline file diff");
    ui.set_visible(file_diff_list, false);
    ui.set_visible(preview_mode_track, false);
    ui.set_visible(preview_header, false);
    ui.set_visible(preview_cut_bar, false);
    ui.set_visible(files_list_notice, false);
    ui.set_visible(files_body, false);

    // ── Changes tab body ────────────────────────────────────────────────────────────────────────────────
    let changes_body = ui.row(
        root,
        Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).pad(1.0, 0.0, 1.0, 8.0),
    );
    let changes_left = ui.column(changes_body, Style::new().w(Len::Px(LEFT_PANE_W)).h(Len::Fill(1.0)).fill(p.bg));
    let changes_left_hdr = ui.row(
        changes_left,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(38.0))
            .pad(12.0, 0.0, 10.0, 0.0)
            .cross(Align::Center)
            .fill(p.surface_alt),
    );
    let changes_base_label = ui.text(
        changes_left_hdr,
        Label::new("", f.sans_med, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End),
        Style::new().w(Len::Fill(1.0)),
    );
    divider(ui, changes_left, p);
    let changes_list_notice = ui.column(
        changes_left,
        Style::new().w(Len::Fill(1.0)).pad(12.0, 10.0, 12.0, 10.0),
    );
    let changes_list = ui.virtual_list(
        changes_left,
        0,
        FILE_ROW_H,
        make_change_row(*p),
        bind_change_row(change_files, *p),
        Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).fill(p.bg),
    );
    ui.set_name(changes_list, "Changed files");
    let changes_edge = ui.splitter(changes_body, Split::Vertical, p.line);
    ui.set_name(changes_edge, "Resize the changed files list");

    let changes_right = ui.column(changes_body, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).fill(p.bg));
    let diff_header = ui.row(
        changes_right,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(38.0))
            .pad(12.0, 0.0, 10.0, 0.0)
            .gap(8.0)
            .cross(Align::Center)
            .fill(p.surface_alt),
    );
    let diff_path = ui.text(
        diff_header,
        Label::new("", f.tab, TEXT_SECONDARY, p.ink).ellipsis(Ellipsis::Middle),
        Style::new().w(Len::Fill(1.0)),
    );
    let changes_open_file = ui.button(
        diff_header,
        ghost_btn("Open in Files", f.sans_med, TEXT_SECONDARY, p.body, p),
        Style::new().h(Len::Px(CONTROL_H_SM)).pad(8.0, 0.0, 8.0, 0.0).radius(RADII.badge).border(1.0, p.line),
    );
    ui.set_name(changes_open_file, "Open full file in Files tab");
    let changes_full_diff = ui.button(
        diff_header,
        btn("Full diff panel", f.sans_med, TEXT_SECONDARY, p.body, p.surface_hover),
        Style::new()
            .h(Len::Px(CONTROL_H_SM))
            .pad(10.0, 0.0, 10.0, 0.0)
            .radius(RADII.badge)
            .fill(p.surface)
            .border(1.0, p.line),
    );
    ui.set_name(changes_full_diff, "Open full interactive diff panel");
    divider(ui, changes_right, p);

    let diff_notice = ui.column(
        changes_right,
        Style::new().w(Len::Fill(1.0)).pad(14.0, 14.0, 14.0, 14.0),
    );
    let diff_cut_bar = ui.row(
        changes_right,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(28.0))
            .pad(14.0, 0.0, 14.0, 0.0)
            .cross(Align::Center)
            .fill(p.surface_alt),
    );
    let diff_cut_text = ui.text(
        diff_cut_bar,
        Label::new("", f.sans, TEXT_SECONDARY, p.amber),
        Style::new().w(Len::Fill(1.0)),
    );
    let diff_store: DiffRowStore = Rc::new(RefCell::new(HashMap::new()));
    let diff_list = ui.virtual_list(
        changes_right,
        0,
        LINE_ROW_H,
        make_diff_row(*p, diff_store.clone()),
        bind_diff_row(diff_lines, diff_rows, active_diff_lang, diff_store, *p),
        Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).fill(p.bg),
    );
    ui.set_name(diff_list, "Unified diff preview");
    ui.set_visible(diff_cut_bar, false);
    ui.set_visible(changes_list_notice, false);
    ui.set_visible(changes_body, false);

    Widgets {
        root,
        title,
        subtitle,
        tab_files,
        tab_changes,
        tab_worktrees,
        wrap,
        refresh,
        new_worktree,
        close,
        browse_bar,
        browse_label,
        browse_back_main,
        worktrees_body,
        main_bar: summary,
        main_label,
        main_pill_slot,
        count_label,
        main_changes,
        notice_slot,
        land_slot,
        list,
        clicks: Vec::new(),
        files_body,
        files_left,
        files_edge,
        files_filter,
        files_count,
        files_list,
        files_list_notice,
        preview_header,
        preview_path,
        preview_mode_track,
        preview_mode_file,
        preview_mode_diff,
        file_view_diff,
        file_copy_path,
        file_ask_agent,
        preview_notice,
        preview_cut_bar,
        preview_cut_text,
        preview_list,
        file_diff_list,
        changes_body,
        changes_left,
        changes_edge,
        changes_base_label,
        changes_list,
        changes_list_notice,
        diff_path,
        changes_open_file,
        changes_full_diff,
        diff_notice,
        diff_cut_bar,
        diff_cut_text,
        diff_list,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{theme_for, DARK};
    use crate::worktree_jobs::test_paths;
    use hearth_core::git::{ProjectWorktrees, RepoDirListing, SessionChanges};
    use std::path::Path;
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

    fn listed(entries: Vec<RepoEntry>) -> Result<RepoDirListing, String> {
        Ok(RepoDirListing { entries, truncated: false })
    }

    /// It showed git's own errors in red, a page of them for a file's changes.
    #[test]
    fn a_folder_without_git_shows_its_files_and_says_the_rest_calmly() {
        let top = std::env::temp_dir().join(format!("hearth-sheet-no-git-{}", std::process::id()));
        std::fs::create_dir_all(&top).unwrap();
        std::fs::write(top.join("a.txt"), "hi\n").unwrap();
        let mut ui = Ui::new(theme_for(&DARK));
        ui.size = (1020.0, 640.0);
        let mut panel = WorktreesPanel::with_runner(DARK, test_paths(), crate::worktree_jobs::run);
        let settle = |ui: &mut Ui, panel: &mut WorktreesPanel| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while panel.is_waiting() {
                assert!(Instant::now() < deadline, "worker did not answer");
                panel.poll(ui);
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        panel.open(&mut ui, "notes".into(), top.clone(), Vec::new(), Vec::new());
        settle(&mut ui, &mut panel);
        assert_eq!(panel.view.tab, ProjectTab::Files);
        assert_eq!(panel.view.tree_rows.iter().map(|r| r.path.as_str()).collect::<Vec<_>>(), ["a.txt"]);
        let req = panel.view.activate_tree_row(0);
        panel.start_browse_req(req);
        settle(&mut ui, &mut panel);
        assert_eq!(panel.view.preview_error, None);
        for tab in [ProjectTab::Changes, ProjectTab::Worktrees] {
            panel.switch_tab(&mut ui, tab);
            panel.refresh(&mut ui, Vec::new(), Vec::new());
            settle(&mut ui, &mut panel);
            assert_eq!((&panel.view.error, &panel.view.changes_error, &panel.view.files_error), (&None, &None, &None));
            assert!(!ui.nodes[panel.widgets.as_ref().unwrap().main_bar].visible);
        }
        let _ = std::fs::remove_dir_all(&top);
    }

    #[test]
    fn opened_on_a_worktrees_file_it_keeps_both_while_the_worktrees_are_listed() {
        let mut view = WorktreesView::default();
        let root = PathBuf::from("D:/code/no-such-demo");
        let browse = BrowseCheckout {
            path: PathBuf::from("D:/wt/feat"),
            worktree_slug: Some("feat".into()),
            branch: Some("hearth/feat".into()),
            session_id: Some("s1".into()),
            started_at: None,
        };
        let asked = view.open_files("demo".into(), root.clone(), Vec::new(), Vec::new(), browse.clone(), Some("src/ui/main.rs".into()));
        let [list, files, file] = asked.as_slice() else { panic!("three things to read: {asked:?}") };
        assert!(matches!(&list.job, WorktreeJob::List { repo_root, .. } if *repo_root == root));
        assert!(matches!(&files.job, WorktreeJob::ListFiles { checkout } if *checkout == browse.path));
        assert!(matches!(&file.job, WorktreeJob::ReadFile { checkout, rel } if *checkout == browse.path && rel == "src/ui/main.rs"));
        let worktrees = ProjectWorktrees { default_branch: Some("main".into()), main_dirty: Some(0), worktrees: vec![wt("feat", true, Some(0), Some(0), Some(0), false)] };
        view.take(list.seq, WorktreeAnswer::Listed(Ok(worktrees)));
        view.take(files.seq, WorktreeAnswer::FilesListed { checkout: browse.path.clone(), result: listed(vec![entry("src/ui/main.rs", None, false)]) });
        assert_eq!((view.tab, view.browse.as_ref()), (ProjectTab::Files, Some(&browse)));
        assert_eq!(view.selected_tree_row_index(), Some(2), "its folders are open: {:?}", view.tree_rows);
    }

    fn entry(path: &str, status: Option<FileStatus>, sensitive: bool) -> RepoEntry {
        let name = path.rsplit('/').next().unwrap_or(path).to_string();
        RepoEntry { name, path: path.into(), is_dir: false, size: Some(128), status, sensitive }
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

        assert!(view.start_clean("hearth/dirty-wt", &test_paths()).is_none());
        assert!(view.notice.as_deref().is_some_and(|n| n.contains("3 uncommitted changes")));

        assert!(view.start_clean("hearth/live-wt", &test_paths()).is_none());
        assert!(view.notice.as_deref().is_some_and(|n| n.contains("active session")));

        assert!(view.start_clean("ext-wt", &test_paths()).is_none());
        assert!(view.notice.as_deref().is_some_and(|n| n.contains("Only Hearth worktrees")));

        let keep_req = view.start_clean("hearth/unmerged-wt", &test_paths()).expect("unmerged clean allowed");
        assert!(view.is_busy(), "busy while cleaning blocks overlapping actions");
        assert!(view.start_clean("hearth/merged-wt", &test_paths()).is_none(), "cannot overlap two cleans");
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

        let del_req = view.start_clean("hearth/merged-wt", &test_paths()).expect("merged clean allowed");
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
    fn the_list_shows_before_the_changes_and_again_at_once_when_reopened() {
        let root = PathBuf::from("D:/code/demo");
        let quick = || ProjectWorktrees {
            default_branch: Some("main".into()),
            main_dirty: None,
            worktrees: vec![wt("a", true, None, Some(1), Some(0), false), wt("b", true, None, Some(0), Some(2), true)],
        };
        let words = |view: &WorktreesView, i: usize| view.rows[i].pills().into_iter().map(|p| p.text).collect::<Vec<_>>();
        let mut view = WorktreesView::default();
        let req = view.open("demo".into(), root.clone(), Vec::new(), Vec::new());
        view.take(req.seq, WorktreeAnswer::Listed(Ok(quick())));
        assert_eq!(view.start_checks(), [root.clone(), "D:/wt/a".into(), "D:/wt/b".into()]);
        assert_eq!(words(&view, 0), ["checking\u{2026}", "1 ahead"]);
        assert!(view.start_clean("hearth/b", &test_paths()).is_none());
        assert_eq!(view.notice.as_deref(), Some(STILL_CHECKING));

        view.take_check(Path::new("D:/wt/a"), Some(2));
        view.take_check(&root, Some(0));
        assert_eq!((words(&view, 0), view.main_dirty), (vec!["dirty (2)".to_string(), "1 ahead".into()], Some(0)));
        assert_eq!(words(&view, 1)[0], "checking\u{2026}", "the others go on");
        view.take_check(Path::new("D:/wt/b"), None);
        assert_eq!(words(&view, 1)[0], "unknown", "it could not be read");

        // Opened again it shows what it knew, also while it looks once more.
        view.close();
        let req = view.open("demo".into(), root, Vec::new(), Vec::new());
        assert_eq!((view.rows.len(), words(&view, 0)[0].as_str()), (2, "dirty (2)"));
        view.take(req.seq, WorktreeAnswer::Listed(Ok(quick())));
        assert_eq!(view.start_checks().len(), 3);
        assert_eq!(words(&view, 0)[0], "dirty (2)");
        view.take_check(Path::new("D:/wt/a"), Some(0));
        assert_eq!(words(&view, 0), ["1 ahead"]);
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
        let mut panel = WorktreesPanel::with_runner(DARK, test_paths(), fake_runner);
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

    #[test]
    fn tab_switching_and_in_memory_file_filtering() {
        assert_eq!(tab_label(ProjectTab::Files, Some(3), Some(2)), "Files");
        assert_eq!(tab_label(ProjectTab::Changes, None, None), "Changes");
        assert_eq!(tab_label(ProjectTab::Changes, Some(4), None), "Changes (4)");
        assert_eq!(tab_label(ProjectTab::Worktrees, None, None), "Worktrees");
        assert_eq!(tab_label(ProjectTab::Worktrees, None, Some(2)), "Worktrees (2)");

        let mut view = WorktreesView::default();
        let list_req = view.open("demo".into(), PathBuf::from("D:/code/demo"), Vec::new(), Vec::new());
        assert_eq!(view.tab, ProjectTab::Worktrees);
        view.take(
            list_req.seq,
            WorktreeAnswer::Listed(Ok(ProjectWorktrees {
                default_branch: Some("main".into()),
                main_dirty: Some(0),
                worktrees: Vec::new(),
            })),
        );

        let files_req = view.set_tab(ProjectTab::Files).expect("lazy load files");
        assert_eq!(view.tab, ProjectTab::Files);
        assert!(matches!(files_req.job, WorktreeJob::ListFiles { ref checkout } if checkout == Path::new("D:/code/demo")));

        view.take(
            files_req.seq,
            WorktreeAnswer::FilesListed {
                checkout: PathBuf::from("D:/code/demo"),
                result: listed(vec![
                    entry("src/main.rs", Some(FileStatus::Modified), false),
                    entry("src/worktrees_panel.rs", Some(FileStatus::Added), false),
                    entry(".env", Some(FileStatus::Untracked), true),
                ]),
            },
        );
        assert_eq!(view.filtered_indices, vec![0, 1, 2]);

        // Filtering is purely in-memory on cached entries.
        view.set_file_filter("PANEL".into());
        assert_eq!(view.filtered_indices, vec![1]);
        view.set_file_filter("rs".into());
        assert_eq!(view.filtered_indices, vec![0, 1]);
        view.set_file_filter("missing".into());
        assert!(view.filtered_indices.is_empty());
        view.set_file_filter("".into());
        assert_eq!(view.filtered_indices, vec![0, 1, 2]);

        // Switching back to an already loaded Files tab does not re-request.
        let ch_req = view.set_tab(ProjectTab::Changes).expect("lazy load changes");
        assert!(matches!(ch_req.job, WorktreeJob::LoadChanges { .. }));
        assert!(view.set_tab(ProjectTab::Files).is_none());
        view.take(
            ch_req.seq,
            WorktreeAnswer::ChangesLoaded {
                checkout: PathBuf::from("D:/code/demo"),
                result: Ok(LoadedChanges {
                    checkout: PathBuf::from("D:/code/demo"),
                    branch: Some("main".into()),
                    base: "main".into(),
                    changes: SessionChanges { fork_point: "abc".into(), files: Vec::new(), commits: Vec::new() },
                }),
            },
        );
        assert!(view.set_tab(ProjectTab::Changes).is_none());
    }

    /// Long lines ran out of the sheet at the right, in all three places that show lines.
    #[test]
    fn long_lines_wrap_in_the_file_its_diff_and_the_changes() {
        const FILE: &str = "src/long.rs";
        fn long() -> String {
            let words: Vec<String> = (0..60).map(|i| format!("word_{i:02}")).collect();
            format!("    let all = \"{}\";", words.join(", "))
        }
        fn fake_runner(job: WorktreeJob) -> WorktreeAnswer {
            let patch = || Ok(format!("@@ -1 +1,2 @@\n fn it() {{\n+{}\n", long()));
            match job {
                WorktreeJob::List { .. } => WorktreeAnswer::Listed(Ok(ProjectWorktrees {
                    default_branch: Some("main".into()),
                    main_dirty: Some(0),
                    worktrees: Vec::new(),
                })),
                WorktreeJob::ListFiles { checkout } => {
                    WorktreeAnswer::FilesListed { checkout, result: listed(vec![entry(FILE, Some(FileStatus::Modified), false)]) }
                }
                WorktreeJob::ReadFile { checkout, rel } => {
                    let text = Some(format!("fn it() {{\n{}\n}}\n", long()));
                    let result = Ok(FilePreview { path: rel.clone(), text, binary: false, sensitive: false, truncated: false, size: 20 });
                    WorktreeAnswer::FileRead { checkout, rel, result }
                }
                WorktreeJob::LoadFileDiff { checkout, rel, .. } => WorktreeAnswer::FileDiffLoaded { checkout, rel, result: patch() },
                WorktreeJob::LoadChanges { checkout } => {
                    let files = vec![FileChange { path: FILE.into(), added: Some(1), removed: Some(0) }];
                    let changes = SessionChanges { fork_point: "abc".into(), files, commits: Vec::new() };
                    let loaded = LoadedChanges { checkout: checkout.clone(), branch: Some("main".into()), base: "main".into(), changes };
                    WorktreeAnswer::ChangesLoaded { checkout, result: Ok(loaded) }
                }
                WorktreeJob::LoadPatch { checkout, rel, .. } => WorktreeAnswer::PatchLoaded { checkout, rel, result: patch() },
                other => panic!("nobody asked for {other:?}"),
            }
        }
        /// Until everything is read and the window has drawn it.
        fn settle(ui: &mut Ui, panel: &mut WorktreesPanel) {
            let deadline = Instant::now() + Duration::from_secs(5);
            while panel.is_waiting() {
                assert!(Instant::now() < deadline, "the worker answered");
                if !panel.poll(ui) {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            ui.layout();
            panel.fit_to_window(ui);
            ui.layout();
        }

        let mut ui = Ui::new(theme_for(&DARK));
        ui.size = (1020.0, 640.0);
        let mut panel = WorktreesPanel::with_runner(DARK, test_paths(), fake_runner);
        let root = PathBuf::from("D:/code/no-such-demo");
        let browse = BrowseCheckout::main(root.clone());
        panel.open_files(&mut ui, "demo".into(), root, Vec::new(), Vec::new(), browse, Some(FILE.into()));
        settle(&mut ui, &mut panel);
        let (wrap, diff, changes, worktrees, sheet, lists) = {
            let w = panel.widgets.as_ref().unwrap();
            (w.wrap, w.preview_mode_diff, w.tab_changes, w.tab_worktrees, w.root, [w.preview_list, w.file_diff_list, w.diff_list])
        };
        let stores = [panel.preview_rows.clone(), panel.file_diff_rows.clone(), panel.diff_rows.clone()];
        let wraps = |ui: &Ui, i: usize| {
            let rows = stores[i].borrow();
            let face = if i == 0 { code_face(3) } else { diff_face() };
            let (list, of_long) = (ui.nodes[lists[i]].rect, rows.rows().iter().filter(|r| r.source_index == if i == 0 { 1 } else { 2 }).count());
            assert!(of_long > 1, "{:?}", rows.rows());
            assert!(rows.reach(face, i > 0) <= list.w, "{} in {list:?}", rows.reach(face, i > 0));
        };

        wraps(&ui, 0);
        let numbers: Vec<Option<usize>> = stores[0].borrow().rows().iter().map(|r| r.line_no).collect();
        assert_eq!((numbers[..3].to_vec(), numbers.last()), (vec![Some(1), Some(2), None], Some(&Some(3))), "the rest of a line has no number");
        assert!(panel.handle(&mut ui, UiEvent::Clicked(diff)));
        settle(&mut ui, &mut panel);
        wraps(&ui, 1);
        assert!(panel.handle(&mut ui, UiEvent::Clicked(changes)));
        settle(&mut ui, &mut panel);
        wraps(&ui, 2);

        // One button for all three, in the sheet's header.
        let (button, sheet) = (ui.nodes[wrap].rect, ui.nodes[sheet].rect);
        assert!(ui.nodes[wrap].visible && button.w > 30.0 && button.x > sheet.x && button.right() < sheet.right(), "{button:?} in {sheet:?}");
        assert_eq!(ui.name(wrap), Some("Wrap long lines, on"));
        assert!(panel.handle(&mut ui, UiEvent::Clicked(wrap)));
        assert_eq!(stores.each_ref().map(|s| s.borrow().rows().len()), [3, 3, 3], "a row for each line");
        assert_eq!(ui.name(wrap), Some("Wrap long lines, off"));
        assert!(panel.handle(&mut ui, UiEvent::Clicked(wrap)));
        wraps(&ui, 2);
        assert!(panel.handle(&mut ui, UiEvent::Clicked(worktrees)));
        assert!(!ui.nodes[wrap].visible, "the list of worktrees has no lines to wrap");
    }

    #[test]
    fn ask_about_file_and_copy_path_actions() {
        assert_eq!(format_ask_mention("", "src/main.rs"), "@src/main.rs ");
        assert_eq!(format_ask_mention("Check", "src/main.rs"), "Check @src/main.rs ");
        assert_eq!(format_ask_mention("Check ", "src/main.rs"), "Check @src/main.rs ");
        assert_eq!(format_ask_mention("Line 1\n", "a/b.rs"), "Line 1\n@a/b.rs ");

        fn fake_runner(job: WorktreeJob) -> WorktreeAnswer {
            match job {
                WorktreeJob::List { .. } => WorktreeAnswer::Listed(Ok(ProjectWorktrees {
                    default_branch: Some("main".into()),
                    main_dirty: Some(0),
                    worktrees: Vec::new(),
                })),
                WorktreeJob::ListFiles { checkout } => WorktreeAnswer::FilesListed {
                    checkout,
                    result: listed(vec![entry("src/lib.rs", Some(FileStatus::Modified), false)]),
                },
                WorktreeJob::ReadFile { checkout, rel } => WorktreeAnswer::FileRead {
                    checkout,
                    rel: rel.clone(),
                    result: Ok(FilePreview {
                        path: rel,
                        text: Some("pub fn ok() {}\n".into()),
                        binary: false,
                        sensitive: false,
                        truncated: false,
                        size: 15,
                    }),
                },
                other => WorktreeAnswer::Listed(Err(format!("unexpected: {other:?}"))),
            }
        }

        let mut ui = Ui::new(theme_for(&DARK));
        ui.size = (1020.0, 640.0);
        let mut panel = WorktreesPanel::with_runner(DARK, test_paths(), fake_runner);
        panel.open(&mut ui, "demo".into(), PathBuf::from("D:/code/demo"), Vec::new(), Vec::new());

        let (tab_files, copy_btn, ask_btn) = {
            let w = panel.widgets.as_ref().expect("widgets built");
            (w.tab_files, w.file_copy_path, w.file_ask_agent)
        };
        assert!(panel.handle(&mut ui, UiEvent::Clicked(tab_files)));
        let deadline = Instant::now() + Duration::from_secs(5);
        while panel.is_waiting() {
            panel.poll(&mut ui);
            assert!(Instant::now() < deadline, "workers did not finish");
            std::thread::sleep(Duration::from_millis(5));
        }
        panel.view.selected_file = Some("src/lib.rs".into());

        // Copy path keeps sheet open and emits full path.
        assert!(panel.handle(&mut ui, UiEvent::Clicked(copy_btn)));
        assert!(panel.is_open());
        assert_eq!(
            panel.take_action(),
            Some(WorktreesAction::CopyPath(PathBuf::from("D:/code/demo").join("src/lib.rs")))
        );

        // Ask agent closes sheet and emits repo-relative path.
        assert!(panel.handle(&mut ui, UiEvent::Clicked(ask_btn)));
        assert!(!panel.is_open());
        assert_eq!(panel.take_action(), Some(WorktreesAction::AskAboutFile { path: "src/lib.rs".into() }));
    }

    #[test]
    fn sensitive_binary_and_truncated_file_preview_formatting() {
        assert_eq!(format_bytes(342), "342 B");
        assert_eq!(format_bytes(1536), "1.5 KB");
        assert_eq!(format_bytes(64 * 1024), "64 KB");
        assert_eq!(format_bytes(2 * 1024 * 1024), "2.0 MB");

        assert_eq!(status_badge(FileStatus::Modified), ("M", Tone::Amber));
        assert_eq!(status_badge(FileStatus::Added), ("A", Tone::Green));
        assert_eq!(status_badge(FileStatus::Untracked), ("?", Tone::Green));

        let sensitive = format_file_preview(&FilePreview {
            path: ".env".into(),
            text: None,
            binary: false,
            sensitive: true,
            truncated: false,
            size: 42,
        });
        assert!(sensitive.notice.as_deref().is_some_and(|n| n.contains("Hidden")));
        assert!(sensitive.lines.is_empty());

        let binary = format_file_preview(&FilePreview {
            path: "logo.png".into(),
            text: None,
            binary: true,
            sensitive: false,
            truncated: false,
            size: 2048,
        });
        assert!(binary.notice.as_deref().is_some_and(|n| n.contains("Binary file") && n.contains("2 KB")));
        assert!(binary.lines.is_empty());

        let byte_cut = format_file_preview(&FilePreview {
            path: "big.log".into(),
            text: Some("line1\nline2\tindented\n".into()),
            binary: false,
            sensitive: false,
            truncated: true,
            size: 1024 * 1024,
        });
        assert!(byte_cut.notice.is_none());
        assert_eq!(byte_cut.lines, vec!["line1", "line2    indented"]);
        assert!(byte_cut.truncated_note.as_deref().is_some_and(|n| n.contains("512 KB") && n.contains("1.0 MB")));

        // Normal large Rust files (e.g. 1,500 lines) are shown in full without any 500-line cut.
        let many = (0..1_500).map(|i| format!("row {i}")).collect::<Vec<_>>().join("\n");
        let full = format_file_preview(&FilePreview {
            path: "main.rs".into(),
            text: Some(many),
            binary: false,
            sensitive: false,
            truncated: false,
            size: 16_000,
        });
        assert_eq!(full.lines.len(), 1_500);
        assert!(full.truncated_note.is_none());

        // Minified single-line bundles are capped per line so Rustybuzz never stalls.
        let minified = format_file_preview(&FilePreview {
            path: "bundle.min.js".into(),
            text: Some("x".repeat(MAX_CODE_LINE_CHARS + 500)),
            binary: false,
            sensitive: false,
            truncated: false,
            size: 3000,
        });
        assert_eq!(minified.lines.len(), 1);
        assert!(minified.lines[0].ends_with('\u{2026}'));
        assert_eq!(minified.lines[0].chars().count(), MAX_CODE_LINE_CHARS + 1);
    }

    #[test]
    fn inline_file_diff_toggle_syntax_lang_and_open_in_files() {
        assert_eq!(preview_syntax_lang("src/main.rs"), Some(SyntaxLang::Rust));
        assert_eq!(preview_syntax_lang("Cargo.toml"), Some(SyntaxLang::Fallback));
        assert_eq!(preview_syntax_lang("README.md"), None);
        assert_eq!(preview_syntax_lang("LICENSE"), None);

        let mut view = WorktreesView::default();
        let _ = view.open("demo".into(), PathBuf::from("D:/code/demo"), Vec::new(), Vec::new());
        let files_req = view.set_tab(ProjectTab::Files).unwrap();
        view.take(
            files_req.seq,
            WorktreeAnswer::FilesListed {
                checkout: PathBuf::from("D:/code/demo"),
                result: listed(vec![
                    entry("crates/app/main.rs", Some(FileStatus::Modified), false),
                    entry("README.md", None, false),
                ]),
            },
        );
        let ch_req = view.set_tab(ProjectTab::Changes).unwrap();
        view.take(
            ch_req.seq,
            WorktreeAnswer::ChangesLoaded {
                checkout: PathBuf::from("D:/code/demo"),
                result: Ok(LoadedChanges {
                    checkout: PathBuf::from("D:/code/demo"),
                    branch: Some("feat".into()),
                    base: "main".into(),
                    changes: SessionChanges {
                        fork_point: "deadbeef".into(),
                        files: vec![FileChange {
                            path: PathBuf::from("crates/app/main.rs"),
                            added: Some(2),
                            removed: Some(1),
                        }],
                        commits: Vec::new(),
                    },
                }),
            },
        );

        // Open in Files from Changes expands ancestor folders and loads file preview.
        let (list_req, prev_req) = view.open_selected_change_in_files();
        assert!(list_req.is_none());
        assert!(prev_req.is_some());
        assert_eq!(view.tab, ProjectTab::Files);
        assert!(view.expanded_dirs.contains("crates"));
        assert!(view.expanded_dirs.contains("crates/app"));
        assert_eq!(view.selected_file.as_deref(), Some("crates/app/main.rs"));
        assert_eq!(view.preview_mode, PreviewMode::File);

        // Switching to Diff reuses the cached fork_point and parses unified diff lines.
        let diff_req = view.set_preview_mode(PreviewMode::Diff).expect("lazy inline diff");
        assert!(matches!(
            diff_req.job,
            WorktreeJob::LoadFileDiff { ref fork_point, ref rel, .. }
                if fork_point.as_deref() == Some("deadbeef") && rel == Path::new("crates/app/main.rs")
        ));
        view.take(
            diff_req.seq,
            WorktreeAnswer::FileDiffLoaded {
                checkout: PathBuf::from("D:/code/demo"),
                rel: PathBuf::from("crates/app/main.rs"),
                result: Ok("@@ -1,1 +1,2 @@\n-old\n+new\n+more\n".into()),
            },
        );
        assert!(view.file_diff_loaded);
        assert_eq!(view.file_diff_lines.len(), 4);
        assert!(view.set_preview_mode(PreviewMode::Diff).is_none());

        // Picking another file resets mode back to File and clears inline diff state.
        let readme_idx = view.tree_rows.iter().position(|r| r.path == "README.md").unwrap();
        assert!(view.activate_tree_row(readme_idx).is_some());
        assert_eq!(view.preview_mode, PreviewMode::File);
        assert!(!view.file_diff_loaded);
        assert!(view.file_diff_lines.is_empty());

        // Sensitive files cannot enter Diff mode, and load_file_patch refuses them directly.
        let mut sens_view = WorktreesView::default();
        let _ = sens_view.open("demo".into(), PathBuf::from("D:/code/demo"), Vec::new(), Vec::new());
        let fr = sens_view.set_tab(ProjectTab::Files).unwrap();
        sens_view.take(
            fr.seq,
            WorktreeAnswer::FilesListed {
                checkout: PathBuf::from("D:/code/demo"),
                result: listed(vec![entry(".env", Some(FileStatus::Modified), true)]),
            },
        );
        assert!(sens_view.activate_tree_row(0).is_some());
        assert!(sens_view.set_preview_mode(PreviewMode::Diff).is_none());
        assert_eq!(sens_view.preview_mode, PreviewMode::File);
        assert!(crate::worktree_jobs::load_file_patch(Path::new("D:/code/demo"), None, Path::new(".env")).is_err());

        // Failed inline diff leaves file_diff_loaded false so clicking Diff retries cleanly.
        let main_idx = view.tree_rows.iter().position(|r| r.path == "crates/app/main.rs").unwrap();
        let _ = view.activate_tree_row(main_idx);
        let d1 = view.set_preview_mode(PreviewMode::Diff).unwrap();
        view.take(
            d1.seq,
            WorktreeAnswer::FileDiffLoaded {
                checkout: PathBuf::from("D:/code/demo"),
                rel: PathBuf::from("crates/app/main.rs"),
                result: Err("git busy".into()),
            },
        );
        assert!(!view.file_diff_loaded);
        assert!(view.set_preview_mode(PreviewMode::Diff).is_some());

        // FilesListed keeps a file opened from Changes even if it is absent from the capped tree listing.
        let mut cap_view = WorktreesView::default();
        let _ = cap_view.open("demo".into(), PathBuf::from("D:/code/demo"), Vec::new(), Vec::new());
        let cr = cap_view.set_tab(ProjectTab::Changes).unwrap();
        cap_view.take(
            cr.seq,
            WorktreeAnswer::ChangesLoaded {
                checkout: PathBuf::from("D:/code/demo"),
                result: Ok(LoadedChanges {
                    checkout: PathBuf::from("D:/code/demo"),
                    branch: Some("feat".into()),
                    base: "main".into(),
                    changes: SessionChanges {
                        fork_point: "abc".into(),
                        files: vec![FileChange { path: PathBuf::from("z/deep.rs"), added: Some(1), removed: Some(0) }],
                        commits: Vec::new(),
                    },
                }),
            },
        );
        let (list_req, _) = cap_view.open_selected_change_in_files();
        let list_req = list_req.unwrap();
        cap_view.take(
            list_req.seq,
            WorktreeAnswer::FilesListed {
                checkout: PathBuf::from("D:/code/demo"),
                result: listed(vec![entry("a/first.rs", None, false)]),
            },
        );
        assert_eq!(cap_view.selected_file.as_deref(), Some("z/deep.rs"));
    }

    #[test]
    fn collapsible_file_tree_toggles_folders_and_rolls_up_status() {
        let mut view = WorktreesView::default();
        let _ = view.open("demo".into(), PathBuf::from("D:/code/demo"), Vec::new(), Vec::new());
        let files_req = view.set_tab(ProjectTab::Files).expect("lazy load files");
        view.take(
            files_req.seq,
            WorktreeAnswer::FilesListed {
                checkout: PathBuf::from("D:/code/demo"),
                result: listed(vec![
                    entry("Cargo.toml", None, false),
                    entry("crates/core/lib.rs", Some(FileStatus::Modified), false),
                    entry("crates/desktop/main.rs", Some(FileStatus::Added), false),
                    entry(".env", Some(FileStatus::Untracked), true),
                ]),
            },
        );

        // Collapsed root: folders first (`crates/`), then root files (`.env`, `Cargo.toml`).
        assert_eq!(view.tree_rows.len(), 3);
        assert!(view.tree_rows[0].is_dir);
        assert_eq!(view.tree_rows[0].label, "crates/");
        assert!(!view.tree_rows[0].expanded);
        assert_eq!(view.tree_rows[0].status, Some(FileStatus::Modified));
        assert_eq!(view.tree_rows[1].label, ".env");
        assert_eq!(view.tree_rows[2].label, "Cargo.toml");

        // Activating `crates/` expands it without starting a file preview.
        assert!(view.activate_tree_row(0).is_none());
        assert!(view.tree_rows[0].expanded);
        assert_eq!(view.tree_rows.len(), 5);
        assert_eq!(view.tree_rows[1].path, "crates/core");
        assert_eq!(view.tree_rows[1].depth, 1);
        assert_eq!(view.tree_rows[2].path, "crates/desktop");
        assert_eq!(view.tree_rows[2].depth, 1);

        // Expand `crates/core` and open `lib.rs`.
        assert!(view.activate_tree_row(1).is_none());
        assert_eq!(view.tree_rows[2].path, "crates/core/lib.rs");
        assert_eq!(view.tree_rows[2].depth, 2);
        let req = view.activate_tree_row(2).expect("file emits ReadFile");
        assert!(matches!(req.job, WorktreeJob::ReadFile { ref rel, .. } if rel == "crates/core/lib.rs"));
        assert_eq!(view.selected_tree_row_index(), Some(2));

        // Filtering switches to flat paths; clearing restores expanded folders.
        view.set_file_filter("main".into());
        assert_eq!(view.tree_rows.len(), 1);
        assert!(!view.tree_rows[0].is_dir);
        assert_eq!(view.tree_rows[0].label, "crates/desktop/main.rs");
        assert_eq!(view.tree_rows[0].depth, 0);

        view.set_file_filter("".into());
        assert_eq!(view.selected_tree_row_index(), Some(2));

        // Clicking `crates/` again collapses it cleanly.
        assert!(view.activate_tree_row(0).is_none());
        assert_eq!(view.tree_rows.len(), 3);
        assert!(!view.tree_rows[0].expanded);
    }

    #[test]
    fn switch_browse_checkout_to_worktree_and_back_to_main() {
        let mut view = WorktreesView::default();
        let req = view.open(
            "demo".into(),
            PathBuf::from("D:/code/demo"),
            Vec::new(),
            vec![sample_session("s1", "D:/wt/feat", "Feature work", 100, false)],
        );
        view.take(
            req.seq,
            WorktreeAnswer::Listed(Ok(ProjectWorktrees {
                default_branch: Some("main".into()),
                main_dirty: Some(0),
                worktrees: vec![wt("feat", true, Some(1), Some(2), Some(0), false)],
            })),
        );
        assert!(view.browse.as_ref().is_some_and(BrowseCheckout::is_main));

        // Switch Files tab to the worktree.
        let wt_files_req = view.switch_to_worktree_files(0).expect("load worktree files");
        assert_eq!(view.tab, ProjectTab::Files);
        let browse = view.browse.as_ref().expect("browse set");
        assert!(!browse.is_main());
        assert_eq!(browse.path, PathBuf::from("D:/wt/feat"));
        assert_eq!(browse.worktree_slug.as_deref(), Some("feat"));
        assert_eq!(browse.session_id.as_deref(), Some("s1"));
        assert!(matches!(wt_files_req.job, WorktreeJob::ListFiles { ref checkout } if checkout == Path::new("D:/wt/feat")));

        view.take(
            wt_files_req.seq,
            WorktreeAnswer::FilesListed {
                checkout: PathBuf::from("D:/wt/feat"),
                result: listed(vec![entry("feat.rs", Some(FileStatus::Added), false)]),
            },
        );
        assert_eq!(view.file_entries.len(), 1);

        // Return to main checkout while on Files tab: clears cache and reloads main files.
        let main_files_req = view.switch_to_main_checkout().expect("reload main files");
        assert!(view.browse.as_ref().is_some_and(BrowseCheckout::is_main));
        assert_eq!(view.browse_path(), Some(PathBuf::from("D:/code/demo")));
        assert!(view.file_entries.is_empty());
        assert!(matches!(main_files_req.job, WorktreeJob::ListFiles { ref checkout } if checkout == Path::new("D:/code/demo")));

        // Return to main checkout while on Changes tab: reloads main changes.
        let _ = view.switch_to_worktree_files(0);
        view.tab = ProjectTab::Changes;
        let main_changes_req = view.switch_to_main_checkout().expect("reload main changes");
        assert!(matches!(main_changes_req.job, WorktreeJob::LoadChanges { ref checkout } if checkout == Path::new("D:/code/demo")));
    }
}
