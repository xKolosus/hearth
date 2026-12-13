//! Reading another tool's lock file as a held slot. The file's one line is "<holder> <ISO time> <what>", where
//! <what> may say "cap N" for a length in minutes. Read only: Anvil never writes or removes it.

use crate::anvil::{JobKind, SlotRequest, Weight};
use chrono::{DateTime, Utc};
use std::path::PathBuf;

/// Where the lock's text comes from: a file for serve, a fake in tests.
pub trait LockSource: Send {
    /// The lock's text, or `None` when nobody holds it.
    fn read(&self) -> Option<String>;
}

pub struct LockFile(pub PathBuf);

impl LockSource for LockFile {
    fn read(&self) -> Option<String> {
        std::fs::read_to_string(&self.0).ok()
    }
}

/// The hold a lock line describes, and since when if it says.
pub fn parse_lock_line(line: &str) -> (SlotRequest, Option<DateTime<Utc>>) {
    let line = line.lines().next().unwrap_or("").trim();
    let mut words = line.split_whitespace();
    let holder = words.next().unwrap_or("someone").to_string();
    let rest: Vec<&str> = words.collect();
    let since = rest
        .first()
        .and_then(|w| DateTime::parse_from_rfc3339(w).ok())
        .map(|d| d.with_timezone(&Utc));
    let what = if since.is_some() { rest[1..].join(" ") } else { rest.join(" ") };
    let cap_minutes = what
        .split_whitespace()
        .collect::<Vec<_>>()
        .windows(2)
        .find(|w| w[0].eq_ignore_ascii_case("cap"))
        .and_then(|w| w[1].trim_end_matches(|c: char| !c.is_ascii_digit()).parse::<u32>().ok());
    let req = SlotRequest {
        holder: format!("{holder} (build.lock)"),
        provider: None,
        repo: holder,
        command: what,
        kind: JobKind::Other,
        weight: Weight::exclusive(),
        pid: 0,
        expected_secs: cap_minutes.map(|m| m * 60),
    };
    (req, since)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn a_parrots_lock_line_reads_as_an_exclusive_hold_with_its_cap() {
        let (r, since) =
            parse_lock_line("lore-hub 2026-12-13T16:46:23+01:00 follow-on: C: leftovers + pcboard build, cap 15\n");
        assert_eq!(r.holder, "lore-hub (build.lock)");
        assert_eq!(r.command, "follow-on: C: leftovers + pcboard build, cap 15");
        assert_eq!(r.expected_secs, Some(900));
        assert!(r.weight.exclusive);
        assert_eq!(since, Some(Utc.with_ymd_and_hms(2026, 12, 13, 15, 46, 23).unwrap()));
    }

    #[test]
    fn a_line_without_a_time_or_cap_still_holds() {
        let (r, since) = parse_lock_line("props cargo test");
        assert_eq!((r.holder.as_str(), r.command.as_str(), since, r.expected_secs), ("props (build.lock)", "cargo test", None, None));
        assert_eq!(parse_lock_line("").0.holder, "someone (build.lock)");
    }
}
