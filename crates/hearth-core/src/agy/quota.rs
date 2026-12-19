use crate::model::{hide_console_window, Provider, QuotaBucket};
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Parse `agy usage --json` output into structured QuotaBuckets.
pub fn parse_agy_usage_json(raw: &str) -> Result<Vec<QuotaBucket>, String> {
    let v: Value =
        serde_json::from_str(raw.trim()).map_err(|e| format!("invalid usage json: {e}"))?;
    let mut out = Vec::new();
    let Some(groups) = v
        .pointer("/command/data/groups")
        .and_then(|x| x.as_array())
    else {
        return Ok(out);
    };
    for g in groups {
        let group_name = g
            .get("name")
            .and_then(|x| x.as_str())
            .unwrap_or("Unknown")
            .to_string();
        let Some(buckets) = g.get("buckets").and_then(|x| x.as_array()) else {
            continue;
        };
        for b in buckets {
            let id = b.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let name = b.get("name").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let window = b.get("window").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let remaining_fraction = b
                .get("remaining_fraction")
                .and_then(|x| x.as_f64())
                .unwrap_or(0.0);
            let reset_time = b
                .get("reset_time")
                .and_then(|x| x.as_str())
                .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                .map(|dt| dt.with_timezone(&Utc));
            let description = b
                .get("description")
                .and_then(|x| x.as_str())
                .map(|s| s.to_string());
            out.push(QuotaBucket {
                provider: Provider::Google,
                group: group_name.clone(),
                id,
                name,
                window,
                remaining_fraction,
                reset_time,
                description,
            });
        }
    }
    Ok(out)
}

/// `agy usage` cold-starts a language server; on a busy day that took 12-51 s, and 15 s killed it mid-start every time.
/// Callers run it off the UI thread (desktop, serve's refresher) or on request (`hearth status --quota`).
const USAGE_TIMEOUT_SECS: u64 = 45;

/// Invoke `agy.exe usage --json` with a `USAGE_TIMEOUT_SECS` timeout (C11) and return parsed quota buckets.
pub fn fetch_agy_usage() -> Result<Vec<QuotaBucket>, String> {
    let bin = crate::config::resolve_binary("agy")
        .unwrap_or_else(|| if cfg!(windows) { "agy.exe".into() } else { "agy".into() });
    let mut cmd = Command::new(&bin);
    cmd.args(["usage", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    hide_console_window(&mut cmd);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to run {bin} usage --json: {e}"))?;

    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();
    let stdout_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut s) = stdout_pipe.take() {
            let _ = s.read_to_end(&mut buf);
        }
        buf
    });
    let stderr_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut s) = stderr_pipe.take() {
            let _ = s.read_to_end(&mut buf);
        }
        buf
    });

    let deadline = Instant::now() + Duration::from_secs(USAGE_TIMEOUT_SECS);
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("{bin} usage --json timed out after {USAGE_TIMEOUT_SECS}s"));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => {
                let _ = child.kill();
                return Err(format!("failed waiting on {bin} usage: {e}"));
            }
        }
    };

    let stdout_bytes = stdout_handle.join().unwrap_or_default();
    let stderr_bytes = stderr_handle.join().unwrap_or_default();
    if !status.success() {
        let stderr = String::from_utf8_lossy(&stderr_bytes);
        return Err(format!("{bin} usage exited {}: {}", status, stderr.trim()));
    }
    let stdout = String::from_utf8_lossy(&stdout_bytes);
    parse_agy_usage_json(&stdout)
}
