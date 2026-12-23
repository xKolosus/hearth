//! Controller dispatch for Hearth Desktop right-click context menus (Surfaces 1–9).
//!
//! Routes Hyperpane `UiEvent::ContextMenu` and menu item activations to existing controller
//! handlers, enforcing two-step confirmation for every destructive action.

use super::HearthApp;
use crate::diff_view::DiffTarget;
use crate::links::Target;
use crate::platform_os::{
    copy_to_clipboard, open_file_in_explorer, open_folder_in_explorer, WinClipboard,
};
use crate::runs::StopRequest;
use crate::theme::fonts;
use crate::ui::{
    apply_text_field_action, collapse_all_repos, expand_all_repos, format_usage_csv,
    format_usage_summary_md, handoff_provider_for_action, set_all_aux_sections,
    ContextMenuState, ContextMenuTarget, MenuEventOutcome, ViewMode,
};
use hearth_core::{
    build_handoff_prompt, launch_interactive_terminal, Provider, RunRequest, SessionRecord,
};
use hyperpane::widgets::{Ui, UiEvent};
use std::path::Path;
use std::process::Command;

impl HearthApp {
    /// Handles context-menu open, item activation, submenu navigation, and confirmation events.
    /// Returns `true` when the event was consumed.
    pub(crate) fn handle_context_menu_event(&mut self, ui: &mut Ui, ev: &UiEvent) -> bool {
        match self.context_menus.handle_event(ui, ev) {
            MenuEventOutcome::Consumed => return true,
            MenuEventOutcome::NeedsConfirm(action) => {
                self.context_menus
                    .show_confirm_dialog(ui, action, &self.state.palette, &fonts());
                ui.damage_all();
                return true;
            }
            MenuEventOutcome::Confirmed(action) => {
                self.execute_context_action(ui, &action.action_id, &action.target);
                return true;
            }
            MenuEventOutcome::Execute { action_id, target } => {
                self.execute_context_action(ui, &action_id, &target);
                return true;
            }
            MenuEventOutcome::Ignored => {}
        }

        if let UiEvent::ContextMenu { target, x, y, .. } = *ev {
            if let Some(resolved) = ContextMenuState::resolve_target(ui, &self.ids, target) {
                self.menu_link = ui.hovered_link().map(str::to_string);
                // On a link to a file the menu is the file's.
                let file = self.menu_link.as_deref().and_then(|l| self.link_target(l));
                let resolved = match file {
                    Some(Target::File(path, line)) => ContextMenuTarget::InspectorArtifact { path, line },
                    _ => resolved,
                };
                self.context_menus
                    .open(ui, resolved, x, y, &self.state, &fonts());
                ui.damage_all();
                return true;
            }
        }
        false
    }

    fn execute_context_action(
        &mut self,
        ui: &mut Ui,
        action_id: &str,
        target: &ContextMenuTarget,
    ) {
        match target {
            ContextMenuTarget::SessionRow { session_id } => {
                self.exec_session_action(ui, action_id, session_id);
            }
            ContextMenuTarget::RepoHeader { repo, path } => {
                self.exec_repo_action(ui, action_id, repo, path.as_deref());
            }
            ContextMenuTarget::FeedMessage {
                text,
                markdown,
                code,
                command,
                target_path,
                ..
            } => {
                self.exec_feed_message_action(
                    ui,
                    action_id,
                    text,
                    markdown,
                    code.as_deref(),
                    command.as_deref(),
                    target_path.as_deref(),
                );
            }
            ContextMenuTarget::TeamRow {
                session_id,
                parent_id,
                last_output,
                ..
            } => {
                self.exec_team_row_action(
                    ui,
                    action_id,
                    session_id,
                    parent_id.as_deref(),
                    last_output,
                );
            }
            ContextMenuTarget::InspectorArtifact { path, line } => {
                self.exec_artifact_action(ui, action_id, path, *line);
            }
            ContextMenuTarget::InspectorTask {
                path, command, ..
            } => {
                self.exec_task_action(ui, action_id, path.as_deref(), command.as_deref());
            }
            ContextMenuTarget::InspectorSection { section } => {
                self.exec_section_action(ui, action_id, section);
            }
            ContextMenuTarget::BoardCard { session_id } => {
                self.exec_board_action(ui, action_id, session_id);
            }
            ContextMenuTarget::GalleryTile {
                path,
                session_id,
                idx,
            } => {
                self.exec_gallery_action(ui, action_id, path, session_id, *idx);
            }
            ContextMenuTarget::ClaimRow {
                claim_id,
                area,
                repo,
            } => {
                self.exec_claim_action(ui, action_id, claim_id, area, repo);
            }
            ContextMenuTarget::UsageCard { summary_md } => {
                self.exec_usage_action(ui, action_id, summary_md);
            }
            ContextMenuTarget::TextField { node_id, .. } => {
                self.exec_text_field_action(ui, action_id, *node_id);
            }
            ContextMenuTarget::AttachmentChip { idx, path } => {
                self.exec_attachment_chip_action(ui, action_id, *idx, path);
            }
        }
    }

    fn copy_text_with_toast(&mut self, ui: &mut Ui, text: &str, ok_msg: String) {
        self.state.toast = Some(match copy_to_clipboard(text) {
            Ok(()) => ok_msg,
            Err(e) => format!("Copy failed: {e}"),
        });
        self.state.refresh_banner(ui, &self.ids);
    }

    fn open_file_with_toast(&mut self, ui: &mut Ui, path: &Path) {
        if let Err(e) = open_file_in_explorer(path) {
            self.state.toast = Some(e);
            self.state.refresh_banner(ui, &self.ids);
        }
    }

    fn open_folder_with_toast(&mut self, ui: &mut Ui, dir: &Path) {
        if let Err(e) = open_folder_in_explorer(dir) {
            self.state.toast = Some(e);
            self.state.refresh_banner(ui, &self.ids);
        }
    }

    fn open_terminal_for_session(&mut self, ui: &mut Ui, session: &SessionRecord) {
        self.state.toast = Some(match launch_interactive_terminal(session) {
            Ok(()) => format!(
                "Opened {} session {} in terminal.",
                session.provider.cli_name(),
                session.short_id()
            ),
            Err(e) => format!("Terminal error: {e}"),
        });
        self.state.refresh_banner(ui, &self.ids);
    }

    fn open_diff_for_session(&mut self, ui: &mut Ui, session_id: &str) {
        let Some(sel) = self.state.snapshot.find_session(session_id).cloned() else {
            return;
        };
        let repo_path = || {
            self.state
                .snapshot
                .repos
                .iter()
                .find(|r| r.name == sel.repo)
                .and_then(|r| r.path.clone())
        };
        let Some(checkout) = sel.cwd.clone().or_else(repo_path) else {
            self.state.toast = Some(format!(
                "Session {} has no folder to read its changes from.",
                sel.short_id()
            ));
            self.state.refresh_banner(ui, &self.ids);
            return;
        };
        self.diff_panel.open(
            ui,
            DiffTarget {
                session_id: sel.id.clone(),
                checkout,
            },
        );
    }

    fn toggle_pin_for_session(&mut self, ui: &mut Ui, session_id: &str) {
        let Some(sel) = self.state.snapshot.find_session(session_id).cloned() else {
            return;
        };
        let next = !sel.pinned;
        if let Some(db) = &self.db {
            let _ = db.set_session_pinned(&sel.id, next);
        }
        self.state.toast = Some(if next {
            format!("Pinned session {}.", sel.short_id())
        } else {
            format!("Unpinned session {}.", sel.short_id())
        });
        self.state
            .update_session_prefs_local(ui, &mut self.ids, &sel.id, Some(next), None, None);
    }

    fn toggle_archive_for_session(&mut self, ui: &mut Ui, session_id: &str) {
        let Some(sel) = self.state.snapshot.find_session(session_id).cloned() else {
            return;
        };
        let next = !sel.archived;
        if let Some(db) = &self.db {
            let _ = db.set_session_archived(&sel.id, next);
        }
        self.state.toast = Some(if next {
            format!("Archived session {} — toggle Archived to view.", sel.short_id())
        } else {
            format!("Restored session {} from archive.", sel.short_id())
        });
        self.state
            .update_session_prefs_local(ui, &mut self.ids, &sel.id, None, Some(next), None);
    }

    /// Archives a project's idle sessions in Hearth's own list; the providers' files stay as they are.
    fn archive_old_sessions(&mut self, ui: &mut Ui, repo: &str) {
        let ids: Vec<String> = crate::ui::old_sessions_of(repo, &self.state).iter().map(|s| s.id.clone()).collect();
        let mut done = 0;
        let mut failed = None;
        for id in &ids {
            match self.db.as_ref().map_or(Ok(()), |db| db.set_session_archived(id, true)) {
                Ok(()) => {
                    done += 1;
                    self.state.update_session_prefs_local(ui, &mut self.ids, id, None, Some(true), None);
                }
                Err(e) => failed = Some(e),
            }
        }
        self.state.toast = Some(match failed {
            Some(e) => format!("Archived {done} of {} sessions in {repo}: {e}", ids.len()),
            None => format!("Archived {done} sessions in {repo}. Toggle Archived to see them."),
        });
        self.state.refresh_banner(ui, &self.ids);
        ui.damage_all();
    }

    fn stop_run_for_session(&mut self, ui: &mut Ui, session_id: &str) {
        let message = match self.state.runs.for_session(session_id) {
            None => "Nothing is running in this session.".to_string(),
            Some(run) => {
                let who = format!("{} ({})", run.provider.short(), run.repo);
                match run.request_stop() {
                    StopRequest::Sent => format!("Stopping {who} and everything it started…"),
                    StopRequest::AlreadyStopping => format!("{who} is already stopping."),
                }
            }
        };
        self.state.toast = Some(message);
        self.refresh_run_views(ui);
    }

    fn handoff_session_to(
        &mut self,
        ui: &mut Ui,
        session_id: &str,
        target_provider: Provider,
        extra_note: Option<&str>,
    ) {
        let Some(sel) = self.state.snapshot.find_session(session_id).cloned() else {
            return;
        };
        let draft = ui.field_text(self.ids.composer).trim().to_string();
        let note = extra_note
            .filter(|n| !n.trim().is_empty())
            .or_else(|| (!draft.is_empty()).then_some(draft.as_str()))
            .unwrap_or("Continue from the source session's latest output in this repository.");
        let mut prompt = build_handoff_prompt(&sel, note);
        if let Some(hint) =
            hearth_core::lore_handoff_hint(&sel.repo, &self.state.diagnostics.lore_status)
        {
            prompt.push_str("\n\n");
            prompt.push_str(&hint);
        }
        let handoff_from = format!("{}:{}", sel.provider.cli_name(), sel.short_id());
        let (choice, skip_permissions) = self.run_settings(target_provider, None);
        if extra_note.is_none() && !draft.is_empty() {
            ui.set_field_text(self.ids.composer, "");
        }
        self.start_background_run(
            ui,
            RunRequest {
                provider: target_provider,
                session_id: None,
                repo: sel.repo,
                cwd: sel.cwd,
                model: choice.model,
                effort: choice.effort,
                mode: choice.mode,
                tag: Some("handoff".into()),
                prompt,
                skip_permissions,
                handoff_from: Some(handoff_from),
            },
        );
    }

    fn exec_session_action(&mut self, ui: &mut Ui, action_id: &str, session_id: &str) {
        if let Some(provider) = handoff_provider_for_action(action_id) {
            self.handoff_session_to(ui, session_id, provider, None);
            return;
        }
        match action_id {
            "session_open" => {
                self.state
                    .open_session_in_focus(ui, &mut self.ids, session_id.to_string());
            }
            "session_open_terminal" => {
                if let Some(sel) = self.state.snapshot.find_session(session_id).cloned() {
                    self.open_terminal_for_session(ui, &sel);
                }
            }
            "session_copy_id" => {
                self.copy_text_with_toast(
                    ui,
                    session_id,
                    format!("Copied session ID: {session_id}"),
                );
            }
            "session_copy_md" => {
                if let Some(sel) = self.state.snapshot.find_session(session_id).cloned() {
                    let md = crate::format::format_session_markdown(&sel);
                    self.copy_text_with_toast(
                        ui,
                        &md,
                        "Copied session transcript as Markdown.".into(),
                    );
                }
            }
            "session_copy_branch_path" => {
                if let Some(sel) = self.state.snapshot.find_session(session_id).cloned() {
                    let value = sel
                        .branch
                        .filter(|b| !b.is_empty())
                        .or_else(|| sel.cwd.map(|p| p.display().to_string()));
                    if let Some(val) = value {
                        self.copy_text_with_toast(ui, &val, format!("Copied: {val}"));
                    }
                }
            }
            "session_toggle_pin" => self.toggle_pin_for_session(ui, session_id),
            "session_rename" => {
                self.state
                    .open_session_in_focus(ui, &mut self.ids, session_id.to_string());
                if !self.state.show_aux_pane {
                    self.state.toggle_aux_pane(ui, &self.ids);
                }
                let bit = crate::ui::AuxSection::Session.bit();
                let cur = self.state.team.aux_open.get();
                self.state.team.aux_open.set(cur | bit);
                self.state.refresh_aux_pane(ui, &mut self.ids);
                ui.focus(Some(self.ids.aux_title_field), true);
                ui.damage_all();
            }
            "session_open_diff" => self.open_diff_for_session(ui, session_id),
            "session_toggle_archive" => self.toggle_archive_for_session(ui, session_id),
            "session_stop_run" => self.stop_run_for_session(ui, session_id),
            "session_bulk_copy_ids" => {
                let mut ids_list: Vec<String> =
                    self.state.selected_session_ids.iter().cloned().collect();
                ids_list.sort();
                let count = ids_list.len();
                self.copy_text_with_toast(
                    ui,
                    &ids_list.join("\n"),
                    format!("Copied {count} session IDs."),
                );
            }
            "session_bulk_pin" => {
                let targets: Vec<String> =
                    self.state.selected_session_ids.iter().cloned().collect();
                for sid in &targets {
                    if let Some(db) = &self.db {
                        let _ = db.set_session_pinned(sid, true);
                    }
                    self.state
                        .update_session_prefs_local(ui, &mut self.ids, sid, Some(true), None, None);
                }
                self.state.toast = Some(format!("Pinned {} sessions.", targets.len()));
                self.state.refresh_banner(ui, &self.ids);
            }
            "session_bulk_archive" => {
                let targets: Vec<String> =
                    self.state.selected_session_ids.iter().cloned().collect();
                for sid in &targets {
                    if let Some(db) = &self.db {
                        let _ = db.set_session_archived(sid, true);
                    }
                    self.state
                        .update_session_prefs_local(ui, &mut self.ids, sid, None, Some(true), None);
                }
                self.state.selected_session_ids.clear();
                self.state.toast = Some(format!("Archived {} sessions.", targets.len()));
                self.state.refresh_banner(ui, &self.ids);
            }
            _ => {}
        }
    }

    fn exec_repo_action(
        &mut self,
        ui: &mut Ui,
        action_id: &str,
        repo: &str,
        path: Option<&Path>,
    ) {
        if let Some(provider) = handoff_provider_for_action(action_id) {
            self.state.draft_provider = provider;
            self.state.composing_new_session = true;
            self.state.selected_session_id = None;
            self.state
                .set_repo_filter(ui, &mut self.ids, Some(repo.to_string()));
            if self.state.view != ViewMode::Focus {
                self.state.switch_view(ui, &mut self.ids, ViewMode::Focus);
            }
            self.state.sync_draft_provider_ui(ui, &self.ids);
            self.state.toast = Some(format!(
                "Ready for a new {} session in {repo}.",
                provider.label()
            ));
            self.state.refresh_banner(ui, &self.ids);
            ui.focus(Some(self.ids.composer), false);
            ui.damage_all();
            return;
        }
        match action_id {
            "repo_new_worktree" => {
                self.state
                    .set_repo_filter(ui, &mut self.ids, Some(repo.to_string()));
                self.handle_new_worktree(ui);
            }
            "repo_copy_path" => {
                if let Some(dir) = path {
                    let s = dir.display().to_string();
                    self.copy_text_with_toast(ui, &s, format!("Copied repo path: {s}"));
                }
            }
            "repo_open_explorer" => {
                if let Some(dir) = path {
                    self.open_folder_with_toast(ui, dir);
                }
            }
            "repo_open_terminal" => {
                if let Some(dir) = path {
                    let res = open_terminal_in_dir(dir);
                    self.state.toast = Some(match res {
                        Ok(()) => format!("Opened terminal in {repo}."),
                        Err(e) => format!("Terminal error: {e}"),
                    });
                    self.state.refresh_banner(ui, &self.ids);
                }
            }
            "repo_filter" => {
                let next = if self.state.selected_repo.as_deref() == Some(repo) {
                    None
                } else {
                    Some(repo.to_string())
                };
                self.state.set_repo_filter(ui, &mut self.ids, next);
            }
            "repo_hide" => self.hide_project(ui, repo),
            "repo_archive_old" => self.archive_old_sessions(ui, repo),
            "repo_expand_all" => expand_all_repos(&mut self.state, ui, &mut self.ids),
            "repo_collapse_all" => collapse_all_repos(&mut self.state, ui, &mut self.ids),
            _ => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn exec_feed_message_action(
        &mut self,
        ui: &mut Ui,
        action_id: &str,
        text: &str,
        markdown: &str,
        code: Option<&str>,
        command: Option<&str>,
        target_path: Option<&Path>,
    ) {
        if let Some(provider) = handoff_provider_for_action(action_id) {
            if let Some(sid) = self.state.selected_session_id.clone() {
                let snippet = format!("Continue from this message:\n\n{text}");
                self.handoff_session_to(ui, &sid, provider, Some(&snippet));
            }
            return;
        }
        match action_id {
            "msg_open_link" => {
                if let Some(link) = self.menu_link.take() {
                    self.open_link(ui, &link);
                }
            }
            "msg_open_link_here" => {
                if let Some(Target::Web(address)) = self.menu_link.take().and_then(|l| self.link_target(&l)) {
                    self.open_site(ui, &address);
                }
            }
            "msg_copy_link" => {
                if let Some(link) = self.menu_link.take() {
                    self.copy_text_with_toast(ui, &link, "Copied link.".into());
                }
            }
            "msg_copy_selection" => {
                if let Some(selected) = ui.selected_text() {
                    self.copy_text_with_toast(ui, &selected, "Copied selection.".into());
                }
            }
            "msg_copy" => self.copy_text_with_toast(ui, text, "Copied message.".into()),
            "msg_copy_md" => {
                self.copy_text_with_toast(ui, markdown, "Copied message as Markdown.".into());
            }
            "msg_copy_code" => {
                if let Some(c) = code {
                    self.copy_text_with_toast(ui, c, "Copied code block.".into());
                }
            }
            "msg_copy_command" => {
                if let Some(c) = command {
                    self.copy_text_with_toast(ui, c, "Copied command.".into());
                }
            }
            "msg_quote" => {
                let quoted: String = text
                    .lines()
                    .map(|l| format!("> {l}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                let existing = ui.field_text(self.ids.composer).to_string();
                let next = if existing.trim().is_empty() {
                    format!("{quoted}\n\n")
                } else {
                    format!("{quoted}\n\n{existing}")
                };
                ui.set_field_text(self.ids.composer, &next);
                ui.focus(Some(self.ids.composer), false);
                self.state.toast = Some("Quoted message into composer.".into());
                self.state.refresh_banner(ui, &self.ids);
                ui.damage_all();
            }
            "msg_view_diff" => self.open_diff_panel(ui),
            "msg_open_file" => {
                if let Some(path) = target_path {
                    self.open_file_with_toast(ui, path);
                }
            }
            _ => {}
        }
    }

    fn exec_team_row_action(
        &mut self,
        ui: &mut Ui,
        action_id: &str,
        session_id: &str,
        parent_id: Option<&str>,
        last_output: &str,
    ) {
        match action_id {
            "team_open_session" => {
                self.state
                    .open_session_in_focus(ui, &mut self.ids, session_id.to_string());
            }
            "team_jump_parent" => {
                if let Some(pid) = parent_id {
                    self.state
                        .open_session_in_focus(ui, &mut self.ids, pid.to_string());
                }
            }
            "team_copy_id" => {
                self.copy_text_with_toast(
                    ui,
                    session_id,
                    format!("Copied session ID: {session_id}"),
                );
            }
            "team_copy_output" => {
                self.copy_text_with_toast(ui, last_output, "Copied last agent output.".into());
            }
            "team_send_mail" => {
                self.state
                    .open_session_in_focus(ui, &mut self.ids, session_id.to_string());
                ui.focus(Some(self.ids.composer), false);
                self.state.toast = Some("Focused agent session composer.".into());
                self.state.refresh_banner(ui, &self.ids);
            }
            "team_toggle_fold" => {
                if !self.state.team.folded.remove(session_id) {
                    self.state.team.folded.insert(session_id.to_string());
                }
                self.state.refresh_inspector(ui, &mut self.ids);
                self.state.refresh_aux_pane(ui, &mut self.ids);
                ui.damage_all();
            }
            "team_stop_run" => self.stop_run_for_session(ui, session_id),
            _ => {}
        }
    }

    fn exec_artifact_action(&mut self, ui: &mut Ui, action_id: &str, path: &Path, line: Option<u32>) {
        match action_id {
            "artifact_open" => self.state.open_aux_artifact(ui, &self.ids, path),
            "artifact_reveal" => self.open_file_with_toast(ui, path),
            "artifact_diff" => {
                self.open_diff_panel(ui);
                self.diff_panel.show_file(path);
            }
            "artifact_open_app" | "artifact_open_with" => {
                let app = crate::open_with::app_for(path).filter(|_| action_id == "artifact_open_app");
                let opened = match app {
                    Some(app) => app.open(path, line),
                    None => crate::open_with::choose_app(path),
                };
                if let Err(e) = opened {
                    self.state.toast = Some(e);
                    self.state.refresh_banner(ui, &self.ids);
                }
            }
            "artifact_copy_path" => {
                let s = path.display().to_string();
                self.copy_text_with_toast(ui, &s, format!("Copied path: {s}"));
            }
            "artifact_attach" => {
                self.state
                    .add_attachments(ui, &mut self.ids, vec![path.to_path_buf()]);
                self.state.toast = Some("Attached artifact to composer.".into());
                self.state.refresh_banner(ui, &self.ids);
            }
            _ => {}
        }
    }

    fn exec_task_action(
        &mut self,
        ui: &mut Ui,
        action_id: &str,
        path: Option<&Path>,
        command: Option<&str>,
    ) {
        match action_id {
            "task_open_log" | "task_reveal" => {
                if let Some(p) = path {
                    self.open_file_with_toast(ui, p);
                }
            }
            "task_copy_command" => {
                if let Some(cmd) = command {
                    self.copy_text_with_toast(ui, cmd, "Copied task command.".into());
                }
            }
            "task_release_slot" => self.handle_release_lock(ui),
            _ => {}
        }
    }

    fn exec_section_action(&mut self, ui: &mut Ui, action_id: &str, section: &str) {
        match action_id {
            "section_toggle" => {
                if let Some(kind) = crate::ui::AuxSection::ALL
                    .iter()
                    .copied()
                    .find(|s| s.title().eq_ignore_ascii_case(section))
                {
                    self.state.team.toggle(kind);
                    self.state.refresh_aux_pane(ui, &mut self.ids);
                    ui.damage_all();
                }
            }
            "section_expand_all" => set_all_aux_sections(&mut self.state, ui, &mut self.ids, true),
            "section_collapse_all" => {
                set_all_aux_sections(&mut self.state, ui, &mut self.ids, false);
            }
            _ => {}
        }
    }

    fn exec_board_action(&mut self, ui: &mut Ui, action_id: &str, session_id: &str) {
        if let Some(provider) = handoff_provider_for_action(action_id) {
            self.handoff_session_to(ui, session_id, provider, None);
            return;
        }
        match action_id {
            "board_open" => {
                self.state
                    .open_session_in_focus(ui, &mut self.ids, session_id.to_string());
            }
            "board_diff" => self.open_diff_for_session(ui, session_id),
            "board_copy_id" => {
                self.copy_text_with_toast(
                    ui,
                    session_id,
                    format!("Copied session ID: {session_id}"),
                );
            }
            "board_toggle_pin" => self.toggle_pin_for_session(ui, session_id),
            "board_archive" => self.toggle_archive_for_session(ui, session_id),
            _ => {}
        }
    }

    fn exec_gallery_action(
        &mut self,
        ui: &mut Ui,
        action_id: &str,
        path: &Path,
        session_id: &str,
        idx: usize,
    ) {
        match action_id {
            "gallery_lightbox" => {
                let images: Vec<_> = self
                    .ids
                    .gallery_open_buttons
                    .iter()
                    .map(|(_, p)| p.clone())
                    .collect();
                let list = if images.is_empty() {
                    vec![path.to_path_buf()]
                } else {
                    images
                };
                let start = if idx < list.len() { idx } else { 0 };
                self.state.open_lightbox(ui, &self.ids, list, start);
            }
            "gallery_open_file" | "gallery_reveal" => self.open_file_with_toast(ui, path),
            "gallery_copy_path" => {
                let s = path.display().to_string();
                self.copy_text_with_toast(ui, &s, format!("Copied image path: {s}"));
            }
            "gallery_attach" => {
                self.state
                    .add_attachments(ui, &mut self.ids, vec![path.to_path_buf()]);
                self.state.toast = Some("Attached image to composer.".into());
                self.state.refresh_banner(ui, &self.ids);
            }
            "gallery_jump_session" => {
                self.state
                    .open_session_in_focus(ui, &mut self.ids, session_id.to_string());
            }
            "gallery_bulk_copy_paths" => {
                let mut paths: Vec<String> = self
                    .state
                    .selected_gallery_paths
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect();
                paths.sort();
                let count = paths.len();
                self.copy_text_with_toast(
                    ui,
                    &paths.join("\n"),
                    format!("Copied {count} image paths."),
                );
            }
            "gallery_bulk_attach" => {
                let paths: Vec<_> = self.state.selected_gallery_paths.iter().cloned().collect();
                let count = paths.len();
                self.state.add_attachments(ui, &mut self.ids, paths);
                self.state.selected_gallery_paths.clear();
                self.state.toast = Some(format!("Attached {count} images to composer."));
                self.state.refresh_banner(ui, &self.ids);
            }
            _ => {}
        }
    }

    fn exec_claim_action(
        &mut self,
        ui: &mut Ui,
        action_id: &str,
        claim_id: &str,
        area: &str,
        repo: &str,
    ) {
        match action_id {
            "claim_copy_area" => {
                let text = format!("{repo}/{area}");
                self.copy_text_with_toast(ui, &text, format!("Copied claim area: {text}"));
            }
            "claim_filter_repo" => {
                self.state
                    .set_repo_filter(ui, &mut self.ids, Some(repo.to_string()));
                self.state.switch_view(ui, &mut self.ids, ViewMode::Focus);
            }
            "claim_release" => self.handle_release_claim(ui, claim_id),
            _ => {}
        }
    }

    fn exec_usage_action(&mut self, ui: &mut Ui, action_id: &str, cached_md: &str) {
        match action_id {
            "usage_copy_md" => {
                let md = if cached_md.trim().is_empty() {
                    format_usage_summary_md(&self.state.snapshot)
                } else {
                    cached_md.to_string()
                };
                self.copy_text_with_toast(ui, &md, "Copied usage summary (Markdown).".into());
            }
            "usage_refresh_quota" => self.spawn_quota_refresh(ui),
            "usage_export_csv" => {
                let csv = format_usage_csv(&self.state.snapshot);
                let out_path = self.paths.hearth_state_dir.join("usage-export.csv");
                let _ = std::fs::create_dir_all(&self.paths.hearth_state_dir);
                let _ = std::fs::write(&out_path, &csv);
                self.copy_text_with_toast(
                    ui,
                    &csv,
                    format!("Exported usage CSV to {}", out_path.display()),
                );
            }
            _ => {}
        }
    }

    fn exec_text_field_action(
        &mut self,
        ui: &mut Ui,
        action_id: &str,
        node_id: hyperpane::widgets::Id,
    ) {
        if action_id == "field_paste" && node_id == self.ids.composer && self.paste_into_composer(ui) {
            return;
        }
        let mut clip = WinClipboard;
        if apply_text_field_action(ui, node_id, action_id, &mut clip) {
            ui.damage_all();
            return;
        }
        match action_id {
            "composer_attach" => self.spawn_file_picker(ui),
            "composer_queue" => self.handle_queue_explicit(ui),
            "composer_clear_draft" => {
                ui.set_field_text(self.ids.composer, "");
                self.state.toast = Some("Cleared composer draft.".into());
                self.state.refresh_banner(ui, &self.ids);
                ui.damage_all();
            }
            _ => {}
        }
    }

    fn exec_attachment_chip_action(
        &mut self,
        ui: &mut Ui,
        action_id: &str,
        idx: usize,
        path: &Path,
    ) {
        match action_id {
            "chip_preview" => {
                // Only formats the lightbox decodes; others (webp, gif, svg) go to the text/preview path.
                if crate::ui::is_lightbox_image(path) {
                    self.state
                        .open_lightbox(ui, &self.ids, vec![path.to_path_buf()], 0);
                } else {
                    self.state.open_artifact_preview(ui, &self.ids, path);
                }
            }
            "chip_copy_path" => {
                let s = path.display().to_string();
                self.copy_text_with_toast(ui, &s, format!("Copied path: {s}"));
            }
            "chip_reveal" => self.open_file_with_toast(ui, path),
            "chip_remove" => self.state.remove_attachment(ui, &mut self.ids, idx),
            _ => {}
        }
    }
}

/// A terminal running Claude Code's own sign-in: a fixed command, nothing from the conversation in it.
pub(super) fn open_login_terminal(claude: &str) -> Result<(), String> {
    let command = format!("& '{}' auth login", claude.replace('\'', "''"));
    let mut cmd = Command::new("powershell.exe");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
        cmd.creation_flags(CREATE_NEW_CONSOLE);
    }
    cmd.args(["-NoProfile", "-NoExit", "-Command", &command]);
    cmd.spawn().map(|_| ()).map_err(|e| format!("Failed to launch terminal: {e}"))
}

fn open_terminal_in_dir(dir: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        let mut wt = Command::new("wt.exe");
        wt.args(["-d"]).arg(dir);
        if wt.spawn().is_ok() {
            return Ok(());
        }
        let mut cmd = Command::new("powershell.exe");
        let escaped = dir.display().to_string().replace('\'', "''");
        cmd.args([
            "-NoExit",
            "-Command",
            &format!("Set-Location -LiteralPath '{escaped}'"),
        ]);
        cmd.spawn()
            .map_err(|e| format!("Failed to launch terminal: {e}"))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = dir;
        Err("Open in Terminal is only wired for Windows".into())
    }
}
