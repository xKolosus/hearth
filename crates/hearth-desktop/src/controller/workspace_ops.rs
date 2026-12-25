//! Orca / T3 Code workspace orchestration use cases for Hearth Desktop:
//! - A worktree of its own for a new session (`handle_new_worktree`, `place_for_new`)
//! - Cross-provider parallel prompt racing (`handle_race_both`)
//! - Persistent custom session renaming (`handle_save_session_title`)
//! - Per-repo quick session creation from the collapsible tree (`handle_quick_new_in_repo`)

use super::HearthApp;
use crate::diff_panel::DiffAction;
use crate::diff_view::DiffTarget;
use crate::platform_os::copy_to_clipboard;
use crate::ui::{format_prompt_with_attachments, ViewMode};
use hearth_core::git::{cleanup_branch, create_task_worktree};
use hearth_core::{hide_console_window, Provider, RunRequest, TrackedWorktree, WorktreeStatus};
use hyperpane::widgets::Ui;
use std::path::PathBuf;
use std::process::Command;

impl HearthApp {
    /// Persists a custom human title for the active session and refreshes header & sidebar immediately.
    pub(crate) fn handle_save_session_title(&mut self, ui: &mut Ui) {
        let Some(sid) = self.state.selected_session_id.clone() else {
            return;
        };
        let raw = ui.field_text(self.ids.aux_title_field).trim().to_string();
        if let Some(db) = self.db.as_ref() {
            if let Err(e) = db.set_session_title(&sid, &raw) {
                self.state.toast = Some(format!("Failed to rename session: {e}"));
                self.state.refresh_banner(ui, &self.ids);
                return;
            }
        }
        let custom = (!raw.is_empty()).then_some(raw.clone());
        if let Some(s) = self
            .state
            .snapshot
            .all_sessions
            .iter_mut()
            .find(|s| s.id == sid)
        {
            s.custom_title = custom.clone();
        }
        for repo in &mut self.state.snapshot.repos {
            for s in repo
                .google_sessions
                .iter_mut()
                .chain(repo.anthropic_sessions.iter_mut())
                .chain(repo.other_sessions.iter_mut())
            {
                if s.id == sid {
                    s.custom_title = custom.clone();
                }
            }
        }
        self.state.toast = Some(if raw.is_empty() {
            "Cleared custom session title.".into()
        } else {
            format!("Renamed session to \"{raw}\".")
        });
        self.state.refresh_inspector(ui, &mut self.ids);
        self.state.refresh_sidebar_threads(ui, &mut self.ids);
        self.state.refresh_banner(ui, &self.ids);
    }

    /// "Worktree": the new session gets one of its own, so agents never write in the same folder. Pressed again, it does
    /// not. On a conversation it opens a new session, and what is written there goes along.
    pub(crate) fn handle_new_worktree(&mut self, ui: &mut Ui) {
        // Beside a conversation of another PC the message box is out of sight: a new session's page comes first.
        if self.state.other_talk().is_some() {
            self.draft_session(ui);
        }
        let drafting = self.state.composing_new_session && self.state.selected_session().is_none();
        if !drafting {
            let text = ui.field_text(self.ids.composer).trim().to_string();
            let files = std::mem::take(&mut self.state.pending_attachments);
            ui.set_field_text(self.ids.composer, "");
            self.draft_session(ui);
            let waiting = ui.field_text(self.ids.composer).trim().to_string();
            let both: Vec<&str> = [text.as_str(), waiting.as_str()].into_iter().filter(|t| !t.is_empty()).collect();
            ui.set_field_text(self.ids.composer, &both.join("\n\n"));
            self.state.pending_attachments.extend(files);
            self.state.refresh_attachments_row(ui, &mut self.ids);
        }
        let (repo, _) = self.state.active_repo_for_new_session();
        // The message card says it, where the person looks: the line at the foot of the window went unseen.
        self.state.toast = None;
        self.state.worktree_refused = if self.state.needs_folder() {
            Some("Choose the folder first: a worktree is a second copy of it.".into())
        } else if !self.state.in_git() {
            Some(format!("{repo} has no git, and a worktree is a second copy that git keeps."))
        } else {
            self.state.own_worktree = !self.state.own_worktree;
            None
        };
        self.state.sync_draft_provider_ui(ui, &self.ids);
        self.state.refresh_banner(ui, &self.ids);
        ui.focus(Some(self.ids.composer), false);
        ui.damage_all();
    }

    /// Where a new session works: its project's folder, or a worktree made for it now. `None` when that could not be
    /// made: the status line says why, and nothing starts, least of all in the folder the others work in.
    pub(crate) fn place_for_new(&mut self, ui: &mut Ui, provider: Provider, task: &str) -> Option<(String, Option<PathBuf>)> {
        let (repo, dir) = self.state.active_repo_for_new_session();
        let Some(root) = dir.clone().filter(|_| self.state.in_own_worktree()) else { return Some((repo, dir)) };
        self.state.worktree_refused = None;
        match create_task_worktree(&self.config.copies_root(&self.paths), self.config.new_branch_prefix(), &root, task) {
            Ok((slug, made)) => {
                if let Some(db) = self.db.as_ref() {
                    let _ = db.register_worktree(&TrackedWorktree {
                        path: made.path.clone(),
                        repo_name: repo.clone(),
                        repo_root: root,
                        branch: made.branch,
                        slug: slug.as_str().to_string(),
                        session_id: None,
                        provider: Some(provider),
                        status: WorktreeStatus::Active,
                        created_at: chrono::Utc::now(),
                        cleaned_at: None,
                    });
                }
                Some((repo, Some(made.path)))
            }
            Err(e) => {
                let why = match e.contains("program not found") {
                    true => "Not sent: a worktree needs git, and this PC does not have it.".to_string(),
                    false => format!("Not sent: the worktree was not made. {e}"),
                };
                self.state.toast = Some(why.clone());
                self.state.worktree_refused = Some(why);
                self.state.refresh_banner(ui, &self.ids);
                self.state.refresh_elsewhere(ui, &self.ids);
                None
            }
        }
    }

    /// Orca-style prompt racing: fans out the current composer prompt to BOTH Gemini (Antigravity)
    /// and Claude (Anthropic) simultaneously so you can watch both run and compare outputs/diffs.
    pub(crate) fn handle_race_both(&mut self, ui: &mut Ui) {
        if self.state.other_talk().is_some() {
            return;
        }
        let raw_prompt = ui.field_text(self.ids.composer).trim().to_string();
        if raw_prompt.is_empty() && self.state.pending_attachments.is_empty() {
            self.state.toast =
                Some("Type a prompt first to race Gemini and Claude in parallel.".into());
            self.state.refresh_banner(ui, &self.ids);
            ui.focus(Some(self.ids.composer), false);
            return;
        }
        if self.state.needs_folder() {
            return self.choose_folder(ui, false);
        }
        let prompt = format_prompt_with_attachments(&raw_prompt, &self.state.pending_attachments);
        // Both places first: neither starts alone when the other's worktree could not be made.
        let mut places = Vec::new();
        for provider in [Provider::Google, Provider::Anthropic] {
            let Some((_, cwd)) = self.place_for_new(ui, provider, &raw_prompt) else { return };
            places.push((provider, cwd));
        }
        let (repo, _) = self.state.active_repo_for_new_session();
        ui.set_field_text(self.ids.composer, "");
        self.state.clear_attachments(ui, &mut self.ids);

        for (provider, cwd) in places {
            let (choice, skip_permissions) = self.run_settings(provider, None);
            self.start_background_run(
                ui,
                RunRequest {
                    provider,
                    session_id: None,
                    repo: repo.clone(),
                    cwd,
                    model: choice.model,
                    effort: choice.effort,
                    mode: choice.mode,
                    tag: Some("hearth-race".into()),
                    prompt: prompt.clone(),
                    skip_permissions,
                    handoff_from: None,
                },
            );
        }
        self.state.toast = Some(format!(
            "Racing Gemini and Claude in parallel on {repo}…"
        ));
        self.state.refresh_banner(ui, &self.ids);
    }

    /// Triggered by clicking `+` on any repo group in the collapsible sidebar tree:
    /// selects the repo, opens a fresh draft canvas in Workspace.
    pub(crate) fn handle_quick_new_in_repo(&mut self, ui: &mut Ui, repo_name: String) {
        self.state.open_new_page();
        self.state
            .set_repo_filter(ui, &mut self.ids, Some(repo_name.clone()));
        if self.state.view != ViewMode::Focus {
            self.state.switch_view(ui, &mut self.ids, ViewMode::Focus);
        }
        self.offer_what_is_set_up(ui);
        self.state.sync_draft_provider_ui(ui, &self.ids);
        self.state.refresh_inspector(ui, &mut self.ids);
        self.state.refresh_aux_pane(ui, &mut self.ids);
        self.run_picker.forget();
        self.sync_run_picker(ui);
        self.state.toast = Some(format!(
            "New session in {repo_name}. Write what it should do and press Enter."
        ));
        self.state.refresh_banner(ui, &self.ids);
        ui.focus(Some(self.ids.composer), false);
        ui.damage_all();
    }

    /// Safely cleans up the active session's `hearth/<slug>` git worktree (dirty-guarded)
    /// and marks it `Cleaned` in SQLite.
    pub(crate) fn handle_clean_worktree(&mut self, ui: &mut Ui) {
        let Some(sel) = self.state.selected_session().cloned() else {
            return;
        };
        let Some(branch) = sel.branch.as_deref().filter(|b| self.config.is_own_branch(b)) else {
            self.state.toast = Some("This session is not running in a Hearth worktree.".into());
            self.state.refresh_banner(ui, &self.ids);
            return;
        };
        let Some(repo_root) = self
            .state
            .snapshot
            .repos
            .iter()
            .find(|r| r.name == sel.repo)
            .and_then(|r| r.path.clone())
        else {
            self.state.toast = Some(format!(
                "Cannot locate main repository folder for '{}' to clean worktree.",
                sel.repo
            ));
            self.state.refresh_banner(ui, &self.ids);
            return;
        };

        match cleanup_branch(&repo_root, branch, false, false) {
            Ok(gone) => {
                if let Some(db) = self.db.as_ref() {
                    let _ = db.mark_worktree_status(&gone.path, WorktreeStatus::Cleaned);
                }
                self.state.toast = Some(format!(
                    "Cleaned worktree {} (branch {} preserved).",
                    gone.path.display(),
                    gone.branch
                ));
                self.spawn_snapshot_refresh();
            }
            Err(e) => {
                self.state.toast = Some(format!("Worktree cleanup blocked: {e}"));
            }
        }
        self.state.refresh_banner(ui, &self.ids);
    }

    /// Navigates from a child subagent session back to its parent session.
    pub(crate) fn handle_back_to_parent(&mut self, ui: &mut Ui) {
        let parent_id = self
            .state
            .selected_session()
            .and_then(|s| s.parent_session_id.clone());
        if let Some(pid) = parent_id {
            self.state.select_session(ui, &mut self.ids, pid);
        }
    }

    /// Executes retroactive actions returned by the syntax-colored Diff Panel.
    pub(crate) fn handle_diff_action(&mut self, ui: &mut Ui, action: DiffAction) {
        match action {
            DiffAction::SaveFilesWidth(w) => self.save_diff_files_width(ui, w),
            DiffAction::SendReview { prompt } => {
                ui.set_field_text(self.ids.composer, &prompt);
                if self.state.selected_session_id.is_some() {
                    self.handle_send_selected(ui);
                } else {
                    self.state.toast = Some("Review attached to composer.".into());
                    self.state.refresh_banner(ui, &self.ids);
                    ui.focus(Some(self.ids.composer), false);
                }
            }
            DiffAction::CopyPath(path) => {
                let s = path.display().to_string();
                match copy_to_clipboard(&s) {
                    Ok(()) => self.state.toast = Some(format!("Copied path: {s}")),
                    Err(e) => self.state.toast = Some(format!("Copy failed: {e}")),
                }
                self.state.refresh_banner(ui, &self.ids);
            }
            DiffAction::RevertFile { checkout, file } => {
                let mut cmd = Command::new("git");
                cmd.arg("-C")
                    .arg(&checkout)
                    .args(["checkout", "--"])
                    .arg(&file);
                hide_console_window(&mut cmd);
                match cmd.output() {
                    Ok(out) if out.status.success() => {
                        self.state.toast = Some(format!("Reverted {}.", file.display()));
                        if let Some(sid) = self.state.selected_session_id.clone() {
                            let begun = self.state.selected_session().and_then(|s| s.started_at);
                            self.diff_panel.open(
                                ui,
                                DiffTarget {
                                    session_id: sid,
                                    checkout,
                                    begun,
                                },
                            );
                        }
                    }
                    Ok(out) => {
                        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                        self.state.toast = Some(match err.contains("did not match any file") {
                            true => format!("{} is new, so there is nothing to go back to. Delete it if you do not want it.", file.display()),
                            false => format!("Revert failed: {err}"),
                        });
                    }
                    Err(e) => {
                        self.state.toast = Some(format!("Revert failed: {e}"));
                    }
                }
                self.state.refresh_banner(ui, &self.ids);
            }
        }
    }
}
