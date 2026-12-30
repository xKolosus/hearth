//! The few Win32 calls the tray makes itself, declared by hand as hearth-core/src/os does (no bindings crate):
//! the message loop, waking it from the follow thread, DPI, icon size and the taskbar's colour, and bringing a window forward.

use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering};

pub type Hwnd = *mut c_void;

/// Set on `WM_SETTINGCHANGE` so the message loop checks the taskbar's light/dark registry value only when Windows
/// actually changed a setting, instead of on every mouse move over the tray icon.
static THEME_CHANGED: AtomicBool = AtomicBool::new(false);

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
const PM_REMOVE: u32 = 0x0001;
const SM_CXSMICON: i32 = 49;
const MB_OK_ICONERROR: u32 = 0x0000_0010;

#[link(name = "user32")]
extern "system" {
    fn GetMessageW(msg: *mut Msg, hwnd: Hwnd, min: u32, max: u32) -> i32;
    fn PeekMessageW(msg: *mut Msg, hwnd: Hwnd, min: u32, max: u32, remove: u32) -> i32;
    fn TranslateMessage(msg: *const Msg) -> i32;
    fn DispatchMessageW(msg: *const Msg) -> isize;
    fn PostThreadMessageW(thread: u32, msg: u32, wparam: usize, lparam: isize) -> i32;
    fn SetProcessDPIAware() -> i32;
    fn GetSystemMetrics(index: i32) -> i32;
    fn MessageBoxW(hwnd: Hwnd, text: *const u16, caption: *const u16, kind: u32) -> i32;
    fn AllowSetForegroundWindow(pid: u32) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentThreadId() -> u32;
    fn SetThreadExecutionState(state: u32) -> u32;
}

#[link(name = "advapi32")]
extern "system" {
    fn RegGetValueW(root: isize, key: *const u16, value: *const u16, flags: u32, kind: *mut u32, data: *mut u32, bytes: *mut u32) -> i32;
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn current_thread_id() -> u32 {
    // SAFETY: no arguments, no failure.
    unsafe { GetCurrentThreadId() }
}

pub fn note_theme_change() {
    THEME_CHANGED.store(true, Ordering::Release);
}

pub fn take_theme_change() -> bool {
    THEME_CHANGED.swap(false, Ordering::AcqRel)
}

/// Lets a newly spawned `hearth-desktop` process bring its window to the front when it finishes starting.
pub fn allow_foreground(pid: u32) {
    // SAFETY: passing a child PID; fails quietly if the process has already exited.
    unsafe {
        AllowSetForegroundWindow(pid);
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

/// Whether Windows' taskbar is light; dark where Windows does not say.
pub fn light_taskbar() -> bool {
    const CURRENT_USER: isize = 0x8000_0001_u32 as i32 as isize;
    const NUMBER_ONLY: u32 = 0x10;
    let key = wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let value = wide("SystemUsesLightTheme");
    let (mut light, mut bytes) = (0u32, 4u32);
    // SAFETY: both names end in 0, and `light` has the four bytes asked for.
    let failed = unsafe { RegGetValueW(CURRENT_USER, key.as_ptr(), value.as_ptr(), NUMBER_ONLY, null_mut(), &mut light, &mut bytes) };
    failed == 0 && light != 0
}

/// Keeps the PC from sleeping by itself, or lets it again. The screen may still go off, and closing the lid or pressing
/// Sleep still works. It holds for the thread that asks, so it ends with the tray.
pub fn keep_awake(awake: bool) {
    const CONTINUOUS: u32 = 0x8000_0000;
    const SYSTEM_REQUIRED: u32 = 0x0000_0001;
    // SAFETY: flags only.
    unsafe { SetThreadExecutionState(if awake { CONTINUOUS | SYSTEM_REQUIRED } else { CONTINUOUS }) };
}

pub fn error_box(caption: &str, text: &str) {
    let (caption, text) = (wide(caption), wide(text));
    // SAFETY: NUL-terminated strings, no owner window.
    unsafe {
        MessageBoxW(null_mut(), text.as_ptr(), caption.as_ptr(), MB_OK_ICONERROR);
    }
}
