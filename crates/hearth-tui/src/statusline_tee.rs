use chrono::Utc;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};

/// Mirror Claude Code `statusLine` `rate_limits` to `<hearth_state_dir>/claude-quota.json`
/// (best-effort; never fails on missing/malformed JSON or read-only disks) and forward
/// stdin/stdout verbatim to an optional wrapped statusline command.
pub fn cmd_statusline_tee(
    hearth_state_dir: &Path,
    wrapped: &[String],
    stdin: &mut impl Read,
    stdout: &mut impl Write,
) -> Result<i32, String> {
    let mut buf = Vec::new();
    stdin
        .read_to_end(&mut buf)
        .map_err(|e| format!("read statusline stdin: {e}"))?;

    let _ = hearth_core::claude::write_claude_quota_snapshot(hearth_state_dir, &buf, Utc::now());

    if wrapped.is_empty() {
        return Ok(0);
    }

    let mut cmd = Command::new(&wrapped[0]);
    cmd.args(&wrapped[1..])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("spawn wrapped statusline `{}`: {e}", wrapped[0]))?;

    if let Some(mut child_stdin) = child.stdin.take() {
        match child_stdin.write_all(&buf) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => {}
            Err(e) => return Err(format!("write wrapped statusline stdin: {e}")),
        }
    }

    if let Some(mut child_stdout) = child.stdout.take() {
        std::io::copy(&mut child_stdout, stdout)
            .map_err(|e| format!("forward wrapped statusline stdout: {e}"))?;
        stdout
            .flush()
            .map_err(|e| format!("flush statusline stdout: {e}"))?;
    }

    let status = child
        .wait()
        .map_err(|e| format!("wait wrapped statusline `{}`: {e}", wrapped[0]))?;
    Ok(status.code().unwrap_or(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::DateTime;
    use hearth_core::claude::compute_claude_usage_buckets;
    use std::io::Cursor;
    use tempfile::TempDir;

    #[test]
    fn extracts_rate_limits_and_round_trips_through_buckets() {
        let tmp = TempDir::new().unwrap();
        let reset_secs = 1_797_697_200i64;
        let payload = format!(
            r#"{{
                "model": {{ "id": "claude-opus-5-5", "display_name": "Opus 5.5" }},
                "rate_limits": {{
                    "five_hour": {{ "used_percentage": 32.0, "resets_at": {reset_secs} }},
                    "seven_day": {{ "used_percentage": 14.0, "resets_at": 1798280000 }}
                }}
            }}"#
        );

        let mut out = Vec::new();
        let code = cmd_statusline_tee(
            tmp.path(),
            &[],
            &mut Cursor::new(payload.as_bytes()),
            &mut out,
        )
        .unwrap();
        assert_eq!(code, 0);
        assert!(out.is_empty());

        let buckets = compute_claude_usage_buckets(&[], Utc::now(), tmp.path());
        assert_eq!(buckets.len(), 2);
        assert_eq!(buckets[0].id, "claude-5h");
        assert!((buckets[0].remaining_fraction - 0.68).abs() < 1e-6);
        assert_eq!(
            buckets[0].reset_time,
            DateTime::from_timestamp(reset_secs, 0)
        );
        assert_eq!(buckets[1].id, "claude-weekly");
        assert!((buckets[1].remaining_fraction - 0.86).abs() < 1e-6);
        assert_eq!(
            buckets[1].reset_time,
            DateTime::from_timestamp(1_798_280_000, 0)
        );
    }

    #[test]
    fn payload_without_rate_limits_does_not_clobber_existing_snapshot() {
        let tmp = TempDir::new().unwrap();
        let first = br#"{"rate_limits":{"five_hour":{"used_percentage":25.0,"resets_at":1797697200}}}"#;
        let mut out = Vec::new();
        assert_eq!(
            cmd_statusline_tee(tmp.path(), &[], &mut Cursor::new(first), &mut out).unwrap(),
            0
        );
        let saved = std::fs::read_to_string(tmp.path().join("claude-quota.json")).unwrap();

        let second = br#"{"model":{"id":"claude-opus-5-5","display_name":"Opus 5.5"}}"#;
        assert_eq!(
            cmd_statusline_tee(tmp.path(), &[], &mut Cursor::new(second), &mut out).unwrap(),
            0
        );
        let after = std::fs::read_to_string(tmp.path().join("claude-quota.json")).unwrap();
        assert_eq!(saved, after);
    }

    #[test]
    fn invalid_json_does_not_error_and_returns_zero() {
        let tmp = TempDir::new().unwrap();
        let mut out = Vec::new();
        let code = cmd_statusline_tee(
            tmp.path(),
            &[],
            &mut Cursor::new(b"{not valid json"),
            &mut out,
        )
        .unwrap();
        assert_eq!(code, 0);
        assert!(!tmp.path().join("claude-quota.json").exists());
    }
}
