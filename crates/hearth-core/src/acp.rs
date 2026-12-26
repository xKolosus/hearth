//! Agent Client Protocol (ACP v1) stdio JSON-RPC 2.0 client for Antigravity (`agy acp --stdio`).
//!
//! Gives Hearth a structured, low-latency, streaming transport beside CLI print-mode:
//! - `initialize` handshake reporting server version & capabilities (`loadSession`, `resume`, `turnUsage`).
//! - `session/list` to read authoritative conversation titles, workspaces, and timestamps (0 tokens).
//! - Pure streaming `session/update` parser mapping ACP notifications (`agent_message_chunk`,
//!   `tool_call`, `tool_call_update`, `usage_update`) into Hearth's unified `RunEvent` stream.
//! - Fail-closed `session/request_permission` responder: never escalates permissions silently.

use crate::model::{hide_console_window, normalize_model_name, SessionStatus, TokenUsage};
use crate::run_mode::RunMode;
use crate::runner::RunEvent;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcpServerInfo {
    pub protocol_version: u32,
    pub name: String,
    pub version: String,
    pub supports_load_session: bool,
    pub supports_resume: bool,
    pub supports_turn_usage: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcpSessionSummary {
    pub session_id: String,
    pub cwd: Option<String>,
    pub title: String,
    pub updated_at: Option<String>,
}

/// Parsed ACP `session/update` notification payload.
#[derive(Debug, Clone, PartialEq)]
pub enum AcpUpdate {
    SessionId(String),
    Model(String),
    TextDelta(String),
    ToolCall { name: String, title: Option<String> },
    Usage(TokenUsage),
    Other,
}

/// A live `agy acp --stdio` child process speaking JSON-RPC 2.0 NDJSON.
pub struct AcpClient {
    child: Child,
    stdin: ChildStdin,
    reader: BufReader<ChildStdout>,
    next_id: u64,
    pub server_info: AcpServerInfo,
}

impl AcpClient {
    /// Spawns `agy acp --stdio` and completes the protocol v1 `initialize` handshake.
    pub fn connect(bin_override: Option<&str>) -> Result<Self, String> {
        let bin = bin_override
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| crate::config::assistant_binary(crate::model::Provider::Google));

        let mut cmd = Command::new(&bin);
        crate::model::ignore_programs_in_folder(&mut cmd);
        cmd.args(["acp", "--stdio"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        hide_console_window(&mut cmd);

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("failed to launch {bin} acp --stdio: {e}"))?;
        let stdin = child.stdin.take().ok_or("missing ACP stdin pipe")?;
        let stdout = child.stdout.take().ok_or("missing ACP stdout pipe")?;

        let mut client = Self {
            child,
            stdin,
            reader: BufReader::new(stdout),
            next_id: 1,
            server_info: AcpServerInfo {
                protocol_version: 1,
                name: String::new(),
                version: String::new(),
                supports_load_session: false,
                supports_resume: false,
                supports_turn_usage: false,
            },
        };

        let init_result = client.call(
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientCapabilities": {},
                "clientInfo": {
                    "name": "hearth",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }),
        )?;
        client.server_info = parse_initialize_result(&init_result)?;
        Ok(client)
    }

    /// Sends one JSON-RPC 2.0 request and waits for the matching response ID.
    pub fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let req = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        self.write_json(&req)
            .map_err(|e| format!("write ACP request '{method}': {e}"))?;

        let deadline = Instant::now() + Duration::from_secs(15);
        let mut buf = String::new();
        loop {
            if Instant::now() > deadline {
                return Err(format!("ACP '{method}' timed out"));
            }
            buf.clear();
            let n = self
                .reader
                .read_line(&mut buf)
                .map_err(|e| format!("read ACP response '{method}': {e}"))?;
            if n == 0 {
                return Err(format!("ACP server closed stream during '{method}'"));
            }
            let trimmed = buf.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
                continue;
            };
            if v.get("id").and_then(|x| x.as_u64()) == Some(id) {
                if let Some(err) = v.get("error") {
                    let msg = err
                        .get("message")
                        .and_then(|x| x.as_str())
                        .unwrap_or("unknown ACP error");
                    return Err(format!("ACP '{method}' error: {msg}"));
                }
                return Ok(v.get("result").cloned().unwrap_or(Value::Null));
            }
        }
    }

    fn write_json(&mut self, value: &Value) -> std::io::Result<()> {
        let line = serde_json::to_string(value)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        writeln!(self.stdin, "{line}").and_then(|_| self.stdin.flush())
    }

    /// Creates or resumes an ACP session and streams one `session/prompt` turn into `tx`.
    /// Returns `(session_id, accumulated_text)`.
    #[allow(clippy::too_many_arguments)]
    pub fn prompt_turn(
        &mut self,
        session_id: Option<&str>,
        cwd: &Path,
        prompt: &str,
        mode: RunMode,
        skip_permissions: bool,
        control: &crate::run_control::RunControl,
        tx: &std::sync::mpsc::Sender<RunEvent>,
    ) -> Result<(String, String), String> {
        let cwd_str = cwd.to_string_lossy().to_string();
        let sid = if let Some(existing) = session_id.map(str::trim).filter(|s| !s.is_empty()) {
            let params = json!({ "sessionId": existing, "cwd": cwd_str });
            let res = if self.server_info.supports_resume {
                match self.call("session/resume", params.clone()) {
                    Ok(v) => v,
                    Err(e) if self.server_info.supports_load_session => {
                        self.call("session/load", params).map_err(|_| e)?
                    }
                    Err(e) => return Err(e),
                }
            } else {
                self.call("session/load", params)?
            };
            res.get("sessionId")
                .or_else(|| res.get("session_id"))
                .and_then(|x| x.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or(existing)
                .to_string()
        } else {
            let res = self.call("session/new", json!({ "cwd": cwd_str }))?;
            res.get("sessionId")
                .or_else(|| res.get("session_id"))
                .and_then(|x| x.as_str())
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .ok_or_else(|| "ACP 'session/new' did not return a sessionId".to_string())?
        };
        let _ = tx.send(RunEvent::SessionKnown(sid.clone()));

        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let req = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "session/prompt",
            "params": {
                "sessionId": sid,
                "prompt": [{ "type": "text", "text": prompt }]
            }
        });
        self.write_json(&req)
            .map_err(|e| format!("write ACP request 'session/prompt': {e}"))?;

        let mut accumulated = String::new();
        let mut buf = String::new();
        loop {
            if control.is_stop_requested() {
                let _ = self.cancel_session(&sid);
                return Ok((sid, accumulated));
            }
            buf.clear();
            let n = self
                .reader
                .read_line(&mut buf)
                .map_err(|e| format!("read ACP stream 'session/prompt': {e}"))?;
            if n == 0 {
                return Err("ACP server closed stream during 'session/prompt'".into());
            }
            let Ok(v) = serde_json::from_str::<Value>(buf.trim()) else {
                continue;
            };
            match dispatch_prompt_message(&v, id, mode, skip_permissions, &mut accumulated, tx) {
                PromptStep::Continue => {}
                PromptStep::Respond(resp) => {
                    self.write_json(&resp)
                        .map_err(|e| format!("write ACP permission response: {e}"))?;
                }
                PromptStep::Done => return Ok((sid, accumulated)),
                PromptStep::Failed(err) => return Err(err),
            }
        }
    }

    /// Queries authoritative session titles & workspaces via ACP `session/list` (0 tokens).
    pub fn list_sessions(&mut self, cwd: Option<&Path>) -> Result<Vec<AcpSessionSummary>, String> {
        let params = match cwd {
            Some(dir) => json!({ "cwd": dir.to_string_lossy() }),
            None => json!({}),
        };
        let result = self.call("session/list", params)?;
        Ok(parse_session_list(&result))
    }

    /// Sends a graceful `session/cancel` notification for an active ACP session.
    pub fn cancel_session(&mut self, session_id: &str) -> Result<(), String> {
        let notif = json!({
            "jsonrpc": "2.0",
            "method": "session/cancel",
            "params": { "sessionId": session_id }
        });
        self.write_json(&notif)
            .map_err(|e| format!("ACP cancel failed: {e}"))
    }
}

impl Drop for AcpClient {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Quick read-only health check for `agy acp --stdio` returning server info & version.
pub fn probe_acp_server(bin_override: Option<&str>) -> Result<AcpServerInfo, String> {
    let client = AcpClient::connect(bin_override)?;
    Ok(client.server_info.clone())
}

pub fn parse_initialize_result(result: &Value) -> Result<AcpServerInfo, String> {
    let protocol_version = result
        .get("protocolVersion")
        .and_then(|x| x.as_u64())
        .unwrap_or(1) as u32;
    let info = result.get("agentInfo").unwrap_or(&Value::Null);
    let name = info
        .get("name")
        .and_then(|x| x.as_str())
        .unwrap_or("ACP Server")
        .to_string();
    let version = info
        .get("version")
        .and_then(|x| x.as_str())
        .unwrap_or("unknown")
        .to_string();
    let caps = result.get("agentCapabilities").unwrap_or(&Value::Null);
    let supports_load_session = caps
        .get("loadSession")
        .or_else(|| caps.get("load_session"))
        .and_then(|x| x.as_bool())
        .unwrap_or(false);
    let supports_resume = caps
        .pointer("/sessionCapabilities/resume")
        .or_else(|| caps.pointer("/session_capabilities/resume"))
        .is_some();
    let supports_turn_usage = caps
        .pointer("/_meta/antigravity/turnUsage")
        .and_then(|x| x.as_bool())
        .unwrap_or(false);
    Ok(AcpServerInfo {
        protocol_version,
        name,
        version,
        supports_load_session,
        supports_resume,
        supports_turn_usage,
    })
}

pub fn parse_session_list(result: &Value) -> Vec<AcpSessionSummary> {
    let Some(arr) = result.get("sessions").and_then(|x| x.as_array()) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|item| {
            let sid = item
                .get("sessionId")
                .or_else(|| item.get("session_id"))
                .and_then(|x| x.as_str())?
                .to_string();
            if sid.is_empty() {
                return None;
            }
            let cwd = item
                .get("cwd")
                .and_then(|x| x.as_str())
                .map(|s| normalize_acp_cwd(s));
            let title = item
                .get("title")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            let updated_at = item
                .get("updatedAt")
                .or_else(|| item.get("updated_at"))
                .and_then(|x| x.as_str())
                .map(str::to_string);
            Some(AcpSessionSummary {
                session_id: sid,
                cwd,
                title,
                updated_at,
            })
        })
        .collect()
}

fn normalize_acp_cwd(raw: &str) -> String {
    // ACP on Windows may report `/D:/code/hearth`; normalize to `D:\code\hearth`.
    let trimmed = raw.trim();
    if cfg!(windows) {
        let stripped = trimmed.strip_prefix('/').unwrap_or(trimmed);
        if stripped.len() >= 2
            && stripped.as_bytes()[0].is_ascii_alphabetic()
            && stripped.as_bytes()[1] == b':'
        {
            return stripped.replace('/', "\\");
        }
    }
    trimmed.to_string()
}

/// Parses an ACP `session/update` notification JSON-RPC envelope into typed updates.
pub fn parse_session_update(notification: &Value) -> Vec<AcpUpdate> {
    let mut out = Vec::new();
    let Some(params) = notification.get("params") else {
        return out;
    };
    if let Some(sid) = params
        .get("sessionId")
        .or_else(|| params.get("session_id"))
        .and_then(|x| x.as_str())
    {
        if !sid.is_empty() {
            out.push(AcpUpdate::SessionId(sid.to_string()));
        }
    }
    let Some(update) = params.get("update") else {
        return out;
    };
    if let Some(m) = update.get("model").and_then(|x| x.as_str()) {
        if !m.is_empty() {
            out.push(AcpUpdate::Model(normalize_model_name(m)));
        }
    }
    let kind = update
        .get("sessionUpdate")
        .or_else(|| update.get("type"))
        .and_then(|x| x.as_str())
        .unwrap_or("");
    match kind {
        "agent_message_chunk" => {
            if let Some(text) = update
                .pointer("/content/text")
                .or_else(|| update.get("text"))
                .and_then(|x| x.as_str())
            {
                if !text.is_empty() {
                    out.push(AcpUpdate::TextDelta(text.to_string()));
                }
            }
        }
        "tool_call" | "tool_call_update" => {
            let name = update
                .get("title")
                .or_else(|| update.get("name"))
                .or_else(|| update.get("kind"))
                .and_then(|x| x.as_str())
                .unwrap_or("tool")
                .to_string();
            let title = update
                .get("title")
                .and_then(|x| x.as_str())
                .map(str::to_string);
            out.push(AcpUpdate::ToolCall { name, title });
        }
        "usage_update" => {
            if let Some(u) = update.get("usage").or(Some(update)) {
                let parsed = TokenUsage {
                    input: u.get("inputTokens").or_else(|| u.get("input_tokens")).and_then(|x| x.as_u64()).unwrap_or(0),
                    output: u.get("outputTokens").or_else(|| u.get("output_tokens")).and_then(|x| x.as_u64()).unwrap_or(0),
                    thinking: u.get("thoughtTokens").or_else(|| u.get("thinking_tokens")).and_then(|x| x.as_u64()).unwrap_or(0),
                    cache_read: u.get("cachedReadTokens").or_else(|| u.get("cache_read_tokens")).and_then(|x| x.as_u64()).unwrap_or(0),
                    cache_creation: u.get("cachedWriteTokens").or_else(|| u.get("cache_creation_tokens")).and_then(|x| x.as_u64()).unwrap_or(0),
                };
                if parsed.total() > 0 {
                    out.push(AcpUpdate::Usage(parsed));
                }
            }
        }
        _ => out.push(AcpUpdate::Other),
    }
    out
}

/// Converts a parsed `AcpUpdate` into Hearth's unified `RunEvent` stream.
pub fn update_to_run_events(update: &AcpUpdate) -> Vec<RunEvent> {
    match update {
        AcpUpdate::SessionId(sid) => vec![RunEvent::SessionKnown(sid.clone())],
        AcpUpdate::Model(m) => vec![RunEvent::Model(m.clone())],
        AcpUpdate::TextDelta(t) => vec![RunEvent::Delta(t.clone())],
        AcpUpdate::ToolCall { name, .. } => vec![
            RunEvent::Tool(name.clone()),
            RunEvent::Status(SessionStatus::ToolUse(name.clone())),
        ],
        AcpUpdate::Usage(_) | AcpUpdate::Other => Vec::new(),
    }
}

/// Fail-closed response builder for ACP `session/request_permission`.
/// Never approves unless `skip_permissions` is explicitly enabled AND `mode` permits edits.
pub fn permission_response(
    request_id: Value,
    options: &[Value],
    mode: RunMode,
    skip_permissions: bool,
) -> Value {
    if skip_permissions && mode.allows_skip_permissions() {
        if let Some(opt_id) = options
            .iter()
            .find(|o| {
                matches!(
                    o.get("kind").and_then(|k| k.as_str()),
                    Some("allow_once") | Some("allow_always")
                )
            })
            .and_then(|o| o.get("optionId").and_then(|x| x.as_str()))
        {
            return json!({
                "jsonrpc": "2.0",
                "id": request_id,
                "result": {
                    "outcome": { "outcome": "selected", "optionId": opt_id }
                }
            });
        }
    }
    // Fail-closed: cancel/reject when in Plan mode or when auto-approve is off.
    if let Some(opt_id) = options
        .iter()
        .find(|o| {
            matches!(
                o.get("kind").and_then(|k| k.as_str()),
                Some("reject_once") | Some("reject_always")
            )
        })
        .and_then(|o| o.get("optionId").and_then(|x| x.as_str()))
    {
        json!({
            "jsonrpc": "2.0",
            "id": request_id,
            "result": {
                "outcome": { "outcome": "selected", "optionId": opt_id }
            }
        })
    } else {
        json!({
            "jsonrpc": "2.0",
            "id": request_id,
            "result": {
                "outcome": { "outcome": "cancelled" }
            }
        })
    }
}

enum PromptStep {
    Continue,
    Respond(Value),
    Done,
    Failed(String),
}

fn dispatch_prompt_message(
    v: &Value,
    prompt_id: u64,
    mode: RunMode,
    skip_permissions: bool,
    accumulated: &mut String,
    tx: &std::sync::mpsc::Sender<RunEvent>,
) -> PromptStep {
    if v.get("id").and_then(|x| x.as_u64()) == Some(prompt_id) && v.get("method").is_none() {
        if let Some(err) = v.get("error") {
            let msg = err.get("message").and_then(|x| x.as_str()).unwrap_or("unknown ACP error");
            let friendly = crate::runner::classify_run_error(msg, None)
                .unwrap_or_else(|| format!("ACP 'session/prompt' error: {msg}"));
            return PromptStep::Failed(friendly);
        }
        return PromptStep::Done;
    }
    match v.get("method").and_then(|x| x.as_str()) {
        Some("session/update") => {
            for upd in parse_session_update(v) {
                if let AcpUpdate::TextDelta(ref t) = upd {
                    accumulated.push_str(t);
                }
                for ev in update_to_run_events(&upd) {
                    let _ = tx.send(ev);
                }
            }
            PromptStep::Continue
        }
        Some("session/request_permission") => {
            let Some(req_id) = v.get("id").cloned() else {
                return PromptStep::Continue;
            };
            let opts = v.pointer("/params/options").and_then(|x| x.as_array()).map(Vec::as_slice).unwrap_or(&[]);
            PromptStep::Respond(permission_response(req_id, opts, mode, skip_permissions))
        }
        _ => PromptStep::Continue,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_antigravity_acp_initialize_and_session_list() {
        let init = json!({
            "protocolVersion": 1,
            "agentCapabilities": {
                "loadSession": true,
                "sessionCapabilities": { "resume": {}, "list": {} },
                "_meta": { "antigravity": { "turnUsage": true } }
            },
            "agentInfo": { "name": "Antigravity ACP Server", "version": "1.5.30" }
        });
        let info = parse_initialize_result(&init).unwrap();
        assert_eq!(info.protocol_version, 1);
        assert_eq!(info.name, "Antigravity ACP Server");
        assert_eq!(info.version, "1.5.30");
        assert!(info.supports_load_session);
        assert!(info.supports_resume);
        assert!(info.supports_turn_usage);

        let list = json!({
            "sessions": [{
                "sessionId": "a3ea2d32-4f48-41c9-84d4-047ef816f03d",
                "cwd": "/D:/code/hearth",
                "title": "Hearth and Neon QA and Debugging",
                "updatedAt": "2026-12-18T20:43:26Z"
            }]
        });
        let sessions = parse_session_list(&list);
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].title, "Hearth and Neon QA and Debugging");
        if cfg!(windows) {
            assert_eq!(sessions[0].cwd.as_deref(), Some(r"D:\code\hearth"));
        }
    }

    #[test]
    fn maps_acp_streaming_updates_to_run_events() {
        let notif = json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "sid-acp-1",
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": { "type": "text", "text": "Hello from ACP" }
                }
            }
        });
        let updates = parse_session_update(&notif);
        assert!(updates.contains(&AcpUpdate::SessionId("sid-acp-1".into())));
        assert!(updates.contains(&AcpUpdate::TextDelta("Hello from ACP".into())));
        let events: Vec<RunEvent> = updates.iter().flat_map(update_to_run_events).collect();
        assert!(events.iter().any(|e| matches!(e, RunEvent::Delta(t) if t == "Hello from ACP")));
    }

    #[test]
    fn permission_response_is_fail_closed_in_plan_mode() {
        let opts = vec![
            json!({"optionId": "allow-1", "kind": "allow_once"}),
            json!({"optionId": "deny-1", "kind": "reject_once"}),
        ];
        // Even if skip_permissions=true, Plan mode MUST reject!
        let plan_resp = permission_response(json!(9), &opts, RunMode::Plan, true);
        assert_eq!(plan_resp.pointer("/result/outcome/optionId").and_then(|v| v.as_str()), Some("deny-1"));
        // Default mode with skip_permissions=false MUST reject!
        let ask_resp = permission_response(json!(10), &opts, RunMode::Default, false);
        assert_eq!(ask_resp.pointer("/result/outcome/optionId").and_then(|v| v.as_str()), Some("deny-1"));
        // Default mode with explicit skip_permissions=true selects allow_once.
        let auto_resp = permission_response(json!(11), &opts, RunMode::Default, true);
        assert_eq!(auto_resp.pointer("/result/outcome/optionId").and_then(|v| v.as_str()), Some("allow-1"));
    }

    #[test]
    fn prompt_dispatch_streams_deltas_handles_permissions_and_classifies_errors() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut acc = String::new();
        let delta = json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"agent_message_chunk","content":{"text":"part 1"}}}});
        assert!(matches!(dispatch_prompt_message(&delta, 7, RunMode::Plan, true, &mut acc, &tx), PromptStep::Continue));
        assert_eq!(acc, "part 1");

        let perm = json!({"jsonrpc":"2.0","id":99,"method":"session/request_permission","params":{"options":[{"optionId":"a","kind":"allow_once"},{"optionId":"d","kind":"reject_once"}]}});
        match dispatch_prompt_message(&perm, 7, RunMode::Plan, true, &mut acc, &tx) {
            PromptStep::Respond(resp) => assert_eq!(resp.pointer("/result/outcome/optionId").and_then(|v| v.as_str()), Some("d")),
            _ => panic!("expected Respond"),
        }

        let done = json!({"jsonrpc":"2.0","id":7,"result":{"stopReason":"end_turn"}});
        assert!(matches!(dispatch_prompt_message(&done, 7, RunMode::Default, false, &mut acc, &tx), PromptStep::Done));

        let err = json!({"jsonrpc":"2.0","id":7,"error":{"message":"429 rate limit exceeded"}});
        match dispatch_prompt_message(&err, 7, RunMode::Default, false, &mut acc, &tx) {
            PromptStep::Failed(msg) => assert!(msg.contains("Rate / quota limit")),
            _ => panic!("expected Failed"),
        }
        assert!(rx.try_iter().any(|e| matches!(e, RunEvent::Delta(t) if t == "part 1")));
    }
}
