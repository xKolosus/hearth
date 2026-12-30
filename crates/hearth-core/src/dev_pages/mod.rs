//! Pages of a dev server on this PC, open in Hearth's window, which the agents' sessions look at and use while the person
//! can watch. Only `http://` on this PC: no website, no file.
//!
//! - `address`: which addresses are allowed. `viewport`: how large a page is, and as which device.
//! - `protocol`: what is asked and answered. `door`: where the window takes it. `client`: the asking side.
//! - `registry`: which pages there are, whose they are, which sleep. Pure.
//! - `drive`: what is done to a page, in the browser's protocol. `snap`: a page as text. `console`: what it wrote there.
//!   `shots`: pictures of it.
//!
//! The browser itself is an [`Engine`], which the window brings. [`Desk`] holds all of it together: agents reach it through
//! the door, the person through its `human_*` methods.

mod address;
mod client;
mod console;
mod door;
mod drive;
mod protocol;
mod registry;
mod shots;
mod snap;
mod viewport;

pub use address::{LocalUrl, MAX_URL};
pub use client::DevClient;
pub use console::{ConsoleEvent, ConsoleLog, Entry, Level, Waiting};
pub use crate::gateway::secrets::hide as hide_secrets;
pub use door::DevDoor;
pub use protocol::{Envelope, ErrorCode, Fail, Op, PageAct, Reply, TabId, TabRow, WaitKind, VERSION};
pub use registry::{HUMAN, MAX_AWAKE, MAX_PER_SESSION, MAX_TABS};
pub use viewport::{Preset, Viewport, MAX_SIDE, MIN_SIDE};

use crate::paths::HearthPaths;
use drive::Page;
use registry::{no_tab, NewTab, Registry};
use serde_json::{json, Value};
use snap::{blocked_line, in_frame, new_mark, one_line, shown};
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How long an order waits for the one before it on the same page.
const BUSY_WITHIN: Duration = Duration::from_secs(10);
const MAX_NAME: usize = 200;
const MAX_LABEL: usize = 60;
/// Of an address in an answer to an agent.
const MAX_SHOWN_URL: usize = 1_000;
/// Errors that come with a picture.
const ERRORS_WITH_SHOT: usize = 5;

/// Whether what a page was last sent to is there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Load {
    Loading,
    Done,
    /// Nothing answered, or not as a page does. In words for the person.
    Failed(String),
}

/// What a page shows now, as the browser last said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageNow {
    /// Another number for each document. A move inside one document keeps it.
    pub generation: u64,
    pub url: String,
    pub title: String,
    pub load: Load,
}

/// The browser, one page for each [`TabId`].
///
/// All but [`cdp`](Engine::cdp) are called with the desk locked, often on the window's own thread. They note the order or
/// read what is already known, and return at once: they never wait for the browser or the window's thread, and never call
/// the [`Desk`]. Orders for one page are carried out in the order they were given, `cdp` among them.
pub trait Engine: Send + Sync {
    /// A new, empty page. It is sent to its address with [`go`](Engine::go), once it has its size.
    fn open(&self, tab: &TabId, viewport: Viewport) -> Result<(), Fail>;

    /// Sends the page to `url`. From when this returns, [`PageNow::load`] is [`Load::Loading`] until it is there or failed.
    ///
    /// Wherever a page goes by itself, the engine asks [`LocalUrl::parse`] first, and [`LocalUrl::is_frame_allowed`] for a
    /// frame, with [`BlockedPorts::list`].
    fn go(&self, tab: &TabId, url: &LocalUrl) -> Result<(), Fail>;

    /// Wakes a page that sleeps. If its document has to be loaded again, `load` is `Loading` from here on.
    fn wake(&self, tab: &TabId) -> Result<(), Fail>;

    /// The page rests and takes as little memory as it can. It is given no `cdp` until it is woken.
    fn sleep(&self, tab: &TabId) -> Result<(), Fail>;

    /// The page is gone. A `cdp` that still waits for it fails with [`ErrorCode::NoTab`].
    fn close(&self, tab: &TabId);

    /// One call of the browser's protocol (`CallDevToolsProtocolMethod`), answered with its JSON. It waits, for `within` at
    /// most, so it is never called on the window's thread. [`ErrorCode::Timeout`] when time runs out,
    /// [`ErrorCode::Crashed`] when the page's process is gone, and [`ErrorCode::Engine`] with the browser's own words when
    /// it refuses.
    fn cdp(&self, tab: &TabId, method: &'static str, params: Value, within: Duration) -> Result<String, Fail>;

    fn page(&self, tab: &TabId) -> Result<PageNow, Fail>;

    /// What the page wrote in its console since the last time. A [`Waiting`] for each page keeps it.
    fn drain_console(&self, tab: &TabId) -> Vec<ConsoleEvent>;

    /// The hosts of the requests that were stopped since the last time, one for each request.
    fn drain_blocked(&self, tab: &TabId) -> Vec<String>;
}

/// Ports that are Hearth's own. Every clone is the same list: the engine keeps one, and learns of a new port by it.
#[derive(Debug, Clone, Default)]
pub struct BlockedPorts(Arc<Mutex<BTreeSet<u16>>>);

impl BlockedPorts {
    pub fn new(ports: impl IntoIterator<Item = u16>) -> BlockedPorts {
        BlockedPorts(Arc::new(Mutex::new(ports.into_iter().collect())))
    }

    pub fn add(&self, port: u16) {
        locked(&self.0).insert(port);
    }

    pub fn list(&self) -> Vec<u16> {
        locked(&self.0).iter().copied().collect()
    }
}

/// A thread that panicked left nothing half done in here that would matter more than going on.
fn locked<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Default)]
struct Inner {
    tabs: Registry,
    /// Held while a page is told how it looks, so that of two that tell it the later has the last word. Taken before the
    /// desk's own lock, never after.
    looks: HashMap<TabId, Arc<Mutex<()>>>,
}

/// All pages, and everyone who uses them.
pub struct Desk {
    engine: Arc<dyn Engine>,
    paths: HearthPaths,
    ports: BlockedPorts,
    inner: Mutex<Inner>,
    /// A page is free again, or gone.
    freed: Condvar,
}

/// One order being carried out on a page. Dropped, it leaves the page to the next. Never drop it while the desk is locked.
struct Work<'a> {
    desk: &'a Desk,
    tab: TabId,
}

impl Drop for Work<'_> {
    fn drop(&mut self) {
        let mut inner = self.desk.lock();
        self.desk.catch_up(&mut inner, &self.tab);
        inner.tabs.end(&self.tab, Instant::now());
        drop(inner);
        self.desk.freed.notify_all();
    }
}

impl Desk {
    /// `ports` are those no page may open: at least the gateway's. The door adds its own, and serve's is looked up.
    pub fn new(engine: Arc<dyn Engine>, paths: HearthPaths, ports: BlockedPorts) -> Arc<Desk> {
        let desk = Desk { engine, paths, ports, inner: Mutex::default(), freed: Condvar::new() };
        desk.blocked_ports();
        Arc::new(desk)
    }

    pub fn ports(&self) -> &BlockedPorts {
        &self.ports
    }

    /// Serve gets another port each time it starts, so it is looked up each time.
    fn blocked_ports(&self) -> Vec<u16> {
        if let Some(serve) = crate::serve::Endpoint::read(&self.paths) {
            self.ports.add(serve.port);
        }
        self.ports.list()
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        locked(&self.inner)
    }

    // ---- What agents ask ----

    /// Carries out one order that came through the door. It may take as long as the order says, so it has a thread of its own.
    pub fn handle(&self, asked: &Envelope) -> Reply {
        self.answer(asked).into()
    }

    fn answer(&self, asked: &Envelope) -> Result<Value, Fail> {
        let who = asked.session.as_str();
        if who.is_empty() || who.len() > MAX_NAME || one_line(who) != who || who.eq_ignore_ascii_case(HUMAN) {
            return Err(Fail::new(ErrorCode::BadRequest, "Say which session asks."));
        }
        match &asked.op {
            Op::Open { url, viewport, label } => self.open(who, asked.project.as_deref(), url, *viewport, label.as_deref()),
            Op::List { all } => Ok(json!({ "tabs": self.list(who, *all) })),
            Op::Close { tab } => {
                let mut inner = self.lock();
                inner.tabs.check(who, tab)?;
                self.remove(&mut inner, tab);
                Ok(json!({ "closed": tab }))
            }
            Op::Console { tab, clear } => self.console(who, tab, *clear),
            Op::Viewport { tab, viewport } => {
                let viewport = viewport.check()?;
                let _work = self.begin(who, tab)?;
                self.lock().tabs.set_viewport(who, tab, viewport)?;
                self.dress(tab)?;
                let size = Viewport::from(viewport);
                Ok(json!({ "tab": tab, "width": size.width, "height": size.height }))
            }
            Op::Snap { tab } => {
                let _work = self.begin(who, tab)?;
                let (snapped, refs) = self.page(tab)?.snap()?;
                let mark = new_mark()?;
                let mut inner = self.lock();
                self.catch_up(&mut inner, tab);
                let blocked = inner.tabs.console(who, tab)?.blocked();
                inner.tabs.remember(tab, refs);
                Ok(json!({ "text": snapped.text(tab, &mark, &blocked) }))
            }
            Op::Act { tab, act } => {
                let _work = self.begin(who, tab)?;
                let page = self.page(tab)?;
                let refs = self.lock().tabs.refs(tab);
                let before = self.engine.page(tab)?.generation;
                let done = page.act(act, refs.as_ref())?;
                let now = self.engine.page(tab)?;
                Ok(json!({ "done": done, "url": shown(&now.url, MAX_SHOWN_URL), "new_page": now.generation != before }))
            }
            Op::Shot { tab } => {
                let _work = self.begin(who, tab)?;
                let path = self.page(tab)?.shot(&self.paths.hearth_state_dir, now_ms())?;
                let mark = new_mark()?;
                let mut inner = self.lock();
                self.catch_up(&mut inner, tab);
                let console = inner.tabs.console(who, tab)?;
                let errors = console.newest_errors(ERRORS_WITH_SHOT);
                let framed = (!errors.is_empty()).then(|| in_frame("console", tab, &mark, &errors));
                let text: Vec<String> = framed.into_iter().chain(blocked_line(&console.blocked())).collect();
                Ok(json!({ "path": path, "text": text.join("\n") }))
            }
        }
    }

    fn list(&self, who: &str, all: bool) -> Vec<TabRow> {
        let mut inner = self.lock();
        self.catch_up_all(&mut inner);
        let mut rows = inner.tabs.list(who, all, Instant::now());
        for row in &mut rows {
            // A page writes its own address once it is open. The person's window shows it whole.
            row.url = shown(&row.url, MAX_SHOWN_URL);
            row.blocked_hosts.truncate(10);
        }
        rows
    }

    fn console(&self, who: &str, tab: &TabId, clear: bool) -> Result<Value, Fail> {
        let mark = new_mark()?;
        let mut inner = self.lock();
        inner.tabs.check(who, tab)?;
        self.catch_up(&mut inner, tab);
        let console = inner.tabs.console(who, tab)?;
        let errors = console.errors();
        let lines = console.newest(snap::MAX_CHARS);
        let lines = if lines.is_empty() { "(nothing was written)" } else { &lines };
        let text: Vec<String> = [in_frame("console", tab, &mark, lines)].into_iter().chain(blocked_line(&console.blocked())).collect();
        if let (true, Some(console)) = (clear, inner.tabs.console_mut(tab)) {
            console.clear();
        }
        Ok(json!({ "text": text.join("\n"), "errors": errors }))
    }

    fn open(&self, who: &str, project: Option<&str>, url: &str, viewport: Preset, label: Option<&str>) -> Result<Value, Fail> {
        let url = LocalUrl::parse(url, &self.blocked_ports())?;
        let viewport = viewport.check()?;
        let label = label.map(|l| shown(l, MAX_LABEL)).filter(|l| !l.is_empty());
        let again = label.as_deref().and_then(|l| self.lock().tabs.labelled(who, l));
        let (work, new) = match again {
            Some(tab) => {
                let work = self.begin(who, &tab)?;
                self.lock().tabs.set_viewport(who, &tab, viewport)?;
                (work, false)
            }
            None => {
                let project = project.map(|p| shown(p, MAX_NAME));
                let mut inner = self.lock();
                let tab = inner.tabs.open(NewTab { owner: who, project, label, url: url.clone(), viewport }, Instant::now())?;
                self.start(&mut inner, &tab, viewport)?;
                drop(inner);
                (Work { desk: self, tab }, true)
            }
        };
        let tab = work.tab.clone();
        match self.load(&tab, &url) {
            Ok(load) => {
                let say = match &load {
                    Load::Done => None,
                    Load::Loading => Some("It is still loading. Wait for something on it before you use it.".to_string()),
                    Load::Failed(why) => Some(format!("It did not load: {}. Is its server running? Then open it again.", shown(why, 200).trim_end_matches('.'))),
                };
                Ok(json!({ "tab": tab, "url": shown(url.as_str(), MAX_SHOWN_URL), "loaded": load == Load::Done, "say": say }))
            }
            Err(fail) => {
                // Whoever asked is not told of a page, so there must be none.
                if new {
                    self.remove(&mut self.lock(), &tab);
                }
                Err(fail)
            }
        }
    }

    /// Takes the page for one order, once the one before is done, and wakes it.
    fn begin(&self, who: &str, tab: &TabId) -> Result<Work<'_>, Fail> {
        let until = Instant::now() + BUSY_WITHIN;
        let mut inner = self.lock();
        while !inner.tabs.begin(who, tab, Instant::now())? {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(Fail::new(ErrorCode::Timeout, "The page is still busy with an earlier order. Try again in a moment."));
            }
            inner = self.freed.wait_timeout(inner, left).unwrap_or_else(PoisonError::into_inner).0;
        }
        let woken = self.wake(&mut inner, tab);
        drop(inner);
        let work = Work { desk: self, tab: tab.clone() };
        if woken? {
            self.viewed(tab)?.settle()?;
        }
        self.dress(tab)?;
        Ok(work)
    }

    /// The page to work on, as long as it is still one of this PC.
    fn page<'a>(&'a self, tab: &'a TabId) -> Result<Page<'a>, Fail> {
        let url = self.engine.page(tab)?.url;
        // The engine keeps a page from leaving. This is for the day it does not.
        if !url.is_empty() && url != "about:blank" {
            LocalUrl::parse(&url, &self.blocked_ports())?;
        }
        self.viewed(tab)
    }

    fn viewed<'a>(&'a self, tab: &'a TabId) -> Result<Page<'a>, Fail> {
        let viewport = self.lock().tabs.viewport(tab)?.into();
        Ok(Page { engine: &*self.engine, tab, viewport })
    }

    // ---- What both sides need ----

    /// Has the engine make the page that was just added.
    fn start(&self, inner: &mut Inner, tab: &TabId, viewport: Preset) -> Result<(), Fail> {
        if let Err(fail) = self.engine.open(tab, viewport.into()) {
            inner.tabs.remove(tab);
            return Err(fail);
        }
        inner.looks.insert(tab.clone(), Arc::default());
        self.rest(inner);
        Ok(())
    }

    fn remove(&self, inner: &mut Inner, tab: &TabId) {
        self.engine.close(tab);
        inner.tabs.remove(tab);
        inner.looks.remove(tab);
        self.freed.notify_all();
    }

    /// Wakes the page if it sleeps, and says whether it did.
    fn wake(&self, inner: &mut Inner, tab: &TabId) -> Result<bool, Fail> {
        if !inner.tabs.asleep(tab)? {
            return Ok(false);
        }
        self.engine.wake(tab)?;
        inner.tabs.woke(tab, Instant::now());
        self.rest(inner);
        Ok(true)
    }

    /// Puts to sleep what is one too many.
    fn rest(&self, inner: &mut Inner) {
        for tab in inner.tabs.too_many_awake() {
            self.put_to_sleep(inner, &tab);
        }
    }

    fn put_to_sleep(&self, inner: &mut Inner, tab: &TabId) {
        self.catch_up(inner, tab);
        if self.engine.sleep(tab).is_ok() {
            inner.tabs.slept(tab);
        }
    }

    /// Takes over what the engine learned about the page.
    fn catch_up(&self, inner: &mut Inner, tab: &TabId) {
        if let Ok(now) = self.engine.page(tab) {
            inner.tabs.saw(tab, now.generation, &now.url, &now.title);
        }
        if let Some(console) = inner.tabs.console_mut(tab) {
            self.engine.drain_console(tab).iter().for_each(|event| console.take_in(event));
            self.engine.drain_blocked(tab).iter().for_each(|host| console.block(host));
        }
    }

    fn catch_up_all(&self, inner: &mut Inner) {
        for tab in inner.tabs.ids() {
            self.catch_up(inner, &tab);
        }
    }

    /// Tells the browser how the page looks, unless it knows. It waits for the browser.
    fn dress(&self, tab: &TabId) -> Result<(), Fail> {
        let looks = self.lock().looks.get(tab).cloned().ok_or_else(no_tab)?;
        let _one_at_a_time = locked(&looks);
        // Once more when it was changed meanwhile. Whoever keeps changing it tells the browser themselves.
        for _ in 0..3 {
            let Some(preset) = self.lock().tabs.undressed(tab)? else { break };
            Page { engine: &*self.engine, tab, viewport: preset.into() }.prepare()?;
            self.lock().tabs.dressed(tab, preset);
        }
        Ok(())
    }

    /// Sends a page that is awake to `url` and waits for it.
    fn load(&self, tab: &TabId, url: &LocalUrl) -> Result<Load, Fail> {
        self.dress(tab)?;
        self.forget(&mut self.lock(), tab, url);
        self.viewed(tab)?.go(url)
    }

    /// What the page said until now belongs to what it showed until now.
    fn forget(&self, inner: &mut Inner, tab: &TabId, url: &LocalUrl) {
        self.engine.drain_console(tab);
        self.engine.drain_blocked(tab);
        inner.tabs.loads(tab, url.clone());
    }

    // ---- What the person does in the window ----
    //
    // None of these waits for the browser, so all may be called on the window's own thread. What takes time goes on
    // without them.

    /// Opens a page of the person's own. If it cannot be shown, its console says why.
    pub fn human_open(self: &Arc<Self>, url: &str, viewport: Preset, project: Option<&str>) -> Result<TabId, Fail> {
        let url = LocalUrl::parse(url, &self.blocked_ports())?;
        let viewport = viewport.check()?;
        let mut inner = self.lock();
        let new = NewTab { owner: HUMAN, project: project.map(String::from), label: None, url: url.clone(), viewport };
        let tab = inner.tabs.human_open(new, Instant::now())?;
        self.start(&mut inner, &tab, viewport)?;
        drop(inner);
        let started = self.go_on(&tab, move |desk, tab| {
            let _work = Work { desk, tab: tab.clone() };
            desk.load(tab, &url).map(|_| ())
        });
        if !started {
            self.remove(&mut self.lock(), &tab);
            return Err(Fail::new(ErrorCode::Engine, "This PC has no room for another page now."));
        }
        Ok(tab)
    }

    /// The page the person looks at now; `None` when the pages are out of sight. A page that sleeps wakes.
    pub fn human_select(self: &Arc<Self>, tab: Option<&TabId>) -> Result<(), Fail> {
        let mut inner = self.lock();
        inner.tabs.human_select(tab, Instant::now())?;
        let Some(tab) = tab else { return Ok(()) };
        let woken = self.wake(&mut inner, tab)?;
        drop(inner);
        if woken {
            self.go_on(tab, |desk, tab| desk.dress(tab));
        }
        Ok(())
    }

    /// A pinned page stays until somebody closes it.
    pub fn human_pin(&self, tab: &TabId, pinned: bool) -> Result<(), Fail> {
        self.lock().tabs.human_pin(tab, pinned)
    }

    pub fn human_close(&self, tab: &TabId) -> Result<(), Fail> {
        let mut inner = self.lock();
        inner.tabs.viewport(tab)?;
        self.remove(&mut inner, tab);
        Ok(())
    }

    pub fn human_viewport(self: &Arc<Self>, tab: &TabId, viewport: Preset) -> Result<(), Fail> {
        let viewport = viewport.check()?;
        let mut inner = self.lock();
        inner.tabs.human_viewport(tab, viewport)?;
        // One that sleeps is told when it wakes.
        let asleep = inner.tabs.asleep(tab)?;
        drop(inner);
        if !asleep {
            self.go_on(tab, |desk, tab| desk.dress(tab));
        }
        Ok(())
    }

    pub fn human_reload(self: &Arc<Self>, tab: &TabId) -> Result<(), Fail> {
        let ports = self.blocked_ports();
        let mut inner = self.lock();
        self.catch_up(&mut inner, tab);
        let url = LocalUrl::parse(inner.tabs.url(tab)?.as_str(), &ports)?;
        let woken = self.wake(&mut inner, tab)?;
        self.forget(&mut inner, tab, &url);
        self.engine.go(tab, &url)?;
        drop(inner);
        if woken {
            self.go_on(tab, |desk, tab| desk.dress(tab));
        }
        Ok(())
    }

    /// Every page, for the window's strip.
    pub fn tabs(&self) -> Vec<TabRow> {
        let mut inner = self.lock();
        self.catch_up_all(&mut inner);
        inner.tabs.human_list(Instant::now())
    }

    /// The page's console, for the window. Empty when there is no such page.
    pub fn human_console(&self, tab: &TabId) -> Vec<Entry> {
        let mut inner = self.lock();
        self.catch_up(&mut inner, tab);
        inner.tabs.console_mut(tab).map(|c| c.entries().cloned().collect()).unwrap_or_default()
    }

    /// Lets pages sleep and go when their time has come: call it every few seconds. `owner_ended` says of a session whether
    /// it is known to be over, and `false` when that cannot be told.
    pub fn sweep(&self, owner_ended: impl Fn(&str) -> bool) {
        self.blocked_ports();
        // Asked before the desk is locked: it may have to look somewhere.
        let owners = self.lock().tabs.owners();
        let ended: BTreeSet<String> = owners.into_iter().filter(|o| owner_ended(o)).collect();
        let mut inner = self.lock();
        self.catch_up_all(&mut inner);
        let plan = inner.tabs.sweep(Instant::now(), |owner| ended.contains(owner));
        for tab in &plan.to_close {
            self.remove(&mut inner, tab);
        }
        for tab in &plan.to_sleep {
            self.put_to_sleep(&mut inner, tab);
        }
    }

    /// Does what waits for the browser apart from the window's thread, and says whether that began. When it fails, the page's
    /// console says why. A size that was not told is told with the next order.
    fn go_on(self: &Arc<Self>, tab: &TabId, what: impl FnOnce(&Desk, &TabId) -> Result<(), Fail> + Send + 'static) -> bool {
        let (desk, tab) = (Arc::clone(self), tab.clone());
        let work = move || {
            if let Err(fail) = what(&desk, &tab) {
                let mut inner = desk.lock();
                if let Some(console) = inner.tabs.console_mut(&tab) {
                    console.note(Level::Error, &format!("Hearth: {}", fail.say));
                };
            }
        };
        std::thread::Builder::new().name("page-work".into()).spawn(work).is_ok()
    }
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::drive::fake::Fake;
    use super::*;

    struct Room {
        fake: Arc<Fake>,
        desk: Arc<Desk>,
        _dir: tempfile::TempDir,
    }

    impl Room {
        fn new() -> Room {
            let dir = tempfile::tempdir().unwrap();
            let paths = door::tests::paths(dir.path());
            std::fs::create_dir_all(&paths.hearth_state_dir).unwrap();
            let fake = Arc::new(Fake::new());
            let engine: Arc<dyn Engine> = fake.clone();
            Room { fake, desk: Desk::new(engine, paths, BlockedPorts::new([7480])), _dir: dir }
        }

        fn ask(&self, session: &str, op: Op) -> Result<Value, Fail> {
            self.desk.handle(&Envelope { v: VERSION, token: String::new(), session: session.into(), project: Some("proj".into()), op }).into_result()
        }

        fn open(&self, session: &str, label: Option<&str>) -> TabId {
            let op = Op::Open { url: "http://localhost:3000".into(), viewport: Preset::Desktop, label: label.map(String::from) };
            serde_json::from_value(self.ask(session, op).unwrap()["tab"].clone()).unwrap()
        }

        fn row(&self, tab: &TabId) -> TabRow {
            self.desk.tabs().into_iter().find(|r| r.id == *tab).unwrap()
        }

        /// Until what goes on by itself has asked the browser for `name`.
        fn until_asked(&self, name: &str) {
            let until = Instant::now() + Duration::from_secs(5);
            while !self.fake.asked.lock().unwrap().iter().any(|(n, _)| n == name) {
                assert!(Instant::now() < until, "{name} was not asked");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    fn snap(tab: &TabId) -> Op {
        Op::Snap { tab: tab.clone() }
    }

    fn click(tab: &TabId, target: &str) -> Op {
        Op::Act { tab: tab.clone(), act: PageAct::Click { target: target.into() } }
    }

    #[test]
    fn a_page_is_opened_read_used_and_closed() {
        let room = Room::new();
        let tab = room.open("a", None);
        let names = room.fake.names();
        assert_eq!((names[0].as_str(), names.last().unwrap().as_str()), ("open t1", "go t1"), "its size comes before its address: {names:?}");
        assert!(names.contains(&"Emulation.setDeviceMetricsOverride".to_string()));
        assert_eq!(room.ask("a", click(&tab, "@e1")).unwrap_err().code, ErrorCode::Stale, "no snapshot yet");
        let text = room.ask("a", snap(&tab)).unwrap()["text"].as_str().unwrap().to_string();
        assert!(text.starts_with("<<< page t1 ") && text.contains("@e1 button \"Pay\""), "{text}");
        assert_eq!(room.ask("a", click(&tab, "@e1")).unwrap(), json!({ "done": "clicked", "url": "http://localhost:3000/", "new_page": false }));
        room.fake.now.lock().unwrap().generation += 1;
        assert_eq!(room.ask("a", click(&tab, "@e1")).unwrap_err().code, ErrorCode::Stale, "the page moved on");
        assert!(!room.row(&tab).busy);
        room.ask("a", Op::Close { tab: tab.clone() }).unwrap();
        assert_eq!(room.fake.names().last().unwrap(), "close t1");
        assert_eq!(room.ask("a", snap(&tab)).unwrap_err().code, ErrorCode::NoTab);
    }

    #[test]
    fn a_label_uses_its_page_again() {
        let room = Room::new();
        let tab = room.open("a", Some("shop"));
        room.ask("a", snap(&tab)).unwrap();
        room.fake.console.lock().unwrap().push(ConsoleEvent::Dialog { kind: "alert".into(), message: "old".into() });
        assert_eq!(room.desk.human_console(&tab).len(), 1);
        assert_eq!(room.open("a", Some("shop")), tab);
        assert!(room.desk.human_console(&tab).is_empty(), "what it said before is past");
        assert_ne!(room.open("b", Some("shop")), tab, "another session's label is another page");
        assert_ne!(room.open("a", None), tab);
    }

    #[test]
    fn nobody_reaches_the_page_of_another_or_passes_for_the_person() {
        let room = Room::new();
        let tab = room.open("a", None);
        room.fake.names();
        let of = || tab.clone();
        for op in [
            snap(&tab),
            click(&tab, "#x"),
            Op::Viewport { tab: of(), viewport: Preset::Mobile },
            Op::Shot { tab: of() },
            Op::Console { tab: of(), clear: true },
            Op::Close { tab: of() },
        ] {
            assert_eq!(room.ask("b", op).unwrap_err().code, ErrorCode::NotYours);
        }
        assert!(room.fake.names().is_empty(), "the browser was not even asked");
        let person = room.desk.human_open("http://localhost:3000", Preset::Desktop, None).unwrap();
        assert_eq!(room.ask("a", snap(&person)).unwrap_err().code, ErrorCode::NotYours);
        for name in [HUMAN, "Person", "", "a\nb", &"x".repeat(MAX_NAME + 1)] {
            assert_eq!(room.ask(name, snap(&person)).unwrap_err().code, ErrorCode::BadRequest, "{name}");
        }
    }

    #[test]
    fn only_this_pc_and_not_hearths_own_ports() {
        let room = Room::new();
        let endpoint = crate::serve::Endpoint { port: 4321, token: "x".into(), pid: 1 };
        endpoint.write(&room.desk.paths).unwrap();
        for (url, code) in [("http://example.com", ErrorCode::NotLocal), ("http://localhost:7480", ErrorCode::Refused), ("http://localhost:4321", ErrorCode::Refused)] {
            let op = Op::Open { url: url.into(), viewport: Preset::Desktop, label: None };
            assert_eq!(room.ask("a", op).unwrap_err().code, code, "{url}");
            assert_eq!(room.desk.human_open(url, Preset::Desktop, None).unwrap_err().code, code, "{url}");
        }
        assert!(room.desk.tabs().is_empty() && room.desk.ports().list().contains(&4321));
        let tab = room.open("a", None);
        room.fake.now.lock().unwrap().url = "https://example.com/".into();
        assert_eq!(room.ask("a", snap(&tab)).unwrap_err().code, ErrorCode::NotLocal, "a page that got away is not read");
    }

    #[test]
    fn a_page_that_cannot_be_made_leaves_none_behind() {
        let room = Room::new();
        room.fake.answers("Browser.getVersion", vec![Err(Fail::new(ErrorCode::Crashed, "x"))]);
        let op = Op::Open { url: "http://localhost".into(), viewport: Preset::Desktop, label: None };
        assert_eq!(room.ask("a", op).unwrap_err().code, ErrorCode::Crashed);
        assert!(room.desk.tabs().is_empty());
        assert_eq!(room.fake.names().last().unwrap(), "close t1");
    }

    #[test]
    fn a_page_that_sleeps_is_woken_and_told_its_size_again() {
        let room = Room::new();
        let first = room.open("a", None);
        for _ in 0..MAX_AWAKE {
            room.open("a", None);
        }
        assert!(room.row(&first).asleep, "a fourth is one too many");
        room.fake.names();
        room.ask("a", snap(&first)).unwrap();
        let names = room.fake.names();
        assert_eq!(names[0], "wake t1");
        assert!(names[1].starts_with("sleep ") && names.contains(&"Emulation.setDeviceMetricsOverride".to_string()), "{names:?}");
        assert!(!room.row(&first).asleep);
        room.ask("a", snap(&first)).unwrap();
        assert!(!room.fake.names().contains(&"Emulation.setDeviceMetricsOverride".to_string()), "once is enough");
    }

    #[test]
    fn a_picture_comes_with_the_last_errors() {
        let room = Room::new();
        let tab = room.open("a", None);
        for n in 0..7 {
            let params = json!({ "exceptionDetails": { "text": format!("broken {n}") } }).to_string();
            room.fake.console.lock().unwrap().push(ConsoleEvent::Cdp { method: "Runtime.exceptionThrown".into(), params });
        }
        let shot = room.ask("a", Op::Shot { tab: tab.clone() }).unwrap();
        assert!(std::path::Path::new(shot["path"].as_str().unwrap()).is_file());
        let text = shot["text"].as_str().unwrap();
        assert!(text.starts_with("<<< console t1 ") && !text.contains("broken 1") && text.contains("broken 2") && text.contains("broken 6"), "{text}");
        let console = room.ask("a", Op::Console { tab: tab.clone(), clear: true }).unwrap();
        assert!(console["errors"] == 7 && console["text"].as_str().unwrap().contains("exception: broken 0"), "{console}");
        assert_eq!(room.ask("a", Op::Console { tab, clear: false }).unwrap()["errors"], 0);
    }

    #[test]
    fn the_person_opens_sizes_and_reloads_without_waiting() {
        let room = Room::new();
        let tab = room.desk.human_open("http://localhost:3000/a", Preset::Desktop, Some("proj")).unwrap();
        room.until_asked("go t1");
        room.fake.names();
        room.desk.human_viewport(&tab, Preset::Mobile).unwrap();
        room.until_asked("Emulation.setUserAgentOverride");
        let size = room.fake.asked.lock().unwrap().iter().find(|(n, _)| n == "Emulation.setDeviceMetricsOverride").unwrap().1["width"].clone();
        assert_eq!(size, 390);
        room.fake.names();
        room.desk.human_reload(&tab).unwrap();
        assert_eq!(room.fake.names(), ["go t1"]);
        room.desk.human_select(Some(&tab)).unwrap();
        room.desk.human_pin(&tab, true).unwrap();
        let row = room.row(&tab);
        assert_eq!((row.owner_session.as_str(), row.pinned, row.viewport, row.url.as_str()), (HUMAN, true, Preset::Mobile, "http://localhost:3000/a"));
        room.desk.human_close(&tab).unwrap();
        assert_eq!(room.desk.human_close(&tab).unwrap_err().code, ErrorCode::NoTab);
    }

    #[test]
    fn a_page_the_person_opens_is_shown_before_it_may_sleep() {
        let room = Room::new();
        let seen = room.open("a", None);
        room.desk.human_select(Some(&seen)).unwrap();
        for _ in 0..MAX_AWAKE {
            let tab = room.desk.human_open("http://localhost:3000", Preset::Desktop, None).unwrap();
            room.until_asked(&format!("go {tab}"));
        }
        let asked: Vec<String> = room.fake.names();
        for (at, name) in asked.iter().enumerate() {
            if let Some(tab) = name.strip_prefix("sleep ") {
                assert!(asked[..at].contains(&format!("go {tab}")), "{asked:?}");
            }
        }
    }

    #[test]
    fn two_orders_for_one_page_take_turns() {
        let room = Room::new();
        let tab = room.open("a", None);
        let wait = |ms| Op::Act { tab: tab.clone(), act: PageAct::Wait { kind: WaitKind::Time, ms: Some(ms) } };
        let started = Instant::now();
        std::thread::scope(|s| {
            let both = [s.spawn(|| room.ask("a", wait(150))), s.spawn(|| room.ask("a", wait(150)))];
            for one in both {
                one.join().unwrap().unwrap();
            }
        });
        assert!(started.elapsed() >= Duration::from_millis(300), "{:?}", started.elapsed());
    }

    #[test]
    fn the_pages_of_a_session_that_is_over_are_asked_about_once() {
        let room = Room::new();
        room.open("a", None);
        room.open("a", None);
        room.desk.human_open("http://localhost:3000", Preset::Desktop, None).unwrap();
        let asked = Mutex::new(Vec::new());
        room.desk.sweep(|who| {
            // It may use the desk, which is not locked now.
            room.desk.tabs();
            asked.lock().unwrap().push(who.to_string());
            true
        });
        assert_eq!(*asked.lock().unwrap(), ["a"]);
        assert_eq!(room.desk.tabs().len(), 3, "they stay for a while yet");
    }

    #[test]
    fn an_order_goes_from_the_client_through_the_door_to_the_page() {
        let room = Room::new();
        let door = DevDoor::open(&room.desk.paths, Arc::clone(&room.desk)).unwrap();
        let client = DevClient::find(&room.desk.paths).unwrap();
        let own = format!("http://localhost:{}", door.port());
        let open = |url: &str| client.ask("a", None, Op::Open { url: url.into(), viewport: Preset::Mobile, label: None });
        assert_eq!(open(&own).unwrap_err().code, ErrorCode::Refused, "the door's own port");
        let opened = open("http://localhost:3000").unwrap();
        assert_eq!((&opened["tab"], &opened["loaded"]), (&json!("t1"), &json!(true)));
        let listed = client.ask("a", None, Op::List { all: false }).unwrap();
        let rows: Vec<TabRow> = serde_json::from_value(listed["tabs"].clone()).unwrap();
        assert_eq!((rows.len(), rows[0].viewport), (1, Preset::Mobile));
    }
}
