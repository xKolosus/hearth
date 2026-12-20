//! Is a session open? Then resuming it headless would fork its transcript, and its mail waits for the turn-end
//! hook instead. Here are two of the signs: a live process whose command line holds the session's id, or a
//! transcript written in the last two minutes. `session_guard::open_state` reads them with the others (Hearth's
//! lock, Claude's live registry, agy's log) for every resume made for mail; `session_probe` reads the machine.

use crate::claude::live::EntryProcess;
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

/// One running process as the probe saw it: its pid, its program's file name (lower case, e.g. `agy.exe`) and its
/// command line, `None` when Windows would not give it (another user's or an elevated process, a service).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningProcess {
    pub pid: u32,
    pub name: String,
    pub command_line: Option<String>,
}

impl RunningProcess {
    /// A process known by its command line alone (tests, and views that have only lines): its name is the line's
    /// program's file name.
    pub fn from_line(pid: u32, line: &str) -> Self {
        let name = command_args(line).first().map(|p| program_name(p)).unwrap_or_default();
        RunningProcess { pid, name, command_line: Some(line.to_string()) }
    }

    /// Whether this is `program` (`agy`, `claude`), with or without `.exe`, case ignored.
    pub fn is(&self, program: &str) -> bool {
        let name = self.name.to_ascii_lowercase();
        name == program || name.strip_suffix(".exe") == Some(program)
    }
}

/// A program path's file name, lower case.
pub fn program_name(program: &str) -> String {
    Path::new(program).file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

/// A Windows command line split into its arguments as `CommandLineToArgvW` splits them: whitespace separates them
/// outside double quotes; a run of 2n backslashes before a quote gives n backslashes and the quote opens or closes
/// quoting, 2n+1 give n backslashes and a literal quote; backslashes anywhere else are literal. Enough to tell a
/// flag from text inside a quoted prompt.
pub fn command_args(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let (mut cur, mut quoted, mut started) = (String::new(), false, false);
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                let mut run = 1;
                while chars.peek() == Some(&'\\') {
                    chars.next();
                    run += 1;
                }
                started = true;
                if chars.peek() == Some(&'"') {
                    cur.extend(std::iter::repeat_n('\\', run / 2));
                    if run % 2 == 1 {
                        cur.push('"');
                        chars.next();
                    }
                } else {
                    cur.extend(std::iter::repeat_n('\\', run));
                }
            }
            '"' => {
                quoted = !quoted;
                started = true;
            }
            c if c.is_whitespace() && !quoted => {
                if started {
                    out.push(std::mem::take(&mut cur));
                    started = false;
                }
            }
            c => {
                cur.push(c);
                started = true;
            }
        }
    }
    if started {
        out.push(cur);
    }
    out
}

/// What the machine says about a session, as the probe read it. Every read can fail, and a guard treats a failed
/// read as "cannot tell", never as "closed".
pub trait SessionProbe: Send + Sync {
    /// The running processes; an error when they could not be listed.
    fn processes(&self) -> Result<Vec<RunningProcess>, String>;
    /// The command lines that could be read, of [`SessionProbe::processes`].
    fn command_lines(&self) -> Result<Vec<String>, String> {
        Ok(self.processes()?.into_iter().filter_map(|p| p.command_line).collect())
    }
    /// When a transcript was last written: `None` if it does not exist, an error if it could not be asked.
    fn written_at(&self, transcript: &Path) -> Result<Option<DateTime<Utc>>, String>;
    /// Whether the process that wrote a Claude registry entry still runs; `None` when that cannot be told.
    fn runs(&self, entry: &EntryProcess) -> Option<bool> {
        crate::claude::live::process_state(entry)
    }
    /// The running processes that have `path` open (none when it does not exist); an error when that cannot be
    /// asked.
    fn holders(&self, path: &Path) -> Result<Vec<u32>, String> {
        file_holders(path)
    }
}

/// The running processes that have `path` open, none when it does not exist: [`SessionProbe::holders`]'s machine.
pub fn file_holders(path: &Path) -> Result<Vec<u32>, String> {
    match std::fs::metadata(path) {
        Ok(_) => crate::os::file_users(path),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("stat {}: {e}", path.display())),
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
    fn a_command_line_splits_into_its_arguments_with_quoted_text_kept_whole() {
        let line = r#""D:\tools\agy\bin\agy.exe" --model m -i "Read the brief -r and say \"hi\"" -r 1234"#;
        assert_eq!(command_args(line), vec![
            r"D:\tools\agy\bin\agy.exe", "--model", "m", "-i", r#"Read the brief -r and say "hi""#, "-r", "1234",
        ]);
        assert_eq!(command_args(r#"a "" b"#), vec!["a", "", "b"], "an empty quoted argument stays");
        // Backslash runs before a quote, as CommandLineToArgvW reads them.
        let id = "5747cee4-ef4c-4285-b84d-27dcefa0b650";
        assert_eq!(command_args(&format!(r#"agy -i "look in D:\code\\" -r {id}"#)), vec![
            "agy", "-i", r"look in D:\code\", "-r", id,
        ]);
        assert_eq!(command_args(r#"a\\\"b c"#), vec![r#"a\"b"#, "c"], "2n+1: n backslashes and a literal quote");
        assert_eq!(command_args(r#""a\\\\" b"#), vec![r"a\\", "b"], "2n: n backslashes, the quote closes");
        assert_eq!(command_args(r"C:\dir\\x y"), vec![r"C:\dir\\x", "y"], "not before a quote: literal");
        assert!(command_args("   ").is_empty());
        let p = RunningProcess::from_line(7, r#""C:\Program Files\Agy\AGY.EXE" -r x"#);
        assert_eq!((p.pid, p.name.as_str()), (7, "agy.exe"));
        assert!(p.is("agy") && !p.is("claude"));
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
