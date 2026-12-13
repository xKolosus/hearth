use crate::follow::follow_serve;
use crate::input::{read_input, Input};
use crate::state::{Tab, TuiState};
use crate::view;
use crossterm::event::{DisableBracketedPaste, EnableBracketedPaste, KeyCode, KeyModifiers};
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use crossterm::ExecutableCommand;
use hearth_core::{fmt_tokens, HandoffRequest, HearthEngine, Provider, SendRequest, Snapshot};
use ratatui::Terminal;
use std::io::stdout;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

enum BgMsg {
    Snap(Snapshot),
    Done(Result<String, String>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    None,
    Quit,
    Send,
    Handoff,
    Refresh,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlashCmd {
    Handoff { instruction: Option<String> },
    New { provider: Provider, prompt: String },
    Claim { area: String, purpose: String },
    Unlock,
    Usage,
    Help,
}

/// Pure parser for TUI composer slash commands (`/handoff`, `/new`, `/claim`, `/unlock`, `/usage`, `/help`).
pub fn parse_composer_slash(input: &str) -> Option<SlashCmd> {
    let trimmed = input.trim();
    if !trimmed.starts_with('/') {
        return None;
    }
    let (cmd, rest) = match trimmed.split_once(char::is_whitespace) {
        Some((c, r)) => (c, r.trim()),
        None => (trimmed, ""),
    };
    match cmd.to_ascii_lowercase().as_str() {
        "/handoff" => Some(SlashCmd::Handoff {
            instruction: if rest.is_empty() {
                None
            } else {
                Some(rest.to_string())
            },
        }),
        "/new" => {
            let (prov_raw, prompt_raw) = rest.split_once(char::is_whitespace)?;
            let provider = match prov_raw.to_ascii_lowercase().as_str() {
                "google" | "agy" => Provider::Google,
                "claude" | "anthropic" => Provider::Anthropic,
                _ => return None,
            };
            let prompt = prompt_raw.trim();
            if prompt.is_empty() {
                return None;
            }
            Some(SlashCmd::New {
                provider,
                prompt: prompt.to_string(),
            })
        }
        "/claim" => {
            let (area_raw, purpose_raw) = match rest.split_once(char::is_whitespace) {
                Some((a, p)) => (a.trim(), p.trim()),
                None => (rest.trim(), ""),
            };
            if area_raw.is_empty() {
                return None;
            }
            let purpose = if purpose_raw.is_empty() {
                "active work".to_string()
            } else {
                purpose_raw.to_string()
            };
            Some(SlashCmd::Claim {
                area: area_raw.to_string(),
                purpose,
            })
        }
        "/unlock" => Some(SlashCmd::Unlock),
        "/usage" => Some(SlashCmd::Usage),
        "/help" => Some(SlashCmd::Help),
        _ => None,
    }
}

fn apply_bg_msg(st: &mut TuiState, msg: BgMsg) -> bool {
    match msg {
        BgMsg::Snap(s) => {
            st.snap = s;
            st.clamp_selection();
            false
        }
        BgMsg::Done(res) => {
            st.busy = false;
            st.status_line = match res {
                Ok(ok) => ok,
                Err(e) => format!("Error: {e}"),
            };
            true
        }
    }
}

fn handle_key(st: &mut TuiState, code: KeyCode, modifiers: KeyModifiers, demo: bool) -> Action {
    if st.show_help {
        return match code {
            KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => Action::Quit,
            KeyCode::Esc | KeyCode::Char('?') | KeyCode::Enter => {
                st.show_help = false;
                Action::None
            }
            KeyCode::Char('p') if modifiers.contains(KeyModifiers::CONTROL) => {
                st.show_help = false;
                Action::None
            }
            _ => Action::None,
        };
    }

    if st.search_active {
        return match code {
            KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => Action::Quit,
            KeyCode::Esc => {
                st.search_query.clear();
                st.search_active = false;
                st.session_idx = 0;
                st.clamp_selection();
                st.status_line = "Search filter cleared".into();
                Action::None
            }
            KeyCode::Enter => {
                st.search_active = false;
                st.clamp_selection();
                if st.search_query.trim().is_empty() {
                    st.search_query.clear();
                    st.status_line = "Search closed".into();
                } else {
                    st.status_line =
                        format!("Filtered by \"{}\" · [Esc] clear", st.search_query.trim());
                }
                Action::None
            }
            KeyCode::Backspace => {
                st.search_query.pop();
                st.session_idx = 0;
                st.clamp_selection();
                Action::None
            }
            KeyCode::Down => {
                let len = st.visible_sessions().len();
                if len > 0 {
                    st.session_idx = (st.session_idx + 1).min(len - 1);
                }
                Action::None
            }
            KeyCode::Up => {
                st.session_idx = st.session_idx.saturating_sub(1);
                Action::None
            }
            KeyCode::Char(c) => {
                st.search_query.push(c);
                st.session_idx = 0;
                st.clamp_selection();
                Action::None
            }
            _ => Action::None,
        };
    }

    if st.composing {
        match code {
            KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => Action::Quit,
            KeyCode::Esc => {
                st.composing = false;
                Action::None
            }
            KeyCode::Enter => Action::Send,
            KeyCode::Backspace => {
                st.composer.pop();
                Action::None
            }
            KeyCode::Char(c) => {
                st.composer.push(c);
                Action::None
            }
            _ => Action::None,
        }
    } else {
        let handoff_armed = std::mem::take(&mut st.handoff_armed);
        match code {
            KeyCode::Char('q') => Action::Quit,
            KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => Action::Quit,
            KeyCode::Char('?') => {
                st.show_help = true;
                Action::None
            }
            KeyCode::Char('p') if modifiers.contains(KeyModifiers::CONTROL) => {
                st.show_help = true;
                Action::None
            }
            KeyCode::Char('f') => {
                st.focus_mode = !st.focus_mode;
                st.status_line = if st.focus_mode {
                    "Focus Mode ON · [b] toggle sidebar · [f] return to Fleet".into()
                } else {
                    "Board / Fleet Mode · [f] Focus Mode · [b] toggle dossier".into()
                };
                Action::None
            }
            KeyCode::Char('b') => {
                st.show_dossier = !st.show_dossier;
                st.status_line = if st.focus_mode {
                    if st.show_dossier {
                        "Focus sidebar shown".into()
                    } else {
                        "Focus sidebar hidden (full-width chat)".into()
                    }
                } else if st.show_dossier {
                    "Dossier panel shown".into()
                } else {
                    "Dossier panel collapsed".into()
                };
                Action::None
            }
            KeyCode::Char('/') => {
                st.search_active = true;
                st.status_line =
                    "Search sessions: type to filter · [Enter] keep · [Esc] clear".into();
                Action::None
            }
            KeyCode::Esc => {
                if !st.search_query.is_empty() {
                    st.search_query.clear();
                    st.session_idx = 0;
                    st.clamp_selection();
                    st.status_line = "Search filter cleared".into();
                }
                Action::None
            }
            KeyCode::Char('a') => {
                st.active_only = !st.active_only;
                st.session_idx = 0;
                st.clamp_selection();
                st.status_line = if st.active_only {
                    "Filter: ACTIVE / ATTENTION ONLY · [a] show all".into()
                } else {
                    "Filter: showing all sessions".into()
                };
                Action::None
            }
            KeyCode::Char('!') => {
                st.jump_to_urgent();
                Action::None
            }
            KeyCode::Char('1') => {
                st.tab = Tab::Board;
                st.session_idx = 0;
                Action::None
            }
            KeyCode::Char('2') => {
                st.tab = Tab::Anthropic;
                st.session_idx = 0;
                Action::None
            }
            KeyCode::Char('3') => {
                st.tab = Tab::Google;
                st.session_idx = 0;
                Action::None
            }
            KeyCode::Char('4') => {
                st.tab = Tab::Loot;
                Action::None
            }
            KeyCode::Char('5') => {
                st.tab = Tab::Claims;
                Action::None
            }
            KeyCode::Down | KeyCode::Char('j') => {
                let len = st.visible_sessions().len();
                if len > 0 {
                    st.session_idx = (st.session_idx + 1).min(len - 1);
                }
                Action::None
            }
            KeyCode::Up | KeyCode::Char('k') => {
                st.session_idx = st.session_idx.saturating_sub(1);
                Action::None
            }
            KeyCode::Char(']') | KeyCode::Right => {
                st.repo_idx = (st.repo_idx + 1).min(st.snap.repos.len());
                st.session_idx = 0;
                Action::None
            }
            KeyCode::Char('[') | KeyCode::Left => {
                st.repo_idx = st.repo_idx.saturating_sub(1);
                st.session_idx = 0;
                Action::None
            }
            KeyCode::Char('i') => {
                st.composing = true;
                Action::None
            }
            KeyCode::Char('t') => {
                st.target = (st.target + 1) % 4;
                Action::None
            }
            KeyCode::Char('h') if handoff_armed => Action::Handoff,
            KeyCode::Char('h') => {
                st.handoff_armed = true;
                st.status_line = "Hand this session off to the other provider? Press h again to confirm; any other key cancels.".into();
                Action::None
            }
            KeyCode::Char('r') if !demo => {
                st.status_line = "Refreshing sessions + live agy quota…".into();
                Action::Refresh
            }
            _ => Action::None,
        }
    }
}

pub fn run_tui(engine: HearthEngine, demo: bool) -> Result<(), String> {
    // Start from what serve last stored (about 15 ms, no transcript read); walk only on a first run.
    let stored = if demo { None } else { engine.stored_snapshot() };
    let first_run = !demo && stored.is_none();
    let snap = match stored {
        Some(s) => s,
        None if demo => HearthEngine::demo_snapshot(Vec::new()),
        None => engine.snapshot(false),
    };
    let mut st = TuiState::new(snap);
    let (tx, rx) = mpsc::channel();
    if first_run {
        spawn_refresh(&engine, &tx, true);
    }
    // Serve's shared scan feeds new snapshots; the TUI rescans by itself only if serve cannot.
    let following = if demo {
        Arc::new(AtomicBool::new(false))
    } else {
        let feed = tx.clone();
        follow_serve(engine.clone(), move |s| feed.send(BgMsg::Snap(s)).is_ok())
    };

    enable_raw_mode().map_err(|e| e.to_string())?;
    stdout()
        .execute(EnterAlternateScreen)
        .map_err(|e| e.to_string())?;
    // Unsupported on Windows consoles (input.rs handles their pastes); elsewhere a paste arrives as one event.
    let _ = stdout().execute(EnableBracketedPaste);
    let backend = ratatui::backend::CrosstermBackend::new(stdout());
    let mut terminal = Terminal::new(backend).map_err(|e| e.to_string())?;

    let mut rescan = Rescan::new(Instant::now());
    if first_run {
        rescan.started(Instant::now());
    }
    let mut dirty = true;
    let mut exit_err: Option<String> = None;

    'ui: loop {
        while let Ok(msg) = rx.try_recv() {
            if let BgMsg::Snap(s) = &msg {
                rescan.arrived(fingerprint(s));
            }
            dirty = true;
            if apply_bg_msg(&mut st, msg) && !demo {
                if following.load(Ordering::SeqCst) {
                    spawn_reload(&engine, &tx);
                } else {
                    rescan.started(Instant::now());
                    spawn_refresh(&engine, &tx, false);
                }
            }
        }

        if !demo && !following.load(Ordering::SeqCst) && rescan.due(Instant::now()) {
            rescan.started(Instant::now());
            spawn_refresh(&engine, &tx, false);
        }

        // Idle means no drawing: the screen is redrawn only after a key, a resize or a background result.
        if dirty {
            if let Err(e) = terminal.draw(|f| view::draw(f, &st)) {
                exit_err = Some(e.to_string());
                break;
            }
            dirty = false;
        }

        for input in read_input(Duration::from_millis(120)) {
            dirty = true;
            let (code, modifiers) = match input {
                Input::Key(code, modifiers) => (code, modifiers),
                Input::Paste(text) => {
                    paste(&mut st, &text);
                    continue;
                }
                Input::Other => continue,
            };
            rescan.hurry();
            match handle_key(&mut st, code, modifiers, demo) {
                Action::Quit => break 'ui,
                Action::Send => dispatch_send(&engine, &mut st, &tx, demo),
                Action::Handoff => dispatch_handoff(&engine, &mut st, &tx),
                Action::Refresh => {
                    rescan.started(Instant::now());
                    spawn_refresh(&engine, &tx, true)
                }
                Action::None => {}
            }
        }
    }

    let _ = stdout().execute(DisableBracketedPaste);
    let _ = disable_raw_mode();
    let _ = stdout().execute(LeaveAlternateScreen);
    if let Some(e) = exit_err {
        Err(e)
    } else {
        Ok(())
    }
}

/// Rescans while something is happening, every 4 s; each unchanged one doubles the wait, up to 30 s, so an idle TUI
/// scans the session folders a handful of times a minute instead of fifteen. A key press or any change speeds it up.
const RESCAN_FASTEST: Duration = Duration::from_secs(4);
const RESCAN_SLOWEST: Duration = Duration::from_secs(30);

struct Rescan {
    every: Duration,
    last: Instant,
    in_flight: bool,
    seen: Option<u64>,
}

impl Rescan {
    fn new(now: Instant) -> Self {
        Rescan { every: RESCAN_FASTEST, last: now, in_flight: false, seen: None }
    }

    /// One scan at a time: a slow cold scan never overlaps the next.
    fn due(&self, now: Instant) -> bool {
        !self.in_flight && now.duration_since(self.last) >= self.every
    }

    fn started(&mut self, now: Instant) {
        self.in_flight = true;
        self.last = now;
    }

    fn arrived(&mut self, fingerprint: u64) {
        self.in_flight = false;
        if self.seen == Some(fingerprint) {
            self.every = (self.every * 2).min(RESCAN_SLOWEST);
        } else {
            self.every = RESCAN_FASTEST;
            self.seen = Some(fingerprint);
        }
    }

    fn hurry(&mut self) {
        self.every = RESCAN_FASTEST;
    }
}

/// What a scan found, without its own timing: two scans of an unchanged machine give the same number.
fn fingerprint(s: &Snapshot) -> u64 {
    use std::hash::{Hash, Hasher};
    let found = (&s.sessions, &s.repos, &s.gallery, &s.claims, &s.build_lock, &s.google_quota);
    let mut h = std::collections::hash_map::DefaultHasher::new();
    serde_json::to_string(&found).unwrap_or_default().hash(&mut h);
    h.finish()
}

fn spawn_refresh(engine: &HearthEngine, tx: &Sender<BgMsg>, quota: bool) {
    let eng = engine.clone();
    let tx = tx.clone();
    thread::spawn(move || {
        let _ = tx.send(BgMsg::Snap(eng.snapshot(quota)));
    });
}

/// Reads serve's stored snapshot again (no transcript touched), after an action changed hearth.db.
fn spawn_reload(engine: &HearthEngine, tx: &Sender<BgMsg>) {
    let eng = engine.clone();
    let tx = tx.clone();
    thread::spawn(move || {
        if let Some(s) = eng.stored_snapshot() {
            let _ = tx.send(BgMsg::Snap(s));
        }
    });
}

/// Pasted text goes into the composer when it is open, and is otherwise dropped: never read as commands.
fn paste(st: &mut TuiState, text: &str) {
    if st.composing {
        st.composer.push_str(text);
    }
}

fn build_send_request(st: &mut TuiState) -> Option<SendRequest> {
    let text = st.composer.trim().to_string();
    if text.is_empty() || st.busy {
        return None;
    }
    st.composer.clear();
    st.composing = false;
    st.busy = true;

    let sel = st.selected_session().cloned();
    let def_repo = sel
        .as_ref()
        .map(|s| s.repo_name.clone())
        .unwrap_or_else(|| "general".into());
    let def_cwd = sel
        .as_ref()
        .and_then(|s| s.repo_root.clone().or_else(|| s.cwd.clone()));

    let (provider, resume, model, repo_name, cwd) = match st.target {
        1 => (Provider::Anthropic, None, None, def_repo, def_cwd),
        2 => (
            Provider::Google,
            None,
            Some("Gemini 4 Neon (High)".into()),
            def_repo,
            def_cwd,
        ),
        3 => (Provider::Google, None, None, def_repo, def_cwd),
        _ => match sel {
            Some(s) => (
                s.provider,
                Some(s.id),
                None,
                s.repo_name,
                s.repo_root.or(s.cwd),
            ),
            None => (Provider::Google, None, None, def_repo, def_cwd),
        },
    };
    let prompt = if st.target == 3 {
        format!("Use your image-generator (Nano Banana) subagent:\n{text}")
    } else {
        text
    };
    st.status_line = format!("Sending to {} ({repo_name})…", provider.display_name());
    Some(SendRequest {
        provider,
        repo_name,
        cwd,
        resume_session_id: resume,
        model,
        prompt,
        handoff_from: None,
    })
}

fn spawn_send_request(engine: &HearthEngine, tx: &Sender<BgMsg>, req: SendRequest) {
    let eng = engine.clone();
    let tx = tx.clone();
    thread::spawn(move || {
        let res = eng
            .send(&req)
            .map(|o| {
                format!(
                    "{} done in {:.1}s ({} tok)",
                    o.provider.display_name(),
                    o.duration_ms as f64 / 1000.0,
                    fmt_tokens(o.tokens.effective_total())
                )
            })
            .map_err(|e| e.to_string());
        let _ = tx.send(BgMsg::Done(res));
    });
}

fn build_new_session_request(
    engine: &HearthEngine,
    st: &mut TuiState,
    provider: Provider,
    prompt: String,
) -> Option<SendRequest> {
    if st.busy {
        st.status_line = "Busy — wait for current turn to finish".into();
        return None;
    }
    let repo_name = st.active_repo_name();
    let cwd = st
        .selected_session()
        .filter(|s| s.repo_name == repo_name)
        .and_then(|s| s.repo_root.clone().or_else(|| s.cwd.clone()))
        .or_else(|| {
            engine
                .paths
                .raw
                .code_roots
                .iter()
                .map(|r| r.join(&repo_name))
                .find(|p| p.is_dir())
        });
    st.busy = true;
    st.status_line = format!("New {} session ({repo_name})…", provider.display_name());
    Some(SendRequest {
        provider,
        repo_name,
        cwd,
        resume_session_id: None,
        model: None,
        prompt,
        handoff_from: None,
    })
}

fn dispatch_send(engine: &HearthEngine, st: &mut TuiState, tx: &Sender<BgMsg>, demo: bool) {
    let raw = st.composer.trim().to_string();
    if raw.starts_with('/') {
        match parse_composer_slash(&raw) {
            Some(SlashCmd::Handoff { instruction }) => {
                st.composer = instruction.unwrap_or_default();
                dispatch_handoff(engine, st, tx);
            }
            Some(SlashCmd::New { provider, prompt }) => {
                st.composer.clear();
                st.composing = false;
                if let Some(req) = build_new_session_request(engine, st, provider, prompt) {
                    spawn_send_request(engine, tx, req);
                }
            }
            Some(SlashCmd::Claim { area, purpose }) => {
                st.composer.clear();
                st.composing = false;
                let repo = st.active_repo_name();
                let provider = st.target_provider();
                match engine.claim_area(&repo, &area, provider, None, None, &purpose) {
                    Ok(c) => {
                        st.status_line = format!(
                            "Claimed {}:{} for {} ({})",
                            c.repo,
                            c.area,
                            c.provider.short_tag(),
                            c.purpose
                        );
                        if demo {
                            st.snap.claims.push(c);
                        } else {
                            spawn_refresh(engine, tx, false);
                        }
                    }
                    Err(e) => {
                        st.status_line = format!("Claim refused: {e}");
                    }
                }
            }
            Some(SlashCmd::Unlock) => {
                st.composer.clear();
                st.composing = false;
                match engine.release_lock() {
                    Ok(true) => {
                        st.snap.build_lock = None;
                        st.status_line = "Released Anvil build lock.".into();
                        if !demo {
                            spawn_refresh(engine, tx, false);
                        }
                    }
                    Ok(false) => {
                        st.status_line = "Anvil build lock was already free.".into();
                    }
                    Err(e) => {
                        st.status_line = format!("Unlock error: {e}");
                    }
                }
            }
            Some(SlashCmd::Usage) => {
                st.composer.clear();
                st.composing = false;
                if demo {
                    st.status_line = "Demo mode: showing sample Google Mana quota.".into();
                } else {
                    st.status_line = "Refreshing live Google quota…".into();
                    spawn_refresh(engine, tx, true);
                }
            }
            Some(SlashCmd::Help) => {
                st.composer.clear();
                st.composing = false;
                st.show_help = !st.show_help;
                st.status_line = "Help & Command Palette — [Esc] or [?] to close".into();
            }
            None => {
                st.status_line = "Unknown slash cmd. Try /handoff, /new <google|claude> <prompt>, /claim <area> <purpose>, /unlock, /usage, /help".into();
            }
        }
        return;
    }

    let Some(req) = build_send_request(st) else {
        return;
    };
    spawn_send_request(engine, tx, req);
}

fn build_handoff_request(st: &mut TuiState) -> Option<HandoffRequest> {
    let source = st.selected_session().cloned()?;
    if st.busy {
        return None;
    }
    let target_provider = source.provider.other();
    let instruction = if st.composer.trim().is_empty() {
        "Review the previous output and artifacts above, verify edge cases, and take the next step."
            .to_string()
    } else {
        st.composer.trim().to_string()
    };
    st.composer.clear();
    st.composing = false;
    st.busy = true;
    st.status_line = format!(
        "Relaying {} -> {}…",
        source.provider.short_tag(),
        target_provider.display_name()
    );
    Some(HandoffRequest {
        source,
        target_provider,
        target_session_id: None,
        target_model: None,
        instruction,
        attach_artifacts: true,
    })
}

fn dispatch_handoff(engine: &HearthEngine, st: &mut TuiState, tx: &Sender<BgMsg>) {
    let Some(req) = build_handoff_request(st) else {
        return;
    };
    let eng = engine.clone();
    let tx = tx.clone();
    thread::spawn(move || {
        let res = eng
            .handoff(&req)
            .map(|o| {
                format!(
                    "Handoff -> {} done in {:.1}s ({} tok)",
                    o.provider.display_name(),
                    o.duration_ms as f64 / 1000.0,
                    fmt_tokens(o.tokens.effective_total())
                )
            })
            .map_err(|e| e.to_string());
        let _ = tx.send(BgMsg::Done(res));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use hearth_core::{build_handoff_prompt, QuotaInfo, SessionRecord, SnapshotStats};

    fn empty_state() -> TuiState {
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
    fn build_send_request_covers_all_targets_and_guards() {
        let mut st = TuiState::new(HearthEngine::demo_snapshot(Vec::new()));

        // Whitespace-only prompt is ignored
        st.composer = "   ".into();
        assert!(build_send_request(&mut st).is_none());
        assert!(!st.busy);

        // Target 0 (Reply Selected): resumes first demo session (Anthropic)
        st.composer = "Check LOD1 normals".into();
        st.composing = true;
        let req0 = build_send_request(&mut st).expect("reply send req");
        assert_eq!(req0.provider, Provider::Anthropic);
        assert_eq!(
            req0.resume_session_id.as_deref(),
            Some("e9d04e41-parrots-claude")
        );
        assert_eq!(req0.repo_name, "parrots");
        assert_eq!(req0.prompt, "Check LOD1 normals");
        assert!(st.composer.is_empty());
        assert!(!st.composing);
        assert!(st.busy);

        // While busy, further sends are blocked
        st.composer = "Second prompt".into();
        assert!(build_send_request(&mut st).is_none());
        st.busy = false;

        // Target 1 (Anthropic · Claude): new Claude session
        st.target = 1;
        st.composer = "Audit shader".into();
        let req1 = build_send_request(&mut st).expect("claude send req");
        assert_eq!(req1.provider, Provider::Anthropic);
        assert!(req1.resume_session_id.is_none());
        assert!(req1.model.is_none());
        st.busy = false;

        // Target 2 (Google · Neon): pins Gemini 4 Neon (High)
        st.target = 2;
        st.composer = "Draft plan".into();
        let req2 = build_send_request(&mut st).expect("neon send req");
        assert_eq!(req2.provider, Provider::Google);
        assert_eq!(req2.model.as_deref(), Some("Gemini 4 Neon (High)"));
        st.busy = false;

        // Target 3 (Google · Nano Banana): wraps prompt for image-generator subagent
        st.target = 3;
        st.composer = "Valencian tile texture".into();
        let req3 = build_send_request(&mut st).expect("nano banana send req");
        assert_eq!(req3.provider, Provider::Google);
        assert!(req3
            .prompt
            .starts_with("Use your image-generator (Nano Banana) subagent:\n"));
        assert!(req3.prompt.ends_with("Valencian tile texture"));

        // Empty snapshot fallback uses Google + "general"
        let mut empty = empty_state();
        empty.composer = "Start fresh".into();
        let req_empty = build_send_request(&mut empty).expect("empty send req");
        assert_eq!(req_empty.provider, Provider::Google);
        assert_eq!(req_empty.repo_name, "general");
        assert!(req_empty.resume_session_id.is_none());
    }

    #[test]
    fn build_handoff_request_targets_other_provider_and_instructions() {
        // Empty snapshot -> None
        let mut empty = empty_state();
        assert!(build_handoff_request(&mut empty).is_none());

        let mut st = TuiState::new(HearthEngine::demo_snapshot(Vec::new()));
        // Index 0 is Anthropic -> handoff targets Google with default instruction
        let h1 = build_handoff_request(&mut st).expect("handoff from anthropic");
        assert_eq!(h1.source.provider, Provider::Anthropic);
        assert_eq!(h1.target_provider, Provider::Google);
        assert!(h1.attach_artifacts);
        assert!(h1.instruction.contains("Review the previous output"));
        assert!(st.busy);
        assert!(st.status_line.contains("Relaying CLAUDE -> Google"));

        // Blocked while busy
        assert!(build_handoff_request(&mut st).is_none());
        st.busy = false;

        // Index 1 is Google -> handoff targets Anthropic with custom composer instruction
        st.session_idx = 1;
        st.composing = true;
        st.composer = "  Wire panot texture into shader  ".into();
        let h2 = build_handoff_request(&mut st).expect("handoff from google");
        assert_eq!(h2.source.provider, Provider::Google);
        assert_eq!(h2.target_provider, Provider::Anthropic);
        assert_eq!(h2.instruction, "Wire panot texture into shader");
        assert!(st.composer.is_empty());
        assert!(!st.composing);
        assert!(st.status_line.contains("Relaying AGY -> Anthropic"));

        // Verify handoff prompt built from source session carries provider + instruction
        let rec = SessionRecord {
            id: h2.source.id.clone(),
            provider: h2.source.provider,
            model: h2.source.model.clone(),
            title: h2.source.title.clone(),
            repo: h2.source.repo_name.clone(),
            cwd: h2.source.cwd.clone(),
            branch: h2.source.branch.clone(),
            status: h2.source.status.clone(),
            last_role: h2.source.last_role.clone(),
            last_message: h2.source.last_message.clone(),
            recent_messages: Vec::new(),
            started_at: Some(h2.source.updated_at),
            updated_at: Some(h2.source.updated_at),
            last_turn_secs: h2.source.last_turn_secs,
            active_secs: h2.source.active_secs,
            turn_count: h2.source.turn_count,
            tokens: h2.source.tokens,
            images: h2.source.artifacts.iter().map(|a| a.path.clone()).collect(),
            source_path: None,
            is_subagent: false,
            pending_questions: Vec::new(),
            archived: false,
            pinned: false,
            notes: String::new(),
            parent_session_id: None,
        };
        let rendered_prompt = build_handoff_prompt(&rec, &h2.instruction);
        assert!(rendered_prompt.contains("Google (Antigravity)"));
        assert!(rendered_prompt.contains("Wire panot texture into shader"));
        assert!(rendered_prompt.contains("panot pavement"));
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
    fn parse_composer_slash_handles_all_commands_and_normal_text() {
        assert_eq!(
            parse_composer_slash("/handoff"),
            Some(SlashCmd::Handoff { instruction: None })
        );
        assert_eq!(
            parse_composer_slash("  /handoff   verify shader edge cases  "),
            Some(SlashCmd::Handoff {
                instruction: Some("verify shader edge cases".into()),
            })
        );
        assert_eq!(
            parse_composer_slash("/new google Generate Moncada cypress"),
            Some(SlashCmd::New {
                provider: Provider::Google,
                prompt: "Generate Moncada cypress".into(),
            })
        );
        assert_eq!(
            parse_composer_slash("/new claude Audit reranker p95"),
            Some(SlashCmd::New {
                provider: Provider::Anthropic,
                prompt: "Audit reranker p95".into(),
            })
        );
        assert_eq!(
            parse_composer_slash("/new agy Quick check"),
            Some(SlashCmd::New {
                provider: Provider::Google,
                prompt: "Quick check".into(),
            })
        );
        assert_eq!(
            parse_composer_slash("/claim crates/world wind sway shader"),
            Some(SlashCmd::Claim {
                area: "crates/world".into(),
                purpose: "wind sway shader".into(),
            })
        );
        assert_eq!(
            parse_composer_slash("/claim crates/world"),
            Some(SlashCmd::Claim {
                area: "crates/world".into(),
                purpose: "active work".into(),
            })
        );
        assert_eq!(parse_composer_slash("/unlock"), Some(SlashCmd::Unlock));
        assert_eq!(parse_composer_slash("/usage"), Some(SlashCmd::Usage));
        assert_eq!(parse_composer_slash("/help"), Some(SlashCmd::Help));

        // Normal text & invalid / incomplete slash commands return None
        assert_eq!(parse_composer_slash("Check LOD1 normals"), None);
        assert_eq!(parse_composer_slash("   "), None);
        assert_eq!(parse_composer_slash("/new google"), None);
        assert_eq!(parse_composer_slash("/new unknown hello"), None);
        assert_eq!(parse_composer_slash("/claim"), None);
        assert_eq!(parse_composer_slash("/doesnotexist"), None);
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
    fn slash_commands_execute_claim_unlock_help_usage_and_new() {
        use hearth_core::{EnginePaths, HearthPaths};
        use tempfile::TempDir;

        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        let engine = HearthEngine {
            paths: EnginePaths {
                raw: HearthPaths {
                    agy_brain_dir: root.join("agy"),
                    claude_projects_dir: root.join("claude"),
                    hearth_state_dir: root.join("state"),
                    code_roots: vec![root.join("code")],
                },
                agy_bin: None,
                claude_bin: None,
            },
        };
        let mut st = TuiState::new(HearthEngine::demo_snapshot(Vec::new()));
        let (tx, _rx) = mpsc::channel();

        // /help opens overlay without setting busy
        st.composing = true;
        st.composer = "/help".into();
        dispatch_send(&engine, &mut st, &tx, true);
        assert!(st.show_help);
        assert!(!st.composing);
        assert!(st.composer.is_empty());
        assert!(!st.busy);
        st.show_help = false;

        // /claim persists claim via engine and updates status
        st.composing = true;
        st.target = 1; // Anthropic
        st.composer = "/claim crates/world foliage shader".into();
        dispatch_send(&engine, &mut st, &tx, true);
        assert!(st.status_line.contains("Claimed parrots:crates/world"));
        assert!(st.status_line.contains("CLAUDE"));
        assert_eq!(engine.ledger().list_claims().len(), 1);

        // /unlock releases held build lock
        engine
            .acquire_lock("parrots", Provider::Anthropic, "cargo test")
            .unwrap();
        st.composing = true;
        st.composer = "/unlock".into();
        dispatch_send(&engine, &mut st, &tx, true);
        assert!(st.status_line.contains("Released Anvil build lock"));
        assert!(engine.current_lock().is_none());

        // /usage in demo mode updates status cleanly
        st.composing = true;
        st.composer = "/usage".into();
        dispatch_send(&engine, &mut st, &tx, true);
        assert!(st.status_line.contains("Demo mode"));

        // /new builds fresh session request for target provider in active repo
        let req = build_new_session_request(
            &engine,
            &mut st,
            Provider::Google,
            "Generate cypress".into(),
        )
        .expect("new session request");
        assert_eq!(req.provider, Provider::Google);
        assert!(req.resume_session_id.is_none());
        assert_eq!(req.repo_name, "parrots");
        assert_eq!(req.prompt, "Generate cypress");
        st.busy = false;

        // Unknown slash command refuses safely without dispatching
        st.composer = "/bogus".into();
        dispatch_send(&engine, &mut st, &tx, true);
        assert!(!st.busy);
        assert!(st.status_line.contains("Unknown slash cmd"));
    }

    #[test]
    fn search_typing_backspace_esc_arrows_and_slash_handoff_instruction() {
        let mut st = TuiState::new(HearthEngine::demo_snapshot(Vec::new()));

        // Enter search mode, type "parrots", navigate with Down/Up, backspace, and Esc-clear
        handle_key(&mut st, KeyCode::Char('/'), KeyModifiers::NONE, false);
        for ch in "parrots".chars() {
            handle_key(&mut st, KeyCode::Char(ch), KeyModifiers::NONE, false);
        }
        assert_eq!(st.visible_sessions().len(), 2);
        handle_key(&mut st, KeyCode::Down, KeyModifiers::NONE, false);
        assert_eq!(st.session_idx, 1);
        handle_key(&mut st, KeyCode::Up, KeyModifiers::NONE, false);
        assert_eq!(st.session_idx, 0);
        handle_key(&mut st, KeyCode::Backspace, KeyModifiers::NONE, false);
        assert_eq!(st.search_query, "parrot");
        handle_key(&mut st, KeyCode::Esc, KeyModifiers::NONE, false);
        assert!(!st.search_active);
        assert!(st.search_query.is_empty());
        assert_eq!(st.visible_sessions().len(), 4);

        // Verify /handoff instruction parses and feeds cleanly into build_handoff_request
        let cmd = parse_composer_slash("/handoff Check foliage LODs").unwrap();
        match cmd {
            SlashCmd::Handoff { instruction } => {
                st.composer = instruction.unwrap_or_default();
                let req = build_handoff_request(&mut st).expect("handoff req");
                assert_eq!(req.instruction, "Check foliage LODs");
                assert_eq!(req.target_provider, Provider::Google);
            }
            other => panic!("unexpected slash cmd: {other:?}"),
        }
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
}
