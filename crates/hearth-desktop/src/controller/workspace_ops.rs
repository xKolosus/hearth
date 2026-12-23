//! Orca / T3 Code workspace orchestration use cases for Hearth Desktop:
//! - Isolated Git worktree creation per task (`handle_new_worktree`)
//! - Cross-provider parallel prompt racing (`handle_race_both`)
//! - Persistent custom session renaming (`handle_save_session_title`)
//! - Per-repo quick session creation from the collapsible tree (`handle_quick_new_in_repo`)

use super::HearthApp;
use crate::diff_panel::DiffAction;
use crate::diff_view::DiffTarget;
use crate::platform_os::copy_to_clipboard;
use crate::ui::{format_prompt_with_attachments, ViewMode};
use hearth_core::git::{cleanup_worktree, create_worktree, WorktreeSlug, BRANCH_PREFIX};
use hearth_core::{hide_console_window, Provider, RunRequest, TrackedWorktree, WorktreeStatus};
use hyperpane::widgets::Ui;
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

    /// Creates an isolated Git worktree (`hearth/<slug>`) for the active repository and launches
    /// a session (or prepares the composer) inside it so parallel agents never collide.
    pub(crate) fn handle_new_worktree(&mut self, ui: &mut Ui) {
        let (repo, cwd_opt) = self.state.active_repo_for_new_session();
        let Some(repo_root) = cwd_opt else {
            self.state.toast = Some(format!(
                "Repository '{repo}' has no local folder to create a worktree from."
            ));
            self.state.refresh_banner(ui, &self.ids);
            return;
        };
        if !repo_root.ancestors().any(|up| up.join(".git").exists()) {
            self.state.toast = Some(format!("{repo} has no git, and a worktree is a second copy that git keeps."));
            self.state.refresh_banner(ui, &self.ids);
            return;
        }
        let prompt_raw = ui.field_text(self.ids.composer).trim().to_string();
        let slug_source = if !prompt_raw.is_empty() {
            prompt_raw.clone()
        } else {
            format!("task-{}", chrono::Utc::now().format("%H%M%S"))
        };
        let slug = WorktreeSlug::from_title(&slug_source)
            .or_else(|| WorktreeSlug::from_title(&format!("task-{}", chrono::Utc::now().format("%H%M%S"))))
            .expect("timestamp worktree slug");

        match create_worktree(&self.paths, &repo_root, &slug, None) {
            Ok(wt) => {
                let provider = self.state.active_composer_provider();
                if let Some(db) = self.db.as_ref() {
                    let _ = db.register_worktree(&TrackedWorktree {
                        path: wt.path.clone(),
                        repo_name: repo.clone(),
                        repo_root: repo_root.clone(),
                        branch: wt.branch.clone(),
                        slug: slug.as_str().to_string(),
                        session_id: None,
                        provider: Some(provider),
                        status: WorktreeStatus::Active,
                        created_at: chrono::Utc::now(),
                        cleaned_at: None,
                    });
                }
                if !prompt_raw.is_empty() {
                    let prompt =
                        format_prompt_with_attachments(&prompt_raw, &self.state.pending_attachments);
                    let (choice, skip_permissions) = self.run_settings(provider, None);
                    ui.set_field_text(self.ids.composer, "");
                    self.state.clear_attachments(ui, &mut self.ids);
                    self.state.toast = Some(format!(
                        "Created worktree {} — launching {}…",
                        wt.branch,
                        provider.cli_name()
                    ));
                    self.start_background_run(
                        ui,
                        RunRequest {
                            provider,
                            session_id: None,
                            repo,
                            cwd: Some(wt.path),
                            model: choice.model,
                            effort: choice.effort,
                            mode: choice.mode,
                            tag: Some("hearth-worktree".into()),
                            prompt,
                            skip_permissions,
                            handoff_from: None,
                        },
                    );
                } else {
                    self.state.toast = Some(format!(
                        "Created worktree {} at {}. Type a prompt to run inside it.",
                        wt.branch,
                        wt.path.display()
                    ));
                    self.state.refresh_banner(ui, &self.ids);
                    ui.focus(Some(self.ids.composer), false);
                }
            }
            Err(e) => {
                self.state.toast = Some(match e.contains("program not found") {
                    true => "A worktree needs git, and this PC does not have it.".to_string(),
                    false => format!("The worktree was not made: {e}"),
                });
                self.state.refresh_banner(ui, &self.ids);
            }
        }
    }

    /// Orca-style prompt racing: fans out the current composer prompt to BOTH Gemini (Antigravity)
    /// and Claude (Anthropic) simultaneously so you can watch both run and compare outputs/diffs.
    pub(crate) fn handle_race_both(&mut self, ui: &mut Ui) {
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
        let (repo, cwd) = self.state.active_repo_for_new_session();
        ui.set_field_text(self.ids.composer, "");
        self.state.clear_attachments(ui, &mut self.ids);

        for provider in [Provider::Google, Provider::Anthropic] {
            let (choice, skip_permissions) = self.run_settings(provider, None);
            self.start_background_run(
                ui,
                RunRequest {
                    provider,
                    session_id: None,
                    repo: repo.clone(),
                    cwd: cwd.clone(),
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
        self.state.composing_new_session = true;
        self.state.selected_session_id = None;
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
        let Some(branch) = sel.branch.as_deref().filter(|b| b.starts_with(BRANCH_PREFIX)) else {
            self.state.toast = Some("This session is not running in a Hearth worktree.".into());
            self.state.refresh_banner(ui, &self.ids);
            return;
        };
        let Some(slug_raw) = branch.strip_prefix(BRANCH_PREFIX) else {
            return;
        };
        let Some(slug) = WorktreeSlug::from_title(slug_raw) else {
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

        match cleanup_worktree(&repo_root, &slug, false, false) {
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
                            self.diff_panel.open(
                                ui,
                                DiffTarget {
                                    session_id: sid,
                                    checkout,
                                },
                            );
                        }
                    }
                    Ok(out) => {
                        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                        self.state.toast = Some(format!("Revert failed: {err}"));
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
