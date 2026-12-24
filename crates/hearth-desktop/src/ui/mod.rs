//! Hearth Desktop UI — modular Calm Obsidian workspace organized by domain:
//! - Registry & State: `ids`
//! - Builders: `build_shell`, `build_focus`, `build_aux`, `build_views`, `build_settings`, `build_lightbox`
//! - State & Views: `navigation`, `chrome`, `sidebar`, `focus_feed`, `message_render`,
//!   `inspector`, `composer`, `fleet`, `claims`, `gallery`, `charts`, `settings`
//! - Async Workers: `history`, `media`

mod anvil_page;
mod anvil_timeline;
mod artifact_preview;
mod ask_card;
mod build_aux;
mod build_focus;
mod build_lightbox;
mod build_settings;
mod build_settings_api;
mod build_shell;
mod build_views;
mod charts;
mod chat;
mod chrome;
mod claims;
pub(crate) mod clocks;
mod composer;
mod context_menus;
mod context_menus_actions;
mod elsewhere;
mod filters;
mod fleet;
mod focus_feed;
mod gallery;
mod history;
mod ids;
mod inspector;
mod jobs;
mod media;
mod message_render;
pub(crate) mod nav_icons;
mod navigation;
mod pages;
mod plan_card;
mod phone_card;
mod platforms;
mod rich_text;
mod settings;
mod row_state;
mod sidebar;
mod site;
mod subagents;
mod team_icons;
mod team_inspector;
mod team_tree;
mod titlebar;
mod turn_card;
#[cfg(test)]
mod tests_context_menus;
#[cfg(test)]
pub(crate) mod tests_fixtures;
#[cfg(test)]
mod tests_filters;
#[cfg(test)]
mod tests_interactions;
#[cfg(test)]
mod tests_render;
#[cfg(test)]
mod tests_ask;
#[cfg(test)]
mod tests_turns;
#[cfg(test)]
mod tests_chat;
#[cfg(test)]
mod tests_plan;
#[cfg(test)]
mod tests_team;
#[cfg(test)]
mod tests_titlebar;
#[cfg(test)]
mod tests_many_rows;
#[cfg(test)]
mod tests_jobs;
#[cfg(test)]
mod tests_type_scale;
mod live_answer;

pub use site::{focus_address, SiteAct};
pub use artifact_preview::{
    is_previewable_log,
    build_artifact_preview_modal, handle_artifact_preview_click, is_lightbox_image, is_text_previewable, previewable_in_app,
    refresh_artifact_preview_modal, ArtifactPreviewIds, Engine, ArtifactPreviewState, PreviewAction, PreviewPlace,
};
pub use anvil_page::{EndedToday, JobAct};
pub use filters::{FilterIds, SessionShow};
pub use ask_card::{draw_tick_box, AskButton};
#[allow(unused_imports)]
pub use charts::format_quota_compact;
pub use composer::format_prompt_with_attachments;
pub use context_menus::{
    handoff_provider_for_action, old_sessions_of, ContextMenuState, ContextMenuTarget, MenuEventOutcome,
};
#[cfg(test)]
pub use context_menus::{build_entries, calm_charcoal_style};
pub use context_menus_actions::{
    apply_text_field_action, collapse_all_repos, expand_all_repos, format_usage_csv,
    format_usage_summary_md, set_all_aux_sections,
};
#[cfg(test)]
pub use context_menus_actions::{
    extract_first_code_block, extract_tool_command, is_destructive_action,
};
#[allow(unused_imports)]
pub use gallery::{canonical_gallery_stem, deduplicate_gallery};
pub(crate) use ask_card::answer_button;
pub use turn_card::{LandState, TurnButton};
pub use titlebar::{TitlebarOutcome, TitlebarPopKind};
pub use ids::{
    AuxSection, ChartData, Ids, LightboxData, ProviderUsageRow, QueuedMessage,
    RelayUiState, SessionHistoryState, SidebarGrouping, ViewMode,
};
#[allow(unused_imports)]
#[cfg(test)]
pub use phone_card::PhoneLook;
pub use sidebar::is_other_repo;

use ids::{AuxSectionIds, TeamClick, DecodedThumb, HistoryLoadMode, HistoryRequest, HistoryResponse, LightboxResponse};
pub(crate) use charts::provider_display_short;
use charts::{
    draw_colored_bar_chart, draw_provider_breakdown, draw_quota_gauges,
    draw_token_stacked_bar, selected_session_signature, snapshot_signature,
};
use focus_feed::{calm_status_colors, get_list_scroll, is_list_near_bottom, set_list_scroll, show_whole};
#[allow(unused_imports)]
use media::{decode_image_any, decode_lightbox_bytes, decode_thumbnail_bytes};
pub(crate) use focus_feed::{FeedPlace, FeedText};
use message_render::{is_image_ext, render_feed_items, FeedItem};

use crate::format::{parse_rich_message, ContentBlock, ExtractedLink};
use crate::logos::{
    draw_antigravity_logo, draw_claude_logo, draw_hearth_emblem, draw_hearth_pulse_dots,
    draw_provider_logo,
};
#[cfg(test)]
use crate::logos::{
    draw_claude_burst, draw_gemini_spark, draw_google_api_logo, draw_groq_logo,
    draw_mistral_logo, draw_opencode_logo, draw_openrouter_logo,
};
use crate::pickers::{PickItem, Pickers};
use crate::theme::{
    btn, caption_btn, fonts, ghost_btn, pill, provider_colors, set_pill, theme_for, Palette, Tone, DARK, RADII, TEXT_PROSE, TEXT_TITLE, TEXT_UI, TEXT_SECONDARY, TEXT_HEADER, CONTROL_H, CONTROL_H_SM, LINE_PROSE, LINE_UI, leading, para_height, unzoom,
};
use chrono::{DateTime, Utc};
use hearth_core::{
    fmt_bytes, format_ago, format_duration, format_tokens, format_until, read_history_after,
    read_history_before, summarize_provider_quota, truncate_clean, DefaultView, GalleryImage,
    HearthConfig, HistoryMessage, HistoryPage, PersistedQueuedMessage, Provider, QuotaBucket,
    SessionLifecycle, SessionRecord, SessionStatus, SystemDiagnostics, TerminalPreference,
    TokenUsage, WorkspaceSnapshot,
};
use hyperpane::canvas::{Canvas, Color, Image, Rect};
use hyperpane::chart;
use hyperpane::platform::TitleBar;
use hyperpane::text;
use hyperpane::widgets::{
    Align, Button, Ellipsis, Field, Icon, Id, Kind, Label, Len, Paragraph, ShortcutTarget, Split,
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
pub const ACTION_NEW_WORKTREE: u32 = 14;
pub const ACTION_VIEW_CHAT: u32 = 15;
pub const ACTION_VIEW_ANVIL: u32 = 16;
pub const ACTION_NEW_SESSION: u32 = 17;

const MAX_SESSION_CARDS_PER_COL: usize = 60;
/// Sessions the sidebar's one list (by time, or a search) shows before a line that opens the rest.
const MAX_SIDEBAR_THREADS: usize = 50;
/// Sessions a project shows in the sidebar before a line that opens its older ones.
const PROJECT_ROWS: usize = 12;
/// With this many rows drawn already, each further project shows only its newest few; the rest is behind its line.
const MANY_ROWS: usize = 480;
const FEW_ROWS: usize = 3;
/// Pictures the Gallery adds at a time, and the most it shows: they must all fit the thumbnail cache.
const MAX_GALLERY_ITEMS: usize = 36;
const GALLERY_MOST: usize = 108;
/// Claims listed; the rest are a line.
const MAX_CLAIM_ROWS: usize = 60;
const MAX_THUMB_CACHE: usize = 128;
const MAX_IMAGE_FILE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_IMAGE_PIXELS: u64 = 40_000_000;
const HISTORY_PAGE_SIZE: usize = 30;
const HISTORY_WINDOW_MAX: usize = 60;

const EFFORT_LEVELS: &[&str] = &["low", "medium", "high", "xhigh", "max"];
/// What the effort pickers show for [`EFFORT_LEVELS`].
const EFFORT_LABELS: &[&str] = &["Low", "Medium", "High", "Extra high", "Max"];
const POLL_INTERVAL_DETAILS: &[&str] = &["Fastest, most disk reads", "", "", "Quietest", "Only F5 refreshes"];
const POLL_INTERVAL_LABELS: &[&str] = &["2 s", "3 s", "5 s", "10 s", "Manual"];
const POLL_INTERVAL_SECS: &[u64] = &[2, 3, 5, 10, 0];

/// The effort pickers' rows, by name.
fn effort_pick_items() -> Vec<PickItem> {
    PickItem::plain(EFFORT_LABELS)
}

/// A provider's everyday name, as people say it: "Antigravity", "Claude".
pub(crate) fn provider_display_name(provider: Provider) -> &'static str {
    match provider {
        Provider::Google => "Antigravity",
        Provider::Anthropic => "Claude",
        Provider::OpenCode => "OpenCode",
        Provider::OpenRouter => "OpenRouter",
        Provider::Mistral => "Mistral",
        Provider::Groq => "Groq",
        Provider::GoogleApi => "AI Studio",
        Provider::Vercel => "Vercel",
        Provider::Added(p) => p.name(),
    }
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
    let mut pickers = Pickers::new(p);

    let chart_data = Rc::new(RefCell::new(ChartData {
        now: snapshot.generated_at,
        quota: snapshot.quota.clone(),
        ..ChartData::default()
    }));
    let insp_provider_state: Rc<Cell<Option<Provider>>> = Rc::new(Cell::new(None));
    let aux_token_state: Rc<RefCell<TokenUsage>> = Rc::new(RefCell::new(TokenUsage::default()));
    let live_anim_phase: Rc<Cell<f32>> = Rc::new(Cell::new(0.0));
    let lightbox: Rc<RefCell<LightboxData>> = Rc::new(RefCell::new(LightboxData::default()));


    let shell = build_shell::build_shell(&mut ui, root, p, f);
    let focus = build_focus::build_focus(
        &mut ui,
        shell.main_stage,
        p,
        f,
        &insp_provider_state,
        &live_anim_phase,
    );
    let team = ids::TeamUiState::new();
    let aux = build_aux::build_aux_pane(&mut ui, focus.view_focus, p, f, &aux_token_state, &team.aux_open);
    let views = build_views::build_secondary_views(&mut ui, shell.main_stage, p, f, &chart_data, &mut pickers);
    let chat = chat::build_chat(&mut ui, shell.main_stage, p, f);
    let anvil = anvil_page::build_anvil(&mut ui, shell.main_stage, p, f);
    let settings = build_settings::build_settings_view(&mut ui, shell.main_stage, p, f, &config, &mut pickers);
    let lb = build_lightbox::build_footer_and_lightbox(
        &mut ui,
        root,
        shell.main_stage,
        p,
        f,
        &lightbox,
    );
    let artifact_preview_ids = build_artifact_preview_modal(&mut ui, root, &p, &f);
    let mut pages = aux.pages;
    pages.site.overlay = ui.column(root, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).fill(p.rail));
    ui.set_visible(pages.site.overlay, false);

    let mut ids = Ids {
        bar: TitleBar { height: 36.0, min: shell.min, max: shell.max, close: shell.close },
        status_banner: lb.status_banner,
        topbar_breadcrumb: shell.topbar_breadcrumb,
        nav_focus: shell.nav_focus,
        nav_fleet: shell.nav_fleet,
        nav_gallery: shell.nav_gallery,
        nav_anvil: shell.nav_anvil,
        nav_claims: shell.nav_claims,
        nav_chat: shell.nav_chat,
        nav_ind_chat: shell.nav_ind_chat,
        nav_charts: shell.nav_charts,
        nav_settings: shell.nav_settings,
        nav_ind_focus: shell.nav_ind_focus,
        nav_ind_fleet: shell.nav_ind_fleet,
        nav_ind_gallery: shell.nav_ind_gallery,
        nav_ind_anvil: shell.nav_ind_anvil,
        nav_ind_claims: shell.nav_ind_claims,
        anvil,
        nav_ind_charts: shell.nav_ind_charts,
        nav_ind_settings: shell.nav_ind_settings,
        btn_toggle_sidebar: shell.btn_toggle_sidebar,
        titlebar: shell.titlebar,
        btn_toggle_aux: shell.btn_toggle_aux,
        search_input: shell.search_input,
        btn_search_clear: shell.btn_search_clear,
        btn_new_session: shell.btn_new_session,
        filters: shell.filters,
        sidebar_repos_count: shell.sidebar_repos_count,
        repo_list: shell.repo_list,
        repo_buttons: Vec::new(),
        repo_new_buttons: Vec::new(),
        repo_chevron_buttons: Vec::new(),
        btn_toggle_other_repos: shell.btn_toggle_other_repos,
        hidden_ask: shell.hidden_ask,
        hidden_ask_title: shell.hidden_ask_title,
        hidden_ask_text: shell.hidden_ask_text,
        btn_hidden_projects: shell.btn_hidden_projects,
        hidden_projects_text: shell.hidden_projects_text,
        sidebar_threads_divider: shell.sidebar_threads_divider,
        sidebar_threads_section: shell.sidebar_threads_section,
        sidebar_threads_list: shell.sidebar_threads_list,
        thread_rows: Vec::new(),
        aside_sub_strip: shell.aside_sub_strip,
        aside_agy_pip: shell.aside_agy_pip,
        aside_claude_pip: shell.aside_claude_pip,
        btn_aside_settings: shell.btn_aside_settings,
        workspace_body: shell.workspace_body,
        bar_place: shell.bar_place,
        bar_tools: shell.bar_tools,
        side: shell.side,
        side_edge: shell.side_edge,
        lightbox_view: lb.lightbox_view,
        lightbox_title: lb.lightbox_title,
        lightbox_counter: lb.lightbox_counter,
        lightbox_canvas: lb.lightbox_canvas,
        btn_lightbox_prev: lb.btn_lightbox_prev,
        btn_lightbox_next: lb.btn_lightbox_next,
        btn_lightbox_open: lb.btn_lightbox_open,
        btn_lightbox_close: lb.btn_lightbox_close,
        view_focus: focus.view_focus,
        view_fleet: views.view_fleet,
        view_claims: views.view_claims,
        chat,
        view_gallery: views.view_gallery,
        view_charts: views.view_charts,
        view_settings: settings.view_settings,
        btn_back_to_parent: focus.btn_back_to_parent,
        insp_brand_icon: focus.insp_brand_icon,
        insp_model: focus.insp_model,
        insp_repo_badge: focus.insp_repo_badge,
        insp_status_badge: focus.insp_status_badge,
        pr_header: focus.pr_header,
        insp_meta: focus.insp_meta,
        btn_show_diff: focus.btn_show_diff,
        btn_new_worktree: focus.btn_new_worktree,
        btn_open_terminal: focus.btn_open_terminal,
        btn_header_new: focus.btn_header_new,
        insp_messages_list: focus.insp_messages_list,
        composer_wrap: focus.composer_wrap,
        btn_hist_older: None,
        btn_hist_oldest: None,
        btn_hist_newer: None,
        btn_hist_latest: None,
        btn_hist_toggle_tools: None,
        message_link_buttons: Vec::new(),
        login_buttons: Vec::new(),
        message_copy_buttons: Vec::new(),
        btn_feed_back_to_parent: None,
        subagent_open_buttons: Vec::new(),
        btn_toggle_subagents: None,
        btn_toggle_plan: None,
        btn_subagents_show_all: None,
        image_preview_buttons: Vec::new(),
        live_run_strip: focus.live_run_strip,
        live_run_dots: focus.live_run_dots,
        live_run_label: focus.live_run_label,
        live_run_preview: focus.live_run_preview,
        live_run_time: focus.live_run_time,
        btn_stop_run: focus.btn_stop_run,
        permission_bar: focus.permission_bar,
        permission_label: focus.permission_label,
        btn_perm_approve: focus.btn_perm_approve,
        btn_perm_deny: focus.btn_perm_deny,
        question_panel: focus.question_panel,
        question_option_buttons: Vec::new(),
        btn_question_submit: None,
        question_scroll: None,
        ask_buttons: Vec::new(),
        turn_buttons: Vec::new(),
        queue_tray: focus.queue_tray,
        queue_edit_buttons: Vec::new(),
        queue_send_now_buttons: Vec::new(),
        queue_remove_buttons: Vec::new(),
        composer_attachments_row: focus.composer_attachments_row,
        attachment_remove_buttons: Vec::new(),
        insp_target_icon: focus.insp_target_icon,
        insp_target_label: focus.insp_target_label,
        elsewhere: focus.elsewhere,
        run_picker_slot: focus.run_picker_slot,
        composer: focus.composer,
        btn_attach: focus.btn_attach,
        btn_folder: focus.btn_folder,
        btn_own_worktree: focus.btn_own_worktree,
        btn_perm_mode: focus.btn_perm_mode,
        btn_queue: focus.btn_queue,
        btn_send: focus.btn_send,
        composer_quick_row: focus.composer_quick_row,
        btn_handoff: focus.btn_handoff,
        btn_race_both: focus.btn_race_both,
        aux_divider: aux.aux_divider,
        aux_pane: aux.aux_pane,
        aux_list: aux.aux_list,
        pages,
        aux_status_badge: aux.aux_status_badge,
        aux_lifecycle_badge: aux.aux_lifecycle_badge,
        aux_turn_val: aux.aux_turn_val,
        aux_active_val: aux.aux_active_val,
        aux_turns_val: aux.aux_turns_val,
        aux_updated_val: aux.aux_updated_val,
        aux_id_val: aux.aux_id_val,
        btn_copy_session_id: aux.btn_copy_session_id,
        btn_copy_markdown: aux.btn_copy_markdown,
        btn_pin_session: aux.btn_pin_session,
        btn_archive_session: aux.btn_archive_session,
        aux_title_field: aux.aux_title_field,
        btn_save_title: aux.btn_save_title,
        aux_notes_field: aux.aux_notes_field,
        btn_save_notes: aux.btn_save_notes,
        aux_tokens_total: aux.aux_tokens_total,
        aux_token_bar: aux.aux_token_bar,
        aux_tok_in: aux.aux_tok_in,
        aux_tok_out: aux.aux_tok_out,
        aux_tok_think: aux.aux_tok_think,
        aux_tok_cache: aux.aux_tok_cache,
        aux_artifacts_count: aux.aux_artifacts_count,
        aux_artifacts_docs: aux.aux_artifacts_docs,
        aux_artifact_open_buttons: Vec::new(),
        aux_image_preview_buttons: Vec::new(),
        aux_artifacts_grid: aux.aux_artifacts_grid,
        btn_aux_view_gallery: aux.btn_aux_view_gallery,
        bg_tasks_divider: aux.bg_tasks_divider,
        bg_tasks_section: aux.bg_tasks_section,
        btn_toggle_bg_tasks: aux.btn_toggle_bg_tasks,
        bg_tasks_header_label: aux.bg_tasks_header_label,
        bg_tasks_list: aux.bg_tasks_list,
        bg_task_open_buttons: Vec::new(),
        job_cards: Vec::new(),
        aux_lock_badge: aux.aux_lock_badge,
        aux_coord_body: aux.aux_coord_body,
        btn_clean_worktree: aux.btn_clean_worktree,
        btn_aux_open_claims: aux.btn_aux_open_claims,
        aux_sections: aux.sections,
        aux_team_body: aux.team_body,
        team_clicks: Vec::new(),
        context_targets: HashMap::new(),
        artifact_preview: artifact_preview_ids,
        col_google: views.col_google,
        col_google_count: views.col_google_count,
        list_google: views.list_google,
        col_divider: views.col_divider,
        col_anthropic: views.col_anthropic,
        col_anthropic_count: views.col_anthropic_count,
        list_anthropic: views.list_anthropic,
        col_divider_other: views.col_divider_other,
        col_other: views.col_other,
        col_other_count: views.col_other_count,
        list_other: views.list_other,
        session_cards: Vec::new(),
        claims_overlap_banner: views.claims_overlap_banner,
        claims_overlap_text: views.claims_overlap_text,
        claim_repo_field: views.claim_repo_field,
        claim_area_field: views.claim_area_field,
        claim_provider_choice: views.claim_provider_choice,
        claim_purpose_field: views.claim_purpose_field,
        btn_add_claim: views.btn_add_claim,
        claims_count: views.claims_count,
        claims_list: views.claims_list,
        claim_release_buttons: Vec::new(),
        lock_status_badge: views.lock_status_badge,
        lock_detail_text: views.lock_detail_text,
        btn_open_anvil: views.btn_open_anvil,
        btn_more_jobs: None,
        lock_repo_field: views.lock_repo_field,
        lock_cmd_field: views.lock_cmd_field,
        btn_acquire_lock: views.btn_acquire_lock,
        btn_release_lock: views.btn_release_lock,
        gallery_repo_choice: views.gallery_repo_choice,
        gallery_repos: Vec::new(),
        btn_gallery_more: None,
        gallery_count: views.gallery_count,
        gallery_list: views.gallery_list,
        gallery_open_buttons: Vec::new(),
        feed_thumb_canvases: Vec::new(),
        aux_thumb_canvases: Vec::new(),
        gallery_thumb_canvases: Vec::new(),
        composer_thumb_canvases: Vec::new(),
        chart_tokens_by_repo: views.chart_tokens_by_repo,
        chart_sessions_by_provider: views.chart_sessions_by_provider,
        quota_gauges_canvas: views.quota_gauges_canvas,
        other_plans: views.other_plans,
        quota_freshness_label: views.quota_freshness_label,
        set_config_path_label: settings.set_config_path_label,
        set_config_error_banner: settings.set_config_error_banner,
        set_config_error_text: settings.set_config_error_text,
        btn_set_probe: settings.btn_set_probe,
        btn_set_projects: settings.btn_set_projects,
        btn_set_setup: settings.btn_set_setup,
        btn_set_details: settings.btn_set_details,
        set_details: settings.set_details,
        btn_set_reset: settings.btn_set_reset,
        btn_set_save: settings.btn_set_save,
        set_g_status_badge: settings.set_g_status_badge,
        set_g_mcp_badge: settings.set_g_mcp_badge,
        set_g_bin_info: settings.set_g_bin_info,
        set_g_dir_info: settings.set_g_dir_info,
        set_g_enabled: settings.set_g_enabled,
        set_g_binary: settings.set_g_binary,
        set_g_model: settings.set_g_model,
        set_g_effort: settings.set_g_effort,
        set_g_skip_perms: settings.set_g_skip_perms,
        btn_set_g_test: settings.btn_set_g_test,
        btn_set_g_mcp: settings.btn_set_g_mcp,
        btn_set_g_login: settings.btn_set_g_login,
        set_a_status_badge: settings.set_a_status_badge,
        set_a_bin_info: settings.set_a_bin_info,
        set_a_dir_info: settings.set_a_dir_info,
        set_a_enabled: settings.set_a_enabled,
        set_a_binary: settings.set_a_binary,
        set_a_model: settings.set_a_model,
        set_a_effort: settings.set_a_effort,
        set_a_skip_perms: settings.set_a_skip_perms,
        btn_set_a_verify: settings.btn_set_a_verify,
        btn_set_a_login: settings.btn_set_a_login,
        set_code_roots: settings.set_code_roots,
        set_poll_choice: settings.set_poll_choice,
        set_default_view_choice: settings.set_default_view_choice,
        set_ui_zoom: settings.set_ui_zoom,
        set_auto_quota: settings.set_auto_quota,
        set_check_websites: settings.set_check_websites,
        set_show_aux_default: settings.set_show_aux_default,
        set_terminal_choice: settings.set_terminal_choice,
        set_wezterm_path: settings.set_wezterm_path,
        set_wezterm_badge: settings.set_wezterm_badge,
        set_state_dir_label: settings.set_state_dir_label,
        btn_set_open_state_dir: settings.btn_set_open_state_dir,
        set_keys_dir: settings.set_keys_dir,
        set_keys_dir_info: settings.set_keys_dir_info,
        set_opencode_status_badge: settings.set_opencode_status_badge,
        set_opencode_bin_info: settings.set_opencode_bin_info,
        set_lore_status_badge: settings.set_lore_status_badge,
        set_lore_detail_info: settings.set_lore_detail_info,
        set_hooks_status_badge: settings.set_hooks_status_badge,
        set_hooks_detail_info: settings.set_hooks_detail_info,
        set_api_provider_rows: settings.set_api_provider_rows,
        set_key_buttons: settings.set_key_buttons,
        platforms: settings.platforms,
        phone: settings.phone,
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
        pickers,
        snapshot,
        hidden_projects: config.hidden_projects.iter().map(|n| n.to_lowercase()).collect(),
        config,
        config_parse_error: None,
        diagnostics,
        diagnostics_loaded,
        settings_details: false,
        view: initial_view,
        show_aux_pane: initial_show_aux,
        pages: Default::default(),
        site: Default::default(),
        sidebar_hidden_manual: false,
        show: SessionShow::Recent,
        only: Vec::new(),
        draft_provider: Provider::Google,
        draft_folder: None,
        own_worktree: false,
        unsent: None,
        places: HashMap::new(),
        looked: false,
        list_held: None,
        list_waits: false,
        landed: HashMap::new(),
        stopped: Default::default(),
        turns: Default::default(),
        bringing: None,
        ended_here: HashMap::new(),
        failures: HashMap::new(),
        quota_trouble: Vec::new(),
        set_up: None,
        sidebar_grouping: SidebarGrouping::ByRepo,
        expanded_repos: HashSet::new(),
        other_paths: Default::default(),
        collapsed_repos: HashSet::new(),
        selected_repo: None,
        selected_session_id: initial_selected,
        composing_new_session: false,
        search_query: String::new(),
        gallery_shown: MAX_GALLERY_ITEMS,
        subagents_expanded: None,
        plan_open: None,
        open_jobs: HashSet::new(),
        jobs_shown: anvil_page::JOBS_STEP,
        all_ended: false,
        anvil_help_over: false,
        anvil_width: [0.0; 2],
        ended_today: None,
        subagents_show_all: false,
        bg_tasks_expanded: None,
        team,
        tasks_paths: None,
        bg_tasks: ids::BgTasksCache::default(),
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
        live_answer: Default::default(),
        live_anim_phase,
        pending_attachments: Vec::new(),
        drafts: HashMap::new(),
        box_of: None,
        failed_unseen: Default::default(),
        finished_unseen: Default::default(),
        message_queue: VecDeque::new(),
        takeover_asked: None,
        sent_mail: Vec::new(),
        chat: Default::default(),
        queue_seq: 0,
        title_loaded_session_id: None,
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
        feed_items: Vec::new(),
        feed_selection: None,
        feed_session: None,
        feed_unwrapped: Vec::new(),
        wrap_seen_only: false,
        #[cfg(test)]
        feed_builds: 0,
        selected_session_ids: HashSet::new(),
        selected_gallery_paths: HashSet::new(),
        artifact_preview: ArtifactPreviewState::default(),
    };

    // Register static context-menu targets for text fields, inspector headers, and usage cards.
    let sec_targets: Vec<(Id, String)> = ids
        .aux_sections
        .iter()
        .map(|s| (s.header, s.kind.title().to_string()))
        .collect();
    for (header_id, section) in sec_targets {
        ids.set_context_target(header_id, ContextMenuTarget::InspectorSection { section });
    }
    ids.set_context_target(
        ids.composer,
        ContextMenuTarget::TextField {
            node_id: ids.composer,
            is_composer: true,
        },
    );
    for field_id in [
        ids.search_input,
        ids.aux_title_field,
        ids.aux_notes_field,
        ids.claim_repo_field,
        ids.claim_area_field,
        ids.claim_purpose_field,
        ids.lock_repo_field,
        ids.lock_cmd_field,
        ids.chat.field,
    ] {
        ids.set_context_target(
            field_id,
            ContextMenuTarget::TextField {
                node_id: field_id,
                is_composer: false,
            },
        );
    }
    for canvas_id in [
        ids.chart_tokens_by_repo,
        ids.chart_sessions_by_provider,
        ids.quota_gauges_canvas,
    ] {
        let target = ContextMenuTarget::UsageCard {
            summary_md: String::new(),
        };
        ids.set_context_target(canvas_id, target.clone());
        if let Some(card_id) = ui.nodes[canvas_id].parent {
            ids.set_context_target(card_id, target);
        }
    }

    state.populate_settings_form(&mut ui, &ids);
    state.sync_all(&mut ui, &mut ids);
    (ui, ids, state)
}

impl RelayUiState {
    /// Opens the Calm Charcoal in-app Artifact Preview modal for a local document/code/HTML file. A PNG or JPEG
    /// opens in the image lightbox instead (the text preview would show its bytes).
    pub fn open_artifact_preview(&mut self, ui: &mut Ui, ids: &Ids, path: &Path) {
        self.open_artifact_preview_at(ui, ids, path, None);
    }

    /// Like [`Self::open_artifact_preview`], but a code file opens with `line` (1-based) marked and in view.
    pub fn open_artifact_preview_at(&mut self, ui: &mut Ui, ids: &Ids, path: &Path, line: Option<u32>) {
        if is_lightbox_image(path) {
            if self.artifact_preview.open {
                self.close_artifact_preview(ui, ids);
            }
            self.open_lightbox(ui, ids, vec![path.to_path_buf()], 0);
            return;
        }
        if self.lightbox_open {
            self.close_lightbox(ui, ids);
        }
        if self.site.open {
            self.close_site(ui, ids);
        }
        self.artifact_preview.open_path(path);
        self.artifact_preview.line = line;
        // A page opens beside the conversation when there is room for both.
        if self.artifact_preview.shows_page() && self.page_fits_beside(ui, ids) {
            self.place_page(ui, ids, true);
            return;
        }
        ui.set_visible(ids.workspace_body, false);
        self.sync_pages(ui, ids);
        self.refresh_preview(ui, ids);
    }

    /// The next page of a long document.
    pub fn show_more_of_preview(&mut self, ui: &mut Ui, ids: &Ids) {
        crate::ui::artifact_preview::show_more_lines(ui, &ids.artifact_preview, &mut self.artifact_preview, &self.palette, &fonts());
        ui.damage_all();
    }

    /// The preview has another width than its lines were broken for: a panel was dragged, or it got its place.
    pub fn rewrap_preview(&mut self, ui: &mut Ui, ids: &Ids) {
        crate::ui::artifact_preview::rewrap_preview(ui, &ids.artifact_preview, &mut self.artifact_preview, &self.palette, &fonts());
    }

    /// Draws the preview again from its state.
    pub fn refresh_preview(&mut self, ui: &mut Ui, ids: &Ids) {
        let f = fonts();
        refresh_artifact_preview_modal(ui, &ids.artifact_preview, &mut self.artifact_preview, &self.palette, &f);
    }

    /// Closes the in-app Artifact Preview modal and restores the workspace body; a page that came from the Pages tab
    /// goes back there.
    pub fn close_artifact_preview(&mut self, ui: &mut Ui, ids: &Ids) {
        if !self.artifact_preview.open {
            return;
        }
        if self.artifact_preview.place == PreviewPlace::FromTab {
            self.place_page(ui, ids, true);
            return;
        }
        self.close_page(ui, ids);
        ui.set_visible(ids.workspace_body, true);
    }
}
