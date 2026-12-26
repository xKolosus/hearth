use crate::model::{MessagePreview, QuestionPrompt, SessionStatus};
use serde_json::Value;

pub(super) fn infer_claude_status(
    last_type: &str,
    stop_reason: Option<&str>,
    last_tool: Option<&str>,
    age_secs: i64,
) -> SessionStatus {
    if age_secs <= 25 {
        if last_type == "user" {
            return SessionStatus::Answering;
        }
        if stop_reason == Some("tool_use") {
            return SessionStatus::ToolUse(last_tool.unwrap_or("tool").to_string());
        }
        if stop_reason.is_none() {
            return SessionStatus::Answering;
        }
    }
    SessionStatus::Idle
}

/// A message the person typed while Claude was working, as the `user` record it would otherwise be: Claude Code keeps
/// it as an `attachment` of type `queued_command`. One another agent queued (its `origin` is not a human) is not theirs; one
/// that Hearth sent into the turn names no origin.
pub(crate) fn queued_prompt(v: &Value) -> Option<Value> {
    let a = v.get("attachment").filter(|_| v.get("type").and_then(Value::as_str) == Some("attachment"))?;
    let is = |at: &str, want: &str| a.pointer(at).and_then(Value::as_str) == Some(want);
    let theirs = match a.get("origin").filter(|o| !o.is_null()) {
        Some(_) => is("/origin/kind", "human"),
        None => is("/commandMode", "prompt") && a.get("isMeta").and_then(Value::as_bool) != Some(true),
    };
    if !is("/type", "queued_command") || !theirs {
        return None;
    }
    let mut user = v.clone();
    user["type"] = "user".into();
    user["message"] = serde_json::json!({ "role": "user", "content": a.get("prompt")? });
    Some(user)
}

pub(crate) fn extract_claude_content_text(content: Option<&Value>) -> String {
    let Some(c) = content else {
        return String::new();
    };
    if let Some(s) = c.as_str() {
        return s.trim().to_string();
    }
    if let Some(arr) = c.as_array() {
        let mut parts = Vec::new();
        for item in arr {
            if item.get("type").and_then(|x| x.as_str()) == Some("text") {
                if let Some(t) = item.get("text").and_then(|x| x.as_str()) {
                    parts.push(t);
                }
            }
        }
        return parts.join("\n").trim().to_string();
    }
    String::new()
}

pub(crate) fn extract_claude_assistant_blocks(content: Option<&Value>) -> (String, Vec<String>) {
    let Some(c) = content else {
        return (String::new(), Vec::new());
    };
    if let Some(s) = c.as_str() {
        return (s.trim().to_string(), Vec::new());
    }
    let mut text_parts = Vec::new();
    let mut tools = Vec::new();
    if let Some(arr) = c.as_array() {
        for item in arr {
            let kind = item.get("type").and_then(|x| x.as_str()).unwrap_or("");
            match kind {
                "text" => {
                    if let Some(t) = item.get("text").and_then(|x| x.as_str()) {
                        text_parts.push(t);
                    }
                }
                "tool_use" => {
                    if let Some(name) = item.get("name").and_then(|x| x.as_str()) {
                        tools.push(name.to_string());
                    }
                }
                _ => {}
            }
        }
    }
    (text_parts.join("\n").trim().to_string(), tools)
}

/// The answer Claude Code writes itself, in Claude's place, to a question that was stopped before one came.
pub(crate) fn is_stand_in(line: &Value) -> bool {
    let said = line.pointer("/message/model").and_then(Value::as_str) == Some("<synthetic>");
    said && extract_claude_content_text(line.pointer("/message/content")) == "No response requested."
}

/// A line Claude Code wrote for the model in the user's place (a picture's size, a skill's text, the summary of a long
/// conversation), which nobody typed.
/// Another agent's message is marked the same way, but it is part of the conversation.
pub(crate) fn is_harness_note(line: &Value) -> bool {
    let marked = |key: &str| line.get(key).and_then(Value::as_bool) == Some(true);
    marked("isCompactSummary")
        || marked("isMeta")
            && line.get("origin").and_then(|o| o.get("kind")).and_then(Value::as_str) != Some("peer")
}

/// Text Claude Code sends as a user's message when a background task ends or a long conversation was summarised: no
/// name for the session.
pub(crate) fn is_automated_text(text: &str) -> bool {
    text.starts_with("<task-notification>") || text.starts_with("This session is being continued from a previous conversation")
}

pub(crate) fn strip_system_tags(s: &str) -> String {
    let mut cur = s.trim();
    loop {
        if let Some(rest) = cur.strip_prefix("<system-reminder>") {
            if let Some(end) = rest.find("</system-reminder>") {
                cur = rest[end + "</system-reminder>".len()..].trim();
                continue;
            }
            cur = rest.trim();
        }
        if let Some(rest) = cur.strip_prefix("Background (from the session that started this one):") {
            cur = rest.trim();
            continue;
        }
        if let Some(rest) = cur.strip_prefix("<side-sessions-event>") {
            if let Some(end) = rest.find("</side-sessions-event>") {
                cur = rest[end + "</side-sessions-event>".len()..].trim();
                continue;
            }
            cur = rest.trim();
        }
        if let Some(rest) = cur.strip_prefix("Another Claude session sent a message:") {
            cur = rest.trim();
            continue;
        }
        break;
    }
    cur.to_string()
}

pub(super) fn push_recent(list: &mut Vec<MessagePreview>, item: MessagePreview) {
    if list.len() >= 14 {
        list.remove(0);
    }
    list.push(item);
}

pub(super) fn extract_claude_ask_questions(content: Option<&Value>) -> Vec<QuestionPrompt> {
    let mut out = Vec::new();
    let Some(arr) = content.and_then(|c| c.as_array()) else {
        return out;
    };
    for item in arr {
        if item.get("type").and_then(|x| x.as_str()) != Some("tool_use") {
            continue;
        }
        let name = item.get("name").and_then(|x| x.as_str()).unwrap_or("");
        if name != "AskUserQuestion" && name != "ask_question" {
            continue;
        }
        if let Some(qs) = item.pointer("/input/questions").and_then(|x| x.as_array()) {
            for q in qs {
                let q_text = q
                    .get("question")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let multi = q
                    .get("multiSelect")
                    .or_else(|| q.get("is_multi_select"))
                    .and_then(|x| x.as_bool())
                    .unwrap_or(false);
                let opts: Vec<String> = q
                    .get("options")
                    .and_then(|x| x.as_array())
                    .map(|oa| {
                        oa.iter()
                            .filter_map(|o| {
                                o.as_str()
                                    .or_else(|| o.get("label").and_then(|x| x.as_str()))
                                    .map(|s| s.trim().to_string())
                            })
                            .filter(|s| !s.is_empty())
                            .collect()
                    })
                    .unwrap_or_default();
                if !q_text.is_empty() && !opts.is_empty() {
                    out.push(QuestionPrompt {
                        question: q_text,
                        options: opts,
                        is_multi_select: multi,
                    });
                }
            }
        }
    }
    out
}
