//! Writing the shared build lock for a run that holds it, in Parrots master's pilot: the file is created only when
//! it is absent (never overwritten), and removed only while its line still names the slot that wrote it.

use crate::anvil::SlotId;
use chrono::{DateTime, Local, SecondsFormat};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

/// The end of every line Anvil writes: what marks the lock as a given slot's.
pub fn slot_marker(id: SlotId) -> String {
    format!("(anvil slot {id})")
}

/// Whether a lock line was written by `hearth run --build-lock` (it ends with a slot's marker), not by hand.
pub fn written_by_anvil(line: &str) -> bool {
    let line = line.trim();
    let Some(open) = line.rfind("(anvil slot ") else { return false };
    let inner = &line[open + "(anvil slot ".len()..];
    inner.strip_suffix(')').is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
}

/// The first of the other heavy-job locks (anvil.json's `other_locks`, a file or a folder) that exists now.
pub fn other_lock_held(others: &[PathBuf]) -> Option<&PathBuf> {
    others.iter().find(|p| p.exists())
}

/// "<holder> <ISO time> <what>, cap <N> (anvil slot <id>)": the format other sessions already read.
pub fn lock_line(holder: &str, at: DateTime<Local>, what: &str, cap_minutes: u32, id: SlotId) -> String {
    format!(
        "{holder} {} {what}, cap {cap_minutes} {}",
        at.to_rfc3339_opts(SecondsFormat::Secs, false),
        slot_marker(id)
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Taken {
    Created,
    /// Someone else holds it; their line, untouched.
    HeldBy(String),
}

/// One try at the lock: creates it with `line` only if no file is there.
pub fn try_take(path: &Path, line: &str) -> Result<Taken, String> {
    match OpenOptions::new().write(true).create_new(true).open(path) {
        Ok(mut f) => match f.write_all(format!("{line}\n").as_bytes()) {
            Ok(()) => Ok(Taken::Created),
            Err(e) => {
                // An empty lock would hold the machine with nobody's name on it.
                drop(f);
                let _ = std::fs::remove_file(path);
                Err(format!("write {}: {e}", path.display()))
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            Ok(Taken::HeldBy(std::fs::read_to_string(path).unwrap_or_default().trim().to_string()))
        }
        Err(e) => Err(format!("create {}: {e}", path.display())),
    }
}

/// Removes the lock only while its line is still slot `id`'s. Returns whether it did.
pub fn remove_if_slot(path: &Path, id: SlotId) -> bool {
    match std::fs::read_to_string(path) {
        Ok(text) if text.trim().ends_with(&slot_marker(id)) => std::fs::remove_file(path).is_ok(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::serve::parse_lock_line;
    use chrono::TimeZone;

    fn line(id: SlotId) -> String {
        let at = Local.with_ymd_and_hms(2026, 12, 13, 19, 30, 0).unwrap();
        lock_line("hearth", at, "cargo test -p hearth-core", 15, id)
    }

    #[test]
    fn the_line_reads_back_as_hearths_hold_with_its_cap() {
        let l = line(7);
        assert!(l.starts_with("hearth 2026-12-13T19:30:00"), "{l}");
        assert!(l.ends_with("cargo test -p hearth-core, cap 15 (anvil slot 7)"), "{l}");
        let (req, since) = parse_lock_line(&l);
        assert_eq!((req.holder.as_str(), req.expected_secs), ("hearth (build.lock)", Some(900)));
        assert!(since.is_some());
    }

    #[test]
    fn the_lock_is_created_only_when_absent_and_never_overwritten() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("build.lock");
        assert_eq!(try_take(&path, &line(7)), Ok(Taken::Created));
        assert_eq!(try_take(&path, &line(8)), Ok(Taken::HeldBy(line(7))));
        assert_eq!(std::fs::read_to_string(&path).unwrap().trim(), line(7), "the holder's line is untouched");
    }

    #[test]
    fn anvils_lines_are_told_from_hand_written_ones() {
        assert!(written_by_anvil(&line(7)));
        assert!(written_by_anvil(&format!("{}\n", line(12))));
        assert!(!written_by_anvil("lore-hub 2026-12-13T19:00:00+01:00 pcboard build, cap 15"));
        assert!(!written_by_anvil("props (anvil slot x)"));
        assert!(!written_by_anvil("props (anvil slot )"));
    }

    #[test]
    fn another_heavy_lock_counts_as_a_file_or_a_folder() {
        let dir = tempfile::TempDir::new().unwrap();
        let (file, folder) = (dir.path().join("x.lock"), dir.path().join("round5-heavy.lock"));
        let others = vec![file.clone(), folder.clone()];
        assert_eq!(other_lock_held(&others), None);
        std::fs::create_dir(&folder).unwrap();
        assert_eq!(other_lock_held(&others), Some(&folder));
        std::fs::write(&file, "x").unwrap();
        assert_eq!(other_lock_held(&others), Some(&file));
    }

    #[test]
    fn only_the_slot_that_wrote_the_lock_removes_it() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("build.lock");
        std::fs::write(&path, "lore-hub 2026-12-13T19:00:00+01:00 pcboard build, cap 15\n").unwrap();
        assert!(!remove_if_slot(&path, 7), "a line Anvil did not write stays");
        std::fs::remove_file(&path).unwrap();
        try_take(&path, &line(7)).unwrap();
        assert!(!remove_if_slot(&path, 8), "another slot's line stays");
        assert!(!remove_if_slot(&path, 70), "a marker that only starts the same stays");
        assert!(remove_if_slot(&path, 7));
        assert!(!path.exists());
        assert!(!remove_if_slot(&path, 7), "nothing to remove twice");
    }
}
