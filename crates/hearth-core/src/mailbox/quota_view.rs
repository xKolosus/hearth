//! The quota a wake depends on, read from the snapshot's quota buckets: Claude's weekly and 5-hour use, and the
//! 5-hour window left in the agy model group the session runs on. Pure.

use super::delivery_policy::QuotaView;
use crate::model::{Provider, QuotaBucket};

const FIVE_HOUR: &str = "5h";
const WEEKLY: &str = "weekly";
/// agy groups its quota by model family; a session on a family no group names is judged by the tightest group.
const FAMILIES: [&str; 2] = ["gemini", "claude"];

/// What `decide` needs for a session of `provider` running `model`.
pub fn quota_view(provider: Provider, model: &str, buckets: &[QuotaBucket]) -> QuotaView {
    match provider {
        Provider::Anthropic => QuotaView {
            claude_weekly_used_pct: used_pct(buckets, WEEKLY),
            claude_five_hour_used_pct: used_pct(buckets, FIVE_HOUR),
            agy_five_hour_left_pct: None,
        },
        Provider::Google => QuotaView {
            claude_weekly_used_pct: None,
            claude_five_hour_used_pct: None,
            agy_five_hour_left_pct: agy_left_pct(model, buckets),
        },
        Provider::OpenCode
        | Provider::OpenRouter
        | Provider::Mistral
        | Provider::Groq
        | Provider::GoogleApi
        | Provider::Vercel
        | Provider::Added(_) => QuotaView::default(),
    }
}

fn used_pct(buckets: &[QuotaBucket], window: &str) -> Option<f64> {
    buckets
        .iter()
        .filter(|b| b.provider == Provider::Anthropic && b.window == window)
        .map(|b| (1.0 - b.remaining_fraction.clamp(0.0, 1.0)) * 100.0)
        .reduce(f64::max)
}

fn agy_left_pct(model: &str, buckets: &[QuotaBucket]) -> Option<f64> {
    let five_hour: Vec<&QuotaBucket> =
        buckets.iter().filter(|b| b.provider == Provider::Google && b.window == FIVE_HOUR).collect();
    let model = model.to_ascii_lowercase();
    let family = FAMILIES.iter().find(|f| model.contains(*f));
    let in_family: Vec<&&QuotaBucket> = five_hour
        .iter()
        .filter(|b| family.is_some_and(|f| b.group.to_ascii_lowercase().contains(*f)))
        .collect();
    let chosen: Vec<&QuotaBucket> =
        if in_family.is_empty() { five_hour.clone() } else { in_family.into_iter().copied().collect() };
    chosen.iter().map(|b| b.remaining_fraction.clamp(0.0, 1.0) * 100.0).reduce(f64::min)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bucket(provider: Provider, group: &str, window: &str, remaining: f64) -> QuotaBucket {
        QuotaBucket {
            provider,
            group: group.into(),
            id: format!("{group}-{window}"),
            name: group.into(),
            window: window.into(),
            remaining_fraction: remaining,
            reset_time: None,
            description: None,
        }
    }

    fn close(a: Option<f64>, b: f64) -> bool {
        a.is_some_and(|a| (a - b).abs() < 1e-9)
    }

    #[test]
    fn claude_use_is_read_from_its_weekly_and_five_hour_buckets() {
        let b = [
            bucket(Provider::Anthropic, "Claude Models", "weekly", 0.15),
            bucket(Provider::Anthropic, "Claude Models", "5h", 0.60),
            bucket(Provider::Google, "Gemini Models", "5h", 0.01),
        ];
        let q = quota_view(Provider::Anthropic, "claude-opus-5-5", &b);
        assert!(close(q.claude_weekly_used_pct, 85.0));
        assert!(close(q.claude_five_hour_used_pct, 40.0));
        assert_eq!(q.agy_five_hour_left_pct, None, "agy's quota never holds Claude");
    }

    #[test]
    fn agy_is_judged_by_its_own_model_groups_five_hour_window() {
        let b = [
            bucket(Provider::Google, "Gemini Models", "5h", 0.66),
            bucket(Provider::Google, "Gemini Models", "weekly", 0.02),
            bucket(Provider::Google, "Claude Models", "5h", 0.10),
            bucket(Provider::Anthropic, "Claude Models", "5h", 0.0),
        ];
        assert!(close(quota_view(Provider::Google, "Gemini 4 Neon", &b).agy_five_hour_left_pct, 66.0));
        assert!(close(quota_view(Provider::Google, "claude-sonnet-5-5", &b).agy_five_hour_left_pct, 10.0));
        assert!(close(quota_view(Provider::Google, "mystery", &b).agy_five_hour_left_pct, 10.0), "the tightest group");
        assert_eq!(quota_view(Provider::Google, "gemini", &[]).agy_five_hour_left_pct, None);
        assert_eq!(quota_view(Provider::Anthropic, "opus", &[]), QuotaView::default());
    }
}
