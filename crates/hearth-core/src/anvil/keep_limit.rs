//! How long a slot asked for through MCP is kept alive for an agent that does not release it: max(2 × its stated
//! length, 30 min) from when it was asked for or last renewed by a tool call. Past that the keeper stops renewing
//! and the lease lapses, so an agent that forgets `hearth_release_slot` no longer holds cores, or the whole
//! machine for a bench, for hours. `hearth anvil` uses the same rule to flag a hold that has run past it.

use chrono::Duration;

/// The shortest keep, for a job with no stated length or a short one.
pub const MIN_KEEP_MINUTES: i64 = 30;

/// How long a hold is kept from its last renewal.
pub fn keep_limit(expected_secs: Option<u32>) -> Duration {
    let floor = Duration::minutes(MIN_KEEP_MINUTES);
    expected_secs.map_or(floor, |s| Duration::seconds(2 * i64::from(s)).max(floor))
}

/// Whether a hold of `held` has run past what its stated length allows.
pub fn past_keep_limit(held: Duration, expected_secs: Option<u32>) -> bool {
    held > keep_limit(expected_secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hold_is_kept_twice_its_stated_length_but_never_under_half_an_hour() {
        assert_eq!(keep_limit(None), Duration::minutes(30));
        assert_eq!(keep_limit(Some(5 * 60)), Duration::minutes(30), "10 min would be under the floor");
        assert_eq!(keep_limit(Some(15 * 60)), Duration::minutes(30));
        assert_eq!(keep_limit(Some(40 * 60)), Duration::minutes(80));
    }

    #[test]
    fn only_a_hold_beyond_its_limit_is_flagged() {
        assert!(!past_keep_limit(Duration::minutes(30), None));
        assert!(past_keep_limit(Duration::minutes(31), None));
        assert!(!past_keep_limit(Duration::minutes(70), Some(40 * 60)));
    }
}
