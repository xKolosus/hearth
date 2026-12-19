//! "Start with Windows": the tray's value under the current user's Run key, read and written with a hidden
//! `reg.exe` so no console flashes up and no registry crate is needed.

use std::path::Path;
use std::process::{Command, Stdio};

const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE_NAME: &str = "HearthTray";

/// Whether the tray's Run value exists. A failed query reads as off.
pub fn is_enabled() -> bool {
    reg(&["query", RUN_KEY, "/v", VALUE_NAME]).is_ok()
}

/// Points the Run value at this hearth-tray.exe, quoted so a path with spaces starts.
pub fn enable() -> Result<(), String> {
    let me = std::env::current_exe().map_err(|e| format!("find hearth-tray.exe: {e}"))?;
    reg(&["add", RUN_KEY, "/v", VALUE_NAME, "/t", "REG_SZ", "/d", &run_value(&me), "/f"])
}

pub fn disable() -> Result<(), String> {
    reg(&["delete", RUN_KEY, "/v", VALUE_NAME, "/f"])
}

/// Turns the setting over and returns the new one.
pub fn toggle(enabled: bool) -> Result<bool, String> {
    if enabled {
        disable().map(|()| false)
    } else {
        enable().map(|()| true)
    }
}

/// The Run value's data: the exe path in quotes.
fn run_value(exe: &Path) -> String {
    format!("\"{}\"", exe.display())
}

fn reg(args: &[&str]) -> Result<(), String> {
    let mut cmd = Command::new("reg.exe");
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    hearth_core::hide_console_window(&mut cmd);
    let status = cmd.status().map_err(|e| format!("run reg.exe: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("reg.exe {} failed ({status})", args.first().copied().unwrap_or_default()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn the_run_value_quotes_the_whole_path() {
        let exe = PathBuf::from(r"C:\Program Files\Hearth\hearth-tray.exe");
        assert_eq!(run_value(&exe), r#""C:\Program Files\Hearth\hearth-tray.exe""#);
    }
}
