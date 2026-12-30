//! The windows the local pages are drawn in, and the queue of what is asked of them.
//!
//! [`WM_DEV`] goes to a window of its own that nobody sees, and what waits is carried out when it arrives: never inside a
//! call of Hearth's window, and never while the asker holds a lock. Each page has two child windows, as in `hyperpane-web`:
//! the outer one cuts, the inner one holds the page. Out of sight, the outer one has no size and the inner one keeps its
//! own, so the page still draws and a picture of it can be taken.

use super::engine::{crashed, DevEngine, Env, Order, Shared};
use hearth_core::dev_pages::{BlockedPorts, ErrorCode, Fail, TabId};
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use windows::core::{Interface, Result as WebResult};
use windows::Win32::Foundation::RECT as WebRect;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub(super) const WM_DEV: u32 = WM_APP + 42;
/// A message later: the engine tells of the keyboard while it still hands it over.
const WM_TAKE_KEYBOARD: u32 = WM_APP + 43;

/// Of the window that takes the orders.
pub(super) const TIMER_AGAIN: usize = 1;
pub(super) const TIMER_REST: usize = 2;
const TIMER_FIT: usize = 3;
/// While the panel is dragged the page is not told each width.
const FIT_AFTER_MS: u32 = 100;
const SMALLEST_FIT: f64 = 0.05;

/// Where a page goes, in pixels of Hearth's window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Slot {
    /// The place that is kept for it: left, top, width, height.
    pub(crate) place: [i32; 4],
    /// What of that place can be seen.
    pub(crate) seen: [i32; 4],
    /// Pixels for each unit of the page.
    pub(crate) scale: f32,
}

/// How much smaller than its own size a page of `view` is drawn so that all of it fits. Never larger.
pub(super) fn fit(slot: &Slot, view: (u32, u32)) -> f64 {
    let side = |room: i32, own: u32| f64::from(room) / (f64::from(own.max(1)) * f64::from(slot.scale.max(0.1)));
    let fits = side(slot.place[2], view.0).min(side(slot.place[3], view.1));
    // Rounded down: a pixel too wide would be cut off.
    ((fits * 1000.0).floor() / 1000.0).clamp(SMALLEST_FIT, 1.0)
}

/// The size in pixels of a page of `view` drawn `fit` times its size.
fn drawn(view: (u32, u32), fit: f64, scale: f32) -> (i32, i32) {
    let side = |own: u32| ((f64::from(own) * fit * f64::from(scale)).round() as i32).max(1);
    (side(view.0), side(view.1))
}

/// The outer window, in Hearth's, and the inner one's place in it: the page is in the middle of its slot, and what of it
/// lies outside the part that can be seen is cut.
pub(super) fn laid_out(slot: &Slot, (w, h): (i32, i32)) -> ([i32; 4], (i32, i32)) {
    let [x, y, room_w, room_h] = slot.place;
    let (left, top) = (x + ((room_w - w) / 2).max(0), y + ((room_h - h) / 2).max(0));
    let [seen_x, seen_y, seen_w, seen_h] = slot.seen;
    let (from_x, from_y) = (left.max(seen_x), top.max(seen_y));
    let (to_x, to_y) = ((left + w).min(seen_x + seen_w), (top + h).min(seen_y + seen_h));
    ([from_x, from_y, (to_x - from_x).max(0), (to_y - from_y).max(0)], (left - from_x, top - from_y))
}

/// One page's windows and the engine's view in them.
pub(super) struct Tab {
    pub(super) id: TabId,
    outer: HWND,
    pub(super) host_window: HWND,
    /// The window that takes the orders: its timers are the page's too.
    orders: HWND,
    pub(super) controller: RefCell<Option<ICoreWebView2Controller>>,
    pub(super) receivers: RefCell<Vec<ICoreWebView2DevToolsProtocolEventReceiver>>,
    /// What was asked before the view was ready.
    pub(super) pending: RefCell<VecDeque<Order>>,
    pub(super) making: Cell<bool>,
    pub(super) ready: Cell<bool>,
    pub(super) closed: Cell<bool>,
    /// It has shown something: before that it would only be a white area.
    pub(super) seen: Cell<bool>,
    pub(super) asleep: Cell<bool>,
    /// How often it was asked to rest since it was put to sleep.
    pub(super) rests: Cell<u32>,
    pub(super) focused: Cell<bool>,
    /// When an agent last used its mouse or keys.
    pub(super) driven: Cell<Option<Instant>>,
    /// Its own size, not the one it is drawn in.
    pub(super) view: Cell<(u32, u32)>,
    pub(super) fit: Cell<f64>,
    /// The size as it was last ordered, and the other orders about its looks: told again when the engine is lost.
    pub(super) metrics: RefCell<Option<Value>>,
    pub(super) looks: RefCell<Vec<(&'static str, String)>>,
    /// Hearth's ports last sent to `Network.setBlockedURLs`.
    pub(super) guarded: RefCell<Vec<u16>>,
    slot: Cell<Option<Slot>>,
    scale: Cell<f32>,
    /// What the engine was last told of the window: width, height and scale.
    told: Cell<(i32, i32, f32)>,
}

impl Tab {
    fn new(id: TabId, view: (u32, u32), host: &Host) -> Option<Rc<Tab>> {
        let outer = child(host.parent);
        let host_window = if outer.is_null() { outer } else { child(outer) };
        if host_window.is_null() {
            unsafe { DestroyWindow(outer) };
            return None;
        }
        let tab = Tab {
            id,
            outer,
            host_window,
            orders: host.window.get(),
            controller: RefCell::default(),
            receivers: RefCell::default(),
            pending: RefCell::default(),
            making: Cell::new(false),
            ready: Cell::new(false),
            closed: Cell::new(false),
            seen: Cell::new(false),
            asleep: Cell::new(false),
            rests: Cell::new(0),
            focused: Cell::new(false),
            driven: Cell::new(None),
            view: Cell::new(view),
            fit: Cell::new(1.0),
            metrics: RefCell::default(),
            looks: RefCell::default(),
            guarded: RefCell::default(),
            slot: Cell::new(None),
            scale: Cell::new(host.scale),
            told: Cell::new((0, 0, 0.0)),
        };
        tab.lay_out();
        Some(Rc::new(tab))
    }

    pub(super) fn controller(&self) -> Option<ICoreWebView2Controller> {
        self.controller.borrow().clone()
    }

    pub(super) fn web(&self) -> Option<ICoreWebView2> {
        self.controller().and_then(|c| unsafe { c.CoreWebView2() }.ok())
    }

    pub(super) fn next_pending(&self) -> Option<Order> {
        self.pending.borrow_mut().pop_front()
    }

    pub(super) fn on_screen(&self) -> bool {
        self.slot.get().is_some()
    }

    /// Draws it in `slot`, or keeps it out of sight. True: it had the keyboard and is not seen any more.
    fn put(&self, slot: Option<Slot>) -> bool {
        let before = self.slot.replace(slot);
        if before == slot {
            return false;
        }
        if let Some(slot) = slot {
            if before.is_none_or(|b| b.scale != slot.scale) {
                self.scale.set(slot.scale);
                if self.fit_now() {
                    self.tell_size();
                }
            } else if fit(&slot, self.view.get()) != self.fit.get() {
                unsafe { SetTimer(self.orders, TIMER_FIT, FIT_AFTER_MS, None) };
            }
        }
        self.lay_out();
        slot.is_none() && self.focused.get()
    }

    /// Works out how much smaller it is drawn. Out of sight it stays as it was. True: that changed.
    pub(super) fn fit_now(&self) -> bool {
        let Some(slot) = self.slot.get() else { return false };
        let fits = fit(&slot, self.view.get());
        self.fit.replace(fits) != fits
    }

    /// Puts its windows where they belong now.
    pub(super) fn lay_out(&self) {
        let size = drawn(self.view.get(), self.fit.get(), self.scale.get());
        let ([x, y, w, h], (left, top)) = match self.slot.get().filter(|_| self.seen.get()) {
            Some(slot) => laid_out(&slot, size),
            None => ([0; 4], (0, 0)),
        };
        unsafe {
            let how = SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOCOPYBITS;
            SetWindowPos(self.host_window, std::ptr::null_mut(), left, top, size.0, size.1, how);
            SetWindowPos(self.outer, std::ptr::null_mut(), x, y, w, h, how);
        }
        let _ = self.resize();
    }

    /// Tells the engine how large the inner window is, when it does not know.
    pub(super) fn resize(&self) -> WebResult<()> {
        let Some(c) = self.controller() else { return Ok(()) };
        let (w, h) = drawn(self.view.get(), self.fit.get(), self.scale.get());
        let now = (w, h, self.scale.get());
        if self.told.replace(now) == now {
            return Ok(());
        }
        unsafe {
            c.cast::<ICoreWebView2Controller3>()?.SetRasterizationScale(f64::from(now.2))?;
            c.SetBounds(WebRect { left: 0, top: 0, right: w, bottom: h })
        }
    }

    /// Lets go of the engine's view. The windows stay for another one.
    pub(super) fn end_view(&self) {
        self.ready.set(false);
        self.making.set(false);
        self.seen.set(false);
        self.focused.set(false);
        self.told.set((0, 0, 0.0));
        self.guarded.borrow_mut().clear();
        // The engine's handlers hold this page: letting go of them breaks the circle.
        drop(self.receivers.take());
        let c = self.controller.take();
        if let Some(c) = c {
            // Best-effort cleanup of this tab's private profile folder so old profiles do not pile up on disk.
            if let Ok(web) = unsafe { c.CoreWebView2() } {
                let _ = unsafe {
                    web.cast::<ICoreWebView2_13>()
                        .and_then(|w| w.Profile())
                        .and_then(|p| p.cast::<ICoreWebView2Profile8>())
                        .and_then(|p| p.Delete())
                };
            }
            let _ = unsafe { c.Close() };
        }
        self.lay_out();
    }

    fn end(&self) {
        self.closed.set(true);
        self.pending.borrow_mut().clear();
        self.slot.set(None);
        self.end_view();
        unsafe { DestroyWindow(self.outer) };
    }
}

/// The window's side of the engine. All of it lives on the window's thread.
pub(super) struct Host {
    pub(super) shared: Arc<Shared>,
    pub(super) parent: HWND,
    /// Takes the orders.
    pub(super) window: Cell<HWND>,
    scale: f32,
    pub(super) folder: PathBuf,
    pub(super) dark: bool,
    pub(super) env: RefCell<Env>,
    /// Counts the engine's starts: what an earlier one still answers is not wanted.
    pub(super) run: Cell<u32>,
    pub(super) tries: Cell<u32>,
    tabs: RefCell<Vec<Rc<Tab>>>,
    shown: RefCell<Option<(TabId, Slot)>>,
    working: Cell<bool>,
}

impl Host {
    pub(super) fn all(&self) -> Vec<Rc<Tab>> {
        self.tabs.borrow().clone()
    }

    fn tab(&self, id: &TabId) -> Option<Rc<Tab>> {
        self.tabs.borrow().iter().find(|t| t.id == *id).cloned()
    }

    pub(super) fn timer(&self, id: usize, after_ms: u32) {
        unsafe { SetTimer(self.window.get(), id, after_ms, None) };
    }

    pub(super) fn give_keyboard_back(&self) {
        unsafe { PostMessageW(self.window.get(), WM_TAKE_KEYBOARD, 0, 0) };
    }

    /// Carries out what waits, in the order it was asked for.
    fn work_off(self: &Rc<Self>) {
        self.shared.looks();
        // WebView2 may let messages through while it is called: the one that is at it takes those orders too.
        if self.working.replace(true) {
            return;
        }
        while let Some(order) = self.shared.next() {
            self.carry_out(order);
        }
        self.working.set(false);
        for tab in self.all() {
            if tab.ready.get() {
                self.sync_blocked_urls(&tab);
            }
        }
    }

    fn carry_out(self: &Rc<Self>, order: Order) {
        match order {
            Order::Open { tab, view } => match Tab::new(tab.clone(), (view.width, view.height), self) {
                Some(new) => {
                    self.tabs.borrow_mut().push(new.clone());
                    self.begin(&new);
                    self.follow();
                }
                None => {
                    self.shared.breaks(&tab, &Fail::new(ErrorCode::Engine, "Windows has no room for another page now."));
                }
            },
            Order::Close(tab) => self.close(&tab),
            Order::Lost { run } => {
                // Told by each page of it; after the first there may be a new engine already.
                if run == self.run.get() {
                    self.end_engine();
                    for tab in self.all() {
                        if tab.focused.get() {
                            self.give_keyboard_back();
                        }
                        tab.end_view();
                        self.shared.breaks(&tab.id, &crashed());
                    }
                }
            }
            order => {
                let Some(tab) = order.tab().and_then(|t| self.tab(t)) else { return };
                if tab.ready.get() {
                    self.work(&tab, order);
                    return;
                }
                // A page that could not be made is tried again only when it is sent somewhere.
                let again = matches!(order, Order::Go { .. });
                tab.pending.borrow_mut().push_back(order);
                if again {
                    self.begin(&tab);
                }
            }
        }
    }

    fn close(&self, id: &TabId) {
        let Some(tab) = self.tab(id) else { return };
        self.tabs.borrow_mut().retain(|t| t.id != *id);
        if tab.focused.get() {
            self.give_keyboard_back();
        }
        tab.end();
        if self.tabs.borrow().is_empty() {
            unsafe { KillTimer(self.window.get(), TIMER_AGAIN) };
            self.tries.set(0);
            self.end_engine();
        }
    }

    /// Puts every page where [`DevHost::show`] last said.
    fn follow(&self) {
        let shown = self.shown.borrow().clone();
        for tab in self.all() {
            let slot = shown.as_ref().filter(|(id, _)| *id == tab.id).map(|(_, slot)| *slot);
            if tab.put(slot) {
                self.give_keyboard_back();
            }
        }
    }

    fn on_timer(self: &Rc<Self>, id: usize) {
        unsafe { KillTimer(self.window.get(), id) };
        match id {
            TIMER_AGAIN if !self.all().is_empty() && matches!(*self.env.borrow(), Env::Ended) => self.start_engine(),
            TIMER_REST => self.rest_again(),
            TIMER_FIT => {
                for tab in self.all() {
                    if tab.fit_now() {
                        tab.lay_out();
                        tab.tell_size();
                    }
                }
            }
            _ => {}
        }
    }
}

/// The local pages' windows, on the thread that made them. Dropped, it closes them all and the engine ends.
pub(crate) struct DevHost {
    host: Rc<Host>,
}

impl DevHost {
    /// `parent` is the window the pages are drawn in and `scale` its pixels for each unit. `folder` is where the engine keeps
    /// its own files; the pages leave nothing there. `notify` is called, from this thread, when a page has news.
    pub(crate) fn new(parent: isize, scale: f32, folder: PathBuf, blocked: BlockedPorts, dark: bool, notify: Box<dyn Fn() + Send + Sync>) -> Result<DevHost, String> {
        let host = Rc::new(Host {
            shared: Arc::new(Shared::new(blocked, notify)),
            parent: parent as HWND,
            window: Cell::new(std::ptr::null_mut()),
            scale,
            folder,
            dark,
            env: RefCell::new(Env::Ended),
            run: Cell::new(0),
            tries: Cell::new(0),
            tabs: RefCell::default(),
            shown: RefCell::default(),
            working: Cell::new(false),
        });
        let window = make_window("HearthDevOrders", Some(orders_proc), HWND_MESSAGE, 0, 0);
        if window.is_null() {
            return Err("Windows did not make the window for local pages.".into());
        }
        host.window.set(window);
        host.shared.opens(window);
        // The window keeps the host until `drop` takes it back.
        unsafe { SetWindowLongPtrW(window, GWLP_USERDATA, Rc::into_raw(host.clone()) as isize) };
        Ok(DevHost { host })
    }

    pub(crate) fn engine(&self) -> Arc<DevEngine> {
        Arc::new(DevEngine(self.host.shared.clone()))
    }

    /// Shows this page there and no other. `None`: none is seen.
    pub(crate) fn show(&self, page: Option<(TabId, Slot)>) {
        if *self.host.shown.borrow() != page {
            *self.host.shown.borrow_mut() = page;
            self.host.follow();
        }
    }

    /// The window looks at the pages now; what they do from here on is told again.
    pub(crate) fn news_taken(&self) {
        self.host.shared.news_taken();
    }

    #[cfg(test)]
    pub(super) fn has_engine(&self) -> bool {
        !matches!(*self.host.env.borrow(), Env::Ended)
    }

    #[cfg(test)]
    pub(super) fn is_suspended(&self, id: &TabId) -> bool {
        let mut sleeps = windows::core::BOOL(0);
        let web = self.host.tab(id).and_then(|t| t.web()).and_then(|w| w.cast::<ICoreWebView2_3>().ok());
        web.is_some_and(|w| unsafe { w.IsSuspended(&mut sleeps) }.is_ok()) && sleeps.as_bool()
    }

    /// The engine's processes.
    #[cfg(test)]
    pub(super) fn processes(&self) -> Vec<u32> {
        let env = match &*self.host.env.borrow() {
            Env::Runs(env) => env.clone(),
            _ => return Vec::new(),
        };
        let mut all = Vec::new();
        let _: WebResult<()> = (|| unsafe {
            let list = env.cast::<ICoreWebView2Environment8>()?.GetProcessInfos()?;
            let mut count = 0;
            list.Count(&mut count)?;
            for at in 0..count {
                let mut pid = 0;
                list.GetValueAtIndex(at)?.ProcessId(&mut pid)?;
                all.push(pid as u32);
            }
            Ok(())
        })();
        all
    }
}

impl Drop for DevHost {
    fn drop(&mut self) {
        let host = &self.host;
        host.shared.closes();
        for tab in host.all() {
            host.close(&tab.id);
        }
        host.end_engine();
        let window = host.window.replace(std::ptr::null_mut());
        unsafe {
            let kept = SetWindowLongPtrW(window, GWLP_USERDATA, 0) as *const Host;
            if !kept.is_null() {
                drop(Rc::from_raw(kept));
            }
            DestroyWindow(window);
        }
    }
}

type Proc = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;

unsafe extern "system" fn orders_proc(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let kept = GetWindowLongPtrW(window, GWLP_USERDATA) as *const Host;
    if kept.is_null() || !matches!(message, WM_DEV | WM_TAKE_KEYBOARD | WM_TIMER) {
        return DefWindowProcW(window, message, w, l);
    }
    // Its own hold on the host: the window may be closed from inside.
    Rc::increment_strong_count(kept);
    let host = Rc::from_raw(kept);
    match message {
        WM_DEV => host.work_off(),
        WM_TIMER => host.on_timer(w),
        _ => {
            SetFocus(host.parent);
        }
    }
    0
}

unsafe extern "system" fn page_proc(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // The page draws all of it.
    if message == WM_ERASEBKGND {
        return 1;
    }
    DefWindowProcW(window, message, w, l)
}

fn child(parent: HWND) -> HWND {
    make_window("HearthDevPage", Some(page_proc), parent, WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS | WS_VISIBLE, WS_EX_NOPARENTNOTIFY)
}

fn make_window(class: &str, answers: Option<Proc>, parent: HWND, style: WINDOW_STYLE, more: WINDOW_EX_STYLE) -> HWND {
    let class: Vec<u16> = class.encode_utf16().chain([0]).collect();
    let none = std::ptr::null_mut();
    unsafe {
        let kind = WNDCLASSW { lpfnWndProc: answers, lpszClassName: class.as_ptr(), ..std::mem::zeroed() };
        // Fails when it is already there, which is fine.
        RegisterClassW(&kind);
        CreateWindowExW(more, class.as_ptr(), std::ptr::null(), style, 0, 0, 0, 0, parent, none, none, std::ptr::null())
    }
}
