//! The browser behind the local pages: what [`Engine`] asks for from any thread, and WebView2's side of it on the window's.
//!
//! An order goes into a queue and the window's thread carries it out ([`super::host`]). Only [`Engine::cdp`] waits for the
//! answer. What a page shows, writes and is kept from is noted here as WebView2 tells it, so reading it waits for nobody.
//!
//! Two walls keep a page on this PC. [`SWITCHES`] stop every connection to another address, whoever makes it. The handlers in
//! [`lock_all`] stop pages and frames from going there, and requests to Hearth's own ports.

use super::host::{Host, Tab, TIMER_AGAIN, TIMER_REST};
use hearth_core::dev_pages::{BlockedPorts, ConsoleEvent, Engine, ErrorCode, Fail, Load, LocalUrl, PageNow, TabId, Viewport, Waiting};
use hyperpane_web::Failure;
use serde_json::{json, Value};
use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
// `webview2_com` has one of its own.
use std::result::Result;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::*;
use windows::core::{w, Error, Interface, Result as WebResult, BOOL, HRESULT, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, E_FAIL, E_NOINTERFACE, HWND as WebHwnd};
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, IStream, COINIT_APARTMENTTHREADED};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// The same as for websites (`hyperpane-web`): an old engine takes some of the locks without a word and does not know them.
pub(super) const NEEDS: &str = "145.0.3800.47";

/// Everything goes to a proxy that is not there, except the three names of this PC. `<-loopback>` comes first: without it the
/// engine's own list also lets `169.254.*`, `[fe80::]` and `*.localhost` around the proxy. A window that is covered still
/// draws, or there would be no picture of a page out of sight.
const SWITCHES: &str = "--proxy-server=http://127.0.0.1:1 --proxy-bypass-list=<-loopback>;localhost;127.0.0.1;[::1] \
--host-resolver-rules=\"MAP * ~NOTFOUND, EXCLUDE localhost, EXCLUDE 127.0.0.1, EXCLUDE ::1, EXCLUDE [::1]\" --disable-quic \
--force-webrtc-ip-handling-policy=disable_non_proxied_udp --webrtc-ip-handling-policy=disable_non_proxied_udp \
--disable-background-networking --disable-component-update --disable-domain-reliability --disable-sync --no-pings \
--dns-prefetch-disable --disable-features=CalculateNativeWinOcclusion";

/// Runs in every document before the page's own programs: no print dialog, which can save files, and no window to choose a
/// file. The protocol's own way to stop those (`Page.setInterceptFileChooserDialog`) is asked for too, but is only known to
/// hold after `Page.enable`, which stays off: from then on the browser would wait for this side to close every dialog.
const GUARD: &str = "(() => {
  const DOMEx = DOMException;
  const reject = Promise.reject.bind(Promise);
  const refused = () => reject(new DOMEx('Not allowed here', 'AbortError'));
  const proto = HTMLInputElement.prototype;
  const typeGet = Object.getOwnPropertyDescriptor(proto, 'type')?.get;
  const composedPath = Event.prototype.composedPath;
  const prevent = Event.prototype.preventDefault;
  const call = Function.prototype.call;
  const apply = Function.prototype.apply;
  const isFile = e => {
    try { return Boolean(e && typeGet && call.call(typeGet, e) === 'file'); } catch { return false; }
  };
  Object.defineProperty(window, 'print', { value: () => {}, configurable: false, writable: false });
  for (const name of ['showOpenFilePicker', 'showSaveFilePicker', 'showDirectoryPicker']) {
    if (name in window) Object.defineProperty(window, name, { value: refused, configurable: false, writable: false });
  }
  for (const name of ['click', 'showPicker']) {
    const own = proto[name];
    if (own) Object.defineProperty(proto, name, {
      value: function (...a) { return isFile(this) ? undefined : apply.call(own, this, a); },
      configurable: false,
      writable: false,
    });
  }
  addEventListener('click', e => {
    const first = call.call(composedPath, e)[0];
    if (isFile(first)) call.call(prevent, e);
  }, true);
})();";

/// What every page is told before anything else, in this order.
const FIRST_CALLS: [(&str, &str); 6] = [
    ("Page.setInterceptFileChooserDialog", "{\"enabled\":true,\"cancel\":true}"),
    ("Network.enable", "{}"),
    ("Runtime.enable", "{}"),
    ("Log.enable", "{}"),
    ("DOM.enable", "{}"),
    // A page out of sight behaves as if it had the keyboard, without taking it from anyone.
    ("Emulation.setFocusEmulationEnabled", "{\"enabled\":true}"),
];
const CONSOLE_EVENTS: [&str; 3] = ["Runtime.consoleAPICalled", "Runtime.exceptionThrown", "Log.entryAdded"];
const METRICS: &str = "Emulation.setDeviceMetricsOverride";

/// An engine that used the same folder is still ending.
const STATE_INVALID: HRESULT = HRESULT(0x8007139Fu32 as i32);
const AGAIN_AFTER_MS: u32 = 300;
const TRIES: u32 = 20;
const REST_AGAIN_AFTER_MS: u32 = 5_000;
const REST_TRIES: u32 = 3;
/// A page that takes the keyboard this soon after an agent used it did so because of the agent.
const DRIVEN_FOR: Duration = Duration::from_secs(1);

const NOT_HERE: &str = "it leads to a place that may not be opened here";

fn no_tab() -> Fail {
    Fail::new(ErrorCode::NoTab, "There is no such page. It may have been closed.")
}

pub(super) fn crashed() -> Fail {
    Fail::new(ErrorCode::Crashed, "The page stopped working. Open it again.")
}

fn engine_fail(say: impl Into<String>) -> Fail {
    Fail::new(ErrorCode::Engine, say)
}

/// What the window's thread is asked to do.
pub(super) enum Order {
    Open { tab: TabId, view: Viewport },
    Go { tab: TabId, url: String },
    Wake(TabId),
    Sleep(TabId),
    Close(TabId),
    Cdp { tab: TabId, method: &'static str, params: Value, call: u64 },
    /// The engine's main process, of the start with this number, is gone.
    Lost { run: u32 },
}

impl Order {
    pub(super) fn tab(&self) -> Option<&TabId> {
        match self {
            Order::Open { tab, .. } | Order::Go { tab, .. } | Order::Cdp { tab, .. } => Some(tab),
            Order::Wake(tab) | Order::Sleep(tab) | Order::Close(tab) => Some(tab),
            Order::Lost { .. } => None,
        }
    }
}

type Answer = Result<String, Fail>;

/// How a load ended.
#[derive(Debug, PartialEq)]
pub(super) enum End {
    There,
    Stopped,
    Failed(String),
}

/// What is known of a page without asking anyone.
pub(super) struct Known {
    pub(super) now: PageNow,
    waiting: Waiting,
    /// Those that wait for an answer of the protocol.
    calls: HashMap<u64, SyncSender<Answer>>,
    /// Why nothing can be asked of it, until it is sent somewhere again.
    broken: Option<Fail>,
    /// The load that runs, by the engine's number for it.
    going: Option<u64>,
    /// It was asked for by [`Engine::go`], not by the page.
    ordered: bool,
}

impl Default for Known {
    fn default() -> Known {
        let now = PageNow { generation: 0, url: String::new(), title: String::new(), load: Load::Done };
        Known { now, waiting: Waiting::default(), calls: HashMap::new(), broken: None, going: None, ordered: false }
    }
}

impl Known {
    /// It is about to be sent to `url`. A load that still runs no longer counts.
    pub(super) fn sent(&mut self, url: &str) {
        (self.broken, self.going, self.ordered) = (None, None, true);
        (self.now.load, self.now.url) = (Load::Loading, url.to_string());
    }

    pub(super) fn starts(&mut self, id: u64) {
        (self.going, self.now.load) = (Some(id), Load::Loading);
    }

    /// The load `id` was stopped because of where it goes. A page that only tried to leave stays as it is.
    pub(super) fn refused(&mut self, id: u64) {
        if self.going == Some(id) || (self.going.is_none() && self.now.load == Load::Loading) {
            self.fail(NOT_HERE);
        }
    }

    pub(super) fn fail(&mut self, why: &str) {
        (self.going, self.ordered, self.now.load) = (None, false, Load::Failed(why.to_string()));
    }

    /// The page asked not to be left, and that was not answered, so the engine does not leave it.
    fn stays(&mut self) {
        if self.ordered && self.going.is_none() {
            self.fail("the page asked to stay open. Close it and open a new one");
        }
    }

    pub(super) fn new_document(&mut self) {
        self.now.generation += 1;
        self.now.title.clear();
    }

    /// Its address is another one now. Inside one document that is all there is to a load.
    pub(super) fn moved(&mut self, url: &str, new_document: bool) {
        if !url.is_empty() && url != "about:blank" {
            self.now.url = url.to_string();
        }
        if !new_document && self.going.is_none() && self.now.load == Load::Loading {
            (self.ordered, self.now.load) = (false, Load::Done);
        }
    }

    pub(super) fn ended(&mut self, id: u64, how: End) {
        // Refused, or another one runs already.
        if self.going != Some(id) {
            return;
        }
        let ordered = std::mem::take(&mut self.ordered);
        self.going = None;
        self.now.load = match how {
            End::Failed(why) => Load::Failed(why),
            End::Stopped if ordered => Load::Failed("it was stopped, or its server sent no page".into()),
            _ => Load::Done,
        };
    }
}

/// What the threads that ask and the window's thread share. No lock of it is ever held while WebView2 is called.
pub(super) struct Shared {
    /// Where [`WM_DEV`](super::host::WM_DEV) goes; 0 once the window is closing.
    window: AtomicIsize,
    /// It is on its way already.
    posted: AtomicBool,
    queue: Mutex<VecDeque<Order>>,
    known: Mutex<HashMap<TabId, Known>>,
    calls: AtomicU64,
    pub(super) blocked: BlockedPorts,
    /// The window was told that there is news, and has not looked yet.
    told: AtomicBool,
    notify: Box<dyn Fn() + Send + Sync>,
}

fn locked<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    pub(super) fn new(blocked: BlockedPorts, notify: Box<dyn Fn() + Send + Sync>) -> Shared {
        Shared {
            window: AtomicIsize::new(0),
            posted: AtomicBool::new(false),
            queue: Mutex::default(),
            known: Mutex::default(),
            calls: AtomicU64::new(1),
            blocked,
            told: AtomicBool::new(false),
            notify,
        }
    }

    pub(super) fn opens(&self, window: HWND) {
        self.window.store(window as isize, Ordering::SeqCst);
    }

    /// The window closes: whoever waits is answered, and nothing new is taken.
    pub(super) fn closes(&self) {
        self.window.store(0, Ordering::SeqCst);
        locked(&self.queue).clear();
        // Those who wait learn of it because nobody can answer them any more.
        locked(&self.known).clear();
    }

    pub(super) fn order(&self, order: Order) -> Result<(), Fail> {
        let window = self.window.load(Ordering::SeqCst);
        if window == 0 {
            return Err(engine_fail("Hearth's window is closing."));
        }
        locked(&self.queue).push_back(order);
        if !self.posted.swap(true, Ordering::SeqCst) && unsafe { PostMessageW(window as HWND, super::host::WM_DEV, 0, 0) } == 0 {
            // The next order tries again.
            self.posted.store(false, Ordering::SeqCst);
        }
        Ok(())
    }

    /// The window looks at the queue now: what comes after this has to be told again.
    pub(super) fn looks(&self) {
        self.posted.store(false, Ordering::SeqCst);
    }

    pub(super) fn next(&self) -> Option<Order> {
        locked(&self.queue).pop_front()
    }

    pub(super) fn with<T>(&self, tab: &TabId, what: impl FnOnce(&mut Known) -> T) -> Result<T, Fail> {
        locked(&self.known).get_mut(tab).map(what).ok_or_else(no_tab)
    }

    /// The same, for what the window shows.
    pub(super) fn learn(&self, tab: &TabId, what: impl FnOnce(&mut Known)) {
        if self.with(tab, what).is_ok() {
            self.news();
        }
    }

    fn news(&self) {
        if !self.told.swap(true, Ordering::SeqCst) {
            (self.notify)();
        }
    }

    pub(super) fn news_taken(&self) {
        self.told.store(false, Ordering::SeqCst);
    }

    /// Whoever asked has not given up.
    pub(super) fn is_awaited(&self, tab: &TabId, call: u64) -> bool {
        self.with(tab, |k| k.calls.contains_key(&call)).unwrap_or(false)
    }

    fn answer(&self, tab: &TabId, call: u64, answer: Answer) {
        if let Ok(Some(asker)) = self.with(tab, |k| k.calls.remove(&call)) {
            let _ = asker.try_send(answer);
        }
    }

    /// Nothing can be asked of the page any more, for this reason.
    pub(super) fn breaks(&self, tab: &TabId, why: &Fail) {
        self.learn(tab, |k| {
            k.calls.drain().for_each(|(_, asker)| drop(asker.try_send(Err(why.clone()))));
            k.fail(why.say.trim_end_matches('.'));
            k.broken = Some(why.clone());
        });
    }
}

/// The browser as `hearth-core` knows it. The window's side is `DevHost`.
pub(crate) struct DevEngine(pub(super) Arc<Shared>);

impl Engine for DevEngine {
    fn open(&self, tab: &TabId, viewport: Viewport) -> Result<(), Fail> {
        locked(&self.0.known).insert(tab.clone(), Known::default());
        let ordered = self.0.order(Order::Open { tab: tab.clone(), view: viewport });
        if ordered.is_err() {
            locked(&self.0.known).remove(tab);
        }
        ordered
    }

    fn go(&self, tab: &TabId, url: &LocalUrl) -> Result<(), Fail> {
        self.0.with(tab, |k| k.sent(url.as_str()))?;
        self.0.order(Order::Go { tab: tab.clone(), url: url.as_str().to_string() })
    }

    fn wake(&self, tab: &TabId) -> Result<(), Fail> {
        self.0.with(tab, |_| ())?;
        self.0.order(Order::Wake(tab.clone()))
    }

    fn sleep(&self, tab: &TabId) -> Result<(), Fail> {
        self.0.with(tab, |_| ())?;
        self.0.order(Order::Sleep(tab.clone()))
    }

    fn close(&self, tab: &TabId) {
        let Some(known) = locked(&self.0.known).remove(tab) else { return };
        for asker in known.calls.into_values() {
            let _ = asker.try_send(Err(no_tab()));
        }
        let _ = self.0.order(Order::Close(tab.clone()));
    }

    fn cdp(&self, tab: &TabId, method: &'static str, params: Value, within: Duration) -> Result<String, Fail> {
        let (asker, answered) = sync_channel(1);
        let call = self.0.calls.fetch_add(1, Ordering::Relaxed);
        self.0.with(tab, |k| match &k.broken {
            Some(why) => Err(why.clone()),
            None => {
                k.calls.insert(call, asker);
                Ok(())
            }
        })??;
        self.0.order(Order::Cdp { tab: tab.clone(), method, params, call })?;
        match answered.recv_timeout(within) {
            Ok(answer) => answer,
            Err(RecvTimeoutError::Timeout) => {
                // Not carried out later, when nobody expects it.
                let _ = self.0.with(tab, |k| k.calls.remove(&call));
                Err(Fail::new(ErrorCode::Timeout, "The page did not answer in time. It may be busy: try again in a moment."))
            }
            Err(RecvTimeoutError::Disconnected) => Err(crashed()),
        }
    }

    fn page(&self, tab: &TabId) -> Result<PageNow, Fail> {
        self.0.with(tab, |k| k.now.clone())
    }

    fn drain_console(&self, tab: &TabId) -> Vec<ConsoleEvent> {
        self.0.with(tab, |k| k.waiting.drain_console()).unwrap_or_default()
    }

    fn drain_blocked(&self, tab: &TabId) -> Vec<String> {
        self.0.with(tab, |k| k.waiting.drain_blocked()).unwrap_or_default()
    }
}

// ---- Pure ----

/// The host of an address as the engine writes it, and its port.
pub(super) fn place_of(address: &str) -> Option<(&str, u16)> {
    let (scheme, rest) = address.split_once("://")?;
    let place = rest.split(['/', '?', '#']).next()?;
    let place = place.rsplit_once('@').map_or(place, |(_, p)| p);
    let host_end = if place.starts_with('[') { place.find(']')? + 1 } else { place.find(':').unwrap_or(place.len()) };
    let (host, port) = place.split_at(host_end);
    let usual = if matches!(scheme, "https" | "wss") { 443 } else { 80 };
    let port = port.strip_prefix(':').map_or(Some(usual), |p| p.parse().ok())?;
    (!host.is_empty()).then_some((host, port))
}

fn is_this_pc(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "[::1]")
}

/// The place that a line of the browser's log says was not reached because of [`SWITCHES`].
pub(super) fn kept_from(params: &str) -> Option<String> {
    if !["ERR_PROXY_CONNECTION_FAILED", "ERR_NAME_NOT_RESOLVED"].iter().any(|e| params.contains(e)) {
        return None;
    }
    let told: Value = serde_json::from_str(params).ok()?;
    let entry = &told["entry"];
    // Of a WebSocket only the text tells the address, between quotes.
    let in_text = || entry["text"].as_str()?.split('\'').find(|part| part.starts_with("ws"));
    let (host, _) = place_of(entry["url"].as_str().filter(|u| !u.is_empty()).or_else(in_text)?)?;
    (!is_this_pc(host)).then(|| host.to_string())
}

/// Returns who was denied when a page's subresource request may not leave the browser; `None` when allowed.
/// Fails closed: only page-local schemes (`about:`, `data:`, `blob:`) and plain `http://` to the three allowed loopback
/// names on non-blocked ports pass.
pub(super) fn denied_resource(uri: &str, blocked: &[u16]) -> Option<String> {
    let page_local = ["about:", "data:", "blob:"].iter().any(|p| uri.get(..p.len()).is_some_and(|head| head.eq_ignore_ascii_case(p)));
    if page_local {
        return None;
    }
    let is_http = uri.get(..7).is_some_and(|head| head.eq_ignore_ascii_case("http://"));
    match place_of(uri) {
        Some((host, port)) if is_http && is_this_pc(host) && !blocked.contains(&port) => None,
        Some((host, port)) if is_this_pc(host) => Some(format!("{host}:{port}")),
        Some((host, _)) => Some(host.to_string()),
        None => Some(uri.chars().take(80).collect()),
    }
}

/// URL patterns for CDP `Network.setBlockedURLs` and `Fetch.enable` covering every blocked Hearth port
/// (`http`, `https`, `ws`, `wss` across documents, iframes, fetches, images, and WebSockets).
fn blocked_url_patterns(ports: &[u16]) -> Vec<String> {
    let mut out = Vec::with_capacity(ports.len() * 6);
    for &port in ports {
        for host in ["localhost", "127.0.0.1", "[::1]"] {
            out.push(format!("*://{host}:{port}/*"));
            if port == 80 {
                out.push(format!("http://{host}/*"));
                out.push(format!("ws://{host}/*"));
            } else if port == 443 {
                out.push(format!("https://{host}/*"));
                out.push(format!("wss://{host}/*"));
            }
        }
    }
    out
}

/// The protocol's answer. When it refuses, its own words are in the JSON (redacted of secrets).
pub(super) fn answer_of(done: WebResult<()>, said: String) -> Answer {
    let Err(e) = done else { return Ok(said) };
    let told: Value = serde_json::from_str(&said).unwrap_or_default();
    let words = told["message"].as_str().or(told["error"]["message"].as_str());
    let raw = match words {
        Some(words) => words.to_string(),
        None if !said.trim().is_empty() => said,
        None => e.message(),
    };
    Err(engine_fail(hearth_core::dev_pages::hide_secrets(&raw)))
}

/// An order for the mouse or a finger, for a page that is drawn `fit` times its size: the engine takes the place on the
/// window, the orders name the one on the page. How far a wheel turns stays as it is.
pub(super) fn fitted(mut params: Value, fit: f64) -> Value {
    fn scale(at: &mut Value, fit: f64) {
        for side in ["x", "y"] {
            if let Some(n) = at[side].as_f64() {
                at[side] = json!(n * fit);
            }
        }
    }
    scale(&mut params, fit);
    if let Some(points) = params.get_mut("touchPoints").and_then(Value::as_array_mut) {
        points.iter_mut().for_each(|p| scale(p, fit));
    }
    params
}

/// No other page has this name while the engine runs, nor has one of another Hearth window that shares its folder: pages
/// with one name would share their cookies, and cookies do not tell ports apart.
pub(super) fn profile(tab: &TabId) -> String {
    let id: String = tab.0.chars().filter(char::is_ascii_alphanumeric).take(24).collect();
    format!("t-{}-{id}", std::process::id())
}

/// Keys that are Hearth's while a page has the keyboard: those that neither type nor edit text.
fn is_hearths(key: VIRTUAL_KEY, ctrl: bool, alt: bool) -> bool {
    match key {
        VK_ESCAPE | VK_F1..=VK_F24 => true,
        // A, C, V, X, Y, Z.
        0x41 | 0x43 | 0x56 | 0x58..=0x5A => alt && !ctrl,
        // The rest of the letters, the digits, and - = , . /
        0x30..=0x39 | 0x42..=0x57 | VK_OEM_PLUS..=VK_OEM_2 => ctrl != alt,
        _ => false,
    }
}

fn older(found: &str, needs: &str) -> bool {
    let parts = |v: &str| -> Vec<u32> { v.split(' ').next().unwrap_or("").split('.').map(|n| n.parse().unwrap_or(0)).collect() };
    parts(found) < parts(needs)
}

fn in_words(status: COREWEBVIEW2_WEB_ERROR_STATUS) -> String {
    match status {
        COREWEBVIEW2_WEB_ERROR_STATUS_CANNOT_CONNECT | COREWEBVIEW2_WEB_ERROR_STATUS_SERVER_UNREACHABLE => "nothing answers at this address",
        COREWEBVIEW2_WEB_ERROR_STATUS_TIMEOUT => "its server takes too long to answer",
        COREWEBVIEW2_WEB_ERROR_STATUS_CONNECTION_ABORTED | COREWEBVIEW2_WEB_ERROR_STATUS_CONNECTION_RESET | COREWEBVIEW2_WEB_ERROR_STATUS_DISCONNECTED => "its server cut the connection",
        COREWEBVIEW2_WEB_ERROR_STATUS_ERROR_HTTP_INVALID_SERVER_RESPONSE => "what answers there does not send web pages",
        COREWEBVIEW2_WEB_ERROR_STATUS_REDIRECT_FAILED => "its server sends the page round in circles",
        other => return format!("the page could not be opened (engine error {})", other.0),
    }
    .into()
}

// ---- WebView2, on the window's thread ----

pub(super) enum Env {
    Ended,
    Starting,
    Runs(ICoreWebView2Environment),
}

fn take(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    unsafe {
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

/// Reads a text that WebView2 hands out.
fn text(read: impl FnOnce(*mut PWSTR) -> WebResult<()>) -> WebResult<String> {
    let mut p = PWSTR::null();
    read(&mut p)?;
    Ok(take(p))
}

/// Why there is no page, in the words the other pages use for it.
fn not_started(e: &Error) -> Fail {
    let mut found = PWSTR::null();
    let asked = unsafe { GetAvailableCoreWebView2BrowserVersionString(PCWSTR::null(), &mut found) };
    let (found, not_found) = (take(found), ERROR_FILE_NOT_FOUND.to_hresult());
    let why = match asked {
        Err(a) if a.code() == not_found => Failure::NoEngine,
        Ok(()) if found.is_empty() => Failure::NoEngine,
        Ok(()) if e.code() == not_found => Failure::BrokenEngine { found },
        Ok(()) if older(&found, NEEDS) || e.code() == E_NOINTERFACE => Failure::OldEngine { found, needs: NEEDS },
        _ => Failure::Other(format!("the web engine did not start: {e}")),
    };
    engine_fail(why.to_string())
}

/// One call of the protocol. `then` is called once, whatever happens.
fn call(web: &ICoreWebView2, method: &str, params: &str, then: impl FnOnce(Answer) + 'static) {
    // The engine drops the handler of a call it does not take.
    let then = Rc::new(Cell::new(Some(then)));
    let later = then.clone();
    let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |done, said| {
        if let Some(then) = later.take() {
            then(answer_of(done, said));
        }
        Ok(())
    }));
    if let Err(e) = unsafe { web.CallDevToolsProtocolMethod(&HSTRING::from(method), &HSTRING::from(params), &done) } {
        if let Some(then) = then.take() {
            then(Err(engine_fail(e.message())));
        }
    }
}

impl Host {
    /// Makes the engine's view for a page that has none; the engine too, when it does not run.
    pub(super) fn begin(self: &Rc<Self>, tab: &Rc<Tab>) {
        if tab.making.get() || tab.controller().is_some() {
            return;
        }
        let env = match &*self.env.borrow() {
            Env::Runs(env) => Some(env.clone()),
            // It makes the views of all pages once it is there.
            Env::Starting => return,
            Env::Ended => None,
        };
        match env {
            Some(env) => self.make_view(tab, &env),
            None => self.start_engine(),
        }
    }

    pub(super) fn start_engine(self: &Rc<Self>) {
        *self.env.borrow_mut() = Env::Starting;
        let run = self.run.get();
        let started = unsafe {
            // Already set up on this thread is fine.
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let options = CoreWebView2EnvironmentOptions::default();
            options.set_target_compatible_browser_version(NEEDS.into());
            options.set_additional_browser_arguments(SWITCHES.into());
            // Crash reports stay on the PC.
            options.set_is_custom_crash_reporting_enabled(true);
            options.set_enable_tracking_prevention(false);
            options.set_scroll_bar_style(COREWEBVIEW2_SCROLLBAR_STYLE_FLUENT_OVERLAY);
            let options: ICoreWebView2EnvironmentOptions = options.into();
            let host = Rc::downgrade(self);
            let done = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |hr, env| {
                let Some(host) = host.upgrade().filter(|h| h.run.get() == run) else { return Ok(()) };
                match env {
                    Some(env) => host.engine_runs(env),
                    None => host.engine_failed(&hr.err().unwrap_or_else(|| E_FAIL.into())),
                }
                Ok(())
            }));
            CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &HSTRING::from(self.folder.as_os_str()), &options, &done)
        };
        if let Err(e) = started {
            self.engine_failed(&e);
        }
    }

    fn engine_runs(self: &Rc<Self>, env: ICoreWebView2Environment) {
        let found = text(|p| unsafe { env.BrowserVersionString(p) }).unwrap_or_default();
        if older(&found, NEEDS) {
            self.no_engine(&engine_fail(Failure::OldEngine { found, needs: NEEDS }.to_string()));
            return;
        }
        *self.env.borrow_mut() = Env::Runs(env);
        self.tries.set(0);
        for tab in self.all() {
            self.begin(&tab);
        }
    }

    fn engine_failed(&self, e: &Error) {
        let tries = self.tries.get();
        if e.code() == STATE_INVALID && tries < TRIES {
            self.tries.set(tries + 1);
            *self.env.borrow_mut() = Env::Ended;
            self.timer(TIMER_AGAIN, AGAIN_AFTER_MS);
        } else {
            self.no_engine(&not_started(e));
        }
    }

    fn no_engine(&self, why: &Fail) {
        self.tries.set(0);
        self.end_engine();
        for tab in self.all() {
            self.no_view(&tab, why);
        }
    }

    /// Lets go of the engine: it ends once its last page is closed.
    pub(super) fn end_engine(&self) {
        self.run.set(self.run.get() + 1);
        drop(self.env.replace(Env::Ended));
    }

    fn no_view(&self, tab: &Tab, why: &Fail) {
        tab.making.set(false);
        tab.pending.borrow_mut().clear();
        self.shared.breaks(&tab.id, why);
    }

    fn make_view(self: &Rc<Self>, tab: &Rc<Tab>, env: &ICoreWebView2Environment) {
        tab.making.set(true);
        let (host, t, e, run) = (Rc::downgrade(self), tab.clone(), env.clone(), self.run.get());
        let made = unsafe {
            CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |hr, c| {
                let host = host.upgrade().filter(|h| h.run.get() == run && !t.closed.get());
                match (host, c) {
                    (Some(host), Some(c)) => host.view_made(&t, &e, c),
                    (Some(host), None) => host.no_view(&t, &not_started(&hr.err().unwrap_or_else(|| E_FAIL.into()))),
                    // Nobody wants it any more.
                    (None, Some(c)) => return c.Close(),
                    (None, None) => {}
                }
                Ok(())
            }))
        };
        let asked = (|| unsafe {
            let env = env.cast::<ICoreWebView2Environment10>()?;
            let options = env.CreateCoreWebView2ControllerOptions()?;
            options.SetIsInPrivateModeEnabled(true)?;
            options.SetProfileName(&HSTRING::from(profile(&tab.id)))?;
            env.CreateCoreWebView2ControllerWithOptions(WebHwnd(tab.host_window), &options, &made)
        })();
        if let Err(e) = asked {
            self.no_view(tab, &not_started(&e));
        }
    }

    fn view_made(self: &Rc<Self>, tab: &Rc<Tab>, env: &ICoreWebView2Environment, c: ICoreWebView2Controller) {
        let ready = (|| unsafe {
            lock_all(self, tab, env, &c)?;
            let (host, t) = (Rc::downgrade(self), tab.clone());
            // Nothing is opened before the guard is known to be in place.
            let guarded = AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(move |hr, _| {
                let Some(host) = host.upgrade().filter(|_| !t.closed.get() && t.controller().is_some()) else { return Ok(()) };
                match hr {
                    Ok(()) => host.view_ready(&t),
                    Err(e) => {
                        t.end_view();
                        host.no_view(&t, &not_started(&e));
                    }
                }
                Ok(())
            }));
            *tab.controller.borrow_mut() = Some(c.clone());
            tab.resize()?;
            c.SetIsVisible(true)?;
            c.CoreWebView2()?.AddScriptToExecuteOnDocumentCreated(&HSTRING::from(GUARD), &guarded)
        })();
        if let Err(e) = ready {
            // Never a page with half its locks on.
            let _ = unsafe { c.Close() };
            tab.end_view();
            self.no_view(tab, &not_started(&e));
        }
    }

    fn view_ready(self: &Rc<Self>, tab: &Rc<Tab>) {
        let Some(web) = tab.web() else { return };
        for (method, params) in FIRST_CALLS {
            call(&web, method, params, |_| {});
        }
        // One whose engine was lost had been told how to look.
        tab.tell_size();
        for (method, params) in tab.looks.borrow().iter() {
            call(&web, method, params, |_| {});
        }
        tab.making.set(false);
        tab.ready.set(true);
        self.sync_blocked_urls(tab);
        while let Some(order) = tab.next_pending() {
            self.work(tab, order);
        }
    }

    /// Tells Chromium's network layer (`Network.setBlockedURLs` + scoped `Fetch.enable`) not to open sockets to any
    /// blocked Hearth port. Only blocked ports match `Fetch.enable`, so normal dev-server traffic pays zero pause cost.
    pub(super) fn sync_blocked_urls(&self, tab: &Tab) {
        let Some(web) = tab.web() else { return };
        let ports = self.shared.blocked.list();
        if *tab.guarded.borrow() == ports {
            return;
        }
        let urls = blocked_url_patterns(&ports);
        let params = json!({ "urls": urls }).to_string();
        call(&web, "Network.setBlockedURLs", &params, |_| {});
        if urls.is_empty() {
            call(&web, "Fetch.disable", "{}", |_| {});
        } else {
            let patterns: Vec<Value> = urls.iter().map(|u| json!({ "urlPattern": u, "requestStage": "Request" })).collect();
            let fetch_params = json!({ "patterns": patterns }).to_string();
            call(&web, "Fetch.enable", &fetch_params, |_| {});
        }
        *tab.guarded.borrow_mut() = ports;
    }

    /// Carries out one order for a page whose view is there.
    pub(super) fn work(&self, tab: &Rc<Tab>, order: Order) {
        let Some(web) = tab.web() else { return };
        match order {
            Order::Go { url, .. } => {
                self.sync_blocked_urls(tab);
                let there = text(|p| unsafe { web.Source(p) }).is_ok_and(|now| now == url);
                // The engine does not load again what it shows already, when that has a # in it.
                let gone = unsafe { if there { web.Reload() } else { web.Navigate(&HSTRING::from(&url)) } };
                if let Err(e) = gone {
                    self.shared.learn(&tab.id, |k| k.fail(&format!("the web engine did not take the address: {}", e.message())));
                }
            }
            Order::Sleep(_) => {
                tab.asleep.set(true);
                tab.rests.set(0);
                self.rest(tab);
            }
            Order::Wake(_) => {
                tab.asleep.set(false);
                let _: WebResult<()> = (|| unsafe {
                    // It fails for a page that had not fallen asleep yet, which is fine.
                    let _ = web.cast::<ICoreWebView2_3>()?.Resume();
                    if let Some(c) = tab.controller() {
                        c.SetIsVisible(true)?;
                    }
                    web.cast::<ICoreWebView2_19>()?.SetMemoryUsageTargetLevel(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL)
                })();
            }
            Order::Cdp { method, params, call: number, .. } => {
                if !self.shared.is_awaited(&tab.id, number) {
                    return;
                }
                let params = tab.adapted(method, params);
                let (shared, id) = (self.shared.clone(), tab.id.clone());
                call(&web, method, &params.to_string(), move |answer| shared.answer(&id, number, answer));
            }
            Order::Open { .. } | Order::Close(_) | Order::Lost { .. } => {}
        }
    }

    /// Puts a page to sleep. The engine may not want to yet: then once more a little later.
    pub(super) fn rest(&self, tab: &Rc<Tab>) {
        let (Some(c), Some(web)) = (tab.controller(), tab.web()) else { return };
        tab.rests.set(tab.rests.get() + 1);
        let (t, window) = (tab.clone(), self.window.get());
        let _: WebResult<()> = (|| unsafe {
            c.SetIsVisible(false)?;
            web.cast::<ICoreWebView2_19>()?.SetMemoryUsageTargetLevel(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW)?;
            web.cast::<ICoreWebView2_3>()?.TrySuspend(&TrySuspendCompletedHandler::create(Box::new(move |_, sleeps| {
                if sleeps {
                    t.rests.set(REST_TRIES);
                } else if t.asleep.get() && !t.closed.get() && t.rests.get() < REST_TRIES {
                    SetTimer(window, TIMER_REST, REST_AGAIN_AFTER_MS, None);
                }
                Ok(())
            })))
        })();
    }

    /// Those that were told to sleep and did not.
    pub(super) fn rest_again(&self) {
        for tab in self.all() {
            if tab.asleep.get() && tab.rests.get() < REST_TRIES {
                self.rest(&tab);
            }
        }
    }
}

impl Tab {
    /// What an order becomes for a page that may be drawn smaller than it is.
    fn adapted(&self, method: &'static str, params: Value) -> Value {
        if method.starts_with("Input.") || method == "DOM.focus" {
            self.driven.set(Some(Instant::now()));
        }
        match method {
            METRICS => {
                let side = |name: &str, now: u32| params[name].as_u64().and_then(|n| u32::try_from(n).ok()).filter(|n| *n > 0).unwrap_or(now);
                let (w, h) = self.view.get();
                self.view.set((side("width", w), side("height", h)));
                *self.metrics.borrow_mut() = Some(params);
                self.fit_now();
                self.lay_out();
                self.sized().unwrap_or_default()
            }
            "Input.dispatchMouseEvent" | "Input.dispatchTouchEvent" => fitted(params, self.fit.get()),
            _ => {
                if method.starts_with("Emulation.") {
                    let mut looks = self.looks.borrow_mut();
                    looks.retain(|(m, _)| *m != method);
                    looks.push((method, params.to_string()));
                }
                params
            }
        }
    }

    /// Tells the engine its size again, after the place it is drawn in changed.
    pub(super) fn tell_size(&self) {
        if let (Some(web), Some(metrics)) = (self.web(), self.sized()) {
            call(&web, METRICS, &metrics.to_string(), |_| {});
        }
    }

    /// The size it was last told, with how much smaller it is drawn.
    fn sized(&self) -> Option<Value> {
        let mut metrics = self.metrics.borrow().clone()?;
        metrics["scale"] = json!(self.fit.get());
        Some(metrics)
    }
}

/// The locks and the wiring of one page. When one of them fails there is no page.
fn lock_all(host: &Rc<Host>, tab: &Rc<Tab>, env: &ICoreWebView2Environment, c: &ICoreWebView2Controller) -> WebResult<()> {
    let t = &mut 0i64;
    let shared = &host.shared;
    unsafe {
        let web = c.CoreWebView2()?;
        c.cast::<ICoreWebView2Controller3>()?.SetShouldDetectMonitorScaleChanges(false)?;
        let scheme = if host.dark { COREWEBVIEW2_PREFERRED_COLOR_SCHEME_DARK } else { COREWEBVIEW2_PREFERRED_COLOR_SCHEME_LIGHT };
        web.cast::<ICoreWebView2_13>()?.Profile()?.SetPreferredColorScheme(scheme)?;

        let set: ICoreWebView2Settings9 = web.Settings()?.cast()?;
        set.SetIsStatusBarEnabled(false)?;
        set.SetAreDevToolsEnabled(false)?;
        set.SetAreDefaultContextMenusEnabled(false)?;
        set.SetAreHostObjectsAllowed(false)?;
        set.SetIsWebMessageEnabled(false)?;
        set.SetAreDefaultScriptDialogsEnabled(false)?;
        set.SetIsBuiltInErrorPageEnabled(false)?;
        set.SetAreBrowserAcceleratorKeysEnabled(false)?;
        set.SetIsGeneralAutofillEnabled(false)?;
        set.SetIsPasswordAutosaveEnabled(false)?;
        set.SetIsSwipeNavigationEnabled(false)?;
        // It would send the addresses to Microsoft.
        set.SetIsReputationCheckingRequired(false)?;

        // ---- Where it may go ----
        let (s, id) = (shared.clone(), tab.id.clone());
        web.add_NavigationStarting(&NavigationStartingEventHandler::create(Box::new(move |_, a| {
            let Some(a) = a else { return Ok(()) };
            let uri = text(|p| a.Uri(p))?;
            let mut load = 0;
            a.NavigationId(&mut load)?;
            if LocalUrl::parse(&uri, &s.blocked.list()).is_ok() {
                s.learn(&id, |k| k.starts(load));
            } else {
                a.SetCancel(true)?;
                s.learn(&id, |k| {
                    k.waiting.blocked(place_of(&uri).map_or("", |(host, _)| host));
                    k.refused(load);
                });
            }
            Ok(())
        })), t)?;
        let (s, id) = (shared.clone(), tab.id.clone());
        web.add_FrameNavigationStarting(&NavigationStartingEventHandler::create(Box::new(move |_, a| {
            let Some(a) = a else { return Ok(()) };
            let uri = text(|p| a.Uri(p))?;
            if !LocalUrl::is_frame_allowed(&uri, &s.blocked.list()) {
                a.SetCancel(true)?;
                s.learn(&id, |k| k.waiting.blocked(place_of(&uri).map_or("", |(host, _)| host)));
            }
            Ok(())
        })), t)?;
        let (s, id) = (shared.clone(), tab.id.clone());
        web.add_NewWindowRequested(&NewWindowRequestedEventHandler::create(Box::new(move |web, a| {
            let (Some(web), Some(a)) = (web, a) else { return Ok(()) };
            a.SetHandled(true)?;
            let uri = text(|p| a.Uri(p))?;
            let mut clicked = BOOL(0);
            a.IsUserInitiated(&mut clicked)?;
            let allowed = LocalUrl::parse(&uri, &s.blocked.list()).is_ok();
            if allowed && clicked.as_bool() {
                return web.Navigate(&HSTRING::from(&uri));
            }
            if !allowed {
                s.learn(&id, |k| k.waiting.blocked(place_of(&uri).map_or("", |(host, _)| host)));
            }
            Ok(())
        })), t)?;
        // Intercept every request (documents, frames, fetches, images, workers) fail-closed before it leaves the engine,
        // so both Hearth's dynamic ports and non-loopback hosts are stopped at the network layer.
        web.cast::<ICoreWebView2_22>()?.AddWebResourceRequestedFilterWithRequestSourceKinds(
            w!("*"),
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
            COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
        )?;
        let (s, id, env) = (shared.clone(), tab.id.clone(), env.clone());
        web.add_WebResourceRequested(&WebResourceRequestedEventHandler::create(Box::new(move |_, a| {
            let Some(a) = a else { return Ok(()) };
            let uri = text(|p| a.Request().and_then(|r| r.Uri(p)))?;
            if let Some(who) = denied_resource(&uri, &s.blocked.list()) {
                a.SetResponse(&env.CreateWebResourceResponse(None::<&IStream>, 403, w!("Refused"), w!("Cache-Control: no-store"))?)?;
                s.learn(&id, |k| k.waiting.blocked(&who));
            }
            Ok(())
        })), t)?;

        // ---- What it may not do ----
        web.add_PermissionRequested(&PermissionRequestedEventHandler::create(Box::new(|_, a| match a {
            Some(a) => a.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY),
            None => Ok(()),
        })), t)?;
        web.cast::<ICoreWebView2_4>()?.add_DownloadStarting(&DownloadStartingEventHandler::create(Box::new(|_, a| {
            if let Some(a) = a {
                a.SetCancel(true)?;
                a.SetHandled(true)?;
            }
            Ok(())
        })), t)?;
        web.cast::<ICoreWebView2_18>()?.add_LaunchingExternalUriScheme(&LaunchingExternalUriSchemeEventHandler::create(Box::new(|_, a| match a {
            Some(a) => a.SetCancel(true),
            None => Ok(()),
        })), t)?;
        web.cast::<ICoreWebView2_10>()?.add_BasicAuthenticationRequested(&BasicAuthenticationRequestedEventHandler::create(Box::new(|_, a| match a {
            Some(a) => a.SetCancel(true),
            None => Ok(()),
        })), t)?;
        web.cast::<ICoreWebView2_14>()?.add_ServerCertificateErrorDetected(&ServerCertificateErrorDetectedEventHandler::create(Box::new(|_, a| match a {
            Some(a) => a.SetAction(COREWEBVIEW2_SERVER_CERTIFICATE_ERROR_ACTION_CANCEL),
            None => Ok(()),
        })), t)?;
        web.cast::<ICoreWebView2_5>()?.add_ClientCertificateRequested(&ClientCertificateRequestedEventHandler::create(Box::new(|_, a| {
            if let Some(a) = a {
                a.SetCancel(true)?;
                a.SetHandled(true)?;
            }
            Ok(())
        })), t)?;
        web.cast::<ICoreWebView2_27>()?.add_ScreenCaptureStarting(&ScreenCaptureStartingEventHandler::create(Box::new(|_, a| {
            if let Some(a) = a {
                a.SetCancel(true)?;
                a.SetHandled(true)?;
            }
            Ok(())
        })), t)?;
        // Not accepted, so an `alert` closes and a `confirm` is answered with no.
        let (s, id) = (shared.clone(), tab.id.clone());
        web.add_ScriptDialogOpening(&ScriptDialogOpeningEventHandler::create(Box::new(move |_, a| {
            let Some(a) = a else { return Ok(()) };
            let mut kind = COREWEBVIEW2_SCRIPT_DIALOG_KIND::default();
            a.Kind(&mut kind)?;
            let asked = text(|p| a.Message(p))?;
            let kind = match kind {
                COREWEBVIEW2_SCRIPT_DIALOG_KIND_CONFIRM => "confirm",
                COREWEBVIEW2_SCRIPT_DIALOG_KIND_PROMPT => "prompt",
                COREWEBVIEW2_SCRIPT_DIALOG_KIND_BEFOREUNLOAD => "beforeunload",
                _ => "alert",
            };
            s.learn(&id, |k| {
                k.waiting.dialog(kind, &asked);
                if kind == "beforeunload" {
                    k.stays();
                }
            });
            Ok(())
        })), t)?;

        // ---- What it shows ----
        let (s, id) = (shared.clone(), tab.id.clone());
        web.add_ContentLoading(&ContentLoadingEventHandler::create(Box::new(move |_, _| {
            s.learn(&id, Known::new_document);
            Ok(())
        })), t)?;
        let (s, id) = (shared.clone(), tab.id.clone());
        web.add_SourceChanged(&SourceChangedEventHandler::create(Box::new(move |web, a| {
            let (Some(web), Some(a)) = (web, a) else { return Ok(()) };
            let uri = text(|p| web.Source(p))?;
            let mut new = BOOL(0);
            a.IsNewDocument(&mut new)?;
            s.learn(&id, |k| k.moved(&uri, new.as_bool()));
            Ok(())
        })), t)?;
        let (s, id) = (shared.clone(), tab.id.clone());
        web.add_DocumentTitleChanged(&DocumentTitleChangedEventHandler::create(Box::new(move |web, _| {
            let Some(web) = web else { return Ok(()) };
            let title: String = text(|p| web.DocumentTitle(p))?.chars().filter(|c| !c.is_control()).take(300).collect();
            s.learn(&id, |k| k.now.title = title);
            Ok(())
        })), t)?;
        let seen = tab.clone();
        web.cast::<ICoreWebView2_2>()?.add_DOMContentLoaded(&DOMContentLoadedEventHandler::create(Box::new(move |_, _| {
            if !seen.seen.replace(true) {
                seen.lay_out();
            }
            Ok(())
        })), t)?;
        let (s, seen) = (shared.clone(), tab.clone());
        web.add_NavigationCompleted(&NavigationCompletedEventHandler::create(Box::new(move |_, a| {
            let Some(a) = a else { return Ok(()) };
            let (mut load, mut good, mut status, mut http) = (0, BOOL(0), COREWEBVIEW2_WEB_ERROR_STATUS::default(), 0);
            a.NavigationId(&mut load)?;
            a.IsSuccess(&mut good)?;
            a.WebErrorStatus(&mut status)?;
            a.cast::<ICoreWebView2NavigationCompletedEventArgs2>()?.HttpStatusCode(&mut http)?;
            // A server's own "not found" is a page too.
            let how = if good.as_bool() || http >= 400 {
                End::There
            } else if status == COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED {
                End::Stopped
            } else {
                End::Failed(in_words(status))
            };
            s.learn(&seen.id, |k| k.ended(load, how));
            if !seen.seen.replace(true) {
                seen.lay_out();
            }
            Ok(())
        })), t)?;

        // ---- What it writes ----
        for name in CONSOLE_EVENTS {
            let events = web.GetDevToolsProtocolEventReceiver(&HSTRING::from(name))?;
            let (s, id) = (shared.clone(), tab.id.clone());
            events.add_DevToolsProtocolEventReceived(&DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |_, a| {
                let Some(a) = a else { return Ok(()) };
                let told = text(|p| a.ParameterObjectAsJson(p))?;
                let stopped = if name == "Log.entryAdded" { kept_from(&told) } else { None };
                s.learn(&id, |k| {
                    k.waiting.event(name, &told);
                    if let Some(host) = stopped {
                        k.waiting.blocked(&host);
                    }
                });
                Ok(())
            })), t)?;
            tab.receivers.borrow_mut().push(events);
        }
        // Scoped `Fetch.enable` pauses only requests to Hearth's blocked ports; abort them before any TCP socket opens.
        let fetch_paused = web.GetDevToolsProtocolEventReceiver(&HSTRING::from("Fetch.requestPaused"))?;
        let (s, id) = (shared.clone(), tab.id.clone());
        fetch_paused.add_DevToolsProtocolEventReceived(&DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |web, a| {
            let (Some(web), Some(a)) = (web, a) else { return Ok(()) };
            let told = text(|p| a.ParameterObjectAsJson(p))?;
            if let Ok(v) = serde_json::from_str::<Value>(&told) {
                if let Some(req_id) = v["requestId"].as_str() {
                    let fail_params = json!({ "requestId": req_id, "errorReason": "BlockedByClient" }).to_string();
                    call(&web, "Fetch.failRequest", &fail_params, |_| {});
                }
                if let Some(uri) = v["request"]["url"].as_str() {
                    if let Some(who) = denied_resource(uri, &s.blocked.list()) {
                        s.learn(&id, |k| k.waiting.blocked(&who));
                    }
                }
            }
            Ok(())
        })), t)?;
        tab.receivers.borrow_mut().push(fetch_paused);

        // ---- When it ends by itself ----
        let (s, id, run) = (shared.clone(), tab.id.clone(), host.run.get());
        web.add_ProcessFailed(&ProcessFailedEventHandler::create(Box::new(move |_, a| {
            let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
            if let Some(a) = a {
                a.ProcessFailedKind(&mut kind)?;
            }
            match kind {
                COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED => s.breaks(&id, &crashed()),
                COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED => {
                    s.breaks(&id, &crashed());
                    // A message later: a view may not be closed from inside its own event.
                    let _ = s.order(Order::Lost { run });
                }
                _ => {}
            }
            Ok(())
        })), t)?;

        // ---- The keyboard ----
        let (h, tb) = (Rc::downgrade(host), tab.clone());
        c.add_GotFocus(&FocusChangedEventHandler::create(Box::new(move |_, _| {
            tb.focused.set(true);
            // A person gets there with the mouse, on a page they see.
            let clicked = [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON].iter().any(|b| GetAsyncKeyState(i32::from(*b)) < 0);
            let by_agent = tb.driven.get().is_some_and(|at| at.elapsed() < DRIVEN_FOR) && !clicked;
            if let Some(host) = h.upgrade().filter(|_| by_agent || !tb.on_screen()) {
                host.give_keyboard_back();
            }
            Ok(())
        })), t)?;
        let tb = tab.clone();
        c.add_LostFocus(&FocusChangedEventHandler::create(Box::new(move |_, _| {
            tb.focused.set(false);
            Ok(())
        })), t)?;
        let h = Rc::downgrade(host);
        c.add_MoveFocusRequested(&MoveFocusRequestedEventHandler::create(Box::new(move |_, a| {
            if let Some(a) = a {
                a.SetHandled(true)?;
            }
            if let Some(host) = h.upgrade() {
                host.give_keyboard_back();
            }
            Ok(())
        })), t)?;
        let (h, tb) = (Rc::downgrade(host), tab.clone());
        c.add_AcceleratorKeyPressed(&AcceleratorKeyPressedEventHandler::create(Box::new(move |_, a| {
            let (Some(a), Some(host)) = (a, h.upgrade()) else { return Ok(()) };
            let (mut key, mut kind, mut more) = (0u32, COREWEBVIEW2_KEY_EVENT_KIND::default(), 0i32);
            a.VirtualKey(&mut key)?;
            a.KeyEventKind(&mut kind)?;
            a.KeyEventLParam(&mut more)?;
            if ![COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN, COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN].contains(&kind) {
                return Ok(());
            }
            let down = |k: VIRTUAL_KEY| GetKeyState(i32::from(k)) < 0;
            let (key, shift, ctrl, alt) = (key as VIRTUAL_KEY, down(VK_SHIFT), down(VK_CONTROL), down(VK_MENU));
            let web = || tb.web();
            match (key, ctrl, alt) {
                (VK_F4, false, true) => {
                    a.SetHandled(true)?;
                    PostMessageW(host.parent, WM_SYSCOMMAND, SC_CLOSE as usize, 0);
                }
                // As in a browser.
                (VK_F5, false, false) | (0x52, true, false) if !shift => {
                    a.SetHandled(true)?;
                    return web().map_or(Ok(()), |w| w.Reload());
                }
                (VK_LEFT, false, true) => {
                    a.SetHandled(true)?;
                    return web().map_or(Ok(()), |w| w.GoBack());
                }
                (VK_RIGHT, false, true) => {
                    a.SetHandled(true)?;
                    return web().map_or(Ok(()), |w| w.GoForward());
                }
                _ if is_hearths(key, ctrl, alt) => {
                    a.SetHandled(true)?;
                    host.give_keyboard_back();
                    PostMessageW(host.parent, if alt { WM_SYSKEYDOWN } else { WM_KEYDOWN }, usize::from(key), more as isize);
                }
                _ => {}
            }
            Ok(())
        })), t)?;
    }
    Ok(())
}
