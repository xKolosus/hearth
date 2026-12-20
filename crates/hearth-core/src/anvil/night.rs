//! The night window: long exclusive jobs (a bench that holds the whole machine for most of an hour) wait for it, so
//! they do not block everyone else through the working day. Pure: the caller passes the time; the zone is the
//! machine's own unless a test pins an offset.

use super::learned::LearnedWeight;
use super::weight::{JobKind, Weight};
use chrono::{DateTime, FixedOffset, Local, NaiveTime, Utc};
use serde::{Deserialize, Serialize};

/// The window when the config has none, or a bad one.
pub const DEFAULT_NIGHT_WINDOW: &str = "22:00-08:00";
/// An exclusive job expected to run longer than this many minutes is "long".
pub const DEFAULT_LONG_EXCLUSIVE_MINUTES: u32 = 20;

/// Local clock hours when long exclusive jobs may start. It may wrap past midnight (22:00-08:00).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NightWindow {
    pub start: NaiveTime,
    pub end: NaiveTime,
}

impl Default for NightWindow {
    fn default() -> Self {
        Self {
            start: NaiveTime::from_hms_opt(22, 0, 0).unwrap_or_default(),
            end: NaiveTime::from_hms_opt(8, 0, 0).unwrap_or_default(),
        }
    }
}

fn parse_clock(s: &str) -> Option<NaiveTime> {
    NaiveTime::parse_from_str(s.trim(), "%H:%M").ok()
}

impl NightWindow {
    /// "HH:MM-HH:MM". `None` for anything else, and for a window with the same start and end (no hours, or all).
    pub fn parse(s: &str) -> Option<NightWindow> {
        let (a, b) = s.split_once('-')?;
        let (start, end) = (parse_clock(a)?, parse_clock(b)?);
        (start != end).then_some(NightWindow { start, end })
    }

    /// The window the text names, or the default when it is not one.
    pub fn parse_or_default(s: &str) -> NightWindow {
        Self::parse(s).unwrap_or_default()
    }

    /// Whether local time `t` is inside: the start counts, the end does not.
    pub fn contains(&self, t: NaiveTime) -> bool {
        if self.start < self.end {
            t >= self.start && t < self.end
        } else {
            t >= self.start || t < self.end
        }
    }

    /// The opening time as shown to people: "22:00".
    pub fn opens_at(&self) -> String {
        self.start.format("%H:%M").to_string()
    }
}

/// Why a queued slot waits for the night, as every front end shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Deferral {
    pub opens_at: String,
    pub kind: JobKind,
    pub long_minutes: u32,
}

impl Deferral {
    /// "waits for 22:00 (bench > 20 min)".
    pub fn line(&self) -> String {
        format!("waits for {} ({} > {} min)", self.opens_at, self.kind.as_str(), self.long_minutes)
    }
}

/// The window and the length that counts as long.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NightRule {
    pub window: NightWindow,
    pub long_minutes: u32,
    /// Pins the zone (tests); `None` is the machine's local zone.
    offset: Option<FixedOffset>,
}

impl Default for NightRule {
    fn default() -> Self {
        Self { window: NightWindow::default(), long_minutes: DEFAULT_LONG_EXCLUSIVE_MINUTES, offset: None }
    }
}

impl NightRule {
    /// From the config's two settings; a window that does not parse is the default one.
    pub fn from_settings(window: &str, long_minutes: u32) -> NightRule {
        NightRule { window: NightWindow::parse_or_default(window), long_minutes, offset: None }
    }

    /// Reads local time at a fixed offset from UTC instead of the machine's zone (tests).
    pub fn at_offset(mut self, offset: FixedOffset) -> NightRule {
        self.offset = Some(offset);
        self
    }

    pub fn local_time(&self, now: DateTime<Utc>) -> NaiveTime {
        match self.offset {
            Some(o) => now.with_timezone(&o).time(),
            None => now.with_timezone(&Local).time(),
        }
    }

    pub fn is_open(&self, now: DateTime<Utc>) -> bool {
        self.window.contains(self.local_time(now))
    }

    /// Long and exclusive: it holds the whole machine for more than `long_minutes`. An unknown length is not long.
    pub fn is_long_exclusive(&self, weight: &Weight, expected_secs: Option<u32>) -> bool {
        weight.exclusive && expected_secs.is_some_and(|s| u64::from(s) > u64::from(self.long_minutes) * 60)
    }

    pub fn deferral(&self, kind: JobKind) -> Deferral {
        Deferral { opens_at: self.window.opens_at(), kind, long_minutes: self.long_minutes }
    }
}

/// How long a job is expected to run, for the night rule: its own `--minutes` if given, else the learned typical
/// run of the command, else its `--max-minutes`.
pub fn expected_run_secs(asked: Option<u32>, learned: Option<&LearnedWeight>, max_minutes: Option<u32>) -> Option<u32> {
    asked
        .or_else(|| learned.filter(|l| l.is_trusted()).map(LearnedWeight::expected_secs))
        .or_else(|| max_minutes.map(|m| m.saturating_mul(60)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anvil::Usage;
    use chrono::TimeZone;

    fn t(h: u32, m: u32) -> NaiveTime {
        NaiveTime::from_hms_opt(h, m, 0).unwrap()
    }

    #[test]
    fn a_window_wraps_past_midnight_and_counts_its_start_not_its_end() {
        let w = NightWindow::parse("22:00-08:00").unwrap();
        assert!(w.contains(t(22, 0)) && w.contains(t(23, 59)) && w.contains(t(0, 0)) && w.contains(t(7, 59)));
        assert!(!w.contains(t(8, 0)) && !w.contains(t(14, 0)) && !w.contains(t(21, 59)));
        let day = NightWindow::parse("09:30-17:00").unwrap();
        assert!(day.contains(t(9, 30)) && !day.contains(t(17, 0)) && !day.contains(t(3, 0)));
        assert_eq!(w.opens_at(), "22:00");
    }

    #[test]
    fn bad_windows_fall_back_to_the_default() {
        for bad in ["", "22:00", "22:00-", "25:00-08:00", "22:00-08:61", "night", "22:00-22:00", "22-8", "22:00 to 08:00"] {
            assert_eq!(NightWindow::parse(bad), None, "{bad:?}");
            assert_eq!(NightWindow::parse_or_default(bad), NightWindow::default(), "{bad:?}");
        }
        assert_eq!(NightWindow::parse(" 7:05 - 23:10 ").unwrap(), NightWindow { start: t(7, 5), end: t(23, 10) });
        assert_eq!(NightWindow::default(), NightWindow::parse(DEFAULT_NIGHT_WINDOW).unwrap());
    }

    #[test]
    fn the_rule_reads_local_time_at_its_offset() {
        let rule = NightRule::default().at_offset(FixedOffset::east_opt(3600).unwrap());
        let utc = Utc.with_ymd_and_hms(2026, 12, 20, 21, 0, 0).unwrap();
        assert_eq!(rule.local_time(utc), t(22, 0));
        assert!(rule.is_open(utc));
        assert!(!rule.is_open(utc - chrono::Duration::minutes(1)));
    }

    #[test]
    fn long_means_exclusive_and_over_the_threshold() {
        let rule = NightRule::default();
        let alone = Weight::exclusive();
        assert!(rule.is_long_exclusive(&alone, Some(21 * 60)));
        assert!(!rule.is_long_exclusive(&alone, Some(20 * 60)), "exactly the threshold is not more than it");
        assert!(!rule.is_long_exclusive(&alone, None), "an unknown length is not long");
        let shared = crate::anvil::JobKind::Build.default_weight();
        assert!(!rule.is_long_exclusive(&shared, Some(600 * 60)));
        let tight = NightRule::from_settings("22:00-08:00", 5);
        assert!(tight.is_long_exclusive(&alone, Some(6 * 60)));
        assert_eq!(rule.deferral(JobKind::Bench).line(), "waits for 22:00 (bench > 20 min)");
    }

    #[test]
    fn expected_minutes_come_from_the_ask_then_the_learned_run_then_the_cap() {
        let now = Utc.with_ymd_and_hms(2026, 12, 20, 12, 0, 0).unwrap();
        let usage = Usage { peak_cores: 1.0, peak_ram_mb: 1.0, disk_mb: 0.0, secs: 3000.0 };
        let mut learned = LearnedWeight::first("k", usage, now);
        learned.observe(usage, now);
        assert_eq!(expected_run_secs(Some(600), Some(&learned), Some(90)), Some(600));
        assert_eq!(expected_run_secs(None, Some(&learned), Some(90)), Some(3000));
        assert_eq!(expected_run_secs(None, None, Some(90)), Some(5400));
        assert_eq!(expected_run_secs(None, None, None), None);
        let untrusted = LearnedWeight::first("k", usage, now);
        assert_eq!(expected_run_secs(None, Some(&untrusted), Some(90)), Some(5400), "one sample is not trusted yet");
    }
}
