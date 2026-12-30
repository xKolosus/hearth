//! Hearth's custom Calm Charcoal floating popup window on Windows.
//! Pure Win32 FFI (`user32`, `gdi32`, `dwmapi`, `kernel32`) with double-buffered GDI painting, Win11 rounded
//! corners, DPI scaling, hover/keyboard navigation, and strict GDI handle cleanup.

use crate::icon_art;
use crate::menu_model::{MenuAction, MenuEntry};
use crate::popup_layout::{
    self, dot_rgb, palette, quota_bar_rgb, scale_px, PopupLayout, RowKind, WorkRect,
    ITEM_RADIUS_LOGICAL, QUOTA_BAR_HEIGHT_LOGICAL, QUOTA_BAR_WIDTH_LOGICAL, ROW_MARGIN_X_LOGICAL,
};
use crate::trace;
use crate::win::ffi::{self, Hwnd};
use std::cell::RefCell;
use std::ffi::c_void;
use std::mem::size_of;
use std::ptr::{null, null_mut};
use std::sync::mpsc;
use std::time::{Duration, Instant};

type Hinstance = *mut c_void;
type Hicon = *mut c_void;
type Hcursor = *mut c_void;
type Hbrush = *mut c_void;
type Hpen = *mut c_void;
type Hfont = *mut c_void;
type Hbitmap = *mut c_void;
type Hdc = *mut c_void;
type Hgdiobj = *mut c_void;
type Hmenu = *mut c_void;
type Hmonitor = *mut c_void;
type WndProc = Option<unsafe extern "system" fn(Hwnd, u32, usize, isize) -> isize>;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Point {
    x: i32,
    y: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
#[allow(dead_code)]
struct Size {
    cx: i32,
    cy: i32,
}

#[repr(C)]
#[allow(dead_code)]
struct MonitorInfo {
    cb_size: u32,
    rc_monitor: Rect,
    rc_work: Rect,
    dw_flags: u32,
}

#[repr(C)]
#[allow(dead_code)]
struct PaintStruct {
    hdc: Hdc,
    f_erase: i32,
    rc_paint: Rect,
    f_restore: i32,
    f_inc_update: i32,
    rgb_reserved: [u8; 32],
}

#[repr(C)]
#[allow(dead_code)]
struct WndClassExW {
    cb_size: u32,
    style: u32,
    lpfn_wnd_proc: WndProc,
    cb_cls_extra: i32,
    cb_wnd_extra: i32,
    h_instance: Hinstance,
    h_icon: Hicon,
    h_cursor: Hcursor,
    hbr_background: Hbrush,
    lpsz_menu_name: *const u16,
    lpsz_class_name: *const u16,
    h_icon_sm: Hicon,
}

#[repr(C)]
#[allow(dead_code)]
struct TrackMouseEvent {
    cb_size: u32,
    dw_flags: u32,
    hwnd_track: Hwnd,
    dw_hover_time: u32,
}

#[repr(C)]
#[allow(dead_code)]
struct LogFontW {
    lf_height: i32,
    lf_width: i32,
    lf_escapement: i32,
    lf_orientation: i32,
    lf_weight: i32,
    lf_italic: u8,
    lf_underline: u8,
    lf_strike_out: u8,
    lf_char_set: u8,
    lf_out_precision: u8,
    lf_clip_precision: u8,
    lf_quality: u8,
    lf_pitch_and_family: u8,
    lf_face_name: [u16; 32],
}

const POPUP_CLASS_NAME: &str = "HearthTrayPopupClass";

const CS_VREDRAW: u32 = 0x0001;
const CS_HREDRAW: u32 = 0x0002;
const CS_DROPSHADOW: u32 = 0x0002_0000;

const WS_POPUP: u32 = 0x8000_0000;
const WS_EX_TOPMOST: u32 = 0x0000_0008;
const WS_EX_TOOLWINDOW: u32 = 0x0000_0080;

const WM_ACTIVATE: u32 = 0x0006;
const WM_PAINT: u32 = 0x000F;
const WM_ERASEBKGND: u32 = 0x0014;
const WM_SETTINGCHANGE: u32 = 0x001A;
const WM_SETCURSOR: u32 = 0x0020;
const WM_KEYDOWN: u32 = 0x0100;
const WM_MOUSEMOVE: u32 = 0x0200;
const WM_LBUTTONUP: u32 = 0x0202;
const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_DPICHANGED: u32 = 0x02E0;
const WM_PRINTCLIENT: u32 = 0x0318;

const WA_INACTIVE: usize = 0;
const GWLP_USERDATA: i32 = -21;
const SW_HIDE: i32 = 0;
const HWND_TOPMOST: Hwnd = -1isize as Hwnd;
const SWP_NOMOVE: u32 = 0x0002;
const SWP_NOZORDER: u32 = 0x0004;
const SWP_NOACTIVATE: u32 = 0x0010;
const SWP_SHOWWINDOW: u32 = 0x0040;

const TME_LEAVE: u32 = 0x0000_0002;
const VK_RETURN: usize = 0x0D;
const VK_ESCAPE: usize = 0x1B;
const VK_UP: usize = 0x26;
const VK_DOWN: usize = 0x28;

const IDC_ARROW: *const u16 = 32512usize as *const u16;
const IDC_HAND: *const u16 = 32649usize as *const u16;
const HTCLIENT: isize = 1;

const MONITOR_DEFAULTTONEAREST: u32 = 0x0000_0002;
const ERROR_CLASS_ALREADY_EXISTS: u32 = 1410;

const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
const DWMWCP_ROUND: u32 = 2;
const DWMWA_BORDER_COLOR: u32 = 34;

const TRANSPARENT: i32 = 1;
const SRCCOPY: u32 = 0x00CC_0020;
const PS_SOLID: i32 = 0;
const NULL_BRUSH: i32 = 5;
const NULL_PEN: i32 = 8;
const LOGPIXELSX: i32 = 88;

const DEFAULT_CHARSET: u8 = 1;
const OUT_DEFAULT_PRECIS: u8 = 0;
const CLIP_DEFAULT_PRECIS: u8 = 0;
const CLEARTYPE_QUALITY: u8 = 5;
const DEFAULT_PITCH: u8 = 0;
const FW_NORMAL: i32 = 400;
const FW_SEMIBOLD: i32 = 600;
const FW_BOLD: i32 = 700;

const DT_LEFT: u32 = 0x0000_0000;
const DT_CENTER: u32 = 0x0000_0001;
const DT_RIGHT: u32 = 0x0000_0002;
const DT_VCENTER: u32 = 0x0000_0004;
const DT_SINGLELINE: u32 = 0x0000_0020;
const DT_NOPREFIX: u32 = 0x0000_0800;
const DT_END_ELLIPSIS: u32 = 0x0000_8000;

/// Suppresses immediate reopen when clicking the tray icon first fires `WM_ACTIVATE(WA_INACTIVE)`.
const TOGGLE_DEBOUNCE: Duration = Duration::from_millis(160);

/// `BITMAPINFOHEADER`; `rest` (compression, sizes, colours) stays zero for plain 32-bit pixels.
#[repr(C)]
struct BitmapInfoHeader {
    size: u32,
    width: i32,
    height: i32,
    planes: u16,
    bits: u16,
    rest: [u32; 6],
}

#[link(name = "user32")]
extern "system" {
    fn RegisterClassExW(wc: *const WndClassExW) -> u16;
    fn CreateWindowExW(
        ex_style: u32,
        class_name: *const u16,
        window_name: *const u16,
        style: u32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        parent: Hwnd,
        menu: Hmenu,
        instance: Hinstance,
        param: *mut c_void,
    ) -> Hwnd;
    fn DestroyWindow(hwnd: Hwnd) -> i32;
    fn DefWindowProcW(hwnd: Hwnd, msg: u32, wparam: usize, lparam: isize) -> isize;
    fn ShowWindow(hwnd: Hwnd, cmd: i32) -> i32;
    fn SetWindowPos(hwnd: Hwnd, insert_after: Hwnd, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
    fn SetForegroundWindow(hwnd: Hwnd) -> i32;
    fn InvalidateRect(hwnd: Hwnd, rect: *const Rect, erase: i32) -> i32;
    fn UpdateWindow(hwnd: Hwnd) -> i32;
    fn GetClientRect(hwnd: Hwnd, rect: *mut Rect) -> i32;
    fn BeginPaint(hwnd: Hwnd, ps: *mut PaintStruct) -> Hdc;
    fn EndPaint(hwnd: Hwnd, ps: *const PaintStruct) -> i32;
    fn GetDC(hwnd: Hwnd) -> Hdc;
    fn ReleaseDC(hwnd: Hwnd, hdc: Hdc) -> i32;
    fn FillRect(hdc: Hdc, rect: *const Rect, brush: Hbrush) -> i32;
    fn DrawTextW(hdc: Hdc, text: *const u16, count: i32, rect: *mut Rect, format: u32) -> i32;
    fn LoadCursorW(instance: Hinstance, name: *const u16) -> Hcursor;
    fn SetCursor(cursor: Hcursor) -> Hcursor;
    fn TrackMouseEvent(event: *mut TrackMouseEvent) -> i32;
    fn MonitorFromPoint(pt: Point, flags: u32) -> Hmonitor;
    fn GetMonitorInfoW(monitor: Hmonitor, info: *mut MonitorInfo) -> i32;
    #[cfg(target_pointer_width = "64")]
    fn SetWindowLongPtrW(hwnd: Hwnd, index: i32, value: isize) -> isize;
    #[cfg(target_pointer_width = "64")]
    fn GetWindowLongPtrW(hwnd: Hwnd, index: i32) -> isize;
    #[cfg(target_pointer_width = "32")]
    fn SetWindowLongW(hwnd: Hwnd, index: i32, value: i32) -> i32;
    #[cfg(target_pointer_width = "32")]
    fn GetWindowLongW(hwnd: Hwnd, index: i32) -> i32;
}

#[link(name = "gdi32")]
extern "system" {
    fn CreateCompatibleDC(hdc: Hdc) -> Hdc;
    fn DeleteDC(hdc: Hdc) -> i32;
    fn CreateCompatibleBitmap(hdc: Hdc, cx: i32, cy: i32) -> Hbitmap;
    fn SelectObject(hdc: Hdc, obj: Hgdiobj) -> Hgdiobj;
    fn DeleteObject(obj: Hgdiobj) -> i32;
    fn BitBlt(
        dst: Hdc,
        x: i32,
        y: i32,
        cx: i32,
        cy: i32,
        src: Hdc,
        x1: i32,
        y1: i32,
        rop: u32,
    ) -> i32;
    fn SetDIBitsToDevice(
        hdc: Hdc,
        x: i32,
        y: i32,
        w: u32,
        h: u32,
        src_x: i32,
        src_y: i32,
        first_row: u32,
        rows: u32,
        bits: *const c_void,
        info: *const BitmapInfoHeader,
        usage: u32,
    ) -> i32;
    fn CreateSolidBrush(color: u32) -> Hbrush;
    fn CreatePen(style: i32, width: i32, color: u32) -> Hpen;
    fn GetStockObject(index: i32) -> Hgdiobj;
    fn SetBkMode(hdc: Hdc, mode: i32) -> i32;
    fn SetTextColor(hdc: Hdc, color: u32) -> u32;
    fn RoundRect(hdc: Hdc, left: i32, top: i32, right: i32, bottom: i32, width: i32, height: i32) -> i32;
    fn Rectangle(hdc: Hdc, left: i32, top: i32, right: i32, bottom: i32) -> i32;
    fn Ellipse(hdc: Hdc, left: i32, top: i32, right: i32, bottom: i32) -> i32;
    fn MoveToEx(hdc: Hdc, x: i32, y: i32, pt: *mut Point) -> i32;
    fn LineTo(hdc: Hdc, x: i32, y: i32) -> i32;
    fn CreateFontIndirectW(lf: *const LogFontW) -> Hfont;
    fn GetDeviceCaps(hdc: Hdc, index: i32) -> i32;
    fn GetTextExtentPoint32W(hdc: Hdc, text: *const u16, len: i32, size: *mut Size) -> i32;
}

#[link(name = "dwmapi")]
extern "system" {
    fn DwmSetWindowAttribute(hwnd: Hwnd, attr: u32, value: *const c_void, size: u32) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleW(module_name: *const u16) -> Hinstance;
    fn GetLastError() -> u32;
}

fn set_user_data(hwnd: Hwnd, ptr: isize) {
    // SAFETY: `hwnd` is a valid window owned by this thread.
    unsafe {
        #[cfg(target_pointer_width = "64")]
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr);
        #[cfg(target_pointer_width = "32")]
        SetWindowLongW(hwnd, GWLP_USERDATA, ptr as i32);
    }
}

fn get_user_data(hwnd: Hwnd) -> *const PopupState {
    // SAFETY: `GWLP_USERDATA` is either 0 or a live `Box<PopupState>` pointer cleared before destruction.
    let raw = unsafe {
        #[cfg(target_pointer_width = "64")]
        {
            GetWindowLongPtrW(hwnd, GWLP_USERDATA)
        }
        #[cfg(target_pointer_width = "32")]
        {
            GetWindowLongW(hwnd, GWLP_USERDATA) as isize
        }
    };
    raw as *const PopupState
}

/// Cached GDI fonts for one DPI level; freed automatically on DPI change or `Drop`.
struct Fonts {
    dpi: u32,
    title: Hfont,
    body: Hfont,
    heading: Hfont,
    badge: Hfont,
    mono: Hfont,
}

impl Fonts {
    fn new(dpi: u32) -> Fonts {
        Fonts {
            dpi,
            title: make_font("Segoe UI", scale_px(13, dpi), FW_SEMIBOLD),
            body: make_font("Segoe UI", scale_px(13, dpi), FW_NORMAL),
            heading: make_font("Segoe UI", scale_px(11, dpi), FW_SEMIBOLD),
            badge: make_font("Segoe UI", scale_px(10, dpi), FW_BOLD),
            mono: make_font("Consolas", scale_px(11, dpi), FW_NORMAL),
        }
    }
}

impl Drop for Fonts {
    fn drop(&mut self) {
        // SAFETY: each non-null handle was created by `CreateFontIndirectW` and is no longer selected into any DC.
        unsafe {
            for f in [self.title, self.body, self.heading, self.badge, self.mono] {
                if !f.is_null() {
                    DeleteObject(f);
                }
            }
        }
    }
}

fn make_font(face: &str, px_height: i32, weight: i32) -> Hfont {
    // SAFETY: zeroed `LogFontW` is valid plain data.
    let mut lf: LogFontW = unsafe { std::mem::zeroed() };
    lf.lf_height = -px_height.max(1);
    lf.lf_weight = weight;
    lf.lf_char_set = DEFAULT_CHARSET;
    lf.lf_out_precision = OUT_DEFAULT_PRECIS;
    lf.lf_clip_precision = CLIP_DEFAULT_PRECIS;
    lf.lf_quality = CLEARTYPE_QUALITY;
    lf.lf_pitch_and_family = DEFAULT_PITCH;
    let wide_face = ffi::wide(face);
    let copy_len = wide_face.len().min(lf.lf_face_name.len());
    lf.lf_face_name[..copy_len].copy_from_slice(&wide_face[..copy_len]);
    // SAFETY: `lf` is fully initialized with a NUL-terminated face name (if truncated, zero the last unit).
    lf.lf_face_name[lf.lf_face_name.len() - 1] = 0;
    unsafe { CreateFontIndirectW(&lf) }
}

struct PopupInner {
    entries: Vec<MenuEntry>,
    layout: PopupLayout,
    fonts: Fonts,
    max_w: i32,
    max_h: i32,
    anchor: Option<(i32, i32)>,
    work: Option<WorkRect>,
    hovered: Option<usize>,
    tracking_mouse: bool,
    visible: bool,
    deactivated_at: Option<Instant>,
}

const WORK_AREA_MARGIN: i32 = 12;

fn work_max_size(work: WorkRect) -> (i32, i32) {
    let max_w = (work.right - work.left - WORK_AREA_MARGIN).max(1);
    let max_h = (work.bottom - work.top - WORK_AREA_MARGIN).max(1);
    (max_w, max_h)
}

struct PopupState {
    action_tx: mpsc::Sender<MenuAction>,
    ui_thread: u32,
    inner: RefCell<PopupInner>,
}

/// Reusable Calm Charcoal floating popup window owned by the UI thread.
pub struct HearthPopup {
    hwnd: Hwnd,
    state: Box<PopupState>,
}

impl HearthPopup {
    /// Registers the popup window class and creates the hidden popup window once.
    pub fn new(
        entries: &[MenuEntry],
        action_tx: mpsc::Sender<MenuAction>,
        ui_thread: u32,
    ) -> Result<HearthPopup, String> {
        // SAFETY: `GetModuleHandleW(null())` returns the current executable module handle.
        let h_instance = unsafe { GetModuleHandleW(null()) };
        let class_name = ffi::wide(POPUP_CLASS_NAME);
        register_class(h_instance, &class_name)?;

        // SAFETY: creates a hidden top-level popup window owned by this thread.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                class_name.as_ptr(),
                null(),
                WS_POPUP,
                0,
                0,
                1,
                1,
                null_mut(),
                null_mut(),
                h_instance,
                null_mut(),
            )
        };
        if hwnd.is_null() {
            return Err("CreateWindowExW failed for Hearth popup".into());
        }

        apply_dwm_chrome(hwnd);

        let dpi = query_dpi(hwnd);
        let layout = PopupLayout::build(entries, dpi);
        let state = Box::new(PopupState {
            action_tx,
            ui_thread,
            inner: RefCell::new(PopupInner {
                entries: entries.to_vec(),
                layout,
                fonts: Fonts::new(dpi),
                max_w: i32::MAX,
                max_h: i32::MAX,
                anchor: None,
                work: None,
                hovered: None,
                tracking_mouse: false,
                visible: false,
                deactivated_at: None,
            }),
        });

        let state_ptr = &*state as *const PopupState as isize;
        set_user_data(hwnd, state_ptr);

        Ok(HearthPopup { hwnd, state })
    }

    /// Updates menu entries; if the popup is currently open, resizes, re-anchors upward, and repaints smoothly.
    pub fn set_entries(&mut self, entries: &[MenuEntry]) {
        let (reposition, is_visible) = {
            let mut inner = self.state.inner.borrow_mut();
            if inner.entries.as_slice() == entries {
                return;
            }
            let prev_size = (inner.layout.width, inner.layout.height);
            inner.entries = entries.to_vec();
            let dpi = inner.fonts.dpi;
            let (max_w, max_h) = (inner.max_w, inner.max_h);
            inner.layout = PopupLayout::build_clamped_in_work_area(&inner.entries, dpi, max_w, max_h);
            // Keep hovered index valid if rows shrank.
            if let Some(h) = inner.hovered {
                if !inner.layout.rows.get(h).is_some_and(|r| r.clickable) {
                    inner.hovered = None;
                }
            }
            let next_size = (inner.layout.width, inner.layout.height);
            let pos = if next_size != prev_size {
                match (inner.anchor, inner.work) {
                    (Some((ax, ay)), Some(work)) => {
                        let (px, py) = popup_layout::place_popup(ax, ay, next_size.0, next_size.1, work);
                        Some((Some((px, py)), next_size.0, next_size.1))
                    }
                    _ => Some((None, next_size.0, next_size.1)),
                }
            } else {
                None
            };
            (pos, inner.visible)
        };
        if is_visible {
            // SAFETY: valid owned window; re-anchors upward when size changes so rows never clip below the taskbar.
            unsafe {
                if let Some((coords, w, h)) = reposition {
                    match coords {
                        Some((px, py)) => {
                            SetWindowPos(self.hwnd, null_mut(), px, py, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
                        }
                        None => {
                            SetWindowPos(
                                self.hwnd,
                                null_mut(),
                                0,
                                0,
                                w,
                                h,
                                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                            );
                        }
                    }
                }
                InvalidateRect(self.hwnd, null(), 0);
                UpdateWindow(self.hwnd);
            }
        }
    }

    /// Toggles the popup on a tray-icon right-click at physical screen coordinates `(x, y)`.
    pub fn toggle_at(&mut self, x: i32, y: i32) {
        let (is_visible, just_deactivated) = {
            let mut inner = self.state.inner.borrow_mut();
            let recent = inner
                .deactivated_at
                .take()
                .is_some_and(|at| at.elapsed() < TOGGLE_DEBOUNCE);
            (inner.visible, recent)
        };
        if is_visible {
            hide_window(self.hwnd, &self.state, false);
        } else if !just_deactivated {
            self.show_at(x, y);
        }
    }

    /// Shows the popup again where it was last opened.
    pub fn show_again(&mut self) {
        let anchor = self.state.inner.borrow().anchor;
        if let Some((x, y)) = anchor {
            self.show_at(x, y);
        }
    }

    /// Positions, shows, and focuses the popup cleanly inside the monitor work area containing `(anchor_x, anchor_y)`.
    pub fn show_at(&mut self, anchor_x: i32, anchor_y: i32) {
        let work = monitor_work_rect(anchor_x, anchor_y);
        let dpi = query_dpi(self.hwnd);
        let (max_w, max_h) = work_max_size(work);
        let (px, py, w, h) = {
            let mut inner = self.state.inner.borrow_mut();
            if inner.fonts.dpi != dpi {
                inner.fonts = Fonts::new(dpi);
            }
            inner.max_w = max_w;
            inner.max_h = max_h;
            inner.anchor = Some((anchor_x, anchor_y));
            inner.work = Some(work);
            inner.layout = PopupLayout::build_clamped_in_work_area(&inner.entries, dpi, max_w, max_h);
            let (w, h) = (inner.layout.width, inner.layout.height);
            let (px, py) = popup_layout::place_popup(anchor_x, anchor_y, w, h, work);
            inner.hovered = None;
            inner.tracking_mouse = false;
            inner.visible = true;
            inner.deactivated_at = None;
            (px, py, w, h)
        };
        trace::log(|| format!("popup: show_at anchor=({anchor_x},{anchor_y}) rect=({px},{py},{w}x{h}) dpi={dpi}"));
        // SAFETY: `hwnd` is a valid owned popup window; positioned within the monitor work area.
        unsafe {
            SetWindowPos(self.hwnd, HWND_TOPMOST, px, py, w, h, SWP_SHOWWINDOW);
            SetForegroundWindow(self.hwnd);
            InvalidateRect(self.hwnd, null(), 0);
            UpdateWindow(self.hwnd);
        }
    }
}

impl Drop for HearthPopup {
    fn drop(&mut self) {
        // Clear user data before DestroyWindow so teardown messages never dereference `state`.
        set_user_data(self.hwnd, 0);
        if !self.hwnd.is_null() {
            // SAFETY: valid owned window destroyed exactly once on its creating thread.
            unsafe {
                DestroyWindow(self.hwnd);
            }
        }
    }
}

fn register_class(h_instance: Hinstance, class_name: &[u16]) -> Result<(), String> {
    // SAFETY: `IDC_ARROW` is a standard system cursor resource; `h_instance` is null for system resources.
    let cursor = unsafe { LoadCursorW(null_mut(), IDC_ARROW) };
    let wc = WndClassExW {
        cb_size: size_of::<WndClassExW>() as u32,
        style: CS_DROPSHADOW | CS_HREDRAW | CS_VREDRAW,
        lpfn_wnd_proc: Some(wnd_proc),
        cb_cls_extra: 0,
        cb_wnd_extra: 0,
        h_instance,
        h_icon: null_mut(),
        h_cursor: cursor,
        hbr_background: null_mut(),
        lpsz_menu_name: null(),
        lpsz_class_name: class_name.as_ptr(),
        h_icon_sm: null_mut(),
    };
    // SAFETY: `wc` is fully initialized and `class_name` is NUL-terminated.
    let atom = unsafe { RegisterClassExW(&wc) };
    if atom == 0 {
        let err = unsafe { GetLastError() };
        if err != ERROR_CLASS_ALREADY_EXISTS {
            return Err(format!("RegisterClassExW failed (error {err})"));
        }
    }
    Ok(())
}

/// Applies Windows 11 rounded corners and dark border color; safely ignored on Windows 10.
fn apply_dwm_chrome(hwnd: Hwnd) {
    let pref = DWMWCP_ROUND;
    let border = palette::to_colorref(palette::BORDER_FRAME);
    // SAFETY: passing stack pointers with exact byte sizes matching DWM attributes; errors ignored on Win10.
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &pref as *const u32 as *const c_void,
            size_of::<u32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            &border as *const u32 as *const c_void,
            size_of::<u32>() as u32,
        );
    }
}

fn query_dpi(hwnd: Hwnd) -> u32 {
    // SAFETY: `GetDC`/`ReleaseDC` pair on valid window handle; fallback to 96 if unavailable.
    unsafe {
        let hdc = GetDC(hwnd);
        if hdc.is_null() {
            return 96;
        }
        let dpi = GetDeviceCaps(hdc, LOGPIXELSX);
        ReleaseDC(hwnd, hdc);
        if dpi > 0 { dpi as u32 } else { 96 }
    }
}

fn monitor_work_rect(x: i32, y: i32) -> WorkRect {
    // SAFETY: `MonitorFromPoint` + `GetMonitorInfoW` with initialized `cb_size`.
    unsafe {
        let mon = MonitorFromPoint(Point { x, y }, MONITOR_DEFAULTTONEAREST);
        if !mon.is_null() {
            let mut info: MonitorInfo = std::mem::zeroed();
            info.cb_size = size_of::<MonitorInfo>() as u32;
            if GetMonitorInfoW(mon, &mut info) != 0 {
                return WorkRect {
                    left: info.rc_work.left,
                    top: info.rc_work.top,
                    right: info.rc_work.right,
                    bottom: info.rc_work.bottom,
                };
            }
        }
    }
    WorkRect { left: 0, top: 0, right: 1920, bottom: 1040 }
}

fn hide_window(hwnd: Hwnd, state: &PopupState, from_deactivate: bool) {
    {
        let mut inner = state.inner.borrow_mut();
        inner.visible = false;
        inner.hovered = None;
        inner.tracking_mouse = false;
        if from_deactivate {
            inner.deactivated_at = Some(Instant::now());
        }
    }
    // SAFETY: valid owned window; borrow dropped before `ShowWindow` can emit synchronous messages.
    unsafe {
        ShowWindow(hwnd, SW_HIDE);
    }
}

fn dispatch_row_action(hwnd: Hwnd, state: &PopupState, row_idx: usize) {
    let action = {
        let inner = state.inner.borrow();
        inner.layout.rows.get(row_idx).and_then(|r| r.action.clone())
    };
    let Some(action) = action else {
        return;
    };
    hide_window(hwnd, state, false);
    if state.action_tx.send(action).is_ok() {
        ffi::wake(state.ui_thread);
    }
}

fn lparam_point(lparam: isize) -> (i32, i32) {
    let x = (lparam & 0xFFFF) as i16 as i32;
    let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
    (x, y)
}

unsafe extern "system" fn wnd_proc(hwnd: Hwnd, msg: u32, wparam: usize, lparam: isize) -> isize {
    let state_ptr = get_user_data(hwnd);
    if state_ptr.is_null() {
        // SAFETY: no state attached yet; forward to default window procedure.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    // SAFETY: `state_ptr` points to the live `Box<PopupState>` owned by `HearthPopup` on this UI thread,
    // and is cleared in `HearthPopup::drop` before `DestroyWindow`.
    let state = unsafe { &*state_ptr };

    match msg {
        WM_ERASEBKGND => 1,
        // Sent, not posted, so the loop does not wake by itself: it looks at the taskbar's colour again.
        WM_SETTINGCHANGE => {
            ffi::note_theme_change();
            ffi::wake(ffi::current_thread_id());
            0
        }
        WM_PAINT => {
            paint(hwnd, state);
            0
        }
        WM_PRINTCLIENT => {
            let target_dc = wparam as Hdc;
            if !target_dc.is_null() {
                let mut client = Rect::default();
                // SAFETY: `hwnd` is valid; paints directly to the caller-supplied DC.
                unsafe {
                    GetClientRect(hwnd, &mut client);
                    let w = client.right - client.left;
                    let h = client.bottom - client.top;
                    if w > 0 && h > 0 {
                        paint_into_dc(target_dc, w, h, state);
                    }
                }
            }
            0
        }
        WM_MOUSEMOVE => {
            let (x, y) = lparam_point(lparam);
            let (need_track, changed) = {
                let mut inner = state.inner.borrow_mut();
                let next = inner.layout.hit_test(x, y);
                let changed = next != inner.hovered;
                if changed {
                    inner.hovered = next;
                }
                let need_track = !inner.tracking_mouse;
                if need_track {
                    inner.tracking_mouse = true;
                }
                (need_track, changed)
            };
            if need_track {
                let mut tme = TrackMouseEvent {
                    cb_size: size_of::<TrackMouseEvent>() as u32,
                    dw_flags: TME_LEAVE,
                    hwnd_track: hwnd,
                    dw_hover_time: 0,
                };
                // SAFETY: `tme` is initialized with exact `cb_size` and valid owned `hwnd`.
                unsafe {
                    TrackMouseEvent(&mut tme);
                }
            }
            if changed {
                // SAFETY: valid owned window handle.
                unsafe {
                    InvalidateRect(hwnd, null(), 0);
                }
            }
            0
        }
        WM_MOUSELEAVE => {
            let changed = {
                let mut inner = state.inner.borrow_mut();
                inner.tracking_mouse = false;
                let was_hovered = inner.hovered.is_some();
                inner.hovered = None;
                was_hovered
            };
            if changed {
                // SAFETY: valid owned window handle.
                unsafe {
                    InvalidateRect(hwnd, null(), 0);
                }
            }
            0
        }
        WM_SETCURSOR => {
            let hit_area = (lparam & 0xFFFF) as i16 as isize;
            if hit_area == HTCLIENT {
                let over_item = state.inner.borrow().hovered.is_some();
                // SAFETY: standard system cursor resources.
                unsafe {
                    let cursor = LoadCursorW(null_mut(), if over_item { IDC_HAND } else { IDC_ARROW });
                    SetCursor(cursor);
                }
                return 1;
            }
            // SAFETY: default cursor handling for non-client areas.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_LBUTTONUP => {
            let (x, y) = lparam_point(lparam);
            let hit = state.inner.borrow().layout.hit_test(x, y);
            if let Some(idx) = hit {
                dispatch_row_action(hwnd, state, idx);
            }
            0
        }
        WM_KEYDOWN => {
            match wparam {
                VK_ESCAPE => {
                    hide_window(hwnd, state, false);
                }
                VK_UP => {
                    let changed = {
                        let mut inner = state.inner.borrow_mut();
                        let next = inner.layout.step_selection(inner.hovered, -1);
                        let changed = next != inner.hovered;
                        inner.hovered = next;
                        changed
                    };
                    if changed {
                        // SAFETY: valid owned window handle.
                        unsafe {
                            InvalidateRect(hwnd, null(), 0);
                        }
                    }
                }
                VK_DOWN => {
                    let changed = {
                        let mut inner = state.inner.borrow_mut();
                        let next = inner.layout.step_selection(inner.hovered, 1);
                        let changed = next != inner.hovered;
                        inner.hovered = next;
                        changed
                    };
                    if changed {
                        // SAFETY: valid owned window handle.
                        unsafe {
                            InvalidateRect(hwnd, null(), 0);
                        }
                    }
                }
                VK_RETURN => {
                    let selected = state.inner.borrow().hovered;
                    if let Some(idx) = selected {
                        dispatch_row_action(hwnd, state, idx);
                    }
                }
                // SAFETY: forward unhandled keys to default window procedure.
                _ => return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
            }
            0
        }
        WM_ACTIVATE => {
            if (wparam & 0xFFFF) == WA_INACTIVE {
                let is_visible = state.inner.borrow().visible;
                if is_visible {
                    hide_window(hwnd, state, true);
                }
            }
            0
        }
        WM_DPICHANGED => {
            let new_dpi = (wparam & 0xFFFF) as u32;
            if new_dpi > 0 {
                // Use the suggested rectangle's monitor when Win32 supplies one so cross-monitor DPI
                // transitions clamp to the destination monitor's work area.
                let suggested_center = if lparam != 0 {
                    // SAFETY: Windows passes a valid `*const Rect` in `lparam` for `WM_DPICHANGED`.
                    let suggested = unsafe { &*(lparam as *const Rect) };
                    Some((
                        (suggested.left + suggested.right) / 2,
                        (suggested.top + suggested.bottom) / 2,
                    ))
                } else {
                    None
                };
                let (coords, w, h, visible) = {
                    let mut inner = state.inner.borrow_mut();
                    let work = match (suggested_center, inner.anchor, inner.work) {
                        (Some((cx, cy)), _, _) => monitor_work_rect(cx, cy),
                        (None, Some((ax, ay)), _) => monitor_work_rect(ax, ay),
                        (None, None, Some(w)) => w,
                        (None, None, None) => WorkRect { left: 0, top: 0, right: 1920, bottom: 1040 },
                    };
                    let (max_w, max_h) = work_max_size(work);
                    inner.fonts = Fonts::new(new_dpi);
                    inner.max_w = max_w;
                    inner.max_h = max_h;
                    inner.work = Some(work);
                    inner.layout =
                        PopupLayout::build_clamped_in_work_area(&inner.entries, new_dpi, max_w, max_h);
                    if let Some(hov) = inner.hovered {
                        if !inner.layout.rows.get(hov).is_some_and(|r| r.clickable) {
                            inner.hovered = None;
                        }
                    }
                    let (w, h) = (inner.layout.width, inner.layout.height);
                    let pos = inner
                        .anchor
                        .or(suggested_center)
                        .map(|(ax, ay)| popup_layout::place_popup(ax, ay, w, h, work));
                    (pos, w, h, inner.visible)
                };
                // SAFETY: valid owned window handle; re-anchor and repaint cleanly for the new DPI and work area.
                unsafe {
                    if visible {
                        match coords {
                            Some((px, py)) => {
                                SetWindowPos(hwnd, null_mut(), px, py, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
                            }
                            None => {
                                SetWindowPos(hwnd, null_mut(), 0, 0, w, h, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
                            }
                        }
                    }
                    InvalidateRect(hwnd, null(), 0);
                    UpdateWindow(hwnd);
                }
            }
            0
        }
        // SAFETY: forward unhandled messages to default window procedure.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// Double-buffered GDI paint: renders the entire popup into an offscreen bitmap, then blits once.
fn paint(hwnd: Hwnd, state: &PopupState) {
    // SAFETY: `PaintStruct` and `Rect` are plain data; paired `BeginPaint`/`EndPaint`.
    unsafe {
        let mut ps: PaintStruct = std::mem::zeroed();
        let hdc_screen = BeginPaint(hwnd, &mut ps);
        if hdc_screen.is_null() {
            trace::log(|| "popup: paint BeginPaint returned null".into());
            return;
        }
        let mut client = Rect::default();
        GetClientRect(hwnd, &mut client);
        let w = client.right - client.left;
        let h = client.bottom - client.top;

        if w > 0 && h > 0 {
            paint_into_dc(hdc_screen, w, h, state);
        } else {
            trace::log(|| format!("popup: paint skipped empty client {w}x{h}"));
        }
        EndPaint(hwnd, &ps);
    }
}

unsafe fn paint_into_dc(hdc_target: Hdc, w: i32, h: i32, state: &PopupState) {
    let hdc_mem = CreateCompatibleDC(hdc_target);
    let hbm_mem = if !hdc_mem.is_null() {
        CreateCompatibleBitmap(hdc_target, w, h)
    } else {
        null_mut()
    };
    if !hdc_mem.is_null() && !hbm_mem.is_null() {
        let old_bm = SelectObject(hdc_mem, hbm_mem);
        SetBkMode(hdc_mem, TRANSPARENT);
        {
            let inner = state.inner.borrow();
            draw_popup(hdc_mem, w, h, &inner.layout, &inner.fonts, inner.hovered);
        }
        let blt = BitBlt(hdc_target, 0, 0, w, h, hdc_mem, 0, 0, SRCCOPY);
        trace::log(|| format!("popup: paint_into_dc {w}x{h} blt={blt}"));
        SelectObject(hdc_mem, old_bm);
        DeleteObject(hbm_mem);
        DeleteDC(hdc_mem);
    } else {
        trace::log(|| format!("popup: paint_into_dc fallback direct {w}x{h} mem={} bm={}", !hdc_mem.is_null(), !hbm_mem.is_null()));
        SetBkMode(hdc_target, TRANSPARENT);
        {
            let inner = state.inner.borrow();
            draw_popup(hdc_target, w, h, &inner.layout, &inner.fonts, inner.hovered);
        }
        if !hbm_mem.is_null() {
            DeleteObject(hbm_mem);
        }
        if !hdc_mem.is_null() {
            DeleteDC(hdc_mem);
        }
    }
}

/// Draws the emblem about `wanted` pixels wide, centred in a strip `strip_h` high; returns its width.
fn draw_emblem(hdc: Hdc, x: i32, strip_h: i32, wanted: i32, bg: u32) -> i32 {
    let (size, px) = icon_art::emblem_over(wanted.max(0) as u32, bg);
    let n = size as i32;
    // A negative height: rows run from the top.
    let info = BitmapInfoHeader { size: 40, width: n, height: -n, planes: 1, bits: 32, rest: [0; 6] };
    // SAFETY: `px` holds `size` x `size` 32-bit pixels, as `info` says.
    unsafe { SetDIBitsToDevice(hdc, x, (strip_h - n) / 2, size, size, 0, 0, 0, size, px.as_ptr().cast(), &info, 0) };
    n
}

fn draw_popup(hdc: Hdc, w: i32, h: i32, layout: &PopupLayout, fonts: &Fonts, hovered: Option<usize>) {
    let dpi = layout.dpi;
    let margin_x = scale_px(ROW_MARGIN_X_LOGICAL, dpi);
    let item_radius = scale_px(ITEM_RADIUS_LOGICAL, dpi);
    let hdr_h = layout.header_height;

    // 1. Card background.
    fill_rect(hdc, Rect { left: 0, top: 0, right: w, bottom: h }, palette::BG_CARD);

    // 2. Header strip + bottom hairline.
    fill_rect(hdc, Rect { left: 0, top: 0, right: w, bottom: hdr_h }, palette::BG_HEADER);
    draw_line(hdc, 0, hdr_h - 1, w, hdr_h - 1, palette::SEPARATOR);

    // Hearth's emblem, as on the taskbar and in the window.
    let badge_x = scale_px(12, dpi);
    let badge_s = draw_emblem(hdc, badge_x, hdr_h, scale_px(20, dpi), palette::BG_HEADER);

    // Right-aligned compact status badge (dot + text).
    let status_pad_r = scale_px(12, dpi);
    let status_dot_d = scale_px(6, dpi);
    let status_w = measure_text_width(hdc, &layout.status_text, fonts.heading);
    let status_text_r = w - status_pad_r;
    let status_text_l = status_text_r - status_w;
    let status_dot_x = status_text_l - scale_px(6, dpi) - status_dot_d;
    let status_dot_y = (hdr_h - status_dot_d) / 2;

    // Header title ("Hearth"), clipped cleanly before the status dot.
    let title_x = badge_x + badge_s + scale_px(8, dpi);
    let title_r = (status_dot_x - scale_px(8, dpi)).max(title_x);
    draw_text(
        hdc,
        "Hearth",
        Rect { left: title_x, top: 0, right: title_r, bottom: hdr_h },
        fonts.title,
        palette::TEXT_PRIMARY,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
    );

    fill_circle(hdc, status_dot_x, status_dot_y, status_dot_d, layout.status_color);
    draw_text(
        hdc,
        &layout.status_text,
        Rect { left: status_text_l, top: 0, right: status_text_r + 1, bottom: hdr_h },
        fonts.heading,
        layout.status_color,
        DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );

    // 3. Rows.
    let pad_l = scale_px(14, dpi);
    let pad_r = scale_px(14, dpi);
    let dot_d = scale_px(7, dpi);
    let dot_gap = scale_px(8, dpi);
    let pill_h = scale_px(16, dpi);
    let pill_pad_x = scale_px(5, dpi);
    let pill_r = scale_px(4, dpi);
    let pill_gap = scale_px(6, dpi);
    let quota_w = scale_px(QUOTA_BAR_WIDTH_LOGICAL, dpi);
    let quota_h = scale_px(QUOTA_BAR_HEIGHT_LOGICAL, dpi);

    for (idx, row) in layout.rows.iter().enumerate() {
        match row.kind {
            RowKind::Heading => {
                let top = row.y + scale_px(4, dpi);
                draw_text(
                    hdc,
                    &row.text,
                    Rect { left: pad_l, top, right: w - pad_r, bottom: row.y + row.height },
                    fonts.heading,
                    palette::TEXT_HEADING,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
                );
            }
            RowKind::Separator => {
                let cy = row.y + row.height / 2;
                let inset = scale_px(12, dpi);
                draw_line(hdc, inset, cy, w - inset, cy, palette::SEPARATOR);
            }
            RowKind::Note => {
                let text_right = if let Some(pct) = row.quota_pct {
                    let bar_r = w - pad_r;
                    let bar_l = bar_r - quota_w;
                    let bar_t = row.y + (row.height - quota_h) / 2;
                    let bar_rad = (quota_h / 2).max(1);
                    draw_round_rect(hdc, bar_l, bar_t, bar_r, bar_t + quota_h, bar_rad, palette::QUOTA_TRACK, None);
                    if pct > 0 {
                        let fill_w = ((quota_w as u32 * u32::from(pct)) / 100)
                            .max(quota_h as u32)
                            .min(quota_w as u32) as i32;
                        draw_round_rect(
                            hdc,
                            bar_l,
                            bar_t,
                            bar_l + fill_w,
                            bar_t + quota_h,
                            bar_rad,
                            quota_bar_rgb(pct),
                            None,
                        );
                    }
                    bar_l - scale_px(8, dpi)
                } else {
                    w - pad_r
                };
                draw_text(
                    hdc,
                    &row.text,
                    Rect { left: pad_l, top: row.y, right: text_right, bottom: row.y + row.height },
                    fonts.mono,
                    palette::TEXT_SECONDARY,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
                );
            }
            RowKind::Item => {
                let is_quit = matches!(row.action, Some(MenuAction::Quit | MenuAction::QuitAnyway | MenuAction::QuitLetRun));
                let is_hovered = hovered == Some(idx);
                if is_hovered {
                    let fill = if is_quit { palette::DANGER_HOVER } else { palette::HOVER_ROW };
                    draw_round_rect(
                        hdc,
                        margin_x,
                        row.y + 1,
                        w - margin_x,
                        row.y + row.height - 1,
                        item_radius,
                        fill,
                        None,
                    );
                }

                let mut cx = margin_x + scale_px(8, dpi);
                if let Some(dot) = row.dot {
                    let dy = row.y + (row.height - dot_d) / 2;
                    fill_circle(hdc, cx, dy, dot_d, dot_rgb(dot));
                    cx += dot_d + dot_gap;
                }
                if let Some(ref tag) = row.tag {
                    let text_w = measure_text_width(hdc, &tag.label, fonts.badge);
                    let pw = text_w + pill_pad_x * 2;
                    let pt = row.y + (row.height - pill_h) / 2;
                    draw_round_rect(hdc, cx, pt, cx + pw, pt + pill_h, pill_r, tag.bg, None);
                    draw_text(
                        hdc,
                        &tag.label,
                        Rect { left: cx, top: pt, right: cx + pw, bottom: pt + pill_h },
                        fonts.badge,
                        tag.fg,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    );
                    cx += pw + pill_gap;
                }

                let text_color = if is_quit && is_hovered {
                    palette::DANGER_TEXT
                } else {
                    palette::TEXT_PRIMARY
                };
                draw_text(
                    hdc,
                    &row.text,
                    Rect { left: cx, top: row.y, right: w - margin_x - scale_px(8, dpi), bottom: row.y + row.height },
                    fonts.body,
                    text_color,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
                );
            }
        }
    }

    // 4. Crisp 1px outer frame border (visible cleanly on Win10 and reinforces Win11 DWM border).
    stroke_rect(hdc, 0, 0, w, h, palette::BORDER_FRAME);
}

fn fill_rect(hdc: Hdc, rect: Rect, rgb: u32) {
    // SAFETY: brush is created, used for `FillRect`, and immediately deleted.
    unsafe {
        let brush = CreateSolidBrush(palette::to_colorref(rgb));
        if !brush.is_null() {
            FillRect(hdc, &rect, brush);
            DeleteObject(brush);
        }
    }
}

fn stroke_rect(hdc: Hdc, left: i32, top: i32, right: i32, bottom: i32, rgb: u32) {
    // SAFETY: restores previous pen/brush and deletes created pen before returning.
    unsafe {
        let pen = CreatePen(PS_SOLID, 1, palette::to_colorref(rgb));
        if pen.is_null() {
            return;
        }
        let old_pen = SelectObject(hdc, pen);
        let old_brush = SelectObject(hdc, GetStockObject(NULL_BRUSH));
        Rectangle(hdc, left, top, right, bottom);
        SelectObject(hdc, old_brush);
        SelectObject(hdc, old_pen);
        DeleteObject(pen);
    }
}

fn draw_round_rect(
    hdc: Hdc,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    radius: i32,
    fill_rgb: u32,
    border_rgb: Option<u32>,
) {
    // SAFETY: restores previous brush/pen and deletes every created GDI object before returning.
    unsafe {
        let brush = CreateSolidBrush(palette::to_colorref(fill_rgb));
        if brush.is_null() {
            return;
        }
        let own_pen = border_rgb.map(|c| CreatePen(PS_SOLID, 1, palette::to_colorref(c)));
        let pen = match own_pen {
            Some(p) if !p.is_null() => p,
            _ => GetStockObject(NULL_PEN),
        };
        let old_brush = SelectObject(hdc, brush);
        let old_pen = SelectObject(hdc, pen);
        let ellipse = radius * 2;
        RoundRect(hdc, left, top, right, bottom, ellipse, ellipse);
        SelectObject(hdc, old_pen);
        SelectObject(hdc, old_brush);
        if let Some(p) = own_pen {
            if !p.is_null() {
                DeleteObject(p);
            }
        }
        DeleteObject(brush);
    }
}

fn fill_circle(hdc: Hdc, left: i32, top: i32, diameter: i32, rgb: u32) {
    // SAFETY: restores previous brush/pen and deletes both created objects before returning.
    unsafe {
        let colorref = palette::to_colorref(rgb);
        let brush = CreateSolidBrush(colorref);
        let pen = CreatePen(PS_SOLID, 1, colorref);
        if !brush.is_null() && !pen.is_null() {
            let old_brush = SelectObject(hdc, brush);
            let old_pen = SelectObject(hdc, pen);
            Ellipse(hdc, left, top, left + diameter, top + diameter);
            SelectObject(hdc, old_pen);
            SelectObject(hdc, old_brush);
        }
        if !pen.is_null() {
            DeleteObject(pen);
        }
        if !brush.is_null() {
            DeleteObject(brush);
        }
    }
}

fn draw_line(hdc: Hdc, x1: i32, y1: i32, x2: i32, y2: i32, rgb: u32) {
    // SAFETY: restores previous pen and deletes created pen before returning.
    unsafe {
        let pen = CreatePen(PS_SOLID, 1, palette::to_colorref(rgb));
        if pen.is_null() {
            return;
        }
        let old_pen = SelectObject(hdc, pen);
        MoveToEx(hdc, x1, y1, null_mut());
        LineTo(hdc, x2, y2);
        SelectObject(hdc, old_pen);
        DeleteObject(pen);
    }
}

fn draw_text(hdc: Hdc, text: &str, mut rect: Rect, font: Hfont, rgb: u32, flags: u32) {
    let wide = ffi::wide(text);
    // SAFETY: `wide` is NUL-terminated; restores previous font after `DrawTextW`.
    unsafe {
        let old_font = if !font.is_null() { SelectObject(hdc, font) } else { null_mut() };
        SetTextColor(hdc, palette::to_colorref(rgb));
        DrawTextW(hdc, wide.as_ptr(), -1, &mut rect, flags);
        if !old_font.is_null() {
            SelectObject(hdc, old_font);
        }
    }
}

fn measure_text_width(hdc: Hdc, text: &str, font: Hfont) -> i32 {
    if text.is_empty() {
        return 0;
    }
    let wide: Vec<u16> = text.encode_utf16().collect();
    let mut size = Size::default();
    // SAFETY: `wide` holds exact UTF-16 code units without a NUL terminator; restores previous font.
    unsafe {
        let old_font = if !font.is_null() { SelectObject(hdc, font) } else { null_mut() };
        GetTextExtentPoint32W(hdc, wide.as_ptr(), wide.len() as i32, &mut size);
        if !old_font.is_null() {
            SelectObject(hdc, old_font);
        }
    }
    size.cx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn win32_struct_layouts_match_x64_abi() {
        assert_eq!(size_of::<Rect>(), 16);
        assert_eq!(size_of::<Point>(), 8);
        assert_eq!(size_of::<Size>(), 8);
        assert_eq!(size_of::<MonitorInfo>(), 40);
        assert_eq!(size_of::<LogFontW>(), 92);
        #[cfg(target_pointer_width = "64")]
        {
            assert_eq!(size_of::<PaintStruct>(), 72);
            assert_eq!(size_of::<WndClassExW>(), 80);
            assert_eq!(size_of::<TrackMouseEvent>(), 24);
        }
    }
}
