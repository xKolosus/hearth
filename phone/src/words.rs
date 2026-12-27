//! Times in words, and the clock they are measured by.

use std::cell::Cell;
use std::time::{SystemTime, UNIX_EPOCH};

thread_local! {
    static FIXED: Cell<i64> = const { Cell::new(0) };
}

/// Another number each time, for telling one act from the next.
pub fn moment() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_micros())
}

/// Seconds since 1970.
pub fn now() -> i64 {
    match FIXED.get() {
        0 => SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64),
        t => t,
    }
}

/// For the tests: from here on it is always this time, on this thread.
pub fn stop_clock_at(t: i64) {
    FIXED.set(t);
}

/// `2026-12-25T20:01:02.5+01:00` as seconds since 1970.
pub fn seconds(text: &str) -> Option<i64> {
    let n = |a: usize, b: usize| text.get(a..b)?.parse::<i64>().ok();
    let (y, m, d) = (n(0, 4)?, n(5, 7)?, n(8, 10)?);
    let time = n(11, 13)? * 3600 + n(14, 16)? * 60 + n(17, 19)?;
    let zone = text.get(19..)?.trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let ahead = match zone.as_bytes().first()? {
        b'Z' => 0,
        sign => {
            let (h, min) = zone.get(1..)?.split_once(':')?;
            let s = h.parse::<i64>().ok()? * 3600 + min.parse::<i64>().ok()? * 60;
            if *sign == b'-' { -s } else { s }
        }
    };
    // Days since 1970, with years that begin in March (Howard Hinnant's `days_from_civil`).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let of_era = y - era * 400;
    let of_year = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let days = era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468;
    Some(days * 86_400 + time - ahead)
}

/// How long ago, in the fewest signs: `now`, `4m`, `3h`, `2d`.
pub fn ago(secs: i64) -> String {
    match secs {
        ..=59 => "now".into(),
        60..=3_599 => format!("{}m", secs / 60),
        3_600..=86_399 => format!("{}h", secs / 3_600),
        _ => format!("{}d", secs / 86_400),
    }
}

/// A running time: `6:52`, `1h 05m`.
pub fn running(secs: i64) -> String {
    let s = secs.max(0);
    if s >= 3_600 { format!("{}h {:02}m", s / 3_600, s / 60 % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

/// Time still to go: `10m`, `2h 10m`, `3d 14h`.
pub fn to_go(secs: i64) -> String {
    let m = (secs.max(0) + 30) / 60;
    let (h, d) = (m / 60, m / 1_440);
    if d > 0 {
        format!("{d}d {}h", h % 24)
    } else if h > 0 {
        format!("{h}h {}m", m % 60)
    } else {
        format!("{}m", m.max(1))
    }
}

/// The size of a file, in a few signs: `120 B`, `4.2 KB`, `3.1 MB`.
pub fn file_size(bytes: u64) -> String {
    match bytes {
        ..=1_023 => format!("{bytes} B"),
        1_024..=1_048_575 => format!("{:.1} KB", bytes as f64 / 1024.0),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.0),
    }
}

pub fn many(n: usize, one: &str, more: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { more })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_reads_the_pcs_times_in_any_zone() {
        assert_eq!(seconds("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(seconds("2026-12-25T20:01:02.512+01:00"), seconds("2026-12-25T19:01:02+00:00"));
        assert_eq!(seconds("2024-02-29T12:00:00Z"), Some(1_709_208_000));
        assert_eq!(seconds("yesterday"), None);
    }

    #[test]
    fn times_read_as_a_person_says_them() {
        assert_eq!([ago(5), ago(250), ago(7_300), ago(200_000)], ["now", "4m", "2h", "2d"]);
        assert_eq!([file_size(42), file_size(4_300), file_size(3_250_000)], ["42 B", "4.2 KB", "3.1 MB"]);
        assert_eq!([running(412), running(3_900)], ["6:52", "1h 05m"]);
        assert_eq!([to_go(20), to_go(7_800), to_go(309_600)], ["1m", "2h 10m", "3d 14h"]);
    }
}
