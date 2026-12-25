//! Calm Charcoal right-click context menu models, styles, and entry builders
//! for all approved Hearth Desktop interactive surfaces (Surfaces 1–9).
//!
//! Enforces the 6 approved UX rules across every menu:
//! 1. Visible counterpart always (mirrors an existing button, palette command, or shortcut).
//! 2. Copy variants lead (or sit immediately after primary Open).
//! 3. Destructive items sit last behind a hairline separator in Calm Charcoal danger ink
//!    (`#E56F72` / `#2B191B` hover) and require explicit confirmation.
//! 4. Unavailable items stay visible and muted with a reason tooltip.
//! 5. Strictly one submenu level (enforced at the type level by `MenuEntry::Submenu`).
//! 6. Native text-field edit actions and multi-select bulk actions.

use super::context_menus_actions::{is_destructive_action, ConfirmAction};
use super::{Ids, RelayUiState};
use crate::theme::{Fonts, Palette, RADII};
use hearth_core::Provider;
use hyperpane::canvas::Color;
use hyperpane::menu::{ContextMenuHandle, ContextMenuStyle, MenuEntry, MenuItem};
use hyperpane::widgets::{Id, Ui, UiEvent};
use std::path::PathBuf;

/// Exact approved Calm Charcoal menu tokens.
pub const MENU_BG: Color = crate::theme::POPOVER_BG;
pub const MENU_BORDER: Color = crate::theme::POPOVER_BORDER;
/// The palette's `red`.
pub const MENU_DANGER_INK: Color = Color::hex(0xE56F72);
pub const MENU_DANGER_HOVER: Color = Color::hex(0x2B191B);
pub const MENU_SEPARATOR: Color = Color::hex(0x2E333C);
pub const MENU_RADIUS: f32 = RADII.card;
pub const MENU_ROW_HEIGHT: f32 = crate::theme::MENU_ROW_H;

/// All right-clickable interactive targets across Hearth Desktop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContextMenuTarget {
    /// 1. Sessions Drawer — single or multi-selected session row.
    SessionRow { session_id: String },
    /// 2. Sessions Drawer — repository group header.
    RepoHeader { repo: String, path: Option<PathBuf> },
    /// 3. Focus Feed — message, code block, or tool activity card.
    FeedMessage {
        message_idx: usize,
        text: String,
        markdown: String,
        code: Option<String>,
        command: Option<String>,
        target_path: Option<PathBuf>,
    },
    /// 4. Team Tree row in Focus Feed or Right Inspector.
    TeamRow {
        session_id: String,
        parent_id: Option<String>,
        has_children: bool,
        is_folded: bool,
        is_running: bool,
        last_output: String,
    },
    /// 5A. Inspector — artifact document or image tile.
    InspectorArtifact { path: PathBuf, line: Option<u32> },
    /// 5B. Inspector — background task or Anvil slot card.
    InspectorTask {
        name: String,
        path: Option<PathBuf>,
        command: Option<String>,
        anvil_slot_id: Option<u64>,
        is_foreign_holder: bool,
        holder: String,
    },
    /// 5C. Inspector — collapsible section header.
    InspectorSection { section: String },
    /// 6. Board (Fleet) card.
    BoardCard { session_id: String },
    /// 7. Gallery image tile (supports multi-select bulk actions).
    GalleryTile {
        path: PathBuf,
        session_id: String,
        idx: usize,
    },
    /// 8A. Claims table row.
    ClaimRow {
        claim_id: String,
        area: String,
        repo: String,
    },
    /// 8B. Usage / Quota dashboard card.
    UsageCard { summary_md: String },
    /// 9A. Editable text input (composer, search, title, notes, form fields).
    TextField { node_id: Id, is_composer: bool },
    /// 9B. Composer attachment chip.
    AttachmentChip { idx: usize, path: PathBuf },
}

/// Live state for the active context menu overlay and destructive-action confirmation.
#[derive(Default)]
pub struct ContextMenuState {
    pub active_menu: Option<ContextMenuHandle>,
    pub active_target: Option<ContextMenuTarget>,
    pub pending_confirm: Option<ConfirmAction>,
    pub confirm_overlay: Option<Id>,
    pub confirm_ok_btn: Option<Id>,
    pub confirm_cancel_btn: Option<Id>,
}

/// Returns the approved Calm Charcoal [`ContextMenuStyle`] for Hearth Desktop, at the UI zoom: Hyperpane sizes a
/// menu from its shaped (already zoomed) text, so the zoom pass leaves menus alone and their spacing is zoomed here.
pub fn calm_charcoal_style(p: &Palette, f: &Fonts) -> ContextMenuStyle {
    let z = crate::theme::zoom();
    ContextMenuStyle {
        bg: MENU_BG,
        border: MENU_BORDER,
        hover_fill: p.surface_hover,
        ink: p.ink,
        muted: p.muted,
        danger_ink: MENU_DANGER_INK,
        danger_hover: MENU_DANGER_HOVER,
        separator: MENU_SEPARATOR,
        tooltip_bg: p.code_bg,
        tooltip_border: Color::hex(0x3A404B),
        tooltip_ink: p.ink,
        radius: MENU_RADIUS * z,
        font: f.sans,
        font_size: crate::theme::TEXT_UI,
        shortcut_font: f.tab,
        shortcut_size: crate::theme::TEXT_SECONDARY,
        min_width: 212.0 * z,
        row_height: MENU_ROW_HEIGHT * z,
        padding: 5.0 * z,
    }
}

/// Result of handling a [`UiEvent`] through [`ContextMenuState`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuEventOutcome {
    /// Unrelated event — continue normal dispatch.
    Ignored,
    /// Event consumed by the context menu or confirmation dialog with no further action.
    Consumed,
    /// A non-destructive action is ready to run immediately.
    Execute {
        action_id: String,
        target: ContextMenuTarget,
    },
    /// A destructive action requires confirmation before running (dialog opened).
    NeedsConfirm(ConfirmAction),
    /// The user explicitly confirmed a destructive action.
    Confirmed(ConfirmAction),
}

impl ContextMenuState {
    /// Opens a point-anchored context menu for `target` at logical coordinates `(x, y)`.
    pub fn open(
        &mut self,
        ui: &mut Ui,
        target: ContextMenuTarget,
        x: f32,
        y: f32,
        state: &RelayUiState,
        fonts: &Fonts,
    ) {
        self.close(ui);
        let entries = build_entries(&target, ui, state);
        if entries.is_empty() {
            return;
        }
        let style = calm_charcoal_style(&state.palette, fonts);
        let handle = ui.open_context_menu(x, y, &entries, style);
        self.active_menu = Some(handle);
        self.active_target = Some(target);
    }

    /// Whether a context menu overlay is currently open.
    #[cfg(test)]
    pub fn is_open(&self, ui: &Ui) -> bool {
        self.active_menu.as_ref().is_some_and(|h| h.is_open(ui))
    }

    /// Whether a destructive-action confirmation modal is currently open.
    #[cfg(test)]
    pub fn is_confirm_open(&self, ui: &Ui) -> bool {
        self.confirm_overlay.is_some_and(|id| ui.is_open(id))
    }

    /// Closes any active context menu overlay without discarding a pending confirmation.
    pub fn close(&mut self, ui: &mut Ui) {
        if let Some(mut handle) = self.active_menu.take() {
            handle.cleanup(ui);
        }
        self.active_target = None;
    }

    /// Handles a [`UiEvent`] against the open context menu or confirmation modal.
    pub fn handle_event(&mut self, ui: &mut Ui, ev: &UiEvent) -> MenuEventOutcome {
        if let Some(overlay_id) = self.confirm_overlay {
            match *ev {
                UiEvent::Clicked(id) if self.confirm_ok_btn == Some(id) => {
                    let action = self.confirm_pending(ui);
                    return action.map_or(MenuEventOutcome::Consumed, MenuEventOutcome::Confirmed);
                }
                UiEvent::Clicked(id) if self.confirm_cancel_btn == Some(id) => {
                    self.dismiss_confirm(ui);
                    return MenuEventOutcome::Consumed;
                }
                UiEvent::Closed(id) if id == overlay_id => {
                    self.dismiss_confirm(ui);
                    return MenuEventOutcome::Consumed;
                }
                _ => {}
            }
        }

        let Some(mut handle) = self.active_menu.take() else {
            return MenuEventOutcome::Ignored;
        };
        if let Some(action_id) = handle.handle_event(ui, ev) {
            let target = self.active_target.take();
            if let Some(target) = target {
                if is_destructive_action(&action_id) {
                    let confirm = ConfirmAction { action_id, target };
                    self.pending_confirm = Some(confirm.clone());
                    return MenuEventOutcome::NeedsConfirm(confirm);
                }
                return MenuEventOutcome::Execute { action_id, target };
            }
            return MenuEventOutcome::Consumed;
        }
        if handle.is_open(ui) {
            self.active_menu = Some(handle);
            MenuEventOutcome::Ignored
        } else {
            self.active_target = None;
            if matches!(ev, UiEvent::Closed(_)) {
                MenuEventOutcome::Consumed
            } else {
                MenuEventOutcome::Ignored
            }
        }
    }

    /// Walks up `ui.nodes` ancestors from `start_id` until a registered [`ContextMenuTarget`]
    /// or an editable `Kind::Field` is found.
    pub fn resolve_target(
        ui: &Ui,
        ids: &Ids,
        start_id: Id,
    ) -> Option<ContextMenuTarget> {
        let mut cur = Some(start_id);
        while let Some(id) = cur {
            if let Some(target) = ids.context_targets.get(&id) {
                return Some(target.clone());
            }
            if ui.field_ref(id).is_some() {
                return Some(ContextMenuTarget::TextField {
                    node_id: id,
                    is_composer: id == ids.composer,
                });
            }
            cur = ui.nodes.get(id).and_then(|n| n.parent);
        }
        None
    }
}

/// Builds the [`MenuEntry`] list for any approved Hearth Desktop surface.
pub fn build_entries(
    target: &ContextMenuTarget,
    ui: &Ui,
    state: &RelayUiState,
) -> Vec<MenuEntry> {
    match target {
        ContextMenuTarget::SessionRow { session_id } => build_session_row(session_id, state),
        ContextMenuTarget::RepoHeader { repo, path } => build_repo_header(repo, path.as_ref(), state),
        ContextMenuTarget::FeedMessage {
            code,
            command,
            target_path,
            ..
        } => build_feed_message(ui.hovered_link().is_some(), ui.selected_text().is_some(), code.is_some(), command.is_some(), target_path.is_some()),
        ContextMenuTarget::TeamRow {
            parent_id,
            has_children,
            is_folded,
            is_running,
            last_output,
            ..
        } => build_team_row(parent_id.is_some(), *has_children, *is_folded, *is_running, last_output),
        ContextMenuTarget::InspectorArtifact { path, .. } => build_inspector_artifact(path, &state.config.code_editor),
        ContextMenuTarget::InspectorTask {
            path,
            command,
            anvil_slot_id,
            is_foreign_holder,
            holder,
            ..
        } => build_inspector_task(path.is_some(), command.is_some(), *anvil_slot_id, *is_foreign_holder, holder),
        ContextMenuTarget::InspectorSection { section } => build_inspector_section(section, state),
        ContextMenuTarget::BoardCard { session_id } => build_board_card(session_id, state),
        ContextMenuTarget::GalleryTile { path, session_id, .. } => build_gallery_tile(path, session_id, state),
        ContextMenuTarget::ClaimRow { .. } => build_claim_row(),
        ContextMenuTarget::UsageCard { .. } => build_usage_card(),
        ContextMenuTarget::TextField { node_id, is_composer } => build_text_field(*node_id, *is_composer, ui),
        ContextMenuTarget::AttachmentChip { .. } => build_attachment_chip(),
    }
}

fn handoff_submenu(id_prefix: &str, label: &str) -> MenuEntry {
    MenuEntry::Submenu {
        id: format!("{id_prefix}_submenu"),
        label: label.to_string(),
        icon: None,
        disabled_reason: None,
        items: vec![
            MenuItem::new(format!("{id_prefix}_google"), "AGY (Gemini)"),
            MenuItem::new(format!("{id_prefix}_anthropic"), "Claude"),
            MenuItem::new(format!("{id_prefix}_opencode"), "OpenCode"),
        ],
    }
}

fn new_session_submenu(repo: &str) -> MenuEntry {
    MenuEntry::Submenu {
        id: "repo_new_session_submenu".to_string(),
        label: format!("New Session in {repo}"),
        icon: None,
        disabled_reason: None,
        items: vec![
            MenuItem::new("repo_new_google", "AGY (Gemini)"),
            MenuItem::new("repo_new_anthropic", "Claude"),
            MenuItem::new("repo_new_opencode", "OpenCode"),
        ],
    }
}

fn build_session_row(session_id: &str, state: &RelayUiState) -> Vec<MenuEntry> {
    if state.selected_session_ids.len() > 1 && state.selected_session_ids.contains(session_id) {
        let count = state.selected_session_ids.len();
        return vec![
            MenuEntry::Item(MenuItem::new("session_bulk_copy_ids", format!("Copy {count} Session IDs"))),
            MenuEntry::Separator,
            MenuEntry::Item(MenuItem::new("session_bulk_pin", format!("Pin {count} sessions"))),
            MenuEntry::Separator,
            MenuEntry::Item(
                MenuItem::new("session_bulk_archive", format!("Archive {count} sessions…")).danger(true),
            ),
        ];
    }
    let session = state.snapshot.find_session(session_id);
    let is_pinned = session.is_some_and(|s| s.pinned);
    let is_archived = session.is_some_and(|s| s.archived);
    let has_active_run = state.runs.for_session(session_id).is_some();
    let has_branch_or_path = session.is_some_and(|s| {
        s.branch.as_deref().is_some_and(|b| !b.is_empty()) || s.cwd.is_some()
    });
    let mut copy_items = vec![
        MenuItem::new("session_copy_id", "ID"),
        MenuItem::new("session_copy_md", "Markdown"),
    ];
    let mut branch_item = MenuItem::new("session_copy_branch_path", "Branch / Path");
    if !has_branch_or_path {
        branch_item = branch_item.disabled("No branch or folder recorded");
    }
    copy_items.push(branch_item);

    let mut stop_item = MenuItem::new("session_stop_run", "Stop Run…").danger(true);
    if !has_active_run {
        stop_item = stop_item.disabled("No active run");
    }

    vec![
        MenuEntry::Item(MenuItem::new("session_open", "Open in Workspace").shortcut("Enter")),
        MenuEntry::Item(MenuItem::new("session_open_terminal", "Open in Terminal")),
        MenuEntry::Submenu {
            id: "session_copy_submenu".to_string(),
            label: "Copy".to_string(),
            icon: None,
            disabled_reason: None,
            items: copy_items,
        },
        MenuEntry::Separator,
        handoff_submenu("session_handoff", "Hand off to"),
        MenuEntry::Item(MenuItem::new(
            "session_toggle_pin",
            if is_pinned { "Unpin" } else { "Pin" },
        )),
        MenuEntry::Item(MenuItem::new("session_rename", "Rename…")),
        MenuEntry::Item(MenuItem::new("session_open_diff", "Open Diff").shortcut("d")),
        MenuEntry::Separator,
        MenuEntry::Item(
            MenuItem::new(
                "session_toggle_archive",
                if is_archived { "Unarchive Session…" } else { "Archive Session…" },
            )
            .danger(true),
        ),
        MenuEntry::Item(stop_item),
    ]
}

/// The sessions "Archive Old Sessions" takes: idle for a day, not pinned, and asking nothing.
pub fn old_sessions_of<'a>(repo: &str, state: &'a RelayUiState) -> Vec<&'a hearth_core::SessionRecord> {
    let now = chrono::Utc::now();
    let idle = |s: &hearth_core::SessionRecord| s.updated_at.is_none_or(|t| (now - t).num_hours() >= 24);
    let all = state.snapshot.all_sessions.iter();
    all.filter(|s| {
        s.repo == repo && !s.is_archived_or_old(now) && !s.pinned && !s.status.is_active() && s.pending_questions.is_empty() && idle(s)
    })
    .collect()
}

fn archive_old_item(repo: &str, state: &RelayUiState) -> MenuItem {
    match old_sessions_of(repo, state).len() {
        0 => MenuItem::new("repo_archive_old", "Archive Old Sessions").disabled("None has been idle for a day"),
        n => MenuItem::new("repo_archive_old", format!("Archive Old Sessions ({n})")),
    }
}

fn build_repo_header(repo: &str, path: Option<&PathBuf>, state: &RelayUiState) -> Vec<MenuEntry> {
    let has_path = path.is_some();
    let mut copy_path = MenuItem::new("repo_copy_path", "Copy Repo Path");
    let mut open_exp = MenuItem::new("repo_open_explorer", "Open in Explorer");
    let mut open_term = MenuItem::new("repo_open_terminal", "Open in Terminal");
    if !has_path {
        let reason = "Repository folder unavailable";
        copy_path = copy_path.disabled(reason);
        open_exp = open_exp.disabled(reason);
        open_term = open_term.disabled(reason);
    }
    let filtered_here = state.selected_repo.as_deref() == Some(repo);
    let filter_label = if filtered_here {
        "Show All Repos".to_string()
    } else {
        format!("Filter to {repo}")
    };
    vec![
        new_session_submenu(repo),
        MenuEntry::Item(MenuItem::new("repo_new_worktree", "New Worktree…").shortcut("Ctrl+Shift+N")),
        MenuEntry::Item(copy_path),
        MenuEntry::Separator,
        MenuEntry::Item(open_exp),
        MenuEntry::Item(open_term),
        MenuEntry::Item(archive_old_item(repo, state)),
        MenuEntry::Item(MenuItem::new("repo_filter", filter_label)),
        MenuEntry::Item(MenuItem::new("repo_hide", "Hide Project")),
        MenuEntry::Item(MenuItem::new("repo_expand_all", "Expand All")),
        MenuEntry::Item(MenuItem::new("repo_collapse_all", "Collapse All")),
    ]
}

fn build_feed_message(on_link: bool, has_selection: bool, has_code: bool, has_command: bool, has_target_path: bool) -> Vec<MenuEntry> {
    let mut entries = Vec::new();
    if on_link {
        entries.push(MenuEntry::Item(MenuItem::new("msg_open_link", "Open Link")));
        entries.push(MenuEntry::Item(MenuItem::new("msg_open_link_here", "Open Link in Hearth")));
        entries.push(MenuEntry::Item(MenuItem::new("msg_copy_link", "Copy Link")));
        entries.push(MenuEntry::Separator);
    }
    if has_selection {
        entries.push(MenuEntry::Item(MenuItem::new("msg_copy_selection", "Copy Selection").shortcut("Ctrl+C")));
    }
    entries.push(MenuEntry::Item(MenuItem::new("msg_copy", "Copy Message")));
    entries.push(MenuEntry::Item(MenuItem::new("msg_copy_md", "Copy as Markdown")));
    if has_code {
        entries.push(MenuEntry::Item(MenuItem::new("msg_copy_code", "Copy Code")));
    }
    if has_command {
        entries.push(MenuEntry::Item(MenuItem::new("msg_copy_command", "Copy Command")));
    }
    entries.push(MenuEntry::Separator);
    entries.push(MenuEntry::Item(MenuItem::new("msg_quote", "Quote into Composer")));
    entries.push(handoff_submenu("msg_handoff", "Hand off from Here"));
    entries.push(MenuEntry::Item(MenuItem::new("msg_view_diff", "View Turn Diff").shortcut("d")));
    if has_target_path {
        entries.push(MenuEntry::Item(MenuItem::new("msg_open_file", "Open Target File")));
    }
    entries
}

fn build_team_row(
    has_parent: bool,
    has_children: bool,
    is_folded: bool,
    is_running: bool,
    last_output: &str,
) -> Vec<MenuEntry> {
    let mut jump_parent = MenuItem::new("team_jump_parent", "Jump to Parent").shortcut("←");
    if !has_parent {
        jump_parent = jump_parent.disabled("No parent session");
    }
    let mut copy_output = MenuItem::new("team_copy_output", "Copy Last Output");
    if last_output.trim().is_empty() {
        copy_output = copy_output.disabled("No output captured yet");
    }
    let mut stop_item = MenuItem::new("team_stop_run", "Stop Agent Run…").danger(true);
    if !is_running {
        stop_item = stop_item.disabled("Agent is not running");
    }
    let mut entries = vec![
        MenuEntry::Item(MenuItem::new("team_open_session", "Open Session")),
        MenuEntry::Item(jump_parent),
        MenuEntry::Item(MenuItem::new("team_copy_id", "Copy Session ID")),
        MenuEntry::Item(copy_output),
        MenuEntry::Separator,
        MenuEntry::Item(MenuItem::new("team_send_mail", "Message This Agent…")),
    ];
    if has_children {
        entries.push(MenuEntry::Item(MenuItem::new(
            "team_toggle_fold",
            if is_folded { "Unfold Children" } else { "Fold Children" },
        )));
    }
    entries.push(MenuEntry::Separator);
    entries.push(MenuEntry::Item(stop_item));
    entries
}

/// A file's menu, wherever the file is named: a link or chip in a message, or the Inspector.
fn build_inspector_artifact(path: &std::path::Path, editor: &str) -> Vec<MenuEntry> {
    let mut open = MenuItem::new("artifact_open", "Open File");
    if !super::previewable_in_app(path) {
        open = open.disabled("No in-app preview for this file type");
    }
    let mut entries = vec![MenuEntry::Item(open), MenuEntry::Item(MenuItem::new("artifact_diff", "Show Changes"))];
    if let Some(app) = crate::open_with::app_for(path, editor) {
        entries.push(MenuEntry::Item(MenuItem::new("artifact_open_app", format!("Open in {}", app.name))));
    }
    entries.extend([
        MenuEntry::Item(MenuItem::new("artifact_open_with", "Open With\u{2026}")),
        MenuEntry::Item(MenuItem::new("artifact_reveal", "Reveal in Explorer")),
        MenuEntry::Item(MenuItem::new("artifact_copy_path", "Copy Path")),
        MenuEntry::Separator,
        MenuEntry::Item(MenuItem::new("artifact_attach", "Attach to Composer")),
    ]);
    entries
}

fn build_inspector_task(
    has_path: bool,
    has_command: bool,
    anvil_slot_id: Option<u64>,
    is_foreign_holder: bool,
    holder: &str,
) -> Vec<MenuEntry> {
    let mut open_log = MenuItem::new("task_open_log", "Open Task Log");
    let mut reveal = MenuItem::new("task_reveal", "Reveal in Explorer");
    if !has_path {
        let reason = "No log file for this task";
        open_log = open_log.disabled(reason);
        reveal = reveal.disabled(reason);
    }
    let mut copy_cmd = MenuItem::new("task_copy_command", "Copy Command");
    if !has_command {
        copy_cmd = copy_cmd.disabled("No command recorded");
    }
    let mut entries = vec![
        MenuEntry::Item(open_log),
        MenuEntry::Item(reveal),
        MenuEntry::Item(copy_cmd),
    ];
    if anvil_slot_id.is_some() {
        let mut release = MenuItem::new("task_release_slot", "Release Anvil Slot…").danger(true);
        if is_foreign_holder {
            let reason = if holder.trim().is_empty() {
                "Held by another session".to_string()
            } else {
                format!("Held by {holder}")
            };
            release = release.disabled(reason);
        }
        entries.push(MenuEntry::Separator);
        entries.push(MenuEntry::Item(release));
    }
    entries
}

fn build_inspector_section(section: &str, state: &RelayUiState) -> Vec<MenuEntry> {
    let is_open = super::AuxSection::ALL
        .iter()
        .find(|s| s.title().eq_ignore_ascii_case(section))
        .is_some_and(|s| state.team.is_open(*s));
    vec![
        MenuEntry::Item(MenuItem::new(
            "section_toggle",
            if is_open { "Collapse Section" } else { "Expand Section" },
        )),
        MenuEntry::Separator,
        MenuEntry::Item(MenuItem::new("section_expand_all", "Expand All Sections")),
        MenuEntry::Item(MenuItem::new("section_collapse_all", "Collapse All Sections")),
    ]
}

fn build_board_card(session_id: &str, state: &RelayUiState) -> Vec<MenuEntry> {
    let session = state.snapshot.find_session(session_id);
    let is_pinned = session.is_some_and(|s| s.pinned);
    let is_archived = session.is_some_and(|s| s.archived);
    vec![
        MenuEntry::Item(MenuItem::new("board_open", "Open in Workspace")),
        MenuEntry::Item(MenuItem::new("board_diff", "Jump to Diff").shortcut("d")),
        MenuEntry::Item(MenuItem::new("board_copy_id", "Copy Session ID")),
        MenuEntry::Separator,
        handoff_submenu("board_handoff", "Hand off to"),
        MenuEntry::Item(MenuItem::new(
            "board_toggle_pin",
            if is_pinned { "Unpin" } else { "Pin" },
        )),
        MenuEntry::Separator,
        MenuEntry::Item(
            MenuItem::new(
                "board_archive",
                if is_archived { "Unarchive…" } else { "Archive…" },
            )
            .danger(true),
        ),
    ]
}

fn build_gallery_tile(path: &PathBuf, session_id: &str, state: &RelayUiState) -> Vec<MenuEntry> {
    if state.selected_gallery_paths.len() > 1 && state.selected_gallery_paths.contains(path) {
        let count = state.selected_gallery_paths.len();
        return vec![
            MenuEntry::Item(MenuItem::new("gallery_bulk_copy_paths", format!("Copy {count} Image Paths"))),
            MenuEntry::Separator,
            MenuEntry::Item(MenuItem::new("gallery_bulk_attach", format!("Attach {count} images"))),
        ];
    }
    let has_session = state.snapshot.find_session(session_id).is_some();
    let mut jump = MenuItem::new("gallery_jump_session", "Jump to Source Session");
    if !has_session {
        jump = jump.disabled("Source session not found");
    }
    vec![
        MenuEntry::Item(MenuItem::new("gallery_lightbox", "Open in Lightbox")),
        MenuEntry::Item(MenuItem::new("gallery_open_file", "Open File")),
        MenuEntry::Item(MenuItem::new("gallery_copy_path", "Copy Image Path")),
        MenuEntry::Separator,
        MenuEntry::Item(MenuItem::new("gallery_reveal", "Reveal in Explorer")),
        MenuEntry::Item(MenuItem::new("gallery_attach", "Attach to Composer")),
        MenuEntry::Item(jump),
    ]
}

fn build_claim_row() -> Vec<MenuEntry> {
    vec![
        MenuEntry::Item(MenuItem::new("claim_copy_area", "Copy Area Path")),
        MenuEntry::Separator,
        MenuEntry::Item(MenuItem::new("claim_filter_repo", "Filter Sessions to Repo")),
        MenuEntry::Separator,
        MenuEntry::Item(MenuItem::new("claim_release", "Release Claim…").danger(true)),
    ]
}

fn build_usage_card() -> Vec<MenuEntry> {
    vec![
        MenuEntry::Item(MenuItem::new("usage_copy_md", "Copy Usage Summary (MD)")),
        MenuEntry::Separator,
        MenuEntry::Item(MenuItem::new("usage_refresh_quota", "Refresh Quota").shortcut("F5")),
        MenuEntry::Item(MenuItem::new("usage_export_csv", "Export Usage CSV")),
    ]
}

fn build_text_field(node_id: Id, is_composer: bool, ui: &Ui) -> Vec<MenuEntry> {
    let field = ui.field_ref(node_id);
    let is_empty = field.is_none_or(|f| f.text().is_empty());
    let is_masked = field.is_some_and(|f| f.mask.is_some());
    let mut cut = MenuItem::new("field_cut", "Cut").shortcut("Ctrl+X");
    let mut copy = MenuItem::new("field_copy", "Copy").shortcut("Ctrl+C");
    let mut select_all = MenuItem::new("field_select_all", "Select All").shortcut("Ctrl+A");
    if is_masked {
        cut = cut.disabled("Cannot cut masked field");
        copy = copy.disabled("Cannot copy masked field");
    } else if is_empty {
        cut = cut.disabled("Field is empty");
        copy = copy.disabled("Field is empty");
    }
    if is_empty {
        select_all = select_all.disabled("Field is empty");
    }
    let mut entries = vec![
        MenuEntry::Item(cut),
        MenuEntry::Item(copy),
        MenuEntry::Item(MenuItem::new("field_paste", "Paste").shortcut("Ctrl+V")),
        MenuEntry::Item(select_all),
    ];
    if is_composer {
        let mut clear = MenuItem::new("composer_clear_draft", "Clear Draft").danger(true);
        if is_empty {
            clear = clear.disabled("Draft is empty");
        }
        entries.push(MenuEntry::Separator);
        entries.push(MenuEntry::Item(MenuItem::new("composer_attach", "Attach File…")));
        entries.push(MenuEntry::Item(MenuItem::new("composer_queue", "Queue Follow-up")));
        entries.push(MenuEntry::Separator);
        entries.push(MenuEntry::Item(clear));
    }
    entries
}

fn build_attachment_chip() -> Vec<MenuEntry> {
    vec![
        MenuEntry::Item(MenuItem::new("chip_preview", "Preview File")),
        MenuEntry::Item(MenuItem::new("chip_copy_path", "Copy Path")),
        MenuEntry::Separator,
        MenuEntry::Item(MenuItem::new("chip_reveal", "Reveal in Explorer")),
        MenuEntry::Separator,
        MenuEntry::Item(MenuItem::new("chip_remove", "Remove Attachment").danger(true)),
    ]
}

/// Maps a handoff action suffix to its target [`Provider`].
pub fn handoff_provider_for_action(action_id: &str) -> Option<Provider> {
    if action_id.ends_with("_google") {
        Some(Provider::Google)
    } else if action_id.ends_with("_anthropic") {
        Some(Provider::Anthropic)
    } else if action_id.ends_with("_opencode") {
        Some(Provider::OpenCode)
    } else {
        None
    }
}
