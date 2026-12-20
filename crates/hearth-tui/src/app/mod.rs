mod keys;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_dispatch;

use crate::follow::follow_serve;
use crate::input::{read_input, Input};
use crate::state::TuiState;
use crate::view;
use crossterm::event::{DisableBracketedPaste, EnableBracketedPaste};
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use crossterm::ExecutableCommand;
use hearth_core::{fmt_tokens, HandoffRequest, HearthEngine, SendRequest, Snapshot};
use keys::{dispatch_handoff, dispatch_send, handle_key, paste, Action};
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

fn spawn_send_request(engine: &HearthEngine, tx: &Sender<BgMsg>, req: SendRequest) {
    let eng = engine.clone();
    let tx = tx.clone();
    thread::spawn(move || {
        let res = eng.send(&req).map_err(|e| e.to_string()).and_then(|o| match o.error {
            Some(e) => Err(format!("{} failed: {e}", o.provider.display_name())),
            None => Ok(format!(
                "{} done in {:.1}s ({} tok)",
                o.provider.display_name(),
                o.duration_ms as f64 / 1000.0,
                fmt_tokens(o.tokens.effective_total())
            )),
        });
        let _ = tx.send(BgMsg::Done(res));
    });
}

fn spawn_handoff_request(engine: &HearthEngine, tx: &Sender<BgMsg>, req: HandoffRequest) {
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
