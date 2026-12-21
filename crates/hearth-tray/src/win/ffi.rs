//! The few Win32 calls the tray makes itself, declared by hand as hearth-core/src/os does (no bindings crate):
//! the message loop, waking it from the follow thread, DPI and icon size, and bringing a window forward.

use std::ffi::c_void;
use std::ptr::{null, null_mut};

pub type Hwnd = *mut c_void;

/// Win32 `MSG`. Windows fills and reads most fields; Rust reads only `message`.
#[repr(C)]
#[allow(dead_code)]
struct Msg {
    hwnd: Hwnd,
    message: u32,
    wparam: usize,
    lparam: isize,
    time: u32,
    pt_x: i32,
    pt_y: i32,
}

/// The message `wake` posts: it carries nothing, it only makes the loop look at its channels.
const WM_APP: u32 = 0x8000;
const WM_QUIT: u32 = 0x0012;
const WM_TIMER: u32 = 0x0113;
const PM_REMOVE: u32 = 0x0001;
const SM_CXSMICON: i32 = 49;
const SW_RESTORE: i32 = 9;
const MB_OK_ICONERROR: u32 = 0x0000_0010;

#[link(name = "user32")]
extern "system" {
    fn GetMessageW(msg: *mut Msg, hwnd: Hwnd, min: u32, max: u32) -> i32;
    fn PeekMessageW(msg: *mut Msg, hwnd: Hwnd, min: u32, max: u32, remove: u32) -> i32;
    fn TranslateMessage(msg: *const Msg) -> i32;
    fn DispatchMessageW(msg: *const Msg) -> isize;
    fn PostThreadMessageW(thread: u32, msg: u32, wparam: usize, lparam: isize) -> i32;
    fn PostMessageW(hwnd: Hwnd, msg: u32, wparam: usize, lparam: isize) -> i32;
    fn SetProcessDPIAware() -> i32;
    fn GetSystemMetrics(index: i32) -> i32;
    fn FindWindowExW(parent: Hwnd, after: Hwnd, class: *const u16, title: *const u16) -> Hwnd;
    fn GetPropW(hwnd: Hwnd, name: *const u16) -> *mut c_void;
    fn IsIconic(hwnd: Hwnd) -> i32;
    fn ShowWindow(hwnd: Hwnd, cmd: i32) -> i32;
    fn SetForegroundWindow(hwnd: Hwnd) -> i32;
    fn MessageBoxW(hwnd: Hwnd, text: *const u16, caption: *const u16, kind: u32) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentThreadId() -> u32;
    fn GetCurrentProcess() -> *mut c_void;
    fn SetProcessWorkingSetSize(process: *mut c_void, min: usize, max: usize) -> i32;
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn current_thread_id() -> u32 {
    // SAFETY: no arguments, no failure.
    unsafe { GetCurrentThreadId() }
}

/// Asks Windows to page out unused working-set memory after startup or hiding the popup.
pub fn trim_working_set() {
    // SAFETY: `GetCurrentProcess` returns a pseudo-handle; `usize::MAX` for both limits trims the working set.
    unsafe {
        SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

/// Wakes the UI thread's message loop. A wake posted while a menu is open is eaten by the menu's own loop; the
/// UI loop looks at its channels after every message anyway, so the news waits only until the menu closes.
pub fn wake(thread: u32) {
    // SAFETY: posting a plain message to a thread id; a failure only means the thread is gone.
    unsafe {
        PostThreadMessageW(thread, WM_APP, 0, 0);
    }
}

/// Waits for the next message and dispatches it, then everything already queued behind it, so a menu click
/// (posted as the menu closes) is handled before any news changes the menu. False once the loop should end.
pub fn pump() -> bool {
    // SAFETY: `Msg` is plain data (zeroes are valid) and is only passed to the message functions.
    unsafe {
        let mut msg: Msg = std::mem::zeroed();
        if GetMessageW(&mut msg, null_mut(), 0, 0) <= 0 {
            return false;
        }
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
        while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
            if msg.message == WM_QUIT {
                return false;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    true
}

/// System DPI awareness, so the icon is drawn at the size the notification area really uses instead of being
/// stretched from 16 px, and the menu is crisp.
pub fn set_dpi_aware() {
    // SAFETY: no arguments; called before any window exists.
    unsafe {
        SetProcessDPIAware();
    }
}

/// The notification area's icon size in pixels (16 at 100% scale, 24 at 150%...).
pub fn small_icon_size() -> u32 {
    // SAFETY: a metrics query.
    let n = unsafe { GetSystemMetrics(SM_CXSMICON) };
    if n > 0 {
        n as u32
    } else {
        16
    }
}

/// The top-level window that carries the property `mark`, if there is one: the front one of several.
pub fn find_marked_window(mark: &str) -> Option<Hwnd> {
    let mark = wide(mark);
    let mut hwnd = null_mut();
    loop {
        // SAFETY: NUL-terminated names; a handle that went stale ends the walk.
        hwnd = unsafe { FindWindowExW(null_mut(), hwnd, null(), null()) };
        if hwnd.is_null() {
            return None;
        }
        if !unsafe { GetPropW(hwnd, mark.as_ptr()) }.is_null() {
            return Some(hwnd);
        }
    }
}

/// Brings `hwnd` forward, restoring it if minimized.
pub fn focus_window(hwnd: Hwnd) {
    // SAFETY: a stale handle makes these calls fail quietly.
    unsafe {
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        }
        // The tray's menu click gives this process the right to hand the foreground on.
        SetForegroundWindow(hwnd);
    }
}

/// Posts `hwnd` a `WM_TIMER` with timer id `id` and no callback, so its window procedure handles it as one of its
/// own timers. False if it could not be posted.
pub fn post_timer(hwnd: Hwnd, id: usize) -> bool {
    // SAFETY: posting a plain message; a stale handle only fails.
    unsafe { PostMessageW(hwnd, WM_TIMER, id, 0) != 0 }
}

pub fn error_box(caption: &str, text: &str) {
    let (caption, text) = (wide(caption), wide(text));
    // SAFETY: NUL-terminated strings, no owner window.
    unsafe {
        MessageBoxW(null_mut(), text.as_ptr(), caption.as_ptr(), MB_OK_ICONERROR);
    }
}
