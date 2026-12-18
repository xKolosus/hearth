//! Reading the shared lock file as a held slot. The file's one line is "<holder> <ISO time> <what>", where <what>
//! may say "cap N" for a length in minutes. Serve only reads it, except to clear a line its own slot wrote (see
//! `build_lock`) when that slot ends without clearing it.

use crate::anvil::{JobKind, SlotId, SlotRequest, Weight};
use crate::model::BuildLock;
use chrono::{DateTime, Local, NaiveDateTime, TimeZone, Utc};
use std::path::PathBuf;

/// Where the lock's text comes from: a file for serve, a fake in tests.
pub trait LockSource: Send {
    /// The lock's text, or `None` when nobody holds it.
    fn read(&self) -> Option<String>;
    /// Whether the lock's line is slot `id`'s (written by `hearth run --build-lock`).
    fn held_by_slot(&self, id: SlotId) -> bool {
        self.read().is_some_and(|t| t.trim().ends_with(&super::build_lock::slot_marker(id)))
    }
    /// Clears the lock if its line is slot `id`'s. Serve calls it only once the slot's process tree is gone.
    fn remove_if_slot(&self, _id: SlotId) {}
}

pub struct LockFile(pub PathBuf);

impl LockSource for LockFile {
    fn read(&self) -> Option<String> {
        std::fs::read_to_string(&self.0).ok()
    }
    fn remove_if_slot(&self, id: SlotId) {
        super::build_lock::remove_if_slot(&self.0, id);
    }
}

/// The hold a lock line describes, and since when if it says.
pub fn parse_lock_line(line: &str) -> (SlotRequest, Option<DateTime<Utc>>) {
    let line = line.lines().next().unwrap_or("").trim();
    let mut words = line.split_whitespace();
    let holder = words.next().unwrap_or("someone").to_string();
    let rest: Vec<&str> = words.collect();
    // The time is ISO ("2026-12-13T19:03:28+01:00", one word) or local "2026-12-13 19:03:28" (two words).
    let iso = rest.first().and_then(|w| DateTime::parse_from_rfc3339(w).ok()).map(|d| d.with_timezone(&Utc));
    let local = || {
        let pair = format!("{} {}", rest.first()?, rest.get(1)?);
        let naive = NaiveDateTime::parse_from_str(&pair, "%Y-%m-%d %H:%M:%S").ok()?;
        Local.from_local_datetime(&naive).earliest().map(|d| d.with_timezone(&Utc))
    };
    let (since, time_words) = match iso {
        Some(t) => (Some(t), 1),
        None => local().map_or((None, 0), |t| (Some(t), 2)),
    };
    let what = rest[time_words..].join(" ");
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

/// Reads the real machine build lock (`AnvilSettings::external_lock`, e.g. `D:\tools\parrots\build.lock`)
/// when configured and held, otherwise falls back to Hearth's legacy `build-lock.json` lock.
pub fn effective_build_lock(
    paths: &crate::paths::HearthPaths,
    fallback: Option<BuildLock>,
) -> Option<BuildLock> {
    if let Some(lock_path) = super::settings::AnvilSettings::load(paths).external_lock {
        if let Some(raw) = LockFile(lock_path).read() {
            if let Some(first) = raw.lines().next().map(str::trim).filter(|l| !l.is_empty()) {
                let (req, since) = parse_lock_line(first);
                return Some(BuildLock {
                    holder: req.holder,
                    provider: None,
                    repo: req.repo,
                    command: if req.command.is_empty() {
                        first.to_string()
                    } else {
                        req.command
                    },
                    acquired_at: since.unwrap_or_else(Utc::now),
                    pid: 0,
                });
            }
        }
    }
    fallback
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
    fn a_local_date_and_time_with_a_space_is_read_as_the_time() {
        let (r, since) = parse_lock_line("parrots-ui 2026-12-13 19:03:28");
        let local = Local.with_ymd_and_hms(2026, 12, 13, 19, 3, 28).unwrap().with_timezone(&Utc);
        assert_eq!((since, r.command.as_str()), (Some(local), ""));
        let (r, since) = parse_lock_line("props 2026-12-13 19:03:28 cargo test, cap 5");
        assert_eq!((since.is_some(), r.command.as_str(), r.expected_secs), (true, "cargo test, cap 5", Some(300)));
    }

    #[test]
    fn a_line_without_a_time_or_cap_still_holds() {
        let (r, since) = parse_lock_line("props cargo test");
        assert_eq!((r.holder.as_str(), r.command.as_str(), since, r.expected_secs), ("props (build.lock)", "cargo test", None, None));
        assert_eq!(parse_lock_line("").0.holder, "someone (build.lock)");
    }
}
