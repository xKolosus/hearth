//! Hearth's one window, as other processes see it. The desktop marks its window with a property (its title says what
//! is open, so it cannot be found by that); the tray and a second `hearth-desktop.exe` find it by the mark, bring it
//! forward, hand it a request (`desktop_request`) or ask it to close. The mark's value is one more than the number of
//! agent runs that would end with that window, so the tray can ask before a quit cuts one off.

use crate::desktop_request::{self, DesktopRequest, TIMER_ID};
use chrono::Utc;
use std::ffi::{c_void, OsStr};
use std::fs::{File, OpenOptions, TryLockError};
use std::path::Path;
use std::time::{Duration, Instant};

const MARK: &str = "HearthDesktop";
/// `WM_CLOSE`'s wParam for "close now": without it a window with an agent answering hides until the answer is in.
pub const CLOSE_NOW: usize = 0x4845;
/// "Close now if every agent goes on without this window": an update asks this. Otherwise it is an ordinary close.
pub const CLOSE_IF_KEPT: usize = 0x4846;
const LOCK_NAME: &str = "desktop.lock";
/// How long a second start waits for the first one's window before opening its own after all.
const HAND_OVER_WAIT: Duration = Duration::from_secs(5);
const LOOK_AGAIN: Duration = Duration::from_millis(25);

/// The window property's name. A Hearth on another state folder (a test, a demo) is another Hearth.
fn mark_name(state_dir: Option<&OsStr>) -> String {
    match state_dir.filter(|d| !d.is_empty()) {
        None => MARK.to_string(),
        Some(dir) => {
            let text = dir.to_string_lossy().to_lowercase().replace('/', "\\");
            let hash = text.trim_end_matches('\\').bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
                (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
            });
            format!("{MARK}-{hash:016x}")
        }
    }
}

fn mark() -> String {
    mark_name(std::env::var_os("HEARTH_STATE_DIR").as_deref())
}

/// Hearth's running window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DesktopWindow {
    hwnd: *mut c_void,
    /// Agent runs that end if this window closes.
    pub runs: usize,
}

impl DesktopWindow {
    /// The front one, if Hearth's window is open.
    pub fn find() -> Option<DesktopWindow> {
        sys::find_with(&mark()).map(|(hwnd, value)| DesktopWindow { hwnd, runs: value.saturating_sub(1) })
    }

    /// Has the window carry out `request`, if one is given, and brings it forward.
    pub fn show(&self, state_dir: &Path, request: Option<&DesktopRequest>) -> Result<(), String> {
        if let Some(req) = request {
            desktop_request::write(state_dir, req, Utc::now())?;
            if !sys::post_timer(self.hwnd, TIMER_ID) {
                return Err("could not reach Hearth's window".into());
            }
        }
        sys::focus(self.hwnd);
        Ok(())
    }
}

/// Marks this process's own window as Hearth's, with the runs it holds.
pub fn set_mark(hwnd: *mut c_void, runs: usize) {
    sys::set_prop(hwnd, &mark(), runs + 1);
}

/// Has Hearth's window close now, with any run in it; true once none is left within `within`.
pub fn close_all(within: Duration) -> bool {
    let until = Instant::now() + within;
    let mut asked: Vec<*mut c_void> = Vec::new();
    while let Some(w) = DesktopWindow::find() {
        if !asked.contains(&w.hwnd) {
            sys::post_close(w.hwnd);
            asked.push(w.hwnd);
        }
        if Instant::now() >= until {
            return false;
        }
        std::thread::sleep(LOOK_AGAIN);
    }
    true
}

/// What a starting desktop does.
#[derive(Debug)]
pub enum Start {
    /// Open the window. The lock is held while the file is; `None` if it could not be taken (then open anyway: a
    /// second window is better than none).
    Open(Option<File>),
    /// Another Hearth is open and shows `request` now.
    HandedOver,
}

/// One window per state folder: a start while Hearth is open, or still opening, hands over to it.
pub fn start(state_dir: &Path, request: Option<&DesktopRequest>) -> Start {
    start_with(state_dir, HAND_OVER_WAIT, || DesktopWindow::find().is_some_and(|w| w.show(state_dir, request).is_ok()))
}

fn start_with(state_dir: &Path, wait: Duration, mut hand_over: impl FnMut() -> bool) -> Start {
    let until = Instant::now() + wait;
    loop {
        if hand_over() {
            return Start::HandedOver;
        }
        match claim(state_dir) {
            Ok(Some(lock)) => return Start::Open(Some(lock)),
            Ok(None) if Instant::now() < until => std::thread::sleep(LOOK_AGAIN),
            Ok(None) | Err(_) => return Start::Open(None),
        }
    }
}

/// Whether a window of this state folder is open, shown or hidden.
pub fn is_open(state_dir: &Path) -> bool {
    matches!(claim(state_dir), Ok(None))
}

/// The lock on `desktop.lock`, or `None` while another desktop holds it. Windows drops it with the process.
fn claim(state_dir: &Path) -> std::io::Result<Option<File>> {
    let file = OpenOptions::new().create(true).write(true).truncate(false).open(state_dir.join(LOCK_NAME))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

#[cfg(windows)]
mod sys {
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};

    const WM_CLOSE: u32 = 0x0010;
    const WM_TIMER: u32 = 0x0113;
    const SW_SHOW: i32 = 5;
    const SW_RESTORE: i32 = 9;

    #[link(name = "user32")]
    extern "system" {
        fn FindWindowExW(parent: *mut c_void, after: *mut c_void, class: *const u16, title: *const u16) -> *mut c_void;
        fn GetPropW(hwnd: *mut c_void, name: *const u16) -> *mut c_void;
        fn SetPropW(hwnd: *mut c_void, name: *const u16, data: *mut c_void) -> i32;
        fn IsWindowVisible(hwnd: *mut c_void) -> i32;
        fn IsIconic(hwnd: *mut c_void) -> i32;
        fn ShowWindow(hwnd: *mut c_void, cmd: i32) -> i32;
        fn SetForegroundWindow(hwnd: *mut c_void) -> i32;
        fn PostMessageW(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> i32;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// The front top-level window with property `name`, and its value.
    pub fn find_with(name: &str) -> Option<(*mut c_void, usize)> {
        let name = wide(name);
        let mut hwnd = null_mut();
        loop {
            // SAFETY: a NUL-terminated name; a handle that went stale ends the walk.
            hwnd = unsafe { FindWindowExW(null_mut(), hwnd, null(), null()) };
            if hwnd.is_null() {
                return None;
            }
            let value = unsafe { GetPropW(hwnd, name.as_ptr()) } as usize;
            if value != 0 {
                return Some((hwnd, value));
            }
        }
    }

    pub fn set_prop(hwnd: *mut c_void, name: &str, value: usize) {
        let name = wide(name);
        // SAFETY: the caller's own window and a NUL-terminated name; the value is a plain number.
        unsafe { SetPropW(hwnd, name.as_ptr(), value as *mut c_void) };
    }

    /// Brings `hwnd` forward, shown if hidden and restored if minimized. The click or start that led here gives the right to.
    pub fn focus(hwnd: *mut c_void) {
        // SAFETY: a stale handle makes these calls fail quietly.
        unsafe {
            if IsWindowVisible(hwnd) == 0 {
                ShowWindow(hwnd, SW_SHOW);
            }
            if IsIconic(hwnd) != 0 {
                ShowWindow(hwnd, SW_RESTORE);
            }
            SetForegroundWindow(hwnd);
        }
    }

    /// Posts a `WM_TIMER` with no callback, so the window handles it as one of its own timers.
    pub fn post_timer(hwnd: *mut c_void, id: usize) -> bool {
        // SAFETY: posting a plain message; a stale handle only fails.
        unsafe { PostMessageW(hwnd, WM_TIMER, id, 0) != 0 }
    }

    pub fn post_close(hwnd: *mut c_void) {
        // SAFETY: as above.
        unsafe { PostMessageW(hwnd, WM_CLOSE, super::CLOSE_NOW, 0) };
    }
}

#[cfg(not(windows))]
mod sys {
    use std::ffi::c_void;

    pub fn find_with(_name: &str) -> Option<(*mut c_void, usize)> {
        None
    }
    pub fn set_prop(_hwnd: *mut c_void, _name: &str, _value: usize) {}
    pub fn focus(_hwnd: *mut c_void) {}
    pub fn post_timer(_hwnd: *mut c_void, _id: usize) -> bool {
        false
    }
    pub fn post_close(_hwnd: *mut c_void) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_state_folder_is_another_hearth() {
        assert_eq!(mark_name(None), "HearthDesktop");
        assert_eq!(mark_name(Some(OsStr::new(""))), "HearthDesktop");
        let a = mark_name(Some(OsStr::new(r"C:\Temp\a")));
        assert_ne!(a, "HearthDesktop");
        assert_eq!(a, mark_name(Some(OsStr::new("c:/temp/a/"))), "the same folder, written another way");
        assert_ne!(a, mark_name(Some(OsStr::new(r"C:\Temp\b"))));
    }

    #[test]
    fn a_second_start_waits_for_the_first_ones_window_and_hands_over() {
        let dir = tempfile::tempdir().unwrap();
        let first = start_with(dir.path(), Duration::ZERO, || false);
        assert!(matches!(first, Start::Open(Some(_))));
        // The first is still opening: its window shows on the third look.
        let mut looks = 0;
        let second = start_with(dir.path(), Duration::from_secs(5), || {
            looks += 1;
            looks == 3
        });
        assert!(matches!(second, Start::HandedOver));
        assert_eq!(looks, 3);
    }

    #[test]
    fn a_first_one_that_never_shows_does_not_keep_hearth_from_opening() {
        let dir = tempfile::tempdir().unwrap();
        let first = start_with(dir.path(), Duration::ZERO, || false);
        assert!(matches!(start_with(dir.path(), Duration::from_millis(60), || false), Start::Open(None)));
        drop(first);
        assert!(matches!(start_with(dir.path(), Duration::ZERO, || false), Start::Open(Some(_))), "free once it ends");
    }
}
