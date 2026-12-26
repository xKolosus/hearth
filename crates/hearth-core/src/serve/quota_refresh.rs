//! Serve keeps every provider's quota reading fresh (`provider_limits::refresh_all`): before this, only the desktop's start-up or `hearth status --quota` asked
//! `agy usage --json`, so the tray and status showed numbers hours old as if they were live. Every
//! `EVERY`, unless the person turned that off in the settings (doubling after each failure, up to `MAX_BACKOFF`) it asks again, never while an exclusive Anvil job
//! runs (a benchmark must not share the machine with agy's language server start-up).

use super::service::Service;
use crate::{HearthConfig, HearthPaths};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How often a healthy cache is refreshed.
const EVERY: Duration = Duration::from_secs(10 * 60);
/// The longest wait after repeated failures.
const MAX_BACKOFF: Duration = Duration::from_secs(60 * 60);
/// How long to wait before trying again while an exclusive job runs.
const BUSY_RETRY: Duration = Duration::from_secs(60);

/// Whether Hearth may ask by itself. Settings that cannot be read may say no.
fn may_ask(paths: &HearthPaths) -> bool {
    HearthConfig::load_strict(paths).is_ok_and(|cfg| cfg.auto_refresh_quota_on_startup)
}

/// The wait before the next fetch after `failures` failures in a row.
pub fn next_wait(failures: u32) -> Duration {
    let doubled = EVERY.saturating_mul(1u32.checked_shl(failures.min(8)).unwrap_or(u32::MAX));
    doubled.min(MAX_BACKOFF)
}

/// Starts the refresher thread. The first fetch waits one `BUSY_RETRY`, so serve's own start-up stays light.
pub fn start(paths: HearthPaths, service: Arc<Mutex<Service>>) {
    std::thread::spawn(move || {
        let mut failures = 0u32;
        let mut wait = BUSY_RETRY;
        loop {
            std::thread::sleep(wait);
            let exclusive = service.lock().map(|s| s.exclusive_running()).unwrap_or(true);
            // Looked at again each minute, so turning it on is soon noticed.
            if exclusive || !may_ask(&paths) {
                wait = BUSY_RETRY;
                continue;
            }
            let read = crate::provider_limits::refresh_all(&paths);
            // One that answers keeps the pace: the other's trouble must not make its reading old.
            let answered = read.agy.is_some_and(|r| r.is_ok()) || read.claude.is_some_and(|r| r.is_ok());
            failures = if answered { 0 } else { failures.saturating_add(1) };
            wait = next_wait(failures);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_asks_nobody_while_the_person_wants_no_asking() {
        let tmp = tempfile::TempDir::new().unwrap();
        let paths = HearthPaths {
            agy_brain_dir: tmp.path().join("brain"),
            claude_projects_dir: tmp.path().join("projects"),
            hearth_state_dir: tmp.path().join("state"),
            code_roots: Vec::new(),
        };
        let set = |on| HearthConfig { auto_refresh_quota_on_startup: on, ..Default::default() }.save(&paths).unwrap();
        set(false);
        assert!(!may_ask(&paths));
        set(true);
        assert!(may_ask(&paths));
        std::fs::write(HearthConfig::config_path(&paths), "{ broken").unwrap();
        assert!(!may_ask(&paths), "it may say no");
    }

    #[test]
    fn a_healthy_cache_refreshes_every_ten_minutes_and_failures_back_off_to_an_hour() {
        assert_eq!(next_wait(0), Duration::from_secs(600));
        assert_eq!(next_wait(1), Duration::from_secs(1200));
        assert_eq!(next_wait(2), Duration::from_secs(2400));
        assert_eq!(next_wait(3), MAX_BACKOFF);
        assert_eq!(next_wait(40), MAX_BACKOFF);
    }
}
