//! Pages of a dev server on this PC, shown in the Pages tab and used by agents (`hearth page`). What is allowed and whose a
//! page is, `hearth_core::dev_pages` decides ([`Desk`]); here are the browser it uses and its place in the window.
//!
//! - `engine`: the browser as `hearth-core` asks for it, and WebView2's locks. `host`: its windows and the queue of orders.
//!
//! The engine starts with the first page and ends with the last. An agent that opens a page adds it to the strip and nothing
//! else: the keyboard and what the person looks at stay as they are.

#[cfg(windows)]
mod engine;
#[cfg(windows)]
mod host;
#[cfg(all(test, windows))]
mod tests_engine;

use crate::ui::{Ids, RelayUiState};
use hearth_core::dev_pages::{BlockedPorts, Desk, DevDoor, Engine, ErrorCode, Fail, Preset, TabId, TabRow};
use hearth_core::{HearthConfig, HearthPaths, SessionRecord};
use hyperpane::platform::Ctx;
use hyperpane::widgets::{Id, Ui};
use std::collections::HashSet;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A page has news. The other native views have 140 to 142.
pub(crate) const TIMER_DEV: usize = 143;
const SWEEP_EVERY: Duration = Duration::from_secs(5);

/// The local pages of this window, and the door agents reach them by.
#[derive(Default)]
pub(crate) struct DevPages {
    desk: Option<Arc<Desk>>,
    door: Option<DevDoor>,
    /// The door being opened: that asks Windows for the rights of its file, which takes a moment.
    opening: Option<Receiver<Result<DevDoor, String>>>,
    #[cfg(windows)]
    host: Option<host::DevHost>,
    /// The strip as it was last told.
    rows: Vec<TabRow>,
    /// The page the desk knows the person looks at.
    looked_at: Option<TabId>,
    /// Sessions previously observed with an active `live` entry (so `live: None` alone never looks "ended").
    seen_live: HashSet<String>,
    swept: Option<Instant>,
    trouble: Option<String>,
}

impl DevPages {
    /// Once, when the window is there. No engine starts yet.
    pub(crate) fn start(&mut self, ctx: &Ctx, paths: &HearthPaths, dark: bool) {
        if self.desk.is_some() {
            return;
        }
        // Serve's port the desk looks up by itself, each time; the door's is added when it opens.
        let ports = BlockedPorts::new([HearthConfig::load(paths).gateway.port]);
        let Some(engine) = self.engine(ctx, paths, &ports, dark) else { return };
        let desk = Desk::new(engine, paths.clone(), ports);
        let (tell, told) = channel();
        let (paths, for_door) = (paths.clone(), desk.clone());
        let opens = std::thread::Builder::new().name("page-door-opens".into()).spawn(move || {
            let _ = tell.send(DevDoor::open(&paths, for_door));
        });
        match opens {
            Ok(_) => self.opening = Some(told),
            Err(e) => self.trouble = Some(format!("Agents cannot reach local pages: {e}")),
        }
        self.desk = Some(desk);
    }

    #[cfg(windows)]
    fn engine(&mut self, ctx: &Ctx, paths: &HearthPaths, ports: &BlockedPorts, dark: bool) -> Option<Arc<dyn Engine>> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_TIMER};
        let window = ctx.hwnd() as isize;
        let notify = move || {
            unsafe { PostMessageW(window as _, WM_TIMER, TIMER_DEV, 0) };
        };
        // Not the folder of the other pages: their engines have other switches.
        let folder = paths.hearth_state_dir.join("web").join("dev");
        match host::DevHost::new(window, ctx.scale, folder, ports.clone(), dark, Box::new(notify)) {
            Ok(host) => {
                let engine = host.engine();
                self.host = Some(host);
                Some(engine)
            }
            Err(why) => {
                self.trouble = Some(why);
                None
            }
        }
    }

    #[cfg(not(windows))]
    fn engine(&mut self, _ctx: &Ctx, _paths: &HearthPaths, _ports: &BlockedPorts, _dark: bool) -> Option<Arc<dyn Engine>> {
        Some(Arc::new(NoEngine))
    }

    /// Puts the selected page over `slot`; runs after every layout. A menu or a dialog over it hides it, and it stays the one
    /// the person looks at.
    pub(crate) fn placed(&mut self, ui: &Ui, state: &mut RelayUiState, slot: Id, ctx: &Ctx) {
        let Some(desk) = &self.desk else { return };
        let page = state.dev_pages.selected.clone().filter(|_| state.dev_page_on_screen());
        if page != self.looked_at {
            // It may have been closed since: the strip learns that with the next news.
            let _ = desk.human_select(page.as_ref());
            self.looked_at = page.clone();
        }
        #[cfg(windows)]
        if let Some(host) = &self.host {
            let place = page.filter(|_| ui.top_overlay().is_none()).and_then(|page| Some((page, place_of(ui, slot, ctx)?)));
            host.show(place);
        }
        #[cfg(not(windows))]
        let _ = (ui, slot, ctx);
    }

    /// Takes in what the pages did since the last time; for [`TIMER_DEV`] and once a second. The strip follows, and nothing
    /// else changes.
    pub(crate) fn tick(&mut self, ui: &mut Ui, state: &mut RelayUiState, ids: &mut Ids) {
        #[cfg(windows)]
        if let Some(host) = &self.host {
            host.news_taken();
        }
        if let Some(opened) = self.opening.as_ref().and_then(|o| o.try_recv().ok()) {
            self.opening = None;
            match opened {
                Ok(door) => self.door = Some(door),
                Err(why) => self.trouble = Some(format!("Agents cannot reach local pages: {why}")),
            }
        }
        let Some(desk) = &self.desk else { return };
        // It may have been changed in the settings.
        desk.ports().add(state.config.gateway.port);
        let mut rows = desk.tabs();
        // That goes on by itself, and is no news.
        rows.iter_mut().for_each(|row| row.last_used_ms = 0);
        if rows != self.rows {
            self.rows.clone_from(&rows);
            state.set_dev_tabs(ui, ids, rows);
        }
    }

    /// Lets pages sleep and go when their time has come; call it once a second.
    /// Reports a session as ended only when it is archived, OR when we previously saw it with a live process
    /// that has since exited and Hearth is not running a turn for it. Never guesses when `live` was never observed.
    pub(crate) fn sweep(&mut self, sessions: &[SessionRecord], is_running: impl Fn(&str) -> bool) {
        let Some(desk) = self.desk.as_ref().filter(|_| self.swept.is_none_or(|at| at.elapsed() >= SWEEP_EVERY)) else { return };
        self.swept = Some(Instant::now());
        update_seen_live(&mut self.seen_live, sessions);
        let seen_live = &self.seen_live;
        desk.sweep(|owner| session_ended(owner, sessions, seen_live, &is_running));
    }

    /// Why there are no local pages, or none for agents. Said once.
    pub(crate) fn take_trouble(&mut self) -> Option<String> {
        self.trouble.take()
    }

    // ---- What the person does ----
    //
    // None of these waits for the browser.

    pub(crate) fn human_open(&self, url: &str, viewport: Preset, project: Option<&str>) -> Result<TabId, Fail> {
        self.there()?.human_open(url, viewport, project)
    }

    pub(crate) fn human_select(&mut self, tab: Option<&TabId>) -> Result<(), Fail> {
        self.there()?.human_select(tab)?;
        self.looked_at = tab.cloned();
        Ok(())
    }

    pub(crate) fn human_pin(&self, tab: &TabId, pinned: bool) -> Result<(), Fail> {
        self.there()?.human_pin(tab, pinned)
    }

    pub(crate) fn human_close(&self, tab: &TabId) -> Result<(), Fail> {
        self.there()?.human_close(tab)
    }

    pub(crate) fn human_viewport(&self, tab: &TabId, viewport: Preset) -> Result<(), Fail> {
        self.there()?.human_viewport(tab, viewport)
    }

    pub(crate) fn human_reload(&self, tab: &TabId) -> Result<(), Fail> {
        self.there()?.human_reload(tab)
    }

    fn there(&self) -> Result<&Arc<Desk>, Fail> {
        self.desk.as_ref().ok_or_else(|| Fail::new(ErrorCode::Engine, "Local pages did not start in this window. Close Hearth and open it again."))
    }
}

impl Drop for DevPages {
    /// The pages first: whoever still waits for one gets an answer, so the door need not wait for them.
    fn drop(&mut self) {
        #[cfg(windows)]
        drop(self.host.take());
        drop(self.door.take());
    }
}

/// Notes sessions currently reported as live and drops ids that are no longer in the snapshot.
fn update_seen_live(seen_live: &mut HashSet<String>, sessions: &[SessionRecord]) {
    seen_live.retain(|id| sessions.iter().any(|s| s.id == *id));
    for s in sessions {
        if s.live.is_some() {
            seen_live.insert(s.id.clone());
        }
    }
}

/// True only when `owner` is known to have ended (archived, or previously observed live and now neither live nor running).
fn session_ended(owner: &str, sessions: &[SessionRecord], seen_live: &HashSet<String>, is_running: &impl Fn(&str) -> bool) -> bool {
    sessions.iter().any(|s| {
        s.id == owner
            && (s.archived || (seen_live.contains(owner) && s.live.is_none() && !is_running(owner)))
    })
}

/// The place of `slot` in pixels of the window; none while it takes no room.
#[cfg(windows)]
fn place_of(ui: &Ui, slot: Id, ctx: &Ctx) -> Option<host::Slot> {
    let (whole, seen) = (ui.nodes[slot].rect, ui.nodes[slot].vis);
    let px = |a: f32| (a * ctx.scale).round() as i32;
    let of = |left: f32, top: f32, right: f32, bottom: f32| [px(left), px(top), px(right) - px(left), px(bottom) - px(top)];
    (whole.w > 0.0 && whole.h > 0.0).then(|| host::Slot {
        place: of(whole.x, whole.y, whole.right(), whole.bottom()),
        seen: of(seen.x, seen.y, seen.right(), seen.bottom()),
        scale: ctx.scale,
    })
}

/// There is no browser for local pages on this system yet.
#[cfg(not(windows))]
struct NoEngine;

#[cfg(not(windows))]
impl NoEngine {
    fn no<T>() -> Result<T, Fail> {
        Err(Fail::new(ErrorCode::Engine, "Hearth shows local pages on Windows only."))
    }
}

#[cfg(not(windows))]
impl Engine for NoEngine {
    fn open(&self, _tab: &TabId, _viewport: hearth_core::dev_pages::Viewport) -> Result<(), Fail> {
        Self::no()
    }
    fn go(&self, _tab: &TabId, _url: &hearth_core::dev_pages::LocalUrl) -> Result<(), Fail> {
        Self::no()
    }
    fn wake(&self, _tab: &TabId) -> Result<(), Fail> {
        Self::no()
    }
    fn sleep(&self, _tab: &TabId) -> Result<(), Fail> {
        Self::no()
    }
    fn close(&self, _tab: &TabId) {}
    fn cdp(&self, _tab: &TabId, _method: &'static str, _params: serde_json::Value, _within: Duration) -> Result<String, Fail> {
        Self::no()
    }
    fn page(&self, _tab: &TabId) -> Result<hearth_core::dev_pages::PageNow, Fail> {
        Self::no()
    }
    fn drain_console(&self, _tab: &TabId) -> Vec<hearth_core::dev_pages::ConsoleEvent> {
        Vec::new()
    }
    fn drain_blocked(&self, _tab: &TabId) -> Vec<String> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hearth_core::{LiveState, LiveStatus, Provider, SessionStatus, TokenUsage};

    fn claude_session(id: &str, live: bool, archived: bool) -> SessionRecord {
        SessionRecord {
            id: id.into(),
            provider: Provider::Anthropic,
            model: "claude".into(),
            title: "t".into(),
            repo: "hearth".into(),
            cwd: None,
            branch: None,
            status: SessionStatus::Idle,
            last_role: String::new(),
            last_message: String::new(),
            recent_messages: Vec::new(),
            started_at: None,
            updated_at: None,
            last_turn_secs: None,
            active_secs: 0.0,
            turn_count: 1,
            tokens: TokenUsage::default(),
            images: Vec::new(),
            source_path: None,
            is_subagent: false,
            pending_questions: Vec::new(),
            archived,
            pinned: false,
            notes: String::new(),
            parent_session_id: None,
            custom_title: None,
            live: live.then(|| LiveState { status: LiveStatus::Idle, since: None, name: None, asks: false }),
            work: Default::default(),
        }
    }

    #[test]
    fn session_ended_never_closes_claude_session_never_seen_live() {
        let mut seen = HashSet::new();
        let sessions = vec![
            claude_session("never-live", false, false),
            claude_session("was-live", true, false),
            claude_session("archived", false, true),
        ];
        update_seen_live(&mut seen, &sessions);
        assert!(!session_ended("never-live", &sessions, &seen, &|_| false));
        assert!(!session_ended("was-live", &sessions, &seen, &|_| false));
        assert!(session_ended("archived", &sessions, &seen, &|_| false));

        // Now `was-live` exits (`live: None`), while `never-live` still has `live: None`.
        let later = vec![
            claude_session("never-live", false, false),
            claude_session("was-live", false, false),
        ];
        update_seen_live(&mut seen, &later);
        assert!(!session_ended("never-live", &later, &seen, &|_| false), "never observed live must not be treated as ended");
        assert!(!session_ended("was-live", &later, &seen, &|id| id == "was-live"), "running in Hearth is not ended");
        assert!(session_ended("was-live", &later, &seen, &|_| false), "exited after being seen live is ended");
    }
}
