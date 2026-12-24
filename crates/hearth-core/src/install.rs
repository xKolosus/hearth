//! Installs an assistant's program with its maker's own command, out of sight: nobody has to know a terminal. Only on the
//! person's click, and only the commands in [`install_command`].

use crate::config::HearthConfig;
use crate::model::{hide_console_window, Provider};
use crate::os::{wait_capped, JobMeter, Waited};
use crate::sign_in::{install_command, program};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// A few hundred megabytes over a slow line.
const CAP: Duration = Duration::from_secs(30 * 60);

/// The site `provider`'s installer comes from, to be said before anything runs.
pub fn install_site(provider: Provider) -> Option<&'static str> {
    install_command(provider)?.split("https://").nth(1)?.split('/').next()
}

/// Takes minutes: not for the window's thread. An error is in words for the person.
pub fn install(provider: Provider, cfg: &HearthConfig) -> Result<(), String> {
    let (command, site) = install_command(provider).zip(install_site(provider)).ok_or("There is no installer for this system")?;
    let ran = run(command, CAP);
    // Whatever it said, what counts is whether the program is there.
    if program(provider, cfg).is_some() {
        return Ok(());
    }
    if !answers(command) {
        return Err(format!("{site} did not answer. Look at the internet connection."));
    }
    Err(match ran {
        Ok(()) => "The installer ended, and the program is not there".to_string(),
        Err(why) => why,
    })
}

fn answers(command: &str) -> bool {
    let Some(address) = command.split_whitespace().find(|w| w.starts_with("https://")) else { return true };
    let agent = ureq::Agent::config_builder().https_only(true).timeout_global(Some(Duration::from_secs(20))).build().new_agent();
    agent.get(address).call().is_ok()
}

fn run(command: &str, cap: Duration) -> Result<(), String> {
    let dir = std::env::temp_dir().join(format!("hearth-install-{}", crate::os::random_token()?));
    std::fs::create_dir_all(&dir).map_err(|e| format!("No room for the installer ({e})"))?;
    let ended = run_in(&dir, command, cap);
    let _ = std::fs::remove_dir_all(&dir);
    ended
}

fn run_in(dir: &Path, command: &str, cap: Duration) -> Result<(), String> {
    let (out, err) = (dir.join("out.txt"), dir.join("err.txt"));
    let file = |path: &PathBuf| std::fs::File::create(path).map(Stdio::from).map_err(|e| format!("No room for the installer ({e})"));
    // Windows' own, not another program of that name. Drawing its progress would slow a download many times over.
    let shell = PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into())).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let script = format!("$ProgressPreference = 'SilentlyContinue'; try {{ {command} }} catch {{ [Console]::Error.WriteLine($_.Exception.Message); exit 1 }}");
    let mut cmd = Command::new(shell);
    cmd.args(["-NoProfile", "-NonInteractive", "-OutputFormat", "Text", "-Command", &script]);
    cmd.current_dir(dir).stdin(Stdio::null()).stdout(file(&out)?).stderr(file(&err)?);
    hide_console_window(&mut cmd);
    let mut child = cmd.spawn().map_err(|e| format!("The installer did not start ({e})"))?;
    let meter = JobMeter::new().ok().filter(|m| m.assign(&child).is_ok());
    match wait_capped(&mut child, meter.as_ref(), Some(cap)).map_err(|e| format!("The installer was lost ({e})"))? {
        Waited::Exited(status) if status.success() => Ok(()),
        Waited::Exited(status) => Err(said(&read(&err), &read(&out)).unwrap_or_else(|| format!("The installer stopped ({status})"))),
        Waited::TimedOut => Err(format!("It took more than {} minutes and was stopped", cap.as_secs() / 60)),
    }
}

fn read(path: &Path) -> String {
    std::fs::read(path).map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).unwrap_or_default()
}

/// What the installer gave as its reason, in one short line.
fn said(err: &str, out: &str) -> Option<String> {
    const LONGEST: usize = 160;
    let mut lines = err.lines().map(str::trim).filter(|l| !l.is_empty());
    let line = lines.next().or_else(|| out.lines().map(str::trim).rfind(|l| !l.is_empty()))?;
    let short: String = line.chars().take(LONGEST).collect();
    Some(if short.len() < line.len() { format!("{short}\u{2026}") } else { short })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_site_is_the_makers_own() {
        let sites = [(Provider::Anthropic, "claude.ai"), (Provider::Google, "antigravity.google")];
        for (provider, site) in sites {
            assert_eq!(install_site(provider), cfg!(windows).then_some(site));
        }
        assert_eq!(install_site(Provider::OpenCode), None);
        assert!(install(Provider::OpenCode, &HearthConfig::default()).is_err(), "nothing is run for it");
    }

    #[test]
    fn a_reason_is_one_short_line() {
        assert_eq!(said("\r\nNo room on the disk\r\n  + CategoryInfo", "Setting up"), Some("No room on the disk".into()));
        assert_eq!(said("", "Setting up\nIt needs Windows 10\n"), Some("It needs Windows 10".into()));
        assert_eq!(said(" \n", ""), None);
        assert_eq!(said(&"ñ".repeat(400), "").unwrap().chars().count(), 161);
    }

    #[cfg(windows)]
    #[test]
    fn a_command_runs_out_of_sight_and_says_why_it_stopped() {
        let cap = Duration::from_secs(60);
        assert_eq!(run("Write-Output 'fine'", cap), Ok(()));
        assert_eq!(run("throw 'No room on the disk'", cap), Err("No room on the disk".into()));
        assert_eq!(run("$ErrorActionPreference = 'Stop'; Write-Error 'Wrong checksum'; exit 1", cap), Err("Wrong checksum".into()));
        assert_eq!(run("Write-Output 'Not for this Windows'; exit 3", cap), Err("Not for this Windows".into()));
    }
}
