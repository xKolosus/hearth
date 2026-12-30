//! UI state structs, view enums, and widget ID registry (`Ids`).

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewMode {
    Focus,
    Gallery,
    Anvil,
    Claims,
    Charts,
    Chat,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarGrouping {
    ByRepo,
    Inbox,
}

/// Background-task logs of the selected session, plus its rows in the local artifacts index. Both are read on a
/// worker thread (see `focus_feed.rs`), so the UI thread only reads this cache.
#[derive(Default)]
pub(super) struct BgTasksCache {
    pub(super) session_id: Option<String>,
    pub(super) tasks: Vec<hearth_core::BackgroundTaskInfo>,
    pub(super) artifacts: Vec<hearth_core::SessionArtifact>,
    /// The session's non-image rows in the artifacts index (read-only, never a pass), newest first, with their
    /// total. Kept as they were when a read fails, cleared when the selection changes.
    pub(super) indexed: hearth_core::SessionFiles,
    pub(super) scanned_at: Option<std::time::Instant>,
    pub(super) pending: bool,
    pub(super) req_tx: Option<Sender<(hearth_core::HearthPaths, SessionRecord)>>,
    pub(super) res_rx: Option<Receiver<BgScanResult>>,
}

/// One worker answer: session id, its background tasks, its scanned artifacts and its indexed files (an `Err`
/// when the index could not be read, e.g. a busy database).
pub(super) type BgScanResult = (
    String,
    Vec<hearth_core::BackgroundTaskInfo>,
    Vec<hearth_core::SessionArtifact>,
    Result<hearth_core::SessionFiles, String>,
);

#[derive(Debug, Clone)]
pub struct ProviderUsageRow {
    pub provider: Provider,
    pub sessions: usize,
    pub active: usize,
    pub tokens: TokenUsage,
    pub mode_tag: &'static str,
}

#[derive(Default)]
pub struct ChartData {
    pub repo_labels: Vec<String>,
    pub repo_tokens: Vec<f64>,
    pub repo_value_labels: Vec<String>,
    pub repo_colors: Vec<Color>,
    pub provider_rows: Vec<ProviderUsageRow>,
    pub quota: Vec<QuotaBucket>,
    /// Those of them that say what is left of each plan (`counting_windows`).
    pub counting: Vec<QuotaBucket>,
    /// The Usage view's rows below the two subscriptions, as last built.
    pub(crate) other_plans: Vec<titlebar::PlanView>,
    /// Those rows say what is used, not what is left.
    pub(crate) other_plans_used: bool,
    pub now: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct QueuedMessage {
    pub id: i64,
    pub provider: Provider,
    pub session_id: Option<String>,
    pub repo: String,
    pub cwd: Option<PathBuf>,
    pub prompt: String,
    pub attachments: Vec<PathBuf>,
    #[allow(dead_code)]
    pub created_at: DateTime<Utc>,
}

#[derive(Default)]
pub struct LightboxData {
    pub images: Vec<PathBuf>,
    pub index: usize,
    pub decoded: Option<Rc<Image>>,
    pub loading: bool,
    pub req_id: u64,
}

#[derive(Debug)]
pub(super) struct LightboxResponse {
    pub req_id: u64,
    pub decoded: Option<DecodedThumb>,
}

#[derive(Debug)]
pub(super) struct DecodedThumb {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HistoryLoadMode {
    Latest,
    Older(u64),
    Newer(u64),
    Oldest,
}

pub(super) struct HistoryRequest {
    pub req_id: u64,
    pub session_id: String,
    pub path: PathBuf,
    pub provider: Provider,
    pub mode: HistoryLoadMode,
    pub include_tools: bool,
}

pub(super) struct HistoryResponse {
    pub req_id: u64,
    pub session_id: String,
    pub mode: HistoryLoadMode,
    pub result: Result<HistoryPage, String>,
}

/// Strictly bounded sliding window of conversation history for ONLY the active session.
/// Dropped immediately on session switch so memory never accumulates across visited sessions.
pub struct SessionHistoryState {
    pub session_id: String,
    pub source_path: PathBuf,
    pub provider: Provider,
    pub file_len: u64,
    pub messages: Vec<HistoryMessage>,
    pub start_offset: u64,
    pub end_offset: u64,
    pub has_older: bool,
    pub has_newer: bool,
    pub loading: bool,
    pub error: Option<String>,
}

pub struct Ids {
    pub bar: TitleBar,
    pub status_banner: Id,

    // Unified 36px Top Bar (Brand + Context Breadcrumb + Quiet Telemetry + Caption Controls)
    pub topbar_breadcrumb: Id,
    pub nav_focus: Id,
    pub nav_gallery: Id,
    pub nav_anvil: Id,
    pub nav_chat: Id,
    pub nav_ind_chat: Id,
    pub nav_charts: Id,
    pub nav_settings: Id,
    pub nav_ind_focus: Id,
    pub nav_ind_gallery: Id,
    pub nav_ind_anvil: Id,
    pub nav_ind_charts: Id,
    pub nav_ind_settings: Id,
    pub btn_toggle_sidebar: Id,
    /// The quiet chips (running, Anvil and lock, mail, plans) and their popovers.
    pub titlebar: super::titlebar::TitlebarIds,
    pub btn_toggle_aux: Id,

    // Left Forged Aside Rail (264px)
    pub search_input: Id,
    pub btn_search_clear: Id,
    /// "New session", first in the drawer. The header has its own while the drawer is closed.
    pub btn_new_session: Id,
    pub filters: super::filters::FilterIds,
    pub sidebar_repos_count: Id,
    #[allow(dead_code)]
    pub repo_list: Id,
    pub repo_buttons: Vec<(Id, Option<String>)>,
    pub repo_new_buttons: Vec<(Id, String)>,
    pub repo_worktrees_buttons: Vec<(Id, String, PathBuf)>,
    pub repo_chevron_buttons: Vec<(Id, String)>,
    pub btn_toggle_other_repos: Id,
    /// A hidden project's session asks something: the line above the list, its two texts.
    pub hidden_ask: Id,
    pub hidden_ask_title: Id,
    pub hidden_ask_text: Id,
    /// "3 projects hidden", under the list; opens the project picker.
    pub btn_hidden_projects: Id,
    pub hidden_projects_text: Id,
    pub sidebar_threads_divider: Id,
    pub sidebar_threads_section: Id,
    pub sidebar_threads_list: Id,
    pub thread_rows: Vec<(Id, Id, String)>,
    /// The sessions of the other PC in the list.
    pub other_rows: Vec<(Id, String)>,
    pub aside_sub_strip: Id,
    pub aside_agy_pip: Id,
    pub aside_claude_pip: Id,
    pub btn_aside_settings: Id,


    // Main view roots & full-detail image lightbox
    pub workspace_body: Id,
    /// What the title bar says of the open session, and its chips and buttons: not there while a first start sets up.
    pub bar_place: Id,
    pub bar_tools: Id,
    pub side: Id,
    /// The sidebar's right edge, dragged to resize it (the Inspector's is `aux_divider`).
    pub side_edge: Id,
    pub lightbox_view: Id,
    pub lightbox_title: Id,
    pub lightbox_counter: Id,
    pub lightbox_canvas: Id,
    pub btn_lightbox_prev: Id,
    pub btn_lightbox_next: Id,
    pub btn_lightbox_open: Id,
    pub btn_lightbox_close: Id,
    pub view_focus: Id,
    pub view_claims: Id,
    pub view_gallery: Id,
    pub view_charts: Id,
    pub view_settings: Id,
    /// The agent chat view and what its rows do.
    pub chat: super::chat::ChatIds,
    pub anvil: super::anvil_page::AnvilPageIds,
    pub builds: super::builds::BuildsIds,

    // Focus View: Center Conversation Canvas & Composer
    pub btn_back_to_parent: Id,
    pub insp_brand_icon: Id,
    pub insp_model: Id,
    pub insp_repo_badge: Id,
    pub insp_status_badge: Id,
    /// The selected session's pull request ("#123 open"), hidden when it has none.
    pub pr_header: PrHeader,
    pub insp_meta: Id,
    /// Opens the diff panel for the selected session.
    pub btn_show_diff: Id,
    pub btn_new_worktree: Id,
    pub btn_open_terminal: Id,
    pub btn_header_new: Id,
    pub insp_messages_list: Id,
    pub composer_wrap: Id,
    pub btn_hist_older: Option<Id>,
    pub btn_hist_oldest: Option<Id>,
    pub btn_hist_newer: Option<Id>,
    pub btn_hist_latest: Option<Id>,
    pub btn_hist_toggle_tools: Option<Id>,
    pub message_link_buttons: Vec<(Id, PathBuf)>,
    pub message_copy_buttons: Vec<(Id, String)>,
    /// Peer-session links on inline cross-agent mail cards; a click jumps straight to that session.
    pub mail_session_buttons: Vec<(Id, String)>,
    /// The "Sign in" buttons under Claude Code's expired-login notices; a click opens a terminal on `claude auth login`.
    pub login_buttons: Vec<Id>,
    pub btn_feed_back_to_parent: Option<(Id, String)>,
    pub subagent_open_buttons: Vec<(Id, String)>,
    pub btn_toggle_subagents: Option<Id>,
    pub btn_toggle_plan: Option<Id>,
    pub btn_subagents_show_all: Option<Id>,
    pub image_preview_buttons: Vec<(Id, Vec<PathBuf>, usize)>,
    pub live_run_strip: Id,
    pub live_run_dots: Id,
    pub live_run_label: Id,
    pub live_run_time: Id,
    pub live_run_preview: Id,
    pub btn_stop_run: Id,
    pub permission_bar: Id,
    pub permission_label: Id,
    pub btn_perm_approve: Id,
    pub btn_perm_deny: Id,
    pub question_panel: Id,
    pub question_option_buttons: Vec<(Id, usize, usize)>,
    pub btn_question_submit: Option<Id>,
    /// The box a long set of questions scrolls in.
    pub question_scroll: Option<Id>,
    /// The answers to what a run asks leave for.
    pub ask_buttons: Vec<(Id, super::AskButton)>,
    /// The buttons and lines of the cards under answers that changed files.
    pub turn_buttons: Vec<(Id, super::TurnButton)>,
    pub queue_tray: Id,
    pub queue_edit_buttons: Vec<(Id, i64)>,
    pub queue_send_now_buttons: Vec<(Id, i64)>,
    pub queue_remove_buttons: Vec<(Id, i64)>,
    pub composer_attachments_row: Id,
    pub attachment_remove_buttons: Vec<(Id, usize)>,
    pub insp_target_icon: Id,
    pub insp_target_label: Id,
    pub elsewhere: super::elsewhere::ElsewhereRow,
    pub other_note: super::other_pcs::OtherNote,
    pub run_picker_slot: Id,
    pub composer: Id,
    pub btn_attach: Id,
    /// Chooses a new session's folder; there while no session is selected.
    pub btn_folder: Id,
    pub btn_own_worktree: Id,
    pub btn_queue: Id,
    pub btn_send: Id,
    pub composer_quick_row: Id,
    pub btn_handoff: Id,
    pub btn_race_both: Id,

    // Focus View: Collapsible Right Auxiliary Pane (276px)
    pub aux_divider: Id,
    pub aux_pane: Id,
    /// The Session tab's sections, inside `aux_pane`.
    pub aux_list: Id,
    pub pages: super::pages::PagesIds,
    pub aux_status_badge: Id,
    pub aux_lifecycle_badge: Id,
    pub aux_turn_val: Id,
    pub aux_active_val: Id,
    pub aux_turns_val: Id,
    pub aux_updated_val: Id,
    pub aux_id_val: Id,
    pub btn_copy_session_id: Id,
    pub btn_copy_markdown: Id,
    pub btn_pin_session: Id,
    pub btn_archive_session: Id,
    pub aux_title_field: Id,
    pub btn_save_title: Id,
    pub aux_notes_field: Id,
    pub btn_save_notes: Id,
    pub aux_tokens_total: Id,
    pub aux_token_bar: Id,
    pub aux_tok_in: Id,
    pub aux_tok_out: Id,
    pub aux_tok_think: Id,
    pub aux_tok_cache: Id,
    pub aux_artifacts_count: Id,
    pub aux_artifacts_docs: Id,
    pub aux_artifact_open_buttons: Vec<(Id, PathBuf)>,
    /// The Inspector's image thumbnails (images, index). Owned by `refresh_aux_pane` alone, so a feed or gallery
    /// refresh (which clears `image_preview_buttons`) cannot leave them dead.
    pub aux_image_preview_buttons: Vec<(Id, Vec<PathBuf>, usize)>,
    pub aux_artifacts_grid: Id,
    pub btn_aux_view_gallery: Id,
    pub(super) bg_tasks_divider: Id,
    pub(super) bg_tasks_section: Id,
    pub btn_toggle_bg_tasks: Id,
    pub bg_tasks_header_label: Id,
    pub bg_tasks_list: Id,
    pub bg_task_open_buttons: Vec<(Id, PathBuf)>,
    /// Each build queue card, its job, and the list it stands in.
    pub job_cards: Vec<(Id, u64, Id)>,
    pub aux_lock_badge: Id,
    pub aux_coord_body: Id,
    pub btn_clean_worktree: Id,
    pub btn_aux_open_claims: Id,


    // Claims & Lock view
    pub claims_overlap_banner: Id,
    pub claims_overlap_text: Id,
    pub claim_repo_field: Id,
    pub claim_area_field: Id,
    pub claim_provider_choice: Id,
    pub claim_purpose_field: Id,
    pub btn_add_claim: Id,
    pub claims_count: Id,
    pub claims_list: Id,
    pub claim_release_buttons: Vec<(Id, String)>,
    pub lock_status_badge: Id,
    pub lock_detail_text: Id,
    /// "Show more" under a long queue.
    pub btn_more_jobs: Option<Id>,
    pub lock_repo_field: Id,
    pub lock_cmd_field: Id,
    pub btn_acquire_lock: Id,
    pub btn_release_lock: Id,

    // Gallery view
    pub gallery_repo_choice: Id,
    /// The projects its picker lists, after "All workspaces".
    pub gallery_repos: Vec<String>,
    /// "Show more" under the pictures, while there are more.
    pub btn_gallery_more: Option<Id>,
    pub gallery_count: Id,
    pub gallery_list: Id,
    pub gallery_open_buttons: Vec<(Id, PathBuf)>,
    // C3: separate canvas lists per owner so refresh_aux_pane never clears feed previews.
    pub feed_thumb_canvases: Vec<(Id, PathBuf)>,
    pub aux_thumb_canvases: Vec<(Id, PathBuf)>,
    pub gallery_thumb_canvases: Vec<(Id, PathBuf)>,
    pub composer_thumb_canvases: Vec<(Id, PathBuf)>,

    // Charts view
    pub chart_tokens_by_repo: Id,
    pub chart_sessions_by_provider: Id,
    pub quota_gauges_canvas: Id,
    pub other_plans: Id,
    pub quota_title: Id,
    pub quota_freshness_label: Id,

    // Settings & Subscriptions view
    pub set: super::build_settings::SetIds,
    pub platforms: super::platforms::PlatformForm,
    pub phone: super::phone_card::PhoneCard,
    pub other_card: super::other_pc_card::OtherPcCard,
    /// The collapsible sections of the right pane, top to bottom, and the TEAM section's own body.
    pub aux_sections: Vec<AuxSectionIds>,
    pub aux_team_body: Id,
    /// Clicks inside the Team block of the feed.
    pub team_clicks: Vec<(Id, TeamClick)>,
    /// Right-click context menu target registry keyed by widget node ID.
    pub context_targets: HashMap<Id, super::ContextMenuTarget>,
    /// Standalone Calm Charcoal in-app Artifact Preview modal widget IDs.
    pub artifact_preview: super::ArtifactPreviewIds,
    pub phone_tab: super::phone_tab::PhoneTabIds,
}

impl Ids {
    /// The Inspector's tabs, from left to right.
    pub fn inspector_tabs(&self) -> [Id; 4] {
        [self.pages.tab_session, self.pages.tab_changes, self.pages.tab_pages, self.phone_tab.tab]
    }

    /// Registers (or replaces) the context-menu target attached to `id`.
    pub fn set_context_target(&mut self, id: Id, target: super::ContextMenuTarget) {
        self.context_targets.insert(id, target);
    }

    /// Removes detached widget IDs from `context_targets` right after `ui.clear(...)`.
    pub fn prune_context_targets(&mut self, ui: &Ui) {
        self.context_targets.retain(|id, _| {
            ui.nodes
                .get(*id)
                .is_some_and(|n| *id == ui.root || n.parent.is_some())
        });
    }
}

pub struct RelayUiState {
    pub palette: Palette,
    /// Every Hearth picker in the window (`pickers.rs`).
    pub pickers: crate::pickers::Pickers,
    pub snapshot: WorkspaceSnapshot,
    pub config: HearthConfig,
    pub config_parse_error: Option<String>,
    pub diagnostics: SystemDiagnostics,
    pub diagnostics_loaded: bool,
    pub settings: super::build_settings::SettingsState,
    pub view: ViewMode,
    pub show_aux_pane: bool,
    pub pages: super::pages::PagesState,
    pub phone_tab: super::phone_tab::PhoneTab,
    pub site: super::site::SiteState,
    pub dev_pages: super::dev_pages::DevPagesState,
    pub sidebar_hidden_manual: bool,
    /// Which sessions the list and the Gallery show, and whose; none is everyone's.
    pub show: super::filters::SessionShow,
    pub only: Vec<Provider>,
    pub other: super::other_pcs::OtherPcs,
    pub draft_provider: Provider,
    /// The folder chosen for new sessions; a project chosen in the sidebar takes its place.
    pub draft_folder: Option<PathBuf>,
    /// Pending mid-chat provider switch for the selected session: `(session_id, target_provider, target_choice)`.
    pub pending_switch: Option<(String, Provider, hearth_core::RunChoice)>,
    /// Continuation links (`child_session_id -> parent_session_id`) so cross-provider switches render as one thread.
    pub thread_links: HashMap<String, String>,
    /// The new session gets a worktree of its own, made when its first message is sent.
    pub own_worktree: bool,
    /// Why a worktree can not be made for it, until it is tried again.
    pub worktree_refused: Option<String>,
    /// It is being made now: its first message goes once it is there.
    pub worktree_making: bool,
    /// The message of a new session that never began, while its page was not open any more: the next new page has it.
    pub unsent: Option<String>,
    /// Sessions that began in this window, as they stand in the list until their transcripts are found.
    pub(super) begun: Vec<SessionRecord>,
    /// Where the lines of the sessions that worked since the window opened stand.
    pub(super) places: HashMap<String, super::row_state::Place>,
    pub(super) looked: bool,
    /// The order the list keeps while the pointer is on it.
    pub(super) list_held: Option<HashMap<String, usize>>,
    /// The list changed while a line of it was pressed: it is drawn again once that is let go.
    pub(super) list_waits: bool,
    /// The run that ended last in each session: its message and answer stay in view until the transcript holds them.
    pub landed: HashMap<String, crate::runs::ActiveRun>,
    /// The part that was written of the answers someone stopped.
    pub stopped: crate::stopped::StoppedAnswers,
    /// What the answers changed.
    pub turns: crate::turn_log::TurnLog,
    /// The session whose work is on its way into its main branch, and how far.
    pub bringing: Option<(String, super::LandState)>,
    /// The older conversations read for a search or the archive, once they are (see [`RelayUiState::add_older`]).
    pub older: Option<HashSet<String>>,
    /// When a run of Hearth's own last ended in each session (see [`WorkspaceSnapshot::settle`]).
    pub ended_here: HashMap<String, DateTime<Utc>>,
    /// The last message that got no answer in each session (none when it never began): who was asked, and why.
    pub failures: HashMap<Option<String>, (Provider, String)>,
    /// The subscriptions whose quota could not be read, and why.
    pub quota_trouble: Vec<(Provider, String)>,
    /// The model picked beside the composer, where one is: a plan with a limit for each family is spoken for by its own.
    pub chosen_models: HashMap<Provider, String>,
    /// The providers this PC can use; `None` before that was looked up.
    pub set_up: Option<Vec<Provider>>,
    pub sidebar_grouping: SidebarGrouping,
    pub expanded_repos: HashSet<String>,
    /// Which repo folders are no projects, looked up once each.
    /// Projects the lists leave out, in lowercase (`HearthConfig::hidden_projects`).
    pub hidden_projects: std::collections::HashSet<String>,
    pub(super) other_paths: std::cell::RefCell<std::collections::HashMap<std::path::PathBuf, bool>>,
    /// The small picture of each project.
    pub(super) project_icons: crate::project_icons::ProjectIcons,
    /// Which conversations an agent began.
    pub(super) openings: super::sections::Openings,
    pub collapsed_repos: HashSet<String>,
    pub selected_repo: Option<String>,
    pub selected_session_id: Option<String>,
    pub composing_new_session: bool,
    pub search_query: String,
    /// How many pictures the Gallery shows now.
    pub(super) gallery_shown: usize,
    pub subagents_expanded: Option<bool>,
    /// Whether the person opened or folded the plan; `None` leaves it to whether the session works.
    pub plan_open: Option<bool>,
    /// The build queue's jobs whose details are shown.
    pub open_jobs: HashSet<u64>,
    /// How many jobs of a long build queue show.
    pub(super) jobs_shown: usize,
    /// Every job that ended today is listed on Anvil's page, not only the last few.
    pub(super) all_ended: bool,
    /// "How it works" covers Anvil's page, in a window too narrow for both.
    pub(super) anvil_help_over: bool,
    /// The widths of the window and of Anvil's page when it was last fitted to them.
    pub(super) anvil_width: [f32; 2],
    pub ended_today: Option<super::anvil_page::EndedToday>,
    pub subagents_show_all: bool,
    pub bg_tasks_expanded: Option<bool>,
    /// The app's data paths for the background-tasks scan; `None` (tests, screenshots) scans nothing.
    pub tasks_paths: Option<hearth_core::HearthPaths>,
    pub(super) bg_tasks: BgTasksCache,
    pub show_other_repos: bool,
    /// Agent runs in flight, at most one per session.
    pub runs: Runs,
    /// Pull requests of the sessions on `hearth/` branches, by checkout.
    pub pr_badges: PrBadges,
    /// Latest live Anvil status + unread mail counts from `hearth serve`.
    pub anvil_status: Option<hearth_core::serve::StatusView>,
    pub toast: Option<String>,
    pub chart_data: Rc<RefCell<ChartData>>,
    pub insp_provider_state: Rc<Cell<Option<Provider>>>,
    pub aux_token_state: Rc<RefCell<TokenUsage>>,
    pub thumbs: HashMap<PathBuf, Option<Rc<Image>>>,
    pub(super) thumbs_shared: Rc<RefCell<HashMap<PathBuf, Option<Rc<Image>>>>>,
    pub(super) thumbs_pending: HashSet<PathBuf>,
    pub(super) thumb_req_tx: Option<Sender<PathBuf>>,
    pub(super) thumb_res_rx: Option<Receiver<(PathBuf, Option<DecodedThumb>)>>,
    pub(super) thumb_sync_mode: bool,
    pub show_history_tools: bool,
    pub active_history: Option<SessionHistoryState>,
    pub(super) history_req_seq: u64,
    pub(super) history_pending_req: Option<u64>,
    pub(super) history_req_tx: Option<Sender<HistoryRequest>>,
    pub(super) history_res_rx: Option<Receiver<HistoryResponse>>,
    pub(crate) live_answer: super::live_answer::LiveAnswer,
    /// What is open and what is folded in the conversation.
    pub(super) feed_folds: super::feed_folds::FeedFolds,
    pub live_anim_phase: Rc<Cell<f32>>,
    pub pending_attachments: Vec<PathBuf>,
    /// What was written and not sent, by session (`None`: the new-session page), while another one is open.
    pub(crate) drafts: HashMap<Option<String>, super::composer::Draft>,
    /// Whose words the message box holds now; `None` until the window has run once.
    pub(crate) box_of: Option<Option<String>>,
    /// Sessions whose last answer failed while another one was open: their rows say so until they are opened.
    pub failed_unseen: HashSet<String>,
    /// Sessions whose answer to a message from Hearth came while something else was open.
    /// True when it ends with a question to the person.
    pub finished_unseen: HashMap<String, bool>,
    /// The sessions the list shows above the projects, as it was drawn last.
    pub(super) sections: HashMap<String, super::sections::Section>,
    /// What waits for the person, what blocks an agent first.
    pub(super) asking: Vec<String>,
    /// Those of them that the key opened already.
    pub(super) asked_round: Vec<String>,
    /// The sessions with a job in the build queue, and whether it runs.
    pub(super) jobs_of: HashMap<String, bool>,
    pub message_queue: VecDeque<QueuedMessage>,
    /// What the person sent from Hearth to sessions open in another app (`HearthDb::person_messages`).
    /// The session whose "Continue here" was pressed once and waits for a yes.
    pub(super) takeover_asked: Option<String>,
    pub(super) sent_mail: Vec<hearth_core::mailbox::AgentMessage>,
    /// Recent cross-agent mail (`from_session_id IS NOT NULL`), rendered inline inside each session's feed.
    pub(super) agent_mail: Vec<hearth_core::mailbox::AgentMessage>,
    pub chat: super::chat::ChatState,
    pub(super) queue_seq: i64,
    pub(super) title_loaded_session_id: Option<String>,
    pub(super) notes_loaded_session_id: Option<String>,
    pub question_selections: HashMap<usize, Vec<usize>>,
    pub(super) question_session_id: Option<String>,
    pub lightbox_open: bool,
    pub lightbox: Rc<RefCell<LightboxData>>,
    pub(super) lightbox_req_tx: Option<Sender<(u64, PathBuf)>>,
    pub(super) lightbox_res_rx: Option<Receiver<LightboxResponse>>,
    pub(super) snapshot_sig: u64,
    pub(super) selected_sig: u64,
    pub(super) threads_sig: u64,
    pub(crate) last_feed_w: f32,
    /// The conversation's messages as nodes, in order (a run of tool calls is one).
    pub(super) feed_items: Vec<Id>,
    /// The text selected in the feed, from where to where, while the feed is built again.
    pub(crate) feed_selection: Option<(FeedText, FeedText)>,
    /// The session the feed was last built for.
    pub(super) feed_session: Option<String>,
    /// Which of them stand in for a message outside the view, not wrapped at the feed's width.
    pub(super) feed_unwrapped: Vec<bool>,
    /// Build only the messages near the view (while a panel is dragged).
    pub(crate) wrap_seen_only: bool,
    /// How many times the feed was built (tests count rebuilds).
    #[cfg(test)]
    pub(crate) feed_builds: u32,
    /// Delegation links, the Team block's folds and the inspector sections' open state.
    pub team: TeamUiState,
    /// Multi-selected session IDs for bulk context-menu actions.
    pub selected_session_ids: HashSet<String>,
    /// Multi-selected Gallery image paths for bulk context-menu actions.
    pub selected_gallery_paths: HashSet<PathBuf>,
    /// In-app Calm Charcoal Artifact Preview modal state.
    pub artifact_preview: super::ArtifactPreviewState,
}

/// A collapsible section of the right inspector pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuxSection {
    Team,
    Tasks,
    Artifacts,
    Session,
    Notes,
    Tokens,
    Coordination,
}

impl AuxSection {
    pub const ALL: [AuxSection; 7] = [
        AuxSection::Team,
        AuxSection::Tasks,
        AuxSection::Artifacts,
        AuxSection::Session,
        AuxSection::Notes,
        AuxSection::Tokens,
        AuxSection::Coordination,
    ];

    pub fn bit(self) -> u8 {
        1 << (self as u8)
    }

    /// Team and Tokens start open, the rest closed.
    pub fn default_open(self) -> bool {
        matches!(self, AuxSection::Team | AuxSection::Tokens)
    }

    pub fn title(self) -> &'static str {
        match self {
            AuxSection::Team => "TEAM",
            AuxSection::Tasks => "TASKS",
            AuxSection::Artifacts => "ARTIFACTS",
            AuxSection::Session => "SESSION",
            AuxSection::Notes => "NOTES",
            AuxSection::Tokens => "TOKENS",
            AuxSection::Coordination => "COORDINATION",
        }
    }
}

/// The nodes of one inspector section: its card, its clickable header and the one-line summary in that header.
#[derive(Debug, Clone, Copy)]
pub struct AuxSectionIds {
    pub kind: AuxSection,
    pub card: Id,
    pub header: Id,
    pub chevron: Id,
    pub summary: Id,
    /// The divider line after the card, when it needs to follow the card's visibility.
    pub after: Option<Id>,
}

/// What a click in the Team block means.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TeamClick {
    /// Fold or unfold the branch under this session.
    Fold(String),
    /// Expand or fold the finished children of this session.
    Finished(String),
}

/// What the Team block and the inspector sections remember between refreshes.
pub struct TeamUiState {
    /// Child session id to the lead that handed it work: read from hearth.db once per snapshot refresh.
    pub delegations: HashMap<String, String>,
    /// Those of them an agent started itself, which the sidebar lists under their starter.
    pub started: HashMap<String, String>,
    /// Sessions whose branch is folded.
    pub folded: HashSet<String>,
    /// Parents whose finished children are shown instead of one summary row.
    pub finished_open: HashSet<String>,
    /// One bit per `AuxSection`: set when the section is open. Shared with the chevron drawings.
    pub aux_open: Rc<Cell<u8>>,
}

impl TeamUiState {
    pub fn new() -> Self {
        let open = AuxSection::ALL.iter().filter(|s| s.default_open()).fold(0, |acc, s| acc | s.bit());
        TeamUiState {
            delegations: HashMap::new(),
            started: HashMap::new(),
            folded: HashSet::new(),
            finished_open: HashSet::new(),
            aux_open: Rc::new(Cell::new(open)),
        }
    }

    pub fn is_open(&self, s: AuxSection) -> bool {
        self.aux_open.get() & s.bit() != 0
    }

    pub fn toggle(&self, s: AuxSection) {
        self.aux_open.set(self.aux_open.get() ^ s.bit());
    }
}
