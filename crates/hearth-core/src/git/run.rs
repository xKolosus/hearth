//! Running `git` in a repository: no console window on Windows, stdout as text, stderr in the error.

use crate::model::hide_console_window;
use std::path::Path;
use std::process::Command;

/// `git -C <repo> <args>`; the trimmed stdout, or git's own message when it fails.
pub fn git(repo: &Path, args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(repo).args(args);
    hide_console_window(&mut cmd);
    let out = cmd.output().map_err(|e| format!("run git: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(format!("git {}: {}", args.first().copied().unwrap_or(""), if err.is_empty() { out.status.to_string() } else { err }))
    }
}
