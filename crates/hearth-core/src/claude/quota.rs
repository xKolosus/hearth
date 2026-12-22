use crate::model::{format_tokens, Provider, QuotaBucket, SessionRecord, TokenUsage};
use chrono::{DateTime, Duration, Utc};
use serde_json::Value;
use std::path::Path;

fn parse_reset_time(r: &Value) -> Option<DateTime<Utc>> {
    r.as_str()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&Utc))
        .or_else(|| {
            r.as_i64().and_then(|n| {
                let secs = if n > 1_000_000_000_000 { n / 1000 } else { n };
                DateTime::from_timestamp(secs, 0)
            })
        })
}

/// Extract Claude Code `rate_limits` (`five_hour` / `seven_day`) from raw `statusLine` stdin JSON
/// into a normalized snapshot containing `captured_at`. Returns `None` if stdin is invalid JSON or
/// lacks any numeric `used_percentage` bucket.
pub fn extract_claude_rate_limits(raw_stdin: &[u8], now: DateTime<Utc>) -> Option<Value> {
    let v: Value = serde_json::from_slice(raw_stdin).ok()?;
    let root = v
        .get("rate_limits")
        .filter(|x| {
            x.is_object() && (x.get("five_hour").is_some() || x.get("seven_day").is_some())
        })
        .unwrap_or(&v);

    let mut out = serde_json::Map::new();
    let mut found = false;
    for key in ["five_hour", "seven_day"] {
        if let Some(obj) = root.get(key).and_then(Value::as_object) {
            if let Some(used_pct) = obj
                .get("used_percentage")
                .and_then(Value::as_f64)
                .filter(|pct| pct.is_finite())
            {
                if let Some(num) = serde_json::Number::from_f64(used_pct) {
                    let mut window = serde_json::Map::new();
                    window.insert("used_percentage".to_string(), Value::Number(num));
                    if let Some(resets_at) = obj.get("resets_at").filter(|r| !r.is_null()) {
                        window.insert("resets_at".to_string(), resets_at.clone());
                    }
                    out.insert(key.to_string(), Value::Object(window));
                    found = true;
                }
            }
        }
    }

    if !found {
        return None;
    }

    out.insert("captured_at".to_string(), Value::String(now.to_rfc3339()));
    Some(Value::Object(out))
}

/// Extract and atomically persist `<hearth_state_dir>/claude-quota.json` from raw Claude Code
/// `statusLine` stdin JSON. Returns `Ok(false)` without touching any existing file if the payload
/// contains no `rate_limits`.
pub fn write_claude_quota_snapshot(
    hearth_state_dir: &Path,
    raw_stdin: &[u8],
    now: DateTime<Utc>,
) -> Result<bool, String> {
    let Some(snapshot) = extract_claude_rate_limits(raw_stdin, now) else {
        return Ok(false);
    };

    write_state_json(hearth_state_dir, STATUSLINE_READING_FILE, &snapshot)?;
    Ok(true)
}

/// Asks Claude Code itself what is left of the plan and keeps the answer where the statusline's reading goes. It asks
/// the program, not the account: Hearth never sees the sign-in. Takes from a second to a quarter of a minute.
pub fn refresh_claude_quota(hearth_state_dir: &Path, bin: &str) -> Result<(), String> {
    let requests = [
        ("hearth-hello", serde_json::json!({ "subtype": "initialize" })),
        (USAGE_REQUEST, serde_json::json!({ "subtype": "get_usage" })),
    ];
    let usage = crate::model_lists::ask_claude_program(bin, &requests, usage_in)?.ok_or("Claude Code did not answer")??;
    match write_claude_quota_snapshot(hearth_state_dir, usage.to_string().as_bytes(), Utc::now())? {
        true => Ok(()),
        false => Err("Claude Code reports no plan limits: is it signed in with a subscription?".to_string()),
    }
}

const USAGE_REQUEST: &str = "hearth-usage";

/// The answer to `get_usage` in one line of Claude Code's output, in the statusline's shape.
fn usage_in(line: &str) -> Option<Result<Value, String>> {
    let v: Value = serde_json::from_str(line).ok()?;
    let answer = v.get("response").filter(|r| r.get("request_id").and_then(Value::as_str) == Some(USAGE_REQUEST))?;
    if let Some(why) = answer.get("error") {
        return Some(Err(why.as_str().map_or_else(|| why.to_string(), str::to_string)));
    }
    let mut out = serde_json::Map::new();
    for key in ["five_hour", "seven_day"] {
        let window = answer.get("response").and_then(|r| r.get("rate_limits")).and_then(|l| l.get(key));
        if let Some((w, used)) = window.and_then(|w| Some((w, w.get("utilization")?.as_f64()?))) {
            out.insert(key.to_string(), serde_json::json!({ "used_percentage": used, "resets_at": w.get("resets_at") }));
        }
    }
    Some(Ok(Value::Object(out)))
}

/// The statusline tee's Claude plan reading, in `<hearth_state_dir>`; what Claude Code answers when asked goes here too.
pub const STATUSLINE_READING_FILE: &str = "claude-quota.json";

/// Renames tried before giving up, and the pause between them (a reader holding the file open on Windows).
const RENAME_TRIES: u32 = 3;
const RENAME_PAUSE: std::time::Duration = std::time::Duration::from_millis(50);

/// Writes `value` to `<dir>/<name>` atomically: a temp file beside it, then a rename over the old one. The old file
/// is never deleted first: a rename that keeps failing leaves it intact, removes the temp file and returns the error.
pub(crate) fn write_state_json(dir: &Path, name: &str, value: &Value) -> Result<std::path::PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("create hearth state dir: {e}"))?;
    let bytes = serde_json::to_vec(value).map_err(|e| format!("serialize {name}: {e}"))?;

    let dest = dir.join(name);
    let tmp = dir.join(format!("{name}.tmp.{}", std::process::id()));
    std::fs::write(&tmp, bytes).map_err(|e| format!("write temp {name}: {e}"))?;

    let mut last = None;
    for attempt in 0..RENAME_TRIES {
        if attempt > 0 {
            std::thread::sleep(RENAME_PAUSE);
        }
        match std::fs::rename(&tmp, &dest) {
            Ok(()) => return Ok(dest),
            Err(e) => last = Some(e),
        }
    }
    let _ = std::fs::remove_file(&tmp);
    Err(format!(
        "replace {name} failed after {RENAME_TRIES} tries: {}",
        last.map(|e| e.to_string()).unwrap_or_default()
    ))
}

#[cfg(test)]
mod write_tests {
    use super::*;

    #[test]
    fn claude_codes_answer_becomes_the_reading() {
        let line = r#"{"type":"control_response","response":{"subtype":"success","request_id":"hearth-usage","response":{"subscription_type":"max","rate_limits":{"five_hour":{"utilization":36,"resets_at":"2026-12-22T10:50:00+00:00"},"seven_day":{"utilization":16,"resets_at":null},"seven_day_opus":null}}}}"#;
        let usage = usage_in(line).unwrap().unwrap();
        let dir = tempfile::TempDir::new().unwrap();
        let now = DateTime::parse_from_rfc3339("2026-12-22T09:00:00Z").unwrap().with_timezone(&Utc);
        assert!(write_claude_quota_snapshot(dir.path(), usage.to_string().as_bytes(), now).unwrap());
        let r = crate::route::live::read_claude(dir.path(), now).unwrap();
        let (five, week) = (r.five_hour.unwrap(), r.weekly.unwrap());
        assert_eq!((five.used_percent, five.resets_at.unwrap().to_rfc3339().as_str()), (36.0, "2026-12-22T10:50:00+00:00"));
        assert_eq!((week.used_percent, week.resets_at), (16.0, None));

        // Another answer is not this one, a refusal says why, and an account without a plan gives no reading.
        assert!(usage_in(&line.replace("hearth-usage", "hearth-hello")).is_none() && usage_in("not json").is_none());
        let refused = r#"{"type":"control_response","response":{"subtype":"error","request_id":"hearth-usage","error":"Unknown request"}}"#;
        assert_eq!(usage_in(refused).unwrap().unwrap_err(), "Unknown request");
        let none = r#"{"response":{"request_id":"hearth-usage","response":{"rate_limits":null}}}"#;
        assert!(!write_claude_quota_snapshot(dir.path(), usage_in(none).unwrap().unwrap().to_string().as_bytes(), now).unwrap());
    }

    #[test]
    fn a_rename_that_keeps_failing_leaves_the_old_target_and_no_temp_file() {
        let tmp = tempfile::TempDir::new().unwrap();
        // A non-empty folder in the target's place: no rename can replace it.
        let blocked = tmp.path().join("reading.json");
        std::fs::create_dir_all(blocked.join("keep")).unwrap();
        let err = write_state_json(tmp.path(), "reading.json", &serde_json::json!({"a": 1})).unwrap_err();
        assert!(err.contains("replace reading.json failed after 3 tries"), "{err}");
        assert!(blocked.join("keep").is_dir(), "the old target is left as it was");
        let names: Vec<_> = std::fs::read_dir(tmp.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, ["reading.json"], "no temp file is left");
        // A plain old file is replaced.
        let dir = tmp.path().join("ok");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("reading.json"), "old").unwrap();
        write_state_json(&dir, "reading.json", &serde_json::json!({"a": 2})).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("reading.json")).unwrap(), r#"{"a":2}"#);
    }
}

/// The buckets of a reported reading, when it is newer than the statusline's. A window whose reset has passed is left
/// out: what was used then says nothing about now, and an old "93% used" must not hold anything back.
fn reported_buckets(now: DateTime<Utc>, state_dir: &Path) -> Option<Vec<QuotaBucket>> {
    let reading = crate::route::live::read_claude(state_dir, now).filter(|r| r.source.is_some())?;
    let origin = reading.origin();
    let windows = [
        (&reading.five_hour, "claude-5h", "Claude 5-Hour Limit Remaining", "5h"),
        (&reading.weekly, "claude-weekly", "Claude 7-Day Limit Remaining", "weekly"),
    ];
    let buckets: Vec<QuotaBucket> = windows
        .into_iter()
        .filter_map(|(w, id, name, window)| {
            let w = w.as_ref().filter(|w| !w.reset_passed)?;
            Some(QuotaBucket {
                provider: Provider::Anthropic,
                group: "Claude Models".to_string(),
                id: id.to_string(),
                name: name.to_string(),
                window: window.to_string(),
                remaining_fraction: ((100.0 - w.used_percent) / 100.0).clamp(0.0, 1.0),
                reset_time: w.resets_at,
                description: Some(format!("{:.0}% used, {origin}", w.used_percent.clamp(0.0, 100.0))),
            })
        })
        .collect();
    (!buckets.is_empty()).then_some(buckets)
}

/// Build Anthropic Claude usage buckets (`5h` & `weekly`) matching Antigravity's `QuotaBucket`
/// model. A reading a session reported (`hearth quota report claude-plan`) is used when it is the newest one, then an
/// optional `<hearth_state_dir>/claude-quota.json` snapshot when present and fresh,
/// otherwise computes accurate local rolling 5-hour and 7-day activity/token telemetry from the
/// scanned Claude JSONL sessions.
pub fn compute_claude_usage_buckets(
    sessions: &[SessionRecord],
    now: DateTime<Utc>,
    hearth_state_dir: &Path,
) -> Vec<QuotaBucket> {
    if let Some(reported) = reported_buckets(now, hearth_state_dir) {
        return reported;
    }
    // 1. Optional exact rate-limit snapshot mirrored to ~/.hearth/claude-quota.json
    let quota_file = hearth_state_dir.join("claude-quota.json");
    if let Ok(raw) = std::fs::read_to_string(&quota_file) {
        if let Ok(v) = serde_json::from_str::<Value>(&raw) {
            let has_captured_at = v.get("captured_at").and_then(parse_reset_time).is_some();
            let expire_cutoff = now - Duration::minutes(5);
            let mut exact = Vec::new();
            for (key, id, name, window) in [
                ("five_hour", "claude-5h", "Claude 5-Hour Limit Remaining", "5h"),
                ("seven_day", "claude-weekly", "Claude 7-Day Limit Remaining", "weekly"),
            ] {
                if let Some(obj) = v.get(key) {
                    if let Some(used_pct) = obj.get("used_percentage").and_then(|x| x.as_f64()) {
                        let reset_time = obj.get("resets_at").and_then(parse_reset_time);
                        if key == "five_hour" && has_captured_at {
                            if let Some(rt) = reset_time {
                                let has_newer_activity = sessions.iter().any(|s| {
                                    s.provider == Provider::Anthropic
                                        && s.updated_at.is_some_and(|ts| ts > rt)
                                });
                                if rt < expire_cutoff && has_newer_activity {
                                    continue;
                                }
                            }
                        }
                        let rem = ((100.0 - used_pct) / 100.0).clamp(0.0, 1.0);
                        exact.push(QuotaBucket {
                            provider: Provider::Anthropic,
                            group: "Claude Models".to_string(),
                            id: id.to_string(),
                            name: name.to_string(),
                            window: window.to_string(),
                            remaining_fraction: rem,
                            reset_time,
                            description: Some(format!("{:.0}% used", used_pct.clamp(0.0, 100.0))),
                        });
                    }
                }
            }
            if !exact.is_empty() {
                return exact;
            }
        }
    }

    // 2. Local rolling 5h & 7d telemetry computed directly from scanned Claude sessions
    if !sessions.iter().any(|s| s.provider == Provider::Anthropic) {
        return Vec::new();
    }
    let cutoff_5h = now - Duration::hours(5);
    let cutoff_7d = now - Duration::days(7);
    let mut tok_5h = TokenUsage::default();
    let mut sess_5h = 0usize;
    let mut earliest_5h: Option<DateTime<Utc>> = None;
    let mut tok_7d = TokenUsage::default();
    let mut sess_7d = 0usize;

    for s in sessions {
        if s.provider != Provider::Anthropic {
            continue;
        }
        let Some(ts) = s.updated_at else {
            continue;
        };
        if ts >= cutoff_7d {
            tok_7d.add(s.tokens);
            sess_7d += 1;
        }
        if ts >= cutoff_5h {
            tok_5h.add(s.tokens);
            sess_5h += 1;
            if earliest_5h.is_none_or(|e| ts < e) {
                earliest_5h = Some(ts);
            }
        }
    }

    // Soft reference envelopes for local visual budget gauge (Pro/Max typical 5h & 7d output+input)
    let billable_5h = tok_5h.input + tok_5h.output + (tok_5h.cache_read / 10);
    let billable_7d = tok_7d.input + tok_7d.output + (tok_7d.cache_read / 10);
    let rem_5h = (1.0 - (billable_5h as f64 / 25_000_000.0)).clamp(0.05, 1.0);
    let rem_7d = (1.0 - (billable_7d as f64 / 180_000_000.0)).clamp(0.05, 1.0);

    let cache_total = tok_5h.input + tok_5h.cache_read + tok_5h.cache_creation;
    let cache_pct = if cache_total > 0 {
        ((tok_5h.cache_read as f64 / cache_total as f64) * 100.0).round() as u32
    } else {
        0
    };

    vec![
        QuotaBucket {
            provider: Provider::Anthropic,
            group: "Claude Models".to_string(),
            id: "claude-5h".to_string(),
            name: "Claude 5h Est.".to_string(),
            window: "5h".to_string(),
            remaining_fraction: rem_5h,
            reset_time: earliest_5h.map(|t| t + Duration::hours(5)),
            description: Some(format!(
                "{} tok · {} sess · {}% cache (est.)",
                format_tokens(tok_5h.total()),
                sess_5h,
                cache_pct
            )),
        },
        QuotaBucket {
            provider: Provider::Anthropic,
            group: "Claude Models".to_string(),
            id: "claude-weekly".to_string(),
            name: "Claude 7d Est.".to_string(),
            window: "weekly".to_string(),
            remaining_fraction: rem_7d,
            reset_time: None,
            description: Some(format!(
                "{} tok · {} sess (est.)",
                format_tokens(tok_7d.total()),
                sess_7d
            )),
        },
    ]
}
