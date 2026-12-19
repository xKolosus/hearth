//! Quota domain policy — pure rules for interpreting provider rate-limit buckets.
//!
//! Keeps UI/TUI/CLI presentation layers free of ad-hoc string matching and guarantees
//! consistent, truthful quota summaries across every front-end:
//! - A live weekly cap at `0%` overrides a nominal `5h 100%` window (`is_blocked = true`).
//! - Local fallback telemetry (when no exact rate-limit file exists) is explicitly marked
//!   as an estimate (`is_estimate = true`) so zero recent local activity is never mistaken
//!   for live server quota.

use crate::model::{format_until, Provider, QuotaBucket};
use chrono::{DateTime, Utc};

/// Compact, truthful quota summary for a single provider pill or status line.
#[derive(Debug, Clone, PartialEq)]
pub struct ProviderQuotaSummary {
    /// Short display label (e.g. `"5h 27%"`, `"Wk 0%"`, `"~est"`, `"~5h 82%"`, `"--"`).
    pub label: String,
    /// True when a hard server cap (`0%` weekly or `0%` 5h) is currently blocking usage.
    pub is_blocked: bool,
    /// True when computed from local session telemetry rather than a live server quota report.
    pub is_estimate: bool,
    /// Governing remaining fraction (`0.0..=1.0`) for gauge rendering, if available.
    pub remaining_fraction: Option<f64>,
}

/// Returns `true` when `bucket` was synthesized from local session telemetry rather than
/// fetched from a provider quota API or exact rate-limit snapshot.
pub fn is_estimated_bucket(bucket: &QuotaBucket) -> bool {
    let name_l = bucket.name.to_ascii_lowercase();
    let desc_l = bucket
        .description
        .as_deref()
        .unwrap_or("")
        .to_ascii_lowercase();
    name_l.contains("est.") || name_l.contains("(est)") || desc_l.contains("(est.)")
}

/// Evaluates the governing quota state for `provider` across all scanned `buckets`.
pub fn summarize_provider_quota(
    buckets: &[QuotaBucket],
    provider: Provider,
) -> ProviderQuotaSummary {
    let prov: Vec<&QuotaBucket> = buckets
        .iter()
        .filter(|b| b.provider == provider)
        .collect();
    if prov.is_empty() {
        return ProviderQuotaSummary {
            label: "--".to_string(),
            is_blocked: false,
            is_estimate: false,
            remaining_fraction: None,
        };
    }

    let find_window = |needle: &str| {
        prov.iter().copied().find(|b| {
            b.window.eq_ignore_ascii_case(needle)
                || b.id.to_ascii_lowercase().contains(needle)
                || b.name.to_ascii_lowercase().contains(needle)
        })
    };

    let b5 = find_window("5h");
    let bw = find_window("weekly");

    // 1. Live weekly exhaustion always takes precedence over a nominal 5h window.
    if let Some(w) = bw {
        if !is_estimated_bucket(w) && w.remaining_fraction <= 0.005 {
            return ProviderQuotaSummary {
                label: "Wk 0%".to_string(),
                is_blocked: true,
                is_estimate: false,
                remaining_fraction: Some(0.0),
            };
        }
    }

    // 2. Governing 5h bucket (live vs local estimate).
    if let Some(h5) = b5 {
        let frac = h5.remaining_fraction.clamp(0.0, 1.0);
        let pct = (frac * 100.0).round() as u32;
        let est = is_estimated_bucket(h5);
        if est {
            let label = if pct >= 100 {
                "~est".to_string()
            } else {
                format!("~5h {pct}%")
            };
            return ProviderQuotaSummary {
                label,
                is_blocked: false,
                is_estimate: true,
                remaining_fraction: Some(frac),
            };
        }
        return ProviderQuotaSummary {
            label: format!("5h {pct}%"),
            is_blocked: frac <= 0.005,
            is_estimate: false,
            remaining_fraction: Some(frac),
        };
    }

    // 3. Fallback to weekly or first available bucket.
    let chosen = bw.unwrap_or(prov[0]);
    let frac = chosen.remaining_fraction.clamp(0.0, 1.0);
    let pct = (frac * 100.0).round() as u32;
    let est = is_estimated_bucket(chosen);
    let win = if chosen.window.eq_ignore_ascii_case("weekly") {
        "Wk"
    } else {
        chosen.window.as_str()
    };
    let label = if est {
        format!("~{win} {pct}%")
    } else {
        format!("{win} {pct}%")
    };
    ProviderQuotaSummary {
        label,
        is_blocked: !est && frac <= 0.005,
        is_estimate: est,
        remaining_fraction: Some(frac),
    }
}

/// One line for every front end: the 5h window with its reset, then the weekly one (`"5h 40% (2h) · Wk 70%"`).
/// A window estimated from local sessions rather than reported by the provider starts with `~` (`"~5h 82% (3h)"`).
pub fn format_quota_summary(buckets: &[QuotaBucket], now: DateTime<Utc>) -> String {
    if buckets.is_empty() {
        return "Quota: click Quota to refresh".to_string();
    }
    let find = |needle: &str| {
        buckets.iter().find(|b| {
            b.window.eq_ignore_ascii_case(needle)
                || b.id.to_ascii_lowercase().contains(needle)
                || b.name.to_ascii_lowercase().contains(needle)
        })
    };
    let mut parts = Vec::new();
    if let Some(b5) = find("5h") {
        let pct = (b5.remaining_fraction.clamp(0.0, 1.0) * 100.0).round() as u32;
        let reset = format_until(b5.reset_time, now);
        parts.push(format!("{}5h {pct}% ({reset})", est_mark(b5)));
    }
    if let Some(bw) = find("weekly") {
        let pct = (bw.remaining_fraction.clamp(0.0, 1.0) * 100.0).round() as u32;
        parts.push(format!("{}Wk {pct}%", est_mark(bw)));
    }
    if parts.is_empty() {
        if let Some(first) = buckets.first() {
            let pct = (first.remaining_fraction.clamp(0.0, 1.0) * 100.0).round() as u32;
            return format!("{}{} {pct}%", est_mark(first), first.window);
        }
    }
    parts.join(" · ")
}

/// `"~"` for a window Hearth estimated, so no front end shows a guess as the provider's own number.
fn est_mark(bucket: &QuotaBucket) -> &'static str {
    if is_estimated_bucket(bucket) {
        "~"
    } else {
        ""
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bucket(
        provider: Provider,
        id: &str,
        name: &str,
        window: &str,
        remaining_fraction: f64,
        description: Option<&str>,
    ) -> QuotaBucket {
        QuotaBucket {
            provider,
            group: "Group".into(),
            id: id.into(),
            name: name.into(),
            window: window.into(),
            remaining_fraction,
            reset_time: None,
            description: description.map(str::to_string),
        }
    }

    #[test]
    fn weekly_exhaustion_overrides_nominal_five_hour_hundred_percent() {
        let buckets = vec![
            bucket(Provider::Google, "3p-weekly", "Weekly Limit Remaining", "weekly", 0.0, None),
            bucket(Provider::Google, "3p-5h", "Five Hour Limit Remaining", "5h", 1.0, None),
        ];
        let s = summarize_provider_quota(&buckets, Provider::Google);
        assert_eq!(s.label, "Wk 0%");
        assert!(s.is_blocked);
        assert!(!s.is_estimate);
        assert_eq!(s.remaining_fraction, Some(0.0));
    }

    #[test]
    fn estimated_claude_zero_activity_never_claims_hundred_percent_live_quota() {
        let buckets = vec![
            bucket(
                Provider::Anthropic,
                "claude-5h",
                "Claude 5h Est.",
                "5h",
                1.0,
                Some("0 tok · 0 sess · 0% cache (est.)"),
            ),
            bucket(
                Provider::Anthropic,
                "claude-weekly",
                "Claude 7d Est.",
                "weekly",
                0.9,
                Some("1M tok · 2 sess (est.)"),
            ),
        ];
        let s = summarize_provider_quota(&buckets, Provider::Anthropic);
        assert_eq!(s.label, "~est");
        assert!(s.is_estimate);
        assert!(!s.is_blocked);
    }

    #[test]
    fn estimated_claude_with_spend_marks_tilde_prefix() {
        let buckets = vec![bucket(
            Provider::Anthropic,
            "claude-5h",
            "Claude 5h Est.",
            "5h",
            0.82,
            Some("4M tok · 1 sess (est.)"),
        )];
        let s = summarize_provider_quota(&buckets, Provider::Anthropic);
        assert_eq!(s.label, "~5h 82%");
        assert!(s.is_estimate);
        assert!(!s.is_blocked);
    }

    #[test]
    fn live_exact_five_hour_quota_renders_clean_percentage() {
        let buckets = vec![
            bucket(Provider::Google, "gemini-weekly", "Weekly Limit Remaining", "weekly", 0.815, None),
            bucket(Provider::Google, "gemini-5h", "Five Hour Limit Remaining", "5h", 0.269, None),
        ];
        let s = summarize_provider_quota(&buckets, Provider::Google);
        assert_eq!(s.label, "5h 27%");
        assert!(!s.is_estimate);
        assert!(!s.is_blocked);
    }

    #[test]
    fn the_one_line_summary_marks_estimated_windows_and_only_those() {
        let now = Utc::now();
        let est5 = bucket(Provider::Anthropic, "claude-5h", "5h (est.)", "5h", 0.82, None);
        let live_wk = bucket(Provider::Anthropic, "claude-weekly", "Weekly", "weekly", 0.7, None);
        let line = format_quota_summary(&[est5.clone(), live_wk.clone()], now);
        assert!(line.starts_with("~5h 82% ("), "got {line}");
        assert!(line.ends_with(" · Wk 70%"), "got {line}");

        let est_wk = bucket(Provider::Anthropic, "claude-weekly", "Weekly", "weekly", 0.4, Some("local activity (est.)"));
        assert_eq!(format_quota_summary(&[est_wk], now), "~Wk 40%");

        let other = bucket(Provider::Anthropic, "x", "Daily (est)", "daily", 0.5, None);
        assert_eq!(format_quota_summary(&[other], now), "~daily 50%");
    }
}
