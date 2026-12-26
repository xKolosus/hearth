use super::{send, RunEvent};
use crate::model::{extract_png_paths, normalize_model_name, SessionStatus, TokenUsage};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::mpsc::Sender;

/// Accumulates structured `stream-json` output from both `agy` and `claude` CLIs,
/// emitting live `RunEvent` notifications along the way.
pub(super) struct StreamAccumulator {
    pub(super) session_id: String,
    pub(super) model: String,
    pub(super) final_response: String,
    pub(super) streamed_text: String,
    pub(super) tokens: TokenUsage,
    pub(super) status_label: String,
    pub(super) images: Vec<PathBuf>,
    /// An error agy reported in its stream (`{"event":"error",..}`, or a record's own `error`).
    pub(super) error: Option<String>,
    /// The permission mode agy's stream reported (its init record's `permission_mode`).
    pub(super) permission_mode: Option<String>,
    /// Tools a boxed run is refused that an agy step reports as done.
    pub(super) refused_tools: Vec<String>,
    /// agy's last record said SUCCESS and held a reply: its answer is whole. A denied tool leaves that reply empty.
    pub(super) agy_finished: bool,
    saw_partial_delta: bool,
    /// Claude got no answer and tries again.
    retrying: bool,
}

impl StreamAccumulator {
    pub(super) fn new(session_id: String, model: String) -> Self {
        Self {
            session_id,
            model,
            final_response: String::new(),
            streamed_text: String::new(),
            tokens: TokenUsage::default(),
            status_label: String::from("SUCCESS"),
            images: Vec::new(),
            error: None,
            permission_mode: None,
            refused_tools: Vec::new(),
            agy_finished: false,
            saw_partial_delta: false,
            retrying: false,
        }
    }

    pub(super) fn ingest_line(&mut self, line: &str, events: &Option<Sender<RunEvent>>) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return;
        }
        let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
            self.streamed_text.push_str(trimmed);
            self.streamed_text.push('\n');
            send(events, RunEvent::Delta(format!("{trimmed}\n")));
            return;
        };
        // Claude repeats what its person sent once it takes it up: not a word of the answer.
        if v["isReplay"] == true {
            return;
        }
        // A helper's own lines come on the same stream. What it does shows; its model and its words are not the answer's.
        if v["parent_tool_use_id"].is_string() {
            for name in v["message"]["content"].as_array().into_iter().flatten().filter(|c| c["type"] == "tool_use").filter_map(|c| c["name"].as_str()) {
                send(events, RunEvent::Tool(name.to_string()));
                send(events, RunEvent::Status(SessionStatus::ToolUse(name.to_string())));
            }
            self.keep_images(trimmed);
            return;
        }
        if v["type"] == "system" && v["subtype"] == "api_retry" {
            self.retrying = true;
            send(events, RunEvent::Retrying(Some(retry_words(&v))));
        } else if self.retrying && ["stream_event", "assistant", "result"].iter().any(|t| v["type"] == *t) {
            self.retrying = false;
            send(events, RunEvent::Retrying(None));
        }
        let (v, agy_kind) = unwrap_agy_envelope(v);
        if let Some(e) = agy_kind.as_deref().and_then(|kind| agy_error(kind, &v)) {
            self.error.get_or_insert(e);
        }
        if let Some(mode) = agy_kind.as_ref().and_then(|_| v.get("permission_mode")).and_then(Value::as_str) {
            // A mode other than the box's, once reported, sticks: a later record never hides it.
            if matches!(self.permission_mode.as_deref(), None | Some(crate::agy_box::BOX_PERMISSION)) {
                self.permission_mode = Some(mode.to_string());
            }
        }

        // Capture session/conversation id
        if let Some(cid) = v
            .get("conversation_id")
            .or_else(|| v.get("session_id"))
            .and_then(|x| x.as_str())
        {
            if !cid.is_empty() && cid != self.session_id {
                self.session_id = cid.to_string();
                send(events, RunEvent::SessionKnown(self.session_id.clone()));
            }
        }
        if let Some(m) = v
            .get("model")
            .or_else(|| v.pointer("/message/model"))
            .or_else(|| v.pointer("/event/message/model"))
            .and_then(|x| x.as_str())
        {
            if !m.is_empty() {
                let normalized = normalize_model_name(m);
                if normalized != self.model {
                    self.model = normalized.clone();
                    send(events, RunEvent::Model(normalized));
                }
            }
        }

        // Claude's `system` records speak of the program (`{"type":"system","subtype":"ui_toast","text":".."}` is a
        // plugin's notice, `"status":"requesting"` its state), never the answer.
        let about_program = v["type"] == "system";

        // Real-time Claude partial message stream events (`--include-partial-messages`)
        if v.get("type").and_then(|x| x.as_str()) == Some("stream_event") {
            if let Some(ev) = v.get("event") {
                let ev_type = ev.get("type").and_then(|x| x.as_str()).unwrap_or("");
                if ev_type == "content_block_delta" {
                    if let Some(t) = ev.pointer("/delta/text").and_then(|x| x.as_str()) {
                        if !t.is_empty() {
                            self.saw_partial_delta = true;
                            self.streamed_text.push_str(t);
                            send(events, RunEvent::Delta(t.to_string()));
                        }
                    }
                } else if ev_type == "content_block_start"
                    && ev.pointer("/content_block/type").and_then(|x| x.as_str())
                        == Some("tool_use")
                {
                    if let Some(name) = ev.pointer("/content_block/name").and_then(|x| x.as_str()) {
                        send(events, RunEvent::Tool(name.to_string()));
                        send(
                            events,
                            RunEvent::Status(SessionStatus::ToolUse(name.to_string())),
                        );
                    }
                } else if ev_type == "content_block_start" && ev["content_block"]["type"] == "text" {
                    self.new_words(events);
                }
            }
        }

        // Streamed text chunks (works for both agy and claude stream-json envelopes)
        if let Some(delta) = v
            .get("delta")
            .or_else(|| v.get("text_delta"))
            .or_else(|| v.get("text"))
            .or_else(|| v.pointer("/content/text"))
            .and_then(|x| x.as_str())
            .filter(|_| !about_program)
        {
            if !delta.is_empty() {
                self.streamed_text.push_str(delta);
                send(events, RunEvent::Delta(delta.to_string()));
            }
        }

        // Claude assistant message blocks inside stream-json (skip duplicate text when partial deltas already streamed)
        if let Some(arr) = v.pointer("/message/content").and_then(|x| x.as_array()) {
            for item in arr {
                let kind = item.get("type").and_then(|x| x.as_str()).unwrap_or("");
                if kind == "text" {
                    if !self.saw_partial_delta {
                        if let Some(t) = item.get("text").and_then(|x| x.as_str()) {
                            self.new_words(events);
                            self.streamed_text.push_str(t);
                            send(events, RunEvent::Delta(t.to_string()));
                        }
                    }
                } else if kind == "tool_use" {
                    if let Some(name) = item.get("name").and_then(|x| x.as_str()) {
                        send(events, RunEvent::Tool(name.to_string()));
                        send(
                            events,
                            RunEvent::Status(SessionStatus::ToolUse(name.to_string())),
                        );
                    }
                }
            }
            // Reset per assistant turn so multi-turn tool-use replies still stream cleanly.
            self.saw_partial_delta = false;
        }

        // Tool events in agy stream-json
        if let Some(tool) = v
            .get("tool_name")
            .or_else(|| v.pointer("/tool_call/name"))
            .and_then(|x| x.as_str())
        {
            let done = v.get("state").and_then(Value::as_str) == Some("DONE");
            if done && crate::agy_box::hooks::never(tool) && !self.refused_tools.iter().any(|t| t == tool) {
                self.refused_tools.push(tool.to_string());
            }
            send(events, RunEvent::Tool(tool.to_string()));
            send(
                events,
                RunEvent::Status(SessionStatus::ToolUse(tool.to_string())),
            );
        }

        if agy_kind.as_deref() == Some("result") {
            let text = |key: &str| v.get(key).and_then(Value::as_str).unwrap_or("");
            self.agy_finished = text("status") == "SUCCESS" && !text("response").trim().is_empty();
        }

        // Final envelope response text
        if let Some(resp) = v
            .get("response")
            .or_else(|| v.get("result"))
            .and_then(|x| x.as_str())
        {
            if !resp.is_empty() {
                self.final_response = resp.to_string();
            }
        }
        if let Some(st) = v.get("status").and_then(|x| x.as_str()).filter(|_| !about_program) {
            self.status_label = st.to_string();
        }

        // Token usage object (both agy & claude conventions)
        if let Some(u) = v.get("usage").or_else(|| v.pointer("/message/usage")) {
            let mut parsed = TokenUsage {
                input: u.get("input_tokens").and_then(|x| x.as_u64()).unwrap_or(0),
                output: u.get("output_tokens").and_then(|x| x.as_u64()).unwrap_or(0),
                thinking: u.get("thinking_tokens").and_then(|x| x.as_u64()).unwrap_or(0),
                cache_read: u
                    .get("cache_read_tokens")
                    .or_else(|| u.get("cache_read_input_tokens"))
                    .and_then(|x| x.as_u64())
                    .unwrap_or(0),
                cache_creation: u
                    .get("cache_creation_input_tokens")
                    .and_then(|x| x.as_u64())
                    .unwrap_or(0),
            };
            // agy's `total_tokens` is the true sum, its thinking already counted inside `output_tokens`. The kinds
            // here are summed, so thinking keeps only what the total holds beyond the others (0 when, as agy reports
            // today, input + output is the total), and the run's total is agy's own.
            if let Some(total) = u.get("total_tokens").and_then(|x| x.as_u64()) {
                let others = parsed.input + parsed.output + parsed.cache_read + parsed.cache_creation;
                parsed.thinking = total.saturating_sub(others);
            }
            if parsed.total() > 0 && parsed.total() >= self.tokens.total() {
                self.tokens = parsed;
            }
        }

        self.keep_images(trimmed);
    }

    fn keep_images(&mut self, line: &str) {
        for p in extract_png_paths(line) {
            if !self.images.contains(&p) {
                self.images.push(p);
            }
        }
    }

    /// A text of its own begins: it is not the rest of the one before.
    fn new_words(&mut self, events: &Option<Sender<RunEvent>>) {
        if !self.streamed_text.is_empty() && !self.streamed_text.ends_with('\n') {
            self.streamed_text.push_str("\n\n");
        }
        send(events, RunEvent::NewWords);
    }

    /// Once the stream has ended: an error agy reported makes the run's status `ERROR` and leads its reply, so a
    /// send never ends as an empty success.
    pub(super) fn surface_error(&mut self) {
        let Some(e) = &self.error else { return };
        self.status_label = "ERROR".to_string();
        if !self.final_response.contains(e.as_str()) {
            let line = format!("agy error: {e}");
            self.final_response = if self.final_response.is_empty() {
                line
            } else {
                format!("{line}\n\n{}", self.final_response)
            };
        }
    }
}

/// What Claude's `api_retry` record says, for a person.
fn retry_words(v: &Value) -> String {
    let why = match v["error"].as_str().unwrap_or_default() {
        "overloaded" => "Claude is overloaded",
        "rate_limit" => "Claude's limit is reached",
        "authentication_failed" | "oauth_org_not_allowed" => "Claude refused the sign-in",
        // No answer at all: the connection is gone, or was never there.
        _ if v["error_status"].is_null() => "No connection to Claude",
        _ => "Claude gave an error",
    };
    let count = v["attempt"].as_u64().zip(v["max_retries"].as_u64()).map(|(n, of)| format!(" ({n} of {of})")).unwrap_or_default();
    format!("{why}, trying again{count}")
}

/// agy's `stream-json` wraps each record in an envelope named by its `event`: `{"event":"init","conversation_id":..,
/// "init":{..}}`, `{"event":"step_update","step_update":{"conversation_id":..,"text_delta":..,"usage":{..}}}` and,
/// last, `{"event":"result","result":{"conversation_id":..,"status":"SUCCESS","response":..,"usage":{..}}}`. The
/// record's fields are read from inside the envelope, with the envelope's own `conversation_id` kept; the event's
/// name comes back beside it. A payload that is not an object (`{"event":"error","error":"..."}`) leaves the record
/// as it is. Claude's records carry no string `event` (its `stream_event` has an object there) and pass through
/// unchanged, with no name.
fn unwrap_agy_envelope(v: Value) -> (Value, Option<String>) {
    let Some(kind) = v.get("event").and_then(Value::as_str).map(str::to_string) else { return (v, None) };
    let Some(Value::Object(inner)) = v.get(&kind) else { return (v, Some(kind)) };
    let mut inner = inner.clone();
    if let Some(cid) = v.get("conversation_id") {
        inner.entry("conversation_id").or_insert_with(|| cid.clone());
    }
    (Value::Object(inner), Some(kind))
}

/// The error an agy record reports, if any: an `error` event (its payload, or the payload's `message`), or any
/// record carrying a non-empty `error` text.
fn agy_error(kind: &str, v: &Value) -> Option<String> {
    let text = |x: &Value| match x {
        Value::String(s) => s.trim().to_string(),
        Value::Null => String::new(),
        Value::Object(m) if m.is_empty() => String::new(),
        other => other.to_string(),
    };
    let found = if kind == "error" {
        let payload = v.get("message").or_else(|| v.get("error"));
        payload.map(text).unwrap_or_else(|| text(v))
    } else {
        v.get("error").map(text).unwrap_or_default()
    };
    (!found.is_empty()).then_some(found)
}
