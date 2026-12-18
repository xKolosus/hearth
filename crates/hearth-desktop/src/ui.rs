use crate::format::{parse_rich_message, ContentBlock, ExtractedLink};
#[cfg(test)]
use crate::logos::draw_google_g;
use crate::logos::{
    draw_antigravity_logo, draw_claude_burst, draw_claude_logo, draw_gemini_spark,
    draw_hearth_emblem, draw_hearth_pulse_dots,
};
use crate::theme::{
    btn, caption_btn, fonts, provider_colors, status_colors, theme_for, Palette, DARK,
};
use chrono::{DateTime, Utc};
use hearth_core::{
    fmt_bytes, format_ago, format_duration, format_tokens, format_until, read_history_after,
    read_history_before, truncate_clean, DefaultView, GalleryImage, HearthConfig, HistoryMessage,
    HistoryPage, PersistedQueuedMessage, Provider, QuotaBucket, SessionLifecycle, SessionRecord,
    SessionStatus, SystemDiagnostics, TerminalPreference, TokenUsage, WorkspaceSnapshot,
};
use hyperpane::canvas::{Canvas, Color, Image, Rect};
use hyperpane::chart;
use hyperpane::platform::TitleBar;
use hyperpane::text;
use hyperpane::widgets::{
    Align, Button, Choice, Ellipsis, Field, Icon, Id, Kind, Label, Len, Paragraph, ShortcutTarget,
    Style, Toggle, Ui,
};
use std::cell::{Cell, RefCell};
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
#[cfg(test)]
use std::time::Instant;
use crate::pr_badge::{PrBadges, PrHeader};
use crate::runs::{ActiveRun, Runs};

pub const ACTION_REFRESH: u32 = 1;
pub const ACTION_VIEW_FOCUS: u32 = 2;
pub const ACTION_VIEW_FLEET: u32 = 3;
pub const ACTION_VIEW_GALLERY: u32 = 4;
pub const ACTION_VIEW_CLAIMS: u32 = 5;
pub const ACTION_VIEW_CHARTS: u32 = 6;
pub const ACTION_FOCUS_SEARCH: u32 = 7;
pub const ACTION_TOGGLE_AUX: u32 = 8;
pub const ACTION_HANDOFF: u32 = 9;
pub const ACTION_VIEW_SETTINGS: u32 = 10;

const MAX_SESSION_CARDS_PER_COL: usize = 60;
const MAX_SIDEBAR_THREADS: usize = 50;
const MAX_GALLERY_ITEMS: usize = 36;
const MAX_THUMB_CACHE: usize = 128;
const MAX_IMAGE_FILE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_IMAGE_PIXELS: u64 = 40_000_000;
const HISTORY_PAGE_SIZE: usize = 30;
const HISTORY_WINDOW_MAX: usize = 60;

const EFFORT_LEVELS: &[&str] = &["low", "medium", "high", "xhigh", "max"];
const POLL_INTERVAL_LABELS: &[&str] = &["2s", "3s", "5s", "10s", "Manual"];
const POLL_INTERVAL_SECS: &[u64] = &[2, 3, 5, 10, 0];
const MAX_SESSIONS_LABELS: &[&str] = &["40", "80", "150"];
const MAX_SESSIONS_VALS: &[usize] = &[40, 80, 150];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewMode {
    Focus,
    Fleet,
    Gallery,
    Claims,
    Charts,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderFilter {
    Both,
    Google,
    Anthropic,
}

#[derive(Default)]
pub struct ChartData {
    pub repo_labels: Vec<String>,
    pub repo_tokens: Vec<f64>,
    pub repo_value_labels: Vec<String>,
    pub repo_colors: Vec<Color>,
    pub provider_labels: Vec<String>,
    pub provider_counts: Vec<f64>,
    pub provider_value_labels: Vec<String>,
    pub provider_colors: Vec<Color>,
    pub quota: Vec<QuotaBucket>,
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
struct LightboxResponse {
    req_id: u64,
    decoded: Option<DecodedThumb>,
}

#[derive(Debug)]
struct DecodedThumb {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HistoryLoadMode {
    Latest,
    Older(u64),
    Newer(u64),
    Oldest,
}

struct HistoryRequest {
    req_id: u64,
    session_id: String,
    path: PathBuf,
    provider: Provider,
    mode: HistoryLoadMode,
    include_tools: bool,
}

struct HistoryResponse {
    req_id: u64,
    session_id: String,
    mode: HistoryLoadMode,
    result: Result<HistoryPage, String>,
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
    pub btn_refresh: Id,
    pub btn_quota_refresh: Id,

    // Unified 42px Top Bar (Brand + Inline Tabs + Quiet Telemetry + Caption Controls)
    pub nav_focus: Id,
    pub nav_fleet: Id,
    pub nav_gallery: Id,
    pub nav_claims: Id,
    pub nav_charts: Id,
    pub nav_settings: Id,
    pub nav_ind_focus: Id,
    pub nav_ind_fleet: Id,
    pub nav_ind_gallery: Id,
    pub nav_ind_claims: Id,
    pub nav_ind_charts: Id,
    pub nav_ind_settings: Id,
    pub pill_google: Id,
    pub kpi_google_text: Id,
    pub kpi_google_quota_bar: Id,
    pub pill_anthropic: Id,
    pub kpi_anthropic_text: Id,
    pub kpi_anthropic_quota_bar: Id,
    pub pill_coord: Id,
    pub pill_coord_dot: Id,
    pub kpi_coord_text: Id,
    pub btn_toggle_aux: Id,

    // Left Forged Aside Rail (264px)
    pub search_input: Id,
    pub btn_search_clear: Id,
    pub btn_active_only: Id,
    pub btn_show_subagents: Id,
    pub btn_show_archived: Id,
    pub filter_both: Id,
    pub filter_google: Id,
    pub filter_anthropic: Id,
    pub sidebar_repos_count: Id,
    pub repo_list: Id,
    pub repo_buttons: Vec<(Id, Option<String>)>,
    pub btn_toggle_other_repos: Id,
    pub sidebar_threads_divider: Id,
    pub sidebar_threads_section: Id,
    pub sidebar_threads_count: Id,
    pub sidebar_threads_list: Id,
    pub thread_rows: Vec<(Id, Id, String)>,
    pub aside_sub_strip: Id,
    pub aside_agy_pip: Id,
    pub aside_claude_pip: Id,
    pub btn_aside_settings: Id,

    // Shared Needs-Attention Triage Strip (Focus + Fleet)
    pub triage_strip: Id,
    pub triage_divider: Id,
    pub triage_dot: Id,
    pub triage_text: Id,
    pub btn_jump_active: Id,

    // Main view roots & full-detail image lightbox
    pub workspace_body: Id,
    pub lightbox_view: Id,
    pub lightbox_title: Id,
    pub lightbox_counter: Id,
    pub lightbox_canvas: Id,
    pub btn_lightbox_prev: Id,
    pub btn_lightbox_next: Id,
    pub btn_lightbox_open: Id,
    pub btn_lightbox_close: Id,
    pub view_focus: Id,
    pub view_fleet: Id,
    pub view_claims: Id,
    pub view_gallery: Id,
    pub view_charts: Id,
    pub view_settings: Id,

    // Focus View: Center Conversation Canvas & Composer
    pub insp_brand_icon: Id,
    pub insp_model: Id,
    pub insp_repo_badge: Id,
    pub insp_status_badge: Id,
    /// The selected session's pull request ("#123 open"), hidden when it has none.
    pub pr_header: PrHeader,
    pub insp_meta: Id,
    /// Opens the diff panel for the selected session.
    pub btn_show_diff: Id,
    pub btn_open_terminal: Id,
    pub btn_header_new_google: Id,
    pub btn_header_new_anthropic: Id,
    pub insp_messages_list: Id,
    pub btn_hist_older: Option<Id>,
    pub btn_hist_oldest: Option<Id>,
    pub btn_hist_newer: Option<Id>,
    pub btn_hist_latest: Option<Id>,
    pub btn_hist_toggle_tools: Option<Id>,
    pub message_link_buttons: Vec<(Id, PathBuf)>,
    pub message_copy_buttons: Vec<(Id, String)>,
    pub image_preview_buttons: Vec<(Id, Vec<PathBuf>, usize)>,
    pub live_run_strip: Id,
    pub live_run_dots: Id,
    pub live_run_label: Id,
    pub live_run_preview: Id,
    pub btn_stop_run: Id,
    pub permission_bar: Id,
    pub permission_label: Id,
    pub btn_perm_approve: Id,
    pub btn_perm_deny: Id,
    pub question_panel: Id,
    pub question_option_buttons: Vec<(Id, usize, usize)>,
    pub btn_question_submit: Option<Id>,
    pub queue_tray: Id,
    pub queue_edit_buttons: Vec<(Id, i64)>,
    pub queue_send_now_buttons: Vec<(Id, i64)>,
    pub queue_remove_buttons: Vec<(Id, i64)>,
    pub composer_attachments_row: Id,
    pub attachment_remove_buttons: Vec<(Id, usize)>,
    pub insp_target_icon: Id,
    pub insp_target_label: Id,
    pub run_picker_slot: Id,
    pub composer: Id,
    pub btn_attach: Id,
    pub btn_perm_mode: Id,
    pub btn_queue: Id,
    pub btn_send: Id,
    pub btn_handoff: Id,
    pub btn_new_google: Id,
    pub btn_new_anthropic: Id,

    // Focus View: Collapsible Right Auxiliary Pane (296px)
    pub aux_divider: Id,
    pub aux_pane: Id,
    pub aux_status_badge: Id,
    pub aux_lifecycle_badge: Id,
    pub aux_turn_val: Id,
    pub aux_active_val: Id,
    pub aux_turns_val: Id,
    pub aux_updated_val: Id,
    pub aux_id_val: Id,
    pub btn_copy_session_id: Id,
    pub btn_pin_session: Id,
    pub btn_archive_session: Id,
    pub aux_notes_field: Id,
    pub btn_save_notes: Id,
    pub aux_tokens_total: Id,
    pub aux_token_bar: Id,
    pub aux_tok_in: Id,
    pub aux_tok_out: Id,
    pub aux_tok_think: Id,
    pub aux_tok_cache: Id,
    pub aux_artifacts_count: Id,
    pub aux_artifacts_grid: Id,
    pub btn_aux_view_gallery: Id,
    pub aux_lock_badge: Id,
    pub aux_coord_body: Id,
    pub btn_aux_open_claims: Id,

    // Fleet View: Full-Height Dual-Provider Split Board
    pub col_google: Id,
    pub col_google_count: Id,
    pub list_google: Id,
    pub col_divider: Id,
    pub col_anthropic: Id,
    pub col_anthropic_count: Id,
    pub list_anthropic: Id,
    pub session_cards: Vec<(Id, String)>,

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
    pub lock_repo_field: Id,
    pub lock_cmd_field: Id,
    pub btn_acquire_lock: Id,
    pub btn_release_lock: Id,

    // Gallery view
    pub gallery_count: Id,
    pub gallery_list: Id,
    pub gallery_open_buttons: Vec<(Id, PathBuf)>,
    // C3: separate canvas lists per owner so refresh_aux_pane never clears feed previews.
    pub feed_thumb_canvases: Vec<(Id, PathBuf)>,
    pub aux_thumb_canvases: Vec<(Id, PathBuf)>,
    pub gallery_thumb_canvases: Vec<(Id, PathBuf)>,

    // Charts view
    pub chart_tokens_by_repo: Id,
    pub chart_sessions_by_provider: Id,
    pub quota_gauges_canvas: Id,
    pub charts_token_summary: Id,

    // Settings & Subscriptions view
    pub set_config_path_label: Id,
    pub btn_set_probe: Id,
    pub btn_set_reset: Id,
    pub btn_set_save: Id,
    pub set_g_status_badge: Id,
    pub set_g_mcp_badge: Id,
    pub set_g_bin_info: Id,
    pub set_g_dir_info: Id,
    pub set_g_enabled: Id,
    pub set_g_binary: Id,
    pub set_g_model: Id,
    pub set_g_effort: Id,
    pub set_g_skip_perms: Id,
    pub btn_set_g_test: Id,
    pub btn_set_g_mcp: Id,
    pub btn_set_g_login: Id,
    pub set_a_status_badge: Id,
    pub set_a_bin_info: Id,
    pub set_a_dir_info: Id,
    pub set_a_enabled: Id,
    pub set_a_binary: Id,
    pub set_a_model: Id,
    pub set_a_effort: Id,
    pub set_a_skip_perms: Id,
    pub btn_set_a_verify: Id,
    pub btn_set_a_login: Id,
    pub set_code_roots: Id,
    pub set_poll_choice: Id,
    pub set_default_view_choice: Id,
    pub set_max_sessions_choice: Id,
    pub set_auto_quota: Id,
    pub set_show_aux_default: Id,
    pub set_terminal_choice: Id,
    pub set_wezterm_path: Id,
    pub set_wezterm_badge: Id,
    pub set_state_dir_label: Id,
    pub btn_set_open_state_dir: Id,
}

pub struct RelayUiState {
    pub palette: Palette,
    pub snapshot: WorkspaceSnapshot,
    pub config: HearthConfig,
    pub diagnostics: SystemDiagnostics,
    pub diagnostics_loaded: bool,
    pub view: ViewMode,
    pub show_aux_pane: bool,
    pub provider_filter: ProviderFilter,
    pub selected_repo: Option<String>,
    pub selected_session_id: Option<String>,
    pub search_query: String,
    pub active_only: bool,
    pub show_subagents: bool,
    pub show_archived: bool,
    pub show_other_repos: bool,
    /// Agent runs in flight, at most one per session.
    pub runs: Runs,
    /// Pull requests of the sessions on `hearth/` branches, by checkout (main.rs's PrWatch fills them in).
    pub pr_badges: PrBadges,
    /// Latest live Anvil status + unread mail counts from `hearth serve`.
    pub anvil_status: Option<hearth_core::serve::StatusView>,
    pub toast: Option<String>,
    pub chart_data: Rc<RefCell<ChartData>>,
    pub insp_provider_state: Rc<Cell<Option<Provider>>>,
    pub aux_token_state: Rc<RefCell<TokenUsage>>,
    pub thumbs: HashMap<PathBuf, Option<Rc<Image>>>,
    thumbs_shared: Rc<RefCell<HashMap<PathBuf, Option<Rc<Image>>>>>,
    thumbs_pending: HashSet<PathBuf>,
    thumb_req_tx: Option<Sender<PathBuf>>,
    thumb_res_rx: Option<Receiver<(PathBuf, Option<DecodedThumb>)>>,
    thumb_sync_mode: bool,
    pub show_history_tools: bool,
    pub active_history: Option<SessionHistoryState>,
    history_req_seq: u64,
    history_pending_req: Option<u64>,
    history_req_tx: Option<Sender<HistoryRequest>>,
    history_res_rx: Option<Receiver<HistoryResponse>>,
    pub live_anim_phase: Rc<Cell<f32>>,
    pub pending_attachments: Vec<PathBuf>,
    pub message_queue: VecDeque<QueuedMessage>,
    queue_seq: i64,
    notes_loaded_session_id: Option<String>,
    pub question_selections: HashMap<usize, Vec<usize>>,
    question_session_id: Option<String>,
    pub lightbox_open: bool,
    pub lightbox: Rc<RefCell<LightboxData>>,
    lightbox_req_tx: Option<Sender<(u64, PathBuf)>>,
    lightbox_res_rx: Option<Receiver<LightboxResponse>>,
    snapshot_sig: u64,
    selected_sig: u64,
    threads_sig: u64,
    last_feed_w: f32,
}

pub fn empty_snapshot() -> WorkspaceSnapshot {
    WorkspaceSnapshot {
        generated_at: Utc::now(),
        repos: Vec::new(),
        all_sessions: Vec::new(),
        quota: Vec::new(),
        claims: Vec::new(),
        overlaps: Vec::new(),
        build_lock: None,
        ledger_runs: Vec::new(),
        gallery: Vec::new(),
    }
}

#[cfg(test)]
pub fn build(snapshot: WorkspaceSnapshot) -> (Ui, Ids, RelayUiState) {
    build_with_config_inner(
        snapshot,
        HearthConfig::default(),
        SystemDiagnostics::default(),
        false,
        true,
    )
}

pub fn build_with_config(
    snapshot: WorkspaceSnapshot,
    config: HearthConfig,
    diagnostics: SystemDiagnostics,
    diagnostics_loaded: bool,
) -> (Ui, Ids, RelayUiState) {
    build_with_config_inner(snapshot, config, diagnostics, diagnostics_loaded, false)
}

fn build_with_config_inner(
    snapshot: WorkspaceSnapshot,
    config: HearthConfig,
    diagnostics: SystemDiagnostics,
    diagnostics_loaded: bool,
    thumb_sync_mode: bool,
) -> (Ui, Ids, RelayUiState) {
    let p = DARK;
    let f = fonts();
    let th = theme_for(&p);
    let mut ui = Ui::new(th);
    let root = ui.root;

    let chart_data = Rc::new(RefCell::new(ChartData {
        now: snapshot.generated_at,
        quota: snapshot.quota.clone(),
        ..ChartData::default()
    }));
    let insp_provider_state: Rc<Cell<Option<Provider>>> = Rc::new(Cell::new(None));
    let aux_token_state: Rc<RefCell<TokenUsage>> = Rc::new(RefCell::new(TokenUsage::default()));
    let live_anim_phase: Rc<Cell<f32>> = Rc::new(Cell::new(0.0));
    let lightbox: Rc<RefCell<LightboxData>> = Rc::new(RefCell::new(LightboxData::default()));

    // -------------------------------------------------------------------------
    // 1. Unified Single 42px Top Header Bar (Brand + Inline Tabs + Quiet Telemetry)
    // -------------------------------------------------------------------------
    let bar = ui.row(
        root,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(42.0))
            .pad(12.0, 0.0, 0.0, 0.0)
            .cross(Align::Center)
            .gap(0.0)
            .fill(p.bar),
    );

    // Brand mark: 24x24 Forged H-Gate + Hearth wordmark
    let brand_group = ui.row(
        bar,
        Style::new()
            .h(Len::Fill(1.0))
            .pad(0.0, 0.0, 10.0, 0.0)
            .gap(8.0)
            .cross(Align::Center),
    );
    let ember_icon = ui.custom(
        brand_group,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            draw_hearth_emblem(c, r, &p);
        }),
        Style::new().size(24.0, 24.0),
    );
    ui.set_name(ember_icon, "Hearth emblem");
    ui.text(
        brand_group,
        Label::new("Hearth", f.sans_semi, 13.5, p.ink),
        Style::new(),
    );

    // Subtle 1px x 16px vertical hairline divider
    ui.column(bar, Style::new().w(Len::Px(1.0)).h(Len::Px(16.0)).fill(p.line));
    ui.column(bar, Style::new().w(Len::Px(6.0)));

    // Flat borderless inline view tabs with crisp 2px bottom ember active indicator
    let make_inline_tab = |ui: &mut Ui, label: &str| -> (Id, Id) {
        let wrap = ui.column(
            bar,
            Style::new()
                .h(Len::Px(42.0))
                .gap(0.0),
        );
        let tab_btn = ui.button(
            wrap,
            Button {
                label: Label::new(label, f.sans_med, 12.0, p.muted).align(Align::Center),
                icon: None,
                hover_fill: p.surface_hover,
                press_fill: p.selection,
                hover_ink: Some(p.ink),
                focusable: true,
            },
            Style::new()
                .h(Len::Fill(1.0))
                .pad(10.0, 0.0, 10.0, 0.0),
        );
        let ind = ui.column(
            wrap,
            Style::new()
                .w(Len::Fill(1.0))
                .h(Len::Px(2.0))
                .fill(Color::TRANSPARENT),
        );
        (tab_btn, ind)
    };
    let (nav_focus, nav_ind_focus) = make_inline_tab(&mut ui, "Focus");
    let (nav_fleet, nav_ind_fleet) = make_inline_tab(&mut ui, "Fleet");
    let (nav_gallery, nav_ind_gallery) = make_inline_tab(&mut ui, "Gallery");
    let (nav_claims, nav_ind_claims) = make_inline_tab(&mut ui, "Claims");
    let (nav_charts, nav_ind_charts) = make_inline_tab(&mut ui, "Usage");
    let (nav_settings, nav_ind_settings) = make_inline_tab(&mut ui, "Settings");

    // Center drag spacer (smoothly drags the window as part of TitleBar)
    ui.column(bar, Style::new().w(Len::Fill(1.0)));

    // Right: Quiet flat inline telemetry separated by faint 1px hairlines
    // 1A. Antigravity inline telemetry (clickable -> Usage)
    let pill_google = ui.row(
        bar,
        Style::new()
            .h(Len::Px(30.0))
            .pad(8.0, 3.0, 8.0, 3.0)
            .gap(6.0)
            .cross(Align::Center)
            .radius(2.0)
            .clickable(),
    );
    let pill_g_logo = ui.custom(
        pill_google,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            draw_antigravity_logo(c, r);
        }),
        Style::new().size(15.0, 15.0),
    );
    ui.set_name(pill_g_logo, "Antigravity logo");
    let pill_g_col = ui.column(pill_google, Style::new().gap(2.0));
    let kpi_google_text = ui.text(
        pill_g_col,
        Label::new("0/0 · Quota --", f.tab_med, 11.0, p.body),
        Style::new(),
    );
    let cd_kpi_q = chart_data.clone();
    let kpi_google_quota_bar = ui.custom(
        pill_g_col,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            let d = cd_kpi_q.borrow();
            draw_mini_quota_bar(c, r, &d.quota, Provider::Google, &p);
        }),
        Style::new().w(Len::Fill(1.0)).h(Len::Px(2.0)),
    );
    ui.set_name(kpi_google_quota_bar, "Google quota mini bar");

    ui.column(bar, Style::new().w(Len::Px(1.0)).h(Len::Px(16.0)).fill(p.line));

    // 1B. Claude inline telemetry (mirroring Antigravity with 5h/7d bar, clickable -> Usage)
    let pill_anthropic = ui.row(
        bar,
        Style::new()
            .h(Len::Px(30.0))
            .pad(8.0, 3.0, 8.0, 3.0)
            .gap(6.0)
            .cross(Align::Center)
            .radius(2.0)
            .clickable(),
    );
    let pill_a_logo = ui.custom(
        pill_anthropic,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            draw_claude_logo(c, r);
        }),
        Style::new().size(15.0, 15.0),
    );
    ui.set_name(pill_a_logo, "Claude logo");
    let pill_a_col = ui.column(pill_anthropic, Style::new().gap(2.0));
    let kpi_anthropic_text = ui.text(
        pill_a_col,
        Label::new("0/0 · 5h --", f.tab_med, 11.0, p.body),
        Style::new(),
    );
    let cd_kpi_a = chart_data.clone();
    let kpi_anthropic_quota_bar = ui.custom(
        pill_a_col,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            let d = cd_kpi_a.borrow();
            draw_mini_quota_bar(c, r, &d.quota, Provider::Anthropic, &p);
        }),
        Style::new().w(Len::Fill(1.0)).h(Len::Px(2.0)),
    );
    ui.set_name(kpi_anthropic_quota_bar, "Claude quota mini bar");

    ui.column(bar, Style::new().w(Len::Px(1.0)).h(Len::Px(16.0)).fill(p.line));

    // 1C. Lock & Claims inline status (clickable -> Claims)
    let pill_coord = ui.row(
        bar,
        Style::new()
            .h(Len::Px(30.0))
            .pad(8.0, 0.0, 8.0, 0.0)
            .gap(6.0)
            .cross(Align::Center)
            .radius(2.0)
            .clickable(),
    );
    let pill_coord_dot = ui.column(
        pill_coord,
        Style::new().size(6.0, 6.0).radius(1.0).fill(p.green),
    );
    let kpi_coord_text = ui.text(
        pill_coord,
        Label::new("LOCK: FREE", f.tab_med, 11.0, p.muted),
        Style::new(),
    );

    ui.column(bar, Style::new().w(Len::Px(1.0)).h(Len::Px(16.0)).fill(p.line));

    // 1D. Compact flat utility micro-buttons (Inspector, Refresh, Quota)
    let util_row = ui.row(
        bar,
        Style::new()
            .pad(5.0, 0.0, 6.0, 0.0)
            .gap(2.0)
            .cross(Align::Center),
    );
    let btn_toggle_aux = ui.button(
        util_row,
        Button {
            label: Label::new("Inspector", f.sans_med, 11.5, p.ink).align(Align::Center),
            icon: None,
            hover_fill: p.surface_hover,
            press_fill: p.selection,
            hover_ink: Some(p.ink),
            focusable: true,
        },
        Style::new()
            .h(Len::Px(26.0))
            .pad(8.0, 0.0, 8.0, 0.0)
            .radius(2.0)
            .fill(p.surface_alt),
    );
    let btn_refresh = ui.button(
        util_row,
        Button {
            label: Label::new("↻", f.sans_semi, 13.5, p.muted).align(Align::Center),
            icon: None,
            hover_fill: p.surface_hover,
            press_fill: p.selection,
            hover_ink: Some(p.ink),
            focusable: true,
        },
        Style::new()
            .size(26.0, 26.0)
            .radius(2.0),
    );
    ui.set_name(btn_refresh, "Refresh");
    let btn_quota_refresh = ui.button(
        util_row,
        Button {
            label: Label::new("Quota", f.sans_med, 11.5, p.muted).align(Align::Center),
            icon: None,
            hover_fill: p.surface_hover,
            press_fill: p.selection,
            hover_ink: Some(p.ink),
            focusable: true,
        },
        Style::new()
            .h(Len::Px(26.0))
            .pad(8.0, 0.0, 8.0, 0.0)
            .radius(2.0),
    );

    // Win32 caption buttons (44x42)
    let min = ui.button(bar, caption_btn(Icon::Minimize, f.sans, &p), Style::new().size(44.0, 42.0));
    let max = ui.button(bar, caption_btn(Icon::Maximize, f.sans, &p), Style::new().size(44.0, 42.0));
    let close = ui.button(
        bar,
        Button {
            hover_fill: p.danger,
            press_fill: p.danger_hover,
            hover_ink: Some(Color::WHITE),
            ..caption_btn(Icon::Close, f.sans, &p)
        },
        Style::new().size(44.0, 42.0),
    );
    ui.column(root, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));

    // -------------------------------------------------------------------------
    // 2. Body: Calm Obsidian Aside Rail (264px) + Main Workspace
    // -------------------------------------------------------------------------
    let body = ui.row(root, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)));

    let side = ui.column(
        body,
        Style::new()
            .w(Len::Px(264.0))
            .h(Len::Fill(1.0))
            .fill(p.rail),
    );

    // 3A. Compact Search + Provider & Live Filter Header
    let side_top = ui.column(
        side,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(11.0, 10.0, 11.0, 9.0)
            .gap(7.0),
    );
    let search_row = ui.row(
        side_top,
        Style::new().w(Len::Fill(1.0)).gap(5.0).cross(Align::Center),
    );
    let search_input = ui.field(
        search_row,
        Field::new("", f.sans, 12.0, p.ink).placeholder("Search… (Ctrl+F)", p.muted),
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(28.0))
            .pad(8.0, 0.0, 8.0, 0.0)
            .radius(2.0)
            .fill(p.bg)
            .border(1.0, p.line),
    );
    ui.set_name(search_input, "Filter sessions");
    let btn_search_clear = ui.button(
        search_row,
        btn("×", f.sans_semi, 13.0, p.body, p.surface_hover),
        Style::new()
            .size(26.0, 28.0)
            .radius(2.0)
            .fill(p.surface_alt)
            .border(1.0, p.line),
    );
    ui.set_visible(btn_search_clear, false);

    // 3B. Calm Provider Filter Strip + Live / Subagents Toggle Row
    let filter_row = ui.row(
        side_top,
        Style::new()
            .w(Len::Fill(1.0))
            .gap(4.0)
            .cross(Align::Center),
    );
    let make_filter = |ui: &mut Ui, label: &str, weight: f32| {
        ui.button(
            filter_row,
            btn(label, f.sans_med, 11.0, p.muted, p.surface_hover),
            Style::new()
                .w(Len::Fill(weight))
                .h(Len::Px(24.0))
                .radius(2.0)
                .fill(p.bg)
                .border(1.0, p.line),
        )
    };
    let filter_both = make_filter(&mut ui, "All", 0.85);
    let filter_google = make_filter(&mut ui, "AGY", 1.0);
    let filter_anthropic = make_filter(&mut ui, "Claude", 1.15);

    let toggle_row = ui.row(
        side_top,
        Style::new()
            .w(Len::Fill(1.0))
            .gap(4.0)
            .cross(Align::Center),
    );
    let btn_active_only = ui.button(
        toggle_row,
        btn("Live", f.tab_med, 10.5, p.muted, p.surface_hover),
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(23.0))
            .pad(6.0, 0.0, 6.0, 0.0)
            .radius(2.0)
            .fill(p.bg)
            .border(1.0, p.line),
    );
    let btn_show_subagents = ui.button(
        toggle_row,
        btn("Sub", f.tab_med, 10.0, p.muted, p.surface_hover),
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(23.0))
            .pad(4.0, 0.0, 4.0, 0.0)
            .radius(2.0)
            .fill(p.bg)
            .border(1.0, p.line),
    );
    let btn_show_archived = ui.button(
        toggle_row,
        btn("Arch", f.tab_med, 10.0, p.muted, p.surface_hover),
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(23.0))
            .pad(4.0, 0.0, 4.0, 0.0)
            .radius(2.0)
            .fill(p.bg)
            .border(1.0, p.line),
    );

    ui.column(side, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));

    // 3C. Scrollable Middle Sections (REPOSITORIES + THREADS)
    let side_mid = ui.column(
        side,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Fill(1.0))
            .pad(8.0, 8.0, 6.0, 6.0)
            .gap(7.0),
    );

    // 3D. REPOSITORIES section (expands to 100% height when Threads section is hidden)
    let repos_section = ui.column(
        side_mid,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Fill(0.42))
            .gap(4.0),
    );
    let repos_hdr = ui.row(
        repos_section,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(4.0, 0.0, 12.0, 2.0)
            .cross(Align::Center),
    );
    ui.text(
        repos_hdr,
        Label::new("REPOSITORIES", f.sans_semi, 10.0, p.muted),
        Style::new().w(Len::Fill(1.0)),
    );
    let sidebar_repos_count = ui.text(
        repos_hdr,
        Label::new("0", f.tab, 10.0, p.muted).align(Align::End),
        Style::new(),
    );
    let repo_list = ui.list(
        repos_section,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Fill(1.0))
            .gap(2.0),
    );
    ui.set_name(repo_list, "Repositories");
    let btn_toggle_other_repos = ui.button(
        repos_section,
        Button {
            label: Label::new("Show Scratch / Other", f.sans_med, 10.5, p.muted).align(Align::Start),
            icon: None,
            hover_fill: p.surface_alt,
            press_fill: p.selection,
            hover_ink: Some(p.body),
            focusable: true,
        },
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(24.0))
            .pad(8.0, 0.0, 12.0, 0.0)
            .radius(2.0),
    );
    ui.set_visible(btn_toggle_other_repos, false);

    // 3E. THREADS section (Focus view only)
    let sidebar_threads_divider = ui.column(
        side_mid,
        Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line),
    );
    let sidebar_threads_section = ui.column(
        side_mid,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Fill(0.58))
            .gap(4.0),
    );
    let threads_hdr = ui.row(
        sidebar_threads_section,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(4.0, 0.0, 12.0, 2.0)
            .cross(Align::Center),
    );
    ui.text(
        threads_hdr,
        Label::new("THREADS", f.sans_semi, 10.0, p.muted),
        Style::new().w(Len::Fill(1.0)),
    );
    let sidebar_threads_count = ui.text(
        threads_hdr,
        Label::new("0", f.tab, 10.0, p.muted).align(Align::End),
        Style::new(),
    );
    let sidebar_threads_list = ui.list(
        sidebar_threads_section,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Fill(1.0))
            .gap(0.0),
    );
    ui.set_name(sidebar_threads_list, "Filtered threads");

    // 3F. Pinned Aside Footer Bar (fixed at bottom of aside rail)
    ui.column(side, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));
    let aside_footer = ui.row(
        side,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(38.0))
            .pad(10.0, 0.0, 10.0, 0.0)
            .gap(6.0)
            .cross(Align::Center)
            .fill(p.bar),
    );
    let aside_sub_strip = ui.row(
        aside_footer,
        Style::new()
            .h(Len::Px(26.0))
            .pad(4.0, 0.0, 6.0, 0.0)
            .gap(6.0)
            .cross(Align::Center)
            .radius(2.0)
            .clickable(),
    );
    ui.set_name(aside_sub_strip, "Subscriptions status strip");
    ui.custom(
        aside_sub_strip,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            draw_antigravity_logo(c, r);
        }),
        Style::new().size(13.0, 13.0),
    );
    let aside_agy_pip = ui.column(
        aside_sub_strip,
        Style::new().size(6.0, 6.0).radius(1.0).fill(p.amber),
    );
    ui.text(
        aside_sub_strip,
        Label::new("AGY", f.tab_med, 10.0, p.body),
        Style::new(),
    );
    ui.column(
        aside_sub_strip,
        Style::new().w(Len::Px(1.0)).h(Len::Px(12.0)).fill(p.line),
    );
    ui.custom(
        aside_sub_strip,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            draw_claude_logo(c, r);
        }),
        Style::new().size(13.0, 13.0),
    );
    let aside_claude_pip = ui.column(
        aside_sub_strip,
        Style::new().size(6.0, 6.0).radius(1.0).fill(p.amber),
    );
    ui.text(
        aside_sub_strip,
        Label::new("CLAUDE", f.tab_med, 10.0, p.body),
        Style::new(),
    );
    ui.column(aside_footer, Style::new().w(Len::Fill(1.0)));
    let btn_aside_settings = ui.button(
        aside_footer,
        Button {
            label: Label::new("Settings", f.sans_med, 11.0, p.muted).align(Align::Center),
            icon: None,
            hover_fill: p.surface_hover,
            press_fill: p.selection,
            hover_ink: Some(p.ink),
            focusable: true,
        },
        Style::new()
            .h(Len::Px(26.0))
            .pad(8.0, 0.0, 8.0, 0.0)
            .radius(2.0),
    );

    ui.column(body, Style::new().w(Len::Px(1.0)).h(Len::Fill(1.0)).fill(p.line));

    let main_stage = ui.column(
        body,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Fill(1.0))
            .fill(p.bg),
    );

    // Shared Needs-Attention Triage Strip (32px, visible in Focus & Fleet only when urgent/overlap)
    let triage_strip = ui.row(
        main_stage,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(32.0))
            .pad(14.0, 0.0, 14.0, 0.0)
            .gap(8.0)
            .cross(Align::Center)
            .fill(p.ember_soft),
    );
    let triage_dot = ui.column(
        triage_strip,
        Style::new().size(7.0, 7.0).radius(1.0).fill(p.ember_bright),
    );
    let triage_text = ui.text(
        triage_strip,
        Label::new("Live now: 0 active", f.sans_med, 12.0, p.ink),
        Style::new().w(Len::Fill(1.0)),
    );
    let btn_jump_active = ui.button(
        triage_strip,
        btn("Jump to Active", f.sans_semi, 11.5, p.on_accent, p.accent_hover),
        Style::new()
            .h(Len::Px(22.0))
            .pad(10.0, 0.0, 10.0, 0.0)
            .radius(2.0)
            .fill(p.accent),
    );
    let triage_divider = ui.column(
        main_stage,
        Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line),
    );
    ui.set_visible(triage_strip, false);
    ui.set_visible(triage_divider, false);

    // -------------------------------------------------------------------------
    // 4A. Focus View (Full-Height Chat Canvas + Collapsible Right Aux Pane)
    // -------------------------------------------------------------------------
    let view_focus = ui.row(
        main_stage,
        Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)),
    );

    // Center Main Canvas
    let focus_center = ui.column(
        view_focus,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Fill(1.0))
            .fill(p.bg),
    );

    // Crisp Conversation Header (52px, calm obsidian)
    let focus_header = ui.column(
        focus_center,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(52.0))
            .pad(20.0, 6.0, 18.0, 6.0)
            .gap(3.0)
            .main(Align::Center)
            .fill(p.bg),
    );
    let hdr_row = ui.row(
        focus_header,
        Style::new().w(Len::Fill(1.0)).cross(Align::Center).gap(8.0),
    );
    let ips_head = insp_provider_state.clone();
    let insp_brand_icon = ui.custom(
        hdr_row,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| match ips_head.get() {
            Some(Provider::Google) => draw_gemini_spark(c, r),
            Some(Provider::Anthropic) => draw_claude_burst(c, r),
            None => draw_hearth_emblem(c, r, &p),
        }),
        Style::new().size(18.0, 18.0),
    );
    ui.set_name(insp_brand_icon, "Focus header brand icon");
    let insp_model = ui.text(
        hdr_row,
        Label::new("Select a session", f.sans_semi, 13.5, p.ink),
        Style::new(),
    );
    let insp_repo_badge = ui.text(
        hdr_row,
        Label::new("no repo", f.sans_med, 11.5, p.body),
        Style::new()
            .pad(7.0, 2.0, 7.0, 2.0)
            .radius(2.0)
            .fill(p.surface_alt)
            .border(1.0, p.line),
    );
    let insp_status_badge = ui.text(
        hdr_row,
        Label::new("IDLE", f.sans_semi, 10.5, p.muted),
        Style::new()
            .pad(6.0, 2.0, 6.0, 2.0)
            .radius(2.0)
            .fill(p.idle_bg),
    );
    let pr_header = crate::pr_badge::build_header(&mut ui, hdr_row, &p);
    ui.column(hdr_row, Style::new().w(Len::Fill(1.0)));
    let btn_show_diff = ui.button(
        hdr_row,
        btn(&crate::diff_key::button_label(), f.sans_med, 11.5, p.body, p.surface_hover),
        Style::new()
            .h(Len::Px(26.0))
            .pad(9.0, 0.0, 9.0, 0.0)
            .radius(2.0)
            .fill(p.surface_alt)
            .border(1.0, p.line),
    );
    ui.set_name(btn_show_diff, "Show this session's changes");
    let btn_open_terminal = ui.button(
        hdr_row,
        btn("Open in Term", f.sans_med, 11.5, p.body, p.surface_hover),
        Style::new()
            .h(Len::Px(26.0))
            .pad(9.0, 0.0, 9.0, 0.0)
            .radius(2.0)
            .fill(p.surface_alt)
            .border(1.0, p.line),
    );
    let btn_header_new_google = ui.button(
        hdr_row,
        btn("New Google", f.sans_med, 11.5, p.google, p.google_hover),
        Style::new()
            .h(Len::Px(26.0))
            .pad(9.0, 0.0, 9.0, 0.0)
            .radius(2.0)
            .fill(p.google_soft),
    );
    let btn_header_new_anthropic = ui.button(
        hdr_row,
        btn("New Claude", f.sans_med, 11.5, p.anthropic, p.anthropic_hover),
        Style::new()
            .h(Len::Px(26.0))
            .pad(9.0, 0.0, 9.0, 0.0)
            .radius(2.0)
            .fill(p.anthropic_soft),
    );

    let insp_meta = ui.text(
        focus_header,
        Label::new(
            "Select a thread from the sidebar or switch to Fleet (Ctrl+2) to browse all sessions.",
            f.tab,
            11.5,
            p.muted,
        ),
        Style::new().w(Len::Fill(1.0)),
    );
    ui.column(focus_center, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));

    // Full-Height Scrollable Message Feed (borderless calm obsidian stream)
    let insp_messages_list = ui.list(
        focus_center,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Fill(1.0))
            .pad(20.0, 14.0, 20.0, 14.0)
            .gap(8.0)
            .fill(p.bg),
    );
    ui.set_name(insp_messages_list, "Conversation feed");

    // Quiet Elevated Composer + Persistent Live Ember Pulse + Questions + Permissions + Queue
    let composer_wrap = ui.column(
        focus_center,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(20.0, 6.0, 20.0, 12.0)
            .gap(6.0)
            .fill(p.bg),
    );

    // 1. Sleek Hearth Ember Pulse indicator (replaces old loud orange box; updates in-place with zero list rebuild!)
    let live_run_strip = ui.column(
        composer_wrap,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(12.0, 7.0, 12.0, 7.0)
            .gap(4.0)
            .radius(2.0)
            .fill(p.surface)
            .border(1.0, p.line),
    );
    let live_run_top = ui.row(
        live_run_strip,
        Style::new()
            .w(Len::Fill(1.0))
            .gap(8.0)
            .cross(Align::Center),
    );
    let phase_ref = live_anim_phase.clone();
    let live_run_dots = ui.custom(
        live_run_top,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            draw_hearth_pulse_dots(c, r, phase_ref.get(), &p);
        }),
        Style::new().size(34.0, 14.0),
    );
    ui.set_name(live_run_dots, "Hearth waiting ember dots");
    let live_run_label = ui.text(
        live_run_top,
        Label::new("Forging reply…", f.sans_med, 11.5, p.ink).ellipsis(Ellipsis::End),
        Style::new().w(Len::Fill(1.0)),
    );
    let btn_stop_run = ui.button(
        live_run_top,
        btn(&crate::stop_key::stop_button_label(), f.sans_semi, 11.0, p.red, p.surface_hover),
        Style::new()
            .h(Len::Px(22.0))
            .pad(10.0, 0.0, 10.0, 0.0)
            .radius(2.0)
            .border(1.0, p.red.alpha(140)),
    );
    ui.set_name(btn_stop_run, "Stop this session's run");
    let live_run_preview = ui.text(
        live_run_strip,
        Label::new("", f.tab, 11.0, p.muted).ellipsis(Ellipsis::End),
        Style::new().w(Len::Fill(1.0)),
    );
    ui.set_visible(live_run_preview, false);
    ui.set_visible(live_run_strip, false);

    // 2. Quick Permission Approval Bar (shown when an agent is Waiting for action approval)
    let permission_bar = ui.row(
        composer_wrap,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(12.0, 7.0, 12.0, 7.0)
            .gap(8.0)
            .cross(Align::Center)
            .radius(2.0)
            .fill(p.amber_bg)
            .border(1.0, p.amber.alpha(140)),
    );
    let permission_label = ui.text(
        permission_bar,
        Label::new("Agent is waiting for permission to continue.", f.sans_med, 11.5, p.ink)
            .ellipsis(Ellipsis::End),
        Style::new().w(Len::Fill(1.0)),
    );
    let btn_perm_approve = ui.button(
        permission_bar,
        btn("Approve & Continue", f.sans_semi, 11.0, p.green, p.surface_hover),
        Style::new()
            .h(Len::Px(24.0))
            .pad(10.0, 0.0, 10.0, 0.0)
            .radius(2.0)
            .fill(p.green_bg)
            .border(1.0, p.green.alpha(140)),
    );
    let btn_perm_deny = ui.button(
        permission_bar,
        btn("Deny", f.sans_med, 11.0, p.red, p.surface_hover),
        Style::new()
            .h(Len::Px(24.0))
            .pad(10.0, 0.0, 10.0, 0.0)
            .radius(2.0)
            .fill(p.red_bg)
            .border(1.0, p.red.alpha(140)),
    );
    ui.set_visible(permission_bar, false);

    // 3. Interactive Multi-Question Panel (populated when agent invokes ask_question / AskUserQuestion)
    let question_panel = ui.column(
        composer_wrap,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(12.0, 9.0, 12.0, 9.0)
            .gap(8.0)
            .radius(2.0)
            .fill(p.surface)
            .border(1.0, p.accent.alpha(150)),
    );
    ui.set_visible(question_panel, false);

    // 4. First-Class Queued Messages Tray (works for both Antigravity & Claude; edit / send now / cancel)
    let queue_tray = ui.column(
        composer_wrap,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(10.0, 7.0, 10.0, 7.0)
            .gap(5.0)
            .radius(2.0)
            .fill(p.surface)
            .border(1.0, p.line),
    );
    ui.set_visible(queue_tray, false);

    let composer_card = ui.column(
        composer_wrap,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(12.0, 9.0, 12.0, 9.0)
            .gap(6.0)
            .radius(2.0)
            .fill(p.surface)
            .border(1.0, p.line),
    );

    let insp_target_pill = ui.row(
        composer_card,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(20.0))
            .gap(6.0)
            .cross(Align::Center),
    );
    let ips_target = insp_provider_state.clone();
    let insp_target_icon = ui.custom(
        insp_target_pill,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| match ips_target.get() {
            Some(Provider::Google) => draw_gemini_spark(c, r),
            Some(Provider::Anthropic) => draw_claude_burst(c, r),
            None => draw_hearth_emblem(c, r, &p),
        }),
        Style::new().size(14.0, 14.0),
    );
    ui.set_name(insp_target_icon, "Composer target brand icon");
    let insp_target_label = ui.text(
        insp_target_pill,
        Label::new("Starting new session", f.sans_med, 11.5, p.muted),
        Style::new().w(Len::Fill(1.0)),
    );
    // Model, effort and plan mode for the target session: run_picker.rs fills this row.
    let run_picker_slot = ui.row(insp_target_pill, Style::new().gap(6.0).cross(Align::Center));

    // Attached images / files chip strip (shown when attachments are present)
    let composer_attachments_row = ui.row(
        composer_card,
        Style::new()
            .w(Len::Fill(1.0))
            .gap(6.0)
            .cross(Align::Center),
    );
    ui.set_visible(composer_attachments_row, false);

    let mut composer_field = Field::new("", f.sans, 13.0, p.ink)
        .multiline()
        .placeholder(
            "Message this session, attach files, or queue follow-ups… (Enter to send · Shift+Enter newline)",
            p.muted,
        );
    composer_field.focus_ring = false;
    let composer = ui.field(
        composer_card,
        composer_field,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(56.0))
            .pad(2.0, 2.0, 2.0, 2.0),
    );
    ui.set_name(composer, "Prompt composer");

    let composer_actions = ui.row(
        composer_card,
        Style::new().w(Len::Fill(1.0)).gap(6.0).cross(Align::Center),
    );
    let btn_attach = ui.button(
        composer_actions,
        btn("+ Attach", f.sans_med, 11.0, p.body, p.surface_hover),
        Style::new()
            .h(Len::Px(26.0))
            .pad(9.0, 0.0, 9.0, 0.0)
            .radius(2.0)
            .fill(p.bg)
            .border(1.0, p.line),
    );
    let btn_perm_mode = ui.button(
        composer_actions,
        btn("Perm: Ask", f.tab_med, 10.5, p.muted, p.surface_hover),
        Style::new()
            .h(Len::Px(26.0))
            .pad(8.0, 0.0, 8.0, 0.0)
            .radius(2.0)
            .fill(p.bg)
            .border(1.0, p.line),
    );
    let btn_new_google = ui.button(
        composer_actions,
        btn("+ Gemini", f.sans_med, 11.0, p.google, p.google_hover),
        Style::new()
            .h(Len::Px(26.0))
            .pad(9.0, 0.0, 9.0, 0.0)
            .radius(2.0)
            .fill(p.google_soft),
    );
    let btn_new_anthropic = ui.button(
        composer_actions,
        btn("+ Claude", f.sans_med, 11.0, p.anthropic, p.anthropic_hover),
        Style::new()
            .h(Len::Px(26.0))
            .pad(9.0, 0.0, 9.0, 0.0)
            .radius(2.0)
            .fill(p.anthropic_soft),
    );
    ui.column(composer_actions, Style::new().w(Len::Fill(1.0)));
    let btn_handoff = ui.button(
        composer_actions,
        btn("Handoff · Ctrl+H", f.sans_semi, 11.0, p.ink, p.surface_hover),
        Style::new()
            .h(Len::Px(26.0))
            .pad(9.0, 0.0, 9.0, 0.0)
            .radius(2.0)
            .fill(p.bg)
            .border(1.0, p.line),
    );
    let btn_queue = ui.button(
        composer_actions,
        btn("Queue", f.sans_med, 11.0, p.body, p.surface_hover),
        Style::new()
            .h(Len::Px(26.0))
            .pad(9.0, 0.0, 9.0, 0.0)
            .radius(2.0)
            .fill(p.surface_alt)
            .border(1.0, p.line),
    );
    let btn_send = ui.button(
        composer_actions,
        btn("Send ↵", f.sans_semi, 11.5, p.on_accent, p.accent_hover),
        Style::new()
            .h(Len::Px(26.0))
            .pad(13.0, 0.0, 13.0, 0.0)
            .radius(2.0)
            .fill(p.accent),
    );

    // Collapsible Right Auxiliary Inspector (276px on p.rail — borderless stacked architectural sections)
    let aux_divider = ui.column(
        view_focus,
        Style::new().w(Len::Px(1.0)).h(Len::Fill(1.0)).fill(p.line),
    );
    let aux_pane = ui.list(
        view_focus,
        Style::new()
            .w(Len::Px(276.0))
            .h(Len::Fill(1.0))
            .pad(0.0, 4.0, 0.0, 12.0)
            .gap(0.0)
            .fill(p.rail),
    );
    ui.set_name(aux_pane, "Right auxiliary inspector pane");

    // Section 1: Session Telemetry (borderless)
    let aux_card_tel = ui.column(
        aux_pane,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(14.0, 12.0, 14.0, 12.0)
            .gap(7.0),
    );
    let aux_tel_hdr = ui.row(
        aux_card_tel,
        Style::new().w(Len::Fill(1.0)).cross(Align::Center).gap(6.0),
    );
    ui.text(
        aux_tel_hdr,
        Label::new("SESSION TELEMETRY", f.sans_semi, 10.0, p.muted),
        Style::new().w(Len::Fill(1.0)),
    );
    let aux_lifecycle_badge = ui.text(
        aux_tel_hdr,
        Label::new("STALE", f.sans_semi, 9.5, p.amber),
        Style::new()
            .pad(5.0, 2.0, 5.0, 2.0)
            .radius(2.0)
            .fill(p.amber_bg),
    );
    ui.set_visible(aux_lifecycle_badge, false);
    let aux_status_badge = ui.text(
        aux_tel_hdr,
        Label::new("IDLE", f.sans_semi, 10.0, p.muted),
        Style::new()
            .pad(6.0, 2.0, 6.0, 2.0)
            .radius(2.0)
            .fill(p.idle_bg),
    );
    let make_kv = |ui: &mut Ui, parent: Id, k: &str, v: &str| {
        let col = ui.column(parent, Style::new().w(Len::Fill(1.0)).gap(2.0));
        ui.text(col, Label::new(k, f.sans, 10.5, p.muted), Style::new());
        ui.text(col, Label::new(v, f.tab_med, 12.5, p.ink), Style::new())
    };
    let tel_r1 = ui.row(aux_card_tel, Style::new().w(Len::Fill(1.0)).gap(8.0));
    let aux_turn_val = make_kv(&mut ui, tel_r1, "Last turn", "-");
    let aux_active_val = make_kv(&mut ui, tel_r1, "Active time", "-");
    let tel_r2 = ui.row(aux_card_tel, Style::new().w(Len::Fill(1.0)).gap(8.0));
    let aux_turns_val = make_kv(&mut ui, tel_r2, "Turns", "0");
    let aux_updated_val = make_kv(&mut ui, tel_r2, "Updated", "-");

    let aux_id_row = ui.row(
        aux_card_tel,
        Style::new()
            .w(Len::Fill(1.0))
            .gap(6.0)
            .cross(Align::Center),
    );
    let aux_id_val = ui.text(
        aux_id_row,
        Label::new("id: -", f.tab, 10.5, p.muted).ellipsis(Ellipsis::Middle),
        Style::new().w(Len::Fill(1.0)),
    );
    let btn_copy_session_id = ui.button(
        aux_id_row,
        btn("Copy ID", f.tab_med, 10.0, p.body, p.surface_hover),
        Style::new()
            .h(Len::Px(21.0))
            .pad(7.0, 0.0, 7.0, 0.0)
            .radius(2.0)
            .fill(p.bg)
            .border(1.0, p.line),
    );
    let aux_life_row = ui.row(
        aux_card_tel,
        Style::new()
            .w(Len::Fill(1.0))
            .gap(6.0)
            .cross(Align::Center),
    );
    let btn_pin_session = ui.button(
        aux_life_row,
        btn("Pin", f.tab_med, 10.5, p.body, p.surface_hover),
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(23.0))
            .radius(2.0)
            .fill(p.bg)
            .border(1.0, p.line),
    );
    let btn_archive_session = ui.button(
        aux_life_row,
        btn("Archive", f.tab_med, 10.5, p.muted, p.surface_hover),
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(23.0))
            .radius(2.0)
            .fill(p.bg)
            .border(1.0, p.line),
    );

    ui.column(aux_pane, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));

    // Section 1B: Session Notes (persisted in SQLite, automatically carried into Handoffs)
    let aux_card_notes = ui.column(
        aux_pane,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(14.0, 10.0, 14.0, 11.0)
            .gap(6.0),
    );
    let aux_notes_hdr = ui.row(
        aux_card_notes,
        Style::new().w(Len::Fill(1.0)).cross(Align::Center).gap(6.0),
    );
    ui.text(
        aux_notes_hdr,
        Label::new("SESSION NOTES", f.sans_semi, 10.0, p.muted),
        Style::new().w(Len::Fill(1.0)),
    );
    let btn_save_notes = ui.button(
        aux_notes_hdr,
        btn("Save Note", f.tab_med, 10.0, p.accent, p.surface_hover),
        Style::new()
            .h(Len::Px(21.0))
            .pad(7.0, 0.0, 7.0, 0.0)
            .radius(2.0)
            .fill(p.ember_soft)
            .border(1.0, p.accent.alpha(120)),
    );
    let aux_notes_field = ui.field(
        aux_card_notes,
        Field::new("", f.sans, 11.0, p.ink)
            .multiline()
            .placeholder("Notes for this session (included in Handoffs)…", p.muted),
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(54.0))
            .pad(7.0, 5.0, 7.0, 5.0)
            .radius(2.0)
            .fill(p.bg)
            .border(1.0, p.line),
    );

    ui.column(aux_pane, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));

    // Section 2: Token Breakdown (borderless stacked bar + counts)
    let aux_card_tok = ui.column(
        aux_pane,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(14.0, 12.0, 14.0, 12.0)
            .gap(8.0),
    );
    let aux_tok_hdr = ui.row(
        aux_card_tok,
        Style::new().w(Len::Fill(1.0)).cross(Align::Center).gap(6.0),
    );
    ui.text(
        aux_tok_hdr,
        Label::new("TOKEN BREAKDOWN", f.sans_semi, 10.0, p.muted),
        Style::new().w(Len::Fill(1.0)),
    );
    let aux_tokens_total = ui.text(
        aux_tok_hdr,
        Label::new("0 tok", f.tab_bold, 12.0, p.ink).align(Align::End),
        Style::new(),
    );
    let ts_bar = aux_token_state.clone();
    let aux_token_bar = ui.custom(
        aux_card_tok,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            let tok = *ts_bar.borrow();
            draw_token_stacked_bar(c, r, &tok, &p);
        }),
        Style::new().w(Len::Fill(1.0)).h(Len::Px(8.0)),
    );
    ui.set_name(aux_token_bar, "Token breakdown stacked bar");
    let make_tok_item = |ui: &mut Ui, parent: Id, dot_color: Color, label: &str| {
        let r = ui.row(
            parent,
            Style::new()
                .w(Len::Fill(1.0))
                .gap(5.0)
                .cross(Align::Center),
        );
        ui.column(r, Style::new().size(6.0, 6.0).radius(1.0).fill(dot_color));
        ui.text(r, Label::new(label, f.tab, 11.0, p.body), Style::new())
    };
    let tok_r1 = ui.row(aux_card_tok, Style::new().w(Len::Fill(1.0)).gap(8.0));
    let aux_tok_in = make_tok_item(&mut ui, tok_r1, p.google, "In 0");
    let aux_tok_out = make_tok_item(&mut ui, tok_r1, p.green, "Out 0");
    let tok_r2 = ui.row(aux_card_tok, Style::new().w(Len::Fill(1.0)).gap(8.0));
    let aux_tok_think = make_tok_item(&mut ui, tok_r2, Color::hex(0x9B8AFB), "Think 0");
    let aux_tok_cache = make_tok_item(&mut ui, tok_r2, p.amber, "Cache 0");

    ui.column(aux_pane, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));

    // Section 3: Session & Repo Artifacts (borderless)
    let aux_card_art = ui.column(
        aux_pane,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(14.0, 12.0, 14.0, 12.0)
            .gap(8.0),
    );
    let aux_art_hdr = ui.row(
        aux_card_art,
        Style::new().w(Len::Fill(1.0)).cross(Align::Center).gap(6.0),
    );
    ui.text(
        aux_art_hdr,
        Label::new("ARTIFACTS · NANO BANANA", f.sans_semi, 10.0, p.muted),
        Style::new().w(Len::Fill(1.0)),
    );
    let aux_artifacts_count = ui.text(
        aux_art_hdr,
        Label::new("0", f.tab, 11.0, p.muted).align(Align::End),
        Style::new(),
    );
    let aux_artifacts_grid = ui.column(
        aux_card_art,
        Style::new().w(Len::Fill(1.0)).gap(6.0),
    );
    let btn_aux_view_gallery = ui.button(
        aux_card_art,
        btn("View all in Gallery", f.sans_med, 11.5, p.body, p.surface_hover),
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(26.0))
            .radius(2.0)
            .fill(p.surface)
            .border(1.0, p.line),
    );

    ui.column(aux_pane, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));

    // Section 4: Repo Coordination (borderless)
    let aux_card_coord = ui.column(
        aux_pane,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(14.0, 12.0, 14.0, 12.0)
            .gap(8.0),
    );
    let aux_coord_hdr = ui.row(
        aux_card_coord,
        Style::new().w(Len::Fill(1.0)).cross(Align::Center).gap(6.0),
    );
    ui.text(
        aux_coord_hdr,
        Label::new("REPO COORDINATION", f.sans_semi, 10.0, p.muted),
        Style::new().w(Len::Fill(1.0)),
    );
    let aux_lock_badge = ui.text(
        aux_coord_hdr,
        Label::new("FREE", f.sans_semi, 10.0, p.green),
        Style::new()
            .pad(6.0, 2.0, 6.0, 2.0)
            .radius(2.0)
            .fill(p.green_bg),
    );
    let aux_coord_body = ui.column(
        aux_card_coord,
        Style::new().w(Len::Fill(1.0)).gap(5.0),
    );
    let btn_aux_open_claims = ui.button(
        aux_card_coord,
        btn("Open Claims & Lock", f.sans_med, 11.5, p.body, p.surface_hover),
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(26.0))
            .radius(2.0)
            .fill(p.surface)
            .border(1.0, p.line),
    );

    // -------------------------------------------------------------------------
    // 4B. Fleet View (Orca-style Full-Height Split Google vs Anthropic Board)
    // -------------------------------------------------------------------------
    let view_fleet = ui.row(
        main_stage,
        Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)),
    );
    ui.set_visible(view_fleet, false);

    // Google column (100% vertical height!)
    let col_google = ui.column(view_fleet, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)));
    // Top 2px forged provider accent stripe
    ui.column(col_google, Style::new().w(Len::Fill(1.0)).h(Len::Px(2.0)).fill(p.google));
    let col_g_head = ui.row(
        col_google,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(36.0))
            .pad(14.0, 0.0, 14.0, 0.0)
            .cross(Align::Center)
            .gap(8.0)
            .fill(p.rail),
    );
    let col_g_logo = ui.custom(
        col_g_head,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            draw_antigravity_logo(c, r);
        }),
        Style::new().size(16.0, 16.0),
    );
    ui.set_name(col_g_logo, "Google Antigravity logo");
    ui.text(
        col_g_head,
        Label::new("ANTIGRAVITY  ·  GOOGLE", f.sans_semi, 11.5, p.google),
        Style::new().w(Len::Fill(1.0)),
    );
    let col_google_count = ui.text(
        col_g_head,
        Label::new("0 sessions", f.tab, 11.0, p.muted).align(Align::End),
        Style::new(),
    );
    ui.column(col_google, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));
    let list_google = ui.list(
        col_google,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Fill(1.0))
            .pad(0.0, 0.0, 0.0, 0.0)
            .gap(0.0),
    );
    ui.set_name(list_google, "Google Antigravity sessions");

    let col_divider = ui.column(
        view_fleet,
        Style::new().w(Len::Px(1.0)).h(Len::Fill(1.0)).fill(p.line),
    );

    // Anthropic column (100% vertical height!)
    let col_anthropic = ui.column(view_fleet, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)));
    // Top 2px forged provider accent stripe
    ui.column(col_anthropic, Style::new().w(Len::Fill(1.0)).h(Len::Px(2.0)).fill(p.anthropic));
    let col_a_head = ui.row(
        col_anthropic,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(36.0))
            .pad(14.0, 0.0, 14.0, 0.0)
            .cross(Align::Center)
            .gap(8.0)
            .fill(p.rail),
    );
    let col_a_burst = ui.custom(
        col_a_head,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            draw_claude_logo(c, r);
        }),
        Style::new().size(16.0, 16.0),
    );
    ui.set_name(col_a_burst, "Claude logo");
    ui.text(
        col_a_head,
        Label::new("CLAUDE  ·  ANTHROPIC", f.sans_semi, 11.5, p.anthropic),
        Style::new().w(Len::Fill(1.0)),
    );
    let col_anthropic_count = ui.text(
        col_a_head,
        Label::new("0 sessions", f.tab, 11.0, p.muted).align(Align::End),
        Style::new(),
    );
    ui.column(col_anthropic, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));
    let list_anthropic = ui.list(
        col_anthropic,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Fill(1.0))
            .pad(0.0, 0.0, 0.0, 0.0)
            .gap(0.0),
    );
    ui.set_name(list_anthropic, "Anthropic Claude sessions");

    // -------------------------------------------------------------------------
    // 4C. Claims & Global Build Lock View
    // -------------------------------------------------------------------------
    let view_claims = ui.column(
        main_stage,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Fill(1.0))
            .pad(18.0, 14.0, 18.0, 14.0)
            .gap(12.0),
    );
    ui.set_visible(view_claims, false);

    let claims_overlap_banner = ui.column(
        view_claims,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(12.0, 10.0, 12.0, 10.0)
            .gap(4.0)
            .radius(2.0)
            .fill(p.red_bg)
            .border(1.0, p.red),
    );
    ui.text(
        claims_overlap_banner,
        Label::new("OVERLAP WARNING — Conflicting area claims detected!", f.sans_semi, 13.0, p.red),
        Style::new(),
    );
    let claims_overlap_text = ui.paragraph(
        claims_overlap_banner,
        Paragraph::new("", f.sans, 12.5, p.ink).leading(1.3),
        Style::new().w(Len::Fill(1.0)),
    );
    ui.set_visible(claims_overlap_banner, false);

    // Inline Add Claim form
    let claim_form_card = ui.column(
        view_claims,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(14.0, 10.0, 14.0, 12.0)
            .gap(8.0)
            .radius(2.0)
            .fill(p.surface)
            .border(1.0, p.line),
    );
    ui.text(
        claim_form_card,
        Label::new("Claim an Area (Coordinate Google + Anthropic work)", f.sans_semi, 13.5, p.ink),
        Style::new(),
    );
    let cf_row = ui.row(
        claim_form_card,
        Style::new().w(Len::Fill(1.0)).gap(10.0).cross(Align::End),
    );
    let make_form_field = |ui: &mut Ui, parent: Id, title: &str, ph: &str, w: Len| {
        let c = ui.column(parent, Style::new().w(w).gap(4.0));
        ui.text(c, Label::new(title, f.sans_med, 11.5, p.muted), Style::new());
        ui.field(
            c,
            Field::new("", f.sans, 13.0, p.ink).placeholder(ph, p.muted),
            Style::new()
                .w(Len::Fill(1.0))
                .h(Len::Px(32.0))
                .pad(8.0, 0.0, 8.0, 0.0)
                .radius(2.0)
                .fill(p.bg)
                .border(1.0, p.line),
        )
    };
    let claim_repo_field = make_form_field(&mut ui, cf_row, "Repo", "e.g. parrots", Len::Px(140.0));
    let claim_area_field = make_form_field(&mut ui, cf_row, "Area / Path", "e.g. crates/world/src", Len::Fill(1.2));
    let prov_col = ui.column(cf_row, Style::new().w(Len::Px(170.0)).gap(4.0));
    ui.text(prov_col, Label::new("Provider", f.sans_med, 11.5, p.muted), Style::new());
    let claim_provider_choice = ui.choice(
        prov_col,
        Choice::new(&["Google (AGY)", "Anthropic (Claude)"], 0, f.sans, 12.5, p.ink),
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(32.0))
            .pad(8.0, 0.0, 8.0, 0.0)
            .radius(2.0)
            .fill(p.bg)
            .border(1.0, p.line),
    );
    let claim_purpose_field = make_form_field(&mut ui, cf_row, "Purpose", "What is being edited?", Len::Fill(1.5));
    let btn_add_claim = ui.button(
        cf_row,
        btn("Add Claim", f.sans_semi, 12.5, p.on_accent, p.accent_hover),
        Style::new()
            .h(Len::Px(32.0))
            .pad(14.0, 0.0, 14.0, 0.0)
            .radius(2.0)
            .fill(p.accent),
    );

    // Active Claims table
    let claims_card = ui.column(
        view_claims,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Fill(1.0))
            .pad(14.0, 10.0, 14.0, 10.0)
            .gap(6.0)
            .radius(2.0)
            .fill(p.surface)
            .border(1.0, p.line),
    );
    let claims_hdr = ui.row(claims_card, Style::new().w(Len::Fill(1.0)).cross(Align::Center));
    ui.text(
        claims_hdr,
        Label::new("Active Area Claims", f.sans_semi, 13.5, p.ink),
        Style::new().w(Len::Fill(1.0)),
    );
    let claims_count = ui.text(
        claims_hdr,
        Label::new("0 active", f.tab, 12.0, p.muted),
        Style::new(),
    );
    let tbl_hdr = ui.row(
        claims_card,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(24.0))
            .pad(6.0, 0.0, 6.0, 0.0)
            .gap(10.0)
            .cross(Align::Center),
    );
    ui.text(tbl_hdr, Label::new("ID", f.sans_med, 11.5, p.muted), Style::new().w(Len::Px(96.0)));
    ui.text(tbl_hdr, Label::new("Repo", f.sans_med, 11.5, p.muted), Style::new().w(Len::Px(120.0)));
    ui.text(tbl_hdr, Label::new("Area", f.sans_med, 11.5, p.muted), Style::new().w(Len::Fill(1.2)));
    ui.text(tbl_hdr, Label::new("Provider", f.sans_med, 11.5, p.muted), Style::new().w(Len::Px(92.0)));
    ui.text(tbl_hdr, Label::new("Purpose", f.sans_med, 11.5, p.muted), Style::new().w(Len::Fill(1.4)));
    ui.text(tbl_hdr, Label::new("Age", f.sans_med, 11.5, p.muted).align(Align::End), Style::new().w(Len::Px(72.0)));
    ui.text(tbl_hdr, Label::new("", f.sans_med, 11.5, p.muted), Style::new().w(Len::Px(76.0)));
    ui.column(claims_card, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));

    let claims_list = ui.list(
        claims_card,
        Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).gap(4.0),
    );
    ui.set_name(claims_list, "Active area claims");

    // Global Build Lock control panel
    let lock_card = ui.column(
        view_claims,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(14.0, 12.0, 14.0, 12.0)
            .gap(8.0)
            .radius(2.0)
            .fill(p.surface)
            .border(1.0, p.line),
    );
    let lock_hdr = ui.row(lock_card, Style::new().w(Len::Fill(1.0)).cross(Align::Center).gap(10.0));
    ui.text(
        lock_hdr,
        Label::new("Global Build Lock (CPU / RAM guard)", f.sans_semi, 13.5, p.ink),
        Style::new().w(Len::Fill(1.0)),
    );
    let lock_status_badge = ui.text(
        lock_hdr,
        Label::new("FREE", f.sans_semi, 11.5, p.green),
        Style::new()
            .pad(8.0, 3.0, 8.0, 3.0)
            .radius(2.0)
            .fill(p.green_bg),
    );
    let lock_detail_text = ui.text(
        lock_card,
        Label::new("No build lock held — builds can proceed.", f.sans, 12.5, p.body),
        Style::new().w(Len::Fill(1.0)),
    );
    let lock_controls = ui.row(
        lock_card,
        Style::new().w(Len::Fill(1.0)).gap(10.0).cross(Align::Center),
    );
    let lock_repo_field = ui.field(
        lock_controls,
        Field::new("", f.sans, 13.0, p.ink).placeholder("repo (e.g. parrots)", p.muted),
        Style::new()
            .w(Len::Px(160.0))
            .h(Len::Px(32.0))
            .pad(8.0, 0.0, 8.0, 0.0)
            .radius(2.0)
            .fill(p.bg)
            .border(1.0, p.line),
    );
    let lock_cmd_field = ui.field(
        lock_controls,
        Field::new("cargo test", f.sans, 13.0, p.ink).placeholder("command", p.muted),
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(32.0))
            .pad(8.0, 0.0, 8.0, 0.0)
            .radius(2.0)
            .fill(p.bg)
            .border(1.0, p.line),
    );
    let btn_acquire_lock = ui.button(
        lock_controls,
        btn("Acquire Manual Lock", f.sans_semi, 12.0, p.amber, p.surface_hover),
        Style::new()
            .h(Len::Px(32.0))
            .pad(12.0, 0.0, 12.0, 0.0)
            .radius(2.0)
            .fill(p.amber_bg)
            .border(1.0, p.amber.alpha(120)),
    );
    let btn_release_lock = ui.button(
        lock_controls,
        btn("Release Lock", f.sans_semi, 12.0, p.on_accent, p.danger_hover),
        Style::new()
            .h(Len::Px(32.0))
            .pad(12.0, 0.0, 12.0, 0.0)
            .radius(2.0)
            .fill(p.danger),
    );

    // -------------------------------------------------------------------------
    // 4D. Gallery View (Nano Banana / Generated PNGs)
    // -------------------------------------------------------------------------
    let view_gallery = ui.column(
        main_stage,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Fill(1.0))
            .pad(18.0, 14.0, 18.0, 14.0)
            .gap(12.0),
    );
    ui.set_visible(view_gallery, false);

    let gal_hdr = ui.row(view_gallery, Style::new().w(Len::Fill(1.0)).cross(Align::Center));
    ui.text(
        gal_hdr,
        Label::new("Nano Banana & Generated Images Gallery", f.sans_semi, 15.0, p.ink),
        Style::new().w(Len::Fill(1.0)),
    );
    let gallery_count = ui.text(
        gal_hdr,
        Label::new("0 images", f.tab, 12.5, p.muted),
        Style::new(),
    );
    let gallery_list = ui.list(
        view_gallery,
        Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).gap(12.0),
    );
    ui.set_name(gallery_list, "Generated image gallery");

    // -------------------------------------------------------------------------
    // 4E. Usage Charts View (Color-Coded BarCharts + Visual Quota Gauges)
    // -------------------------------------------------------------------------
    let view_charts = ui.column(
        main_stage,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Fill(1.0))
            .pad(18.0, 14.0, 18.0, 14.0)
            .gap(14.0),
    );
    ui.set_visible(view_charts, false);

    let charts_top = ui.row(
        view_charts,
        Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).gap(14.0),
    );

    // Chart 1: Tokens by Repo
    let card_ch1 = ui.column(
        charts_top,
        Style::new()
            .w(Len::Fill(1.3))
            .h(Len::Fill(1.0))
            .pad(16.0, 12.0, 16.0, 12.0)
            .gap(8.0)
            .radius(2.0)
            .fill(p.surface)
            .border(1.0, p.line),
    );
    let ch1_hdr = ui.row(card_ch1, Style::new().w(Len::Fill(1.0)).cross(Align::Center).gap(8.0));
    ui.text(
        ch1_hdr,
        Label::new("Tokens by Repository", f.sans_semi, 13.5, p.ink),
        Style::new().w(Len::Fill(1.0)),
    );
    ui.column(ch1_hdr, Style::new().size(8.0, 8.0).radius(2.0).fill(p.google));
    ui.text(ch1_hdr, Label::new("Google", f.sans, 11.0, p.muted), Style::new());
    ui.column(ch1_hdr, Style::new().size(8.0, 8.0).radius(2.0).fill(p.anthropic));
    ui.text(ch1_hdr, Label::new("Claude", f.sans, 11.0, p.muted), Style::new());
    let cd1 = chart_data.clone();
    let th1 = theme_for(&p);
    let chart_tokens_by_repo = ui.custom(
        card_ch1,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            let d = cd1.borrow();
            if d.repo_tokens.is_empty() {
                let run = text::shape(th1.font, 13.0, "No repository token usage recorded yet.");
                c.draw_text(&run, r.x + 12.0, r.y + 28.0, th1.muted);
                return;
            }
            draw_colored_bar_chart(
                c,
                r,
                &d.repo_labels,
                &d.repo_tokens,
                &d.repo_value_labels,
                &d.repo_colors,
                |v| format_tokens(v.max(0.0).round() as u64),
                &th1,
            );
        }),
        Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)),
    );
    ui.set_name(chart_tokens_by_repo, "Tokens by repository bar chart");

    // Chart 2: Sessions by Provider
    let card_ch2 = ui.column(
        charts_top,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Fill(1.0))
            .pad(16.0, 12.0, 16.0, 12.0)
            .gap(8.0)
            .radius(2.0)
            .fill(p.surface)
            .border(1.0, p.line),
    );
    let ch2_hdr = ui.row(card_ch2, Style::new().w(Len::Fill(1.0)).cross(Align::Center).gap(8.0));
    ui.text(
        ch2_hdr,
        Label::new("Sessions by Provider", f.sans_semi, 13.5, p.ink),
        Style::new().w(Len::Fill(1.0)),
    );
    ui.column(ch2_hdr, Style::new().size(8.0, 8.0).radius(2.0).fill(p.green));
    ui.text(ch2_hdr, Label::new("Active", f.sans, 11.0, p.muted), Style::new());
    let cd2 = chart_data.clone();
    let th2 = theme_for(&p);
    let chart_sessions_by_provider = ui.custom(
        card_ch2,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            let d = cd2.borrow();
            if d.provider_counts.is_empty() {
                return;
            }
            draw_colored_bar_chart(
                c,
                r,
                &d.provider_labels,
                &d.provider_counts,
                &d.provider_value_labels,
                &d.provider_colors,
                |v| format!("{}", v.max(0.0).round() as u64),
                &th2,
            );
        }),
        Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)),
    );
    ui.set_name(chart_sessions_by_provider, "Sessions by provider bar chart");

    // Bottom card: Google Quota Gauges
    let card_gauges = ui.column(
        view_charts,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(220.0))
            .pad(16.0, 12.0, 16.0, 12.0)
            .gap(8.0)
            .radius(2.0)
            .fill(p.surface)
            .border(1.0, p.line),
    );
    ui.text(
        card_gauges,
        Label::new("Google (Antigravity) Live Quota Gauges", f.sans_semi, 13.5, p.ink),
        Style::new(),
    );
    let cd3 = chart_data.clone();
    let quota_gauges_canvas = ui.custom(
        card_gauges,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            let d = cd3.borrow();
            draw_quota_gauges(c, r, &d.quota, d.now, &p);
        }),
        Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)),
    );
    ui.set_name(quota_gauges_canvas, "Google Antigravity quota gauges");

    let charts_token_summary = ui.text(
        card_gauges,
        Label::new("Google: 0 tok  ·  Anthropic: 0 tok", f.tab, 12.0, p.muted),
        Style::new().w(Len::Fill(1.0)),
    );

    // -------------------------------------------------------------------------
    // 4F. Settings & Subscriptions View (Ctrl+6 / Ctrl+,)
    // -------------------------------------------------------------------------
    let view_settings = ui.column(
        main_stage,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Fill(1.0))
            .fill(p.bg),
    );
    ui.set_visible(view_settings, false);

    // Header bar
    let set_hdr = ui.row(
        view_settings,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(56.0))
            .pad(20.0, 0.0, 20.0, 0.0)
            .gap(10.0)
            .cross(Align::Center)
            .fill(p.surface),
    );
    let set_hdr_titles = ui.column(set_hdr, Style::new().w(Len::Fill(1.0)).gap(2.0));
    ui.text(
        set_hdr_titles,
        Label::new("Hearth Settings & Subscriptions", f.sans_semi, 15.0, p.ink),
        Style::new(),
    );
    let set_config_path_label = ui.text(
        set_hdr_titles,
        Label::new("Config: ~/.hearth/config.json", f.tab, 11.0, p.muted),
        Style::new().w(Len::Fill(1.0)),
    );
    let btn_set_probe = ui.button(
        set_hdr,
        btn("Probe Subscriptions", f.sans_med, 12.0, p.body, p.surface_hover),
        Style::new()
            .h(Len::Px(28.0))
            .pad(11.0, 0.0, 11.0, 0.0)
            .radius(2.0)
            .fill(p.surface_alt)
            .border(1.0, p.line),
    );
    let btn_set_reset = ui.button(
        set_hdr,
        btn("Reset Defaults", f.sans_med, 12.0, p.muted, p.surface_hover),
        Style::new()
            .h(Len::Px(28.0))
            .pad(11.0, 0.0, 11.0, 0.0)
            .radius(2.0)
            .fill(p.surface_alt)
            .border(1.0, p.line),
    );
    let btn_set_save = ui.button(
        set_hdr,
        btn("Save Settings", f.sans_semi, 12.0, p.on_accent, p.accent_hover),
        Style::new()
            .h(Len::Px(28.0))
            .pad(14.0, 0.0, 14.0, 0.0)
            .radius(2.0)
            .fill(p.accent),
    );
    ui.column(
        view_settings,
        Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line),
    );

    // Scrollable settings body
    let settings_scroll = ui.list(
        view_settings,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Fill(1.0))
            .pad(20.0, 16.0, 22.0, 24.0)
            .gap(14.0)
            .fill(p.bg),
    );
    ui.set_name(settings_scroll, "Settings sections");

    let make_set_field = |ui: &mut Ui, parent: Id, title: &str, ph: &str, w: Len| {
        let col = ui.column(parent, Style::new().w(w).gap(4.0));
        ui.text(col, Label::new(title, f.sans_med, 11.0, p.muted), Style::new());
        ui.field(
            col,
            Field::new("", f.tab, 12.0, p.ink).placeholder(ph, p.muted),
            Style::new()
                .w(Len::Fill(1.0))
                .h(Len::Px(30.0))
                .pad(8.0, 0.0, 8.0, 0.0)
                .radius(2.0)
                .fill(p.bg)
                .border(1.0, p.line),
        )
    };
    let make_set_toggle = |ui: &mut Ui, parent: Id, title: &str, on_color: Color| {
        let row = ui.row(
            parent,
            Style::new()
                .w(Len::Fill(1.0))
                .gap(10.0)
                .cross(Align::Center),
        );
        ui.text(
            row,
            Label::new(title, f.sans_med, 12.0, p.body),
            Style::new().w(Len::Fill(1.0)),
        );
        ui.toggle(
            row,
            Toggle {
                on: false,
                on_color: Some(on_color),
                off_color: Some(p.line),
            },
            Style::new(),
        )
    };

    // Section 1 — SUBSCRIPTIONS (Two side-by-side provider cards)
    ui.text(
        settings_scroll,
        Label::new("SUBSCRIPTIONS & PROVIDER CLIS", f.sans_semi, 10.5, p.muted),
        Style::new(),
    );
    let subs_row = ui.row(
        settings_scroll,
        Style::new().w(Len::Fill(1.0)).gap(14.0),
    );

    // Left Card — GOOGLE · ANTIGRAVITY
    let card_g = ui.column(
        subs_row,
        Style::new()
            .w(Len::Fill(1.0))
            .radius(2.0)
            .fill(p.surface)
            .border(1.0, p.line),
    );
    ui.column(card_g, Style::new().w(Len::Fill(1.0)).h(Len::Px(2.0)).fill(p.google));
    let card_g_body = ui.column(
        card_g,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(16.0, 12.0, 16.0, 14.0)
            .gap(10.0),
    );
    let card_g_hdr = ui.row(
        card_g_body,
        Style::new().w(Len::Fill(1.0)).gap(8.0).cross(Align::Center),
    );
    ui.custom(
        card_g_hdr,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            draw_antigravity_logo(c, r);
        }),
        Style::new().size(18.0, 18.0),
    );
    ui.text(
        card_g_hdr,
        Label::new("GOOGLE · ANTIGRAVITY", f.sans_semi, 12.5, p.google),
        Style::new().w(Len::Fill(1.0)),
    );
    let set_g_mcp_badge = ui.text(
        card_g_hdr,
        Label::new("MCP: --", f.tab_med, 10.0, p.muted),
        Style::new()
            .pad(6.0, 2.0, 6.0, 2.0)
            .radius(2.0)
            .fill(p.idle_bg),
    );
    let set_g_status_badge = ui.text(
        card_g_hdr,
        Label::new("PROBING…", f.sans_semi, 10.0, p.amber),
        Style::new()
            .pad(6.0, 2.0, 6.0, 2.0)
            .radius(2.0)
            .fill(p.amber_bg),
    );
    let card_g_diag = ui.column(
        card_g_body,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(10.0, 7.0, 10.0, 7.0)
            .gap(3.0)
            .radius(2.0)
            .fill(p.bg)
            .border(1.0, p.line),
    );
    let set_g_bin_info = ui.text(
        card_g_diag,
        Label::new("Binary: probing…", f.tab, 11.0, p.body).ellipsis(Ellipsis::Middle),
        Style::new().w(Len::Fill(1.0)),
    );
    let set_g_dir_info = ui.text(
        card_g_diag,
        Label::new("Brain dir: -", f.tab, 10.5, p.muted).ellipsis(Ellipsis::Middle),
        Style::new().w(Len::Fill(1.0)),
    );
    let set_g_enabled = make_set_toggle(&mut ui, card_g_body, "Enable Google (Antigravity)", p.google);
    let set_g_binary = make_set_field(&mut ui, card_g_body, "CLI Binary", "agy.exe", Len::Fill(1.0));
    let g_model_row = ui.row(
        card_g_body,
        Style::new().w(Len::Fill(1.0)).gap(10.0).cross(Align::End),
    );
    let set_g_model = make_set_field(
        &mut ui,
        g_model_row,
        "Default Model",
        "gemini-4-neon-high",
        Len::Fill(1.0),
    );
    let g_eff_col = ui.column(g_model_row, Style::new().w(Len::Px(112.0)).gap(4.0));
    ui.text(g_eff_col, Label::new("Default Effort", f.sans_med, 11.0, p.muted), Style::new());
    let set_g_effort = ui.choice(
        g_eff_col,
        Choice::new(EFFORT_LEVELS, 2, f.tab, 12.0, p.ink),
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(30.0))
            .pad(8.0, 0.0, 8.0, 0.0)
            .radius(2.0)
            .fill(p.bg)
            .border(1.0, p.line),
    );
    let set_g_skip_perms = make_set_toggle(
        &mut ui,
        card_g_body,
        "Auto-approve headless runs (--dangerously-skip-permissions)",
        p.amber,
    );
    let g_actions = ui.row(
        card_g_body,
        Style::new().w(Len::Fill(1.0)).gap(6.0).cross(Align::Center),
    );
    let btn_set_g_test = ui.button(
        g_actions,
        btn("Test & Refresh Quota", f.sans_med, 11.5, p.google, p.google_hover),
        Style::new()
            .h(Len::Px(28.0))
            .pad(10.0, 0.0, 10.0, 0.0)
            .radius(2.0)
            .fill(p.google_soft)
            .border(1.0, p.google.alpha(105)),
    );
    let btn_set_g_mcp = ui.button(
        g_actions,
        btn("Connect hearth-mcp", f.sans_med, 11.5, p.ember_bright, p.surface_hover),
        Style::new()
            .h(Len::Px(28.0))
            .pad(10.0, 0.0, 10.0, 0.0)
            .radius(2.0)
            .fill(p.ember_soft)
            .border(1.0, p.accent.alpha(120)),
    );
    let btn_set_g_login = ui.button(
        g_actions,
        btn("Login in Terminal", f.sans_med, 11.5, p.body, p.surface_hover),
        Style::new()
            .h(Len::Px(28.0))
            .pad(10.0, 0.0, 10.0, 0.0)
            .radius(2.0)
            .fill(p.surface_alt)
            .border(1.0, p.line),
    );

    // Right Card — ANTHROPIC · CLAUDE
    let card_a = ui.column(
        subs_row,
        Style::new()
            .w(Len::Fill(1.0))
            .radius(2.0)
            .fill(p.surface)
            .border(1.0, p.line),
    );
    ui.column(card_a, Style::new().w(Len::Fill(1.0)).h(Len::Px(2.0)).fill(p.anthropic));
    let card_a_body = ui.column(
        card_a,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(16.0, 12.0, 16.0, 14.0)
            .gap(10.0),
    );
    let card_a_hdr = ui.row(
        card_a_body,
        Style::new().w(Len::Fill(1.0)).gap(8.0).cross(Align::Center),
    );
    ui.custom(
        card_a_hdr,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            draw_claude_logo(c, r);
        }),
        Style::new().size(18.0, 18.0),
    );
    ui.text(
        card_a_hdr,
        Label::new("ANTHROPIC · CLAUDE", f.sans_semi, 12.5, p.anthropic),
        Style::new().w(Len::Fill(1.0)),
    );
    let set_a_status_badge = ui.text(
        card_a_hdr,
        Label::new("PROBING…", f.sans_semi, 10.0, p.amber),
        Style::new()
            .pad(6.0, 2.0, 6.0, 2.0)
            .radius(2.0)
            .fill(p.amber_bg),
    );
    let card_a_diag = ui.column(
        card_a_body,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(10.0, 7.0, 10.0, 7.0)
            .gap(3.0)
            .radius(2.0)
            .fill(p.bg)
            .border(1.0, p.line),
    );
    let set_a_bin_info = ui.text(
        card_a_diag,
        Label::new("Binary: probing…", f.tab, 11.0, p.body).ellipsis(Ellipsis::Middle),
        Style::new().w(Len::Fill(1.0)),
    );
    let set_a_dir_info = ui.text(
        card_a_diag,
        Label::new("Projects dir: -", f.tab, 10.5, p.muted).ellipsis(Ellipsis::Middle),
        Style::new().w(Len::Fill(1.0)),
    );
    let set_a_enabled = make_set_toggle(&mut ui, card_a_body, "Enable Anthropic (Claude)", p.anthropic);
    let set_a_binary = make_set_field(&mut ui, card_a_body, "CLI Binary", "claude.exe", Len::Fill(1.0));
    let a_model_row = ui.row(
        card_a_body,
        Style::new().w(Len::Fill(1.0)).gap(10.0).cross(Align::End),
    );
    let set_a_model = make_set_field(
        &mut ui,
        a_model_row,
        "Default Model",
        "claude-opus-5-5",
        Len::Fill(1.0),
    );
    let a_eff_col = ui.column(a_model_row, Style::new().w(Len::Px(112.0)).gap(4.0));
    ui.text(a_eff_col, Label::new("Default Effort", f.sans_med, 11.0, p.muted), Style::new());
    let set_a_effort = ui.choice(
        a_eff_col,
        Choice::new(EFFORT_LEVELS, 2, f.tab, 12.0, p.ink),
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(30.0))
            .pad(8.0, 0.0, 8.0, 0.0)
            .radius(2.0)
            .fill(p.bg)
            .border(1.0, p.line),
    );
    let set_a_skip_perms = make_set_toggle(
        &mut ui,
        card_a_body,
        "Auto-approve headless runs (--dangerously-skip-permissions)",
        p.amber,
    );
    let a_actions = ui.row(
        card_a_body,
        Style::new().w(Len::Fill(1.0)).gap(6.0).cross(Align::Center),
    );
    let btn_set_a_verify = ui.button(
        a_actions,
        btn("Verify CLI", f.sans_med, 11.5, p.anthropic, p.anthropic_hover),
        Style::new()
            .h(Len::Px(28.0))
            .pad(11.0, 0.0, 11.0, 0.0)
            .radius(2.0)
            .fill(p.anthropic_soft)
            .border(1.0, p.anthropic.alpha(105)),
    );
    let btn_set_a_login = ui.button(
        a_actions,
        btn("Login in Terminal", f.sans_med, 11.5, p.body, p.surface_hover),
        Style::new()
            .h(Len::Px(28.0))
            .pad(10.0, 0.0, 10.0, 0.0)
            .radius(2.0)
            .fill(p.surface_alt)
            .border(1.0, p.line),
    );

    // Section 2 — WORKSPACE & LIVE POLLING
    let card_ws = ui.column(
        settings_scroll,
        Style::new()
            .w(Len::Fill(1.0))
            .radius(2.0)
            .fill(p.surface)
            .border(1.0, p.line),
    );
    ui.column(card_ws, Style::new().w(Len::Fill(1.0)).h(Len::Px(2.0)).fill(p.accent));
    let card_ws_body = ui.column(
        card_ws,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(16.0, 12.0, 16.0, 14.0)
            .gap(10.0),
    );
    ui.text(
        card_ws_body,
        Label::new("WORKSPACE & LIVE POLLING", f.sans_semi, 12.0, p.ember_bright),
        Style::new(),
    );
    let set_code_roots = make_set_field(
        &mut ui,
        card_ws_body,
        "Code Roots (; separated)",
        r"D:\code; D:\projects",
        Len::Fill(1.0),
    );
    let ws_choices = ui.row(
        card_ws_body,
        Style::new().w(Len::Fill(1.0)).gap(12.0).cross(Align::End),
    );
    let make_set_choice = |ui: &mut Ui, parent: Id, title: &str, opts: &[&str], sel: usize| {
        let col = ui.column(parent, Style::new().w(Len::Fill(1.0)).gap(4.0));
        ui.text(col, Label::new(title, f.sans_med, 11.0, p.muted), Style::new());
        ui.choice(
            col,
            Choice::new(opts, sel, f.sans, 12.0, p.ink),
            Style::new()
                .w(Len::Fill(1.0))
                .h(Len::Px(30.0))
                .pad(8.0, 0.0, 8.0, 0.0)
                .radius(2.0)
                .fill(p.bg)
                .border(1.0, p.line),
        )
    };
    let set_poll_choice = make_set_choice(
        &mut ui,
        ws_choices,
        "Auto-Refresh Interval",
        POLL_INTERVAL_LABELS,
        1,
    );
    let set_default_view_choice = make_set_choice(
        &mut ui,
        ws_choices,
        "Default Startup View",
        &["Focus", "Fleet"],
        0,
    );
    let set_max_sessions_choice = make_set_choice(
        &mut ui,
        ws_choices,
        "Max Sessions / Provider",
        MAX_SESSIONS_LABELS,
        1,
    );
    let ws_toggles = ui.row(
        card_ws_body,
        Style::new().w(Len::Fill(1.0)).gap(24.0).cross(Align::Center),
    );
    let ws_t1_col = ui.column(ws_toggles, Style::new().w(Len::Fill(1.0)));
    let set_auto_quota = make_set_toggle(
        &mut ui,
        ws_t1_col,
        "Refresh Google Quota on Startup",
        p.accent,
    );
    let ws_t2_col = ui.column(ws_toggles, Style::new().w(Len::Fill(1.0)));
    let set_show_aux_default = make_set_toggle(
        &mut ui,
        ws_t2_col,
        "Show Right Inspector by Default",
        p.accent,
    );

    // Section 3 — TERMINAL & SYSTEM GUARDRAILS
    let card_sys = ui.column(
        settings_scroll,
        Style::new()
            .w(Len::Fill(1.0))
            .radius(2.0)
            .fill(p.surface)
            .border(1.0, p.line),
    );
    ui.column(card_sys, Style::new().w(Len::Fill(1.0)).h(Len::Px(2.0)).fill(p.muted));
    let card_sys_body = ui.column(
        card_sys,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(16.0, 12.0, 16.0, 14.0)
            .gap(10.0),
    );
    ui.text(
        card_sys_body,
        Label::new("TERMINAL & SYSTEM GUARDRAILS", f.sans_semi, 12.0, p.body),
        Style::new(),
    );
    let sys_term_row = ui.row(
        card_sys_body,
        Style::new().w(Len::Fill(1.0)).gap(12.0).cross(Align::End),
    );
    let term_col = ui.column(sys_term_row, Style::new().w(Len::Px(220.0)).gap(4.0));
    ui.text(term_col, Label::new("Terminal Launcher", f.sans_med, 11.0, p.muted), Style::new());
    let set_terminal_choice = ui.choice(
        term_col,
        Choice::new(TerminalPreference::labels(), 0, f.sans, 12.0, p.ink),
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(30.0))
            .pad(8.0, 0.0, 8.0, 0.0)
            .radius(2.0)
            .fill(p.bg)
            .border(1.0, p.line),
    );
    let set_wezterm_path = make_set_field(
        &mut ui,
        sys_term_row,
        "WezTerm Executable",
        r"D:\tools\wezterm\wezterm-gui.exe",
        Len::Fill(1.0),
    );
    let set_wezterm_badge = ui.text(
        sys_term_row,
        Label::new("NOT FOUND", f.sans_semi, 10.5, p.amber),
        Style::new()
            .h(Len::Px(30.0))
            .pad(10.0, 7.0, 10.0, 0.0)
            .radius(2.0)
            .fill(p.amber_bg),
    );
    let state_dir_row = ui.row(
        card_sys_body,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(10.0, 8.0, 10.0, 8.0)
            .gap(10.0)
            .cross(Align::Center)
            .radius(2.0)
            .fill(p.bg)
            .border(1.0, p.line),
    );
    let set_state_dir_label = ui.text(
        state_dir_row,
        Label::new("State Directory: ~/.hearth", f.tab, 11.0, p.body).ellipsis(Ellipsis::Middle),
        Style::new().w(Len::Fill(1.0)),
    );
    let btn_set_open_state_dir = ui.button(
        state_dir_row,
        btn("Open ~/.hearth Folder", f.sans_med, 11.5, p.ink, p.surface_hover),
        Style::new()
            .h(Len::Px(26.0))
            .pad(10.0, 0.0, 10.0, 0.0)
            .radius(2.0)
            .fill(p.surface_alt)
            .border(1.0, p.line),
    );

    // Subtle 22px bottom status micro-line (toast + sync status, zero top header clutter)
    ui.column(main_stage, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));
    let status_footer = ui.row(
        main_stage,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(22.0))
            .pad(14.0, 0.0, 14.0, 0.0)
            .gap(12.0)
            .cross(Align::Center)
            .fill(p.bar),
    );
    let status_banner = ui.text(
        status_footer,
        Label::new("Live · Scanning…", f.tab, 10.5, p.muted).ellipsis(Ellipsis::End),
        Style::new().w(Len::Fill(1.0)),
    );
    ui.text(
        status_footer,
        Label::new(
            "Ctrl+K Palette · Ctrl+1–6 Views · Ctrl+B Inspector · Ctrl+F Search · d Diff",
            f.tab,
            10.0,
            p.muted.alpha(145),
        )
        .align(Align::End),
        Style::new(),
    );

    // Full-Detail Image Lightbox View (sibling of workspace_body; covers workspace cleanly on image click)
    let lightbox_view = ui.column(
        root,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Fill(1.0))
            .fill(Color::hex(0x06070A)),
    );
    let lb_hdr = ui.row(
        lightbox_view,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(42.0))
            .pad(16.0, 0.0, 16.0, 0.0)
            .gap(10.0)
            .cross(Align::Center)
            .fill(p.bar),
    );
    let lightbox_title = ui.text(
        lb_hdr,
        Label::new("Image preview", f.sans_semi, 13.0, p.ink).ellipsis(Ellipsis::Middle),
        Style::new().w(Len::Fill(1.0)),
    );
    let lightbox_counter = ui.text(
        lb_hdr,
        Label::new("1 / 1", f.tab_med, 11.5, p.muted),
        Style::new(),
    );
    let btn_lightbox_prev = ui.button(
        lb_hdr,
        btn("← Prev", f.sans_med, 11.5, p.ink, p.surface_hover),
        Style::new()
            .h(Len::Px(26.0))
            .pad(10.0, 0.0, 10.0, 0.0)
            .radius(2.0)
            .fill(p.surface_alt)
            .border(1.0, p.line),
    );
    let btn_lightbox_next = ui.button(
        lb_hdr,
        btn("Next →", f.sans_med, 11.5, p.ink, p.surface_hover),
        Style::new()
            .h(Len::Px(26.0))
            .pad(10.0, 0.0, 10.0, 0.0)
            .radius(2.0)
            .fill(p.surface_alt)
            .border(1.0, p.line),
    );
    let btn_lightbox_open = ui.button(
        lb_hdr,
        btn("Open File", f.sans_med, 11.5, p.body, p.surface_hover),
        Style::new()
            .h(Len::Px(26.0))
            .pad(10.0, 0.0, 10.0, 0.0)
            .radius(2.0)
            .fill(p.surface)
            .border(1.0, p.line),
    );
    let btn_lightbox_close = ui.button(
        lb_hdr,
        btn("Close · Esc", f.sans_semi, 11.5, p.on_accent, p.accent_hover),
        Style::new()
            .h(Len::Px(26.0))
            .pad(12.0, 0.0, 12.0, 0.0)
            .radius(2.0)
            .fill(p.accent),
    );
    ui.column(lightbox_view, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));
    let lb_data_ref = lightbox.clone();
    let lightbox_canvas = ui.custom(
        lightbox_view,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            c.fill_rect(r, Color::hex(0x06070A));
            let d = lb_data_ref.borrow();
            if let Some(img) = &d.decoded {
                let pad = 20.0;
                let avail_w = (r.w - pad * 2.0).max(1.0);
                let avail_h = (r.h - pad * 2.0).max(1.0);
                let s = (avail_w / img.width.max(1) as f32)
                    .min(avail_h / img.height.max(1) as f32)
                    .min(2.0);
                let (w, h) = (img.width as f32 * s, img.height as f32 * s);
                let dest = Rect::new(r.x + (r.w - w) / 2.0, r.y + (r.h - h) / 2.0, w, h);
                c.draw_image(img, dest);
                c.stroke_round_rect(dest, 2.0, p.line, 1.0);
            } else {
                let msg = if d.loading {
                    "Loading full-resolution image…"
                } else {
                    "Unable to decode image preview."
                };
                let run = text::shape(f.sans, 13.0, msg);
                c.draw_text(
                    &run,
                    r.x + (r.w - run.width) / 2.0,
                    r.y + r.h / 2.0,
                    p.muted,
                );
            }
        }),
        Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)),
    );
    ui.set_name(lightbox_canvas, "Full-detail image canvas");
    ui.set_visible(lightbox_view, false);

    // Keyboard shortcuts
    ui.add_shortcut("F5", ShortcutTarget::Action(ACTION_REFRESH));
    ui.add_shortcut("Ctrl+1", ShortcutTarget::Action(ACTION_VIEW_FOCUS));
    ui.add_shortcut("Ctrl+2", ShortcutTarget::Action(ACTION_VIEW_FLEET));
    ui.add_shortcut("Ctrl+3", ShortcutTarget::Action(ACTION_VIEW_GALLERY));
    ui.add_shortcut("Ctrl+4", ShortcutTarget::Action(ACTION_VIEW_CLAIMS));
    ui.add_shortcut("Ctrl+5", ShortcutTarget::Action(ACTION_VIEW_CHARTS));
    ui.add_shortcut("Ctrl+6", ShortcutTarget::Action(ACTION_VIEW_SETTINGS));
    ui.add_shortcut("Ctrl+B", ShortcutTarget::Action(ACTION_TOGGLE_AUX));
    ui.add_shortcut("Ctrl+F", ShortcutTarget::Action(ACTION_FOCUS_SEARCH));
    ui.add_shortcut("Ctrl+H", ShortcutTarget::Action(ACTION_HANDOFF));
    crate::stop_key::bind(&mut ui);
    crate::diff_key::bind(&mut ui);
    crate::palette_key::bind(&mut ui);

    let mut ids = Ids {
        bar: TitleBar { height: 42.0, min, max, close },
        status_banner,
        btn_refresh,
        btn_quota_refresh,
        nav_focus,
        nav_fleet,
        nav_gallery,
        nav_claims,
        nav_charts,
        nav_settings,
        nav_ind_focus,
        nav_ind_fleet,
        nav_ind_gallery,
        nav_ind_claims,
        nav_ind_charts,
        nav_ind_settings,
        pill_google,
        kpi_google_text,
        kpi_google_quota_bar,
        pill_anthropic,
        kpi_anthropic_text,
        kpi_anthropic_quota_bar,
        pill_coord,
        pill_coord_dot,
        kpi_coord_text,
        btn_toggle_aux,
        search_input,
        btn_search_clear,
        btn_active_only,
        btn_show_subagents,
        btn_show_archived,
        filter_both,
        filter_google,
        filter_anthropic,
        sidebar_repos_count,
        repo_list,
        repo_buttons: Vec::new(),
        btn_toggle_other_repos,
        sidebar_threads_divider,
        sidebar_threads_section,
        sidebar_threads_count,
        sidebar_threads_list,
        thread_rows: Vec::new(),
        aside_sub_strip,
        aside_agy_pip,
        aside_claude_pip,
        btn_aside_settings,
        triage_strip,
        triage_divider,
        triage_dot,
        triage_text,
        btn_jump_active,
        workspace_body: body,
        lightbox_view,
        lightbox_title,
        lightbox_counter,
        lightbox_canvas,
        btn_lightbox_prev,
        btn_lightbox_next,
        btn_lightbox_open,
        btn_lightbox_close,
        view_focus,
        view_fleet,
        view_claims,
        view_gallery,
        view_charts,
        view_settings,
        insp_brand_icon,
        insp_model,
        insp_repo_badge,
        insp_status_badge,
        pr_header,
        insp_meta,
        btn_show_diff,
        btn_open_terminal,
        btn_header_new_google,
        btn_header_new_anthropic,
        insp_messages_list,
        btn_hist_older: None,
        btn_hist_oldest: None,
        btn_hist_newer: None,
        btn_hist_latest: None,
        btn_hist_toggle_tools: None,
        message_link_buttons: Vec::new(),
        message_copy_buttons: Vec::new(),
        image_preview_buttons: Vec::new(),
        live_run_strip,
        live_run_dots,
        live_run_label,
        live_run_preview,
        btn_stop_run,
        permission_bar,
        permission_label,
        btn_perm_approve,
        btn_perm_deny,
        question_panel,
        question_option_buttons: Vec::new(),
        btn_question_submit: None,
        queue_tray,
        queue_edit_buttons: Vec::new(),
        queue_send_now_buttons: Vec::new(),
        queue_remove_buttons: Vec::new(),
        composer_attachments_row,
        attachment_remove_buttons: Vec::new(),
        insp_target_icon,
        insp_target_label,
        run_picker_slot,
        composer,
        btn_attach,
        btn_perm_mode,
        btn_queue,
        btn_send,
        btn_handoff,
        btn_new_google,
        btn_new_anthropic,
        aux_divider,
        aux_pane,
        aux_status_badge,
        aux_lifecycle_badge,
        aux_turn_val,
        aux_active_val,
        aux_turns_val,
        aux_updated_val,
        aux_id_val,
        btn_copy_session_id,
        btn_pin_session,
        btn_archive_session,
        aux_notes_field,
        btn_save_notes,
        aux_tokens_total,
        aux_token_bar,
        aux_tok_in,
        aux_tok_out,
        aux_tok_think,
        aux_tok_cache,
        aux_artifacts_count,
        aux_artifacts_grid,
        btn_aux_view_gallery,
        aux_lock_badge,
        aux_coord_body,
        btn_aux_open_claims,
        col_google,
        col_google_count,
        list_google,
        col_divider,
        col_anthropic,
        col_anthropic_count,
        list_anthropic,
        session_cards: Vec::new(),
        claims_overlap_banner,
        claims_overlap_text,
        claim_repo_field,
        claim_area_field,
        claim_provider_choice,
        claim_purpose_field,
        btn_add_claim,
        claims_count,
        claims_list,
        claim_release_buttons: Vec::new(),
        lock_status_badge,
        lock_detail_text,
        lock_repo_field,
        lock_cmd_field,
        btn_acquire_lock,
        btn_release_lock,
        gallery_count,
        gallery_list,
        gallery_open_buttons: Vec::new(),
        feed_thumb_canvases: Vec::new(),
        aux_thumb_canvases: Vec::new(),
        gallery_thumb_canvases: Vec::new(),
        chart_tokens_by_repo,
        chart_sessions_by_provider,
        quota_gauges_canvas,
        charts_token_summary,
        set_config_path_label,
        btn_set_probe,
        btn_set_reset,
        btn_set_save,
        set_g_status_badge,
        set_g_mcp_badge,
        set_g_bin_info,
        set_g_dir_info,
        set_g_enabled,
        set_g_binary,
        set_g_model,
        set_g_effort,
        set_g_skip_perms,
        btn_set_g_test,
        btn_set_g_mcp,
        btn_set_g_login,
        set_a_status_badge,
        set_a_bin_info,
        set_a_dir_info,
        set_a_enabled,
        set_a_binary,
        set_a_model,
        set_a_effort,
        set_a_skip_perms,
        btn_set_a_verify,
        btn_set_a_login,
        set_code_roots,
        set_poll_choice,
        set_default_view_choice,
        set_max_sessions_choice,
        set_auto_quota,
        set_show_aux_default,
        set_terminal_choice,
        set_wezterm_path,
        set_wezterm_badge,
        set_state_dir_label,
        btn_set_open_state_dir,
    };

    let initial_view = match config.default_view {
        DefaultView::Focus => ViewMode::Focus,
        DefaultView::Fleet => ViewMode::Fleet,
    };
    let initial_show_aux = config.show_aux_pane_by_default;
    let initial_selected = snapshot
        .all_sessions
        .iter()
        .find(|s| !s.is_subagent)
        .or_else(|| snapshot.all_sessions.first())
        .map(|s| s.id.clone());
    let mut state = RelayUiState {
        palette: p,
        snapshot,
        config,
        diagnostics,
        diagnostics_loaded,
        view: initial_view,
        show_aux_pane: initial_show_aux,
        provider_filter: ProviderFilter::Both,
        selected_repo: None,
        selected_session_id: initial_selected,
        search_query: String::new(),
        active_only: false,
        show_subagents: false,
        show_archived: false,
        show_other_repos: false,
        runs: Runs::default(),
        pr_badges: PrBadges::default(),
        anvil_status: None,
        toast: None,
        chart_data,
        insp_provider_state,
        aux_token_state,
        thumbs: HashMap::new(),
        thumbs_shared: Rc::new(RefCell::new(HashMap::new())),
        thumbs_pending: HashSet::new(),
        thumb_req_tx: None,
        thumb_res_rx: None,
        thumb_sync_mode,
        show_history_tools: true,
        active_history: None,
        history_req_seq: 0,
        history_pending_req: None,
        history_req_tx: None,
        history_res_rx: None,
        live_anim_phase,
        pending_attachments: Vec::new(),
        message_queue: VecDeque::new(),
        queue_seq: 0,
        notes_loaded_session_id: None,
        question_selections: HashMap::new(),
        question_session_id: None,
        lightbox_open: false,
        lightbox,
        lightbox_req_tx: None,
        lightbox_res_rx: None,
        snapshot_sig: 0,
        selected_sig: 0,
        threads_sig: 0,
        last_feed_w: 0.0,
    };

    state.populate_settings_form(&mut ui, &ids);
    state.sync_all(&mut ui, &mut ids);
    (ui, ids, state)
}

impl RelayUiState {
    pub fn selected_session(&self) -> Option<&SessionRecord> {
        let id = self.selected_session_id.as_deref()?;
        self.snapshot.find_session(id)
    }

    /// The run the Focus view shows, and Stop ends, for the selected session.
    pub fn shown_run(&self) -> Option<&ActiveRun> {
        self.runs.shown_for(self.selected_session_id.as_deref())
    }

    pub fn active_repo_for_new_session(&self) -> (String, Option<PathBuf>) {
        if let Some(repo_name) = &self.selected_repo {
            let path = self
                .snapshot
                .repos
                .iter()
                .find(|r| r.name == *repo_name)
                .and_then(|r| r.path.clone());
            return (repo_name.clone(), path);
        }
        if let Some(sel) = self.selected_session() {
            return (sel.repo.clone(), sel.cwd.clone());
        }
        if let Some(first) = self.snapshot.repos.first() {
            return (first.name.clone(), first.path.clone());
        }
        ("general".to_string(), None)
    }

    fn matches_session_filters_inner(
        &self,
        s: &SessionRecord,
        include_provider: bool,
        include_subagent_gate: bool,
    ) -> bool {
        if include_subagent_gate && !self.show_subagents && s.is_subagent {
            return false;
        }
        if !self.show_archived
            && (s.archived || (!s.pinned && s.is_archived_or_old(Utc::now())))
        {
            return false;
        }
        if include_provider {
            let prov_ok = match self.provider_filter {
                ProviderFilter::Both => true,
                ProviderFilter::Google => s.provider == Provider::Google,
                ProviderFilter::Anthropic => s.provider == Provider::Anthropic,
            };
            if !prov_ok {
                return false;
            }
        }
        let repo_ok = self
            .selected_repo
            .as_deref()
            .is_none_or(|r| s.repo.eq_ignore_ascii_case(r));
        if !repo_ok {
            return false;
        }
        if self.active_only && !s.status.is_active() {
            return false;
        }
        let query = self.search_query.trim().to_ascii_lowercase();
        if !query.is_empty() {
            let hay_match = s.repo.to_ascii_lowercase().contains(&query)
                || s.title.to_ascii_lowercase().contains(&query)
                || s.model.to_ascii_lowercase().contains(&query)
                || s.last_message.to_ascii_lowercase().contains(&query)
                || s.id.to_ascii_lowercase().contains(&query)
                || s.notes.to_ascii_lowercase().contains(&query)
                || s.branch
                    .as_deref()
                    .is_some_and(|b| b.to_ascii_lowercase().contains(&query));
            if !hay_match {
                return false;
            }
        }
        true
    }

    fn matches_session_filters(&self, s: &SessionRecord, include_provider: bool) -> bool {
        self.matches_session_filters_inner(s, include_provider, true)
    }

    pub fn filtered_sessions(&self) -> Vec<&SessionRecord> {
        self.snapshot
            .all_sessions
            .iter()
            .filter(|s| self.matches_session_filters(s, true))
            .collect()
    }

    pub fn apply_snapshot(&mut self, ui: &mut Ui, ids: &mut Ids, snapshot: WorkspaceSnapshot) {
        let new_sig = snapshot_signature(&snapshot);
        self.snapshot = snapshot;
        if self
            .selected_session_id
            .as_deref()
            .and_then(|id| self.snapshot.find_session(id))
            .is_none()
        {
            self.selected_session_id = self
                .snapshot
                .all_sessions
                .iter()
                .find(|s| self.show_subagents || !s.is_subagent)
                .or_else(|| self.snapshot.all_sessions.first())
                .map(|s| s.id.clone());
        }
        let new_sel_sig =
            selected_session_signature(&self.snapshot, self.selected_session_id.as_deref());

        let tail_grew = self.view == ViewMode::Focus
            && self.active_history.as_ref().is_some_and(|h| {
                !h.has_newer
                    && !h.loading
                    && std::fs::metadata(&h.source_path)
                        .map(|m| m.len())
                        .unwrap_or(0)
                        != h.file_len
            });

        // Fast path: if workspace data didn't change since the last poll, update ONLY
        // the lightweight footer timestamp and KPIs — zero widget rebuilds, zero scroll jank!
        if !tail_grew
            && self.snapshot_sig != 0
            && new_sig == self.snapshot_sig
            && new_sel_sig == self.selected_sig
        {
            self.refresh_banner(ui, ids);
            self.refresh_kpis(ui, ids);
            return;
        }
        let sel_changed = tail_grew || new_sel_sig != self.selected_sig;
        self.snapshot_sig = new_sig;
        self.selected_sig = new_sel_sig;

        self.refresh_banner(ui, ids);
        self.refresh_kpis(ui, ids);
        self.sync_active_only_button(ui, ids);
        self.sync_subagents_button(ui, ids);
        self.sync_archived_button(ui, ids);
        self.refresh_triage_strip(ui, ids);
        self.refresh_repo_sidebar(ui, ids);

        match self.view {
            ViewMode::Focus => {
                self.refresh_sidebar_threads(ui, ids);
                if sel_changed {
                    self.refresh_inspector(ui, ids);
                    self.refresh_aux_pane(ui, ids);
                } else {
                    self.refresh_permission_bar(ui, ids);
                    self.refresh_question_panel(ui, ids);
                }
            }
            ViewMode::Fleet => self.refresh_fleet_view(ui, ids),
            ViewMode::Claims => self.refresh_claims_view(ui, ids),
            ViewMode::Gallery => self.refresh_gallery_view(ui, ids),
            ViewMode::Charts => self.refresh_charts_view(ui, ids),
            ViewMode::Settings => self.refresh_settings_diagnostics(ui, ids),
        }
    }

    pub fn switch_view(&mut self, ui: &mut Ui, ids: &mut Ids, view: ViewMode) {
        self.view = view;
        self.sync_nav(ui, ids);
        self.sync_aux_pane_visibility(ui, ids);
        self.refresh_triage_strip(ui, ids);

        let is_focus = view == ViewMode::Focus;
        ui.set_visible(ids.sidebar_threads_divider, is_focus);
        ui.set_visible(ids.sidebar_threads_section, is_focus);
        ui.set_visible(ids.view_focus, is_focus);
        ui.set_visible(ids.view_fleet, view == ViewMode::Fleet);
        ui.set_visible(ids.view_claims, view == ViewMode::Claims);
        ui.set_visible(ids.view_gallery, view == ViewMode::Gallery);
        ui.set_visible(ids.view_charts, view == ViewMode::Charts);
        ui.set_visible(ids.view_settings, view == ViewMode::Settings);

        match view {
            ViewMode::Focus => {
                self.threads_sig = 0;
                self.refresh_sidebar_threads(ui, ids);
                self.refresh_inspector(ui, ids);
                self.refresh_aux_pane(ui, ids);
            }
            ViewMode::Fleet => self.refresh_fleet_view(ui, ids),
            ViewMode::Claims => self.refresh_claims_view(ui, ids),
            ViewMode::Gallery => self.refresh_gallery_view(ui, ids),
            ViewMode::Charts => self.refresh_charts_view(ui, ids),
            ViewMode::Settings => self.refresh_settings_diagnostics(ui, ids),
        }
        ui.damage_all();
    }

    pub fn toggle_aux_pane(&mut self, ui: &mut Ui, ids: &Ids) {
        self.show_aux_pane = !self.show_aux_pane;
        self.sync_aux_pane_visibility(ui, ids);
        ui.damage_all();
    }

    /// Re-wraps pre-sized conversation paragraphs ONCE whenever the Focus feed's width changes
    /// (e.g. window resize or toggling the right Auxiliary Inspector). Zero work during scrolling.
    pub fn sync_feed_width_if_resized(&mut self, ui: &mut Ui, ids: &mut Ids) {
        if self.view != ViewMode::Focus || self.lightbox_open {
            return;
        }
        let w = ui.nodes[ids.insp_messages_list].rect.w;
        if w > 60.0 && (w - self.last_feed_w).abs() > 2.0 {
            let prev_scroll = get_list_scroll(ui, ids.insp_messages_list);
            self.refresh_inspector(ui, ids);
            set_list_scroll(ui, ids.insp_messages_list, prev_scroll);
            ui.damage_all();
        }
    }

    fn sync_aux_pane_visibility(&self, ui: &mut Ui, ids: &Ids) {
        let p = &self.palette;
        let in_focus = self.view == ViewMode::Focus;
        ui.set_visible(ids.btn_toggle_aux, in_focus);
        ui.set_visible(ids.aux_divider, self.show_aux_pane);
        ui.set_visible(ids.aux_pane, self.show_aux_pane);
        ui.set_border(ids.btn_toggle_aux, None);
        if self.show_aux_pane {
            ui.set_fill(ids.btn_toggle_aux, Some(p.surface_alt));
            ui.set_color(ids.btn_toggle_aux, p.ink);
        } else {
            ui.set_fill(ids.btn_toggle_aux, None);
            ui.set_color(ids.btn_toggle_aux, p.muted);
        }
    }

    pub fn set_provider_filter(&mut self, ui: &mut Ui, ids: &mut Ids, filter: ProviderFilter) {
        self.provider_filter = filter;
        self.sync_provider_filter(ui, ids);
        match self.view {
            ViewMode::Focus => self.refresh_sidebar_threads(ui, ids),
            ViewMode::Fleet => self.refresh_fleet_view(ui, ids),
            ViewMode::Gallery => self.refresh_gallery_view(ui, ids),
            ViewMode::Claims | ViewMode::Charts | ViewMode::Settings => {}
        }
        ui.damage_all();
    }

    pub fn set_repo_filter(&mut self, ui: &mut Ui, ids: &mut Ids, repo: Option<String>) {
        self.selected_repo = repo.clone();
        self.refresh_repo_sidebar(ui, ids);
        if let Some(r) = &repo {
            if ui.field_text(ids.claim_repo_field).trim().is_empty() {
                ui.set_field_text(ids.claim_repo_field, r);
            }
            if ui.field_text(ids.lock_repo_field).trim().is_empty() {
                ui.set_field_text(ids.lock_repo_field, r);
            }
        }
        match self.view {
            ViewMode::Focus => {
                self.refresh_sidebar_threads(ui, ids);
                self.refresh_inspector(ui, ids);
                self.refresh_aux_pane(ui, ids);
            }
            ViewMode::Fleet => self.refresh_fleet_view(ui, ids),
            ViewMode::Gallery => self.refresh_gallery_view(ui, ids),
            ViewMode::Claims => self.refresh_claims_view(ui, ids),
            ViewMode::Charts => self.refresh_charts_view(ui, ids),
            ViewMode::Settings => {}
        }
        ui.damage_all();
    }

    pub fn select_session(&mut self, ui: &mut Ui, ids: &mut Ids, session_id: String) {
        let prev_id = self.selected_session_id.clone();
        self.selected_session_id = Some(session_id.clone());
        match self.view {
            ViewMode::Focus => {
                // Fast path: if the target row is already rendered in the sidebar, mutate ONLY
                // the previous and newly selected rows in-place without rebuilding the list.
                let in_current_rows = ids.thread_rows.iter().any(|(_, _, sid)| sid == &session_id);
                if in_current_rows {
                    let p = &self.palette;
                    for (card_id, stripe_id, sid) in &ids.thread_rows {
                        let is_new = sid == &session_id;
                        let is_prev = prev_id.as_deref() == Some(sid.as_str());
                        if !is_new && !is_prev {
                            continue;
                        }
                        if is_new {
                            let prov_accent = self
                                .snapshot
                                .find_session(sid)
                                .map(|s| provider_colors(s.provider, p).0)
                                .unwrap_or(p.accent);
                            ui.set_fill(*card_id, Some(p.selection));
                            ui.set_fill(*stripe_id, Some(prov_accent));
                        } else {
                            let is_active = self
                                .snapshot
                                .find_session(sid)
                                .is_some_and(|s| s.status.is_active());
                            ui.set_fill(*card_id, Some(Color::TRANSPARENT));
                            ui.set_fill(
                                *stripe_id,
                                Some(if is_active {
                                    p.green
                                } else {
                                    Color::TRANSPARENT
                                }),
                            );
                        }
                    }
                } else {
                    self.threads_sig = 0;
                    self.refresh_sidebar_threads(ui, ids);
                }
                self.refresh_triage_strip(ui, ids);
                self.refresh_inspector(ui, ids);
                self.refresh_aux_pane(ui, ids);
            }
            ViewMode::Fleet => {
                self.refresh_fleet_view(ui, ids);
            }
            _ => {
                self.refresh_inspector(ui, ids);
                self.refresh_aux_pane(ui, ids);
            }
        }
        ui.damage_all();
    }

    /// Selects a session (e.g. clicked in Fleet) and switches seamlessly into Focus view.
    pub fn open_session_in_focus(&mut self, ui: &mut Ui, ids: &mut Ids, session_id: String) {
        self.selected_session_id = Some(session_id);
        self.switch_view(ui, ids, ViewMode::Focus);
    }

    /// Cycles to the next visible filtered session (`Alt+Down`).
    pub fn select_next_session(&mut self, ui: &mut Ui, ids: &mut Ids) -> Option<String> {
        let visible: Vec<String> = self
            .filtered_sessions()
            .into_iter()
            .map(|s| s.id.clone())
            .collect();
        if visible.is_empty() {
            return None;
        }
        let next_idx = match self
            .selected_session_id
            .as_deref()
            .and_then(|cur| visible.iter().position(|id| id == cur))
        {
            Some(i) => (i + 1) % visible.len(),
            None => 0,
        };
        let target = visible[next_idx].clone();
        self.select_session(ui, ids, target.clone());
        Some(target)
    }

    /// Cycles to the previous visible filtered session (`Alt+Up`).
    pub fn select_prev_session(&mut self, ui: &mut Ui, ids: &mut Ids) -> Option<String> {
        let visible: Vec<String> = self
            .filtered_sessions()
            .into_iter()
            .map(|s| s.id.clone())
            .collect();
        if visible.is_empty() {
            return None;
        }
        let prev_idx = match self
            .selected_session_id
            .as_deref()
            .and_then(|cur| visible.iter().position(|id| id == cur))
        {
            Some(i) => (i + visible.len() - 1) % visible.len(),
            None => visible.len() - 1,
        };
        let target = visible[prev_idx].clone();
        self.select_session(ui, ids, target.clone());
        Some(target)
    }

    pub fn set_search_query(&mut self, ui: &mut Ui, ids: &mut Ids, query: String) {
        self.search_query = query;
        if ui.field_text(ids.search_input) != self.search_query {
            ui.set_field_text(ids.search_input, &self.search_query);
        }
        ui.set_visible(ids.btn_search_clear, !self.search_query.trim().is_empty());
        match self.view {
            ViewMode::Focus => self.refresh_sidebar_threads(ui, ids),
            ViewMode::Fleet => self.refresh_fleet_view(ui, ids),
            _ => {}
        }
        ui.damage_all();
    }

    pub fn set_active_only(&mut self, ui: &mut Ui, ids: &mut Ids, active_only: bool) {
        self.active_only = active_only;
        self.sync_active_only_button(ui, ids);
        match self.view {
            ViewMode::Focus => self.refresh_sidebar_threads(ui, ids),
            ViewMode::Fleet => self.refresh_fleet_view(ui, ids),
            _ => {}
        }
        ui.damage_all();
    }

    pub fn set_show_subagents(&mut self, ui: &mut Ui, ids: &mut Ids, show_subagents: bool) {
        self.show_subagents = show_subagents;
        self.sync_subagents_button(ui, ids);
        self.sync_archived_button(ui, ids);
        self.refresh_repo_sidebar(ui, ids);
        self.refresh_triage_strip(ui, ids);
        match self.view {
            ViewMode::Focus => self.refresh_sidebar_threads(ui, ids),
            ViewMode::Fleet => self.refresh_fleet_view(ui, ids),
            _ => {}
        }
        ui.damage_all();
    }

    pub fn set_show_archived(&mut self, ui: &mut Ui, ids: &mut Ids, show_archived: bool) {
        self.show_archived = show_archived;
        self.sync_archived_button(ui, ids);
        self.threads_sig = 0;
        match self.view {
            ViewMode::Focus => self.refresh_sidebar_threads(ui, ids),
            ViewMode::Fleet => self.refresh_fleet_view(ui, ids),
            _ => {}
        }
        ui.damage_all();
    }

    /// Immediately reflects user pin / archive / notes changes in memory and refreshes the UI
    /// without waiting for the next background disk scan.
    pub fn update_session_prefs_local(
        &mut self,
        ui: &mut Ui,
        ids: &mut Ids,
        session_id: &str,
        pinned: Option<bool>,
        archived: Option<bool>,
        notes: Option<String>,
    ) {
        let now = Utc::now();
        let apply_to = |s: &mut SessionRecord| {
            if let Some(p) = pinned {
                s.pinned = p;
            }
            if let Some(a) = archived {
                s.archived = a;
            }
            if let Some(n) = &notes {
                s.notes = n.clone();
            }
        };
        for s in &mut self.snapshot.all_sessions {
            if s.id == session_id {
                apply_to(s);
            }
        }
        for repo in &mut self.snapshot.repos {
            for s in &mut repo.google_sessions {
                if s.id == session_id {
                    apply_to(s);
                }
            }
            for s in &mut repo.anthropic_sessions {
                if s.id == session_id {
                    apply_to(s);
                }
            }
        }
        self.snapshot.all_sessions.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then_with(|| b.status.is_active().cmp(&a.status.is_active()))
                .then_with(|| a.is_archived_or_old(now).cmp(&b.is_archived_or_old(now)))
                .then_with(|| b.updated_at.cmp(&a.updated_at))
        });
        if notes.is_some() {
            self.notes_loaded_session_id = Some(session_id.to_string());
        }
        self.snapshot_sig = snapshot_signature(&self.snapshot);
        self.selected_sig =
            selected_session_signature(&self.snapshot, self.selected_session_id.as_deref());
        self.threads_sig = 0;
        self.sync_archived_button(ui, ids);
        match self.view {
            ViewMode::Focus => {
                self.refresh_sidebar_threads(ui, ids);
                self.refresh_aux_pane(ui, ids);
            }
            ViewMode::Fleet => self.refresh_fleet_view(ui, ids),
            _ => {}
        }
        self.refresh_banner(ui, ids);
        ui.damage_all();
    }

    pub fn toggle_show_other_repos(&mut self, ui: &mut Ui, ids: &mut Ids) {
        self.show_other_repos = !self.show_other_repos;
        self.refresh_repo_sidebar(ui, ids);
        ui.damage_all();
    }

    /// Selects the most urgent session (Error > Waiting > ToolUse > Answering, then newest),
    /// clearing filters if needed and opening Focus view so the user can inspect it immediately.
    /// Falls back to switching to Claims view if only claim overlaps require attention.
    pub fn jump_to_most_urgent(&mut self, ui: &mut Ui, ids: &mut Ids) -> Option<String> {
        let urgency = |st: &SessionStatus| -> u8 {
            match st {
                SessionStatus::Error(_) => 4,
                SessionStatus::Waiting => 3,
                SessionStatus::ToolUse(_) => 2,
                SessionStatus::Answering => 1,
                SessionStatus::Idle => 0,
            }
        };
        let pick_best = |include_subagents: bool| {
            self.snapshot
                .all_sessions
                .iter()
                .filter(|s| urgency(&s.status) > 0 && (include_subagents || !s.is_subagent))
                .max_by(|a, b| {
                    urgency(&a.status)
                        .cmp(&urgency(&b.status))
                        .then_with(|| a.updated_at.cmp(&b.updated_at))
                })
                .cloned()
        };
        let best = pick_best(self.show_subagents).or_else(|| pick_best(true));

        if let Some(target) = best {
            let sid = target.id.clone();
            if target.is_subagent && !self.show_subagents {
                self.show_subagents = true;
                self.sync_subagents_button(ui, ids);
                self.refresh_repo_sidebar(ui, ids);
            }
            if self
                .selected_repo
                .as_deref()
                .is_some_and(|r| !target.repo.eq_ignore_ascii_case(r))
            {
                self.selected_repo = None;
                self.refresh_repo_sidebar(ui, ids);
            }
            if !self.search_query.is_empty() {
                self.search_query.clear();
                ui.set_field_text(ids.search_input, "");
                ui.set_visible(ids.btn_search_clear, false);
            }
            if (self.provider_filter == ProviderFilter::Google && target.provider != Provider::Google)
                || (self.provider_filter == ProviderFilter::Anthropic
                    && target.provider != Provider::Anthropic)
            {
                self.provider_filter = ProviderFilter::Both;
                self.sync_provider_filter(ui, ids);
            }
            self.selected_session_id = Some(sid.clone());
            self.switch_view(ui, ids, ViewMode::Focus);
            return Some(sid);
        }

        if !self.snapshot.overlaps.is_empty() {
            self.switch_view(ui, ids, ViewMode::Claims);
        }
        None
    }

    fn sync_active_only_button(&self, ui: &mut Ui, ids: &Ids) {
        let p = &self.palette;
        let active_total = self
            .snapshot
            .all_sessions
            .iter()
            .filter(|s| (self.show_subagents || !s.is_subagent) && s.status.is_active())
            .count();
        let label = if active_total > 0 {
            format!("Live ({active_total})")
        } else {
            "Live".to_string()
        };
        ui.set_text(ids.btn_active_only, &label);
        if self.active_only {
            ui.set_fill(ids.btn_active_only, Some(p.green_bg));
            ui.set_color(ids.btn_active_only, p.green);
            ui.set_border(ids.btn_active_only, Some((1.0, p.green.alpha(165))));
        } else if active_total > 0 {
            ui.set_fill(ids.btn_active_only, Some(p.surface));
            ui.set_color(ids.btn_active_only, p.green);
            ui.set_border(ids.btn_active_only, Some((1.0, p.green.alpha(80))));
        } else {
            ui.set_fill(ids.btn_active_only, Some(p.bg));
            ui.set_color(ids.btn_active_only, p.muted);
            ui.set_border(ids.btn_active_only, Some((1.0, p.line)));
        }
    }

    fn sync_subagents_button(&self, ui: &mut Ui, ids: &Ids) {
        let p = &self.palette;
        let sub_total = self
            .snapshot
            .all_sessions
            .iter()
            .filter(|s| s.is_subagent)
            .count();
        let label = if sub_total > 0 {
            format!("Sub ({sub_total})")
        } else {
            "Sub".to_string()
        };
        ui.set_text(ids.btn_show_subagents, &label);
        if self.show_subagents {
            ui.set_fill(ids.btn_show_subagents, Some(p.selection));
            ui.set_color(ids.btn_show_subagents, p.ink);
            ui.set_border(ids.btn_show_subagents, Some((1.0, p.accent.alpha(145))));
        } else {
            ui.set_fill(ids.btn_show_subagents, Some(p.bg));
            ui.set_color(ids.btn_show_subagents, p.muted);
            ui.set_border(ids.btn_show_subagents, Some((1.0, p.line)));
        }
    }

    fn sync_archived_button(&self, ui: &mut Ui, ids: &Ids) {
        let p = &self.palette;
        let now = Utc::now();
        let arch_total = self
            .snapshot
            .all_sessions
            .iter()
            .filter(|s| {
                (self.show_subagents || !s.is_subagent)
                    && (s.archived || (!s.pinned && s.is_archived_or_old(now)))
            })
            .count();
        let label = if arch_total > 0 {
            format!("Arch ({arch_total})")
        } else {
            "Arch".to_string()
        };
        ui.set_text(ids.btn_show_archived, &label);
        if self.show_archived {
            ui.set_fill(ids.btn_show_archived, Some(p.selection));
            ui.set_color(ids.btn_show_archived, p.ink);
            ui.set_border(ids.btn_show_archived, Some((1.0, p.amber.alpha(145))));
        } else {
            ui.set_fill(ids.btn_show_archived, Some(p.bg));
            ui.set_color(ids.btn_show_archived, p.muted);
            ui.set_border(ids.btn_show_archived, Some((1.0, p.line)));
        }
    }

    pub fn refresh_triage_strip(&self, ui: &mut Ui, ids: &Ids) {
        let p = &self.palette;
        let in_triage_view = matches!(self.view, ViewMode::Focus | ViewMode::Fleet);
        let visible_urgent: Vec<&SessionRecord> = self
            .snapshot
            .all_sessions
            .iter()
            .filter(|s| {
                (self.show_subagents || !s.is_subagent)
                    && (s.status.is_active() || matches!(s.status, SessionStatus::Error(_)))
            })
            .collect();
        let active_n = visible_urgent
            .iter()
            .filter(|s| s.status.is_active())
            .count();
        let error_n = visible_urgent
            .iter()
            .filter(|s| matches!(s.status, SessionStatus::Error(_)))
            .count();
        let overlap_n = self.snapshot.overlaps.len();

        // In Focus view, avoid redundant triage chrome when the only active/urgent session
        // is the one already open on screen (and there are no claim overlaps).
        let already_viewing_only_urgent = self.view == ViewMode::Focus
            && overlap_n == 0
            && visible_urgent.len() == 1
            && self.selected_session_id.as_deref() == Some(visible_urgent[0].id.as_str());

        let show = in_triage_view
            && !already_viewing_only_urgent
            && (active_n > 0 || error_n > 0 || overlap_n > 0);
        ui.set_visible(ids.triage_strip, show);
        ui.set_visible(ids.triage_divider, show);
        if !show {
            return;
        }

        let severe = error_n > 0 || overlap_n > 0;
        ui.set_fill(
            ids.triage_strip,
            Some(if severe { p.red_bg } else { p.surface }),
        );
        ui.set_fill(
            ids.triage_dot,
            Some(if severe { p.red } else { p.green }),
        );

        let mut parts = Vec::new();
        if active_n > 0 {
            parts.push(format!("{active_n} active"));
        }
        if error_n > 0 {
            parts.push(format!("{error_n} error{}", if error_n == 1 { "" } else { "s" }));
        }
        if overlap_n > 0 {
            parts.push(format!(
                "{overlap_n} claim overlap{}",
                if overlap_n == 1 { "" } else { "s" }
            ));
        }
        let prefix = if active_n > 0 { "Live now" } else { "Needs attention" };
        ui.set_text(
            ids.triage_text,
            &format!("{prefix}: {} · Jump to inspect", parts.join(" · ")),
        );
        ui.set_text(
            ids.btn_jump_active,
            if active_n > 0 || error_n > 0 {
                "Jump to Active"
            } else {
                "View Overlaps"
            },
        );
    }

    pub fn sync_all(&mut self, ui: &mut Ui, ids: &mut Ids) {
        self.refresh_banner(ui, ids);
        self.refresh_kpis(ui, ids);
        self.sync_nav(ui, ids);
        self.sync_aux_pane_visibility(ui, ids);
        self.sync_provider_filter(ui, ids);
        self.sync_active_only_button(ui, ids);
        self.sync_subagents_button(ui, ids);
        self.sync_archived_button(ui, ids);
        self.refresh_triage_strip(ui, ids);
        self.refresh_repo_sidebar(ui, ids);
        self.refresh_charts_view(ui, ids);
        self.refresh_settings_diagnostics(ui, ids);
        self.refresh_live_strip(ui, ids);
        self.refresh_queue_tray(ui, ids);
        self.refresh_attachments_row(ui, ids);
        self.sync_perm_mode_button(ui, ids);
        self.snapshot_sig = snapshot_signature(&self.snapshot);
        self.selected_sig =
            selected_session_signature(&self.snapshot, self.selected_session_id.as_deref());

        let is_focus = self.view == ViewMode::Focus;
        ui.set_visible(ids.sidebar_threads_divider, is_focus);
        ui.set_visible(ids.sidebar_threads_section, is_focus);
        ui.set_visible(ids.view_focus, is_focus);
        ui.set_visible(ids.view_fleet, self.view == ViewMode::Fleet);
        ui.set_visible(ids.view_claims, self.view == ViewMode::Claims);
        ui.set_visible(ids.view_gallery, self.view == ViewMode::Gallery);
        ui.set_visible(ids.view_charts, self.view == ViewMode::Charts);
        ui.set_visible(ids.view_settings, self.view == ViewMode::Settings);

        match self.view {
            ViewMode::Focus => {
                self.refresh_sidebar_threads(ui, ids);
                self.refresh_inspector(ui, ids);
                self.refresh_aux_pane(ui, ids);
            }
            ViewMode::Fleet => self.refresh_fleet_view(ui, ids),
            ViewMode::Claims => self.refresh_claims_view(ui, ids),
            ViewMode::Gallery => self.refresh_gallery_view(ui, ids),
            ViewMode::Charts | ViewMode::Settings => {}
        }
    }

    pub fn refresh_banner(&self, ui: &mut Ui, ids: &Ids) {
        let p = &self.palette;
        if let Some(line) = self.runs.banner_text(self.selected_session_id.as_deref()) {
            ui.set_text(ids.status_banner, &line);
            ui.set_color(ids.status_banner, p.green);
        } else if let Some(msg) = &self.toast {
            ui.set_text(ids.status_banner, msg);
            ui.set_color(ids.status_banner, p.amber);
        } else {
            let ago = format_ago(Some(self.snapshot.generated_at), Utc::now());
            ui.set_text(
                ids.status_banner,
                &format!(
                    "Live · {} sessions across {} repos · synced {}",
                    self.snapshot.all_sessions.len(),
                    self.snapshot.repos.len(),
                    ago
                ),
            );
            ui.set_color(ids.status_banner, p.muted);
        }
    }

    fn sync_nav(&self, ui: &mut Ui, ids: &Ids) {
        let p = &self.palette;
        let items = [
            (ids.nav_focus, ids.nav_ind_focus, ViewMode::Focus),
            (ids.nav_fleet, ids.nav_ind_fleet, ViewMode::Fleet),
            (ids.nav_gallery, ids.nav_ind_gallery, ViewMode::Gallery),
            (ids.nav_claims, ids.nav_ind_claims, ViewMode::Claims),
            (ids.nav_charts, ids.nav_ind_charts, ViewMode::Charts),
            (ids.nav_settings, ids.nav_ind_settings, ViewMode::Settings),
        ];
        for (btn_id, ind_id, mode) in items {
            let active = self.view == mode;
            ui.set_fill(btn_id, active.then_some(p.surface));
            ui.set_border(btn_id, None);
            ui.set_color(btn_id, if active { p.ink } else { p.muted });
            ui.set_fill(
                ind_id,
                Some(if active { p.accent } else { Color::TRANSPARENT }),
            );
        }

        let in_settings = self.view == ViewMode::Settings;
        ui.set_border(ids.btn_aside_settings, None);
        if in_settings {
            ui.set_fill(ids.btn_aside_settings, Some(p.selection));
            ui.set_color(ids.btn_aside_settings, p.ink);
        } else {
            ui.set_fill(ids.btn_aside_settings, None);
            ui.set_color(ids.btn_aside_settings, p.muted);
        }
    }

    fn sync_provider_filter(&self, ui: &mut Ui, ids: &Ids) {
        let p = &self.palette;
        let apply = |ui: &mut Ui, id: Id, on: bool, accent: Color, soft: Color| {
            ui.set_fill(id, Some(if on { soft } else { p.bg }));
            ui.set_color(id, if on { accent } else { p.muted });
            ui.set_border(
                id,
                Some((1.0, if on { accent.alpha(145) } else { p.line })),
            );
        };
        apply(
            ui,
            ids.filter_both,
            self.provider_filter == ProviderFilter::Both,
            p.ink,
            p.selection,
        );
        apply(
            ui,
            ids.filter_google,
            self.provider_filter == ProviderFilter::Google,
            p.google,
            p.google_soft,
        );
        apply(
            ui,
            ids.filter_anthropic,
            self.provider_filter == ProviderFilter::Anthropic,
            p.anthropic,
            p.anthropic_soft,
        );

        let show_g = matches!(self.provider_filter, ProviderFilter::Both | ProviderFilter::Google);
        let show_a = matches!(self.provider_filter, ProviderFilter::Both | ProviderFilter::Anthropic);
        ui.set_visible(ids.col_google, show_g);
        ui.set_visible(ids.col_anthropic, show_a);
        ui.set_visible(ids.col_divider, show_g && show_a);
    }

    pub fn refresh_kpis(&self, ui: &mut Ui, ids: &Ids) {
        let p = &self.palette;
        let now = Utc::now();

        // Sync quota into shared canvas state so both provider mini bars stay live
        {
            let mut d = self.chart_data.borrow_mut();
            d.quota = self.snapshot.quota.clone();
            d.now = now;
        }
        ui.mark_dirty(ids.kpi_google_quota_bar);
        ui.mark_dirty(ids.kpi_anthropic_quota_bar);

        // 1. Antigravity inline telemetry (compact: "0/80 · 5h 86%")
        let g_active = self.snapshot.active_count(Provider::Google);
        let g_total = self.snapshot.total_count(Provider::Google);
        let g_buckets: Vec<QuotaBucket> = self
            .snapshot
            .quota
            .iter()
            .filter(|b| b.provider == Provider::Google)
            .cloned()
            .collect();
        let q_short = g_buckets
            .iter()
            .find(|b| {
                b.window.eq_ignore_ascii_case("5h")
                    || b.id.to_ascii_lowercase().contains("5h")
                    || b.name.to_ascii_lowercase().contains("5h")
            })
            .map(|b| {
                let pct = (b.remaining_fraction.clamp(0.0, 1.0) * 100.0).round() as u32;
                format!("5h {pct}%")
            })
            .unwrap_or_else(|| format_quota_compact(&g_buckets));
        ui.set_text(
            ids.kpi_google_text,
            &format!("{g_active}/{g_total} · {q_short}"),
        );
        ui.set_color(
            ids.kpi_google_text,
            if g_active > 0 { p.green } else { p.body },
        );

        // 2. Claude inline telemetry (matching Antigravity: "2/80 · 5h 92%" or "2/80 live · 5h 92%")
        let a_active = self.snapshot.active_count(Provider::Anthropic);
        let a_total = self.snapshot.total_count(Provider::Anthropic);
        let a_short = self
            .snapshot
            .quota
            .iter()
            .find(|b| {
                b.provider == Provider::Anthropic
                    && (b.window.eq_ignore_ascii_case("5h")
                        || b.id.to_ascii_lowercase().contains("5h"))
            })
            .map(|b| {
                let pct = (b.remaining_fraction.clamp(0.0, 1.0) * 100.0).round() as u32;
                format!("5h {pct}%")
            });
        let a_label = match (a_active > 0, a_short) {
            (true, Some(q)) => format!("{a_active}/{a_total} live · {q}"),
            (false, Some(q)) => format!("{a_active}/{a_total} · {q}"),
            (true, None) => format!("{a_active}/{a_total} live"),
            (false, None) => format!("{a_active}/{a_total}"),
        };
        ui.set_text(ids.kpi_anthropic_text, &a_label);
        ui.set_color(
            ids.kpi_anthropic_text,
            if a_active > 0 { p.green } else { p.body },
        );

        // 3. Quiet Lock, Anvil & Claims inline status (flat, no heavy borders)
        let claims_n = self.snapshot.claims.len();
        let overlaps_n = self.snapshot.overlaps.len();
        let anvil_running = self
            .anvil_status
            .as_ref()
            .map(|s| s.summary.in_use.running)
            .unwrap_or(0);
        let anvil_queued = self
            .anvil_status
            .as_ref()
            .map(|s| s.summary.queued)
            .unwrap_or(0);
        let unread_mail: u32 = self
            .anvil_status
            .as_ref()
            .map(|s| s.unread.iter().map(|(_, n)| *n).sum())
            .unwrap_or(0);
        ui.set_border(ids.pill_coord, None);

        if let Some(lock) = &self.snapshot.build_lock {
            let mut txt = if overlaps_n > 0 {
                format!("LOCKED · {overlaps_n} OVERLAP")
            } else if anvil_queued > 0 {
                format!("LOCKED: {} (+{anvil_queued}q)", truncate_clean(&lock.repo, 10))
            } else {
                format!("LOCKED: {}", truncate_clean(&lock.repo, 12))
            };
            if unread_mail > 0 {
                txt.push_str(&format!(" · {unread_mail} mail"));
            }
            ui.set_text(ids.kpi_coord_text, &txt);
            ui.set_color(ids.kpi_coord_text, p.red);
            ui.set_fill(ids.pill_coord_dot, Some(p.red));
            ui.set_fill(ids.pill_coord, Some(p.red_bg));
        } else if overlaps_n > 0 {
            ui.set_text(ids.kpi_coord_text, &format!("OVERLAP ({overlaps_n})"));
            ui.set_color(ids.kpi_coord_text, p.red);
            ui.set_fill(ids.pill_coord_dot, Some(p.red));
            ui.set_fill(ids.pill_coord, Some(p.red_bg));
        } else if anvil_running > 0 || anvil_queued > 0 {
            ui.set_text(
                ids.kpi_coord_text,
                &format!("ANVIL: {anvil_running} run · {anvil_queued} q"),
            );
            ui.set_color(ids.kpi_coord_text, p.amber);
            ui.set_fill(ids.pill_coord_dot, Some(p.amber));
            ui.set_fill(ids.pill_coord, Some(p.amber_bg));
        } else if claims_n > 0 || unread_mail > 0 {
            let mail_part = if unread_mail > 0 {
                format!(" · {unread_mail} mail")
            } else {
                String::new()
            };
            ui.set_text(
                ids.kpi_coord_text,
                &format!("LOCK: FREE · {claims_n}{mail_part}"),
            );
            ui.set_color(ids.kpi_coord_text, p.amber);
            ui.set_fill(ids.pill_coord_dot, Some(p.amber));
            ui.set_fill(ids.pill_coord, None);
        } else {
            ui.set_text(ids.kpi_coord_text, "LOCK: FREE");
            ui.set_color(ids.kpi_coord_text, p.muted);
            ui.set_fill(ids.pill_coord_dot, Some(p.green));
            ui.set_fill(ids.pill_coord, None);
        }
    }

    fn refresh_repo_sidebar(&self, ui: &mut Ui, ids: &mut Ids) {
        let p = &self.palette;
        let f = fonts();
        let prev_scroll = get_list_scroll(ui, ids.repo_list);
        ui.clear(ids.repo_list);
        ids.repo_buttons.clear();

        // Partition real project repos from noisy ephemeral/scratch folders
        let (primary, other): (Vec<_>, Vec<_>) = self
            .snapshot
            .repos
            .iter()
            .partition(|r| !is_other_repo(&r.name));

        let repo_count_label = if other.is_empty() {
            format!("{}", primary.len())
        } else {
            format!("{} (+{})", primary.len(), other.len())
        };
        ui.set_text(ids.sidebar_repos_count, &repo_count_label);

        let push_counts = |ui: &mut Ui, parent: Id, g_cnt: usize, a_cnt: usize| {
            let counts = ui.row(parent, Style::new().gap(6.0).cross(Align::Center));
            ui.text(
                counts,
                Label::new(
                    &g_cnt.to_string(),
                    f.tab_med,
                    10.5,
                    if g_cnt > 0 { p.google } else { p.muted.alpha(90) },
                )
                .align(Align::End),
                Style::new(),
            );
            ui.text(
                counts,
                Label::new(
                    &a_cnt.to_string(),
                    f.tab_med,
                    10.5,
                    if a_cnt > 0 { p.anthropic } else { p.muted.alpha(90) },
                )
                .align(Align::End),
                Style::new(),
            );
        };

        // "All Repos" row
        let all_selected = self.selected_repo.is_none();
        let all_row = ui.row(
            ids.repo_list,
            Style::new()
                .w(Len::Fill(1.0))
                .h(Len::Px(28.0))
                .radius(2.0)
                .cross(Align::Center)
                .clickable(),
        );
        if all_selected {
            ui.set_fill(all_row, Some(p.selection));
        }
        ui.column(
            all_row,
            Style::new()
                .w(Len::Px(2.0))
                .h(Len::Fill(1.0))
                .fill(if all_selected { p.accent } else { Color::TRANSPARENT }),
        );
        let all_inner = ui.row(
            all_row,
            Style::new()
                .w(Len::Fill(1.0))
                .h(Len::Fill(1.0))
                .pad(10.0, 0.0, 14.0, 0.0)
                .gap(6.0)
                .cross(Align::Center),
        );
        let visible_g_total = self
            .snapshot
            .all_sessions
            .iter()
            .filter(|s| s.provider == Provider::Google && (self.show_subagents || !s.is_subagent))
            .count();
        let visible_a_total = self
            .snapshot
            .all_sessions
            .iter()
            .filter(|s| s.provider == Provider::Anthropic && (self.show_subagents || !s.is_subagent))
            .count();
        let any_active = self
            .snapshot
            .all_sessions
            .iter()
            .any(|s| (self.show_subagents || !s.is_subagent) && s.status.is_active());
        ui.column(
            all_inner,
            Style::new()
                .size(6.0, 6.0)
                .radius(1.0)
                .fill(if any_active { p.green } else { p.muted.alpha(85) }),
        );
        ui.text(
            all_inner,
            Label::new(
                "All Repos",
                if all_selected { f.sans_semi } else { f.sans_med },
                12.0,
                if all_selected { p.ink } else { p.body },
            ),
            Style::new().w(Len::Fill(1.0)),
        );
        push_counts(ui, all_inner, visible_g_total, visible_a_total);
        ids.repo_buttons.push((all_row, None));

        let show_subs = self.show_subagents;
        let push_repo_row = |ui: &mut Ui,
                             repo_list: Id,
                             repo: &hearth_core::RepoGroup,
                             selected_repo: Option<&str>,
                             repo_buttons: &mut Vec<(Id, Option<String>)>| {
            let selected = selected_repo == Some(repo.name.as_str());
            let row = ui.row(
                repo_list,
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Px(28.0))
                    .radius(2.0)
                    .cross(Align::Center)
                    .clickable(),
            );
            if selected {
                ui.set_fill(row, Some(p.selection));
            }
            ui.column(
                row,
                Style::new()
                    .w(Len::Px(2.0))
                    .h(Len::Fill(1.0))
                    .fill(if selected { p.accent } else { Color::TRANSPARENT }),
            );
            let inner = ui.row(
                row,
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Fill(1.0))
                    .pad(10.0, 0.0, 14.0, 0.0)
                    .gap(6.0)
                    .cross(Align::Center),
            );
            let g_cnt = repo
                .google_sessions
                .iter()
                .filter(|s| show_subs || !s.is_subagent)
                .count();
            let a_cnt = repo
                .anthropic_sessions
                .iter()
                .filter(|s| show_subs || !s.is_subagent)
                .count();
            let active = repo
                .google_sessions
                .iter()
                .chain(repo.anthropic_sessions.iter())
                .any(|s| (show_subs || !s.is_subagent) && s.status.is_active());
            let dot_color = if active {
                p.green
            } else if !repo.claims.is_empty() {
                p.amber
            } else {
                p.muted.alpha(75)
            };
            ui.column(inner, Style::new().size(6.0, 6.0).radius(1.0).fill(dot_color));
            ui.text(
                inner,
                Label::new(
                    &repo.name,
                    if selected { f.sans_semi } else { f.sans_med },
                    12.0,
                    if selected { p.ink } else { p.body },
                ),
                Style::new().w(Len::Fill(1.0)),
            );
            push_counts(ui, inner, g_cnt, a_cnt);
            repo_buttons.push((row, Some(repo.name.clone())));
        };

        for repo in &primary {
            push_repo_row(
                ui,
                ids.repo_list,
                repo,
                self.selected_repo.as_deref(),
                &mut ids.repo_buttons,
            );
        }

        if other.is_empty() {
            ui.set_visible(ids.btn_toggle_other_repos, false);
        } else {
            ui.set_visible(ids.btn_toggle_other_repos, true);
            if self.show_other_repos {
                ui.text(
                    ids.repo_list,
                    Label::new("SCRATCH / OTHER", f.sans_semi, 9.5, p.muted),
                    Style::new().pad(10.0, 6.0, 14.0, 2.0),
                );
                for repo in &other {
                    push_repo_row(
                        ui,
                        ids.repo_list,
                        repo,
                        self.selected_repo.as_deref(),
                        &mut ids.repo_buttons,
                    );
                }
                ui.set_text(
                    ids.btn_toggle_other_repos,
                    &format!("Hide Scratch / Other ({})", other.len()),
                );
                ui.set_color(ids.btn_toggle_other_repos, p.body);
                ui.set_fill(ids.btn_toggle_other_repos, Some(p.surface));
            } else {
                ui.set_text(
                    ids.btn_toggle_other_repos,
                    &format!("Show Scratch / Other ({})", other.len()),
                );
                ui.set_color(ids.btn_toggle_other_repos, p.muted);
                ui.set_fill(ids.btn_toggle_other_repos, None);
            }
        }
        set_list_scroll(ui, ids.repo_list, prev_scroll);
    }

    pub fn refresh_sidebar_threads(&mut self, ui: &mut Ui, ids: &mut Ids) {
        let p = &self.palette;
        let f = fonts();
        let now = Utc::now();

        let filtered = self.filtered_sessions();
        let hidden_subs = if self.show_subagents {
            0
        } else {
            self.snapshot
                .all_sessions
                .iter()
                .filter(|s| s.is_subagent && self.matches_session_filters_inner(s, true, false))
                .count()
        };

        // Skip full DOM rebuild if the visible thread order, titles, statuses, and counts
        // are unchanged — keeps scrolling butter-smooth across background 3s refreshes.
        let mut h = DefaultHasher::new();
        hidden_subs.hash(&mut h);
        self.show_archived.hash(&mut h);
        filtered.len().hash(&mut h);
        for s in filtered.iter().take(MAX_SIDEBAR_THREADS) {
            s.id.hash(&mut h);
            s.title.hash(&mut h);
            s.repo.hash(&mut h);
            s.status.badge().hash(&mut h);
            s.tokens.total().hash(&mut h);
            s.pinned.hash(&mut h);
            s.archived.hash(&mut h);
            (!s.notes.is_empty()).hash(&mut h);
            self.runs.for_session(&s.id).map(|run| run.badge()).hash(&mut h);
            self.pr_badges.for_session(s).map(|pr| pr.signature()).hash(&mut h);
        }
        let sig = h.finish();
        if sig == self.threads_sig && !ids.thread_rows.is_empty() {
            return;
        }

        let prev_scroll = get_list_scroll(ui, ids.sidebar_threads_list);
        ui.clear(ids.sidebar_threads_list);
        ids.thread_rows.clear();

        let count_txt = if hidden_subs > 0 {
            format!("{} (+{hidden_subs} sub)", filtered.len())
        } else {
            filtered.len().to_string()
        };
        ui.set_text(ids.sidebar_threads_count, &count_txt);

        if filtered.is_empty() {
            ui.text(
                ids.sidebar_threads_list,
                Label::new("No matching threads.", f.sans, 11.5, p.muted),
                Style::new().pad(10.0, 8.0, 14.0, 8.0),
            );
            self.threads_sig = sig;
            return;
        }

        for s in filtered.into_iter().take(MAX_SIDEBAR_THREADS) {
            let selected = self.selected_session_id.as_deref() == Some(s.id.as_str());
            let (prov_accent, _, _) = provider_colors(s.provider, p);
            let card = ui.column(
                ids.sidebar_threads_list,
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Px(49.0))
                    .fill(if selected {
                        p.selection
                    } else {
                        Color::TRANSPARENT
                    })
                    .clickable(),
            );
            let inner_row = ui.row(
                card,
                Style::new().w(Len::Fill(1.0)).h(Len::Px(48.0)),
            );
            let stripe = ui.column(
                inner_row,
                Style::new()
                    .w(Len::Px(2.0))
                    .h(Len::Fill(1.0))
                    .fill(if selected {
                        prov_accent
                    } else if s.status.is_active() {
                        p.green
                    } else {
                        Color::TRANSPARENT
                    }),
            );
            let content = ui.column(
                inner_row,
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Px(48.0))
                    .pad(10.0, 7.0, 14.0, 7.0)
                    .gap(3.0),
            );

            let top = ui.row(
                content,
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Px(17.0))
                    .cross(Align::Center)
                    .gap(6.0),
            );
            let prov = s.provider;
            ui.custom(
                top,
                Rc::new(move |c: &mut dyn Canvas, r: Rect| match prov {
                    Provider::Google => draw_antigravity_logo(c, r),
                    Provider::Anthropic => draw_claude_logo(c, r),
                }),
                Style::new().size(13.0, 13.0),
            );
            let dot_color = match s.status {
                SessionStatus::Answering => Some(p.green),
                SessionStatus::ToolUse(_) => Some(p.amber),
                SessionStatus::Waiting => Some(p.ember_bright),
                SessionStatus::Error(_) => Some(p.red),
                SessionStatus::Idle => None,
            };
            if let Some(dc) = dot_color {
                ui.column(top, Style::new().size(5.0, 5.0).radius(1.0).fill(dc));
            }
            ui.text(
                top,
                Label::new(
                    &s.title,
                    if selected { f.sans_semi } else { f.sans_med },
                    11.5,
                    if selected { p.ink } else { p.body },
                ),
                Style::new().w(Len::Fill(1.0)),
            );
            if let Some(run) = self.runs.for_session(&s.id) {
                ui.text(
                    top,
                    Label::new(run.badge(), f.tab_bold, 8.5, p.green),
                    Style::new()
                        .pad(4.0, 1.0, 4.0, 1.0)
                        .radius(2.0)
                        .fill(p.green_bg),
                );
            }
            if let Some(pr) = self.pr_badges.for_session(s) {
                crate::pr_badge::add_chip(ui, top, pr, p);
            }
            if s.pinned {
                ui.text(
                    top,
                    Label::new("PIN", f.tab_bold, 8.5, p.accent),
                    Style::new()
                        .pad(4.0, 1.0, 4.0, 1.0)
                        .radius(2.0)
                        .fill(p.ember_soft),
                );
            } else {
                match s.lifecycle(now) {
                    SessionLifecycle::Archived => {
                        ui.text(
                            top,
                            Label::new("ARCH", f.tab_med, 8.5, p.muted),
                            Style::new()
                                .pad(4.0, 1.0, 4.0, 1.0)
                                .radius(2.0)
                                .fill(p.idle_bg),
                        );
                    }
                    SessionLifecycle::Stale => {
                        ui.text(
                            top,
                            Label::new("STALE", f.tab_med, 8.5, p.amber),
                            Style::new()
                                .pad(4.0, 1.0, 4.0, 1.0)
                                .radius(2.0)
                                .fill(p.amber_bg),
                        );
                    }
                    _ => {}
                }
            }

            let ago = format_ago(s.updated_at, now);
            let note_tag = if s.notes.trim().is_empty() { "" } else { " · note" };
            let meta_line = if s.tokens.total() > 0 {
                format!(
                    "{} · {ago} · {}{note_tag}",
                    s.repo,
                    format_tokens(s.tokens.total())
                )
            } else {
                format!("{} · {ago}{note_tag}", s.repo)
            };
            ui.text(
                content,
                Label::new(&meta_line, f.tab, 10.0, p.muted),
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Px(14.0))
                    .pad(19.0, 0.0, 0.0, 0.0),
            );
            ui.column(
                card,
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Px(1.0))
                    .fill(p.line.alpha(85)),
            );

            ids.thread_rows.push((card, stripe, s.id.clone()));
        }
        set_list_scroll(ui, ids.sidebar_threads_list, prev_scroll);
        self.threads_sig = sig;
    }

    pub fn populate_settings_form(&self, ui: &mut Ui, ids: &Ids) {
        let cfg = &self.config;
        ui.set_toggle(ids.set_g_enabled, cfg.google.enabled);
        ui.set_field_text(ids.set_g_binary, &cfg.google.binary_path);
        ui.set_field_text(ids.set_g_model, &cfg.google.default_model);
        let g_eff = EFFORT_LEVELS
            .iter()
            .position(|e| e.eq_ignore_ascii_case(&cfg.google.default_effort))
            .unwrap_or(2);
        ui.set_choice_selected(ids.set_g_effort, g_eff);
        ui.set_toggle(ids.set_g_skip_perms, cfg.google.skip_permissions_headless);

        ui.set_toggle(ids.set_a_enabled, cfg.anthropic.enabled);
        ui.set_field_text(ids.set_a_binary, &cfg.anthropic.binary_path);
        ui.set_field_text(ids.set_a_model, &cfg.anthropic.default_model);
        let a_eff = EFFORT_LEVELS
            .iter()
            .position(|e| e.eq_ignore_ascii_case(&cfg.anthropic.default_effort))
            .unwrap_or(2);
        ui.set_choice_selected(ids.set_a_effort, a_eff);
        ui.set_toggle(ids.set_a_skip_perms, cfg.anthropic.skip_permissions_headless);

        ui.set_field_text(ids.set_code_roots, &cfg.code_roots.join("; "));
        let poll_idx = POLL_INTERVAL_SECS
            .iter()
            .position(|&s| s == cfg.poll_interval_secs)
            .unwrap_or(1);
        ui.set_choice_selected(ids.set_poll_choice, poll_idx);
        ui.set_choice_selected(ids.set_default_view_choice, cfg.default_view.as_index());
        let max_idx = MAX_SESSIONS_VALS
            .iter()
            .position(|&v| v == cfg.max_sessions_per_provider)
            .unwrap_or(1);
        ui.set_choice_selected(ids.set_max_sessions_choice, max_idx);
        ui.set_toggle(ids.set_auto_quota, cfg.auto_refresh_quota_on_startup);
        ui.set_toggle(ids.set_show_aux_default, cfg.show_aux_pane_by_default);

        ui.set_choice_selected(ids.set_terminal_choice, cfg.terminal.as_index());
        ui.set_field_text(ids.set_wezterm_path, &cfg.wezterm_path);
    }

    pub fn read_settings_form(&self, ui: &Ui, ids: &Ids) -> HearthConfig {
        let mut cfg = self.config.clone();
        cfg.google.enabled = ui.toggle_on(ids.set_g_enabled);
        cfg.google.binary_path = ui.field_text(ids.set_g_binary).trim().to_string();
        cfg.google.default_model = ui.field_text(ids.set_g_model).trim().to_string();
        cfg.google.default_effort = EFFORT_LEVELS
            .get(ui.choice_selected(ids.set_g_effort))
            .copied()
            .unwrap_or("high")
            .to_string();
        cfg.google.skip_permissions_headless = ui.toggle_on(ids.set_g_skip_perms);

        cfg.anthropic.enabled = ui.toggle_on(ids.set_a_enabled);
        cfg.anthropic.binary_path = ui.field_text(ids.set_a_binary).trim().to_string();
        cfg.anthropic.default_model = ui.field_text(ids.set_a_model).trim().to_string();
        cfg.anthropic.default_effort = EFFORT_LEVELS
            .get(ui.choice_selected(ids.set_a_effort))
            .copied()
            .unwrap_or("high")
            .to_string();
        cfg.anthropic.skip_permissions_headless = ui.toggle_on(ids.set_a_skip_perms);

        cfg.code_roots = ui
            .field_text(ids.set_code_roots)
            .split(';')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect();
        cfg.poll_interval_secs = POLL_INTERVAL_SECS
            .get(ui.choice_selected(ids.set_poll_choice))
            .copied()
            .unwrap_or(3);
        cfg.default_view = DefaultView::from_index(ui.choice_selected(ids.set_default_view_choice));
        cfg.max_sessions_per_provider = MAX_SESSIONS_VALS
            .get(ui.choice_selected(ids.set_max_sessions_choice))
            .copied()
            .unwrap_or(80);
        cfg.auto_refresh_quota_on_startup = ui.toggle_on(ids.set_auto_quota);
        cfg.show_aux_pane_by_default = ui.toggle_on(ids.set_show_aux_default);

        cfg.terminal = TerminalPreference::from_index(ui.choice_selected(ids.set_terminal_choice));
        cfg.wezterm_path = ui.field_text(ids.set_wezterm_path).trim().to_string();
        cfg
    }

    pub fn apply_diagnostics(&mut self, ui: &mut Ui, ids: &Ids, diagnostics: SystemDiagnostics) {
        self.diagnostics = diagnostics;
        self.diagnostics_loaded = true;
        self.refresh_settings_diagnostics(ui, ids);
        ui.damage_all();
    }

    pub fn refresh_settings_diagnostics(&self, ui: &mut Ui, ids: &Ids) {
        let p = &self.palette;
        let d = &self.diagnostics;

        // Config path subtitle in Settings header
        let cfg_path_str = if d.config_path.as_os_str().is_empty() {
            "~/.hearth/config.json".to_string()
        } else {
            d.config_path.display().to_string()
        };
        let cfg_status = if d.config_exists { "saved" } else { "using defaults" };
        ui.set_text(
            ids.set_config_path_label,
            &format!("Config: {cfg_path_str} ({cfg_status})"),
        );

        // Google diagnostics + pinned aside pip
        if !self.diagnostics_loaded {
            ui.set_fill(ids.aside_agy_pip, Some(p.amber));
            ui.set_text(ids.set_g_status_badge, "PROBING…");
            ui.set_color(ids.set_g_status_badge, p.amber);
            ui.set_fill(ids.set_g_status_badge, Some(p.amber_bg));
        } else if d.google.binary_found {
            ui.set_fill(ids.aside_agy_pip, Some(p.green));
            ui.set_text(ids.set_g_status_badge, "CONNECTED");
            ui.set_color(ids.set_g_status_badge, p.green);
            ui.set_fill(ids.set_g_status_badge, Some(p.green_bg));
        } else {
            ui.set_fill(ids.aside_agy_pip, Some(p.red));
            ui.set_text(ids.set_g_status_badge, "NOT FOUND");
            ui.set_color(ids.set_g_status_badge, p.red);
            ui.set_fill(ids.set_g_status_badge, Some(p.red_bg));
        }

        match d.google.mcp_registered {
            Some(true) => {
                ui.set_text(ids.set_g_mcp_badge, "MCP: LINKED");
                ui.set_color(ids.set_g_mcp_badge, p.green);
                ui.set_fill(ids.set_g_mcp_badge, Some(p.green_bg));
            }
            Some(false) => {
                ui.set_text(ids.set_g_mcp_badge, "MCP: NOT LINKED");
                ui.set_color(ids.set_g_mcp_badge, p.amber);
                ui.set_fill(ids.set_g_mcp_badge, Some(p.amber_bg));
            }
            None => {
                ui.set_text(ids.set_g_mcp_badge, "MCP: --");
                ui.set_color(ids.set_g_mcp_badge, p.muted);
                ui.set_fill(ids.set_g_mcp_badge, Some(p.idle_bg));
            }
        }

        let g_bin_txt = if !self.diagnostics_loaded {
            format!("Binary: probing {}…", self.config.google.binary_path)
        } else if let Some(bin) = &d.google.resolved_binary {
            match &d.google.version_line {
                Some(ver) => format!("Binary: {bin}  ·  {ver}"),
                None => format!("Binary: {bin}"),
            }
        } else {
            format!("Binary: '{}' not found on PATH", self.config.google.binary_path)
        };
        ui.set_text(ids.set_g_bin_info, &g_bin_txt);
        let g_dir_str = if d.google.data_dir.as_os_str().is_empty() {
            "~/.gemini/antigravity/brain".to_string()
        } else {
            d.google.data_dir.display().to_string()
        };
        ui.set_text(
            ids.set_g_dir_info,
            &format!(
                "Brain dir: {g_dir_str} ({})",
                if d.google.data_dir_exists { "found" } else { "missing" }
            ),
        );

        // Anthropic diagnostics + pinned aside pip
        if !self.diagnostics_loaded {
            ui.set_fill(ids.aside_claude_pip, Some(p.amber));
            ui.set_text(ids.set_a_status_badge, "PROBING…");
            ui.set_color(ids.set_a_status_badge, p.amber);
            ui.set_fill(ids.set_a_status_badge, Some(p.amber_bg));
        } else if d.anthropic.binary_found {
            ui.set_fill(ids.aside_claude_pip, Some(p.green));
            ui.set_text(ids.set_a_status_badge, "CONNECTED");
            ui.set_color(ids.set_a_status_badge, p.green);
            ui.set_fill(ids.set_a_status_badge, Some(p.green_bg));
        } else {
            ui.set_fill(ids.aside_claude_pip, Some(p.red));
            ui.set_text(ids.set_a_status_badge, "NOT FOUND");
            ui.set_color(ids.set_a_status_badge, p.red);
            ui.set_fill(ids.set_a_status_badge, Some(p.red_bg));
        }

        let a_bin_txt = if !self.diagnostics_loaded {
            format!("Binary: probing {}…", self.config.anthropic.binary_path)
        } else if let Some(bin) = &d.anthropic.resolved_binary {
            match &d.anthropic.version_line {
                Some(ver) => format!("Binary: {bin}  ·  {ver}"),
                None => format!("Binary: {bin}"),
            }
        } else {
            format!(
                "Binary: '{}' not found on PATH",
                self.config.anthropic.binary_path
            )
        };
        ui.set_text(ids.set_a_bin_info, &a_bin_txt);
        let a_active = self.snapshot.active_count(Provider::Anthropic);
        let a_total = self.snapshot.total_count(Provider::Anthropic);
        let a_dir_str = if d.anthropic.data_dir.as_os_str().is_empty() {
            "~/.claude/projects".to_string()
        } else {
            d.anthropic.data_dir.display().to_string()
        };
        ui.set_text(
            ids.set_a_dir_info,
            &format!(
                "Projects dir: {a_dir_str} ({}) · {a_active} active / {a_total} sessions",
                if d.anthropic.data_dir_exists { "found" } else { "missing" }
            ),
        );

        // Terminal & state dir diagnostics
        if d.wezterm_found {
            ui.set_text(ids.set_wezterm_badge, "FOUND");
            ui.set_color(ids.set_wezterm_badge, p.green);
            ui.set_fill(ids.set_wezterm_badge, Some(p.green_bg));
        } else {
            ui.set_text(ids.set_wezterm_badge, "NOT FOUND");
            ui.set_color(ids.set_wezterm_badge, p.amber);
            ui.set_fill(ids.set_wezterm_badge, Some(p.amber_bg));
        }

        let state_dir_str = d
            .config_path
            .parent()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "~/.hearth".to_string());
        let mcp_part = match &d.hearth_mcp_bin {
            Some(b) => format!("hearth-mcp: {}", b.display()),
            None => "hearth-mcp: not on PATH".to_string(),
        };
        ui.set_text(
            ids.set_state_dir_label,
            &format!("State Directory: {state_dir_str}  ·  {mcp_part}"),
        );
    }

    pub fn refresh_fleet_view(&self, ui: &mut Ui, ids: &mut Ids) {
        let p = &self.palette;
        let f = fonts();
        let now = Utc::now();

        let prev_g = get_list_scroll(ui, ids.list_google);
        let prev_a = get_list_scroll(ui, ids.list_anthropic);
        ui.clear(ids.list_google);
        ui.clear(ids.list_anthropic);
        ids.session_cards.clear();

        let google_sessions: Vec<&SessionRecord> = self
            .snapshot
            .all_sessions
            .iter()
            .filter(|s| s.provider == Provider::Google && self.matches_session_filters(s, false))
            .collect();
        let anthropic_sessions: Vec<&SessionRecord> = self
            .snapshot
            .all_sessions
            .iter()
            .filter(|s| s.provider == Provider::Anthropic && self.matches_session_filters(s, false))
            .collect();

        let g_active = google_sessions.iter().filter(|s| s.status.is_active()).count();
        let a_active = anthropic_sessions.iter().filter(|s| s.status.is_active()).count();
        let g_hidden_subs = if self.show_subagents {
            0
        } else {
            self.snapshot
                .all_sessions
                .iter()
                .filter(|s| {
                    s.provider == Provider::Google
                        && s.is_subagent
                        && self.matches_session_filters_inner(s, false, false)
                })
                .count()
        };
        let a_hidden_subs = if self.show_subagents {
            0
        } else {
            self.snapshot
                .all_sessions
                .iter()
                .filter(|s| {
                    s.provider == Provider::Anthropic
                        && s.is_subagent
                        && self.matches_session_filters_inner(s, false, false)
                })
                .count()
        };
        let g_hdr = if g_hidden_subs > 0 {
            format!("{g_active} active / {} (+{g_hidden_subs} sub)", google_sessions.len())
        } else {
            format!("{g_active} active / {} total", google_sessions.len())
        };
        let a_hdr = if a_hidden_subs > 0 {
            format!("{a_active} active / {} (+{a_hidden_subs} sub)", anthropic_sessions.len())
        } else {
            format!("{a_active} active / {} total", anthropic_sessions.len())
        };
        ui.set_text(ids.col_google_count, &g_hdr);
        ui.set_text(ids.col_anthropic_count, &a_hdr);

        let build_col = |ui: &mut Ui,
                         list_id: Id,
                         sessions: &[&SessionRecord],
                         cards_out: &mut Vec<(Id, String)>| {
            if sessions.is_empty() {
                ui.text(
                    list_id,
                    Label::new("No sessions for current filter.", f.sans, 12.5, p.muted),
                    Style::new().pad(14.0, 12.0, 14.0, 12.0),
                );
                return;
            }
            for s in sessions.iter().take(MAX_SESSION_CARDS_PER_COL) {
                let selected = self.selected_session_id.as_deref() == Some(s.id.as_str());
                let (prov_accent, _, _) = provider_colors(s.provider, p);
                let (st_ink, st_bg) = status_colors(&s.status, p);

                let row_fill = if selected {
                    p.selection
                } else if s.status.is_active() {
                    p.surface
                } else {
                    Color::TRANSPARENT
                };

                let stripe_color = if selected {
                    prov_accent
                } else if s.status.is_active() {
                    match s.status {
                        SessionStatus::Answering | SessionStatus::ToolUse(_) => p.green,
                        _ => prov_accent,
                    }
                } else {
                    Color::TRANSPARENT
                };

                // Calm full-width borderless hairline row (2 lines idle, 3 lines when active/selected)
                // Explicit pixel heights skip Hyperpane's `measure()` during scrolling -> O(1) layout!
                let has_preview = s.status.is_active() || selected;
                let card_h = if has_preview { 90.0 } else { 69.0 };
                let card = ui.column(
                    list_id,
                    Style::new()
                        .w(Len::Fill(1.0))
                        .h(Len::Px(card_h))
                        .fill(row_fill)
                        .clickable(),
                );
                let inner = ui.row(
                    card,
                    Style::new().w(Len::Fill(1.0)).h(Len::Px(card_h - 1.0)),
                );
                ui.column(
                    inner,
                    Style::new()
                        .w(Len::Px(2.0))
                        .h(Len::Fill(1.0))
                        .fill(stripe_color),
                );
                let content = ui.column(
                    inner,
                    Style::new()
                        .w(Len::Fill(1.0))
                        .h(Len::Px(card_h - 1.0))
                        .pad(14.0, 12.0, 14.0, 12.0)
                        .gap(5.0),
                );

                // Line 1: Official brand logo + Bold Title + Compact status badge
                let r1 = ui.row(
                    content,
                    Style::new()
                        .w(Len::Fill(1.0))
                        .h(Len::Px(18.0))
                        .cross(Align::Center)
                        .gap(8.0),
                );
                let prov = s.provider;
                ui.custom(
                    r1,
                    Rc::new(move |c: &mut dyn Canvas, r: Rect| match prov {
                        Provider::Google => draw_antigravity_logo(c, r),
                        Provider::Anthropic => draw_claude_logo(c, r),
                    }),
                    Style::new().size(14.0, 14.0),
                );
                ui.text(
                    r1,
                    Label::new(&s.title, f.sans_semi, 13.0, p.ink),
                    Style::new().w(Len::Fill(1.0)),
                );
                if s.pinned {
                    ui.text(
                        r1,
                        Label::new("PIN", f.tab_bold, 9.5, p.accent),
                        Style::new()
                            .pad(5.0, 2.0, 5.0, 2.0)
                            .radius(2.0)
                            .fill(p.ember_soft),
                    );
                }
                match s.lifecycle(now) {
                    SessionLifecycle::Archived => {
                        ui.text(
                            r1,
                            Label::new("ARCHIVED", f.tab_med, 9.5, p.muted),
                            Style::new()
                                .pad(5.0, 2.0, 5.0, 2.0)
                                .radius(2.0)
                                .fill(p.idle_bg),
                        );
                    }
                    SessionLifecycle::Stale => {
                        ui.text(
                            r1,
                            Label::new("STALE", f.tab_med, 9.5, p.amber),
                            Style::new()
                                .pad(5.0, 2.0, 5.0, 2.0)
                                .radius(2.0)
                                .fill(p.amber_bg),
                        );
                    }
                    _ => {}
                }
                let st_style = if matches!(s.status, SessionStatus::Idle) {
                    Style::new().pad(4.0, 1.0, 0.0, 1.0)
                } else {
                    Style::new()
                        .pad(6.0, 2.0, 6.0, 2.0)
                        .radius(2.0)
                        .fill(st_bg)
                };
                ui.text(
                    r1,
                    Label::new(&s.status.badge(), f.sans_semi, 10.0, st_ink),
                    st_style,
                );

                // Line 2: repo (branch) · Model  <--->  turn · tokens · ago
                let r2 = ui.row(
                    content,
                    Style::new()
                        .w(Len::Fill(1.0))
                        .h(Len::Px(16.0))
                        .pad(22.0, 0.0, 0.0, 0.0)
                        .cross(Align::Center)
                        .gap(10.0),
                );
                let repo_branch = match &s.branch {
                    Some(br) if !br.is_empty() => format!("{} ({br})", s.repo),
                    _ => s.repo.clone(),
                };
                let left_meta = format!("{repo_branch} · {}", truncate_clean(&s.model, 28));
                ui.text(
                    r2,
                    Label::new(&left_meta, f.sans, 11.0, p.muted),
                    Style::new().w(Len::Fill(1.0)),
                );
                let turn_str = s
                    .last_turn_secs
                    .map(format_duration)
                    .unwrap_or_else(|| "-".to_string());
                let ago_str = format_ago(s.updated_at, now);
                let right_meta = if s.images.is_empty() {
                    format!("{turn_str} · {} tok · {ago_str}", format_tokens(s.tokens.total()))
                } else {
                    format!(
                        "{turn_str} · {} tok · {} img · {ago_str}",
                        format_tokens(s.tokens.total()),
                        s.images.len()
                    )
                };
                ui.text(
                    r2,
                    Label::new(&right_meta, f.tab, 11.0, p.muted).align(Align::End),
                    Style::new(),
                );

                // Line 3: Latest message preview ONLY for active or selected rows
                if has_preview {
                    let preview = if s.last_message.is_empty() {
                        "(no messages yet)".to_string()
                    } else {
                        format!("{}: {}", s.last_role, truncate_clean(&s.last_message, 120))
                    };
                    ui.text(
                        content,
                        Label::new(&preview, f.sans, 11.5, p.body),
                        Style::new()
                            .w(Len::Fill(1.0))
                            .h(Len::Px(16.0))
                            .pad(22.0, 0.0, 0.0, 0.0),
                    );
                }

                // Crisp 1px bottom hairline separator
                ui.column(
                    card,
                    Style::new()
                        .w(Len::Fill(1.0))
                        .h(Len::Px(1.0))
                        .fill(p.line),
                );

                cards_out.push((card, s.id.clone()));
            }
        };

        build_col(ui, ids.list_google, &google_sessions, &mut ids.session_cards);
        build_col(ui, ids.list_anthropic, &anthropic_sessions, &mut ids.session_cards);
        set_list_scroll(ui, ids.list_google, prev_g);
        set_list_scroll(ui, ids.list_anthropic, prev_a);
    }

    pub fn refresh_inspector(&mut self, ui: &mut Ui, ids: &mut Ids) {
        let p = self.palette;
        let f = fonts();
        let now = Utc::now();

        let session_switched = self.ensure_history_loaded_or_queued();

        let actual_feed_w = ui.nodes[ids.insp_messages_list].rect.w;
        let feed_list_w = if actual_feed_w > 60.0 {
            actual_feed_w
        } else {
            let aux_w = if self.show_aux_pane { 277.0 } else { 0.0 };
            let win_w = if ui.size.0 > 400.0 { ui.size.0 } else { 1420.0 };
            (win_w - 265.0 - aux_w).max(320.0)
        };
        self.last_feed_w = feed_list_w;
        let feed_inner_w = (feed_list_w - 40.0).max(200.0);

        ui.clear(ids.insp_messages_list);
        ids.btn_hist_older = None;
        ids.btn_hist_oldest = None;
        ids.btn_hist_newer = None;
        ids.btn_hist_latest = None;
        ids.btn_hist_toggle_tools = None;
        ids.message_link_buttons.clear();
        ids.message_copy_buttons.clear();
        ids.feed_thumb_canvases.clear();
        ids.image_preview_buttons.clear();

        let sel_opt = self.selected_session().cloned();
        if let Some(sel) = sel_opt {
            let (prov_accent, _, _) = provider_colors(sel.provider, &p);
            let (st_ink, st_bg) = status_colors(&sel.status, &p);

            self.insp_provider_state.set(Some(sel.provider));
            ui.mark_dirty(ids.insp_brand_icon);
            ui.mark_dirty(ids.insp_target_icon);

            ui.set_text(ids.insp_model, &sel.model);
            let repo_branch = match &sel.branch {
                Some(br) if !br.is_empty() => format!("{} ({br})", sel.repo),
                _ => sel.repo.clone(),
            };
            ui.set_text(ids.insp_repo_badge, &repo_branch);
            ui.set_text(ids.insp_status_badge, &sel.status.badge());
            ui.set_color(ids.insp_status_badge, st_ink);
            ui.set_fill(ids.insp_status_badge, Some(st_bg));
            crate::pr_badge::show_header(ui, &ids.pr_header, self.pr_badges.for_session(&sel), &p);

            let turn_str = sel
                .last_turn_secs
                .map(format_duration)
                .unwrap_or_else(|| "-".to_string());
            let meta_line = format!(
                "{}  ·  id:{}  ·  turns:{}  ·  last:{}  ·  active:{}",
                truncate_clean(&sel.title, 64),
                sel.short_id(),
                sel.turn_count,
                turn_str,
                format_duration(sel.active_secs),
            );
            ui.set_text(ids.insp_meta, &meta_line);

            ui.set_text(
                ids.insp_target_label,
                &format!(
                    "Replying to: {} · {} ({})",
                    sel.repo,
                    truncate_clean(&sel.model, 32),
                    sel.short_id()
                ),
            );
            ui.set_color(ids.insp_target_label, p.ink);

            let (handoff_label, handoff_accent) = match sel.provider.other() {
                Provider::Google => ("Handoff → Gemini · Ctrl+H", p.google),
                Provider::Anthropic => ("Handoff → Claude · Ctrl+H", p.anthropic),
            };
            ui.set_text(ids.btn_handoff, handoff_label);
            ui.set_color(ids.btn_handoff, handoff_accent);
            ui.set_border(ids.btn_handoff, Some((1.0, handoff_accent.alpha(135))));

            // Determine whether we have an active paged history window for this session
            let hist_for_sel = self
                .active_history
                .as_ref()
                .filter(|h| h.session_id == sel.id);

            // Top history navigation & memory-window bar (whenever backed by a transcript file)
            if let Some(hist) = hist_for_sel {
                let top_bar = ui.row(
                    ids.insp_messages_list,
                    Style::new()
                        .w(Len::Fill(1.0))
                        .h(Len::Px(36.0))
                        .pad(10.0, 6.0, 10.0, 6.0)
                        .gap(6.0)
                        .cross(Align::Center)
                        .radius(2.0)
                        .fill(p.surface)
                        .border(1.0, p.line),
                );
                if hist.has_older && !hist.loading {
                    let b_older = ui.button(
                        top_bar,
                        btn(
                            &format!("↑ Load older ({HISTORY_PAGE_SIZE})"),
                            f.sans_med,
                            11.0,
                            p.ink,
                            p.surface_hover,
                        ),
                        Style::new()
                            .h(Len::Px(24.0))
                            .pad(9.0, 0.0, 9.0, 0.0)
                            .radius(2.0)
                            .fill(p.surface_alt)
                            .border(1.0, p.line),
                    );
                    let b_oldest = ui.button(
                        top_bar,
                        btn("⤒ Start", f.sans_med, 11.0, p.body, p.surface_hover),
                        Style::new()
                            .h(Len::Px(24.0))
                            .pad(8.0, 0.0, 8.0, 0.0)
                            .radius(2.0)
                            .fill(p.bg)
                            .border(1.0, p.line),
                    );
                    ids.btn_hist_older = Some(b_older);
                    ids.btn_hist_oldest = Some(b_oldest);
                }

                let status_str = if hist.loading {
                    "Loading history chunk from disk…".to_string()
                } else if let Some(err) = &hist.error {
                    format!("History read error: {}", truncate_clean(err, 64))
                } else if hist.has_older {
                    format!(
                        "{} msgs in window · {} earlier on disk",
                        hist.messages.len(),
                        fmt_bytes(hist.start_offset)
                    )
                } else {
                    format!("Beginning of session · {} msgs", hist.messages.len())
                };
                ui.text(
                    top_bar,
                    Label::new(&status_str, f.tab, 10.5, p.muted).ellipsis(Ellipsis::End),
                    Style::new().w(Len::Fill(1.0)),
                );

                let tools_label = if self.show_history_tools {
                    "Tools: On"
                } else {
                    "Tools: Hidden"
                };
                let b_tools = ui.button(
                    top_bar,
                    btn(
                        tools_label,
                        f.tab_med,
                        10.5,
                        if self.show_history_tools { p.body } else { p.amber },
                        p.surface_hover,
                    ),
                    Style::new()
                        .h(Len::Px(24.0))
                        .pad(8.0, 0.0, 8.0, 0.0)
                        .radius(2.0)
                        .fill(if self.show_history_tools { p.bg } else { p.amber_bg })
                        .border(1.0, p.line),
                );
                ids.btn_hist_toggle_tools = Some(b_tools);
            }

            // Build unified slice of messages to render (either paged disk window or quick recent fallback)
            let use_paged = hist_for_sel.is_some_and(|h| !h.messages.is_empty() || !h.loading);
            let prov = sel.provider;
            let model_short = truncate_clean(&sel.model, 36);
            let mut needed_thumbs: Vec<PathBuf> = Vec::new();
            let thumbs_ref = Rc::clone(&self.thumbs_shared);

            let rendered_count = if use_paged {
                let msgs = &self.active_history.as_ref().unwrap().messages;
                for msg in msgs {
                    render_inspector_message(
                        ui,
                        ids,
                        &p,
                        &f,
                        now,
                        prov,
                        prov_accent,
                        &model_short,
                        &msg.role,
                        &msg.text,
                        msg.timestamp,
                        msg.tool_name.as_deref(),
                        feed_inner_w,
                        &thumbs_ref,
                        &mut needed_thumbs,
                    );
                }
                msgs.len()
            } else {
                let start = sel.recent_messages.len().saturating_sub(18);
                let mut count = 0usize;
                for msg in &sel.recent_messages[start..] {
                    if !self.show_history_tools && msg.role == "tool" {
                        continue;
                    }
                    render_inspector_message(
                        ui,
                        ids,
                        &p,
                        &f,
                        now,
                        prov,
                        prov_accent,
                        &model_short,
                        &msg.role,
                        &msg.text,
                        msg.timestamp,
                        msg.tool_name.as_deref(),
                        feed_inner_w,
                        &thumbs_ref,
                        &mut needed_thumbs,
                    );
                    count += 1;
                }
                count
            };
            for path in needed_thumbs {
                self.request_thumbnail(&path);
            }

            if rendered_count == 0 && self.shown_run().is_none() {
                ui.text(
                    ids.insp_messages_list,
                    Label::new("Transcript has no captured messages yet.", f.sans, 12.5, p.muted),
                    Style::new()
                        .w(Len::Fill(1.0))
                        .h(Len::Px(32.0))
                        .pad(4.0, 8.0, 4.0, 8.0),
                );
            }

            // Bottom history bar (ONLY when paged back in history and newer messages live on disk)
            if let Some(hist) = self.active_history.as_ref().filter(|h| h.session_id == sel.id) {
                if hist.has_newer && !hist.loading {
                    let bot_bar = ui.row(
                        ids.insp_messages_list,
                        Style::new()
                            .w(Len::Fill(1.0))
                            .h(Len::Px(36.0))
                            .pad(10.0, 6.0, 10.0, 6.0)
                            .gap(6.0)
                            .cross(Align::Center)
                            .radius(2.0)
                            .fill(p.surface)
                            .border(1.0, p.line),
                    );
                    let b_newer = ui.button(
                        bot_bar,
                        btn(
                            &format!("↓ Load newer ({HISTORY_PAGE_SIZE})"),
                            f.sans_med,
                            11.0,
                            p.ink,
                            p.surface_hover,
                        ),
                        Style::new()
                            .h(Len::Px(24.0))
                            .pad(9.0, 0.0, 9.0, 0.0)
                            .radius(2.0)
                            .fill(p.surface_alt)
                            .border(1.0, p.line),
                    );
                    let b_latest = ui.button(
                        bot_bar,
                        btn("⤓ Latest", f.sans_med, 11.0, p.accent, p.surface_hover),
                        Style::new()
                            .h(Len::Px(24.0))
                            .pad(8.0, 0.0, 8.0, 0.0)
                            .radius(2.0)
                            .fill(p.ember_soft)
                            .border(1.0, p.accent.alpha(135)),
                    );
                    let remaining_newer = hist.file_len.saturating_sub(hist.end_offset);
                    ui.text(
                        bot_bar,
                        Label::new(
                            &format!("{} newer on disk", fmt_bytes(remaining_newer)),
                            f.tab,
                            10.5,
                            p.muted,
                        )
                        .align(Align::End),
                        Style::new().w(Len::Fill(1.0)),
                    );
                    ids.btn_hist_newer = Some(b_newer);
                    ids.btn_hist_latest = Some(b_latest);
                }
            }

            if session_switched {
                set_list_scroll(ui, ids.insp_messages_list, 1e9_f32);
            }
        } else {
            self.insp_provider_state.set(None);
            ui.mark_dirty(ids.insp_brand_icon);
            ui.mark_dirty(ids.insp_target_icon);

            let (target_repo, _) = self.active_repo_for_new_session();
            ui.set_text(
                ids.insp_target_label,
                &format!("Starting new session in {target_repo}"),
            );
            ui.set_color(ids.insp_target_label, p.muted);
            ui.set_text(ids.insp_model, "No session selected");
            ui.set_text(ids.insp_repo_badge, &target_repo);
            ui.set_text(ids.insp_status_badge, "IDLE");
            ui.set_color(ids.insp_status_badge, p.muted);
            ui.set_fill(ids.insp_status_badge, Some(p.idle_bg));
            crate::pr_badge::show_header(ui, &ids.pr_header, None, &p);
            ui.set_text(
                ids.insp_meta,
                "Pick a thread on the left, open Fleet (Ctrl+2), or start a new session below.",
            );
            ui.set_text(ids.btn_handoff, "Handoff → Other · Ctrl+H");
            ui.set_border(ids.btn_handoff, Some((1.0, p.line)));
            ui.set_color(ids.btn_handoff, p.muted);
            if self.shown_run().is_none() {
                ui.text(
                    ids.insp_messages_list,
                    Label::new("No messages to display.", f.sans, 12.5, p.muted),
                    Style::new().pad(4.0, 8.0, 4.0, 8.0),
                );
            }
        }

        // Keep persistent live ember strip, queue tray (scoped to selected session!), permission bar & perm chip synced
        self.refresh_live_strip(ui, ids);
        self.refresh_queue_tray(ui, ids);
        self.refresh_permission_bar(ui, ids);
        self.refresh_question_panel(ui, ids);
        self.sync_perm_mode_button(ui, ids);
    }

    pub fn refresh_aux_pane(&mut self, ui: &mut Ui, ids: &mut Ids) {
        let p = self.palette;
        let f = fonts();
        let now = Utc::now();

        ui.clear(ids.aux_artifacts_grid);
        ui.clear(ids.aux_coord_body);
        ids.aux_thumb_canvases.clear();

        let sel_cloned = self.selected_session().cloned();
        let focus_repo = sel_cloned
            .as_ref()
            .map(|s| s.repo.clone())
            .or_else(|| self.selected_repo.clone());

        // 1. Session Telemetry + 2. Token Breakdown
        if let Some(sel) = &sel_cloned {
            let (st_ink, st_bg) = status_colors(&sel.status, &p);
            ui.set_text(ids.aux_status_badge, &sel.status.badge());
            ui.set_color(ids.aux_status_badge, st_ink);
            ui.set_fill(ids.aux_status_badge, Some(st_bg));

            match (sel.pinned, sel.lifecycle(now)) {
                (true, _) => {
                    ui.set_visible(ids.aux_lifecycle_badge, true);
                    ui.set_text(ids.aux_lifecycle_badge, "PINNED");
                    ui.set_color(ids.aux_lifecycle_badge, p.accent);
                    ui.set_fill(ids.aux_lifecycle_badge, Some(p.ember_soft));
                }
                (false, SessionLifecycle::Archived) => {
                    ui.set_visible(ids.aux_lifecycle_badge, true);
                    ui.set_text(ids.aux_lifecycle_badge, "ARCHIVED");
                    ui.set_color(ids.aux_lifecycle_badge, p.muted);
                    ui.set_fill(ids.aux_lifecycle_badge, Some(p.idle_bg));
                }
                (false, SessionLifecycle::Stale) => {
                    ui.set_visible(ids.aux_lifecycle_badge, true);
                    ui.set_text(ids.aux_lifecycle_badge, "STALE");
                    ui.set_color(ids.aux_lifecycle_badge, p.amber);
                    ui.set_fill(ids.aux_lifecycle_badge, Some(p.amber_bg));
                }
                _ => {
                    ui.set_visible(ids.aux_lifecycle_badge, false);
                }
            }

            let turn_str = sel
                .last_turn_secs
                .map(format_duration)
                .unwrap_or_else(|| "-".to_string());
            ui.set_text(ids.aux_turn_val, &turn_str);
            ui.set_text(ids.aux_active_val, &format_duration(sel.active_secs));
            ui.set_text(ids.aux_turns_val, &sel.turn_count.to_string());
            ui.set_text(ids.aux_updated_val, &format_ago(sel.updated_at, now));
            ui.set_text(ids.aux_id_val, &format!("id: {}", sel.id));

            if sel.pinned {
                ui.set_text(ids.btn_pin_session, "Pinned");
                ui.set_color(ids.btn_pin_session, p.accent);
                ui.set_fill(ids.btn_pin_session, Some(p.ember_soft));
                ui.set_border(ids.btn_pin_session, Some((1.0, p.accent.alpha(145))));
            } else {
                ui.set_text(ids.btn_pin_session, "Pin");
                ui.set_color(ids.btn_pin_session, p.body);
                ui.set_fill(ids.btn_pin_session, Some(p.bg));
                ui.set_border(ids.btn_pin_session, Some((1.0, p.line)));
            }
            if sel.archived {
                ui.set_text(ids.btn_archive_session, "Unarchive");
                ui.set_color(ids.btn_archive_session, p.amber);
                ui.set_fill(ids.btn_archive_session, Some(p.amber_bg));
                ui.set_border(ids.btn_archive_session, Some((1.0, p.amber.alpha(140))));
            } else {
                ui.set_text(ids.btn_archive_session, "Archive");
                ui.set_color(ids.btn_archive_session, p.muted);
                ui.set_fill(ids.btn_archive_session, Some(p.bg));
                ui.set_border(ids.btn_archive_session, Some((1.0, p.line)));
            }
            if self.notes_loaded_session_id.as_deref() != Some(sel.id.as_str()) {
                ui.set_field_text(ids.aux_notes_field, &sel.notes);
                self.notes_loaded_session_id = Some(sel.id.clone());
            }

            *self.aux_token_state.borrow_mut() = sel.tokens;
            ui.mark_dirty(ids.aux_token_bar);

            ui.set_text(
                ids.aux_tokens_total,
                &format!("{} tok", format_tokens(sel.tokens.total())),
            );
            ui.set_text(ids.aux_tok_in, &format!("In {}", format_tokens(sel.tokens.input)));
            ui.set_text(ids.aux_tok_out, &format!("Out {}", format_tokens(sel.tokens.output)));
            ui.set_text(
                ids.aux_tok_think,
                &format!("Think {}", format_tokens(sel.tokens.thinking)),
            );
            ui.set_text(
                ids.aux_tok_cache,
                &format!(
                    "Cache {}",
                    format_tokens(sel.tokens.cache_read + sel.tokens.cache_creation)
                ),
            );
        } else {
            ui.set_visible(ids.aux_lifecycle_badge, false);
            ui.set_text(ids.aux_status_badge, "IDLE");
            ui.set_color(ids.aux_status_badge, p.muted);
            ui.set_fill(ids.aux_status_badge, Some(p.idle_bg));
            ui.set_text(ids.aux_turn_val, "-");
            ui.set_text(ids.aux_active_val, "-");
            ui.set_text(ids.aux_turns_val, "0");
            ui.set_text(ids.aux_updated_val, "-");
            ui.set_text(ids.aux_id_val, "id: -");
            ui.set_text(ids.btn_pin_session, "Pin");
            ui.set_text(ids.btn_archive_session, "Archive");
            if self.notes_loaded_session_id.is_some() {
                ui.set_field_text(ids.aux_notes_field, "");
                self.notes_loaded_session_id = None;
            }

            *self.aux_token_state.borrow_mut() = TokenUsage::default();
            ui.mark_dirty(ids.aux_token_bar);
            ui.set_text(ids.aux_tokens_total, "0 tok");
            ui.set_text(ids.aux_tok_in, "In 0");
            ui.set_text(ids.aux_tok_out, "Out 0");
            ui.set_text(ids.aux_tok_think, "Think 0");
            ui.set_text(ids.aux_tok_cache, "Cache 0");
        }

        // 3. Session & Repo Artifacts (Nano Banana — up to 4 real existing inline thumbnails)
        let mut artifact_paths: Vec<(PathBuf, String)> = Vec::new();
        if let Some(sel) = &sel_cloned {
            for img_path in &sel.images {
                if artifact_paths.len() >= 4 {
                    break;
                }
                if !crate::format::is_safe_local_path(img_path) || !img_path.is_file() {
                    continue;
                }
                let name = img_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("image.png")
                    .to_string();
                if !artifact_paths.iter().any(|(existing, _)| existing == img_path) {
                    artifact_paths.push((img_path.clone(), name));
                }
            }
        }
        if artifact_paths.len() < 4 {
            let repo_gallery: Vec<GalleryImage> = self
                .snapshot
                .gallery
                .iter()
                .filter(|g| {
                    focus_repo
                        .as_deref()
                        .is_none_or(|r| g.repo.eq_ignore_ascii_case(r))
                })
                .cloned()
                .collect();
            for g in deduplicate_gallery(repo_gallery) {
                if artifact_paths.len() >= 4 {
                    break;
                }
                if !artifact_paths.iter().any(|(existing, _)| existing == &g.path) {
                    artifact_paths.push((g.path, g.name));
                }
            }
        }

        ui.set_text(ids.aux_artifacts_count, &artifact_paths.len().to_string());
        if artifact_paths.is_empty() {
            ui.text(
                ids.aux_artifacts_grid,
                Label::new("No images for this session/repo yet.", f.sans, 11.5, p.muted),
                Style::new(),
            );
        } else {
            let all_aux_paths: Vec<PathBuf> =
                artifact_paths.iter().map(|(p, _)| p.clone()).collect();
            for (path, _) in &artifact_paths {
                self.request_thumbnail(path);
            }
            for (chunk_idx, chunk) in artifact_paths.chunks(2).enumerate() {
                let row = ui.row(
                    ids.aux_artifacts_grid,
                    Style::new().w(Len::Fill(1.0)).gap(6.0),
                );
                for (sub_idx, (path, name)) in chunk.iter().enumerate() {
                    let img_idx = chunk_idx * 2 + sub_idx;
                    let thumbs_ref = Rc::clone(&self.thumbs_shared);
                    let path_key = path.clone();
                    let tile = ui.column(
                        row,
                        Style::new()
                            .w(Len::Fill(1.0))
                            .gap(3.0)
                            .clickable(),
                    );
                    ids.image_preview_buttons
                        .push((tile, all_aux_paths.clone(), img_idx));
                    let canvas = ui.custom(
                        tile,
                        Rc::new(move |c: &mut dyn Canvas, r: Rect| {
                            c.fill_round_rect(r, 2.0, p.bg);
                            let entry = thumbs_ref.borrow().get(&path_key).cloned();
                            match entry {
                                Some(Some(img)) => {
                                    let pad = 4.0;
                                    let avail_w = (r.w - pad * 2.0).max(1.0);
                                    let avail_h = (r.h - pad * 2.0).max(1.0);
                                    let s = (avail_w / img.width.max(1) as f32)
                                        .min(avail_h / img.height.max(1) as f32);
                                    let (w, h) = (img.width as f32 * s, img.height as f32 * s);
                                    let dest = Rect::new(
                                        r.x + (r.w - w) / 2.0,
                                        r.y + (r.h - h) / 2.0,
                                        w,
                                        h,
                                    );
                                    c.draw_image(&img, dest);
                                }
                                Some(None) => {
                                    let run = text::shape(f.sans, 10.0, "No preview");
                                    c.draw_text(
                                        &run,
                                        r.x + (r.w - run.width) / 2.0,
                                        r.y + r.h / 2.0 + 3.0,
                                        p.muted,
                                    );
                                }
                                None => {
                                    let run = text::shape(f.sans, 10.0, "Loading…");
                                    c.draw_text(
                                        &run,
                                        r.x + (r.w - run.width) / 2.0,
                                        r.y + r.h / 2.0 + 3.0,
                                        p.muted.alpha(165),
                                    );
                                }
                            }
                            c.stroke_round_rect(r, 2.0, p.line, 1.0);
                        }),
                        Style::new().w(Len::Fill(1.0)).h(Len::Px(74.0)),
                    );
                    ui.set_name(canvas, &format!("Aux artifact {name}"));
                    ids.aux_thumb_canvases.push((canvas, path.clone()));
                    ui.text(
                        tile,
                        Label::new(&truncate_clean(name, 18), f.tab, 10.0, p.muted),
                        Style::new().w(Len::Fill(1.0)),
                    );
                }
                if chunk.len() == 1 {
                    ui.column(row, Style::new().w(Len::Fill(1.0)));
                }
            }
        }

        // 4. Repo Coordination Card (Area Claims + Overlap Alert + Global Build Lock)
        if let Some(lock) = &self.snapshot.build_lock {
            ui.set_text(ids.aux_lock_badge, "LOCKED");
            ui.set_color(ids.aux_lock_badge, p.red);
            ui.set_fill(ids.aux_lock_badge, Some(p.red_bg));
            ui.text(
                ids.aux_coord_body,
                Label::new(
                    &format!(
                        "Lock: {} ({})",
                        lock.repo,
                        truncate_clean(&lock.command, 20)
                    ),
                    f.tab_med,
                    11.0,
                    p.red,
                ),
                Style::new()
                    .w(Len::Fill(1.0))
                    .pad(7.0, 4.0, 7.0, 4.0)
                    .radius(2.0)
                    .fill(p.red_bg),
            );
        } else {
            ui.set_text(ids.aux_lock_badge, "FREE");
            ui.set_color(ids.aux_lock_badge, p.green);
            ui.set_fill(ids.aux_lock_badge, Some(p.green_bg));
            ui.text(
                ids.aux_coord_body,
                Label::new("Build lock: FREE", f.tab, 11.0, p.green),
                Style::new().w(Len::Fill(1.0)),
            );
        }

        let repo_overlaps: Vec<_> = self
            .snapshot
            .overlaps
            .iter()
            .filter(|o| {
                focus_repo
                    .as_deref()
                    .is_none_or(|r| o.repo.eq_ignore_ascii_case(r))
            })
            .collect();
        if !repo_overlaps.is_empty() {
            ui.text(
                ids.aux_coord_body,
                Label::new(
                    &format!(
                        "⚠ {} claim overlap{} in this repo!",
                        repo_overlaps.len(),
                        if repo_overlaps.len() == 1 { "" } else { "s" }
                    ),
                    f.sans_semi,
                    11.0,
                    p.red,
                ),
                Style::new()
                    .w(Len::Fill(1.0))
                    .pad(7.0, 4.0, 7.0, 4.0)
                    .radius(2.0)
                    .fill(p.red_bg)
                    .border(1.0, p.red.alpha(140)),
            );
        }

        let repo_claims: Vec<_> = self
            .snapshot
            .claims
            .iter()
            .filter(|c| {
                focus_repo
                    .as_deref()
                    .is_none_or(|r| c.repo.eq_ignore_ascii_case(r))
            })
            .collect();
        if repo_claims.is_empty() {
            let msg = match &focus_repo {
                Some(r) => format!("No active area claims in {r}."),
                None => "No active area claims.".to_string(),
            };
            ui.text(
                ids.aux_coord_body,
                Label::new(&msg, f.sans, 11.5, p.muted),
                Style::new().w(Len::Fill(1.0)),
            );
        } else {
            for c in repo_claims.iter().take(4) {
                let (prov_ink, prov_bg, _) = provider_colors(c.provider, &p);
                let crow = ui.row(
                    ids.aux_coord_body,
                    Style::new()
                        .w(Len::Fill(1.0))
                        .pad(6.0, 4.0, 6.0, 4.0)
                        .gap(6.0)
                        .cross(Align::Center)
                        .radius(2.0)
                        .fill(p.surface),
                );
                ui.text(
                    crow,
                    Label::new(c.provider.short(), f.sans_semi, 9.5, prov_ink),
                    Style::new()
                        .pad(4.0, 1.5, 4.0, 1.5)
                        .radius(2.0)
                        .fill(prov_bg),
                );
                ui.text(
                    crow,
                    Label::new(&c.area, f.tab, 11.0, p.body).ellipsis(Ellipsis::Middle),
                    Style::new().w(Len::Fill(1.0)),
                );
            }
        }
    }

    pub fn refresh_claims_view(&self, ui: &mut Ui, ids: &mut Ids) {
        let p = &self.palette;
        let f = fonts();
        let now = Utc::now();

        if self.snapshot.overlaps.is_empty() {
            ui.set_visible(ids.claims_overlap_banner, false);
        } else {
            ui.set_visible(ids.claims_overlap_banner, true);
            let lines: Vec<String> = self
                .snapshot
                .overlaps
                .iter()
                .map(|o| {
                    format!(
                        "• [{}] {} ({} {}) overlaps {} ({} {})",
                        o.repo,
                        o.area_a,
                        o.provider_a.short(),
                        o.claim_a,
                        o.area_b,
                        o.provider_b.short(),
                        o.claim_b
                    )
                })
                .collect();
            ui.set_text(ids.claims_overlap_text, &lines.join("\n"));
        }

        ui.clear(ids.claims_list);
        ids.claim_release_buttons.clear();

        let filtered_claims: Vec<_> = self
            .snapshot
            .claims
            .iter()
            .filter(|c| {
                self.selected_repo
                    .as_deref()
                    .is_none_or(|r| c.repo.eq_ignore_ascii_case(r))
            })
            .collect();

        ui.set_text(
            ids.claims_count,
            &format!("{} active", filtered_claims.len()),
        );

        if filtered_claims.is_empty() {
            ui.text(
                ids.claims_list,
                Label::new("No active area claims.", f.sans, 12.5, p.muted),
                Style::new().pad(8.0, 10.0, 8.0, 10.0),
            );
        } else {
            for c in filtered_claims {
                let is_overlapping = self
                    .snapshot
                    .overlaps
                    .iter()
                    .any(|o| o.claim_a == c.id || o.claim_b == c.id);
                let (prov_ink, prov_bg, _) = provider_colors(c.provider, p);
                let row = ui.row(
                    ids.claims_list,
                    Style::new()
                        .w(Len::Fill(1.0))
                        .h(Len::Px(36.0))
                        .pad(6.0, 0.0, 6.0, 0.0)
                        .gap(10.0)
                        .radius(2.0)
                        .cross(Align::Center)
                        .fill(if is_overlapping { p.red_bg } else { p.bg })
                        .border(1.0, if is_overlapping { p.red } else { p.line }),
                );
                ui.text(row, Label::new(&c.id, f.tab, 11.5, p.muted), Style::new().w(Len::Px(96.0)));
                ui.text(row, Label::new(&c.repo, f.sans_semi, 12.5, p.ink), Style::new().w(Len::Px(120.0)));
                ui.text(
                    row,
                    Label::new(&c.area, f.sans_med, 12.5, p.ink).ellipsis(Ellipsis::Middle),
                    Style::new().w(Len::Fill(1.2)),
                );
                let prov_wrap = ui.row(row, Style::new().w(Len::Px(92.0)).cross(Align::Center));
                ui.text(
                    prov_wrap,
                    Label::new(c.provider.short(), f.sans_semi, 10.5, prov_ink),
                    Style::new()
                        .pad(6.0, 2.0, 6.0, 2.0)
                        .radius(2.0)
                        .fill(prov_bg),
                );
                ui.text(
                    row,
                    Label::new(&c.purpose, f.sans, 12.0, p.body),
                    Style::new().w(Len::Fill(1.4)),
                );
                ui.text(
                    row,
                    Label::new(&format_ago(Some(c.created_at), now), f.tab, 11.5, p.muted)
                        .align(Align::End),
                    Style::new().w(Len::Px(72.0)),
                );
                let rel = ui.button(
                    row,
                    btn("Release", f.sans_med, 11.5, p.red, p.surface_hover),
                    Style::new()
                        .w(Len::Px(76.0))
                        .h(Len::Px(26.0))
                        .radius(2.0)
                        .fill(p.surface_alt)
                        .border(1.0, p.red.alpha(110)),
                );
                ids.claim_release_buttons.push((rel, c.id.clone()));
            }
        }

        let anvil_line = self.anvil_status.as_ref().map(|st| {
            format!(
                "Anvil: {}/{} cores · {:.1}/{:.1} GB · {} running · {} queued",
                st.summary.in_use.cores,
                st.summary.budget.cores,
                st.summary.in_use.ram_mb as f64 / 1024.0,
                st.summary.budget.ram_mb as f64 / 1024.0,
                st.summary.in_use.running,
                st.summary.queued,
            )
        });
        if let Some(lock) = &self.snapshot.build_lock {
            ui.set_text(ids.lock_status_badge, "LOCKED");
            ui.set_color(ids.lock_status_badge, p.red);
            ui.set_fill(ids.lock_status_badge, Some(p.red_bg));
            let prov = lock.provider.map(|pr| pr.short()).unwrap_or("MACHINE");
            let age = format_ago(Some(lock.acquired_at), now);
            let extra = anvil_line
                .as_deref()
                .map(|a| format!("  ·  {a}"))
                .unwrap_or_default();
            ui.set_text(
                ids.lock_detail_text,
                &format!(
                    "Holder: {} ({})  ·  Repo: {}  ·  Command: {}  ·  Acquired {}{extra}",
                    lock.holder, prov, lock.repo, lock.command, age
                ),
            );
            ui.set_color(ids.lock_detail_text, p.ink);
        } else {
            ui.set_text(ids.lock_status_badge, "FREE");
            ui.set_color(ids.lock_status_badge, p.green);
            ui.set_fill(ids.lock_status_badge, Some(p.green_bg));
            let detail = match anvil_line {
                Some(a) => format!("Machine build lock FREE  ·  {a}"),
                None => "No build lock held — safe to run cargo / maven / builds (prefer `hearth run`).".to_string(),
            };
            ui.set_text(ids.lock_detail_text, &detail);
            ui.set_color(ids.lock_detail_text, p.body);
        }
    }

    pub fn refresh_gallery_view(&mut self, ui: &mut Ui, ids: &mut Ids) {
        let p = self.palette;
        let f = fonts();
        let now = Utc::now();

        ui.clear(ids.gallery_list);
        ids.gallery_open_buttons.clear();
        ids.gallery_thumb_canvases.clear();
        ids.image_preview_buttons.clear();

        let filtered: Vec<GalleryImage> = self
            .snapshot
            .gallery
            .iter()
            .filter(|g| {
                let repo_ok = self
                    .selected_repo
                    .as_deref()
                    .is_none_or(|r| g.repo.eq_ignore_ascii_case(r));
                let prov_ok = match self.provider_filter {
                    ProviderFilter::Both => true,
                    ProviderFilter::Google => g.provider == Provider::Google,
                    ProviderFilter::Anthropic => g.provider == Provider::Anthropic,
                };
                repo_ok && prov_ok
            })
            .cloned()
            .collect();
        let items: Vec<GalleryImage> = deduplicate_gallery(filtered)
            .into_iter()
            .take(MAX_GALLERY_ITEMS)
            .collect();

        ui.set_text(
            ids.gallery_count,
            &format!("{} image{}", items.len(), if items.len() == 1 { "" } else { "s" }),
        );

        if items.is_empty() {
            ui.text(
                ids.gallery_list,
                Label::new(
                    "No generated PNGs found for this filter. Nano Banana outputs appear here automatically.",
                    f.sans,
                    13.0,
                    p.muted,
                ),
                Style::new().pad(6.0, 12.0, 6.0, 12.0),
            );
            return;
        }

        let all_gallery_paths: Vec<PathBuf> = items.iter().map(|g| g.path.clone()).collect();
        for g in &items {
            self.request_thumbnail(&g.path);
        }

        for (chunk_idx, chunk) in items.chunks(3).enumerate() {
            let row = ui.row(
                ids.gallery_list,
                Style::new().w(Len::Fill(1.0)).h(Len::Px(272.0)).gap(12.0),
            );
            for (sub_idx, g) in chunk.iter().enumerate() {
                let img_idx = chunk_idx * 3 + sub_idx;
                let (prov_ink, prov_bg, _) = provider_colors(g.provider, &p);
                let thumbs_ref = Rc::clone(&self.thumbs_shared);
                let path_key = g.path.clone();
                let card = ui.column(
                    row,
                    Style::new()
                        .w(Len::Fill(1.0))
                        .h(Len::Px(272.0))
                        .pad(10.0, 10.0, 10.0, 10.0)
                        .gap(6.0)
                        .radius(2.0)
                        .fill(p.surface)
                        .border(1.0, p.line),
                );
                let fname = g.name.clone();
                let preview_wrap = ui.column(
                    card,
                    Style::new().w(Len::Fill(1.0)).clickable(),
                );
                ids.image_preview_buttons
                    .push((preview_wrap, all_gallery_paths.clone(), img_idx));
                let preview = ui.custom(
                    preview_wrap,
                    Rc::new(move |c: &mut dyn Canvas, r: Rect| {
                        c.fill_round_rect(r, 2.0, p.bg);
                        let entry = thumbs_ref.borrow().get(&path_key).cloned();
                        match entry {
                            Some(Some(img)) => {
                                let pad = 6.0;
                                let avail_w = (r.w - pad * 2.0).max(1.0);
                                let avail_h = (r.h - pad * 2.0).max(1.0);
                                let s = (avail_w / img.width.max(1) as f32)
                                    .min(avail_h / img.height.max(1) as f32);
                                let (w, h) = (img.width as f32 * s, img.height as f32 * s);
                                let dest = Rect::new(
                                    r.x + (r.w - w) / 2.0,
                                    r.y + (r.h - h) / 2.0,
                                    w,
                                    h,
                                );
                                c.draw_image(&img, dest);
                            }
                            Some(None) => {
                                let run = text::shape(f.sans, 11.5, "Preview unavailable");
                                c.draw_text(
                                    &run,
                                    r.x + (r.w - run.width) / 2.0,
                                    r.y + r.h / 2.0 + 4.0,
                                    p.muted,
                                );
                            }
                            None => {
                                let run = text::shape(f.sans, 11.5, "Loading…");
                                c.draw_text(
                                    &run,
                                    r.x + (r.w - run.width) / 2.0,
                                    r.y + r.h / 2.0 + 4.0,
                                    p.muted.alpha(165),
                                );
                            }
                        }
                        c.stroke_round_rect(r, 2.0, p.line.alpha(140), 1.0);
                    }),
                    Style::new().w(Len::Fill(1.0)).h(Len::Px(150.0)),
                );
                ui.set_name(preview, &format!("Image preview {fname}"));
                ids.gallery_thumb_canvases.push((preview, g.path.clone()));

                let meta = ui.row(card, Style::new().w(Len::Fill(1.0)).cross(Align::Center).gap(6.0));
                ui.text(
                    meta,
                    Label::new(&g.name, f.sans_semi, 12.5, p.ink),
                    Style::new().w(Len::Fill(1.0)),
                );
                let prov_pill = ui.row(
                    meta,
                    Style::new()
                        .pad(5.0, 2.0, 5.0, 2.0)
                        .gap(4.0)
                        .cross(Align::Center)
                        .radius(2.0)
                        .fill(prov_bg),
                );
                let prov = g.provider;
                ui.custom(
                    prov_pill,
                    Rc::new(move |c: &mut dyn Canvas, r: Rect| match prov {
                        Provider::Google => draw_gemini_spark(c, r),
                        Provider::Anthropic => draw_claude_burst(c, r),
                    }),
                    Style::new().size(12.0, 12.0),
                );
                ui.text(
                    prov_pill,
                    Label::new(g.provider.short(), f.sans_semi, 10.0, prov_ink),
                    Style::new(),
                );
                ui.text(
                    card,
                    Label::new(
                        &format!("{}  ·  {}", g.repo, format_ago(g.modified_at, now)),
                        f.tab,
                        11.0,
                        p.muted,
                    ),
                    Style::new().w(Len::Fill(1.0)),
                );
                let caption = if g.prompt.trim().is_empty() {
                    g.path.to_string_lossy().to_string()
                } else {
                    truncate_clean(&g.prompt, 92)
                };
                ui.text(
                    card,
                    Label::new(&caption, f.sans, 11.5, p.body),
                    Style::new().w(Len::Fill(1.0)),
                );
                let open_btn = ui.button(
                    card,
                    btn("Open File", f.sans_med, 11.5, p.ink, p.surface_hover),
                    Style::new()
                        .w(Len::Fill(1.0))
                        .h(Len::Px(26.0))
                        .radius(2.0)
                        .fill(p.surface_alt)
                        .border(1.0, p.line),
                );
                ids.gallery_open_buttons.push((open_btn, g.path.clone()));
            }
            for _ in chunk.len()..3 {
                ui.column(row, Style::new().w(Len::Fill(1.0)));
            }
        }
    }

    pub fn refresh_charts_view(&self, ui: &mut Ui, ids: &Ids) {
        let now = Utc::now();
        {
            let mut d = self.chart_data.borrow_mut();
            d.now = now;
            d.quota = self.snapshot.quota.clone();

            let mut repos_sorted: Vec<_> = self
                .snapshot
                .repos
                .iter()
                .filter(|r| r.total_tokens() > 0)
                .collect();
            repos_sorted.sort_by(|a, b| b.total_tokens().cmp(&a.total_tokens()));
            repos_sorted.truncate(8);

            d.repo_labels = repos_sorted
                .iter()
                .map(|r| truncate_clean(&r.name, 10))
                .collect();
            d.repo_tokens = repos_sorted
                .iter()
                .map(|r| r.total_tokens() as f64)
                .collect();
            d.repo_value_labels = repos_sorted
                .iter()
                .map(|r| format_tokens(r.total_tokens()))
                .collect();
            d.repo_colors = repos_sorted
                .iter()
                .map(|r| {
                    if r.google_tokens.total() >= r.anthropic_tokens.total() {
                        self.palette.google
                    } else {
                        self.palette.anthropic
                    }
                })
                .collect();

            let g_tot = self.snapshot.total_count(Provider::Google);
            let g_act = self.snapshot.active_count(Provider::Google);
            let a_tot = self.snapshot.total_count(Provider::Anthropic);
            let a_act = self.snapshot.active_count(Provider::Anthropic);
            d.provider_labels = vec![
                "Google".into(),
                "G Active".into(),
                "Claude".into(),
                "C Active".into(),
            ];
            d.provider_counts = vec![g_tot as f64, g_act as f64, a_tot as f64, a_act as f64];
            d.provider_value_labels = vec![
                g_tot.to_string(),
                g_act.to_string(),
                a_tot.to_string(),
                a_act.to_string(),
            ];
            d.provider_colors = vec![
                self.palette.google,
                self.palette.green,
                self.palette.anthropic,
                self.palette.green,
            ];
        }

        let g_t = self.snapshot.total_tokens(Provider::Google);
        let a_t = self.snapshot.total_tokens(Provider::Anthropic);
        ui.set_text(
            ids.charts_token_summary,
            &format!(
                "Google: {} total (in {} · out {} · think {} · cache {})   |   Anthropic: {} total (in {} · out {} · cache {})",
                format_tokens(g_t.total()),
                format_tokens(g_t.input),
                format_tokens(g_t.output),
                format_tokens(g_t.thinking),
                format_tokens(g_t.cache_read + g_t.cache_creation),
                format_tokens(a_t.total()),
                format_tokens(a_t.input),
                format_tokens(a_t.output),
                format_tokens(a_t.cache_read + a_t.cache_creation),
            ),
        );

        ui.mark_dirty(ids.chart_tokens_by_repo);
        ui.mark_dirty(ids.chart_sessions_by_provider);
        ui.mark_dirty(ids.quota_gauges_canvas);
    }

    fn ensure_thumb_worker(&mut self) {
        if self.thumb_req_tx.is_some() {
            return;
        }
        let (req_tx, req_rx) = mpsc::channel::<PathBuf>();
        let (res_tx, res_rx) = mpsc::channel::<(PathBuf, Option<DecodedThumb>)>();
        thread::spawn(move || {
            while let Ok(path) = req_rx.recv() {
                let decoded = decode_thumbnail_bytes(&path);
                if res_tx.send((path, decoded)).is_err() {
                    break;
                }
            }
        });
        self.thumb_req_tx = Some(req_tx);
        self.thumb_res_rx = Some(res_rx);
    }

    fn insert_thumb(&mut self, path: PathBuf, decoded: Option<Rc<Image>>) {
        if self.thumbs.len() >= MAX_THUMB_CACHE && !self.thumbs.contains_key(&path) {
            self.thumbs.clear();
            self.thumbs_shared.borrow_mut().clear();
        }
        self.thumbs_shared
            .borrow_mut()
            .insert(path.clone(), decoded.clone());
        self.thumbs.insert(path, decoded);
    }

    /// Requests a thumbnail without blocking the UI thread (unless `thumb_sync_mode` is enabled).
    pub fn request_thumbnail(&mut self, path: &Path) {
        if self.thumbs.contains_key(path) || self.thumbs_pending.contains(path) {
            return;
        }
        if self.thumb_sync_mode {
            self.load_thumbnail(path);
            return;
        }
        self.ensure_thumb_worker();
        let pb = path.to_path_buf();
        self.thumbs_pending.insert(pb.clone());
        if let Some(tx) = &self.thumb_req_tx {
            let _ = tx.send(pb);
        }
    }

    pub fn has_pending_thumbnails(&self) -> bool {
        !self.thumbs_pending.is_empty()
    }

    /// Drains any thumbnails decoded by the background worker and marks their canvases dirty
    /// without rebuilding the view. Returns true if any thumbnail arrived.
    pub fn drain_thumbnails(&mut self, ui: &mut Ui, ids: &Ids) -> bool {
        let mut arrived: Vec<(PathBuf, Option<DecodedThumb>)> = Vec::new();
        if let Some(rx) = &self.thumb_res_rx {
            while let Ok(item) = rx.try_recv() {
                arrived.push(item);
            }
        }
        if arrived.is_empty() {
            return false;
        }
        let mut dirty_paths: HashSet<PathBuf> = HashSet::new();
        for (path, decoded) in arrived {
            self.thumbs_pending.remove(&path);
            let img = decoded
                .map(|t| Rc::new(Image::premultiplied(t.width, t.height, t.rgba)));
            self.insert_thumb(path.clone(), img);
            dirty_paths.insert(path);
        }
        for (canvas_id, path) in ids
            .feed_thumb_canvases
            .iter()
            .chain(ids.aux_thumb_canvases.iter())
            .chain(ids.gallery_thumb_canvases.iter())
        {
            if dirty_paths.contains(path) {
                ui.mark_dirty(*canvas_id);
            }
        }
        true
    }

    /// Synchronously decodes all pending thumbnails (used by `--screenshot` offscreen capture).
    pub fn preload_thumbnails_sync(&mut self, ui: &mut Ui, ids: &Ids) {
        let pending: Vec<PathBuf> = self.thumbs_pending.drain().collect();
        for path in pending {
            let img = decode_thumbnail_bytes(&path)
                .map(|t| Rc::new(Image::premultiplied(t.width, t.height, t.rgba)));
            self.insert_thumb(path, img);
        }
        for (canvas_id, _) in ids
            .feed_thumb_canvases
            .iter()
            .chain(ids.aux_thumb_canvases.iter())
            .chain(ids.gallery_thumb_canvases.iter())
        {
            ui.mark_dirty(*canvas_id);
        }
    }

    fn load_thumbnail(&mut self, path: &Path) {
        if self.thumbs.contains_key(path) {
            return;
        }
        let decoded = decode_thumbnail_bytes(path)
            .map(|t| Rc::new(Image::premultiplied(t.width, t.height, t.rgba)));
        self.insert_thumb(path.to_path_buf(), decoded);
    }

    pub fn has_pending_history(&self) -> bool {
        self.history_pending_req.is_some()
    }

    pub fn has_pending_async(&self) -> bool {
        self.has_pending_thumbnails()
            || self.has_pending_history()
            || self.lightbox.borrow().loading
            || !self.runs.is_empty()
    }

    fn ensure_history_worker(&mut self) {
        if self.history_req_tx.is_some() {
            return;
        }
        let (req_tx, req_rx) = mpsc::channel::<HistoryRequest>();
        let (res_tx, res_rx) = mpsc::channel::<HistoryResponse>();
        thread::spawn(move || {
            while let Ok(req) = req_rx.recv() {
                let result = execute_history_request(&req);
                let resp = HistoryResponse {
                    req_id: req.req_id,
                    session_id: req.session_id,
                    mode: req.mode,
                    result,
                };
                if res_tx.send(resp).is_err() {
                    break;
                }
            }
        });
        self.history_req_tx = Some(req_tx);
        self.history_res_rx = Some(res_rx);
    }

    /// Ensures the bounded history state matches the currently selected session.
    /// Immediately drops the previous session's history window on session switch so RAM stays O(1).
    /// Returns `true` when switching to a newly selected session.
    fn ensure_history_loaded_or_queued(&mut self) -> bool {
        let Some(sel) = self.selected_session() else {
            self.active_history = None;
            self.history_pending_req = None;
            return false;
        };
        let Some(source_path) = sel.source_path.clone() else {
            // Synthetic / non-file session: release any previous session's history buffer
            self.active_history = None;
            self.history_pending_req = None;
            return false;
        };
        let sel_id = sel.id.clone();
        let sel_prov = sel.provider;

        if let Some(hist) = self.active_history.as_ref() {
            if hist.session_id == sel_id && hist.source_path == source_path {
                // If user is at the live tail and the file grew on disk, quietly refresh tail
                if !hist.has_newer && !hist.loading {
                    let disk_len = std::fs::metadata(&source_path).map(|m| m.len()).unwrap_or(0);
                    if disk_len != hist.file_len {
                        self.dispatch_history_request(
                            sel_id,
                            source_path,
                            sel_prov,
                            HistoryLoadMode::Latest,
                        );
                    }
                }
                return false;
            }
        }

        // Switching to a different session: deterministically drop the old window immediately.
        self.active_history = Some(SessionHistoryState {
            session_id: sel_id.clone(),
            source_path: source_path.clone(),
            provider: sel_prov,
            file_len: 0,
            messages: Vec::new(),
            start_offset: 0,
            end_offset: 0,
            has_older: false,
            has_newer: false,
            loading: true,
            error: None,
        });
        self.dispatch_history_request(sel_id, source_path, sel_prov, HistoryLoadMode::Latest);
        true
    }

    fn dispatch_history_request(
        &mut self,
        session_id: String,
        path: PathBuf,
        provider: Provider,
        mode: HistoryLoadMode,
    ) {
        self.history_req_seq = self.history_req_seq.wrapping_add(1);
        let req_id = self.history_req_seq;
        let req = HistoryRequest {
            req_id,
            session_id: session_id.clone(),
            path,
            provider,
            mode,
            include_tools: self.show_history_tools,
        };
        if let Some(hist) = self.active_history.as_mut() {
            if hist.session_id == session_id {
                hist.loading = true;
                hist.error = None;
            }
        }
        if self.thumb_sync_mode {
            let result = execute_history_request(&req);
            self.history_pending_req = None;
            self.apply_history_result(session_id, mode, result);
            return;
        }
        self.ensure_history_worker();
        self.history_pending_req = Some(req_id);
        if let Some(tx) = &self.history_req_tx {
            let _ = tx.send(req);
        }
    }

    /// Applies a loaded disk page into `active_history` while strictly enforcing
    /// `HISTORY_WINDOW_MAX` messages in memory via sliding-window eviction + `shrink_to`.
    fn apply_history_result(
        &mut self,
        session_id: String,
        mode: HistoryLoadMode,
        result: Result<HistoryPage, String>,
    ) {
        let Some(hist) = self.active_history.as_mut() else {
            return;
        };
        if hist.session_id != session_id {
            return;
        }
        hist.loading = false;
        match result {
            Err(err) => {
                hist.error = Some(err);
            }
            Ok(page) => {
                hist.error = None;
                hist.file_len = page.file_len;
                match mode {
                    HistoryLoadMode::Latest | HistoryLoadMode::Oldest => {
                        let mut msgs = page.messages;
                        let mut start_offset = page.start_offset;
                        let mut end_offset = page.end_offset;
                        let mut has_older = page.has_older;
                        let mut has_newer = page.has_newer;
                        if msgs.len() > HISTORY_WINDOW_MAX {
                            if mode == HistoryLoadMode::Latest {
                                let drop_n = msgs.len() - HISTORY_WINDOW_MAX;
                                msgs.drain(..drop_n);
                                start_offset = msgs.first().map(|m| m.byte_start).unwrap_or(0);
                                has_older = start_offset > 0;
                            } else {
                                msgs.truncate(HISTORY_WINDOW_MAX);
                                end_offset = msgs.last().map(|m| m.byte_end).unwrap_or(end_offset);
                                has_newer = end_offset < page.file_len;
                            }
                        }
                        msgs.shrink_to(HISTORY_WINDOW_MAX);
                        hist.messages = msgs;
                        hist.start_offset = start_offset;
                        hist.end_offset = end_offset;
                        hist.has_older = has_older;
                        hist.has_newer = has_newer;
                    }
                    HistoryLoadMode::Older(_) => {
                        let mut combined = page.messages;
                        combined.append(&mut hist.messages);
                        if combined.len() > HISTORY_WINDOW_MAX {
                            // Evict newest messages beyond the bounded sliding window
                            combined.truncate(HISTORY_WINDOW_MAX);
                            hist.end_offset =
                                combined.last().map(|m| m.byte_end).unwrap_or(hist.end_offset);
                            hist.has_newer = hist.end_offset < hist.file_len;
                        }
                        combined.shrink_to(HISTORY_WINDOW_MAX);
                        hist.messages = combined;
                        hist.start_offset = page.start_offset;
                        hist.has_older = page.has_older;
                    }
                    HistoryLoadMode::Newer(_) => {
                        hist.messages.extend(page.messages);
                        if hist.messages.len() > HISTORY_WINDOW_MAX {
                            // Evict oldest messages beyond the bounded sliding window
                            let drop_n = hist.messages.len() - HISTORY_WINDOW_MAX;
                            hist.messages.drain(..drop_n);
                            hist.start_offset = hist
                                .messages
                                .first()
                                .map(|m| m.byte_start)
                                .unwrap_or(hist.start_offset);
                            hist.has_older = hist.start_offset > 0;
                        }
                        hist.messages.shrink_to(HISTORY_WINDOW_MAX);
                        hist.end_offset = page.end_offset;
                        hist.has_newer = page.has_newer;
                    }
                }
            }
        }
    }

    /// Drains any background history page responses and updates the Focus feed & scroll position.
    pub fn drain_history(&mut self, ui: &mut Ui, ids: &mut Ids) -> bool {
        let mut latest: Option<HistoryResponse> = None;
        if let Some(rx) = &self.history_res_rx {
            while let Ok(resp) = rx.try_recv() {
                if self.history_pending_req == Some(resp.req_id) {
                    self.history_pending_req = None;
                    latest = Some(resp);
                }
            }
        }
        let Some(resp) = latest else {
            return false;
        };
        let mode = resp.mode;
        // U3: preserve user scroll position if they scrolled up to read earlier messages!
        let prev_was_empty = self
            .active_history
            .as_ref()
            .is_none_or(|h| h.messages.is_empty());
        let prev_scroll = get_list_scroll(ui, ids.insp_messages_list);
        let was_near_bottom = is_list_near_bottom(ui, ids.insp_messages_list);
        self.apply_history_result(resp.session_id, mode, resp.result);
        if self.view == ViewMode::Focus {
            self.refresh_inspector(ui, ids);
            match mode {
                HistoryLoadMode::Latest => {
                    if prev_was_empty || was_near_bottom {
                        set_list_scroll(ui, ids.insp_messages_list, 1e9_f32);
                    } else {
                        set_list_scroll(ui, ids.insp_messages_list, prev_scroll);
                    }
                }
                HistoryLoadMode::Newer(_) => {
                    set_list_scroll(ui, ids.insp_messages_list, 1e9_f32);
                }
                HistoryLoadMode::Older(_) | HistoryLoadMode::Oldest => {
                    set_list_scroll(ui, ids.insp_messages_list, 0.0);
                }
            }
            ui.damage_all();
        }
        true
    }

    /// Synchronously resolves any pending history load (used by `--screenshot` offscreen capture).
    pub fn preload_history_sync(&mut self, ui: &mut Ui, ids: &mut Ids) {
        if let Some(sel) = self.selected_session().cloned() {
            if let Some(path) = sel.source_path {
                self.history_pending_req = None;
                let res = read_history_before(
                    &path,
                    sel.provider,
                    None,
                    HISTORY_PAGE_SIZE,
                    self.show_history_tools,
                );
                self.active_history = Some(SessionHistoryState {
                    session_id: sel.id.clone(),
                    source_path: path,
                    provider: sel.provider,
                    file_len: 0,
                    messages: Vec::new(),
                    start_offset: 0,
                    end_offset: 0,
                    has_older: false,
                    has_newer: false,
                    loading: false,
                    error: None,
                });
                self.apply_history_result(sel.id, HistoryLoadMode::Latest, res);
                if self.view == ViewMode::Focus {
                    self.refresh_inspector(ui, ids);
                    set_list_scroll(ui, ids.insp_messages_list, 1e9_f32);
                }
            }
        }
    }

    pub fn load_older_history(&mut self, ui: &mut Ui, ids: &mut Ids) {
        let Some(hist) = self.active_history.as_ref() else {
            return;
        };
        if !hist.has_older || hist.loading {
            return;
        }
        let (sid, path, prov, before) = (
            hist.session_id.clone(),
            hist.source_path.clone(),
            hist.provider,
            hist.start_offset,
        );
        self.dispatch_history_request(sid, path, prov, HistoryLoadMode::Older(before));
        self.refresh_inspector(ui, ids);
        if self.thumb_sync_mode {
            set_list_scroll(ui, ids.insp_messages_list, 0.0);
        }
        ui.damage_all();
    }

    pub fn load_oldest_history(&mut self, ui: &mut Ui, ids: &mut Ids) {
        let Some(hist) = self.active_history.as_ref() else {
            return;
        };
        if hist.loading {
            return;
        }
        let (sid, path, prov) = (
            hist.session_id.clone(),
            hist.source_path.clone(),
            hist.provider,
        );
        self.dispatch_history_request(sid, path, prov, HistoryLoadMode::Oldest);
        self.refresh_inspector(ui, ids);
        if self.thumb_sync_mode {
            set_list_scroll(ui, ids.insp_messages_list, 0.0);
        }
        ui.damage_all();
    }

    pub fn load_newer_history(&mut self, ui: &mut Ui, ids: &mut Ids) {
        let Some(hist) = self.active_history.as_ref() else {
            return;
        };
        if !hist.has_newer || hist.loading {
            return;
        }
        let (sid, path, prov, after) = (
            hist.session_id.clone(),
            hist.source_path.clone(),
            hist.provider,
            hist.end_offset,
        );
        self.dispatch_history_request(sid, path, prov, HistoryLoadMode::Newer(after));
        self.refresh_inspector(ui, ids);
        if self.thumb_sync_mode {
            set_list_scroll(ui, ids.insp_messages_list, 1e9_f32);
        }
        ui.damage_all();
    }

    pub fn load_latest_history(&mut self, ui: &mut Ui, ids: &mut Ids) {
        let Some(hist) = self.active_history.as_ref() else {
            return;
        };
        if hist.loading {
            return;
        }
        let (sid, path, prov) = (
            hist.session_id.clone(),
            hist.source_path.clone(),
            hist.provider,
        );
        self.dispatch_history_request(sid, path, prov, HistoryLoadMode::Latest);
        self.refresh_inspector(ui, ids);
        if self.thumb_sync_mode {
            set_list_scroll(ui, ids.insp_messages_list, 1e9_f32);
        }
        ui.damage_all();
    }

    pub fn toggle_history_tools(&mut self, ui: &mut Ui, ids: &mut Ids) {
        self.show_history_tools = !self.show_history_tools;
        if let Some(hist) = self.active_history.as_ref() {
            let (sid, path, prov, mode) = (
                hist.session_id.clone(),
                hist.source_path.clone(),
                hist.provider,
                if hist.has_newer {
                    HistoryLoadMode::Newer(hist.start_offset)
                } else {
                    HistoryLoadMode::Latest
                },
            );
            // Reset window so filtered view starts clean without stale tool rows
            if let Some(h) = self.active_history.as_mut() {
                h.messages.clear();
                h.messages.shrink_to_fit();
            }
            self.dispatch_history_request(sid, path, prov, mode);
        }
        self.refresh_inspector(ui, ids);
        ui.damage_all();
    }

    // -------------------------------------------------------------------------
    // Modern Hearth Live Ember Pulse (updates in-place — ZERO message list rebuild!)
    // -------------------------------------------------------------------------
    pub fn refresh_live_strip(&self, ui: &mut Ui, ids: &Ids) {
        if let Some(run) = self.shown_run() {
            ui.set_visible(ids.live_run_strip, true);
            ui.set_text(ids.live_run_label, &run.strip_text());
            if run.is_stopping() {
                ui.set_text(ids.btn_stop_run, "Stopping…");
            } else {
                ui.set_text(ids.btn_stop_run, &crate::stop_key::stop_button_label());
            }

            let trimmed = run.stream_text.trim();
            if trimmed.is_empty() {
                ui.set_visible(ids.live_run_preview, false);
            } else {
                let tail_line = trimmed
                    .lines()
                    .rev()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or(trimmed);
                ui.set_text(ids.live_run_preview, &truncate_clean(tail_line, 128));
                ui.set_visible(ids.live_run_preview, true);
            }
            ui.mark_dirty(ids.live_run_dots);
        } else {
            ui.set_visible(ids.live_run_strip, false);
            ui.set_visible(ids.live_run_preview, false);
        }
    }

    pub fn tick_live_animation(&self, ui: &mut Ui, ids: &Ids) {
        if self.shown_run().is_some() && self.view == ViewMode::Focus && !self.lightbox_open {
            let next = (self.live_anim_phase.get() + 0.34) % (std::f32::consts::TAU * 4.0);
            self.live_anim_phase.set(next);
            ui.mark_dirty(ids.live_run_dots);
            self.refresh_live_strip(ui, ids);
        }
    }

    // -------------------------------------------------------------------------
    // Permissions Mode Chip & Quick Approval Bar
    // -------------------------------------------------------------------------
    pub fn active_composer_provider(&self) -> Provider {
        self.selected_session()
            .map(|s| s.provider)
            .unwrap_or(Provider::Google)
    }

    pub fn sync_perm_mode_button(&self, ui: &mut Ui, ids: &Ids) {
        let p = &self.palette;
        let prov = self.active_composer_provider();
        let auto = self.config.provider(prov).skip_permissions_headless;
        if auto {
            ui.set_text(ids.btn_perm_mode, "Perm: Auto");
            ui.set_color(ids.btn_perm_mode, p.amber);
            ui.set_fill(ids.btn_perm_mode, Some(p.amber_bg));
            ui.set_border(ids.btn_perm_mode, Some((1.0, p.amber.alpha(140))));
        } else {
            ui.set_text(ids.btn_perm_mode, "Perm: Ask");
            ui.set_color(ids.btn_perm_mode, p.muted);
            ui.set_fill(ids.btn_perm_mode, Some(p.bg));
            ui.set_border(ids.btn_perm_mode, Some((1.0, p.line)));
        }
    }

    pub fn refresh_permission_bar(&self, ui: &mut Ui, ids: &Ids) {
        let show = self.selected_session().is_some_and(|s| {
            matches!(s.status, SessionStatus::Waiting) && s.pending_questions.is_empty()
        });
        ui.set_visible(ids.permission_bar, show);
        if show {
            if let Some(sel) = self.selected_session() {
                ui.set_text(
                    ids.permission_label,
                    &format!(
                        "{} ({}) is waiting for approval to proceed.",
                        sel.provider.short(),
                        sel.repo
                    ),
                );
            }
        }
    }

    // -------------------------------------------------------------------------
    // Interactive Multi-Question Panel (`ask_question` / `AskUserQuestion`)
    // -------------------------------------------------------------------------
    pub fn refresh_question_panel(&mut self, ui: &mut Ui, ids: &mut Ids) {
        let p = self.palette;
        let f = fonts();
        ui.clear(ids.question_panel);
        ids.question_option_buttons.clear();
        ids.btn_question_submit = None;

        let Some(sel) = self.selected_session().cloned() else {
            ui.set_visible(ids.question_panel, false);
            return;
        };
        if sel.pending_questions.is_empty() {
            ui.set_visible(ids.question_panel, false);
            return;
        }
        if self.question_session_id.as_deref() != Some(sel.id.as_str()) {
            self.question_session_id = Some(sel.id.clone());
            self.question_selections.clear();
        }
        ui.set_visible(ids.question_panel, true);

        let hdr = ui.row(
            ids.question_panel,
            Style::new().w(Len::Fill(1.0)).gap(8.0).cross(Align::Center),
        );
        ui.text(
            hdr,
            Label::new(
                &format!(
                    "{} IS ASKING ({} QUESTION{})",
                    sel.provider.short().to_ascii_uppercase(),
                    sel.pending_questions.len(),
                    if sel.pending_questions.len() == 1 { "" } else { "S" }
                ),
                f.sans_semi,
                10.5,
                p.accent,
            ),
            Style::new().w(Len::Fill(1.0)),
        );
        let submit_btn = ui.button(
            hdr,
            btn("Send Answers ↵", f.sans_semi, 11.0, p.on_accent, p.accent_hover),
            Style::new()
                .h(Len::Px(24.0))
                .pad(10.0, 0.0, 10.0, 0.0)
                .radius(2.0)
                .fill(p.accent),
        );
        ids.btn_question_submit = Some(submit_btn);

        for (q_idx, q) in sel.pending_questions.iter().enumerate() {
            let mode_tag = if q.is_multi_select { " (multi-select)" } else { "" };
            ui.text(
                ids.question_panel,
                Label::new(
                    &format!("{}. {}{mode_tag}", q_idx + 1, q.question),
                    f.sans_med,
                    12.0,
                    p.ink,
                ),
                Style::new().w(Len::Fill(1.0)),
            );
            let chosen = self.question_selections.get(&q_idx);
            let opts_col = ui.column(
                ids.question_panel,
                Style::new().w(Len::Fill(1.0)).gap(4.0),
            );
            for (o_idx, opt) in q.options.iter().enumerate() {
                let selected = chosen.is_some_and(|v| v.contains(&o_idx));
                let marker = if q.is_multi_select {
                    if selected { "[x]" } else { "[ ]" }
                } else if selected {
                    "(●)"
                } else {
                    "( )"
                };
                let b = ui.button(
                    opts_col,
                    Button {
                        label: Label::new(
                            &format!("{marker} {opt}"),
                            if selected { f.sans_semi } else { f.sans },
                            11.5,
                            if selected { p.ink } else { p.body },
                        )
                        .align(Align::Start),
                        icon: None,
                        hover_fill: p.surface_hover,
                        press_fill: p.selection,
                        hover_ink: Some(p.ink),
                        focusable: true,
                    },
                    Style::new()
                        .w(Len::Fill(1.0))
                        .h(Len::Px(26.0))
                        .pad(10.0, 0.0, 10.0, 0.0)
                        .radius(2.0)
                        .fill(if selected { p.ember_soft } else { p.bg })
                        .border(
                            1.0,
                            if selected { p.accent.alpha(175) } else { p.line },
                        ),
                );
                ids.question_option_buttons.push((b, q_idx, o_idx));
            }
        }
    }

    pub fn toggle_question_option(
        &mut self,
        ui: &mut Ui,
        ids: &mut Ids,
        q_idx: usize,
        o_idx: usize,
    ) {
        let is_multi = self
            .selected_session()
            .and_then(|s| s.pending_questions.get(q_idx))
            .is_some_and(|q| q.is_multi_select);
        let entry = self.question_selections.entry(q_idx).or_default();
        if is_multi {
            if let Some(pos) = entry.iter().position(|&x| x == o_idx) {
                entry.remove(pos);
            } else {
                entry.push(o_idx);
                entry.sort_unstable();
            }
        } else {
            entry.clear();
            entry.push(o_idx);
        }
        self.refresh_question_panel(ui, ids);
        ui.damage_all();
    }

    pub fn build_question_answer_prompt(&self, extra_note: &str) -> Option<String> {
        let sel = self.selected_session()?;
        if sel.pending_questions.is_empty() {
            return None;
        }
        let mut lines = Vec::new();
        for (q_idx, q) in sel.pending_questions.iter().enumerate() {
            let chosen = self
                .question_selections
                .get(&q_idx)
                .map(|idxs| {
                    idxs.iter()
                        .filter_map(|&i| q.options.get(i))
                        .cloned()
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            if !chosen.is_empty() {
                lines.push(format!("{}. {} -> {}", q_idx + 1, q.question, chosen.join(", ")));
            }
        }
        let extra = extra_note.trim();
        if lines.is_empty() && extra.is_empty() {
            return None;
        }
        if !extra.is_empty() {
            lines.push(format!("Additional note: {extra}"));
        }
        Some(lines.join("\n"))
    }

    // -------------------------------------------------------------------------
    // Prompt File & Image Attachments
    // -------------------------------------------------------------------------
    pub fn add_attachments(&mut self, ui: &mut Ui, ids: &mut Ids, paths: Vec<PathBuf>) {
        for p in paths {
            if !self.pending_attachments.contains(&p) {
                self.pending_attachments.push(p);
            }
        }
        self.refresh_attachments_row(ui, ids);
        ui.damage_all();
    }

    pub fn remove_attachment(&mut self, ui: &mut Ui, ids: &mut Ids, index: usize) {
        if index < self.pending_attachments.len() {
            self.pending_attachments.remove(index);
            self.refresh_attachments_row(ui, ids);
            ui.damage_all();
        }
    }

    pub fn clear_attachments(&mut self, ui: &mut Ui, ids: &mut Ids) {
        self.pending_attachments.clear();
        self.refresh_attachments_row(ui, ids);
    }

    pub fn refresh_attachments_row(&self, ui: &mut Ui, ids: &mut Ids) {
        let p = &self.palette;
        let f = fonts();
        ui.clear(ids.composer_attachments_row);
        ids.attachment_remove_buttons.clear();

        if self.pending_attachments.is_empty() {
            ui.set_visible(ids.composer_attachments_row, false);
            return;
        }
        ui.set_visible(ids.composer_attachments_row, true);
        for (idx, path) in self.pending_attachments.iter().enumerate() {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("file");
            let tag = if is_image_ext(path) { "IMG" } else { "FILE" };
            let chip = ui.button(
                ids.composer_attachments_row,
                btn(
                    &format!("{tag} {} ×", truncate_clean(name, 24)),
                    f.tab_med,
                    10.5,
                    p.ink,
                    p.red_bg,
                ),
                Style::new()
                    .h(Len::Px(22.0))
                    .pad(7.0, 0.0, 7.0, 0.0)
                    .radius(2.0)
                    .fill(p.bg)
                    .border(1.0, p.accent.alpha(120)),
            );
            ids.attachment_remove_buttons.push((chip, idx));
        }
    }

    // -------------------------------------------------------------------------
    // First-Class Cross-Provider Message Queue (Edit / Send Now / Remove)
    // -------------------------------------------------------------------------
    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_message(
        &mut self,
        ui: &mut Ui,
        ids: &mut Ids,
        provider: Provider,
        session_id: Option<String>,
        repo: String,
        cwd: Option<PathBuf>,
        prompt: String,
        attachments: Vec<PathBuf>,
    ) -> i64 {
        self.queue_seq = self.queue_seq.wrapping_add(1);
        let qid = self.queue_seq;
        self.enqueue_with_id(
            ui,
            ids,
            qid,
            provider,
            session_id,
            repo,
            cwd,
            prompt,
            attachments,
            Utc::now(),
        );
        qid
    }

    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_with_id(
        &mut self,
        ui: &mut Ui,
        ids: &mut Ids,
        id: i64,
        provider: Provider,
        session_id: Option<String>,
        repo: String,
        cwd: Option<PathBuf>,
        prompt: String,
        attachments: Vec<PathBuf>,
        created_at: DateTime<Utc>,
    ) {
        if id > self.queue_seq {
            self.queue_seq = id;
        }
        self.message_queue.push_back(QueuedMessage {
            id,
            provider,
            session_id,
            repo,
            cwd,
            prompt,
            attachments,
            created_at,
        });
        self.refresh_queue_tray(ui, ids);
        ui.damage_all();
    }

    pub fn load_persisted_queue(
        &mut self,
        ui: &mut Ui,
        ids: &mut Ids,
        items: Vec<PersistedQueuedMessage>,
    ) {
        self.message_queue.clear();
        for item in items {
            if item.id > self.queue_seq {
                self.queue_seq = item.id;
            }
            self.message_queue.push_back(QueuedMessage {
                id: item.id,
                provider: item.provider,
                session_id: item.session_id,
                repo: item.repo,
                cwd: item.cwd,
                prompt: item.prompt,
                attachments: item.attachments,
                created_at: item.created_at,
            });
        }
        self.refresh_queue_tray(ui, ids);
    }

    pub fn remove_queued(&mut self, ui: &mut Ui, ids: &mut Ids, qid: i64) {
        self.message_queue.retain(|q| q.id != qid);
        self.refresh_queue_tray(ui, ids);
        ui.damage_all();
    }

    pub fn take_queued_by_id(&mut self, ui: &mut Ui, ids: &mut Ids, qid: i64) -> Option<QueuedMessage> {
        let pos = self.message_queue.iter().position(|q| q.id == qid)?;
        let item = self.message_queue.remove(pos);
        self.refresh_queue_tray(ui, ids);
        ui.damage_all();
        item
    }

    pub fn take_queued_for_edit(&mut self, ui: &mut Ui, ids: &mut Ids, qid: i64) -> bool {
        let Some(item) = self.take_queued_by_id(ui, ids, qid) else {
            return false;
        };
        ui.set_field_text(ids.composer, &item.prompt);
        self.pending_attachments = item.attachments;
        self.refresh_attachments_row(ui, ids);
        ui.focus(Some(ids.composer), true);
        ui.damage_all();
        true
    }

    pub fn refresh_queue_tray(&self, ui: &mut Ui, ids: &mut Ids) {
        let p = &self.palette;
        let f = fonts();
        ui.clear(ids.queue_tray);
        ids.queue_edit_buttons.clear();
        ids.queue_send_now_buttons.clear();
        ids.queue_remove_buttons.clear();

        // Queue scoping: only show queued messages that belong to the selected session so
        // follow-ups for session A never leak inside session B's composer.
        let selected_sid = self.selected_session_id.as_deref();
        let scoped: Vec<&QueuedMessage> = self
            .message_queue
            .iter()
            .filter(|q| match (q.session_id.as_deref(), selected_sid) {
                (Some(qid), Some(sid)) => qid == sid,
                (None, None) => true,
                _ => false,
            })
            .collect();
        let other_count = self.message_queue.len().saturating_sub(scoped.len());

        if scoped.is_empty() {
            ui.set_visible(ids.queue_tray, false);
            return;
        }
        ui.set_visible(ids.queue_tray, true);

        let other_note = if other_count > 0 {
            format!(" · +{other_count} in other sessions")
        } else {
            String::new()
        };
        ui.text(
            ids.queue_tray,
            Label::new(
                &format!(
                    "QUEUED FOR THIS SESSION ({}) · sends when this turn finishes{other_note}",
                    scoped.len()
                ),
                f.sans_semi,
                10.0,
                p.muted,
            ),
            Style::new().w(Len::Fill(1.0)),
        );

        for item in scoped {
            let row = ui.row(
                ids.queue_tray,
                Style::new()
                    .w(Len::Fill(1.0))
                    .pad(8.0, 5.0, 8.0, 5.0)
                    .gap(6.0)
                    .cross(Align::Center)
                    .radius(2.0)
                    .fill(p.bg)
                    .border(1.0, p.line),
            );
            let prov = item.provider;
            ui.custom(
                row,
                Rc::new(move |c: &mut dyn Canvas, r: Rect| match prov {
                    Provider::Google => draw_antigravity_logo(c, r),
                    Provider::Anthropic => draw_claude_logo(c, r),
                }),
                Style::new().size(13.0, 13.0),
            );
            let att_tag = if item.attachments.is_empty() {
                String::new()
            } else {
                format!(" [+{} file{}]", item.attachments.len(), if item.attachments.len() == 1 { "" } else { "s" })
            };
            let summary = format!(
                "{}: {}{att_tag}",
                item.repo,
                truncate_clean(&item.prompt, 72)
            );
            ui.text(
                row,
                Label::new(&summary, f.sans, 11.5, p.ink).ellipsis(Ellipsis::End),
                Style::new().w(Len::Fill(1.0)),
            );
            let b_edit = ui.button(
                row,
                btn("Edit", f.sans_med, 10.5, p.body, p.surface_hover),
                Style::new()
                    .h(Len::Px(22.0))
                    .pad(7.0, 0.0, 7.0, 0.0)
                    .radius(2.0)
                    .fill(p.surface)
                    .border(1.0, p.line),
            );
            let b_now = ui.button(
                row,
                btn("Send Now", f.sans_semi, 10.5, p.accent, p.surface_hover),
                Style::new()
                    .h(Len::Px(22.0))
                    .pad(7.0, 0.0, 7.0, 0.0)
                    .radius(2.0)
                    .fill(p.ember_soft)
                    .border(1.0, p.accent.alpha(120)),
            );
            let b_del = ui.button(
                row,
                btn("×", f.sans_semi, 12.0, p.muted, p.red_bg),
                Style::new()
                    .size(22.0, 22.0)
                    .radius(2.0)
                    .fill(p.surface),
            );
            ids.queue_edit_buttons.push((b_edit, item.id));
            ids.queue_send_now_buttons.push((b_now, item.id));
            ids.queue_remove_buttons.push((b_del, item.id));
        }
    }

    // -------------------------------------------------------------------------
    // Full-Detail Image Lightbox with Related-Images Prev / Next Navigation
    // -------------------------------------------------------------------------
    fn ensure_lightbox_worker(&mut self) {
        if self.lightbox_req_tx.is_some() {
            return;
        }
        let (req_tx, req_rx) = mpsc::channel::<(u64, PathBuf)>();
        let (res_tx, res_rx) = mpsc::channel::<LightboxResponse>();
        thread::spawn(move || {
            while let Ok((req_id, path)) = req_rx.recv() {
                let decoded = decode_lightbox_bytes(&path);
                if res_tx.send(LightboxResponse { req_id, decoded }).is_err() {
                    break;
                }
            }
        });
        self.lightbox_req_tx = Some(req_tx);
        self.lightbox_res_rx = Some(res_rx);
    }

    pub fn open_lightbox(
        &mut self,
        ui: &mut Ui,
        ids: &Ids,
        images: Vec<PathBuf>,
        index: usize,
    ) {
        if images.is_empty() {
            return;
        }
        let clamped = index.min(images.len() - 1);
        self.lightbox_open = true;
        {
            let mut lb = self.lightbox.borrow_mut();
            lb.images = images;
            lb.index = clamped;
            lb.decoded = None;
        }
        ui.set_visible(ids.workspace_body, false);
        ui.set_visible(ids.lightbox_view, true);
        self.load_current_lightbox_image(ui, ids);
        ui.damage_all();
    }

    pub fn close_lightbox(&mut self, ui: &mut Ui, ids: &Ids) {
        if !self.lightbox_open {
            return;
        }
        self.lightbox_open = false;
        {
            // Immediately release full-res RGBA buffer when closing lightbox
            let mut lb = self.lightbox.borrow_mut();
            lb.decoded = None;
            lb.images.clear();
            lb.loading = false;
        }
        ui.set_visible(ids.lightbox_view, false);
        ui.set_visible(ids.workspace_body, true);
        ui.damage_all();
    }

    pub fn step_lightbox(&mut self, ui: &mut Ui, ids: &Ids, delta: isize) {
        if !self.lightbox_open {
            return;
        }
        let len = self.lightbox.borrow().images.len();
        if len <= 1 {
            return;
        }
        {
            let mut lb = self.lightbox.borrow_mut();
            lb.index = (lb.index as isize + delta).rem_euclid(len as isize) as usize;
            lb.decoded = None;
        }
        self.load_current_lightbox_image(ui, ids);
        ui.damage_all();
    }

    pub fn current_lightbox_path(&self) -> Option<PathBuf> {
        let lb = self.lightbox.borrow();
        lb.images.get(lb.index).cloned()
    }

    fn load_current_lightbox_image(&mut self, ui: &mut Ui, ids: &Ids) {
        let (path, idx, total, req_id) = {
            let mut lb = self.lightbox.borrow_mut();
            let Some(p) = lb.images.get(lb.index).cloned() else {
                return;
            };
            lb.req_id = lb.req_id.wrapping_add(1);
            lb.loading = true;
            (p, lb.index, lb.images.len(), lb.req_id)
        };
        let fname = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("image");
        ui.set_text(ids.lightbox_title, &format!("{fname}  ·  {}", path.display()));
        ui.set_text(ids.lightbox_counter, &format!("{} / {total}", idx + 1));
        ui.set_visible(ids.btn_lightbox_prev, total > 1);
        ui.set_visible(ids.btn_lightbox_next, total > 1);

        if self.thumb_sync_mode {
            let decoded = decode_lightbox_bytes(&path)
                .map(|t| Rc::new(Image::premultiplied(t.width, t.height, t.rgba)));
            let mut lb = self.lightbox.borrow_mut();
            lb.decoded = decoded;
            lb.loading = false;
            ui.mark_dirty(ids.lightbox_canvas);
            return;
        }
        self.ensure_lightbox_worker();
        if let Some(tx) = &self.lightbox_req_tx {
            let _ = tx.send((req_id, path));
        }
        ui.mark_dirty(ids.lightbox_canvas);
    }

    pub fn drain_lightbox(&mut self, ui: &mut Ui, ids: &Ids) -> bool {
        let mut latest: Option<LightboxResponse> = None;
        if let Some(rx) = &self.lightbox_res_rx {
            while let Ok(r) = rx.try_recv() {
                latest = Some(r);
            }
        }
        let Some(resp) = latest else {
            return false;
        };
        let mut lb = self.lightbox.borrow_mut();
        if lb.req_id != resp.req_id {
            return false;
        }
        lb.loading = false;
        lb.decoded = resp
            .decoded
            .map(|t| Rc::new(Image::premultiplied(t.width, t.height, t.rgba)));
        if let Some(img) = &lb.decoded {
            if let Some(path) = lb.images.get(lb.index) {
                let fname = path.file_name().and_then(|n| n.to_str()).unwrap_or("image");
                ui.set_text(
                    ids.lightbox_title,
                    &format!("{fname} ({}×{})  ·  {}", img.width, img.height, path.display()),
                );
            }
        }
        drop(lb);
        ui.mark_dirty(ids.lightbox_canvas);
        true
    }
}

pub fn format_prompt_with_attachments(prompt: &str, attachments: &[PathBuf]) -> String {
    if attachments.is_empty() {
        return prompt.trim().to_string();
    }
    let mut out = String::from("[Attached files]\n");
    for p in attachments {
        out.push_str(&format!("- {}\n", p.display()));
    }
    out.push('\n');
    out.push_str(prompt.trim());
    out
}

fn decode_lightbox_bytes(path: &Path) -> Option<DecodedThumb> {
    let bytes = read_safe_image_bytes(path)?;
    let img = decode_image_any(path, &bytes)?;
    let t = if img.width > 1920 || img.height > 1080 {
        hyperpane::image::thumbnail(&img, 1920, 1080)
    } else {
        img
    };
    Some(DecodedThumb {
        width: t.width,
        height: t.height,
        rgba: t.rgba,
    })
}

fn snapshot_signature(snap: &WorkspaceSnapshot) -> u64 {
    let mut h = DefaultHasher::new();
    snap.all_sessions.len().hash(&mut h);
    snap.claims.len().hash(&mut h);
    snap.overlaps.len().hash(&mut h);
    snap.build_lock.as_ref().map(|l| (&l.repo, l.pid)).hash(&mut h);
    snap.quota.len().hash(&mut h);
    snap.gallery.len().hash(&mut h);
    for s in snap.all_sessions.iter().take(40) {
        s.id.hash(&mut h);
        s.repo.hash(&mut h);
        s.updated_at.map(|t| t.timestamp()).hash(&mut h);
        s.turn_count.hash(&mut h);
        s.status.badge().hash(&mut h);
        s.pending_questions.len().hash(&mut h);
        s.pinned.hash(&mut h);
        s.archived.hash(&mut h);
        s.notes.hash(&mut h);
    }
    h.finish()
}

fn selected_session_signature(snap: &WorkspaceSnapshot, selected_id: Option<&str>) -> u64 {
    let mut h = DefaultHasher::new();
    selected_id.hash(&mut h);
    if let Some(sel) = selected_id.and_then(|id| snap.find_session(id)) {
        sel.updated_at.map(|t| t.timestamp()).hash(&mut h);
        sel.turn_count.hash(&mut h);
        sel.status.badge().hash(&mut h);
        sel.last_message.hash(&mut h);
        sel.images.len().hash(&mut h);
        sel.pending_questions.len().hash(&mut h);
        sel.pinned.hash(&mut h);
        sel.archived.hash(&mut h);
        sel.notes.hash(&mut h);
        if let Some(p) = &sel.source_path {
            std::fs::metadata(p).map(|m| m.len()).unwrap_or(0).hash(&mut h);
        }
    }
    h.finish()
}

fn execute_history_request(req: &HistoryRequest) -> Result<HistoryPage, String> {
    match req.mode {
        HistoryLoadMode::Latest => read_history_before(
            &req.path,
            req.provider,
            None,
            HISTORY_PAGE_SIZE,
            req.include_tools,
        ),
        HistoryLoadMode::Older(before) => read_history_before(
            &req.path,
            req.provider,
            Some(before),
            HISTORY_PAGE_SIZE,
            req.include_tools,
        ),
        HistoryLoadMode::Newer(after) => read_history_after(
            &req.path,
            req.provider,
            after,
            HISTORY_PAGE_SIZE,
            req.include_tools,
        ),
        HistoryLoadMode::Oldest => read_history_after(
            &req.path,
            req.provider,
            0,
            HISTORY_PAGE_SIZE,
            req.include_tools,
        ),
    }
}

fn get_list_scroll(ui: &Ui, list_id: Id) -> f32 {
    match ui.nodes[list_id].kind {
        Kind::List { scroll, .. } => scroll,
        _ => 0.0,
    }
}

fn is_list_near_bottom(ui: &Ui, list_id: Id) -> bool {
    let view_h = ui.nodes[list_id].rect.h;
    match ui.nodes[list_id].kind {
        Kind::List { scroll, content, .. } => {
            if content <= view_h + 1.0 {
                true
            } else {
                let max_scroll = (content - view_h).max(0.0);
                scroll + 48.0 >= max_scroll
            }
        }
        _ => true,
    }
}

fn set_list_scroll(ui: &mut Ui, list_id: Id, to: f32) {
    if let Kind::List { scroll, .. } = &mut ui.nodes[list_id].kind {
        *scroll = to.max(0.0);
    }
    ui.mark_dirty(list_id);
}

#[allow(clippy::too_many_arguments)]
fn render_inspector_message(
    ui: &mut Ui,
    ids: &mut Ids,
    p: &Palette,
    f: &crate::theme::Fonts,
    now: DateTime<Utc>,
    prov: Provider,
    prov_accent: Color,
    model_short: &str,
    role: &str,
    text: &str,
    timestamp: Option<DateTime<Utc>>,
    tool_name: Option<&str>,
    feed_inner_w: f32,
    thumbs_ref: &Rc<RefCell<HashMap<PathBuf, Option<Rc<Image>>>>>,
    needed_thumbs: &mut Vec<PathBuf>,
) {
    let parent = ids.insp_messages_list;
    let parsed = parse_rich_message(text);

    match role {
        "user" => {
            let para_w = (feed_inner_w - 2.0 - 28.0).max(160.0);
            let block = ui.row(
                parent,
                Style::new()
                    .w(Len::Fill(1.0))
                    .radius(2.0)
                    .fill(Color::hex(0x13161E)),
            );
            ui.column(
                block,
                Style::new()
                    .w(Len::Px(2.0))
                    .h(Len::Fill(1.0))
                    .fill(Color::hex(0x3F4858)),
            );
            let inner = ui.column(
                block,
                Style::new()
                    .w(Len::Fill(1.0))
                    .pad(14.0, 10.0, 14.0, 10.0)
                    .gap(5.0),
            );
            let mhead = ui.row(
                inner,
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Px(16.0))
                    .cross(Align::Center)
                    .gap(6.0),
            );
            ui.text(
                mhead,
                Label::new("You", f.sans_semi, 11.5, p.ink),
                Style::new().w(Len::Fill(1.0)),
            );
            let b_copy = ui.button(
                mhead,
                btn("Copy", f.sans_med, 9.5, p.muted, p.surface_hover),
                Style::new()
                    .h(Len::Px(16.0))
                    .pad(5.0, 0.0, 5.0, 0.0)
                    .radius(2.0),
            );
            ids.message_copy_buttons.push((b_copy, text.to_string()));
            ui.text(
                mhead,
                Label::new(&format_ago(timestamp, now), f.tab, 10.5, p.muted).align(Align::End),
                Style::new(),
            );
            let (blocks_h, blocks_n) =
                render_rich_blocks(ui, inner, p, f, &parsed.blocks, p.ink, para_w);
            let (extras_h, extras_n) = render_message_links_and_images(
                ui,
                inner,
                ids,
                p,
                f,
                &parsed.links,
                &parsed.images,
                thumbs_ref,
                needed_thumbs,
            );
            let child_n = 1 + blocks_n + extras_n;
            let inner_h =
                20.0 + 16.0 + blocks_h + extras_h + 5.0 * child_n.saturating_sub(1) as f32;
            ui.nodes[inner].style.h = Len::Px(inner_h);
            ui.nodes[block].style.h = Len::Px(inner_h);
        }
        "tool" => {
            let tool_wrap = ui.column(
                parent,
                Style::new().w(Len::Fill(1.0)).h(Len::Px(25.0)),
            );
            let row = ui.row(
                tool_wrap,
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Px(24.0))
                    .pad(8.0, 4.0, 8.0, 4.0)
                    .gap(7.0)
                    .cross(Align::Center),
            );
            ui.column(
                row,
                Style::new()
                    .size(4.0, 4.0)
                    .radius(1.0)
                    .fill(p.amber.alpha(175)),
            );
            ui.text(
                row,
                Label::new("TOOL", f.tab_med, 10.0, p.muted),
                Style::new(),
            );
            if let Some(tname) = tool_name.filter(|t| !t.is_empty()) {
                ui.text(
                    row,
                    Label::new(tname, f.tab_med, 11.0, p.body),
                    Style::new(),
                );
            }
            let clean_detail = {
                let raw_t = text.trim();
                let stripped = raw_t
                    .strip_prefix("Tool:")
                    .or_else(|| raw_t.strip_prefix("tool:"))
                    .map(str::trim)
                    .unwrap_or(raw_t);
                if tool_name.is_some_and(|tn| stripped.eq_ignore_ascii_case(tn)) {
                    ""
                } else {
                    stripped
                }
            };
            ui.text(
                row,
                Label::new(&truncate_clean(clean_detail, 108), f.tab, 11.0, p.muted)
                    .ellipsis(Ellipsis::End),
                Style::new().w(Len::Fill(1.0)),
            );
            ui.text(
                row,
                Label::new(&format_ago(timestamp, now), f.tab, 10.0, p.muted).align(Align::End),
                Style::new(),
            );
            ui.column(
                tool_wrap,
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Px(1.0))
                    .fill(p.line.alpha(90)),
            );
        }
        _ => {
            let para_w = (feed_inner_w - 2.0 - 12.0).max(160.0);
            let outer = ui.row(
                parent,
                Style::new()
                    .w(Len::Fill(1.0))
                    .pad(0.0, 6.0, 0.0, 8.0)
                    .gap(12.0),
            );
            ui.column(
                outer,
                Style::new()
                    .w(Len::Px(2.0))
                    .h(Len::Fill(1.0))
                    .fill(prov_accent.alpha(145)),
            );
            let block = ui.column(outer, Style::new().w(Len::Fill(1.0)).gap(6.0));
            let mhead = ui.row(
                block,
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Px(18.0))
                    .cross(Align::Center)
                    .gap(7.0),
            );
            ui.custom(
                mhead,
                Rc::new(move |c: &mut dyn Canvas, r: Rect| match prov {
                    Provider::Google => draw_gemini_spark(c, r),
                    Provider::Anthropic => draw_claude_burst(c, r),
                }),
                Style::new().size(15.0, 15.0),
            );
            ui.text(
                mhead,
                Label::new(model_short, f.sans_semi, 12.0, p.ink),
                Style::new().w(Len::Fill(1.0)),
            );
            let b_copy = ui.button(
                mhead,
                btn("Copy", f.sans_med, 9.5, p.muted, p.surface_hover),
                Style::new()
                    .h(Len::Px(16.0))
                    .pad(5.0, 0.0, 5.0, 0.0)
                    .radius(2.0),
            );
            ids.message_copy_buttons.push((b_copy, text.to_string()));
            ui.text(
                mhead,
                Label::new(&format_ago(timestamp, now), f.tab, 10.5, p.muted).align(Align::End),
                Style::new(),
            );
            let (blocks_h, blocks_n) =
                render_rich_blocks(ui, block, p, f, &parsed.blocks, p.body, para_w);
            let (extras_h, extras_n) = render_message_links_and_images(
                ui,
                block,
                ids,
                p,
                f,
                &parsed.links,
                &parsed.images,
                thumbs_ref,
                needed_thumbs,
            );
            let child_n = 1 + blocks_n + extras_n;
            let block_h = 18.0 + blocks_h + extras_h + 6.0 * child_n.saturating_sub(1) as f32;
            ui.nodes[block].style.h = Len::Px(block_h);
            ui.nodes[outer].style.h = Len::Px(block_h + 14.0);
        }
    }
}

fn is_image_ext(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case("png")
                || ext.eq_ignore_ascii_case("jpg")
                || ext.eq_ignore_ascii_case("jpeg")
                || ext.eq_ignore_ascii_case("webp")
        })
}

/// Renders structured message blocks with pre-computed exact pixel heights (warming each
/// `Paragraph`'s wrap cache once and giving every node `Len::Px(h)` so scrolling skips
/// Hyperpane's uncached `measure()` pass completely).
fn render_rich_blocks(
    ui: &mut Ui,
    parent: Id,
    p: &Palette,
    f: &crate::theme::Fonts,
    blocks: &[ContentBlock],
    body_ink: Color,
    para_w: f32,
) -> (f32, usize) {
    let mut total_h = 0.0f32;
    let mut count = 0usize;
    for blk in blocks {
        match blk {
            ContentBlock::Heading(h) => {
                let hh = 22.0f32;
                ui.text(
                    parent,
                    Label::new(h, f.sans_semi, 13.5, p.ink),
                    Style::new()
                        .w(Len::Fill(1.0))
                        .h(Len::Px(hh))
                        .pad(0.0, 4.0, 0.0, 0.0),
                );
                total_h += hh;
                count += 1;
            }
            ContentBlock::Paragraph(t) => {
                let para = Paragraph::new(t, f.sans, 13.0, body_ink).leading(1.48);
                let ph = para.height_at(para_w).ceil().max(18.0);
                ui.paragraph(
                    parent,
                    para,
                    Style::new().w(Len::Fill(1.0)).h(Len::Px(ph)),
                );
                total_h += ph;
                count += 1;
            }
            ContentBlock::Code { lang, code } => {
                let code_w = (para_w - 20.0).max(120.0);
                let code_para = Paragraph::new(code, f.tab, 11.5, p.ink).leading(1.42);
                let code_h = code_para.height_at(code_w).ceil().max(16.0);
                let lang_h = if lang.is_empty() { 0.0 } else { 14.0 + 4.0 };
                let card_h = 16.0 + lang_h + code_h;
                let card = ui.column(
                    parent,
                    Style::new()
                        .w(Len::Fill(1.0))
                        .h(Len::Px(card_h))
                        .pad(10.0, 8.0, 10.0, 8.0)
                        .gap(4.0)
                        .radius(2.0)
                        .fill(Color::hex(0x080A0E))
                        .border(1.0, p.line),
                );
                if !lang.is_empty() {
                    ui.text(
                        card,
                        Label::new(&lang.to_ascii_uppercase(), f.tab_med, 9.5, p.muted),
                        Style::new().w(Len::Fill(1.0)).h(Len::Px(14.0)),
                    );
                }
                ui.paragraph(
                    card,
                    code_para,
                    Style::new().w(Len::Fill(1.0)).h(Len::Px(code_h)),
                );
                total_h += card_h;
                count += 1;
            }
        }
    }
    (total_h, count)
}

#[allow(clippy::too_many_arguments)]
fn render_message_links_and_images(
    ui: &mut Ui,
    parent: Id,
    ids: &mut Ids,
    p: &Palette,
    f: &crate::theme::Fonts,
    file_links: &[ExtractedLink],
    images: &[PathBuf],
    thumbs_ref: &Rc<RefCell<HashMap<PathBuf, Option<Rc<Image>>>>>,
    needed_thumbs: &mut Vec<PathBuf>,
) -> (f32, usize) {
    let mut total_h = 0.0f32;
    let mut count = 0usize;
    if !file_links.is_empty() {
        for chunk in file_links.chunks(4) {
            let row = ui.row(
                parent,
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Px(22.0))
                    .gap(5.0)
                    .cross(Align::Center),
            );
            for link in chunk {
                let chip = ui.button(
                    row,
                    btn(
                        &format!("↗ {}", truncate_clean(&link.label, 28)),
                        f.tab_med,
                        10.5,
                        p.google,
                        p.surface_hover,
                    ),
                    Style::new()
                        .h(Len::Px(22.0))
                        .pad(8.0, 0.0, 8.0, 0.0)
                        .radius(2.0)
                        .fill(p.surface)
                        .border(1.0, p.line),
                );
                ids.message_link_buttons.push((chip, link.path.clone()));
            }
            total_h += 22.0;
            count += 1;
        }
    }

    if !images.is_empty() {
        let related: Vec<PathBuf> = images.to_vec();
        for img_p in images {
            if !needed_thumbs.contains(img_p) {
                needed_thumbs.push(img_p.clone());
            }
        }
        for (chunk_idx, chunk) in images.chunks(3).enumerate() {
            let row = ui.row(
                parent,
                Style::new().w(Len::Fill(1.0)).h(Len::Px(103.0)).gap(8.0),
            );
            for (sub_idx, path) in chunk.iter().enumerate() {
                let idx = chunk_idx * 3 + sub_idx;
                let t_ref = Rc::clone(thumbs_ref);
                let p_key = path.clone();
                let pal = *p;
                let fonts_copy = *f;
                let fname = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("image")
                    .to_string();
                let tile = ui.column(
                    row,
                    Style::new()
                        .w(Len::Px(136.0))
                        .h(Len::Px(103.0))
                        .gap(3.0)
                        .clickable(),
                );
                let canvas = ui.custom(
                    tile,
                    Rc::new(move |c: &mut dyn Canvas, r: Rect| {
                        c.fill_round_rect(r, 2.0, pal.bg);
                        let entry = t_ref.borrow().get(&p_key).cloned();
                        match entry {
                            Some(Some(img)) => {
                                let pad = 4.0;
                                let aw = (r.w - pad * 2.0).max(1.0);
                                let ah = (r.h - pad * 2.0).max(1.0);
                                let s = (aw / img.width.max(1) as f32)
                                    .min(ah / img.height.max(1) as f32);
                                let (w, h) = (img.width as f32 * s, img.height as f32 * s);
                                c.draw_image(
                                    &img,
                                    Rect::new(r.x + (r.w - w) / 2.0, r.y + (r.h - h) / 2.0, w, h),
                                );
                            }
                            Some(None) => {
                                let run = text::shape(fonts_copy.sans, 10.0, "No preview");
                                c.draw_text(
                                    &run,
                                    r.x + (r.w - run.width) / 2.0,
                                    r.y + r.h / 2.0 + 3.0,
                                    pal.muted,
                                );
                            }
                            None => {
                                let run = text::shape(fonts_copy.sans, 10.0, "Loading…");
                                c.draw_text(
                                    &run,
                                    r.x + (r.w - run.width) / 2.0,
                                    r.y + r.h / 2.0 + 3.0,
                                    pal.muted.alpha(165),
                                );
                            }
                        }
                        c.stroke_round_rect(r, 2.0, pal.line, 1.0);
                    }),
                    Style::new().w(Len::Fill(1.0)).h(Len::Px(84.0)),
                );
                ids.feed_thumb_canvases.push((canvas, path.clone()));
                ids.image_preview_buttons
                    .push((tile, related.clone(), idx));
                ui.text(
                    tile,
                    Label::new(&truncate_clean(&fname, 20), f.tab, 10.0, p.muted),
                    Style::new().w(Len::Fill(1.0)).h(Len::Px(16.0)),
                );
            }
            total_h += 103.0;
            count += 1;
        }
    }
    (total_h, count)
}

fn read_safe_image_bytes(path: &Path) -> Option<Vec<u8>> {
    // S1: never read UNC / remote paths automatically from transcripts.
    if !crate::format::is_safe_local_path(path) {
        return None;
    }
    // S7: stat before reading and enforce 32 MB cap so panic=abort can never OOM.
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_IMAGE_FILE_BYTES {
        return None;
    }
    std::fs::read(path).ok()
}

fn png_dimensions_within_cap(bytes: &[u8]) -> bool {
    const PNG_SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 24 || &bytes[0..8] != PNG_SIG || &bytes[12..16] != b"IHDR" {
        return false;
    }
    let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]) as u64;
    let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]) as u64;
    w > 0 && h > 0 && w.saturating_mul(h) <= MAX_IMAGE_PIXELS
}

fn decode_thumbnail_bytes(path: &Path) -> Option<DecodedThumb> {
    let bytes = read_safe_image_bytes(path)?;
    let img = decode_image_any(path, &bytes)?;
    let t = hyperpane::image::thumbnail(&img, 280, 160);
    Some(DecodedThumb {
        width: t.width,
        height: t.height,
        rgba: t.rgba,
    })
}

fn decode_image_any(path: &Path, bytes: &[u8]) -> Option<Image> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ext == "jpg" || ext == "jpeg" {
        let mut decoder = zune_jpeg::JpegDecoder::new(bytes);
        decoder.decode_headers().ok()?;
        let info = decoder.info()?;
        let (w, h) = (info.width as u64, info.height as u64);
        if w == 0 || h == 0 || w.saturating_mul(h) > MAX_IMAGE_PIXELS {
            return None;
        }
        let pixels = decoder.decode().ok()?;
        let px = usize::try_from(w.saturating_mul(h)).ok()?;
        let rgba: Vec<u8> = if pixels.len() == px.saturating_mul(3) {
            pixels
                .chunks_exact(3)
                .flat_map(|c| [c[0], c[1], c[2], 255])
                .collect()
        } else if pixels.len() == px.saturating_mul(4) {
            pixels
        } else if pixels.len() == px {
            pixels.iter().flat_map(|&g| [g, g, g, 255]).collect()
        } else {
            return None;
        };
        return Some(Image::new(w as u32, h as u32, rgba));
    }
    if !png_dimensions_within_cap(bytes) {
        return None;
    }
    hyperpane::image::decode_png(bytes).ok()
}

pub fn format_quota_compact(buckets: &[QuotaBucket]) -> String {
    if buckets.is_empty() {
        return "Quota --".to_string();
    }
    let find = |needle: &str| {
        buckets.iter().find(|b| {
            b.window.eq_ignore_ascii_case(needle)
                || b.id.to_ascii_lowercase().contains(needle)
                || b.name.to_ascii_lowercase().contains(needle)
        })
    };
    let mut parts = Vec::new();
    if let Some(b5) = find("5h") {
        let pct = (b5.remaining_fraction.clamp(0.0, 1.0) * 100.0).round() as u32;
        parts.push(format!("5h {pct}%"));
    }
    if let Some(bw) = find("weekly") {
        let pct = (bw.remaining_fraction.clamp(0.0, 1.0) * 100.0).round() as u32;
        parts.push(format!("Wk {pct}%"));
    }
    if parts.is_empty() {
        if let Some(first) = buckets.first() {
            let pct = (first.remaining_fraction.clamp(0.0, 1.0) * 100.0).round() as u32;
            return format!("{} {pct}%", first.window);
        }
    }
    parts.join(" · ")
}

#[allow(dead_code)]
pub fn format_quota_summary(buckets: &[QuotaBucket], now: DateTime<Utc>) -> String {
    if buckets.is_empty() {
        return "Quota: click Quota to refresh".to_string();
    }
    let find = |needle: &str| {
        buckets.iter().find(|b| {
            b.window.eq_ignore_ascii_case(needle)
                || b.id.to_ascii_lowercase().contains(needle)
                || b.name.to_ascii_lowercase().contains(needle)
        })
    };
    let mut parts = Vec::new();
    if let Some(b5) = find("5h") {
        let pct = (b5.remaining_fraction.clamp(0.0, 1.0) * 100.0).round() as u32;
        let reset = format_until(b5.reset_time, now);
        parts.push(format!("5h {pct}% ({reset})"));
    }
    if let Some(bw) = find("weekly") {
        let pct = (bw.remaining_fraction.clamp(0.0, 1.0) * 100.0).round() as u32;
        parts.push(format!("Wk {pct}%"));
    }
    if parts.is_empty() {
        if let Some(first) = buckets.first() {
            let pct = (first.remaining_fraction.clamp(0.0, 1.0) * 100.0).round() as u32;
            return format!("{} {pct}%", first.window);
        }
    }
    parts.join(" · ")
}

/// Identifies noisy ephemeral / scratch folders that belong under the collapsible
/// "Show Scratch / Other" toggle in the repo sidebar.
pub fn is_other_repo(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    lower.is_empty()
        || lower == "(unassigned)"
        || lower == "unassigned"
        || lower == "downloads"
        || lower == "ask"
        || lower == "desktop"
        || lower == "documents"
        || lower == "scratch"
        || lower.starts_with("scratch-")
        || lower.starts_with("scratch_")
        || lower.starts_with("local_")
        || lower.starts_with("arm-c-")
        || lower.starts_with("tmp-")
        || lower.starts_with("temp-")
        || lower.starts_with("tmp-")
        || lower.starts_with("tmp_")
        || lower == "tmp"
}

/// Normalizes a gallery filename stem by stripping a trailing `_<13-digit-timestamp>` suffix
/// (e.g., `roof_photo_1760000000000.png` -> `roof_photo`).
pub fn canonical_gallery_stem(path: &Path) -> String {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if let Some((prefix, tail)) = stem.rsplit_once('_') {
        if !prefix.is_empty() && tail.len() == 13 && tail.bytes().all(|b| b.is_ascii_digit()) {
            return prefix.to_string();
        }
    }
    stem
}

fn is_brain_path(path: &Path) -> bool {
    path.components().any(|comp| {
        comp.as_os_str()
            .to_str()
            .is_some_and(|s| s.eq_ignore_ascii_case("brain"))
    })
}

/// Deduplicates gallery images that share the same canonical stem (ignoring trailing
/// `_<13-digit-timestamp>`) and byte size, preferring non-`brain` canonical paths.
pub fn deduplicate_gallery(items: Vec<GalleryImage>) -> Vec<GalleryImage> {
    let mut out: Vec<GalleryImage> = Vec::with_capacity(items.len());
    let mut seen: HashMap<String, usize> = HashMap::new();

    for item in items {
        let size = std::fs::metadata(&item.path).ok().map(|m| m.len());
        let key = match size {
            Some(bytes) => format!("stem:{}|bytes:{bytes}", canonical_gallery_stem(&item.path)),
            None => format!("path:{}", item.path.to_string_lossy().to_ascii_lowercase()),
        };

        if let Some(&idx) = seen.get(&key) {
            let existing_brain = is_brain_path(&out[idx].path);
            let candidate_brain = is_brain_path(&item.path);
            let prefer_candidate = (existing_brain && !candidate_brain)
                || (existing_brain == candidate_brain && item.modified_at > out[idx].modified_at);
            if prefer_candidate {
                out[idx] = item;
            }
        } else {
            seen.insert(key, out.len());
            out.push(item);
        }
    }
    out
}

/// Compact 2px dual-segment mini quota bar (5h left, Weekly right) inside Google & Claude top-bar telemetry pills.
fn draw_mini_quota_bar(
    c: &mut dyn Canvas,
    r: Rect,
    buckets: &[QuotaBucket],
    provider: Provider,
    p: &Palette,
) {
    if r.is_empty() {
        return;
    }
    let prov_buckets: Vec<&QuotaBucket> = buckets
        .iter()
        .filter(|b| b.provider == provider)
        .collect();
    let find = |needle: &str| {
        prov_buckets.iter().copied().find(|b| {
            b.window.eq_ignore_ascii_case(needle)
                || b.id.to_ascii_lowercase().contains(needle)
                || b.name.to_ascii_lowercase().contains(needle)
        })
    };
    let frac_color = |frac: f32| {
        if frac >= 0.50 {
            p.green
        } else if frac >= 0.20 {
            p.amber
        } else {
            p.red
        }
    };

    let b5 = find("5h").map(|b| b.remaining_fraction.clamp(0.0, 1.0) as f32);
    let bw = find("weekly").map(|b| b.remaining_fraction.clamp(0.0, 1.0) as f32);

    match (b5, bw) {
        (Some(f5), Some(fw)) => {
            let gap = 4.0;
            let seg_w = ((r.w - gap) * 0.5).max(1.0);
            for (i, frac) in [f5, fw].into_iter().enumerate() {
                let x = r.x + i as f32 * (seg_w + gap);
                let track = Rect::new(x, r.y, seg_w, r.h);
                c.fill_rect(track, p.bg);
                let fill_w = (seg_w * frac).max(if frac > 0.0 { 2.0 } else { 0.0 });
                if fill_w > 0.0 {
                    c.fill_rect(Rect::new(x, r.y, fill_w, r.h), frac_color(frac));
                }
            }
        }
        (Some(f), None) | (None, Some(f)) => {
            c.fill_rect(r, p.bg);
            let fill_w = (r.w * f).max(if f > 0.0 { 2.0 } else { 0.0 });
            if fill_w > 0.0 {
                c.fill_rect(Rect::new(r.x, r.y, fill_w, r.h), frac_color(f));
            }
        }
        (None, None) => {
            if let Some(first) = prov_buckets.first() {
                let f = first.remaining_fraction.clamp(0.0, 1.0) as f32;
                c.fill_rect(r, p.bg);
                let fill_w = (r.w * f).max(if f > 0.0 { 2.0 } else { 0.0 });
                if fill_w > 0.0 {
                    c.fill_rect(Rect::new(r.x, r.y, fill_w, r.h), frac_color(f));
                }
            } else {
                c.fill_rect(r, p.bg);
            }
        }
    }
}

/// Crisp rectangular stacked token breakdown bar (`in` blue, `out` emerald, `think` violet, `cache` amber).
fn draw_token_stacked_bar(c: &mut dyn Canvas, r: Rect, tok: &TokenUsage, p: &Palette) {
    if r.is_empty() {
        return;
    }
    c.fill_rect(r, p.bg);

    let cache = tok.cache_read + tok.cache_creation;
    let total = tok.input + tok.output + tok.thinking + cache;
    let inner = Rect::new(
        r.x + 1.0,
        r.y + 1.0,
        (r.w - 2.0).max(0.0),
        (r.h - 2.0).max(0.0),
    );
    if total > 0 && !inner.is_empty() {
        let active: Vec<(u64, Color)> = [
            (tok.input, p.google),
            (tok.output, p.green),
            (tok.thinking, Color::hex(0x9B8AFB)),
            (cache, p.amber),
        ]
        .into_iter()
        .filter(|(v, _)| *v > 0)
        .collect();

        let gap = 1.0_f32;
        let total_gaps = gap * active.len().saturating_sub(1) as f32;
        let avail = (inner.w - total_gaps).max(1.0);
        let mut x = inner.x;
        for (idx, (val, col)) in active.iter().enumerate() {
            let is_last = idx + 1 == active.len();
            let seg_w = if is_last {
                (inner.right() - x).max(0.0)
            } else {
                let raw = (avail * (*val as f32 / total as f32)).max(2.0);
                raw.min((inner.right() - x).max(0.0))
            };
            if seg_w > 0.0 {
                c.fill_rect(Rect::new(x, inner.y, seg_w, inner.h), *col);
                x += seg_w + gap;
            }
        }
    }

    // Crisp 1px rectangular steel frame (no rounded-vs-square clash)
    c.line(r.x, r.y + 0.5, r.right(), r.y + 0.5, p.line, 1.0);
    c.line(r.x, r.bottom() - 0.5, r.right(), r.bottom() - 0.5, p.line, 1.0);
    c.line(r.x + 0.5, r.y, r.x + 0.5, r.bottom(), p.line, 1.0);
    c.line(r.right() - 0.5, r.y, r.right() - 0.5, r.bottom(), p.line, 1.0);
}

/// Bar chart rendered through Hyperpane's `Canvas` with per-bar brand colors.
#[allow(clippy::too_many_arguments)]
fn draw_colored_bar_chart(
    c: &mut dyn Canvas,
    r: Rect,
    labels: &[String],
    values: &[f64],
    value_labels: &[String],
    colors: &[Color],
    axis_label: fn(f64) -> String,
    th: &hyperpane::Theme,
) {
    let (left, bottom, top) = (46.0, 24.0, 20.0);
    let plot = Rect::new(r.x + left, r.y + top, r.w - left - 4.0, r.h - top - bottom);
    if plot.is_empty() || values.is_empty() {
        return;
    }
    let max = values.iter().copied().fold(f64::MIN, f64::max).max(1e-9);
    let step = chart::nice_step(max / 4.0);
    let ticks = (max / step).ceil().max(1.0) as usize;
    let span = step * ticks as f64;
    let y_of = |v: f64| plot.bottom() - (v / span) as f32 * plot.h;

    for t in 0..=ticks {
        let v = step * t as f64;
        let y = y_of(v).round() + 0.5;
        if t > 0 {
            c.line(plot.x, y, plot.right(), y, th.grid, 1.0);
        }
        let label = text::shape(th.font_numeric, 11.0, &axis_label(v));
        c.draw_text(&label, plot.x - 8.0 - label.width, y + 4.0, th.muted);
    }

    let slot = plot.w / values.len() as f32;
    let bw = (slot * 0.52).min(56.0);
    for (i, &v) in values.iter().enumerate() {
        let x = plot.x + slot * i as f32 + (slot - bw) / 2.0;
        let y = y_of(v.max(0.0));
        let bar_color = colors.get(i).copied().unwrap_or(th.accent);
        c.save();
        c.clip_rect(Rect::new(x - 1.0, r.y, bw + 2.0, plot.bottom() - r.y));
        c.fill_round_rect(Rect::new(x, y, bw, plot.bottom() - y + 6.0), 1.5, bar_color);
        c.restore();
        if let Some(l) = value_labels.get(i) {
            let value = text::shape(th.font_numeric_strong, 11.5, l);
            c.draw_text(&value, x + (bw - value.width) / 2.0, y - 6.0, th.ink);
        }
        if let Some(l) = labels.get(i) {
            let label = text::shape(th.font, 12.0, l);
            c.draw_text(&label, x + (bw - label.width) / 2.0, plot.bottom() + 17.0, th.muted);
        }
    }
    c.line(
        plot.x,
        plot.bottom().round() + 0.5,
        plot.right(),
        plot.bottom().round() + 0.5,
        th.axis,
        1.0,
    );
}

fn draw_quota_gauges(
    c: &mut dyn Canvas,
    r: Rect,
    buckets: &[QuotaBucket],
    now: DateTime<Utc>,
    p: &Palette,
) {
    let f = fonts();
    if r.is_empty() {
        return;
    }
    if buckets.is_empty() {
        let run = text::shape(
            f.sans,
            13.0,
            "No cached Google quota yet — click Quota in the title bar to fetch live agy usage.",
        );
        c.draw_text(&run, r.x + 4.0, r.y + 26.0, p.muted);
        return;
    }

    let shown: Vec<&QuotaBucket> = buckets.iter().take(4).collect();
    let row_h = (r.h / shown.len() as f32).min(56.0).max(34.0);

    for (i, b) in shown.iter().enumerate() {
        let y = r.y + i as f32 * row_h;
        let frac = b.remaining_fraction.clamp(0.0, 1.0) as f32;
        let pct = (frac * 100.0).round() as u32;
        let reset = format_until(b.reset_time, now);

        let title = if b.name.is_empty() {
            format!("{} ({})", b.group, b.window)
        } else {
            format!("{} · {}", b.group, b.name)
        };
        let label_ink = match b.provider {
            Provider::Google => p.google,
            Provider::Anthropic => p.anthropic,
        };
        let label_run = text::shape(f.sans_med, 12.5, &title);
        c.draw_text(&label_run, r.x, y + 13.0, label_ink);

        let right_txt = match (&b.description, b.reset_time) {
            (Some(desc), Some(_)) if !desc.is_empty() => {
                format!("{pct}% · {desc} · resets {reset}")
            }
            (Some(desc), None) if !desc.is_empty() => {
                format!("{pct}% · {desc}")
            }
            _ => format!("{pct}% remaining · resets in {reset}"),
        };
        let right_run = text::shape(f.tab_med, 11.5, &right_txt);
        c.draw_text(&right_run, r.right() - right_run.width, y + 13.0, p.body);

        let bar_y = y + 20.0;
        let bar_h = 14.0;
        let track = Rect::new(r.x, bar_y, r.w, bar_h);
        c.fill_rect(track, p.bg);
        let fill_color = if frac >= 0.50 {
            p.green
        } else if frac >= 0.20 {
            p.amber
        } else {
            p.red
        };
        let fill_w = ((r.w - 2.0) * frac).max(if frac > 0.0 { 4.0 } else { 0.0 });
        if fill_w > 0.0 {
            c.fill_rect(Rect::new(r.x + 1.0, bar_y + 1.0, fill_w, bar_h - 2.0), fill_color);
        }
        c.line(track.x, track.y + 0.5, track.right(), track.y + 0.5, p.line, 1.0);
        c.line(track.x, track.bottom() - 0.5, track.right(), track.bottom() - 0.5, p.line, 1.0);
        c.line(track.x + 0.5, track.y, track.x + 0.5, track.bottom(), p.line, 1.0);
        c.line(track.right() - 0.5, track.y, track.right() - 0.5, track.bottom(), p.line, 1.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;
    use hearth_core::{
        BuildLock, Claim, ClaimOverlap, GalleryImage, MessagePreview, RepoGroup, TokenUsage,
    };
    use hyperpane::skia::render_offscreen;

    // Valid 1x1 red RGBA PNG (69 bytes)
    const TINY_PNG: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0xF8,
        0xCF, 0xC0, 0xF0, 0x1F, 0x00, 0x05, 0x00, 0x01, 0xFF, 0x89, 0x99, 0x3D, 0x1D, 0x00, 0x00,
        0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    fn sample_snapshot(png_path: PathBuf) -> WorkspaceSnapshot {
        let now = Utc::now();
        let g_session = SessionRecord {
            id: "agy-1111-2222-3333".into(),
            provider: Provider::Google,
            model: "Gemini 4 Neon (High) + Nano Banana".into(),
            title: "Generate Moncada tree sprites".into(),
            repo: "parrots".into(),
            cwd: Some(PathBuf::from(r"D:\code\parrots")),
            branch: Some("main".into()),
            status: SessionStatus::Answering,
            last_role: "assistant".into(),
            last_message: format!("Generated {}", png_path.display()),
            recent_messages: vec![
                MessagePreview {
                    role: "user".into(),
                    text: "Generate tree sprite for Moncada plaza".into(),
                    timestamp: Some(now - Duration::seconds(20)),
                    tool_name: None,
                },
                MessagePreview {
                    role: "tool".into(),
                    text: "Calling image-generator for Moncada plaza".into(),
                    timestamp: Some(now - Duration::seconds(12)),
                    tool_name: Some("image-generator".into()),
                },
                MessagePreview {
                    role: "assistant".into(),
                    text: format!("Saved crisp sprite at {}", png_path.display()),
                    timestamp: Some(now - Duration::seconds(4)),
                    tool_name: None,
                },
            ],
            started_at: Some(now - Duration::minutes(4)),
            updated_at: Some(now - Duration::seconds(4)),
            last_turn_secs: Some(12.4),
            active_secs: 190.0,
            turn_count: 3,
            tokens: TokenUsage {
                input: 18_000,
                output: 3_200,
                thinking: 4_500,
                cache_read: 16_400,
                cache_creation: 0,
            },
            images: vec![png_path.clone()],
            source_path: None,
            is_subagent: false,
            pending_questions: Vec::new(),
            archived: false,
            pinned: false,
            notes: String::new(),
            parent_session_id: None,
        };

        let a_session = SessionRecord {
            id: "claude-9999-8888-7777".into(),
            provider: Provider::Anthropic,
            model: "claude-opus-4-6".into(),
            title: "Wire foliage wind shader".into(),
            repo: "parrots".into(),
            cwd: Some(PathBuf::from(r"D:\code\parrots")),
            branch: Some("master".into()),
            status: SessionStatus::ToolUse("Edit".into()),
            last_role: "tool".into(),
            last_message: "Calling Edit on crates/world/src/trees.rs".into(),
            recent_messages: vec![MessagePreview {
                role: "tool".into(),
                text: "Tool: Edit".into(),
                timestamp: Some(now - Duration::seconds(2)),
                tool_name: Some("Edit".into()),
            }],
            started_at: Some(now - Duration::minutes(8)),
            updated_at: Some(now - Duration::seconds(2)),
            last_turn_secs: Some(6.8),
            active_secs: 245.0,
            turn_count: 5,
            tokens: TokenUsage {
                input: 24_000,
                output: 4_100,
                thinking: 0,
                cache_read: 62_000,
                cache_creation: 1_500,
            },
            images: Vec::new(),
            source_path: None,
            is_subagent: false,
            pending_questions: Vec::new(),
            archived: false,
            pinned: false,
            notes: String::new(),
            parent_session_id: None,
        };

        let claim_a = Claim {
            id: "clm-100001".into(),
            repo: "parrots".into(),
            area: "crates/world".into(),
            provider: Provider::Anthropic,
            session_id: Some(a_session.id.clone()),
            purpose: "foliage wind shader".into(),
            created_at: now - Duration::minutes(10),
        };
        let claim_b = Claim {
            id: "clm-100002".into(),
            repo: "parrots".into(),
            area: "crates/world/src/trees.rs".into(),
            provider: Provider::Google,
            session_id: Some(g_session.id.clone()),
            purpose: "tree sprites".into(),
            created_at: now - Duration::minutes(3),
        };

        WorkspaceSnapshot {
            generated_at: now,
            repos: vec![RepoGroup {
                name: "parrots".into(),
                path: Some(PathBuf::from(r"D:\code\parrots")),
                google_sessions: vec![g_session.clone()],
                anthropic_sessions: vec![a_session.clone()],
                claims: vec![claim_a.clone(), claim_b.clone()],
                google_tokens: g_session.tokens,
                anthropic_tokens: a_session.tokens,
                active_google: 1,
                active_anthropic: 1,
            }],
            all_sessions: vec![g_session, a_session],
            quota: vec![
                QuotaBucket {
                    provider: Provider::Google,
                    group: "Gemini Models".into(),
                    id: "gemini-5h".into(),
                    name: "Five Hour Limit Remaining".into(),
                    window: "5h".into(),
                    remaining_fraction: 0.66,
                    reset_time: Some(now + Duration::minutes(72)),
                    description: None,
                },
                QuotaBucket {
                    provider: Provider::Google,
                    group: "Gemini Models".into(),
                    id: "gemini-weekly".into(),
                    name: "Weekly Limit Remaining".into(),
                    window: "weekly".into(),
                    remaining_fraction: 0.93,
                    reset_time: Some(now + Duration::days(6)),
                    description: None,
                },
            ],
            claims: vec![claim_a, claim_b],
            overlaps: vec![ClaimOverlap {
                repo: "parrots".into(),
                claim_a: "clm-100001".into(),
                area_a: "crates/world".into(),
                provider_a: Provider::Anthropic,
                claim_b: "clm-100002".into(),
                area_b: "crates/world/src/trees.rs".into(),
                provider_b: Provider::Google,
            }],
            build_lock: Some(BuildLock {
                holder: "hearth-desktop".into(),
                provider: Some(Provider::Anthropic),
                repo: "parrots".into(),
                command: "cargo test".into(),
                pid: std::process::id(),
                acquired_at: now - Duration::seconds(18),
            }),
            ledger_runs: Vec::new(),
            gallery: vec![
                GalleryImage {
                    path: png_path,
                    name: "p1_tree.png".into(),
                    repo: "parrots".into(),
                    provider: Provider::Google,
                    session_id: "agy-1111-2222-3333".into(),
                    prompt: "Generate Moncada tree sprites".into(),
                    modified_at: Some(now - Duration::seconds(5)),
                },
                GalleryImage {
                    path: PathBuf::from(r"D:\code\nonexistent_preview_missing.png"),
                    name: "missing.png".into(),
                    repo: "parrots".into(),
                    provider: Provider::Google,
                    session_id: "agy-1111-2222-3333".into(),
                    prompt: "Missing fallback test".into(),
                    modified_at: Some(now - Duration::minutes(2)),
                },
            ],
        }
    }

    #[test]
    fn focus_view_builds_and_renders_offscreen() {
        let png = std::env::temp_dir().join("hearth_desktop_test_focus.png");
        std::fs::write(&png, TINY_PNG).expect("write test png");
        let (mut ui, mut ids, mut state) = build(sample_snapshot(png.clone()));
        ui.size = (1420.0, 860.0);

        // Startup view is Focus with Right Auxiliary Pane open
        assert_eq!(state.view, ViewMode::Focus);
        assert!(state.show_aux_pane);
        assert!(ui.nodes[ids.view_focus].visible);
        assert!(ui.nodes[ids.aux_pane].visible);
        assert!(ui.nodes[ids.sidebar_threads_section].visible);
        assert_eq!(ids.thread_rows.len(), 2);

        let (_ms, pm_open) = render_offscreen(&mut ui, 1420, 860, 1.0);
        assert_eq!((pm_open.width(), pm_open.height()), (1420, 860));

        // Collapse Right Auxiliary Pane via Ctrl+B toggle and render again
        state.toggle_aux_pane(&mut ui, &ids);
        assert!(!state.show_aux_pane);
        assert!(!ui.nodes[ids.aux_pane].visible);
        assert!(!ui.nodes[ids.aux_divider].visible);
        let (_ms, pm_collapsed) = render_offscreen(&mut ui, 1420, 860, 1.0);
        assert_ne!(pm_open.data(), pm_collapsed.data());

        // Re-open aux pane + verify live streaming card at bottom of Focus feed
        state.toggle_aux_pane(&mut ui, &ids);
        assert!(state.show_aux_pane);
        let mut run = ActiveRun::new(
            Provider::Google,
            "parrots".into(),
            Some("agy-1111-2222-3333".into()),
            hearth_core::RunControl::new(),
        );
        run.push_text("Streaming response chunk…");
        let (_run_tx, run_rx) = mpsc::channel();
        state.runs.start(run, run_rx);
        state.refresh_banner(&mut ui, &ids);
        state.refresh_inspector(&mut ui, &mut ids);
        let (_ms, _) = render_offscreen(&mut ui, 1420, 860, 1.0);
        let _ = std::fs::remove_file(png);
    }

    #[test]
    fn fleet_view_builds_and_renders_offscreen() {
        let png = std::env::temp_dir().join("hearth_desktop_test_fleet.png");
        std::fs::write(&png, TINY_PNG).expect("write test png");
        let (mut ui, mut ids, mut state) = build(sample_snapshot(png.clone()));
        ui.size = (1420.0, 860.0);

        state.switch_view(&mut ui, &mut ids, ViewMode::Fleet);
        assert_eq!(state.view, ViewMode::Fleet);
        assert!(ui.nodes[ids.view_fleet].visible);
        assert!(!ui.nodes[ids.view_focus].visible);
        assert!(!ui.nodes[ids.sidebar_threads_section].visible);
        assert!(!ui.nodes[ids.btn_toggle_aux].visible);
        assert_eq!(ids.session_cards.len(), 2);

        let (_ms, pm) = render_offscreen(&mut ui, 1420, 860, 1.0);
        assert_eq!((pm.width(), pm.height()), (1420, 860));

        // Provider filters cleanly switch split columns in Fleet view
        state.set_provider_filter(&mut ui, &mut ids, ProviderFilter::Google);
        let (_ms, _) = render_offscreen(&mut ui, 1420, 860, 1.0);
        state.set_provider_filter(&mut ui, &mut ids, ProviderFilter::Anthropic);
        let (_ms, _) = render_offscreen(&mut ui, 1420, 860, 1.0);
        state.set_provider_filter(&mut ui, &mut ids, ProviderFilter::Both);
        let (_ms, _) = render_offscreen(&mut ui, 1420, 860, 1.0);
        let _ = std::fs::remove_file(png);
    }

    #[test]
    fn open_session_in_focus_jumps_from_fleet_to_focus() {
        let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
        state.switch_view(&mut ui, &mut ids, ViewMode::Fleet);
        assert_eq!(state.view, ViewMode::Fleet);
        assert_eq!(ids.session_cards.len(), 4);

        state.open_session_in_focus(&mut ui, &mut ids, "claude-parrots-0003".into());
        assert_eq!(state.view, ViewMode::Focus);
        assert!(ui.nodes[ids.view_focus].visible);
        assert!(!ui.nodes[ids.view_fleet].visible);
        assert_eq!(
            state.selected_session_id.as_deref(),
            Some("claude-parrots-0003")
        );
        assert_eq!(ui.nodes[ids.insp_model].text(), "claude-opus-4-6");
        assert!(ui.nodes[ids.btn_handoff].text().contains("Handoff → Gemini"));
    }

    #[test]
    fn select_next_and_prev_session_cycles_filtered_sessions() {
        let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
        assert_eq!(
            state.selected_session_id.as_deref(),
            Some("agy-parrots-0001")
        );

        assert_eq!(
            state.select_next_session(&mut ui, &mut ids).as_deref(),
            Some("agy-lore-0002")
        );
        assert_eq!(
            state.select_next_session(&mut ui, &mut ids).as_deref(),
            Some("claude-parrots-0003")
        );
        assert_eq!(
            state.select_next_session(&mut ui, &mut ids).as_deref(),
            Some("claude-scratch-0004")
        );
        // Wraps around to start
        assert_eq!(
            state.select_next_session(&mut ui, &mut ids).as_deref(),
            Some("agy-parrots-0001")
        );
        // Prev wraps around to end
        assert_eq!(
            state.select_prev_session(&mut ui, &mut ids).as_deref(),
            Some("claude-scratch-0004")
        );

        // Respects active filters (e.g. search)
        state.set_search_query(&mut ui, &mut ids, "nonexistent_xyz".into());
        assert!(state.select_next_session(&mut ui, &mut ids).is_none());
        assert!(state.select_prev_session(&mut ui, &mut ids).is_none());
    }

    #[test]
    fn aux_pane_artifacts_and_coordination_populate_for_selected_session() {
        let png = std::env::temp_dir().join("hearth_desktop_test_aux.png");
        std::fs::write(&png, TINY_PNG).expect("write test png");
        let (ui, ids, state) = build(sample_snapshot(png.clone()));

        assert_eq!(ui.nodes[ids.aux_tokens_total].text(), "42.1k tok");
        assert_eq!(ui.nodes[ids.aux_tok_in].text(), "In 18.0k");
        assert_eq!(ui.nodes[ids.aux_tok_out].text(), "Out 3.2k");
        assert_eq!(ui.nodes[ids.aux_tok_think].text(), "Think 4.5k");
        assert_eq!(ui.nodes[ids.aux_tok_cache].text(), "Cache 16.4k");
        assert_eq!(ui.nodes[ids.aux_lock_badge].text(), "LOCKED");
        assert_eq!(ui.nodes[ids.aux_artifacts_count].text(), "2");
        assert!(state.thumbs.get(&png).and_then(|o| o.as_ref()).is_some());

        let _ = std::fs::remove_file(png);
    }

    #[test]
    fn claims_view_builds_and_renders_offscreen() {
        let png = std::env::temp_dir().join("hearth_desktop_test_claims.png");
        std::fs::write(&png, TINY_PNG).expect("write test png");
        let (mut ui, mut ids, mut state) = build(sample_snapshot(png.clone()));
        ui.size = (1366.0, 820.0);

        state.switch_view(&mut ui, &mut ids, ViewMode::Claims);
        assert!(ui.nodes[ids.view_claims].visible);
        assert!(ui.nodes[ids.claims_overlap_banner].visible);
        assert_eq!(ids.claim_release_buttons.len(), 2);

        let (_ms, pm) = render_offscreen(&mut ui, 1366, 820, 1.0);
        assert_eq!(pm.width(), 1366);
        let _ = std::fs::remove_file(png);
    }

    #[test]
    fn gallery_view_builds_and_renders_offscreen() {
        let png = std::env::temp_dir().join("hearth_desktop_test_gallery.png");
        std::fs::write(&png, TINY_PNG).expect("write test png");
        let (mut ui, mut ids, mut state) = build(sample_snapshot(png.clone()));
        ui.size = (1366.0, 820.0);

        state.switch_view(&mut ui, &mut ids, ViewMode::Gallery);
        assert!(ui.nodes[ids.view_gallery].visible);
        assert_eq!(ids.gallery_open_buttons.len(), 2);
        assert!(state.thumbs.get(&png).and_then(|o| o.as_ref()).is_some());

        let (_ms, pm) = render_offscreen(&mut ui, 1366, 820, 1.0);
        assert_eq!(pm.width(), 1366);
        let _ = std::fs::remove_file(png);
    }

    #[test]
    fn charts_view_builds_and_renders_offscreen() {
        let png = std::env::temp_dir().join("hearth_desktop_test_charts.png");
        std::fs::write(&png, TINY_PNG).expect("write test png");
        let (mut ui, mut ids, mut state) = build(sample_snapshot(png.clone()));
        ui.size = (1366.0, 820.0);

        state.switch_view(&mut ui, &mut ids, ViewMode::Charts);
        assert!(ui.nodes[ids.view_charts].visible);

        let (_ms, pm) = render_offscreen(&mut ui, 1366, 820, 1.0);
        assert_eq!(pm.width(), 1366);
        let _ = std::fs::remove_file(png);
    }

    // Minimal valid 1x1 baseline grayscale JPEG (160 bytes)
    const TINY_JPEG: &[u8] = &[
        0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, 0x4A, 0x46, 0x49, 0x46, 0x00, 0x01, 0x01, 0x01, 0x00,
        0x48, 0x00, 0x48, 0x00, 0x00, 0xFF, 0xDB, 0x00, 0x43, 0x00, 0x03, 0x02, 0x02, 0x03, 0x02,
        0x02, 0x03, 0x03, 0x03, 0x03, 0x04, 0x03, 0x03, 0x04, 0x05, 0x08, 0x05, 0x05, 0x04, 0x04,
        0x05, 0x0A, 0x07, 0x07, 0x06, 0x08, 0x0C, 0x0A, 0x0C, 0x0C, 0x0B, 0x0A, 0x0B, 0x0B, 0x0D,
        0x0E, 0x12, 0x10, 0x0D, 0x0E, 0x11, 0x0E, 0x0B, 0x0B, 0x10, 0x16, 0x10, 0x11, 0x13, 0x14,
        0x15, 0x15, 0x15, 0x0C, 0x0F, 0x17, 0x18, 0x16, 0x14, 0x18, 0x12, 0x14, 0x15, 0x14, 0xFF,
        0xC0, 0x00, 0x0B, 0x08, 0x00, 0x01, 0x00, 0x01, 0x01, 0x01, 0x11, 0x00, 0xFF, 0xC4, 0x00,
        0x14, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x09, 0xFF, 0xC4, 0x00, 0x14, 0x10, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xFF, 0xDA, 0x00,
        0x08, 0x01, 0x01, 0x00, 0x00, 0x3F, 0x00, 0x37, 0xFF, 0xD9,
    ];

    fn make_session(
        id: &str,
        provider: Provider,
        repo: &str,
        model: &str,
        title: &str,
        last_message: &str,
        status: SessionStatus,
        age_secs: i64,
    ) -> SessionRecord {
        let now = Utc::now();
        SessionRecord {
            id: id.into(),
            provider,
            model: model.into(),
            title: title.into(),
            repo: repo.into(),
            cwd: Some(PathBuf::from(format!(r"D:\code\{repo}"))),
            branch: Some("main".into()),
            status,
            last_role: "assistant".into(),
            last_message: last_message.into(),
            recent_messages: vec![MessagePreview {
                role: "assistant".into(),
                text: last_message.into(),
                timestamp: Some(now - Duration::seconds(age_secs)),
                tool_name: None,
            }],
            started_at: Some(now - Duration::minutes(10)),
            updated_at: Some(now - Duration::seconds(age_secs)),
            last_turn_secs: Some(4.2),
            active_secs: 60.0,
            turn_count: 2,
            tokens: TokenUsage {
                input: 4_000,
                output: 1_200,
                thinking: 0,
                cache_read: 8_000,
                cache_creation: 500,
            },
            images: Vec::new(),
            source_path: None,
            is_subagent: false,
            pending_questions: Vec::new(),
            archived: false,
            pinned: false,
            notes: String::new(),
            parent_session_id: None,
        }
    }

    fn multi_repo_snapshot() -> WorkspaceSnapshot {
        let now = Utc::now();
        let g1 = make_session(
            "agy-parrots-0001",
            Provider::Google,
            "parrots",
            "Gemini 4 Neon",
            "Paint plaza foliage",
            "Rendered Moncada trees",
            SessionStatus::Answering,
            5,
        );
        let g2 = make_session(
            "agy-lore-0002",
            Provider::Google,
            "lore",
            "Gemini 3 Pro",
            "Audit search ranking",
            "Updated BM25 weights",
            SessionStatus::Idle,
            120,
        );
        let a1 = make_session(
            "claude-parrots-0003",
            Provider::Anthropic,
            "parrots",
            "claude-opus-4-6",
            "Fix wind shader",
            "Edited crates/world/src/wind.rs",
            SessionStatus::ToolUse("Edit".into()),
            3,
        );
        let a2 = make_session(
            "claude-scratch-0004",
            Provider::Anthropic,
            "scratch-tmp",
            "claude-sonnet-4-6",
            "Quick regex test",
            "Verified capture group",
            SessionStatus::Idle,
            300,
        );

        WorkspaceSnapshot {
            generated_at: now,
            repos: vec![
                RepoGroup {
                    name: "parrots".into(),
                    path: Some(PathBuf::from(r"D:\code\parrots")),
                    google_sessions: vec![g1.clone()],
                    anthropic_sessions: vec![a1.clone()],
                    claims: Vec::new(),
                    google_tokens: g1.tokens,
                    anthropic_tokens: a1.tokens,
                    active_google: 1,
                    active_anthropic: 1,
                },
                RepoGroup {
                    name: "lore".into(),
                    path: Some(PathBuf::from(r"D:\code\lore")),
                    google_sessions: vec![g2.clone()],
                    anthropic_sessions: Vec::new(),
                    claims: Vec::new(),
                    google_tokens: g2.tokens,
                    anthropic_tokens: TokenUsage::default(),
                    active_google: 0,
                    active_anthropic: 0,
                },
                RepoGroup {
                    name: "scratch-tmp".into(),
                    path: None,
                    google_sessions: Vec::new(),
                    anthropic_sessions: vec![a2.clone()],
                    claims: Vec::new(),
                    google_tokens: TokenUsage::default(),
                    anthropic_tokens: a2.tokens,
                    active_google: 0,
                    active_anthropic: 0,
                },
                RepoGroup {
                    name: "downloads".into(),
                    path: None,
                    google_sessions: Vec::new(),
                    anthropic_sessions: Vec::new(),
                    claims: Vec::new(),
                    google_tokens: TokenUsage::default(),
                    anthropic_tokens: TokenUsage::default(),
                    active_google: 0,
                    active_anthropic: 0,
                },
            ],
            all_sessions: vec![g1, g2, a1, a2],
            quota: Vec::new(),
            claims: Vec::new(),
            overlaps: Vec::new(),
            build_lock: None,
            ledger_runs: Vec::new(),
            gallery: Vec::new(),
        }
    }

    #[test]
    fn all_five_vector_logos_render_non_background_pixels() {
        let bg = Color::hex(0x050608);
        let p = DARK;
        let logos: Vec<(&str, Rc<dyn Fn(&mut dyn Canvas, Rect)>)> = vec![
            ("draw_hearth_emblem", Rc::new(move |c, r| draw_hearth_emblem(c, r, &p))),
            ("draw_antigravity_logo", Rc::new(|c, r| draw_antigravity_logo(c, r))),
            ("draw_claude_logo", Rc::new(|c, r| draw_claude_logo(c, r))),
            ("draw_google_g", Rc::new(|c, r| draw_google_g(c, r))),
            ("draw_gemini_spark", Rc::new(|c, r| draw_gemini_spark(c, r))),
            ("draw_claude_burst", Rc::new(|c, r| draw_claude_burst(c, r))),
        ];

        for (name, draw_fn) in logos {
            let mut th = theme_for(&p);
            th.bg = bg;
            let mut ui = Ui::new(th);
            ui.custom(ui.root, draw_fn, Style::new().size(48.0, 48.0));
            let (_ms, pm) = render_offscreen(&mut ui, 48, 48, 1.0);
            let non_bg = pm
                .data()
                .chunks_exact(4)
                .filter(|px| px[0] != bg.r || px[1] != bg.g || px[2] != bg.b)
                .count();
            assert!(
                non_bg >= 120,
                "{name} expected >=120 drawn pixels on 48x48 canvas, got {non_bg}"
            );
        }
    }

    #[test]
    fn live_search_filters_focus_threads_and_fleet_columns_and_clears_cleanly() {
        let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
        assert_eq!(ids.thread_rows.len(), 4);
        assert!(!ui.nodes[ids.btn_search_clear].visible);

        // Filter Focus sidebar threads
        state.set_search_query(&mut ui, &mut ids, "parrots".into());
        assert!(ui.nodes[ids.btn_search_clear].visible);
        assert_eq!(ids.thread_rows.len(), 2);

        // Switch to Fleet and verify split columns match the same live search
        state.switch_view(&mut ui, &mut ids, ViewMode::Fleet);
        assert_eq!(ids.session_cards.len(), 2);

        state.set_search_query(&mut ui, &mut ids, "gemini 3".into());
        assert_eq!(ids.session_cards.len(), 1);
        assert_eq!(ids.session_cards[0].1, "agy-lore-0002");

        state.set_search_query(&mut ui, &mut ids, "wind shader".into());
        assert_eq!(ids.session_cards.len(), 1);
        assert_eq!(ids.session_cards[0].1, "claude-parrots-0003");

        state.set_search_query(&mut ui, &mut ids, "bm25".into());
        assert_eq!(ids.session_cards.len(), 1);
        assert_eq!(ids.session_cards[0].1, "agy-lore-0002");

        // Clear restores all sessions and hides Clear button
        state.set_search_query(&mut ui, &mut ids, String::new());
        assert!(!ui.nodes[ids.btn_search_clear].visible);
        assert_eq!(ids.session_cards.len(), 4);
    }

    #[test]
    fn active_only_toggle_filters_and_restores_sessions() {
        let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
        assert!(!state.active_only);
        assert_eq!(ids.thread_rows.len(), 4);

        state.set_active_only(&mut ui, &mut ids, true);
        assert!(state.active_only);
        assert_eq!(ids.thread_rows.len(), 2);

        state.switch_view(&mut ui, &mut ids, ViewMode::Fleet);
        assert_eq!(ids.session_cards.len(), 2);
        let card_ids: Vec<&str> = ids.session_cards.iter().map(|(_, id)| id.as_str()).collect();
        assert!(card_ids.contains(&"agy-parrots-0001"));
        assert!(card_ids.contains(&"claude-parrots-0003"));

        state.set_active_only(&mut ui, &mut ids, false);
        assert!(!state.active_only);
        assert_eq!(ids.session_cards.len(), 4);
    }

    #[test]
    fn provider_filter_toggles_column_visibility() {
        let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
        state.switch_view(&mut ui, &mut ids, ViewMode::Fleet);
        assert!(ui.nodes[ids.col_google].visible);
        assert!(ui.nodes[ids.col_anthropic].visible);
        assert!(ui.nodes[ids.col_divider].visible);

        state.set_provider_filter(&mut ui, &mut ids, ProviderFilter::Google);
        assert!(ui.nodes[ids.col_google].visible);
        assert!(!ui.nodes[ids.col_anthropic].visible);
        assert!(!ui.nodes[ids.col_divider].visible);

        state.set_provider_filter(&mut ui, &mut ids, ProviderFilter::Anthropic);
        assert!(!ui.nodes[ids.col_google].visible);
        assert!(ui.nodes[ids.col_anthropic].visible);
        assert!(!ui.nodes[ids.col_divider].visible);

        state.set_provider_filter(&mut ui, &mut ids, ProviderFilter::Both);
        assert!(ui.nodes[ids.col_google].visible);
        assert!(ui.nodes[ids.col_anthropic].visible);
        assert!(ui.nodes[ids.col_divider].visible);
    }

    #[test]
    fn repo_filter_and_other_repos_grouping_toggle() {
        assert!(!is_other_repo("parrots"));
        assert!(!is_other_repo("lore"));
        assert!(is_other_repo("scratch-tmp"));
        assert!(is_other_repo("local_test"));
        assert!(is_other_repo("downloads"));
        assert!(is_other_repo("ask"));
        assert!(is_other_repo("(unassigned)"));

        let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
        assert!(!state.show_other_repos);
        assert!(ui.nodes[ids.btn_toggle_other_repos].visible);
        assert_eq!(ids.repo_buttons.len(), 3);
        assert!(ui.nodes[ids.btn_toggle_other_repos]
            .text()
            .contains("Show Scratch / Other (2)"));

        state.toggle_show_other_repos(&mut ui, &mut ids);
        assert!(state.show_other_repos);
        assert_eq!(ids.repo_buttons.len(), 5);
        assert!(ui.nodes[ids.btn_toggle_other_repos]
            .text()
            .contains("Hide Scratch / Other (2)"));

        state.set_repo_filter(&mut ui, &mut ids, Some("parrots".into()));
        assert_eq!(ids.thread_rows.len(), 2);

        state.set_repo_filter(&mut ui, &mut ids, None);
        assert_eq!(ids.thread_rows.len(), 4);
    }

    #[test]
    fn selecting_session_updates_inspector_target_and_handoff_label() {
        let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());

        // Select Google session -> Handoff targets Claude
        state.select_session(&mut ui, &mut ids, "agy-parrots-0001".into());
        assert_eq!(state.selected_session_id.as_deref(), Some("agy-parrots-0001"));
        assert!(ui.nodes[ids.btn_handoff].text().contains("Handoff → Claude"));
        let target_g = ui.nodes[ids.insp_target_label].text().to_string();
        assert!(target_g.contains("Replying to: parrots"), "got {target_g}");
        assert!(target_g.contains("Gemini 4 Neon"), "got {target_g}");
        assert!(target_g.contains("agy-parr"), "got {target_g}");

        // Select Anthropic session -> Handoff targets Gemini
        state.select_session(&mut ui, &mut ids, "claude-parrots-0003".into());
        assert_eq!(state.selected_session_id.as_deref(), Some("claude-parrots-0003"));
        assert!(ui.nodes[ids.btn_handoff].text().contains("Handoff → Gemini"));
        let target_a = ui.nodes[ids.insp_target_label].text().to_string();
        assert!(target_a.contains("Replying to: parrots"), "got {target_a}");
        assert!(target_a.contains("claude-opus-4-6"), "got {target_a}");

        // Clear selection -> fallback target & handoff label
        state.selected_session_id = None;
        state.refresh_inspector(&mut ui, &mut ids);
        assert!(ui.nodes[ids.btn_handoff].text().contains("Handoff → Other"));
        assert!(ui.nodes[ids.insp_target_label]
            .text()
            .starts_with("Starting new session in "));
    }

    #[test]
    fn triage_strip_visibility_and_jump_to_active() {
        let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
        assert!(ui.nodes[ids.triage_strip].visible);
        assert!(ui.nodes[ids.triage_text].text().contains("2 active"));

        state.set_repo_filter(&mut ui, &mut ids, Some("lore".into()));
        let jumped = state.jump_to_most_urgent(&mut ui, &mut ids);
        assert_eq!(jumped.as_deref(), Some("claude-parrots-0003"));
        assert_eq!(state.selected_session_id.as_deref(), Some("claude-parrots-0003"));
        assert!(state.selected_repo.is_none());
        assert_eq!(state.view, ViewMode::Focus);

        let mut calm = multi_repo_snapshot();
        for s in &mut calm.all_sessions {
            s.status = SessionStatus::Idle;
        }
        calm.overlaps.clear();
        state.apply_snapshot(&mut ui, &mut ids, calm);
        assert!(!ui.nodes[ids.triage_strip].visible);
        assert!(!ui.nodes[ids.triage_divider].visible);
    }

    #[test]
    fn decode_image_any_handles_png_jpeg_and_corrupt_fallback() {
        let png_img = decode_image_any(Path::new("sprite.png"), TINY_PNG).expect("valid 1x1 PNG");
        assert_eq!((png_img.width, png_img.height), (1, 1));

        let jpg_img =
            decode_image_any(Path::new("photo.jpg"), TINY_JPEG).expect("valid 1x1 baseline JPEG");
        assert_eq!((jpg_img.width, jpg_img.height), (1, 1));
        assert_eq!(jpg_img.rgba.len(), 4);

        assert!(decode_image_any(Path::new("broken.png"), b"not a png").is_none());
        assert!(decode_image_any(Path::new("broken.jpeg"), b"not a jpeg").is_none());

        let (mut _ui, _ids, mut state) = build(empty_snapshot());
        let missing = PathBuf::from(r"D:\code\definitely_missing_hearth_test_image.png");
        state.load_thumbnail(&missing);
        assert!(state.thumbs.get(&missing).is_some_and(|v| v.is_none()));
    }

    #[test]
    fn gallery_deduplication_prefers_canonical_non_brain_path() {
        let base = std::env::temp_dir().join(format!("hearth_dedup_{}", std::process::id()));
        let brain_dir = base.join("brain").join("session-123");
        let nano_dir = base.join("nano");
        std::fs::create_dir_all(&brain_dir).expect("mkdir brain");
        std::fs::create_dir_all(&nano_dir).expect("mkdir nano");

        let brain_copy = brain_dir.join("roof_tile_1760000000000.png");
        let canon_copy = nano_dir.join("roof_tile.png");
        std::fs::write(&brain_copy, TINY_PNG).expect("write brain copy");
        std::fs::write(&canon_copy, TINY_PNG).expect("write canon copy");

        assert_eq!(canonical_gallery_stem(&brain_copy), "roof_tile");
        assert_eq!(canonical_gallery_stem(&canon_copy), "roof_tile");

        let now = Utc::now();
        let make_img = |path: PathBuf, name: &str| GalleryImage {
            path,
            name: name.into(),
            repo: "parrots".into(),
            provider: Provider::Google,
            session_id: "agy-1".into(),
            prompt: "Roof texture".into(),
            modified_at: Some(now),
        };

        let res1 = deduplicate_gallery(vec![
            make_img(brain_copy.clone(), "roof_tile_1760000000000.png"),
            make_img(canon_copy.clone(), "roof_tile.png"),
        ]);
        assert_eq!(res1.len(), 1);
        assert_eq!(res1[0].path, canon_copy);

        let res2 = deduplicate_gallery(vec![
            make_img(canon_copy.clone(), "roof_tile.png"),
            make_img(brain_copy.clone(), "roof_tile_1760000000000.png"),
        ]);
        assert_eq!(res2.len(), 1);
        assert_eq!(res2[0].path, canon_copy);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn format_quota_summary_and_compact_variants() {
        let now = Utc::now();
        assert_eq!(
            format_quota_summary(&[], now),
            "Quota: click Quota to refresh"
        );
        assert_eq!(format_quota_compact(&[]), "Quota --");

        let b5 = QuotaBucket {
            provider: Provider::Google,
            group: "Gemini".into(),
            id: "gemini-5h".into(),
            name: "Five Hour".into(),
            window: "5h".into(),
            remaining_fraction: 0.72,
            reset_time: Some(now + Duration::minutes(45)),
            description: None,
        };
        let bw = QuotaBucket {
            provider: Provider::Google,
            group: "Gemini".into(),
            id: "gemini-weekly".into(),
            name: "Weekly".into(),
            window: "weekly".into(),
            remaining_fraction: 0.88,
            reset_time: Some(now + Duration::days(3)),
            description: None,
        };

        let s5 = format_quota_summary(std::slice::from_ref(&b5), now);
        assert!(s5.starts_with("5h 72% ("), "got {s5}");

        let sw = format_quota_summary(std::slice::from_ref(&bw), now);
        assert_eq!(sw, "Wk 88%");

        let both = format_quota_summary(&[b5.clone(), bw.clone()], now);
        assert!(both.contains("5h 72% (") && both.contains(" · Wk 88%"), "got {both}");

        assert_eq!(format_quota_compact(&[b5, bw]), "5h 72% · Wk 88%");
    }

    #[test]
    fn theme_provider_and_status_colors_all_variants() {
        let p = DARK;
        let (g_ink, g_bg, g_hov) = provider_colors(Provider::Google, &p);
        let (a_ink, a_bg, a_hov) = provider_colors(Provider::Anthropic, &p);
        assert_eq!(g_ink, p.google);
        assert_eq!(g_bg, p.google_soft);
        assert_eq!(g_hov, p.google_hover);
        assert_eq!(a_ink, p.anthropic);
        assert_eq!(a_bg, p.anthropic_soft);
        assert_eq!(a_hov, p.anthropic_hover);
        assert_ne!(g_ink, a_ink);

        assert_eq!(status_colors(&SessionStatus::Answering, &p), (p.green, p.green_bg));
        assert_eq!(
            status_colors(&SessionStatus::ToolUse("Bash".into()), &p),
            (p.amber, p.amber_bg)
        );
        assert_eq!(
            status_colors(&SessionStatus::Waiting, &p),
            (p.ember_bright, p.ember_soft)
        );
        assert_eq!(status_colors(&SessionStatus::Idle, &p), (p.muted, p.idle_bg));
        assert_eq!(
            status_colors(&SessionStatus::Error("boom".into()), &p),
            (p.red, p.red_bg)
        );
    }

    #[test]
    fn hidpi_all_views_and_partial_repaint_equals_full_repaint() {
        let png = std::env::temp_dir().join("hearth_desktop_test_hidpi.png");
        std::fs::write(&png, TINY_PNG).expect("write test png");
        let (mut ui, mut ids, mut state) = build(sample_snapshot(png.clone()));

        let (w, h, scale) = (1024u32, 640u32, 1.5f32);
        ui.size = (w as f32 / scale, h as f32 / scale);

        for mode in [
            ViewMode::Focus,
            ViewMode::Fleet,
            ViewMode::Gallery,
            ViewMode::Claims,
            ViewMode::Charts,
            ViewMode::Settings,
        ] {
            state.switch_view(&mut ui, &mut ids, mode);
            let (_ms, pm) = render_offscreen(&mut ui, w, h, scale);
            assert_eq!((pm.width(), pm.height()), (w, h));
            assert!(pm.data().iter().any(|&b| b != 0));
        }

        // Verify partial repaint (repaint_damage) matches full repaint after localized update
        state.switch_view(&mut ui, &mut ids, ViewMode::Focus);
        ui.damage_all();
        let (_ms, mut partial_pm) = render_offscreen(&mut ui, w, h, scale);
        ui.layout();
        let _ = ui.take_damage();

        state.toast = Some("Partial repaint verified".into());
        state.refresh_banner(&mut ui, &ids);
        let (rects, px) = hyperpane::skia::repaint_damage(&mut ui, &mut partial_pm, scale);
        assert!(rects > 0 && px > 0, "expected non-empty damage: rects={rects}, px={px}");

        let (_ms, full_pm) = render_offscreen(&mut ui, w, h, scale);
        assert_eq!(
            partial_pm.data(),
            full_pm.data(),
            "partial repaint pixels must match full repaint at 1.5x HiDPI"
        );

        let _ = std::fs::remove_file(png);
    }

    #[test]
    fn settings_view_builds_and_renders_offscreen() {
        let mut cfg = HearthConfig::default();
        cfg.google.default_model = "gemini-4-neon-high".into();
        cfg.google.default_effort = "xhigh".into();
        cfg.anthropic.default_model = "claude-opus-5-5".into();
        cfg.anthropic.skip_permissions_headless = true;
        cfg.code_roots = vec![r"D:\code".into(), r"D:\projects".into()];
        cfg.poll_interval_secs = 5;
        cfg.default_view = DefaultView::Focus;
        cfg.max_sessions_per_provider = 150;
        cfg.terminal = TerminalPreference::WezTerm;

        let diag = SystemDiagnostics {
            google: hearth_core::ProviderHealth {
                provider_name: "Google (Antigravity)".into(),
                binary_found: true,
                resolved_binary: Some(r"D:\tools\agy\agy.exe".into()),
                version_line: Some("agy 2.4.0".into()),
                data_dir_exists: true,
                data_dir: PathBuf::from(r"C:\Users\dev\.gemini\antigravity\brain"),
                mcp_registered: Some(true),
            },
            anthropic: hearth_core::ProviderHealth {
                provider_name: "Anthropic (Claude Code)".into(),
                binary_found: true,
                resolved_binary: Some(r"C:\Users\dev\.local\bin\claude.exe".into()),
                version_line: Some("2.1.40 (Claude Code)".into()),
                data_dir_exists: true,
                data_dir: PathBuf::from(r"C:\Users\dev\.claude\projects"),
                mcp_registered: None,
            },
            wezterm_found: true,
            hearth_mcp_bin: Some(PathBuf::from(r"D:\tools\hearth\bin\hearth-mcp.exe")),
            config_path: PathBuf::from(r"C:\Users\dev\.hearth\config.json"),
            config_exists: true,
        };

        let (mut ui, mut ids, mut state) =
            build_with_config(multi_repo_snapshot(), cfg, diag, true);
        ui.size = (1420.0, 860.0);

        state.switch_view(&mut ui, &mut ids, ViewMode::Settings);
        assert_eq!(state.view, ViewMode::Settings);
        assert!(ui.nodes[ids.view_settings].visible);
        assert!(!ui.nodes[ids.view_focus].visible);
        assert!(!ui.nodes[ids.sidebar_threads_section].visible);

        // Verify diagnostics badges and form roundtrip
        assert_eq!(ui.nodes[ids.set_g_status_badge].text(), "CONNECTED");
        assert_eq!(ui.nodes[ids.set_g_mcp_badge].text(), "MCP: LINKED");
        assert_eq!(ui.nodes[ids.set_a_status_badge].text(), "CONNECTED");
        assert_eq!(ui.nodes[ids.set_wezterm_badge].text(), "FOUND");

        let parsed = state.read_settings_form(&ui, &ids);
        assert_eq!(parsed.google.default_model, "gemini-4-neon-high");
        assert_eq!(parsed.google.default_effort, "xhigh");
        assert_eq!(parsed.anthropic.default_model, "claude-opus-5-5");
        assert!(parsed.anthropic.skip_permissions_headless);
        assert_eq!(parsed.code_roots, vec![r"D:\code", r"D:\projects"]);
        assert_eq!(parsed.poll_interval_secs, 5);
        assert_eq!(parsed.max_sessions_per_provider, 150);
        assert_eq!(parsed.terminal, TerminalPreference::WezTerm);

        let (_ms, pm) = render_offscreen(&mut ui, 1420, 860, 1.0);
        assert_eq!((pm.width(), pm.height()), (1420, 860));
        assert!(pm.data().iter().any(|&b| b != 0));
    }

    #[test]
    fn subagents_hidden_by_default_and_toggle_restores_them() {
        let mut snap = multi_repo_snapshot();
        let mut sub = make_session(
            "agy-sub-9999",
            Provider::Google,
            "parrots",
            "Gemini 4 Neon",
            "[sub] Inspect hyperpane timer",
            "Found set_timer",
            SessionStatus::Idle,
            45,
        );
        sub.is_subagent = true;
        snap.all_sessions.push(sub.clone());
        snap.repos[0].google_sessions.push(sub);

        let (mut ui, mut ids, mut state) = build(snap);
        assert!(!state.show_subagents);
        // 4 main sessions visible; 1 subagent hidden
        assert_eq!(ids.thread_rows.len(), 4);
        assert!(
            ui.nodes[ids.sidebar_threads_count].text().contains("+1 sub"),
            "got {}",
            ui.nodes[ids.sidebar_threads_count].text()
        );
        assert_eq!(ui.nodes[ids.btn_show_subagents].text(), "Sub (1)");

        // Fleet also hides subagents by default
        state.switch_view(&mut ui, &mut ids, ViewMode::Fleet);
        assert_eq!(ids.session_cards.len(), 4);
        assert!(ui.nodes[ids.col_google_count].text().contains("+1 sub"));

        // Toggling show_subagents reveals it in Fleet and Focus
        state.set_show_subagents(&mut ui, &mut ids, true);
        assert!(state.show_subagents);
        assert_eq!(ids.session_cards.len(), 5);

        state.switch_view(&mut ui, &mut ids, ViewMode::Focus);
        assert_eq!(ids.thread_rows.len(), 5);
        assert_eq!(ui.nodes[ids.sidebar_threads_count].text(), "5");
    }

    #[test]
    fn select_session_updates_sidebar_rows_in_place_without_rebuilding() {
        let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
        let before_ids: Vec<(Id, Id, String)> = ids.thread_rows.clone();
        assert_eq!(before_ids.len(), 4);

        // Select another thread already visible in the sidebar
        state.select_session(&mut ui, &mut ids, "agy-lore-0002".into());
        assert_eq!(
            ids.thread_rows, before_ids,
            "select_session should mutate existing row IDs in-place instead of rebuilding"
        );
        assert_eq!(
            ui.nodes[before_ids[0].0].style.fill,
            Some(Color::TRANSPARENT)
        );
        assert_eq!(
            ui.nodes[before_ids[1].0].style.fill,
            Some(state.palette.selection)
        );
    }

    #[test]
    fn focus_triage_hides_when_already_viewing_sole_active_session() {
        let mut snap = multi_repo_snapshot();
        // Make only agy-parrots-0001 active
        for s in &mut snap.all_sessions {
            if s.id != "agy-parrots-0001" {
                s.status = SessionStatus::Idle;
            }
        }
        let (mut ui, mut ids, mut state) = build(snap);
        assert_eq!(state.selected_session_id.as_deref(), Some("agy-parrots-0001"));
        assert!(
            !ui.nodes[ids.triage_strip].visible,
            "triage strip should stay hidden when viewing the only active session in Focus"
        );

        // Switching to an idle session reveals triage strip so user can jump back
        state.select_session(&mut ui, &mut ids, "agy-lore-0002".into());
        assert!(ui.nodes[ids.triage_strip].visible);
    }

    #[test]
    fn async_thumbnail_worker_decodes_and_drains_without_blocking_ui() {
        let png = std::env::temp_dir().join("hearth_desktop_test_async_thumb.png");
        std::fs::write(&png, TINY_PNG).expect("write test png");
        let (mut ui, ids, mut state) = build_with_config(
            sample_snapshot(png.clone()),
            HearthConfig::default(),
            SystemDiagnostics::default(),
            false,
        );
        assert!(state.has_pending_thumbnails());

        // Wait up to 2 seconds for background worker to decode the tiny PNG
        let deadline = Instant::now() + std::time::Duration::from_secs(2);
        let mut drained = false;
        while Instant::now() < deadline {
            if state.drain_thumbnails(&mut ui, &ids) && !state.has_pending_thumbnails() {
                drained = true;
                break;
            }
            thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(drained, "background thumbnail worker should finish within 2s");
        assert!(state.thumbs.get(&png).and_then(|o| o.as_ref()).is_some());

        let _ = std::fs::remove_file(png);
    }

    #[test]
    fn bounded_sliding_window_history_pages_evicts_and_drops_on_session_switch() {
        use std::io::Write;
        let path = std::env::temp_dir().join(format!(
            "hearth_desktop_hist_window_{}.jsonl",
            std::process::id()
        ));
        {
            let mut f = std::fs::File::create(&path).expect("create temp transcript");
            for i in 0..80usize {
                writeln!(
                    f,
                    r#"{{"index":{},"type":"USER_INPUT","status":"DONE","created_at":"2026-12-12T10:00:00Z","content":"<USER_REQUEST>\nPrompt #{i:03}\n</USER_REQUEST>"}}"#,
                    i * 2
                )
                .unwrap();
                writeln!(
                    f,
                    r#"{{"index":{},"type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-12-12T10:00:02Z","tool_calls":[{{"name":"Bash"}}],"content":"Answer #{i:03}"}}"#,
                    i * 2 + 1
                )
                .unwrap();
            }
        }

        let mut snap = multi_repo_snapshot();
        snap.all_sessions[0].source_path = Some(path.clone());
        let (mut ui, mut ids, mut state) = build(snap);

        // Initial load: latest page (~30 messages), has_older = true, has_newer = false
        let hist = state.active_history.as_ref().expect("history initialized");
        assert!(hist.messages.len() >= HISTORY_PAGE_SIZE && hist.messages.len() <= HISTORY_WINDOW_MAX);
        assert!(hist.has_older);
        assert!(!hist.has_newer);
        assert!(ids.btn_hist_older.is_some());
        assert!(ids.btn_hist_newer.is_none());

        // Page older 3 times -> sliding window MUST remain strictly <= HISTORY_WINDOW_MAX
        // and evict the newest tail (setting has_newer = true)
        state.load_older_history(&mut ui, &mut ids);
        state.load_older_history(&mut ui, &mut ids);
        state.load_older_history(&mut ui, &mut ids);
        let hist = state.active_history.as_ref().unwrap();
        assert!(
            hist.messages.len() <= HISTORY_WINDOW_MAX,
            "window must stay bounded <= {HISTORY_WINDOW_MAX}, got {}",
            hist.messages.len()
        );
        assert!(hist.has_newer, "evicting newest tail should expose Load newer");
        assert!(ids.btn_hist_newer.is_some());
        assert!(ids.btn_hist_latest.is_some());

        // Jump to start reaches byte 0
        state.load_oldest_history(&mut ui, &mut ids);
        let hist = state.active_history.as_ref().unwrap();
        assert_eq!(hist.start_offset, 0);
        assert!(!hist.has_older);
        assert!(hist.has_newer);
        assert!(hist.messages[0].text.contains("Prompt #000"));

        // Toggle tools off filters out tool messages cleanly
        state.toggle_history_tools(&mut ui, &mut ids);
        assert!(!state.show_history_tools);
        let hist = state.active_history.as_ref().unwrap();
        assert!(hist.messages.iter().all(|m| m.role != "tool"));

        // Jump back to latest restores live tail
        state.load_latest_history(&mut ui, &mut ids);
        let hist = state.active_history.as_ref().unwrap();
        assert!(!hist.has_newer);
        assert!(hist.messages.last().unwrap().text.contains("Answer #079"));

        // Switching to a session without source_path immediately drops the history buffer
        state.select_session(&mut ui, &mut ids, "agy-lore-0002".into());
        assert!(state.active_history.is_none());

        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn queued_messages_support_enqueue_edit_send_now_and_attachments() {
        let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
        assert!(!ui.nodes[ids.queue_tray].visible);

        let att = PathBuf::from(r"D:\code\hearth\assets\hearth-icon.png");
        let q1 = state.enqueue_message(
            &mut ui,
            &mut ids,
            Provider::Google,
            Some("agy-parrots-0001".into()),
            "parrots".into(),
            None,
            "First queued task".into(),
            vec![att.clone()],
        );
        let q2 = state.enqueue_message(
            &mut ui,
            &mut ids,
            Provider::Anthropic,
            Some("claude-parrots-0003".into()),
            "parrots".into(),
            None,
            "Second queued task".into(),
            Vec::new(),
        );
        assert!(ui.nodes[ids.queue_tray].visible);
        assert_eq!(state.message_queue.len(), 2);

        // Edit pulls prompt + attachments back into composer
        assert!(state.take_queued_for_edit(&mut ui, &mut ids, q1));
        assert_eq!(ui.field_text(ids.composer), "First queued task");
        assert_eq!(state.pending_attachments, vec![att.clone()]);
        assert_eq!(state.message_queue.len(), 1);

        // Attachment formatting produces clean prompt envelope
        let env = format_prompt_with_attachments("Inspect this icon", &[att]);
        assert!(env.contains("[Attached files]"));
        assert!(env.contains("hearth-icon.png"));
        assert!(env.contains("Inspect this icon"));

        // Send Now pops by ID and hides empty tray
        let taken = state.take_queued_by_id(&mut ui, &mut ids, q2).expect("q2 present");
        assert_eq!(taken.prompt, "Second queued task");
        assert!(!ui.nodes[ids.queue_tray].visible);
    }

    #[test]
    fn interactive_multi_question_selection_and_lightbox_navigation_work() {
        let png1 = std::env::temp_dir().join("hearth_lb_test_1.png");
        let png2 = std::env::temp_dir().join("hearth_lb_test_2.png");
        std::fs::write(&png1, TINY_PNG).unwrap();
        std::fs::write(&png2, TINY_PNG).unwrap();

        let mut snap = multi_repo_snapshot();
        snap.all_sessions[0].status = SessionStatus::Waiting;
        snap.all_sessions[0].pending_questions = vec![
            hearth_core::QuestionPrompt {
                question: "Target backend?".into(),
                options: vec!["Hyperpane".into(), "Tauri".into()],
                is_multi_select: false,
            },
            hearth_core::QuestionPrompt {
                question: "Enable features?".into(),
                options: vec!["Queue".into(), "Lightbox".into(), "PQC".into()],
                is_multi_select: true,
            },
        ];

        let (mut ui, mut ids, mut state) = build(snap);
        assert!(ui.nodes[ids.question_panel].visible);
        assert_eq!(ids.question_option_buttons.len(), 5);

        state.toggle_question_option(&mut ui, &mut ids, 0, 0);
        state.toggle_question_option(&mut ui, &mut ids, 1, 0);
        state.toggle_question_option(&mut ui, &mut ids, 1, 2);
        let reply = state
            .build_question_answer_prompt("Ship it!")
            .expect("built answer");
        assert!(reply.contains("1. Target backend? -> Hyperpane"));
        assert!(reply.contains("2. Enable features? -> Queue, PQC"));
        assert!(reply.contains("Additional note: Ship it!"));

        // Lightbox opens, navigates next/prev across related images, and releases buffer on close
        state.open_lightbox(&mut ui, &ids, vec![png1.clone(), png2.clone()], 0);
        assert!(state.lightbox_open);
        assert!(ui.nodes[ids.lightbox_view].visible);
        assert!(!ui.nodes[ids.workspace_body].visible);
        assert_eq!(ui.nodes[ids.lightbox_counter].text(), "1 / 2");

        state.step_lightbox(&mut ui, &ids, 1);
        assert_eq!(ui.nodes[ids.lightbox_counter].text(), "2 / 2");
        assert_eq!(state.current_lightbox_path().as_ref(), Some(&png2));

        state.close_lightbox(&mut ui, &ids);
        assert!(!state.lightbox_open);
        assert!(ui.nodes[ids.workspace_body].visible);
        assert!(state.lightbox.borrow().decoded.is_none());

        let _ = std::fs::remove_file(png1);
        let _ = std::fs::remove_file(png2);
    }

    #[test]
    fn archived_stale_pin_and_session_notes_lifecycle_works() {
        let mut snap = multi_repo_snapshot();
        // Add a stale session (14 days old) and an archived session (45 days old)
        let stale = make_session(
            "agy-stale-0005",
            Provider::Google,
            "parrots",
            "Gemini 4 Neon",
            "Old lookdev experiment",
            "Paused",
            SessionStatus::Idle,
            14 * 86_400,
        );
        let old_arch = make_session(
            "claude-old-0006",
            Provider::Anthropic,
            "lore",
            "claude-opus-4-6",
            "Legacy migration",
            "Complete",
            SessionStatus::Idle,
            45 * 86_400,
        );
        snap.all_sessions.push(stale);
        snap.all_sessions.push(old_arch);

        let (mut ui, mut ids, mut state) = build(snap);
        assert!(!state.show_archived);
        // 4 fresh + 1 stale visible; 1 archived (>30d) hidden by default
        assert_eq!(ids.thread_rows.len(), 5);
        assert_eq!(ui.nodes[ids.btn_show_archived].text(), "Arch (1)");

        // Toggle show_archived reveals the 45d-old session
        state.set_show_archived(&mut ui, &mut ids, true);
        assert_eq!(ids.thread_rows.len(), 6);

        // Pin + save notes on the stale session and verify it sorts to top & updates Aux
        state.select_session(&mut ui, &mut ids, "agy-stale-0005".into());
        assert_eq!(ui.nodes[ids.aux_id_val].text(), "id: agy-stale-0005");
        assert!(ui.nodes[ids.aux_lifecycle_badge].visible);
        assert_eq!(ui.nodes[ids.aux_lifecycle_badge].text(), "STALE");

        state.update_session_prefs_local(
            &mut ui,
            &mut ids,
            "agy-stale-0005",
            Some(true),
            None,
            Some("Carry over warm palette notes".into()),
        );
        assert_eq!(state.snapshot.all_sessions[0].id, "agy-stale-0005");
        assert_eq!(ui.nodes[ids.aux_lifecycle_badge].text(), "PINNED");
        assert_eq!(ui.nodes[ids.btn_pin_session].text(), "Pinned");

        // Search finds session by its saved notes
        state.set_search_query(&mut ui, &mut ids, "warm palette".into());
        assert_eq!(state.filtered_sessions().len(), 1);
        assert_eq!(state.filtered_sessions()[0].id, "agy-stale-0005");
    }

    #[test]
    fn scrolling_heavy_chat_feed_stays_submillisecond_per_frame() {
        let mut snap = multi_repo_snapshot();
        let now = Utc::now();
        // Build 30 hefty multi-paragraph + fenced code block messages
        let mut msgs = Vec::new();
        for i in 0..30usize {
            let body = format!(
                "### Step {i}: SQLite WAL and layout verification\n\n\
                 This paragraph exercises realistic multi-line text wrapping across the Focus conversation \
                 feed so that scrolling through a long session with code blocks never re-shapes paragraphs \
                 during Hyperpane's `flow()` pass. Iteration {i} carries extra detail for realistic line wrapping.\n\n\
                 ```rust\n\
                 pub fn step_{i}(val: usize) -> usize {{\n\
                     (0..val).map(|x| x.saturating_mul(2)).sum()\n\
                 }}\n\
                 ```\n"
            );
            msgs.push(MessagePreview {
                role: if i % 2 == 0 { "user" } else { "assistant" }.into(),
                text: body,
                timestamp: Some(now - Duration::seconds((30 - i) as i64 * 10)),
                tool_name: None,
            });
        }
        snap.all_sessions[0].recent_messages = msgs;

        let (mut ui, mut ids, mut state) = build(snap);
        ui.size = (1420.0, 860.0);
        ui.layout();
        state.sync_feed_width_if_resized(&mut ui, &mut ids);
        ui.layout();

        // Point inside insp_messages_list
        let r = ui.nodes[ids.insp_messages_list].rect;
        let cx = r.x + r.w * 0.5;
        let cy = r.y + r.h * 0.5;

        // Time 60 consecutive scroll-wheel ticks + full layouts
        let t0 = Instant::now();
        for i in 0..60 {
            let delta = if i < 30 { 1.0 } else { -1.0 };
            assert!(ui.wheel(cx, cy, delta));
            ui.layout();
        }
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        assert!(
            elapsed_ms < 80.0,
            "60 scroll+layout frames should complete well under 80 ms, took {elapsed_ms:.2} ms"
        );
    }
}
