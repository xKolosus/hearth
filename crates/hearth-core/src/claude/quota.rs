use crate::model::{format_tokens, Provider, QuotaBucket, SessionRecord, TokenUsage};
use chrono::{DateTime, Duration, Utc};
use serde_json::Value;
use std::path::Path;

/// Build Anthropic Claude usage buckets (`5h` & `weekly`) matching Antigravity's `QuotaBucket`
/// model. Uses an optional `<hearth_state_dir>/claude-quota.json` snapshot when present and fresh,
/// otherwise computes accurate local rolling 5-hour and 7-day activity/token telemetry from the
/// scanned Claude JSONL sessions.
pub fn compute_claude_usage_buckets(
    sessions: &[SessionRecord],
    now: DateTime<Utc>,
    hearth_state_dir: &Path,
) -> Vec<QuotaBucket> {
    // 1. Optional exact rate-limit snapshot mirrored to ~/.hearth/claude-quota.json
    let quota_file = hearth_state_dir.join("claude-quota.json");
    if let Ok(raw) = std::fs::read_to_string(&quota_file) {
        if let Ok(v) = serde_json::from_str::<Value>(&raw) {
            let mut exact = Vec::new();
            for (key, id, name, window) in [
                ("five_hour", "claude-5h", "Claude 5-Hour Limit Remaining", "5h"),
                ("seven_day", "claude-weekly", "Claude 7-Day Limit Remaining", "weekly"),
            ] {
                if let Some(obj) = v.get(key) {
                    if let Some(used_pct) = obj.get("used_percentage").and_then(|x| x.as_f64()) {
                        let rem = ((100.0 - used_pct) / 100.0).clamp(0.0, 1.0);
                        let reset_time = obj.get("resets_at").and_then(|r| {
                            r.as_str()
                                .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                                .map(|dt| dt.with_timezone(&Utc))
                                .or_else(|| {
                                    r.as_i64().and_then(|n| {
                                        let secs = if n > 1_000_000_000_000 { n / 1000 } else { n };
                                        DateTime::from_timestamp(secs, 0)
                                    })
                                })
                        });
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
