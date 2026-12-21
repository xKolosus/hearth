//! `hearth_plan`: an agent shows the steps of its work in Hearth. Nothing is stored here: the call itself is in the
//! session's transcript, where Hearth reads it (`hearth_core::work`). This only checks it and says how to go on.

use crate::server::tool_result;
use hearth_core::work::{StepState, Work, PLAN_TOOL};
use serde_json::{json, Map, Value};

const ARGS: &[&str] = &["steps", "advance", "done", "start"];

pub fn tool_def() -> Value {
    json!({
        "name": PLAN_TOOL,
        "description": "Show the person the steps of your work in Hearth, and which one you are on. Use it for work of three steps or more when you have no plan or todo tool of your own. First send the whole list in `steps`, the first one in_progress. Then send {\"advance\": true} each time you finish a step: it is ticked off and the next one starts. A new list replaces the old one.",
        "inputSchema": {
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "steps": {
                    "type": "array",
                    "maxItems": 40,
                    "description": "The whole plan, in order: short phrases of at most about seven words.",
                    "items": {
                        "type": "object",
                        "required": ["text"],
                        "properties": {
                            "text": { "type": "string" },
                            "status": { "type": "string", "enum": ["pending", "in_progress", "completed"], "description": "Default 'pending'." }
                        }
                    }
                },
                "advance": { "type": "boolean", "description": "Finish the step in progress and start the next one." },
                "done": { "type": "array", "items": { "type": "integer", "minimum": 1 }, "description": "Steps finished out of order, counted from 1." },
                "start": { "type": "integer", "minimum": 1, "description": "The step to start, counted from 1." }
            }
        }
    })
}

/// Runs the tool; `None` if `name` is not it.
pub fn call(name: &str, args: &Map<String, Value>) -> Option<Value> {
    if name != PLAN_TOOL {
        return None;
    }
    Some(match check(args) {
        Ok(text) => tool_result(text, false),
        Err(e) => tool_result(e, true),
    })
}

fn check(args: &Map<String, Value>) -> Result<String, String> {
    if let Some(k) = args.keys().find(|k| !ARGS.contains(&k.as_str())) {
        return Err(format!("Unknown argument '{k}' (arguments: {}).", ARGS.join(", ")));
    }
    if args.is_empty() {
        return Err("Send the plan in 'steps', or {\"advance\": true} when a step is finished.".into());
    }
    if !args.contains_key("steps") {
        return Ok("Noted. The person sees it in Hearth.".into());
    }
    let mut work = Work::default();
    work.preview_plan(&Value::Object(args.clone()));
    if work.plan.is_empty() {
        return Err("'steps' must be a list of steps, each with a 'text'.".into());
    }
    let active = work.plan.iter().filter(|s| s.state == StepState::Active).count();
    let hint = if active == 1 { "" } else { " Keep one step in_progress while you work." };
    Ok(format!("The person sees your {} steps in Hearth. Send {{\"advance\": true}} when you finish one.{hint}", work.plan.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: Value) -> (String, bool) {
        let r = call(PLAN_TOOL, args.as_object().unwrap()).unwrap();
        (r["content"][0]["text"].as_str().unwrap().to_string(), r["isError"] == true)
    }

    #[test]
    fn it_takes_a_plan_and_refuses_what_hearth_could_not_show() {
        let (text, err) = run(json!({"steps": [{"text": "Look", "status": "in_progress"}, {"text": "Fix"}]}));
        assert!(!err && text.contains("2 steps") && !text.contains("Keep one"), "{text}");
        assert!(run(json!({"steps": [{"text": "Look"}]})).0.contains("Keep one step"));
        assert!(!run(json!({"advance": true})).1);
        assert!(run(json!({})).1 && run(json!({"steps": []})).1 && run(json!({"step": 1})).1);
        assert!(call("hearth_claim", &Map::new()).is_none());
    }
}
