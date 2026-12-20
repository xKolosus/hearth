//! The thin I/O behind `session_owner`: the running processes' command lines and a transcript's write time.
//! Windows has no cheap call for another process's command line, so the probe asks CIM through one hidden
//! PowerShell, capped in time; serve's waker calls it only for a session every other guard already lets through, at
//! most once a pass ([`OncePerPass`]) and keeps the answer for a while ([`KeptLines`]).

use super::session_owner::{RunningProcess, SessionProbe};
use crate::claude::live::EntryProcess;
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
    fn processes(&self) -> Result<Vec<RunningProcess>, String> {
        let all = processes()?;
        // Some process always runs (this one, with a command line): anything less is a failed read.
        if !all.iter().any(|p| p.command_line.is_some()) {
            return Err("no process command lines could be read".into());
        }
        Ok(all)
    }

    fn written_at(&self, transcript: &Path) -> Result<Option<DateTime<Utc>>, String> {
        match std::fs::metadata(transcript).and_then(|m| m.modified()) {
            Ok(t) => Ok(Some(DateTime::<Utc>::from(t))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("stat {}: {e}", transcript.display())),
        }
    }
}

/// A probe that lists the processes once, whoever asks how often: one waker pass, one PowerShell.
pub struct OncePerPass<'a> {
    inner: &'a dyn SessionProbe,
    lines: Mutex<Option<Result<Vec<RunningProcess>, String>>>,
}

impl<'a> OncePerPass<'a> {
    pub fn new(inner: &'a dyn SessionProbe) -> Self {
        OncePerPass { inner, lines: Mutex::new(None) }
    }
}

impl SessionProbe for OncePerPass<'_> {
    fn processes(&self) -> Result<Vec<RunningProcess>, String> {
        let mut held = self.lines.lock().map_err(|_| "processes: a poisoned lock".to_string())?;
        held.get_or_insert_with(|| self.inner.processes()).clone()
    }

    fn written_at(&self, transcript: &Path) -> Result<Option<DateTime<Utc>>, String> {
        self.inner.written_at(transcript)
    }

    fn runs(&self, entry: &EntryProcess) -> Option<bool> {
        self.inner.runs(entry)
    }

    fn holders(&self, path: &Path) -> Result<Vec<u32>, String> {
        self.inner.holders(path)
    }
}

/// A probe that keeps a successful process list for `ttl`: serve's waker looks every minute, and a PowerShell start
/// each time is most of its cost. A failed read is never kept. What it may miss in that time (a process started
/// since) the registry and the transcript still show for Claude.
pub struct KeptLines {
    inner: Box<dyn SessionProbe>,
    ttl: Duration,
    kept: Mutex<Option<(Instant, Vec<RunningProcess>)>>,
}

impl KeptLines {
    pub fn new(inner: Box<dyn SessionProbe>, ttl: Duration) -> Self {
        KeptLines { inner, ttl, kept: Mutex::new(None) }
    }
}

impl SessionProbe for KeptLines {
    fn processes(&self) -> Result<Vec<RunningProcess>, String> {
        let mut kept = self.kept.lock().map_err(|_| "processes: a poisoned lock".to_string())?;
        if let Some((_, lines)) = kept.as_ref().filter(|(at, _)| at.elapsed() < self.ttl) {
            return Ok(lines.clone());
        }
        let lines = self.inner.processes()?;
        *kept = Some((Instant::now(), lines.clone()));
        Ok(lines)
    }

    fn written_at(&self, transcript: &Path) -> Result<Option<DateTime<Utc>>, String> {
        self.inner.written_at(transcript)
    }

    fn runs(&self, entry: &EntryProcess) -> Option<bool> {
        self.inner.runs(entry)
    }

    fn holders(&self, path: &Path) -> Result<Vec<u32>, String> {
        self.inner.holders(path)
    }
}

/// One process as PowerShell's JSON gives it.
#[derive(serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
struct CimProcess {
    process_id: u32,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    command_line: Option<String>,
}

/// The processes in CIM's JSON (an array; one process alone may come as an object). A command line that is empty
/// or missing is one Windows would not give.
fn parse_processes(json: &str) -> Result<Vec<RunningProcess>, String> {
    let value: serde_json::Value = serde_json::from_str(json.trim()).map_err(|e| format!("process list: {e}"))?;
    let items = match value {
        serde_json::Value::Array(items) => items,
        one => vec![one],
    };
    items
        .into_iter()
        .map(|v| {
            let p: CimProcess = serde_json::from_value(v).map_err(|e| format!("process list: {e}"))?;
            let command_line = p.command_line.map(|l| l.trim().to_string()).filter(|l| !l.is_empty());
            Ok(RunningProcess { pid: p.process_id, name: p.name.unwrap_or_default().to_ascii_lowercase(), command_line })
        })
        .collect()
}

#[cfg(windows)]
fn processes() -> Result<Vec<RunningProcess>, String> {
    use crate::os::{wait_capped, Waited};
    use std::io::Read;
    let mut cmd = std::process::Command::new("powershell.exe");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        "[Console]::OutputEncoding = [Text.Encoding]::UTF8; ConvertTo-Json -Compress -InputObject \
         @(Get-CimInstance Win32_Process | Select-Object ProcessId, Name, CommandLine)",
    ])
    .stdin(std::process::Stdio::null())
    .stdout(std::process::Stdio::piped())
    .stderr(std::process::Stdio::null());
    crate::model::hide_console_window(&mut cmd);
    let mut child = cmd.spawn().map_err(|e| format!("start powershell for the process list: {e}"))?;
    // Read while it runs: the list is larger than a pipe holds, so waiting first could wait for ever.
    let mut stdout = child.stdout.take().ok_or("powershell for the process list: no stdout")?;
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        let _ = stdout.read_to_end(&mut out);
        out
    });
    match wait_capped(&mut child, None, Some(COMMAND_LINES_CAP)) {
        Ok(Waited::Exited(status)) if status.success() => {}
        Ok(Waited::Exited(status)) => return Err(format!("powershell for the process list ended with {status}")),
        Ok(Waited::TimedOut) => {
            return Err(format!("powershell for the process list took over {} s", COMMAND_LINES_CAP.as_secs()))
        }
        Err(e) => return Err(format!("wait for powershell: {e}")),
    }
    let out = reader.join().map_err(|_| "powershell for the process list: the reader failed".to_string())?;
    parse_processes(&String::from_utf8_lossy(&out))
}

#[cfg(not(windows))]
fn processes() -> Result<Vec<RunningProcess>, String> {
    let dir = std::fs::read_dir("/proc").map_err(|e| format!("list /proc: {e}"))?;
    Ok(dir
        .filter_map(Result::ok)
        .filter_map(|e| {
            let pid: u32 = e.file_name().to_string_lossy().parse().ok()?;
            let raw = std::fs::read(e.path().join("cmdline")).ok();
            let line = raw.map(|r| String::from_utf8_lossy(&r).replace('\0', " ").trim().to_string());
            let name = std::fs::read_to_string(e.path().join("comm")).ok().map(|n| n.trim().to_ascii_lowercase());
            Some(RunningProcess { pid, name: name.unwrap_or_default(), command_line: line.filter(|l| !l.is_empty()) })
        })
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
        fn processes(&self) -> Result<Vec<RunningProcess>, String> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err("no CIM".into())
        }
        fn written_at(&self, _: &Path) -> Result<Option<DateTime<Utc>>, String> {
            Ok(None)
        }
    }

    struct Listing(std::sync::Arc<std::sync::atomic::AtomicU32>);
    impl SessionProbe for Listing {
        fn processes(&self) -> Result<Vec<RunningProcess>, String> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(vec![RunningProcess::from_line(1, "claude.exe")])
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

#[cfg(test)]
mod list_tests {
    use super::*;

    #[test]
    fn the_process_list_keeps_processes_whose_command_line_windows_would_not_give() {
        let json = r#"[{"ProcessId":8940,"Name":"agy.exe","CommandLine":null},
            {"ProcessId":14340,"Name":"agy.exe","CommandLine":"D:\\tools\\agy\\bin\\agy.exe"},
            {"ProcessId":4,"Name":"System","CommandLine":"  "}]"#;
        let all = parse_processes(json).unwrap();
        assert_eq!(all[0], RunningProcess { pid: 8940, name: "agy.exe".into(), command_line: None });
        assert_eq!(all[1].command_line.as_deref(), Some(r"D:\tools\agy\bin\agy.exe"));
        assert_eq!((all[2].name.as_str(), all[2].command_line.as_deref()), ("system", None));
        let one = parse_processes(r#"{"ProcessId":1,"Name":"a.exe","CommandLine":"a"}"#).unwrap();
        assert_eq!(one.len(), 1, "a single process comes as an object");
        assert!(parse_processes("not json").is_err());
    }

    #[cfg(windows)]
    #[test]
    fn the_real_list_has_this_process_with_its_command_line() {
        let all = SystemSessionProbe.processes().unwrap();
        let me = all.iter().find(|p| p.pid == std::process::id()).expect("this test process is listed");
        assert!(me.command_line.is_some(), "{me:?}");
    }
}
