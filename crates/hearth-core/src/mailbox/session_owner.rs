//! Is a session open? Then resuming it headless would fork its transcript, and its mail waits for the turn-end
//! hook instead. Here are two of the signs: a live process whose command line holds the session's id, or a
//! transcript written in the last two minutes. `session_guard::open_state` reads them with the others (Hearth's
//! lock, Claude's live registry, agy's log) for every resume made for mail; `session_probe` reads the machine.

use chrono::{DateTime, Duration, Utc};
use std::path::Path;

/// A transcript written this recently belongs to a session someone is in (Claude Code started without
/// `--resume` keeps no id on its command line, so the file is the only sign).
pub const FRESH_TRANSCRIPT_SECS: i64 = 120;

/// Session ids are UUIDs; anything much shorter would match command lines by accident.
const MIN_ID_LEN: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ownership {
    Open(OpenBecause),
    Free,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenBecause {
    LiveProcess,
    FreshTranscript,
}

impl Ownership {
    pub fn is_open(self) -> bool {
        matches!(self, Ownership::Open(_))
    }
}

/// What the machine says about a session, as the probe read it. Every read can fail, and a guard treats a failed
/// read as "cannot tell", never as "closed".
pub trait SessionProbe: Send + Sync {
    /// The command lines of the running processes; an error when they could not be read.
    fn command_lines(&self) -> Result<Vec<String>, String>;
    /// When a transcript was last written: `None` if it does not exist, an error if it could not be asked.
    fn written_at(&self, transcript: &Path) -> Result<Option<DateTime<Utc>>, String>;
    /// Whether process `pid` (started at `proc_start`, a FILETIME, when known) runs; `None` when that cannot be told.
    fn runs(&self, pid: u32, proc_start: Option<u64>) -> Option<bool> {
        crate::claude::live::process_state(pid, proc_start)
    }
}

/// The rule, pure: a process naming the session, or a fresh transcript.
pub fn ownership(
    session_id: &str,
    command_lines: &[String],
    transcript_written: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> Ownership {
    let id = session_id.trim().to_ascii_lowercase();
    if id.len() >= MIN_ID_LEN && command_lines.iter().any(|line| line.to_ascii_lowercase().contains(&id)) {
        return Ownership::Open(OpenBecause::LiveProcess);
    }
    if transcript_written.is_some_and(|t| now - t < Duration::seconds(FRESH_TRANSCRIPT_SECS)) {
        return Ownership::Open(OpenBecause::FreshTranscript);
    }
    Ownership::Free
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    const ID: &str = "4f1c2b9e-0d7a-4c55-9b1e-2a6f0c3d8e71";

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 14, 10, 0, 0).unwrap()
    }

    #[test]
    fn a_process_resuming_the_session_owns_it() {
        let lines = vec![
            r"C:\Windows\system32\svchost.exe -k netsvcs".to_string(),
            format!(r#""C:\Users\c\.local\bin\claude.exe" --resume {ID} --verbose"#),
        ];
        assert_eq!(ownership(ID, &lines, None, now()), Ownership::Open(OpenBecause::LiveProcess));
        assert!(ownership(ID, &lines, None, now()).is_open());
    }

    #[test]
    fn a_transcript_written_in_the_last_two_minutes_owns_it() {
        let at = |secs_ago| ownership(ID, &[], Some(now() - Duration::seconds(secs_ago)), now());
        assert_eq!(at(0), Ownership::Open(OpenBecause::FreshTranscript));
        assert_eq!(at(119), Ownership::Open(OpenBecause::FreshTranscript));
        assert_eq!(at(120), Ownership::Free);
        assert_eq!(ownership(ID, &[], None, now()), Ownership::Free, "no transcript, no process");
    }

    #[test]
    fn other_processes_and_short_ids_never_match() {
        let lines = vec!["agy.exe -r 11111111-2222-3333-4444-555555555555".to_string()];
        assert_eq!(ownership(ID, &lines, None, now()), Ownership::Free);
        assert_eq!(ownership("", &lines, None, now()), Ownership::Free, "an empty id is in every line");
        assert_eq!(ownership("agy", &lines, None, now()), Ownership::Free);
    }
}
