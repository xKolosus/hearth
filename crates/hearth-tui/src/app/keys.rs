use super::{spawn_handoff_request, spawn_refresh, spawn_send_request, BgMsg};
use crate::state::{Tab, TuiState};
use crossterm::event::{KeyCode, KeyModifiers};
use hearth_core::{HandoffRequest, HearthEngine, Provider, SendRequest};
use std::sync::mpsc::Sender;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    None,
    Quit,
    Send,
    Handoff,
    Refresh,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum SlashCmd {
    Handoff { instruction: Option<String> },
    New { provider: Provider, prompt: String },
    Claim { area: String, purpose: String },
    Unlock,
    Usage,
    Help,
}

/// Pure parser for TUI composer slash commands (`/handoff`, `/new`, `/claim`, `/unlock`, `/usage`, `/help`).
pub(super) fn parse_composer_slash(input: &str) -> Option<SlashCmd> {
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
            let provider = Provider::parse_cli(prov_raw)?;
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

pub(super) fn handle_key(
    st: &mut TuiState,
    code: KeyCode,
    modifiers: KeyModifiers,
    demo: bool,
) -> Action {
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

/// Pasted text goes into the composer when it is open, and is otherwise dropped: never read as commands.
pub(super) fn paste(st: &mut TuiState, text: &str) {
    if st.composing {
        st.composer.push_str(text);
    }
}

pub(super) fn build_send_request(st: &mut TuiState) -> Option<SendRequest> {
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
        started_by: None,
        // A person's own chat from the TUI, not a delegated job: not boxed.
        boxed: None,
    })
}

pub(super) fn build_new_session_request(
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
        started_by: None,
        // A person's own chat from the TUI, not a delegated job: not boxed.
        boxed: None,
    })
}

pub(super) fn dispatch_send(
    engine: &HearthEngine,
    st: &mut TuiState,
    tx: &Sender<BgMsg>,
    demo: bool,
) {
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
                st.status_line = "Unknown slash cmd. Try /handoff, /new <provider> <prompt>, /claim <area> <purpose>, /unlock, /usage, /help".into();
            }
        }
        return;
    }

    let Some(req) = build_send_request(st) else {
        return;
    };
    spawn_send_request(engine, tx, req);
}

pub(super) fn build_handoff_request(st: &mut TuiState) -> Option<HandoffRequest> {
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
        boxed: None,
    })
}

pub(super) fn dispatch_handoff(engine: &HearthEngine, st: &mut TuiState, tx: &Sender<BgMsg>) {
    let Some(req) = build_handoff_request(st) else {
        return;
    };
    spawn_handoff_request(engine, tx, req);
}
