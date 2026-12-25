use super::CachedAgy;
use crate::model::{MessagePreview, QuestionPrompt, SessionStatus, TokenUsage};
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::path::PathBuf;

pub(super) struct AgyParseState {
    pub(super) started_at: Option<DateTime<Utc>>,
    pub(super) updated_at: Option<DateTime<Utc>>,
    pub(super) model: String,
    pub(super) first_user_text: Option<String>,
    pub(super) first_system_title: Option<String>,
    pub(super) first_assistant_title: Option<String>,
    pub(super) saw_user_input: bool,
    pub(super) saw_system_message: bool,
    pub(super) last_role: String,
    pub(super) last_message: String,
    pub(super) recent: Vec<MessagePreview>,
    pub(super) tokens: TokenUsage,
    pub(super) images: Vec<PathBuf>,
    pub(super) pending_questions: Vec<QuestionPrompt>,
    pub(super) work: crate::work::Work,
    pub(super) parent_session_id: Option<String>,
    pub(super) turn_start: Option<DateTime<Utc>>,
    /// The last step of the open turn.
    pub(super) turn_last: Option<DateTime<Utc>>,
    /// Closed turns only; the open turn is added when the record is made.
    pub(super) active_secs: f64,
    pub(super) last_turn_secs: Option<f64>,
    pub(super) turn_count: usize,
    pub(super) last_step_type: String,
    pub(super) last_step_status: String,
    /// Whether the newest step was the agent's own (it moved the turn's end).
    pub(super) last_step_extends: bool,
    pub(super) last_tool_name: Option<String>,
    pub(super) last_planner_had_tools: bool,
    pub(super) saw_image_gen: bool,
    pub(super) prev_repo: Option<String>,
    pub(super) prev_cwd: Option<PathBuf>,
}

impl AgyParseState {
    pub(super) fn from_base(base: Option<CachedAgy>) -> Self {
        if let Some(base) = base {
            let r = base.record;
            let existing_title = (!r.title.is_empty() && r.title != "(untitled)").then_some(r.title);
            let had_nb = r.model.contains("Nano Banana");
            Self {
                started_at: r.started_at,
                updated_at: r.updated_at,
                model: r.model,
                first_user_text: if !r.is_subagent { existing_title.clone() } else { None },
                first_system_title: if r.is_subagent { existing_title } else { None },
                first_assistant_title: None,
                saw_user_input: !r.is_subagent,
                saw_system_message: r.is_subagent,
                last_role: r.last_role,
                last_message: r.last_message,
                recent: r.recent_messages,
                tokens: r.tokens,
                images: r.images,
                pending_questions: r.pending_questions,
                work: r.work,
                parent_session_id: r.parent_session_id,
                turn_start: base.open_turn_start,
                turn_last: base.open_turn_start.and(base.open_turn_last.or(r.updated_at)),
                active_secs: if base.open_turn_start.is_some() {
                    (r.active_secs - r.last_turn_secs.unwrap_or(0.0)).max(0.0)
                } else {
                    r.active_secs
                },
                last_turn_secs: r.last_turn_secs,
                turn_count: r.turn_count,
                last_step_type: base.last_step_type,
                last_step_status: base.last_step_status,
                last_step_extends: base.last_step_extends,
                last_tool_name: base.last_tool_name,
                last_planner_had_tools: base.last_planner_had_tools,
                saw_image_gen: had_nb,
                prev_repo: Some(r.repo),
                prev_cwd: r.cwd,
            }
        } else {
            Self {
                started_at: None,
                updated_at: None,
                model: String::new(),
                first_user_text: None,
                first_system_title: None,
                first_assistant_title: None,
                saw_user_input: false,
                saw_system_message: false,
                last_role: String::from("assistant"),
                last_message: String::new(),
                recent: Vec::new(),
                tokens: TokenUsage::default(),
                images: Vec::new(),
                pending_questions: Vec::new(),
                work: Default::default(),
                parent_session_id: None,
                turn_start: None,
                turn_last: None,
                active_secs: 0.0,
                last_turn_secs: None,
                turn_count: 0,
                last_step_type: String::new(),
                last_step_status: String::new(),
                last_step_extends: false,
                last_tool_name: None,
                last_planner_had_tools: false,
                saw_image_gen: false,
                prev_repo: None,
                prev_cwd: None,
            }
        }
    }
}

pub(super) fn extract_ask_questions(tc: &Value, out: &mut Vec<QuestionPrompt>) {
    let Some(qs) = tc.pointer("/args/questions").and_then(|x| x.as_array()) else {
        return;
    };
    for q in qs {
        let q_text = q
            .get("question")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let opts: Vec<String> = q
            .get("options")
            .and_then(|x| x.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|o| o.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let multi = q
            .get("is_multi_select")
            .and_then(|x| x.as_bool())
            .unwrap_or(false);
        if !q_text.is_empty() && !opts.is_empty() {
            out.push(QuestionPrompt {
                question: q_text,
                options: opts,
                is_multi_select: multi,
            });
        }
    }
}

/// How long a turn that has not ended may write nothing before it counts as stopped. A tool's answer is followed by the
/// model's thinking, of which nothing is written until it is done: over a minute on High.
pub(super) const QUIET_TURN_SECS: i64 = 5 * 60;

pub(super) fn infer_agy_status(
    last_type: &str,
    last_status: &str,
    planner_had_tools: bool,
    last_tool: Option<&str>,
    age_secs: i64,
) -> SessionStatus {
    let st_upper = last_status.to_ascii_uppercase();
    if st_upper == "ERROR" || st_upper == "FAILED" {
        return SessionStatus::Error("step failed".to_string());
    }
    if last_tool == Some("ask_question") && planner_had_tools {
        return SessionStatus::Waiting;
    }
    if matches!(st_upper.as_str(), "RUNNING" | "IN_PROGRESS" | "PENDING") {
        if let Some(t) = last_tool {
            return SessionStatus::ToolUse(t.to_string());
        }
        return SessionStatus::Answering;
    }
    if age_secs <= QUIET_TURN_SECS {
        if last_type == "USER_INPUT" || last_type == "GENERIC" {
            return SessionStatus::Answering;
        }
        if last_type == "PLANNER_RESPONSE" && planner_had_tools {
            return SessionStatus::ToolUse(last_tool.unwrap_or("tool").to_string());
        }
    }
    SessionStatus::Idle
}
