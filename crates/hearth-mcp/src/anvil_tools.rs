//! The Anvil and mailbox tools: hearth_request_slot, hearth_release_slot, hearth_send_message, hearth_read_inbox.
//! They talk to `hearth serve` (started hidden when needed). Slots asked for here are held by this MCP server's own
//! process, which lives as long as the agent's session, and a background thread keeps their leases.

use crate::server::{opt_provider, opt_str, req_str, tool_result};
use hearth_core::anvil::{DiskLoad, JobKind, SlotState, Weight};
use hearth_core::serve::{Client, Request, Response, SlotAsk, SlotView};
use hearth_core::{HearthPaths, NewMessage};
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// Slots this process holds, whose leases the keeper thread renews.
static HELD: Mutex<BTreeSet<u64>> = Mutex::new(BTreeSet::new());
static KEEPER: OnceLock<()> = OnceLock::new();
const HEARTBEAT: Duration = Duration::from_secs(20);
/// Longest `hearth_read_inbox` waits, so MCP clients do not time the call out.
const MAX_WAIT_SECS: u32 = 50;

pub fn tool_defs() -> Vec<Value> {
    vec![
        json!({
            "name": "hearth_request_slot",
            "description": "Ask Anvil for a slot on this PC before a heavy job (cargo build or test, a bench, a scan). Returns at once with the slot id and whether it runs now or waits; then run `hearth wait <id>` in a shell to wait at no token cost, do the job, and call hearth_release_slot. Lighter jobs share the machine by weight; benches run alone.",
            "inputSchema": {
                "type": "object",
                "required": ["repo", "command"],
                "properties": {
                    "repo": { "type": "string" },
                    "command": { "type": "string", "description": "The command you will run, e.g. 'cargo test -p hearth-core'." },
                    "kind": { "type": "string", "enum": ["build", "test", "bench", "scan", "other"], "description": "Default 'build'. 'bench' runs alone." },
                    "holder": { "type": "string", "description": "Who holds the slot, as shown in the queue." },
                    "provider": { "type": "string", "enum": ["google", "anthropic"] },
                    "minutes": { "type": "integer", "description": "Expected length, shown as 'until'." },
                    "cores": { "type": "integer" },
                    "ram_mb": { "type": "integer" },
                    "disk": { "type": "string", "enum": ["light", "heavy"] }
                }
            }
        }),
        json!({
            "name": "hearth_release_slot",
            "description": "Release an Anvil slot when the job is done, so the next one starts.",
            "inputSchema": {
                "type": "object",
                "required": ["id"],
                "properties": { "id": { "type": "integer" } }
            }
        }),
        json!({
            "name": "hearth_send_message",
            "description": "Leave a message in another live session's Hearth mailbox. Use this instead of resuming that session's transcript, which would fork it.",
            "inputSchema": {
                "type": "object",
                "required": ["to_session_id", "body"],
                "properties": {
                    "to_session_id": { "type": "string", "description": "The receiving session's full id." },
                    "body": { "type": "string" },
                    "from_session_id": { "type": "string", "description": "Your own session id, so the receiver can answer." },
                    "provider": { "type": "string", "enum": ["google", "anthropic"], "description": "Your provider." },
                    "to_provider": { "type": "string", "enum": ["google", "anthropic"] },
                    "repo": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "hearth_read_inbox",
            "description": "Read your session's Hearth mailbox: new messages, oldest first, marked read unless peek is true.",
            "inputSchema": {
                "type": "object",
                "required": ["session_id"],
                "properties": {
                    "session_id": { "type": "string", "description": "Your own session id." },
                    "all": { "type": "boolean", "description": "Include messages already read." },
                    "peek": { "type": "boolean", "description": "Leave new messages unread." },
                    "wait_secs": { "type": "integer", "description": "Wait up to this many seconds (at most 50) for a new message before answering." }
                }
            }
        }),
    ]
}

/// Runs one of the four tools; `None` if `name` is not one of them.
pub fn call(paths: &HearthPaths, name: &str, args: &Map<String, Value>) -> Option<Value> {
    let result = match name {
        "hearth_request_slot" => request_slot(paths, args),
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

fn serve_call(paths: &HearthPaths, req: Request) -> Result<Response, String> {
    Client::connect_or_start(paths)?.call(req)
}

fn opt_u32(args: &Map<String, Value>, key: &str) -> Result<Option<u32>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .map(Some)
            .ok_or_else(|| format!("Argument '{key}' must be a non-negative integer.")),
    }
}

fn opt_bool(args: &Map<String, Value>, key: &str) -> Result<bool, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(format!("Argument '{key}' must be true or false.")),
    }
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
    let ask = SlotAsk {
        holder,
        provider,
        repo: repo.to_string(),
        command: command.to_string(),
        kind,
        weight,
        pid: std::process::id(),
        expected_secs: opt_u32(args, "minutes")?.map(|m| m * 60),
    };
    match serve_call(paths, Request::RequestSlot { ask })? {
        Response::Slot { view } => {
            keep_lease(paths, view.slot.id);
            Ok(slot_text(&view))
        }
        Response::Error { message } => Err(message),
        other => Err(format!("Unexpected reply from hearth serve: {other:?}")),
    }
}

fn release_slot(paths: &HearthPaths, args: &Map<String, Value>) -> Result<String, String> {
    let id = opt_u32(args, "id")?.ok_or("Missing required integer argument 'id'.")? as u64;
    if let Ok(mut held) = HELD.lock() {
        held.remove(&id);
    }
    match serve_call(paths, Request::Release { id, usage: None })? {
        Response::Released { id, state } => Ok(format!("Slot {id} released ({}).", state.as_str())),
        Response::Error { message } => Err(message),
        other => Err(format!("Unexpected reply from hearth serve: {other:?}")),
    }
}

fn send_message(paths: &HearthPaths, args: &Map<String, Value>) -> Result<String, String> {
    let to = req_str(args, "to_session_id")?;
    let message = NewMessage {
        from_provider: opt_provider(args, "provider")?,
        from_session_id: opt_str(args, "from_session_id")?.map(str::to_string),
        to_provider: opt_provider(args, "to_provider")?,
        to_session_id: to.to_string(),
        repo: opt_str(args, "repo")?.map(str::to_string),
        body: req_str(args, "body")?.to_string(),
    };
    match serve_call(paths, Request::Send { message })? {
        Response::Sent { id } => Ok(format!("Message #{id} left for {to}.")),
        Response::Error { message } => Err(message),
        other => Err(format!("Unexpected reply from hearth serve: {other:?}")),
    }
}

fn read_inbox(paths: &HearthPaths, args: &Map<String, Value>) -> Result<String, String> {
    let session = req_str(args, "session_id")?;
    let (all, peek) = (opt_bool(args, "all")?, opt_bool(args, "peek")?);
    let wait = opt_u32(args, "wait_secs")?.unwrap_or(0).min(MAX_WAIT_SECS);
    if wait > 0 {
        let deadline = std::time::Instant::now() + Duration::from_secs(u64::from(wait));
        let mut client = Client::connect_or_start(paths)?;
        loop {
            let peek_req = Request::Inbox { session: session.to_string(), all: false, mark_read: false };
            match client.call(peek_req)? {
                Response::Inbox { messages } if !messages.is_empty() => break,
                Response::Error { message } => return Err(message),
                _ if std::time::Instant::now() >= deadline => break,
                _ => std::thread::sleep(Duration::from_secs(1)),
            }
        }
    }
    match serve_call(paths, Request::Inbox { session: session.to_string(), all, mark_read: !peek })? {
        Response::Inbox { messages } if messages.is_empty() => {
            Ok(format!("No {}messages for {session}.", if all { "" } else { "new " }))
        }
        Response::Inbox { messages } => Ok(messages
            .iter()
            .map(|m| {
                let from = m.from_session_id.as_deref().unwrap_or("someone");
                format!("#{} from {from} at {}:\n{}", m.id, m.created_at.format("%Y-%m-%d %H:%M UTC"), m.body)
            })
            .collect::<Vec<_>>()
            .join("\n\n")),
        Response::Error { message } => Err(message),
        other => Err(format!("Unexpected reply from hearth serve: {other:?}")),
    }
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
    format!("Slot {} {state} | {weight} | release with hearth_release_slot {{\"id\": {}}}", s.id, s.id)
}

/// Renews the leases of this process's slots every 20 s until they are released.
fn keep_lease(paths: &HearthPaths, id: u64) {
    if let Ok(mut held) = HELD.lock() {
        held.insert(id);
    }
    KEEPER.get_or_init(|| {
        let paths = paths.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(HEARTBEAT);
            let ids: Vec<u64> = HELD.lock().map(|h| h.iter().copied().collect()).unwrap_or_default();
            for id in ids {
                let ended = !matches!(serve_call(&paths, Request::Heartbeat { id }), Ok(Response::Slot { .. }));
                if ended {
                    if let Ok(mut held) = HELD.lock() {
                        held.remove(&id);
                    }
                }
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn temp_paths(dir: &TempDir) -> HearthPaths {
        HearthPaths {
            agy_brain_dir: dir.path().join("agy"),
            claude_projects_dir: dir.path().join("claude"),
            hearth_state_dir: dir.path().join("state"),
            code_roots: vec![],
        }
    }

    fn args(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap()
    }

    fn text(v: &Value) -> (String, bool) {
        (v["content"][0]["text"].as_str().unwrap_or_default().to_string(), v["isError"].as_bool().unwrap_or(false))
    }

    #[test]
    fn bad_arguments_are_refused_before_serve_is_asked() {
        let dir = TempDir::new().unwrap();
        let p = temp_paths(&dir);
        let (t, err) = text(&call(&p, "hearth_request_slot", &args(json!({"repo": "hearth"}))).unwrap());
        assert!(err && t.contains("command"));
        let (t, err) = text(&call(&p, "hearth_request_slot", &args(json!({"repo": "h", "command": "c", "kind": "render"}))).unwrap());
        assert!(err && t.contains("Invalid kind"));
        let (t, err) = text(&call(&p, "hearth_release_slot", &args(json!({}))).unwrap());
        assert!(err && t.contains("'id'"));
        assert!(call(&p, "hearth_status", &args(json!({}))).is_none(), "not one of these tools");
    }

    #[test]
    fn slots_and_messages_round_trip_through_a_real_serve() {
        let dir = TempDir::new().unwrap();
        let p = temp_paths(&dir);
        let serve_paths = p.clone();
        std::thread::spawn(move || hearth_core::serve::serve(&serve_paths));
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while Client::connect(&p).is_err() {
            assert!(std::time::Instant::now() < deadline, "serve did not start");
            std::thread::sleep(Duration::from_millis(50));
        }

        let (t, err) = text(&call(&p, "hearth_request_slot", &args(json!({
            "repo": "hearth", "command": "cargo test -p hearth-core", "kind": "test", "provider": "anthropic"
        }))).unwrap());
        assert!(!err, "{t}");
        assert!(t.starts_with("Slot ") && t.contains("RUNNING now"), "{t}");
        let id: u64 = t.split_whitespace().nth(1).unwrap().parse().unwrap();

        let (t, err) = text(&call(&p, "hearth_request_slot", &args(json!({
            "repo": "hearth", "command": "cargo build", "kind": "build"
        }))).unwrap());
        assert!(!err && t.contains("QUEUED #1") && t.contains("hearth wait"), "{t}");

        let (t, err) = text(&call(&p, "hearth_release_slot", &args(json!({"id": id}))).unwrap());
        assert!(!err && t.contains("released (done)"), "{t}");

        let (t, err) = text(&call(&p, "hearth_send_message", &args(json!({
            "to_session_id": "neon-1", "from_session_id": "claude-1", "body": "Anvil tools are live"
        }))).unwrap());
        assert!(!err && t.contains("left for neon-1"), "{t}");
        let (t, _) = text(&call(&p, "hearth_read_inbox", &args(json!({"session_id": "neon-1"}))).unwrap());
        assert!(t.contains("from claude-1") && t.contains("Anvil tools are live"), "{t}");
        let started = std::time::Instant::now();
        let (t, _) = text(&call(&p, "hearth_read_inbox", &args(json!({"session_id": "neon-1", "wait_secs": 1}))).unwrap());
        assert_eq!(t, "No new messages for neon-1.");
        assert!(started.elapsed() >= Duration::from_secs(1), "waited for mail");
    }
}
