//! Helpers for Calm Charcoal context menus: destructive-action guard & confirmation modal,
//! usage summary Markdown/CSV formatters, message code/command extraction, and native text-field
//! editing via Hyperpane's `Ui::key`.

use crate::theme::{leading, para_height, LINE_UI, TEXT_TITLE, TEXT_UI};
use super::context_menus::{
    ContextMenuState, ContextMenuTarget, MENU_BG, MENU_BORDER, MENU_DANGER_HOVER, MENU_DANGER_INK,
    MENU_RADIUS,
};
use super::RelayUiState;
use crate::theme::{btn, ghost_btn, Fonts, Palette, RADII};
use hearth_core::{format_tokens, WorkspaceSnapshot};
use hyperpane::widgets::{Align, Key, Label, Len, Mods, Paragraph, Style, Ui};
use std::path::Path;

const CONFIRM_W: f32 = 392.0;
const CONFIRM_PAD: f32 = 18.0;

/// A destructive context-menu action held pending explicit user confirmation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfirmAction {
    pub action_id: String,
    pub target: ContextMenuTarget,
}

impl ConfirmAction {
    /// Human-readable dialog heading and body for the confirmation prompt.
    pub fn describe(&self) -> (String, String, &'static str) {
        match self.action_id.as_str() {
            "session_toggle_archive" | "board_archive" => (
                "Archive session?".to_string(),
                "This moves the session out of the active workspace list. To get it back: Filters \u{2192} Show \u{2192} Archived.".to_string(),
                "Archive",
            ),
            "session_bulk_archive" => (
                "Archive selected sessions?".to_string(),
                "Selected sessions will be moved out of the active workspace list. To get them back: Filters \u{2192} Show \u{2192} Archived.".to_string(),
                "Archive All",
            ),
            "session_stop_run" | "team_stop_run" => (
                "Stop active run?".to_string(),
                "Stops the running agent turn and any child processes it spawned.".to_string(),
                "Stop Run",
            ),
            "claim_release" => {
                let detail = match &self.target {
                    ContextMenuTarget::ClaimRow { repo, area, .. } => {
                        format!("Release area claim on {repo}/{area}? Other agents may begin editing it.")
                    }
                    _ => "Release this area claim?".to_string(),
                };
                ("Release claim?".to_string(), detail, "Release")
            }
            "composer_clear_draft" => (
                "Clear composer draft?".to_string(),
                "Removes the unsent prompt text from the composer.".to_string(),
                "Clear Draft",
            ),
            "chip_remove" => {
                let detail = match &self.target {
                    ContextMenuTarget::AttachmentChip { path, .. } => {
                        let name = path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("attachment");
                        format!("Remove \"{name}\" from this draft?")
                    }
                    _ => "Remove this attachment from the draft?".to_string(),
                };
                ("Remove attachment?".to_string(), detail, "Remove")
            }
            _ => (
                "Confirm action?".to_string(),
                "This action cannot be undone automatically.".to_string(),
                "Confirm",
            ),
        }
    }
}

/// Returns `true` for every destructive context-menu action ID that MUST require confirmation.
pub fn is_destructive_action(action_id: &str) -> bool {
    matches!(
        action_id,
        "session_toggle_archive"
            | "session_bulk_archive"
            | "session_stop_run"
            | "team_stop_run"
            | "board_archive"
            | "claim_release"
            | "composer_clear_draft"
            | "chip_remove"
    )
}

impl ContextMenuState {
    /// Opens a crisp Calm Charcoal centered confirmation modal for a destructive action.
    pub fn show_confirm_dialog(
        &mut self,
        ui: &mut Ui,
        action: ConfirmAction,
        p: &Palette,
        f: &Fonts,
    ) {
        self.dismiss_confirm(ui);
        let (title, body, ok_label) = action.describe();
        let overlay = ui.overlay(
            crate::theme::modal_overlay(),
            Style::new()
                .w(Len::Px(CONFIRM_W))
                .pad_all(CONFIRM_PAD)
                .gap(12.0)
                .radius(MENU_RADIUS)
                .fill(MENU_BG)
                .border(1.0, MENU_BORDER),
        );
        ui.set_name(overlay, &title);
        ui.text(overlay, Label::new(&title, f.sans_semi, TEXT_TITLE, p.ink), Style::new());
        let body = Paragraph::new(&body, f.sans, TEXT_UI, p.body).leading(leading(f.sans, LINE_UI));
        let tall = para_height(&body, CONFIRM_W - 2.0 * CONFIRM_PAD).ceil() + 2.0;
        ui.paragraph(overlay, body, Style::new().w(Len::Fill(1.0)).h(Len::Px(tall)));
        let btn_row = ui.row(
            overlay,
            Style::new()
                .w(Len::Fill(1.0))
                .gap(8.0)
                .main(Align::End)
                .cross(Align::Center),
        );
        let cancel_btn = ui.button(
            btn_row,
            ghost_btn("Cancel", f.sans_med, TEXT_UI, p.body, p),
            Style::new()
                .h(Len::Px(crate::theme::CONTROL_H))
                .pad(14.0, 0.0, 14.0, 0.0)
                .radius(RADII.control)
                .fill(p.surface_alt),
        );
        let ok_btn = ui.button(
            btn_row,
            btn(ok_label, f.sans_semi, TEXT_UI, MENU_DANGER_INK, p.danger_hover),
            Style::new()
                .h(Len::Px(crate::theme::CONTROL_H))
                .pad(14.0, 0.0, 14.0, 0.0)
                .radius(RADII.control)
                .fill(MENU_DANGER_HOVER)
                .border(1.0, MENU_DANGER_INK.alpha(120)),
        );
        self.pending_confirm = Some(action);
        self.confirm_overlay = Some(overlay);
        self.confirm_ok_btn = Some(ok_btn);
        self.confirm_cancel_btn = Some(cancel_btn);
        ui.open(overlay);
        ui.layout();
        let keys = ui.focus_visible;
        ui.focus(Some(ok_btn), keys);
    }

    /// Consumes and clears the pending confirmation, closing its modal overlay if open.
    pub fn confirm_pending(&mut self, ui: &mut Ui) -> Option<ConfirmAction> {
        let action = self.pending_confirm.take();
        self.cleanup_confirm_overlay(ui);
        action
    }

    /// Cancels any pending confirmation and removes its modal overlay.
    pub fn dismiss_confirm(&mut self, ui: &mut Ui) {
        self.pending_confirm = None;
        self.cleanup_confirm_overlay(ui);
    }

    fn cleanup_confirm_overlay(&mut self, ui: &mut Ui) {
        self.confirm_ok_btn = None;
        self.confirm_cancel_btn = None;
        if let Some(overlay) = self.confirm_overlay.take() {
            ui.remove_overlay(overlay);
        }
    }
}

/// Extracts the first fenced code block from a message, if present.
pub fn extract_first_code_block(text: &str) -> Option<String> {
    let mut in_code = false;
    let mut buf = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            if in_code {
                break;
            }
            in_code = true;
            continue;
        }
        if in_code {
            buf.push(line);
        }
    }
    (!buf.is_empty()).then(|| buf.join("\n"))
}

/// Extracts a shell command payload from a tool message when recognizable.
pub fn extract_tool_command(text: &str, tool_name: Option<&str>) -> Option<String> {
    let name = tool_name.unwrap_or("").to_ascii_lowercase();
    let is_cmd_tool = name.contains("command") || name.contains("bash") || name.contains("shell");
    if !is_cmd_tool {
        return None;
    }
    let cleaned = text
        .trim()
        .strip_prefix("Tool:")
        .or_else(|| text.trim().strip_prefix("tool:"))
        .map(str::trim)
        .unwrap_or_else(|| text.trim());
    if let Some(tn) = tool_name.filter(|t| !t.is_empty()) {
        if let Some(rest) = cleaned.strip_prefix(tn) {
            let after = rest
                .trim_start()
                .strip_prefix('·')
                .or_else(|| rest.trim_start().strip_prefix(':'))
                .map(str::trim)
                .unwrap_or("");
            if !after.is_empty() {
                return Some(after.to_string());
            }
        }
    }
    (!cleaned.is_empty() && !cleaned.eq_ignore_ascii_case(tool_name.unwrap_or("")))
        .then(|| cleaned.to_string())
}

/// Formats a Markdown summary of current provider usage and quota buckets.
pub fn format_usage_summary_md(snapshot: &WorkspaceSnapshot) -> String {
    let mut out = String::from("## Hearth Usage Summary\n\n");
    out.push_str("| Provider | Sessions | Active | Tokens |\n|---|---:|---:|---:|\n");
    for prov in &hearth_core::Provider::all_and(snapshot.all_sessions.iter().map(|s| s.provider)) {
        let sessions = snapshot.total_count(*prov);
        let active = snapshot.active_count(*prov);
        let tokens = snapshot.total_tokens(*prov).total();
        if prov.is_subscription() || sessions > 0 || tokens > 0 {
            out.push_str(&format!(
                "| {} | {} | {} | {} |\n",
                prov.label(),
                sessions,
                active,
                format_tokens(tokens)
            ));
        }
    }
    if !snapshot.quota.is_empty() {
        out.push_str("\n### Quotas\n");
        for b in &snapshot.quota {
            let pct = (b.remaining_fraction.clamp(0.0, 1.0) * 100.0).round() as u32;
            out.push_str(&format!("- {} · {}: {}% remaining\n", b.group, b.name, pct));
        }
    }
    out
}

/// Formats usage rows as CSV suitable for clipboard copy or file export.
pub fn format_usage_csv(snapshot: &WorkspaceSnapshot) -> String {
    let mut out = String::from("provider,sessions,active,input_tokens,output_tokens,thinking_tokens,cache_tokens,total_tokens\n");
    for prov in &hearth_core::Provider::all_and(snapshot.all_sessions.iter().map(|s| s.provider)) {
        let sessions = snapshot.total_count(*prov);
        let active = snapshot.active_count(*prov);
        let t = snapshot.total_tokens(*prov);
        let cache = t.cache_read + t.cache_creation;
        if prov.is_subscription() || sessions > 0 || t.total() > 0 {
            out.push_str(&format!(
                "{},{},{},{},{},{},{},{}\n",
                prov.short_tag(),
                sessions,
                active,
                t.input,
                t.output,
                t.thinking,
                cache,
                t.total()
            ));
        }
    }
    out
}

/// Dispatches native text-field editing (`field_cut`, `field_copy`, `field_paste`,
/// `field_select_all`) through Hyperpane's own `Ui::key` handling.
pub fn apply_text_field_action(
    ui: &mut Ui,
    node_id: hyperpane::widgets::Id,
    action_id: &str,
    clip: &mut dyn hyperpane::widgets::Clipboard,
) -> bool {
    let key = match action_id {
        "field_cut" => Key::X,
        "field_copy" => Key::C,
        "field_paste" => Key::V,
        "field_select_all" => Key::A,
        _ => return false,
    };
    ui.focus(Some(node_id), false);
    let _ = ui.key(key, Mods::CTRL, clip);
    true
}

/// Expands all primary repository groups in the sidebar tree.
pub fn expand_all_repos(state: &mut RelayUiState, ui: &mut Ui, ids: &mut super::Ids) {
    state.collapsed_repos.clear();
    for repo in &state.snapshot.repos {
        state.expanded_repos.insert(repo.name.clone());
    }
    state.threads_sig = 0;
    state.refresh_sidebar_threads(ui, ids);
    ui.damage_all();
}

/// Collapses all repository groups in the sidebar tree.
pub fn collapse_all_repos(state: &mut RelayUiState, ui: &mut Ui, ids: &mut super::Ids) {
    state.expanded_repos.clear();
    for repo in &state.snapshot.repos {
        state.collapsed_repos.insert(repo.name.clone());
    }
    state.threads_sig = 0;
    state.refresh_sidebar_threads(ui, ids);
    ui.damage_all();
}

impl RelayUiState {
    /// Shows `image` for `repo`, or with none the icon in its folder. The file is read again, also when its path is the
    /// one chosen before.
    pub fn set_project_icon(&mut self, ui: &mut Ui, ids: &mut super::Ids, repo: &str, image: Option<&Path>) {
        self.config.set_project_icon(repo, image);
        self.project_icons.read_again(repo);
        self.redraw_projects(ui, ids);
    }

    /// The projects again, after one was kept or got another picture.
    pub fn redraw_projects(&mut self, ui: &mut Ui, ids: &mut super::Ids) {
        self.threads_sig = 0;
        self.refresh_repo_sidebar(ui, ids);
        self.refresh_sidebar_threads(ui, ids);
        ui.damage_all();
    }
}

/// Sets every inspector section open or closed in a single refresh.
pub fn set_all_aux_sections(
    state: &mut RelayUiState,
    ui: &mut Ui,
    ids: &mut super::Ids,
    open: bool,
) {
    let bits = if open {
        super::AuxSection::ALL.iter().fold(0u8, |acc, s| acc | s.bit())
    } else {
        0u8
    };
    state.team.aux_open.set(bits);
    state.bg_tasks_expanded = Some(open);
    state.refresh_aux_pane(ui, ids);
    ui.damage_all();
}
