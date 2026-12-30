//! A phone in the window: an emulator of this PC, or a real phone by cable that the person picked, through the Android
//! SDK's own `adb` and `emulator`, hidden, on threads of its own.
//!
//! An emulator sends its screen each time it changes and feels a finger as it moves (`phone_dev::link`). A real phone, or an
//! emulator without that door, is asked for one picture after the other and gets each touch once it is over. Nothing is
//! sent or asked for while the tab is hidden. An emulator that Hearth started ends with Hearth; one that ran before is
//! left running.
//!
//! An agent may use the shown phone at the same time (`hearth phone`): serve knows who does. Hearth then does not pause it
//! by itself. The person's own clicks, Pause and Close always work.

use hearth_core::os::pid_state;
use hearth_core::phone_dev::running::{self, door};
use hearth_core::phone_dev::{adb_path, emulator_path, find_sdk, tool, Device, Link, Phones, Picture, Places, VmState};
use hearth_core::serve::{endpoint_path, normalize_device, Client, Endpoint, PhoneHolder, Request, Response};
use hearth_core::HearthPaths;
use std::collections::VecDeque;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::SeqCst};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// A phone's first start on a slow PC takes minutes.
const LONGEST_START: Duration = Duration::from_secs(600);
/// Wait for a Hearth-started emulator to save its QuickBoot snapshot and exit cleanly before forcing it closed.
const CLEAN_SHUTDOWN_WAIT: Duration = Duration::from_secs(10);
/// And for everything around that, before Hearth ends without it.
const LONGEST_END: Duration = Duration::from_secs(30);
/// Pause a Hearth-started emulator once the Phone tab has been hidden this long so it uses zero idle CPU.
const AUTO_PAUSE_AFTER: Duration = Duration::from_secs(5);
/// How often serve is asked who uses the shown phone, and how long it may take to answer.
const LEASE_POLL: Duration = Duration::from_secs(2);
const SERVE_ANSWERS_WITHIN: Duration = Duration::from_secs(2);
/// Pictures alike in a row until it asks only now and then.
const STILL_AFTER: u32 = 6;
const STILL_EVERY: Duration = Duration::from_millis(700);
/// Larger than any phone's screen.
const MAX_SIDE: usize = 6_000;

pub enum Said {
    Phones(Phones),
    /// What it does while there is no picture yet.
    Busy(String),
    Shown(Device),
    /// Whether the shown emulator's VM is paused by the person.
    Paused(bool),
    /// The agent that uses the shown phone, as people call it; `None` once nobody does.
    Leased(Option<String>),
    /// Nothing is shown any more; and why, when that was not asked for.
    Ended(Option<String>),
}

pub enum Want {
    Look,
    Start(String),
    Show(Device),
    /// A finger, as parts of the screen's width and height. Each press ends with `Up`.
    Down(f32, f32),
    Move(f32, f32),
    Up(f32, f32),
    Key(Button),
    Text(String),
    /// Pause or resume the shown emulator's VM (`0%` idle CPU and trimmed RAM when paused).
    Pause(bool),
    /// Shows it no longer; an emulator that Hearth started ends.
    Stop,
}

/// The buttons and keys of a phone that a click or the keyboard gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Back,
    Home,
    Erase,
    EraseNext,
    Enter,
    Left,
    Right,
    Up,
    Down,
}

impl Button {
    /// Android's own name for it, and the one the emulator's door knows.
    fn names(self) -> (&'static str, &'static str) {
        match self {
            Button::Back => ("BACK", "GoBack"),
            Button::Home => ("HOME", "GoHome"),
            Button::Erase => ("DEL", "Backspace"),
            Button::EraseNext => ("FORWARD_DEL", "Delete"),
            Button::Enter => ("ENTER", "Enter"),
            Button::Left => ("DPAD_LEFT", "ArrowLeft"),
            Button::Right => ("DPAD_RIGHT", "ArrowRight"),
            Button::Up => ("DPAD_UP", "ArrowUp"),
            Button::Down => ("DPAD_DOWN", "ArrowDown"),
        }
    }
}

/// The threads that may have an emulator to end.
static HANDS: Mutex<Vec<(Arc<Watch>, JoinHandle<()>)>> = Mutex::new(Vec::new());

/// Once the window is gone and before the program ends: lets each emulator that Hearth started save itself and end.
pub fn end_all() {
    end(std::mem::take(&mut *HANDS.lock().unwrap_or_else(PoisonError::into_inner)), LONGEST_END);
}

fn end(hands: Vec<(Arc<Watch>, JoinHandle<()>)>, within: Duration) {
    for (watch, _) in &hands {
        watch.closing.store(true, SeqCst);
    }
    let until = Instant::now() + within;
    while hands.iter().any(|(_, hand)| !hand.is_finished()) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub struct PhoneScreen {
    want: Sender<Want>,
    pub said: Receiver<Said>,
    watch: Arc<Watch>,
}

#[derive(Default)]
struct Watch {
    /// The window is gone: a phone that still starts is not waited for.
    closing: AtomicBool,
    /// The tab is on the screen.
    seen: AtomicBool,
    /// Hearth itself started the shown emulator: auto-pause it when the tab is hidden.
    own_emulator: AtomicBool,
    /// Manually paused by the person: stays paused until they resume or touch it.
    paused: AtomicBool,
    /// Automatically paused while the tab was hidden: resumes immediately when the tab returns.
    auto_paused: AtomicBool,
    /// An agent uses it, as far as serve said: it is not paused by itself.
    leased: AtomicBool,
    /// The person had paused it when an agent came: it is paused again after the agent, unless the person used it since.
    pause_after_lease: AtomicBool,
    /// Held by whoever pauses or wakes the phone and notes it above: three threads do.
    turn: Mutex<()>,
    /// Rises when another phone is shown or none: the picture thread of an earlier one ends.
    round: AtomicU64,
    /// The person touched it: pictures come at once again.
    touched: AtomicBool,
    /// The newest picture, until the window takes it: one that comes sooner replaces it.
    picture: Mutex<Option<Picture>>,
    /// The largest side, in pixels, that is of use where it is drawn.
    side: AtomicU32,
}

impl Watch {
    fn turn(&self) -> MutexGuard<'_, ()> {
        self.turn.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_round(&self, round: u64) -> bool {
        self.round.load(SeqCst) == round
    }

    /// Another phone is shown, or none: what was noted of the last one goes, and its threads end.
    fn next_round(&self, is_own_emulator: bool) -> u64 {
        let _turn = self.turn();
        self.own_emulator.store(is_own_emulator, SeqCst);
        for noted in [&self.paused, &self.auto_paused, &self.leased, &self.pause_after_lease] {
            noted.store(false, SeqCst);
        }
        self.round.fetch_add(1, SeqCst) + 1
    }
}

impl PhoneScreen {
    pub fn new(places: Places, paths: HearthPaths) -> PhoneScreen {
        let (want, wants) = mpsc::channel();
        let (say, said) = mpsc::channel();
        let watch = Arc::new(Watch::default());
        let w = watch.clone();
        let hand = std::thread::spawn(move || {
            Hand { places, paths, say, watch: w, sdk: None, shown: None, link: None, down: None, started: None, started_serial: None }.work(wants)
        });
        let mut hands = HANDS.lock().unwrap_or_else(PoisonError::into_inner);
        hands.retain(|(_, hand)| !hand.is_finished());
        hands.push((watch.clone(), hand));
        drop(hands);
        PhoneScreen { want, said, watch }
    }

    pub fn ask(&self, want: Want) {
        if matches!(want, Want::Up(..) | Want::Key(_) | Want::Text(_)) {
            self.watch.touched.store(true, SeqCst);
        }
        let _ = self.want.send(want);
    }

    pub fn seen(&self, on: bool, side: u32) {
        self.watch.side.store(side, SeqCst);
        self.watch.seen.store(on, SeqCst);
    }

    /// The newest picture that was not taken yet.
    pub fn picture(&self) -> Option<Picture> {
        self.watch.picture.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
}

struct Hand {
    places: Places,
    paths: HearthPaths,
    say: Sender<Said>,
    watch: Arc<Watch>,
    sdk: Option<PathBuf>,
    shown: Option<Device>,
    /// The shown emulator's door for fingers and keys, and its screen's pixels.
    link: Option<(Link, (u32, u32))>,
    /// Where the finger went down and when, for a phone that gets a touch only once it is over.
    down: Option<((f32, f32), Instant)>,
    /// The emulator Hearth started: it ends with it.
    started: Option<Arc<Mutex<Child>>>,
    /// Serial of the emulator Hearth started, so shutdown can save its QuickBoot snapshot cleanly.
    started_serial: Option<String>,
}

impl Hand {
    fn work(mut self, wants: Receiver<Want>) {
        let mut queue = VecDeque::new();
        while let Some(want) = queue.pop_front().or_else(|| wants.recv().ok()) {
            queue.push_front(want);
            queue.extend(wants.try_iter());
            let Some(want) = shorten(&mut queue) else { continue };
            if self.watch.closing.load(SeqCst) {
                break;
            }
            match want {
                Want::Look => {
                    let phones = self.look();
                    let _ = self.say.send(Said::Phones(phones));
                }
                Want::Start(name) => {
                    if let Err(why) = self.start(&name) {
                        self.end_started();
                        let _ = self.say.send(Said::Ended(Some(why)));
                    }
                }
                Want::Show(device) => self.show(device),
                Want::Down(x, y) => {
                    self.wake_if_paused();
                    self.down = Some(((x, y), Instant::now()));
                    self.finger(x, y, true);
                }
                Want::Move(x, y) => {
                    self.finger(x, y, true);
                }
                Want::Up(x, y) => {
                    let down = self.down.take();
                    if let (false, Some((from, since))) = (self.finger(x, y, false), down) {
                        self.touched(from, (x, y), since.elapsed());
                    }
                }
                Want::Key(key) => {
                    self.wake_if_paused();
                    let sent = self.link.as_mut().map(|(link, _)| link.key(key.names().1).is_ok());
                    if sent != Some(true) {
                        self.link = None;
                        self.input(&["keyevent", &format!("KEYCODE_{}", key.names().0)]);
                    }
                }
                Want::Text(text) => {
                    self.wake_if_paused();
                    let plain: String = text.chars().filter(|c| (' '..='~').contains(c)).collect();
                    let sent = !plain.is_empty() && self.link.as_mut().is_some_and(|(link, _)| link.text(&plain).is_ok());
                    if let (false, Some(text)) = (sent, typed(&text)) {
                        self.link = None;
                        self.input(&["text", &text]);
                    }
                }
                Want::Pause(on) => self.set_paused(on),
                Want::Stop => {
                    self.watch.next_round(false);
                    (self.shown, self.link) = (None, None);
                    self.end_started();
                    let _ = self.say.send(Said::Ended(None));
                }
            }
        }
        // The window is gone.
        self.watch.next_round(false);
        self.end_started();
    }

    /// Moves the finger on an emulator with a door. False: the phone has none.
    fn finger(&mut self, x: f32, y: f32, on: bool) -> bool {
        let Some((link, (w, h))) = &mut self.link else { return false };
        let at = |part: f32, all: u32| ((part * all as f32) as u32).min(all.saturating_sub(1));
        if link.finger(at(x, *w), at(y, *h), on).is_err() {
            self.link = None;
        }
        true
    }

    /// A whole touch, for a phone that gets it once it is over.
    fn touched(&mut self, from: (f32, f32), to: (f32, f32), long: Duration) {
        let Some((w, h)) = self.pixels() else { return };
        let at = |(x, y): (f32, f32)| ((x * w as f32) as i32, (y * h as f32) as i32);
        let ((x, y), (a, b), ms) = (at(from), at(to), long.as_millis());
        let still = (x - a).abs() + (y - b).abs() < 24;
        let n = |v: i32| v.to_string();
        if still && ms < 450 {
            self.input(&["tap", &n(x), &n(y)]);
        } else {
            let (a, b) = if still { (x, y) } else { (a, b) };
            self.input(&["swipe", &n(x), &n(y), &n(a), &n(b), &ms.clamp(60, 3_000).to_string()]);
        }
    }

    /// The shown phone's screen, as `wm size` tells it: the last line is the one in force.
    fn pixels(&self) -> Option<(u32, u32)> {
        let (sdk, d) = (self.sdk.as_ref()?, self.shown.as_ref()?);
        screen_size(&run(&mut tool(&adb_path(sdk), &["-s", &d.serial, "shell", "wm", "size"]), 10).ok()?)
    }

    fn look(&mut self) -> Phones {
        self.sdk = find_sdk(&self.places.sdk);
        let Some(sdk) = &self.sdk else { return Phones::default() };
        let listed = run(&mut tool(&adb_path(sdk), &["devices", "-l"]), 15).unwrap_or_default();
        let emulators = run(&mut self.emulator(sdk, &["-list-avds"]), 15).unwrap_or_default();
        // The emulator writes its own notes on the same output; a name has no spaces.
        let names = emulators.lines().map(str::trim).filter(|l| !l.is_empty() && l.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)));
        let mut connected = devices(&listed);
        for d in &mut connected {
            d.name = running::name(&d.serial).unwrap_or(std::mem::take(&mut d.name));
        }
        Phones { sdk: Some(sdk.clone()), connected, emulators: names.map(str::to_string).collect() }
    }

    fn emulator(&self, sdk: &Path, args: &[&str]) -> Command {
        let mut c = tool(&emulator_path(sdk), args);
        c.env("ANDROID_HOME", sdk);
        if !self.places.emulators.trim().is_empty() {
            c.env("ANDROID_AVD_HOME", self.places.emulators.trim());
        }
        c
    }

    fn start(&mut self, name: &str) -> Result<(), String> {
        self.watch.next_round(false);
        self.end_started();
        let phones = self.look();
        let sdk = phones.sdk.ok_or("This PC has no Android SDK that Hearth finds.")?;
        let before: Vec<String> = phones.connected.into_iter().map(|d| d.serial).collect();
        let _ = self.say.send(Said::Busy("Starting the phone. The first time takes a few minutes.".into()));
        let args = emulator_start_args(name);
        let child = self.emulator(&sdk, &args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        let child = Arc::new(Mutex::new(child.map_err(|e| format!("The phone did not start: {e}"))?));
        self.started = Some(child.clone());
        let since = Instant::now();
        while since.elapsed() < LONGEST_START {
            std::thread::sleep(Duration::from_secs(1));
            if self.watch.closing.load(SeqCst) {
                return Err("Hearth was closed while the phone started.".into());
            }
            if let Ok(Some(_)) = child.lock().unwrap_or_else(PoisonError::into_inner).try_wait() {
                return Err("The phone ended while it started. Another program may be using it, or this PC lacks memory.".into());
            }
            let listed = run(&mut tool(&adb_path(&sdk), &["devices", "-l"]), 15).unwrap_or_default();
            let Some(new) = devices(&listed).into_iter().find(|d| d.is_emulator() && !before.contains(&d.serial)) else { continue };
            let up = run(&mut tool(&adb_path(&sdk), &["-s", &new.serial, "shell", "getprop", "sys.boot_completed"]), 15);
            if up.is_ok_and(|t| t.trim() == "1") {
                self.started_serial = Some(new.serial.clone());
                self.show(Device { name: name.to_string(), ..new });
                return Ok(());
            }
        }
        Err("The phone did not finish starting.".into())
    }

    fn show(&mut self, device: Device) {
        if self.sdk.is_none() {
            self.sdk = find_sdk(&self.places.sdk);
        }
        let Some(sdk) = self.sdk.clone() else { return };
        let round = self.watch.next_round(self.started_serial.as_deref() == Some(device.serial.as_str()));
        *self.watch.picture.lock().unwrap_or_else(PoisonError::into_inner) = None;
        self.shown = Some(device.clone());
        self.link = door(&device.serial).and_then(|d| Link::open(&d).ok()).zip(self.pixels());
        let _ = self.say.send(Said::Shown(device.clone()));
        let phone = || ShownPhone { serial: device.serial.clone(), paths: self.paths.clone(), serve: None };
        let (mut leased, mut hidden) = (phone(), phone());
        let (say, watch) = (self.say.clone(), self.watch.clone());
        std::thread::spawn(move || watch_lease(&watch, &say, round, &mut leased));
        let (say, watch) = (self.say.clone(), self.watch.clone());
        let live = self.link.is_some();
        std::thread::spawn(move || {
            // A door that shuts while the emulator still runs: the slow way takes over.
            if live {
                live_pictures(&device.serial, &watch, round, &mut hidden);
            }
            pictures(&adb_path(&sdk), &device.serial, &say, &watch, round);
        });
    }

    /// What the person asked for holds, also while an agent uses the phone and after it.
    fn set_paused(&self, on: bool) {
        let Some(device) = self.shown.as_ref().filter(|d| d.is_emulator()) else { return };
        let _turn = self.watch.turn();
        self.watch.auto_paused.store(false, SeqCst);
        self.watch.pause_after_lease.store(false, SeqCst);
        if on {
            self.watch.paused.store(true, SeqCst);
            if running::pause(&device.serial) {
                let _ = self.say.send(Said::Paused(true));
            } else {
                self.watch.paused.store(false, SeqCst);
            }
        } else {
            let _ = running::wake(&device.serial);
            self.watch.paused.store(false, SeqCst);
            let _ = self.say.send(Said::Paused(false));
        }
    }

    /// The person uses the phone: it goes on, and is not paused again after an agent.
    fn wake_if_paused(&self) {
        let _turn = self.watch.turn();
        self.watch.pause_after_lease.store(false, SeqCst);
        let was_paused = self.watch.paused.load(SeqCst);
        if !self.watch.auto_paused.swap(false, SeqCst) && !was_paused {
            return;
        }
        if let Some(device) = &self.shown {
            let _ = running::wake(&device.serial);
        }
        if was_paused {
            self.watch.paused.store(false, SeqCst);
            let _ = self.say.send(Said::Paused(false));
        }
    }

    fn input(&self, args: &[&str]) {
        if let (Some(sdk), Some(d)) = (&self.sdk, &self.shown) {
            let mut all = vec!["-s", d.serial.as_str(), "shell", "input"];
            all.extend(args);
            let _ = run(&mut tool(&adb_path(sdk), &all), 10);
            self.watch.touched.store(true, SeqCst);
        }
    }

    fn end_started(&mut self) {
        let serial = self.started_serial.take();
        let Some(child) = self.started.take() else { return };
        let mut child = child.lock().unwrap_or_else(PoisonError::into_inner);
        // Ask QEMU to shut down cleanly first so QuickBoot saves its snapshot (next start ~30 s instead of 3 min).
        if let Some(serial) = serial.as_deref() {
            if !running::shutdown(serial) {
                if let Some(sdk) = &self.sdk {
                    let _ = run(&mut tool(&adb_path(sdk), &["-s", serial, "emu", "kill"]), 5);
                }
            }
            let deadline = Instant::now() + CLEAN_SHUTDOWN_WAIT;
            while Instant::now() < deadline {
                if matches!(child.try_wait(), Ok(Some(_))) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        // Its launcher and the phone itself are two processes: both go if graceful shutdown did not finish in time.
        #[cfg(windows)]
        let _ = run(&mut tool(Path::new("taskkill"), &["/T", "/F", "/PID", &child.id().to_string()]), 10);
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// Headless flags that stay compatible with every AVD's existing QuickBoot snapshot.
fn emulator_start_args(name: &str) -> [&str; 8] {
    ["-avd", name, "-no-window", "-no-audio", "-no-boot-anim", "-no-metrics", "-gpu", "host"]
}

/// What to do next: a finger's way is only as long as its newest place, and what was typed goes at once.
fn shorten(queue: &mut VecDeque<Want>) -> Option<Want> {
    let mut first = queue.pop_front()?;
    while let Some(next) = queue.front_mut() {
        match (&mut first, next) {
            (Want::Move(..), Want::Move(x, y)) => first = Want::Move(*x, *y),
            (Want::Text(a), Want::Text(b)) => a.push_str(b),
            _ => break,
        }
        queue.pop_front();
    }
    Some(first)
}

/// "Physical size: 1080x2400", and a second line when another size was set.
fn screen_size(said: &str) -> Option<(u32, u32)> {
    let (w, h) = said.lines().filter_map(|l| l.rsplit_once(": ")?.1.trim().split_once('x')).next_back()?;
    Some((w.parse().ok()?, h.parse().ok()?))
}

/// Who uses a phone, as serve knows it.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Use {
    Free,
    /// An agent, as people call it.
    By(String),
    /// Serve runs and did not say: somebody may be at it.
    Unclear,
}

/// The shown phone, for the threads that pause and wake it by themselves.
trait Pausable {
    fn who(&mut self) -> Use;
    fn pause(&mut self) -> bool;
    /// False: it is still paused.
    fn wake(&mut self) -> bool;
    fn runs(&mut self) -> bool;
}

struct ShownPhone {
    serial: String,
    paths: HearthPaths,
    /// Kept from one question to the next. Serve is never started for it: without one, nobody uses a phone.
    serve: Option<Client>,
}

impl Pausable for ShownPhone {
    fn who(&mut self) -> Use {
        let ask = |serve: &mut Client| serve.call(Request::PhoneLeases).ok();
        let mut said = self.serve.as_mut().and_then(ask);
        if said.is_none() {
            // Serve may have started again since the last question.
            self.serve = Client::connect_within(&self.paths, SERVE_ANSWERS_WITHIN).ok();
            said = self.serve.as_mut().and_then(ask);
        }
        match said {
            Some(said) => use_in(said, &self.serial),
            None => {
                self.serve = None;
                if serve_is_gone(&self.paths) { Use::Free } else { Use::Unclear }
            }
        }
    }

    fn pause(&mut self) -> bool {
        running::pause(&self.serial)
    }

    fn wake(&mut self) -> bool {
        running::wake(&self.serial).is_ok()
    }

    fn runs(&mut self) -> bool {
        running::state(&self.serial) == Some(VmState::Running)
    }
}

fn use_in(said: Response, serial: &str) -> Use {
    match said {
        Response::PhoneLeases { leases } => {
            let device = normalize_device(serial).unwrap_or_else(|_| serial.to_string());
            leases.iter().find(|l| l.device == device).map_or(Use::Free, |l| Use::By(holder_name(&l.holder)))
        }
        // A serve from before phones had leases gave none.
        Response::Error { message } if message.starts_with("bad request") => Use::Free,
        _ => Use::Unclear,
    }
}

fn holder_name(holder: &PhoneHolder) -> String {
    let said = holder.name.as_ref().or(holder.seat.as_ref());
    said.cloned().unwrap_or_else(|| holder.session.chars().take(8).collect())
}

/// Whether no serve runs. One that was ended by force leaves its note behind.
fn serve_is_gone(paths: &HearthPaths) -> bool {
    match Endpoint::read(paths) {
        Some(serve) => pid_state(serve.pid) == Some(false),
        None => !endpoint_path(paths).exists(),
    }
}

/// Pauses a phone unless somebody uses it. An agent can come between the question and the pause, and finds the phone running
/// just before it stops: so it is asked again afterwards, and the phone woken. True: it is paused now.
fn pause_unless_used(phone: &mut impl Pausable) -> bool {
    if phone.who() != Use::Free || !phone.pause() {
        return false;
    }
    phone.who() == Use::Free || !phone.wake()
}

/// Pauses the emulator Hearth started once it was out of sight for a while and no agent uses it.
fn rest_while_hidden(watch: &Watch, round: u64, since: &mut Option<Instant>, now: Instant, phone: &mut impl Pausable) {
    if !watch.own_emulator.load(SeqCst) || watch.auto_paused.load(SeqCst) || watch.leased.load(SeqCst) {
        *since = None;
        return;
    }
    if now.duration_since(*since.get_or_insert(now)) < AUTO_PAUSE_AFTER {
        return;
    }
    // Not paused: it is tried again after the same time.
    *since = None;
    let _turn = watch.turn();
    if watch.is_round(round) && pause_unless_used(phone) {
        watch.auto_paused.store(true, SeqCst);
    }
}

/// Asks serve who uses the shown phone until another round begins.
fn watch_lease(watch: &Watch, say: &Sender<Said>, round: u64, phone: &mut impl Pausable) {
    let mut known = None;
    while watch.is_round(round) {
        if watch.seen.load(SeqCst) || watch.own_emulator.load(SeqCst) {
            follow_lease(watch, say, round, &mut known, phone);
        }
        let asked = Instant::now();
        while asked.elapsed() < LEASE_POLL && watch.is_round(round) {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// Asks once. A phone that the person paused runs while an agent uses it, and is paused again after that.
fn follow_lease(watch: &Watch, say: &Sender<Said>, round: u64, known: &mut Option<String>, phone: &mut impl Pausable) {
    let now = match phone.who() {
        Use::Unclear => return,
        Use::Free => None,
        Use::By(name) => Some(name),
    };
    let _turn = watch.turn();
    if !watch.is_round(round) {
        return;
    }
    let is_new = known.is_none() && now.is_some();
    if *known != now {
        watch.leased.store(now.is_some(), SeqCst);
        let _ = say.send(Said::Leased(now.clone()));
        *known = now;
    }
    if known.is_some() {
        if watch.auto_paused.load(SeqCst) && phone.wake() {
            watch.auto_paused.store(false, SeqCst);
        }
        // Paused by the person in the middle of it, it stays so until the agent goes on, which wakes it.
        if watch.paused.load(SeqCst) && ((is_new && phone.wake()) || phone.runs()) {
            watch.paused.store(false, SeqCst);
            watch.pause_after_lease.store(true, SeqCst);
            let _ = say.send(Said::Paused(false));
        }
    } else if watch.pause_after_lease.load(SeqCst) && pause_unless_used(phone) {
        watch.pause_after_lease.store(false, SeqCst);
        watch.paused.store(true, SeqCst);
        let _ = say.send(Said::Paused(true));
    }
}

/// The emulator's screen as it changes, until another round begins or its door shuts.
fn live_pictures(serial: &str, watch: &Watch, round: u64, phone: &mut impl Pausable) {
    let current = || watch.is_round(round);
    let mut hidden_since: Option<Instant> = None;
    while current() {
        if watch.paused.load(SeqCst) {
            hidden_since = None;
            std::thread::sleep(Duration::from_millis(50));
            continue;
        }
        if !watch.seen.load(SeqCst) {
            rest_while_hidden(watch, round, &mut hidden_since, Instant::now(), phone);
            std::thread::sleep(Duration::from_millis(30));
            continue;
        }
        hidden_since = None;
        if watch.auto_paused.load(SeqCst) {
            let _turn = watch.turn();
            if watch.auto_paused.swap(false, SeqCst) {
                phone.wake();
            }
        }
        let side = watch.side.load(SeqCst).clamp(320, 2_400);
        let Some(mut link) = door(serial).and_then(|d| Link::open(&d).ok()) else { return };
        if link.pictures(side).is_err() {
            return;
        }
        // Hidden, paused, or drawn at another size: this stream ends and another begins when it is needed.
        while current() && watch.seen.load(SeqCst) && !watch.paused.load(SeqCst) && watch.side.load(SeqCst).clamp(320, 2_400) == side {
            match link.waits(Duration::from_millis(100)) {
                Ok(true) => match link.picture() {
                    Ok(picture) => *watch.picture.lock().unwrap_or_else(PoisonError::into_inner) = Some(picture),
                    Err(_) => return,
                },
                Ok(false) => {}
                Err(_) => return,
            }
        }
    }
}

/// Asks for one picture after the other until another round begins.
fn pictures(adb: &Path, serial: &str, say: &Sender<Said>, watch: &Watch, round: u64) {
    let (mut last, mut alike, mut failed) = (Vec::new(), 0u32, 0u32);
    let mut asked = Instant::now() - STILL_EVERY;
    while watch.round.load(SeqCst) == round {
        let rests = alike >= STILL_AFTER && asked.elapsed() < STILL_EVERY && !watch.touched.load(SeqCst);
        if !watch.seen.load(SeqCst) || watch.paused.load(SeqCst) || watch.picture.lock().unwrap_or_else(PoisonError::into_inner).is_some() || rests {
            std::thread::sleep(Duration::from_millis(15));
            continue;
        }
        if watch.touched.swap(false, SeqCst) {
            alike = 0;
        }
        asked = Instant::now();
        let raw = bytes(&mut tool(adb, &["-s", serial, "exec-out", "screencap"]), 10).unwrap_or_default();
        let Some((w, h, rgba)) = picture(&raw) else {
            failed += 1;
            // Its screen is off for a moment, or the cable is out.
            if failed >= 5 {
                // The thread that asks who uses it ends too.
                if watch.round.compare_exchange(round, round + 1, SeqCst, SeqCst).is_ok() {
                    let _ = say.send(Said::Ended(Some("The phone is no longer connected.".into())));
                }
                return;
            }
            std::thread::sleep(Duration::from_millis(400));
            continue;
        };
        failed = 0;
        if rgba == last {
            alike += 1;
            continue;
        }
        (last, alike) = (rgba.to_vec(), 0);
        if watch.round.load(SeqCst) == round {
            *watch.picture.lock().unwrap_or_else(PoisonError::into_inner) = Some(Picture { w, h, rgba: last.clone() });
        }
    }
}

/// `screencap`'s own form: width, height, format and, since Android 9, the colours' name, then four bytes a pixel.
fn picture(raw: &[u8]) -> Option<(u32, u32, &[u8])> {
    let n = |at: usize| Some(u32::from_le_bytes(raw.get(at..at + 4)?.try_into().ok()?));
    let (w, h, format) = (n(0)?, n(4)?, n(8)?);
    let (a, b) = (w as usize, h as usize);
    if format != 1 || a == 0 || b == 0 || a > MAX_SIDE || b > MAX_SIDE {
        return None;
    }
    let head = raw.len().checked_sub(a * b * 4).filter(|h| *h == 12 || *h == 16)?;
    Some((w, h, &raw[head..]))
}

/// The phones that `adb devices -l` lists and that let this PC in.
fn devices(listed: &str) -> Vec<Device> {
    let one = |line: &str| {
        let mut words = line.split_whitespace();
        let (serial, state) = (words.next()?, words.next()?);
        let model = words.find_map(|w| w.strip_prefix("model:")).unwrap_or(serial).replace('_', " ");
        (state == "device").then(|| Device { serial: serial.to_string(), name: model })
    };
    listed.lines().skip_while(|l| !l.starts_with("List of devices")).skip(1).filter_map(one).collect()
}

/// A text as the phone's `input text` takes it: its shell must not read anything in it as a command. It types only
/// what a plain keyboard has.
fn typed(text: &str) -> Option<String> {
    let text: String = text.chars().filter(|c| (' '..='~').contains(c)).collect();
    (!text.is_empty()).then(|| format!("'{}'", text.replace('\'', "'\\''").replace(' ', "%s")))
}

fn run(c: &mut Command, secs: u64) -> Result<String, String> {
    bytes(c, secs).map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// What a command writes, or nothing when it takes longer than `secs`.
fn bytes(c: &mut Command, secs: u64) -> Result<Vec<u8>, String> {
    let mut child = c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| e.to_string())?;
    let mut out = child.stdout.take().ok_or("no output")?;
    let (tx, rx) = mpsc::channel();
    // `adb` may leave its own service behind with this output open: the reader must not hold anything up.
    std::thread::spawn(move || {
        let mut all = Vec::new();
        let _ = out.read_to_end(&mut all);
        let _ = tx.send(all);
    });
    let got = rx.recv_timeout(Duration::from_secs(secs));
    if got.is_err() {
        let _ = child.kill();
    }
    let _ = child.wait();
    got.map_err(|_| "it took too long".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_phones_that_let_this_pc_in_are_listed() {
        let said = "* daemon started successfully\nList of devices attached\nemulator-5554          device product:sdk model:sdk_gphone64 device:emu\nabc123 unauthorized usb:1-2\nZY22 device usb:1-3 model:POCO_X6 device:x\n\n";
        let d = |serial: &str, name: &str| Device { serial: serial.into(), name: name.into() };
        assert_eq!(devices(said), [d("emulator-5554", "sdk gphone64"), d("ZY22", "POCO X6")]);
        assert!(devices(said)[0].is_emulator() && !devices(said)[1].is_emulator());
    }

    #[test]
    fn what_a_closed_window_still_has_to_end_is_waited_for() {
        let watch = Arc::new(Watch::default());
        let (seen, ended) = (watch.clone(), Arc::new(AtomicBool::new(false)));
        let note = ended.clone();
        let hand = std::thread::spawn(move || {
            while !seen.closing.load(SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
            std::thread::sleep(Duration::from_millis(80));
            note.store(true, SeqCst);
        });
        end(vec![(watch, hand)], Duration::from_secs(20));
        assert!(ended.load(SeqCst));
        // One that never ends does not keep Hearth.
        let stuck = std::thread::spawn(|| std::thread::sleep(Duration::from_secs(5)));
        let since = Instant::now();
        end(vec![(Arc::default(), stuck)], Duration::from_millis(60));
        assert!(since.elapsed() < Duration::from_secs(4));
    }

    #[test]
    fn a_picture_is_taken_only_whole() {
        let make = |head: usize| {
            let mut v: Vec<u8> = [2u32, 1, 1].iter().flat_map(|n| n.to_le_bytes()).collect();
            v.resize(head, 0);
            v.extend([1, 2, 3, 255, 4, 5, 6, 255]);
            v
        };
        for head in [12, 16] {
            assert_eq!(picture(&make(head)), Some((2, 1, &[1, 2, 3, 255, 4, 5, 6, 255][..])));
        }
        assert_eq!(picture(&make(12)[..18]), None);
        assert_eq!(picture(b"error: device offline"), None);
    }

    #[test]
    fn a_finger_s_way_is_cut_short_but_its_ends_are_kept() {
        let mut queue = VecDeque::from([Want::Down(0.1, 0.1), Want::Move(0.2, 0.2), Want::Move(0.3, 0.3), Want::Up(0.4, 0.4), Want::Text("a".into()), Want::Text("b".into())]);
        assert!(matches!(shorten(&mut queue), Some(Want::Down(..))));
        assert!(matches!(shorten(&mut queue), Some(Want::Move(x, _)) if x == 0.3));
        assert!(matches!(shorten(&mut queue), Some(Want::Up(..))));
        assert!(matches!(shorten(&mut queue), Some(Want::Text(t)) if t == "ab"));
        assert!(shorten(&mut queue).is_none());
    }

    #[test]
    fn the_size_in_force_is_the_last_one_told() {
        assert_eq!(screen_size("Physical size: 1080x2400\r\n"), Some((1080, 2400)));
        assert_eq!(screen_size("Physical size: 1080x2400\nOverride size: 720x1600\n"), Some((720, 1600)));
        assert_eq!(screen_size("error: no devices"), None);
    }

    #[test]
    fn typed_text_cannot_run_a_command_on_the_phone() {
        assert_eq!(typed("a b"), Some("'a%sb'".into()));
        assert_eq!(typed("x'; reboot; '"), Some("'x'\\'';%sreboot;%s'\\'''".into()));
        assert_eq!(typed("é\n"), None);
    }

    #[test]
    fn emulator_launch_keeps_snapshot_compatible_headless_flags() {
        let args = emulator_start_args("hearth-phone");
        assert!(args.windows(2).any(|w| w == ["-avd", "hearth-phone"]));
        assert!(args.contains(&"-no-window") && args.contains(&"-no-audio") && args.contains(&"-no-boot-anim") && args.contains(&"-no-metrics"));
        assert!(args.windows(2).any(|w| w == ["-gpu", "host"]));
    }

    /// A phone and what serve says of it: each of `uses` once, the last one for ever.
    struct Fake {
        uses: VecDeque<Use>,
        runs: bool,
        did: Vec<&'static str>,
    }

    impl Fake {
        fn new(uses: impl IntoIterator<Item = Use>) -> Fake {
            Fake { uses: uses.into_iter().collect(), runs: true, did: Vec::new() }
        }
    }

    impl Pausable for Fake {
        fn who(&mut self) -> Use {
            if self.uses.len() > 1 { self.uses.pop_front().unwrap() } else { self.uses[0].clone() }
        }
        fn pause(&mut self) -> bool {
            self.did.push("pause");
            self.runs = false;
            true
        }
        fn wake(&mut self) -> bool {
            self.did.push("wake");
            self.runs = true;
            true
        }
        fn runs(&mut self) -> bool {
            self.runs
        }
    }

    fn agent() -> Use {
        Use::By("Fix the list".into())
    }

    /// Hearth's own emulator is shown, in this round.
    fn own_emulator() -> (Watch, u64) {
        let watch = Watch::default();
        let round = watch.next_round(true);
        (watch, round)
    }

    /// The tab stays hidden from `from` on, for `secs` seconds.
    fn hide(watch: &Watch, round: u64, from: Instant, secs: u64, phone: &mut Fake) {
        let mut since = None;
        for s in 0..=secs {
            rest_while_hidden(watch, round, &mut since, from + Duration::from_secs(s), phone);
        }
    }

    #[test]
    fn a_hidden_phone_is_paused_only_when_nobody_uses_it() {
        let now = Instant::now();
        let (watch, round) = own_emulator();
        let mut phone = Fake::new([Use::Free]);
        hide(&watch, round, now, 4, &mut phone);
        assert!(phone.did.is_empty(), "not at once");
        hide(&watch, round, now, 20, &mut phone);
        assert_eq!((phone.did, watch.auto_paused.load(SeqCst)), (vec!["pause"], true));
        // Used, or serve does not say.
        for who in [agent(), Use::Unclear] {
            let (watch, round) = own_emulator();
            let mut phone = Fake::new([who]);
            hide(&watch, round, now, 20, &mut phone);
            assert!(phone.did.is_empty() && !watch.auto_paused.load(SeqCst));
        }
        // Another phone is shown by now.
        let (watch, round) = own_emulator();
        watch.next_round(true);
        let mut phone = Fake::new([Use::Free]);
        hide(&watch, round, now, 20, &mut phone);
        assert!(phone.did.is_empty());
    }

    #[test]
    fn an_agent_that_comes_while_the_phone_is_being_paused_finds_it_awake() {
        for who in [agent(), Use::Unclear] {
            let (watch, round) = own_emulator();
            let mut phone = Fake::new([Use::Free, who]);
            hide(&watch, round, Instant::now(), 20, &mut phone);
            assert_eq!(phone.did, ["pause", "wake"]);
            assert!(phone.runs && !watch.auto_paused.load(SeqCst));
        }
    }

    #[test]
    fn a_hidden_phone_wakes_for_an_agent_and_rests_again_after_it() {
        let now = Instant::now();
        let (watch, round) = own_emulator();
        let (say, said) = mpsc::channel();
        let (mut known, mut phone) = (None, Fake::new([Use::Free]));
        hide(&watch, round, now, 5, &mut phone);
        assert!(!phone.runs);
        phone.uses = [agent()].into();
        follow_lease(&watch, &say, round, &mut known, &mut phone);
        assert!(phone.runs && !watch.auto_paused.load(SeqCst));
        assert!(matches!(said.try_recv(), Ok(Said::Leased(Some(who))) if who == "Fix the list"));
        phone.did.clear();
        hide(&watch, round, now, 20, &mut phone);
        // Serve does not answer once: what was known stays.
        phone.uses = [Use::Unclear].into();
        follow_lease(&watch, &say, round, &mut known, &mut phone);
        assert!(phone.did.is_empty() && watch.leased.load(SeqCst) && said.try_recv().is_err());
        phone.uses = [Use::Free].into();
        follow_lease(&watch, &say, round, &mut known, &mut phone);
        assert!(matches!(said.try_recv(), Ok(Said::Leased(None))));
        hide(&watch, round, now, 4, &mut phone);
        assert!(phone.runs, "the time begins anew");
        hide(&watch, round, now, 5, &mut phone);
        assert_eq!((phone.did, watch.auto_paused.load(SeqCst)), (vec!["pause"], true));
    }

    #[test]
    fn a_phone_the_person_paused_is_paused_again_after_the_agent() {
        for is_used_by_person in [false, true] {
            let (watch, round) = own_emulator();
            let (say, said) = mpsc::channel();
            let (mut known, mut phone) = (None, Fake::new([agent()]));
            phone.runs = false;
            watch.paused.store(true, SeqCst);
            follow_lease(&watch, &say, round, &mut known, &mut phone);
            assert!(phone.runs && !watch.paused.load(SeqCst));
            assert!(matches!([said.try_recv(), said.try_recv()], [Ok(Said::Leased(Some(_))), Ok(Said::Paused(false))]));
            if is_used_by_person {
                watch.pause_after_lease.store(false, SeqCst);
            }
            phone.uses = [Use::Free].into();
            follow_lease(&watch, &say, round, &mut known, &mut phone);
            assert!(matches!(said.try_recv(), Ok(Said::Leased(None))));
            assert_eq!((phone.runs, watch.paused.load(SeqCst)), (is_used_by_person, !is_used_by_person));
            assert_eq!(matches!(said.try_recv(), Ok(Said::Paused(true))), !is_used_by_person);
        }
    }

    #[test]
    fn a_pause_while_an_agent_works_holds_until_the_agent_goes_on() {
        let (watch, round) = own_emulator();
        let (say, said) = mpsc::channel();
        let (mut known, mut phone) = (None, Fake::new([agent()]));
        follow_lease(&watch, &say, round, &mut known, &mut phone);
        phone.runs = false;
        watch.paused.store(true, SeqCst);
        follow_lease(&watch, &say, round, &mut known, &mut phone);
        assert!(!phone.runs && watch.paused.load(SeqCst));
        // Its next command wakes the phone: the tab must not say "Resume" beside one that runs.
        phone.runs = true;
        follow_lease(&watch, &say, round, &mut known, &mut phone);
        assert!(!watch.paused.load(SeqCst) && watch.pause_after_lease.load(SeqCst));
        assert!(matches!(said.try_iter().last(), Some(Said::Paused(false))));
        // A phone that is no longer shown says nothing more.
        watch.next_round(false);
        phone.uses = [Use::Free].into();
        follow_lease(&watch, &say, round, &mut known, &mut phone);
        assert!(said.try_recv().is_err() && phone.did.is_empty());
    }

    #[test]
    fn who_uses_a_phone_is_read_from_serves_answer() {
        let of = |json: &str| use_in(serde_json::from_str(json).unwrap(), "emulator-5554");
        let lease = |device: &str, holder: &str| {
            format!(r#"{{"kind":"phone_leases","leases":[{{"device":"{device}","holder":{holder},"id":1,"since":"2026-12-30T09:00:00Z","until":"2026-12-30T09:02:00Z"}}]}}"#)
        };
        assert_eq!(of(&lease("emulator-5554", r#"{"session":"0123456789","seat":"tester","name":"Fix the list"}"#)), agent());
        assert_eq!(of(&lease("emulator-5554", r#"{"session":"0123456789","seat":"tester"}"#)), Use::By("tester".into()));
        assert_eq!(of(&lease("emulator-5554", r#"{"session":"0123456789"}"#)), Use::By("01234567".into()));
        assert_eq!(of(&lease("emulator-5556", r#"{"session":"0123456789"}"#)), Use::Free);
        assert_eq!(use_in(Response::error("bad request: unknown variant `phone_leases`"), "emulator-5554"), Use::Free);
        assert_eq!(use_in(Response::error("serve is in a bad state; restart it"), "emulator-5554"), Use::Unclear);
    }

    #[test]
    fn without_serve_nobody_uses_a_phone_but_a_silent_serve_is_no_answer() {
        let (tmp, paths) = temp_paths("who");
        let mut phone = ShownPhone { serial: "emulator-5554".into(), paths: paths.clone(), serve: None };
        assert_eq!(phone.who(), Use::Free);
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        // This test's own process runs, and nothing listens there.
        Endpoint { port, token: "word".into(), pid: std::process::id() }.write(&paths).unwrap();
        assert_eq!(phone.who(), Use::Unclear);
        Endpoint { port, token: "word".into(), pid: 0 }.write(&paths).unwrap();
        assert_eq!(phone.who(), Use::Free, "it was ended by force");
        let _ = std::fs::remove_dir_all(tmp);
    }

    fn temp_paths(name: &str) -> (PathBuf, HearthPaths) {
        let tmp = std::env::temp_dir().join(format!("hearth-phone-screen-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let paths = HearthPaths { agy_brain_dir: tmp.join("agy"), claude_projects_dir: tmp.join("claude"), hearth_state_dir: tmp.clone(), code_roots: Vec::new() };
        (tmp, paths)
    }

    /// With the phone app open on a running emulator: `HEARTH_LIVE_SDK` is its SDK, `HEARTH_JOB_PICTURES` gets what it showed.
    #[test]
    #[ignore = "needs a running emulator with Hearth's phone app open"]
    fn a_running_emulator_is_seen_and_used() {
        let (_, paths) = temp_paths("live");
        let screen = PhoneScreen::new(Places { sdk: std::env::var("HEARTH_LIVE_SDK").unwrap(), ..Places::default() }, paths);
        let save = |p: &Picture, name: &str| {
            if let Some(dir) = std::env::var_os("HEARTH_JOB_PICTURES") {
                crate::platform_os::write_png(&Path::new(&dir).join(format!("live-{name}.png")), p.w, p.h, &p.rgba).unwrap();
            }
        };
        let next = |within: u64| {
            let since = Instant::now();
            while since.elapsed() < Duration::from_millis(within) {
                if let Some(p) = screen.picture() {
                    return Some((p, since.elapsed()));
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            None
        };
        let settle = |ms: u64| {
            // A text cursor blinks for ever.
            let (mut last, until) = (None, Instant::now() + Duration::from_millis(ms + 1_500));
            while let Some((p, _)) = next(ms).filter(|_| Instant::now() < until) {
                last = Some(p);
            }
            last
        };
        screen.ask(Want::Look);
        let Ok(Said::Phones(phones)) = screen.said.recv_timeout(Duration::from_secs(20)) else { panic!("no list") };
        let phone = phones.connected.into_iter().find(Device::is_emulator).expect("an emulator runs");
        println!("shows: {}", phone.name);
        screen.seen(true, 960);
        let asked = Instant::now();
        screen.ask(Want::Show(phone));
        next(20_000).expect("a first picture");
        println!("first picture after {} ms", asked.elapsed().as_millis());
        settle(700);
        let tap = |x: f32, y: f32| {
            screen.ask(Want::Down(x, y));
            std::thread::sleep(Duration::from_millis(40));
            screen.ask(Want::Up(x, y));
        };
        // The app's four pages, there and back.
        let mut waits = Vec::new();
        for x in [0.625, 0.875, 0.125, 0.375] {
            tap(x, 0.967);
            let (_, after) = next(3_000).expect("the page changed");
            waits.push(after.as_millis());
            save(&settle(400).or_else(|| next(300).map(|p| p.0)).unwrap_or(Picture { w: 1, h: 1, rgba: vec![0; 4] }), &format!("page-{x}"));
        }
        println!("ms from lifting the finger to the first new picture: {waits:?}");
        // Android's own panel of notices, pulled down and up again: it follows the finger all the way. Where nothing can move,
        // as in a short list, no new picture comes.
        let (mut seen, mut newest, mut gaps, mut last) = (0, None, Vec::new(), Instant::now());
        screen.ask(Want::Down(0.5, 0.002));
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(4) {
            let t = start.elapsed().as_secs_f32();
            screen.ask(Want::Move(0.5, 0.352 - 0.35 * (t * 3.0).cos()));
            if let Some(p) = screen.picture() {
                (seen, newest) = (seen + 1, Some(p));
                gaps.push(last.elapsed().as_micros());
                last = Instant::now();
            }
            std::thread::sleep(Duration::from_millis(8));
        }
        screen.ask(Want::Up(0.5, 0.002));
        gaps.sort_unstable();
        save(&newest.expect("a picture while the finger moves"), "dragged");
        println!("dragging: {} pictures a second, gaps ms median {:.1}, 95% {:.1}", seen / 4, gaps[gaps.len() / 2] as f32 / 1e3, gaps[gaps.len() * 95 / 100] as f32 / 1e3);
        assert!(seen > 40, "{seen}");
        settle(1_500);
        tap(0.375, 0.967);
        settle(1_000);
        tap(0.4, 0.15);
        settle(1_500);
        let typed_at = Instant::now();
        for c in "pear".chars() {
            screen.ask(Want::Text(c.to_string()));
            std::thread::sleep(Duration::from_millis(70));
        }
        next(3_000).expect("the text shows");
        println!("typed and seen within {} ms", typed_at.elapsed().as_millis());
        save(&settle(900).unwrap(), "typed");
        for _ in 0..4 {
            screen.ask(Want::Key(Button::Erase));
        }
        settle(700);
        // Hidden, it sends nothing.
        screen.seen(false, 960);
        settle(400);
        tap(0.125, 0.967);
        assert!(next(1_200).is_none(), "no picture while hidden");
        screen.seen(true, 960);
        assert!(next(3_000).is_some(), "at once again");
        screen.ask(Want::Stop);
        assert!(matches!(screen.said.iter().find(|s| matches!(s, Said::Ended(_))), Some(Said::Ended(None))));
    }
}
