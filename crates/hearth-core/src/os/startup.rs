//! "Start with Windows": the tray's value under the current user's Run key, read and written with a hidden
//! `reg.exe` so no console flashes up and no registry crate is needed. Settings and the tray's menu both change it.

use std::path::Path;
use std::process::{Command, Stdio};

const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE_NAME: &str = "HearthTray";
const TRAY: &str = "hearth-tray.exe";

/// Whether the tray's Run value exists.
pub fn is_enabled() -> bool {
    crate::os::registry_text(crate::os::CURRENT_USER, RUN_KEY.trim_start_matches("HKCU\\"), VALUE_NAME).is_some()
}

/// Points the Run value at the hearth-tray.exe beside this program, quoted so a path with spaces starts.
fn enable() -> Result<(), String> {
    let tray = std::env::current_exe().map_err(|e| format!("find hearth-tray.exe: {e}"))?.with_file_name(TRAY);
    if !tray.is_file() {
        return Err(format!("{} is not there", tray.display()));
    }
    reg(&["add", RUN_KEY, "/v", VALUE_NAME, "/t", "REG_SZ", "/d", &run_value(&tray), "/f"])
}

fn disable() -> Result<(), String> {
    reg(&["delete", RUN_KEY, "/v", VALUE_NAME, "/f"])
}

/// Sets it to `on`, and gives what it is afterwards.
pub fn set(on: bool) -> Result<bool, String> {
    if on { enable() } else { disable() }.map(|()| on)
}

/// The Run value's data: the exe path in quotes.
fn run_value(exe: &Path) -> String {
    format!("\"{}\"", exe.display())
}

fn reg(args: &[&str]) -> Result<(), String> {
    let mut cmd = Command::new("reg.exe");
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    crate::hide_console_window(&mut cmd);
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
