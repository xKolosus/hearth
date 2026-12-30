//! Which pages are open, whose they are, and which may sleep or go. Pure: no clock, no browser, no threads. The time comes
//! in as an argument, and what follows from an answer is the caller's to do.

use super::address::LocalUrl;
use super::console::ConsoleLog;
use super::protocol::{ErrorCode, Fail, TabId, TabRow};
use super::snap::shown;
use super::viewport::Preset;
use std::collections::{BTreeSet, HashMap};
use std::time::{Duration, Instant};

/// Open at once, whoever opened them.
pub const MAX_TABS: usize = 8;
/// Of one session. The person has no such limit.
pub const MAX_PER_SESSION: usize = 4;
/// Pages that run at once; each takes the memory of a browser's tab.
pub const MAX_AWAKE: usize = 3;
/// A page nobody used or saw for this long sleeps.
pub const SLEEP_AFTER: Duration = Duration::from_secs(120);
pub const CLOSE_UNPINNED_AFTER: Duration = Duration::from_secs(30 * 60);
/// How long the pages of a session that has ended stay, for one that comes back.
pub const CLOSE_ENDED_OWNER_AFTER: Duration = Duration::from_secs(120);

/// The owner of the pages the person opened. No session may call itself this.
pub const HUMAN: &str = "person";

const MAX_TITLE: usize = 120;

/// The references of one snapshot. They hold for the document it was taken of and no other.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SnapRefs {
    pub generation: u64,
    pub map: HashMap<String, i64>,
}

impl SnapRefs {
    /// The browser's number for the element that `reference` names, when the page shows document `generation`.
    pub fn node(&self, reference: &str, generation: u64) -> Result<i64, Fail> {
        if self.generation != generation {
            return Err(stale());
        }
        let unknown = || Fail::new(ErrorCode::NotFound, format!("The last snapshot has no {}.", shown(reference, 40)));
        self.map.get(reference).copied().ok_or_else(unknown)
    }
}

/// The answer to a reference that no longer says which element is meant.
pub(super) fn stale() -> Fail {
    Fail::new(ErrorCode::Stale, "The page has changed since the snapshot. Take a new one and use its references.")
}

pub(super) fn no_tab() -> Fail {
    Fail::new(ErrorCode::NoTab, "There is no such page. It may have been closed.")
}

/// What is known when a page is opened.
pub struct NewTab<'a> {
    pub owner: &'a str,
    pub project: Option<String>,
    pub label: Option<String>,
    pub url: LocalUrl,
    pub viewport: Preset,
}

struct Tab {
    id: TabId,
    owner: String,
    project: Option<String>,
    label: Option<String>,
    url: LocalUrl,
    title: String,
    viewport: Preset,
    /// The browser has been told `viewport` since the page last woke.
    dressed: bool,
    asleep: bool,
    pinned: bool,
    on_screen: bool,
    busy: bool,
    last_used: Instant,
    /// When its owner was first seen to have ended.
    ended_since: Option<Instant>,
    refs: Option<SnapRefs>,
    console: ConsoleLog,
}

/// What to do now. Nothing of it is done yet: say so with [`Registry::slept`] and [`Registry::remove`].
#[derive(Debug, Default, PartialEq, Eq)]
pub struct SweepPlan {
    pub to_sleep: Vec<TabId>,
    pub to_close: Vec<TabId>,
}

/// At most [`MAX_TABS`], the oldest first.
#[derive(Default)]
pub struct Registry {
    tabs: Vec<Tab>,
    given: u64,
}

impl Registry {
    fn tab(&self, id: &TabId) -> Result<&Tab, Fail> {
        self.tabs.iter().find(|t| t.id == *id).ok_or_else(no_tab)
    }

    fn tab_mut(&mut self, id: &TabId) -> Result<&mut Tab, Fail> {
        self.tabs.iter_mut().find(|t| t.id == *id).ok_or_else(no_tab)
    }

    /// Whether `caller` may use `id`. The answer to one who may not says nothing about the page.
    pub fn check(&self, caller: &str, id: &TabId) -> Result<(), Fail> {
        if self.tab(id)?.owner != caller {
            return Err(Fail::new(ErrorCode::NotYours, "That page belongs to someone else. Open one of your own."));
        }
        Ok(())
    }

    fn own(&mut self, caller: &str, id: &TabId) -> Result<&mut Tab, Fail> {
        self.check(caller, id)?;
        self.tab_mut(id)
    }

    /// A page of a session's, which is busy until [`Registry::end`].
    pub fn open(&mut self, new: NewTab, now: Instant) -> Result<TabId, Fail> {
        if self.tabs.iter().filter(|t| t.owner == new.owner).count() >= MAX_PER_SESSION {
            return Err(Fail::new(ErrorCode::Full, format!("You have {MAX_PER_SESSION} pages open, which is the most. Close one first.")));
        }
        self.add(new, now)
    }

    /// A page of the person's own, busy the same way: it may not be put to sleep before it was ever shown.
    pub fn human_open(&mut self, new: NewTab, now: Instant) -> Result<TabId, Fail> {
        self.add(NewTab { owner: HUMAN, ..new }, now)
    }

    fn add(&mut self, new: NewTab, now: Instant) -> Result<TabId, Fail> {
        if self.tabs.len() >= MAX_TABS {
            return Err(Fail::new(ErrorCode::Full, format!("{MAX_TABS} pages are open, which is the most. One has to be closed first.")));
        }
        self.given += 1;
        let id = TabId(format!("t{}", self.given));
        self.tabs.push(Tab {
            id: id.clone(),
            owner: new.owner.to_string(),
            project: new.project,
            label: new.label,
            url: new.url,
            title: String::new(),
            viewport: new.viewport,
            dressed: false,
            asleep: false,
            pinned: false,
            on_screen: false,
            busy: true,
            last_used: now,
            ended_since: None,
            refs: None,
            console: ConsoleLog::default(),
        });
        Ok(id)
    }

    /// The caller's page with this label.
    pub fn labelled(&self, caller: &str, label: &str) -> Option<TabId> {
        self.tabs.iter().find(|t| t.owner == caller && t.label.as_deref() == Some(label)).map(|t| t.id.clone())
    }

    /// Takes the page for one order; `false` while another is carried out. It stays taken until [`Registry::end`].
    pub fn begin(&mut self, caller: &str, id: &TabId, now: Instant) -> Result<bool, Fail> {
        let tab = self.own(caller, id)?;
        if tab.busy {
            return Ok(false);
        }
        (tab.busy, tab.last_used) = (true, now);
        Ok(true)
    }

    pub fn end(&mut self, id: &TabId, now: Instant) {
        if let Ok(tab) = self.tab_mut(id) {
            (tab.busy, tab.last_used) = (false, now);
        }
    }

    /// Forgets the page. The caller has checked who asks.
    pub fn remove(&mut self, id: &TabId) {
        self.tabs.retain(|t| t.id != *id);
    }

    pub fn set_viewport(&mut self, caller: &str, id: &TabId, viewport: Preset) -> Result<(), Fail> {
        self.check(caller, id)?;
        self.human_viewport(id, viewport)
    }

    pub fn human_viewport(&mut self, id: &TabId, viewport: Preset) -> Result<(), Fail> {
        let tab = self.tab_mut(id)?;
        (tab.viewport, tab.dressed) = (viewport, false);
        Ok(())
    }

    /// The page the person looks at now, or none.
    pub fn human_select(&mut self, id: Option<&TabId>, now: Instant) -> Result<(), Fail> {
        if let Some(id) = id {
            self.tab(id)?;
        }
        for tab in &mut self.tabs {
            let on_screen = Some(&tab.id) == id;
            // The page the person leaves was in use until now.
            if on_screen || tab.on_screen {
                tab.last_used = now;
            }
            tab.on_screen = on_screen;
        }
        Ok(())
    }

    /// A pinned page is never closed by itself. It may sleep.
    pub fn human_pin(&mut self, id: &TabId, pinned: bool) -> Result<(), Fail> {
        self.tab_mut(id)?.pinned = pinned;
        Ok(())
    }

    pub fn viewport(&self, id: &TabId) -> Result<Preset, Fail> {
        Ok(self.tab(id)?.viewport)
    }

    /// How the page should look, when the browser has not been told yet. A page that sleeps is told once it wakes.
    pub fn undressed(&self, id: &TabId) -> Result<Option<Preset>, Fail> {
        let tab = self.tab(id)?;
        Ok((!tab.dressed && !tab.asleep).then_some(tab.viewport))
    }

    /// The browser was told `viewport`. When another was asked for since, that one is still to be told.
    pub fn dressed(&mut self, id: &TabId, viewport: Preset) {
        if let Ok(tab) = self.tab_mut(id) {
            tab.dressed = tab.viewport == viewport && !tab.asleep;
        }
    }

    pub fn asleep(&self, id: &TabId) -> Result<bool, Fail> {
        Ok(self.tab(id)?.asleep)
    }

    pub fn slept(&mut self, id: &TabId) {
        if let Ok(tab) = self.tab_mut(id) {
            (tab.asleep, tab.dressed) = (true, false);
        }
    }

    pub fn woke(&mut self, id: &TabId, now: Instant) {
        if let Ok(tab) = self.tab_mut(id) {
            (tab.asleep, tab.dressed, tab.last_used) = (false, false, now);
        }
    }

    pub fn url(&self, id: &TabId) -> Result<LocalUrl, Fail> {
        Ok(self.tab(id)?.url.clone())
    }

    /// The page is loaded on purpose, from `url`: what its console said and what a snapshot saw is past.
    pub fn loads(&mut self, id: &TabId, url: LocalUrl) {
        if let Ok(tab) = self.tab_mut(id) {
            (tab.url, tab.refs) = (url, None);
            tab.console.clear();
        }
    }

    /// What the page shows now. References to another document are forgotten.
    pub fn saw(&mut self, id: &TabId, generation: u64, url: &str, title: &str) {
        let Ok(tab) = self.tab_mut(id) else { return };
        // An empty page, or the browser's own when nothing answered: the address that was asked for stays.
        if let Ok(url) = LocalUrl::parse(url, &[]) {
            tab.url = url;
        }
        tab.title = shown(title, MAX_TITLE);
        if tab.refs.as_ref().is_some_and(|r| r.generation != generation) {
            tab.refs = None;
        }
    }

    pub fn remember(&mut self, id: &TabId, refs: SnapRefs) {
        if let Ok(tab) = self.tab_mut(id) {
            tab.refs = Some(refs);
        }
    }

    /// Of the page's last snapshot, while they hold.
    pub fn refs(&self, id: &TabId) -> Option<SnapRefs> {
        self.tab(id).ok()?.refs.clone()
    }

    pub fn console(&self, caller: &str, id: &TabId) -> Result<&ConsoleLog, Fail> {
        self.check(caller, id)?;
        Ok(&self.tab(id)?.console)
    }

    pub fn console_mut(&mut self, id: &TabId) -> Option<&mut ConsoleLog> {
        self.tab_mut(id).ok().map(|t| &mut t.console)
    }

    pub fn ids(&self) -> Vec<TabId> {
        self.tabs.iter().map(|t| t.id.clone()).collect()
    }

    /// The sessions that have pages; not the person.
    pub fn owners(&self) -> BTreeSet<String> {
        self.tabs.iter().filter(|t| t.owner != HUMAN).map(|t| t.owner.clone()).collect()
    }

    /// The caller's pages; with `all` the others' too, but of those only that they are there and at which server.
    pub fn list(&self, caller: &str, all: bool, now: Instant) -> Vec<TabRow> {
        let row = |t: &Tab| match t.owner == caller {
            true => Some(t.row(now)),
            false => all.then(|| {
                let whole = t.row(now);
                TabRow {
                    owner_session: String::new(),
                    url: whole.origin.clone(),
                    title: String::new(),
                    label: None,
                    project: None,
                    errors: 0,
                    blocked_hosts: Vec::new(),
                    ..whole
                }
            }),
        };
        self.tabs.iter().filter_map(row).collect()
    }

    /// Everything, for the person's window.
    pub fn human_list(&self, now: Instant) -> Vec<TabRow> {
        self.tabs.iter().map(|t| t.row(now)).collect()
    }

    /// The pages that must sleep now so that no more than [`MAX_AWAKE`] run. One in use or in sight never does, so there can
    /// be more for a while.
    pub fn too_many_awake(&self) -> Vec<TabId> {
        self.sleepers(&[], |_| false)
    }

    /// `owner_ended` says of a session whether it is known to be over; one that cannot be told is not.
    pub fn sweep(&mut self, now: Instant, owner_ended: impl Fn(&str) -> bool) -> SweepPlan {
        let mut to_close = Vec::new();
        for tab in &mut self.tabs {
            let ended = tab.owner != HUMAN && owner_ended(&tab.owner);
            tab.ended_since = if ended { tab.ended_since.or(Some(now)) } else { None };
            let past = |since: Instant, after: Duration| now.saturating_duration_since(since) >= after;
            let old = past(tab.last_used, CLOSE_UNPINNED_AFTER)
                || (past(tab.last_used, CLOSE_ENDED_OWNER_AFTER)
                    && tab.ended_since.is_some_and(|since| past(since, CLOSE_ENDED_OWNER_AFTER)));
            if old && !tab.pinned && !tab.busy && !tab.on_screen {
                to_close.push(tab.id.clone());
            }
        }
        let to_sleep = self.sleepers(&to_close, |t| now.saturating_duration_since(t.last_used) >= SLEEP_AFTER);
        SweepPlan { to_sleep, to_close }
    }

    /// Of the pages that stay: those that are `tired`, and the longest unused beyond [`MAX_AWAKE`].
    fn sleepers(&self, closing: &[TabId], tired: impl Fn(&Tab) -> bool) -> Vec<TabId> {
        let mut awake: Vec<&Tab> = self.tabs.iter().filter(|t| !t.asleep && !closing.contains(&t.id)).collect();
        let mut running = awake.len();
        awake.retain(|t| !t.busy && !t.on_screen);
        awake.sort_by_key(|t| t.last_used);
        let mut sleepers = Vec::new();
        for tab in awake {
            if running > MAX_AWAKE || tired(tab) {
                running -= 1;
                sleepers.push(tab.id.clone());
            }
        }
        sleepers
    }
}

impl Tab {
    fn row(&self, now: Instant) -> TabRow {
        TabRow {
            id: self.id.clone(),
            owner_session: self.owner.clone(),
            project: self.project.clone(),
            label: self.label.clone(),
            url: self.url.as_str().to_string(),
            origin: self.url.origin(),
            title: self.title.clone(),
            viewport: self.viewport,
            asleep: self.asleep,
            pinned: self.pinned,
            errors: self.console.errors(),
            blocked_hosts: self.console.blocked().into_iter().map(|(host, _)| host).collect(),
            busy: self.busy,
            last_used_ms: now.saturating_duration_since(self.last_used).as_millis() as u64,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dev_pages::console::Level;

    /// Pages opened at one moment, and the time after it.
    struct Pages {
        all: Registry,
        start: Instant,
    }

    impl Pages {
        fn new() -> Pages {
            Pages { all: Registry::default(), start: Instant::now() }
        }

        fn at(&self, secs: u64) -> Instant {
            self.start + Duration::from_secs(secs)
        }

        fn new_tab(owner: &str) -> NewTab<'_> {
            let url = LocalUrl::parse("http://localhost:3000/private?token=1", &[]).unwrap();
            NewTab { owner, project: Some("proj".into()), label: Some("home".into()), url, viewport: Preset::Desktop }
        }

        fn try_open(&mut self, owner: &str, secs: u64) -> Result<TabId, Fail> {
            let now = self.at(secs);
            self.all.open(Self::new_tab(owner), now)
        }

        /// Opened, and the order that opened it done.
        fn open(&mut self, owner: &str, secs: u64) -> TabId {
            let id = self.try_open(owner, secs).unwrap();
            self.all.end(&id, self.at(secs));
            id
        }

        fn sweep(&mut self, secs: u64) -> SweepPlan {
            self.all.sweep(self.at(secs), |_| false)
        }
    }

    fn code<T>(r: Result<T, Fail>) -> ErrorCode {
        r.err().expect("refused").code
    }

    #[test]
    fn a_session_has_four_pages_and_all_together_eight() {
        let mut p = Pages::new();
        for _ in 0..MAX_PER_SESSION {
            p.open("a", 0);
        }
        assert_eq!(code(p.try_open("a", 0)), ErrorCode::Full);
        for _ in 0..3 {
            p.open("b", 0);
        }
        let now = p.at(0);
        p.all.human_open(Pages::new_tab("whoever"), now).unwrap();
        assert_eq!(p.all.human_list(now).last().unwrap().owner_session, HUMAN);
        assert_eq!(code(p.try_open("b", 0)), ErrorCode::Full);
        assert_eq!(code(p.all.human_open(Pages::new_tab(HUMAN), now)), ErrorCode::Full);
    }

    #[test]
    fn the_person_may_have_more_than_a_session() {
        let mut p = Pages::new();
        let now = p.at(0);
        for _ in 0..MAX_TABS {
            p.all.human_open(Pages::new_tab(HUMAN), now).unwrap();
        }
    }

    #[test]
    fn a_name_is_never_given_out_twice() {
        let mut p = Pages::new();
        let (one, two) = (p.open("a", 0), p.open("a", 0));
        assert_eq!((one.0.as_str(), two.0.as_str()), ("t1", "t2"));
        p.all.remove(&two);
        assert_eq!(p.open("a", 0).0, "t3");
        for odd in ["t2", "t01", "T1", "", "../t1"] {
            assert_eq!(code(p.all.check("a", &TabId(odd.into()))), ErrorCode::NoTab, "{odd}");
        }
    }

    #[test]
    fn nobody_uses_the_page_of_another() {
        let mut p = Pages::new();
        let id = p.open("a", 0);
        let now = p.at(1);
        assert_eq!(code(p.all.begin("b", &id, now)), ErrorCode::NotYours);
        assert_eq!(code(p.all.console("b", &id)), ErrorCode::NotYours);
        assert_eq!(code(p.all.set_viewport("b", &id, Preset::Mobile)), ErrorCode::NotYours);
        assert_eq!(p.all.labelled("b", "home"), None);
        let said = p.all.check("b", &id).unwrap_err().say;
        assert!(!["localhost", "home", "proj", "t1"].iter().any(|w| said.contains(w)), "{said}");
        assert_eq!(p.all.labelled("a", "home"), Some(id.clone()));
        // The person's window needs no leave.
        p.all.human_viewport(&id, Preset::Mobile).unwrap();
        p.all.human_pin(&id, true).unwrap();
        p.all.human_select(Some(&id), now).unwrap();
        assert_eq!(p.all.viewport(&id), Ok(Preset::Mobile));
    }

    #[test]
    fn of_anothers_page_only_the_server_is_told() {
        let mut p = Pages::new();
        let (mine, other) = (p.open("a", 0), p.open("b", 0));
        for id in [&mine, &other] {
            p.all.saw(id, 1, "http://localhost:3000/private?token=2", "Secret plan");
            p.all.console_mut(id).unwrap().note(Level::Error, "x");
            p.all.console_mut(id).unwrap().block("example.com");
        }
        let now = p.at(3);
        assert_eq!(p.all.list("a", false, now).len(), 1);
        let rows = p.all.list("a", true, now);
        assert_eq!((rows[0].url.as_str(), rows[0].title.as_str(), rows[0].errors), ("http://localhost:3000/private?token=2", "Secret plan", 1));
        assert_eq!((rows[0].last_used_ms, rows[0].label.as_deref()), (3000, Some("home")));
        let theirs = &rows[1];
        assert_eq!((theirs.owner_session.as_str(), theirs.origin.as_str(), theirs.url.as_str(), theirs.title.as_str()), ("", "http://localhost:3000", "http://localhost:3000", ""));
        assert_eq!((theirs.label.as_ref(), theirs.project.as_ref(), theirs.errors, theirs.blocked_hosts.len()), (None, None, 0, 0));
        assert_eq!(p.all.human_list(now)[1].title, "Secret plan");
    }

    #[test]
    fn one_order_at_a_time() {
        let mut p = Pages::new();
        let id = p.try_open("a", 0).unwrap();
        let now = p.at(1);
        assert_eq!(p.all.begin("a", &id, now), Ok(false), "still being opened");
        p.all.end(&id, now);
        assert_eq!(p.all.begin("a", &id, now), Ok(true));
        assert_eq!(p.all.begin("a", &id, now), Ok(false));
        p.all.end(&id, now);
        assert_eq!(p.all.begin("a", &id, now), Ok(true));
    }

    #[test]
    fn beyond_three_the_longest_unused_sleeps_first() {
        let mut p = Pages::new();
        let ids = [p.open("a", 3), p.open("a", 1), p.open("a", 2), p.open("b", 4), p.open("b", 5)];
        assert_eq!(p.all.too_many_awake(), [ids[1].clone(), ids[2].clone()]);
        assert_eq!(p.sweep(6), SweepPlan { to_sleep: vec![ids[1].clone(), ids[2].clone()], to_close: vec![] });
        p.all.slept(&ids[1]);
        assert_eq!(p.all.too_many_awake(), [ids[2].clone()], "one that sleeps no longer counts");
    }

    #[test]
    fn a_page_in_sight_or_in_use_never_sleeps() {
        let mut p = Pages::new();
        let ids = [p.open("a", 0), p.open("a", 0), p.open("a", 0)];
        let (now, later) = (p.at(0), 119);
        p.all.human_select(Some(&ids[0]), now).unwrap();
        p.all.begin("a", &ids[1], now).unwrap();
        assert_eq!(p.sweep(later), SweepPlan::default());
        assert_eq!(p.sweep(120).to_sleep, [ids[2].clone()]);
        assert!(p.sweep(100_000).to_sleep.is_empty(), "the third goes, the others stay as they are");
        assert_eq!(p.sweep(100_000).to_close, [ids[2].clone()]);
        // Once the person looks elsewhere its time begins.
        p.all.human_select(None, p.at(200)).unwrap();
        assert!(!p.sweep(319).to_sleep.contains(&ids[0]));
        assert!(p.sweep(320).to_sleep.contains(&ids[0]));
    }

    #[test]
    fn a_page_unused_for_half_an_hour_goes_unless_it_is_pinned() {
        let mut p = Pages::new();
        let (kept, goes) = (p.open("a", 0), p.open("a", 0));
        p.all.human_pin(&kept, true).unwrap();
        let half_an_hour = CLOSE_UNPINNED_AFTER.as_secs();
        assert!(p.sweep(half_an_hour - 1).to_close.is_empty());
        assert_eq!(p.sweep(half_an_hour), SweepPlan { to_sleep: vec![kept], to_close: vec![goes] });
    }

    #[test]
    fn the_pages_of_a_session_that_ended_go_after_two_minutes() {
        let mut p = Pages::new();
        let (gone, stays) = (p.open("a", 0), p.open("b", 0));
        let now = p.at(0);
        let person = p.all.human_open(Pages::new_tab(HUMAN), now).unwrap();
        p.all.end(&person, now);
        let ended = |who: &str| who != "b";
        assert_eq!(p.all.owners(), BTreeSet::from(["a".to_string(), "b".to_string()]));
        assert!(p.all.sweep(p.at(10), ended).to_close.is_empty());
        assert!(p.all.sweep(p.at(129), ended).to_close.is_empty());
        // It was there again for a moment: the time starts anew.
        assert!(p.sweep(130).to_close.is_empty());
        assert!(p.all.sweep(p.at(140), ended).to_close.is_empty());
        assert!(p.all.sweep(p.at(259), ended).to_close.is_empty());
        assert_eq!(p.all.sweep(p.at(260), ended), SweepPlan { to_sleep: vec![stays, person], to_close: vec![gone.clone()] });
        p.all.human_pin(&gone, true).unwrap();
        assert!(p.all.sweep(p.at(260), ended).to_close.is_empty());
    }

    #[test]
    fn a_session_whose_end_is_unknown_or_whose_page_was_just_used_keeps_its_page() {
        let mut p = Pages::new();
        let (unknown, active) = (p.open("unknown", 0), p.open("active", 0));
        // When `owner_ended` cannot tell (returns false), the tab survives past 120 s.
        assert!(p.all.sweep(p.at(10), |_| false).to_close.is_empty());
        assert!(p.all.sweep(p.at(300), |_| false).to_close.is_empty());
        // Even if `owner_ended` starts returning true, a tab used within 120 s stays open until idle for 120 s.
        assert!(p.all.sweep(p.at(10), |who| who == "active").to_close.is_empty());
        p.all.begin("active", &active, p.at(100)).unwrap();
        p.all.end(&active, p.at(100));
        assert!(p.all.sweep(p.at(150), |who| who == "active").to_close.is_empty());
        assert_eq!(p.all.sweep(p.at(220), |who| who == "active").to_close, vec![active]);
        assert!(p.all.human_list(p.at(220)).iter().any(|r| r.id == unknown));
    }

    #[test]
    fn references_hold_for_one_document_only() {
        let mut p = Pages::new();
        let id = p.open("a", 0);
        let refs = SnapRefs { generation: 4, map: HashMap::from([("@e1".to_string(), 77)]) };
        assert_eq!(refs.node("@e1", 4), Ok(77));
        assert_eq!(code(refs.node("@e2", 4)), ErrorCode::NotFound);
        assert_eq!(code(refs.node("@e1", 5)), ErrorCode::Stale);
        p.all.remember(&id, refs.clone());
        p.all.saw(&id, 4, "http://localhost:3000/", "");
        assert_eq!(p.all.refs(&id), Some(refs.clone()));
        p.all.saw(&id, 5, "http://localhost:3000/", "");
        assert_eq!(p.all.refs(&id), None);
        p.all.remember(&id, refs);
        p.all.loads(&id, LocalUrl::parse("http://localhost:4000", &[]).unwrap());
        assert_eq!((p.all.refs(&id), p.all.url(&id).unwrap().port()), (None, 4000));
    }

    #[test]
    fn a_page_is_told_its_size_again_after_it_changes_and_after_sleep() {
        let mut p = Pages::new();
        let id = p.open("a", 0);
        assert_eq!(p.all.undressed(&id), Ok(Some(Preset::Desktop)));
        p.all.human_viewport(&id, Preset::Mobile).unwrap();
        p.all.dressed(&id, Preset::Desktop);
        assert_eq!(p.all.undressed(&id), Ok(Some(Preset::Mobile)), "asked for while the other was being told");
        p.all.dressed(&id, Preset::Mobile);
        assert_eq!(p.all.undressed(&id), Ok(None));
        p.all.slept(&id);
        assert_eq!((p.all.asleep(&id), p.all.undressed(&id)), (Ok(true), Ok(None)));
        p.all.woke(&id, p.at(1));
        assert_eq!((p.all.asleep(&id), p.all.undressed(&id)), (Ok(false), Ok(Some(Preset::Mobile))));
    }

    #[test]
    fn a_page_that_shows_nothing_of_this_pc_keeps_the_address_it_was_given() {
        let mut p = Pages::new();
        let id = p.open("a", 0);
        for url in ["about:blank", "", "chrome-error://chromewebdata/"] {
            p.all.saw(&id, 1, url, "t");
            assert_eq!(p.all.url(&id).unwrap().as_str(), "http://localhost:3000/private?token=1");
        }
    }
}
