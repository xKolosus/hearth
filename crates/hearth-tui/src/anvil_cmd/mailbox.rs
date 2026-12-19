//! Agent mailbox CLI commands: `hearth inbox`, `hearth outbox`, `hearth msg`, and single-message fetch.

use super::call;
use super::format::{format_message, format_outbox};
use crate::cli::CliProvider;
use chrono::Utc;
use clap::ValueEnum;
use hearth_core::mailbox::{address_book, is_session_id, resolve, unknown_name};
use hearth_core::serve::{Client, Request, Response};
use hearth_core::{load_fast_snapshot, HearthPaths, NeedsAction, NewMessage, Provider};
use std::io::Write;
use std::time::{Duration, Instant};

/// How often `inbox --wait` looks for mail: a message is seen within a second of being sent.
const MAIL_POLL: Duration = Duration::from_secs(1);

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
fn wait_for_mail(
    paths: &HearthPaths,
    session: &str,
    timeout_secs: Option<u64>,
) -> Result<bool, String> {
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
        return writeln!(
            out,
            "No new messages for {session} after {}s.",
            timeout_secs.unwrap_or(0)
        )
        .map_err(|e| e.to_string());
    }
    let messages = match call(
        paths,
        Request::Inbox { session: session.into(), all, mark_read: !peek, key: None },
    )? {
        Response::Inbox { messages } => messages,
        Response::Error { message } => return Err(message),
        other => return Err(format!("unexpected reply: {other:?}")),
    };
    if json {
        return writeln!(
            out,
            "{}",
            serde_json::to_string_pretty(&messages).map_err(|e| e.to_string())?
        )
        .map_err(|e| e.to_string());
    }
    if messages.is_empty() {
        return writeln!(out, "No {}messages for {session}.", if all { "" } else { "new " })
            .map_err(|e| e.to_string());
    }
    let now = Utc::now();
    for m in &messages {
        write!(out, "{}", format_message(m, now)).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// What a session sent and whether each message has been read: `hearth outbox`.
pub fn cmd_outbox(
    paths: &HearthPaths,
    session: &str,
    limit: u32,
    json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    let messages = match call(paths, Request::Outbox { session: session.into(), limit })? {
        Response::Inbox { messages } => messages,
        Response::Error { message } => return Err(message),
        other => return Err(format!("unexpected reply: {other:?}")),
    };
    if json {
        return writeln!(
            out,
            "{}",
            serde_json::to_string_pretty(&messages).map_err(|e| e.to_string())?
        )
        .map_err(|e| e.to_string());
    }
    write!(out, "{}", format_outbox(&messages)).map_err(|e| e.to_string())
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
    // Short names come from the stored snapshot. Anything else must be an id: a known session's, or one shaped
    // like a session id. A stale name stored as the recipient would never reach anyone, so it is refused.
    let snapshot = load_fast_snapshot(paths);
    let book = snapshot.as_ref().map(|s| address_book(&s.all_sessions, Utc::now())).unwrap_or_default();
    let to = resolve(&book, a.to);
    let to_id = match to {
        Some(e) => e.id.clone(),
        None => {
            let t = a.to.trim();
            let known = snapshot.as_ref().is_some_and(|s| s.all_sessions.iter().any(|r| r.id == t));
            if !(known || is_session_id(t)) {
                return Err(unknown_name(&book, t));
            }
            t.to_string()
        }
    };
    let from = a
        .from
        .map(|f| resolve(&book, f).map_or_else(|| f.trim().to_string(), |e| e.id.clone()));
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
        Response::Sent { id } => {
            writeln!(out, "Message #{id} left for {named}.").map_err(|e| e.to_string())
        }
        Response::Error { message } => Err(message),
        other => Err(format!("unexpected reply: {other:?}")),
    }
}

/// `hearth inbox --id N`: one message with its whole body, marked read unless `peek`.
pub fn cmd_message(
    paths: &HearthPaths,
    id: i64,
    peek: bool,
    json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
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
