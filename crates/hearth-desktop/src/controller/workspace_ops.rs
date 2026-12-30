//! Orca / T3 Code workspace orchestration use cases for Hearth Desktop:
//! - A worktree of its own for a new session (`handle_new_worktree`, `make_places`)
//! - Cross-provider parallel prompt racing (`handle_race_both`)
//! - Persistent custom session renaming (`handle_save_session_title`)
//! - Per-repo quick session creation from the collapsible tree (`handle_quick_new_in_repo`)

use super::HearthApp;
use crate::diff_panel::DiffAction;
use crate::diff_view::DiffTarget;
use crate::files_tab::FilesAction;
use crate::platform_os::copy_to_clipboard;
use crate::ui::{format_prompt_with_attachments, Draft, ViewMode};
use crate::worktrees_panel::{format_ask_mention, format_clean_done, BrowseCheckout, WorktreesAction};
use hearth_core::artifact_scan::normalize_path_key;
use hearth_core::git::{cleanup_branch, create_task_worktree, top_of, SessionWorktree, WorktreeSlug};
use hearth_core::path_key::{canonical_path, lexical_normalize, path_parts};
use hearth_core::{Provider, RunRequest, SessionRecord, TrackedWorktree, WorktreeStatus};
use hyperpane::widgets::Ui;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;

/// New sessions that wait for their worktrees. Git takes seconds to copy a big project, so it does that on a thread of
/// its own, and the window goes on.
pub(crate) struct Making {
    /// One answer for each session; the first that failed is the last.
    rx: mpsc::Receiver<Vec<Result<(WorktreeSlug, SessionWorktree), String>>>,
    requests: Vec<RunRequest>,
    root: PathBuf,
    /// What was in the message box. It stays there until the worktrees are made.
    sent: Draft,
}

/// `file` of `checkout` as a session at work in `folder` finds it: from that folder when it lies inside, else its full path.
fn named_from(folder: Option<&Path>, checkout: &Path, file: &str) -> String {
    let full = lexical_normalize(&checkout.join(file));
    let above = folder.map(|f| path_parts(&lexical_normalize(f))).filter(|f| path_parts(&full).starts_with(f));
    let named: PathBuf = full.components().skip(above.map_or(0, |f| f.len())).collect();
    named.to_string_lossy().replace('\\', "/")
}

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

    /// The project's folder, when the new session gets a worktree made from it.
    pub(crate) fn wants_worktree_of(&self) -> Option<PathBuf> {
        self.state.active_repo_for_new_session().1.filter(|_| self.state.in_own_worktree())
    }

    /// True, and says so, while the worktree for the last message is still being made: the next one waits.
    pub(crate) fn is_making(&mut self, ui: &mut Ui) -> bool {
        if self.making.is_some() {
            self.state.toast = Some("The worktree is still being made. Your message goes when it is there.".into());
            self.state.refresh_banner(ui, &self.ids);
        }
        self.making.is_some()
    }

    /// Makes a worktree of `root` for each of `requests`; [`Self::drain_making`] starts them. When one can not be made the
    /// status line says why, and nothing starts, least of all in the folder the others work in.
    pub(crate) fn make_places(&mut self, ui: &mut Ui, requests: Vec<RunRequest>, root: PathBuf) {
        let sent = Draft { text: ui.field_text(self.ids.composer).trim().to_string(), files: self.state.pending_attachments.clone() };
        let (copies, prefix) = (self.config.copies_root(&self.paths), self.config.new_branch_prefix().to_string());
        let (from, task, many) = (root.clone(), sent.text.clone(), requests.len());
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let mut made = Vec::new();
            while made.len() < many && made.last().is_none_or(Result::is_ok) {
                made.push(create_task_worktree(&copies, &prefix, &from, &task));
            }
            let _ = tx.send(made);
        });
        self.making = Some(Making { rx, requests, root, sent });
        self.state.worktree_refused = None;
        self.state.worktree_making = true;
        self.state.toast = Some("Making the worktree\u{2026}".into());
        self.state.refresh_banner(ui, &self.ids);
        self.state.refresh_elsewhere(ui, &self.ids);
    }

    /// The sessions whose worktrees are there now, and whether their page is still open with nothing new on it; none of
    /// them when one failed. `None` while they are being made.
    pub(crate) fn made_sessions(&mut self, ui: &mut Ui) -> Option<(Vec<RunRequest>, bool)> {
        let answers = match self.making.as_ref()?.rx.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => vec![Err("It ended without an answer.".to_string())],
            Ok(answers) => answers,
        };
        let Making { requests, root, sent, .. } = self.making.take()?;
        self.state.worktree_making = false;
        self.state.toast = None;
        let (mut ready, mut failed) = (Vec::new(), None);
        for (request, answer) in requests.into_iter().zip(answers) {
            match answer {
                Ok((slug, made)) => {
                    if let Some(db) = self.db.as_ref() {
                        let _ = db.register_worktree(&TrackedWorktree {
                            path: made.path.clone(),
                            repo_name: request.repo.clone(),
                            repo_root: root.clone(),
                            branch: made.branch,
                            slug: slug.as_str().to_string(),
                            session_id: None,
                            provider: Some(request.provider),
                            status: WorktreeStatus::Active,
                            created_at: chrono::Utc::now(),
                            cleaned_at: None,
                        });
                    }
                    ready.push(RunRequest { cwd: Some(made.path), ..request });
                }
                Err(e) => failed = Some(e),
            }
        }
        let here = match failed {
            Some(e) => {
                ready.clear();
                let why = match e.contains("program not found") {
                    true => "Not sent: a worktree needs git, and this PC does not have it.".to_string(),
                    false => format!("Not sent: the worktree was not made. {e}"),
                };
                self.state.toast = Some(why.clone());
                self.state.worktree_refused = Some(why);
                false
            }
            None => {
                let here = self.state.sent_from_new_page(ui, &mut self.ids, &sent);
                if here {
                    // Its own page, whatever session was open. The worktree was for this one.
                    self.state.open_new_page();
                }
                here
            }
        };
        self.state.refresh_banner(ui, &self.ids);
        self.state.refresh_elsewhere(ui, &self.ids);
        Some((ready, here))
    }

    /// Starts the new sessions whose worktrees are ready. One whose page was left does not take the page that is open.
    pub(crate) fn drain_making(&mut self, ui: &mut Ui) {
        let Some((ready, here)) = self.made_sessions(ui) else { return };
        let racing = ready.len() > 1;
        let repo = ready.first().map(|r| r.repo.clone()).unwrap_or_default();
        for request in ready {
            self.start_run(ui, request, !here);
        }
        if racing {
            self.say_racing(ui, &repo);
        }
    }

    fn say_racing(&mut self, ui: &mut Ui, repo: &str) {
        self.state.toast = Some(format!("Racing Gemini and Claude in parallel on {repo}\u{2026}"));
        self.state.refresh_banner(ui, &self.ids);
    }

    /// Orca-style prompt racing: fans out the current composer prompt to BOTH Gemini (Antigravity)
    /// and Claude (Anthropic) simultaneously so you can watch both run and compare outputs/diffs.
    pub(crate) fn handle_race_both(&mut self, ui: &mut Ui) {
        if self.state.other_talk().is_some() || self.is_making(ui) {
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
        let (repo, cwd) = self.state.active_repo_for_new_session();
        let requests = [Provider::Google, Provider::Anthropic].map(|provider| {
            let (choice, skip_permissions) = self.run_settings(provider, None);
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
            }
        });
        // Both places first: neither starts alone when the other's worktree could not be made.
        if let Some(root) = self.wants_worktree_of() {
            return self.make_places(ui, requests.into(), root);
        }
        ui.set_field_text(self.ids.composer, "");
        self.state.clear_attachments(ui, &mut self.ids);
        for request in requests {
            self.start_background_run(ui, request);
        }
        self.say_racing(ui, &repo);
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

    /// Safely cleans up the active session's `hearth/<slug>` git worktree (dirty-guarded) off the UI thread
    /// and marks it `Cleaned` in SQLite when finished.
    pub(crate) fn handle_clean_worktree(&mut self, ui: &mut Ui) {
        if self.worktree_clean_rx.is_some() {
            self.state.toast = Some("Worktree cleanup is already running\u{2026}".into());
            self.state.refresh_banner(ui, &self.ids);
            return;
        }
        let Some(sel) = self.state.selected_session().cloned() else {
            return;
        };
        let Some(branch) = sel.branch.as_deref().filter(|b| self.config.is_own_branch(b)).map(str::to_string) else {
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

        let (tx, rx) = mpsc::channel();
        let branch_for_job = branch.clone();
        let paths = self.base_paths.clone();
        thread::spawn(move || {
            crate::worktree_jobs::free_worktree(&paths, &repo_root, &branch_for_job);
            let res = cleanup_branch(&repo_root, &branch_for_job, false, false);
            let _ = tx.send((branch_for_job, res));
        });
        self.worktree_clean_rx = Some(rx);
        self.state.toast = Some(format!("Cleaning worktree {branch}\u{2026}"));
        self.state.refresh_banner(ui, &self.ids);
    }

    /// Takes in the result of a background `handle_clean_worktree` job, if finished.
    pub(crate) fn drain_worktree_clean(&mut self, ui: &mut Ui) {
        let Some(rx) = &self.worktree_clean_rx else {
            return;
        };
        match rx.try_recv() {
            Ok((branch, Ok(gone))) => {
                self.worktree_clean_rx = None;
                if let Some(db) = self.db.as_ref() {
                    let _ = db.mark_worktree_status(&gone.path, WorktreeStatus::Cleaned);
                }
                self.state.toast = Some(format_clean_done(&branch, false, false));
                self.spawn_snapshot_refresh();
                self.state.refresh_banner(ui, &self.ids);
            }
            Ok((_, Err(e))) => {
                self.worktree_clean_rx = None;
                self.state.toast = Some(format!("Worktree cleanup blocked: {e}"));
                self.state.refresh_banner(ui, &self.ids);
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                self.worktree_clean_rx = None;
                self.state.toast = Some("Worktree cleanup ended without an answer.".into());
                self.state.refresh_banner(ui, &self.ids);
            }
        }
    }

    fn tracked_worktrees_for(&self, repo_root: &Path) -> Vec<TrackedWorktree> {
        let Some(db) = self.db.as_ref() else {
            return Vec::new();
        };
        let target = normalize_path_key(repo_root);
        db.list_tracked_worktrees(true)
            .unwrap_or_default()
            .into_iter()
            .filter(|w| normalize_path_key(&w.repo_root) == target)
            .collect()
    }

    fn session_refs(&self) -> Vec<crate::worktree_jobs::SessionRef> {
        self.state.snapshot.all_sessions.iter().map(crate::worktree_jobs::SessionRef::from_record).collect()
    }

    fn worktree_land_store(&self) -> PathBuf {
        self.state
            .turns
            .store()
            .unwrap_or_else(|| self.paths.hearth_state_dir.join("turns").join("worktree-land"))
    }

    /// Opens the per-project Worktrees sheet and loads health off the UI thread.
    pub(crate) fn handle_open_worktrees(&mut self, ui: &mut Ui, repo_name: String, repo_root: PathBuf) {
        self.close_all_pickers(ui);
        self.context_menus.close(ui);
        let tracked = self.tracked_worktrees_for(&repo_root);
        let sessions = self.session_refs();
        self.worktrees_panel.open(ui, repo_name, repo_root, tracked, sessions);
    }

    /// Opens the Project sheet on the files of `folder`'s checkout, with `file` chosen. A worktree opens under the project
    /// it belongs to.
    pub(crate) fn open_files_sheet(&mut self, ui: &mut Ui, folder: &Path, session: Option<&SessionRecord>, file: Option<String>) {
        // Names are compared first: where a path really leads asks the disk, for every project there is.
        let key = normalize_path_key;
        let real = |p: &Path| normalize_path_key(&canonical_path(p));
        let last = |p: &Path| p.file_name().unwrap_or(p.as_os_str()).to_string_lossy().into_owned();
        let checkout = top_of(folder);
        let main = hearth_core::repo::main_folder(&checkout).unwrap_or_else(|| checkout.clone());
        let (here, main_key) = (key(&checkout), key(&main));
        let repos = &self.state.snapshot.repos;
        let known = repos.iter().find(|r| r.path.as_deref().is_some_and(|p| key(p) == main_key)).or_else(|| {
            let main_real = real(&main);
            repos.iter().find(|r| r.path.as_deref().is_some_and(|p| real(p) == main_real))
        });
        let repo_name = known
            .map(|r| r.name.clone())
            .or_else(|| session.map(|s| s.repo.clone()).filter(|name| !name.is_empty()))
            .unwrap_or_else(|| last(&main));
        let repo_root = known.and_then(|r| r.path.clone()).unwrap_or_else(|| main.clone());
        let tracked = self.tracked_worktrees_for(&repo_root);
        let named = tracked.iter().find(|w| key(&w.path) == here);
        let browse = if here == main_key || (named.is_none() && real(&checkout) == real(&main)) {
            BrowseCheckout::main(repo_root.clone())
        } else {
            let own = named.or_else(|| {
                let here_real = real(&checkout);
                tracked.iter().find(|w| real(&w.path) == here_real)
            });
            BrowseCheckout {
                worktree_slug: Some(own.map_or_else(|| last(&checkout), |w| w.slug.clone())),
                branch: own.map(|w| w.branch.clone()).or_else(|| session.and_then(|s| s.branch.clone())),
                session_id: session.map(|s| s.id.clone()),
                started_at: session.and_then(|s| s.started_at),
                path: checkout,
            }
        };
        self.close_all_pickers(ui);
        self.context_menus.close(ui);
        let sessions = self.session_refs();
        self.worktrees_panel.open_files(ui, repo_name, repo_root, tracked, sessions, browse, file);
    }

    /// "All files" in the changes: they take the tab's place when the changes stand there with room beside the
    /// conversation, else the Project sheet opens on them.
    fn show_all_files(&mut self, ui: &mut Ui) {
        let Some(target) = self.diff_panel.target().cloned() else { return };
        let top = |p: &Path| normalize_path_key(&top_of(p));
        // The changes can be of a turn that worked in another folder than the session's own.
        let own = self.state.selected_session().and_then(|s| self.folder_of(s)).is_some_and(|f| top(&f) == top(&target.checkout));
        let beside = self.diff_panel.beside_session().is_some_and(|id| self.state.selected_session_id.as_deref() == Some(id));
        if beside && own && self.state.page_fits_beside(ui, &self.ids) {
            self.state.show_files(ui, &self.ids, true);
            self.follow_changes(ui);
            // The button that was pressed is out of sight: the keyboard goes to the way back.
            ui.focus(self.files_tab.changed_files(), ui.focus_visible);
            return;
        }
        // The file whose changes were read stays chosen, unless it was deleted: closing forgets it.
        let file = self.diff_panel.chosen_path().filter(|f| target.checkout.join(f).is_file());
        let file = file.map(|f| f.to_string_lossy().replace('\\', "/"));
        self.diff_panel.close(ui);
        let session = self.state.snapshot.find_session(&target.session_id).cloned();
        self.open_files_sheet(ui, &target.checkout, session.as_ref(), file);
    }

    /// Carries out what the Changes tab's files ask.
    pub(crate) fn handle_files_action(&mut self, ui: &mut Ui, action: FilesAction) {
        match action {
            FilesAction::ShowChanges => {
                self.state.show_files(ui, &self.ids, false);
                self.follow_changes(ui);
                ui.focus(self.diff_panel.all_files(), ui.focus_visible);
            }
            FilesAction::Ask { path } => {
                // The tab lists from the checkout's top; the session may be at work in a folder below it.
                let folder = self.state.selected_session().and_then(|s| self.folder_of(s));
                let path = match self.files_tab.shown() {
                    Some((checkout, _)) => named_from(folder.as_deref(), &checkout, &path),
                    None => path,
                };
                self.handle_worktrees_action(ui, WorktreesAction::AskAboutFile { path });
            }
            FilesAction::Larger => {
                let Some((checkout, file)) = self.files_tab.shown() else { return };
                let session = self.state.selected_session().cloned();
                self.open_files_sheet(ui, &checkout, session.as_ref(), file);
            }
        }
    }

    /// Polls the Worktrees sheet's background worker and runs any resulting follow-up action.
    pub(crate) fn poll_worktrees(&mut self, ui: &mut Ui) {
        if self.worktrees_panel.poll(ui) {
            if let Some(action) = self.worktrees_panel.take_action() {
                self.handle_worktrees_action(ui, action);
            }
        }
    }

    /// Carries out actions emitted by the per-project Worktrees sheet.
    pub(crate) fn handle_worktrees_action(&mut self, ui: &mut Ui, action: WorktreesAction) {
        match action {
            WorktreesAction::OpenChanges { repo_name, session_id, checkout, begun, file } => {
                let sid = session_id.unwrap_or_else(|| format!("project:{repo_name}"));
                self.diff_panel.open(ui, DiffTarget { session_id: sid, checkout, begun });
                if let Some(path) = file {
                    self.diff_panel.show_file(&path);
                }
            }
            WorktreesAction::SelectSession(sid) => {
                self.state.select_session(ui, &mut self.ids, sid);
            }
            WorktreesAction::NewWorktree { repo_name } => {
                self.handle_quick_new_in_repo(ui, repo_name);
                self.handle_new_worktree(ui);
            }
            WorktreesAction::Refresh { repo_root } => {
                let tracked = self.tracked_worktrees_for(&repo_root);
                let sessions = self.session_refs();
                self.worktrees_panel.refresh(ui, tracked, sessions);
            }
            WorktreesAction::PlanLand { worktree, branch } => {
                let store = self.worktree_land_store();
                self.worktrees_panel.start_plan_land(ui, worktree, branch, store);
            }
            WorktreesAction::ConfirmLand { worktree, branch, title } => {
                let store = self.worktree_land_store();
                self.worktrees_panel.start_land(ui, worktree, branch, title, store);
            }
            WorktreesAction::AfterClean { branch, requested_delete, result } => {
                match result {
                    Ok(gone) => {
                        if let Some(db) = self.db.as_ref() {
                            let _ = db.mark_worktree_status(&gone.worktree.path, WorktreeStatus::Cleaned);
                        }
                        self.state.toast = Some(format_clean_done(&branch, gone.branch_deleted, requested_delete));
                        self.spawn_snapshot_refresh();
                    }
                    Err(e) => {
                        self.state.toast = Some(format!("Worktree cleanup blocked: {e}"));
                    }
                }
                self.state.refresh_banner(ui, &self.ids);
                if let Some(repo_root) = self.worktrees_panel.repo_root() {
                    let tracked = self.tracked_worktrees_for(&repo_root);
                    let sessions = self.session_refs();
                    self.worktrees_panel.refresh(ui, tracked, sessions);
                }
            }
            WorktreesAction::AfterLand { branch, result } => {
                match result {
                    Ok(plan) => {
                        self.state.toast = Some(format!("Brought {branch} into {}.", plan.into));
                        self.spawn_snapshot_refresh();
                        if let Some(repo_root) = self.worktrees_panel.repo_root() {
                            let tracked = self.tracked_worktrees_for(&repo_root);
                            let sessions = self.session_refs();
                            self.worktrees_panel.refresh(ui, tracked, sessions);
                        }
                    }
                    Err(e) => {
                        self.state.toast = Some(format!("Could not bring in {branch}: {e}"));
                    }
                }
                self.state.refresh_banner(ui, &self.ids);
            }
            WorktreesAction::CopyPath(path) => {
                let s = path.display().to_string();
                match copy_to_clipboard(&s) {
                    Ok(()) => self.state.toast = Some(format!("Copied path: {s}")),
                    Err(e) => self.state.toast = Some(format!("Copy failed: {e}")),
                }
                self.state.refresh_banner(ui, &self.ids);
            }
            WorktreesAction::AskAboutFile { path } => {
                let current = ui.field_text(self.ids.composer).to_string();
                let next = format_ask_mention(&current, &path);
                ui.set_field_text(self.ids.composer, &next);
                self.state.toast = Some(format!("Added @{path} to composer."));
                self.state.refresh_banner(ui, &self.ids);
                ui.focus(Some(self.ids.composer), false);
                ui.damage_all();
            }
        }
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
            DiffAction::ShowFiles => self.show_all_files(ui),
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
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_named_from_the_sessions_folder_or_in_full() {
        let top = Path::new("D:/code/pear");
        let named = |folder: &str, file: &str| named_from(Some(Path::new(folder)), top, file);
        assert_eq!(named("D:/code/pear", "crates/foo/src/a.rs"), "crates/foo/src/a.rs");
        assert_eq!(named("D:/code/pear/crates/foo", "crates/foo/src/a.rs"), "src/a.rs");
        assert_eq!(named("D:/code/pear/crates/bar/../foo/", "crates/foo/src/a.rs"), "src/a.rs");
        assert_eq!(named("D:/code/pear/crates/foo", "README.md"), "D:/code/pear/README.md");
        assert_eq!(named("D:/code/pear/crates/foo", "crates/foo-two/a.rs"), "D:/code/pear/crates/foo-two/a.rs", "only whole names count");
        assert_eq!(named_from(None, top, "README.md"), "D:/code/pear/README.md");
        if cfg!(windows) {
            assert_eq!(named("d:\\Code\\Pear\\Crates\\foo", "crates/foo/src/a.rs"), "src/a.rs");
        }
    }
}
