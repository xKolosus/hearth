//! The read views: hearth_anvil, hearth_quota, hearth_agents. Each calls the same hearth-core function (or serve
//! request) the `hearth` command calls and returns compact text. Read only: nothing here starts a job, sends mail or changes a file, and none of
//! them starts `hearth serve` (a peek must not boot a daemon nobody supervises): with serve down they say so.
//!
//! Privacy: the same as `hearth_status`. Names and titles of sessions, repos and projects are shown to local agents,
//! private projects included (they are this user's own agents on this machine). No tool here reads a key or credential file.

use crate::server::tool_result;
use chrono::{DateTime, Utc};
use hearth_core::anvil::{keep_limit, DiskLoad, Focus, SlotState, Weight};
use hearth_core::mailbox::{address_book, AgentEntry, SystemSessionProbe};
use hearth_core::route::LiveSources;
use hearth_core::serve::{Client, HoldAge, Request, Response, StatusView};
use hearth_core::session_guard;
use hearth_core::{
    build_snapshot, fmt_duration, format_until, load_fast_snapshot, truncate_clean, HearthConfig,
    HearthPaths, Ledger, LiveStatus, Provider, WorkspaceSnapshot,
};
use std::collections::HashSet;
use serde_json::{json, Map, Value};
use std::fmt::Write as _;

const DEFAULT_LIMIT: usize = 20;
const DEFAULT_AGENTS_LIMIT: usize = 10;
const DEFAULT_CLOSED_AGENTS: usize = 3;
const DEFAULT_FINISHED_SLOTS: usize = 3;
const MAX_LIMIT: usize = 200;


pub fn tool_defs() -> Vec<Value> {
    vec![
        json!({
            "name": "hearth_anvil",
            "description": "Anvil queue status: running and queued jobs, budget in use, wait reasons, and any focus project. Same view as `hearth anvil`.",
            "inputSchema": { "type": "object", "properties": {
                "limit": { "type": "integer", "description": "Max slots listed (default: all live + 3 finished; max 200)." }
            } }
        }),
        json!({
            "name": "hearth_quota",
            "description": "Cached provider quota (Google groups, Claude plan source/limits, agy box note) and cache age. Use to see where work can still run. Optional by_repo adds token breakdown.",
            "inputSchema": { "type": "object", "properties": {
                "by_repo": { "type": "boolean", "description": "Also list tokens, sessions and active time per repo (default false)." },
                "limit": { "type": "integer", "description": "Max repos in that breakdown (default 20, at most 200)." }
            } }
        }),
        json!({
            "name": "hearth_agents",
            "description": "Live sessions (active in the last day) with short names for hearth_send_message, provider, state, id and last activity.",
            "inputSchema": { "type": "object", "properties": {
                "limit": { "type": "integer", "description": "Max sessions (default 10, at most 200); live processes first." }
            } }
        }),
    ]
}

/// Runs one of these tools; `None` if `name` is not one of them.
pub fn call(paths: &HearthPaths, name: &str, args: &Map<String, Value>) -> Option<Value> {
    let result = match name {
        "hearth_anvil" => anvil(paths, args),
        "hearth_quota" => quota(paths, args),
        "hearth_agents" => agents(paths, args),
        _ => return None,
    };
    Some(match result {
        Ok(text) => tool_result(text, false),
        Err(e) => tool_result(e, true),
    })
}

fn opt_limit(args: &Map<String, Value>) -> Result<Option<usize>, String> {
    match args.get("limit") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => match n.as_u64() {
            Some(v) if v >= 1 => Ok(Some((v as usize).min(MAX_LIMIT))),
            _ => Err("Argument 'limit' must be a positive integer.".to_string()),
        },
        Some(_) => Err("Argument 'limit' must be an integer.".to_string()),
    }
}

fn limit(args: &Map<String, Value>) -> Result<usize, String> {
    Ok(opt_limit(args)?.unwrap_or(DEFAULT_LIMIT))
}

fn flag(args: &Map<String, Value>, key: &str) -> Result<bool, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(format!("Argument '{key}' must be true or false.")),
    }
}

fn clip(s: &str, n: usize) -> String {
    truncate_clean(s, n)
}

fn more(total: usize, shown: usize) -> String {
    if total > shown {
        format!("... and {} more (raise 'limit')\n", total - shown)
    } else {
        String::new()
    }
}

// ---- hearth_anvil ----

fn weight_label(w: &Weight) -> String {
    if w.exclusive {
        return "alone".into();
    }
    let disk = if w.disk == DiskLoad::Heavy { " disk" } else { "" };
    format!("{}c {:.1}G{disk}", w.cores, f64::from(w.ram_mb) / 1024.0)
}

fn anvil(paths: &HearthPaths, args: &Map<String, Value>) -> Result<String, String> {
    let explicit_max = opt_limit(args)?;
    // Never starts serve: with none running there is nothing queued or running.
    let Ok(mut client) = Client::connect(paths) else {
        return Ok("hearth serve is not running: nothing queued or running (the first hearth_request_slot starts it).".into());
    };
    let status = match client.call(Request::Status)? {
        Response::Status { status } => status,
        Response::Error { message } => return Err(message),
        other => return Err(format!("Unexpected reply from hearth serve: {other:?}")),
    };
    let max = explicit_max.unwrap_or_else(|| {
        let live = status.slots.iter().filter(|v| v.slot.state.is_live()).count();
        (live + DEFAULT_FINISHED_SLOTS).min(MAX_LIMIT)
    });
    // A serve from before this answers with an error: then there is none.
    let focus = match client.call(Request::Focus) {
        Ok(Response::Focus { focus }) => focus,
        _ => None,
    };
    let on_top = focus.as_ref().map(focus_line).unwrap_or_default();
    Ok(format!("{on_top}{}", format_anvil(&status, Utc::now(), max)))
}

/// "FOCUS | Hearth goes first until 21:45 | set by ana | the release": the person's choice, shown to every agent.
fn focus_line(f: &Focus) -> String {
    let by = f.set_by.as_ref().map_or(String::new(), |who| format!(" | set by {who}"));
    let why = f.why.as_ref().map_or(String::new(), |why| format!(" | {why}"));
    let ends_at = f.until.with_timezone(&chrono::Local).format("%H:%M").to_string();
    format!("FOCUS | {}{by}{why}\n", f.line(&ends_at))
}

fn format_anvil(s: &StatusView, now: DateTime<Utc>, max: usize) -> String {
    let sum = &s.summary;
    let mut out = format!(
        "ANVIL | {} of {} jobs running | {:.1} of {:.1} GB | {} queued{}\n",
        sum.in_use.running,
        sum.budget.jobs(),
        f64::from(sum.in_use.ram_mb) / 1024.0,
        f64::from(sum.budget.ram_mb) / 1024.0,
        sum.queued,
        if sum.in_use.exclusive { " | held alone" } else { "" },
    );
    let unread: u32 = s.unread.iter().map(|(_, n)| n).sum();
    if unread > 0 {
        let _ = writeln!(out, "MAILBOX | {unread} unread for {} sessions", s.unread.len());
    }
    if s.slots.is_empty() {
        out.push_str("Nothing queued or running.\n");
        return out;
    }
    let mut notes = Vec::new();
    for v in s.slots.iter().take(max) {
        let sl = &v.slot;
        let state = match (sl.state, v.position) {
            (SlotState::Queued, _) if v.deferred.is_some() => "DEFERRED".to_string(),
            (SlotState::Queued, Some(p)) => format!("QUEUED #{p}"),
            _ => sl.state_word().to_uppercase(),
        };
        let hold = s.hold_of(sl.id).cloned().unwrap_or_else(|| HoldAge::of(sl, now));
        let until = if sl.state == SlotState::Running {
            sl.expected_end().map(|t| format!(" until {}", t.format("%H:%M UTC"))).unwrap_or_default()
        } else {
            String::new()
        };
        let _ = writeln!(
            out,
            "- slot {} {} | {} | {} | {} | held {}{until} | {}",
            sl.id,
            state,
            clip(&sl.holder, 40),
            sl.kind.as_str(),
            weight_label(&sl.weight),
            fmt_duration(hold.held_secs.max(0) as f64),
            clip(&sl.name.as_ref().map_or(sl.command.clone(), |n| format!("{n}: {}", sl.command)), 80),
        );
        if let Some(d) = &v.deferred {
            notes.push(format!("slot {}: {}", sl.id, d.line()));
        }
        if let Some(reason) = sl.failed.as_ref().or(v.waits_for.as_ref()) {
            notes.push(format!("slot {}: {}", sl.id, clip(reason, 120)));
        }
        if sl.state == SlotState::Expired {
            let note = if sl.started_at.is_none() {
                "never started (waited before closing or losing its lease)"
            } else {
                "stopped early (closed or lost its lease while running)"
            };
            notes.push(format!("slot {}: {note}", sl.id));
        }
        if hold.backfilled {
            notes.push(format!("slot {}: backfilled (a short job started ahead of the queue's head)", sl.id));
        }
        if hold.past_keep_limit {
            notes.push(format!(
                "slot {} ({}) held {}, past its {} min keep limit",
                sl.id,
                clip(&sl.holder, 40),
                fmt_duration(hold.held_secs.max(0) as f64),
                keep_limit(sl.expected_secs).num_minutes()
            ));
        }
        if sl.night_skip {
            notes.push(format!("slot {}: skipped the night window (--now)", sl.id));
        }
    }
    out.push_str(&more(s.slots.len(), max));
    for n in notes {
        let _ = writeln!(out, "note: {n}");
    }
    out
}

// ---- hearth_quota ----

/// Minutes after which the cached agy reading is called stale.
const STALE_MINUTES: i64 = 60;

/// The snapshot one call should read, as the CLI does: serve's stored one when serve runs and has scanned, else a
/// walk of our own. Never starts serve.
pub(crate) fn snapshot(paths: &HearthPaths) -> WorkspaceSnapshot {
    let scanned = Client::connect(paths)
        .ok()
        .and_then(|mut c| match c.call(Request::Snapshot { after: 0, wait_secs: 0, queue: None }) {
            Ok(Response::Snapshot { published }) => Some(published.generation),
            _ => None,
        })
        .is_some_and(|g| g > 0);
    if scanned {
        if let Some(s) = load_fast_snapshot(paths) {
            return s;
        }
    }
    build_snapshot(paths)
}

fn quota(paths: &HearthPaths, args: &Map<String, Value>) -> Result<String, String> {
    let by_repo = flag(args, "by_repo")?;
    let max = limit(args)?;
    let now = Utc::now();
    // Only the cached buckets (serve refreshes them): no scan of any transcript.
    let buckets = Ledger::new(paths.clone()).read_cached_quota();
    let age = std::fs::metadata(paths.quota_cache_path())
        .and_then(|m| m.modified())
        .ok()
        .map(|t| (now - DateTime::<Utc>::from(t)).num_minutes().max(0));
    let mut out = match age {
        Some(m) if m > STALE_MINUTES => format!("Quota cache read {} ago: STALE, `hearth serve` refreshes it.\n", fmt_duration((m * 60) as f64)),
        Some(m) => format!("Quota cache read {} ago.\n", fmt_duration((m * 60) as f64)),
        None => "Quota cache: none yet (`hearth serve` fetches it).\n".to_string(),
    };
    if buckets.is_empty() {
        out.push_str("  no provider readings\n");
    }
    for q in &buckets {
        let est = if hearth_core::quota_policy::is_estimated_bucket(q) { " (estimate)" } else { "" };
        if q.reset_time.is_some_and(|t| t <= now) {
            let _ = writeln!(
                out,
                "  - {} [{}] {} {}: window has reset since the reading (was {:.0}% remaining), no current figure{est}",
                q.provider.short(),
                q.group,
                q.name,
                q.window,
                q.remaining_fraction * 100.0,
            );
        } else {
            let _ = writeln!(
                out,
                "  - {} [{}] {} {}: {:.0}% remaining, resets {}{est}",
                q.provider.short(),
                q.group,
                q.name,
                q.window,
                q.remaining_fraction * 100.0,
                format_until(q.reset_time, now),
            );
        }
    }
    // How agy runs Hearth starts are boxed, under the agy readings (as `hearth route list` says under its agy routes).
    let _ = writeln!(out, "  {}", hearth_core::agy_box::AGY_BOX_NOTE);
    // The Claude plan's own source line and the limit hits in force: the same text `hearth route list` ends with.
    let config = HearthConfig::load(paths);
    out.push_str(&LiveSources::load(paths, &config).claude_source_summary());
    if by_repo {
        let snap = snapshot(paths);
        let mut repos: Vec<_> = snap.repos.iter().filter(|r| r.total_sessions() > 0).collect();
        repos.sort_by(|a, b| b.total_tokens().cmp(&a.total_tokens()));
        let _ = writeln!(out, "\nTokens by repo ({} with sessions):", repos.len());
        for r in repos.iter().take(max) {
            let active: f64 = r.all_sessions().iter().map(|s| s.active_secs).sum();
            let _ = writeln!(
                out,
                "  - {} | anthropic {} tok, google {} tok, other {} tok | sessions {}/{}/{} | active {}",
                r.name,
                hearth_core::format_tokens(r.anthropic_tokens.total()),
                hearth_core::format_tokens(r.google_tokens.total()),
                hearth_core::format_tokens(r.other_tokens.total()),
                r.anthropic_sessions.len(),
                r.google_sessions.len(),
                r.other_sessions.len(),
                fmt_duration(active),
            );
        }
        out.push_str(&more(repos.len(), max));
    }
    Ok(out.trim_end().to_string())
}

// ---- hearth_agents ----

/// The agy sessions agy itself has open: an agy process holds the conversation's presence lock (the sign the resume
/// guard trusts first; see `session_guard::agy_presence_lock`). Asked per conversation of the file, no process list.
fn agy_open_ids(paths: &HearthPaths, book: &[AgentEntry]) -> HashSet<String> {
    let agy = book.iter().filter(|e| e.state().is_none() && e.provider == Provider::Google).map(|e| e.id.as_str());
    session_guard::agy_open_ids(paths, agy, &SystemSessionProbe)
}

/// As `hearth agents`: busy or idle from Claude's live registry; `open` when agy has the session open; `closed` when
/// the provider's own sign says no process holds it; `-` for providers that give no such sign.
fn state_label(e: &AgentEntry, open: &HashSet<String>) -> &'static str {
    match e.state() {
        Some(LiveStatus::Busy) => "busy",
        Some(LiveStatus::Idle) => "idle",
        None if open.contains(&e.id) => "open",
        None if matches!(e.provider, Provider::Anthropic | Provider::Google) => "closed",
        None => "-",
    }
}

fn agents(paths: &HearthPaths, args: &Map<String, Value>) -> Result<String, String> {
    let limit = opt_limit(args)?;
    let now = Utc::now();
    let me = crate::identity::current();
    let book = load_fast_snapshot(paths).map(|s| address_book(&s.all_sessions, now)).unwrap_or_default();
    let open = agy_open_ids(paths, &book);
    Ok(format_agents(book, &open, me.as_deref(), limit, now))
}

/// The live ones, then the newest few closed ones under their own heading: as many as `limit` leaves room for.
fn format_agents(book: Vec<AgentEntry>, open: &HashSet<String>, me: Option<&str>, limit: Option<usize>, now: DateTime<Utc>) -> String {
    if book.is_empty() {
        return "No live sessions (active in the last day). `hearth serve` keeps the list fresh.".to_string();
    }
    let max = limit.unwrap_or(DEFAULT_AGENTS_LIMIT);
    let (closed, live): (Vec<_>, Vec<_>) = book.into_iter().partition(|e| state_label(e, open) == "closed");
    // Closed ones of one quick prompt (`claude --print` calls) are only counted: nobody is there to write to.
    let (short, closed): (Vec<_>, Vec<_>) = closed.into_iter().partition(|e| e.short_run);
    let line = |e: &AgentEntry| {
        let last = e.updated_at.map_or("-".to_string(), |t| fmt_duration((now - t).num_seconds().max(0) as f64));
        let you = if me == Some(e.id.as_str()) { " (you)" } else { "" };
        let (provider, state) = (e.provider.cli_name(), state_label(e, open));
        format!("- {}{you} | {provider} | {state} | {} | last {last} | {}\n", e.name, e.id, clip(&e.title, 50))
    };
    let mut out = format!("Live sessions ({}); write to NAME or ID:\n", live.len());
    out.extend(live.iter().take(max).map(line));
    out.push_str(&more(live.len(), max));
    if !closed.is_empty() {
        let room = max.saturating_sub(live.len()).min(if limit.is_some() { max } else { DEFAULT_CLOSED_AGENTS });
        let _ = writeln!(out, "Closed ({}); mail waits until they run again:", closed.len());
        out.extend(closed.iter().take(room).map(line));
        out.push_str(&more(closed.len(), room));
    }
    if !short.is_empty() {
        let _ = writeln!(out, "Not listed: {} closed short run(s) (`hearth agents --all`).", short.len());
    }
    out.trim_end().to_string()
}
