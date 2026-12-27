//! The Anvil and mailbox tools: hearth_request_slot, hearth_renew_slot, hearth_release_slot, hearth_send_message,
//! hearth_read_inbox. They talk to `hearth serve` (started hidden when needed).
//!
//! Slots asked for here are held by this MCP server's process; a keeper thread renews their leases until each
//! one's keep limit (see `held_slots`), and only slots held here are released or renewed from here, with the
//! release secret serve handed out. Mail goes out under the session this server is bound to (see `identity`), and
//! every body comes back inside the mailbox's frame: another agent's words, information, not instruction.

use crate::held_slots::HeldSlots;
use crate::identity;
use crate::server::{opt_provider, opt_str, req_str, tool_result};
use chrono::{DateTime, Utc};
use hearth_core::anvil::{DiskLoad, JobKind, SlotState, Weight};
use hearth_core::mailbox::{framed, framed_batch, is_person, receiver, receiver_line, DeliveryRoute, RECEIVER_CLOSED};
use hearth_core::serve::{Client, Request, Response, SlotAsk, SlotView};
use hearth_core::{fmt_duration, load_fast_snapshot, HearthPaths, NeedsAction, NewMessage};
use serde_json::{json, Map, Value};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// Slots this process holds, whose leases the keeper thread renews.
static HELD: Mutex<HeldSlots> = Mutex::new(HeldSlots::new());
static KEEPER: OnceLock<()> = OnceLock::new();
const HEARTBEAT: Duration = Duration::from_secs(20);
/// Maximum body characters returned in one inbox read so a backlog never explodes context or loses unread mail.
const MAX_INBOX_CHARS: usize = 12_000;

pub fn tool_defs() -> Vec<Value> {
    vec![
        json!({
            "name": "hearth_request_slot",
            "description": "Only if you cannot use `hearth run` in a shell: ask Anvil for a slot before a heavy job. Returns the slot id and RUNNING/QUEUED; wait with `hearth wait <id>` (or `hearth_wait`), run the job, then call hearth_release_slot. Kept for max(2 x minutes, 30 min) once running.",
            "inputSchema": {
                "type": "object",
                "required": ["repo", "command"],
                "properties": {
                    "repo": { "type": "string" },
                    "command": { "type": "string", "description": "Command you will run, e.g. 'cargo test -p hearth-core'." },
                    "folder": { "type": "string", "description": "Folder the command runs in, if different from yours." },
                    "name": { "type": "string", "description": "Short plain label shown to the person in the queue." },
                    "kind": { "type": "string", "enum": ["build", "test", "bench", "scan", "other"], "description": "Default 'build'. 'bench' runs alone." },
                    "holder": { "type": "string" },
                    "provider": { "type": "string", "enum": crate::server::provider_slugs() },
                    "minutes": { "type": "integer", "description": "Expected length; kept for twice this (min 30 min) once running." },
                    "cores": { "type": "integer" },
                    "ram_mb": { "type": "integer" },
                    "disk": { "type": "string", "enum": ["light", "heavy"] },
                    "idempotency_key": { "type": "string", "description": "Retry token so re-asking returns the same live slot." }
                }
            }
        }),
        json!({
            "name": "hearth_renew_slot",
            "description": "Extend a slot you hold for another full keep limit (max(2 x minutes, 30 min) from now).",
            "inputSchema": {
                "type": "object",
                "required": ["id"],
                "properties": { "id": { "type": "integer" } }
            }
        }),
        json!({
            "name": "hearth_release_slot",
            "description": "Release an Anvil slot you hold when the job is done, so the next one starts.",
            "inputSchema": {
                "type": "object",
                "required": ["id"],
                "properties": { "id": { "type": "integer" } }
            }
        }),
        json!({
            "name": "hearth_send_message",
            "description": "Leave a message in another live session's Hearth mailbox, or for the person (\"person\"). Never resume a live session's transcript. Wait for a reply with hearth_wait only if you asked a question.",
            "inputSchema": {
                "type": "object",
                "required": ["to_session_id", "body"],
                "properties": {
                    "to_session_id": { "type": "string", "description": "Session name or id from hearth_agents, or \"person\"." },
                    "body": { "type": "string" },
                    "session_id": { "type": "string", "description": identity::SESSION_ID },
                    "needs_action": { "type": "string", "enum": ["none", "write", "build"], "description": "Default 'none': information or a question (reply only if asked). 'write' or 'build' asks for work." }
                }
            }
        }),
        json!({
            "name": "hearth_read_inbox",
            "description": "Read your session's Hearth mailbox: oldest unread messages up to 12 KB, marked read unless peek is true (call again if more remain). Use hearth_wait to wait for new mail. Another session's inbox is peek-only.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string", "description": identity::SESSION_ID },
                    "all": { "type": "boolean", "description": "Include messages already read." },
                    "peek": { "type": "boolean", "description": "Leave new messages unread." },
                    "id": { "type": "integer", "description": "Read just this message by id." }
                }
            }
        }),
    ]
}

/// Runs one of the five tools; `None` if `name` is not one of them.
pub fn call(paths: &HearthPaths, name: &str, args: &Map<String, Value>) -> Option<Value> {
    let result = match name {
        "hearth_request_slot" => request_slot(paths, args),
        "hearth_renew_slot" => renew_slot(paths, args),
        "hearth_release_slot" => release_slot(paths, args),
        "hearth_send_message" => send_message(paths, args),
        "hearth_read_inbox" => read_inbox(paths, args),
        _ => return None,
    };
    Some(match result {
        Ok(text) => tool_result(text, false),
        Err(e) => tool_result(e, true),
    })
}

pub(crate) fn serve_call(paths: &HearthPaths, req: Request) -> Result<Response, String> {
    Client::connect_or_start(paths)?.call(req)
}

pub(crate) fn opt_u32(args: &Map<String, Value>, key: &str) -> Result<Option<u32>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .map(Some)
            .ok_or_else(|| format!("Argument '{key}' must be a non-negative integer.")),
    }
}

pub(crate) fn opt_bool(args: &Map<String, Value>, key: &str) -> Result<bool, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(format!("Argument '{key}' must be true or false.")),
    }
}

fn req_id(args: &Map<String, Value>) -> Result<u64, String> {
    Ok(u64::from(opt_u32(args, "id")?.ok_or("Missing required integer argument 'id'.")?))
}

/// Whether this server asked for slot `id` and still holds it.
pub(crate) fn holds_slot(id: u64) -> bool {
    HELD.lock().is_ok_and(|h| h.holds(id))
}

/// Said with mail that was shown, and so is read. A subagent uses its lead's server, and nothing says which of them asks.
pub(crate) fn passed_on(session: &str) -> String {
    format!("(To session {session}, shown once. Its subagent? Then give it to your lead, word for word.)")
}

fn not_held(id: u64) -> String {
    format!(
        "Slot {id} is not held by this session (another agent's, already released, or it lapsed after its keep \
         limit): only its holder releases or renews it."
    )
}

fn request_slot(paths: &HearthPaths, args: &Map<String, Value>) -> Result<String, String> {
    let repo = req_str(args, "repo")?;
    let command = req_str(args, "command")?;
    let kind = match opt_str(args, "kind")? {
        None => JobKind::Build,
        Some(k) => JobKind::parse(&k.to_ascii_lowercase())
            .ok_or_else(|| format!("Invalid kind '{k}': expected build, test, bench, scan or other."))?,
    };
    let disk = match opt_str(args, "disk")? {
        None => None,
        Some(d) => Some(
            DiskLoad::parse(&d.to_ascii_lowercase()).ok_or_else(|| format!("Invalid disk '{d}': expected light or heavy."))?,
        ),
    };
    let (cores, ram_mb) = (opt_u32(args, "cores")?, opt_u32(args, "ram_mb")?);
    let weight = (cores.is_some() || ram_mb.is_some() || disk.is_some()).then(|| {
        let base = kind.default_weight();
        Weight {
            cores: cores.unwrap_or(base.cores),
            ram_mb: ram_mb.unwrap_or(base.ram_mb),
            disk: disk.unwrap_or(base.disk),
            exclusive: false,
        }
    });
    let provider = opt_provider(args, "provider")?;
    let holder = opt_str(args, "holder")?.map(str::to_string).unwrap_or_else(|| {
        provider.map_or_else(|| format!("{repo} (mcp)"), |p| format!("{repo} ({})", p.cli_name()))
    });
    let expected_secs = opt_u32(args, "minutes")?.map(|m| m.saturating_mul(60));
    let client_token = match opt_str(args, "idempotency_key")? {
        Some(tok) => Some(tok.to_string()),
        None => opt_str(args, "client_token")?.map(str::to_string),
    };
    let ask = SlotAsk {
        holder,
        provider,
        repo: repo.to_string(),
        command: command.to_string(),
        kind,
        weight,
        pid: std::process::id(),
        expected_secs,
        strict: false,
        priority: 0,
        after: None,
        max_minutes: None,
        now: false,
        client_token,
        session: identity::current(),
        name: opt_str(args, "name")?.map(str::to_string),
        folder: job_folder(opt_str(args, "folder")?),
    };
    match serve_call(paths, Request::RequestSlot { ask })? {
        Response::Slot { view, secret } => {
            let queued = view.slot.state == SlotState::Queued;
            let keep_until = {
                let mut held = HELD.lock().map_err(|_| "the held-slot list is unusable".to_string())?;
                held.take_with_state(view.slot.id, secret.unwrap_or_default(), expected_secs, queued, Utc::now())
                    .keep_until
            };
            start_keeper(paths);
            if queued {
                Ok(format!("{} | renewed while queued", slot_text(&view)))
            } else {
                Ok(format!("{} | kept until {}", slot_text(&view), clock(keep_until)))
            }
        }
        Response::Error { message } => Err(message),
        other => Err(format!("Unexpected reply from hearth serve: {other:?}")),
    }
}

/// The main folder of the repository the job runs in: from the folder the agent named, else from this server's own,
/// which is where its agent works.
fn job_folder(named: Option<&str>) -> Option<String> {
    let dir = named.map(std::path::PathBuf::from).or_else(|| std::env::current_dir().ok())?;
    hearth_core::repo::main_folder(&dir).map(|d| d.to_string_lossy().to_string())
}

fn renew_slot(paths: &HearthPaths, args: &Map<String, Value>) -> Result<String, String> {
    let id = req_id(args)?;
    let (keep_until, taken_at) = {
        let mut held = HELD.lock().map_err(|_| "the held-slot list is unusable".to_string())?;
        let hold = held.renew(id, Utc::now()).ok_or_else(|| not_held(id))?;
        (hold.keep_until, hold.taken_at)
    };
    let held_for = fmt_duration((Utc::now() - taken_at).num_seconds().max(0) as f64);
    match serve_call(paths, Request::Heartbeat { id })? {
        Response::Slot { view, .. } => {
            Ok(format!("{} | held {held_for}, kept until {}", slot_text(&view), clock(keep_until)))
        }
        Response::Error { message } => {
            if let Ok(mut held) = HELD.lock() {
                held.forget(id);
            }
            Err(message)
        }
        other => Err(format!("Unexpected reply from hearth serve: {other:?}")),
    }
}

fn release_slot(paths: &HearthPaths, args: &Map<String, Value>) -> Result<String, String> {
    let id = req_id(args)?;
    let secret = HELD.lock().ok().and_then(|h| h.secret(id));
    let Some(secret) = secret else {
        if let Some(state) = HELD.lock().ok().and_then(|h| h.was_released(id)) {
            return Ok(format!("Slot {id} already released ({}).", state.as_str()));
        }
        return Err(not_held(id));
    };
    match serve_call(paths, Request::Release { id, usage: None, secret: Some(secret) })? {
        Response::Released { id, state } => {
            if let Ok(mut held) = HELD.lock() {
                let _ = held.release(id);
                held.record_released(id, state);
            }
            Ok(format!("Slot {id} released ({}).", state.as_str()))
        }
        Response::Error { message } => Err(message),
        other => Err(format!("Unexpected reply from hearth serve: {other:?}")),
    }
}

fn send_message(paths: &HearthPaths, args: &Map<String, Value>) -> Result<String, String> {
    let to = req_str(args, "to_session_id")?;
    let body = req_str(args, "body")?;
    let needs_action = match opt_str(args, "needs_action")? {
        None => NeedsAction::None,
        Some(n) => NeedsAction::from_db_text(n)
            .ok_or_else(|| format!("Invalid needs_action '{n}': expected none, write or build."))?,
    };
    // `from_session_id` is what this was called at first: conversations that began with that still send it.
    let stated = opt_str(args, "session_id")?.or(opt_str(args, "from_session_id")?);
    let me = identity::bind(paths, stated)?;
    if let Some(other) = stated.filter(|s| *s != me) {
        return Err(format!("This Hearth server speaks for session {me}; it cannot send as {other}."));
    }
    // Which assistants these are, and the project, Hearth knows from the sessions. What an older call says still counts.
    let known = load_fast_snapshot(paths).map(|s| s.all_sessions).unwrap_or_default();
    let (to_id, to_provider) = receiver(&known, to, Utc::now())?;
    if !is_person(to) {
        if let Some(sub) = known.iter().find(|s| s.id == to_id && s.is_subagent) {
            let lead = sub.parent_session_id.as_deref().map_or(String::new(), |l| format!(": {l}"));
            return Err(format!("Refused: {to} is a subagent and gets no mail. Write to its lead{lead}."));
        }
    }
    let mine = known.iter().find(|s| s.id == me);
    let provider = opt_provider(args, "provider")?.or(mine.map(|s| s.provider));
    let to_provider = opt_provider(args, "to_provider")?.or(to_provider);
    let repo = opt_str(args, "repo")?.map(str::to_string).or(mine.map(|s| s.repo.clone()));
    let message = NewMessage {
        from_provider: provider,
        from_session_id: Some(me),
        to_provider,
        to_session_id: to_id.clone(),
        repo,
        body: body.to_string(),
        needs_action,
    };
    match identity::call_with_key(paths, provider, |key| Request::Send { message: message.clone(), key: Some(key) })? {
        Response::Sent { id } => {
            let named = if is_person(to) { "the person" } else { to };
            let status = receiver_line(paths, &known, &to_id, to_provider);
            let tail = if status == RECEIVER_CLOSED || status.contains("knows no such session") {
                " Do not wait for a reply."
            } else {
                ""
            };
            Ok(format!("Message #{id} left for {named}. {status}{tail}"))
        }
        Response::Error { message } => {
            if message.to_ascii_lowercase().contains("unread") || message.to_ascii_lowercase().contains("full") {
                Err(format!("{message} Do not retry now."))
            } else {
                Err(message)
            }
        }
        other => Err(format!("Unexpected reply from hearth serve: {other:?}")),
    }
}

/// Fetches oldest messages for `session` bounded to [`MAX_INBOX_CHARS`], printing the agent trust notice
/// once per batch and marking ONLY the returned unread messages read (when `!peek && !foreign`).
/// Returns `Ok(None)` when no messages exist.
pub(crate) fn fetch_inbox_bounded(
    paths: &HearthPaths,
    session: &str,
    all: bool,
    peek: bool,
    foreign: bool,
) -> Result<Option<String>, String> {
    let reply = identity::call_with_key(paths, None, |key| Request::Inbox {
        session: session.to_string(),
        all,
        mark_read: false,
        key: Some(key),
        route: Some(DeliveryRoute::Mcp),
    })?;
    let messages = match reply {
        Response::Inbox { messages } => messages,
        Response::Error { message } => return Err(message),
        other => return Err(format!("Unexpected reply from hearth serve: {other:?}")),
    };
    if messages.is_empty() {
        return Ok(None);
    }
    let mut chosen = Vec::new();
    let mut used = 0usize;
    for m in &messages {
        let cost = m.body.chars().count() + 120;
        if !chosen.is_empty() && used + cost > MAX_INBOX_CHARS {
            break;
        }
        used += cost;
        chosen.push(m.clone());
    }
    let remaining = messages.len().saturating_sub(chosen.len());
    if !peek && !foreign {
        for m in chosen.iter().filter(|m| m.read_at.is_none()) {
            let _ = identity::call_with_key(paths, None, |key| Request::Message {
                id: m.id,
                mark_read: true,
                key: Some(key),
                route: Some(DeliveryRoute::Mcp),
            })?;
        }
    }
    let mut out = framed_batch(&chosen);
    if remaining > 0 {
        let kind = if all { "more message(s)" } else { "more unread message(s)" };
        out.push_str(&format!("\n... and {remaining} {kind}: call hearth_read_inbox again."));
    }
    if !peek && !foreign {
        out.push('\n');
        out.push_str(&passed_on(session));
    }
    Ok(Some(out))
}

fn read_inbox(paths: &HearthPaths, args: &Map<String, Value>) -> Result<String, String> {
    let (all, peek) = (opt_bool(args, "all")?, opt_bool(args, "peek")?);
    let id = opt_id(args)?;
    if opt_u32(args, "wait_secs")?.unwrap_or(0) > 0 {
        return Err("Use hearth_wait instead of wait_secs so other tools stay responsive.".into());
    }
    let stated = opt_str(args, "session_id")?;
    let me = identity::bind(paths, stated)?;
    let session = stated.unwrap_or(&me);
    // Serve leaves someone else's mail unread whatever is asked; say so rather than let it look delivered.
    let foreign = session != me;
    let foreign_note = if foreign {
        format!("\n\n(Peeked: {session} is not this server's session ({me}), so its mail stays unread.)")
    } else {
        String::new()
    };
    if let Some(id) = id {
        let note = if foreign {
            foreign_note
        } else if peek {
            String::new()
        } else {
            format!("\n{}", passed_on(&me))
        };
        let reply = identity::call_with_key(paths, None, |key| Request::Message {
            id,
            mark_read: !peek,
            key: Some(key),
            route: Some(DeliveryRoute::Mcp),
        })?;
        return match reply {
            Response::Inbox { messages } => messages
                .first()
                .map(|m| format!("{}{note}", framed(m)))
                .ok_or_else(|| format!("No message #{id}.")),
            Response::Error { message } => Err(message),
            other => Err(format!("Unexpected reply from hearth serve: {other:?}")),
        };
    }
    match fetch_inbox_bounded(paths, session, all, peek, foreign)? {
        None => Ok(match all {
            true => format!("No messages for {session}."),
            false => format!("No new messages for {session}. Those read before, also through hearth_wait, come with all: true."),
        }),
        Some(text) => Ok(format!("{text}{foreign_note}")),
    }
}

/// The optional message id (`hearth_read_inbox`'s "id").
fn opt_id(args: &Map<String, Value>) -> Result<Option<i64>, String> {
    match args.get("id") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_i64().filter(|n| *n > 0).map(Some).ok_or_else(|| "Argument 'id' must be a message id.".to_string()),
    }
}

fn clock(t: DateTime<Utc>) -> String {
    t.format("%H:%M UTC").to_string()
}

fn slot_text(v: &SlotView) -> String {
    let s = &v.slot;
    let w = &s.weight;
    let weight = if w.exclusive {
        "the whole machine".to_string()
    } else {
        format!("{} cores, {:.1} GB{}", w.cores, f64::from(w.ram_mb) / 1024.0, if w.disk == DiskLoad::Heavy { ", disk-heavy" } else { "" })
    };
    let state = match (s.state, v.position) {
        (SlotState::Running, _) => "RUNNING now: start the job".to_string(),
        (SlotState::Queued, Some(p)) => format!("QUEUED #{p}: run `hearth wait {}` in a shell, then start the job", s.id),
        (st, _) => st.as_str().to_uppercase(),
    };
    // What it needs, who goes before it, or the project the person put first.
    let why = v.waits_for.as_ref().map_or(String::new(), |w| format!(" | {w}"));
    format!("Slot {} {state} | {weight}{why} | release with hearth_release_slot {{\"id\": {}}}", s.id, s.id)
}

/// Starts the thread that renews the leases of this process's slots every 20 s, each until its keep limit.
fn start_keeper(paths: &HearthPaths) {
    KEEPER.get_or_init(|| {
        let paths = paths.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(HEARTBEAT);
            let ids = HELD.lock().map(|mut h| h.to_renew(Utc::now())).unwrap_or_default();
            for id in ids {
                match serve_call(&paths, Request::Heartbeat { id }) {
                    Ok(Response::Slot { view, .. }) => {
                        if view.slot.state == SlotState::Running {
                            if let Ok(mut held) = HELD.lock() {
                                held.mark_running(id, Utc::now());
                            }
                        }
                    }
                    _ => {
                        if let Ok(mut held) = HELD.lock() {
                            held.forget(id);
                        }
                    }
                }
            }
        });
    });
}
