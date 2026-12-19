//! Orca / T3 Code workspace orchestration use cases for Hearth Desktop:
//! - Isolated Git worktree creation per task (`handle_new_worktree`)
//! - Cross-provider parallel prompt racing (`handle_race_both`)
//! - Persistent custom session renaming (`handle_save_session_title`)
//! - Per-repo quick session creation from the collapsible tree (`handle_quick_new_in_repo`)

use super::HearthApp;
use crate::ui::{format_prompt_with_attachments, ViewMode};
use hearth_core::git::{create_worktree, WorktreeSlug};
use hearth_core::{Provider, RunRequest};
use hyperpane::widgets::Ui;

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
                if !prompt_raw.is_empty() {
                    let provider = self.state.active_composer_provider();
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
                self.state.toast = Some(format!("Worktree creation failed: {e}"));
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
    /// selects the repo, switches to Workspace, and focuses the composer for a fresh session.
    pub(crate) fn handle_quick_new_in_repo(&mut self, ui: &mut Ui, repo_name: String) {
        self.state.set_repo_filter(ui, &mut self.ids, Some(repo_name.clone()));
        if self.state.view != ViewMode::Focus {
            self.state.switch_view(ui, &mut self.ids, ViewMode::Focus);
        }
        self.state.toast = Some(format!(
            "Ready for a new session in {repo_name} — type a prompt and click + Gemini, + Claude, or Worktree."
        ));
        self.state.refresh_banner(ui, &self.ids);
        ui.focus(Some(self.ids.composer), false);
    }
}
