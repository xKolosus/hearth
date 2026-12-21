//! Telling a running desktop app what to open. The tray writes one request to `~/.hearth/desktop-request.json`
//! (atomically: a temp file renamed over it), then posts the desktop window a `WM_TIMER` with [`TIMER_ID`]; the
//! desktop takes the request in its timer and on its first presented frame. No polling on either side.

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The timer id the tray posts to the desktop window. hyperpane hands unknown `WM_TIMER` ids to `App::timer`;
/// it keeps 1 and 2 for itself, and the desktop's own timers are 100 and 101.
pub const TIMER_ID: usize = 102;
/// The window property the desktop sets on its window, by which the tray finds it.
pub const WINDOW_MARK: &str = "HearthDesktop";
/// A request older than this is dropped: the click it came from is long forgotten.
const MAX_AGE_SECS: i64 = 10;
const FILE_NAME: &str = "desktop-request.json";

/// What the desktop is asked to show.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DesktopRequest {
    /// This session, in Focus view.
    OpenSession(String),
    /// The composer, for a new session.
    Compose,
}

#[derive(Serialize, Deserialize)]
struct Stored {
    request: DesktopRequest,
    at: DateTime<Utc>,
}

/// The request file in `state_dir` (`~/.hearth`).
pub fn request_path(state_dir: &Path) -> PathBuf {
    state_dir.join(FILE_NAME)
}

/// Replaces any waiting request with `request`, stamped `now`.
pub fn write(state_dir: &Path, request: &DesktopRequest, now: DateTime<Utc>) -> Result<(), String> {
    let text = serde_json::to_string(&Stored { request: request.clone(), at: now }).map_err(|e| e.to_string())?;
    let path = request_path(state_dir);
    let temp = state_dir.join(format!("{FILE_NAME}.{}.tmp", std::process::id()));
    std::fs::write(&temp, text).map_err(|e| format!("write {}: {e}", temp.display()))?;
    std::fs::rename(&temp, &path).map_err(|e| {
        let _ = std::fs::remove_file(&temp);
        format!("rename to {}: {e}", path.display())
    })
}

/// The waiting request, if one is there and fresh; the file is removed either way, so a request is taken once.
pub fn take(state_dir: &Path, now: DateTime<Utc>) -> Option<DesktopRequest> {
    let path = request_path(state_dir);
    let text = std::fs::read_to_string(&path).ok()?;
    let _ = std::fs::remove_file(&path);
    let stored: Stored = serde_json::from_str(&text).ok()?;
    let age = now - stored.at;
    (age <= Duration::seconds(MAX_AGE_SECS) && age >= Duration::seconds(-MAX_AGE_SECS)).then_some(stored.request)
}

/// Drops any waiting request (the tray starts a fresh desktop with arguments instead).
pub fn discard(state_dir: &Path) {
    let _ = std::fs::remove_file(request_path(state_dir));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_round_trips_once() {
        let dir = tempfile::tempdir().unwrap();
        let now = Utc::now();
        write(dir.path(), &DesktopRequest::OpenSession("abc".into()), now).unwrap();
        assert_eq!(take(dir.path(), now + Duration::seconds(1)), Some(DesktopRequest::OpenSession("abc".into())));
        assert!(!request_path(dir.path()).exists(), "taking deletes the file");
        assert_eq!(take(dir.path(), now), None, "taken once");
    }

    #[test]
    fn a_newer_request_replaces_the_waiting_one() {
        let dir = tempfile::tempdir().unwrap();
        let now = Utc::now();
        write(dir.path(), &DesktopRequest::OpenSession("old".into()), now).unwrap();
        write(dir.path(), &DesktopRequest::Compose, now).unwrap();
        assert_eq!(take(dir.path(), now), Some(DesktopRequest::Compose));
        let leftovers = std::fs::read_dir(dir.path()).unwrap().count();
        assert_eq!(leftovers, 0, "no temp file is left behind");
    }

    #[test]
    fn a_stale_or_broken_request_is_dropped_and_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let then = Utc::now();
        write(dir.path(), &DesktopRequest::Compose, then).unwrap();
        assert_eq!(take(dir.path(), then + Duration::seconds(MAX_AGE_SECS + 1)), None);
        assert!(!request_path(dir.path()).exists());
        std::fs::write(request_path(dir.path()), "not json").unwrap();
        assert_eq!(take(dir.path(), then), None);
        assert!(!request_path(dir.path()).exists());
        write(dir.path(), &DesktopRequest::Compose, then).unwrap();
        discard(dir.path());
        assert_eq!(take(dir.path(), then), None);
    }
}
