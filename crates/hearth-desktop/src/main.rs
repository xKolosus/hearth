#![cfg_attr(not(test), windows_subsystem = "windows")]

mod agy_models;
mod command_dispatch;
mod diff_jobs;
mod diff_key;
mod diff_panel;
mod diff_view;
mod format;
mod logos;
mod palette;
mod palette_key;
mod palette_view;
mod patch_lines;
mod picker;
mod pr_badge;
mod pr_jobs;
mod pr_schedule;
mod pr_watch;
mod run_choices;
mod run_menus;
mod run_picker;
mod runs;
mod serve_follow;
mod stop_key;
mod theme;
mod ui;

use crate::agy_models::AgyModelList;
use crate::command_dispatch::{confirm_prompt, Typed, TypedKeys};
use crate::diff_key::ACTION_SHOW_DIFF;
use crate::diff_panel::DiffPanel;
use crate::diff_view::DiffTarget;
use crate::format::is_safe_local_path;
use crate::palette::{CommandPalette, Outcome};
use crate::palette_key::ACTION_PALETTE;
use crate::pr_schedule::checkouts_to_watch;
use crate::pr_watch::PrWatch;
use crate::run_choices::{PickerTarget, RunChoices};
use crate::run_picker::RunPicker;
use crate::runs::{ActiveRun, Admission, Ended, Ending, RunKind, StopRequest};
use crate::serve_follow::ServeEvent;
use crate::stop_key::ACTION_STOP_RUN;
use crate::ui::{
    build_with_config, empty_snapshot, format_prompt_with_attachments, Ids, ProviderFilter,
    QueuedMessage, RelayUiState, ViewMode, ACTION_FOCUS_SEARCH, ACTION_HANDOFF, ACTION_REFRESH,
    ACTION_TOGGLE_AUX, ACTION_VIEW_CHARTS, ACTION_VIEW_CLAIMS, ACTION_VIEW_FLEET,
    ACTION_VIEW_FOCUS, ACTION_VIEW_GALLERY, ACTION_VIEW_SETTINGS,
};
use hearth_core::{
    build_handoff_prompt, build_snapshot, execute_run_with_control, fetch_agy_usage,
    launch_interactive_terminal, launch_provider_login, probe_diagnostics,
    register_hearth_mcp_in_agy, HearthConfig, HearthDb, HearthPaths, Ledger, Provider,
    ProviderHealth, QuotaBucket, RunChoice, RunControl, RunOutcome, RunRequest, SystemDiagnostics,
    WorkspaceSnapshot,
};
use hearth_core::keymap;
use hyperpane::platform::{self, App, Ctx, FrameStats, Options, TitleBar};
use hyperpane::widgets::{Key, Mods, Ui, UiEvent};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Instant;

const TIMER_TICK: usize = 100;
const TICK_MS: u32 = 1000;
const TIMER_THUMBS: usize = 101;
const THUMBS_TICK_MS: u32 = 50;

struct HearthApp {
    base_paths: HearthPaths,
    paths: HearthPaths,
    config: HearthConfig,
    ledger: Ledger,
    db: Option<HearthDb>,
    ids: Ids,
    state: RelayUiState,

    timers_started: bool,
    thumb_timer_active: bool,
    fast_tick_counter: u32,
    tick_counter: u32,
    fallback_poll_ticks: u32,
    serve_connected: bool,
    serve_rx: Receiver<ServeEvent>,
    handoff_armed_at: Option<Instant>,
    startup_quota_pending: bool,

    snapshot_tx: Sender<WorkspaceSnapshot>,
    snapshot_rx: Receiver<WorkspaceSnapshot>,
    snapshot_in_flight: bool,

    quota_tx: Sender<Result<Vec<QuotaBucket>, String>>,
    quota_rx: Receiver<Result<Vec<QuotaBucket>, String>>,
    quota_in_flight: bool,

    diag_tx: Sender<SystemDiagnostics>,
    diag_rx: Receiver<SystemDiagnostics>,
    diag_in_flight: bool,

    mcp_tx: Sender<Result<String, String>>,
    mcp_rx: Receiver<Result<String, String>>,
    mcp_in_flight: bool,

    picker_rx: Option<Receiver<Vec<std::path::PathBuf>>>,

    /// Model, effort and plan mode beside the composer, and where each send's choice comes from.
    run_picker: RunPicker,
    run_choices: RunChoices,
    agy_models: AgyModelList,
    /// What the selected session changed, over the window while open.
    diff_panel: DiffPanel,
    /// Ctrl+K: every keymap command the desktop can run, searchable.
    palette: CommandPalette,
    /// The keymap's plain keys, typed while no field has the keyboard.
    typed_keys: TypedKeys,
    /// The pull requests of the sessions on screen, read through `gh` in the background.
    pr_watch: PrWatch,
}

impl HearthApp {
    #[allow(clippy::too_many_arguments)]
    fn new(
        base_paths: HearthPaths,
        paths: HearthPaths,
        config: HearthConfig,
        db: Option<HearthDb>,
        ids: Ids,
        state: RelayUiState,
        serve_rx: Receiver<ServeEvent>,
        snapshot_tx: Sender<WorkspaceSnapshot>,
        snapshot_rx: Receiver<WorkspaceSnapshot>,
        quota_tx: Sender<Result<Vec<QuotaBucket>, String>>,
        quota_rx: Receiver<Result<Vec<QuotaBucket>, String>>,
        startup_quota_pending: bool,
        diag_tx: Sender<SystemDiagnostics>,
        diag_rx: Receiver<SystemDiagnostics>,
        mcp_tx: Sender<Result<String, String>>,
        mcp_rx: Receiver<Result<String, String>>,
    ) -> Self {
        let ledger = Ledger::new(paths.clone());
        let fallback_poll_ticks = config.poll_interval_secs.clamp(5, 60) as u32;
        let run_picker = RunPicker::new(ids.run_picker_slot, state.palette);
        let diff_panel = DiffPanel::new(state.palette);
        let palette = CommandPalette::new(state.palette);
        Self {
            base_paths,
            paths,
            config,
            ledger,
            db,
            ids,
            state,
            timers_started: false,
            thumb_timer_active: false,
            fast_tick_counter: 0,
            tick_counter: 0,
            fallback_poll_ticks,
            serve_connected: true,
            serve_rx,
            handoff_armed_at: None,
            startup_quota_pending,
            snapshot_tx,
            snapshot_rx,
            snapshot_in_flight: false,
            quota_tx,
            quota_rx,
            quota_in_flight: false,
            diag_tx,
            diag_rx,
            diag_in_flight: false,
            mcp_tx,
            mcp_rx,
            mcp_in_flight: false,
            picker_rx: None,
            run_picker,
            run_choices: RunChoices::default(),
            agy_models: AgyModelList::default(),
            diff_panel,
            palette,
            typed_keys: TypedKeys::default(),
            pr_watch: PrWatch::default(),
        }
    }

    /// Runs a keymap command with the handler the desktop already has for it. The palette, the typed keys and the
    /// shortcuts all come through here, so a key and its palette row always do the same thing. Commands that
    /// `command_dispatch::available` leaves out are never listed or typed, so they do nothing here.
    fn run_command(&mut self, ui: &mut Ui, command: keymap::Command) {
        use hearth_core::keymap::Command as C;
        match command {
            C::Palette => self.palette.open(ui),
            C::Compose => {
                if self.state.view != ViewMode::Focus {
                    self.state.switch_view(ui, &mut self.ids, ViewMode::Focus);
                }
                // Not "from the keyboard": that would select a draft, and the next letter would replace it.
                ui.focus(Some(self.ids.composer), false);
            }
            C::Search => ui.focus(Some(self.ids.search_input), true),
            C::Triage => {
                self.state.jump_to_most_urgent(ui, &mut self.ids);
            }
            C::ActiveOnly => {
                let next = !self.state.active_only;
                self.state.set_active_only(ui, &mut self.ids, next);
            }
            C::Focus => self.state.switch_view(ui, &mut self.ids, ViewMode::Focus),
            C::ToggleDossier => {
                if self.state.view != ViewMode::Focus {
                    self.state.switch_view(ui, &mut self.ids, ViewMode::Focus);
                }
                self.state.toggle_aux_pane(ui, &self.ids);
            }
            C::Refresh => {
                self.state.toast = None;
                self.spawn_snapshot_refresh();
                self.spawn_quota_refresh(ui);
                self.state.refresh_banner(ui, &self.ids);
            }
            C::Handoff => self.handle_handoff(ui),
            C::NextSession => {
                self.state.select_next_session(ui, &mut self.ids);
            }
            C::PrevSession => {
                self.state.select_prev_session(ui, &mut self.ids);
            }
            C::TargetReply => self.handle_send_selected(ui),
            C::TargetClaude => self.handle_new_session(ui, Provider::Anthropic),
            C::TargetAgy => self.handle_new_session(ui, Provider::Google),
            C::StopRun => self.handle_stop_run(ui),
            C::ShowDiff => self.open_diff_panel(ui),
            C::Help | C::Quit | C::NextRepo | C::PrevRepo | C::NewWorktree => {}
        }
    }

    /// Keeps the PR badges of the sessions on screen current. Takes in what `gh` answered, then asks about what
    /// is due; the git and `gh` work runs on PrWatch's thread, never here.
    fn watch_prs(&mut self, ui: &mut Ui) {
        let now = Instant::now();
        if self.pr_watch.poll(now) {
            self.state.pr_badges = self.pr_watch.badges();
            let selected = self.state.selected_session().and_then(|s| self.state.pr_badges.for_session(s));
            crate::pr_badge::show_header(ui, &self.ids.pr_header, selected, &self.state.palette);
            if self.state.view == ViewMode::Focus {
                // The sidebar's change check includes the badges, so it rebuilds only when one changed.
                self.state.refresh_sidebar_threads(ui, &mut self.ids);
            }
        }
        let wanted = self.pr_checkouts(ui);
        self.pr_watch.tick(&wanted, now);
    }

    /// The checkouts whose pull requests are worth asking about: the selected session's, and those of the
    /// sidebar rows that show on screen (the sidebar is there in Focus only).
    fn pr_checkouts(&self, ui: &Ui) -> Vec<PathBuf> {
        let in_focus = self.state.view == ViewMode::Focus;
        let on_screen = self
            .ids
            .thread_rows
            .iter()
            .filter(|(card, _, _)| in_focus && !ui.nodes[*card].vis.is_empty())
            .filter_map(|(_, _, sid)| self.state.snapshot.find_session(sid));
        checkouts_to_watch(self.state.selected_session().into_iter().chain(on_screen))
    }

    fn sync_thumb_timer(&mut self, ctx: &Ctx) {
        // The diff panel's git answer is polled on this quick timer only while one is awaited.
        let need = self.state.has_pending_async() || self.picker_rx.is_some() || self.diff_panel.is_waiting();
        if need && !self.thumb_timer_active {
            ctx.set_timer(TIMER_THUMBS, THUMBS_TICK_MS);
            self.thumb_timer_active = true;
        } else if !need && self.thumb_timer_active {
            ctx.kill_timer(TIMER_THUMBS);
            self.thumb_timer_active = false;
        }
    }

    fn spawn_diagnostics_probe(&mut self, ui: &mut Ui, cfg: HearthConfig, announce: bool) {
        if self.diag_in_flight {
            return;
        }
        self.diag_in_flight = true;
        if announce {
            self.state.toast = Some("Probing Google & Anthropic subscriptions…".into());
            self.state.refresh_banner(ui, &self.ids);
        }
        let paths = cfg.apply_to_paths(&self.base_paths);
        let tx = self.diag_tx.clone();
        thread::spawn(move || {
            let diag = probe_diagnostics(&cfg, &paths);
            let _ = tx.send(diag);
        });
    }

    fn spawn_mcp_registration(&mut self, ui: &mut Ui, cfg: HearthConfig) {
        if self.mcp_in_flight {
            self.state.toast = Some("MCP registration already in progress…".into());
            self.state.refresh_banner(ui, &self.ids);
            return;
        }
        self.mcp_in_flight = true;
        self.state.toast = Some("Registering hearth-mcp in Antigravity…".into());
        self.state.refresh_banner(ui, &self.ids);
        let tx = self.mcp_tx.clone();
        thread::spawn(move || {
            let res = register_hearth_mcp_in_agy(&cfg);
            let _ = tx.send(res);
        });
    }

    /// The model, effort and mode a send to `session_id` (`None`: a new session) runs with, and whether it may
    /// skip permission prompts.
    fn run_settings(&self, provider: Provider, session_id: Option<&str>) -> (RunChoice, bool) {
        let choice = self.run_choices.choice_for(
            self.db.as_ref(),
            &self.config,
            provider,
            session_id,
            self.run_picker.current(),
        );
        (choice, self.config.provider(provider).skip_permissions_headless)
    }

    /// Shows the selected session's choice in the run picker (or the next new session's), when that changed.
    fn sync_run_picker(&mut self, ui: &mut Ui) {
        let target = PickerTarget::for_composer(
            self.state.selected_session(),
            self.state.active_composer_provider(),
        );
        if target.provider() == Provider::Google {
            self.agy_models.request();
        }
        if self.run_picker.shows(&target) {
            return;
        }
        let choice = self.run_choices.shown_for(self.db.as_ref(), &self.config, &target);
        self.run_picker.show(ui, target, choice, &self.agy_models.models());
    }

    fn on_run_choice_edited(&mut self, ui: &mut Ui, choice: RunChoice) {
        let Some(target) = self.run_picker.target().cloned() else { return };
        if let Err(e) = self.run_choices.edited(self.db.as_ref(), &target, choice) {
            self.state.toast = Some(format!("Could not keep this session's model choice: {e}"));
            self.state.refresh_banner(ui, &self.ids);
        }
    }

    fn handle_save_settings(&mut self, ui: &mut Ui) {
        let new_cfg = self.state.read_settings_form(ui, &self.ids);
        match new_cfg.save(&self.base_paths) {
            Ok(saved_path) => {
                self.paths = new_cfg.apply_to_paths(&self.base_paths);
                self.ledger = Ledger::new(self.paths.clone());
                self.db = HearthDb::open(&self.paths).ok();
                self.fallback_poll_ticks = new_cfg.poll_interval_secs.clamp(5, 60) as u32;
                self.config = new_cfg.clone();
                self.state.config = new_cfg.clone();
                // Sessions without a saved choice follow the defaults, which may have changed.
                self.run_picker.forget();
                self.state.diagnostics.config_path = saved_path.clone();
                self.state.diagnostics.config_exists = true;
                self.state.toast = Some(format!("Saved settings to {}", saved_path.display()));
                self.state.refresh_settings_diagnostics(ui, &self.ids);
                self.state.refresh_banner(ui, &self.ids);
                self.spawn_snapshot_refresh();
                self.spawn_diagnostics_probe(ui, new_cfg, false);
            }
            Err(e) => {
                self.state.toast = Some(format!("Failed to save settings: {e}"));
                self.state.refresh_banner(ui, &self.ids);
            }
        }
    }

    fn handle_reset_settings(&mut self, ui: &mut Ui) {
        self.state.config = HearthConfig::default();
        self.state.populate_settings_form(ui, &self.ids);
        self.state.toast = Some("Reset form to defaults — click Save Settings to persist.".into());
        self.state.refresh_banner(ui, &self.ids);
        ui.damage_all();
    }

    fn spawn_snapshot_refresh(&mut self) {
        if self.snapshot_in_flight {
            return;
        }
        self.snapshot_in_flight = true;
        let paths = self.paths.clone();
        let tx = self.snapshot_tx.clone();
        thread::spawn(move || {
            let snap = build_snapshot(&paths);
            let _ = tx.send(snap);
        });
    }

    fn spawn_quota_refresh(&mut self, ui: &mut Ui) {
        if self.quota_in_flight {
            return;
        }
        self.quota_in_flight = true;
        self.state.toast = Some("Fetching live Google (agy) quota…".into());
        self.state.refresh_banner(ui, &self.ids);
        let paths = self.paths.clone();
        let tx = self.quota_tx.clone();
        thread::spawn(move || {
            let res = fetch_agy_usage();
            if let Ok(buckets) = &res {
                let ledger = Ledger::new(paths);
                let _ = ledger.write_cached_quota(buckets);
            }
            let _ = tx.send(res);
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn persist_enqueue(
        &mut self,
        ui: &mut Ui,
        provider: Provider,
        session_id: Option<String>,
        repo: String,
        cwd: Option<std::path::PathBuf>,
        prompt: String,
        attachments: Vec<std::path::PathBuf>,
    ) {
        if let Some(db) = &self.db {
            if let Ok(saved) = db.enqueue_message(
                provider,
                session_id.as_deref(),
                &repo,
                cwd.as_deref(),
                &prompt,
                &attachments,
            ) {
                self.state.enqueue_with_id(
                    ui,
                    &mut self.ids,
                    saved.id,
                    saved.provider,
                    saved.session_id,
                    saved.repo,
                    saved.cwd,
                    saved.prompt,
                    saved.attachments,
                    saved.created_at,
                );
                return;
            }
        }
        self.state.enqueue_message(
            ui,
            &mut self.ids,
            provider,
            session_id,
            repo,
            cwd,
            prompt,
            attachments,
        );
    }

    fn delete_persisted_queue_id(&self, qid: i64) {
        if let Some(db) = &self.db {
            let _ = db.delete_queued_message(qid);
        }
    }

    fn handle_copy_session_id(&mut self, ui: &mut Ui) {
        let Some(sel) = self.state.selected_session().cloned() else {
            return;
        };
        match copy_to_clipboard(&sel.id) {
            Ok(()) => {
                self.state.toast = Some(format!("Copied session ID: {}", sel.id));
            }
            Err(e) => {
                self.state.toast = Some(format!("Copy failed: {e}"));
            }
        }
        self.state.refresh_banner(ui, &self.ids);
    }

    fn handle_toggle_pin_session(&mut self, ui: &mut Ui) {
        let Some(sel) = self.state.selected_session().cloned() else {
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

    fn handle_toggle_archive_session(&mut self, ui: &mut Ui) {
        let Some(sel) = self.state.selected_session().cloned() else {
            return;
        };
        let next = !sel.archived;
        if let Some(db) = &self.db {
            let _ = db.set_session_archived(&sel.id, next);
        }
        self.state.toast = Some(if next {
            format!("Archived session {} — toggle Arch to view.", sel.short_id())
        } else {
            format!("Restored session {} from archive.", sel.short_id())
        });
        self.state
            .update_session_prefs_local(ui, &mut self.ids, &sel.id, None, Some(next), None);
    }

    fn handle_save_session_notes(&mut self, ui: &mut Ui) {
        let Some(sel) = self.state.selected_session().cloned() else {
            return;
        };
        let notes = ui.field_text(self.ids.aux_notes_field).trim().to_string();
        if let Some(db) = &self.db {
            let _ = db.set_session_notes(&sel.id, &notes);
        }
        self.state.toast = Some(if notes.is_empty() {
            format!("Cleared notes for {}.", sel.short_id())
        } else {
            format!(
                "Saved notes for {} (included in Handoffs).",
                sel.short_id()
            )
        });
        self.state
            .update_session_prefs_local(ui, &mut self.ids, &sel.id, None, None, Some(notes));
    }

    fn start_background_run(&mut self, ui: &mut Ui, req: RunRequest) {
        if self.state.runs.admit(req.session_id.as_deref()) == Admission::Queue {
            // Never reject or drop follow-ups: the session is running, so this waits behind it.
            let repo_label = req.repo.clone();
            self.persist_enqueue(
                ui,
                req.provider,
                req.session_id,
                req.repo,
                req.cwd,
                req.prompt,
                Vec::new(),
            );
            self.state.toast = Some(format!(
                "Session busy — queued message for {} ({}).",
                req.provider.short(),
                repo_label
            ));
            self.state.refresh_banner(ui, &self.ids);
            return;
        }
        self.state.toast = None;
        let control = RunControl::new();
        let (tx, rx) = mpsc::channel();
        let run = ActiveRun::with_model(
            req.provider,
            req.model.clone(),
            req.repo.clone(),
            req.session_id.clone(),
            control.clone(),
        );
        let key = self.state.runs.start(run, rx);
        // A new session's choice is saved once the CLI names the session (see drain_background).
        self.run_choices.hold_for_new_session(key, RunChoice::of_request(&req));
        if self.state.view != ViewMode::Focus {
            self.state.switch_view(ui, &mut self.ids, ViewMode::Focus);
        } else {
            self.refresh_run_views(ui);
        }

        let ledger = self.ledger.clone();
        thread::spawn(move || {
            let _ = execute_run_with_control(req, &ledger, Some(tx), &control);
        });
    }

    /// Redraws everything that shows which sessions are running: the status bar, the live strip and the
    /// sidebar's run badges.
    fn refresh_run_views(&mut self, ui: &mut Ui) {
        self.state.refresh_banner(ui, &self.ids);
        if self.state.view == ViewMode::Focus {
            self.state.refresh_live_strip(ui, &self.ids);
            self.state.refresh_sidebar_threads(ui, &mut self.ids);
        }
    }

    /// Stops the run shown for the selected session (the Stop button and the keymap's stop key).
    fn handle_stop_run(&mut self, ui: &mut Ui) {
        let message = match self.state.shown_run() {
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

    /// Opens the diff panel on the selected session's checkout (the header's Changes button and the keymap's diff
    /// key). The checkout is the session's folder, else its repository's.
    fn open_diff_panel(&mut self, ui: &mut Ui) {
        let Some(sel) = self.state.selected_session().cloned() else {
            self.state.toast = Some("Select a session to see what it changed.".into());
            self.state.refresh_banner(ui, &self.ids);
            return;
        };
        let repo_path = || self.state.snapshot.repos.iter().find(|r| r.name == sel.repo).and_then(|r| r.path.clone());
        let Some(checkout) = sel.cwd.clone().or_else(repo_path) else {
            self.state.toast = Some(format!("Session {} has no folder to read its changes from.", sel.short_id()));
            self.state.refresh_banner(ui, &self.ids);
            return;
        };
        self.diff_panel.open(ui, DiffTarget { session_id: sel.id.clone(), checkout });
    }

    /// What the app does when a run ends: say how, show a new session once it exists, and start the next
    /// queued send that may now run.
    fn on_run_ended(&mut self, ui: &mut Ui, ended: Ended) {
        self.run_choices.release(&ended.key);
        let session = ended.session_id().map(str::to_string);
        self.state.toast = Some(match &ended.ending {
            Ending::Finished { ledger, outcome } => {
                let detail = match outcome {
                    RunOutcome::Failed { exit_code } => {
                        format!(" (exit {})", exit_code.map_or("?".to_string(), |c| c.to_string()))
                    }
                    RunOutcome::Completed | RunOutcome::StoppedByUser => String::new(),
                };
                format!(
                    "{} {} ({}){detail} in {} · {} tok",
                    outcome.label(),
                    ledger.provider.cli_name(),
                    ledger.repo,
                    hearth_core::format_duration(ledger.duration_secs),
                    hearth_core::format_tokens(ledger.tokens.total())
                )
            }
            Ending::Failed(err) => format!("Run failed: {err}"),
        });
        // A reply leaves the selection alone (several sessions may be running); a new session is shown once
        // it exists, since nothing else would lead to it.
        if ended.run.kind == RunKind::NewSession {
            if let Some(sid) = &session {
                self.state.selected_session_id = Some(sid.clone());
            }
        }
        // The turn may have changed files: an open diff panel on this session reads them again, once.
        self.diff_panel.run_ended(ui, session.as_deref());
        let next = {
            let queue = self.state.message_queue.iter().map(|q| (q.id, q.session_id.as_deref()));
            self.state.runs.next_queued(queue, session.as_deref())
        };
        let Some(qid) = next else { return };
        if let Some(item) = self.state.take_queued_by_id(ui, &mut self.ids, qid) {
            self.delete_persisted_queue_id(item.id);
            self.dispatch_queued_item(ui, item);
        }
    }

    fn dispatch_queued_item(&mut self, ui: &mut Ui, item: QueuedMessage) {
        let full_prompt = format_prompt_with_attachments(&item.prompt, &item.attachments);
        let (choice, skip_permissions) = self.run_settings(item.provider, item.session_id.as_deref());
        self.start_background_run(
            ui,
            RunRequest {
                provider: item.provider,
                session_id: item.session_id,
                repo: item.repo,
                cwd: item.cwd,
                model: choice.model,
                effort: choice.effort,
                mode: choice.mode,
                tag: Some("hearth-queue".into()),
                prompt: full_prompt,
                skip_permissions,
                handoff_from: None,
            },
        );
    }

    fn handle_send_selected(&mut self, ui: &mut Ui) {
        let raw_prompt = ui.field_text(self.ids.composer).trim().to_string();
        let attachments = self.state.pending_attachments.clone();
        if raw_prompt.is_empty() && attachments.is_empty() {
            self.state.toast = Some("Type a prompt or attach a file first.".into());
            self.state.refresh_banner(ui, &self.ids);
            return;
        }
        let Some(sel) = self.state.selected_session().cloned() else {
            self.state.toast = Some("Select a session first, or use + Gemini / + Claude.".into());
            self.state.refresh_banner(ui, &self.ids);
            return;
        };
        ui.set_field_text(self.ids.composer, "");
        self.state.clear_attachments(ui, &mut self.ids);

        // Only this session's own run makes a send wait; other sessions' runs never do.
        if self.state.runs.admit(Some(&sel.id)) == Admission::Queue {
            let repo_label = sel.repo.clone();
            self.persist_enqueue(
                ui,
                sel.provider,
                Some(sel.id),
                sel.repo,
                sel.cwd,
                raw_prompt,
                attachments,
            );
            self.state.toast = Some(format!(
                "Queued follow-up for {} ({}) — edit or Send Now anytime.",
                sel.provider.short(),
                repo_label
            ));
            self.state.refresh_banner(ui, &self.ids);
            return;
        }

        let prompt = format_prompt_with_attachments(&raw_prompt, &attachments);
        let (choice, skip_permissions) = self.run_settings(sel.provider, Some(&sel.id));
        self.start_background_run(
            ui,
            RunRequest {
                provider: sel.provider,
                session_id: Some(sel.id),
                repo: sel.repo,
                cwd: sel.cwd,
                model: choice.model,
                effort: choice.effort,
                mode: choice.mode,
                tag: Some("hearth-desktop".into()),
                prompt,
                skip_permissions,
                handoff_from: None,
            },
        );
    }

    fn handle_queue_explicit(&mut self, ui: &mut Ui) {
        let raw_prompt = ui.field_text(self.ids.composer).trim().to_string();
        let attachments = self.state.pending_attachments.clone();
        if raw_prompt.is_empty() && attachments.is_empty() {
            self.state.toast = Some("Type a prompt or attach a file to queue.".into());
            self.state.refresh_banner(ui, &self.ids);
            return;
        }
        let (provider, session_id, repo, cwd) = if let Some(sel) = self.state.selected_session() {
            (sel.provider, Some(sel.id.clone()), sel.repo.clone(), sel.cwd.clone())
        } else {
            let (r, c) = self.state.active_repo_for_new_session();
            (Provider::Google, None, r, c)
        };
        ui.set_field_text(self.ids.composer, "");
        self.state.clear_attachments(ui, &mut self.ids);
        let repo_label = repo.clone();
        self.persist_enqueue(
            ui,
            provider,
            session_id,
            repo,
            cwd,
            raw_prompt,
            attachments,
        );
        self.state.toast = Some(format!("Added to queue for {} ({repo_label}).", provider.short()));
        self.state.refresh_banner(ui, &self.ids);
    }

    fn handle_queue_send_now(&mut self, ui: &mut Ui, qid: i64) {
        let session_busy = self
            .state
            .message_queue
            .iter()
            .find(|q| q.id == qid)
            .is_some_and(|q| self.state.runs.admit(q.session_id.as_deref()) == Admission::Queue);
        if session_busy {
            // Its session is running: move it to the front so it runs as soon as that session is free.
            if let Some(pos) = self.state.message_queue.iter().position(|q| q.id == qid) {
                if let Some(item) = self.state.message_queue.remove(pos) {
                    self.state.message_queue.push_front(item);
                    self.state.refresh_queue_tray(ui, &mut self.ids);
                    self.state.toast = Some("Moved to front of queue — will dispatch next.".into());
                    self.state.refresh_banner(ui, &self.ids);
                    ui.damage_all();
                }
            }
            return;
        }
        if let Some(item) = self.state.take_queued_by_id(ui, &mut self.ids, qid) {
            self.delete_persisted_queue_id(item.id);
            self.dispatch_queued_item(ui, item);
        }
    }

    fn handle_toggle_perm_mode(&mut self, ui: &mut Ui) {
        let prov = self.state.active_composer_provider();
        let next = !self.config.provider(prov).skip_permissions_headless;
        match prov {
            Provider::Google => {
                self.config.google.skip_permissions_headless = next;
                self.state.config.google.skip_permissions_headless = next;
            }
            Provider::Anthropic => {
                self.config.anthropic.skip_permissions_headless = next;
                self.state.config.anthropic.skip_permissions_headless = next;
            }
        }
        let _ = self.config.save(&self.base_paths);
        self.state.populate_settings_form(ui, &self.ids);
        self.state.sync_perm_mode_button(ui, &self.ids);
        self.state.toast = Some(format!(
            "{} permissions: {}",
            prov.short(),
            if next { "Auto-approve enabled" } else { "Ask before risky actions" }
        ));
        self.state.refresh_banner(ui, &self.ids);
        ui.damage_all();
    }

    fn handle_permission_reply(&mut self, ui: &mut Ui, approved: bool) {
        let Some(sel) = self.state.selected_session().cloned() else {
            return;
        };
        let prompt = if approved {
            "Approved — proceed with the requested action.".to_string()
        } else {
            "Denied — do not perform that action; suggest a safer alternative.".to_string()
        };
        // S2: Approve never silently turns on --dangerously-skip-permissions for the whole turn;
        // it honours the session's own RunMode (Plan never skips) and explicit Perm setting.
        let (choice, skip_permissions) = self.run_settings(sel.provider, Some(&sel.id));
        self.start_background_run(
            ui,
            RunRequest {
                provider: sel.provider,
                session_id: Some(sel.id),
                repo: sel.repo,
                cwd: sel.cwd,
                model: choice.model,
                effort: choice.effort,
                mode: choice.mode,
                tag: Some("hearth-permission".into()),
                prompt,
                skip_permissions,
                handoff_from: None,
            },
        );
    }

    fn handle_submit_questions(&mut self, ui: &mut Ui) {
        let extra = ui.field_text(self.ids.composer).trim().to_string();
        let Some(answer) = self.state.build_question_answer_prompt(&extra) else {
            self.state.toast = Some("Select at least one option (or type a note) first.".into());
            self.state.refresh_banner(ui, &self.ids);
            return;
        };
        let Some(sel) = self.state.selected_session().cloned() else {
            return;
        };
        ui.set_field_text(self.ids.composer, "");
        self.state.question_selections.clear();
        let (choice, skip_permissions) = self.run_settings(sel.provider, Some(&sel.id));
        self.start_background_run(
            ui,
            RunRequest {
                provider: sel.provider,
                session_id: Some(sel.id),
                repo: sel.repo,
                cwd: sel.cwd,
                model: choice.model,
                effort: choice.effort,
                mode: choice.mode,
                tag: Some("hearth-answer".into()),
                prompt: answer,
                skip_permissions,
                handoff_from: None,
            },
        );
    }

    fn spawn_file_picker(&mut self, ui: &mut Ui) {
        if self.picker_rx.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.picker_rx = Some(rx);
        self.state.toast = Some("Opening file picker…".into());
        self.state.refresh_banner(ui, &self.ids);
        thread::spawn(move || {
            let paths = picker::pick_files_multi();
            let _ = tx.send(paths);
        });
    }

    fn drain_picker(&mut self, ui: &mut Ui) {
        let mut received = None;
        if let Some(rx) = &self.picker_rx {
            if let Ok(paths) = rx.try_recv() {
                received = Some(paths);
            }
        }
        if let Some(paths) = received {
            self.picker_rx = None;
            if !paths.is_empty() {
                let n = paths.len();
                self.state.add_attachments(ui, &mut self.ids, paths);
                self.state.toast = Some(format!(
                    "Attached {n} file{} to prompt.",
                    if n == 1 { "" } else { "s" }
                ));
            } else {
                self.state.toast = None;
            }
            self.state.refresh_banner(ui, &self.ids);
        }
    }

    fn handle_handoff(&mut self, ui: &mut Ui) {
        let Some(sel) = self.state.selected_session().cloned() else {
            self.state.toast = Some("Select a session to hand off to the other provider.".into());
            self.state.refresh_banner(ui, &self.ids);
            return;
        };
        let instruction = ui.field_text(self.ids.composer).trim().to_string();
        // U7: require confirmation (second press/click within 6s) when composer is empty so a
        // stray Ctrl+H or button click never launches an unprompted paid turn on the other provider.
        if instruction.is_empty() {
            let confirmed = self
                .handoff_armed_at
                .take()
                .is_some_and(|t| t.elapsed() <= std::time::Duration::from_secs(6));
            if !confirmed {
                self.handoff_armed_at = Some(Instant::now());
                self.state.toast = Some(format!(
                    "Hand off {} to {}? Click Handoff / press Ctrl+H again within 6s to confirm, or type an instruction.",
                    sel.short_id(),
                    sel.provider.other().short()
                ));
                self.state.refresh_banner(ui, &self.ids);
                return;
            }
        } else {
            self.handoff_armed_at = None;
        }
        let note = if instruction.is_empty() {
            "Continue from the source session's latest output in this repository."
        } else {
            &instruction
        };
        let prompt = build_handoff_prompt(&sel, note);
        let target_provider = sel.provider.other();
        let handoff_from = format!("{}:{}", sel.provider.cli_name(), sel.short_id());
        let (choice, skip_permissions) = self.run_settings(target_provider, None);
        ui.set_field_text(self.ids.composer, "");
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

    fn handle_new_session(&mut self, ui: &mut Ui, provider: Provider) {
        let raw_prompt = ui.field_text(self.ids.composer).trim().to_string();
        let attachments = self.state.pending_attachments.clone();
        if raw_prompt.is_empty() && attachments.is_empty() {
            self.state.toast = Some(format!(
                "Type an opening prompt to start a new {} session.",
                provider.label()
            ));
            self.state.refresh_banner(ui, &self.ids);
            ui.focus(Some(self.ids.composer), true);
            return;
        }
        let prompt = format_prompt_with_attachments(&raw_prompt, &attachments);
        let (repo, cwd) = self.state.active_repo_for_new_session();
        let (choice, skip_permissions) = self.run_settings(provider, None);
        ui.set_field_text(self.ids.composer, "");
        self.state.clear_attachments(ui, &mut self.ids);
        self.start_background_run(
            ui,
            RunRequest {
                provider,
                session_id: None,
                repo,
                cwd,
                model: choice.model,
                effort: choice.effort,
                mode: choice.mode,
                tag: Some("hearth-new".into()),
                prompt,
                skip_permissions,
                handoff_from: None,
            },
        );
    }

    fn handle_open_terminal(&mut self, ui: &mut Ui) {
        let Some(sel) = self.state.selected_session().cloned() else {
            self.state.toast = Some("Select a session to open in a terminal.".into());
            self.state.refresh_banner(ui, &self.ids);
            return;
        };
        match launch_interactive_terminal(&sel) {
            Ok(()) => {
                self.state.toast = Some(format!(
                    "Opened {} session {} in terminal.",
                    sel.provider.cli_name(),
                    sel.short_id()
                ));
            }
            Err(e) => {
                self.state.toast = Some(format!("Terminal error: {e}"));
            }
        }
        self.state.refresh_banner(ui, &self.ids);
    }

    fn handle_add_claim(&mut self, ui: &mut Ui) {
        let repo = ui.field_text(self.ids.claim_repo_field).trim().to_string();
        let area = ui.field_text(self.ids.claim_area_field).trim().to_string();
        let purpose = ui.field_text(self.ids.claim_purpose_field).trim().to_string();
        if repo.is_empty() || area.is_empty() {
            ui.set_invalid(self.ids.claim_repo_field, repo.is_empty());
            ui.set_invalid(self.ids.claim_area_field, area.is_empty());
            self.state.toast = Some("Enter both Repo and Area to add a claim.".into());
            self.state.refresh_banner(ui, &self.ids);
            return;
        }
        ui.set_invalid(self.ids.claim_repo_field, false);
        ui.set_invalid(self.ids.claim_area_field, false);
        let provider = if ui.choice_selected(self.ids.claim_provider_choice) == 0 {
            Provider::Google
        } else {
            Provider::Anthropic
        };
        let sid = self.state.selected_session_id.clone();
        match self.ledger.add_claim(&repo, &area, provider, sid, &purpose) {
            Ok((claim, overlaps)) => {
                ui.set_field_text(self.ids.claim_area_field, "");
                ui.set_field_text(self.ids.claim_purpose_field, "");
                self.state.toast = if overlaps.is_empty() {
                    Some(format!("Added claim {} on {}/{}.", claim.id, claim.repo, claim.area))
                } else {
                    Some(format!(
                        "Added claim {} — WARNING: {} overlap(s) detected!",
                        claim.id,
                        overlaps.len()
                    ))
                };
                self.refresh_ledger_only(ui);
            }
            Err(e) => {
                self.state.toast = Some(format!("Failed to add claim: {e}"));
                self.state.refresh_banner(ui, &self.ids);
            }
        }
    }

    fn handle_release_claim(&mut self, ui: &mut Ui, claim_id: &str) {
        match self.ledger.remove_claim(claim_id) {
            Ok(true) => {
                self.state.toast = Some(format!("Released claim {claim_id}."));
                self.refresh_ledger_only(ui);
            }
            Ok(false) => {
                self.state.toast = Some(format!("Claim {claim_id} already released."));
                self.refresh_ledger_only(ui);
            }
            Err(e) => {
                self.state.toast = Some(format!("Release failed: {e}"));
                self.state.refresh_banner(ui, &self.ids);
            }
        }
    }

    fn handle_acquire_lock(&mut self, ui: &mut Ui) {
        let repo_raw = ui.field_text(self.ids.lock_repo_field).trim().to_string();
        let repo = if repo_raw.is_empty() {
            self.state.active_repo_for_new_session().0
        } else {
            repo_raw
        };
        let cmd_raw = ui.field_text(self.ids.lock_cmd_field).trim().to_string();
        let cmd = if cmd_raw.is_empty() {
            "manual build".to_string()
        } else {
            cmd_raw
        };
        match self
            .ledger
            .acquire_build_lock("hearth-desktop", None, &repo, &cmd, 0)
        {
            Ok(_) => {
                self.state.toast = Some(format!("Acquired manual build lock for {repo} ({cmd})."));
                self.refresh_ledger_only(ui);
            }
            Err(existing) => {
                self.state.toast = Some(format!(
                    "Lock already held by {} on {} ({}).",
                    existing.holder, existing.repo, existing.command
                ));
                self.refresh_ledger_only(ui);
            }
        }
    }

    fn handle_release_lock(&mut self, ui: &mut Ui) {
        match self.ledger.release_build_lock() {
            Ok(true) => {
                self.state.toast = Some("Released global build lock.".into());
                self.refresh_ledger_only(ui);
            }
            Ok(false) => {
                self.state.toast = Some("Global build lock is already free.".into());
                self.refresh_ledger_only(ui);
            }
            Err(e) => {
                self.state.toast = Some(format!("Failed to release lock: {e}"));
                self.state.refresh_banner(ui, &self.ids);
            }
        }
    }

    /// Fast local-only refresh of claims, overlaps, and build lock right after a mutation.
    fn refresh_ledger_only(&mut self, ui: &mut Ui) {
        let claims = self.ledger.list_claims();
        let overlaps = hearth_core::detect_overlaps(&claims);
        let build_lock =
            hearth_core::serve::effective_build_lock(&self.paths, self.ledger.read_build_lock());
        self.state.snapshot.claims = claims;
        self.state.snapshot.overlaps = overlaps;
        self.state.snapshot.build_lock = build_lock;
        if let Some(ref anvil) = self.state.anvil_status {
            crate::serve_follow::overlay_anvil_status(&mut self.state.snapshot, anvil);
        }
        self.state.refresh_banner(ui, &self.ids);
        self.state.refresh_kpis(ui, &self.ids);
        self.state.refresh_triage_strip(ui, &self.ids);
        match self.state.view {
            ViewMode::Claims => self.state.refresh_claims_view(ui, &mut self.ids),
            ViewMode::Focus => self.state.refresh_aux_pane(ui, &mut self.ids),
            _ => {}
        }
    }

    fn drain_background(&mut self, ui: &mut Ui) {
        let mut latest_snap = None;
        let mut latest_anvil = None;
        while let Ok(ev) = self.serve_rx.try_recv() {
            match ev {
                ServeEvent::Update { snapshot, anvil } => {
                    self.serve_connected = true;
                    if let Some(st) = anvil {
                        latest_anvil = Some(st);
                    }
                    if let Some(s) = snapshot {
                        latest_snap = Some(s);
                    }
                }
                ServeEvent::Disconnected => {
                    self.serve_connected = false;
                }
            }
        }
        while let Ok(s) = self.snapshot_rx.try_recv() {
            latest_snap = Some(s);
            self.snapshot_in_flight = false;
        }
        if let Some(anvil) = latest_anvil {
            self.state.anvil_status = Some(anvil);
            if latest_snap.is_none() {
                if let Some(ref st) = self.state.anvil_status {
                    crate::serve_follow::overlay_anvil_status(&mut self.state.snapshot, st);
                }
                self.state.refresh_kpis(ui, &self.ids);
                if self.state.view == ViewMode::Claims {
                    self.state.refresh_claims_view(ui, &mut self.ids);
                } else if self.state.view == ViewMode::Focus {
                    self.state.refresh_aux_pane(ui, &mut self.ids);
                }
            }
        }
        if let Some(mut snap) = latest_snap {
            if let Some(ref st) = self.state.anvil_status {
                crate::serve_follow::overlay_anvil_status(&mut snap, st);
            }
            self.state.apply_snapshot(ui, &mut self.ids, snap);
        }

        while let Ok(res) = self.quota_rx.try_recv() {
            self.quota_in_flight = false;
            match res {
                Ok(buckets) => {
                    self.state.snapshot.quota = buckets;
                    self.state.toast = None;
                    self.state.refresh_kpis(ui, &self.ids);
                    self.state.refresh_charts_view(ui, &self.ids);
                    self.state.refresh_banner(ui, &self.ids);
                }
                Err(e) => {
                    self.state.toast = Some(format!("Quota fetch failed: {e}"));
                    self.state.refresh_banner(ui, &self.ids);
                }
            }
        }

        let mut latest_diag = None;
        while let Ok(d) = self.diag_rx.try_recv() {
            latest_diag = Some(d);
            self.diag_in_flight = false;
        }
        if let Some(diag) = latest_diag {
            self.state.apply_diagnostics(ui, &self.ids, diag);
            if self
                .state
                .toast
                .as_deref()
                .is_some_and(|t| t.starts_with("Probing "))
            {
                self.state.toast = Some("Subscription diagnostics updated.".into());
                self.state.refresh_banner(ui, &self.ids);
            }
        }

        let mut re_probe_after_mcp = false;
        while let Ok(res) = self.mcp_rx.try_recv() {
            self.mcp_in_flight = false;
            match res {
                Ok(msg) => {
                    self.state.toast = Some(msg);
                    re_probe_after_mcp = true;
                }
                Err(e) => {
                    self.state.toast = Some(format!("MCP link error: {e}"));
                }
            }
            self.state.refresh_banner(ui, &self.ids);
        }
        if re_probe_after_mcp {
            let cfg = self.state.read_settings_form(ui, &self.ids);
            self.spawn_diagnostics_probe(ui, cfg, false);
        }

        let drained = self.state.runs.drain();
        for (key, session_id) in &drained.learned {
            if let Err(e) = self.run_choices.session_learned(self.db.as_ref(), key, session_id) {
                self.state.toast = Some(format!("Could not keep the new session's model choice: {e}"));
            }
        }
        let any_ended = !drained.ended.is_empty();
        let run_changed = drained.progressed || drained.rekeyed || any_ended;
        for ended in drained.ended {
            self.on_run_ended(ui, ended);
        }
        if any_ended {
            self.spawn_snapshot_refresh();
        }
        if any_ended || drained.rekeyed {
            self.refresh_run_views(ui);
        }
        if run_changed || !self.state.runs.is_empty() {
            self.state.refresh_banner(ui, &self.ids);
            if self.state.view == ViewMode::Focus {
                // Update ONLY the persistent ember strip in-place — NEVER rebuild messages list!
                self.state.refresh_live_strip(ui, &self.ids);
            }
        }
        self.drain_picker(ui);
        self.state.drain_thumbnails(ui, &self.ids);
        self.state.drain_history(ui, &mut self.ids);
        self.state.drain_lightbox(ui, &self.ids);
    }
}

fn copy_to_clipboard(text: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        // Pure Win32 clipboard API (zero subprocesses, zero console window flash).
        const CF_UNICODETEXT: u32 = 13;
        const GMEM_MOVEABLE: u32 = 0x0002;

        #[link(name = "user32")]
        extern "system" {
            fn OpenClipboard(hwnd_new_owner: *mut core::ffi::c_void) -> i32;
            fn EmptyClipboard() -> i32;
            fn SetClipboardData(format: u32, hmem: *mut core::ffi::c_void) -> *mut core::ffi::c_void;
            fn CloseClipboard() -> i32;
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn GlobalAlloc(flags: u32, bytes: usize) -> *mut core::ffi::c_void;
            fn GlobalLock(hmem: *mut core::ffi::c_void) -> *mut u16;
            fn GlobalUnlock(hmem: *mut core::ffi::c_void) -> i32;
            fn GlobalFree(hmem: *mut core::ffi::c_void) -> *mut core::ffi::c_void;
        }

        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = wide.len() * std::mem::size_of::<u16>();
        unsafe {
            if OpenClipboard(std::ptr::null_mut()) == 0 {
                return Err("OpenClipboard failed".into());
            }
            EmptyClipboard();
            let hmem = GlobalAlloc(GMEM_MOVEABLE, bytes);
            if hmem.is_null() {
                CloseClipboard();
                return Err("GlobalAlloc failed".into());
            }
            let dst = GlobalLock(hmem);
            if dst.is_null() {
                GlobalFree(hmem);
                CloseClipboard();
                return Err("GlobalLock failed".into());
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr(), dst, wide.len());
            GlobalUnlock(hmem);
            if SetClipboardData(CF_UNICODETEXT, hmem).is_null() {
                GlobalFree(hmem);
                CloseClipboard();
                return Err("SetClipboardData failed".into());
            }
            CloseClipboard();
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = text;
        Err("Clipboard copy is only wired for Windows".into())
    }
}

fn open_file_in_explorer(path: &Path) -> Result<(), String> {
    // S1: never hand UNC / remote network paths from transcripts to explorer.exe.
    if !is_safe_local_path(path) {
        return Err("Refused to open non-local or UNC path.".into());
    }
    #[cfg(windows)]
    {
        let arg = format!("/select,{}", path.display());
        Command::new("explorer.exe")
            .arg(arg)
            .spawn()
            .map_err(|e| format!("explorer.exe failed: {e}"))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err("Open File is only wired for Windows".into())
    }
}

fn open_folder_in_explorer(dir: &Path) -> Result<(), String> {
    let _ = std::fs::create_dir_all(dir);
    #[cfg(windows)]
    {
        Command::new("explorer.exe")
            .arg(dir)
            .spawn()
            .map_err(|e| format!("explorer.exe failed: {e}"))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = dir;
        Err("Open Folder is only wired for Windows".into())
    }
}

fn quick_initial_diagnostics(cfg: &HearthConfig, paths: &HearthPaths) -> SystemDiagnostics {
    let config_path = HearthConfig::config_path(paths);
    SystemDiagnostics {
        google: ProviderHealth {
            provider_name: "Google (Antigravity)".to_string(),
            data_dir_exists: paths.agy_brain_dir.is_dir(),
            data_dir: paths.agy_brain_dir.clone(),
            ..ProviderHealth::default()
        },
        anthropic: ProviderHealth {
            provider_name: "Anthropic (Claude Code)".to_string(),
            data_dir_exists: paths.claude_projects_dir.is_dir(),
            data_dir: paths.claude_projects_dir.clone(),
            ..ProviderHealth::default()
        },
        wezterm_found: Path::new(&cfg.wezterm_path).is_file(),
        hearth_mcp_bin: None,
        config_exists: config_path.is_file(),
        config_path,
    }
}

impl App for HearthApp {
    fn key(&mut self, ui: &mut Ui, key: Key, mods: Mods, ctx: &Ctx) -> bool {
        // Typed text never comes here, so any key here cancels a half-done press-twice key.
        self.typed_keys.cancel();
        match self.palette.key(ui, key, mods) {
            Outcome::Run(command) => {
                self.run_command(ui, command);
                self.sync_thumb_timer(ctx);
                return true;
            }
            Outcome::Handled => return true,
            // Esc and the field's own keys are Hyperpane's while the palette is open.
            Outcome::Ignored if self.palette.is_open(ui) => return false,
            Outcome::Ignored => {}
        }
        if self.state.lightbox_open {
            match key {
                Key::Escape => {
                    self.state.close_lightbox(ui, &self.ids);
                    self.sync_thumb_timer(ctx);
                    return true;
                }
                Key::Left => {
                    self.state.step_lightbox(ui, &self.ids, -1);
                    self.sync_thumb_timer(ctx);
                    return true;
                }
                Key::Right => {
                    self.state.step_lightbox(ui, &self.ids, 1);
                    self.sync_thumb_timer(ctx);
                    return true;
                }
                _ => {}
            }
        }
        if ui.focused == Some(self.ids.search_input) && key == Key::Escape {
            if !ui.field_text(self.ids.search_input).is_empty() {
                ui.set_field_text(self.ids.search_input, "");
                self.state.set_search_query(ui, &mut self.ids, String::new());
            }
            ui.focus(None, false);
            return true;
        }
        // Enter sends immediately from the composer; Shift+Enter inserts a newline.
        if ui.focused == Some(self.ids.composer)
            && key == Key::Enter
            && !mods.shift
            && !mods.alt
        {
            self.handle_send_selected(ui);
            self.sync_thumb_timer(ctx);
            return true;
        }
        if mods.alt && !mods.ctrl && !mods.shift {
            match key {
                Key::Up => {
                    self.run_command(ui, keymap::Command::PrevSession);
                    self.sync_thumb_timer(ctx);
                    return true;
                }
                Key::Down => {
                    self.run_command(ui, keymap::Command::NextSession);
                    self.sync_thumb_timer(ctx);
                    return true;
                }
                _ => {}
            }
        }
        false
    }

    fn text(&mut self, ui: &mut Ui, text: &str, ctx: &Ctx) {
        // Text the palette's search missed (its list had the keyboard) still goes to the search.
        if self.palette.typed(ui, text) != Outcome::Ignored {
            return;
        }
        // Hyperpane sends typed text here only when no field has the keyboard, so the keymap's plain keys ("d",
        // "j", "/") never eat a letter typed in the composer. Not over a dialog or the lightbox.
        if ui.top_overlay().is_some() || self.state.lightbox_open {
            return;
        }
        match self.typed_keys.press(text) {
            Typed::Run(command) => self.run_command(ui, command),
            Typed::Confirm(command) => {
                self.state.toast = Some(confirm_prompt(command));
                self.state.refresh_banner(ui, &self.ids);
            }
            Typed::Nothing => return,
        }
        self.sync_thumb_timer(ctx);
    }

    fn presented(&mut self, ui: &mut Ui, _frame: &FrameStats, ctx: &Ctx) {
        if !self.timers_started {
            self.timers_started = true;
            ctx.set_timer(TIMER_TICK, TICK_MS);
            // P1: defer startup quota CLI probe until the first frame is already painted on screen.
            if self.startup_quota_pending {
                self.startup_quota_pending = false;
                self.spawn_quota_refresh(ui);
            }
        }
        // Re-wrap pre-sized message paragraphs ONLY if the feed width changed (e.g. window resize).
        self.state.sync_feed_width_if_resized(ui, &mut self.ids);
        // After every frame, so the picker follows the selection whichever way it changed.
        self.sync_run_picker(ui);
        self.sync_thumb_timer(ctx);
    }

    fn timer(&mut self, ui: &mut Ui, id: usize, ctx: &Ctx) {
        if id == TIMER_THUMBS {
            self.fast_tick_counter = self.fast_tick_counter.wrapping_add(1);
            self.drain_picker(ui);
            self.state.drain_thumbnails(ui, &self.ids);
            self.state.drain_history(ui, &mut self.ids);
            self.state.drain_lightbox(ui, &self.ids);
            self.diff_panel.poll(ui);
            if self.fast_tick_counter.is_multiple_of(4) {
                self.state.tick_live_animation(ui, &self.ids);
            }
            self.sync_thumb_timer(ctx);
            return;
        }
        if id != TIMER_TICK {
            return;
        }
        self.drain_background(ui);
        self.diff_panel.poll(ui);
        // Idle-friendly PR checks: poll whenever a batch is busy, otherwise tick once every 15 s.
        if self.pr_watch.is_busy() || self.tick_counter.is_multiple_of(15) {
            self.watch_prs(ui);
        }
        if self.agy_models.is_loading()
            && self.agy_models.poll()
            && self.run_picker.target().is_some_and(|t| t.provider() == Provider::Google)
        {
            // agy's own model list arrived: offer it in place of the built-in one.
            self.run_picker.forget();
            self.sync_run_picker(ui);
        }
        self.sync_thumb_timer(ctx);
        self.tick_counter = self.tick_counter.wrapping_add(1);
        // Phase B (0% idle CPU): when hearth serve is connected, serve pushes snapshot updates
        // on file changes. Only fall back to local polling if serve is unreachable.
        if !self.serve_connected
            && self.fallback_poll_ticks > 0
            && self.tick_counter.is_multiple_of(self.fallback_poll_ticks)
        {
            self.spawn_snapshot_refresh();
        }
    }

    fn event(&mut self, ui: &mut Ui, ev: UiEvent, ctx: &Ctx) {
        match self.palette.handle(ui, ev) {
            Outcome::Run(command) => {
                self.run_command(ui, command);
                self.sync_thumb_timer(ctx);
                return;
            }
            Outcome::Handled => return,
            Outcome::Ignored => {}
        }
        if self.diff_panel.handle(ui, ev) {
            self.sync_thumb_timer(ctx);
            return;
        }
        if let Some(choice) = self.run_picker.handle(ui, ev) {
            self.on_run_choice_edited(ui, choice);
            self.sync_thumb_timer(ctx);
            return;
        }
        match ev {
            UiEvent::Action(ACTION_REFRESH) => {
                self.state.toast = None;
                self.spawn_snapshot_refresh();
                self.state.refresh_banner(ui, &self.ids);
            }
            UiEvent::Action(ACTION_VIEW_FOCUS) => {
                self.state.switch_view(ui, &mut self.ids, ViewMode::Focus);
            }
            UiEvent::Action(ACTION_VIEW_FLEET) => {
                self.state.switch_view(ui, &mut self.ids, ViewMode::Fleet);
            }
            UiEvent::Action(ACTION_VIEW_GALLERY) => {
                self.state.switch_view(ui, &mut self.ids, ViewMode::Gallery);
            }
            UiEvent::Action(ACTION_VIEW_CLAIMS) => {
                self.state.switch_view(ui, &mut self.ids, ViewMode::Claims);
            }
            UiEvent::Action(ACTION_VIEW_CHARTS) => {
                self.state.switch_view(ui, &mut self.ids, ViewMode::Charts);
            }
            UiEvent::Action(ACTION_VIEW_SETTINGS) => {
                self.state.switch_view(ui, &mut self.ids, ViewMode::Settings);
                if !self.state.diagnostics_loaded {
                    let cfg = self.config.clone();
                    self.spawn_diagnostics_probe(ui, cfg, false);
                }
            }
            // The shortcuts that are keymap commands run as the palette and the typed keys run them.
            UiEvent::Action(ACTION_TOGGLE_AUX) => self.run_command(ui, keymap::Command::ToggleDossier),
            UiEvent::Action(ACTION_FOCUS_SEARCH) => self.run_command(ui, keymap::Command::Search),
            UiEvent::Action(ACTION_HANDOFF) => self.run_command(ui, keymap::Command::Handoff),
            UiEvent::Action(ACTION_STOP_RUN) => self.run_command(ui, keymap::Command::StopRun),
            UiEvent::Action(ACTION_SHOW_DIFF) => self.run_command(ui, keymap::Command::ShowDiff),
            UiEvent::Action(ACTION_PALETTE) => self.run_command(ui, keymap::Command::Palette),
            UiEvent::Changed(id) if id == self.ids.search_input => {
                let query = ui.field_text(self.ids.search_input).to_string();
                self.state.set_search_query(ui, &mut self.ids, query);
            }
            UiEvent::Submit(id) if id == self.ids.composer => {
                self.handle_send_selected(ui);
            }
            UiEvent::Clicked(id) => {
                if id == self.ids.btn_refresh {
                    self.state.toast = None;
                    self.spawn_snapshot_refresh();
                    self.state.refresh_banner(ui, &self.ids);
                } else if id == self.ids.btn_quota_refresh {
                    self.spawn_quota_refresh(ui);
                } else if id == self.ids.nav_focus {
                    self.state.switch_view(ui, &mut self.ids, ViewMode::Focus);
                } else if id == self.ids.nav_fleet {
                    self.state.switch_view(ui, &mut self.ids, ViewMode::Fleet);
                } else if id == self.ids.nav_gallery || id == self.ids.btn_aux_view_gallery {
                    self.state.switch_view(ui, &mut self.ids, ViewMode::Gallery);
                } else if id == self.ids.nav_claims
                    || id == self.ids.pill_coord
                    || id == self.ids.btn_aux_open_claims
                {
                    self.state.switch_view(ui, &mut self.ids, ViewMode::Claims);
                } else if id == self.ids.nav_charts
                    || id == self.ids.pill_google
                    || id == self.ids.pill_anthropic
                {
                    self.state.switch_view(ui, &mut self.ids, ViewMode::Charts);
                } else if id == self.ids.nav_settings
                    || id == self.ids.btn_aside_settings
                    || id == self.ids.aside_sub_strip
                {
                    self.state.switch_view(ui, &mut self.ids, ViewMode::Settings);
                    if !self.state.diagnostics_loaded {
                        let cfg = self.config.clone();
                        self.spawn_diagnostics_probe(ui, cfg, false);
                    }
                } else if id == self.ids.btn_set_save {
                    self.handle_save_settings(ui);
                } else if id == self.ids.btn_set_reset {
                    self.handle_reset_settings(ui);
                } else if id == self.ids.btn_set_probe || id == self.ids.btn_set_a_verify {
                    let cfg = self.state.read_settings_form(ui, &self.ids);
                    self.spawn_diagnostics_probe(ui, cfg, true);
                } else if id == self.ids.btn_set_g_test {
                    let cfg = self.state.read_settings_form(ui, &self.ids);
                    self.spawn_diagnostics_probe(ui, cfg, false);
                    self.spawn_quota_refresh(ui);
                } else if id == self.ids.btn_set_g_mcp {
                    let cfg = self.state.read_settings_form(ui, &self.ids);
                    self.spawn_mcp_registration(ui, cfg);
                } else if id == self.ids.btn_set_g_login {
                    let cfg = self.state.read_settings_form(ui, &self.ids);
                    match launch_provider_login(Provider::Google, &cfg) {
                        Ok(()) => {
                            self.state.toast =
                                Some("Opened terminal for Antigravity (agy login).".into());
                        }
                        Err(e) => {
                            self.state.toast = Some(format!("Login launch error: {e}"));
                        }
                    }
                    self.state.refresh_banner(ui, &self.ids);
                } else if id == self.ids.btn_set_a_login {
                    let cfg = self.state.read_settings_form(ui, &self.ids);
                    match launch_provider_login(Provider::Anthropic, &cfg) {
                        Ok(()) => {
                            self.state.toast =
                                Some("Opened terminal for Claude (claude login).".into());
                        }
                        Err(e) => {
                            self.state.toast = Some(format!("Login launch error: {e}"));
                        }
                    }
                    self.state.refresh_banner(ui, &self.ids);
                } else if id == self.ids.btn_set_open_state_dir {
                    if let Err(e) = open_folder_in_explorer(&self.paths.hearth_state_dir) {
                        self.state.toast = Some(e);
                        self.state.refresh_banner(ui, &self.ids);
                    }
                } else if id == self.ids.btn_toggle_aux {
                    self.state.toggle_aux_pane(ui, &self.ids);
                } else if id == self.ids.btn_search_clear {
                    ui.set_field_text(self.ids.search_input, "");
                    self.state.set_search_query(ui, &mut self.ids, String::new());
                } else if id == self.ids.btn_active_only {
                    let next = !self.state.active_only;
                    self.state.set_active_only(ui, &mut self.ids, next);
                } else if id == self.ids.btn_show_subagents {
                    let next = !self.state.show_subagents;
                    self.state.set_show_subagents(ui, &mut self.ids, next);
                } else if id == self.ids.btn_show_archived {
                    let next = !self.state.show_archived;
                    self.state.set_show_archived(ui, &mut self.ids, next);
                } else if id == self.ids.btn_copy_session_id {
                    self.handle_copy_session_id(ui);
                } else if id == self.ids.btn_pin_session {
                    self.handle_toggle_pin_session(ui);
                } else if id == self.ids.btn_archive_session {
                    self.handle_toggle_archive_session(ui);
                } else if id == self.ids.btn_save_notes {
                    self.handle_save_session_notes(ui);
                } else if id == self.ids.btn_jump_active {
                    self.state.jump_to_most_urgent(ui, &mut self.ids);
                } else if id == self.ids.btn_toggle_other_repos {
                    self.state.toggle_show_other_repos(ui, &mut self.ids);
                } else if id == self.ids.filter_both {
                    self.state
                        .set_provider_filter(ui, &mut self.ids, ProviderFilter::Both);
                } else if id == self.ids.filter_google {
                    self.state
                        .set_provider_filter(ui, &mut self.ids, ProviderFilter::Google);
                } else if id == self.ids.filter_anthropic {
                    self.state
                        .set_provider_filter(ui, &mut self.ids, ProviderFilter::Anthropic);
                } else if id == self.ids.btn_send {
                    self.handle_send_selected(ui);
                } else if id == self.ids.btn_stop_run {
                    self.handle_stop_run(ui);
                } else if id == self.ids.btn_queue {
                    self.handle_queue_explicit(ui);
                } else if id == self.ids.btn_attach {
                    self.spawn_file_picker(ui);
                } else if id == self.ids.btn_perm_mode {
                    self.handle_toggle_perm_mode(ui);
                } else if id == self.ids.btn_perm_approve {
                    self.handle_permission_reply(ui, true);
                } else if id == self.ids.btn_perm_deny {
                    self.handle_permission_reply(ui, false);
                } else if id == self.ids.btn_lightbox_prev {
                    self.state.step_lightbox(ui, &self.ids, -1);
                } else if id == self.ids.btn_lightbox_next {
                    self.state.step_lightbox(ui, &self.ids, 1);
                } else if id == self.ids.btn_lightbox_close {
                    self.state.close_lightbox(ui, &self.ids);
                } else if id == self.ids.btn_lightbox_open {
                    if let Some(p) = self.state.current_lightbox_path() {
                        if let Err(e) = open_file_in_explorer(&p) {
                            self.state.toast = Some(e);
                            self.state.refresh_banner(ui, &self.ids);
                        }
                    }
                } else if self.ids.btn_question_submit == Some(id) {
                    self.handle_submit_questions(ui);
                } else if id == self.ids.btn_handoff {
                    self.handle_handoff(ui);
                } else if id == self.ids.btn_new_google || id == self.ids.btn_header_new_google {
                    self.handle_new_session(ui, Provider::Google);
                } else if id == self.ids.btn_new_anthropic
                    || id == self.ids.btn_header_new_anthropic
                {
                    self.handle_new_session(ui, Provider::Anthropic);
                } else if id == self.ids.btn_show_diff {
                    self.open_diff_panel(ui);
                } else if id == self.ids.btn_open_terminal {
                    self.handle_open_terminal(ui);
                } else if self.ids.btn_hist_older == Some(id) {
                    self.state.load_older_history(ui, &mut self.ids);
                } else if self.ids.btn_hist_oldest == Some(id) {
                    self.state.load_oldest_history(ui, &mut self.ids);
                } else if self.ids.btn_hist_newer == Some(id) {
                    self.state.load_newer_history(ui, &mut self.ids);
                } else if self.ids.btn_hist_latest == Some(id) {
                    self.state.load_latest_history(ui, &mut self.ids);
                } else if self.ids.btn_hist_toggle_tools == Some(id) {
                    self.state.toggle_history_tools(ui, &mut self.ids);
                } else if id == self.ids.btn_add_claim {
                    self.handle_add_claim(ui);
                } else if id == self.ids.btn_acquire_lock {
                    self.handle_acquire_lock(ui);
                } else if id == self.ids.btn_release_lock {
                    self.handle_release_lock(ui);
                } else if let Some((_, repo_opt)) =
                    self.ids.repo_buttons.iter().find(|(bid, _)| *bid == id).cloned()
                {
                    self.state.set_repo_filter(ui, &mut self.ids, repo_opt);
                } else if let Some((_, _, sid)) =
                    self.ids.thread_rows.iter().find(|(tid, _, _)| *tid == id).cloned()
                {
                    self.state.select_session(ui, &mut self.ids, sid);
                } else if let Some((_, sid)) =
                    self.ids.session_cards.iter().find(|(cid, _)| *cid == id).cloned()
                {
                    self.state.open_session_in_focus(ui, &mut self.ids, sid);
                } else if let Some((_, cid)) = self
                    .ids
                    .claim_release_buttons
                    .iter()
                    .find(|(bid, _)| *bid == id)
                    .cloned()
                {
                    self.handle_release_claim(ui, &cid);
                } else if let Some((_, path)) = self
                    .ids
                    .gallery_open_buttons
                    .iter()
                    .find(|(bid, _)| *bid == id)
                    .cloned()
                {
                    if let Err(e) = open_file_in_explorer(&path) {
                        self.state.toast = Some(e);
                        self.state.refresh_banner(ui, &self.ids);
                    }
                } else if let Some((_, text)) = self
                    .ids
                    .message_copy_buttons
                    .iter()
                    .find(|(bid, _)| *bid == id)
                    .cloned()
                {
                    match copy_to_clipboard(&text) {
                        Ok(()) => {
                            self.state.toast = Some("Copied message to clipboard.".into());
                        }
                        Err(e) => {
                            self.state.toast = Some(format!("Copy failed: {e}"));
                        }
                    }
                    self.state.refresh_banner(ui, &self.ids);
                } else if let Some((_, path)) = self
                    .ids
                    .message_link_buttons
                    .iter()
                    .find(|(bid, _)| *bid == id)
                    .cloned()
                {
                    if let Err(e) = open_file_in_explorer(&path) {
                        self.state.toast = Some(e);
                        self.state.refresh_banner(ui, &self.ids);
                    }
                } else if let Some((_, imgs, idx)) = self
                    .ids
                    .image_preview_buttons
                    .iter()
                    .find(|(bid, _, _)| *bid == id)
                    .cloned()
                {
                    self.state.open_lightbox(ui, &self.ids, imgs, idx);
                } else if let Some((_, idx)) = self
                    .ids
                    .attachment_remove_buttons
                    .iter()
                    .find(|(bid, _)| *bid == id)
                    .cloned()
                {
                    self.state.remove_attachment(ui, &mut self.ids, idx);
                } else if let Some((_, qid)) = self
                    .ids
                    .queue_edit_buttons
                    .iter()
                    .find(|(bid, _)| *bid == id)
                    .cloned()
                {
                    if self.state.take_queued_for_edit(ui, &mut self.ids, qid) {
                        self.delete_persisted_queue_id(qid);
                    }
                } else if let Some((_, qid)) = self
                    .ids
                    .queue_send_now_buttons
                    .iter()
                    .find(|(bid, _)| *bid == id)
                    .cloned()
                {
                    self.handle_queue_send_now(ui, qid);
                } else if let Some((_, qid)) = self
                    .ids
                    .queue_remove_buttons
                    .iter()
                    .find(|(bid, _)| *bid == id)
                    .cloned()
                {
                    self.state.remove_queued(ui, &mut self.ids, qid);
                    self.delete_persisted_queue_id(qid);
                } else if let Some((_, q_idx, o_idx)) = self
                    .ids
                    .question_option_buttons
                    .iter()
                    .find(|(bid, _, _)| *bid == id)
                    .cloned()
                {
                    self.state
                        .toggle_question_option(ui, &mut self.ids, q_idx, o_idx);
                }
            }
            _ => {}
        }
        self.sync_thumb_timer(ctx);
    }
}

fn write_png(dest: &Path, w: u32, h: u32, rgba: &[u8]) -> Result<(), String> {
    let file = std::fs::File::create(dest).map_err(|e| format!("create {}: {e}", dest.display()))?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc
        .write_header()
        .map_err(|e| format!("png header {}: {e}", dest.display()))?;
    writer
        .write_image_data(rgba)
        .map_err(|e| format!("png write {}: {e}", dest.display()))
}

fn render_screenshots(
    out_dir: &Path,
    paths: &HearthPaths,
    config: &HearthConfig,
) -> Result<(), String> {
    std::fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;
    let mut snap = build_snapshot(paths);
    if snap.quota.is_empty() {
        if let Ok(q) = fetch_agy_usage() {
            let _ = Ledger::new(paths.clone()).write_cached_quota(&q);
            snap.quota = q;
        }
    }
    let diag = probe_diagnostics(config, paths);
    let (mut ui, mut ids, mut state) = build_with_config(snap, config.clone(), diag, true);
    state.show_aux_pane = true;
    let views = [
        (ViewMode::Focus, "hearth-focus.png"),
        (ViewMode::Fleet, "hearth-fleet.png"),
        (ViewMode::Gallery, "hearth-gallery.png"),
        (ViewMode::Claims, "hearth-claims.png"),
        (ViewMode::Charts, "hearth-charts.png"),
        (ViewMode::Settings, "hearth-settings.png"),
    ];
    for (mode, file_name) in views {
        state.switch_view(&mut ui, &mut ids, mode);
        if mode == ViewMode::Focus {
            state.preload_history_sync(&mut ui, &mut ids);
        }
        state.preload_thumbnails_sync(&mut ui, &ids);
        let (_ms, pixmap) = hyperpane::skia::render_offscreen(&mut ui, 1420, 860, 1.0);
        let dest = out_dir.join(file_name);
        write_png(&dest, pixmap.width(), pixmap.height(), pixmap.data())?;
    }
    Ok(())
}

fn main() {
    let base_paths = HearthPaths::discover();
    let config = HearthConfig::load(&base_paths);
    let paths = config.apply_to_paths(&base_paths);
    let args: Vec<String> = std::env::args().collect();
    if let Some(pos) = args.iter().position(|a| a == "--screenshot") {
        let dir = args
            .get(pos + 1)
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from("out"));
        if let Err(e) = render_screenshots(&dir, &paths, &config) {
            eprintln!("screenshot error: {e}");
            std::process::exit(1);
        }
        return;
    }

    // Instant cold startup (< 20 ms, P1): open hearth.db ONCE and read the last indexed snapshot
    // + persisted queue straight out of SQLite WAL without spawning a redundant full disk scan.
    let db = HearthDb::open(&paths).ok();
    let persisted_queue = db
        .as_ref()
        .map(HearthDb::list_queued_messages)
        .unwrap_or_default();
    let initial = db
        .as_ref()
        .and_then(|conn| conn.load_fast_snapshot(&paths).ok().flatten())
        .unwrap_or_else(|| {
            let ledger = Ledger::new(paths.clone());
            let mut empty = empty_snapshot();
            empty.quota = ledger.read_cached_quota();
            empty.claims = ledger.list_claims();
            empty.overlaps = hearth_core::detect_overlaps(&empty.claims);
            empty.build_lock =
                hearth_core::serve::effective_build_lock(&paths, ledger.read_build_lock());
            empty
        });

    let initial_diag = quick_initial_diagnostics(&config, &paths);
    let (mut ui, mut ids, mut state) =
        build_with_config(initial, config.clone(), initial_diag, false);
    if let Some(pos) = args.iter().position(|a| a == "--session") {
        if let Some(sid) = args.get(pos + 1).filter(|s| !s.is_empty()) {
            state.open_session_in_focus(&mut ui, &mut ids, sid.clone());
        }
    }
    if !persisted_queue.is_empty() {
        state.load_persisted_queue(&mut ui, &mut ids, persisted_queue);
    }
    let bar = TitleBar {
        height: ids.bar.height,
        min: ids.bar.min,
        max: ids.bar.max,
        close: ids.bar.close,
    };

    // Phase B: subscribe to `hearth serve`'s shared scan & Anvil status (0% idle CPU).
    let (serve_tx, serve_rx) = mpsc::channel();
    serve_follow::spawn(paths.clone(), serve_tx);

    let (snapshot_tx, snapshot_rx) = mpsc::channel();
    let (quota_tx, quota_rx) = mpsc::channel();
    let startup_quota_pending = config.auto_refresh_quota_on_startup;
    // Defer diagnostics CLI probes until Settings is actually opened — zero extra CLI spawns at launch.
    let (diag_tx, diag_rx) = mpsc::channel();
    let (mcp_tx, mcp_rx) = mpsc::channel();

    let app = HearthApp::new(
        base_paths,
        paths,
        config,
        db,
        ids,
        state,
        serve_rx,
        snapshot_tx,
        snapshot_rx,
        quota_tx,
        quota_rx,
        startup_quota_pending,
        diag_tx,
        diag_rx,
        mcp_tx,
        mcp_rx,
    );
    let opts = Options {
        title: "Hearth — Dual-Provider Command Deck".into(),
        width: 1420.0,
        height: 860.0,
        min_width: 1020.0,
        min_height: 640.0,
        maximized: false,
    };
    std::process::exit(platform::run(opts, ui, bar, Box::new(app)));
}
