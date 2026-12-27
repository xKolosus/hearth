//! What the PCs' agents came to while the app was off the screen, for Android's notifications: an agent that needs you, one
//! that finished. [`Tracker`] says what changed between two lists of one PC; [`Watcher`] asks every saved PC and hands what
//! it found on, one event at a time, as lines of text (`java.rs` gives them to the Java service).
//!
//! It only reads what the phone keeps: a pairing is never written or removed here.

use crate::data::{self, Session};
use crate::link::{pc_files, Answer, CancelSlot, Fail, Pc, LOST_AFTER};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// The pause between two looks at a PC that answers: an agent at work changes its list every second.
const BREATHER: Duration = Duration::from_secs(1);
/// A PC that does not answer is tried often at first, and after [`PATIENT`] only every [`SELDOM`] that the phone is awake.
const SLOWER: Duration = Duration::from_secs(5);
const SOON: Duration = Duration::from_secs(30);
const PATIENT: Duration = Duration::from_secs(2 * 60);
const SELDOM: Duration = Duration::from_secs(5 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    NeedsYou,
    Working,
    Resting,
}

fn state(s: &Session, before: Option<State>) -> State {
    if s.needs_you {
        State::NeedsYou
    } else if s.doing.is_some() {
        State::Working
    } else if s.ended {
        State::Resting
    } else {
        // Quiet in the middle of a turn, as during a build. What needed you and no longer does is in one too.
        match before {
            Some(State::Working | State::NeedsYou) => State::Working,
            Some(State::Resting) | None => State::Resting,
        }
    }
}

/// Something to tell the person, or to take back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    NeedsYou { pc_key: String, pc_name: String, session_id: String, title: String, project: String },
    Finished { pc_key: String, pc_name: String, session_id: String, title: String, project: String },
    /// What was said about this session no longer holds.
    Clear { pc_key: String, session_id: String },
}

/// A field of an event: it must not look like the next one.
fn flat(text: &str) -> String {
    text.replace(['\r', '\n'], " ")
}

fn lines(fields: &[&str]) -> String {
    fields.iter().map(|f| flat(f)).collect::<Vec<_>>().join("\n")
}

impl Notice {
    /// The event as the Java service reads it: a kind and its fields, a line each.
    pub fn line(&self) -> String {
        match self {
            Notice::NeedsYou { pc_key, pc_name, session_id, title, project } => lines(&["needs_you", pc_key, pc_name, session_id, title, project]),
            Notice::Finished { pc_key, pc_name, session_id, title, project } => lines(&["finished", pc_key, pc_name, session_id, title, project]),
            Notice::Clear { pc_key, session_id } => lines(&["clear", pc_key, session_id]),
        }
    }
}

/// The sessions of one PC as last seen.
pub struct Tracker {
    pc_key: String,
    pub pc_name: String,
    /// None until a first list was taken: that one says nothing, the person saw it or could have.
    known: Option<HashMap<String, State>>,
}

impl Tracker {
    pub fn new(pc_key: String, pc_name: String) -> Tracker {
        Tracker { pc_key, pc_name, known: None }
    }

    /// The next list says nothing again.
    pub fn forget(&mut self) {
        self.known = None;
    }

    pub fn take(&mut self, sessions: &[Session]) -> Vec<Notice> {
        let first = self.known.is_none();
        let mut before = self.known.take().unwrap_or_default();
        let mut now = HashMap::with_capacity(sessions.len());
        let mut out = Vec::new();
        for s in sessions.iter().filter(|s| !s.id.is_empty()) {
            let was = before.remove(&s.id);
            let is = state(s, was);
            now.insert(s.id.clone(), is);
            if first {
                continue;
            }
            let (pc_key, pc_name, session_id) = (self.pc_key.clone(), self.pc_name.clone(), s.id.clone());
            let (title, project) = (s.title.clone(), s.project.clone());
            match (was, is) {
                (Some(State::NeedsYou), State::NeedsYou) => {}
                (_, State::NeedsYou) => out.push(Notice::NeedsYou { pc_key, pc_name, session_id, title, project }),
                (Some(State::Working), State::Resting) => out.push(Notice::Finished { pc_key, pc_name, session_id, title, project }),
                (Some(State::NeedsYou), _) => out.push(Notice::Clear { pc_key, session_id }),
                _ => {}
            }
        }
        // What is left is no longer in the list.
        let mut gone: Vec<String> = before.into_keys().collect();
        gone.sort();
        out.extend(gone.into_iter().map(|session_id| Notice::Clear { pc_key: self.pc_key.clone(), session_id }));
        self.known = Some(now);
        out
    }
}

struct Inner {
    on_screen: bool,
    ended: bool,
    /// Rises whenever the app comes to the screen or leaves it: what was asked before says nothing after.
    looks: u64,
    /// Rises when a network came.
    retries: u64,
    /// Each PC that is followed: cutting its slot ends the request that waits at it immediately.
    workers: HashMap<String, CancelSlot>,
    out: Option<Sender<String>>,
}

impl Inner {
    fn take_cuts(&self) -> Vec<CancelSlot> {
        self.workers.values().cloned().collect()
    }
}

fn cut_all(slots: Vec<CancelSlot>) {
    for slot in slots {
        slot.cut();
    }
}

struct Watching {
    dir: PathBuf,
    inner: Mutex<Inner>,
    changed: Condvar,
}

impl Watching {
    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits while the app is on the screen. The counts to work under, or none when watching ended.
    fn turn(&self) -> Option<(u64, u64)> {
        let mut s = self.inner();
        loop {
            if s.ended {
                return None;
            }
            if !s.on_screen {
                return Some((s.looks, s.retries));
            }
            s = self.changed.wait(s).unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Whether what was begun under these counts was cut off from here.
    fn moved_on(&self, looks: u64, retries: u64) -> bool {
        let s = self.inner();
        s.ended || s.looks != looks || s.retries != retries
    }

    fn rest(&self, looks: u64, retries: u64, time: Duration) {
        let as_before = |s: &mut Inner| !s.ended && s.looks == looks && s.retries == retries;
        let _ = self.changed.wait_timeout_while(self.inner(), time, as_before);
    }

    /// Hands events on, unless the app came to the screen meanwhile.
    fn say(&self, looks: u64, events: impl IntoIterator<Item = String>) {
        let s = self.inner();
        if let Some(out) = s.out.as_ref().filter(|_| !s.ended && s.looks == looks) {
            for event in events {
                let _ = out.send(event);
            }
        }
    }

    /// A thread for every saved PC that has none.
    fn follow_all(self: &Arc<Self>) {
        for file in pc_files(&self.dir) {
            let Some(pc) = Pc::saved(&file) else { continue };
            let key = pc.key();
            let mut s = self.inner();
            if s.ended || s.workers.contains_key(&key) {
                continue;
            }
            let cancel = pc.cancel.clone();
            s.workers.insert(key.clone(), cancel.clone());
            let (shared, name) = (self.clone(), key.clone());
            let started = std::thread::Builder::new().spawn(move || {
                follow(&shared, &file, &name, &cancel);
                let mut s = shared.inner();
                if s.workers.get(&name).is_some_and(|r| r.same(&cancel)) {
                    s.workers.remove(&name);
                }
            });
            if started.is_err() {
                s.workers.remove(&key);
            }
        }
    }
}

enum Looked {
    /// The mark to wait from, and the sessions if they may have changed.
    News(String, Option<Vec<Session>>),
    PutOut,
}

fn look_at(pc: &Pc, mark: &str) -> Result<Looked, Fail> {
    let path = if mark.is_empty() { "/changes".into() } else { format!("/changes?since={mark}") };
    let v = match pc.get(&path)? {
        Answer::Ok(v) => v,
        Answer::PutOut => return Ok(Looked::PutOut),
        Answer::NotFound => return Err("the PC's Hearth is older".into()),
    };
    let next = v["mark"].as_str().unwrap_or_default().to_string();
    if next.is_empty() {
        return Err("no change mark".into());
    }
    let changed = v["read"].as_array().is_some_and(|a| a.iter().any(|x| x == "sessions"));
    if !mark.is_empty() && !changed {
        return Ok(Looked::News(next, None));
    }
    match pc.get("/sessions")? {
        // Without a list nothing is known: that is not the same as a list with nothing in it.
        Answer::Ok(v) if v["sessions"].is_array() => Ok(Looked::News(next, Some(data::sessions(&v)))),
        Answer::PutOut => Ok(Looked::PutOut),
        _ => Err("no list of sessions".into()),
    }
}

/// One PC, until watching ends, it is disconnected, or it no longer knows this phone.
fn follow(shared: &Watching, file: &Path, key: &str, cancel: &CancelSlot) {
    let mut tracker = Tracker::new(key.to_string(), String::new());
    let mut good: Option<SocketAddr> = None;
    let (mut mark, mut looked, mut retried) = (String::new(), 0, 0);
    // Since when it does not answer, and what was last said of whether it does.
    let (mut failing, mut there) = (None::<Instant>, None::<bool>);
    while let Some((looks, retries)) = shared.turn() {
        if looks != looked {
            (looked, failing, there) = (looks, None, None);
            mark.clear();
            tracker.forget();
        }
        if retries != retried {
            // A network changed or was lost: clear the cached address so LAN and Tailscale race immediately.
            (retried, failing, good) = (retries, None, None);
            mark.clear();
        }
        // Read each time: the app may have learnt another address, or been connected anew.
        let Some(mut pc) = Pc::saved(file) else { return };
        pc.cancel = cancel.clone();
        *pc.good.lock().unwrap_or_else(PoisonError::into_inner) = good;
        tracker.pc_name = pc.name.clone();
        let answer = look_at(&pc, &mark);
        good = *pc.good.lock().unwrap_or_else(PoisonError::into_inner);
        let here = |kind: &str| lines(&[kind, key, &pc.name]);
        match answer {
            // Should the app have come to the screen meanwhile, nothing of this is said and the next list is a first one.
            Ok(Looked::News(next, sessions)) => {
                let notices = sessions.map(|all| tracker.take(&all)).unwrap_or_default();
                let new_here = (there != Some(true)).then(|| here("here"));
                (there, failing) = (Some(true), None);
                shared.say(looks, new_here.into_iter().chain(notices.iter().map(Notice::line)));
                mark = next;
                shared.rest(looks, retries, BREATHER);
            }
            Ok(Looked::PutOut) => {
                // The app says so and forgets it; until it is opened, nothing more is asked here.
                shared.say(looks, [here("away")]);
                return;
            }
            // Cut off from here, so it says nothing about the PC.
            Err(_) if shared.moved_on(looks, retries) => {}
            Err(_) => {
                // What happened meanwhile is not known: all is read again, and compared with what was.
                mark.clear();
                let down = failing.get_or_insert_with(Instant::now).elapsed();
                if down >= LOST_AFTER && there != Some(false) {
                    there = Some(false);
                    shared.say(looks, [here("away")]);
                }
                let pause = if down < SOON { BREATHER } else if down < PATIENT { SLOWER } else { SELDOM };
                shared.rest(looks, retries, pause);
            }
        }
    }
}

/// Follows every saved PC while the app is off the screen.
pub struct Watcher {
    shared: Arc<Watching>,
    said: Mutex<Receiver<String>>,
}

impl Watcher {
    /// `dir`: the app's own folder.
    pub fn begin(dir: &Path, on_screen: bool) -> Watcher {
        let (out, said) = mpsc::channel();
        let inner = Inner { on_screen, ended: false, looks: 0, retries: 0, workers: HashMap::new(), out: Some(out) };
        let shared = Arc::new(Watching { dir: dir.to_path_buf(), inner: Mutex::new(inner), changed: Condvar::new() });
        shared.follow_all();
        Watcher { shared, said: Mutex::new(said) }
    }

    /// The app came to the screen, where the person sees it all, or left it.
    pub fn look(&self, on_screen: bool) {
        let slots = {
            let mut s = self.shared.inner();
            if s.on_screen == on_screen || s.ended {
                return;
            }
            s.on_screen = on_screen;
            s.looks += 1;
            s.take_cuts()
        };
        cut_all(slots);
        self.shared.changed.notify_all();
        if !on_screen {
            // One may have been connected meanwhile.
            self.shared.follow_all();
        }
    }

    /// A network came or was lost: cut dead sockets and try now.
    pub fn retry(&self) {
        let slots = {
            let mut s = self.shared.inner();
            s.retries += 1;
            s.take_cuts()
        };
        cut_all(slots);
        self.shared.changed.notify_all();
    }

    /// Waits for the next event. None once watching ended.
    pub fn next_event(&self) -> Option<String> {
        let event = self.said.lock().unwrap_or_else(PoisonError::into_inner).recv().ok()?;
        (!self.shared.inner().ended).then_some(event)
    }

    pub fn end(&self) {
        let slots = {
            let mut s = self.shared.inner();
            s.ended = true;
            s.out = None;
            s.take_cuts()
        };
        cut_all(slots);
        self.shared.changed.notify_all();
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.end();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::link::tests::a_server;
    use serde_json::{json, Value};
    use std::collections::{BTreeSet, HashSet};
    use std::net::TcpListener;

    fn session(id: &str, doing: Option<&str>, needs_you: bool, ended: bool) -> Session {
        Session { id: id.into(), title: format!("Title {id}"), project: "shop".into(), doing: doing.map(String::from), needs_you, ended, ..Session::default() }
    }

    fn tracker() -> Tracker {
        Tracker::new("key".into(), "demo-pc".into())
    }

    /// Each notice as its kind and session.
    fn told(notices: Vec<Notice>) -> Vec<String> {
        notices
            .into_iter()
            .map(|n| match n {
                Notice::NeedsYou { session_id, .. } => format!("needs {session_id}"),
                Notice::Finished { session_id, .. } => format!("finished {session_id}"),
                Notice::Clear { session_id, .. } => format!("clear {session_id}"),
            })
            .collect()
    }

    const NOTHING: [&str; 0] = [];

    #[test]
    fn the_first_list_says_nothing_and_needing_you_is_told_once() {
        let mut t = tracker();
        let first = [session("a", Some("Editing"), false, false), session("b", None, true, false)];
        assert_eq!(told(t.take(&first)), NOTHING);
        assert_eq!(told(t.take(&first)), NOTHING);
        let asks = [session("a", Some("Waiting"), true, false), session("b", None, true, false), session("new", None, true, false)];
        assert_eq!(told(t.take(&asks)), ["needs a", "needs new"]);
        assert_eq!(told(t.take(&asks)), NOTHING);
    }

    #[test]
    fn a_turn_that_ends_is_told_once_and_a_quiet_build_is_no_end() {
        let mut t = tracker();
        t.take(&[session("a", Some("Editing"), false, false)]);
        assert_eq!(told(t.take(&[session("a", None, false, false)])), NOTHING, "a build says nothing for a while");
        assert_eq!(told(t.take(&[session("a", None, false, true)])), ["finished a"]);
        assert_eq!(told(t.take(&[session("a", None, false, true)])), NOTHING);
        assert_eq!(told(t.take(&[session("a", None, false, false)])), NOTHING);
        // One that only ever rested has finished nothing, and neither has a new one that already did.
        assert_eq!(told(t.take(&[session("a", None, false, true), session("old", None, false, true)])), NOTHING);
    }

    #[test]
    fn what_no_longer_needs_you_or_is_gone_is_taken_back() {
        let mut t = tracker();
        t.take(&[]);
        let needs = [session("a", None, true, false), session("b", None, true, false), session("c", None, true, false)];
        assert_eq!(told(t.take(&needs)), ["needs a", "needs b", "needs c"]);
        let then = [session("a", Some("Editing"), false, false), session("b", None, false, true)];
        assert_eq!(told(t.take(&then)), ["clear a", "clear b", "clear c"]);
        assert_eq!(told(t.take(&[])), ["clear a", "clear b"]);
        // Answered and quiet at once: taken back, and the next time it asks is told again.
        t.take(&[session("d", None, true, false)]);
        assert_eq!(told(t.take(&[session("d", None, false, false)])), ["clear d"]);
        assert_eq!(told(t.take(&[session("d", None, true, false)])), ["needs d"]);
    }

    #[test]
    fn an_older_pc_that_says_no_end_only_tells_what_needs_you() {
        let mut t = tracker();
        let list = |v: Value| data::sessions(&json!({"sessions": [v]}));
        t.take(&list(json!({"id": "a", "doing": "Editing"})));
        assert_eq!(told(t.take(&list(json!({"id": "a", "doing": null})))), NOTHING);
        assert_eq!(told(t.take(&list(json!({"id": "a", "needs_you": true})))), ["needs a"]);
        assert!(list(json!({"id": "a", "ended": true}))[0].ended);
        assert!(!list(json!({"id": "a", "ended": "yes"}))[0].ended);
    }

    #[test]
    fn after_the_app_was_on_the_screen_the_next_list_says_nothing() {
        let mut t = tracker();
        t.take(&[session("a", Some("Editing"), false, false)]);
        t.forget();
        assert_eq!(told(t.take(&[session("a", None, false, true), session("b", None, true, false)])), NOTHING);
    }

    #[test]
    fn a_line_break_in_a_title_adds_no_field() {
        let n = Notice::NeedsYou { pc_key: "k".into(), pc_name: "a\r\nb".into(), session_id: "s".into(), title: "one\ntwo".into(), project: String::new() };
        assert_eq!(n.line(), "needs_you\nk\na  b\ns\none two\n");
        assert_eq!(Notice::Clear { pc_key: "k".into(), session_id: "s".into() }.line(), "clear\nk\ns");
    }

    /// What the stand-in PC says now.
    struct Fake {
        version: u64,
        status: u16,
        sessions: Value,
    }

    fn row(id: &str, doing: Option<&str>, needs_you: bool, ended: bool) -> Value {
        json!({"id": id, "title": format!("Title {id}"), "project": "shop", "doing": doing, "needs_you": needs_you, "ended": ended})
    }

    struct Desk {
        fake: Arc<Mutex<Fake>>,
        dir: PathBuf,
        file: PathBuf,
        key: String,
        watcher: Watcher,
    }

    impl Desk {
        /// A PC that holds a waiting request for as long as nothing changes, and a watcher of it.
        fn new(what: &str, sessions: Value) -> Desk {
            let door = TcpListener::bind("127.0.0.1:0").unwrap();
            let at = door.local_addr().unwrap();
            let dir = std::env::temp_dir().join(format!("hearth-phone-{what}-{}-{}", std::process::id(), at.port()));
            std::fs::create_dir_all(&dir).unwrap();
            let fake = Arc::new(Mutex::new(Fake { version: 1, status: 200, sessions }));
            let of = fake.clone();
            let fingerprint = a_server(door, move |path| {
                let since = path.strip_prefix("/changes?since=m").and_then(|v| v.parse::<u64>().ok());
                let until = Instant::now() + Duration::from_secs(30);
                while since.is_some_and(|since| of.lock().unwrap().version == since) && Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(20));
                }
                let f = of.lock().unwrap();
                if path.starts_with("/changes") {
                    (f.status, json!({"mark": format!("m{}", f.version), "read": ["sessions"]}))
                } else {
                    (f.status, json!({"sessions": f.sessions}))
                }
            });
            let key: String = fingerprint.chars().take(16).collect();
            let file = dir.join(format!("pc-{key}.json"));
            let kept = json!({"fingerprint": fingerprint, "addresses": [at.to_string()], "token": "t", "name": "demo-pc"});
            std::fs::write(&file, kept.to_string()).unwrap();
            let watcher = Watcher::begin(&dir, false);
            Desk { fake, dir, file, key, watcher }
        }

        fn change(&self, status: u16, sessions: Value) {
            let mut f = self.fake.lock().unwrap();
            (f.version, f.status, f.sessions) = (f.version + 1, status, sessions);
        }

        fn event(&self, within: u64) -> Option<String> {
            self.watcher.said.lock().unwrap().recv_timeout(Duration::from_secs(within)).ok()
        }

        fn here(&self) -> String {
            format!("here\n{}\ndemo-pc", self.key)
        }

        fn needs(&self, id: &str) -> String {
            format!("needs_you\n{}\ndemo-pc\n{id}\nTitle {id}\nshop", self.key)
        }

        fn finished(&self, id: &str) -> String {
            format!("finished\n{}\ndemo-pc\n{id}\nTitle {id}\nshop", self.key)
        }
    }

    impl Drop for Desk {
        fn drop(&mut self) {
            self.watcher.end();
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn a_watched_pc_is_told_of_after_a_gap_too_and_not_while_the_app_is_looked_at() {
        let desk = Desk::new("watch", json!([row("a", Some("Editing"), false, false), row("b", Some("Editing"), false, false)]));
        assert_eq!(desk.event(10), Some(desk.here()));
        desk.change(200, json!([row("a", Some("Waiting"), true, false), row("b", Some("Editing"), false, false)]));
        assert_eq!(desk.event(10), Some(desk.needs("a")));

        // It answers badly for a moment; what happened meanwhile is told once, and nothing again.
        desk.change(500, json!([]));
        std::thread::sleep(Duration::from_millis(1_500));
        desk.change(200, json!([row("a", Some("Waiting"), true, false), row("b", None, false, true)]));
        assert_eq!(desk.event(10), Some(desk.finished("b")));
        assert_eq!(desk.event(3), None);

        // Looked at, and left again: a waiting request is cut off, and what changed meanwhile is old news.
        desk.watcher.look(true);
        desk.change(200, json!([row("a", None, false, true), row("b", None, true, false)]));
        assert_eq!(desk.event(3), None);
        desk.watcher.look(false);
        assert_eq!(desk.event(5), Some(desk.here()));
        // By now a request waits at the PC.
        assert_eq!(desk.event(2), None);
        desk.watcher.look(true);
        desk.watcher.look(false);
        assert_eq!(desk.event(5), Some(desk.here()), "the request that waited was not waited for");
    }

    #[test]
    fn a_pc_that_no_longer_knows_the_phone_is_left_alone_and_kept() {
        let desk = Desk::new("out", json!([]));
        assert_eq!(desk.event(10), Some(desk.here()));
        desk.change(401, json!([]));
        assert_eq!(desk.event(10), Some(format!("away\n{}\ndemo-pc", desk.key)));
        let until = Instant::now() + Duration::from_secs(5);
        while !desk.watcher.shared.inner().workers.is_empty() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(desk.watcher.shared.inner().workers.is_empty());
        assert!(desk.file.exists(), "only the app takes a pairing back");
        // Once the app was open it is asked again.
        desk.change(200, json!([]));
        desk.watcher.look(true);
        desk.watcher.look(false);
        assert_eq!(desk.event(10), Some(desk.here()));
    }

    #[test]
    fn ending_wakes_whoever_waits_for_the_next_event() {
        let dir = std::env::temp_dir().join(format!("hearth-phone-end-{}", std::process::id()));
        let watcher = Watcher::begin(&dir, false);
        std::thread::scope(|s| {
            let waits = s.spawn(|| watcher.next_event());
            std::thread::sleep(Duration::from_millis(100));
            watcher.end();
            assert_eq!(waits.join().unwrap(), None);
        });
        assert_eq!(watcher.next_event(), None);
    }

    /// A method without its function would end the app the first time it is called.
    #[test]
    fn every_native_method_of_watch_java_has_its_function() {
        let java = include_str!("../android/java/dev/hearth/phone/Watch.java");
        let declared: BTreeSet<&str> = java.lines().filter(|l| l.contains(" native ")).filter_map(|l| l.split('(').next()?.split_whitespace().last()).collect();
        let exported: BTreeSet<&str> = include_str!("java.rs").split("fn Java_dev_hearth_phone_Watch_").skip(1).filter_map(|r| r.split('(').next()).collect();
        assert_eq!(declared, exported);
        assert_eq!(declared, BTreeSet::from(["begin", "end", "look", "next", "retry"]));
    }

    #[test]
    fn the_names_the_service_and_the_screens_share_agree() {
        let main = include_str!("../android/java/dev/hearth/phone/MainActivity.java");
        let service = include_str!("../android/java/dev/hearth/phone/WatchService.java");
        assert!(main.contains("\"open.txt\"") && include_str!("window.rs").contains("\"open.txt\""));
        assert!(main.contains("\"hearth-open\"") && service.contains("\"hearth-open\""));
        let kinds: HashSet<&str> = ["here", "away", "needs_you", "finished", "clear"].into();
        assert!(kinds.iter().all(|k| service.contains(&format!("\"{k}\""))));
    }
}
