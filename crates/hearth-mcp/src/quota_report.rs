//! `hearth_quota_report`: a session stores the Claude plan usage it read, for route picking. The one write tool
//! beside the read views; the same function as `hearth quota report claude-plan`
//! (`hearth_core::claude::write_plan_reading`), so the reading lands in the same file in the same shape.
//!
//! Strict: an unknown argument, a number given as text, a percent outside 0 to 100 or a reset time that is past
//! or longer away than its window is refused, and nothing is written.

use crate::server::tool_result;
use chrono::{DateTime, Utc};
use hearth_core::claude::{parse_reset_time, write_plan_reading, PlanReport};
use hearth_core::HearthPaths;
use serde_json::{json, Map, Value};

const NAME: &str = "hearth_quota_report";
const ARGS: &[&str] = &["route", "five_hour_used", "weekly_used", "five_hour_resets", "weekly_resets", "source"];

pub fn tool_def() -> Value {
    json!({
        "name": NAME,
        "description": "Report the Claude plan's usage as you read it, so Hearth's route picking has a percentage (desktop sessions don't run the statusline). Stores a timestamped reading in ~/.hearth/claude-plan-reading.json, the same as `hearth quota report claude-plan`, and returns what it stored. Route picking applies it like a statusline reading: a window below its floor skips claude-plan, a passed reset counts as reset; a reading older than the configured age (unless its 5-hour window has reset since and the weekly is above the floor), or with the 5-hour window used above the configured threshold (defaults 120 min and 80%), makes the plan uncertain and routes with a checked quota (agy) are preferred. Both reset times are required. Report again on every check and whenever you read usage.",
        "inputSchema": {
            "type": "object",
            "required": ["route", "five_hour_used", "weekly_used", "five_hour_resets", "weekly_resets"],
            "additionalProperties": false,
            "properties": {
                "route": { "type": "string", "enum": ["claude-plan"], "description": "The route read: only claude-plan." },
                "five_hour_used": { "type": "number", "minimum": 0, "maximum": 100, "description": "Percent of the 5-hour window used." },
                "weekly_used": { "type": "number", "minimum": 0, "maximum": 100, "description": "Percent of the weekly window used." },
                "five_hour_resets": { "type": "string", "description": "When the 5-hour window resets, local time: HH:MM, 'Fri 10:00', '2026-12-24 10:00' or RFC 3339." },
                "weekly_resets": { "type": "string", "description": "When the weekly window resets, in the same forms." },
                "source": { "type": "string", "description": "Who read it, shown as 'reported by <source>' (default 'mcp'), e.g. hub." }
            }
        }
    })
}

/// Runs the tool; `None` if `name` is not it.
pub fn call(paths: &HearthPaths, name: &str, args: &Map<String, Value>) -> Option<Value> {
    if name != NAME {
        return None;
    }
    Some(match report(paths, args, Utc::now()) {
        Ok(text) => tool_result(text, false),
        Err(e) => tool_result(e, true),
    })
}

fn number(args: &Map<String, Value>, key: &str) -> Result<f64, String> {
    match args.get(key) {
        None | Some(Value::Null) => Err(format!("Missing required number argument '{key}'.")),
        Some(Value::Number(n)) => n.as_f64().ok_or_else(|| format!("Argument '{key}' must be a number.")),
        Some(_) => Err(format!("Argument '{key}' must be a number (percent used, 0 to 100), not text.")),
    }
}

fn text<'a>(args: &'a Map<String, Value>, key: &str) -> Result<Option<&'a str>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.trim().is_empty() => Err(format!("Argument '{key}' must not be empty (leave it out).")),
        Some(Value::String(s)) => Ok(Some(s.trim())),
        Some(_) => Err(format!("Argument '{key}' must be a string.")),
    }
}

fn report(paths: &HearthPaths, args: &Map<String, Value>, now: DateTime<Utc>) -> Result<String, String> {
    if let Some(k) = args.keys().find(|k| !ARGS.contains(&k.as_str())) {
        return Err(format!("Unknown argument '{k}' (arguments: {}).", ARGS.join(", ")));
    }
    match text(args, "route")? {
        Some("claude-plan") => {}
        Some(other) => return Err(format!("route '{other}' cannot be reported: only claude-plan.")),
        None => return Err("Missing required string argument 'route' (claude-plan).".to_string()),
    }
    let five_used = number(args, "five_hour_used")?;
    let weekly_used = number(args, "weekly_used")?;
    let reset = |key: &str| -> Result<DateTime<Utc>, String> {
        let t = text(args, key)?.ok_or_else(|| format!("Missing required string argument '{key}' (when the window resets)."))?;
        parse_reset_time(t, now).map_err(|e| format!("{key}: {e}"))
    };
    let five_resets = reset("five_hour_resets")?;
    let weekly_resets = reset("weekly_resets")?;
    let source = text(args, "source")?.unwrap_or("mcp");
    let report = PlanReport::new(five_used, weekly_used, five_resets, weekly_resets, source, now)?;
    let (path, stored) = write_plan_reading(&paths.hearth_state_dir, &report, now)?;
    let body = json!({ "stored": path.display().to_string(), "reading": stored });
    serde_json::to_string_pretty(&body).map_err(|e| e.to_string())
}
