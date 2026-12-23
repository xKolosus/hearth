//! `hearth wait`: for a time, for a slot, or for a message, whichever is first. An agent that would `sleep` waits here
//! instead, and hears what is sent to it meanwhile.

use super::format::{format_message, queued_line, running_line};
use super::{expect_messages, session_asking, Serve, LOCK_HELD_EXIT};
use chrono::Utc;
use clap::{Args, ValueEnum};
use hearth_core::anvil::SlotState;
use hearth_core::mailbox::DeliveryRoute;
use hearth_core::serve::{wait_for, KeptClient, Request, Response, SlotEvent, SlotView, SlotWait, WaitEnd, WaitPlan, WAIT_PAUSE};
use hearth_core::{fmt_duration, HearthPaths};
use std::io::Write;
use std::time::{Duration, Instant};

/// The longest time `hearth wait` takes.
const LONGEST: Duration = Duration::from_secs(24 * 3600);

/// What `hearth wait` is given first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitFor {
    /// `7m`, `90s`, `1h`.
    Time(Duration),
    /// `12`: the turn of a slot of your own.
    Slot(u64),
}

pub fn parse_wait_for(text: &str) -> Result<WaitFor, String> {
    let text = text.trim();
    if let Ok(id) = text.parse() {
        return Ok(WaitFor::Slot(id));
    }
    let (number, unit) = text.split_at(text.find(|c: char| !c.is_ascii_digit()).unwrap_or(text.len()));
    let unit_secs = match unit.trim().to_ascii_lowercase().as_str() {
        "s" | "sec" => 1,
        "m" | "min" => 60,
        "h" => 3600,
        _ => 0,
    };
    number
        .parse::<u64>()
        .ok()
        .and_then(|n| n.checked_mul(unit_secs))
        .map(Duration::from_secs)
        .filter(|t| !t.is_zero() && *t <= LONGEST)
        .map(WaitFor::Time)
        .ok_or_else(|| "expected a time such as 7m, 90s or 1h (24h at most), or a slot's number".to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum UntilArg {
    Started,
    Ended,
}

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct WaitArgs {
    /// How long: 7m, 90s, 1h. A bare number is a slot you asked for: waits for its turn and keeps it.
    #[arg(value_name = "TIME|SLOT", value_parser = parse_wait_for, required_unless_present = "slot")]
    pub what: Option<WaitFor>,
    /// Also end when this slot does. It is only watched: its job goes on whatever ends the wait.
    #[arg(long)]
    pub slot: Option<u64>,
    /// With a slot: wait until it started or until it ended (the default with --slot).
    #[arg(long, value_enum)]
    pub until: Option<UntilArg>,
    /// Your session's full id, whose messages end the wait (Claude Code tells its shells, so it is known there).
    #[arg(long)]
    pub session: Option<String>,
    /// With a bare slot number: until it ends.
    #[arg(long, conflicts_with = "until")]
    pub done: bool,
}

impl WaitArgs {
    /// The time and the slot to wait for, or why the arguments do not go together.
    fn wanted(&self) -> Result<(Option<Duration>, Option<SlotWait>), String> {
        let (limit, slot) = match (self.what, self.slot) {
            (Some(WaitFor::Slot(_)), Some(_)) => {
                return Err("name one slot: `hearth wait 12`, or a time with --slot 12".to_string())
            }
            (Some(WaitFor::Slot(id)), None) => {
                let ended = self.done || self.until == Some(UntilArg::Ended);
                let until = if ended { SlotEvent::Ended } else { SlotEvent::Started };
                (None, Some(SlotWait { id, until, keep_lease: true }))
            }
            (time, slot) => {
                let started = self.until == Some(UntilArg::Started);
                let until = if started { SlotEvent::Started } else { SlotEvent::Ended };
                let limit = time.and_then(|t| if let WaitFor::Time(t) = t { Some(t) } else { None });
                (limit, slot.map(|id| SlotWait { id, until, keep_lease: false }))
            }
        };
        if slot.is_none() && (self.until.is_some() || self.done) {
            return Err("--until and --done go with a slot".to_string());
        }
        Ok((limit, slot))
    }
}

/// Runs `hearth wait` against the running serve; returns the exit code.
pub fn cmd_wait(paths: &HearthPaths, args: &WaitArgs, out: &mut impl Write) -> Result<i32, String> {
    let told = session_asking(None, std::env::var("CLAUDE_CODE_SESSION_ID").ok());
    wait_with(&mut KeptClient::new(paths), args, told, WAIT_PAUSE, out)
}

impl Serve for KeptClient<'_> {
    fn call(&mut self, req: Request) -> Result<Response, String> {
        KeptClient::call(self, req)
    }
}

/// [`cmd_wait`] over any serve. `told` is the session the shell belongs to, used when the arguments name none.
///
/// Exits 0 whatever ended the wait, but for a slot of the caller's own (`hearth wait 12 && cargo build`): a message
/// that comes before its turn exits 75, so the job after `&&` never starts without its turn.
pub(crate) fn wait_with(
    srv: &mut impl Serve,
    args: &WaitArgs,
    told: Option<String>,
    pause: Duration,
    out: &mut impl Write,
) -> Result<i32, String> {
    let (limit, slot) = args.wanted()?;
    let own = slot.filter(|s| s.keep_lease);
    let named = args.session.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let from_shell = named.is_none();
    let session = named.or(told);
    if session.is_none() {
        say(out, "No session known, so no message can end this wait (--session <your id>).".into())?;
    }

    let started = Instant::now();
    let mut last: Option<SlotView> = None;
    let plan = WaitPlan { limit, slot, session: session.as_deref(), pause };
    let end = wait_for(
        &mut |req| srv.call(req),
        &plan,
        &mut |view| {
            let moved = last.as_ref().is_none_or(|l| (l.slot.state, l.position) != (view.slot.state, view.position));
            last = Some(view.clone());
            if own.is_some() && moved {
                say(out, slot_line(view))?;
            }
            Ok(())
        },
        &|| false,
    )?;

    let secs = started.elapsed().as_secs_f64();
    let still = last.as_ref().map_or(String::new(), |v| format!("; slot {} is still {}", v.slot.id, v.slot.state.as_str()));
    let not_run = |id| Err(format!("slot {id} ended without running"));
    match end {
        WaitEnd::Slot(view) => {
            if own.is_none() {
                say(out, slot_line(&view))?;
            } else if view.slot.state != SlotState::Running && own.is_some_and(|s| s.until == SlotEvent::Started) {
                return not_run(view.slot.id);
            }
        }
        WaitEnd::SlotGone(id) => {
            if own.is_some_and(|s| s.until == SlotEvent::Started) {
                return not_run(id);
            }
            say(out, format!("Slot {id} ended"))?;
        }
        WaitEnd::TimeUp => say(out, format!("Waited {}: the time is up{still}.", fmt_duration(secs)))?,
        WaitEnd::Mail => {
            let me = session.unwrap_or_default();
            let when = if secs < 1.0 { "was already there".into() } else { format!("arrived after {}", fmt_duration(secs)) };
            say(out, format!("A message {when}{still}."))?;
            if from_shell {
                // A subagent's shell carries its lead's id, so the mail it is shown may not be its own.
                say(out, format!("It is for session {me}: if you are its subagent, pass it on."))?;
            }
            let mail = Request::Inbox { session: me, all: false, mark_read: true, key: None, route: Some(DeliveryRoute::Cli) };
            let messages = expect_messages(srv.call(mail)?)?;
            if messages.is_empty() {
                say(out, "It was shown to the session meanwhile.".into())?;
            }
            let now = Utc::now();
            for m in &messages {
                write!(out, "{}", format_message(m, now)).map_err(|e| e.to_string())?;
            }
            if let Some(mine) = own {
                say(out, format!("Slot {} keeps its place; run `hearth wait {}` again to go on waiting.", mine.id, mine.id))?;
                return Ok(LOCK_HELD_EXIT);
            }
        }
        WaitEnd::Stopped => {}
    }
    Ok(0)
}

fn say(out: &mut impl Write, line: String) -> Result<(), String> {
    writeln!(out, "{line}").map_err(|e| e.to_string())
}

fn slot_line(view: &SlotView) -> String {
    match view.slot.state {
        SlotState::Queued => queued_line(view),
        SlotState::Running => running_line(view),
        state => match &view.slot.failed {
            Some(reason) => format!("Slot {} failed: {reason}", view.slot.id),
            None => format!("Slot {} {}", view.slot.id, state.as_str()),
        },
    }
}
