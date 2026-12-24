//! Closing the window while an agent answers in it. It only hides, and closes for real once the answers are in: a window
//! that is still there can say so, and shows at once when it is opened again. Showing it again (the tray, a second start) calls that
//! off. A run that waits for an answer from the user cannot finish hidden: then the window stays, or comes back.
//!
//! Hyperpane's window procedure closes at once on `WM_CLOSE`, so a small one in front of it decides. Both run on the
//! UI thread; the atomics only carry plain numbers between it and the app.
//!
//! It also takes the keyboard back from a page. A page is a window of its own: once clicked, Windows keeps sending it the
//! keys, also while the person clicks and types in Hearth, or after the page is gone.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering::Relaxed};

/// Runs in flight in this window, and how many of their questions wait for an answer.
static RUNS: AtomicUsize = AtomicUsize::new(0);
static ASKS: AtomicUsize = AtomicUsize::new(0);
/// Those of the runs that would end with this window.
static OWN: AtomicUsize = AtomicUsize::new(0);
/// Hidden by a close, to be closed when the runs end.
static CLOSING: AtomicBool = AtomicBool::new(false);
/// A close was refused because an agent waits for an answer; the app says so.
static REFUSED: AtomicBool = AtomicBool::new(false);
static NEXT_PROC: AtomicIsize = AtomicIsize::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OnClose {
    Close,
    Hide,
    Stay,
}

/// `forced`: "Quit Hearth", which has asked already.
fn on_close(forced: bool, runs: usize, asks: usize) -> OnClose {
    match (forced, runs, asks) {
        (true, ..) | (false, 0, _) => OnClose::Close,
        (false, _, 0) => OnClose::Hide,
        _ => OnClose::Stay,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WhileHidden {
    Wait,
    Close,
    ComeBack,
}

fn while_hidden(runs: usize, asks: usize) -> WhileHidden {
    match (runs, asks) {
        (0, _) => WhileHidden::Close,
        (_, 0) => WhileHidden::Wait,
        _ => WhileHidden::ComeBack,
    }
}

/// Told after every frame and tick, so a close decides on what runs now.
pub(crate) fn set_running(runs: usize, asks: usize, own: usize) {
    OWN.store(own, Relaxed);
    RUNS.store(runs, Relaxed);
    ASKS.store(asks, Relaxed);
}

/// Each tick: a window hidden by a close closes when its runs are done, and comes back when one needs an answer.
pub(crate) fn tick(hwnd: *mut c_void) {
    if !CLOSING.load(Relaxed) {
        return;
    }
    match while_hidden(RUNS.load(Relaxed), ASKS.load(Relaxed)) {
        WhileHidden::Wait => {}
        WhileHidden::Close => sys::close(hwnd),
        WhileHidden::ComeBack => sys::come_back(hwnd),
    }
}

/// True once after a close was refused.
pub(crate) fn take_refused() -> bool {
    REFUSED.swap(false, Relaxed)
}

pub(crate) use sys::{install, take_keyboard};

#[cfg(windows)]
mod sys {
    use super::*;
    use hearth_core::desktop_window::{CLOSE_IF_KEPT, CLOSE_NOW};

    const WM_DESTROY: u32 = 0x0002;
    const WM_CLOSE: u32 = 0x0010;
    const WM_ENDSESSION: u32 = 0x0016;
    const WM_SHOWWINDOW: u32 = 0x0018;
    const WM_TIMER: u32 = 0x0113;
    const WM_LBUTTONDOWN: u32 = 0x0201;
    const WM_LBUTTONDBLCLK: u32 = 0x0203;
    const WM_RBUTTONDOWN: u32 = 0x0204;
    /// `WM_APP` and a number no one else here uses.
    const WM_TAKE_KEYBOARD: u32 = 0x8000 + 0x2A1;
    const GWLP_WNDPROC: i32 = -4;
    const SW_HIDE: i32 = 0;
    const SW_SHOWNOACTIVATE: i32 = 4;

    type WndProc = unsafe extern "system" fn(*mut c_void, u32, usize, isize) -> isize;

    #[link(name = "user32")]
    extern "system" {
        fn SetWindowLongPtrW(hwnd: *mut c_void, index: i32, value: isize) -> isize;
        fn CallWindowProcW(prev: isize, hwnd: *mut c_void, msg: u32, wp: usize, lp: isize) -> isize;
        fn DefWindowProcW(hwnd: *mut c_void, msg: u32, wp: usize, lp: isize) -> isize;
        fn ShowWindow(hwnd: *mut c_void, cmd: i32) -> i32;
        fn FlashWindow(hwnd: *mut c_void, invert: i32) -> i32;
        fn PostMessageW(hwnd: *mut c_void, msg: u32, wp: usize, lp: isize) -> i32;
        fn GetFocus() -> *mut c_void;
        fn SetFocus(hwnd: *mut c_void) -> *mut c_void;
    }

    /// Puts the guard in front of the window's own procedure; once.
    pub(crate) fn install(hwnd: *mut c_void) {
        if NEXT_PROC.load(Relaxed) != 0 {
            return;
        }
        let guard: WndProc = guard;
        // SAFETY: this process's own window, on its own thread; the procedure replaced is called for every message
        // the guard does not take.
        let next = unsafe { SetWindowLongPtrW(hwnd, GWLP_WNDPROC, guard as usize as isize) };
        NEXT_PROC.store(next, Relaxed);
    }

    unsafe extern "system" fn guard(hwnd: *mut c_void, msg: u32, wp: usize, lp: isize) -> isize {
        match msg {
            WM_CLOSE => match on_close(wp == CLOSE_NOW || (wp == CLOSE_IF_KEPT && OWN.load(Relaxed) == 0), RUNS.load(Relaxed), ASKS.load(Relaxed)) {
                OnClose::Close => {}
                OnClose::Hide => {
                    CLOSING.store(true, Relaxed);
                    ShowWindow(hwnd, SW_HIDE);
                    return 0;
                }
                OnClose::Stay => {
                    REFUSED.store(true, Relaxed);
                    // The app says why on its next tick, which this brings forward.
                    PostMessageW(hwnd, WM_TIMER, crate::controller::TIMER_TICK, 0);
                    return 0;
                }
            },
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN if GetFocus() != hwnd => drop(SetFocus(hwnd)),
            WM_TAKE_KEYBOARD => {
                if GetFocus() != hwnd {
                    SetFocus(hwnd);
                }
                return 0;
            }
            WM_DESTROY => crate::window_place::save(hwnd),
            WM_ENDSESSION if wp != 0 => crate::window_place::save(hwnd),
            WM_SHOWWINDOW if wp != 0 => CLOSING.store(false, Relaxed),
            _ => {}
        }
        match NEXT_PROC.load(Relaxed) {
            0 => DefWindowProcW(hwnd, msg, wp, lp),
            next => CallWindowProcW(next, hwnd, msg, wp, lp),
        }
    }

    /// The window gets the keys again, once what runs now is done: Hyperpane is not called while it is busy. Only for a
    /// window in front: it takes nothing from another program.
    pub(crate) fn take_keyboard(hwnd: *mut c_void) {
        // SAFETY: posting a plain message to this process's own window.
        unsafe { PostMessageW(hwnd, WM_TAKE_KEYBOARD, 0, 0) };
    }

    pub(super) fn close(hwnd: *mut c_void) {
        // SAFETY: posting a plain message to this process's own window.
        unsafe { PostMessageW(hwnd, WM_CLOSE, CLOSE_NOW, 0) };
    }

    /// Shown without taking the keyboard from what the user does now; the taskbar button flashes.
    pub(super) fn come_back(hwnd: *mut c_void) {
        // SAFETY: this process's own window.
        unsafe {
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            FlashWindow(hwnd, 1);
        }
    }
}

#[cfg(not(windows))]
mod sys {
    use super::c_void;
    pub(crate) fn install(_hwnd: *mut c_void) {}
    pub(crate) fn take_keyboard(_hwnd: *mut c_void) {}
    pub(super) fn close(_hwnd: *mut c_void) {}
    pub(super) fn come_back(_hwnd: *mut c_void) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_close_waits_for_answers_and_never_hides_a_question() {
        assert_eq!(on_close(false, 0, 0), OnClose::Close);
        assert_eq!(on_close(false, 2, 0), OnClose::Hide);
        assert_eq!(on_close(false, 2, 1), OnClose::Stay);
        assert_eq!(on_close(true, 2, 1), OnClose::Close, "Quit Hearth has asked already");
    }

    /// Two real windows, never shown: one stands for Hearth, one inside it for a page.
    #[cfg(windows)]
    #[test]
    fn a_click_in_hearth_takes_the_keyboard_back_from_a_page() {
        use std::ptr::null_mut;
        #[link(name = "user32")]
        extern "system" {
            #[allow(clippy::too_many_arguments)]
            fn CreateWindowExW(ex: u32, class: *const u16, name: *const u16, style: u32, x: i32, y: i32, w: i32, h: i32, parent: *mut c_void, menu: *mut c_void, module: *mut c_void, param: *mut c_void) -> *mut c_void;
            fn SendMessageW(hwnd: *mut c_void, msg: u32, wp: usize, lp: isize) -> isize;
            fn GetFocus() -> *mut c_void;
            fn SetFocus(hwnd: *mut c_void) -> *mut c_void;
            fn SetWindowLongPtrW(hwnd: *mut c_void, index: i32, value: isize) -> isize;
            fn DestroyWindow(hwnd: *mut c_void) -> i32;
        }
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        // SAFETY: windows of this thread, ended here; the guard is taken off before the window goes.
        unsafe {
            let make = |style: u32, parent: *mut c_void| CreateWindowExW(0, class.as_ptr(), class.as_ptr(), style, 0, 0, 80, 40, parent, null_mut(), null_mut(), null_mut());
            let hearth = make(0, null_mut());
            let page = make(0x4000_0000, hearth);
            assert!(!hearth.is_null() && !page.is_null());
            install(hearth);
            for message in [0x0201, 0x0204] {
                SetFocus(page);
                assert_eq!(GetFocus(), page);
                SendMessageW(hearth, message, 0, 0);
                assert_eq!(GetFocus(), hearth, "{message:#x}");
            }
            SetWindowLongPtrW(hearth, -4, NEXT_PROC.swap(0, Relaxed));
            DestroyWindow(hearth);
        }
    }

    #[test]
    fn a_hidden_window_closes_when_done_and_comes_back_when_needed() {
        assert_eq!(while_hidden(1, 0), WhileHidden::Wait);
        assert_eq!(while_hidden(0, 0), WhileHidden::Close);
        assert_eq!(while_hidden(1, 1), WhileHidden::ComeBack);
    }
}
