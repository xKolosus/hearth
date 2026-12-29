//! `hearth serve`, `run`, `wait`, `anvil`, `inbox` and `msg`: the CLI side of Anvil's queue and the agent mailbox.
//! Every write goes through `hearth serve`; waiting is a local loop over loopback, so it costs no tokens.

mod focus;
mod format;
mod mailbox;
mod wait;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod wait_tests;

pub use focus::{cmd_anvil_action, AnvilCmd};
pub use mailbox::{
    cmd_delegate, cmd_inbox, cmd_message, cmd_msg, cmd_outbox, InboxArgs, MsgArgs, NeedsArg,
};
pub use wait::{cmd_wait, WaitArgs};

use chrono::{Local, Utc};
use clap::{Args, ValueEnum};
use format::{focus_line, format_status, queued_line, queued_news, running_line};
use hearth_core::anvil::{DiskLoad, JobKind, SlotState, Usage, Weight};
use hearth_core::os::{wait_capped, JobMeter, Waited, TIMED_OUT_EXIT};
use hearth_core::serve::{
    lock_line, other_lock_held, remove_if_slot, slot_job_name, try_take, AnvilSettings, Client,
    Request, Response, SlotAsk, SlotView, Taken,
};
use hearth_core::{fmt_duration, AgentMessage, HearthPaths, Provider};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::cli::CliProvider;

/// Whether this process is attached to a console (a terminal run), so a child can share it.
#[cfg(windows)]
fn has_console() -> bool {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetConsoleWindow() -> *mut std::ffi::c_void;
    }
    // SAFETY: GetConsoleWindow takes no arguments and only reads the process's console handle.
    !unsafe { GetConsoleWindow() }.is_null()
}

/// Off Windows a child never opens a window of its own, so it always shares the parent's terminal.
#[cfg(not(windows))]
fn has_console() -> bool {
    true
}

/// How often a waiting or running client renews its lease (the lease lasts 90 s).
const HEARTBEAT: Duration = Duration::from_secs(20);
/// How often `run` looks again while queued.
const POLL: Duration = Duration::from_secs(2);
/// `hearth run` left without its turn: `--no-wait` found the machine or the lock busy, `--wait-minutes` ran out, or
/// serve is too old to put a `--build-lock` run back in line. Also `hearth wait <slot>` ended by a message before its turn.
const LOCK_HELD_EXIT: i32 = 75;
/// How often a queued run says it still waits when nothing changed. An agent pays for each line.
const PROGRESS_EVERY: Duration = Duration::from_secs(5 * 60);
/// How long a queued run keeps trying a serve that does not answer (restarting, say) before it gives up.
const RETRY_FOR: Duration = Duration::from_secs(10);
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
    /// What the job is for, in a few words: the queue shows it instead of the command. For example
    /// "Tests for the search page".
    #[arg(long)]
    pub name: Option<String>,
    #[arg(short, long, value_parser = crate::cli::cli_provider)]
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
    /// Skip the night window; for urgent runs only. Without it, a long exclusive job (more than the configured
    /// minutes, 20 by default) waits for the night window (22:00-08:00 by default) and lets others go first.
    #[arg(long)]
    pub now: bool,
    /// Leave at once (exit 75) when the slot or the build lock is not free, instead of waiting in line.
    #[arg(long)]
    pub no_wait: bool,
    /// Give up after this many minutes in line: the slot is cancelled and `hearth run` exits 75.
    #[arg(long, conflicts_with = "no_wait", value_parser = clap::value_parser!(u32).range(1..))]
    pub wait_minutes: Option<u32>,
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
        let here = std::env::current_dir().ok();
        let repo = self.repo.clone().unwrap_or_else(|| project_name(here.as_deref()));
        SlotAsk {
            // Two worktrees of one project are two holders.
            holder: self.holder.clone().or_else(|| self.repo.clone()).unwrap_or_else(|| folder_name(here.as_deref())),
            provider: self.provider.map(Provider::from),
            repo,
            command: self.command.join(" "),
            kind: self.kind.into(),
            weight: self.weight(),
            pid,
            expected_secs: self.minutes.map(|m| m * 60),
            // Holding the machine's lock, the run keeps its place: nothing lighter passes it.
            strict: self.build_lock,
            priority: 0,
            after: None,
            max_minutes: self.max_minutes,
            now: self.now,
            client_token: None,
            session: session_asking(self.provider.map(Provider::from), std::env::var("CLAUDE_CODE_SESSION_ID").ok()),
            name: self.name.clone(),
            folder: here
                .and_then(|d| hearth_core::repo::main_folder(&d))
                .map(|d| d.to_string_lossy().to_string()),
        }
    }
}

/// The session a job is for: the one Claude Code names to the commands it runs. Not for another provider's job, whose
/// agent may only have been started from a Claude session and still carry its id.
pub fn session_asking(provider: Option<Provider>, claude: Option<String>) -> Option<String> {
    claude.filter(|id| !id.trim().is_empty() && provider.is_none_or(|p| p == Provider::Anthropic))
}

/// Whether a just-requested slot may go on. With `--no-wait` it must run at once.
pub fn may_start(no_wait: bool, view: &SlotView) -> Result<(), String> {
    if no_wait && view.slot.state == SlotState::Queued {
        let pos = view.position.map_or(String::new(), |p| format!(" #{p}"));
        return Err(format!(
            "MACHINE BUSY: slot {} would wait{pos}; --no-wait never waits in the queue",
            view.slot.id
        ));
    }
    Ok(())
}

/// What `run` says to serve: the running one over loopback, or a scripted one in tests.
pub(crate) trait Serve {
    fn call(&mut self, req: Request) -> Result<Response, String>;
}

struct Loopback<'a>(&'a HearthPaths);

impl Serve for Loopback<'_> {
    fn call(&mut self, req: Request) -> Result<Response, String> {
        call(self.0, req)
    }
}

/// How a queued run paces itself; tests shorten it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Pace {
    pub poll: Duration,
    pub progress: Duration,
    pub retry_for: Duration,
    /// How often a granted slot that waits on another heavy-job lock renews its lease.
    pub heartbeat: Duration,
}

const PACE: Pace = Pace { poll: POLL, progress: PROGRESS_EVERY, retry_for: RETRY_FOR, heartbeat: HEARTBEAT };

/// What a run waits under: how long, and with `--build-lock`, which lock and cap.
pub(crate) struct TurnPlan<'a> {
    pub no_wait: bool,
    /// `--wait-minutes`, and when it runs out.
    pub wait: Option<(u32, Instant)>,
    /// The build lock and the cap its line states.
    pub lock: Option<(&'a Path, u32)>,
    /// anvil.json's `other_locks`, rechecked around taking the build lock.
    pub others: &'a [PathBuf],
}

/// How the wait ended: the slot runs (with the lock line written, under `--build-lock`), or `run` exits.
#[derive(Debug)]
pub(crate) enum Turn {
    Go(SlotView, Option<String>),
    Out(i32),
    /// The slot lapsed before its job began: this PC was too busy for this program to say in time that it is still there.
    Lapsed,
}

/// What one try at the build lock found.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum LockTry {
    /// The lock is this slot's.
    Taken,
    /// Someone holds build.lock (their line): serve follows it, so the slot goes back in line.
    Held(String),
    /// Another heavy-job lock serve does not follow is there.
    Other(PathBuf),
}

/// Waits in line for the slot, then, under `--build-lock`, for the lock. build.lock found held puts the slot back in
/// line, keeping its place; another heavy-job lock (which serve does not follow) is waited out holding the granted
/// slot, so nothing else of Anvil's starts beside that job either. Every way out without a turn releases the slot.
pub(crate) fn take_turn(
    srv: &mut impl Serve,
    mut view: SlotView,
    secret: &Option<String>,
    plan: &TurnPlan<'_>,
    pace: Pace,
    out: &mut impl Write,
) -> Result<Turn, String> {
    let id = view.slot.id;
    if let Err(why) = may_start(plan.no_wait, &view) {
        give_back(srv, id, secret);
        writeln!(out, "{why}\nCancelled slot {id} without running.").map_err(|e| e.to_string())?;
        return Ok(Turn::Out(LOCK_HELD_EXIT));
    }
    let asked = Instant::now();
    let mut shown: Option<((Option<usize>, String), Instant)> = None;
    let mut said_busy: Option<String> = None;
    loop {
        while view.slot.state == SlotState::Queued {
            let news = queued_news(&view);
            let changed = shown.as_ref().is_none_or(|(last, _)| *last != news);
            if changed || shown.as_ref().is_some_and(|(_, at)| at.elapsed() >= pace.progress) {
                let still = if changed { String::new() } else { format!(" · {} so far", fmt_duration(asked.elapsed().as_secs_f64())) };
                writeln!(out, "{}{still}", queued_line(&view)).map_err(|e| e.to_string())?;
                if shown.is_none() {
                    writeln!(out, "In the background? `hearth wait 10m --slot {id}` ends when it does, or when a message comes.")
                        .map_err(|e| e.to_string())?;
                }
                shown = Some((news, Instant::now()));
            }
            if let Some(m) = waited_out(plan) {
                give_back(srv, id, secret);
                writeln!(out, "Waited {m} min without a turn: cancelled slot {id}.").map_err(|e| e.to_string())?;
                return Ok(Turn::Out(LOCK_HELD_EXIT));
            }
            std::thread::sleep(pace.poll);
            view = match expect_slot(call_patiently(srv, Request::Heartbeat { id }, pace)?) {
                Err(why) if why == format!("slot {id} is already {}", SlotState::Expired.as_str()) => return Ok(Turn::Lapsed),
                beat => beat?,
            };
        }
        if view.slot.state != SlotState::Running {
            return Err(format!("slot {id} ended while waiting ({})", view.slot.state.as_str()));
        }
        let Some((path, cap)) = plan.lock else { return Ok(Turn::Go(view, None)) };
        let line = lock_line(&view.slot.holder, Local::now(), &view.slot.command, cap, id);
        let found = match take_lock(path, &line, id, plan.others, pace) {
            Ok(found) => found,
            Err(e) => {
                give_back(srv, id, secret);
                return Err(e);
            }
        };
        let busy = match &found {
            LockTry::Taken => return Ok(Turn::Go(view, Some(line))),
            LockTry::Held(holder) => format!("LOCK HELD: {holder}"),
            LockTry::Other(other) => format!("OTHER LOCK: {} is there", other.display()),
        };
        if plan.no_wait {
            give_back(srv, id, secret);
            writeln!(out, "{busy}\nReleased slot {id} without running.").map_err(|e| e.to_string())?;
            return Ok(Turn::Out(LOCK_HELD_EXIT));
        }
        if said_busy.as_deref() != Some(busy.as_str()) {
            let then = match found {
                LockTry::Other(_) => format!("Slot {id} keeps its turn and waits for it to go."),
                _ => format!("Slot {id} goes back in line, keeping its place."),
            };
            writeln!(out, "{busy}\n{then}").map_err(|e| e.to_string())?;
            said_busy = Some(busy);
        }
        if let Some(m) = waited_out(plan) {
            give_back(srv, id, secret);
            writeln!(out, "Waited {m} min without the lock: released slot {id}.").map_err(|e| e.to_string())?;
            return Ok(Turn::Out(LOCK_HELD_EXIT));
        }
        view = match found {
            LockTry::Other(_) => match wait_out_others(srv, id, plan, pace) {
                Ok(Some(v)) => v,
                Ok(None) => {
                    give_back(srv, id, secret);
                    writeln!(out, "Waited too long for the other lock: released slot {id}.")
                        .map_err(|e| e.to_string())?;
                    return Ok(Turn::Out(LOCK_HELD_EXIT));
                }
                Err(e) => {
                    give_back(srv, id, secret);
                    return Err(e);
                }
            },
            _ => match requeue(srv, id, secret, pace) {
                Ok(Some(v)) => v,
                // A serve from before Requeue cannot parse it: out, as `--build-lock` was before it waited.
                Ok(None) => {
                    give_back(srv, id, secret);
                    writeln!(out, "hearth serve is too old to requeue (restart it): released slot {id}.")
                        .map_err(|e| e.to_string())?;
                    return Ok(Turn::Out(LOCK_HELD_EXIT));
                }
                Err(e) => {
                    give_back(srv, id, secret);
                    return Err(e);
                }
            },
        };
        if view.slot.state == SlotState::Running {
            // Granted again at once (the holder left between our look and serve's): look again after a pause.
            std::thread::sleep(pace.poll);
        }
    }
}

/// Asks for a slot and waits for its turn, once more when it lapsed meanwhile. `ready` is told each slot's number first.
pub(crate) fn turn_for<M>(
    srv: &mut impl Serve,
    ask: &SlotAsk,
    plan: &TurnPlan<'_>,
    pace: Pace,
    out: &mut impl Write,
    mut ready: impl FnMut(u64) -> Result<M, String>,
) -> Result<(Turn, Option<String>, M), String> {
    loop {
        // A token of its own each time, or serve would answer with the slot that lapsed.
        let ask = SlotAsk { client_token: hearth_core::os::random_token().ok(), ..ask.clone() };
        let (view, secret) = expect_granted(srv.call(Request::RequestSlot { ask })?)?;
        let id = view.slot.id;
        let made = ready(id).inspect_err(|_| give_back(srv, id, &secret))?;
        match take_turn(srv, view, &secret, plan, pace, out)? {
            Turn::Lapsed if waited_out(plan).is_none() => {
                writeln!(out, "Slot {id} lapsed while this PC was too busy to answer: asking again.").map_err(|e| e.to_string())?;
            }
            turn => return Ok((turn, secret, made)),
        }
    }
}

/// Puts the slot back in line. `None`: serve is too old to know `Requeue`. A retried call whose first reply was lost
/// finds the slot already queued: that is the answer it wanted.
fn requeue(srv: &mut impl Serve, id: u64, secret: &Option<String>, pace: Pace) -> Result<Option<SlotView>, String> {
    let message = match call_patiently(srv, Request::Requeue { id, secret: secret.clone() }, pace)? {
        Response::Slot { view, .. } => return Ok(Some(view)),
        Response::Error { message } if message.starts_with("bad request") => return Ok(None),
        Response::Error { message } => message,
        other => return Err(format!("unexpected reply: {other:?}")),
    };
    match expect_slot(call_patiently(srv, Request::Heartbeat { id }, pace)?) {
        Ok(view) if view.slot.state == SlotState::Queued => Ok(Some(view)),
        _ => Err(message),
    }
}

/// Holds the granted slot while another heavy-job lock is there, renewing its lease, without writing a slot row
/// each poll. `Some` once the lock is gone (the slot as serve last showed it); `None` if `--wait-minutes` ran out.
fn wait_out_others(srv: &mut impl Serve, id: u64, plan: &TurnPlan<'_>, pace: Pace) -> Result<Option<SlotView>, String> {
    let mut beat = Instant::now();
    let mut view = None;
    while other_lock_held(plan.others).is_some() {
        if waited_out(plan).is_some() {
            return Ok(None);
        }
        std::thread::sleep(pace.poll);
        if beat.elapsed() >= pace.heartbeat {
            let v = expect_slot(call_patiently(srv, Request::Heartbeat { id }, pace)?)?;
            if v.slot.state != SlotState::Running {
                return Err(format!("slot {id} ended while waiting ({})", v.slot.state.as_str()));
            }
            view = Some(v);
            beat = Instant::now();
        }
    }
    match view {
        Some(v) => Ok(Some(v)),
        None => expect_slot(call_patiently(srv, Request::Heartbeat { id }, pace)?).map(Some),
    }
}

/// Ends a slot that will not run: a queued one is cancelled, a granted one done.
fn give_back(srv: &mut impl Serve, id: u64, secret: &Option<String>) {
    let _ = srv.call(Request::Release { id, usage: None, secret: secret.clone() });
}

/// `--wait-minutes`, once it has run out.
fn waited_out(plan: &TurnPlan<'_>) -> Option<u32> {
    plan.wait.filter(|(_, until)| Instant::now() >= *until).map(|(m, _)| m)
}

/// How many times a lock taken just as another heavy-job lock appeared is tried to be removed.
const REMOVE_TRIES: u32 = 5;

/// One try at the build lock with the other heavy-job locks checked before and right after. A lock taken just as
/// another appeared is given back; if it cannot be, that is an error (the caller's release makes serve end the
/// slot and clear its line), since serve would otherwise follow this slot's own line and queue the slot behind it.
pub(crate) fn take_lock(path: &Path, line: &str, id: u64, others: &[PathBuf], pace: Pace) -> Result<LockTry, String> {
    if let Some(other) = other_lock_held(others) {
        return Ok(LockTry::Other(other.clone()));
    }
    match try_take(path, line)? {
        // An empty or unreadable lock is not followed by serve, so waiting on it would spin: stop instead.
        Taken::HeldBy(holder) if holder.is_empty() => {
            Err(format!("{} is there but empty or unreadable: check it by hand", path.display()))
        }
        Taken::HeldBy(holder) => Ok(LockTry::Held(holder)),
        Taken::Created => {
            let Some(other) = other_lock_held(others) else { return Ok(LockTry::Taken) };
            for _ in 0..REMOVE_TRIES {
                if remove_if_slot(path, id) || !path.exists() {
                    return Ok(LockTry::Other(other.clone()));
                }
                std::thread::sleep(pace.poll);
            }
            Err(format!(
                "{} appeared as {} was taken, and the lock could not be given back",
                other.display(),
                path.display()
            ))
        }
    }
}

/// A call that keeps trying for `pace.retry_for` while serve does not answer (it may be restarting).
fn call_patiently(srv: &mut impl Serve, req: Request, pace: Pace) -> Result<Response, String> {
    let started = Instant::now();
    loop {
        match srv.call(req.clone()) {
            Ok(r) => return Ok(r),
            Err(e) if started.elapsed() >= pace.retry_for => return Err(e),
            Err(_) => std::thread::sleep(pace.poll.min(pace.retry_for)),
        }
    }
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

fn folder_name(dir: Option<&Path>) -> String {
    dir.and_then(|d| d.file_name()).map_or_else(|| "unknown".into(), |n| n.to_string_lossy().to_lowercase())
}

/// The project `dir` belongs to: its repository's own name also from a worktree, whose folder is called anything.
fn project_name(dir: Option<&Path>) -> String {
    let main = dir.and_then(hearth_core::repo::main_folder);
    folder_name(main.as_deref().or(dir))
}

fn call(paths: &HearthPaths, req: Request) -> Result<Response, String> {
    Client::connect_or_start(paths)?.call(req)
}

/// The messages in serve's answer to a mailbox read.
fn expect_messages(r: Response) -> Result<Vec<AgentMessage>, String> {
    match r {
        Response::Inbox { messages } => Ok(messages),
        Response::Error { message } => Err(message),
        other => Err(format!("unexpected reply: {other:?}")),
    }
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

pub fn cmd_serve(
    paths: &HearthPaths,
    external_lock: Option<PathBuf>,
    stop: bool,
    out: &mut impl Write,
) -> Result<(), String> {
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

/// How many things cargo may do at once. The queue may count the job for fewer cores than it asked for, as that is what
/// it uses on average; it still gets the ones it asked for (or its kind's usual ones), or one slow build would make all
/// the next ones slow.
fn jobs_at_once(asked: u32, slot: u32, most: u32) -> u32 {
    asked.min(most).max(slot)
}

/// Asks for a slot, waits for it, runs the command in it with the slot's cores, measures it, releases it, and
/// exits with the command's exit code.
pub fn cmd_run(paths: &HearthPaths, args: &RunArgs, out: &mut impl Write) -> Result<i32, String> {
    // Before a slot is asked for: a bare `bash` that would start WSL's is refused here, not after the wait.
    let program = hearth_core::os::resolve_run_program(&args.command[0])?;
    if let Some(note) = &program.note {
        writeln!(out, "{note}").map_err(|e| e.to_string())?;
    }
    let ask = args.ask(std::process::id());
    let settings = AnvilSettings::load(paths);
    let lock_path = if args.build_lock {
        Some(build_lock_path(&settings, &ask.repo)?)
    } else {
        None
    };
    let mut srv = Loopback(paths);
    let plan = TurnPlan {
        no_wait: args.no_wait,
        wait: args
            .wait_minutes
            .map(|m| (m, Instant::now() + Duration::from_secs(u64::from(m) * 60))),
        lock: lock_path.as_deref().map(|p| (p, args.max_minutes.unwrap_or(0))),
        others: &settings.other_locks,
    };
    // The command runs in a job named after the slot, so serve can end the whole tree if this run stalls.
    let job_for = |id| match JobMeter::named(&slot_job_name(id)).ok() {
        None if lock_path.is_some() => Err("--build-lock needs a job object to track the build; none could be made".to_string()),
        meter => Ok(meter),
    };
    let (turn, secret, meter) = turn_for(&mut srv, &ask, &plan, PACE, out, job_for)?;
    let (view, line) = match turn {
        Turn::Go(view, line) => (view, line),
        Turn::Out(code) => return Ok(code),
        Turn::Lapsed => return Ok(LOCK_HELD_EXIT),
    };
    let id = view.slot.id;
    let release = |usage: Option<Usage>| Request::Release { id, usage, secret: secret.clone() };
    // The lock may be held now: a closed stdout must not stop the run before the code that frees it.
    let _ = writeln!(out, "{}", running_line(&view));
    if let (Some(path), Some(line)) = (&lock_path, &line) {
        let _ = writeln!(out, "Holding {}: {line}", path.display());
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
    let mut cmd = std::process::Command::new(&program.program);
    cmd.args(&args.command[1..]);
    // Detached runs (tray, desktop, serve) have no console: the build must not open one of its own.
    // A run from a terminal keeps its console so the build's output shows there.
    let hidden = !has_console();
    if hidden {
        hearth_core::hide_console_window(&mut cmd);
    }
    if !w.exclusive && w.cores > 0 && std::env::var_os("CARGO_BUILD_JOBS").is_none() {
        let keep = hearth_core::HearthConfig::load(paths).anvil_keep_cores;
        let most = hearth_core::os::machine_totals().cores.saturating_sub(keep).max(1);
        cmd.env("CARGO_BUILD_JOBS", jobs_at_once(args.cores.unwrap_or(JobKind::from(args.kind).default_weight().cores), w.cores, most).to_string());
    }
    // A job that runs alone keeps normal priority: it is often a measurement.
    if let (false, Some(meter)) = (w.exclusive, &meter) {
        let _ = meter.windows_first();
    }
    let started = Instant::now();
    let cap = args.max_minutes.map(|m| Duration::from_secs(u64::from(m) * 60));
    // Under the machine's lock, a build outside the job could outlive its lock: if Windows refuses the
    // assignment, the build is stopped at once and the lock is kept (nothing can confirm its processes gone).
    let mut assigned = false;
    let started_in = match &meter {
        Some(meter) => meter.start(&mut cmd, hidden),
        None => cmd.spawn().map(|child| (child, false)),
    };
    let waited = match started_in {
        Ok((mut child, inside)) => {
            assigned = inside;
            if !assigned && lock_path.is_some() {
                let _ = child.kill();
                let _ = child.wait();
                Err("the build could not be put in its job, so it was stopped: under the machine's lock every process must be tracked".to_string())
            } else {
                wait_capped(&mut child, meter.as_ref(), cap).map_err(|e| e.to_string())
            }
        }
        Err(e) => Err(format!("could not start {}: {e}", program.program)),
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
            writeln!(
                out,
                "Kept {}: the build's processes could not be confirmed gone",
                path.display()
            )
            .map_err(|e| e.to_string())?;
        }
    }
    let failed = why_failed(&waited);
    let released = match &failed {
        _ if timed_out => call(paths, Request::TimedOut { id, secret: secret.clone() }),
        Some(reason) => {
            let told = call(paths, Request::Failed { id, reason: reason.clone(), secret: secret.clone() });
            // A serve from before `Failed` cannot parse it: the slot is released as it was then.
            match told {
                Ok(Response::Error { message }) if message.starts_with("bad request") => call(paths, release(None)),
                told => told,
            }
        }
        None => call(paths, release(usage)),
    };
    let code = match &waited {
        Ok(Waited::Exited(s)) => s.code().unwrap_or(1),
        Ok(Waited::TimedOut) => TIMED_OUT_EXIT,
        Err(_) => 127,
    };
    if let (true, Some(m)) = (timed_out, args.max_minutes) {
        writeln!(out, "Stopped at its cap of {m} min, with everything it started")
            .map_err(|e| e.to_string())?;
    }
    if let (Some(reason), Err(_)) = (&failed, &waited) {
        writeln!(out, "Failed: {reason}").map_err(|e| e.to_string())?;
    }
    writeln!(out, "Released slot {id} after {} · exit {code}", fmt_duration(secs))
        .map_err(|e| e.to_string())?;
    if let Ok(Response::Error { message }) = released {
        writeln!(out, "(serve said: {message})").map_err(|e| e.to_string())?;
    }
    Ok(code)
}

/// Why a run's command did not succeed: it could not start, or its exit code. `None` when it did, or was stopped at its
/// cap, which is a state of its own.
fn why_failed(waited: &Result<Waited, String>) -> Option<String> {
    match waited {
        Ok(Waited::Exited(s)) if s.success() => None,
        Ok(Waited::Exited(s)) => Some(s.code().map_or_else(|| s.to_string(), |c| format!("exit code {c}"))),
        Ok(Waited::TimedOut) => None,
        Err(e) => Some(e.clone()),
    }
}

pub fn cmd_anvil(paths: &HearthPaths, json: bool, out: &mut impl Write) -> Result<(), String> {
    let status = match call(paths, Request::Status)? {
        Response::Status { status } => status,
        Response::Error { message } => return Err(message),
        other => return Err(format!("unexpected reply: {other:?}")),
    };
    let focus = focus::current(paths);
    if json {
        let mut shown = serde_json::to_value(&status).map_err(|e| e.to_string())?;
        if let Some(f) = &focus {
            shown["focus"] = serde_json::to_value(f).map_err(|e| e.to_string())?;
        }
        return writeln!(out, "{}", serde_json::to_string_pretty(&shown).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string());
    }
    let on_top = focus.as_ref().map(focus_line).unwrap_or_default();
    write!(out, "{on_top}{}", format_status(&status, Utc::now())).map_err(|e| e.to_string())
}
