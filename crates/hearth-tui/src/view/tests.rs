use super::draw;
use crate::state::{Tab, TuiState};
use chrono::{Duration, Utc};
use hearth_core::{
    ActiveBuildLock, ActiveClaim, Artifact, Provider, QuotaEntry, QuotaInfo, RepoSummary, Session,
    SessionStatus, Snapshot, SnapshotStats, TokenUsage,
};
use ratatui::backend::TestBackend;
use ratatui::Terminal;
use std::path::PathBuf;

fn render_to_string(st: &TuiState, width: u16, height: u16) -> String {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("create test terminal");
    terminal.draw(|f| draw(f, st)).expect("draw tui frame");
    let buf = terminal.backend().buffer();
    let mut out = String::new();
    for y in 0..height {
        for x in 0..width {
            out.push_str(buf[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

fn rich_dual_provider_snapshot() -> Snapshot {
    let now = Utc::now();
    let gallery = vec![
        Artifact {
            name: "p1_tree.png".into(),
            path: PathBuf::from(r"D:\code\parrots\assets\p1_tree.png"),
            repo_name: "parrots".into(),
            session_id: "agy-active-01".into(),
            size_bytes: 128_000,
        },
        Artifact {
            name: "panot_tile.png".into(),
            path: PathBuf::from(r"D:\code\parrots\assets\panot_tile.png"),
            repo_name: "parrots".into(),
            session_id: "agy-active-01".into(),
            size_bytes: 2_097_152,
        },
    ];

    let sessions = vec![
        Session {
            id: "agy-active-01".into(),
            provider: Provider::Google,
            model: "Gemini 4 Neon".into(),
            title: "Generate Moncada cypress lookdev".into(),
            repo_name: "parrots".into(),
            repo_root: Some(PathBuf::from(r"D:\code\parrots")),
            cwd: Some(PathBuf::from(r"D:\code\parrots")),
            branch: Some("master".into()),
            status: SessionStatus::Answering,
            last_role: "assistant".into(),
            last_message: "Streaming lime plaster normal map pass.".into(),
            updated_at: now - Duration::seconds(4),
            last_turn_secs: Some(7.5),
            active_secs: 240.0,
            turn_count: 8,
            tokens: TokenUsage {
                input: 14_000,
                output: 3_200,
                thinking: 1_800,
                cache_read: 22_000,
                cache_creation: 0,
            },
            artifacts: gallery.clone(),
        },
        Session {
            id: "claude-edit-02".into(),
            provider: Provider::Anthropic,
            model: "Claude Opus 5.5".into(),
            title: "Wire foliage wind sway shader".into(),
            repo_name: "parrots".into(),
            repo_root: Some(PathBuf::from(r"D:\code\parrots")),
            cwd: Some(PathBuf::from(r"D:\code\parrots")),
            branch: Some("master".into()),
            status: SessionStatus::ToolUse("Edit".into()),
            last_role: "tool".into(),
            last_message: "Editing crates/world/src/foliage.rs".into(),
            updated_at: now - Duration::seconds(9),
            last_turn_secs: Some(12.3),
            active_secs: 510.0,
            turn_count: 15,
            tokens: TokenUsage {
                input: 28_000,
                output: 6_400,
                thinking: 0,
                cache_read: 85_000,
                cache_creation: 2_600,
            },
            artifacts: Vec::new(),
        },
        Session {
            id: "claude-wait-03".into(),
            provider: Provider::Anthropic,
            model: "Claude Sonnet 4".into(),
            title: "Check search p95 reranker".into(),
            repo_name: "lore".into(),
            repo_root: Some(PathBuf::from(r"D:\code\lore")),
            cwd: Some(PathBuf::from(r"D:\code\lore")),
            branch: Some("main".into()),
            status: SessionStatus::Waiting,
            last_role: "user".into(),
            last_message: "Waiting for tool approval.".into(),
            updated_at: now - Duration::minutes(1),
            last_turn_secs: None,
            active_secs: 90.0,
            turn_count: 3,
            tokens: TokenUsage {
                input: 4_000,
                output: 900,
                thinking: 0,
                cache_read: 1_100,
                cache_creation: 0,
            },
            artifacts: Vec::new(),
        },
        Session {
            id: "agy-err-04".into(),
            provider: Provider::Google,
            model: "Gemini 4 Flash".into(),
            title: "Run nightly eval check".into(),
            repo_name: "lore".into(),
            repo_root: Some(PathBuf::from(r"D:\code\lore")),
            cwd: Some(PathBuf::from(r"D:\code\lore")),
            branch: Some("main".into()),
            status: SessionStatus::Error("timeout".into()),
            last_role: "system".into(),
            last_message: "Request timed out.".into(),
            updated_at: now - Duration::minutes(6),
            last_turn_secs: Some(30.0),
            active_secs: 45.0,
            turn_count: 2,
            tokens: TokenUsage {
                input: 1_500,
                output: 200,
                thinking: 0,
                cache_read: 0,
                cache_creation: 0,
            },
            artifacts: Vec::new(),
        },
    ];

    let repos = vec![
        RepoSummary {
            name: "parrots".into(),
            anthropic_count: 1,
            google_count: 1,
            active_anthropic: 1,
            active_google: 1,
            anthropic_tokens: 122_000,
            google_tokens: 41_000,
            active_secs: 750.0,
        },
        RepoSummary {
            name: "lore".into(),
            anthropic_count: 1,
            google_count: 1,
            active_anthropic: 1,
            active_google: 0,
            anthropic_tokens: 6_000,
            google_tokens: 1_700,
            active_secs: 135.0,
        },
    ];

    let claims = vec![
        ActiveClaim {
            repo: "parrots".into(),
            area: "crates/world/foliage".into(),
            provider: Provider::Anthropic,
            purpose: "Wind sway shader pass".into(),
            claimed_at: now - Duration::minutes(10),
        },
        ActiveClaim {
            repo: "parrots".into(),
            area: "crates/world/foliage/trees.rs".into(),
            provider: Provider::Google,
            purpose: "Overlap warning: tree LOD cards".into(),
            claimed_at: now - Duration::minutes(3),
        },
    ];

    let build_lock = Some(ActiveBuildLock {
        repo: "parrots".into(),
        provider: Provider::Anthropic,
        command: "cargo test -p world".into(),
        pid: 4242,
        acquired_at: now - Duration::seconds(20),
    });

    let google_quota = QuotaInfo {
        buckets: vec![
            QuotaEntry {
                id: "gemini-5h".into(),
                name: "Five Hour Limit".into(),
                group: "Gemini Models".into(),
                window: "5h".into(),
                remaining_fraction: 0.66,
                reset_time: Some(now + Duration::minutes(50)),
            },
            QuotaEntry {
                id: "gemini-weekly".into(),
                name: "Weekly Limit".into(),
                group: "Gemini Models".into(),
                window: "weekly".into(),
                remaining_fraction: 0.93,
                reset_time: Some(now + Duration::days(5)),
            },
        ],
        error: None,
    };

    Snapshot {
        stats: SnapshotStats {
            total_sessions: 4,
            anthropic_sessions: 2,
            google_sessions: 2,
            active_sessions: 3,
            anthropic_tokens: TokenUsage {
                input: 32_000,
                output: 7_300,
                thinking: 0,
                cache_read: 86_100,
                cache_creation: 2_600,
            },
            google_tokens: TokenUsage {
                input: 15_500,
                output: 3_400,
                thinking: 1_800,
                cache_read: 22_000,
                cache_creation: 0,
            },
            total_images: gallery.len(),
            scan_ms: 3.4,
        },
        sessions,
        repos,
        gallery,
        claims,
        build_lock,
        google_quota,
    }
}

#[test]
fn renders_wide_layout_160x45_with_dual_provider_fixture() {
    let st = TuiState::new(rich_dual_provider_snapshot());
    let screen = render_to_string(&st, 160, 45);

    // Header: branding, dual-provider stats, and held Anvil lock
    assert!(screen.contains("HEARTH"));
    assert!(screen.contains("All your coding agents"));
    assert!(screen.contains("3 Active"));
    assert!(screen.contains("Anthropic 2"));
    assert!(screen.contains("Google 2"));
    assert!(screen.contains("ANVIL HELD: parrots"));

    // Left rail: repos + Google Mana quota gauges
    assert!(screen.contains("Repos [/]"));
    assert!(screen.contains("All Camps (4)"));
    assert!(screen.contains("parrots"));
    assert!(screen.contains("Google Mana"));
    assert!(screen.contains("5h: 66%"));
    assert!(screen.contains("Wk: 93%"));

    // Center: tabs + dual-provider rows with status badges
    assert!(screen.contains("1:Camp"));
    assert!(screen.contains("2:Anthropic"));
    assert!(screen.contains("3:Google"));
    assert!(screen.contains("4:Loot"));
    assert!(screen.contains("5:Claims"));
    assert!(screen.contains("Sessions (4) [j/k]"));
    assert!(screen.contains("AGY"));
    assert!(screen.contains("CLAUDE"));
    assert!(screen.contains("ANSWERING"));
    assert!(screen.contains("TOOL:Edit"));
    assert!(screen.contains("WAITING"));
    assert!(screen.contains("ERROR"));

    // Right pane: Dossier + Composer
    assert!(screen.contains("Dossier"));
    assert!(screen.contains("Gemini 4 Neon"));
    assert!(screen.contains("Latest message:"));
    assert!(screen.contains("Streaming lime plaster normal map pass."));
    assert!(screen.contains("Composer [Reply Selected] [i/t/h]"));

    // Footer
    assert!(screen.contains("3.4 ms"));
    assert!(screen.contains("0 tok"));
}

#[test]
fn renders_compact_layout_80x24_without_panicking() {
    let st = TuiState::new(rich_dual_provider_snapshot());
    let screen = render_to_string(&st, 80, 24);

    assert!(screen.contains("HEARTH"));
    assert!(screen.contains("Repos"));
    assert!(screen.contains("Dossier"));
    assert!(screen.contains("Composer"));

    // Also verify extreme small terminal size renders without panicking
    let tiny = render_to_string(&st, 40, 12);
    assert!(!tiny.is_empty());
}

#[test]
fn the_chosen_row_shows_however_long_the_list_is() {
    let mut snap = rich_dual_provider_snapshot();
    let (session, repo, asset) = (snap.sessions[0].clone(), snap.repos[0].clone(), snap.gallery[0].clone());
    snap.sessions = (0..200).map(|i| Session { id: format!("s-{i}"), title: format!("row-{i:03}"), ..session.clone() }).collect();
    snap.repos = (0..90).map(|i| RepoSummary { name: format!("camp-{i:02}"), ..repo.clone() }).collect();
    snap.gallery = (0..200).map(|i| Artifact { name: format!("pic-{i:03}.png"), ..asset.clone() }).collect();
    let mut st = TuiState::new(snap);
    for at in [0, 60, 199] {
        st.session_idx = at;
        for focus in [false, true] {
            st.focus_mode = focus;
            let screen = render_to_string(&st, 160, 40);
            assert!(screen.contains(&format!("row-{at:03}")), "row {at}, focus {focus}:\n{screen}");
        }
    }
    st.focus_mode = false;
    st.repo_idx = 90;
    assert!(render_to_string(&st, 160, 40).contains("▸ ●● camp-89"));
    st.tab = Tab::Loot;
    assert!(render_to_string(&st, 160, 40).contains("of 200"), "the table says it is cut");
}

#[test]
fn renders_claims_tab_and_loot_gallery_tab() {
    let mut st = TuiState::new(rich_dual_provider_snapshot());

    st.tab = Tab::Claims;
    let claims_screen = render_to_string(&st, 160, 45);
    assert!(claims_screen.contains("Active Territory Claims"));
    assert!(claims_screen.contains("crates/world/foliage"));
    assert!(claims_screen.contains("Overlap warning"));
    assert!(claims_screen.contains("CLAUDE"));
    assert!(claims_screen.contains("AGY"));

    st.tab = Tab::Loot;
    let loot_screen = render_to_string(&st, 160, 45);
    assert!(loot_screen.contains("Loot Gallery (Nano Banana)"));
    assert!(loot_screen.contains("p1_tree.png"));
    assert!(loot_screen.contains("panot_tile.png"));
    assert!(loot_screen.contains("125 KB"));
    assert!(loot_screen.contains("2.0 MB"));
}

#[test]
fn renders_provider_filtered_tabs_and_empty_states() {
    let mut st = TuiState::new(rich_dual_provider_snapshot());

    st.tab = Tab::Anthropic;
    let anth_screen = render_to_string(&st, 160, 45);
    assert!(anth_screen.contains("Sessions (2) [j/k]"));
    assert!(anth_screen.contains("TOOL:Edit"));
    assert!(!anth_screen.contains("ANSWERING"));

    st.tab = Tab::Google;
    let goog_screen = render_to_string(&st, 160, 45);
    assert!(goog_screen.contains("Sessions (2) [j/k]"));
    assert!(goog_screen.contains("ANSWERING"));
    assert!(!goog_screen.contains("TOOL:Edit"));

    // Empty snapshot renders free lock, quota prompt, zero sessions, and empty dossier
    let empty = TuiState::new(Snapshot {
        sessions: Vec::new(),
        repos: Vec::new(),
        gallery: Vec::new(),
        claims: Vec::new(),
        build_lock: None,
        google_quota: QuotaInfo::default(),
        stats: SnapshotStats::default(),
    });
    let empty_screen = render_to_string(&empty, 160, 45);
    assert!(empty_screen.contains("ANVIL FREE"));
    assert!(empty_screen.contains("Press [r] to poll"));
    assert!(empty_screen.contains("agy usage --json"));
    assert!(empty_screen.contains("Sessions (0) [j/k]"));
    assert!(empty_screen.contains("No session selected"));
}

#[test]
fn renders_active_composer_all_targets_and_draft_text() {
    let mut st = TuiState::new(rich_dual_provider_snapshot());
    st.composing = true;

    let expected_titles = [
        (0, "Composer [Reply Selected] [i/t/h]"),
        (1, "Composer [Anthropic · Claude] [i/t/h]"),
        (2, "Composer [Google · Antigravity] [i/t/h]"),
        (3, "Composer [Google · Nano Banana] [i/t/h]"),
    ];
    for (target, title) in expected_titles {
        st.target = target;
        let screen = render_to_string(&st, 160, 45);
        assert!(
            screen.contains(title),
            "expected composer title `{title}` for target {target}"
        );
        assert!(screen.contains("Type prompt, Enter to send"));
    }

    // Non-empty draft text replaces placeholder in composer box
    st.composer = "Audit foliage wind shader".into();
    let screen = render_to_string(&st, 160, 45);
    assert!(screen.contains("Audit foliage wind shader"));
    assert!(!screen.contains("Type prompt, Enter to send"));
}

#[test]
fn renders_focus_mode_wide_compact_and_full_width_without_panicking() {
    let mut st = TuiState::new(rich_dual_provider_snapshot());
    st.focus_mode = true;

    // 160x45 Focus Mode with 30/70 switcher + Focus Dossier
    let wide = render_to_string(&st, 160, 45);
    assert!(wide.contains("FOCUS"));
    assert!(!wide.contains("Repos [/]"));
    assert!(wide.contains("Focus Dossier [f/b]"));
    assert!(wide.contains("Generate Moncada cypress lookdev"));
    assert!(wide.contains("p1_tree.png"));
    assert!(wide.contains("Composer [Reply Selected]"));

    // 80x24 compact Focus Mode
    let compact = render_to_string(&st, 80, 24);
    assert!(compact.contains("HEARTH"));
    assert!(!compact.contains("Repos [/]"));
    assert!(compact.contains("Focus Dossier"));
    assert!(compact.contains("Composer"));

    // Full-width 100% chat Focus Mode (`b` hides compact sidebar)
    st.show_dossier = false;
    let full = render_to_string(&st, 160, 45);
    assert!(full.contains("Focus Dossier [f/b]"));
    assert!(full.contains("Streaming lime plaster normal map pass."));
    assert!(!full.contains("Sessions (4)"));

    // Board mode with collapsed dossier (`b`) hides Dossier while keeping Repos + Sessions
    st.focus_mode = false;
    st.show_dossier = false;
    let board_no_dossier = render_to_string(&st, 160, 45);
    assert!(board_no_dossier.contains("Repos [/]"));
    assert!(board_no_dossier.contains("Sessions (4) [j/k]"));
    assert!(!board_no_dossier.contains("Latest message:"));
}

#[test]
fn renders_help_overlay_and_active_search_and_active_only_banners() {
    let mut st = TuiState::new(rich_dual_provider_snapshot());

    // Live search + active-only pill in Sessions header
    st.search_query = "parrots".into();
    st.active_only = true;
    let filtered = render_to_string(&st, 160, 45);
    assert!(filtered.contains("filter: \"parrots\" [Esc clear]"));
    assert!(filtered.contains("[ACTIVE ONLY]"));
    assert!(filtered.contains("Sessions (2)"));

    // Active typing search cursor
    st.search_active = true;
    let typing = render_to_string(&st, 160, 45);
    assert!(typing.contains("filter: \"parrots_\" [Enter keep · Esc clear]"));

    // Help / Command Palette modal renders cleanly across wide, compact, and tiny terminals
    st.search_active = false;
    st.show_help = true;
    let help_wide = render_to_string(&st, 160, 45);
    assert!(help_wide.contains("Hearth Help & Command Palette"));
    assert!(help_wide.contains("/handoff"));
    assert!(help_wide.contains("/new <g|c> <p>"));
    assert!(help_wide.contains("/claim"));
    assert!(help_wide.contains("/unlock"));

    let help_compact = render_to_string(&st, 80, 24);
    assert!(help_compact.contains("Hearth Help & Command Palette"));

    let help_tiny = render_to_string(&st, 40, 12);
    assert!(!help_tiny.is_empty());
}
