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
    saw_partial_delta: bool,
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
            saw_partial_delta: false,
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
                }
            }
        }

        // Streamed text chunks (works for both agy and claude stream-json envelopes)
        if let Some(delta) = v
            .get("delta")
            .or_else(|| v.get("text"))
            .or_else(|| v.pointer("/content/text"))
            .and_then(|x| x.as_str())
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
            send(events, RunEvent::Tool(tool.to_string()));
            send(
                events,
                RunEvent::Status(SessionStatus::ToolUse(tool.to_string())),
            );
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
        if let Some(st) = v.get("status").and_then(|x| x.as_str()) {
            self.status_label = st.to_string();
        }

        // Token usage object (both agy & claude conventions)
        if let Some(u) = v.get("usage").or_else(|| v.pointer("/message/usage")) {
            let parsed = TokenUsage {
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
            if parsed.total() > 0 && parsed.total() >= self.tokens.total() {
                self.tokens = parsed;
            }
        }

        for p in extract_png_paths(trimmed) {
            if !self.images.contains(&p) {
                self.images.push(p);
            }
        }
    }
}
