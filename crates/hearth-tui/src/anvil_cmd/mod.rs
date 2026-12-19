//! `hearth serve`, `run`, `wait`, `anvil`, `inbox` and `msg`: the CLI side of Anvil's queue and the agent mailbox.
//! Every write goes through `hearth serve`; waiting is a local loop over loopback, so it costs no tokens.

mod format;
mod mailbox;
#[cfg(test)]
mod tests;

pub use mailbox::{
    cmd_inbox, cmd_message, cmd_msg, cmd_outbox, InboxArgs, MsgArgs, NeedsArg,
};

use chrono::{Local, Utc};
use clap::{Args, ValueEnum};
use format::{format_status, queued_line, running_line};
use hearth_core::anvil::{DiskLoad, JobKind, SlotState, Usage, Weight};
use hearth_core::os::{wait_capped, JobMeter, Waited, TIMED_OUT_EXIT};
use hearth_core::serve::{
    lock_line, remove_if_slot, slot_job_name, try_take, AnvilSettings, Client, Request, Response,
    SlotAsk, SlotView, Taken,
};
use hearth_core::{fmt_duration, HearthPaths, Provider};
use std::io::Write;
use std::path::PathBuf;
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
/// How often `run` and `wait` look again while queued.
const POLL: Duration = Duration::from_secs(2);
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
        return Err(format!(
            "MACHINE BUSY: slot {} would wait{pos}; --build-lock never waits in the queue",
            view.slot.id
        ));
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

/// Asks for a slot, waits for it, runs the command in it with the slot's cores, measures it, releases it, and
/// exits with the command's exit code.
pub fn cmd_run(paths: &HearthPaths, args: &RunArgs, out: &mut impl Write) -> Result<i32, String> {
    let ask = args.ask(std::process::id());
    let lock_path = if args.build_lock {
        Some(build_lock_path(&AnvilSettings::load(paths), &ask.repo)?)
    } else {
        None
    };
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
        let line = lock_line(
            &view.slot.holder,
            Local::now(),
            &view.slot.command,
            args.max_minutes.unwrap_or(0),
            id,
        );
        let taken = try_take(path, &line);
        if !matches!(taken, Ok(Taken::Created)) {
            let _ = call(paths, release(None));
        }
        match taken? {
            Taken::Created => {
                writeln!(out, "Holding {}: {line}", path.display()).map_err(|e| e.to_string())?
            }
            Taken::HeldBy(holder) => {
                writeln!(out, "LOCK HELD: {holder}\nReleased slot {id} without running.")
                    .map_err(|e| e.to_string())?;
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
    // Detached runs (tray, desktop, serve) have no console: the build must not open one of its own.
    // A run from a terminal keeps its console so the build's output shows there.
    if !has_console() {
        hearth_core::hide_console_window(&mut cmd);
    }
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
            writeln!(
                out,
                "Kept {}: the build's processes could not be confirmed gone",
                path.display()
            )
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
        writeln!(out, "Stopped at its cap of {m} min, with everything it started")
            .map_err(|e| e.to_string())?;
    }
    writeln!(out, "Released slot {id} after {} · exit {code}", fmt_duration(secs))
        .map_err(|e| e.to_string())?;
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
        return writeln!(
            out,
            "{}",
            serde_json::to_string_pretty(&status).map_err(|e| e.to_string())?
        )
        .map_err(|e| e.to_string());
    }
    write!(out, "{}", format_status(&status, Utc::now())).map_err(|e| e.to_string())
}
