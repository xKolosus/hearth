//! A Claude plan reading a session reports (`hearth quota report claude-plan`, the `hearth_quota_report` MCP tool).
//! Desktop-app sessions don't run the statusline, so the hub session reads the plan's usage itself and reports it
//! here. The file has the statusline snapshot's shape (`captured_at`, `five_hour`, `seven_day`, each with
//! `used_percentage` and `resets_at`) plus `source`, and route picking reads it the same way
//! (`route::live::read_claude`, the newer of the two files wins).

use super::quota::write_state_json;
use chrono::{DateTime, Datelike, Duration, NaiveDate, NaiveTime, TimeZone, Utc, Weekday};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// The reported reading, in `<hearth_state_dir>`.
pub const PLAN_READING_FILE: &str = "claude-plan-reading.json";

/// The longest `source` shown.
pub const MAX_SOURCE_CHARS: usize = 40;

/// Whether `source` can be shown as is: printable characters only, no bidi controls (U+202A to U+202E, U+2066 to
/// U+2069, and the marks U+200E, U+200F, U+061C) and no line or paragraph separators (U+2028, U+2029), so a source
/// cannot reorder or break the line it is shown in.
pub fn source_is_displayable(source: &str) -> bool {
    source.chars().all(|c| {
        !c.is_control()
            && !matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}' | '\u{061C}')
            && !matches!(c, '\u{2028}' | '\u{2029}')
    })
}

/// A validated reading: percents used, 0 to 100, and reset times still ahead of the reading. Both reset times are
/// required: without them a reading could not tell when it stops counting.
#[derive(Debug, Clone, PartialEq)]
pub struct PlanReport {
    pub five_hour_used: f64,
    pub weekly_used: f64,
    pub five_hour_resets: DateTime<Utc>,
    pub weekly_resets: DateTime<Utc>,
    pub source: String,
}

fn check_percent(name: &str, v: f64) -> Result<f64, String> {
    if v.is_finite() && (0.0..=100.0).contains(&v) {
        Ok(v)
    } else {
        Err(format!("{name} must be a percent used from 0 to 100, got {v}"))
    }
}

/// "93", "93.5" or "93%": percent used, 0 to 100.
pub fn parse_used_percent(text: &str) -> Result<f64, String> {
    let t = text.trim();
    let n = t.strip_suffix('%').unwrap_or(t).trim();
    let v: f64 = n.parse().map_err(|_| format!("'{t}' is not a percent (e.g. 93 or 93.5)"))?;
    check_percent("the percent", v)
}

/// A reset time as the CLI and the MCP tool take it, in local time: an RFC 3339 time, `HH:MM` (its next
/// occurrence), `Fri 10:00` (the next such weekday) or `2026-12-24 10:00`.
pub fn parse_reset_time(text: &str, now: DateTime<Utc>) -> Result<DateTime<Utc>, String> {
    parse_reset_time_in(text, now, &chrono::Local)
}

fn local<Tz: TimeZone>(tz: &Tz, date: NaiveDate, time: NaiveTime, text: &str) -> Result<DateTime<Utc>, String> {
    tz.from_local_datetime(&date.and_time(time))
        .earliest()
        .map(|d| d.with_timezone(&Utc))
        .ok_or_else(|| format!("'{text}' does not exist in local time (a clock change)"))
}

fn weekday(name: &str) -> Option<Weekday> {
    let n = name.to_ascii_lowercase();
    if n.len() < 3 {
        return None;
    }
    [Weekday::Mon, Weekday::Tue, Weekday::Wed, Weekday::Thu, Weekday::Fri, Weekday::Sat, Weekday::Sun]
        .into_iter()
        .find(|d| {
            let full = match d {
                Weekday::Mon => "monday",
                Weekday::Tue => "tuesday",
                Weekday::Wed => "wednesday",
                Weekday::Thu => "thursday",
                Weekday::Fri => "friday",
                Weekday::Sat => "saturday",
                Weekday::Sun => "sunday",
            };
            full.starts_with(&n)
        })
}

pub(crate) fn parse_reset_time_in<Tz: TimeZone>(text: &str, now: DateTime<Utc>, tz: &Tz) -> Result<DateTime<Utc>, String> {
    let t = text.trim();
    let bad = || format!("'{t}' is not a reset time (RFC 3339, HH:MM, 'Fri 10:00' or '2026-12-24 10:00', local time)");
    if let Ok(d) = DateTime::parse_from_rfc3339(t) {
        return Ok(d.with_timezone(&Utc));
    }
    let today = now.with_timezone(tz).date_naive();
    if let Ok(time) = NaiveTime::parse_from_str(t, "%H:%M") {
        let at = local(tz, today, time, t)?;
        return if at > now { Ok(at) } else { local(tz, today + Duration::days(1), time, t) };
    }
    if let Some((day, clock)) = t.split_once(' ') {
        if let (Ok(date), Ok(time)) = (NaiveDate::parse_from_str(day, "%Y-%m-%d"), NaiveTime::parse_from_str(clock.trim(), "%H:%M")) {
            return local(tz, date, time, t);
        }
        if let (Some(wd), Ok(time)) = (weekday(day), NaiveTime::parse_from_str(clock.trim(), "%H:%M")) {
            let ahead = (7 + wd.num_days_from_monday() as i64 - today.weekday().num_days_from_monday() as i64) % 7;
            let at = local(tz, today + Duration::days(ahead), time, t)?;
            return if at > now { Ok(at) } else { local(tz, today + Duration::days(ahead + 7), time, t) };
        }
    }
    Err(bad())
}

fn check_reset(name: &str, at: DateTime<Utc>, now: DateTime<Utc>, longest: Duration) -> Result<(), String> {
    if at <= now {
        return Err(format!("{name} {} has already passed", at.to_rfc3339()));
    }
    if at > now + longest {
        return Err(format!(
            "{name} {} is more than {} h ahead: the window is not that long",
            at.to_rfc3339(),
            longest.num_hours()
        ));
    }
    Ok(())
}

impl PlanReport {
    /// Validates every field against `now`, the time of the reading. `source` names who read it (e.g. `hub`).
    pub fn new(
        five_hour_used: f64,
        weekly_used: f64,
        five_hour_resets: DateTime<Utc>,
        weekly_resets: DateTime<Utc>,
        source: &str,
        now: DateTime<Utc>,
    ) -> Result<Self, String> {
        check_percent("five_hour_used", five_hour_used)?;
        check_percent("weekly_used", weekly_used)?;
        // A few minutes of slack past the window's length, for a reset read off a rounded clock.
        check_reset("five_hour_resets", five_hour_resets, now, Duration::hours(5) + Duration::minutes(5))?;
        check_reset("weekly_resets", weekly_resets, now, Duration::days(7) + Duration::hours(1))?;
        let source = source.trim();
        if source.is_empty() {
            return Err("source must not be empty".to_string());
        }
        if source.chars().count() > MAX_SOURCE_CHARS || !source_is_displayable(source) {
            return Err(format!(
                "source must be at most {MAX_SOURCE_CHARS} printable characters, without control or bidi characters"
            ));
        }
        Ok(Self { five_hour_used, weekly_used, five_hour_resets, weekly_resets, source: source.to_string() })
    }

    /// The statusline snapshot's shape, plus `source`.
    pub fn to_json(&self, captured: DateTime<Utc>) -> Value {
        let window = |used: f64, resets: DateTime<Utc>| json!({ "used_percentage": used, "resets_at": resets.to_rfc3339() });
        json!({
            "captured_at": captured.to_rfc3339(),
            "five_hour": window(self.five_hour_used, self.five_hour_resets),
            "seven_day": window(self.weekly_used, self.weekly_resets),
            "source": self.source,
        })
    }
}

/// Stores the reading as `<hearth_state_dir>/claude-plan-reading.json`, atomically (temp file and rename), captured
/// at `now`. Returns the file and what it holds.
pub fn write_plan_reading(hearth_state_dir: &Path, report: &PlanReport, now: DateTime<Utc>) -> Result<(PathBuf, Value), String> {
    let value = report.to_json(now);
    let path = write_state_json(hearth_state_dir, PLAN_READING_FILE, &value)?;
    Ok((path, value))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn percents_parse_with_or_without_the_sign_and_stay_in_range() {
        assert_eq!(parse_used_percent("93").unwrap(), 93.0);
        assert_eq!(parse_used_percent(" 93.5% ").unwrap(), 93.5);
        assert_eq!(parse_used_percent("0").unwrap(), 0.0);
        assert_eq!(parse_used_percent("100%").unwrap(), 100.0);
        for bad in ["-1", "100.1", "abc", "", "NaN", "inf", "93%%"] {
            assert!(parse_used_percent(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn reset_times_take_rfc3339_clock_weekday_and_date_forms() {
        // Monday 21 Dec 2026, 22:37 at UTC+1.
        let tz = FixedOffset::east_opt(3600).unwrap();
        let now = at("2026-12-21T22:37:00+01:00");
        let p = |s: &str| parse_reset_time_in(s, now, &tz);
        assert_eq!(p("2026-12-21T23:20:00+01:00").unwrap(), at("2026-12-21T22:20:00Z"));
        assert_eq!(p("23:20").unwrap(), at("2026-12-21T23:20:00+01:00"));
        // A clock time already past today is tomorrow's.
        assert_eq!(p("01:05").unwrap(), at("2026-12-22T01:05:00+01:00"));
        assert_eq!(p("Fri 10:00").unwrap(), at("2026-12-25T10:00:00+01:00"));
        assert_eq!(p("friday 10:00").unwrap(), at("2026-12-25T10:00:00+01:00"));
        // Today's weekday at a time already past is next week's.
        assert_eq!(p("Mon 09:00").unwrap(), at("2026-12-28T09:00:00+01:00"));
        assert_eq!(p("Mon 23:00").unwrap(), at("2026-12-21T23:00:00+01:00"));
        assert_eq!(p("2026-12-24 10:00").unwrap(), at("2026-12-24T10:00:00+01:00"));
        for bad in ["soon", "25:00", "Fr 10:00", "Xyz 10:00", "2026-13-01 10:00", "", "10"] {
            assert!(p(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_report_is_validated_against_its_reading_time() {
        let now = at("2026-12-21T21:37:00Z");
        let (five, week) = (now + Duration::minutes(43), now + Duration::days(3));
        let ok = PlanReport::new(93.0, 40.0, five, week, " hub ", now).unwrap();
        assert_eq!(ok.source, "hub");
        let err = |r: Result<PlanReport, String>| r.unwrap_err();
        assert!(err(PlanReport::new(101.0, 40.0, five, week, "hub", now)).contains("five_hour_used"));
        assert!(err(PlanReport::new(50.0, -2.0, five, week, "hub", now)).contains("weekly_used"));
        assert!(err(PlanReport::new(f64::NAN, 2.0, five, week, "hub", now)).contains("five_hour_used"));
        assert!(err(PlanReport::new(50.0, 2.0, now - Duration::minutes(1), week, "hub", now)).contains("already passed"));
        assert!(err(PlanReport::new(50.0, 2.0, now + Duration::hours(6), week, "hub", now)).contains("more than 5 h ahead"));
        assert!(err(PlanReport::new(50.0, 2.0, five, now + Duration::days(8), "hub", now)).contains("weekly_resets"));
        assert!(err(PlanReport::new(50.0, 2.0, five, week, "  ", now)).contains("source"));
        assert!(err(PlanReport::new(50.0, 2.0, five, week, "a\u{7}b", now)).contains("control"));
        assert!(err(PlanReport::new(50.0, 2.0, five, week, &"x".repeat(41), now)).contains("at most 40"));
    }

    #[test]
    fn a_source_cannot_reorder_or_break_the_line_it_is_shown_in() {
        for ok in ["hub", "hub-session 7", "Cosmin's hub", "h\u{e9}arth"] {
            assert!(source_is_displayable(ok), "{ok}");
        }
        for bad in ["a\u{202E}b", "a\u{202A}b", "a\u{2066}b", "a\u{2069}b", "a\u{2028}b", "a\u{2029}b", "a\u{200F}b", "a\nb", "a\u{1b}[31mb"] {
            assert!(!source_is_displayable(bad), "{bad:?}");
        }
        let now = Utc::now();
        let r = PlanReport::new(1.0, 1.0, now + Duration::hours(1), now + Duration::days(1), "evil\u{202E}buh", now);
        assert!(r.unwrap_err().contains("bidi"));
    }

    #[test]
    fn the_file_round_trips_through_route_picking_s_reader() {
        let tmp = tempfile::TempDir::new().unwrap();
        let state = tmp.path().join("state");
        let now = Utc::now();
        let five = now + Duration::minutes(43);
        let week = now + Duration::days(3);
        let r = PlanReport::new(93.0, 40.5, five, week, "hub", now).unwrap();
        let (path, stored) = write_plan_reading(&state, &r, now).unwrap();
        assert_eq!(path, state.join(PLAN_READING_FILE));
        let on_disk: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(on_disk, stored);
        assert_eq!(on_disk["source"], "hub");
        // No temp file is left beside it.
        let names: Vec<_> = std::fs::read_dir(&state).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, [PLAN_READING_FILE]);

        let read = crate::route::live::read_claude(&state, now + Duration::minutes(10)).unwrap();
        assert_eq!(read.source.as_deref(), Some("hub"));
        assert_eq!(read.age_minutes, 10);
        let w5 = read.five_hour.unwrap();
        assert_eq!((w5.used_percent, w5.reset_passed), (93.0, false));
        assert_eq!(w5.resets_at.unwrap().timestamp(), five.timestamp());
        let ww = read.weekly.unwrap();
        assert_eq!(ww.used_percent, 40.5);
        assert_eq!(ww.resets_at.unwrap().timestamp(), week.timestamp());

        // A second report replaces the first.
        let r2 = PlanReport::new(10.0, 41.0, five, week, "hub", now).unwrap();
        write_plan_reading(&state, &r2, now + Duration::minutes(1)).unwrap();
        let read = crate::route::live::read_claude(&state, now + Duration::minutes(1)).unwrap();
        assert_eq!(read.five_hour.unwrap().used_percent, 10.0);
    }

    #[test]
    fn a_hand_written_file_with_a_bad_source_shows_as_unknown_and_no_resets_expire() {
        let tmp = tempfile::TempDir::new().unwrap();
        let now = Utc::now();
        let file = tmp.path().join(PLAN_READING_FILE);
        let write = |source: &str, age_min: i64| {
            let v = json!({
                "captured_at": (now - Duration::minutes(age_min)).to_rfc3339(),
                "five_hour": {"used_percentage": 90.0},
                "seven_day": {"used_percentage": 50.0},
                "source": source,
            });
            std::fs::write(&file, v.to_string()).unwrap();
        };
        write("evil\u{202E}buh", 10);
        assert_eq!(crate::route::live::read_claude(tmp.path(), now).unwrap().source.as_deref(), Some("unknown"));
        write(&"y".repeat(60), 10);
        let long = crate::route::live::read_claude(tmp.path(), now).unwrap().source.unwrap();
        assert!(long.chars().all(|c| c == 'y') && long.chars().count() == MAX_SOURCE_CHARS);
        // No resets_at: the 5-hour window counts as reset 5 h after the reading, the weekly 7 days after.
        write("hub", 299);
        let r = crate::route::live::read_claude(tmp.path(), now).unwrap();
        assert!(!r.five_hour.unwrap().reset_passed && !r.weekly.unwrap().reset_passed);
        write("hub", 301);
        let r = crate::route::live::read_claude(tmp.path(), now).unwrap();
        assert!(r.five_hour.unwrap().reset_passed && !r.weekly.unwrap().reset_passed);
        write("hub", 7 * 24 * 60 + 1);
        let r = crate::route::live::read_claude(tmp.path(), now).unwrap();
        assert!(r.weekly.unwrap().reset_passed);
    }
}
