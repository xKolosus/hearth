//! `hearth phone`: an agent sees and drives an emulator of this PC, or a phone by cable once the person allowed it. Each
//! command that touches a phone takes its lease from serve first, so two agents never tap on one screen; the lease lives
//! on for some minutes, and the next command renews it.

use chrono::Utc;
use clap::{Args, Subcommand};
use hearth_core::claude::live::{same_session, scan_live, LiveSession};
use hearth_core::phone_dev::running::{self, Running};
use hearth_core::phone_dev::{refs, tree, Adb, Device, Key, Places, Refs, ShellWord, Target, VmState};
use hearth_core::serve::{conflict_message, normalize_device, Client, PhoneHolder, PhoneLease, Request, Response, MAX_TTL_SECS};
use hearth_core::{HearthConfig, HearthPaths};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Somebody else has the phone: the same code as a job that got no turn.
const BUSY_EXIT: i32 = 75;
/// How long a phone that is still starting is waited for: less than any lease taken here.
const STARTS_WITHIN: Duration = Duration::from_secs(45);
const INSTALL_SECS: u32 = 180 + 30;
/// adb gives an install up to five minutes: the lease must outlast it.
const INSTALL_RUNS_SECS: u32 = 300 + 30;
/// Pictures kept in Hearth's folder.
const KEEP_SHOTS: usize = 20;
const OLD_SERVE: &str = "The Hearth service that runs is older than this command and cannot share phones yet. Restart Hearth: end the service with `hearth serve --stop`, then try again.";
const NO_CABLE: &str = "Agents are not allowed to drive a phone on the cable. Turn on 'Agents may use a phone on the cable' in Hearth Settings.";

#[derive(Debug, Clone, PartialEq, Args)]
pub struct PhoneArgs {
    /// The phone, as `hearth phone list` names it. Without it: the only emulator that runs. A phone by cable is never picked
    /// by itself.
    #[arg(long, global = true, value_name = "SERIAL")]
    pub device: Option<String>,
    /// Your session's full id (Claude Code tells its shells, so it is known there).
    #[arg(long, global = true, value_name = "ID")]
    pub session: Option<String>,
    /// Who you are, when no session is known, or beside the agent that started you: a subagent gives a name of its own.
    #[arg(long = "as", global = true, value_name = "NAME")]
    pub as_name: Option<String>,
    #[command(subcommand)]
    pub action: PhoneCmd,
}

#[derive(Debug, Clone, PartialEq, Subcommand)]
pub enum PhoneCmd {
    /// The emulators that run and the phones by cable, and who uses them.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Take the phone. The other commands do it too, for two minutes from each use.
    Claim {
        /// For how long.
        #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..=i64::from(MAX_TTL_SECS)))]
        seconds: Option<u32>,
    },
    /// Give the phone back, for the next one.
    Release,
    /// Let a paused emulator run again, and wait until it has started.
    Wake,
    /// What is on the screen, as text. What can be used has a number, for `tap p3`.
    #[command(visible_alias = "tree")]
    Look,
    /// A picture of the screen, as a PNG file. It shows everything, also passwords and keys.
    Shot {
        /// Where to write it; a file that is there already is not replaced. Without it: in Hearth's folder, which keeps the
        /// newest 20.
        #[arg(long, value_name = "PATH")]
        out: Option<PathBuf>,
    },
    /// Touch the screen.
    Tap {
        /// A number of the last look (`p3`), pixels (`540 1200`) or parts of the screen (`50% 30%`).
        #[arg(required = true, num_args = 1..=2)]
        target: Vec<String>,
        /// Then show what is on the screen.
        #[arg(long)]
        look: bool,
    },
    /// Move a finger from one place to the other, in pixels or parts of the screen. To the same place: a long press.
    Swipe {
        x1: String,
        y1: String,
        x2: String,
        y2: String,
        /// How long it takes, in milliseconds.
        #[arg(long, default_value_t = 300, value_parser = clap::value_parser!(u32).range(20..=10_000))]
        ms: u32,
        #[arg(long)]
        look: bool,
    },
    /// Type into the field that has the cursor: plain letters, digits and signs only.
    Type {
        #[arg(allow_hyphen_values = true, value_parser = typeable)]
        text: String,
        #[arg(long)]
        look: bool,
    },
    /// Press a key: back, home, recents, enter, tab, escape, erase, erase-next, left, right, up, down or wake.
    Key {
        #[arg(value_parser = Key::parse)]
        name: Key,
        #[arg(long)]
        look: bool,
    },
    /// Install an app from this PC (.apk), over the one that is there: its data stays.
    Install { apk: PathBuf },
    /// Open an app: `com.example.app`, or one of its screens, `com.example.app/.MainActivity`.
    Launch {
        #[arg(value_parser = app_name)]
        target: String,
        #[arg(long)]
        look: bool,
    },
    /// The end of the phone's log, without keys.
    Logcat {
        #[arg(long, default_value_t = 200, value_parser = clap::value_parser!(u32).range(1..=2_000))]
        lines: u32,
    },
}

fn typeable(text: &str) -> Result<String, String> {
    ShellWord::text(text).map(|_| text.to_string())
}

fn app_name(name: &str) -> Result<String, String> {
    ShellWord::component(name).map(|_| name.to_string())
}

/// Why a command ended without doing it.
#[derive(Debug, PartialEq)]
enum Stop {
    /// Another session has the phone.
    Busy(String),
    Failed(String),
}

impl From<String> for Stop {
    fn from(why: String) -> Stop {
        Stop::Failed(why)
    }
}

/// Runs the command and gives its exit code: 0, 75 when somebody else has the phone, else 1.
pub fn run(args: PhoneArgs, paths: &HearthPaths) -> i32 {
    let (why, code) = match act(args, paths, &mut std::io::stdout()) {
        Ok(()) => return 0,
        Err(Stop::Busy(why)) => (why, BUSY_EXIT),
        Err(Stop::Failed(why)) => (why, 1),
    };
    eprintln!("hearth: {why}");
    code
}

fn act(args: PhoneArgs, paths: &HearthPaths, out: &mut impl Write) -> Result<(), Stop> {
    let PhoneArgs { device, session, as_name, action } = args;
    let config = HearthConfig::load(paths);
    if let PhoneCmd::List { json } = action {
        return Ok(list(paths, &config, json, out)?);
    }
    // All that can be wrong with the command itself is said before it takes the phone.
    let spots = spots_of(&action)?;
    if let PhoneCmd::Shot { out: Some(file) } = &action {
        check_free(file)?;
    }
    let live = scan_live(&paths.claude_sessions_dir());
    let holder = holder(session, as_name, |name| std::env::var(name).ok(), &live)?;
    let serial = match device {
        Some(named) => normalize_device(&named)?,
        None => only_emulator(&running::running())?,
    };
    // Giving it back is always allowed.
    if !matches!(action, PhoneCmd::Release) {
        check_cable(&serial, config.phone_usb_for_agents)?;
    }
    let serve = Client::connect_or_start(paths)?;
    let mut mine = Mine { paths, config: &config, serve, holder, serial };
    match action {
        PhoneCmd::Release => {
            mine.release()?;
            say(out, &format!("{} is free.", mine.serial))?;
        }
        PhoneCmd::Claim { seconds } => {
            let lease = mine.take(seconds)?;
            // The next command finds it running.
            running::wake(&mine.serial)?;
            let left = (lease.until - Utc::now()).num_seconds().max(1);
            say(out, &format!("{} is yours for {left} s. Each command that uses it makes that at least two minutes again. Done: hearth phone release", mine.serial))?;
        }
        PhoneCmd::Wake => {
            mine.ready(None, None)?;
            say(out, &format!("{} runs.", mine.serial))?;
        }
        PhoneCmd::Look => mine.ready(None, None)?.look(out)?,
        PhoneCmd::Shot { out: file } => mine.ready(None, None)?.shot(file.as_deref(), out)?,
        PhoneCmd::Tap { look, .. } => {
            let phone = mine.ready(None, None)?;
            let at = phone.places(&spots)?[0];
            phone.forget_numbers()?;
            phone.adb.tap(&phone.serial, at)?;
            phone.done(&format!("Tapped {} {}.", at.0, at.1), look, out)?;
        }
        PhoneCmd::Swipe { ms, look, .. } => {
            let phone = mine.ready(None, None)?;
            let way = phone.places(&spots)?;
            phone.forget_numbers()?;
            phone.adb.swipe(&phone.serial, way[0], way[1], ms)?;
            phone.done(&format!("Swiped from {} {} to {} {}.", way[0].0, way[0].1, way[1].0, way[1].1), look, out)?;
        }
        PhoneCmd::Type { text, look } => {
            let phone = mine.ready(None, None)?;
            phone.adb.type_text(&phone.serial, &text)?;
            phone.done(&format!("Typed {} characters.", text.chars().count()), look, out)?;
        }
        PhoneCmd::Key { name, look } => {
            let phone = mine.ready(None, None)?;
            phone.forget_numbers()?;
            phone.adb.key(&phone.serial, name)?;
            phone.done("Pressed.", look, out)?;
        }
        PhoneCmd::Install { apk } => {
            let apk = std::path::absolute(&apk).map_err(|e| format!("{}: {e}", apk.display()))?;
            let phone = mine.ready(Some(INSTALL_SECS), Some(INSTALL_RUNS_SECS))?;
            phone.forget_numbers()?;
            phone.adb.install_apk(&phone.serial, &apk)?;
            say(out, &format!("Installed {}.", apk.display()))?;
        }
        PhoneCmd::Launch { target, look } => {
            let phone = mine.ready(None, None)?;
            phone.forget_numbers()?;
            let screen = phone.adb.launch(&phone.serial, &target)?;
            phone.done(&format!("Opened {screen}."), look, out)?;
        }
        PhoneCmd::Logcat { lines } => {
            let phone = mine.ready(None, None)?;
            say(out, phone.adb.logcat(&phone.serial, lines)?.trim_end())?;
        }
        PhoneCmd::List { .. } => {}
    }
    Ok(())
}

fn say(out: &mut impl Write, text: &str) -> Result<(), String> {
    writeln!(out, "{text}").map_err(|e| e.to_string())
}

/// Who asks, so that two agents are never taken for one.
fn holder(session: Option<String>, as_name: Option<String>, env: impl Fn(&str) -> Option<String>, live: &[LiveSession]) -> Result<PhoneHolder, String> {
    let filled = |text: Option<String>| text.map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
    let as_name = filled(as_name);
    let session = filled(session).or_else(|| filled(env("HEARTH_SESSION_ID"))).or_else(|| filled(env("CLAUDE_CODE_SESSION_ID")));
    match (session, as_name) {
        (Some(session), seat) => {
            // This command's own process is gone at once: only the agent's says how long the phone is needed.
            let agent = live.iter().find(|l| same_session(&l.session_id, &session));
            Ok(PhoneHolder { name: agent.and_then(|l| l.name.clone()), pid: agent.map(|l| l.pid), session, seat })
        }
        (None, Some(name)) => Ok(PhoneHolder { session: name.clone(), seat: None, name: Some(name), pid: None }),
        (None, None) => Err("Hearth does not know who you are, and two agents must not use one phone at once. Say --session <your session id>, or --as <a name of your own>, the same one each time.".into()),
    }
}

fn only_emulator(running: &[Running]) -> Result<String, String> {
    match running {
        [one] => Ok(one.serial.clone()),
        [] => Err("No emulator runs. The person can start one in Hearth's Phone tab. For a phone by cable say which: --device <serial>, as `hearth phone list` names it.".into()),
        more => {
            let names: Vec<String> = more.iter().map(|r| format!("{} ({})", r.serial, r.name)).collect();
            Err(format!("More than one emulator runs. Say which, with --device: {}.", names.join(", ")))
        }
    }
}

fn is_emulator(serial: &str) -> bool {
    serial
        .strip_prefix("emulator-")
        .and_then(|port| port.parse::<u16>().ok())
        .is_some_and(|port| (5554..=5680).contains(&port) && port % 2 == 0)
}

fn check_cable(serial: &str, is_allowed: bool) -> Result<(), String> {
    if is_emulator(serial) || is_allowed { Ok(()) } else { Err(NO_CABLE.into()) }
}

/// A place as it was typed.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Spot {
    Pixel(u32, u32),
    Of(Target),
}

impl Spot {
    fn parse(said: &str) -> Result<Spot, String> {
        let parts: Vec<&str> = said.split(|c: char| c.is_whitespace() || c == ',').filter(|p| !p.is_empty()).collect();
        if let [x, y] = parts[..] {
            if let (Ok(x), Ok(y)) = (x.parse(), y.parse()) {
                return Ok(Spot::Pixel(x, y));
            }
        }
        Target::parse(said).map(Spot::Of).map_err(|why| format!("{why} Pixels work too: 540 1200."))
    }
}

/// Where the finger of this command goes.
fn spots_of(action: &PhoneCmd) -> Result<Vec<Spot>, String> {
    match action {
        PhoneCmd::Tap { target, .. } => Ok(vec![Spot::parse(&target.join(" "))?]),
        PhoneCmd::Swipe { x1, y1, x2, y2, .. } => Ok(vec![Spot::parse(&format!("{x1} {y1}"))?, Spot::parse(&format!("{x2} {y2}"))?]),
        _ => Ok(Vec::new()),
    }
}

/// The phone that was asked for, and who asks.
struct Mine<'a> {
    paths: &'a HearthPaths,
    config: &'a HearthConfig,
    serve: Client,
    holder: PhoneHolder,
    serial: String,
}

/// A phone that is this session's, runs and has started.
struct Phone<'a> {
    state_dir: &'a Path,
    adb: Adb,
    serial: String,
    lease: PhoneLease,
}

impl<'a> Mine<'a> {
    /// Takes the lease, or renews it.
    fn take(&mut self, seconds: Option<u32>) -> Result<PhoneLease, Stop> {
        let ask = Request::PhoneAcquire { device: self.serial.clone(), holder: self.holder.clone(), seconds };
        match self.serve.call(ask)? {
            Response::PhoneLease { lease, yours: true } => Ok(lease),
            Response::PhoneLease { lease, yours: false } => Err(Stop::Busy(conflict_message(&lease, Utc::now()))),
            other => Err(Stop::Failed(refused(other))),
        }
    }

    fn release(&mut self) -> Result<(), String> {
        match self.serve.call(Request::PhoneRelease { device: self.serial.clone(), holder: self.holder.clone() })? {
            Response::Ok => Ok(()),
            other => Err(refused(other)),
        }
    }

    /// Takes the phone, then has it run: adb waits for ever on a paused emulator. `then` is how long the lease has to last
    /// from when the phone is ready, where that is longer.
    fn ready(&mut self, seconds: Option<u32>, then: Option<u32>) -> Result<Phone<'a>, Stop> {
        let mut lease = self.take(seconds)?;
        let since = Instant::now();
        running::wake(&self.serial)?;
        let adb = Adb::open(&places(self.config))?;
        if !running::running().iter().any(|r| r.serial == self.serial) && !adb.devices()?.iter().any(|d| d.serial == self.serial) {
            return Err(Stop::Failed(format!("{} is not connected, or does not let this PC in. See: hearth phone list", self.serial)));
        }
        if is_emulator(&self.serial) {
            adb.wait_boot_completed(&self.serial, STARTS_WITHIN)?;
        }
        // One that was still starting has used up some of the time.
        if then.is_some() || since.elapsed() > Duration::from_secs(2) {
            lease = self.take(then.or(seconds))?;
        }
        Ok(Phone { state_dir: &self.paths.hearth_state_dir, adb, serial: self.serial.clone(), lease })
    }
}

/// Serve's answer that is not the one asked for, in words.
fn refused(said: Response) -> String {
    match said {
        Response::Error { message } if message.starts_with("bad request") => OLD_SERVE.into(),
        Response::Error { message } => message,
        other => format!("unexpected reply: {other:?}"),
    }
}

fn places(config: &HearthConfig) -> Places {
    Places { sdk: config.android_sdk.clone(), emulators: config.android_emulators.clone() }
}

impl Phone<'_> {
    /// The pixels of what was typed. Parts of the screen and saved look refs check the size as held now.
    fn places(&self, spots: &[Spot]) -> Result<Vec<(u32, u32)>, String> {
        let needs_size = |s: &Spot| matches!(s, Spot::Of(Target::Percent(..)) | Spot::Of(Target::Ref(..)));
        let size = if spots.iter().any(needs_size) { png_size(&self.adb.screencap_png(&self.serial)?)? } else { (0, 0) };
        let place = |spot: &Spot| match *spot {
            Spot::Pixel(x, y) => Ok((x, y)),
            Spot::Of(target) => target.point(|| Ok(size), || Refs::load(self.state_dir, &self.serial, self.lease.id, Utc::now())),
        };
        spots.iter().map(place).collect()
    }

    /// Before anything that changes the screen: the numbers of the last look would point at something else.
    fn forget_numbers(&self) -> Result<(), String> {
        refs::invalidate(self.state_dir, &self.serial)
    }

    /// Said before the look: when that fails, nobody does the same thing twice.
    fn done(&self, what: &str, look: bool, out: &mut impl Write) -> Result<(), String> {
        say(out, what)?;
        if look { self.look(out) } else { Ok(()) }
    }

    fn look(&self, out: &mut impl Write) -> Result<(), String> {
        let saved_at = Utc::now();
        let screen = tree::read(&self.adb.dump_ui_xml(&self.serial)?, &self.serial)?;
        let size = tree::turned(self.adb.screen_size(&self.serial)?, screen.rotation);
        // Kept before it is shown: a number that is seen can be used.
        Refs { lease_id: self.lease.id, saved_at, screen: size, points: screen.points }.save(self.state_dir, &self.serial)?;
        say(out, screen.text.trim_end())
    }

    fn shot(&self, file: Option<&Path>, out: &mut impl Write) -> Result<(), String> {
        let png = self.adb.screencap_png(&self.serial)?;
        let (w, h) = png_size(&png)?;
        let path = match file {
            Some(file) => {
                write_new(file, &png)?;
                std::path::absolute(file).unwrap_or_else(|_| file.to_path_buf())
            }
            None => keep_shot(&self.state_dir.join("phone").join("shots"), &self.serial, &png)?,
        };
        say(out, &format!("{} ({w}x{h})", path.display()))
    }
}

/// The width and height that a PNG file says of itself in its first part.
fn png_size(png: &[u8]) -> Result<(u32, u32), String> {
    let number = |at: usize| Some(u32::from_be_bytes(png.get(at..at + 4)?.try_into().ok()?));
    let size = number(16).zip(number(20)).filter(|(w, h)| *w > 0 && *h > 0 && png[12..16] == *b"IHDR");
    size.ok_or_else(|| "The phone's picture is damaged.".into())
}

fn check_free(file: &Path) -> Result<(), String> {
    if file.exists() { Err(format!("{} is there already, and is not replaced. Give another name.", file.display())) } else { Ok(()) }
}

/// Never over a file that is there, also when it came a moment ago.
fn write_new(file: &Path, bytes: &[u8]) -> Result<(), String> {
    check_free(file)?;
    let made = std::fs::OpenOptions::new().write(true).create_new(true).open(file);
    made.and_then(|mut f| f.write_all(bytes)).map_err(|e| format!("The picture could not be written to {}: {e}.", file.display()))
}

/// Keeps a picture in Hearth's folder, where the oldest ones go.
fn keep_shot(folder: &Path, serial: &str, png: &[u8]) -> Result<PathBuf, String> {
    std::fs::create_dir_all(folder).map_err(|e| format!("make {}: {e}", folder.display()))?;
    let phone: String = serial.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
    let path = folder.join(format!("{}-{phone}.png", Utc::now().format("%Y%m%d-%H%M%S-%3f")));
    write_new(&path, png)?;
    prune_shots(folder);
    Ok(path)
}

/// The names begin with the time, so their order is the pictures'. Other files stay.
fn prune_shots(folder: &Path) {
    let is_ours = |name: &str| name.ends_with(".png") && name.len() > 19 && name.bytes().take(19).all(|b| b.is_ascii_digit() || b == b'-');
    let mut names: Vec<String> = std::fs::read_dir(folder).into_iter().flatten().flatten().filter_map(|e| e.file_name().into_string().ok()).filter(|n| is_ours(n)).collect();
    names.sort_unstable_by(|a, b| b.cmp(a));
    for old in names.iter().skip(KEEP_SHOTS) {
        let _ = std::fs::remove_file(folder.join(old));
    }
}

/// A phone in the list.
#[derive(Debug, PartialEq)]
struct Row {
    device: Device,
    state: &'static str,
    lease: Option<PhoneLease>,
}

fn list(paths: &HearthPaths, config: &HearthConfig, json: bool, out: &mut impl Write) -> Result<(), String> {
    let mut notes = Vec::new();
    let connected = Adb::open(&places(config)).and_then(|adb| adb.devices()).unwrap_or_else(|why| {
        notes.push(why);
        Vec::new()
    });
    let leases = leases(paths).unwrap_or_else(|why| {
        notes.push(why);
        Vec::new()
    });
    let rows = rows(running::running(), connected, running::state, leases);
    let may_use = |r: &Row| check_cable(&r.device.serial, config.phone_usb_for_agents).is_ok();
    if json {
        let phones: Vec<serde_json::Value> = rows
            .iter()
            .map(|r| {
                serde_json::json!({
                    "serial": r.device.serial,
                    "name": r.device.name,
                    "kind": if r.device.is_emulator() { "emulator" } else { "cable" },
                    "state": r.state,
                    "agents_may_use": may_use(r),
                    "lease": r.lease,
                })
            })
            .collect();
        return say(out, &serde_json::json!({ "phones": phones, "notes": notes }).to_string());
    }
    if rows.is_empty() {
        say(out, "No emulator runs and no phone is connected. The person can start an emulator in Hearth's Phone tab.")?;
    }
    for r in &rows {
        say(out, &line_of(r, may_use(r)))?;
    }
    notes.iter().try_for_each(|note| say(out, &format!("Note: {note}")))
}

/// Who uses which phone. Without serve nobody does, so it is not started for this.
fn leases(paths: &HearthPaths) -> Result<Vec<PhoneLease>, String> {
    let Ok(mut serve) = Client::connect(paths) else { return Ok(Vec::new()) };
    match serve.call(Request::PhoneLeases)? {
        Response::PhoneLeases { leases } => Ok(leases),
        other => Err(refused(other)),
    }
}

/// The emulators first, also those that adb does not list, such as one that is starting.
fn rows(running: Vec<Running>, connected: Vec<Device>, state: impl Fn(&str) -> Option<VmState>, leases: Vec<PhoneLease>) -> Vec<Row> {
    let mut devices: Vec<Device> = running.into_iter().map(|r| Device { serial: r.serial, name: r.name }).collect();
    let more: Vec<Device> = connected.into_iter().filter(|c| !devices.iter().any(|d| d.serial == c.serial)).collect();
    devices.extend(more);
    let row = |device: Device| {
        let state = match (device.is_emulator(), state(&device.serial)) {
            (false, _) => "connected",
            (true, Some(VmState::Running)) => "running",
            (true, Some(VmState::Paused)) => "paused",
            (true, Some(VmState::Shutdown)) => "ending",
            (true, Some(VmState::Unknown) | None) => "unknown",
        };
        let lease = leases.iter().find(|l| normalize_device(&device.serial).is_ok_and(|d| d == l.device)).cloned();
        Row { device, state, lease }
    };
    devices.into_iter().map(row).collect()
}

fn line_of(row: &Row, may_use: bool) -> String {
    let Device { serial, name } = &row.device;
    let kind = match (row.device.is_emulator(), may_use) {
        (true, _) => format!("emulator, {}", row.state),
        (false, true) => "by cable".into(),
        (false, false) => "by cable, not for agents".into(),
    };
    let used = row.lease.as_ref().map_or_else(|| "free".to_string(), |l| {
        let who = l.holder.name.as_ref().or(l.holder.seat.as_ref()).unwrap_or(&l.holder.session);
        format!("used by {who}, {} s left", (l.until - Utc::now()).num_seconds().max(1))
    });
    format!("{serial}  {name}  {kind}  {used}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use hearth_core::model::LiveStatus;
    use hearth_core::serve::{Endpoint, Envelope};
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::sync::mpsc::{channel, Receiver};

    const PHONE: &str = "emulator-5554";

    #[derive(Debug, Parser)]
    struct Alone {
        #[command(flatten)]
        args: PhoneArgs,
    }

    fn parse(words: &[&str]) -> Result<PhoneArgs, String> {
        Alone::try_parse_from(["phone"].iter().chain(words)).map(|a| a.args).map_err(|e| e.to_string())
    }

    fn action(words: &[&str]) -> PhoneCmd {
        parse(words).unwrap().action
    }

    fn temp_paths(tmp: &tempfile::TempDir) -> HearthPaths {
        let dir = |name: &str| tmp.path().join(name);
        std::fs::create_dir_all(dir("state")).unwrap();
        HearthPaths { agy_brain_dir: dir("agy"), claude_projects_dir: dir("claude"), hearth_state_dir: dir("state"), code_roots: Vec::new() }
    }

    fn lease(device: &str, session: &str, name: Option<&str>) -> PhoneLease {
        let holder = PhoneHolder { session: session.into(), seat: None, name: name.map(String::from), pid: None };
        PhoneLease { device: device.into(), holder, id: 7, since: Utc::now(), until: Utc::now() + chrono::Duration::seconds(100) }
    }

    /// A serve for `paths` that gives `answer` to all but a ping, and tells what it was asked.
    fn scripted(paths: &HearthPaths, answer: Response) -> Receiver<Request> {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        Endpoint { port, token: "word".into(), pid: std::process::id() }.write(paths).unwrap();
        let (tell, asked) = channel();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut back = stream.try_clone().unwrap();
                for line in BufReader::new(stream).lines().map_while(Result::ok) {
                    let request = serde_json::from_str::<Envelope>(&line).unwrap().request;
                    let said = if request == Request::Ping { Response::Ok } else { answer.clone() };
                    if request != Request::Ping {
                        let _ = tell.send(request);
                    }
                    writeln!(back, "{}", serde_json::to_string(&said).unwrap()).unwrap();
                }
            }
        });
        asked
    }

    #[test]
    fn the_commands_read_as_an_agent_writes_them() {
        assert_eq!((action(&["look"]), action(&["tree"])), (PhoneCmd::Look, PhoneCmd::Look));
        let tap = |words: &[&str], look: bool| PhoneCmd::Tap { target: words.iter().map(|w| w.to_string()).collect(), look };
        assert_eq!(action(&["tap", "p3", "--look"]), tap(&["p3"], true));
        assert_eq!(action(&["tap", "50%", "30%"]), tap(&["50%", "30%"], false));
        assert!(parse(&["tap"]).is_err() && parse(&["tap", "1", "2", "3"]).is_err());
        assert_eq!(action(&["type", "-5 % off", "--look"]), PhoneCmd::Type { text: "-5 % off".into(), look: true });
        assert!(parse(&["type", "caf\u{e9}"]).unwrap_err().contains("cannot be typed"));
        assert_eq!(action(&["key", "Back"]), PhoneCmd::Key { name: Key::Back, look: false });
        assert!(parse(&["key", "power"]).unwrap_err().contains("recents"));
        assert!(parse(&["launch", "com.example.app; reboot"]).is_err());
        assert_eq!((action(&["logcat"]), action(&["claim", "--seconds", "900"])), (PhoneCmd::Logcat { lines: 200 }, PhoneCmd::Claim { seconds: Some(900) }));
        for wrong in [["logcat", "--lines", "0"], ["logcat", "--lines", "2001"], ["claim", "--seconds", "901"]] {
            assert!(parse(&wrong).is_err(), "{wrong:?}");
        }
        // Who and which can stand before the command and after it.
        for words in [["--device", PHONE, "--as", "tester", "shot"], ["shot", "--device", PHONE, "--as", "tester"]] {
            let args = parse(&words).unwrap();
            assert_eq!((args.device.as_deref(), args.as_name.as_deref(), args.session), (Some(PHONE), Some("tester"), None));
        }
    }

    #[test]
    fn a_place_is_a_number_pixels_or_parts_of_the_screen() {
        let spot = |words: &[&str]| spots_of(&action(words)).map(|s| s[0]);
        assert_eq!((spot(&["tap", "p3"]), spot(&["tap", "@p3"])), (Ok(Spot::Of(Target::Ref(3))), Ok(Spot::Of(Target::Ref(3)))));
        assert_eq!((spot(&["tap", "50%", "30%"]), spot(&["tap", "50% 30%"])), (Ok(Spot::Of(Target::Percent(50.0, 30.0))), Ok(Spot::Of(Target::Percent(50.0, 30.0)))));
        assert_eq!(spot(&["tap", "540", "1200"]), Ok(Spot::Pixel(540, 1200)));
        assert!(spot(&["tap", "540"]).unwrap_err().contains("540 1200"));
        let way = spots_of(&action(&["swipe", "50%", "80%", "540", "200"])).unwrap();
        assert_eq!(way, [Spot::Of(Target::Percent(50.0, 80.0)), Spot::Pixel(540, 200)]);
        assert!(spots_of(&action(&["swipe", "50%", "80", "540", "200"])).is_err());
    }

    #[test]
    fn two_agents_are_never_taken_for_one() {
        let open = LiveSession { session_id: "AB-1".into(), pid: 42, status: LiveStatus::Busy, asks: false, status_at: None, name: Some("Fix the list".into()), cwd: None };
        let live = [open];
        let some = |t: &str| Some(t.to_string());
        let claude = |name: &str| (name == "CLAUDE_CODE_SESSION_ID").then(|| "ab-1".to_string());
        let of_claude = holder(None, some("tester"), claude, &live).unwrap();
        assert_eq!(of_claude, PhoneHolder { session: "ab-1".into(), seat: some("tester"), name: some("Fix the list"), pid: Some(42) });
        let of_hearth = holder(None, None, |name| Some(name.to_string()), &live).unwrap();
        assert_eq!((of_hearth.session.as_str(), of_hearth.pid), ("HEARTH_SESSION_ID", None), "never this command's own process");
        assert_eq!(holder(some("s-9"), None, claude, &live).unwrap().session, "s-9", "what was said counts first");
        let named = holder(None, some("tester"), |_| Some(" ".into()), &live).unwrap();
        assert_eq!((named.session.as_str(), named.name.as_deref()), ("tester", Some("tester")));
        let refused = holder(None, some(" "), |_| None, &live).unwrap_err();
        assert!(refused.contains("--session") && refused.contains("--as"), "{refused}");
    }

    #[test]
    fn only_the_one_emulator_that_runs_is_picked_by_itself() {
        let emulator = |port: u16| Running { serial: format!("emulator-{port}"), name: "Pixel 9".into(), pid: 1 };
        assert_eq!(only_emulator(&[emulator(5554)]), Ok(PHONE.into()));
        let two = only_emulator(&[emulator(5554), emulator(5556)]).unwrap_err();
        assert!(two.contains("--device") && two.contains("emulator-5556 (Pixel 9)"), "{two}");
        // A phone by cable may be there: it is only told how to name it.
        assert!(only_emulator(&[]).unwrap_err().contains("--device"));
    }

    #[test]
    fn a_phone_by_cable_needs_the_persons_yes() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = temp_paths(&tmp);
        let asked = scripted(&paths, Response::PhoneLease { lease: lease("ZY22", "s-2", None), yours: false });
        let tap = || parse(&["tap", "p1", "--device", "ZY22", "--session", "s-1"]).unwrap();
        assert_eq!(act(tap(), &paths, &mut Vec::new()), Err(Stop::Failed(NO_CABLE.into())));
        assert_eq!(run(tap(), &paths), 1);
        assert!(asked.try_recv().is_err(), "not even its lease is asked for");
        let config = HearthConfig { phone_usb_for_agents: true, ..HearthConfig::load(&paths) };
        config.save(&paths).unwrap();
        assert_eq!(run(tap(), &paths), BUSY_EXIT);
        // Giving one back works also once it is off again.
        HearthConfig { phone_usb_for_agents: false, ..config }.save(&paths).unwrap();
        let _ = act(parse(&["release", "--device", "ZY22", "--session", "s-1"]).unwrap(), &paths, &mut Vec::new());
        assert!(asked.try_iter().any(|r| matches!(r, Request::PhoneRelease { .. })));
    }

    #[test]
    fn a_phone_that_somebody_else_has_exits_75_and_says_who() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = temp_paths(&tmp);
        let asked = scripted(&paths, Response::PhoneLease { lease: lease(PHONE, "s-2", Some("Fix the list")), yours: false });
        let install = || parse(&["install", "app.apk", "--device", "localhost:5555", "--session", "s-1", "--as", "tester"]).unwrap();
        assert_eq!(run(install(), &paths), 75);
        let Request::PhoneAcquire { device, holder, seconds } = asked.recv().unwrap() else { panic!("no lease was asked for") };
        assert_eq!((device.as_str(), holder.session.as_str(), holder.seat.as_deref(), seconds), (PHONE, "s-1", Some("tester"), Some(210)));
        let Err(Stop::Busy(why)) = act(install(), &paths, &mut Vec::new()) else { panic!("it went on") };
        assert!(why.contains("Fix the list") && why.contains(PHONE), "{why}");
    }

    #[test]
    fn a_serve_from_before_phones_is_named_calmly() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = temp_paths(&tmp);
        let _asked = scripted(&paths, Response::error("bad request: unknown variant `phone_acquire`"));
        let look = parse(&["look", "--device", PHONE, "--session", "s-1"]).unwrap();
        assert_eq!(act(look, &paths, &mut Vec::new()), Err(Stop::Failed(OLD_SERVE.into())));
        assert_eq!(leases(&paths), Err(OLD_SERVE.into()));
    }

    #[test]
    fn a_picture_never_replaces_a_file_and_the_oldest_ones_go() {
        let tmp = tempfile::tempdir().unwrap();
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        png.extend([1080u32, 2400].iter().flat_map(|n| n.to_be_bytes()));
        assert_eq!(png_size(&png), Ok((1080, 2400)));
        assert!(png_size(&png[..22]).is_err() && png_size(b"").is_err());

        let file = tmp.path().join("mine.png");
        write_new(&file, b"first").unwrap();
        assert!(write_new(&file, b"second").unwrap_err().contains("already"));
        assert_eq!(std::fs::read(&file).unwrap(), b"first");

        for n in 0..25 {
            std::fs::write(tmp.path().join(format!("20200101-0000{n:02}-000-{PHONE}.png")), b"old").unwrap();
        }
        let newest = keep_shot(tmp.path(), "192.168.1.20:5555", &png).unwrap();
        assert!(newest.exists() && newest.to_string_lossy().ends_with("-192_168_1_20_5555.png"));
        assert!(file.exists(), "a file of somebody else stays");
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), KEEP_SHOTS + 1);
        assert!(!tmp.path().join(format!("20200101-000005-000-{PHONE}.png")).exists());
        assert!(tmp.path().join(format!("20200101-000006-000-{PHONE}.png")).exists());
    }

    #[test]
    fn the_list_says_what_runs_and_who_uses_it() {
        let emulator = |serial: &str| Running { serial: serial.into(), name: "Pixel 9".into(), pid: 1 };
        let device = |serial: &str| Device { serial: serial.into(), name: "POCO X6".into() };
        let state = |serial: &str| (serial == PHONE).then_some(VmState::Paused);
        let all = rows(vec![emulator(PHONE), emulator("emulator-5556")], vec![device(PHONE), device("ZY22")], state, vec![lease(PHONE, "s-2", Some("Fix the list"))]);
        let lines: Vec<String> = all.iter().map(|r| line_of(r, r.device.is_emulator())).collect();
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert!(lines[0].starts_with("emulator-5554  Pixel 9  emulator, paused  used by Fix the list, "), "{lines:?}");
        assert_eq!(lines[1..], ["emulator-5556  Pixel 9  emulator, unknown  free", "ZY22  POCO X6  by cable, not for agents  free"]);
        assert!(line_of(&all[2], true).contains("by cable  free"));
    }
}
