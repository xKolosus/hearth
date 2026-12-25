mod schema;
mod tools;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_core;
#[cfg(test)]
mod tests_protocol;
#[cfg(test)]
mod tests_quota_report;
#[cfg(test)]
mod tests_read;
#[cfg(test)]
mod tests_route;

use crate::wait_tool::Waits;
use hearth_core::{HearthPaths, Provider};
use serde_json::{json, Map, Value};
use std::io::{BufRead, Write};
use std::sync::atomic::Ordering;
use std::sync::Mutex;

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
/// JSON-RPC `-32700` parse errors on malformed lines. Requests are answered one after another, but for `hearth_wait`,
/// which can take minutes: each has a thread of its own, and gets no answer once the client called it off or left.
pub fn process_stream<R: BufRead, W: Write + Send>(paths: &HearthPaths, reader: R, writer: W) {
    let writer = Mutex::new(writer);
    let waits = Waits::default();
    std::thread::scope(|scope| {
        for line in reader.lines() {
            let Ok(raw) = line else {
                break;
            };
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }

            let response = match serde_json::from_str::<Value>(trimmed) {
                Ok(value) if Waits::starts_one(&value) => {
                    let id = value["id"].clone();
                    let off = waits.begin(&id);
                    let (waits, writer) = (&waits, &writer);
                    scope.spawn(move || {
                        let stopped = || off.load(Ordering::SeqCst);
                        let response = handle_request_until(paths, value, &stopped);
                        if !stopped() {
                            write_response(writer, response);
                        }
                        waits.end(&id);
                    });
                    None
                }
                Ok(value) => {
                    waits.heed(&value);
                    handle_request(paths, value)
                }
                Err(err) => Some(parse_error_response(&err.to_string())),
            };

            if !write_response(&writer, response) {
                break;
            }
        }
        waits.end_all();
    });
}

/// Writes a response as one line, if there is one; false when the client no longer reads.
fn write_response<W: Write>(writer: &Mutex<W>, response: Option<Value>) -> bool {
    let Some(line) = response.and_then(|r| serde_json::to_string(&r).ok()) else { return true };
    let mut writer = writer.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    writeln!(writer, "{line}").and_then(|()| writer.flush()).is_ok()
}

/// Pure JSON-RPC 2.0 / MCP request dispatcher.
/// Returns `None` for notifications (no response should be written to stdout).
pub fn handle_request(paths: &HearthPaths, request: Value) -> Option<Value> {
    handle_request_until(paths, request, &|| false)
}

/// [`handle_request`]; a wait ends early when `stopped` says so.
fn handle_request_until(paths: &HearthPaths, request: Value, stopped: &dyn Fn() -> bool) -> Option<Value> {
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
        "tools/call" => Some(handle_tools_call(paths, id, &params, stopped)),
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

/// Clients show this to the agent when it connects: a tool nobody knows of is never called.
const INSTRUCTIONS: &str = "For work of three steps or more, show the person your plan with hearth_plan, unless you already keep one with a plan or todo tool of your own. To talk with another session: hearth_agents lists them, hearth_send_message writes, hearth_wait brings the answer.";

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
        },
        "instructions": INSTRUCTIONS
    })
}

fn handle_tools_list() -> Value {
    schema::tool_definitions()
}

fn handle_tools_call(paths: &HearthPaths, id: Value, params: &Value, stopped: &dyn Fn() -> bool) -> Value {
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
        "hearth_status" => tools::tool_status(paths, args),
        "hearth_claim" => tools::tool_claim(paths, args),
        "hearth_unclaim" => tools::tool_unclaim(paths, args),
        "hearth_claims" => tools::tool_claims(paths, args),
        "hearth_lock_status" => tools::tool_lock_status(paths),
        "hearth_lock_acquire" => tools::tool_lock_acquire(paths, args),
        "hearth_lock_release" => tools::tool_lock_release(paths),
        "hearth_handoff_context" => tools::tool_handoff_context(paths, args),
        "hearth_gallery" => tools::tool_gallery(paths, args),
        "hearth_route_pick" => tools::tool_route_pick(paths, args),
        "hearth_artifacts" => tools::tool_artifacts(paths, args),
        other => match crate::anvil_tools::call(paths, other, args)
            .or_else(|| crate::read_tools::call(paths, other, args))
            .or_else(|| crate::quota_report::call(paths, other, args))
            .or_else(|| crate::plan_tool::call(other, args))
            .or_else(|| crate::wait_tool::call(paths, other, args, stopped))
        {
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

/// The provider names the tools take: the built-in ones, then the platforms added in Settings.
pub(crate) fn provider_slugs() -> Vec<&'static str> {
    let mut all = vec!["agy", "claude", "opencode", "openrouter", "mistral", "groq", "google-api", "vercel"];
    let config = hearth_core::HearthConfig::load(&hearth_core::HearthPaths::discover());
    all.extend(config.platforms.iter().filter_map(|p| Some(p.provider()?.cli_name())));
    all
}

fn parse_provider(raw: &str) -> Result<Provider, String> {
    let trimmed = raw.trim();
    Provider::parse_cli(trimmed).ok_or_else(|| {
        format!(
            "Invalid provider '{trimmed}': expected one of agy, claude, opencode, openrouter, mistral, groq, google-api, vercel, or a platform added in Settings (api-its-name)."
        )
    })
}

pub(crate) fn opt_provider(args: &Map<String, Value>, key: &str) -> Result<Option<Provider>, String> {
    match opt_str(args, key)? {
        None => Ok(None),
        Some(s) => parse_provider(s).map(Some),
    }
}
