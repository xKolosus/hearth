//! The thin I/O behind `session_owner`: the running processes' command lines and a transcript's write time.
//! Windows has no cheap call for another process's command line, so the probe asks CIM through one hidden
//! PowerShell; serve's waker calls it only for a session every other guard already lets through.

use super::session_owner::SessionProbe;
use chrono::{DateTime, Utc};
use std::path::Path;

#[derive(Debug, Clone, Copy, Default)]
pub struct SystemSessionProbe;

impl SessionProbe for SystemSessionProbe {
    fn command_lines(&self) -> Vec<String> {
        command_lines()
    }

    fn written_at(&self, transcript: &Path) -> Option<DateTime<Utc>> {
        std::fs::metadata(transcript).and_then(|m| m.modified()).ok().map(DateTime::<Utc>::from)
    }
}

#[cfg(windows)]
fn command_lines() -> Vec<String> {
    let mut cmd = std::process::Command::new("powershell.exe");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        "Get-CimInstance Win32_Process | ForEach-Object { $_.CommandLine }",
    ])
    .stdin(std::process::Stdio::null())
    .stderr(std::process::Stdio::null());
    crate::model::hide_console_window(&mut cmd);
    match cmd.output() {
        Ok(out) => String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect(),
        Err(_) => Vec::new(),
    }
}

#[cfg(not(windows))]
fn command_lines() -> Vec<String> {
    let Ok(dir) = std::fs::read_dir("/proc") else { return Vec::new() };
    dir.filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit()))
        .filter_map(|e| std::fs::read(e.path().join("cmdline")).ok())
        .map(|raw| String::from_utf8_lossy(&raw).replace('\0', " ").trim().to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_transcript_has_no_write_time_and_a_real_one_has() {
        let dir = tempfile::TempDir::new().unwrap();
        let file = dir.path().join("t.jsonl");
        assert_eq!(SystemSessionProbe.written_at(&file), None);
        std::fs::write(&file, b"{}").unwrap();
        let at = SystemSessionProbe.written_at(&file).unwrap();
        assert!((Utc::now() - at).num_seconds().abs() < 60);
    }
}
