use chrono::Utc;
use hearth_core::{
    build_handoff_prompt, build_snapshot, detect_overlaps, format_ago, format_duration,
    format_tokens, format_until, truncate_clean, ClaimOverlap, Ledger, Provider, HearthPaths,
    SessionRecord,
};
use serde_json::{json, Map, Value};
use std::io::{BufRead, Write};

const SERVER_NAME: &str = "hearth-mcp";
const SERVER_VERSION: &str = "0.1.0";
const DEFAULT_PROTOCOL_VERSION: &str = "2024-11-05";
const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2024-11-05", "2025-03-26"];

const ERR_PARSE: i64 = -32700;
const ERR_INVALID_REQUEST: i64 = -32600;
const ERR_METHOD_NOT_FOUND: i64 = -32601;
const ERR_INVALID_PARAMS: i64 = -32602;

/// Build a JSON-RPC 2.0 parse error response for malformed input lines.
pub fn parse_error_response(detail: &str) -> Value {
    error_response(Value::Null, ERR_PARSE, &format!("Parse error: {detail}"))
}

/// Process newline-delimited JSON-RPC 2.0 / MCP messages from `reader` and write
/// responses to `writer`, skipping blank lines and notifications, and emitting
/// JSON-RPC `-32700` parse errors on malformed lines.
pub fn process_stream<R: BufRead, W: Write>(paths: &HearthPaths, reader: R, mut writer: W) {
    for line in reader.lines() {
        let Ok(raw) = line else {
            break;
        };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }

        let response = match serde_json::from_str::<Value>(trimmed) {
            Ok(value) => handle_request(paths, value),
            Err(err) => Some(parse_error_response(&err.to_string())),
        };

        if let Some(resp) = response {
            if let Ok(serialized) = serde_json::to_string(&resp) {
                if writeln!(writer, "{serialized}").is_err() || writer.flush().is_err() {
                    break;
                }
            }
        }
    }
}

/// Pure JSON-RPC 2.0 / MCP request dispatcher.
/// Returns `None` for notifications (no response should be written to stdout).
pub fn handle_request(paths: &HearthPaths, request: Value) -> Option<Value> {
    let Some(obj) = request.as_object() else {
        return Some(error_response(
            Value::Null,
            ERR_INVALID_REQUEST,
            "Invalid Request: expected JSON object",
        ));
    };

    let id = obj.get("id").cloned();
    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        return Some(error_response(
            id.unwrap_or(Value::Null),
            ERR_INVALID_REQUEST,
            "Invalid Request: missing string 'method'",
        ));
    };

    // Notifications produce no response.
    if method.starts_with("notifications/") || id.is_none() {
        return None;
    }

    let id = id.unwrap_or(Value::Null);
    let params = obj.get("params").cloned().unwrap_or(Value::Null);

    match method {
        "initialize" => Some(ok_response(id, handle_initialize(&params))),
        "ping" => Some(ok_response(id, json!({}))),
        "tools/list" => Some(ok_response(id, handle_tools_list())),
        "tools/call" => Some(handle_tools_call(paths, id, &params)),
        _ => Some(error_response(
            id,
            ERR_METHOD_NOT_FOUND,
            &format!("Method not found: {method}"),
        )),
    }
}

fn ok_response(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result,
    })
}

fn error_response(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message,
        }
    })
}

pub(crate) fn tool_result(text: impl Into<String>, is_error: bool) -> Value {
    json!({
        "content": [{ "type": "text", "text": text.into() }],
        "isError": is_error,
    })
}

fn handle_initialize(params: &Value) -> Value {
    let requested = params
        .get("protocolVersion")
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_PROTOCOL_VERSION);

    let negotiated = if SUPPORTED_PROTOCOL_VERSIONS.contains(&requested) {
        requested
    } else {
        DEFAULT_PROTOCOL_VERSION
    };

    json!({
        "protocolVersion": negotiated,
        "capabilities": {
            "tools": {}
        },
        "serverInfo": {
            "name": SERVER_NAME,
            "version": SERVER_VERSION
        }
    })
}

fn handle_tools_list() -> Value {
    let mut list = json!({
        "tools": [
            {
                "name": "hearth_status",
                "description": "Live summary of Google (agy) and Anthropic (claude) sessions, timings, quota, claims/overlaps, and build lock.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "repo": { "type": "string", "description": "Filter by repo name." }
                    }
                }
            },
            {
                "name": "hearth_claim",
                "description": "Claim an area in a repo to coordinate edits across providers; returns overlap warnings.",
                "inputSchema": {
                    "type": "object",
                    "required": ["repo", "area", "provider", "purpose"],
                    "properties": {
                        "repo": { "type": "string" },
                        "area": { "type": "string", "description": "Path prefix or '*'." },
                        "provider": { "type": "string", "enum": ["google", "anthropic"] },
                        "purpose": { "type": "string" },
                        "session_id": { "type": "string" }
                    }
                }
            },
            {
                "name": "hearth_unclaim",
                "description": "Release an active area claim by its exact ID (a prefix matches nothing).",
                "inputSchema": {
                    "type": "object",
                    "required": ["claim_id"],
                    "properties": {
                        "claim_id": { "type": "string" }
                    }
                }
            },
            {
                "name": "hearth_claims",
                "description": "List active area claims and any overlapping claim warnings.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "repo": { "type": "string", "description": "Filter by repo name." }
                    }
                }
            },
            {
                "name": "hearth_lock_status",
                "description": "Check if the global build lock is free or currently held.",
                "inputSchema": {
                    "type": "object",
                    "properties": {}
                }
            },
            {
                "name": "hearth_lock_acquire",
                "description": "Acquire the global build lock before running heavy builds or tests.",
                "inputSchema": {
                    "type": "object",
                    "required": ["repo", "command"],
                    "properties": {
                        "repo": { "type": "string" },
                        "command": { "type": "string" },
                        "holder": { "type": "string" },
                        "provider": { "type": "string", "enum": ["google", "anthropic"] },
                        "pid": { "type": "integer", "description": "Caller PID, or 0 for advisory lock (default 0)." }
                    }
                }
            },
            {
                "name": "hearth_lock_release",
                "description": "Release the global build lock this session acquired with hearth_lock_acquire. Someone else's lock is left alone.",
                "inputSchema": {
                    "type": "object",
                    "properties": {}
                }
            },
            {
                "name": "hearth_handoff_context",
                "description": "Build a structured handoff prompt from a Google or Anthropic session including last output and PNG paths.",
                "inputSchema": {
                    "type": "object",
                    "required": ["session_id", "instruction"],
                    "properties": {
                        "session_id": { "type": "string", "description": "Full ID or prefix." },
                        "instruction": { "type": "string", "description": "Task for the receiving provider." }
                    }
                }
            },
            {
                "name": "hearth_gallery",
                "description": "List recently generated or referenced PNG images across sessions.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "repo": { "type": "string", "description": "Filter by repo name." },
                        "limit": { "type": "integer", "description": "Max images to return (default 20)." }
                    }
                }
            }
        ]
    });
    if let Some(tools) = list["tools"].as_array_mut() {
        tools.extend(crate::anvil_tools::tool_defs());
    }
    list
}

fn handle_tools_call(paths: &HearthPaths, id: Value, params: &Value) -> Value {
    let Some(params_obj) = params.as_object() else {
        return error_response(
            id,
            ERR_INVALID_PARAMS,
            "Invalid params: expected JSON object",
        );
    };

    let Some(tool_name) = params_obj.get("name").and_then(Value::as_str) else {
        return error_response(
            id,
            ERR_INVALID_PARAMS,
            "Invalid params: missing string 'name'",
        );
    };

    let empty_args = Map::new();
    let args = match params_obj.get("arguments") {
        None | Some(Value::Null) => &empty_args,
        Some(Value::Object(map)) => map,
        Some(_) => {
            return ok_response(
                id,
                tool_result("Invalid arguments: expected JSON object.", true),
            );
        }
    };

    let result = match tool_name {
        "hearth_status" => tool_status(paths, args),
        "hearth_claim" => tool_claim(paths, args),
        "hearth_unclaim" => tool_unclaim(paths, args),
        "hearth_claims" => tool_claims(paths, args),
        "hearth_lock_status" => tool_lock_status(paths),
        "hearth_lock_acquire" => tool_lock_acquire(paths, args),
        "hearth_lock_release" => tool_lock_release(paths),
        "hearth_handoff_context" => tool_handoff_context(paths, args),
        "hearth_gallery" => tool_gallery(paths, args),
        other => match crate::anvil_tools::call(paths, other, args) {
            Some(result) => result,
            None => tool_result(format!("Unknown tool: {other}"), true),
        },
    };

    ok_response(id, result)
}

pub(crate) fn req_str<'a>(args: &'a Map<String, Value>, key: &str) -> Result<&'a str, String> {
    let val = args
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    val.ok_or_else(|| format!("Missing or empty required string argument '{key}'."))
}

pub(crate) fn opt_str<'a>(args: &'a Map<String, Value>, key: &str) -> Result<Option<&'a str>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else {
                Ok(Some(trimmed))
            }
        }
        Some(_) => Err(format!("Argument '{key}' must be a string.")),
    }
}

fn parse_provider(raw: &str) -> Result<Provider, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "google" | "agy" | "antigravity" => Ok(Provider::Google),
        "anthropic" | "claude" => Ok(Provider::Anthropic),
        other => Err(format!(
            "Invalid provider '{other}': expected 'google' or 'anthropic'."
        )),
    }
}

pub(crate) fn opt_provider(args: &Map<String, Value>, key: &str) -> Result<Option<Provider>, String> {
    match opt_str(args, key)? {
        None => Ok(None),
        Some(s) => parse_provider(s).map(Some),
    }
}

fn repo_matches(repo: &str, filter: Option<&str>) -> bool {
    match filter {
        None => true,
        Some(f) => repo.eq_ignore_ascii_case(f),
    }
}

fn format_session_line(s: &SessionRecord, now: chrono::DateTime<Utc>) -> String {
    let turn_str = s
        .last_turn_secs
        .map(|secs| format!("last {}", format_duration(secs)))
        .unwrap_or_else(|| format!("active {}", format_duration(s.active_secs)));
    format!(
        "  - [{}] {} {} | {} | {}t, {}, {} | {} | {}",
        s.provider.short(),
        s.short_id(),
        s.status.badge(),
        s.model,
        s.turn_count,
        turn_str,
        format_tokens(s.tokens.total()),
        format_ago(s.updated_at, now),
        truncate_clean(&s.title, 70),
    )
}

fn format_overlap_line(o: &ClaimOverlap) -> String {
    format!(
        "  ! OVERLAP in {}: {} ({}, '{}') <-> {} ({}, '{}')",
        o.repo,
        o.claim_a,
        o.provider_a.short(),
        o.area_a,
        o.claim_b,
        o.provider_b.short(),
        o.area_b,
    )
}

fn tool_status(paths: &HearthPaths, args: &Map<String, Value>) -> Value {
    let repo_filter = match opt_str(args, "repo") {
        Ok(v) => v,
        Err(e) => return tool_result(e, true),
    };

    let snap = build_snapshot(paths);
    let now = snap.generated_at;
    let mut out = String::new();

    let filtered_sessions: Vec<&SessionRecord> = snap
        .all_sessions
        .iter()
        .filter(|s| repo_matches(&s.repo, repo_filter))
        .collect();

    let g_active = filtered_sessions
        .iter()
        .filter(|s| s.provider == Provider::Google && s.status.is_active())
        .count();
    let g_total = filtered_sessions
        .iter()
        .filter(|s| s.provider == Provider::Google)
        .count();
    let a_active = filtered_sessions
        .iter()
        .filter(|s| s.provider == Provider::Anthropic && s.status.is_active())
        .count();
    let a_total = filtered_sessions
        .iter()
        .filter(|s| s.provider == Provider::Anthropic)
        .count();

    let g_toks: u64 = filtered_sessions
        .iter()
        .filter(|s| s.provider == Provider::Google)
        .map(|s| s.tokens.total())
        .sum();
    let a_toks: u64 = filtered_sessions
        .iter()
        .filter(|s| s.provider == Provider::Anthropic)
        .map(|s| s.tokens.total())
        .sum();

    if let Some(rf) = repo_filter {
        out.push_str(&format!("Hearth Status (repo: {rf})\n"));
    } else {
        out.push_str("Hearth Status\n");
    }
    out.push_str(&format!(
        "Sessions: Google {g_active}/{g_total} active ({} tok) | Anthropic {a_active}/{a_total} active ({} tok)\n",
        format_tokens(g_toks),
        format_tokens(a_toks),
    ));

    // Build lock
    match &snap.build_lock {
        None => out.push_str("Build lock: FREE\n"),
        Some(lock) => {
            let prov = lock.provider.map(|p| p.short()).unwrap_or("NONE");
            out.push_str(&format!(
                "Build lock: HELD by {} ({prov}) on {} — '{}' (pid {}, {})\n",
                lock.holder,
                lock.repo,
                lock.command,
                lock.pid,
                format_ago(Some(lock.acquired_at), now),
            ));
        }
    }

    // Quota
    if !snap.quota.is_empty() {
        out.push_str("Quota:\n");
        for q in &snap.quota {
            let pct = (q.remaining_fraction * 100.0).round() as i64;
            out.push_str(&format!(
                "  - {} [{}] {}: {pct}% remaining (resets in {})\n",
                q.provider.short(),
                q.window,
                q.name,
                format_until(q.reset_time, now),
            ));
        }
    }

    // Repos & sessions
    let matching_repos: Vec<_> = snap
        .repos
        .iter()
        .filter(|rg| {
            repo_matches(&rg.name, repo_filter) && (rg.total_sessions() > 0 || !rg.claims.is_empty())
        })
        .collect();

    if matching_repos.is_empty() {
        out.push_str("Repos: none with active sessions or claims.\n");
    } else {
        out.push_str("Repos:\n");
        for rg in matching_repos {
            out.push_str(&format!(
                "* {} (Google {}/{}, Anthropic {}/{}, {} tok)\n",
                rg.name,
                rg.active_google,
                rg.google_sessions.len(),
                rg.active_anthropic,
                rg.anthropic_sessions.len(),
                format_tokens(rg.total_tokens()),
            ));
            let mut shown = 0usize;
            const MAX_PER_REPO: usize = 8;
            for s in rg
                .google_sessions
                .iter()
                .chain(rg.anthropic_sessions.iter())
            {
                if shown < MAX_PER_REPO || s.status.is_active() {
                    out.push_str(&format_session_line(s, now));
                    out.push('\n');
                    shown += 1;
                }
            }
            let total = rg.total_sessions();
            if total > shown {
                out.push_str(&format!("  ... and {} more sessions\n", total - shown));
            }
        }
    }

    // Claims & overlaps
    let claims: Vec<_> = snap
        .claims
        .iter()
        .filter(|c| repo_matches(&c.repo, repo_filter))
        .collect();
    let overlaps: Vec<_> = snap
        .overlaps
        .iter()
        .filter(|o| repo_matches(&o.repo, repo_filter))
        .collect();

    if claims.is_empty() {
        out.push_str("Claims: none\n");
    } else {
        out.push_str(&format!("Claims ({}):\n", claims.len()));
        for c in &claims {
            out.push_str(&format!(
                "  - {} | {} '{}' | {} | {} ({})\n",
                c.id,
                c.repo,
                c.area,
                c.provider.short(),
                c.purpose,
                format_ago(Some(c.created_at), now),
            ));
        }
    }

    if !overlaps.is_empty() {
        out.push_str(&format!("OVERLAP WARNINGS ({}):\n", overlaps.len()));
        for o in overlaps {
            out.push_str(&format_overlap_line(o));
            out.push('\n');
        }
    }

    tool_result(out.trim_end(), false)
}

fn tool_claim(paths: &HearthPaths, args: &Map<String, Value>) -> Value {
    let repo = match req_str(args, "repo") {
        Ok(v) => v,
        Err(e) => return tool_result(e, true),
    };
    let area = match req_str(args, "area") {
        Ok(v) => v,
        Err(e) => return tool_result(e, true),
    };
    let provider_raw = match req_str(args, "provider") {
        Ok(v) => v,
        Err(e) => return tool_result(e, true),
    };
    let provider = match parse_provider(provider_raw) {
        Ok(p) => p,
        Err(e) => return tool_result(e, true),
    };
    let purpose = match req_str(args, "purpose") {
        Ok(v) => v,
        Err(e) => return tool_result(e, true),
    };
    let session_id = match opt_str(args, "session_id") {
        Ok(v) => v.map(str::to_string),
        Err(e) => return tool_result(e, true),
    };

    let ledger = Ledger::new(paths.clone());
    match ledger.add_claim(repo, area, provider, session_id, purpose) {
        Ok((claim, overlaps)) => {
            let mut out = format!(
                "Claim registered: {} | repo: {} | area: '{}' | provider: {} | purpose: {}",
                claim.id,
                claim.repo,
                claim.area,
                claim.provider.short(),
                claim.purpose,
            );
            if let Some(sid) = &claim.session_id {
                out.push_str(&format!(" | session: {sid}"));
            }
            let relevant: Vec<&ClaimOverlap> = overlaps
                .iter()
                .filter(|o| o.claim_a == claim.id || o.claim_b == claim.id)
                .collect();
            if !relevant.is_empty() {
                out.push_str(&format!("\nOVERLAP WARNING ({} conflict(s)):", relevant.len()));
                for o in relevant {
                    out.push('\n');
                    out.push_str(&format_overlap_line(o));
                }
            }
            tool_result(out, false)
        }
        Err(e) => tool_result(format!("Failed to register claim: {e}"), true),
    }
}

fn tool_unclaim(paths: &HearthPaths, args: &Map<String, Value>) -> Value {
    let claim_id = match req_str(args, "claim_id") {
        Ok(v) => v,
        Err(e) => return tool_result(e, true),
    };
    let ledger = Ledger::new(paths.clone());
    match ledger.remove_claim(claim_id) {
        Ok(true) => tool_result(format!("Released claim '{claim_id}'."), false),
        Ok(false) => tool_result(format!("No active claim matching '{claim_id}'."), true),
        Err(e) => tool_result(format!("Failed to release claim: {e}"), true),
    }
}

fn tool_claims(paths: &HearthPaths, args: &Map<String, Value>) -> Value {
    let repo_filter = match opt_str(args, "repo") {
        Ok(v) => v,
        Err(e) => return tool_result(e, true),
    };

    let now = Utc::now();
    let ledger = Ledger::new(paths.clone());
    let claims: Vec<_> = ledger
        .list_claims()
        .into_iter()
        .filter(|c| repo_matches(&c.repo, repo_filter))
        .collect();

    if claims.is_empty() {
        let suffix = repo_filter
            .map(|r| format!(" for repo '{r}'"))
            .unwrap_or_default();
        return tool_result(format!("No active claims{suffix}."), false);
    }

    let overlaps = detect_overlaps(&claims);
    let mut out = format!("Active claims ({}):\n", claims.len());
    for c in &claims {
        let sid = c
            .session_id
            .as_deref()
            .map(|s| format!(" [session {s}]"))
            .unwrap_or_default();
        out.push_str(&format!(
            "- {} | {} '{}' | {} | {}{} ({})\n",
            c.id,
            c.repo,
            c.area,
            c.provider.short(),
            c.purpose,
            sid,
            format_ago(Some(c.created_at), now),
        ));
    }

    if !overlaps.is_empty() {
        out.push_str(&format!("OVERLAP WARNINGS ({}):\n", overlaps.len()));
        for o in &overlaps {
            out.push_str(&format_overlap_line(o));
            out.push('\n');
        }
    }

    tool_result(out.trim_end(), false)
}

fn tool_lock_status(paths: &HearthPaths) -> Value {
    let ledger = Ledger::new(paths.clone());
    match hearth_core::serve::effective_build_lock(paths, ledger.read_build_lock()) {
        None => tool_result("Build lock is FREE.", false),
        Some(lock) => {
            let prov = lock.provider.map(|p| p.short()).unwrap_or("MACHINE");
            tool_result(
                format!(
                    "Build lock is HELD by {} ({}) | repo: {} | command: '{}' | pid: {} | acquired: {}",
                    lock.holder,
                    prov,
                    lock.repo,
                    lock.command,
                    lock.pid,
                    format_ago(Some(lock.acquired_at), Utc::now()),
                ),
                false,
            )
        }
    }
}

fn tool_lock_acquire(paths: &HearthPaths, args: &Map<String, Value>) -> Value {
    let repo = match req_str(args, "repo") {
        Ok(v) => v,
        Err(e) => return tool_result(e, true),
    };
    let command = match req_str(args, "command") {
        Ok(v) => v,
        Err(e) => return tool_result(e, true),
    };
    let provider = match opt_provider(args, "provider") {
        Ok(v) => v,
        Err(e) => return tool_result(e, true),
    };
    let holder = match opt_str(args, "holder") {
        Ok(Some(h)) => h.to_string(),
        Ok(None) => provider
            .map(|p| p.cli_name().to_string())
            .unwrap_or_else(|| "mcp-client".to_string()),
        Err(e) => return tool_result(e, true),
    };
    let pid: u32 = match args.get("pid") {
        None | Some(Value::Null) => 0,
        Some(Value::Number(n)) => match n.as_u64().and_then(|v| u32::try_from(v).ok()) {
            Some(p) => p,
            None => return tool_result("Argument 'pid' must be a non-negative 32-bit integer.", true),
        },
        Some(_) => return tool_result("Argument 'pid' must be an integer.", true),
    };

    // Refuse acquiring Hearth's legacy lock if the real machine build.lock is held.
    if let Some(ext) = hearth_core::serve::effective_build_lock(paths, None) {
        return tool_result(
            format!(
                "Build lock CONFLICT: machine build.lock is held by {} on {} ('{}'). Queue heavy work via hearth_request_slot instead.",
                ext.holder, ext.repo, ext.command
            ),
            true,
        );
    }

    let ledger = Ledger::new(paths.clone());
    match ledger.acquire_build_lock(&holder, provider, repo, command, pid) {
        Ok(lock) => {
            crate::own_lock::remember(paths.build_lock_path(), lock.clone());
            let prov = lock.provider.map(|p| p.short()).unwrap_or("NONE");
            tool_result(
                format!(
                    "Build lock ACQUIRED by {} ({}) | repo: {} | command: '{}' | pid: {}",
                    lock.holder, prov, lock.repo, lock.command, lock.pid
                ),
                false,
            )
        }
        Err(existing) => {
            let prov = existing.provider.map(|p| p.short()).unwrap_or("NONE");
            tool_result(
                format!(
                    "Build lock CONFLICT: already held by {} ({}) | repo: {} | command: '{}' | pid: {} | acquired: {}",
                    existing.holder,
                    prov,
                    existing.repo,
                    existing.command,
                    existing.pid,
                    format_ago(Some(existing.acquired_at), Utc::now()),
                ),
                true,
            )
        }
    }
}

fn tool_lock_release(paths: &HearthPaths) -> Value {
    use crate::own_lock::OwnRelease;
    let ledger = Ledger::new(paths.clone());
    match crate::own_lock::release(&ledger, paths.build_lock_path()) {
        Ok(OwnRelease::Released) => tool_result("Build lock RELEASED.", false),
        Ok(OwnRelease::AlreadyFree) => tool_result("Build lock was already free.", false),
        Ok(OwnRelease::NotOurs(lock)) => tool_result(
            format!(
                "Build lock is held by {} on {}, not by this session: only its holder releases it.",
                lock.holder, lock.repo
            ),
            true,
        ),
        Err(e) => tool_result(format!("Failed to release build lock: {e}"), true),
    }
}

fn tool_handoff_context(paths: &HearthPaths, args: &Map<String, Value>) -> Value {
    let session_id = match req_str(args, "session_id") {
        Ok(v) => v,
        Err(e) => return tool_result(e, true),
    };
    let instruction = match req_str(args, "instruction") {
        Ok(v) => v,
        Err(e) => return tool_result(e, true),
    };

    let snap = build_snapshot(paths);
    match snap.find_session(session_id) {
        Some(session) => tool_result(build_handoff_prompt(session, instruction), false),
        None => {
            let mut msg = format!("Session '{session_id}' not found.");
            if !snap.all_sessions.is_empty() {
                let ids: Vec<String> = snap
                    .all_sessions
                    .iter()
                    .take(6)
                    .map(|s| format!("{} ({}, {})", s.short_id(), s.provider.short(), s.repo))
                    .collect();
                msg.push_str(&format!(" Recent sessions: {}", ids.join(", ")));
            }
            tool_result(msg, true)
        }
    }
}

fn tool_gallery(paths: &HearthPaths, args: &Map<String, Value>) -> Value {
    let repo_filter = match opt_str(args, "repo") {
        Ok(v) => v,
        Err(e) => return tool_result(e, true),
    };
    let limit: usize = match args.get("limit") {
        None | Some(Value::Null) => 20,
        Some(Value::Number(n)) => match n.as_u64() {
            Some(v) if v >= 1 => (v as usize).min(100),
            _ => return tool_result("Argument 'limit' must be a positive integer.", true),
        },
        Some(_) => return tool_result("Argument 'limit' must be an integer.", true),
    };

    let snap = build_snapshot(paths);
    let now = snap.generated_at;
    let items: Vec<_> = snap
        .gallery
        .iter()
        .filter(|g| repo_matches(&g.repo, repo_filter))
        .take(limit)
        .collect();

    if items.is_empty() {
        let suffix = repo_filter
            .map(|r| format!(" for repo '{r}'"))
            .unwrap_or_default();
        return tool_result(format!("No gallery images found{suffix}."), false);
    }

    let mut out = format!("Gallery ({} image(s)):\n", items.len());
    for img in items {
        let short_sid: String = img.session_id.chars().take(8).collect();
        out.push_str(&format!(
            "- {} | {} | {} {} | {} | {}\n",
            img.name,
            img.repo,
            img.provider.short(),
            short_sid,
            format_ago(img.modified_at, now),
            img.path.display(),
        ));
        if !img.prompt.is_empty() {
            out.push_str(&format!("  prompt: {}\n", truncate_clean(&img.prompt, 100)));
        }
    }

    tool_result(out.trim_end(), false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;
    use hearth_core::QuotaBucket;
    use std::fs;
    use std::io::Cursor;
    use std::path::PathBuf;
    use tempfile::TempDir;

    struct TestFixture {
        _tmp: TempDir,
        paths: HearthPaths,
        image_path: PathBuf,
    }

    fn setup_fixture() -> TestFixture {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();

        let parrots = root.join("code").join("parrots");
        fs::create_dir_all(parrots.join(".git")).unwrap();
        let image_path = parrots.join("hero_tree.png");
        fs::write(&image_path, b"\x89PNG\r\n\x1a\n").unwrap();

        let now = Utc::now();
        let t0 = (now - Duration::seconds(40)).to_rfc3339();
        let t1 = (now - Duration::seconds(5)).to_rfc3339();

        // Fake Antigravity (Google) session with generated PNG
        let agy_logs = root
            .join("agy")
            .join("agy-1111-aaaa")
            .join(".system_generated")
            .join("logs");
        fs::create_dir_all(&agy_logs).unwrap();
        let img_escaped = image_path.to_string_lossy().replace('\\', "\\\\");
        let agy_lines = format!(
            "{{\"step_index\":0,\"source\":\"USER_EXPLICIT\",\"type\":\"USER_INPUT\",\"status\":\"DONE\",\"created_at\":\"{t0}\",\"content\":\"<USER_REQUEST>\\nGenerate hero_tree concept for parrots\\n</USER_REQUEST>\"}}\n\
             {{\"step_index\":1,\"source\":\"MODEL\",\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\",\"created_at\":\"{t1}\",\"model\":\"gemini-4-neon-high\",\"input_tokens\":1000,\"cache_read_tokens\":200,\"output_tokens\":300,\"content\":\"Saved {img_escaped}\"}}\n"
        );
        fs::write(agy_logs.join("transcript.jsonl"), agy_lines).unwrap();

        // Fake Claude (Anthropic) session
        let claude_proj = root.join("claude").join("D--code-parrots");
        fs::create_dir_all(&claude_proj).unwrap();
        let cwd_escaped = parrots.to_string_lossy().replace('\\', "\\\\");
        let claude_lines = format!(
            "{{\"type\":\"user\",\"sessionId\":\"cl-9999-zzzz\",\"cwd\":\"{cwd_escaped}\",\"gitBranch\":\"main\",\"timestamp\":\"{t0}\",\"message\":{{\"role\":\"user\",\"content\":\"Wire foliage wind shader\"}}}}\n\
             {{\"type\":\"assistant\",\"sessionId\":\"cl-9999-zzzz\",\"cwd\":\"{cwd_escaped}\",\"gitBranch\":\"main\",\"timestamp\":\"{t1}\",\"message\":{{\"role\":\"assistant\",\"model\":\"claude-opus-4-6\",\"stop_reason\":\"tool_use\",\"content\":[{{\"type\":\"tool_use\",\"name\":\"Edit\"}}],\"usage\":{{\"input_tokens\":4000,\"output_tokens\":600,\"cache_read_input_tokens\":10000}}}}}}\n"
        );
        fs::write(claude_proj.join("cl-9999-zzzz.jsonl"), claude_lines).unwrap();

        let paths = HearthPaths {
            agy_brain_dir: root.join("agy"),
            claude_projects_dir: root.join("claude"),
            hearth_state_dir: root.join("relay"),
            code_roots: vec![root.join("code")],
        };

        // Seed cached quota
        let ledger = Ledger::new(paths.clone());
        ledger
            .write_cached_quota(&[QuotaBucket {
                provider: Provider::Google,
                group: "Gemini Models".into(),
                id: "gemini-5h".into(),
                name: "Five Hour Limit".into(),
                window: "5h".into(),
                remaining_fraction: 0.72,
                reset_time: Some(now + Duration::hours(2)),
                description: None,
            }])
            .unwrap();

        TestFixture {
            _tmp: tmp,
            paths,
            image_path,
        }
    }

    fn call_tool(paths: &HearthPaths, name: &str, arguments: Value) -> (String, bool) {
        let req = json!({
            "jsonrpc": "2.0",
            "id": 42,
            "method": "tools/call",
            "params": {
                "name": name,
                "arguments": arguments
            }
        });
        let resp = handle_request(paths, req).expect("tools/call must return a response");
        assert_eq!(resp["jsonrpc"], "2.0");
        assert_eq!(resp["id"], 42);
        let result = &resp["result"];
        let text = result["content"][0]["text"]
            .as_str()
            .expect("text content")
            .to_string();
        let is_error = result["isError"].as_bool().expect("isError bool");
        (text, is_error)
    }

    #[test]
    fn initialize_ping_and_notifications_follow_mcp_protocol() {
        let fix = setup_fixture();

        let init = handle_request(
            &fix.paths,
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2025-03-26",
                    "capabilities": {},
                    "clientInfo": { "name": "test-client", "version": "1.0" }
                }
            }),
        )
        .expect("initialize response");
        assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(init["result"]["serverInfo"]["name"], "hearth-mcp");
        assert_eq!(init["result"]["serverInfo"]["version"], "0.1.0");
        assert!(init["result"]["capabilities"]["tools"].is_object());

        // Notification produces no response
        let notif = handle_request(
            &fix.paths,
            json!({
                "jsonrpc": "2.0",
                "method": "notifications/initialized"
            }),
        );
        assert!(notif.is_none());

        // Ping returns empty object
        let ping = handle_request(
            &fix.paths,
            json!({ "jsonrpc": "2.0", "id": "p1", "method": "ping" }),
        )
        .expect("ping response");
        assert_eq!(ping["id"], "p1");
        assert_eq!(ping["result"], json!({}));
    }

    #[test]
    fn tools_list_exposes_the_nine_hearth_tools_and_the_five_anvil_tools() {
        let fix = setup_fixture();
        let resp = handle_request(
            &fix.paths,
            json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
        )
        .expect("tools/list response");

        let tools = resp["result"]["tools"].as_array().expect("tools array");
        let names: Vec<&str> = tools
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        for expected in [
            "hearth_status",
            "hearth_claim",
            "hearth_unclaim",
            "hearth_claims",
            "hearth_lock_status",
            "hearth_lock_acquire",
            "hearth_lock_release",
            "hearth_handoff_context",
            "hearth_gallery",
            "hearth_request_slot",
            "hearth_release_slot",
            "hearth_renew_slot",
            "hearth_send_message",
            "hearth_read_inbox",
        ] {
            assert!(names.contains(&expected), "missing tool {expected}");
        }
        assert_eq!(tools.len(), 14);
    }

    #[test]
    fn hearth_status_reports_sessions_quota_claims_and_lock() {
        let fix = setup_fixture();
        let (text, is_err) = call_tool(&fix.paths, "hearth_status", json!({ "repo": "parrots" }));
        assert!(!is_err, "unexpected error: {text}");
        assert!(text.contains("Google 0/1 active"));
        assert!(text.contains("Anthropic 1/1 active"));
        assert!(text.contains("Build lock: FREE"));
        assert!(text.contains("72% remaining"));
        assert!(text.contains("parrots"));
        assert!(text.contains("agy-1111"));
        assert!(text.contains("cl-9999-"));
    }

    #[test]
    fn hearth_claim_detects_overlaps_and_unclaim_clears() {
        let fix = setup_fixture();

        let (t1, err1) = call_tool(
            &fix.paths,
            "hearth_claim",
            json!({
                "repo": "parrots",
                "area": "crates/world",
                "provider": "anthropic",
                "purpose": "foliage wind",
                "session_id": "cl-9999-zzzz"
            }),
        );
        assert!(!err1, "{t1}");
        assert!(t1.contains("Claim registered:"));
        assert!(!t1.contains("OVERLAP WARNING"));

        // Extract first claim ID (`clm-...`)
        let first_id = t1
            .split("Claim registered: ")
            .nth(1)
            .and_then(|rest| rest.split(' ').next())
            .unwrap()
            .to_string();

        // Ensure distinct timestamp millisecond for second claim ID
        std::thread::sleep(std::time::Duration::from_millis(3));

        let (t2, err2) = call_tool(
            &fix.paths,
            "hearth_claim",
            json!({
                "repo": "parrots",
                "area": "crates/world/src/trees.rs",
                "provider": "google",
                "purpose": "tree meshes"
            }),
        );
        assert!(!err2, "{t2}");
        assert!(t2.contains("OVERLAP WARNING"));
        assert!(t2.contains("crates/world"));
        assert!(t2.contains("crates/world/src/trees.rs"));

        let (list_text, list_err) =
            call_tool(&fix.paths, "hearth_claims", json!({ "repo": "parrots" }));
        assert!(!list_err);
        assert!(list_text.contains("Active claims (2)"));
        assert!(list_text.contains("OVERLAP WARNINGS (1)"));

        let (unclaim_text, unclaim_err) = call_tool(
            &fix.paths,
            "hearth_unclaim",
            json!({ "claim_id": first_id }),
        );
        assert!(!unclaim_err, "{unclaim_text}");
        assert!(unclaim_text.contains("Released claim"));

        let (after_text, _) = call_tool(&fix.paths, "hearth_claims", json!({}));
        assert!(after_text.contains("Active claims (1)"));
        assert!(!after_text.contains("OVERLAP WARNINGS"));
    }

    #[test]
    fn hearth_lock_acquire_conflict_status_and_release() {
        let fix = setup_fixture();

        let (s0, e0) = call_tool(&fix.paths, "hearth_lock_status", json!({}));
        assert!(!e0);
        assert!(s0.contains("FREE"));

        let (acq1, e1) = call_tool(
            &fix.paths,
            "hearth_lock_acquire",
            json!({
                "repo": "parrots",
                "command": "cargo test",
                "holder": "claude-worker",
                "provider": "anthropic"
            }),
        );
        assert!(!e1, "{acq1}");
        assert!(acq1.contains("ACQUIRED"));
        assert!(acq1.contains("claude-worker"));

        let (s1, e_s1) = call_tool(&fix.paths, "hearth_lock_status", json!({}));
        assert!(!e_s1);
        assert!(s1.contains("HELD by claude-worker"));
        assert!(s1.contains("cargo test"));

        // Second acquire conflicts
        let (acq2, e2) = call_tool(
            &fix.paths,
            "hearth_lock_acquire",
            json!({
                "repo": "lore",
                "command": "forge test",
                "provider": "google"
            }),
        );
        assert!(e2, "expected lock conflict error");
        assert!(acq2.contains("CONFLICT"));
        assert!(acq2.contains("claude-worker"));

        // Release frees lock
        let (rel, e_rel) = call_tool(&fix.paths, "hearth_lock_release", json!({}));
        assert!(!e_rel);
        assert!(rel.contains("RELEASED"));

        let (s2, _) = call_tool(&fix.paths, "hearth_lock_status", json!({}));
        assert!(s2.contains("FREE"));
    }

    #[test]
    fn hearth_lock_release_leaves_a_lock_this_server_did_not_take() {
        let fix = setup_fixture();
        // Taken from Cosmin's shell (or another agent's server), not through this one.
        Ledger::new(fix.paths.clone())
            .acquire_build_lock("cosmin", None, "hearth", "cargo build", 0)
            .unwrap();
        let (rel, rel_err) = call_tool(&fix.paths, "hearth_lock_release", json!({}));
        assert!(rel_err, "{rel}");
        assert!(rel.contains("held by cosmin") && rel.contains("not by this session"), "{rel}");
        let (status, _) = call_tool(&fix.paths, "hearth_lock_status", json!({}));
        assert!(status.contains("HELD by cosmin"), "{status}");
    }

    #[test]
    fn hearth_handoff_context_carries_session_output_and_png_paths() {
        let fix = setup_fixture();
        let (text, is_err) = call_tool(
            &fix.paths,
            "hearth_handoff_context",
            json!({
                "session_id": "agy-1111",
                "instruction": "Implement this tree silhouette in WGSL"
            }),
        );
        assert!(!is_err, "{text}");
        assert!(text.contains("Google (Antigravity)"));
        assert!(text.contains("hero_tree.png"));
        assert!(text.contains("Implement this tree silhouette in WGSL"));

        let (missing, missing_err) = call_tool(
            &fix.paths,
            "hearth_handoff_context",
            json!({
                "session_id": "does-not-exist",
                "instruction": "noop"
            }),
        );
        assert!(missing_err);
        assert!(missing.contains("not found"));
    }

    #[test]
    fn hearth_gallery_lists_pngs_with_repo_filter_and_limit() {
        let fix = setup_fixture();
        let (text, is_err) = call_tool(
            &fix.paths,
            "hearth_gallery",
            json!({ "repo": "parrots", "limit": 5 }),
        );
        assert!(!is_err, "{text}");
        assert!(text.contains("hero_tree.png"));
        assert!(text.contains(&fix.image_path.display().to_string()));

        let (empty, empty_err) = call_tool(
            &fix.paths,
            "hearth_gallery",
            json!({ "repo": "other-repo" }),
        );
        assert!(!empty_err);
        assert!(empty.contains("No gallery images found"));
    }

    #[test]
    fn malformed_requests_and_bad_args_never_panic() {
        let fix = setup_fixture();

        // Non-object JSON
        let r1 = handle_request(&fix.paths, json!(12345)).unwrap();
        assert_eq!(r1["error"]["code"], ERR_INVALID_REQUEST);

        // Unknown method
        let r2 = handle_request(
            &fix.paths,
            json!({ "jsonrpc": "2.0", "id": 9, "method": "nonexistent/method" }),
        )
        .unwrap();
        assert_eq!(r2["error"]["code"], ERR_METHOD_NOT_FOUND);

        // Unknown tool
        let (t3, e3) = call_tool(&fix.paths, "unknown_tool", json!({}));
        assert!(e3);
        assert!(t3.contains("Unknown tool"));

        // Invalid provider & non-object arguments
        let (t4, e4) = call_tool(
            &fix.paths,
            "hearth_claim",
            json!({
                "repo": "parrots",
                "area": "src",
                "provider": "openai",
                "purpose": "test"
            }),
        );
        assert!(e4);
        assert!(t4.contains("Invalid provider"));

        let r5 = handle_request(
            &fix.paths,
            json!({
                "jsonrpc": "2.0",
                "id": 10,
                "method": "tools/call",
                "params": { "name": "hearth_status", "arguments": "not-an-object" }
            }),
        )
        .unwrap();
        assert_eq!(r5["result"]["isError"], true);
    }

    fn seed_agy_session_with_images(
        paths: &HearthPaths,
        repo: &str,
        session_id: &str,
        file_names: &[&str],
    ) -> Vec<PathBuf> {
        let repo_dir = paths.code_roots[0].join(repo);
        fs::create_dir_all(repo_dir.join(".git")).unwrap();

        let mut img_paths = Vec::new();
        for name in file_names {
            let p = repo_dir.join(name);
            let bytes: &[u8] = if name.ends_with(".jpg") || name.ends_with(".jpeg") {
                b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\xff\xd9"
            } else {
                b"\x89PNG\r\n\x1a\n"
            };
            fs::write(&p, bytes).unwrap();
            img_paths.push(p);
        }

        let now = Utc::now();
        let t0 = (now - Duration::seconds(25)).to_rfc3339();
        let t1 = (now - Duration::seconds(3)).to_rfc3339();
        let logs_dir = paths
            .agy_brain_dir
            .join(session_id)
            .join(".system_generated")
            .join("logs");
        fs::create_dir_all(&logs_dir).unwrap();

        let joined_imgs = img_paths
            .iter()
            .map(|p| p.to_string_lossy().replace('\\', "\\\\"))
            .collect::<Vec<_>>()
            .join(", ");
        let agy_lines = format!(
            "{{\"step_index\":0,\"source\":\"USER_EXPLICIT\",\"type\":\"USER_INPUT\",\"status\":\"DONE\",\"created_at\":\"{t0}\",\"content\":\"<USER_REQUEST>\\nRender lookdev assets for {repo}\\n</USER_REQUEST>\"}}\n\
             {{\"step_index\":1,\"source\":\"MODEL\",\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\",\"created_at\":\"{t1}\",\"model\":\"gemini-4-neon-high\",\"input_tokens\":500,\"cache_read_tokens\":100,\"output_tokens\":200,\"content\":\"Saved {joined_imgs}\"}}\n"
        );
        fs::write(logs_dir.join("transcript.jsonl"), agy_lines).unwrap();
        img_paths
    }

    fn seed_claude_session(paths: &HearthPaths, repo: &str, session_id: &str) {
        let repo_dir = paths.code_roots[0].join(repo);
        fs::create_dir_all(repo_dir.join(".git")).unwrap();
        let claude_proj = paths
            .claude_projects_dir
            .join(format!("D--code-{repo}"));
        fs::create_dir_all(&claude_proj).unwrap();

        let now = Utc::now();
        let t0 = (now - Duration::seconds(30)).to_rfc3339();
        let t1 = (now - Duration::seconds(4)).to_rfc3339();
        let cwd_escaped = repo_dir.to_string_lossy().replace('\\', "\\\\");
        let lines = format!(
            "{{\"type\":\"user\",\"sessionId\":\"{session_id}\",\"cwd\":\"{cwd_escaped}\",\"gitBranch\":\"main\",\"timestamp\":\"{t0}\",\"message\":{{\"role\":\"user\",\"content\":\"Audit {repo} module\"}}}}\n\
             {{\"type\":\"assistant\",\"sessionId\":\"{session_id}\",\"cwd\":\"{cwd_escaped}\",\"gitBranch\":\"main\",\"timestamp\":\"{t1}\",\"message\":{{\"role\":\"assistant\",\"model\":\"claude-opus-4-6\",\"stop_reason\":\"tool_use\",\"content\":[{{\"type\":\"tool_use\",\"name\":\"Read\"}}],\"usage\":{{\"input_tokens\":2000,\"output_tokens\":400,\"cache_read_input_tokens\":1000}}}}}}\n"
        );
        fs::write(claude_proj.join(format!("{session_id}.jsonl")), lines).unwrap();
    }

    #[test]
    fn initialize_negotiates_supported_and_unknown_protocol_versions() {
        let fix = setup_fixture();

        for (requested, expected) in [
            (Some("2024-11-05"), "2024-11-05"),
            (Some("2025-03-26"), "2025-03-26"),
            (Some("2099-12-31"), DEFAULT_PROTOCOL_VERSION),
            (None, DEFAULT_PROTOCOL_VERSION),
        ] {
            let params = match requested {
                Some(ver) => json!({ "protocolVersion": ver }),
                None => json!({}),
            };
            let resp = handle_request(
                &fix.paths,
                json!({
                    "jsonrpc": "2.0",
                    "id": format!("init-{}", requested.unwrap_or("none")),
                    "method": "initialize",
                    "params": params,
                }),
            )
            .expect("initialize must return a response");

            assert_eq!(resp["jsonrpc"], "2.0");
            assert!(resp.get("error").is_none());
            assert_eq!(resp["result"]["protocolVersion"], expected);
            assert_eq!(resp["result"]["serverInfo"]["name"], SERVER_NAME);
            assert_eq!(resp["result"]["serverInfo"]["version"], SERVER_VERSION);
            assert!(resp["result"]["capabilities"]["tools"].is_object());
        }
    }

    #[test]
    fn unknown_method_and_invalid_request_preserve_id_and_codes() {
        let fix = setup_fixture();

        // Unknown method with numeric id
        let r_num = handle_request(
            &fix.paths,
            json!({ "jsonrpc": "2.0", "id": 77, "method": "resources/list" }),
        )
        .expect("unknown method error response");
        assert_eq!(r_num["jsonrpc"], "2.0");
        assert_eq!(r_num["id"], 77);
        assert_eq!(r_num["error"]["code"], ERR_METHOD_NOT_FOUND);
        assert!(r_num["error"]["message"]
            .as_str()
            .unwrap()
            .contains("resources/list"));

        // Unknown method with string id
        let r_str = handle_request(
            &fix.paths,
            json!({ "jsonrpc": "2.0", "id": "req-abc", "method": "prompts/get" }),
        )
        .expect("unknown method error response");
        assert_eq!(r_str["id"], "req-abc");
        assert_eq!(r_str["error"]["code"], ERR_METHOD_NOT_FOUND);

        // Missing method preserves id with -32600
        let r_missing = handle_request(
            &fix.paths,
            json!({ "jsonrpc": "2.0", "id": "bad-req-1" }),
        )
        .expect("missing method error response");
        assert_eq!(r_missing["id"], "bad-req-1");
        assert_eq!(r_missing["error"]["code"], ERR_INVALID_REQUEST);

        // Missing id (implicit notification) yields None
        let notif = handle_request(
            &fix.paths,
            json!({ "jsonrpc": "2.0", "method": "ping" }),
        );
        assert!(notif.is_none());
    }

    #[test]
    fn parse_error_response_returns_jsonrpc_parse_error_payload() {
        let resp = parse_error_response("expected value at line 1 column 1");
        assert_eq!(resp["jsonrpc"], "2.0");
        assert!(resp["id"].is_null());
        assert!(resp.get("result").is_none());
        assert_eq!(resp["error"]["code"], ERR_PARSE);
        let msg = resp["error"]["message"].as_str().expect("error message");
        assert!(msg.starts_with("Parse error: "));
        assert!(msg.contains("expected value at line 1 column 1"));
    }

    #[test]
    fn tools_call_rejects_missing_name_bad_params_and_unknown_tool() {
        let fix = setup_fixture();

        // Missing `name` -> -32602 invalid params with preserved id
        let missing_name = handle_request(
            &fix.paths,
            json!({
                "jsonrpc": "2.0",
                "id": "call-no-name",
                "method": "tools/call",
                "params": { "arguments": {} }
            }),
        )
        .expect("missing name error");
        assert_eq!(missing_name["id"], "call-no-name");
        assert_eq!(missing_name["error"]["code"], ERR_INVALID_PARAMS);

        // Non-object `params` -> -32602 invalid params with preserved id
        let bad_params = handle_request(
            &fix.paths,
            json!({
                "jsonrpc": "2.0",
                "id": 19,
                "method": "tools/call",
                "params": "not-an-object"
            }),
        )
        .expect("bad params error");
        assert_eq!(bad_params["id"], 19);
        assert_eq!(bad_params["error"]["code"], ERR_INVALID_PARAMS);

        // Unknown tool name -> tool result with isError: true
        let (unknown_text, unknown_err) = call_tool(&fix.paths, "hearth_nonexistent", json!({}));
        assert!(unknown_err);
        assert!(unknown_text.contains("Unknown tool: hearth_nonexistent"));

        // Omitted `arguments` defaults to empty object and succeeds
        let no_args = handle_request(
            &fix.paths,
            json!({
                "jsonrpc": "2.0",
                "id": 20,
                "method": "tools/call",
                "params": { "name": "hearth_lock_status" }
            }),
        )
        .expect("omitted arguments response");
        assert_eq!(no_args["id"], 20);
        assert_eq!(no_args["result"]["isError"], false);
        assert!(no_args["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("FREE"));
    }

    #[test]
    fn hearth_claim_validates_required_fields_provider_and_aliases() {
        let fix = setup_fixture();

        // Invalid provider
        let (msg, err) = call_tool(
            &fix.paths,
            "hearth_claim",
            json!({
                "repo": "parrots",
                "area": "src",
                "provider": "bedrock",
                "purpose": "test"
            }),
        );
        assert!(err);
        assert!(msg.contains("Invalid provider"));

        // Empty / whitespace-only repo
        let (msg, err) = call_tool(
            &fix.paths,
            "hearth_claim",
            json!({
                "repo": "   ",
                "area": "src",
                "provider": "google",
                "purpose": "test"
            }),
        );
        assert!(err);
        assert!(msg.contains("'repo'"));

        // Missing each required field
        for (missing_key, payload) in [
            (
                "repo",
                json!({ "area": "src", "provider": "google", "purpose": "p" }),
            ),
            (
                "area",
                json!({ "repo": "parrots", "provider": "google", "purpose": "p" }),
            ),
            (
                "provider",
                json!({ "repo": "parrots", "area": "src", "purpose": "p" }),
            ),
            (
                "purpose",
                json!({ "repo": "parrots", "area": "src", "provider": "google" }),
            ),
        ] {
            let (msg, err) = call_tool(&fix.paths, "hearth_claim", payload);
            assert!(err, "expected error when missing {missing_key}");
            assert!(
                msg.contains(missing_key),
                "expected error '{msg}' to mention '{missing_key}'"
            );
        }

        // Non-string session_id
        let (msg, err) = call_tool(
            &fix.paths,
            "hearth_claim",
            json!({
                "repo": "parrots",
                "area": "src/a",
                "provider": "google",
                "purpose": "p",
                "session_id": 12345
            }),
        );
        assert!(err);
        assert!(msg.contains("'session_id'"));

        // Provider aliases (`agy`, `claude`) succeed
        let (t_agy, e_agy) = call_tool(
            &fix.paths,
            "hearth_claim",
            json!({
                "repo": "parrots",
                "area": "crates/render",
                "provider": "agy",
                "purpose": "lighting pass"
            }),
        );
        assert!(!e_agy, "{t_agy}");
        assert!(t_agy.contains("provider: GOOGLE"));

        std::thread::sleep(std::time::Duration::from_millis(3));
        let (t_cl, e_cl) = call_tool(
            &fix.paths,
            "hearth_claim",
            json!({
                "repo": "parrots",
                "area": "crates/audio",
                "provider": "claude",
                "purpose": "ambient bird calls"
            }),
        );
        assert!(!e_cl, "{t_cl}");
        assert!(t_cl.contains("provider: ANTHROPIC"));
    }

    #[test]
    fn hearth_unclaim_handles_nonexistent_empty_and_refuses_prefix_ids() {
        let fix = setup_fixture();

        // Nonexistent claim ID returns clean error result without crashing
        let (missing, missing_err) = call_tool(
            &fix.paths,
            "hearth_unclaim",
            json!({ "claim_id": "clm-does-not-exist" }),
        );
        assert!(missing_err);
        assert!(missing.contains("No active claim matching 'clm-does-not-exist'"));

        // Empty / missing claim_id
        let (empty, empty_err) = call_tool(&fix.paths, "hearth_unclaim", json!({ "claim_id": "  " }));
        assert!(empty_err);
        assert!(empty.contains("'claim_id'"));

        // Register a claim: a prefix of its id releases nothing, only the exact id does
        let (reg, reg_err) = call_tool(
            &fix.paths,
            "hearth_claim",
            json!({
                "repo": "parrots",
                "area": "src/sky.rs",
                "provider": "google",
                "purpose": "clouds"
            }),
        );
        assert!(!reg_err, "{reg}");
        let full_id = reg
            .split("Claim registered: ")
            .nth(1)
            .and_then(|rest| rest.split(' ').next())
            .expect("claim id");
        let prefix = &full_id[..full_id.len().min(6)];

        let (by_prefix, prefix_err) = call_tool(&fix.paths, "hearth_unclaim", json!({ "claim_id": prefix }));
        assert!(prefix_err, "{by_prefix}");
        assert!(by_prefix.contains("No active claim matching"));
        let (by_clm, clm_err) = call_tool(&fix.paths, "hearth_unclaim", json!({ "claim_id": "clm-" }));
        assert!(clm_err, "`clm-` must not remove every claim: {by_clm}");

        let (rel, rel_err) = call_tool(&fix.paths, "hearth_unclaim", json!({ "claim_id": full_id }));
        assert!(!rel_err, "{rel}");
        assert!(rel.contains("Released claim"));

        // Releasing again cleanly reports not found
        let (again, again_err) =
            call_tool(&fix.paths, "hearth_unclaim", json!({ "claim_id": full_id }));
        assert!(again_err);
        assert!(again.contains("No active claim matching"));
    }

    #[test]
    fn hearth_claims_supports_repo_filter_unfiltered_and_overlaps() {
        let fix = setup_fixture();

        // Empty state: unfiltered vs repo-filtered
        let (empty_all, err_all) = call_tool(&fix.paths, "hearth_claims", json!({}));
        assert!(!err_all);
        assert_eq!(empty_all, "No active claims.");

        let (empty_repo, err_repo) =
            call_tool(&fix.paths, "hearth_claims", json!({ "repo": "parrots" }));
        assert!(!err_repo);
        assert_eq!(empty_repo, "No active claims for repo 'parrots'.");

        // Invalid repo argument type
        let (bad_repo, bad_err) = call_tool(&fix.paths, "hearth_claims", json!({ "repo": 42 }));
        assert!(bad_err);
        assert!(bad_repo.contains("'repo'"));

        // Seed two overlapping claims in `parrots` and one unrelated claim in `lore`
        let (_, e1) = call_tool(
            &fix.paths,
            "hearth_claim",
            json!({
                "repo": "parrots",
                "area": "crates/world",
                "provider": "anthropic",
                "purpose": "terrain",
                "session_id": "cl-9999-zzzz"
            }),
        );
        assert!(!e1);
        std::thread::sleep(std::time::Duration::from_millis(3));
        let (_, e2) = call_tool(
            &fix.paths,
            "hearth_claim",
            json!({
                "repo": "parrots",
                "area": "crates/world/foliage.rs",
                "provider": "google",
                "purpose": "canopy"
            }),
        );
        assert!(!e2);
        std::thread::sleep(std::time::Duration::from_millis(3));
        let (_, e3) = call_tool(
            &fix.paths,
            "hearth_claim",
            json!({
                "repo": "lore",
                "area": "server/search",
                "provider": "anthropic",
                "purpose": "ranking tweak"
            }),
        );
        assert!(!e3);

        // Unfiltered returns all 3 claims plus the 1 overlap warning
        let (all_text, all_err) = call_tool(&fix.paths, "hearth_claims", json!({}));
        assert!(!all_err);
        assert!(all_text.contains("Active claims (3):"));
        assert!(all_text.contains("[session cl-9999-zzzz]"));
        assert!(all_text.contains("lore 'server/search'"));
        assert!(all_text.contains("OVERLAP WARNINGS (1):"));

        // Case-insensitive repo filter for `parrots` excludes `lore` and retains overlap
        let (parrots_text, parrots_err) =
            call_tool(&fix.paths, "hearth_claims", json!({ "repo": "PARROTS" }));
        assert!(!parrots_err);
        assert!(parrots_text.contains("Active claims (2):"));
        assert!(parrots_text.contains("OVERLAP WARNINGS (1):"));
        assert!(!parrots_text.contains("lore"));

        // Repo filter for `lore` shows 1 claim and no overlap warnings
        let (lore_text, lore_err) =
            call_tool(&fix.paths, "hearth_claims", json!({ "repo": "lore" }));
        assert!(!lore_err);
        assert!(lore_text.contains("Active claims (1):"));
        assert!(lore_text.contains("server/search"));
        assert!(!lore_text.contains("OVERLAP WARNINGS"));
        assert!(!lore_text.contains("parrots"));
    }

    #[test]
    fn hearth_status_shows_filtered_vs_unfiltered_with_lock_and_claims() {
        let fix = setup_fixture();
        seed_claude_session(&fix.paths, "lore", "cl-8888-lore");

        // Acquire active build lock with current live PID so it is not expired
        let pid = std::process::id();
        let (_, lock_err) = call_tool(
            &fix.paths,
            "hearth_lock_acquire",
            json!({
                "repo": "parrots",
                "command": "cargo clippy --all",
                "holder": "worker-alpha",
                "provider": "anthropic",
                "pid": pid
            }),
        );
        assert!(!lock_err);

        // Add overlapping claims in `parrots` and a claim in `lore`
        let (_, c1) = call_tool(
            &fix.paths,
            "hearth_claim",
            json!({
                "repo": "parrots",
                "area": "crates/world",
                "provider": "anthropic",
                "purpose": "wind"
            }),
        );
        assert!(!c1);
        std::thread::sleep(std::time::Duration::from_millis(3));
        let (_, c2) = call_tool(
            &fix.paths,
            "hearth_claim",
            json!({
                "repo": "parrots",
                "area": "crates/world/trees.rs",
                "provider": "google",
                "purpose": "bark"
            }),
        );
        assert!(!c2);
        std::thread::sleep(std::time::Duration::from_millis(3));
        let (_, c3) = call_tool(
            &fix.paths,
            "hearth_claim",
            json!({
                "repo": "lore",
                "area": "app/src",
                "provider": "google",
                "purpose": "ui polish"
            }),
        );
        assert!(!c3);

        // Unfiltered status shows both repos, held build lock, all 3 claims, and overlap warning
        let (unfiltered, u_err) = call_tool(&fix.paths, "hearth_status", json!({}));
        assert!(!u_err, "{unfiltered}");
        assert!(unfiltered.starts_with("Hearth Status\n"));
        assert!(unfiltered.contains("Build lock: HELD by worker-alpha (ANTHROPIC) on parrots"));
        assert!(unfiltered.contains("cargo clippy --all"));
        assert!(unfiltered.contains("* parrots "));
        assert!(unfiltered.contains("* lore "));
        assert!(unfiltered.contains("Claims (3):"));
        assert!(unfiltered.contains("OVERLAP WARNINGS (1):"));

        // Filtered by `lore` shows only lore sessions & claim, no parrots overlap
        let (lore_only, l_err) = call_tool(&fix.paths, "hearth_status", json!({ "repo": "lore" }));
        assert!(!l_err, "{lore_only}");
        assert!(lore_only.starts_with("Hearth Status (repo: lore)\n"));
        assert!(lore_only.contains("Build lock: HELD by worker-alpha"));
        assert!(lore_only.contains("* lore "));
        assert!(!lore_only.contains("* parrots "));
        assert!(lore_only.contains("Claims (1):"));
        assert!(lore_only.contains("app/src"));
        assert!(!lore_only.contains("OVERLAP WARNINGS"));

        // Filtered by unknown repo shows empty repos & claims
        let (none_text, n_err) =
            call_tool(&fix.paths, "hearth_status", json!({ "repo": "ghost-repo" }));
        assert!(!n_err, "{none_text}");
        assert!(none_text.contains("Repos: none with active sessions or claims."));
        assert!(none_text.contains("Claims: none"));

        // Non-string repo argument returns tool error
        let (bad_text, bad_err) = call_tool(&fix.paths, "hearth_status", json!({ "repo": true }));
        assert!(bad_err);
        assert!(bad_text.contains("'repo'"));
    }

    #[test]
    fn hearth_lock_lifecycle_with_custom_holder_provider_explicit_pid_and_free_release() {
        let fix = setup_fixture();
        let live_pid = std::process::id();

        // Releasing when already free succeeds cleanly without error
        let (rel_free, rel_free_err) = call_tool(&fix.paths, "hearth_lock_release", json!({}));
        assert!(!rel_free_err, "{rel_free}");
        assert!(rel_free.contains("already free"));

        // Acquire with custom holder, provider, and explicit live PID
        let (acq, acq_err) = call_tool(
            &fix.paths,
            "hearth_lock_acquire",
            json!({
                "repo": "hearth",
                "command": "cargo test --workspace",
                "holder": "ci-builder",
                "provider": "google",
                "pid": live_pid
            }),
        );
        assert!(!acq_err, "{acq}");
        assert!(acq.contains("Build lock ACQUIRED by ci-builder (GOOGLE)"));
        assert!(acq.contains("repo: hearth"));
        assert!(acq.contains("command: 'cargo test --workspace'"));
        assert!(acq.contains(&format!("pid: {live_pid}")));

        // Status reflects held lock with custom holder, provider, and PID
        let (status, status_err) = call_tool(&fix.paths, "hearth_lock_status", json!({}));
        assert!(!status_err, "{status}");
        assert!(status.contains("Build lock is HELD by ci-builder (GOOGLE)"));
        assert!(status.contains(&format!("pid: {live_pid}")));

        // Second acquire rejects with conflict naming original holder and PID
        let (conflict, conflict_err) = call_tool(
            &fix.paths,
            "hearth_lock_acquire",
            json!({
                "repo": "lore",
                "command": "forge test",
                "holder": "other-agent",
                "provider": "anthropic",
                "pid": 0
            }),
        );
        assert!(conflict_err);
        assert!(conflict.contains("Build lock CONFLICT"));
        assert!(conflict.contains("ci-builder (GOOGLE)"));
        assert!(conflict.contains(&format!("pid: {live_pid}")));

        // Release when held succeeds
        let (rel_held, rel_held_err) = call_tool(&fix.paths, "hearth_lock_release", json!({}));
        assert!(!rel_held_err, "{rel_held}");
        assert!(rel_held.contains("RELEASED"));

        // Release again reports already free
        let (rel_again, rel_again_err) = call_tool(&fix.paths, "hearth_lock_release", json!({}));
        assert!(!rel_again_err, "{rel_again}");
        assert!(rel_again.contains("already free"));
    }

    #[test]
    fn hearth_lock_acquire_validates_arguments_and_default_holder() {
        let fix = setup_fixture();

        // Missing repo / empty command / invalid provider / bad pid / bad holder
        let cases = [
            json!({ "command": "cargo test" }),
            json!({ "repo": "hearth", "command": "   " }),
            json!({ "repo": "hearth", "command": "cargo test", "provider": "invalid" }),
            json!({ "repo": "hearth", "command": "cargo test", "pid": -1 }),
            json!({ "repo": "hearth", "command": "cargo test", "pid": "not-a-pid" }),
            json!({ "repo": "hearth", "command": "cargo test", "pid": 5_000_000_000u64 }),
            json!({ "repo": "hearth", "command": "cargo test", "holder": 123 }),
        ];
        for args in cases {
            let (msg, is_err) = call_tool(&fix.paths, "hearth_lock_acquire", args.clone());
            assert!(is_err, "expected validation error for {args}, got: {msg}");
        }

        // Default holder with no provider -> "mcp-client" (NONE) and pid 0
        let (t1, e1) = call_tool(
            &fix.paths,
            "hearth_lock_acquire",
            json!({ "repo": "hearth", "command": "cargo check" }),
        );
        assert!(!e1, "{t1}");
        assert!(t1.contains("by mcp-client (NONE)"));
        assert!(t1.contains("pid: 0"));
        call_tool(&fix.paths, "hearth_lock_release", json!({}));

        // Default holder with provider -> provider CLI name ("claude")
        let (t2, e2) = call_tool(
            &fix.paths,
            "hearth_lock_acquire",
            json!({ "repo": "hearth", "command": "cargo check", "provider": "anthropic" }),
        );
        assert!(!e2, "{t2}");
        assert!(t2.contains("by claude (ANTHROPIC)"));
    }

    #[test]
    fn hearth_gallery_handles_limit_clamping_validation_and_jpg_plus_png() {
        let fix = setup_fixture();
        let added = seed_agy_session_with_images(
            &fix.paths,
            "parrots",
            "agy-2222-gallery",
            &["canopy_ref.jpg", "foliage_pass.png"],
        );
        assert_eq!(added.len(), 2);

        // Invalid limits: 0, negative, non-integer, and invalid repo type
        let (z_msg, z_err) = call_tool(&fix.paths, "hearth_gallery", json!({ "limit": 0 }));
        assert!(z_err);
        assert!(z_msg.contains("positive integer"));

        let (neg_msg, neg_err) = call_tool(&fix.paths, "hearth_gallery", json!({ "limit": -5 }));
        assert!(neg_err);
        assert!(neg_msg.contains("positive integer"));

        let (str_msg, str_err) =
            call_tool(&fix.paths, "hearth_gallery", json!({ "limit": "many" }));
        assert!(str_err);
        assert!(str_msg.contains("must be an integer"));

        let (bad_repo, bad_repo_err) =
            call_tool(&fix.paths, "hearth_gallery", json!({ "repo": 999 }));
        assert!(bad_repo_err);
        assert!(bad_repo.contains("'repo'"));

        // Large limit (9999) clamps cleanly to max 100 and returns all .png + .jpg items
        let (all_imgs, all_err) = call_tool(
            &fix.paths,
            "hearth_gallery",
            json!({ "repo": "parrots", "limit": 9999 }),
        );
        assert!(!all_err, "{all_imgs}");
        assert!(all_imgs.contains("Gallery (3 image(s)):"));
        assert!(all_imgs.contains("hero_tree.png"));
        assert!(all_imgs.contains("canopy_ref.jpg"));
        assert!(all_imgs.contains("foliage_pass.png"));

        // Tight limit=1 caps output to exactly 1 image
        let (one_img, one_err) = call_tool(
            &fix.paths,
            "hearth_gallery",
            json!({ "repo": "parrots", "limit": 1 }),
        );
        assert!(!one_err, "{one_img}");
        assert!(one_img.contains("Gallery (1 image(s)):"));

        // Repo filter with no matches returns clean non-error empty message
        let (none_msg, none_err) = call_tool(
            &fix.paths,
            "hearth_gallery",
            json!({ "repo": "unmatched-repo" }),
        );
        assert!(!none_err, "{none_msg}");
        assert_eq!(none_msg, "No gallery images found for repo 'unmatched-repo'.");
    }

    #[test]
    fn hearth_handoff_context_matches_prefix_and_full_id_with_png_and_jpg() {
        let fix = setup_fixture();
        let full_session_id = "agy-3333-cccc-dddd";
        let short_prefix = "agy-3333";
        let imgs = seed_agy_session_with_images(
            &fix.paths,
            "parrots",
            full_session_id,
            &["render_day.png", "render_dusk.jpg"],
        );

        // Match by 8-char short prefix
        let (by_prefix, prefix_err) = call_tool(
            &fix.paths,
            "hearth_handoff_context",
            json!({
                "session_id": short_prefix,
                "instruction": "Compare day PNG and dusk JPG lighting"
            }),
        );
        assert!(!prefix_err, "{by_prefix}");
        assert!(by_prefix.contains("Google (Antigravity)"));
        assert!(by_prefix.contains("render_day.png"));
        assert!(by_prefix.contains("render_dusk.jpg"));
        assert!(by_prefix.contains(&imgs[0].display().to_string()));
        assert!(by_prefix.contains(&imgs[1].display().to_string()));
        assert!(by_prefix.contains("Compare day PNG and dusk JPG lighting"));

        // Match by full session ID produces the same handoff prompt
        let (by_full, full_err) = call_tool(
            &fix.paths,
            "hearth_handoff_context",
            json!({
                "session_id": full_session_id,
                "instruction": "Compare day PNG and dusk JPG lighting"
            }),
        );
        assert!(!full_err, "{by_full}");
        assert_eq!(by_prefix, by_full);

        // Missing required arguments
        let (m1, e1) = call_tool(
            &fix.paths,
            "hearth_handoff_context",
            json!({ "instruction": "only instruction" }),
        );
        assert!(e1);
        assert!(m1.contains("'session_id'"));

        let (m2, e2) = call_tool(
            &fix.paths,
            "hearth_handoff_context",
            json!({ "session_id": short_prefix, "instruction": "   " }),
        );
        assert!(e2);
        assert!(m2.contains("'instruction'"));

        // Nonexistent ID includes recent sessions hint
        let (miss, miss_err) = call_tool(
            &fix.paths,
            "hearth_handoff_context",
            json!({ "session_id": "unknown-999", "instruction": "noop" }),
        );
        assert!(miss_err);
        assert!(miss.contains("not found"));
        assert!(miss.contains("Recent sessions:"));
    }

    #[test]
    fn process_stream_handles_multi_message_stdio_roundtrip_and_framing() {
        let fix = setup_fixture();

        let input = [
            "   ",
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{}}}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"hearth_lock_status","arguments":{}}}"#,
            "{not valid json at all",
            r#"{"jsonrpc":"2.0","id":"final-ping","method":"ping"}"#,
            "",
        ]
        .join("\n");

        let mut output: Vec<u8> = Vec::new();
        process_stream(&fix.paths, Cursor::new(input.as_bytes()), &mut output);

        let raw_out = String::from_utf8(output).expect("valid utf-8 stdout");
        let lines: Vec<&str> = raw_out.lines().collect();
        // 6 non-empty input lines minus 1 notification = 5 response lines
        assert_eq!(
            lines.len(),
            5,
            "expected exactly 5 response lines, got:\n{raw_out}"
        );

        let resps: Vec<Value> = lines
            .iter()
            .map(|l| serde_json::from_str(l).expect("valid json-rpc line"))
            .collect();

        // 1. initialize
        assert_eq!(resps[0]["jsonrpc"], "2.0");
        assert_eq!(resps[0]["id"], 1);
        assert_eq!(resps[0]["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(resps[0]["result"]["serverInfo"]["name"], SERVER_NAME);

        // 2. tools/list (notifications/initialized produced no line)
        assert_eq!(resps[1]["id"], 2);
        assert_eq!(resps[1]["result"]["tools"].as_array().unwrap().len(), 14, "9 hearth tools and 5 Anvil tools");

        // 3. tools/call -> hearth_lock_status
        assert_eq!(resps[2]["id"], 3);
        assert_eq!(resps[2]["result"]["isError"], false);
        assert!(resps[2]["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Build lock is FREE."));

        // 4. invalid JSON line -> -32700 parse error
        assert!(resps[3]["id"].is_null());
        assert_eq!(resps[3]["error"]["code"], ERR_PARSE);
        assert!(resps[3]["error"]["message"]
            .as_str()
            .unwrap()
            .starts_with("Parse error: "));

        // 5. ping
        assert_eq!(resps[4]["id"], "final-ping");
        assert_eq!(resps[4]["result"], json!({}));
    }
}
