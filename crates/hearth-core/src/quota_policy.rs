//! Quota domain policy — pure rules for interpreting provider rate-limit buckets.
//!
//! Keeps UI/TUI/CLI presentation layers free of ad-hoc string matching and guarantees
//! consistent, truthful quota summaries across every front-end:
//! - The summary shows a plan's **tightest** window: the one with the least left. A window below its route floor
//!   is therefore never hidden behind a roomier one (a 5h window at 100% never covers a weekly one at 0.6%).
//! - A window the provider reported beats one Hearth estimated: estimates are only the summary when nothing was
//!   reported, so a guess never hides a reported window below the floor.
//! - Local fallback telemetry (when no exact rate-limit file exists) is explicitly marked
//!   as an estimate (`is_estimate = true`) so zero recent local activity is never mistaken
//!   for live server quota.
//! - Labels say what the number is: "5h 27% left".

use crate::model::{format_until, Provider, QuotaBucket};
use chrono::{DateTime, Utc};

/// A window with no more left than this is used up.
const NOTHING_LEFT: f64 = 0.005;

/// Compact, truthful quota summary for a single provider pill or status line.
#[derive(Debug, Clone, PartialEq)]
pub struct ProviderQuotaSummary {
    /// Short display label (e.g. `"5h 27% left"`, `"Wk 0% left"`, `"~est"`, `"~5h 82% left"`, `"--"`).
    pub label: String,
    /// True when a hard server cap (any reported window at `0%`) is currently blocking usage.
    pub is_blocked: bool,
    /// True when computed from local session telemetry rather than a live server quota report.
    pub is_estimate: bool,
    /// The tightest window's remaining fraction (`0.0..=1.0`) for gauge rendering, if available.
    pub remaining_fraction: Option<f64>,
    /// The tightest window's own name as the source gives it (`"5h"`, `"weekly"`), if any.
    pub window: Option<String>,
}

impl ProviderQuotaSummary {
    /// The number alone, for a chip with no room for the window: `"27%"`, `"~82%"`, `"--"`.
    pub fn short_label(&self) -> String {
        match self.remaining_fraction {
            Some(f) => format!("{}{}%", if self.is_estimate { "~" } else { "" }, percent(f)),
            None => "--".to_string(),
        }
    }

    /// Whether the shown (tightest) window is below `floor_percent`: the floor a route on this plan is skipped at.
    /// An estimate is never below a floor: routes check reported windows only.
    pub fn below_floor(&self, floor_percent: u32) -> bool {
        !self.is_estimate && self.remaining_fraction.is_some_and(|f| f < f64::from(floor_percent) / 100.0)
    }
}

/// Whole percent of a remaining fraction, clamped to `0..=100`.
fn percent(fraction: f64) -> u32 {
    (fraction.clamp(0.0, 1.0) * 100.0).round() as u32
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

/// Whether the window started over since it was read: its number says nothing about now. An estimate is made anew each
/// time, so it is never past.
pub fn reset_passed(bucket: &QuotaBucket, now: DateTime<Utc>) -> bool {
    !is_estimated_bucket(bucket) && bucket.reset_time.is_some_and(|t| t <= now)
}

/// "gemini-4-neon-high" and "Gemini Pro" are both the "gemini" family; agy's quota groups are per family.
pub(crate) fn family(model: &str) -> String {
    model.to_ascii_lowercase().split(['-', ' ', '_']).next().unwrap_or_default().to_string()
}

/// The windows that say what is left of each plan, those that started over since left out. A plan that keeps a limit for
/// each family of models (Antigravity: Gemini apart from Claude and GPT) is spoken for by the family of `model_of`, the
/// model in use there. With none known, by the family with the most left: the plan works while one of them has room.
pub fn counting_windows(buckets: &[QuotaBucket], model_of: impl Fn(Provider) -> Option<String>, now: DateTime<Utc>) -> Vec<QuotaBucket> {
    let mut out = Vec::new();
    for provider in Provider::all_and(buckets.iter().map(|b| b.provider)) {
        let mine = || buckets.iter().filter(move |b| b.provider == provider);
        let live = |group: &str| -> Vec<QuotaBucket> { mine().filter(|b| b.group == group && !reset_passed(b, now)).cloned().collect() };
        let mut groups: Vec<&str> = mine().map(|b| b.group.as_str()).collect();
        groups.sort_unstable();
        groups.dedup();
        let family = model_of(provider).map(|m| family(&m)).filter(|f| !f.is_empty());
        let own = family.and_then(|f| groups.iter().find(|g| g.to_ascii_lowercase().contains(&f)));
        out.extend(match own {
            Some(group) if groups.len() > 1 => live(group),
            _ => {
                // A guess never speaks over a number the provider gave.
                let rank = |of: &Vec<QuotaBucket>| {
                    let s = summarize_provider_quota(of, provider);
                    (!s.is_estimate, s.remaining_fraction.unwrap_or(-1.0))
                };
                let better = |a: &Vec<QuotaBucket>, b: &Vec<QuotaBucket>| {
                    let (a, b) = (rank(a), rank(b));
                    a.0.cmp(&b.0).then(a.1.total_cmp(&b.1))
                };
                groups.iter().map(|g| live(g)).max_by(better).unwrap_or_default()
            }
        });
    }
    out
}

/// The window that stops `provider` now: one it reported with nothing left. Of several, the one that starts over last.
/// `counting` is what `counting_windows` gives.
pub fn used_up(counting: &[QuotaBucket], provider: Provider) -> Option<&QuotaBucket> {
    counting
        .iter()
        .filter(|b| b.provider == provider && !is_estimated_bucket(b) && b.remaining_fraction <= NOTHING_LEFT)
        .max_by_key(|b| b.reset_time)
}

/// `"week limit used up, resets in 2d 3h"`.
pub fn used_up_words(bucket: &QuotaBucket, now: DateTime<Utc>) -> String {
    let resets = bucket.reset_time.map(|t| format!(", resets in {}", format_until(Some(t), now))).unwrap_or_default();
    format!("{} limit used up{resets}", window_name(bucket))
}

/// The window with the least left among `buckets`: reported windows first, estimates only when nothing was
/// reported. Ties keep the first in source order.
pub fn tightest_window<'a>(buckets: &[&'a QuotaBucket]) -> Option<&'a QuotaBucket> {
    let reported: Vec<&QuotaBucket> = buckets.iter().copied().filter(|b| !is_estimated_bucket(b)).collect();
    let pool = if reported.is_empty() { buckets.to_vec() } else { reported };
    pool.into_iter().fold(None, |best: Option<&QuotaBucket>, b| match best {
        Some(cur) if cur.remaining_fraction <= b.remaining_fraction => Some(cur),
        _ => Some(b),
    })
}

/// The quota floor (percent) of the route that runs on `provider`: `routes.floors` for it, else the default.
pub fn provider_floor_percent(routes: &crate::route::RouteConfig, provider: Provider) -> u32 {
    let route = crate::route::Route::of(provider);
    u32::try_from(routes.floor_percent(route).clamp(0, 100)).unwrap_or(0)
}

/// A window's name for people: `"5h"`, `"week"`, `"7 days"` as the source says, never the raw `"weekly"`.
pub fn window_name(bucket: &QuotaBucket) -> String {
    let w = bucket.window.trim();
    if w.eq_ignore_ascii_case("weekly") || w.eq_ignore_ascii_case("week") || w.eq_ignore_ascii_case("7d") {
        "week".to_string()
    } else if w.is_empty() {
        bucket.name.clone()
    } else {
        w.to_string()
    }
}

/// Evaluates the governing quota state for `provider` across all scanned `buckets`: its tightest window.
pub fn summarize_provider_quota(
    buckets: &[QuotaBucket],
    provider: Provider,
) -> ProviderQuotaSummary {
    let prov: Vec<&QuotaBucket> = buckets
        .iter()
        .filter(|b| b.provider == provider)
        .collect();
    let Some(tight) = tightest_window(&prov) else {
        return ProviderQuotaSummary {
            label: "--".to_string(),
            is_blocked: false,
            is_estimate: false,
            remaining_fraction: None,
            window: None,
        };
    };
    let frac = tight.remaining_fraction.clamp(0.0, 1.0);
    let pct = percent(frac);
    let est = is_estimated_bucket(tight);
    let win = if tight.window.eq_ignore_ascii_case("weekly") {
        "Wk".to_string()
    } else {
        tight.window.clone()
    };
    let label = if est && pct >= 100 {
        // Nothing reported and no local spend: never a "100%" that reads as the provider's own number.
        "~est".to_string()
    } else if est {
        format!("~{win} {pct}% left")
    } else {
        format!("{win} {pct}% left")
    };
    ProviderQuotaSummary {
        label,
        is_blocked: !est && frac <= NOTHING_LEFT,
        is_estimate: est,
        remaining_fraction: Some(frac),
        window: Some(tight.window.clone()),
    }
}

/// One line for every front end: the 5h window with its reset, then the weekly one (`"5h 40% left (2h) · Wk 70% left"`).
/// A window estimated from local sessions rather than reported by the provider starts with `~` (`"~5h 82% left (3h)"`).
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
        parts.push(format!("{}5h {pct}% left ({reset})", est_mark(b5)));
    }
    if let Some(bw) = find("weekly") {
        let pct = (bw.remaining_fraction.clamp(0.0, 1.0) * 100.0).round() as u32;
        parts.push(format!("{}Wk {pct}% left", est_mark(bw)));
    }
    if parts.is_empty() {
        if let Some(first) = buckets.first() {
            let pct = (first.remaining_fraction.clamp(0.0, 1.0) * 100.0).round() as u32;
            return format!("{}{} {pct}% left", est_mark(first), first.window);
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

    #[test]
    fn a_plan_is_spoken_for_by_the_family_of_the_model_in_use() {
        let now = Utc::now();
        let of = |group: &str, window: &str, left, reset_in_hours| QuotaBucket {
            group: group.into(),
            reset_time: Some(now + chrono::Duration::hours(reset_in_hours)),
            ..bucket(Provider::Google, window, window, window, left, None)
        };
        let all = [of("Gemini Models", "5h", 0.9, 2), of("Gemini Models", "weekly", 0.67, 50), of("Claude & GPT Models", "weekly", 0.0, 50)];
        let left = |all: &[QuotaBucket], model: Option<&str>| {
            summarize_provider_quota(&counting_windows(all, |_| model.map(String::from), now), Provider::Google).remaining_fraction
        };
        assert_eq!(left(&all, Some("gemini-4-neon-high")), Some(0.67));
        assert_eq!(left(&all, Some("claude-opus-5-5-high")), Some(0.0));
        assert_eq!(left(&all, None), Some(0.67), "not known: the one that still works");
        // A window that started over counts no more, and no other family speaks for it.
        let over = [of("Gemini Models", "weekly", 0.8, 9), of("Claude & GPT Models", "5h", 0.0, -1)];
        assert_eq!(left(&over, Some("gpt-9")), None);
    }

    #[test]
    fn a_used_up_plan_says_which_window_and_until_when() {
        let now = Utc::now();
        let of = |group: &str, window: &str, left, minutes| QuotaBucket {
            group: group.into(),
            reset_time: Some(now + chrono::Duration::minutes(minutes)),
            ..bucket(Provider::Google, window, window, window, left, None)
        };
        let all = [of("Gemini Models", "5h", 0.0, 61), of("Gemini Models", "weekly", 0.0, 3000), of("Claude & GPT Models", "weekly", 0.4, 3000)];
        let said = |all: &[QuotaBucket], model: Option<&str>| {
            let counting = counting_windows(all, |_| model.map(String::from), now);
            used_up(&counting, Provider::Google).map(|b| used_up_words(b, now))
        };
        assert_eq!(said(&all, Some("gemini-9-neon")).as_deref(), Some("week limit used up, resets in 2d 2h"), "the later one");
        assert_eq!(said(&all, Some("claude-opus-9")), None);
        assert_eq!(said(&all, None), None, "not known which: one still works");
        assert_eq!(said(&[of("Gemini Models", "5h", 0.0, -1)], None), None, "it started over since");
        assert_eq!(said(&[of("Gemini Models", "5h", 0.02, 61)], None), None, "a little is left");
        let guess = bucket(Provider::Anthropic, "claude-5h", "Claude 5h Est.", "5h", 0.0, None);
        assert_eq!(used_up(&[guess], Provider::Anthropic), None, "a guess stops nothing");
    }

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
        assert_eq!(s.label, "Wk 0% left");
        assert!(s.is_blocked);
        assert!(!s.is_estimate);
        assert_eq!(s.remaining_fraction, Some(0.0));
        assert_eq!(s.short_label(), "0%");
    }

    #[test]
    fn the_tightest_window_is_shown_even_far_above_the_old_half_percent_rule() {
        // Tonight's reading: Gemini's 5h window full, its weekly one at 0.6%. The old rule showed "5h 100%".
        let buckets = vec![
            bucket(Provider::Google, "gemini-5h", "Five Hour", "5h", 1.0, None),
            bucket(Provider::Google, "gemini-weekly", "Weekly", "weekly", 0.006, None),
            bucket(Provider::Google, "3p-5h", "Five Hour", "5h", 0.94, None),
        ];
        let s = summarize_provider_quota(&buckets, Provider::Google);
        assert_eq!(s.label, "Wk 1% left");
        assert_eq!(s.window.as_deref(), Some("weekly"));
        assert!(!s.is_blocked, "0.6% is not a block");
        assert_eq!(s.short_label(), "1%");
    }

    #[test]
    fn a_window_below_its_route_floor_is_never_hidden() {
        let floor = crate::route::RouteConfig::default().default_floor_percent;
        let cases: [&[(&str, f64)]; 4] = [
            &[("5h", 1.0), ("weekly", 0.10)],
            &[("weekly", 0.9), ("5h", 0.12), ("monthly", 0.5)],
            &[("5h", 0.14), ("weekly", 0.149)],
            &[("weekly", 0.02), ("5h", 0.02)],
        ];
        for windows in cases {
            let buckets: Vec<QuotaBucket> =
                windows.iter().map(|(w, f)| bucket(Provider::Google, w, w, w, *f, None)).collect();
            let s = summarize_provider_quota(&buckets, Provider::Google);
            let shown = s.remaining_fraction.unwrap();
            for b in buckets.iter().filter(|b| b.remaining_fraction < f64::from(floor) / 100.0) {
                assert!(shown <= b.remaining_fraction, "{windows:?}: {} is hidden behind {}", b.window, s.label);
            }
            assert!(s.below_floor(floor), "{windows:?}: {}", s.label);
            assert!(s.label.ends_with("% left"), "{}", s.label);
        }
    }

    #[test]
    fn a_reported_window_beats_a_tighter_estimate() {
        let buckets = vec![
            bucket(Provider::Anthropic, "claude-5h", "Claude 5h Est.", "5h", 0.05, Some("(est.)")),
            bucket(Provider::Anthropic, "claude-weekly", "Weekly", "weekly", 0.12, None),
        ];
        let s = summarize_provider_quota(&buckets, Provider::Anthropic);
        assert_eq!(s.label, "Wk 12% left", "the reported window below the floor shows, not the guess");
        assert!(s.below_floor(15));
        assert!(!s.is_estimate);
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
                1.0,
                Some("1M tok · 2 sess (est.)"),
            ),
        ];
        let s = summarize_provider_quota(&buckets, Provider::Anthropic);
        assert_eq!(s.label, "~est");
        assert!(s.is_estimate);
        assert!(!s.is_blocked);
        assert_eq!(s.short_label(), "~100%");
        assert!(!s.below_floor(15), "an estimate is never below a floor");

        let mut tighter = buckets.clone();
        tighter[1].remaining_fraction = 0.9;
        let s = summarize_provider_quota(&tighter, Provider::Anthropic);
        assert_eq!(s.label, "~Wk 90% left", "the tighter estimate, still marked");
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
        assert_eq!(s.label, "~5h 82% left");
        assert!(s.is_estimate);
        assert!(!s.is_blocked);
        assert_eq!(s.short_label(), "~82%");
    }

    #[test]
    fn live_exact_five_hour_quota_renders_clean_percentage() {
        let buckets = vec![
            bucket(Provider::Google, "gemini-weekly", "Weekly Limit Remaining", "weekly", 0.815, None),
            bucket(Provider::Google, "gemini-5h", "Five Hour Limit Remaining", "5h", 0.269, None),
        ];
        let s = summarize_provider_quota(&buckets, Provider::Google);
        assert_eq!(s.label, "5h 27% left");
        assert!(!s.is_estimate);
        assert!(!s.is_blocked);
        assert_eq!(summarize_provider_quota(&buckets, Provider::Groq).label, "--");
    }

    #[test]
    fn floors_follow_the_route_config_and_window_names_read_as_words() {
        let mut routes = crate::route::RouteConfig::default();
        assert_eq!(provider_floor_percent(&routes, Provider::Google), routes.default_floor_percent);
        routes.floors.insert("claude-plan".into(), 30);
        assert_eq!(provider_floor_percent(&routes, Provider::Anthropic), 30);
        let b = bucket(Provider::Google, "w", "Weekly", "weekly", 0.5, None);
        assert_eq!(window_name(&b), "week");
        assert_eq!(window_name(&bucket(Provider::Google, "h", "Five", "5h", 0.5, None)), "5h");
    }

    #[test]
    fn the_one_line_summary_marks_estimated_windows_and_only_those() {
        let now = Utc::now();
        let est5 = bucket(Provider::Anthropic, "claude-5h", "5h (est.)", "5h", 0.82, None);
        let live_wk = bucket(Provider::Anthropic, "claude-weekly", "Weekly", "weekly", 0.7, None);
        let line = format_quota_summary(&[est5.clone(), live_wk.clone()], now);
        assert!(line.starts_with("~5h 82% left ("), "got {line}");
        assert!(line.ends_with(" · Wk 70% left"), "got {line}");

        let est_wk = bucket(Provider::Anthropic, "claude-weekly", "Weekly", "weekly", 0.4, Some("local activity (est.)"));
        assert_eq!(format_quota_summary(&[est_wk], now), "~Wk 40% left");

        let other = bucket(Provider::Anthropic, "x", "Daily (est)", "daily", 0.5, None);
        assert_eq!(format_quota_summary(&[other], now), "~daily 50% left");
    }
}
