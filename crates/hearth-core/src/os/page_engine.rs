//! WebView2, the part of Windows that shows web pages inside a program. Windows 11 has it; a new Windows 10 may not.

/// Whether this PC has it. Always `true` where Windows is not the system: there is nothing to get.
#[cfg(not(windows))]
pub fn has_page_engine() -> bool {
    true
}

#[cfg(not(windows))]
pub fn get_page_engine() -> Result<(), String> {
    Err("Only Windows has it".into())
}

/// Asked the way Microsoft's page on shipping WebView2 says to: its version, for the PC or for this person. Its program is
/// looked for too. One that is there can still be too old for a page: only opening it tells.
#[cfg(windows)]
pub fn has_page_engine() -> bool {
    use super::path_now::{registry_text, CURRENT_USER, LOCAL_MACHINE};
    const ID: &str = "{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";
    let places = [
        (LOCAL_MACHINE, format!(r"SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{ID}")),
        (LOCAL_MACHINE, format!(r"SOFTWARE\Microsoft\EdgeUpdate\Clients\{ID}")),
        (CURRENT_USER, format!(r"Software\Microsoft\EdgeUpdate\Clients\{ID}")),
    ];
    places.iter().any(|(root, key)| registry_text(*root, key, "pv").is_some_and(|version| {
        let at = registry_text(*root, key, "location").unwrap_or_default();
        !version.is_empty() && std::path::Path::new(&at).join(version).join("msedgewebview2.exe").is_file()
    }))
}

/// Gets Microsoft's own small installer and runs it out of sight, for this person only, so Windows asks for nothing.
/// Takes minutes: not for the window's thread.
#[cfg(windows)]
pub fn get_page_engine() -> Result<(), String> {
    use std::time::Duration;
    const FROM: &str = "https://go.microsoft.com/fwlink/p/?LinkId=2124703";
    const MOST: u64 = 32 * 1024 * 1024;
    let agent = ureq::Agent::config_builder().https_only(true).timeout_global(Some(Duration::from_secs(120))).build().new_agent();
    let mut answer = agent.get(FROM).call().map_err(|e| format!("Microsoft's site did not answer ({e})"))?;
    let program = answer.body_mut().with_config().limit(MOST).read_to_vec().map_err(|e| format!("the download stopped ({e})"))?;
    if !program.starts_with(b"MZ") {
        return Err("Microsoft's site sent something else".into());
    }
    let dir = std::env::temp_dir().join(format!("hearth-webview2-{}", super::random_token()?));
    std::fs::create_dir_all(&dir).map_err(|e| format!("no room for the download ({e})"))?;
    let file = dir.join("MicrosoftEdgeWebview2Setup.exe");
    let ran = std::fs::write(&file, program).and_then(|()| {
        let mut child = std::process::Command::new(&file).args(["/silent", "/install"]).spawn()?;
        super::wait_capped(&mut child, None, Some(Duration::from_secs(15 * 60)))
    });
    let _ = std::fs::remove_dir_all(&dir);
    let ended = ran.map_err(|e| format!("the installer did not run ({e})"))?;
    Err(match ended {
        super::Waited::Exited(_) if has_page_engine() => return Ok(()),
        super::Waited::Exited(status) => format!("Microsoft's installer stopped ({status})"),
        super::Waited::TimedOut => "it took more than 15 minutes".into(),
    })
}

#[cfg(all(test, windows))]
mod tests {
    /// By hand, on a PC that has it.
    #[test]
    #[ignore = "depends on the PC"]
    fn this_pc_has_it() {
        assert!(super::has_page_engine());
    }
}
