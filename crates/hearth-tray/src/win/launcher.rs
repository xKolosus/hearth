//! Opening Hearth's desktop app from the tray: a running one is told what to show (a desktop request file and a
//! posted `WM_TIMER`, see `hearth_core::desktop_request`) and brought forward; otherwise `hearth-desktop.exe` beside
//! the tray is started with arguments saying it.

use super::ffi;
use chrono::Utc;
use hearth_core::desktop_request::{self, DesktopRequest, TIMER_ID};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// hearth-desktop's window title (its main.rs, `Options::title`): found by it, a running Hearth is brought forward
/// instead of a second one started. If the title changes there, the tray starts a second window until this follows.
const DESKTOP_TITLE: &str = "Hearth — Dual-Provider Command Deck";
const DESKTOP_EXE: &str = "hearth-desktop.exe";
/// A double click is two clicks, and the desktop takes longer than that to show its window: within this time of a
/// start, a click does not start another.
const START_GUARD: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Opened {
    Focused,
    Started,
    /// Started a moment ago and not showing yet.
    Starting,
}

#[derive(Debug)]
pub struct Launcher {
    /// `~/.hearth`, where the desktop request is written.
    state_dir: PathBuf,
    started_at: Option<Instant>,
}

impl Launcher {
    pub fn new(state_dir: PathBuf) -> Launcher {
        Launcher { state_dir, started_at: None }
    }

    /// Opens Hearth, on `session` when one is given.
    pub fn open_hearth(&mut self, session: Option<&str>) -> Result<Opened, String> {
        match session.filter(|s| !s.is_empty()) {
            Some(sid) => self.open_with(Some(DesktopRequest::OpenSession(sid.to_string())), &["--session", sid]),
            None => self.open_with(None, &[]),
        }
    }

    /// Opens Hearth on its composer for a new session.
    pub fn open_compose(&mut self) -> Result<Opened, String> {
        self.open_with(Some(DesktopRequest::Compose), &["--compose"])
    }

    /// A running window gets `request` and comes forward; one starting takes `request` on its first frame; else a
    /// new one starts with `args`.
    fn open_with(&mut self, request: Option<DesktopRequest>, args: &[&str]) -> Result<Opened, String> {
        if let Some(hwnd) = ffi::find_window_titled(DESKTOP_TITLE) {
            if let Some(req) = &request {
                desktop_request::write(&self.state_dir, req, Utc::now())?;
                if !ffi::post_timer(hwnd, TIMER_ID) {
                    return Err("could not reach Hearth's window".into());
                }
            }
            ffi::focus_window(hwnd);
            return Ok(Opened::Focused);
        }
        if self.started_at.is_some_and(|t| t.elapsed() < START_GUARD) {
            if let Some(req) = &request {
                desktop_request::write(&self.state_dir, req, Utc::now())?;
            }
            return Ok(Opened::Starting);
        }
        // The arguments say what to show; an old request must not override them.
        desktop_request::discard(&self.state_dir);
        let exe = desktop_exe()?;
        let mut cmd = Command::new(&exe);
        cmd.args(args);
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        if let Some(dir) = exe.parent() {
            cmd.current_dir(dir);
        }
        hearth_core::hide_console_window(&mut cmd);
        cmd.spawn().map_err(|e| format!("start {}: {e}", exe.display()))?;
        self.started_at = Some(Instant::now());
        Ok(Opened::Started)
    }
}

fn desktop_exe() -> Result<PathBuf, String> {
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe = me.parent().ok_or("no folder for hearth-tray.exe")?.join(DESKTOP_EXE);
    if exe.is_file() {
        Ok(exe)
    } else {
        Err(format!("{DESKTOP_EXE} is not beside hearth-tray.exe in {}", exe.parent().map_or(String::new(), |d| d.display().to_string())))
    }
}
