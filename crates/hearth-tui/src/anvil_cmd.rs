//! `hearth serve`, `run`, `wait`, `anvil`, `inbox` and `msg`: the CLI side of Anvil's queue and the agent mailbox.
//! Every write goes through `hearth serve`; waiting is a local loop over loopback, so it costs no tokens.

use chrono::{DateTime, Local, Utc};
use clap::{Args, ValueEnum};
use hearth_core::anvil::{keep_limit, DiskLoad, JobKind, SlotState, Usage, Weight};
use hearth_core::os::{wait_capped, JobMeter, Waited, TIMED_OUT_EXIT};
use hearth_core::serve::{
    lock_line, remove_if_slot, slot_job_name, try_take, AnvilSettings, Client, HoldAge, Request, Response, SlotAsk, SlotView, StatusView, Taken,
};
use hearth_core::mailbox::{address_book, framed, resolve};
use hearth_core::{fmt_duration, load_fast_snapshot, HearthPaths, NeedsAction, NewMessage, Provider};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::cli::CliProvider;

/// How often a waiting or running client renews its lease (the lease lasts 90 s).
const HEARTBEAT: Duration = Duration::from_secs(20);
/// How often `run` and `wait` look again while queued.
const POLL: Duration = Duration::from_secs(2);
/// How often `inbox --wait` looks for mail: a message is seen within a second of being sent.
const MAIL_POLL: Duration = Duration::from_secs(1);
/// `hearth run --build-lock` found the lock held: one try, then out, like the shell scripts before it.
const LOCK_HELD_EXIT: i32 = 75;
/// How long `hearth run --build-lock` waits for leftovers of its command to end before it keeps the lock.
const TREE_CONFIRM: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum KindArg {
    Build,
    Test,
    Bench,
    Scan,
    Other,
}

impl From<KindArg> for JobKind {
    fn from(k: KindArg) -> Self {
        match k {
            KindArg::Build => JobKind::Build,
            KindArg::Test => JobKind::Test,
            KindArg::Bench => JobKind::Bench,
            KindArg::Scan => JobKind::Scan,
            KindArg::Other => JobKind::Other,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum DiskArg {
    Light,
    Heavy,
}

impl From<DiskArg> for DiskLoad {
    fn from(d: DiskArg) -> Self {
        match d {
            DiskArg::Light => DiskLoad::Light,
            DiskArg::Heavy => DiskLoad::Heavy,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct RunArgs {
    /// What the job is; sets the weight assumed until the command has been measured.
    #[arg(short, long, value_enum, default_value = "build")]
    pub kind: KindArg,
    /// Cores the job needs (overrides the learned or default weight).
    #[arg(long)]
    pub cores: Option<u32>,
    /// RAM the job needs, in MB.
    #[arg(long)]
    pub ram_mb: Option<u32>,
    /// How hard the job leans on the disk.
    #[arg(long, value_enum)]
    pub disk: Option<DiskArg>,
    /// Run alone on the machine (timed benches).
    #[arg(long)]
    pub exclusive: bool,
    /// Repo the job belongs to (default: this folder's name).
    #[arg(long)]
    pub repo: Option<String>,
    /// Who holds the slot, as shown in the queue (default: the repo).
    #[arg(long)]
    pub holder: Option<String>,
    #[arg(short, long, value_enum)]
    pub provider: Option<CliProvider>,
    /// Expected length in minutes, shown as "until".
    #[arg(long)]
    pub minutes: Option<u32>,
    /// Hard cap in minutes: past it the job and everything it started are ended, the slot is freed and recorded
    /// as timed out, and `hearth run` exits 124 (like `timeout`).
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
    pub max_minutes: Option<u32>,
    /// Also hold the shared build lock (serve's external_lock) while the command runs: created only if absent,
    /// removed only while it is still this slot's. Needs --max-minutes and the repo in anvil.json's write_lock_for.
    #[arg(long, requires = "max_minutes")]
    pub build_lock: bool,
    /// The command, after `--`.
    #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
    pub command: Vec<String>,
}

impl RunArgs {
    /// The weight asked for, if any flag sets one; `None` lets serve decide.
    pub fn weight(&self) -> Option<Weight> {
        if self.exclusive {
            return Some(Weight::exclusive());
        }
        if self.cores.is_none() && self.ram_mb.is_none() && self.disk.is_none() {
            return None;
        }
        let base = JobKind::from(self.kind).default_weight();
        Some(Weight {
            cores: self.cores.unwrap_or(base.cores),
            ram_mb: self.ram_mb.unwrap_or(base.ram_mb),
            disk: self.disk.map_or(base.disk, DiskLoad::from),
            exclusive: false,
        })
    }

    pub fn ask(&self, pid: u32) -> SlotAsk {
        let repo = self.repo.clone().unwrap_or_else(current_folder_name);
        SlotAsk {
            holder: self.holder.clone().unwrap_or_else(|| repo.clone()),
            provider: self.provider.map(Provider::from),
            repo,
            command: self.command.join(" "),
            kind: self.kind.into(),
            weight: self.weight(),
            pid,
            expected_secs: self.minutes.map(|m| m * 60),
        }
    }
}

/// Whether a just-requested slot may go on. With `--build-lock` it must run at once: a run that waited in Anvil's
/// queue would take the lock the moment it frees, possibly ahead of a session booked before it by hand.
pub fn may_start(build_lock: bool, view: &SlotView) -> Result<(), String> {
    if build_lock && view.slot.state == SlotState::Queued {
        let pos = view.position.map_or(String::new(), |p| format!(" #{p}"));
        return Err(format!("MACHINE BUSY: slot {} would wait{pos}; --build-lock never waits in the queue", view.slot.id));
    }
    Ok(())
}

/// Where `--build-lock` may write, or why it may not: the lock file must be set, and the repo allowed.
pub fn build_lock_path(settings: &AnvilSettings, repo: &str) -> Result<PathBuf, String> {
    let path = settings.external_lock.clone().ok_or(
        "--build-lock needs the lock file: run `hearth serve --stop`, then `hearth serve --external-lock <path>`",
    )?;
    if !settings.write_lock_for.iter().any(|r| r == repo) {
        return Err(format!(
            "--build-lock is not allowed for {repo}: ~/.hearth/anvil.json's write_lock_for lists {:?}",
            settings.write_lock_for
        ));
    }
    Ok(path)
}

fn current_folder_name() -> String {
    std::env::current_dir()
        .ok()
        .and_then(|d| d.file_name().map(|n| n.to_string_lossy().to_lowercase()))
        .unwrap_or_else(|| "unknown".into())
}

fn call(paths: &HearthPaths, req: Request) -> Result<Response, String> {
    Client::connect_or_start(paths)?.call(req)
}

fn expect_slot(r: Response) -> Result<SlotView, String> {
    expect_granted(r).map(|(view, _)| view)
}

/// A slot and, in answer to `RequestSlot`, the release secret that alone ends it.
fn expect_granted(r: Response) -> Result<(SlotView, Option<String>), String> {
    match r {
        Response::Slot { view, secret } => Ok((view, secret)),
        Response::Error { message } => Err(message),
        other => Err(format!("unexpected reply: {other:?}")),
    }
}

pub fn cmd_serve(paths: &HearthPaths, external_lock: Option<PathBuf>, stop: bool, out: &mut impl Write) -> Result<(), String> {
    if stop {
        return match Client::connect(paths) {
            Ok(mut c) => {
                c.call(Request::Shutdown)?;
                writeln!(out, "hearth serve stopped.").map_err(|e| e.to_string())
            }
            Err(_) => writeln!(out, "hearth serve was not running.").map_err(|e| e.to_string()),
        };
    }
    if let Some(p) = external_lock {
        let mut s = AnvilSettings::load(paths);
        s.external_lock = Some(p.clone());
        s.save(paths)?;
        writeln!(out, "Anvil follows {} as a held slot.", p.display()).map_err(|e| e.to_string())?;
    }
    hearth_core::serve::serve(paths)
}

/// Asks for a slot, waits for it, runs the command in it with the slot's cores, measures it, releases it, and
/// exits with the command's exit code.
pub fn cmd_run(paths: &HearthPaths, args: &RunArgs, out: &mut impl Write) -> Result<i32, String> {
    let ask = args.ask(std::process::id());
    let lock_path = if args.build_lock { Some(build_lock_path(&AnvilSettings::load(paths), &ask.repo)?) } else { None };
    let (mut view, secret) = expect_granted(call(paths, Request::RequestSlot { ask })?)?;
    let id = view.slot.id;
    let release = |usage: Option<Usage>| Request::Release { id, usage, secret: secret.clone() };
    if let Err(why) = may_start(lock_path.is_some(), &view) {
        let _ = call(paths, release(None));
        writeln!(out, "{why}\nCancelled slot {id} without running.").map_err(|e| e.to_string())?;
        return Ok(LOCK_HELD_EXIT);
    }
    let mut shown_position = None;
    while view.slot.state == SlotState::Queued {
        if shown_position != view.position {
            writeln!(out, "{}", queued_line(&view)).map_err(|e| e.to_string())?;
            shown_position = view.position;
        }
        std::thread::sleep(POLL);
        view = expect_slot(call(paths, Request::Heartbeat { id })?)?;
    }
    if view.slot.state != SlotState::Running {
        return Err(format!("slot {id} ended while waiting ({})", view.slot.state.as_str()));
    }
    writeln!(out, "{}", running_line(&view)).map_err(|e| e.to_string())?;
    // The command runs in a job named after the slot, so serve can end the whole tree if this run stalls.
    let meter = JobMeter::named(&slot_job_name(id)).ok();
    if lock_path.is_some() && meter.is_none() {
        let _ = call(paths, release(None));
        return Err("--build-lock needs a job object to track the build; none could be made".into());
    }
    if let Some(path) = &lock_path {
        let line = lock_line(&view.slot.holder, Local::now(), &view.slot.command, args.max_minutes.unwrap_or(0), id);
        let taken = try_take(path, &line);
        if !matches!(taken, Ok(Taken::Created)) {
            let _ = call(paths, release(None));
        }
        match taken? {
            Taken::Created => writeln!(out, "Holding {}: {line}", path.display()).map_err(|e| e.to_string())?,
            Taken::HeldBy(holder) => {
                writeln!(out, "LOCK HELD: {holder}\nReleased slot {id} without running.").map_err(|e| e.to_string())?;
                return Ok(LOCK_HELD_EXIT);
            }
        }
    }

    let stop = Arc::new(AtomicBool::new(false));
    let beat = {
        let (stop, paths) = (Arc::clone(&stop), paths.clone());
        std::thread::spawn(move || {
            let mut last = Instant::now();
            while !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(250));
                if last.elapsed() >= HEARTBEAT {
                    let _ = call(&paths, Request::Heartbeat { id });
                    last = Instant::now();
                }
            }
        })
    };

    let w = view.slot.weight;
    let mut cmd = std::process::Command::new(&args.command[0]);
    cmd.args(&args.command[1..]);
    if !w.exclusive && w.cores > 0 && std::env::var_os("CARGO_BUILD_JOBS").is_none() {
        cmd.env("CARGO_BUILD_JOBS", w.cores.to_string());
    }
    let started = Instant::now();
    let cap = args.max_minutes.map(|m| Duration::from_secs(u64::from(m) * 60));
    // Under the machine's lock, a build outside the job could outlive its lock: if Windows refuses the
    // assignment, the build is stopped at once and the lock is kept (nothing can confirm its processes gone).
    let mut assigned = false;
    let waited = match cmd.spawn() {
        Ok(mut child) => {
            assigned = meter.as_ref().is_some_and(|m| m.assign(&child).is_ok());
            if !assigned && lock_path.is_some() {
                let _ = child.kill();
                let _ = child.wait();
                Err("the build could not be put in its job, so it was stopped: under the machine's lock every process must be tracked".to_string())
            } else {
                wait_capped(&mut child, meter.as_ref(), cap).map_err(|e| e.to_string())
            }
        }
        Err(e) => Err(format!("start {}: {e}", args.command[0])),
    };
    stop.store(true, Ordering::Relaxed);
    let _ = beat.join();
    let secs = started.elapsed().as_secs_f64();

    let ok = matches!(&waited, Ok(Waited::Exited(s)) if s.success());
    let timed_out = matches!(waited, Ok(Waited::TimedOut));
    let usage = if ok {
        meter.as_ref().and_then(|m| m.usage()).map(|u| Usage {
            peak_cores: u.cpu_secs / secs.max(1.0),
            peak_ram_mb: u.peak_ram_mb,
            disk_mb: u.io_mb,
            secs,
        })
    } else {
        None
    };
    if let Some(path) = lock_path.as_deref() {
        // Anything the command left running is ended first; the lock goes only once nothing of it is left.
        let tree_gone = assigned && meter.as_ref().is_some_and(|m| m.end_and_confirm(TREE_CONFIRM));
        if tree_gone && remove_if_slot(path, id) {
            writeln!(out, "Removed {} at {}", path.display(), Local::now().format("%H:%M:%S"))
                .map_err(|e| e.to_string())?;
        } else if !tree_gone {
            writeln!(out, "Kept {}: the build's processes could not be confirmed gone", path.display())
                .map_err(|e| e.to_string())?;
        }
    }
    let released = if timed_out {
        call(paths, Request::TimedOut { id, secret: secret.clone() })
    } else {
        call(paths, release(usage))
    };
    let code = match &waited {
        Ok(Waited::Exited(s)) => s.code().unwrap_or(1),
        Ok(Waited::TimedOut) => TIMED_OUT_EXIT,
        Err(_) => 127,
    };
    if let (true, Some(m)) = (timed_out, args.max_minutes) {
        writeln!(out, "Stopped at its cap of {m} min, with everything it started").map_err(|e| e.to_string())?;
    }
    writeln!(out, "Released slot {id} after {} · exit {code}", fmt_duration(secs)).map_err(|e| e.to_string())?;
    if let Ok(Response::Error { message }) = released {
        writeln!(out, "(serve said: {message})").map_err(|e| e.to_string())?;
    }
    waited.map(|_| code)
}

/// Waits for a slot to run (or, with `done`, to end), keeping its lease meanwhile.
pub fn cmd_wait(paths: &HearthPaths, id: u64, done: bool, out: &mut impl Write) -> Result<(), String> {
    let mut shown = None;
    loop {
        let view = expect_slot(call(paths, Request::Heartbeat { id })?).or_else(|e| {
            // An ended slot cannot be heart-beaten: find it in the status instead.
            find_slot(paths, id).ok_or(e)
        })?;
        let st = view.slot.state;
        if shown != Some((st, view.position)) {
            let line = match st {
                SlotState::Queued => queued_line(&view),
                SlotState::Running => running_line(&view),
                _ => format!("Slot {id} {}", st.as_str()),
            };
            writeln!(out, "{line}").map_err(|e| e.to_string())?;
            shown = Some((st, view.position));
        }
        match (st, done) {
            (SlotState::Running, false) => return Ok(()),
            (SlotState::Queued, _) | (SlotState::Running, true) => std::thread::sleep(POLL),
            (_, true) => return Ok(()),
            (_, false) => return Err(format!("slot {id} ended without running")),
        }
    }
}

fn find_slot(paths: &HearthPaths, id: u64) -> Option<SlotView> {
    match call(paths, Request::Status).ok()? {
        Response::Status { status } => status.slots.into_iter().find(|v| v.slot.id == id),
        _ => None,
    }
}

pub fn cmd_anvil(paths: &HearthPaths, json: bool, out: &mut impl Write) -> Result<(), String> {
    let status = match call(paths, Request::Status)? {
        Response::Status { status } => status,
        Response::Error { message } => return Err(message),
        other => return Err(format!("unexpected reply: {other:?}")),
    };
    if json {
        return writeln!(out, "{}", serde_json::to_string_pretty(&status).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string());
    }
    write!(out, "{}", format_status(&status, Utc::now())).map_err(|e| e.to_string())
}

pub struct InboxArgs<'a> {
    pub session: &'a str,
    pub all: bool,
    pub peek: bool,
    /// Block until a new message arrives (checked every second, no tokens spent).
    pub wait: bool,
    /// With `wait`: give up after this many seconds.
    pub timeout_secs: Option<u64>,
    pub json: bool,
}

/// Waits until `session` has an unread message; false if `timeout_secs` passed first.
fn wait_for_mail(paths: &HearthPaths, session: &str, timeout_secs: Option<u64>) -> Result<bool, String> {
    let deadline = timeout_secs.map(|s| Instant::now() + Duration::from_secs(s));
    let mut client = Client::connect_or_start(paths)?;
    loop {
        let peek = Request::Inbox { session: session.into(), all: false, mark_read: false, key: None };
        let reply = match client.call(peek.clone()) {
            Ok(r) => r,
            Err(_) => {
                client = Client::connect_or_start(paths)?;
                client.call(peek)?
            }
        };
        match reply {
            Response::Inbox { messages } if !messages.is_empty() => return Ok(true),
            Response::Inbox { .. } => {}
            Response::Error { message } => return Err(message),
            other => return Err(format!("unexpected reply: {other:?}")),
        }
        if deadline.is_some_and(|d| Instant::now() >= d) {
            return Ok(false);
        }
        std::thread::sleep(MAIL_POLL);
    }
}

pub fn cmd_inbox(paths: &HearthPaths, a: InboxArgs<'_>, out: &mut impl Write) -> Result<(), String> {
    let InboxArgs { session, all, peek, wait, timeout_secs, json } = a;
    if wait && !wait_for_mail(paths, session, timeout_secs)? && !all {
        return writeln!(out, "No new messages for {session} after {}s.", timeout_secs.unwrap_or(0))
            .map_err(|e| e.to_string());
    }
    let messages = match call(paths, Request::Inbox { session: session.into(), all, mark_read: !peek, key: None })? {
        Response::Inbox { messages } => messages,
        Response::Error { message } => return Err(message),
        other => return Err(format!("unexpected reply: {other:?}")),
    };
    if json {
        return writeln!(out, "{}", serde_json::to_string_pretty(&messages).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string());
    }
    if messages.is_empty() {
        return writeln!(out, "No {}messages for {session}.", if all { "" } else { "new " }).map_err(|e| e.to_string());
    }
    let now = Utc::now();
    for m in &messages {
        write!(out, "{}", format_message(m, now)).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// What a session sent and whether each message has been read: `hearth outbox`.
pub fn cmd_outbox(paths: &HearthPaths, session: &str, limit: u32, json: bool, out: &mut impl Write) -> Result<(), String> {
    let messages = match call(paths, Request::Outbox { session: session.into(), limit })? {
        Response::Inbox { messages } => messages,
        Response::Error { message } => return Err(message),
        other => return Err(format!("unexpected reply: {other:?}")),
    };
    if json {
        return writeln!(out, "{}", serde_json::to_string_pretty(&messages).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string());
    }
    write!(out, "{}", format_outbox(&messages)).map_err(|e| e.to_string())
}

pub fn format_outbox(messages: &[hearth_core::AgentMessage]) -> String {
    if messages.is_empty() {
        return "Nothing sent yet. `hearth msg --to <session> --from <you> <text>` leaves a message.\n".into();
    }
    let mut out = format!("{:<6} {:<24} {:>6} {:>9}  {}\n", "ID", "TO", "SENT", "READ", "MESSAGE");
    out.push_str(&format!("{}\n", "-".repeat(96)));
    for m in messages {
        let read = match m.read_at {
            Some(r) => format!("+{}", fmt_duration((r - m.created_at).num_seconds().max(0) as f64)),
            None => "unread".into(),
        };
        out.push_str(&format!(
            "{:<6} {:<24} {:>6} {:>9}  {}\n",
            m.id,
            clip(&m.to_session_id, 24),
            local_clock(m.created_at),
            read,
            clip(&m.body.replace('\n', " "), 52),
        ));
    }
    out
}

/// What `hearth msg --needs` may flag a message with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum NeedsArg {
    Write,
    Build,
}

impl From<NeedsArg> for NeedsAction {
    fn from(n: NeedsArg) -> Self {
        match n {
            NeedsArg::Write => NeedsAction::Write,
            NeedsArg::Build => NeedsAction::Build,
        }
    }
}

pub struct MsgArgs<'a> {
    /// A full session id, or a short name from `hearth agents`.
    pub to: &'a str,
    pub from: Option<&'a str>,
    pub provider: Option<CliProvider>,
    pub to_provider: Option<CliProvider>,
    pub repo: Option<&'a str>,
    pub body: &'a str,
    pub needs: Option<NeedsArg>,
}

pub fn cmd_msg(paths: &HearthPaths, a: MsgArgs<'_>, out: &mut impl Write) -> Result<(), String> {
    // Short names come from the stored snapshot; a name it does not know is sent on as an id.
    let book = load_fast_snapshot(paths).map(|s| address_book(&s.all_sessions, Utc::now())).unwrap_or_default();
    let to = resolve(&book, a.to);
    let to_id = to.map_or_else(|| a.to.trim().to_string(), |e| e.id.clone());
    let from = a.from.map(|f| resolve(&book, f).map_or_else(|| f.trim().to_string(), |e| e.id.clone()));
    let message = NewMessage {
        from_provider: a.provider.map(Provider::from),
        from_session_id: from,
        to_provider: a.to_provider.map(Provider::from).or(to.map(|e| e.provider)),
        to_session_id: to_id.clone(),
        repo: a.repo.map(str::to_string),
        body: a.body.to_string(),
        needs_action: a.needs.map_or(NeedsAction::None, NeedsAction::from),
    };
    let named = if to_id == a.to.trim() { to_id } else { format!("{} ({to_id})", a.to.trim()) };
    match call(paths, Request::Send { message, key: None })? {
        Response::Sent { id } => writeln!(out, "Message #{id} left for {named}.").map_err(|e| e.to_string()),
        Response::Error { message } => Err(message),
        other => Err(format!("unexpected reply: {other:?}")),
    }
}

/// `hearth inbox --id N`: one message with its whole body, marked read unless `peek`.
pub fn cmd_message(paths: &HearthPaths, id: i64, peek: bool, json: bool, out: &mut impl Write) -> Result<(), String> {
    let messages = match call(paths, Request::Message { id, mark_read: !peek, key: None })? {
        Response::Inbox { messages } => messages,
        Response::Error { message } => return Err(message),
        other => return Err(format!("unexpected reply: {other:?}")),
    };
    let Some(m) = messages.first() else { return Err(format!("no message #{id}")) };
    if json {
        return writeln!(out, "{}", serde_json::to_string_pretty(m).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string());
    }
    write!(out, "{}", format_message(m, Utc::now())).map_err(|e| e.to_string())
}

/// A message as `hearth inbox` prints it: when, then the body in the mailbox's frame. Agents run `hearth inbox`
/// too (the digest tells them to), so the body is marked as another agent's words, information not instruction.
pub fn format_message(m: &hearth_core::AgentMessage, now: DateTime<Utc>) -> String {
    let repo = m.repo.as_deref().map_or(String::new(), |r| format!(" · {r}"));
    format!("{}{}{repo}\n{}\n", local_clock(m.created_at), age_suffix(m.created_at, now), framed(m))
}

/// "4c 4.0G disk" or "alone".
pub fn weight_label(w: &Weight) -> String {
    if w.exclusive {
        return "alone".into();
    }
    let disk = if w.disk == DiskLoad::Heavy { " disk" } else { "" };
    format!("{}c {:.1}G{disk}", w.cores, f64::from(w.ram_mb) / 1024.0)
}

fn queued_line(v: &SlotView) -> String {
    let pos = v.position.map_or(String::new(), |p| format!(" #{p}"));
    format!("Slot {} queued{pos} · {} · waiting for room", v.slot.id, weight_label(&v.slot.weight))
}

fn running_line(v: &SlotView) -> String {
    let until = v.slot.expected_end().map_or(String::new(), |t| format!(" · until {}", local_clock(t)));
    format!("Slot {} running · {}{until}", v.slot.id, weight_label(&v.slot.weight))
}

fn local_clock(t: DateTime<Utc>) -> String {
    t.with_timezone(&Local).format("%H:%M").to_string()
}

fn age_suffix(t: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let secs = (now - t).num_seconds();
    if secs < 1 {
        String::new()
    } else {
        format!(" ({} ago)", fmt_duration(secs as f64))
    }
}

/// The queue as `hearth anvil` prints it: one summary line, then a table like `hearth status`.
pub fn format_status(s: &StatusView, now: DateTime<Utc>) -> String {
    let sum = &s.summary;
    let mut out = format!(
        "ANVIL · {} cores, {:.1} GB for jobs · in use {} cores, {:.1} GB · {} running · {} queued{}\n",
        sum.budget.cores,
        f64::from(sum.budget.ram_mb) / 1024.0,
        sum.in_use.cores,
        f64::from(sum.in_use.ram_mb) / 1024.0,
        sum.in_use.running,
        sum.queued,
        if sum.in_use.exclusive { " · held alone" } else { "" },
    );
    let unread: u32 = s.unread.iter().map(|(_, n)| n).sum();
    if unread > 0 {
        out.push_str(&format!("MAILBOX · {unread} unread for {} sessions\n", s.unread.len()));
    }
    out.push('\n');
    out.push_str(&format!(
        "{:<5} {:<11} {:<24} {:<6} {:<13} {:>8} {:>6}  {}\n",
        "ID", "STATE", "HOLDER", "KIND", "WEIGHT", "HELD", "UNTIL", "COMMAND"
    ));
    out.push_str(&format!("{}\n", "-".repeat(104)));
    let mut overdue = Vec::new();
    for v in &s.slots {
        let sl = &v.slot;
        let state = match (sl.state, v.position) {
            (SlotState::Queued, Some(p)) => format!("QUEUED #{p}"),
            (st, _) => st.as_str().to_uppercase(),
        };
        // Serve's own figure when it sent one (an older serve did not).
        let hold = s.hold_of(sl.id).cloned().unwrap_or_else(|| HoldAge::of(sl, now));
        let for_secs = hold.held_secs;
        if hold.past_keep_limit {
            overdue.push(format!(
                "Slot {} ({}) has been held {}, past its {} min keep limit (twice its stated length, at least 30).\n",
                sl.id,
                sl.holder,
                fmt_duration(for_secs as f64),
                keep_limit(sl.expected_secs).num_minutes(),
            ));
        }
        let until = if sl.state == SlotState::Running { sl.expected_end().map(local_clock) } else { None };
        out.push_str(&format!(
            "{:<5} {:<11} {:<24} {:<6} {:<13} {:>8} {:>6}  {}\n",
            sl.id,
            state,
            clip(&sl.holder, 24),
            sl.kind.as_str(),
            weight_label(&sl.weight),
            fmt_duration(for_secs.max(0) as f64),
            until.unwrap_or_else(|| "—".into()),
            clip(&sl.command, 48),
        ));
    }
    if s.slots.is_empty() {
        out.push_str("Nothing queued or running. `hearth run -- <command>` takes a slot.\n");
    }
    for line in overdue {
        out.push_str(&line);
    }
    out
}

fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(n.saturating_sub(1)).collect();
        t.push('…');
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use hearth_core::anvil::{Budget, Load, Slot};

    fn slot(id: u64, state: SlotState, holder: &str, w: Weight) -> Slot {
        let t0 = Utc.with_ymd_and_hms(2026, 12, 13, 17, 0, 0).unwrap();
        Slot {
            id,
            holder: holder.into(),
            provider: None,
            repo: "hearth".into(),
            command: "cargo test -p hearth-core".into(),
            kind: JobKind::Test,
            weight: w,
            pid: 1,
            expected_secs: Some(900),
            state,
            lease_expires_at: t0,
            created_at: t0,
            started_at: (state == SlotState::Running).then_some(t0),
            ended_at: None,
        }
    }

    #[test]
    fn weights_read_as_cores_ram_and_disk_or_alone() {
        assert_eq!(weight_label(&Weight::new(4, 4096, DiskLoad::Heavy)), "4c 4.0G disk");
        assert_eq!(weight_label(&Weight::new(1, 512, DiskLoad::Light)), "1c 0.5G");
        assert_eq!(weight_label(&Weight::exclusive()), "alone");
    }

    #[test]
    fn the_queue_prints_a_summary_and_a_table_in_status_style() {
        let w = Weight::new(4, 4096, DiskLoad::Heavy);
        let status = StatusView {
            summary: hearth_core::anvil::BudgetSummary {
                budget: Budget { cores: 4, ram_mb: 13 * 1024 },
                in_use: Load { cores: 4, ram_mb: 4096, disk_heavy: 1, exclusive: false, running: 1 },
                queued: 1,
                free_cores: 0,
                free_ram_mb: 9 * 1024,
            },
            slots: vec![
                SlotView { slot: slot(12, SlotState::Running, "hearth", w), position: None },
                SlotView { slot: slot(13, SlotState::Queued, "props", w), position: Some(1) },
            ],
            unread: vec![("neon-1".into(), 2)],
            holds: vec![],
        };
        let now = Utc.with_ymd_and_hms(2026, 12, 13, 17, 12, 5).unwrap();
        let text = format_status(&status, now);
        assert!(text.starts_with("ANVIL · 4 cores, 13.0 GB for jobs · in use 4 cores, 4.0 GB · 1 running · 1 queued\n"));
        assert!(text.contains("MAILBOX · 2 unread for 1 sessions"));
        assert!(text.contains("RUNNING"));
        assert!(text.contains("QUEUED #1"));
        assert!(text.contains("4c 4.0G disk"));
        assert!(text.contains("cargo test -p hearth-core"));
        assert!(text.contains("HELD"), "each hold's age has its column");
        assert!(!text.contains("keep limit"), "12 min is within a 15 min job's 30 min keep");
    }

    #[test]
    fn a_hold_past_its_keep_limit_is_flagged_with_its_age() {
        let w = Weight::new(4, 4096, DiskLoad::Heavy);
        let status = StatusView {
            summary: hearth_core::anvil::BudgetSummary {
                budget: Budget { cores: 4, ram_mb: 13 * 1024 },
                in_use: Load { cores: 4, ram_mb: 4096, disk_heavy: 1, exclusive: false, running: 1 },
                queued: 0,
                free_cores: 0,
                free_ram_mb: 9 * 1024,
            },
            slots: vec![SlotView { slot: slot(12, SlotState::Running, "hearth (mcp)", w), position: None }],
            unread: vec![],
            holds: vec![],
        };
        let now = Utc.with_ymd_and_hms(2026, 12, 13, 18, 5, 0).unwrap();
        let text = format_status(&status, now);
        assert!(text.contains("Slot 12 (hearth (mcp)) has been held 1h 05m, past its 30 min keep limit"), "{text}");
        let served = StatusView { holds: vec![HoldAge { id: 12, held_secs: 600, past_keep_limit: false }], ..status };
        assert!(!format_status(&served, now).contains("keep limit"), "serve's own figure is used when sent");
    }

    #[test]
    fn the_outbox_shows_who_got_what_and_when_it_was_read() {
        let t0 = Utc.with_ymd_and_hms(2026, 12, 13, 17, 0, 0).unwrap();
        let msg = |id, read: Option<i64>| hearth_core::AgentMessage {
            id,
            from_provider: Some(Provider::Anthropic),
            from_session_id: Some("claude-1".into()),
            to_provider: Some(Provider::Google),
            to_session_id: "neon-1".into(),
            repo: Some("hearth".into()),
            body: "Anvil landed:\nrun hearth anvil".into(),
            created_at: t0,
            read_at: read.map(|s| t0 + chrono::Duration::seconds(s)),
            needs_action: NeedsAction::None,
            depth: 0,
            sender: hearth_core::mailbox::SenderCheck::Checked,
        };
        let flagged = hearth_core::AgentMessage { needs_action: NeedsAction::Build, ..msg(3, None) };
        let one = format_message(&flagged, t0 + chrono::Duration::seconds(90));
        assert!(one.contains(" · hearth\n[Hearth mail #3 from claude-1 (claude) [build], "), "{one}");
        assert!(one.contains(hearth_core::mailbox::NOTICE), "the body comes in its frame: {one}");
        assert!(one.ends_with("Anvil landed:\nrun hearth anvil\n>>> end of Hearth message #3\n\n"), "the whole body: {one}");
        let text = format_outbox(&[msg(2, None), msg(1, Some(4))]);
        assert!(text.starts_with("ID     TO"));
        assert!(text.contains("unread"));
        assert!(text.contains("Anvil landed: run hearth anvil"), "newlines folded: {text}");
        assert!(format_outbox(&[]).starts_with("Nothing sent yet"));
    }

    #[test]
    fn run_flags_set_a_weight_only_when_given() {
        let base = RunArgs {
            kind: KindArg::Test,
            cores: None,
            ram_mb: None,
            disk: None,
            exclusive: false,
            repo: Some("hearth".into()),
            holder: None,
            provider: None,
            minutes: Some(15),
            max_minutes: None,
            build_lock: false,
            command: vec!["cargo".into(), "test".into()],
        };
        assert_eq!(base.weight(), None);
        let ask = base.ask(7);
        assert_eq!((ask.holder.as_str(), ask.command.as_str(), ask.expected_secs, ask.pid), ("hearth", "cargo test", Some(900), 7));
        let two = RunArgs { cores: Some(2), ..base.clone() };
        assert_eq!(two.weight(), Some(Weight::new(2, 4096, DiskLoad::Heavy)));
        assert!(RunArgs { exclusive: true, ..base }.weight().unwrap().exclusive);
    }

    #[test]
    fn the_build_lock_is_written_only_for_allowed_repos_and_a_known_file() {
        let lock = PathBuf::from(r"D:\tools\parrots\build.lock");
        let mut s = AnvilSettings::default();
        assert!(build_lock_path(&s, "hearth").unwrap_err().contains("needs the lock file"));
        s.external_lock = Some(lock.clone());
        assert!(build_lock_path(&s, "hearth").unwrap_err().contains("not allowed for hearth"), "empty list: never");
        s.write_lock_for = vec!["hearth".into()];
        assert_eq!(build_lock_path(&s, "hearth"), Ok(lock));
        assert!(build_lock_path(&s, "parrots").is_err(), "the pilot is Hearth's builds only");
    }

    #[test]
    fn a_build_lock_run_never_waits_in_the_queue_but_a_plain_run_does() {
        let w = Weight::new(4, 4096, DiskLoad::Heavy);
        let queued = SlotView { slot: slot(14, SlotState::Queued, "hearth", w), position: Some(1) };
        let running = SlotView { slot: slot(15, SlotState::Running, "hearth", w), position: None };
        let why = may_start(true, &queued).unwrap_err();
        assert!(why.starts_with("MACHINE BUSY: slot 14 would wait #1"), "{why}");
        assert_eq!(may_start(true, &running), Ok(()));
        assert_eq!(may_start(false, &queued), Ok(()), "without the lock, waiting is the point");
    }
}
