//! Whether a newer Hearth is out: one look a day at GitHub's public list of releases, and only once the person has turned
//! it on in Settings. The question says nothing about this PC, not even which Hearth asks. Nothing is downloaded: the
//! person gets a link to the release's page.

use crate::config::HearthConfig;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Major, minor, patch.
pub type Version = (u32, u32, u32);

const LATEST: &str = "https://api.github.com/repos/xKolosus/hearth/releases/latest";
const PAGES: &str = "https://github.com/xKolosus/hearth/releases/tag";
/// Between two looks, also after one that failed.
const LOOK_AGAIN_AFTER_HOURS: i64 = 24;
const ANSWERS_WITHIN: Duration = Duration::from_secs(10);
const MOST_BYTES: u64 = 1024 * 1024;

/// What the last look found, in `update-check.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct LastLook {
    tried_at: DateTime<Utc>,
    /// The newest release's tag, known from this look or an earlier one.
    #[serde(default)]
    latest: Option<String>,
}

/// The only parts of GitHub's answer that are read. The addresses in it are not: see [`release_url`].
#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
}

/// "v1.2.3" and nothing else: no missing part, no leading zero, nothing after the numbers.
pub fn parse_semver_tag(tag: &str) -> Option<Version> {
    let mut parts = tag.strip_prefix('v')?.split('.');
    let mut number = || -> Option<u32> {
        let part = parts.next()?;
        let digits = !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
        let plain = digits && (part == "0" || !part.starts_with('0'));
        if plain { part.parse().ok() } else { None }
    };
    let version = (number()?, number()?, number()?);
    parts.next().is_none().then_some(version)
}

/// "1.2.3".
pub fn version_text((major, minor, patch): Version) -> String {
    format!("{major}.{minor}.{patch}")
}

/// The release's page, made from its numbers alone, so that no answer from the network can send the person elsewhere.
pub fn release_url(version: Version) -> String {
    format!("{PAGES}/v{}", version_text(version))
}

/// The newer Hearth the last look found, if it is newer than `current_version` ("0.4.0"). Reads one small file and never
/// uses the network.
pub fn cached_update(state_dir: &Path, current_version: &str) -> Option<Version> {
    newer_than(last_look(state_dir)?.latest.as_deref(), current_version)
}

/// Like [`cached_update`], and looks at GitHub first when the last look is a day old. With the check off in Settings it
/// does nothing at all. It may take 10 seconds: not for the window's thread.
pub fn check_if_due(cfg: &HearthConfig, state_dir: &Path, current_version: &str) -> Option<Version> {
    check_with(cfg, state_dir, current_version, Utc::now(), ask_github)
}

fn check_with(
    cfg: &HearthConfig,
    state_dir: &Path,
    current_version: &str,
    now: DateTime<Utc>,
    ask: impl FnOnce() -> Result<Option<Version>, String>,
) -> Option<Version> {
    if !cfg.check_updates {
        return None;
    }
    let before = last_look(state_dir);
    if let Some(look) = before.as_ref().filter(|look| !is_due(look.tried_at, now)) {
        return newer_than(look.latest.as_deref(), current_version);
    }
    let latest = match ask() {
        Ok(found) => found.map(|version| format!("v{}", version_text(version))),
        // Offline today: what was known yesterday is still so.
        Err(_) => before.and_then(|look| look.latest),
    };
    let look = LastLook { tried_at: now, latest };
    // Not kept, it is asked again a little sooner.
    let _ = keep(state_dir, &look);
    newer_than(look.latest.as_deref(), current_version)
}

/// A look from the future was made by a clock that was wrong.
fn is_due(tried_at: DateTime<Utc>, now: DateTime<Utc>) -> bool {
    tried_at > now || now - tried_at >= chrono::Duration::hours(LOOK_AGAIN_AFTER_HOURS)
}

fn newer_than(tag: Option<&str>, current_version: &str) -> Option<Version> {
    let current = parse_semver_tag(&format!("v{current_version}"))?;
    parse_semver_tag(tag?).filter(|latest| *latest > current)
}

fn look_file(state_dir: &Path) -> PathBuf {
    state_dir.join("update-check.json")
}

fn last_look(state_dir: &Path) -> Option<LastLook> {
    use std::io::Read;
    let file = std::fs::File::open(look_file(state_dir)).ok()?;
    let mut text = String::new();
    file.take(64 * 1024).read_to_string(&mut text).ok()?;
    serde_json::from_str(&text).ok()
}

/// In one step, so that nobody reads half a file.
fn keep(state_dir: &Path, look: &LastLook) -> std::io::Result<()> {
    std::fs::create_dir_all(state_dir)?;
    let file = look_file(state_dir);
    let half = file.with_extension(format!("json.{}.tmp", std::process::id()));
    let kept = std::fs::write(&half, serde_json::to_vec_pretty(look)?).and_then(|()| std::fs::rename(&half, &file));
    if kept.is_err() {
        let _ = std::fs::remove_file(&half);
    }
    kept
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(0)
        .timeout_global(Some(ANSWERS_WITHIN))
        .http_status_as_error(false)
        .user_agent("hearth")
        .build()
        .new_agent()
}

fn ask_github() -> Result<Option<Version>, String> {
    let mut resp = agent().get(LATEST).header("Accept", "application/vnd.github+json").call().map_err(|e| e.to_string())?;
    match resp.status().as_u16() {
        200 => {}
        // No release is out yet.
        404 => return Ok(None),
        status => return Err(format!("HTTP {status}")),
    }
    let body = resp.body_mut().with_config().limit(MOST_BYTES).read_to_vec().map_err(|e| e.to_string())?;
    read_release(&body)
}

/// The version in GitHub's answer; `None` for a draft, a trial version or a tag that is no plain version.
fn read_release(body: &[u8]) -> Result<Option<Version>, String> {
    let release: Release = serde_json::from_slice(body).map_err(|e| e.to_string())?;
    Ok(parse_semver_tag(&release.tag_name).filter(|_| !release.draft && !release.prerelease))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use tempfile::TempDir;

    fn on() -> HearthConfig {
        HearthConfig { check_updates: true, ..HearthConfig::default() }
    }

    fn at(hours: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000, 0).unwrap() + chrono::Duration::hours(hours)
    }

    fn never() -> Result<Option<Version>, String> {
        panic!("the network was used")
    }

    #[test]
    fn a_tag_is_a_v_and_three_plain_numbers() {
        for (tag, version) in [("v0.4.0", (0, 4, 0)), ("v10.20.30", (10, 20, 30)), ("v0.0.0", (0, 0, 0))] {
            assert_eq!(parse_semver_tag(tag), Some(version), "{tag}");
        }
        for tag in [
            "", "v", "1.2", "1.2.3", "v1.2", "v1.2.3.4", "v1.2.", "v1..3", "V1.2.3", "vv1.2.3", "v1.2.3-rc1", "v1.2.3+4", "v+1.2.3", "v-1.2.3",
            "v01.2.3", "v1.02.3", "v1.2.00", " v1.2.3", "v1.2.3 ", "v1.2.3\n", "v1.2.99999999999", "v1.2.\u{663}", "v1.2.3/../../x",
        ] {
            assert_eq!(parse_semver_tag(tag), None, "{tag:?}");
        }
    }

    #[test]
    fn versions_are_compared_as_numbers() {
        assert_eq!(newer_than(Some("v0.10.0"), "0.9.9"), Some((0, 10, 0)));
        assert_eq!(newer_than(Some("v1.0.0"), "0.99.99"), Some((1, 0, 0)));
        for tag in ["v0.9.9", "v0.9.8", "v0.8.10", "nonsense"] {
            assert_eq!(newer_than(Some(tag), "0.9.9"), None, "{tag}");
        }
        assert_eq!(newer_than(None, "0.9.9"), None);
        assert_eq!(newer_than(Some("v9.0.0"), "0.9.9-dev"), None, "a build that is no release is told nothing");
    }

    #[test]
    fn with_the_check_off_nothing_is_asked_read_or_written() {
        let tmp = TempDir::new().unwrap();
        assert!(!HearthConfig::default().check_updates, "off until the person turns it on");
        assert_eq!(check_with(&HearthConfig::default(), tmp.path(), "0.1.0", at(0), never), None);
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0);
        keep(tmp.path(), &LastLook { tried_at: at(-100), latest: Some("v9.0.0".into()) }).unwrap();
        assert_eq!(check_with(&HearthConfig::default(), tmp.path(), "0.1.0", at(0), never), None);
    }

    #[test]
    fn github_is_asked_once_a_day() {
        let tmp = TempDir::new().unwrap();
        let state = tmp.path().join("not-there-yet");
        let asked = Cell::new(0);
        let look = |hours: i64| {
            check_with(&on(), &state, "0.1.0", at(hours), || {
                asked.set(asked.get() + 1);
                Ok(Some((0, 4, 0)))
            })
        };
        assert_eq!((look(0), asked.get()), (Some((0, 4, 0)), 1));
        assert_eq!((look(1), look(23), asked.get()), (Some((0, 4, 0)), Some((0, 4, 0)), 1));
        assert_eq!((look(24), asked.get()), (Some((0, 4, 0)), 2));
        let files: Vec<_> = std::fs::read_dir(&state).unwrap().map(|f| f.unwrap().file_name()).collect();
        assert_eq!(files, ["update-check.json"], "no half file stays");
    }

    #[test]
    fn a_look_that_failed_counts_for_the_day_and_forgets_nothing() {
        let tmp = TempDir::new().unwrap();
        let fails = || Err("no network".to_string());
        assert_eq!(check_with(&on(), tmp.path(), "0.1.0", at(0), fails), None);
        assert_eq!(check_with(&on(), tmp.path(), "0.1.0", at(23), never), None);
        assert_eq!(check_with(&on(), tmp.path(), "0.1.0", at(24), || Ok(Some((0, 4, 0)))), Some((0, 4, 0)));
        assert_eq!(check_with(&on(), tmp.path(), "0.1.0", at(48), fails), Some((0, 4, 0)));
        assert_eq!(check_with(&on(), tmp.path(), "0.1.0", at(71), never), Some((0, 4, 0)));
        // Taken back by its maker: an answer, not a failure.
        assert_eq!(check_with(&on(), tmp.path(), "0.1.0", at(72), || Ok(None)), None);
    }

    #[test]
    fn a_look_from_the_future_or_a_broken_file_is_no_look() {
        let tmp = TempDir::new().unwrap();
        keep(tmp.path(), &LastLook { tried_at: at(1), latest: None }).unwrap();
        assert_eq!(check_with(&on(), tmp.path(), "0.1.0", at(0), || Ok(Some((0, 4, 0)))), Some((0, 4, 0)));
        assert_eq!(last_look(tmp.path()).unwrap().tried_at, at(0));
        std::fs::write(look_file(tmp.path()), "{ broken").unwrap();
        assert_eq!(cached_update(tmp.path(), "0.1.0"), None);
        assert_eq!(check_with(&on(), tmp.path(), "0.1.0", at(1), || Ok(Some((0, 5, 0)))), Some((0, 5, 0)));
    }

    #[test]
    fn the_notice_goes_as_soon_as_hearth_is_updated() {
        let tmp = TempDir::new().unwrap();
        assert_eq!(cached_update(tmp.path(), "0.1.0"), None, "never looked");
        assert_eq!(check_with(&on(), tmp.path(), "0.1.0", at(0), || Ok(Some((0, 4, 0)))), Some((0, 4, 0)));
        assert_eq!(cached_update(tmp.path(), "0.1.0"), Some((0, 4, 0)));
        for updated in ["0.4.0", "0.4.1"] {
            assert_eq!(cached_update(tmp.path(), updated), None);
            assert_eq!(check_with(&on(), tmp.path(), updated, at(1), never), None);
        }
    }

    #[test]
    fn the_address_comes_from_the_numbers_and_never_from_the_answer() {
        let body = br#"{"tag_name": "v0.4.0", "draft": false, "prerelease": false, "html_url": "https://evil.example/hearth.exe", "body": "x"}"#;
        let found = read_release(body).unwrap().unwrap();
        assert_eq!(release_url(found), "https://github.com/xKolosus/hearth/releases/tag/v0.4.0");
        let tmp = TempDir::new().unwrap();
        check_with(&on(), tmp.path(), "0.1.0", at(0), || read_release(body));
        assert!(!std::fs::read_to_string(look_file(tmp.path())).unwrap().contains("evil"));
        // Nor from the file, which any program could have written.
        std::fs::write(look_file(tmp.path()), r#"{"tried_at": "2026-12-27T10:00:00Z", "latest": "v9.0.0/../../evil"}"#).unwrap();
        assert_eq!(cached_update(tmp.path(), "0.1.0"), None);
    }

    #[test]
    fn drafts_trial_versions_and_strange_answers_are_no_update() {
        let read = |body: &str| read_release(body.as_bytes());
        assert_eq!(read(r#"{"tag_name": "v0.4.0", "draft": true, "prerelease": false}"#), Ok(None));
        assert_eq!(read(r#"{"tag_name": "v0.4.0", "draft": false, "prerelease": true}"#), Ok(None));
        assert_eq!(read(r#"{"tag_name": "nightly", "draft": false, "prerelease": false}"#), Ok(None));
        for strange in ["", "<html>", "[]", "{}", r#"{"tag_name": 4}"#] {
            assert!(read(strange).is_err(), "{strange}");
        }
    }

    #[test]
    fn the_question_says_nothing_about_this_pc_and_goes_nowhere_else() {
        let agent = agent();
        let config = agent.config();
        assert!(config.https_only());
        assert_eq!((config.max_redirects(), config.timeouts().global), (0, Some(ANSWERS_WITHIN)));
        assert!(format!("{:?}", config.user_agent()).contains("\"hearth\""), "no version in it");
        assert!(LATEST.starts_with("https://api.github.com/"));
    }
}
