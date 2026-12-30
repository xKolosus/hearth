//! Desktop application controller — coordinates UI state with `hearth-core`
//! background workers (`serve_follow`, `Runs`, `PrWatch`, `DiffPanel`, `CommandPalette`,
//! `RunPicker`, diagnostics, and SQLite persistence).

mod actions;
mod context_menu_dispatch;
pub mod open_again;
pub mod panels;
mod other_pcs;
mod phone;
mod platforms;
mod projects;
pub(crate) mod provider_switch;
mod settings;
mod setup;
pub(crate) mod turns;
mod workspace_ops;

use crate::model_lists::ModelLists;
use crate::command_dispatch::TypedKeys;
use crate::diff_panel::DiffPanel;
use crate::files_tab::FilesTab;
use crate::worktrees_panel::WorktreesPanel;
use crate::palette::CommandPalette;
use crate::project_picker::ProjectPicker;
use crate::setup_page::{Answer, SetupPage};
use crate::links::Target;
use crate::platform_os::copy_to_clipboard;
use crate::pr_schedule::checkouts_to_watch;
use crate::pr_watch::PrWatch;
use crate::run_choices::{PickerTarget, RunChoices};
use crate::run_menus::session_model_id;
use crate::run_picker::RunPicker;
use crate::serve_follow::ServeEvent;
use crate::ui::{SessionShow, ContextMenuState, Ids, RelayUiState, ViewMode};
use hearth_core::keymap;
use hearth_core::provider_limits::Refreshed;
use hearth_core::{
    build_snapshot, probe_diagnostics, probe_lore_status, register_hearth_mcp_in_agy,
    HearthConfig, HearthDb, HearthPaths, Ledger, LoreStatus, Provider, RunChoice, RunMode,
    SystemDiagnostics, WorkspaceSnapshot,
};
use hyperpane::platform::Ctx;
use hyperpane::widgets::Ui;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Instant;

pub(crate) const TIMER_TICK: usize = 100;
pub(crate) const TICK_MS: u32 = 1000;
/// How long the zoom level stays in the status line.
const ZOOM_TOAST_FOR: std::time::Duration = std::time::Duration::from_millis(1800);
/// Said after archiving.
pub(crate) const SEE_ARCHIVED: &str = "Archived ones are under Filters \u{2192} Show \u{2192} Archived.";
const ASKING_QUOTA: &str = "Asking every provider what is left…";

/// How long a notice stays in the status line: long enough to look up and read it, longer for a long one. One that
/// ends in "…" tells of work under way, which takes it away or says how it ended.
fn time_to_read(notice: &str) -> std::time::Duration {
    let secs = if notice.ends_with('…') { 60 } else { (notice.chars().count() as u64 / 8).clamp(12, 40) };
    std::time::Duration::from_secs(secs)
}

/// The notice in the status line, and when the next tick takes it away.
pub(crate) struct Notice {
    words: String,
    /// Where its words are kept: the same words said again are a new notice.
    kept_at: *const u8,
    until: std::time::Instant,
}

impl Notice {
    fn new(words: &str, stays: std::time::Duration) -> Self {
        Notice { words: words.to_string(), kept_at: words.as_ptr(), until: std::time::Instant::now() + stays }
    }
}
pub(crate) const TIMER_THUMBS: usize = 101;
/// Two of Windows' own timer steps, about 32 a second: enough for the live strip's dots to look smooth.
pub(crate) const THUMBS_TICK_MS: u32 = 30;
/// Posted by the tray after it wrote a desktop request (hearth-core `desktop_request`).
pub(crate) const TIMER_REMOTE: usize = hearth_core::desktop_request::TIMER_ID;

pub(crate) struct HearthApp {
    pub(crate) base_paths: HearthPaths,
    pub(crate) paths: HearthPaths,
    pub(crate) config: HearthConfig,
    pub(crate) ledger: Ledger,
    pub(crate) db: Option<HearthDb>,
    pub(crate) ids: Ids,
    pub(crate) state: RelayUiState,

    pub(crate) timers_started: bool,
    /// Where the window goes before it is first shown.
    pub(crate) opens_at: Option<crate::window_place::Place>,
    /// The conversation noted as the one to open again.
    pub(crate) remembered: Option<String>,
    /// The answers nobody opened yet, as they stand in the file.
    pub(crate) unread_kept: HashMap<String, bool>,
    /// What is written and not sent, kept on disk, and as it was last handed to that file.
    pub(crate) draft_file: std::sync::Arc<crate::drafts::DraftFile>,
    pub(crate) drafts_noted: crate::drafts::Unsent,
    pub(crate) thumb_timer_active: bool,
    pub(crate) fast_tick_counter: u32,
    pub(crate) tick_counter: u32,
    pub(crate) fallback_poll_ticks: u32,
    pub(crate) serve_connected: bool,
    pub(crate) serve_rx: Receiver<ServeEvent>,
    /// The hand-off asked for once, by session and receiver: the same again soon after does it.
    pub(crate) handoff_armed: Option<(Instant, String, Provider)>,
    pub(crate) startup_quota_pending: bool,
    /// When a quota that could not be read is asked for once more; `Err(())` after that.
    pub(crate) quota_again: Result<Option<std::time::Instant>, ()>,

    pub(crate) snapshot_tx: Sender<WorkspaceSnapshot>,
    pub(crate) snapshot_rx: Receiver<WorkspaceSnapshot>,
    pub(crate) snapshot_in_flight: bool,

    pub(crate) quota_tx: Sender<Refreshed>,
    pub(crate) quota_rx: Receiver<Refreshed>,
    pub(crate) quota_in_flight: bool,

    pub(crate) diag_tx: Sender<SystemDiagnostics>,
    pub(crate) diag_rx: Receiver<SystemDiagnostics>,
    pub(crate) diag_in_flight: bool,

    pub(crate) mcp_tx: Sender<Result<String, String>>,
    pub(crate) mcp_rx: Receiver<Result<String, String>>,
    pub(crate) mcp_in_flight: bool,

    /// Lore's reachability, re-probed off the UI thread at startup and whenever Settings opens.
    pub(crate) lore_tx: Sender<LoreStatus>,
    pub(crate) lore_rx: Receiver<LoreStatus>,
    pub(crate) lore_in_flight: bool,

    pub(crate) picker_rx: Option<Receiver<Vec<std::path::PathBuf>>>,
    /// The older conversations, while they are read.
    pub(crate) older_rx: Option<Receiver<Vec<hearth_core::SessionRecord>>>,
    /// The folder dialog that is open, and whether the message waits for it to be sent.
    pub(crate) folder_rx: Option<(Receiver<Option<std::path::PathBuf>>, bool)>,
    /// The picture dialog that is open: the file chosen, whether Hearth can draw it, and for which project.
    pub(crate) icon_rx: Option<(Receiver<Option<(bool, PathBuf)>>, String)>,
    pub(crate) folder_box: crate::folder_box::FolderBox,
    /// Per-provider `/` slash-command autocomplete popup anchored to the composer.
    pub(crate) slash_popup: crate::slash_popup::SlashPopup,
    /// Pasted pictures still being saved.
    pub(crate) paste_rx: Vec<Receiver<Result<std::path::PathBuf, String>>>,

    /// Model, effort and plan mode beside the composer, and where each send's choice comes from.
    pub(crate) run_picker: RunPicker,
    /// Continuation run awaiting its new session id so it can be linked to its parent thread.
    pub(crate) pending_continuation: Option<(crate::runs::RunKey, String)>,
    /// The shown session's model when the picker was built: it may change in another app.
    pub(crate) picker_model: String,
    pub(crate) run_choices: RunChoices,
    pub(crate) model_lists: ModelLists,
    /// What the selected session changed, over the window while open.
    pub(crate) diff_panel: DiffPanel,
    /// The last activity of the session whose changes the tab has read; `None` once it is out of sight.
    pub(crate) changes_read: Option<Option<chrono::DateTime<chrono::Utc>>>,
    /// All files of the selected session's folder, in the Changes tab in place of its changes.
    pub(crate) files_tab: FilesTab,
    /// The session for which the tab last looked whether its folder has git; `None` once it is out of sight.
    pub(crate) changes_of: Option<String>,
    /// Per-project worktrees sheet, over the window while open.
    pub(crate) worktrees_panel: WorktreesPanel,
    /// Background cleanup for the active session's worktree (`handle_clean_worktree`).
    pub(crate) worktree_clean_rx: Option<Receiver<(String, Result<hearth_core::git::SessionWorktree, String>)>>,
    /// New sessions whose worktrees are being made (`make_places`).
    pub(crate) making: Option<super::controller::workspace_ops::Making>,
    /// What the turns under way change, and work on its way into a main branch.
    pub(crate) turn_watch: turns::TurnWatch,
    /// The runs in programs of their own that this window knows.
    pub(crate) held_known: std::collections::HashSet<PathBuf>,
    /// Ctrl+K: every keymap command the desktop can run, searchable.
    pub(crate) palette: CommandPalette,
    pub(crate) projects: ProjectPicker,
    pub(crate) phone: phone::PhoneSide,
    pub(crate) others: other_pcs::OtherSide,
    /// Signing in and adding keys, and what its background questions answer.
    pub(crate) setup: SetupPage,
    pub(crate) setup_tx: Sender<Answer>,
    /// Shared with the look that is on its way.
    pub(crate) setup_look: std::sync::Arc<()>,
    pub(crate) setup_rx: Receiver<Answer>,
    /// The keymap's plain keys, typed while no field has the keyboard.
    pub(crate) typed_keys: TypedKeys,
    /// The pull requests of the sessions on screen, read through `gh` in the background.
    pub(crate) pr_watch: PrWatch,
    /// Calm Charcoal right-click context menu & destructive-action confirmation state.
    pub(crate) context_menus: ContextMenuState,
    /// The link the open menu is about.
    pub(crate) menu_link: Option<String>,
    /// Scales the tree's fixed geometry to the UI zoom after every callback (free at 100%).
    pub(crate) zoom_pass: crate::zoom::ZoomPass,
    pub(crate) start_up: settings::StartUp,
    pub(crate) updates: settings::UpdateWatch,
    /// The system's text size (Windows: Accessibility, Text size); the zoom multiplies it.
    pub(crate) system_text_scale: f32,
    /// The zoom the user chose (Ctrl+= / Ctrl+- / Settings); the one in force may be lower to fit the window.
    pub(crate) chosen_zoom: f32,
    pub(crate) notice: Option<Notice>,
    /// The side panels' widths.
    pub(crate) panels: panels::Panels,
    /// Whether the frame clock runs for a drag.
    pub(crate) following_drag: bool,
    /// The title the taskbar shows.
    pub(crate) window_title: String,
    /// The runs the window's mark counts (`hearth_core::desktop_window`); `None` before it is marked.
    pub(crate) marked_runs: Option<usize>,
    /// The live page in the artifact preview.
    pub(crate) web: crate::web_preview::WebPreview,
    /// The website in the Pages tab.
    pub(crate) site: crate::site_view::SiteView,
    /// Local dev-server pages in the Pages tab (`hearth page`).
    pub(crate) dev_pages: crate::dev_pages::DevPages,
    /// The phone in the Phone tab.
    pub(crate) phone_view: crate::phone_view::PhoneView,
}

/// The model a known session runs, when known exactly: the raw id at the end of its transcript, else its
/// display name only if it is a row of the provider's list (see [`session_model_id`]).
pub(crate) fn session_model_for(s: &hearth_core::SessionRecord, models: &[hearth_core::ModelOption]) -> Option<String> {
    let raw = s.source_path.as_deref().and_then(hearth_core::transcript_model_id);
    session_model_id(s.provider, models, raw.as_deref(), &s.model)
}

/// Loads `config.json` strictly from disk, applies `apply`, and writes the result back.
/// Refuses to write if the existing file fails to parse or fails route validation, so
/// hand-edited fields are never silently replaced with defaults.
pub(crate) fn save_config_guarded(
    base_paths: &HearthPaths,
    apply: impl FnOnce(&mut HearthConfig),
) -> Result<(HearthConfig, PathBuf), String> {
    let mut disk_cfg = HearthConfig::load_strict(base_paths)?;
    apply(&mut disk_cfg);
    let saved_path = disk_cfg.save(base_paths)?;
    Ok((disk_cfg, saved_path))
}

impl HearthApp {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        base_paths: HearthPaths,
        paths: HearthPaths,
        config: HearthConfig,
        db: Option<HearthDb>,
        ids: Ids,
        mut state: RelayUiState,
        serve_rx: Receiver<ServeEvent>,
        snapshot_tx: Sender<WorkspaceSnapshot>,
        snapshot_rx: Receiver<WorkspaceSnapshot>,
        quota_tx: Sender<Refreshed>,
        quota_rx: Receiver<Refreshed>,
        startup_quota_pending: bool,
        diag_tx: Sender<SystemDiagnostics>,
        diag_rx: Receiver<SystemDiagnostics>,
        mcp_tx: Sender<Result<String, String>>,
        mcp_rx: Receiver<Result<String, String>>,
    ) -> Self {
        let chosen_zoom = crate::theme::clamp_zoom(config.ui_zoom);
        settings::look_as_set(&config);
        state.tasks_paths = Some(paths.clone());
        state.chat.db = db.is_some().then(|| HearthDb::open(&paths).ok()).flatten();
        let (lore_tx, lore_rx) = mpsc::channel();
        let ledger = Ledger::new(paths.clone());
        let fallback_poll_ticks = config.poll_interval_secs.clamp(5, 60) as u32;
        let run_picker = RunPicker::new(ids.run_picker_slot, state.palette);
        let diff_panel = DiffPanel::new(state.palette, config.ui_diff_files_w);
        let files_tab = FilesTab::new(state.palette);
        let worktrees_panel = WorktreesPanel::new(state.palette, base_paths.clone());
        let panels = panels::Panels::new(config.ui_sidebar_w, config.ui_inspector_w, config.ui_pages_w);
        let mut state = state;
        state.stopped = crate::stopped::StoppedAnswers::load(&paths.hearth_state_dir);
        let draft_file = std::sync::Arc::new(crate::drafts::DraftFile::new(&paths.hearth_state_dir));
        let drafts_noted = draft_file.load();
        (state.drafts, state.unsent) = drafts_noted.clone();
        state.turns = crate::turn_log::TurnLog::load(&paths.hearth_state_dir);
        state.thread_links = provider_switch::load_thread_links(&paths.hearth_state_dir);
        let palette = CommandPalette::new(state.palette);
        let projects = ProjectPicker::new(state.palette);
        let phone = phone::PhoneSide::new(state.palette);
        let setup = SetupPage::new(state.palette);
        let (setup_tx, setup_rx) = mpsc::channel();
        let mut model_lists = ModelLists::new(&base_paths.hearth_state_dir);
        // The two whose models roles name (`hearth route pick`): kept new from the start, whatever is on screen.
        for p in [Provider::Google, Provider::Anthropic].into_iter().filter(|p| config.provider(*p).enabled) {
            model_lists.want(p, &config);
        }
        Self {
            base_paths,
            paths,
            config,
            ledger,
            db,
            ids,
            state,
            timers_started: false,
            opens_at: None,
            remembered: None,
            unread_kept: HashMap::new(),
            draft_file,
            drafts_noted,
            thumb_timer_active: false,
            fast_tick_counter: 0,
            tick_counter: 0,
            fallback_poll_ticks,
            serve_connected: true,
            serve_rx,
            handoff_armed: None,
            startup_quota_pending,
            quota_again: Ok(None),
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
            lore_tx,
            lore_rx,
            lore_in_flight: false,
            picker_rx: None,
            older_rx: None,
            folder_rx: None,
            icon_rx: None,
            folder_box: Default::default(),
            slash_popup: Default::default(),
            paste_rx: Vec::new(),
            run_picker,
            pending_continuation: None,
            picker_model: String::new(),
            run_choices: RunChoices::default(),
            model_lists,
            diff_panel,
            changes_read: None,
            files_tab,
            changes_of: None,
            worktrees_panel,
            worktree_clean_rx: None,
            making: None,
            turn_watch: Default::default(),
            held_known: Default::default(),
            palette,
            projects,
            setup,
            phone,
            others: other_pcs::OtherSide::new(),
            setup_tx,
            setup_look: std::sync::Arc::new(()),
            setup_rx,
            typed_keys: TypedKeys::default(),
            pr_watch: PrWatch::default(),
            context_menus: ContextMenuState::default(),
            menu_link: None,
            zoom_pass: crate::zoom::ZoomPass::default(),
            start_up: settings::StartUp::of_windows(),
            updates: Default::default(),
            system_text_scale: 1.0,
            chosen_zoom,
            notice: None,
            panels,
            following_drag: false,
            window_title: String::new(),
            marked_runs: None,
            web: Default::default(),
            site: Default::default(),
            dev_pages: Default::default(),
            phone_view: Default::default(),
        }
    }

    /// Runs a keymap command with the handler the desktop already has for it. The palette, the typed keys and the
    /// shortcuts all come through here, so a key and its palette row always do the same thing. Commands that
    /// `command_dispatch::available` leaves out are never listed or typed, so they do nothing here.
    pub(crate) fn run_command(&mut self, ui: &mut Ui, command: keymap::Command) {
        use hearth_core::keymap::Command as C;
        match command {
            C::Palette => {
                // Ctrl+K takes over: no picker list stays open under the palette.
                self.close_all_pickers(ui);
                self.context_menus.close(ui);
                self.palette.open(ui)
            }
            C::Compose if self.state.view == ViewMode::Focus && self.state.other_talk().is_some() => {}
            C::Compose => {
                if self.state.view != ViewMode::Focus {
                    self.state.switch_view(ui, &mut self.ids, ViewMode::Focus);
                }
                // Not "from the keyboard": that would select a draft, and the next letter would replace it.
                ui.focus(Some(self.ids.composer), false);
            }
            C::Search => {
                if self.state.view == ViewMode::Settings {
                    return ui.focus(Some(self.ids.set.search), true);
                }
                if self.state.view != ViewMode::Focus {
                    self.state.switch_view(ui, &mut self.ids, ViewMode::Focus);
                }
                ui.focus(Some(self.ids.search_input), true);
            }
            C::Triage => {
                self.state.jump_to_most_urgent(ui, &mut self.ids);
            }
            C::ActiveOnly => {
                let next = if self.state.show == SessionShow::Working { SessionShow::Recent } else { SessionShow::Working };
                self.state.set_show(ui, &mut self.ids, next);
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
            C::NewSession => self.draft_session(ui),
            C::NewWorktree => self.handle_new_worktree(ui),
            C::Help | C::Quit | C::NextRepo | C::PrevRepo => {}
        }
    }

    /// Keeps the PR badges of the sessions on screen current. Takes in what `gh` answered, then asks about what
    /// is due; the git and `gh` work runs on PrWatch's thread, never here.
    pub(crate) fn watch_prs(&mut self, ui: &mut Ui) {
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
    pub(crate) fn pr_checkouts(&self, ui: &Ui) -> Vec<PathBuf> {
        let in_focus = self.state.view == ViewMode::Focus;
        let on_screen = self
            .ids
            .thread_rows
            .iter()
            .filter(|(card, _, _)| in_focus && !ui.nodes[*card].vis.is_empty())
            .filter_map(|(_, _, sid)| self.state.snapshot.find_session(sid));
        checkouts_to_watch(self.state.selected_session().into_iter().chain(on_screen), |b| self.config.is_own_branch(b))
    }

    /// What a link leads to; a relative path is one of the shown session's folder.
    pub(crate) fn link_target(&self, link: &str) -> Option<Target> {
        let folder = self.state.selected_session().and_then(|s| s.cwd.as_deref());
        crate::links::resolve(link, folder)
    }

    /// Opens what a link in the conversation leads to: the browser for a web address, Hearth's own preview for a file.
    pub(crate) fn open_link(&mut self, ui: &mut Ui, link: &str) {
        let opened = match self.link_target(link) {
            Some(Target::Web(url)) => crate::platform_os::open_in_browser(&url),
            Some(Target::File(path, line)) => self.open_file(ui, &path, line),
            None => Err(format!("Hearth cannot open {link}")),
        };
        if let Err(e) = opened {
            self.state.toast = Some(e);
            self.state.refresh_banner(ui, &self.ids);
        }
    }

    /// Shows a file in Hearth when it can be shown there (at `line`, when it is a code file), and in Explorer when not.
    pub(crate) fn open_file(&mut self, ui: &mut Ui, path: &Path, line: Option<u32>) -> Result<(), String> {
        let path = crate::links::file_meant(path, &self.paths)?;
        if path.is_file() && crate::ui::previewable_in_app(&path) {
            self.state.open_artifact_preview_at(ui, &self.ids, &path, line);
            return Ok(());
        }
        crate::platform_os::open_file_in_explorer(&path)
    }

    /// The "Sign in" button under an expired-login notice.
    pub(crate) fn open_claude_login(&self) -> Result<(), String> {
        self.sign_in(Provider::Anthropic, self.state.config.clone()).map(|_| ())
    }

    pub(crate) fn sync_thumb_timer(&mut self, ctx: &Ctx) {
        // The diff panel's git answer is polled on this quick timer only while one is awaited.
        let need = self.icon_rx.is_some() || self.state.sidebar_waits() || self.state.has_pending_async() || self.picker_rx.is_some() || self.older_rx.is_some() || self.folder_rx.is_some() || !self.paste_rx.is_empty() || self.diff_panel.is_waiting() || self.files_tab.is_waiting() || self.worktrees_panel.is_waiting() || self.worktree_clean_rx.is_some() || self.making.is_some() || self.turn_watch.waiting > 0
            // Hidden or minimised, it goes on with the first slow tick after the window is back.
            || (self.state.strip_moves() && crate::picker::is_on_screen(ctx.hwnd() as isize));
        if need && !self.thumb_timer_active {
            ctx.set_timer(TIMER_THUMBS, THUMBS_TICK_MS);
            self.thumb_timer_active = true;
        } else if !need && self.thumb_timer_active {
            ctx.kill_timer(TIMER_THUMBS);
            self.thumb_timer_active = false;
        }
    }

    /// Opens Settings, probing diagnostics the first time and re-probing Lore after that, so its badge is current.
    pub(crate) fn open_settings(&mut self, ui: &mut Ui) {
        self.state.switch_view(ui, &mut self.ids, ViewMode::Settings);
        self.read_config_again(ui);
        self.look_at_phones();
        self.offer_models_in_settings(ui, true);
        self.ask_outside_config(ui);
        // One that was missing or signed out may have been installed or signed in since, here or outside Hearth.
        let all_well = self.state.diagnostics_loaded && self.state.diagnostics.nothing_to_fix(&self.config);
        if all_well {
            self.spawn_lore_probe();
        } else {
            let cfg = self.config.clone();
            self.spawn_diagnostics_probe(ui, cfg, false);
        }
    }

    /// Takes over what something else changed in config.json since it was read.
    pub(crate) fn read_config_again(&mut self, ui: &mut Ui) {
        match HearthConfig::load_strict(&self.base_paths) {
            Ok(disk_cfg) => {
                self.state.set_config_parse_error(ui, &self.ids, None);
                self.put_in_force(ui, disk_cfg, &[]);
                self.state.populate_settings_form(ui, &self.ids);
            }
            Err(err) => {
                self.state.set_config_parse_error(ui, &self.ids, Some(err));
            }
        }
    }

    /// Probes Lore (a TCP connect and maybe a DNS lookup) on a worker thread; `drain_background` applies it.
    pub(crate) fn spawn_lore_probe(&mut self) {
        if self.lore_in_flight {
            return;
        }
        self.lore_in_flight = true;
        let tx = self.lore_tx.clone();
        thread::spawn(move || {
            let _ = tx.send(probe_lore_status());
        });
    }

    pub(crate) fn spawn_diagnostics_probe(&mut self, ui: &mut Ui, cfg: HearthConfig, announce: bool) {
        if self.diag_in_flight {
            return;
        }
        self.diag_in_flight = true;
        if announce {
            self.state.toast = Some("Checking the assistants…".into());
            self.state.refresh_banner(ui, &self.ids);
        }
        let paths = cfg.apply_to_paths(&self.base_paths);
        let tx = self.diag_tx.clone();
        thread::spawn(move || {
            let diag = probe_diagnostics(&cfg, &paths);
            let _ = tx.send(diag);
        });
    }

    pub(crate) fn spawn_mcp_registration(&mut self, ui: &mut Ui, cfg: HearthConfig) {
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
    pub(crate) fn run_settings(&self, provider: Provider, session_id: Option<&str>) -> (RunChoice, bool) {
        // Only read for a session the picker is not showing (a queued send while another is selected).
        let shown = matches!(self.run_picker.current(), Some((PickerTarget::Session { session_id: sid, .. }, _)) if Some(sid.as_str()) == session_id);
        let session_model = if shown {
            None
        } else {
            session_id
                .and_then(|sid| self.state.snapshot.all_sessions.iter().find(|s| s.id == sid))
                .and_then(|s| session_model_for(s, self.model_lists.models(s.provider)))
        };
        let choice = self.run_choices.choice_for(
            self.db.as_ref(),
            &self.config,
            provider,
            session_id,
            session_model,
            self.run_picker.current(),
            self.model_lists.models(provider),
        );
        (choice, self.config.provider(provider).skip_permissions_headless)
    }

    /// Shows the selected session's choice in the run picker (or the next new session's), when that changed.
    /// True when it rebuilt the picker (its new widgets have no rects until the next layout).
    pub(crate) fn sync_run_picker(&mut self, ui: &mut Ui) -> bool {
        let selected = self.state.selected_session();
        let provider = self.state.active_composer_provider();
        self.model_lists.want(provider, &self.config);
        // Runs after every frame: the usual case (nothing changed) must not allocate.
        let ran = selected.map_or("", |s| s.model.as_str());
        if self.run_picker.shows_composer(selected, provider) && self.picker_model == ran {
            return false;
        }
        let target = PickerTarget::for_composer(selected, provider);
        let listed = self.model_lists.models(target.provider()).to_vec();
        // The model the session's transcript says it runs.
        let session_model = selected.filter(|s| s.provider == provider).and_then(|s| session_model_for(s, &listed));
        let choice = self.run_choices.shown_for(self.db.as_ref(), &self.config, &target, session_model, &listed);
        self.picker_model = ran.to_string();
        let defaults = RunChoices::defaults(&self.config, target.provider());
        self.run_picker.never_asks = self.config.provider(target.provider()).skip_permissions_headless;
        self.run_picker.show(ui, &mut self.state.pickers, target, choice, &defaults, &listed);
        self.follow_chosen_models(ui);
        if self.state.other_talk().is_none() {
            let offered = self.state.offered_providers();
            let quota = self.state.counting_quota();
            self.run_picker.offer(&mut self.state.pickers, offered, |p| crate::ui::left_of(&quota, p));
        }
        true
    }

    /// What each provider has left, as the model list says it.
    fn lefts(&self) -> Vec<Option<f64>> {
        let quota = self.state.counting_quota();
        self.state.offered_providers().into_iter().map(|p| crate::ui::left_of(&quota, p)).collect()
    }

    /// The plans' numbers are those of the models picked beside the composer. True when that changed one.
    fn follow_chosen_models(&mut self, ui: &mut Ui) -> bool {
        let mut chosen = self.run_choices.picked_models();
        if let Some((target, RunChoice { model: Some(model), .. })) = self.run_picker.current() {
            chosen.insert(target.provider(), model.clone());
        }
        if chosen == self.state.chosen_models {
            return false;
        }
        let before = self.lefts();
        self.state.chosen_models = chosen;
        if self.lefts() == before {
            return false;
        }
        self.state.refresh_kpis(ui, &self.ids);
        true
    }

    /// After a frame: lets the run picker give the "Sending to" label room (`RunPicker::fit_row`). A picker just
    /// rebuilt is laid out first, at the zoom, so the fit reads real widths and not empty rects.
    pub(crate) fn fit_run_picker(&mut self, ui: &mut Ui, rebuilt: bool) {
        if rebuilt {
            self.zoom_pass.sync(ui);
            ui.layout();
        }
        if self.run_picker.fit_row(ui) {
            self.zoom_pass.sync(ui);
            ui.layout();
            ui.damage_all();
        }
    }

    pub(crate) fn on_run_choice_edited(&mut self, ui: &mut Ui, choice: RunChoice) {
        let Some(target) = self.run_picker.target().cloned() else { return };
        let ran = self.state.selected_session().filter(|s| target.is_for_composer(Some(*s), s.provider));
        let ran = ran.and_then(|s| session_model_for(s, self.model_lists.models(s.provider)));
        self.give_running_mode(ui, choice.mode);
        if let Err(e) = self.run_choices.edited(self.db.as_ref(), &target, choice, ran.as_deref()) {
            self.state.toast = Some(format!("Could not keep this session's model choice: {e}"));
            self.state.refresh_banner(ui, &self.ids);
        }
        // Another model may take other effort levels: the next frame shows its own.
        let other_number = self.follow_chosen_models(ui);
        if other_number || self.run_picker.has_other_levels(self.model_lists.models(target.provider())) {
            self.run_picker.forget();
        }
    }

    /// The answer being written goes on in `mode` too. Auto also says yes to what it waits for: it was asked on screen,
    /// and picking Auto is the answer to it.
    fn give_running_mode(&mut self, ui: &mut Ui, mode: RunMode) {
        let selected = self.state.selected_session_id.clone();
        let Some((key, took)) = self.state.runs.set_mode(selected.as_deref(), mode) else { return };
        self.run_choices.mode_of_new_session(&key, mode);
        self.state.toast = Some(match (mode, took) {
            (_, false) => "This answer goes on as it began. The new choice counts from your next message.".into(),
            (RunMode::Default, true) => "It asks you again from its next step on.".into(),
            (RunMode::Auto, true) => "Auto from now on, for this answer too.".into(),
            (RunMode::Plan, true) => "It changes nothing more until you agree to a plan.".into(),
        });
        self.state.refresh_banner(ui, &self.ids);
        self.refresh_run_views(ui);
        self.state.refresh_question_panel(ui, &mut self.ids);
    }

    pub(crate) fn spawn_snapshot_refresh(&mut self) {
        if self.snapshot_in_flight {
            return;
        }
        self.snapshot_in_flight = true;
        let paths = self.paths.clone();
        let tx = self.snapshot_tx.clone();
        thread::spawn(move || {
            let _ = tx.send(scan(&paths));
        });
    }

    /// While the person searches, or looks at the filters or the archive: reads the conversations the list leaves out.
    pub(crate) fn look_further(&mut self, ui: &mut Ui) {
        if !self.state.looks_further(&self.ids) {
            (self.state.older, self.older_rx) = (None, None);
            return;
        }
        if self.state.older.is_some() {
            return;
        }
        let paths = &self.paths;
        let rx = self.older_rx.get_or_insert_with(|| {
            let (tx, rx) = mpsc::channel();
            let paths = paths.clone();
            thread::spawn(move || tx.send(HearthDb::open(&paths).and_then(|db| db.all_conversations()).unwrap_or_default()));
            rx
        });
        let mut found = match rx.try_recv() {
            Ok(found) => found,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Vec::new(),
        };
        self.older_rx = None;
        self.model_lists.name_sessions(&mut found);
        self.state.add_older(ui, &mut self.ids, found);
    }

    pub(crate) fn spawn_quota_refresh(&mut self, ui: &mut Ui) {
        if self.quota_in_flight {
            return;
        }
        self.quota_in_flight = true;
        self.state.toast = Some(ASKING_QUOTA.into());
        self.state.refresh_banner(ui, &self.ids);
        let paths = self.paths.clone();
        let tx = self.quota_tx.clone();
        thread::spawn(move || {
            let _ = tx.send(hearth_core::provider_limits::refresh_all(&paths));
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn persist_enqueue(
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

    pub(crate) fn delete_persisted_queue_id(&self, qid: i64) {
        if let Some(db) = &self.db {
            let _ = db.delete_queued_message(qid);
        }
    }

    pub(crate) fn handle_copy_session_id(&mut self, ui: &mut Ui) {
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

    /// Reads what the person sent from Hearth and recent cross-agent mail in the last week, for the inline feed.
    pub(crate) fn sync_sent_mail(&mut self) {
        let since = chrono::Utc::now() - chrono::Duration::days(7);
        let sent = self.db.as_ref().and_then(|d| d.person_messages(since).ok()).unwrap_or_default();
        self.state.set_sent_mail(sent);
        let agent = self.db.as_ref().and_then(|d| d.recent_agent_mail(since, 400).ok()).unwrap_or_default();
        self.state.set_agent_mail(agent);
    }

    pub(crate) fn handle_copy_markdown(&mut self, ui: &mut Ui) {
        let Some(sel) = self.state.selected_session().cloned() else {
            return;
        };
        let md = crate::format::format_session_markdown(&sel);
        match copy_to_clipboard(&md) {
            Ok(()) => {
                self.state.toast = Some("Copied session transcript as Markdown".into());
            }
            Err(e) => {
                self.state.toast = Some(format!("Copy failed: {e}"));
            }
        }
        self.state.refresh_banner(ui, &self.ids);
    }

    pub(crate) fn handle_toggle_pin_session(&mut self, ui: &mut Ui) {
        if let Some(id) = self.state.selected_session().map(|s| s.id.clone()) {
            self.toggle_pin(ui, &id);
        }
    }

    /// Writes to hearth.db, opened here when that failed at the start. A change that cannot be kept is said and not shown.
    pub(crate) fn keep(&mut self, ui: &mut Ui, write: impl FnOnce(&HearthDb) -> Result<(), String>) -> bool {
        let db = match self.db.take() {
            Some(db) => Ok(db),
            None => HearthDb::open(&self.paths),
        };
        let kept = db.and_then(|db| write(self.db.insert(db)));
        if let Err(e) = &kept {
            self.state.toast = Some(format!("Not saved, try again: {e}"));
            self.state.refresh_banner(ui, &self.ids);
        }
        kept.is_ok()
    }

    pub(crate) fn toggle_pin(&mut self, ui: &mut Ui, session_id: &str) {
        let Some(sel) = self.state.snapshot.find_session(session_id).cloned() else {
            return;
        };
        let next = !sel.pinned;
        if !self.keep(ui, |db| db.set_session_pinned(&sel.id, next)) {
            return;
        }
        self.state.toast = Some(if next {
            format!("Pinned session {}.", sel.short_id())
        } else {
            format!("Unpinned session {}.", sel.short_id())
        });
        self.state
            .update_session_prefs_local(ui, &mut self.ids, &sel.id, Some(next), None, None);
    }

    pub(crate) fn toggle_archive(&mut self, ui: &mut Ui, session_id: &str) {
        let Some(sel) = self.state.snapshot.find_session(session_id).cloned() else {
            return;
        };
        let next = !sel.archived;
        if !self.keep(ui, |db| db.set_session_archived(&sel.id, next)) {
            return;
        }
        self.state.toast = Some(if next {
            format!("Archived session {}. {SEE_ARCHIVED}", sel.short_id())
        } else {
            format!("Restored session {} from archive.", sel.short_id())
        });
        self.state
            .update_session_prefs_local(ui, &mut self.ids, &sel.id, None, Some(next), None);
    }

    pub(crate) fn handle_toggle_archive_session(&mut self, ui: &mut Ui) {
        if let Some(id) = self.state.selected_session().map(|s| s.id.clone()) {
            self.toggle_archive(ui, &id);
        }
    }

    pub(crate) fn handle_save_session_notes(&mut self, ui: &mut Ui) {
        let Some(sel) = self.state.selected_session().cloned() else {
            return;
        };
        let notes = ui.field_text(self.ids.aux_notes_field).trim().to_string();
        if !self.keep(ui, |db| db.set_session_notes(&sel.id, &notes)) {
            return;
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

    /// How many jobs ended today, read from hearth.db once after each one ends: the service sends only the last few.
    fn count_ended_today(&mut self) {
        let Some(status) = &self.state.anvil_status else { return };
        let day = chrono::Local::now().date_naive();
        let last = status.slots.iter().filter(|v| v.slot.ended_at.is_some()).max_by_key(|v| v.slot.ended_at).map(|v| v.slot.id);
        if self.state.ended_today.is_some_and(|e| (e.day, e.last) == (day, last)) {
            return;
        }
        let midnight = day.and_time(chrono::NaiveTime::MIN).and_local_timezone(chrono::Local).earliest();
        let count = self.db.as_ref().zip(midnight).and_then(|(db, from)| db.count_finished_anvil_slots(from.to_utc()).ok());
        self.state.ended_today = count.map(|count| crate::ui::EndedToday { day, last, count });
    }

    pub(crate) fn drain_background(&mut self, ui: &mut Ui) {
        let mut latest_snap = None;
        let mut latest_anvil = None;
        let mut gone = false;
        while let Ok(ev) = self.serve_rx.try_recv() {
            match ev {
                ServeEvent::Update { snapshot, anvil } => {
                    self.serve_connected = true;
                    gone = false;
                    if let Some(st) = anvil {
                        latest_anvil = Some(st);
                    }
                    if let Some(s) = snapshot {
                        latest_snap = Some(s);
                    }
                }
                ServeEvent::Disconnected => {
                    self.serve_connected = false;
                    (latest_anvil, gone) = (None, true);
                }
            }
        }
        while let Ok(s) = self.snapshot_rx.try_recv() {
            latest_snap = Some(s);
            self.snapshot_in_flight = false;
        }
        // Without the service nobody knows how its jobs go on: none is shown as running.
        if latest_anvil.is_some() || (gone && self.state.anvil_status.is_some()) {
            let before = self.state.inspector_queue_key();
            self.state.anvil_status = latest_anvil;
            self.count_ended_today();
            if latest_snap.is_none() {
                // The job that held the lock may have ended.
                self.state.snapshot.build_lock = hearth_core::serve::effective_build_lock(&self.paths, self.ledger.read_build_lock());
                if let Some(ref st) = self.state.anvil_status {
                    crate::serve_follow::overlay_anvil_status(&mut self.state.snapshot, st);
                }
                self.state.refresh_kpis(ui, &self.ids);
                self.state.refresh_sidebar_threads(ui, &mut self.ids);
                if self.state.view == ViewMode::Claims {
                    self.state.refresh_lock_line(ui, &self.ids);
                } else if self.state.view == ViewMode::Anvil {
                    self.state.refresh_anvil_view(ui, &mut self.ids);
                } else if self.state.view == ViewMode::Focus && self.state.inspector_queue_key() != before {
                    self.state.refresh_aux_pane(ui, &mut self.ids);
                }
            }
        }
        if let Some(mut snap) = latest_snap {
            if let Some(ref st) = self.state.anvil_status {
                crate::serve_follow::overlay_anvil_status(&mut snap, st);
            }
            // Who handed work to whom lives in hearth.db: read it once per refresh, not per frame.
            let links = self.db.as_ref().and_then(|d| d.open_delegations().ok()).unwrap_or_default();
            self.state.set_delegations(links);
            self.state.set_started(self.db.as_ref().and_then(|d| d.started_sessions().ok()).unwrap_or_default());
            self.sync_sent_mail();
            self.model_lists.name_sessions(&mut snap.all_sessions);
            let before = self.lefts();
            self.state.apply_snapshot(ui, &mut self.ids, snap);
            // The model list names what each provider has left; an open one is left alone.
            if self.lefts() != before && self.state.pickers.shown_owner().is_none() {
                self.run_picker.forget();
            }
            self.refresh_first_projects(ui);
        }

        while let Ok(Refreshed { agy, claude }) = self.quota_rx.try_recv() {
            self.quota_in_flight = false;
            if self.state.toast.as_deref() == Some(ASKING_QUOTA) {
                self.state.toast = None;
            }
            let now = chrono::Utc::now();
            let snap = &mut self.state.snapshot;
            // Each provider's new reading takes the old one's place; one that gave none keeps what it had.
            if let Some(Ok(buckets)) = &agy {
                snap.quota.retain(|b| b.provider != Provider::Google);
                snap.quota.splice(0..0, buckets.iter().cloned());
            }
            if let Some(Ok(())) = &claude {
                let buckets = hearth_core::compute_claude_usage_buckets(&snap.all_sessions, now, &self.paths.hearth_state_dir);
                snap.quota.retain(|b| b.provider != Provider::Anthropic);
                snap.quota.extend(buckets);
            }
            let failed = [
                (Provider::Google, agy.as_ref().and_then(|r| r.as_ref().err())),
                (Provider::Anthropic, claude.as_ref().and_then(|r| r.as_ref().err())),
            ];
            self.state.quota_trouble = failed.into_iter().filter_map(|(p, why)| Some((p, why?.clone()))).collect();
            // A program just installed may take too long the first time.
            let asks_again = self.quota_again == Ok(None) && !self.state.quota_trouble.is_empty();
            if asks_again {
                self.quota_again = Ok(Some(std::time::Instant::now() + std::time::Duration::from_secs(20)));
            }
            let snap = &mut self.state.snapshot;
            snap.quota.retain(|b| matches!(b.provider, Provider::Google | Provider::Anthropic));
            snap.quota.extend(hearth_core::provider_limits::read(&self.paths, now));
            if let Some(Err(e)) = agy {
                // agy has no status command: a refused quota read is where a lost sign-in shows.
                let lower = e.to_lowercase();
                let signed_out = ["not signed in", "sign in", "not logged in", "login", "unauthenticated", "401"].iter().any(|w| lower.contains(w));
                // What is asked again by itself in a moment is no news yet.
                if signed_out {
                    self.state.toast = Some(format!("Antigravity is not signed in: Settings \u{2192} Assistants \u{2192} Sign In. ({e})"));
                } else if !asks_again {
                    self.state.toast = Some(format!("Antigravity's quota could not be read: {e}"));
                }
            } else if let Some(Err(e)) = claude.filter(|_| !asks_again) {
                self.state.toast = Some(format!("Claude's quota could not be read: {e}"));
            }
            // The model list names what each provider has left; an open one is left alone.
            if self.state.pickers.shown_owner().is_none() {
                self.run_picker.forget();
            }
            self.state.refresh_kpis(ui, &self.ids);
            self.state.refresh_charts_view(ui, &self.ids);
            self.state.refresh_banner(ui, &self.ids);
            // An open plans popover shows the new readings.
            self.state.refresh_open_plans_popover(ui, &mut self.ids);
        }

        let mut latest_diag = None;
        while let Ok(d) = self.diag_rx.try_recv() {
            latest_diag = Some(d);
            self.diag_in_flight = false;
        }
        if let Some(diag) = latest_diag {
            self.state.apply_diagnostics(ui, &self.ids, diag);
            self.offer_what_is_set_up(ui);
            if self
                .state
                .toast
                .as_deref()
                .is_some_and(|t| t.starts_with("Checking the assistants"))
            {
                self.state.toast = Some("The assistants were checked.".into());
                self.state.refresh_banner(ui, &self.ids);
            }
        }

        if let Some(lore) = self.lore_rx.try_iter().last() {
            self.lore_in_flight = false;
            self.state.diagnostics.lore_status = lore;
            if self.state.view == ViewMode::Settings {
                self.state.refresh_settings_diagnostics(ui, &self.ids);
                ui.damage_all();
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
            self.spawn_diagnostics_probe(ui, self.config.clone(), false);
        }

        if matches!(self.quota_again, Ok(Some(at)) if std::time::Instant::now() >= at) {
            self.quota_again = Err(());
            self.spawn_quota_refresh(ui);
        }

        self.drain_runs(ui);
        self.drain_picker(ui);
        self.drain_project_icons(ui);
        self.drain_pasted(ui);
        self.state.drain_thumbnails(ui, &self.ids);
        self.state.drain_history(ui, &mut self.ids);
        self.state.drain_bg_tasks(ui, &mut self.ids);
        self.state.drain_lightbox(ui, &self.ids);
    }

    /// What the runs did since the last look: words, tools, questions, ends.
    pub(crate) fn drain_runs(&mut self, ui: &mut Ui) {
        let drained = self.state.runs.drain();
        for (key, session_id) in &drained.learned {
            // The new session opens as soon as it has a name, not once its first answer is complete.
            // Only on its own page: someone who writes the next one must not find the message in this session.
            let its_page = self.state.runs.page.as_ref() == Some(key);
            if its_page && self.state.composing_new_session && self.state.selected_session_id.is_none() {
                self.state.page_became(session_id);
                self.state.runs.page = None;
            }
            if let Some(run) = self.state.runs.for_session(session_id).cloned() {
                self.state.session_begins(session_id, &run);
                if its_page && self.state.view == ViewMode::Focus {
                    self.state.refresh_inspector(ui, &mut self.ids);
                    self.state.refresh_aux_pane(ui, &mut self.ids);
                    self.state.refresh_topbar_breadcrumb(ui, &self.ids);
                }
            }
            self.on_continuation_learned(ui, key, session_id);
            if let Err(e) = self.run_choices.session_learned(self.db.as_ref(), key, session_id) {
                self.state.toast = Some(format!("Could not keep the new session's model choice: {e}"));
            }
        }
        let any_ended = !drained.ended.is_empty();
        let run_changed = drained.progressed || drained.rekeyed || any_ended;
        for ended in drained.ended {
            self.on_run_ended(ui, ended);
        }
        if any_ended || !drained.learned.is_empty() {
            self.spawn_snapshot_refresh();
        }
        if drained.heard && self.state.view == ViewMode::Focus {
            self.state.refresh_inspector(ui, &mut self.ids);
        }
        if any_ended || drained.rekeyed || drained.asks_changed {
            self.refresh_run_views(ui);
            self.state.refresh_question_panel(ui, &mut self.ids);
            self.state.refresh_permission_bar(ui, &self.ids);
        }
        if run_changed || !self.state.runs.is_empty() {
            self.state.refresh_banner(ui, &self.ids);
            if self.state.view == ViewMode::Focus {
                // Only the strip and the message being written: never the whole list.
                self.state.refresh_live_strip(ui, &self.ids);
                self.state.draw_live_answer(ui, &self.ids);
            }
        }
    }
}

/// Reads the transcripts, then gives the list as `hearth serve` gives it: the walk alone knows only the newest ones, and not
/// which are open in another app.
fn scan(paths: &HearthPaths) -> WorkspaceSnapshot {
    let walked = build_snapshot(paths);
    hearth_core::load_fast_snapshot(paths).unwrap_or(walked)
}

impl HearthApp {
    /// Ctrl+= (or Ctrl++), Ctrl+- and Ctrl+0: zoom in, out, and back to 100%.
    pub(crate) fn zoom_key(&mut self, ui: &mut Ui, key: hyperpane::widgets::Key, mods: hyperpane::widgets::Mods) -> bool {
        let Some(dir) = zoom_key_step(key, mods) else {
            return false;
        };
        self.set_ui_zoom(ui, crate::theme::zoom_step(self.chosen_zoom, dir));
        true
    }

    /// Applies zoom `z` (text now, geometry in the zoom pass at the end of the callback), saves it to
    /// config.json unless that file is broken, and says so in the status line.
    pub(crate) fn set_ui_zoom(&mut self, ui: &mut Ui, z: f32) {
        let z = crate::theme::clamp_zoom(z);
        self.chosen_zoom = z;
        self.apply_zoom(ui);
        let label = crate::theme::zoom_label(z);
        let in_force = crate::theme::zoom();
        let message = match save_config_guarded(&self.base_paths, |cfg| cfg.ui_zoom = z) {
            Ok((saved, _)) => {
                self.config.ui_zoom = saved.ui_zoom;
                self.state.config.ui_zoom = saved.ui_zoom;
                if in_force < z {
                    format!("Zoom {label} ({} fits this window)", crate::theme::zoom_label(in_force))
                } else {
                    format!("Zoom {label}")
                }
            }
            Err(err) => {
                self.state.set_config_parse_error(ui, &self.ids, Some(err));
                format!("Zoom {label} (not saved: config.json has a parse error)")
            }
        };
        self.state.show_setting(ui, &self.ids, crate::ui::SetKey::Zoom);
        self.notice = Some(Notice::new(&message, ZOOM_TOAST_FOR));
        self.state.toast = Some(message);
        self.state.refresh_banner(ui, &self.ids);
        ui.damage_all();
    }

    /// Closes every picker list, the composer's, Settings' and the diff panel's.
    pub(crate) fn close_all_pickers(&mut self, ui: &mut Ui) {
        self.state.pickers.close(ui);
        self.diff_panel.close_picker(ui);
        self.state.close_titlebar_popover(ui, &mut self.ids);
        self.state.close_filters(ui, &mut self.ids);
    }

    /// Closes any picker list, or Filters, that another overlay has opened above (see `HearthApp::settle`).
    pub(crate) fn close_covered_pickers(&mut self, ui: &mut Ui) {
        self.state.pickers.close_if_covered(ui);
        self.diff_panel.close_picker_if_covered(ui);
        if self.ids.filters.open.as_ref().is_some_and(|o| ui.top_overlay() != Some(o.overlay)) {
            self.state.close_filters(ui, &mut self.ids);
        }
    }

    /// Puts the zoom that fits the window in force (after a zoom change, and after every frame for a resize): text
    /// now, geometry through the zoom pass, and the feed rebuilt so its pre-measured paragraphs wrap again, keeping
    /// the reader where they were. Does nothing (and allocates nothing) while the zoom in force stays the same.
    pub(crate) fn apply_zoom(&mut self, ui: &mut Ui) {
        let z = crate::theme::fit_zoom(self.chosen_zoom, ui.size);
        let prose = crate::theme::clamp_prose(self.config.ui_text);
        let resized = prose != crate::theme::prose();
        if z == crate::theme::zoom() && !resized {
            return;
        }
        let list = self.ids.insp_messages_list;
        let place = feed_place(ui, list);
        // These are placed in window pixels for one zoom: close them rather than leave them adrift.
        self.state.close_titlebar_popover(ui, &mut self.ids);
        self.state.close_filters(ui, &mut self.ids);
        crate::theme::set_zoom(z);
        if resized {
            crate::theme::set_prose(prose);
            // What is written is as large as what is read.
            for field in [self.ids.composer, self.ids.chat.field] {
                if let hyperpane::widgets::Kind::Field(f) = &mut ui.nodes[field].kind {
                    f.size = prose;
                }
            }
            ui.text_scale_changed();
        }
        crate::zoom::apply_text_scale(ui, self.system_text_scale);
        self.fit_panels(ui);
        // Lay out at the new zoom first, so the rebuild measures the feed's new width: built once, at the right
        // width, and the resize check after the frame (`sync_feed_width_if_resized`) has nothing left to do.
        self.zoom_pass.sync(ui);
        ui.layout();
        self.state.refresh_inspector(ui, &mut self.ids);
        self.zoom_pass.sync(ui);
        ui.layout();
        restore_feed_place(ui, list, place);
        ui.damage_all();
    }

    /// On the 1 s tick: takes the notice in the status line away once there was time to read it.
    pub(crate) fn expire_notice(&mut self, ui: &mut Ui) {
        let Some(words) = &self.state.toast else {
            self.notice = None;
            return;
        };
        match &self.notice {
            Some(n) if n.words == *words && n.kept_at == words.as_ptr() => {
                if std::time::Instant::now() >= n.until {
                    (self.notice, self.state.toast) = (None, None);
                    self.state.refresh_banner(ui, &self.ids);
                }
            }
            _ => self.notice = Some(Notice::new(words, time_to_read(words))),
        }
    }
}

/// Where the feed is scrolled to, as a share of how far it can scroll (`None`: at the bottom, following).
fn feed_place(ui: &Ui, list: hyperpane::widgets::Id) -> Option<f32> {
    match ui.nodes[list].kind {
        hyperpane::widgets::Kind::List { scroll, content, .. } => {
            let max = (content - ui.nodes[list].rect.h).max(0.0);
            (max > 0.0 && scroll + 48.0 < max).then(|| scroll / max)
        }
        _ => None,
    }
}

/// Scrolls the feed back to `place` (see [`feed_place`]) once it has been laid out at the new zoom.
fn restore_feed_place(ui: &mut Ui, list: hyperpane::widgets::Id, place: Option<f32>) {
    let view_h = ui.nodes[list].rect.h;
    if let hyperpane::widgets::Kind::List { scroll, content, .. } = &mut ui.nodes[list].kind {
        let max = (*content - view_h).max(0.0);
        *scroll = place.map_or(max, |share| (share * max).round());
    }
    ui.mark_dirty(list);
}

/// The zoom step a key asks for: `+1`, `-1`, `0` (reset), or `None` for any other key.
pub(crate) fn zoom_key_step(key: hyperpane::widgets::Key, mods: hyperpane::widgets::Mods) -> Option<i32> {
    use hyperpane::widgets::Key;
    if !mods.ctrl || mods.alt {
        return None;
    }
    match key {
        Key::Punct('=') => Some(1),
        Key::Punct('-') if !mods.shift => Some(-1),
        Key::Digit(0) if !mods.shift => Some(0),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    pub(super) struct TempStateDir {
        pub(super) paths: HearthPaths,
    }

    impl TempStateDir {
        pub(super) fn new(tag: &str) -> Self {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "hearth-desktop-cfg-{tag}-{}-{n}",
                std::process::id()
            ));
            fs::create_dir_all(&dir).expect("create temp state dir");
            let paths = HearthPaths {
                agy_brain_dir: dir.join("agy"),
                claude_projects_dir: dir.join("claude"),
                hearth_state_dir: dir,
                code_roots: Vec::new(),
            };
            Self { paths }
        }
    }

    impl Drop for TempStateDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.paths.hearth_state_dir);
        }
    }

    #[test]
    fn the_zoom_is_saved_to_config_json_and_read_back_and_never_over_a_broken_file() {
        let tmp = TempStateDir::new("zoom");
        HearthConfig::default().save(&tmp.paths).expect("seed config");
        let (saved, _) = save_config_guarded(&tmp.paths, |cfg| cfg.ui_zoom = 1.2).expect("save zoom");
        assert_eq!(saved.ui_zoom, 1.2);
        assert_eq!(HearthConfig::load_strict(&tmp.paths).expect("reload").ui_zoom, 1.2);

        // A config.json from before the zoom existed reads as 100%.
        let cfg_path = HearthConfig::config_path(&tmp.paths);
        let mut raw: serde_json::Value = serde_json::from_str(&fs::read_to_string(&cfg_path).unwrap()).unwrap();
        raw.as_object_mut().unwrap().remove("ui_zoom");
        fs::write(&cfg_path, raw.to_string()).unwrap();
        assert_eq!(HearthConfig::load_strict(&tmp.paths).expect("old config").ui_zoom, 1.0);

        fs::write(&cfg_path, b"{ broken").unwrap();
        assert!(save_config_guarded(&tmp.paths, |cfg| cfg.ui_zoom = 1.3).is_err());
        assert_eq!(fs::read(&cfg_path).unwrap(), b"{ broken", "a broken config.json is left as it was");
    }

    #[test]
    fn a_sessions_model_comes_from_its_transcript_raw_id_or_not_at_all() {
        let tmp = TempStateDir::new("model-id");
        let transcript = tmp.paths.hearth_state_dir.join("transcript.jsonl");
        fs::write(&transcript, "{\"type\":\"PLANNER_RESPONSE\",\"model\":\"claude-opus-5-5-high\"}\n").unwrap();
        let agy = [hearth_core::ModelOption::new("claude-opus-5-5-high", "Claude Opus 5.5 (High)")];
        let mut s: hearth_core::SessionRecord = serde_json::from_value(serde_json::json!({
            "id": "agy-1", "provider": "google", "model": "Claude Opus 5.5", "title": "t", "repo": "r", "cwd": null,
            "branch": null, "status": {"kind": "idle"}, "last_role": "assistant", "last_message": "", "recent_messages": [],
            "started_at": null, "updated_at": null, "last_turn_secs": null, "active_secs": 0.0, "turn_count": 1,
            "tokens": {"input": 0, "output": 0, "thinking": 0, "cache_read": 0, "cache_creation": 0},
            "images": [], "source_path": transcript,
        }))
        .expect("a session record");
        assert_eq!(session_model_for(&s, &agy).as_deref(), Some("claude-opus-5-5-high"), "agy's own Claude id");
        // No transcript: the display name alone is not exact, so the defaults are shown and sent.
        s.source_path = None;
        assert_eq!(session_model_for(&s, &agy), None);
        // Claude Code's placeholder name is never sent as `--model Claude`.
        s.provider = Provider::Anthropic;
        s.model = "Claude".into();
        assert_eq!(session_model_for(&s, &[]), None);
    }

    /// A whole app over `snapshot`, its config.json in `tmp`, laid out in a `w`×`h` window.
    pub(super) fn test_app(tmp: &TempStateDir, snapshot: WorkspaceSnapshot, w: f32, h: f32) -> (Ui, HearthApp) {
        let config = HearthConfig::default();
        config.save(&tmp.paths).expect("seed config");
        let diag = SystemDiagnostics::default();
        let (mut ui, ids, state) = crate::ui::build_with_config(snapshot, config.clone(), diag, false);
        ui.size = (w, h);
        let (_serve_tx, serve_rx) = mpsc::channel();
        let (snapshot_tx, snapshot_rx) = mpsc::channel();
        let (quota_tx, quota_rx) = mpsc::channel();
        let (diag_tx, diag_rx) = mpsc::channel();
        let (mcp_tx, mcp_rx) = mpsc::channel();
        let app = HearthApp::new(
            tmp.paths.clone(), tmp.paths.clone(), config, None, ids, state, serve_rx, snapshot_tx, snapshot_rx,
            quota_tx, quota_rx, false, diag_tx, diag_rx, mcp_tx, mcp_rx,
        );
        (ui, app)
    }

    #[test]
    fn a_link_into_a_removed_copy_opens_the_projects_own_file() {
        let tmp = TempStateDir::new("copy-links");
        let (state, project) = (&tmp.paths.hearth_state_dir, tmp.paths.hearth_state_dir.join("pear"));
        fs::create_dir_all(&project).unwrap();
        fs::write(project.join("a.rs"), "one\ntwo\n").unwrap();
        let copy = state.join("worktrees").join("pear").join("agy-review-1-ab");
        let run = serde_json::json!({
            "run_id": "r", "timestamp": chrono::Utc::now(), "provider": Provider::Google, "session_id": "s", "repo": "pear", "tag": null,
            "model": "m", "prompt": "p", "response_preview": "", "status": "SUCCESS", "duration_secs": 2.0,
            "tokens": hearth_core::TokenUsage::default(), "images": [],
            "boxed": {"mode": "review", "worktree": copy.clone(), "source": project.clone()},
        });
        fs::write(tmp.paths.runs_ledger_path(), format!("{run}\n")).unwrap();
        let (mut ui, mut app) = test_app(&tmp, crate::ui::tests_fixtures::multi_repo_snapshot(), 1420.0, 860.0);
        let link = |file: &str| format!("file:///{}/{file}", copy.to_string_lossy().replace('\\', "/"));

        app.open_link(&mut ui, &link("a.rs#L2-L3"));
        let shown = &app.state.artifact_preview;
        assert_eq!((shown.open, shown.path.clone(), shown.line), (true, Some(project.join("a.rs")), Some(2)));

        app.state.close_artifact_preview(&mut ui, &app.ids);
        app.exec_artifact_action(&mut ui, "artifact_open", &copy.join("a.rs"), None);
        assert_eq!(app.state.artifact_preview.path, Some(project.join("a.rs")), "the same from the menu");

        app.state.close_artifact_preview(&mut ui, &app.ids);
        app.open_link(&mut ui, &link("gone.rs"));
        let said = app.state.toast.take().expect("why nothing opened");
        assert!(said.contains("temporary copy") && !said.contains("agy-review"), "{said}");
        app.exec_artifact_action(&mut ui, "artifact_open", &copy.join("gone.rs"), None);
        assert_eq!((app.state.toast.take(), app.state.artifact_preview.open), (Some(said), false));
    }

    #[test]
    fn a_search_and_the_archive_reach_conversations_that_the_list_leaves_out() {
        let tmp = TempStateDir::new("look-further");
        let mut snap = crate::ui::tests_fixtures::multi_repo_snapshot();
        let mut old = snap.all_sessions[0].clone();
        (old.id, old.title) = ("months-ago".into(), "The lighthouse plan".into());
        old.updated_at = Some(chrono::Utc::now() - chrono::Duration::days(60));
        snap.all_sessions.push(old);
        HearthDb::open(&tmp.paths).unwrap().sync_snapshot(&snap, &Default::default()).unwrap();
        snap.all_sessions.pop();
        let (mut ui, mut app) = test_app(&tmp, snap.clone(), 1420.0, 860.0);
        let listed = |app: &HearthApp| app.ids.thread_rows.iter().any(|r| r.2 == "months-ago");
        let read = |ui: &mut Ui, app: &mut HearthApp| {
            let until = Instant::now() + std::time::Duration::from_secs(10);
            app.look_further(ui);
            while app.older_rx.is_some() && Instant::now() < until {
                std::thread::sleep(std::time::Duration::from_millis(5));
                app.look_further(ui);
            }
        };
        read(&mut ui, &mut app);
        assert!(app.state.older.is_none(), "nothing is read before someone looks for it");
        app.state.set_search_query(&mut ui, &mut app.ids, "lighthouse".into());
        read(&mut ui, &mut app);
        assert!(listed(&app));
        // The next list leaves it out again: it stays while the search is on.
        app.state.apply_snapshot(&mut ui, &mut app.ids, snap.clone());
        assert!(listed(&app));
        app.state.set_search_query(&mut ui, &mut app.ids, String::new());
        read(&mut ui, &mut app);
        // Searched again before the next list came.
        app.state.set_search_query(&mut ui, &mut app.ids, "lighthouse".into());
        read(&mut ui, &mut app);
        app.state.apply_snapshot(&mut ui, &mut app.ids, snap.clone());
        assert!(listed(&app));
        app.state.set_search_query(&mut ui, &mut app.ids, String::new());
        read(&mut ui, &mut app);
        app.state.apply_snapshot(&mut ui, &mut app.ids, snap.clone());
        assert!(!listed(&app) && app.state.snapshot.find_session("months-ago").is_none());
        app.state.set_show(&mut ui, &mut app.ids, SessionShow::Archived);
        read(&mut ui, &mut app);
        assert!(listed(&app));
    }

    #[test]
    fn older_conversations_stay_in_the_list_when_an_answer_ends() {
        let tmp = TempStateDir::new("scan-older");
        let folder = tmp.paths.claude_projects_dir.join("D--code-tide");
        fs::create_dir_all(&folder).unwrap();
        let talk = |n: usize, minutes: i64| {
            let id = format!("00000000-0000-4000-8000-{n:012}");
            let at = (chrono::Utc::now() - chrono::Duration::minutes(minutes)).to_rfc3339();
            let line = |role: &str| format!(r#"{{"type":"{role}","sessionId":"{id}","timestamp":"{at}","message":{{"role":"{role}","content":"hello"}}}}"#) + "\n";
            fs::write(folder.join(format!("{id}.jsonl")), [line("user"), line("assistant")].concat().repeat(2)).unwrap();
        };
        talk(0, 600);
        assert_eq!(scan(&tmp.paths).all_sessions.len(), 1);
        std::thread::sleep(std::time::Duration::from_millis(50));
        (1..=125).for_each(|n| talk(n, 5));
        let listed = scan(&tmp.paths).all_sessions;
        assert!(listed.iter().any(|s| s.id.ends_with("-000000000000")), "{} listed", listed.len());
    }

    #[test]
    fn refreshing_agys_quota_keeps_claudes_on_screen() {
        let tmp = TempStateDir::new("hearth-quota-refresh");
        let bucket = |provider, id: &str, left| hearth_core::QuotaBucket {
            provider,
            group: "Plan".into(),
            id: id.into(),
            name: id.into(),
            window: "weekly".into(),
            remaining_fraction: left,
            reset_time: None,
            description: None,
        };
        let mut snap = crate::ui::tests_fixtures::sample_snapshot(tmp.paths.hearth_state_dir.join("x.png"));
        snap.quota = vec![bucket(Provider::Google, "agy", 0.9), bucket(Provider::Anthropic, "claude", 0.08)];
        let (mut ui, mut app) = test_app(&tmp, snap, 1400.0, 900.0);
        app.quota_tx.send(Refreshed { agy: Some(Ok(vec![bucket(Provider::Google, "agy", 0.5)])), claude: Some(Err("no answer".into())) }).unwrap();
        app.drain_background(&mut ui);
        let shown: Vec<_> = app.state.snapshot.quota.iter().map(|b| (b.id.as_str(), b.remaining_fraction)).collect();
        assert_eq!(shown, [("agy", 0.5), ("claude", 0.08)]);
        assert_eq!(app.state.toast, None, "asked once more before it is news");
        assert!(matches!(app.quota_again, Ok(Some(_))));
        app.quota_again = Err(());
        app.quota_tx.send(Refreshed { agy: None, claude: Some(Err("no answer".into())) }).unwrap();
        app.drain_background(&mut ui);
        assert_eq!(app.state.toast.as_deref(), Some("Claude's quota could not be read: no answer"));

        // Claude's new reading replaces the old one, whether or not agy answered.
        let usage = br#"{"five_hour":{"used_percentage":36.0},"seven_day":{"used_percentage":16.0}}"#;
        hearth_core::claude::write_claude_quota_snapshot(&tmp.paths.hearth_state_dir, usage, chrono::Utc::now()).unwrap();
        app.quota_tx.send(Refreshed { agy: Some(Err("busy".into())), claude: Some(Ok(())) }).unwrap();
        app.drain_background(&mut ui);
        let shown: Vec<_> = app.state.snapshot.quota.iter().map(|b| (b.id.as_str(), (b.remaining_fraction * 100.0).round())).collect();
        assert_eq!(shown, [("agy", 50.0), ("claude-5h", 64.0), ("claude-weekly", 84.0)]);
    }

    #[test]
    fn a_lock_goes_with_its_job_and_the_queue_with_the_service() {
        use hearth_core::anvil::{Budget, BudgetSummary, Load};
        let tmp = TempStateDir::new("lock-ends");
        // The snapshot names a holder whose job has ended since.
        let snap = crate::ui::tests_fixtures::sample_snapshot(tmp.paths.hearth_state_dir.join("x.png"));
        assert!(snap.build_lock.is_some());
        let (mut ui, mut app) = test_app(&tmp, snap, 1400.0, 900.0);
        let (tx, rx) = mpsc::channel();
        app.serve_rx = rx;
        let status = hearth_core::serve::StatusView {
            summary: BudgetSummary {
                budget: Budget { cores: 4, ram_mb: 8192 },
                in_use: Load { cores: 0, ram_mb: 0, disk_heavy: 0, exclusive: false, running: 0 },
                queued: 0,
                free_cores: 4,
                free_ram_mb: 8192,
            },
            slots: Vec::new(),
            unread: Vec::new(),
            holds: Vec::new(),
        };
        tx.send(ServeEvent::Update { snapshot: None, anvil: Some(status) }).unwrap();
        app.drain_background(&mut ui);
        assert!(app.state.snapshot.build_lock.is_none() && app.state.anvil_status.is_some());
        tx.send(ServeEvent::Disconnected).unwrap();
        app.drain_background(&mut ui);
        assert!(app.state.anvil_status.is_none(), "its last list is no news of now");
    }

    #[test]
    fn the_title_bar_and_the_model_list_say_the_same_of_a_plan() {
        let tmp = TempStateDir::new("same-number");
        let bucket = |group: &str, left| hearth_core::QuotaBucket {
            provider: Provider::Google,
            group: group.into(),
            id: group.into(),
            name: group.into(),
            window: "weekly".into(),
            remaining_fraction: left,
            reset_time: None,
            description: None,
        };
        let mut snap = crate::ui::tests_fixtures::multi_repo_snapshot();
        snap.quota = vec![bucket("Gemini Models", 0.67), bucket("Claude & GPT Models", 0.1)];
        let (mut ui, mut app) = test_app(&tmp, snap, 1400.0, 900.0);
        app.state.show_set_up(&mut ui, &app.ids, vec![Provider::Google]);
        app.state.selected_session_id = None;
        app.state.draft_provider = Provider::Google;
        for (model, left) in [("gemini-9-neon-high", 0.67), ("claude-opus-9-high", 0.1)] {
            let choice = RunChoice { model: Some(model.into()), ..RunChoices::defaults(&app.config, Provider::Google) };
            app.run_choices.edited(None, &PickerTarget::NewSession(Provider::Google), choice, None).unwrap();
            app.run_picker.forget();
            app.sync_run_picker(&mut ui);
            assert_eq!(app.lefts(), [Some(left)]);
            assert_eq!(ui.nodes[app.ids.titlebar.slots[0].text].text(), format!("{}%", (left * 100.0_f64).round()));
        }
    }

    #[test]
    fn a_handoff_to_a_plan_with_nothing_left_asks_first() {
        let tmp = TempStateDir::new("handoff-spent");
        let mut snap = crate::ui::tests_fixtures::multi_repo_snapshot();
        let from = snap.all_sessions.iter().find(|s| s.provider == Provider::Anthropic).expect("a Claude session").clone();
        snap.quota = vec![hearth_core::QuotaBucket {
            provider: Provider::Google,
            group: "Gemini Models".into(),
            id: "gemini-weekly".into(),
            name: "Weekly".into(),
            window: "weekly".into(),
            remaining_fraction: 0.0,
            reset_time: Some(chrono::Utc::now() + chrono::Duration::minutes(130)),
            description: None,
        }];
        let (mut ui, mut app) = test_app(&tmp, snap, 1400.0, 900.0);
        app.state.selected_session_id = Some(from.id.clone());
        ui.set_field_text(app.ids.composer, "Finish the tests");
        let asked = |app: &mut HearthApp| {
            let said = app.state.toast.take().unwrap_or_default();
            assert!(said.contains("Antigravity: week limit used up, resets in 2h") && said.contains("again"), "{said}");
            assert!(app.state.runs.is_empty(), "nothing started");
        };
        // With words in the composer too, and they stay there.
        app.handle_handoff(&mut ui);
        asked(&mut app);
        assert_eq!(ui.field_text(app.ids.composer), "Finish the tests");
        // The menu's: another session's yes is not this one's.
        app.handoff_armed = Some((Instant::now(), "another".into(), Provider::Google));
        app.handoff_session_to(&mut ui, &from.id, Provider::Google, None);
        asked(&mut app);
        // The same again goes on, once; a plan with room is not asked about.
        assert!(app.may_hand_off(&mut ui, &from, Provider::Google, None, false));
        assert!(!app.may_hand_off(&mut ui, &from, Provider::Google, None, false));
        app.handoff_armed = None;
        app.state.snapshot.quota[0].remaining_fraction = 0.5;
        assert!(app.may_hand_off(&mut ui, &from, Provider::Google, None, false));
        assert!(!app.may_hand_off(&mut ui, &from, Provider::Google, None, true), "asked with no words, as before");
    }

    #[test]
    fn a_notice_shows_while_an_agent_works_and_goes_once_it_was_read() {
        let tmp = TempStateDir::new("notice");
        let snap = crate::ui::tests_fixtures::sample_snapshot(tmp.paths.hearth_state_dir.join("x.png"));
        let (mut ui, mut app) = test_app(&tmp, snap, 1020.0, 640.0);
        let (_tx, rx) = mpsc::channel();
        let run = crate::runs::ActiveRun::new(Provider::Anthropic, "orchard".into(), Some("a".into()), hearth_core::RunControl::new());
        app.state.runs.start(run, rx);
        app.state.refresh_banner(&mut ui, &app.ids);
        let line = |ui: &Ui, app: &HearthApp| ui.nodes[app.ids.status_banner].text().to_string();
        assert!(line(&ui, &app).contains("orchard"), "{}", line(&ui, &app));

        let why = "Terminal error: Windows Terminal could not be started, and neither could PowerShell. Install one of them, then try again.";
        app.state.toast = Some(why.into());
        app.state.refresh_banner(&mut ui, &app.ids);
        assert_eq!(line(&ui, &app), why);
        // To look at it: set HEARTH_JOB_PICTURES to a folder.
        crate::ui::tests_jobs::picture(&mut ui, "notice-1020");
        ui.layout();
        let mut cut = Vec::new();
        crate::ui::tests_fixtures::cut_texts(&ui, app.ids.status_banner, &mut cut);
        assert!(cut.is_empty(), "{cut:?}");

        // What the providers have left comes in: that takes away only its own words.
        app.quota_tx.send(Refreshed { agy: None, claude: None }).unwrap();
        app.drain_background(&mut ui);
        assert_eq!(line(&ui, &app), why);
        let soon = Instant::now() + std::time::Duration::from_millis(11_500);
        app.expire_notice(&mut ui);
        app.expire_notice(&mut ui);
        assert_eq!(line(&ui, &app), why);
        let until = app.notice.as_ref().unwrap().until;
        assert!(until > soon, "time to read it");
        app.notice.as_mut().unwrap().until = Instant::now();
        // Said once more, it stays its full time again.
        app.state.toast = Some(why.into());
        app.expire_notice(&mut ui);
        assert_eq!(line(&ui, &app), why);
        app.notice.as_mut().unwrap().until = Instant::now();
        app.expire_notice(&mut ui);
        assert!(app.state.toast.is_none() && line(&ui, &app).contains("orchard"), "what runs shows again");

        app.state.toast = Some(ASKING_QUOTA.into());
        app.quota_tx.send(Refreshed { agy: None, claude: None }).unwrap();
        app.drain_background(&mut ui);
        assert_eq!(app.state.toast, None);
    }

    #[test]
    fn a_change_that_could_not_be_saved_is_said_and_not_shown() {
        let tmp = TempStateDir::new("not-saved");
        let snap = crate::ui::tests_fixtures::multi_repo_snapshot();
        let (mut ui, mut app) = test_app(&tmp, snap, 1420.0, 860.0);
        let id = "agy-lore-0002";
        app.state.open_session_in_focus(&mut ui, &mut app.ids, id.into());
        // A file stands where its folder should be: hearth.db cannot be opened.
        let blocked = tmp.paths.hearth_state_dir.join("blocked");
        fs::write(&blocked, b"").unwrap();
        app.paths.hearth_state_dir = blocked;
        let kept = |app: &HearthApp| {
            let s = app.state.snapshot.find_session(id).unwrap();
            (s.pinned, s.archived, s.notes.clone())
        };
        let before = kept(&app);
        ui.set_field_text(app.ids.aux_notes_field, "Remember this");
        for change in [HearthApp::handle_toggle_pin_session, HearthApp::handle_toggle_archive_session, HearthApp::handle_save_session_notes] {
            app.state.toast = None;
            change(&mut app, &mut ui);
            assert!(app.state.toast.as_deref().is_some_and(|t| t.starts_with("Not saved")), "{:?}", app.state.toast);
            assert_eq!(kept(&app), before);
        }
        // Once it can be opened, the same click saves.
        app.paths.hearth_state_dir = tmp.paths.hearth_state_dir.clone();
        app.handle_toggle_pin_session(&mut ui);
        assert!(kept(&app).0 && app.db.is_some(), "{:?}", app.state.toast);
    }

    #[test]
    fn filters_close_under_the_palette_and_at_another_zoom() {
        crate::theme::set_zoom(1.0);
        let tmp = TempStateDir::new("filters-close");
        let (mut ui, mut app) = test_app(&tmp, crate::ui::tests_fixtures::multi_repo_snapshot(), 1600.0, 1000.0);
        ui.layout();
        app.state.toggle_filters(&mut ui, &mut app.ids);
        app.settle(&mut ui);
        assert!(app.ids.filters.open.is_some());
        app.palette.open(&mut ui);
        app.settle(&mut ui);
        assert!(app.ids.filters.open.is_none() && app.palette.is_open(&ui));
        app.palette.close(&mut ui);
        app.state.toggle_filters(&mut ui, &mut app.ids);
        app.set_ui_zoom(&mut ui, 1.2);
        assert!(app.ids.filters.open.is_none());
        crate::theme::set_zoom(1.0);
        hyperpane::text::set_text_scale(1.0);
    }

    #[test]
    fn ctrl_comma_opens_settings() {
        use hyperpane::widgets::{Key, Mods};
        let tmp = TempStateDir::new("ctrl-comma");
        let (mut ui, app) = test_app(&tmp, crate::ui::tests_fixtures::multi_repo_snapshot(), 1420.0, 860.0);
        ui.focus(Some(app.ids.composer), true);
        let sent = ui.key(Key::Punct(','), Mods::CTRL, &mut crate::platform_os::WinClipboard);
        assert_eq!(sent, [hyperpane::widgets::UiEvent::Action(crate::ui::ACTION_VIEW_SETTINGS)]);
    }

    #[test]
    fn a_platform_is_added_with_its_key_and_removed_again() {
        let tmp = TempStateDir::new("add-platform");
        let snap = crate::ui::tests_fixtures::multi_repo_snapshot();
        let (mut ui, mut app) = test_app(&tmp, snap, 1400.0, 900.0);
        let keys = tmp.paths.hearth_state_dir.join("keys");
        let dir = keys.display().to_string();
        app.config = save_config_guarded(&tmp.paths, |c| c.keys_dir = Some(dir)).unwrap().0;
        app.state.config = app.config.clone();
        app.state.populate_settings_form(&mut ui, &app.ids);
        app.state.switch_view(&mut ui, &mut app.ids, ViewMode::Settings);
        let (name, url, key) = (app.ids.platforms.name, app.ids.platforms.url, app.ids.platforms.key);
        ui.set_field_text(name, "Desk Test");
        ui.set_field_text(url, "http://far.example/v1");
        ui.set_field_text(key, "sk-made-up");
        app.add_platform(&mut ui);
        assert!(app.config.platforms.is_empty() && !keys.exists(), "a key is not sent in the open");
        assert_eq!(ui.field_text(url), "http://far.example/v1", "what was typed stays, to be corrected");

        ui.set_field_text(url, "https://far.example/v1");
        app.add_platform(&mut ui);
        let on_disk = HearthConfig::load_strict(&tmp.paths).unwrap();
        assert_eq!(on_disk.platforms.len(), 1);
        assert!(!fs::read_to_string(HearthConfig::config_path(&tmp.paths)).unwrap().contains("sk-made-up"), "the config holds no key");
        assert!(keys.join("desk-test.env").is_file());
        assert_eq!(ui.field_text(key), "");
        let (_, provider) = app.ids.platforms.remove[0];
        assert_eq!(provider.label(), "Desk Test");

        // It is one of the providers to pick, and what it says about its models is told.
        assert!(app.state.offered_providers().contains(&provider));
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while app.state.toast.as_deref().is_some_and(|t| t.contains("Asking")) && std::time::Instant::now() < until {
            app.model_lists.poll();
            app.tell_platform_check(&mut ui);
        }
        assert!(app.state.toast.as_deref().is_some_and(|t| t.contains("did not answer")), "{:?}", app.state.toast);

        // Resetting every setting keeps it.
        app.reset_settings(&mut ui);
        assert_eq!(HearthConfig::load_strict(&tmp.paths).unwrap().platforms.len(), 1);
        assert_eq!(app.state.config.platforms.len(), 1);
        app.remove_platform(&mut ui, provider);
        assert!(HearthConfig::load_strict(&tmp.paths).unwrap().platforms.is_empty() && app.ids.platforms.remove.is_empty());
        // Its key goes in the background, and what came of it is said.
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !app.state.toast.as_deref().is_some_and(|t| t.contains("its key file if it has one")) {
            assert!(std::time::Instant::now() < until, "{:?}", app.state.toast);
            app.drain_setup(&mut ui);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(keys.join("desk-test.env").is_file(), "its key file is left alone");
    }

    #[test]
    fn a_first_start_shows_the_projects_and_keeps_the_choice() {
        let tmp = TempStateDir::new("first-projects");
        let snap = crate::ui::tests_fixtures::multi_repo_snapshot();
        let (mut ui, mut app) = test_app(&tmp, snap, 1400.0, 900.0);
        app.open_first_projects(&mut ui);
        assert!(app.projects.is_first(&ui) && !ui.nodes[app.ids.workspace_body].visible);
        assert!(ui.focused.is_some() && !ui.focus_visible, "nobody has used the keyboard yet");
        app.finish_projects(&mut ui, crate::project_picker::Outcome::Done(vec!["parrots".into()]));
        assert!(ui.nodes[app.ids.workspace_body].visible);
        assert!(app.state.is_hidden_project("Parrots"));
        assert_eq!(HearthConfig::load_strict(&tmp.paths).unwrap().hidden_projects, ["parrots"]);
        // Resetting every setting keeps it.
        app.reset_settings(&mut ui);
        assert_eq!(HearthConfig::load_strict(&tmp.paths).unwrap().hidden_projects, ["parrots"]);
        app.hide_project(&mut ui, "Lore");
        assert_eq!(HearthConfig::load_strict(&tmp.paths).unwrap().hidden_projects, ["lore", "parrots"]);
    }

    #[test]
    fn a_first_message_shows_at_once_and_stays_until_the_transcript_has_it() {
        let tmp = TempStateDir::new("first-message");
        let (mut ui, mut app) = test_app(&tmp, crate::ui::empty_snapshot(), 1400.0, 900.0);
        let said = |ui: &Ui, app: &HearthApp, words: &str| {
            let mut left = vec![app.ids.insp_messages_list];
            while let Some(id) = left.pop() {
                if ui.nodes[id].text().contains(words) {
                    return true;
                }
                left.extend(ui.nodes[id].children.iter().copied());
            }
            false
        };
        app.state.composing_new_session = true;
        let (tx, rx) = mpsc::channel();
        let mut run = crate::runs::ActiveRun::new(Provider::Anthropic, "orchard".into(), None, hearth_core::RunControl::new());
        run.prompt = "count the apples".into();
        app.state.runs.start(run, rx);
        app.state.refresh_inspector(&mut ui, &mut app.ids);
        assert!(said(&ui, &app, "count the apples"));
        assert!(!said(&ui, &app, "Your first message"));

        // A second message does not begin a second session.
        ui.set_field_text(app.ids.composer, "and the pears");
        app.handle_send_selected(&mut ui);
        assert_eq!((app.state.runs.len(), ui.field_text(app.ids.composer).as_ref()), (1, "and the pears"));

        tx.send(hearth_core::RunEvent::SessionKnown("s-new".into())).unwrap();
        app.drain_background(&mut ui);
        assert_eq!(app.state.selected_session_id.as_deref(), Some("s-new"), "it opens before the answer is complete");
        app.state.refresh_inspector(&mut ui, &mut app.ids);
        assert!(said(&ui, &app, "count the apples"), "not listed yet: still in view");

        tx.send(hearth_core::RunEvent::Delta("There are twelve.".into())).unwrap();
        tx.send(hearth_core::RunEvent::Failed("ended".into())).unwrap();
        app.drain_background(&mut ui);
        assert!(app.state.runs.is_empty() && said(&ui, &app, "count the apples") && said(&ui, &app, "There are twelve."));
    }

    #[test]
    fn a_run_that_ends_with_an_error_says_why_and_gives_the_message_back() {
        let tmp = TempStateDir::new("ended-with-error");
        let (mut ui, mut app) = test_app(&tmp, crate::ui::tests_fixtures::multi_repo_snapshot(), 1400.0, 900.0);
        let id = app.state.snapshot.all_sessions[0].id.clone();
        app.state.selected_session_id = Some(id.clone());
        let mut end = |app: &mut HearthApp, said: &str, words: &str| {
            let run = crate::runs::ActiveRun { prompt: "Draw a cherry".into(), stream_text: words.into(), parts: vec![words.into()], ..crate::runs::ActiveRun::new(Provider::Anthropic, "orchard".into(), Some(id.clone()), hearth_core::RunControl::new()) };
            let ledger = hearth_core::LedgerRun { response_preview: said.into(), ..crate::runs::tests::ledger_run(&id) };
            let ending = crate::runs::Ending::Finished { ledger, outcome: hearth_core::RunOutcome::Failed { exit_code: Some(1) } };
            app.on_run_ended(&mut ui, crate::runs::Ended { key: crate::runs::RunKey::Session(id.clone()), run, ending });
            let names: Vec<String> = ui.nodes[app.ids.insp_messages_list].children.iter().filter_map(|c| ui.name(*c).map(str::to_string)).collect();
            let box_text = ui.field_text(app.ids.composer).to_string();
            ui.set_field_text(app.ids.composer, "");
            (names.iter().filter(|n| n.contains(". ") && n.starts_with("Claude ")).cloned().collect::<Vec<_>>(), box_text)
        };
        let (said, back) = end(&mut app, "The provider is overloaded.", "");
        assert!(said.iter().any(|n| n == "Claude did not answer. The provider is overloaded."), "{said:?}");
        assert_eq!(back, "Draw a cherry");
        let (said, back) = end(&mut app, "Here is a", "Here is a cherry");
        assert!(said.iter().any(|n| n == "Claude stopped before the end. It ended with an error (exit 1) and gave no reason."), "{said:?}");
        assert_eq!(back, "", "it was being answered");
    }

    #[test]
    fn unsent_words_stay_with_the_session_they_were_written_for() {
        let tmp = TempStateDir::new("drafts");
        let (mut ui, mut app) = test_app(&tmp, crate::ui::tests_fixtures::multi_repo_snapshot(), 1400.0, 900.0);
        let (a, b) = (app.state.snapshot.all_sessions[0].id.clone(), app.state.snapshot.all_sessions[1].id.clone());
        let open = |app: &mut HearthApp, ui: &mut Ui, id: &str| {
            app.state.select_session(ui, &mut app.ids, id.to_string());
            app.state.keep_drafts(ui, &mut app.ids);
            (ui.field_text(app.ids.composer).to_string(), app.state.pending_attachments.len())
        };
        let new_page = |app: &mut HearthApp, ui: &mut Ui| {
            app.run_command(ui, keymap::Command::NewSession);
            ui.field_text(app.ids.composer).to_string()
        };
        assert_eq!(open(&mut app, &mut ui, &a), (String::new(), 0));
        ui.set_field_text(app.ids.composer, "for the first");
        app.state.pending_attachments.push("plum.png".into());
        assert_eq!(open(&mut app, &mut ui, &b), (String::new(), 0), "nothing of the first one's");
        ui.set_field_text(app.ids.composer, "for the second");
        assert_eq!(new_page(&mut app, &mut ui), "");
        ui.set_field_text(app.ids.composer, "for a new one");
        assert_eq!(open(&mut app, &mut ui, &a), ("for the first".into(), 1));
        assert_eq!(open(&mut app, &mut ui, &b), ("for the second".into(), 0));
        assert_eq!(new_page(&mut app, &mut ui), "for a new one");
        // The page becomes the session it began: what is written meanwhile stays in the box.
        ui.set_field_text(app.ids.composer, "and one more thing");
        app.state.page_became("s-new");
        app.state.keep_drafts(&mut ui, &mut app.ids);
        assert_eq!(ui.field_text(app.ids.composer), "and one more thing");
        // A turn that failed while another session was open: its row says so, and its words wait there.
        assert_eq!(open(&mut app, &mut ui, &a).0, "for the first");
        ui.set_field_text(app.ids.composer, "");
        open(&mut app, &mut ui, &b);
        let run = crate::runs::ActiveRun { prompt: "draw it".into(), ..crate::runs::ActiveRun::new(Provider::Anthropic, "orchard".into(), Some(a.clone()), hearth_core::RunControl::new()) };
        app.on_run_ended(&mut ui, crate::runs::Ended { key: crate::runs::RunKey::Session(a.clone()), run, ending: crate::runs::Ending::Failed("overloaded".into()) });
        assert!(app.state.failed_unseen.contains(&a));
        assert_eq!(ui.field_text(app.ids.composer), "for the second");
        assert_eq!(open(&mut app, &mut ui, &a), ("draw it".into(), 1), "beside the file that waited there");
        assert!(app.state.failed_unseen.is_empty(), "seen");
    }

    #[test]
    fn a_session_that_begins_or_fails_leaves_the_next_new_page_alone() {
        let tmp = TempStateDir::new("next-page");
        let (mut ui, mut app) = test_app(&tmp, crate::ui::tests_fixtures::multi_repo_snapshot(), 1400.0, 900.0);
        let begin = |app: &mut HearthApp, ui: &mut Ui, words: &str| {
            app.run_command(ui, keymap::Command::NewSession);
            let (tx, rx) = mpsc::channel();
            let run = crate::runs::ActiveRun { prompt: words.into(), ..crate::runs::ActiveRun::new(Provider::Anthropic, "orchard".into(), None, hearth_core::RunControl::new()) };
            app.state.runs.start(run, rx);
            tx
        };
        let six = begin(&mut app, &mut ui, "count the apples");
        let seven = begin(&mut app, &mut ui, "count the plums");
        app.run_command(&mut ui, keymap::Command::NewSession);
        ui.set_field_text(app.ids.composer, "and the pears");
        assert!(app.state.shown_run().is_none(), "an empty page shows no other run");
        six.send(hearth_core::RunEvent::SessionKnown("s-6".into())).unwrap();
        app.drain_runs(&mut ui);
        six.send(hearth_core::RunEvent::Failed("overloaded".into())).unwrap();
        seven.send(hearth_core::RunEvent::Failed("no such program".into())).unwrap();
        app.drain_runs(&mut ui);
        assert_eq!((app.state.selected_session_id.as_deref(), ui.field_text(app.ids.composer).as_ref()), (None, "and the pears"));
        assert!(app.state.composing_new_session && !app.state.failures.contains_key(&None) && app.state.failures.contains_key(&Some("s-6".into())));
        assert!(app.state.toast.as_deref().is_some_and(|t| t.contains("count the plums") && t.contains("no such program")), "{:?}", app.state.toast);
        // The message that never began comes back on the next empty page.
        ui.set_field_text(app.ids.composer, "");
        app.run_command(&mut ui, keymap::Command::NewSession);
        assert_eq!(ui.field_text(app.ids.composer), "count the plums");
        // Its own page does open.
        let eight = begin(&mut app, &mut ui, "count the cherries");
        eight.send(hearth_core::RunEvent::SessionKnown("s-8".into())).unwrap();
        app.drain_runs(&mut ui);
        assert_eq!(app.state.selected_session_id.as_deref(), Some("s-8"));
    }

    #[test]
    fn working_sessions_keep_their_places_and_count_while_they_are_quiet() {
        use hearth_core::SessionStatus::{Answering, Idle, Waiting};
        let tmp = TempStateDir::new("places");
        let now = chrono::Utc::now();
        // How many seconds ago each wrote last.
        let snap = |rows: &[(&str, hearth_core::SessionStatus, i64)]| {
            let mut snap = crate::ui::empty_snapshot();
            for (id, status, ago) in rows {
                let mut s = crate::ui::tests_fixtures::make_session(id, Provider::Anthropic, "orchard", "opus", id, "", status.clone(), 5);
                s.updated_at = Some(now - chrono::Duration::seconds(*ago));
                snap.all_sessions.push(s);
            }
            snap
        };
        let (mut ui, mut app) = test_app(&tmp, crate::ui::empty_snapshot(), 1400.0, 900.0);
        let order = |app: &HearthApp| app.state.snapshot.all_sessions.iter().map(|s| s.id.clone()).collect::<Vec<_>>().join(" ");
        app.state.apply_snapshot(&mut ui, &mut app.ids, snap(&[("a", Answering, 1), ("b", Answering, 2), ("c", Answering, 3), ("d", Idle, 0)]));
        assert_eq!(order(&app), "a b c d");
        app.state.apply_snapshot(&mut ui, &mut app.ids, snap(&[("c", Answering, 0), ("d", Idle, 0), ("b", Answering, 1), ("a", Answering, 9)]));
        assert_eq!(order(&app), "a b c d", "who wrote last does not matter while they work");
        // `a` runs from this window and has written nothing for a while.
        let (tx, rx) = mpsc::channel();
        app.state.runs.start(crate::runs::ActiveRun::new(Provider::Anthropic, "orchard".into(), Some("a".into()), hearth_core::RunControl::new()), rx);
        app.state.apply_snapshot(&mut ui, &mut app.ids, snap(&[("c", Answering, 0), ("d", Idle, 0), ("b", Answering, 1), ("a", Idle, 200)]));
        assert_eq!(order(&app), "a b c d");
        assert_eq!(app.state.running_sessions().len(), 3, "the title bar counts it");
        app.state.apply_snapshot(&mut ui, &mut app.ids, snap(&[("c", Waiting, 0), ("d", Idle, 0), ("b", Answering, 1), ("a", Idle, 200)]));
        assert_eq!(order(&app), "a b c d", "one that asks says so where it stands");
        drop(tx);
        app.drain_runs(&mut ui);
        assert!(app.state.runs.is_empty());
    }

    #[test]
    fn one_selector_picks_the_provider_and_its_model() {
        use crate::pickers::PickerOutcome;
        let tmp = TempStateDir::new("one-selector");
        let (mut ui, mut app) = test_app(&tmp, crate::ui::empty_snapshot(), 1400.0, 900.0);
        app.state.show_set_up(&mut ui, &app.ids, vec![Provider::Google, Provider::Anthropic]);
        let option = hearth_core::ModelOption::new;
        app.model_lists.set(Provider::Anthropic, vec![option("opus", "Opus 9"), option("sonnet", "Sonnet 9")]);
        app.model_lists.set(Provider::Google, vec![option("g-9-high", "G 9 (High)"), option("g-9-low", "G 9 (Low)"), option("neon-high", "Neon (High)")]);
        app.state.composing_new_session = true;
        app.state.draft_provider = Provider::Anthropic;
        app.sync_run_picker(&mut ui);
        ui.layout();
        let click = |ui: &mut Ui, app: &mut HearthApp, id| app.state.pickers.handle(ui, &hyperpane::widgets::UiEvent::Clicked(id));
        let trigger = app.run_picker.trigger().unwrap();
        click(&mut ui, &mut app, trigger);
        ui.layout();
        let (owners, more) = app.state.pickers.owner_rows();
        assert_eq!((owners.len(), app.state.pickers.shown_owner()), (2, Some(1)));
        let size = ui.nodes[app.state.pickers.open_overlay().unwrap()].rect;

        // Looking at the other one changes nothing yet, and the list keeps its place.
        assert_eq!(click(&mut ui, &mut app, owners[0]), PickerOutcome::Owner(trigger, 0));
        app.look_at_provider(&mut ui, 0);
        ui.layout();
        assert_eq!((app.state.draft_provider, app.state.pickers.shown_owner()), (Provider::Anthropic, Some(0)));
        assert_eq!(ui.nodes[app.state.pickers.open_overlay().unwrap()].rect, size);

        // Its model, found by the search: the session is that provider's now.
        app.state.pickers.typed(&mut ui, "neon");
        let search = ui.focused.unwrap();
        let PickerOutcome::ChangedOwner(_, 0, item) = app.state.pickers.handle(&mut ui, &hyperpane::widgets::UiEvent::Submit(search)) else { panic!("not picked") };
        app.pick_provider(&mut ui, item);
        assert_eq!(app.state.draft_provider, Provider::Google);
        assert_eq!(app.run_picker.current().unwrap().1.model.as_deref(), Some("neon-high"));
        assert_eq!(app.run_settings(Provider::Google, None).0.model.as_deref(), Some("neon-high"));

        // The way to set up another one closes the list.
        let trigger = app.run_picker.trigger().unwrap();
        click(&mut ui, &mut app, trigger);
        assert!(more.is_some());
        let more = app.state.pickers.owner_rows().1.unwrap();
        assert_eq!(click(&mut ui, &mut app, more), PickerOutcome::More(trigger));
        assert!(app.state.pickers.open_overlay().is_none());
    }

    #[test]
    fn a_chosen_folder_is_a_project_with_git_or_without() {
        let tmp = TempStateDir::new("kept-project");
        let (mut ui, mut app) = test_app(&tmp, crate::ui::empty_snapshot(), 1020.0, 640.0);
        assert!(app.state.is_other("Documents"));
        app.keep_project(&mut ui, "Documents");
        assert!(!app.state.is_other("documents"));
        assert_eq!(HearthConfig::load_strict(&tmp.paths).unwrap().kept_projects, ["Documents"]);
    }

    #[test]
    fn a_first_message_waits_for_a_folder_to_work_in() {
        let tmp = TempStateDir::new("first-folder");
        let (mut ui, mut app) = test_app(&tmp, crate::ui::empty_snapshot(), 1020.0, 640.0);
        app.state.composing_new_session = true;
        app.state.refresh_inspector(&mut ui, &mut app.ids);
        assert!(app.state.needs_folder() && ui.nodes[app.ids.btn_folder].visible);
        assert!(ui.nodes[app.ids.insp_target_label].text().ends_with("choose its folder"));
        ui.set_field_text(app.ids.composer, "hello");
        app.handle_new_session(&mut ui, Provider::Anthropic);
        assert!(app.folder_box.said(&ui).is_some_and(|s| s.starts_with("Your message goes")), "asked for first, and sent once there is one");
        assert_eq!(ui.field_text(app.ids.composer), "hello");
        let answer = |app: &mut HearthApp, folder: Option<PathBuf>| {
            let (tx, rx) = mpsc::channel();
            tx.send(folder).unwrap();
            app.folder_rx = Some((rx, false));
        };
        answer(&mut app, None);
        app.drain_folder(&mut ui);
        assert!(app.folder_rx.is_none() && app.state.needs_folder(), "cancelled: nothing changes");
        answer(&mut app, Some(tmp.paths.hearth_state_dir.join("orchard")));
        app.drain_folder(&mut ui);
        assert!(!app.state.needs_folder());
        assert_eq!(ui.nodes[app.ids.insp_target_label].text(), "Starting new session in orchard with Claude");
        assert_eq!(ui.field_text(app.ids.composer), "hello");
    }

    #[test]
    fn a_folder_is_typed_as_well_as_browsed_for() {
        let tmp = TempStateDir::new("typed-folder");
        let (mut ui, mut app) = test_app(&tmp, crate::ui::empty_snapshot(), 1020.0, 640.0);
        app.state.open_new_page();
        let folder = tmp.paths.hearth_state_dir.join("orchard");
        app.choose_folder(&mut ui, false);
        let mut write = |app: &mut HearthApp, text: &str| {
            let enter = app.folder_box.write(&mut ui, text).unwrap();
            assert!(app.on_folder_event(&mut ui, enter));
            app.folder_box.said(&ui)
        };
        assert_eq!(write(&mut app, &folder.display().to_string()), Some(format!("There is no folder {}.", folder.display())));
        std::fs::create_dir_all(&folder).unwrap();
        assert_eq!(write(&mut app, &format!("\"{}\"", folder.display())), None, "it closes");
        assert_eq!(app.state.active_repo_for_new_session(), ("orchard".to_string(), Some(folder)));
        assert_eq!(app.config.kept_projects, ["orchard"]);
    }

    /// A project folder with git and one commit.
    fn git_project(tmp: &TempStateDir, name: &str) -> PathBuf {
        let dir = tmp.paths.hearth_state_dir.join("code").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let g = |args: &[&str]| hearth_core::git::git(&dir, args).unwrap();
        g(&["init", "-q", "-b", "main"]);
        g(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "first"]);
        dir
    }

    #[test]
    fn a_new_session_with_a_worktree_starts_in_it_and_never_in_the_shared_folder() {
        let tmp = TempStateDir::new("own-worktree");
        let (mut ui, mut app) = test_app(&tmp, crate::ui::empty_snapshot(), 1400.0, 860.0);
        let project = git_project(&tmp, "tide");
        app.state.open_new_page();
        app.state.draft_folder = Some(project.clone());
        app.state.refresh_inspector(&mut ui, &mut app.ids);
        assert!(ui.nodes[app.ids.btn_own_worktree].visible);

        // Pressed before anything is written: nothing is made yet, and the form says what will be.
        app.handle_new_worktree(&mut ui);
        assert_eq!(ui.nodes[app.ids.insp_target_label].text(), "Starting new session in a worktree of tide with Antigravity");
        assert_eq!(ui.name(app.ids.btn_own_worktree), Some("Worktree of its own: on"));
        let shown = |ui: &Ui| ui.nodes.iter().filter(|n| n.text().contains("own copy of tide")).map(|n| ui.nodes[n.parent.unwrap()].visible).collect::<Vec<_>>();
        assert_eq!(shown(&ui), [true], "the message card says what it will be");
        assert!(!tmp.paths.hearth_state_dir.join("worktrees").exists());
        // It is made off the window's thread; until it is there the message stays in the box, and is not sent twice.
        let made = |ui: &mut Ui, app: &mut HearthApp| {
            assert!(app.making.is_some() && app.state.worktree_making);
            assert!(!ui.field_text(app.ids.composer).is_empty());
            app.handle_new_session(ui, Provider::Anthropic);
            assert!(app.state.toast.as_deref().unwrap().contains("still being made"));
            let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
            loop {
                if let Some((mut ready, here)) = app.made_sessions(ui) {
                    assert!(here || ready.is_empty());
                    return ready.pop();
                }
                assert!(std::time::Instant::now() < until, "never made");
                thread::sleep(std::time::Duration::from_millis(20));
            }
        };
        let mut send = |app: &mut HearthApp, text: &str| {
            app.state.draft_folder = Some(project.clone());
            ui.set_field_text(app.ids.composer, text);
            app.new_session_request(&mut ui, Provider::Anthropic).or_else(|| made(&mut ui, app))
        };
        let first = send(&mut app, "Fix the tide").unwrap();
        let its = first.cwd.unwrap();
        assert_eq!((first.repo.as_str(), its.file_name().unwrap().to_str()), ("tide", Some("fix-the-tide")));
        assert_eq!(hearth_core::git::git(&its, &["branch", "--show-current"]).unwrap(), "hearth/fix-the-tide");
        assert!(its.starts_with(&tmp.paths.hearth_state_dir) && its != project);

        // It was for that session: the next one works in the project's folder, unless it is chosen again.
        assert_eq!(send(&mut app, "Next").unwrap().cwd.as_ref(), Some(&project));
        app.state.own_worktree = true;
        let second = send(&mut app, "Fix the tide").unwrap().cwd.unwrap();
        assert_eq!(app.state.drafts.len(), 0);
        assert!(second.ends_with("fix-the-tide-2"), "the same words get a folder of their own: {}", second.display());

        // One that can not be made: nothing starts, and what was written stays.
        let broken = tmp.paths.hearth_state_dir.join("code").join("broken");
        std::fs::create_dir_all(broken.join(".git")).unwrap();
        app.state.draft_folder = Some(broken);
        app.state.own_worktree = true;
        ui.set_field_text(app.ids.composer, "Try");
        assert!(app.new_session_request(&mut ui, Provider::Anthropic).is_none());
        assert!(made(&mut ui, &mut app).is_none());
        assert!(app.state.toast.as_deref().unwrap().starts_with("Not sent"), "{:?}", app.state.toast);
        assert_eq!(ui.field_text(app.ids.composer), "Try");
        assert!(app.state.own_worktree);
    }

    #[test]
    fn a_worktree_that_is_ready_takes_no_page_and_no_words_from_the_person() {
        let tmp = TempStateDir::new("worktree-later");
        let (mut ui, mut app) = test_app(&tmp, crate::ui::tests_fixtures::multi_repo_snapshot(), 1400.0, 860.0);
        let open = app.state.selected_session_id.clone().unwrap();
        let project = git_project(&tmp, "tide");
        let begin = |ui: &mut Ui, app: &mut HearthApp, text: &str| {
            app.state.open_new_page();
            app.state.keep_drafts(ui, &mut app.ids);
            app.state.draft_folder = Some(project.clone());
            app.state.own_worktree = true;
            ui.set_field_text(app.ids.composer, text);
            assert!(app.new_session_request(ui, Provider::Anthropic).is_none());
        };
        let wait = |ui: &mut Ui, app: &mut HearthApp| {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
            loop {
                if let Some((ready, here)) = app.made_sessions(ui) {
                    return (ready.len(), here);
                }
                assert!(std::time::Instant::now() < until, "never made");
                thread::sleep(std::time::Duration::from_millis(20));
            }
        };
        // Another session was opened meanwhile: that one stays, and the words are not kept a second time.
        begin(&mut ui, &mut app, "First");
        app.state.select_session(&mut ui, &mut app.ids, open.clone());
        app.state.keep_drafts(&mut ui, &mut app.ids);
        assert_eq!(wait(&mut ui, &mut app), (1, false));
        assert_eq!((app.state.selected_session_id.as_ref(), app.state.drafts.get(&None)), (Some(&open), None));
        // Something else is being written by now: it stays in the box.
        begin(&mut ui, &mut app, "Second");
        ui.set_field_text(app.ids.composer, "Another thought");
        assert_eq!(wait(&mut ui, &mut app), (1, false));
        assert_eq!(ui.field_text(app.ids.composer), "Another thought");
    }

    #[test]
    fn what_a_turn_never_read_waits_for_the_next_one() {
        let tmp = TempStateDir::new("unheard");
        let (mut ui, mut app) = test_app(&tmp, crate::ui::tests_fixtures::multi_repo_snapshot(), 1400.0, 860.0);
        let id = app.state.selected_session_id.clone().unwrap();
        let mut run = crate::runs::ActiveRun::new(Provider::Anthropic, "tide".into(), Some(id.clone()), hearth_core::RunControl::new());
        let said = |text: &str, heard| crate::runs::Said { id: text.into(), text: text.into(), at: chrono::Utc::now(), heard };
        run.said = vec![said("Read", true), said("Not read", false)];
        app.keep_unheard(&mut ui, Some(&id), &run);
        let waiting: Vec<_> = app.state.message_queue.iter().map(|q| (q.prompt.as_str(), q.session_id.as_deref())).collect();
        assert_eq!(waiting, [("Not read", Some(id.as_str()))]);
    }

    #[test]
    fn after_a_stop_or_a_refusal_nothing_starts_and_no_word_is_lost() {
        use hearth_core::RunOutcome::{Failed, StoppedByUser};
        for (outcome, sent_into_it) in [(StoppedByUser, true), (Failed { exit_code: Some(1) }, false)] {
            let tmp = TempStateDir::new("nothing-starts");
            let (mut ui, mut app) = test_app(&tmp, crate::ui::tests_fixtures::multi_repo_snapshot(), 1400.0, 860.0);
            let id = app.state.selected_session_id.clone().unwrap();
            app.persist_enqueue(&mut ui, Provider::Anthropic, Some(id.clone()), "tide".into(), None, "Queued".into(), Vec::new());
            ui.set_field_text(app.ids.composer, "Half a thought");
            let mut run = crate::runs::ActiveRun::new(Provider::Anthropic, "tide".into(), Some(id.clone()), hearth_core::RunControl::new());
            run.prompt = "Asked".into();
            if sent_into_it {
                run.said = vec![crate::runs::Said { id: "1".into(), text: "Sent into it".into(), at: chrono::Utc::now(), heard: false }];
            }
            let ledger = hearth_core::LedgerRun { response_preview: "Your limit is reached.".into(), ..crate::runs::tests::ledger_run(&id) };
            let ending = crate::runs::Ending::Finished { ledger, outcome };
            app.on_run_ended(&mut ui, crate::runs::Ended { key: crate::runs::RunKey::Session(id.clone()), run, ending });
            assert!(app.state.runs.is_empty(), "nothing starts by itself");
            let waiting: Vec<_> = app.state.message_queue.iter().map(|q| q.prompt.as_str()).collect();
            assert_eq!(waiting, ["Queued"]);
            let head = ui.nodes[ui.nodes[app.ids.queue_tray].children[0]].text().to_string();
            let (back, says) = match sent_into_it {
                true => ("Asked\n\nSent into it\n\nHalf a thought", "Send Now sends it"),
                false => ("Asked\n\nHalf a thought", "not sent: Your limit is reached."),
            };
            assert_eq!(ui.field_text(app.ids.composer), back);
            assert!(head.contains(says), "{head}");
        }
    }

    #[test]
    fn a_new_session_is_in_the_list_and_open_as_soon_as_it_has_a_name() {
        let tmp = TempStateDir::new("at-once");
        let (mut ui, mut app) = test_app(&tmp, crate::ui::tests_fixtures::multi_repo_snapshot(), 1400.0, 900.0);
        let before = app.state.snapshot.clone();
        app.run_command(&mut ui, keymap::Command::NewSession);
        assert!(ui.nodes[app.ids.btn_folder].visible);
        let (tx, rx) = mpsc::channel();
        let mut run = crate::runs::ActiveRun::new(Provider::Anthropic, "tide".into(), None, hearth_core::RunControl::new());
        run.prompt = "count the apples".into();
        app.state.runs.start(run, rx);
        app.state.refresh_inspector(&mut ui, &mut app.ids);
        let choices = |ui: &Ui, app: &HearthApp| [app.ids.btn_folder, app.ids.btn_own_worktree, app.ids.btn_race_both].map(|b| ui.nodes[b].visible);
        assert_eq!(choices(&ui, &app), [false; 3], "sent: nothing is left to choose");
        assert_eq!(ui.nodes[app.ids.insp_target_label].text(), "tide · starting with Claude");
        tx.send(hearth_core::RunEvent::SessionKnown("s-new".into())).unwrap();
        app.drain_runs(&mut ui);
        let listed = |app: &HearthApp| app.ids.thread_rows.iter().any(|(_, _, id)| id == "s-new");
        assert!(listed(&app));
        assert_eq!(app.state.selected_session().map(|s| s.title.as_str()), Some("count the apples"));
        assert_eq!(choices(&ui, &app), [false; 3]);
        // A look at the disk that began before its transcript was there.
        app.state.apply_snapshot(&mut ui, &mut app.ids, before);
        assert!(listed(&app) && app.state.selected_session_id.as_deref() == Some("s-new"));
    }

    #[test]
    fn what_is_not_sent_is_there_when_hearth_opens_again() {
        let tmp = TempStateDir::new("kept-drafts");
        let snapshot = crate::ui::tests_fixtures::multi_repo_snapshot();
        let (a, b) = (snapshot.all_sessions[0].id.clone(), snapshot.all_sessions[1].id.clone());
        let file = tmp.paths.hearth_state_dir.join("unsent.json");
        let begin = |on: &str| {
            let (mut ui, mut app) = test_app(&tmp, snapshot.clone(), 1400.0, 900.0);
            app.state.select_session(&mut ui, &mut app.ids, on.to_string());
            app.state.keep_drafts(&mut ui, &mut app.ids);
            (ui, app)
        };
        let (mut ui, mut app) = begin(&a);
        ui.set_field_text(app.ids.composer, "for the first");
        app.state.pending_attachments.push("plum.png".into());
        app.run_command(&mut ui, keymap::Command::NewSession);
        ui.set_field_text(app.ids.composer, "for a new one");
        app.save_drafts_now(&ui);
        drop((ui, app));

        let (mut ui, mut app) = begin(&a);
        assert_eq!((ui.field_text(app.ids.composer).as_ref(), app.state.pending_attachments.clone()), ("for the first", vec![PathBuf::from("plum.png")]));
        app.state.select_session(&mut ui, &mut app.ids, b.clone());
        app.state.keep_drafts(&mut ui, &mut app.ids);
        assert_eq!(ui.field_text(app.ids.composer), "");
        app.run_command(&mut ui, keymap::Command::NewSession);
        assert_eq!(ui.field_text(app.ids.composer), "for a new one");
        // Sent or cleared, nothing of it stays on the disk.
        ui.set_field_text(app.ids.composer, "");
        app.state.select_session(&mut ui, &mut app.ids, a.clone());
        app.state.keep_drafts(&mut ui, &mut app.ids);
        ui.set_field_text(app.ids.composer, "");
        app.state.clear_attachments(&mut ui, &mut app.ids);
        assert!(file.is_file());
        app.save_drafts_now(&ui);
        assert!(!file.exists());
    }

    /// Takes in git's answers until none is on its way.
    fn wait_for_git(ui: &mut Ui, app: &mut HearthApp) {
        let until = Instant::now() + std::time::Duration::from_secs(30);
        while app.turn_watch.waiting > 0 {
            assert!(Instant::now() < until, "git did not answer");
            std::thread::sleep(std::time::Duration::from_millis(5));
            app.drain_turns(ui);
        }
    }

    /// Waits until the files are noted as they are before the agent writes.
    fn wait_for_note(dir: &Path) {
        let until = Instant::now() + std::time::Duration::from_secs(20);
        while !std::fs::read(dir.join("before.json")).is_ok_and(|note| note.ends_with(b"}")) {
            assert!(Instant::now() < until, "the files were not noted");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn a_worktrees_answer_gets_its_card_and_its_work_goes_into_main() {
        use crate::ui::{LandState, TurnButton};
        let tmp = TempStateDir::new("bring-in");
        let (mut ui, mut app) = test_app(&tmp, crate::ui::tests_fixtures::multi_repo_snapshot(), 1400.0, 860.0);
        let id = app.state.selected_session_id.clone().unwrap();
        let project = git_project(&tmp, "tide");
        let g = |at: &Path, args: &[&str]| hearth_core::git::git(at, args).unwrap();
        for (k, v) in [("user.name", "t"), ("user.email", "t@t"), ("core.autocrlf", "false")] {
            g(&project, &["config", k, v]);
        }
        let work = tmp.paths.hearth_state_dir.join("work");
        g(&project, &["worktree", "add", "-q", "-b", "hearth/tide", work.to_str().unwrap()]);
        let session = app.state.snapshot.all_sessions.iter_mut().find(|s| s.id == id).unwrap();
        (session.cwd, session.status) = (Some(work.clone()), hearth_core::SessionStatus::Idle);
        let turn = |ui: &mut Ui, app: &mut HearthApp, text: &str| {
            let at = chrono::Utc::now();
            let noted = hearth_core::holder::new_held_dir(&tmp.paths).unwrap();
            app.turn_begins(at, Some(work.clone()), Some(&noted));
            // The agent writes after the files were noted, however long git needs on a busy PC.
            wait_for_note(&noted);
            std::fs::write(work.join("tide.txt"), text).unwrap();
            app.turn_ended(at, Some(&id));
            wait_for_git(ui, app);
        };
        let press = |ui: &mut Ui, app: &mut HearthApp, button| {
            app.handle_turn_click(ui, button);
            wait_for_git(ui, app);
        };
        let offered = |app: &HearthApp| app.ids.turn_buttons.iter().map(|b| b.1).collect::<Vec<_>>();

        turn(&mut ui, &mut app, "high\n");
        let kept = app.state.turns.of(&id).last().cloned().expect("the answer's changes");
        assert_eq!((kept.total, kept.into.as_deref()), ((1, 1, 0), Some("main")));
        assert_eq!(offered(&app), [TurnButton::See(kept.ended_at, None), TurnButton::Bring, TurnButton::See(kept.ended_at, Some(0))]);
        press(&mut ui, &mut app, TurnButton::Bring);
        assert!(offered(&app).contains(&TurnButton::Confirm));
        assert!(!project.join("tide.txt").exists(), "nothing before the yes");
        press(&mut ui, &mut app, TurnButton::Confirm);
        assert!(matches!(&app.state.bringing, Some((s, LandState::Done(_))) if *s == id), "{:?}", app.state.bringing);
        assert_eq!(std::fs::read_to_string(project.join("tide.txt")).unwrap(), "high\n");
        press(&mut ui, &mut app, TurnButton::NotNow);
        assert!(!offered(&app).contains(&TurnButton::Bring), "it is in main");

        // Both sides change the same line.
        turn(&mut ui, &mut app, "low\n");
        std::fs::write(project.join("tide.txt"), "ebb\n").unwrap();
        g(&project, &["commit", "-qam", "mine"]);
        press(&mut ui, &mut app, TurnButton::Bring);
        let offers = offered(&app);
        assert!(offers.contains(&TurnButton::Solve) && !offers.contains(&TurnButton::Confirm), "{offers:?}");
        press(&mut ui, &mut app, TurnButton::Confirm);
        assert_eq!(std::fs::read_to_string(project.join("tide.txt")).unwrap(), "ebb\n");

        // An answer that changed nothing gets no card.
        let cards = app.state.turns.of(&id).count();
        turn(&mut ui, &mut app, "low\n");
        assert_eq!(app.state.turns.of(&id).count(), cards);
    }

    #[test]
    fn an_answer_goes_on_in_the_next_window_and_keeps_its_card() {
        use hearth_core::holder::{new_held_dir, HeldTask, Noted};
        use hearth_core::{RunEvent, RunRequest};
        use std::io::Write;
        let tmp = TempStateDir::new("held");
        let snap = crate::ui::tests_fixtures::multi_repo_snapshot();
        let project = git_project(&tmp, "tide");
        std::fs::write(project.join("tide.txt"), "low\n").unwrap();
        let (_ui, mut first) = test_app(&tmp, snap.clone(), 1400.0, 860.0);
        let id = first.state.selected_session_id.clone().unwrap();

        // The first window sends, and is gone while the agent answers.
        let dir = new_held_dir(&tmp.paths).unwrap();
        let sent_at = chrono::Utc::now();
        first.turn_begins(sent_at, Some(project.clone()), Some(&dir));
        wait_for_note(&dir);
        drop(first);
        let request = RunRequest {
            provider: Provider::Anthropic,
            session_id: Some(id.clone()),
            repo: "tide".into(),
            cwd: Some(project.clone()),
            model: None,
            effort: None,
            mode: hearth_core::RunMode::Default,
            tag: None,
            prompt: "Raise the tide".into(),
            skip_permissions: false,
            handoff_from: None,
        };
        let task = HeldTask { request, answers: true, sent_at, model_shown: Some("Opus".into()) };
        std::fs::write(dir.join("task.json"), serde_json::to_string(&task).unwrap()).unwrap();
        let alive = std::fs::File::create(dir.join("alive.lock")).unwrap();
        alive.try_lock().unwrap();
        let mut log = std::fs::File::create(dir.join("log.jsonl")).unwrap();
        let mut note = |event| writeln!(log, "{}", serde_json::to_string(&Noted::Event(event)).unwrap()).unwrap();
        note(RunEvent::Delta("The tide ".into()));

        // The next window shows it as if it had been there all along.
        let (mut ui, mut app) = test_app(&tmp, snap, 1400.0, 860.0);
        app.take_up_held_runs(&mut ui);
        let run = app.state.runs.for_session(&id).expect("the answer that goes on");
        assert_eq!((run.stream_text.as_str(), run.prompt.as_str(), run.sent_at), ("The tide ", "Raise the tide", sent_at));
        assert!(run.control.is_held() && app.state.runs.ending_with_window() == 0);
        assert!(app.state.runs.page.is_none(), "no page of a new session opens for it");

        std::thread::sleep(std::time::Duration::from_millis(1100));
        std::fs::write(project.join("tide.txt"), "high\n").unwrap();
        note(RunEvent::Delta("is high".into()));
        let ledger = serde_json::from_value(serde_json::json!({
            "run_id": "r", "timestamp": sent_at, "provider": Provider::Anthropic, "session_id": id, "repo": "tide", "tag": null,
            "model": "m", "prompt": "Raise the tide", "response_preview": "", "status": "SUCCESS", "duration_secs": 2.0,
            "tokens": hearth_core::TokenUsage::default(), "images": [],
        }))
        .unwrap();
        note(RunEvent::Finished { run: ledger, outcome: hearth_core::RunOutcome::Completed });
        let until = Instant::now() + std::time::Duration::from_secs(20);
        while app.state.runs.for_session(&id).is_some() {
            assert!(Instant::now() < until, "its end was not seen");
            std::thread::sleep(std::time::Duration::from_millis(5));
            app.drain_runs(&mut ui);
        }
        wait_for_git(&mut ui, &mut app);
        assert_eq!(app.state.landed.get(&id).map(|r| r.stream_text.as_str()), Some("The tide is high"));
        assert_eq!(app.state.turns.of(&id).last().map(|t| t.total), Some((1, 1, 1)));
        drop((log, alive));
        app.take_up_held_runs(&mut ui);
        assert!(app.state.runs.is_empty(), "it was taken in once");
    }

    #[test]
    fn a_new_session_s_first_answer_is_open_again_in_the_next_window() {
        use hearth_core::holder::{new_held_dir, HeldTask, Noted};
        let tmp = TempStateDir::new("held-first");
        let snap = crate::ui::tests_fixtures::multi_repo_snapshot();
        let dir = new_held_dir(&tmp.paths).unwrap();
        let request = hearth_core::RunRequest {
            provider: Provider::Google,
            session_id: None,
            repo: "tide".into(),
            cwd: Some(dir.clone()),
            model: None,
            effort: None,
            mode: hearth_core::RunMode::Default,
            tag: None,
            prompt: "Raise the tide".into(),
            skip_permissions: false,
            handoff_from: None,
        };
        let task = HeldTask { request, answers: true, sent_at: chrono::Utc::now(), model_shown: None };
        std::fs::write(dir.join("task.json"), serde_json::to_string(&task).unwrap()).unwrap();
        let alive = std::fs::File::create(dir.join("alive.lock")).unwrap();
        alive.try_lock().unwrap();
        let word = Noted::Event(hearth_core::RunEvent::Delta("The tide ".into()));
        std::fs::write(dir.join("log.jsonl"), format!("{}\n", serde_json::to_string(&word).unwrap())).unwrap();

        // Someone who read another conversation when the window ended finds that one again.
        let (mut ui, mut app) = test_app(&tmp, snap.clone(), 1400.0, 860.0);
        app.remember_open();
        let other = app.state.selected_session_id.clone();
        app.take_up_held_runs(&mut ui);
        assert!(other.is_some() && app.state.selected_session_id == other && app.state.runs.page.is_none());

        // Someone who was on its page finds its page, and the window notes that by itself.
        app.state.open_new_page();
        app.state.runs.page = Some(crate::runs::RunKey::Fresh(1));
        app.remember_open();
        drop(app);
        let (mut ui, mut app) = test_app(&tmp, snap, 1400.0, 860.0);
        app.take_up_held_runs(&mut ui);
        assert_eq!((app.state.selected_session_id.clone(), app.state.draft_provider), (None, Provider::Google));
        assert_eq!(app.state.runs.shown_for(None).map(|r| r.stream_text.as_str()), Some("The tide "));
        drop(alive);
    }

    #[test]
    fn worktree_on_a_conversation_opens_a_new_session_with_what_is_written() {
        let tmp = TempStateDir::new("worktree-from");
        let (mut ui, mut app) = test_app(&tmp, crate::ui::tests_fixtures::multi_repo_snapshot(), 1400.0, 860.0);
        let id = app.state.selected_session_id.clone().unwrap();
        let project = git_project(&tmp, "tide");
        app.state.snapshot.all_sessions.iter_mut().find(|s| s.id == id).unwrap().cwd = Some(project.clone());
        app.state.keep_drafts(&mut ui, &mut app.ids);
        ui.set_field_text(app.ids.composer, "Try it another way");
        app.handle_new_worktree(&mut ui);
        assert!(app.state.selected_session().is_none() && app.state.in_own_worktree());
        assert_eq!(ui.field_text(app.ids.composer), "Try it another way");
        app.handle_new_worktree(&mut ui);
        assert!(!app.state.in_own_worktree(), "pressed again, it is off");
        assert_eq!(app.state.active_repo_for_new_session().1, Some(project));
    }

    #[test]
    fn the_window_opens_on_the_conversation_that_was_open_last() {
        let tmp = TempStateDir::new("open-again");
        let snap = crate::ui::tests_fixtures::multi_repo_snapshot();
        let (mut ui, mut app) = test_app(&tmp, snap.clone(), 1400.0, 860.0);
        let first = app.state.selected_session_id.clone();
        let other = snap.all_sessions.iter().rev().map(|s| s.id.clone()).find(|id| Some(id) != first.as_ref()).unwrap();
        app.state.open_session_in_focus(&mut ui, &mut app.ids, other.clone());
        app.remember_open();
        app.state.open_new_page();
        app.remember_open();
        let (mut ui, mut again) = test_app(&tmp, snap, 1400.0, 860.0);
        open_again::open_last(&tmp.paths, &mut ui, &mut again.ids, &mut again.state);
        assert_eq!(again.state.selected_session_id, Some(other));
        // One that is gone leaves the window as it opens by itself.
        std::fs::write(tmp.paths.hearth_state_dir.join("last-session.txt"), "gone").unwrap();
        again.state.selected_session_id.clone_from(&first);
        open_again::open_last(&tmp.paths, &mut ui, &mut again.ids, &mut again.state);
        assert_eq!(again.state.selected_session_id, first);
    }

    #[test]
    fn setting_up_leads_to_the_projects_and_opens_again_from_settings() {
        use crate::setup_page::Answer;
        let tmp = TempStateDir::new("first-setup");
        let (mut ui, mut app) = test_app(&tmp, crate::ui::tests_fixtures::multi_repo_snapshot(), 1400.0, 900.0);
        // None of the three is asked, so no program starts.
        for p in [&mut app.config.anthropic, &mut app.config.google, &mut app.config.opencode] {
            p.enabled = false;
        }
        app.open_first_setup(&mut ui);
        assert!(app.setup.is_first(&ui) && !ui.nodes[app.ids.workspace_body].visible && !ui.nodes[app.ids.bar_tools].visible);
        app.setup_tx.send(Answer::Key { provider: Provider::Groq, typed: false, said: Ok("The key works".into()) }).unwrap();
        app.drain_setup(&mut ui);
        app.leave_setup(&mut ui);
        assert!(!app.setup.is_open(&ui) && ui.nodes[app.ids.workspace_body].visible && ui.nodes[app.ids.bar_tools].visible, "a session opened from outside ends it");
        app.open_setup(&mut ui);
        assert!(app.setup.is_open(&ui) && !app.setup.is_first(&ui));
        assert!(ui.nodes[app.ids.workspace_body].visible, "later it is a dialog over the window");
        app.leave_setup(&mut ui);
        assert!(!app.setup.is_open(&ui));
    }

    #[test]
    fn an_answer_nobody_opened_is_still_unread_in_the_next_window() {
        let tmp = TempStateDir::new("unread-kept");
        let snap = crate::ui::tests_fixtures::multi_repo_snapshot;
        let (_ui, mut app) = test_app(&tmp, snap(), 1400.0, 900.0);
        app.state.finished_unseen.extend([("agy-lore-0002".to_string(), true), ("claude-scratch-0004".to_string(), false)]);
        app.remember_unread();
        let (_ui, mut next) = test_app(&tmp, snap(), 1400.0, 900.0);
        next.state.finished_unseen.clear();
        open_again::load_unread(&next.base_paths, &mut next.state);
        assert_eq!(next.state.finished_unseen, app.state.finished_unseen);
    }

    #[test]
    fn a_new_session_starts_from_any_view() {
        let tmp = TempStateDir::new("new-session");
        let (mut ui, mut app) = test_app(&tmp, crate::ui::tests_fixtures::multi_repo_snapshot(), 1400.0, 900.0);
        assert!(app.state.selected_session().is_some() && ui.nodes[app.ids.btn_new_session].visible);
        assert!(!ui.nodes[app.ids.btn_header_new].visible, "the drawer has it");
        app.state.toggle_sidebar_drawer(&mut ui, &mut app.ids);
        assert!(ui.nodes[app.ids.btn_header_new].visible, "the drawer is closed");
        app.state.toggle_sidebar_drawer(&mut ui, &mut app.ids);
        app.state.switch_view(&mut ui, &mut app.ids, ViewMode::Gallery);
        app.run_command(&mut ui, keymap::Command::NewSession);
        assert_eq!(app.state.view, ViewMode::Focus);
        assert!(app.state.composing_new_session && app.state.selected_session().is_none());
        assert_eq!(ui.focused, Some(app.ids.composer), "ready to write");
    }

    #[test]
    fn a_question_stopped_before_a_word_came_returns_to_the_message_box() {
        let tmp = TempStateDir::new("stopped");
        let (mut ui, mut app) = test_app(&tmp, crate::ui::tests_fixtures::multi_repo_snapshot(), 1400.0, 900.0);
        let id = app.state.snapshot.all_sessions[0].id.clone();
        app.state.selected_session_id = Some(id.clone());
        let mut stop = |app: &mut HearthApp, words: &str| {
            let mut run = crate::runs::ActiveRun::new(Provider::Anthropic, "orchard".into(), Some(id.clone()), hearth_core::RunControl::new());
            (run.prompt, run.stream_text, run.parts) = ("Draw a cherry".into(), words.into(), vec![words.into()]);
            let ending = crate::runs::Ending::Finished { ledger: crate::runs::tests::ledger_run(&id), outcome: hearth_core::RunOutcome::StoppedByUser };
            app.on_run_ended(&mut ui, crate::runs::Ended { key: crate::runs::RunKey::Session(id.clone()), run, ending });
            ui.field_text(app.ids.composer).to_string()
        };
        assert_eq!(stop(&mut app, "Here is a"), "", "it was being answered: it stays in the conversation");
        assert!(app.state.landed.contains_key(&id));
        assert_eq!(app.state.stopped.of(&id).map(|s| s.parts.clone()).collect::<Vec<_>>(), [["Here is a"]]);
        assert_eq!(stop(&mut app, ""), "Draw a cherry");
        assert!(!app.state.landed.contains_key(&id));
    }

    #[test]
    fn a_refused_message_says_why_in_the_conversation() {
        let tmp = TempStateDir::new("refused");
        let (mut ui, mut app) = test_app(&tmp, crate::ui::tests_fixtures::multi_repo_snapshot(), 1400.0, 900.0);
        app.run_command(&mut ui, keymap::Command::NewSession);
        app.state.runs.page = Some(crate::runs::RunKey::Session("zen-1".into()));
        let run = crate::runs::ActiveRun { session_id: Some("zen-1".into()), prompt: "Draw a strawberry".into(), ..crate::runs::ActiveRun::new(Provider::OpenCode, "orchard".into(), None, hearth_core::RunControl::new()) };
        let ended = crate::runs::Ended { key: crate::runs::RunKey::Session("zen-1".into()), run, ending: crate::runs::Ending::Failed("OpenCode says: Rate limit exceeded.".into()) };
        app.on_run_ended(&mut ui, ended);
        let named = |ui: &Ui, app: &HearthApp| ui.nodes[app.ids.insp_messages_list].children.iter().any(|c| ui.name(*c) == Some("OpenCode did not answer. OpenCode says: Rate limit exceeded."));
        assert!(named(&ui, &app));
        assert_eq!(ui.field_text(app.ids.composer), "Draw a strawberry", "ready to send to another model");
        assert_eq!(ui.nodes[app.ids.insp_meta].text(), "OpenCode did not answer");
        // Its own transcript comes in, and says it in its place: once, and still there after a look elsewhere.
        let mut snap = app.state.snapshot.clone();
        let mut kept = crate::ui::tests_fixtures::make_session("zen-1", Provider::OpenCode, "orchard", "big-pickle", "Draw a strawberry", "", hearth_core::SessionStatus::Error("Rate limit".into()), 5);
        kept.recent_messages = [("user", "Draw a strawberry"), ("error", "OpenCode says: Rate limit exceeded.")]
            .map(|(role, text)| hearth_core::MessagePreview { role: role.into(), text: text.into(), timestamp: Some(chrono::Utc::now()), tool_name: None })
            .to_vec();
        kept.source_path = None;
        snap.all_sessions.push(kept);
        app.state.apply_snapshot(&mut ui, &mut app.ids, snap);
        let times = |ui: &Ui, app: &HearthApp| ui.nodes[app.ids.insp_messages_list].children.iter().filter(|c| ui.name(**c).is_some_and(|n| n.contains("Rate limit exceeded"))).count();
        assert_eq!((app.state.selected_session_id.as_deref(), times(&ui, &app)), (Some("zen-1"), 1));
        let other = app.state.snapshot.all_sessions[0].id.clone();
        app.state.select_session(&mut ui, &mut app.ids, other);
        assert_eq!(times(&ui, &app), 0);
        app.state.select_session(&mut ui, &mut app.ids, "zen-1".into());
        assert_eq!(times(&ui, &app), 1);
        // An empty page does not keep it.
        app.run_command(&mut ui, keymap::Command::NewSession);
        assert!(!named(&ui, &app));
    }

    #[test]
    fn add_key_in_settings_opens_the_field_for_that_key() {
        use hyperpane::widgets::Kind;
        let tmp = TempStateDir::new("add-key");
        let (mut ui, mut app) = test_app(&tmp, crate::ui::tests_fixtures::multi_repo_snapshot(), 1400.0, 900.0);
        for p in [&mut app.config.anthropic, &mut app.config.google, &mut app.config.opencode] {
            p.enabled = false;
        }
        // The last row too, which the list has to scroll to.
        for of in [Provider::OpenCode, Provider::Vercel] {
            assert!(app.ids.set.key_buttons.iter().any(|(_, p)| *p == of));
            app.open_setup_for_key(&mut ui, of);
            assert!(app.setup.is_open(&ui));
            let field = ui.focused.expect("the field waits for the key");
            assert!(matches!(&ui.nodes[field].kind, Kind::Field(f) if f.mask.is_some()), "a hidden field for {of:?}");
            app.leave_setup(&mut ui);
        }
    }

    #[test]
    #[ignore = "writes pictures of the project picker, on made-up projects, when HEARTH_PICKER_SHOTS is set"]
    fn project_picker_pictures() {
        use crate::ui::tests_fixtures::make_session;
        let Some(dir) = std::env::var_os("HEARTH_PICKER_SHOTS").map(PathBuf::from) else { return };
        std::fs::create_dir_all(&dir).unwrap();
        let names = ["orchard", "lantern-api", "tidepool", "paper-kite", "night-market", "field-notes", "scratch"];
        let snapshot = |count: usize| {
            let mut snap = crate::ui::tests_fixtures::multi_repo_snapshot();
            snap.repos.clear();
            snap.all_sessions.clear();
            for i in 0..count {
                let name = names.get(i).map_or_else(|| format!("project-{i:02}"), |n| n.to_string());
                for k in 0..(1 + 40 / (i + 1)) {
                    let idle = (i * i * 5_000 + k * 9_000 + 120) as i64;
                    let id = format!("{name}-{k}");
                    snap.all_sessions.push(make_session(&id, Provider::Anthropic, &name, "Claude Opus 5.6", "Fix the search order", "Done", hearth_core::SessionStatus::Idle, idle));
                }
            }
            snap
        };
        let draw = |ui: &mut Ui, app: &mut HearthApp, file: &str, zoom: f32| {
            crate::theme::set_zoom(zoom);
            app.zoom_pass.sync(ui);
            ui.layout();
            let (_, pixmap) = hyperpane::skia::render_offscreen(ui, 1420, 860, 1.0);
            crate::platform_os::write_png(&dir.join(file), pixmap.width(), pixmap.height(), pixmap.data()).unwrap();
            crate::theme::set_zoom(1.0);
        };
        for (file, count, zoom) in [("first.png", 7, 1.0), ("many.png", 55, 1.0), ("none.png", 0, 1.0), ("many-zoomed.png", 55, 1.3)] {
            let tmp = TempStateDir::new(&format!("shots-{count}-{zoom}"));
            let (mut ui, mut app) = test_app(&tmp, snapshot(count), 1420.0, 860.0);
            app.open_first_projects(&mut ui);
            app.projects.found(&mut ui, app.project_list());
            draw(&mut ui, &mut app, file, zoom);
        }
        for (file, zoom) in [("setup.png", 1.0), ("setup-get.png", 1.0), ("setup-key.png", 1.0), ("setup-zoomed.png", 1.3)] {
            let tmp = TempStateDir::new(&format!("shots-{file}"));
            let keys = tmp.paths.hearth_state_dir.join("keys");
            std::fs::create_dir_all(&keys).unwrap();
            std::fs::write(keys.join("mistral.txt"), "made-up").unwrap();
            let (mut ui, mut app) = test_app(&tmp, snapshot(7), 1420.0, 860.0);
            app.config.keys_dir = Some(keys.to_string_lossy().into_owned());
            app.setup.open_first_for_picture(&mut ui, &app.config, file == "setup-key.png");
            if file == "setup-get.png" {
                app.setup.get_for_picture(&mut ui, true);
            }
            app.show_workspace(&mut ui, false);
            draw(&mut ui, &mut app, file, zoom);
        }
        {
            let tmp = TempStateDir::new("shots-refused");
            let (mut ui, mut app) = test_app(&tmp, snapshot(4), 1420.0, 860.0);
            app.state.show_set_up(&mut ui, &app.ids, vec![Provider::Anthropic, Provider::OpenCode]);
            app.run_command(&mut ui, keymap::Command::NewSession);
            let why = "OpenCode says: This model is from OpenCode API, which is billed from your balance. Your balance is empty. Add balance at https://opencode.ai/console/billing, or switch to an OpenCode Go or free model. (error 402)";
            let run = crate::runs::ActiveRun { session_id: Some("zen-1".into()), prompt: "Draw in ascii a strawberry".into(), ..crate::runs::ActiveRun::new(Provider::OpenCode, "orchard".into(), None, hearth_core::RunControl::new()) };
            app.on_run_ended(&mut ui, crate::runs::Ended { key: crate::runs::RunKey::Session("zen-1".into()), run, ending: crate::runs::Ending::Failed(why.into()) });
            draw(&mut ui, &mut app, "refused.png", 1.0);
        }
        for (file, zoom) in [("filters.png", 1.0), ("filters-on.png", 1.0), ("filters-zoomed.png", 1.3)] {
            let tmp = TempStateDir::new(&format!("shots-{file}"));
            let mut snap = snapshot(4);
            for (i, (id, of, title)) in [("a1", Provider::Anthropic, "Read the sorting code"), ("a2", Provider::Anthropic, "Write the tests"), ("a3", Provider::Google, "Review the change")].into_iter().enumerate() {
                let status = if i == 1 { hearth_core::SessionStatus::Answering } else { hearth_core::SessionStatus::Idle };
                let mut s = make_session(id, of, "orchard", "Claude Opus 5.6", title, "Done", status, 60 + i as i64 * 60);
                (s.is_subagent, s.parent_session_id) = (true, Some("orchard-0".into()));
                snap.all_sessions.push(s);
            }
            snap.all_sessions[1].provider = Provider::Google;
            let (mut ui, mut app) = test_app(&tmp, snap, 1420.0, 860.0);
            app.state.show_set_up(&mut ui, &app.ids, vec![Provider::Anthropic, Provider::Google, Provider::OpenCode]);
            crate::theme::set_zoom(zoom);
            app.zoom_pass.sync(&mut ui);
            ui.layout();
            if file == "filters-on.png" {
                app.state.set_only(&mut ui, &mut app.ids, vec![Provider::Anthropic]);
                app.state.set_show(&mut ui, &mut app.ids, SessionShow::Working);
            } else {
                app.state.toggle_repo_collapsed(&mut ui, &mut app.ids, "orchard-0\u{1f}agents");
                app.state.toggle_filters(&mut ui, &mut app.ids);
            }
            draw(&mut ui, &mut app, file, zoom);
        }
        for (file, zoom) in [("selector.png", 1.0), ("selector-other.png", 1.0), ("selector-zoomed.png", 1.3)] {
            let tmp = TempStateDir::new(&format!("shots-{file}"));
            let (mut ui, mut app) = test_app(&tmp, snapshot(7), 1420.0, 860.0);
            app.state.show_set_up(&mut ui, &app.ids, vec![Provider::Anthropic, Provider::Google, Provider::OpenCode]);
            let option = hearth_core::ModelOption::new;
            app.model_lists.set(Provider::Anthropic, vec![option("opus", "Opus 5.6"), option("sonnet", "Sonnet 5.6"), option("haiku", "Haiku 5.5")]);
            app.model_lists.set(
                Provider::Google,
                ["Gemini 4 Neon", "Gemini 4 Flash", "Claude Opus 5.5", "Claude Sonnet 5.5"]
                    .iter()
                    .flat_map(|n| ["High", "Low"].map(|l| option(&format!("{}-{}", n.to_lowercase().replace([' ', '.'], "-"), l.to_lowercase()), &format!("{n} ({l})"))))
                    .collect(),
            );
            app.state.draft_provider = Provider::Anthropic;
            app.draft_session(&mut ui);
            crate::theme::set_zoom(zoom);
            app.zoom_pass.sync(&mut ui);
            ui.layout();
            app.state.pickers.open(&mut ui, app.run_picker.trigger().unwrap());
            if file == "selector-other.png" {
                app.look_at_provider(&mut ui, 0);
            }
            draw(&mut ui, &mut app, file, zoom);
        }
        let tmp = TempStateDir::new("shots-dialog");
        let mut snap = snapshot(12);
        snap.all_sessions.iter_mut().find(|s| s.repo == "paper-kite").unwrap().pending_questions =
            vec![hearth_core::QuestionPrompt { question: "Which port should it use?".into(), options: Vec::new(), is_multi_select: false }];
        let (mut ui, mut app) = test_app(&tmp, snap, 1420.0, 860.0);
        app.finish_projects(&mut ui, crate::project_picker::Outcome::Done(vec!["paper-kite".into(), "night-market".into()]));
        draw(&mut ui, &mut app, "hidden-asks.png", 1.0);
        app.open_projects(&mut ui);
        draw(&mut ui, &mut app, "dialog.png", 1.0);
        app.projects.close(&mut ui);
        app.open_settings(&mut ui);
        draw(&mut ui, &mut app, "settings.png", 1.0);
    }

    #[test]
    fn a_broken_settings_file_keeps_the_projects_as_they_were() {
        let tmp = TempStateDir::new("projects-broken-config");
        let (mut ui, mut app) = test_app(&tmp, crate::ui::tests_fixtures::multi_repo_snapshot(), 1400.0, 900.0);
        std::fs::write(HearthConfig::config_path(&tmp.paths), "{ not json").unwrap();
        app.hide_project(&mut ui, "parrots");
        assert!(!app.state.is_hidden_project("parrots"));
        assert_eq!(std::fs::read_to_string(HearthConfig::config_path(&tmp.paths)).unwrap(), "{ not json");
    }

    /// Drags the edge `id` by `dx` window pixels in `steps` moves, as the window does it, and lets go.
    fn drag(ui: &mut Ui, app: &mut HearthApp, id: hyperpane::widgets::Id, dx: f32, steps: usize) {
        let r = ui.nodes[id].rect;
        let (x, y) = (r.x, r.y + r.h / 2.0);
        ui.mouse_down(x, y, false, false);
        for i in 1..=steps {
            ui.mouse_move(x + dx * i as f32 / steps as f32, y);
            panel_events(ui, app);
        }
        if let Some(ev) = ui.mouse_up(x + dx, y) {
            assert!(app.on_panel_event(ui, ev));
        }
        app.zoom_pass.sync(ui);
        ui.layout();
    }

    fn panel_events(ui: &mut Ui, app: &mut HearthApp) {
        for ev in ui.take_events() {
            assert!(app.on_panel_event(ui, ev), "{ev:?}");
        }
        app.step_panels(ui);
        app.zoom_pass.sync(ui);
        ui.layout();
    }

    /// The sidebar's, the Inspector's and the centre's widths on screen, in 100% units.
    fn widths(ui: &Ui, app: &HearthApp) -> [f32; 3] {
        [app.ids.side, app.ids.aux_pane, app.ids.insp_messages_list].map(|id| (crate::theme::unzoom(ui.nodes[id].rect.w) * 4.0).round() / 4.0)
    }

    fn panels_app(tmp: &TempStateDir, messages: usize, w: f32, h: f32) -> (Ui, HearthApp) {
        use crate::ui::tests_fixtures::{make_session, sample_snapshot};
        let mut snap = sample_snapshot(tmp.paths.hearth_state_dir.join("x.png"));
        let title = "Make the side panels follow the pointer and keep their widths";
        let mut long = make_session("long", Provider::Anthropic, "hearth", "Claude Opus 5.5", title, "last", hearth_core::SessionStatus::Idle, 30);
        long.recent_messages = (0..messages)
            .map(|i| hearth_core::MessagePreview {
                role: if i % 2 == 0 { "user".into() } else { "assistant".into() },
                text: format!("Message {i}: {}", "a fairly long line of prose that wraps across the feed ".repeat(6)),
                timestamp: None,
                tool_name: None,
            })
            .collect();
        snap.all_sessions.push(long);
        let (mut ui, mut app) = test_app(tmp, snap, w, h);
        app.state.open_session_in_focus(&mut ui, &mut app.ids, "long".into());
        ui.layout();
        app.fit_panels(&mut ui);
        app.state.sync_feed_width_if_resized(&mut ui, &mut app.ids);
        app.zoom_pass.sync(&mut ui);
        ui.layout();
        (ui, app)
    }

    #[test]
    fn the_changes_stand_beside_the_conversation_and_follow_the_session() {
        let tmp = TempStateDir::new("changes-tab");
        let (mut ui, mut app) = panels_app(&tmp, 4, 1420.0, 860.0);
        let folder = tmp.paths.hearth_state_dir.join("plain");
        fs::create_dir_all(folder.join("src")).unwrap();
        let g = |args: &[&str]| hearth_core::git::git(&folder, args).unwrap();
        g(&["init", "-q", "-b", "main"]);
        fs::write(folder.join("src/lib.rs"), "pub fn add(a: u32, b: u32) -> u32 {\n    a + b\n}\n").unwrap();
        g(&["add", "."]);
        g(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "first"]);
        fs::write(folder.join("src/lib.rs"), "/// The sum, or the most there is.\npub fn add(a: u32, b: u32) -> u32 {\n    a.saturating_add(b)\n}\n").unwrap();
        fs::write(folder.join("notes.md"), "# Notes\n").unwrap();
        for s in &mut app.state.snapshot.all_sessions {
            s.cwd = Some(folder.clone());
        }
        app.open_diff_panel(&mut ui);
        app.fit_panels(&mut ui);
        ui.layout();
        assert!(app.state.changes_seen() && !app.diff_panel.is_large() && ui.top_overlay().is_none());
        assert_eq!(app.diff_panel.beside_session(), Some("long"));
        let read = |ui: &mut Ui, app: &mut HearthApp| {
            for _ in 0..1000 {
                app.diff_panel.poll(ui);
                app.follow_changes(ui);
                if !app.diff_panel.is_waiting() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("git answered");
        };
        read(&mut ui, &mut app);
        assert_eq!(ui.nodes[app.ids.pages.tab_changes].text(), "Changes 2");
        app.zoom_pass.sync(&mut ui);
        crate::ui::tests_jobs::picture(&mut ui, "changes-beside");
        assert!(ui.nodes[app.ids.insp_messages_list].visible && widths(&ui, &app)[1] >= 360.0, "the conversation stays in sight");

        // Another session: the tab shows that one's.
        let other = app.state.snapshot.all_sessions.iter().find(|s| s.id != "long").unwrap().id.clone();
        app.state.select_session(&mut ui, &mut app.ids, other.clone());
        app.follow_changes(&mut ui);
        assert_eq!(app.diff_panel.beside_session(), Some(other.as_str()));

        // The arrows go through the four tabs.
        let session = app.ids.pages.tab_session;
        assert!(app.state.handle_pages_click(&mut ui, &app.ids, session) && !app.state.changes_seen());
        app.state.step_tabs(&mut ui, &mut app.ids, true);
        assert!(app.state.changes_seen());

        // With no room beside, the changes open large, and the tab stays as it was.
        app.state.show_pages_tab(&mut ui, &app.ids, false);
        ui.size = (1020.0, 640.0);
        ui.layout();
        app.fit_panels(&mut ui);
        ui.layout();
        assert!(widths(&ui, &app)[2] >= 480.0, "the conversation keeps its room: {:?}", widths(&ui, &app));
        app.open_diff_panel(&mut ui);
        assert!(app.diff_panel.is_large() && !app.state.changes_seen());
        read(&mut ui, &mut app);
        crate::ui::tests_jobs::picture(&mut ui, "changes-large");
    }

    /// A repository with one commit, a changed file and a new one.
    fn small_repo(folder: &Path) {
        fs::create_dir_all(folder.join("src")).unwrap();
        let g = |args: &[&str]| hearth_core::git::git(folder, args).unwrap();
        g(&["init", "-q", "-b", "main"]);
        fs::write(folder.join("src/lib.rs"), "pub fn add(a: u32, b: u32) -> u32 {\n    a + b\n}\n").unwrap();
        g(&["add", "."]);
        g(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "first"]);
        fs::write(folder.join("src/lib.rs"), "// Changed.\n").unwrap();
        fs::write(folder.join("notes.md"), "# Notes\n").unwrap();
    }

    /// Has the window go on until git and the files have answered.
    fn all_read(ui: &mut Ui, app: &mut HearthApp) {
        for _ in 0..1000 {
            app.diff_panel.poll(ui);
            app.files_tab.poll(ui);
            app.poll_worktrees(ui);
            app.follow_changes(ui);
            if !app.diff_panel.is_waiting() && !app.files_tab.is_waiting() && !app.worktrees_panel.is_waiting() {
                ui.layout();
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("git and the files answered");
    }

    /// Presses "All files" in the changes, as the window does it.
    fn press_all_files(ui: &mut Ui, app: &mut HearthApp) {
        let button = app.diff_panel.all_files().unwrap();
        assert!(ui.nodes[button].visible && app.diff_panel.handle(ui, hyperpane::widgets::UiEvent::Clicked(button)));
        let action = app.diff_panel.take_action().expect("it asks the window");
        app.handle_diff_action(ui, action);
    }

    fn press_changed_files(ui: &mut Ui, app: &mut HearthApp) {
        let button = app.files_tab.changed_files().unwrap();
        assert!(ui.nodes[button].visible && app.files_tab.handle(ui, hyperpane::widgets::UiEvent::Clicked(button)));
        let action = app.files_tab.take_action().expect("it asks the window");
        app.handle_files_action(ui, action);
    }

    #[test]
    fn all_files_and_changed_files_lead_to_each_other_and_git_rests_behind_the_files() {
        crate::theme::set_zoom(1.0);
        let tmp = TempStateDir::new("files-tab");
        let (mut ui, mut app) = panels_app(&tmp, 4, 1420.0, 860.0);
        let folder = tmp.paths.hearth_state_dir.join("plain");
        small_repo(&folder);
        for s in &mut app.state.snapshot.all_sessions {
            s.cwd = Some(folder.clone());
        }
        app.open_diff_panel(&mut ui);
        app.fit_panels(&mut ui);
        all_read(&mut ui, &mut app);
        assert!(app.state.changes_seen() && !app.state.files_seen());

        press_all_files(&mut ui, &mut app);
        assert!(app.state.files_seen() && !app.state.changes_seen() && ui.top_overlay().is_none());
        assert!(!ui.nodes[app.ids.pages.changes].visible && ui.nodes[app.ids.pages.files].visible);
        assert!(app.files_tab.is_waiting() && !app.diff_panel.is_waiting());
        all_read(&mut ui, &mut app);
        assert_eq!(app.files_tab.session(), Some("long"));
        assert_eq!(ui.nodes[app.ids.pages.tab_changes].text(), "Changes 2", "the count stays");
        app.zoom_pass.sync(&mut ui);
        crate::ui::tests_jobs::picture(&mut ui, "files-beside");
        app.diff_panel.run_ended(&mut ui, Some("long"));
        app.follow_changes(&mut ui);
        assert!(!app.diff_panel.is_waiting(), "no git runs behind the files");

        // Both fit in the narrowest tab.
        let edge = app.ids.aux_divider;
        let wide = widths(&ui, &app)[1];
        drag(&mut ui, &mut app, edge, wide - 300.0, 4);
        let mut found = Vec::new();
        assert!(app.state.files_seen() && widths(&ui, &app)[1] <= 361.0, "{:?}", widths(&ui, &app));
        outside(&ui, app.ids.pages.files, "files", &mut found);
        press_changed_files(&mut ui, &mut app);
        assert!(app.state.changes_seen() && !app.state.files_seen());
        assert!(app.diff_panel.is_waiting(), "the changes are read again when they are back");
        all_read(&mut ui, &mut app);
        app.zoom_pass.sync(&mut ui);
        ui.layout();
        outside(&ui, app.ids.pages.changes, "changes", &mut found);
        assert!(found.is_empty(), "{found:#?}");

        // Another tab and back keeps the files; the header's Changes button always shows the changes.
        press_all_files(&mut ui, &mut app);
        app.state.show_pages_tab(&mut ui, &app.ids, false);
        app.follow_changes(&mut ui);
        app.state.show_changes_tab(&mut ui, &app.ids);
        app.follow_changes(&mut ui);
        assert!(app.state.files_seen());
        app.open_diff_panel(&mut ui);
        assert!(app.state.changes_seen());
    }

    #[test]
    fn larger_keeps_the_worktree_and_the_chosen_file() {
        crate::theme::set_zoom(1.0);
        let tmp = TempStateDir::new("files-larger");
        let (mut ui, mut app) = panels_app(&tmp, 4, 1420.0, 860.0);
        let (main, tree) = (tmp.paths.hearth_state_dir.join("project"), tmp.paths.hearth_state_dir.join("trees").join("feat"));
        small_repo(&main);
        hearth_core::git::git(&main, &["worktree", "add", "-q", "-b", "hearth/feat", tree.to_str().unwrap()]).unwrap();
        fs::write(tree.join("src/only-here.rs"), "// In the worktree.\n").unwrap();
        for s in &mut app.state.snapshot.all_sessions {
            // A session can stand in a folder below the top.
            s.cwd = Some(tree.join("src"));
        }
        app.open_diff_panel(&mut ui);
        press_all_files(&mut ui, &mut app);
        all_read(&mut ui, &mut app);
        app.files_tab.press(&mut ui, "src");
        app.files_tab.press(&mut ui, "src/only-here.rs");
        all_read(&mut ui, &mut app);

        app.handle_files_action(&mut ui, crate::files_tab::FilesAction::Larger);
        let real = hearth_core::path_key::canonical_path;
        let look = |app: &HearthApp| {
            let (browse, file) = app.worktrees_panel.files_shown().expect("the sheet shows files");
            assert_eq!((real(&browse.path), browse.worktree_slug.as_deref()), (real(&tree), Some("feat")));
            assert_eq!(browse.session_id.as_deref(), Some("long"));
            assert_eq!(file.as_deref(), Some("src/only-here.rs"));
            assert_eq!(app.worktrees_panel.repo_root().map(|p| real(&p)), Some(real(&main)));
        };
        assert!(ui.top_overlay().is_some());
        look(&app);
        all_read(&mut ui, &mut app);
        look(&app);
        assert_eq!(app.files_tab.shown().unwrap().1.as_deref(), Some("src/only-here.rs"), "the tab keeps its own");
        app.zoom_pass.sync(&mut ui);
        crate::ui::tests_jobs::picture(&mut ui, "files-large");
    }

    #[test]
    fn asking_about_a_file_names_it_from_the_sessions_own_folder() {
        crate::theme::set_zoom(1.0);
        let tmp = TempStateDir::new("files-ask");
        let (mut ui, mut app) = panels_app(&tmp, 4, 1420.0, 860.0);
        let folder = tmp.paths.hearth_state_dir.join("plain");
        small_repo(&folder);
        for s in &mut app.state.snapshot.all_sessions {
            s.cwd = Some(folder.join("src"));
        }
        app.open_diff_panel(&mut ui);
        press_all_files(&mut ui, &mut app);
        all_read(&mut ui, &mut app);
        let full = folder.join("notes.md").to_string_lossy().replace('\\', "/");
        for (path, said) in [("src/lib.rs", "@lib.rs ".to_string()), ("notes.md", format!("@{full} "))] {
            ui.set_field_text(app.ids.composer, "");
            app.handle_files_action(&mut ui, crate::files_tab::FilesAction::Ask { path: path.into() });
            assert_eq!(ui.field_text(app.ids.composer), said);
        }
    }

    #[test]
    fn a_folder_without_git_opens_on_its_files() {
        crate::theme::set_zoom(1.0);
        let tmp = TempStateDir::new("files-no-git");
        let (mut ui, mut app) = panels_app(&tmp, 4, 1420.0, 860.0);
        let (plain, repo) = (tmp.paths.hearth_state_dir.join("plain"), tmp.paths.hearth_state_dir.join("repo"));
        fs::create_dir_all(&plain).unwrap();
        fs::write(plain.join("list.txt"), "milk\n").unwrap();
        small_repo(&repo);
        for s in &mut app.state.snapshot.all_sessions {
            s.cwd = Some(if s.id == "long" { plain.clone() } else { repo.clone() });
        }
        let other = app.state.snapshot.all_sessions.iter().find(|s| s.id != "long").unwrap().id.clone();
        app.state.show_changes_tab(&mut ui, &app.ids);
        app.follow_changes(&mut ui);
        assert!(app.state.files_seen() && !app.diff_panel.is_waiting());
        all_read(&mut ui, &mut app);
        assert!(!ui.nodes[app.files_tab.changed_files().unwrap()].visible, "it has no changes to go back to");

        // One with git shows its changes, and back again.
        app.state.select_session(&mut ui, &mut app.ids, other.clone());
        app.follow_changes(&mut ui);
        assert!(app.state.changes_seen());
        assert_eq!(app.diff_panel.beside_session(), Some(other.as_str()));
        app.state.select_session(&mut ui, &mut app.ids, "long".into());
        app.follow_changes(&mut ui);
        assert!(app.state.files_seen());
        app.open_diff_panel(&mut ui);
        assert!(app.state.files_seen() && !app.diff_panel.is_waiting(), "the header's button leads there too");

        // Files that the person chose stay for every session.
        app.state.select_session(&mut ui, &mut app.ids, other.clone());
        app.follow_changes(&mut ui);
        press_all_files(&mut ui, &mut app);
        for id in ["long".to_string(), other] {
            app.state.select_session(&mut ui, &mut app.ids, id.clone());
            app.follow_changes(&mut ui);
            assert!(app.state.files_seen());
            assert_eq!(app.files_tab.session(), Some(id.as_str()));
        }
    }

    #[test]
    fn with_no_room_beside_all_files_opens_the_project_sheet() {
        crate::theme::set_zoom(1.0);
        let tmp = TempStateDir::new("files-narrow");
        let (mut ui, mut app) = panels_app(&tmp, 4, 1020.0, 640.0);
        let folder = tmp.paths.hearth_state_dir.join("plain");
        small_repo(&folder);
        for s in &mut app.state.snapshot.all_sessions {
            s.cwd = Some(folder.clone());
        }
        app.open_diff_panel(&mut ui);
        assert!(app.diff_panel.is_large());
        app.diff_panel.show_file(Path::new("notes.md"));
        all_read(&mut ui, &mut app);
        press_all_files(&mut ui, &mut app);
        assert!(!app.diff_panel.is_large() && !app.state.files_seen() && ui.top_overlay().is_some());
        all_read(&mut ui, &mut app);
        let (browse, file) = app.worktrees_panel.files_shown().expect("the sheet shows files");
        assert!(browse.is_main());
        assert_eq!(file.as_deref(), Some("notes.md"), "the file whose changes were read stays chosen");
        assert_eq!(hearth_core::path_key::canonical_path(&browse.path), hearth_core::path_key::canonical_path(&folder));
        app.zoom_pass.sync(&mut ui);
        crate::ui::tests_jobs::picture(&mut ui, "files-narrow");

        // A deleted file has changes and nothing to read: the sheet opens with none chosen.
        app.worktrees_panel.close(&mut ui);
        fs::remove_file(folder.join("src/lib.rs")).unwrap();
        app.open_diff_panel(&mut ui);
        app.diff_panel.show_file(Path::new("src/lib.rs"));
        all_read(&mut ui, &mut app);
        assert_eq!(app.diff_panel.chosen_path().as_deref(), Some(Path::new("src/lib.rs")));
        press_all_files(&mut ui, &mut app);
        assert_eq!(app.worktrees_panel.files_shown().expect("the sheet shows files").1, None);
    }

    /// Adds to `found` what is visible in `panel` and reaches past its sides.
    fn outside(ui: &Ui, panel: hyperpane::widgets::Id, what: &str, found: &mut Vec<String>) {
        let outer = ui.nodes[panel].rect;
        let mut stack = vec![panel];
        while let Some(id) = stack.pop() {
            let n = &ui.nodes[id];
            if !n.visible || n.rect.w <= 0.0 {
                continue;
            }
            if n.rect.x < outer.x - 0.6 || n.rect.right() > outer.right() + 0.6 {
                let parent = n.parent.map(|p| ui.nodes[p].text().to_string()).unwrap_or_default();
                found.push(format!("{what}: {:?} {:?} leaves {outer:?} ({parent})", ui.nodes[id].text(), n.rect));
                continue;
            }
            stack.extend(&n.children);
        }
    }

    #[test]
    fn a_dragged_panel_edge_resizes_hides_resets_and_is_saved() {
        crate::theme::set_zoom(1.0);
        let tmp = TempStateDir::new("panels");
        let (mut ui, mut app) = panels_app(&tmp, 30, 1420.0, 860.0);
        assert_eq!(widths(&ui, &app)[..2], [248.0, 276.0]);
        let (side, aux) = (app.ids.side_edge, app.ids.aux_divider);
        drag(&mut ui, &mut app, side, 52.0, 4);
        drag(&mut ui, &mut app, aux, -64.0, 4);
        assert_eq!(widths(&ui, &app)[..2], [300.0, 340.0]);
        let saved = HearthConfig::load_strict(&tmp.paths).unwrap();
        assert_eq!([saved.ui_sidebar_w, saved.ui_inspector_w], [300.0, 340.0]);
        // A wide drag stops where the centre has its room, a narrow one at the minimum.
        drag(&mut ui, &mut app, side, 900.0, 3);
        assert_eq!(widths(&ui, &app)[0], 420.0);
        drag(&mut ui, &mut app, aux, -900.0, 3);
        let [_, inspector, centre] = widths(&ui, &app);
        assert!(centre >= 480.0 && inspector > 440.0, "{inspector} {centre}");
        drag(&mut ui, &mut app, side, -270.0, 3);
        assert_eq!(widths(&ui, &app)[0], 220.0);
        // Pulled far past it, the panel closes; its button brings it back as it was.
        drag(&mut ui, &mut app, side, -210.0, 3);
        assert!(app.state.sidebar_hidden_manual && !ui.nodes[app.ids.side].visible);
        app.state.toggle_sidebar_drawer(&mut ui, &mut app.ids);
        app.fit_panels(&mut ui);
        ui.layout();
        assert_eq!(widths(&ui, &app)[0], 220.0);
        // A double click puts the default back.
        for edge in [side, aux] {
            let r = ui.nodes[edge].rect;
            ui.mouse_down(r.x, 400.0, false, true);
            panel_events(&mut ui, &mut app);
        }
        assert_eq!(widths(&ui, &app)[..2], [248.0, 276.0]);
        assert_eq!(HearthConfig::load_strict(&tmp.paths).unwrap().ui_sidebar_w, 248.0);
        // A smaller window squeezes the Inspector and gives the width back when it grows.
        drag(&mut ui, &mut app, aux, -124.0, 2);
        for (w, inspector) in [(1100.0, 321.0), (1020.0, 264.0), (1420.0, 400.0)] {
            ui.size = (w, 860.0);
            app.fit_panels(&mut ui);
            ui.layout();
            let now = widths(&ui, &app);
            assert_eq!(now[1], inspector, "at {w}");
            assert!(now[2] >= 480.0, "the conversation keeps its room at {w}: {now:?}");
        }
    }

    #[test]
    fn the_window_title_says_what_is_open() {
        crate::theme::set_zoom(1.0);
        let tmp = TempStateDir::new("window-title");
        let (mut ui, mut app) = panels_app(&tmp, 2, 1420.0, 860.0);
        assert_eq!(app.state.window_title(), "Make the side panels follow the pointer and keep their width… · hearth - Hearth");
        app.state.view = crate::ui::ViewMode::Claims;
        assert_eq!(app.state.window_title(), "Builds - Hearth");
        app.state.view = crate::ui::ViewMode::Focus;
        app.state.selected_session_id = None;
        ui.layout();
        assert_eq!(app.state.window_title(), "Hearth");
    }

    /// Flicks across the whole range, a few events each: what is on screen is never left out or misplaced.
    #[test]
    fn fast_flicks_leave_nothing_blank() {
        crate::theme::set_zoom(1.0);
        let tmp = TempStateDir::new("panels-flick");
        let (mut ui, mut app) = panels_app(&tmp, 30, 1420.0, 860.0);
        app.state.restore_feed_place(&mut ui, &app.ids, crate::ui::FeedPlace::Scrolled(700.0));
        ui.layout();
        for edge in [app.ids.aux_divider, app.ids.side_edge] {
            let r = ui.nodes[edge].rect;
            ui.mouse_down(r.x, 400.0, false, false);
            for by in [-150.0, 140.0, -240.0, 30.0, 170.0, -60.0, 0.0, 90.0] {
                ui.mouse_move(r.x + by, 400.0);
                panel_events(&mut ui, &mut app);
                assert!(!app.state.feed_needs_wrap(&ui, &app.ids), "blank at {by}");
                let [_, _, centre] = widths(&ui, &app);
                assert!(centre >= 479.0, "{centre} at {by}");
            }
            if let Some(ev) = ui.mouse_up(r.x + 90.0, 400.0) {
                app.on_panel_event(&mut ui, ev);
            }
            ui.layout();
            assert_eq!(app.state.feed_unwrapped_count(), 0);
        }
    }

    #[test]
    fn the_message_box_grows_with_its_text_and_leaves_room_for_the_conversation() {
        crate::theme::set_zoom(1.0);
        let tmp = TempStateDir::new("box-grows");
        for (w, h) in [(1500.0, 900.0), (1020.0, 640.0)] {
            let (mut ui, mut app) = panels_app(&tmp, 30, w, h);
            app.state.restore_feed_place(&mut ui, &app.ids, crate::ui::FeedPlace::Bottom);
            let mut tall = |ui: &mut Ui, text: &str| {
                ui.set_field_text(app.ids.composer, text);
                for _ in 0..3 {
                    ui.layout();
                    app.follow_feed_size(ui);
                }
                let feed = ui.nodes[app.ids.insp_messages_list].rect;
                assert!(feed.h >= 139.0, "{w}: the conversation keeps {}", feed.h);
                assert!(ui.nodes[app.ids.composer_wrap].rect.bottom() <= h, "{w}: the box stays in the window");
                assert!(crate::ui::is_list_near_bottom(ui, app.ids.insp_messages_list), "{w}: the end stays in view");
                ui.nodes[app.ids.composer].rect.h
            };
            let (short, five, endless) = (tall(&mut ui, "hello"), tall(&mut ui, "1\n2\n3\n4\n5"), tall(&mut ui, &"many words ".repeat(900)));
            assert!(short == 60.0 && (80.0..=100.0).contains(&five) && endless >= five && endless <= 240.0, "{w}: {short}, {five}, {endless}");
            assert_eq!(tall(&mut ui, ""), short, "and it goes back once the text is sent");
        }
    }

    #[test]
    fn a_smaller_window_keeps_the_end_of_a_conversation_in_view_and_a_reader_at_their_message() {
        use crate::ui::FeedPlace;
        crate::theme::set_zoom(1.0);
        let tmp = TempStateDir::new("window-smaller");
        let (mut ui, mut app) = panels_app(&tmp, 30, 1920.0, 1040.0);
        app.state.restore_feed_place(&mut ui, &app.ids, FeedPlace::Bottom);
        ui.layout();
        app.follow_feed_size(&mut ui);
        for (w, h) in [(1500.0, 900.0), (1100.0, 700.0), (1920.0, 1040.0)] {
            ui.size = (w, h);
            ui.layout();
            app.fit_panels(&mut ui);
            app.follow_feed_size(&mut ui);
            // The next frame.
            ui.layout();
            let list = &ui.nodes[app.ids.insp_messages_list];
            let last = list.children.iter().map(|&c| &ui.nodes[c]).filter(|n| n.visible && n.rect.h > 0.0).last().unwrap().rect;
            let list = list.rect;
            assert!(last.bottom() <= list.bottom() + 1.0 && last.bottom() > list.bottom() - 80.0, "{w}: {last:?} in {list:?}");
        }
        app.state.restore_feed_place(&mut ui, &app.ids, FeedPlace::Scrolled(700.0));
        ui.layout();
        app.follow_feed_size(&mut ui);
        let FeedPlace::At { item, .. } = app.state.feed_place(&ui, &app.ids) else { panic!("scrolled into a message") };
        ui.size = (1100.0, 700.0);
        ui.layout();
        app.fit_panels(&mut ui);
        app.follow_feed_size(&mut ui);
        let FeedPlace::At { item: now, .. } = app.state.feed_place(&ui, &app.ids) else { panic!("still there") };
        assert_eq!(now, item);
    }

    #[test]
    fn a_drag_keeps_the_message_being_read_in_place_and_wraps_the_rest_when_it_ends() {
        use crate::ui::FeedPlace;
        crate::theme::set_zoom(1.0);
        let tmp = TempStateDir::new("panels-place");
        let (mut ui, mut app) = panels_app(&tmp, 30, 1420.0, 860.0);
        app.state.restore_feed_place(&mut ui, &app.ids, FeedPlace::Scrolled(700.0));
        ui.layout();
        let FeedPlace::At { item, share } = app.state.feed_place(&ui, &app.ids) else { panic!("scrolled into a message") };
        let edge = app.ids.aux_divider;
        let r = ui.nodes[edge].rect;
        ui.mouse_down(r.x, 400.0, false, false);
        for step in 1..=60 {
            ui.mouse_move(r.x - step as f32 * 3.0, 400.0);
            panel_events(&mut ui, &mut app);
            assert!(!app.state.feed_needs_wrap(&ui, &app.ids), "nothing in view is left out at step {step}");
            let FeedPlace::At { item: now, share: at } = app.state.feed_place(&ui, &app.ids) else { panic!("still there") };
            assert!(now == item && (at - share).abs() < 0.02, "step {step}: {item} {share} became {now} {at}");
        }
        let left = app.state.feed_unwrapped_count();
        assert!(left > 0, "messages out of view are left for later");
        // What the window asks after each frame it shows wraps nothing while the edge is held.
        assert!(!app.state.sync_feed_width_if_resized(&mut ui, &mut app.ids));
        app.fit_panels(&mut ui);
        assert_eq!(app.state.feed_unwrapped_count(), left);
        ui.mouse_move(r.x - 190.0, 400.0);
        panel_events(&mut ui, &mut app);
        let ev = ui.mouse_up(r.x - 190.0, 400.0).expect("the drag's end");
        assert!(app.on_panel_event(&mut ui, ev));
        ui.layout();
        assert_eq!(app.state.feed_unwrapped_count(), 0, "all are wrapped once it ends");
        let FeedPlace::At { item: now, share: at } = app.state.feed_place(&ui, &app.ids) else { panic!("still there") };
        assert!(now == item && (at - share).abs() < 0.02);
    }

    #[test]
    fn panels_hold_their_content_at_every_width_and_zoom() {
        let tmp = TempStateDir::new("panels-fit");
        let mut found = Vec::new();
        for (w, h, zoom) in [(1020.0, 640.0, 1.0), (1420.0, 860.0, 1.0), (1530.0, 960.0, 1.5), (2100.0, 1200.0, 1.5)] {
            crate::theme::set_zoom(1.0);
            let (mut ui, mut app) = panels_app(&tmp, 6, w, h);
            app.set_ui_zoom(&mut ui, zoom);
            assert_eq!(crate::theme::zoom(), zoom);
            for (name, [side, aux]) in [("narrow", [-60.0, 60.0]), ("wide", [700.0, -700.0]), ("default", [0.0, 0.0])] {
                for (edge, dx) in [(app.ids.side_edge, side * zoom), (app.ids.aux_divider, aux * zoom)] {
                    if name == "default" {
                        let r = ui.nodes[edge].rect;
                        ui.mouse_down(r.x, r.y + 100.0, false, true);
                        panel_events(&mut ui, &mut app);
                    } else {
                        drag(&mut ui, &mut app, edge, dx, 3);
                    }
                }
                let at = format!("{name} at {w}x{h}, {zoom}");
                let [s, i, centre] = widths(&ui, &app);
                assert!((220.0..=420.5).contains(&s) && (264.0..=520.5).contains(&i) && centre >= 479.0, "{at}: {s} {i} {centre}");
                outside(&ui, app.ids.side, &at, &mut found);
                outside(&ui, app.ids.aux_pane, &at, &mut found);
                // To look at them: set HEARTH_PANEL_PICTURES to a folder.
                if let Some(dir) = std::env::var_os("HEARTH_PANEL_PICTURES") {
                    let (_, pic) = hyperpane::skia::render_offscreen(&mut ui, w as u32, h as u32, 1.0);
                    let file = std::path::Path::new(&dir).join(format!("{}-{zoom}-{name}.png", w as u32));
                    crate::platform_os::write_png(&file, pic.width(), pic.height(), pic.data()).unwrap();
                }
            }
        }
        crate::theme::set_zoom(1.0);
        hyperpane::text::set_text_scale(1.0);
        assert!(found.is_empty(), "{}", found.join("\n"));
    }

    /// With `HEARTH_DRAG_STATE=<a copy of ~/.hearth>` too, all its sessions are in the sidebar.
    /// `HEARTH_DRAG_TRANSCRIPT=<a Claude .jsonl> cargo test --release -p hearth-desktop drag_cost -- --ignored --nocapture`
    #[test]
    #[ignore = "a measurement: what each step of a panel's drag costs with a real conversation, painting included"]
    fn drag_cost_in_a_long_conversation() {
        use crate::ui::tests_fixtures::sample_snapshot;
        let Some(file) = std::env::var_os("HEARTH_DRAG_TRANSCRIPT") else { return };
        crate::theme::set_zoom(1.0);
        let tmp = TempStateDir::new("panels-cost");
        let real = std::env::var_os("HEARTH_DRAG_STATE").and_then(|dir| {
            let paths = HearthPaths { hearth_state_dir: dir.into(), ..tmp.paths.clone() };
            HearthDb::open(&paths).ok()?.load_fast_snapshot(&paths).ok().flatten()
        });
        let mut snap = real.unwrap_or_else(|| sample_snapshot(tmp.paths.hearth_state_dir.join("x.png")));
        println!("{} sessions", snap.all_sessions.len());
        let mut long = crate::ui::tests_fixtures::make_session(
            "long", Provider::Anthropic, "hearth", "Claude Opus 5.5", "A real conversation", "last", hearth_core::SessionStatus::Idle, 30,
        );
        long.source_path = Some(file.into());
        snap.all_sessions.push(long);
        let (w, h) = (1920u32, 1040u32);
        let (mut ui, mut app) = test_app(&tmp, snap, w as f32, h as f32);
        app.state.open_session_in_focus(&mut ui, &mut app.ids, "long".into());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !app.state.drain_history(&mut ui, &mut app.ids) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        ui.layout();
        app.fit_panels(&mut ui);
        println!("{} messages, {} nodes", app.state.active_history.as_ref().map_or(0, |h| h.messages.len()), ui.nodes.len());
        let mut dib = vec![0u8; (w * h * 4) as usize];
        let mut scratch = Vec::new();
        for (name, edge, dir) in [("sidebar", app.ids.side_edge, 1.0), ("Inspector", app.ids.aux_divider, -1.0)] {
            let r = ui.nodes[edge].rect;
            ui.mouse_down(r.x, 400.0, false, false);
            let (mut work, mut paint) = (Vec::new(), Vec::new());
            for i in 0..100 {
                let t = std::time::Instant::now();
                ui.mouse_move(r.x + dir * ((i % 50) as f32 * 2.0 + 1.0), 400.0);
                panel_events(&mut ui, &mut app);
                work.push(t.elapsed().as_secs_f32() * 1000.0);
                let t = std::time::Instant::now();
                ui.take_damage();
                hyperpane::skia::render_rects(&ui, &mut dib, w, h, &[(0, 0, w as i32, h as i32)], 1.0, true, &mut scratch);
                paint.push(t.elapsed().as_secs_f32() * 1000.0);
            }
            ui.mouse_up(r.x, 400.0);
            ui.take_events();
            for (what, ms) in [("work", &mut work), ("paint", &mut paint)] {
                ms.sort_by(f32::total_cmp);
                println!("{name}, {what}: median {:.1} ms, 95th {:.1}, most {:.1}", ms[50], ms[95], ms[99]);
            }
        }
        for (what, f) in [
            ("the feed", (|ui, app| app.state.refresh_inspector(ui, &mut app.ids)) as fn(&mut Ui, &mut HearthApp)),
            ("the Inspector", |ui, app| app.state.refresh_aux_pane(ui, &mut app.ids)),
            ("a layout with nothing changed", |ui, _| ui.layout()),
            ("the pickers", |ui, app| {
                let rebuilt = app.sync_run_picker(ui);
                app.fit_run_picker(ui, rebuilt);
            }),
            ("the panels' check", |ui, app| app.fit_panels(ui)),
            ("a move's note", |ui, app| {
                app.palette.handle(ui, hyperpane::widgets::UiEvent::Dragged { id: app.ids.side_edge, by: 1.0 });
                app.diff_panel.handle(ui, hyperpane::widgets::UiEvent::Dragged { id: app.ids.side_edge, by: 1.0 });
                app.close_covered_pickers(ui);
                app.zoom_pass.sync(ui);
            }),
            ("a layout", |ui, app| {
                ui.mark_dirty(app.ids.side);
                ui.layout();
            }),
        ] {
            let t = std::time::Instant::now();
            (0..20).for_each(|_| f(&mut ui, &mut app));
            println!("{what}: {:.2} ms", t.elapsed().as_secs_f32() * 50.0);
        }
    }

    #[test]
    fn the_composer_target_row_fits_at_1020_with_the_inspector_open_and_an_agy_target() {
        use crate::ui::tests_fixtures::{make_session, sample_snapshot};
        crate::theme::set_zoom(1.0);
        let tmp = TempStateDir::new("target-row");
        let mut snap = sample_snapshot(tmp.paths.hearth_state_dir.join("x.png"));
        let agy = make_session(
            "agy-wide", Provider::Google, "hearth", "Claude Opus 5.5", "A wide agy target", "ok", hearth_core::SessionStatus::Idle, 30,
        );
        snap.all_sessions.insert(0, agy);
        let (mut ui, mut app) = test_app(&tmp, snap, 1020.0, 640.0);
        // agy's list, with the longest labels it gives, and no agy run.
        app.model_lists.set(
            Provider::Google,
            vec![
                hearth_core::ModelOption::new("claude-opus-5-5-high", "Claude Opus 5.5 (Thinking, High)"),
                hearth_core::ModelOption::new("gemini-4-neon-medium", "Gemini 4 Neon (Medium, Extended)"),
            ],
        );
        assert!(app.state.show_aux_pane, "the Inspector is open");
        app.state.open_session_in_focus(&mut ui, &mut app.ids, "agy-wide".into());
        ui.layout();
        // What every frame does, with no layout of the test's own between: rebuild, then fit.
        let rebuilt = app.sync_run_picker(&mut ui);
        assert!(rebuilt, "the agy target's picker was built");
        app.fit_run_picker(&mut ui, rebuilt);
        let model = app.run_picker.trigger().expect("the run picker is filled");
        let before = app.run_picker.model_fit_w();
        let slot = app.ids.run_picker_slot;
        let row = ui.nodes[slot].parent.unwrap();
        let (row_r, slot_r, label_r) = (ui.nodes[row].rect, ui.nodes[slot].rect, ui.nodes[app.ids.insp_target_label].rect);
        assert!(slot_r.right() <= row_r.right() + 0.5, "the pickers end inside the composer: {slot_r:?} in {row_r:?}");
        let widths: Vec<f32> = ui.nodes[slot].children.iter().map(|&c| ui.nodes[c].rect.w).collect();
        assert!(label_r.w >= crate::run_picker::LABEL_KEEP_W - 1.0, "\"Sending to\" keeps room: {label_r:?}, row {row_r:?}, slot {widths:?}");
        assert!(ui.nodes[model].rect.w < before - 1.0, "the model picker gave way, not the label");
        for &c in &ui.nodes[slot].children {
            assert!(ui.nodes[c].rect.right() <= row_r.right() + 0.5, "child {c} ends inside the row");
        }
        // A wide window gives the model picker its full width back.
        ui.size = (1600.0, 900.0);
        ui.layout();
        app.fit_run_picker(&mut ui, false);
        assert!((ui.nodes[model].rect.w - before).abs() < 0.5, "{} vs {before}", ui.nodes[model].rect.w);
    }

    #[test]
    fn text_selected_in_the_feed_stays_selected_when_the_feed_is_built_again() {
        use crate::ui::tests_fixtures::{make_session, sample_snapshot};
        crate::theme::set_zoom(1.0);
        let tmp = TempStateDir::new("select-feed");
        let mut snap = sample_snapshot(tmp.paths.hearth_state_dir.join("x.png"));
        for id in ["read", "other"] {
            let mut s = make_session(id, Provider::Anthropic, "hearth", "Claude Opus 4.6", id, "last", hearth_core::SessionStatus::Idle, 30);
            s.recent_messages = ["A question here", "An **answer** with words", "Thanks"]
                .iter()
                .enumerate()
                .map(|(i, t)| hearth_core::MessagePreview {
                    role: if i % 2 == 0 { "user".into() } else { "assistant".into() },
                    text: t.to_string(),
                    timestamp: None,
                    tool_name: None,
                })
                .collect();
            snap.all_sessions.push(s);
        }
        let (mut ui, mut app) = test_app(&tmp, snap, 1420.0, 860.0);
        app.state.open_session_in_focus(&mut ui, &mut app.ids, "read".into());
        app.settle(&mut ui);
        ui.layout();
        let list = app.ids.insp_messages_list;
        let texts = ui.selectable_in(list);
        let answer = texts.iter().copied().find(|&n| ui.selectable_text(n) == "An answer with words").expect("the answer can be selected");
        let r = ui.nodes[answer].rect;
        ui.mouse_down(r.x + 40.0, r.y + 8.0, false, true);
        assert_eq!(ui.selected_text().as_deref(), Some("answer"));
        // Built again while the button is still held, as when a running answer grows.
        app.state.refresh_inspector(&mut ui, &mut app.ids);
        app.settle(&mut ui);
        ui.layout();
        assert_eq!(ui.selected_text().as_deref(), Some("answer"));
        assert!(!ui.selectable_in(list).contains(&answer) || ui.text_selection().is_some());
        ui.mouse_up(r.x + 40.0, r.y + 8.0);
        app.set_ui_zoom(&mut ui, 1.2);
        app.settle(&mut ui);
        ui.layout();
        assert_eq!(ui.selected_text().as_deref(), Some("answer"), "also at another zoom");
        app.state.open_session_in_focus(&mut ui, &mut app.ids, "other".into());
        assert_eq!(ui.selected_text(), None, "another session starts with nothing selected");
        crate::theme::set_zoom(1.0);
        hyperpane::text::set_text_scale(1.0);
    }

    #[test]
    fn changing_the_zoom_rewraps_the_feed_and_keeps_the_reader_where_they_were() {
        use crate::ui::tests_fixtures::{make_session, sample_snapshot};
        crate::theme::set_zoom(1.0);
        let tmp = TempStateDir::new("zoom-feed");
        let mut snap = sample_snapshot(tmp.paths.hearth_state_dir.join("x.png"));
        let mut long = make_session(
            "long", Provider::Anthropic, "hearth", "Claude Opus 4.6", "Long thread", "last", hearth_core::SessionStatus::Idle, 30,
        );
        long.recent_messages = (0..40)
            .map(|i| hearth_core::MessagePreview {
                role: if i % 2 == 0 { "user".into() } else { "assistant".into() },
                text: format!("Message {i}: {}", "a fairly long line of prose that wraps across the feed ".repeat(4)),
                timestamp: None,
                tool_name: None,
            })
            .collect();
        snap.all_sessions.push(long);
        let (mut ui, mut app) = test_app(&tmp, snap, 1420.0, 860.0);
        assert!(app.state.show_aux_pane, "the Inspector is open");
        app.state.open_session_in_focus(&mut ui, &mut app.ids, "long".into());
        ui.layout();
        // As after the first frame: the feed settles at its laid-out width.
        app.state.sync_feed_width_if_resized(&mut ui, &mut app.ids);
        ui.layout();
        let list = app.ids.insp_messages_list;
        let span = |ui: &Ui| match ui.nodes[list].kind {
            hyperpane::widgets::Kind::List { scroll, content, .. } => (scroll, (content - ui.nodes[list].rect.h).max(0.0)),
            _ => unreachable!(),
        };
        let (_, max) = span(&ui);
        assert!(max > ui.nodes[list].rect.h, "the fixture scrolls");
        if let hyperpane::widgets::Kind::List { scroll, .. } = &mut ui.nodes[list].kind {
            *scroll = (max * 0.4).round();
        }
        // One zoom step, then what follows every frame (the resize check): one build, the reader stays put.
        let zoom_step = |ui: &mut Ui, app: &mut HearthApp, z: f32| -> u32 {
            let builds = app.state.feed_builds;
            app.set_ui_zoom(ui, z);
            app.state.sync_feed_width_if_resized(ui, &mut app.ids);
            app.zoom_pass.sync(ui);
            ui.layout();
            app.state.feed_builds - builds
        };
        assert_eq!(zoom_step(&mut ui, &mut app, 1.2), 1, "built once, at the new width");
        assert_eq!(crate::theme::zoom(), 1.2);
        assert_eq!(HearthConfig::load_strict(&tmp.paths).unwrap().ui_zoom, 1.2, "saved");
        assert!(app.state.toast.as_deref().is_some_and(|t| t.starts_with("Zoom 120%")));
        let (scroll, max) = span(&ui);
        assert!((scroll / max - 0.4).abs() < 0.02, "the reader stays 40% down: {scroll} of {max}");

        // A reader following the bottom stays at the bottom.
        assert_eq!(zoom_step(&mut ui, &mut app, 1.0), 1);
        let (_, max) = span(&ui);
        if let hyperpane::widgets::Kind::List { scroll, .. } = &mut ui.nodes[list].kind {
            *scroll = max;
        }
        assert_eq!(zoom_step(&mut ui, &mut app, 1.2), 1);
        let (scroll, max) = span(&ui);
        assert!(scroll >= max - 1.0, "still at the bottom: {scroll} of {max}");

        // The window is too small for 150%: the zoom in force is capped, the choice is kept.
        ui.size = (1100.0, 700.0);
        app.set_ui_zoom(&mut ui, 1.5);
        assert_eq!(app.chosen_zoom, 1.5);
        assert_eq!(crate::theme::zoom(), 1.0, "1100x700 holds the 1020x640 layout only at 100%");
        assert!(app.state.toast.as_deref().is_some_and(|t| t.contains("100% fits this window")), "{:?}", app.state.toast);
        ui.size = (1600.0, 1000.0);
        app.apply_zoom(&mut ui);
        assert_eq!(crate::theme::zoom(), 1.5, "a bigger window lets it grow back");
        crate::theme::set_zoom(1.0);
        hyperpane::text::set_text_scale(1.0);
    }

    #[test]
    fn ctrl_equals_minus_and_zero_step_the_zoom() {
        use hyperpane::widgets::{Key, Mods};
        let ctrl = Mods { ctrl: true, ..Mods::NONE };
        let ctrl_shift = Mods { ctrl: true, shift: true, ..Mods::NONE };
        assert_eq!(zoom_key_step(Key::Punct('='), ctrl), Some(1));
        assert_eq!(zoom_key_step(Key::Punct('='), ctrl_shift), Some(1), "Ctrl++ is Ctrl+Shift+=");
        assert_eq!(zoom_key_step(Key::Punct('-'), ctrl), Some(-1));
        assert_eq!(zoom_key_step(Key::Digit(0), ctrl), Some(0));
        assert_eq!(zoom_key_step(Key::Punct('='), Mods::NONE), None);
        assert_eq!(zoom_key_step(Key::Punct('='), Mods { ctrl: true, alt: true, ..Mods::NONE }), None, "AltGr typing");
        assert_eq!(zoom_key_step(Key::Digit(1), ctrl), None);
    }

    #[test]
    fn save_config_guarded_refuses_to_overwrite_broken_config_json() {
        let tmp = TempStateDir::new("broken");
        let cfg_path = HearthConfig::config_path(&tmp.paths);
        let original = b"{ bad json";
        fs::write(&cfg_path, original).expect("write broken config");

        let err = save_config_guarded(&tmp.paths, |cfg| {
            cfg.poll_interval_secs = 10;
        })
        .expect_err("broken config must refuse save");

        assert!(
            err.contains("does not parse"),
            "expected parse error message, got: {err}"
        );
        let after = fs::read(&cfg_path).expect("read config after refused save");
        assert_eq!(after.as_slice(), original);
    }

    #[test]
    fn save_config_guarded_preserves_unmodified_fields_from_disk() {
        let tmp = TempStateDir::new("preserve");
        let mut initial = HearthConfig::default();
        initial.machine.name = Some("workstation-alpha".into());
        initial.machine.max_sessions = Some(4);
        initial.machine.projects.push(hearth_core::machine::MachineProject {
            path: r"D:\code\hearth".into(),
            name: Some("hearth".into()),
            private: true,
            spawn: hearth_core::machine::SpawnMode::SameFolder,
        });
        initial.gateway.enabled = true;
        initial.gateway.port = 8420;
        initial.gateway.bind = Some("192.168.1.42".into());
        initial.routes.default_floor_percent = 25;
        initial.poll_interval_secs = 3;
        initial.save(&tmp.paths).expect("save initial config");

        let (saved, _) = save_config_guarded(&tmp.paths, |cfg| {
            cfg.poll_interval_secs = 10;
        })
        .expect("guarded save should succeed");
        assert_eq!(saved.poll_interval_secs, 10);

        let reloaded = HearthConfig::load_strict(&tmp.paths).expect("reload saved config");
        assert_eq!(reloaded.poll_interval_secs, 10);
        assert_eq!(reloaded.machine, initial.machine);
        assert_eq!(reloaded.gateway, initial.gateway);
        assert_eq!(reloaded.routes.default_floor_percent, 25);
    }
}
