use super::keys::{handle_key, paste, Action};
use super::{apply_bg_msg, fingerprint, BgMsg, Rescan, RESCAN_FASTEST, RESCAN_SLOWEST};
use crate::state::{Tab, TuiState};
use crossterm::event::{KeyCode, KeyModifiers};
use hearth_core::{HearthEngine, QuotaInfo, Snapshot, SnapshotStats};
use std::time::Instant;

pub(super) fn empty_state() -> TuiState {
    TuiState::new(Snapshot {
        sessions: Vec::new(),
        repos: Vec::new(),
        gallery: Vec::new(),
        claims: Vec::new(),
        build_lock: None,
        google_quota: QuotaInfo::default(),
        stats: SnapshotStats::default(),
    })
}

#[test]
fn navigation_bounds_on_empty_single_and_multiple_sessions() {
    // Empty list stays at 0 on Up/Down/Left/Right
    let mut empty = empty_state();
    handle_key(&mut empty, KeyCode::Down, KeyModifiers::NONE, false);
    handle_key(&mut empty, KeyCode::Char('j'), KeyModifiers::NONE, false);
    assert_eq!(empty.session_idx, 0);
    handle_key(&mut empty, KeyCode::Up, KeyModifiers::NONE, false);
    handle_key(&mut empty, KeyCode::Char('k'), KeyModifiers::NONE, false);
    assert_eq!(empty.session_idx, 0);
    handle_key(&mut empty, KeyCode::Right, KeyModifiers::NONE, false);
    assert_eq!(empty.repo_idx, 0);

    // Single-item list stays clamped at 0
    let mut single_snap = HearthEngine::demo_snapshot(Vec::new());
    single_snap.sessions.truncate(1);
    let mut single = TuiState::new(single_snap);
    handle_key(&mut single, KeyCode::Char('j'), KeyModifiers::NONE, false);
    assert_eq!(single.session_idx, 0);
    handle_key(&mut single, KeyCode::Char('k'), KeyModifiers::NONE, false);
    assert_eq!(single.session_idx, 0);

    // Multiple items (4 sessions, 5 repos)
    let mut st = TuiState::new(HearthEngine::demo_snapshot(Vec::new()));
    for _ in 0..10 {
        handle_key(&mut st, KeyCode::Char('j'), KeyModifiers::NONE, false);
    }
    assert_eq!(st.session_idx, 3);
    handle_key(&mut st, KeyCode::Char('k'), KeyModifiers::NONE, false);
    assert_eq!(st.session_idx, 2);
    for _ in 0..10 {
        handle_key(&mut st, KeyCode::Up, KeyModifiers::NONE, false);
    }
    assert_eq!(st.session_idx, 0);

    // Repo switching resets session_idx and clamps at [0..=repos.len()]
    st.session_idx = 2;
    handle_key(&mut st, KeyCode::Char(']'), KeyModifiers::NONE, false);
    assert_eq!(st.repo_idx, 1);
    assert_eq!(st.session_idx, 0);
    for _ in 0..20 {
        handle_key(&mut st, KeyCode::Right, KeyModifiers::NONE, false);
    }
    assert_eq!(st.repo_idx, st.snap.repos.len());
    for _ in 0..20 {
        handle_key(&mut st, KeyCode::Char('['), KeyModifiers::NONE, false);
    }
    assert_eq!(st.repo_idx, 0);
}

#[test]
fn tab_toggles_quit_and_refresh_keys() {
    let mut st = TuiState::new(HearthEngine::demo_snapshot(Vec::new()));
    st.session_idx = 2;

    assert_eq!(
        handle_key(&mut st, KeyCode::Char('2'), KeyModifiers::NONE, false),
        Action::None
    );
    assert_eq!(st.tab, Tab::Anthropic);
    assert_eq!(st.session_idx, 0);

    st.session_idx = 1;
    handle_key(&mut st, KeyCode::Char('3'), KeyModifiers::NONE, false);
    assert_eq!(st.tab, Tab::Google);
    assert_eq!(st.session_idx, 0);

    handle_key(&mut st, KeyCode::Char('4'), KeyModifiers::NONE, false);
    assert_eq!(st.tab, Tab::Loot);

    handle_key(&mut st, KeyCode::Char('5'), KeyModifiers::NONE, false);
    assert_eq!(st.tab, Tab::Claims);

    st.session_idx = 2;
    handle_key(&mut st, KeyCode::Char('1'), KeyModifiers::NONE, false);
    assert_eq!(st.tab, Tab::Board);
    assert_eq!(st.session_idx, 0);

    // Quit keys
    assert_eq!(
        handle_key(&mut st, KeyCode::Char('q'), KeyModifiers::NONE, false),
        Action::Quit
    );
    assert_eq!(
        handle_key(&mut st, KeyCode::Char('c'), KeyModifiers::CONTROL, false),
        Action::Quit
    );
    // Plain 'c' without Ctrl does not quit
    assert_eq!(
        handle_key(&mut st, KeyCode::Char('c'), KeyModifiers::NONE, false),
        Action::None
    );

    // Refresh only fires when not in demo mode
    assert_eq!(
        handle_key(&mut st, KeyCode::Char('r'), KeyModifiers::NONE, true),
        Action::None
    );
    assert_eq!(
        handle_key(&mut st, KeyCode::Char('r'), KeyModifiers::NONE, false),
        Action::Refresh
    );
    assert!(st.status_line.contains("Refreshing"));
}

#[test]
fn composer_input_backspace_esc_enter_and_target_cycle() {
    let mut st = TuiState::new(HearthEngine::demo_snapshot(Vec::new()));
    assert!(!st.composing);
    assert_eq!(st.target, 0);

    // Cycle target 0 -> 1 -> 2 -> 3 -> 0
    for expected in [1, 2, 3, 0] {
        handle_key(&mut st, KeyCode::Char('t'), KeyModifiers::NONE, false);
        assert_eq!(st.target, expected);
    }

    // Enter compose mode
    handle_key(&mut st, KeyCode::Char('i'), KeyModifiers::NONE, false);
    assert!(st.composing);

    // Typing 'q', 'h', '1' inside composer appends text instead of quitting/switching tabs
    for ch in "qh1!".chars() {
        let act = handle_key(&mut st, KeyCode::Char(ch), KeyModifiers::NONE, false);
        assert_eq!(act, Action::None);
    }
    assert_eq!(st.composer, "qh1!");
    assert_eq!(st.tab, Tab::Board);

    // Backspace removes trailing char
    handle_key(&mut st, KeyCode::Backspace, KeyModifiers::NONE, false);
    assert_eq!(st.composer, "qh1");

    // Enter dispatches Send
    assert_eq!(
        handle_key(&mut st, KeyCode::Enter, KeyModifiers::NONE, false),
        Action::Send
    );

    // Esc exits compose mode while keeping draft text
    handle_key(&mut st, KeyCode::Esc, KeyModifiers::NONE, false);
    assert!(!st.composing);
    assert_eq!(st.composer, "qh1");

    // Re-enter and backspace until empty (including extra backspace on empty)
    handle_key(&mut st, KeyCode::Char('i'), KeyModifiers::NONE, false);
    for _ in 0..5 {
        handle_key(&mut st, KeyCode::Backspace, KeyModifiers::NONE, false);
    }
    assert!(st.composer.is_empty());
}

#[test]
fn apply_bg_msg_updates_snapshot_and_completion_status() {
    let mut st = TuiState::new(HearthEngine::demo_snapshot(Vec::new()));
    st.session_idx = 3;

    // Smaller snapshot clamps session_idx and does not request follow-up refresh
    let mut shrunk = HearthEngine::demo_snapshot(Vec::new());
    shrunk.sessions.truncate(2);
    let refresh = apply_bg_msg(&mut st, BgMsg::Snap(shrunk));
    assert!(!refresh);
    assert_eq!(st.session_idx, 1);

    // Done(Ok) clears busy, sets status, and signals refresh
    st.busy = true;
    let refresh = apply_bg_msg(&mut st, BgMsg::Done(Ok("Completed in 1.2s".into())));
    assert!(refresh);
    assert!(!st.busy);
    assert_eq!(st.status_line, "Completed in 1.2s");

    // Done(Err) clears busy, prefixes "Error: ", and signals refresh
    st.busy = true;
    let refresh = apply_bg_msg(&mut st, BgMsg::Done(Err("binary missing".into())));
    assert!(refresh);
    assert!(!st.busy);
    assert_eq!(st.status_line, "Error: binary missing");
}

#[test]
fn search_active_only_triage_focus_dossier_and_help_keys() {
    let mut st = TuiState::new(HearthEngine::demo_snapshot(Vec::new()));
    st.snap.sessions[2].status = hearth_core::SessionStatus::Idle;
    st.snap.sessions[3].status = hearth_core::SessionStatus::Error("panic".into());

    // Focus mode (`f`) and dossier/sidebar toggle (`b`)
    assert!(!st.focus_mode);
    assert!(st.show_dossier);
    handle_key(&mut st, KeyCode::Char('f'), KeyModifiers::NONE, false);
    assert!(st.focus_mode);
    handle_key(&mut st, KeyCode::Char('b'), KeyModifiers::NONE, false);
    assert!(!st.show_dossier);
    handle_key(&mut st, KeyCode::Char('b'), KeyModifiers::NONE, false);
    assert!(st.show_dossier);
    handle_key(&mut st, KeyCode::Char('f'), KeyModifiers::NONE, false);
    assert!(!st.focus_mode);

    // Live typeahead search (`/`): typing filters live, Enter keeps filter, Esc clears
    handle_key(&mut st, KeyCode::Char('/'), KeyModifiers::NONE, false);
    assert!(st.search_active);
    for ch in "parrots".chars() {
        handle_key(&mut st, KeyCode::Char(ch), KeyModifiers::NONE, false);
    }
    assert_eq!(st.search_query, "parrots");
    assert_eq!(st.visible_sessions().len(), 2);
    handle_key(&mut st, KeyCode::Enter, KeyModifiers::NONE, false);
    assert!(!st.search_active);
    assert_eq!(st.search_query, "parrots");
    // Esc in normal mode clears search filter
    handle_key(&mut st, KeyCode::Esc, KeyModifiers::NONE, false);
    assert!(st.search_query.is_empty());
    assert_eq!(st.visible_sessions().len(), 4);

    // Active-only toggle (`a`)
    handle_key(&mut st, KeyCode::Char('a'), KeyModifiers::NONE, false);
    assert!(st.active_only);
    assert_eq!(st.visible_sessions().len(), 3);
    handle_key(&mut st, KeyCode::Char('a'), KeyModifiers::NONE, false);
    assert!(!st.active_only);

    // Needs-attention jump (`!`) selects Error session even when filtered out
    st.repo_idx = 1;
    handle_key(&mut st, KeyCode::Char('!'), KeyModifiers::NONE, false);
    assert_eq!(st.repo_idx, 0);
    assert_eq!(
        st.selected_session().map(|s| s.id.as_str()),
        Some(st.snap.sessions[3].id.as_str())
    );

    // Help overlay (`?` and `Ctrl+P`) blocks normal navigation until closed
    handle_key(&mut st, KeyCode::Char('?'), KeyModifiers::NONE, false);
    assert!(st.show_help);
    let prev_tab = st.tab;
    handle_key(&mut st, KeyCode::Char('4'), KeyModifiers::NONE, false);
    assert_eq!(st.tab, prev_tab);
    handle_key(&mut st, KeyCode::Esc, KeyModifiers::NONE, false);
    assert!(!st.show_help);

    handle_key(&mut st, KeyCode::Char('p'), KeyModifiers::CONTROL, false);
    assert!(st.show_help);
    handle_key(&mut st, KeyCode::Char('?'), KeyModifiers::NONE, false);
    assert!(!st.show_help);
}

#[test]
fn an_idle_tui_rescans_less_and_less_but_never_two_at_once() {
    let t0 = Instant::now();
    let mut r = Rescan::new(t0);
    assert!(r.due(t0 + RESCAN_FASTEST));
    r.started(t0);
    assert!(!r.due(t0 + RESCAN_SLOWEST * 2), "a scan in flight blocks the next");
    r.arrived(7);
    assert_eq!(r.every, RESCAN_FASTEST, "the first result is news");
    for _ in 0..10 {
        r.arrived(7);
    }
    assert_eq!(r.every, RESCAN_SLOWEST, "unchanged scans back off to the slowest");
    r.hurry();
    assert_eq!(r.every, RESCAN_FASTEST, "a key press brings it back");
    r.arrived(7);
    r.arrived(8);
    assert_eq!(r.every, RESCAN_FASTEST, "a change keeps it quick");
}

#[test]
fn a_scans_own_timing_does_not_count_as_a_change() {
    let a = HearthEngine::demo_snapshot(Vec::new());
    let mut b = a.clone();
    b.stats.scan_ms += 41.5;
    assert_eq!(fingerprint(&a), fingerprint(&b));
    b.sessions[0].last_message.push_str(" and one more turn");
    assert_ne!(fingerprint(&a), fingerprint(&b));
}

#[test]
fn a_handoff_needs_h_twice_and_any_other_key_cancels_it() {
    let mut st = TuiState::new(HearthEngine::demo_snapshot(Vec::new()));
    let h = |st: &mut TuiState| handle_key(st, KeyCode::Char('h'), KeyModifiers::NONE, false);
    assert_eq!(h(&mut st), Action::None, "the first h only asks");
    assert!(st.status_line.contains("Press h again"));
    assert_eq!(h(&mut st), Action::Handoff);
    assert_eq!(h(&mut st), Action::None, "armed again from scratch");
    handle_key(&mut st, KeyCode::Down, KeyModifiers::NONE, false);
    assert_eq!(h(&mut st), Action::None, "another key cancelled the first h");
}

#[test]
fn a_paste_goes_into_the_open_composer_and_is_dropped_otherwise() {
    let mut st = TuiState::new(HearthEngine::demo_snapshot(Vec::new()));
    paste(&mut st, "q\nh");
    assert!(st.composer.is_empty() && !st.composing);
    st.composing = true;
    paste(&mut st, "line one\nline two");
    assert_eq!(st.composer, "line one\nline two");
}
