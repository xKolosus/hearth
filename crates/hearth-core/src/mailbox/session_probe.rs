//! The thin I/O behind `session_owner`: the running processes' command lines and a transcript's write time.
//! Windows has no cheap call for another process's command line, so the probe asks CIM through one hidden
//! PowerShell, capped in time; serve's waker calls it only for a session every other guard already lets through, at
//! most once a pass ([`OncePerPass`]) and keeps the answer for a while ([`KeptLines`]).

use super::session_owner::SessionProbe;
use chrono::{DateTime, Utc};
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The PowerShell that lists command lines gets this long before it is ended and the read counts as failed.
#[cfg(windows)]
const COMMAND_LINES_CAP: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Copy, Default)]
pub struct SystemSessionProbe;

impl SessionProbe for SystemSessionProbe {
    fn command_lines(&self) -> Result<Vec<String>, String> {
        let lines = command_lines()?;
        // Some process always runs (this one): an empty answer is a failed read.
        if lines.is_empty() {
            return Err("no process command lines could be read".into());
        }
        Ok(lines)
    }

    fn written_at(&self, transcript: &Path) -> Result<Option<DateTime<Utc>>, String> {
        match std::fs::metadata(transcript).and_then(|m| m.modified()) {
            Ok(t) => Ok(Some(DateTime::<Utc>::from(t))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("stat {}: {e}", transcript.display())),
        }
    }
}

/// A probe that reads the command lines once, whoever asks how often: one waker pass, one PowerShell.
pub struct OncePerPass<'a> {
    inner: &'a dyn SessionProbe,
    lines: Mutex<Option<Result<Vec<String>, String>>>,
}

impl<'a> OncePerPass<'a> {
    pub fn new(inner: &'a dyn SessionProbe) -> Self {
        OncePerPass { inner, lines: Mutex::new(None) }
    }
}

impl SessionProbe for OncePerPass<'_> {
    fn command_lines(&self) -> Result<Vec<String>, String> {
        let mut held = self.lines.lock().map_err(|_| "command lines: a poisoned lock".to_string())?;
        held.get_or_insert_with(|| self.inner.command_lines()).clone()
    }

    fn written_at(&self, transcript: &Path) -> Result<Option<DateTime<Utc>>, String> {
        self.inner.written_at(transcript)
    }

    fn runs(&self, pid: u32, proc_start: Option<u64>) -> Option<bool> {
        self.inner.runs(pid, proc_start)
    }
}

/// A probe that keeps a successful process list for `ttl`: serve's waker looks every minute, and a PowerShell start
/// each time is most of its cost. A failed read is never kept. What it may miss in that time (a process started
/// since) the registry and the transcript still show for Claude.
pub struct KeptLines {
    inner: Box<dyn SessionProbe>,
    ttl: Duration,
    kept: Mutex<Option<(Instant, Vec<String>)>>,
}

impl KeptLines {
    pub fn new(inner: Box<dyn SessionProbe>, ttl: Duration) -> Self {
        KeptLines { inner, ttl, kept: Mutex::new(None) }
    }
}

impl SessionProbe for KeptLines {
    fn command_lines(&self) -> Result<Vec<String>, String> {
        let mut kept = self.kept.lock().map_err(|_| "command lines: a poisoned lock".to_string())?;
        if let Some((_, lines)) = kept.as_ref().filter(|(at, _)| at.elapsed() < self.ttl) {
            return Ok(lines.clone());
        }
        let lines = self.inner.command_lines()?;
        *kept = Some((Instant::now(), lines.clone()));
        Ok(lines)
    }

    fn written_at(&self, transcript: &Path) -> Result<Option<DateTime<Utc>>, String> {
        self.inner.written_at(transcript)
    }

    fn runs(&self, pid: u32, proc_start: Option<u64>) -> Option<bool> {
        self.inner.runs(pid, proc_start)
    }
}

#[cfg(windows)]
fn command_lines() -> Result<Vec<String>, String> {
    use crate::os::{wait_capped, Waited};
    use std::io::Read;
    let mut cmd = std::process::Command::new("powershell.exe");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        "Get-CimInstance Win32_Process | ForEach-Object { $_.CommandLine }",
    ])
    .stdin(std::process::Stdio::null())
    .stdout(std::process::Stdio::piped())
    .stderr(std::process::Stdio::null());
    crate::model::hide_console_window(&mut cmd);
    let mut child = cmd.spawn().map_err(|e| format!("start powershell for command lines: {e}"))?;
    // Read while it runs: the list is larger than a pipe holds, so waiting first could wait for ever.
    let mut stdout = child.stdout.take().ok_or("powershell for command lines: no stdout")?;
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        let _ = stdout.read_to_end(&mut out);
        out
    });
    match wait_capped(&mut child, None, Some(COMMAND_LINES_CAP)) {
        Ok(Waited::Exited(status)) if status.success() => {}
        Ok(Waited::Exited(status)) => return Err(format!("powershell for command lines ended with {status}")),
        Ok(Waited::TimedOut) => {
            return Err(format!("powershell for command lines took over {} s", COMMAND_LINES_CAP.as_secs()))
        }
        Err(e) => return Err(format!("wait for powershell: {e}")),
    }
    let out = reader.join().map_err(|_| "powershell for command lines: the reader failed".to_string())?;
    Ok(String::from_utf8_lossy(&out)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect())
}

#[cfg(not(windows))]
fn command_lines() -> Result<Vec<String>, String> {
    let dir = std::fs::read_dir("/proc").map_err(|e| format!("list /proc: {e}"))?;
    Ok(dir
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit()))
        .filter_map(|e| std::fs::read(e.path().join("cmdline")).ok())
        .map(|raw| String::from_utf8_lossy(&raw).replace('\0', " ").trim().to_string())
        .filter(|l| !l.is_empty())
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_transcript_has_no_write_time_and_a_real_one_has() {
        let dir = tempfile::TempDir::new().unwrap();
        let file = dir.path().join("t.jsonl");
        assert_eq!(SystemSessionProbe.written_at(&file), Ok(None));
        std::fs::write(&file, b"{}").unwrap();
        let at = SystemSessionProbe.written_at(&file).unwrap().unwrap();
        assert!((Utc::now() - at).num_seconds().abs() < 60);
    }

    struct Counting(std::sync::atomic::AtomicU32);
    impl SessionProbe for Counting {
        fn command_lines(&self) -> Result<Vec<String>, String> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err("no CIM".into())
        }
        fn written_at(&self, _: &Path) -> Result<Option<DateTime<Utc>>, String> {
            Ok(None)
        }
    }

    struct Listing(std::sync::Arc<std::sync::atomic::AtomicU32>);
    impl SessionProbe for Listing {
        fn command_lines(&self) -> Result<Vec<String>, String> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(vec!["claude.exe".into()])
        }
        fn written_at(&self, _: &Path) -> Result<Option<DateTime<Utc>>, String> {
            Ok(None)
        }
    }

    #[test]
    fn a_process_list_is_kept_for_its_time_and_a_failure_never() {
        use std::sync::atomic::{AtomicU32, Ordering};
        use std::sync::Arc;
        let reads = |ttl: Duration| {
            let n = Arc::new(AtomicU32::new(0));
            let kept = KeptLines::new(Box::new(Listing(Arc::clone(&n))), ttl);
            for _ in 0..3 {
                assert_eq!(kept.command_lines().unwrap(), vec!["claude.exe".to_string()]);
            }
            n.load(Ordering::SeqCst)
        };
        assert_eq!(reads(Duration::from_secs(60)), 1);
        assert_eq!(reads(Duration::ZERO), 3);
        let failing = KeptLines::new(Box::new(Counting(AtomicU32::new(0))), Duration::from_secs(60));
        assert!(failing.command_lines().is_err() && failing.command_lines().is_err());
        assert!(failing.kept.lock().unwrap().is_none(), "a failure is not kept");
    }

    #[test]
    fn a_pass_reads_the_command_lines_once_and_keeps_a_failure_as_a_failure() {
        let inner = Counting(std::sync::atomic::AtomicU32::new(0));
        let pass = OncePerPass::new(&inner);
        assert!(pass.command_lines().is_err());
        assert!(pass.command_lines().is_err());
        assert_eq!(inner.0.load(std::sync::atomic::Ordering::SeqCst), 1);
    }
}
