//! GitHub per session branch, the way Orca links a worktree to its pull request and checks: read through the
//! user's own `gh` CLI (its login, no token kept by Hearth, no new crate). Read-only.

use crate::os::output_capped;
use serde::Deserialize;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

/// How long `gh` may take. It asks GitHub over the network.
const ANSWERS_WITHIN: Duration = Duration::from_secs(30);

/// How a branch's pull request stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrState {
    Open,
    Draft,
    Merged,
    Closed,
}

/// How its checks stand, all of them together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChecksState {
    None,
    Pending,
    Passing,
    Failing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchPr {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub state: PrState,
    pub checks: ChecksState,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GhPr {
    number: u64,
    title: String,
    url: String,
    state: String,
    #[serde(default)]
    is_draft: bool,
    #[serde(default)]
    status_check_rollup: Vec<GhCheck>,
}

#[derive(Deserialize)]
struct GhCheck {
    /// CheckRun: "COMPLETED" / "IN_PROGRESS" / "QUEUED"…; StatusContext has none.
    #[serde(default)]
    status: Option<String>,
    /// CheckRun: "SUCCESS" / "FAILURE" / "NEUTRAL" / "SKIPPED"…
    #[serde(default)]
    conclusion: Option<String>,
    /// StatusContext: "SUCCESS" / "PENDING" / "FAILURE" / "ERROR".
    #[serde(default)]
    state: Option<String>,
}

const FIELDS: &str = "number,title,url,state,isDraft,statusCheckRollup";

/// The pull request of `branch` in `repo`, if it has one. `Err` only when `gh` itself cannot answer (not
/// installed, not logged in, no network, no answer in time).
pub fn branch_pr(repo: &Path, branch: &str) -> Result<Option<BranchPr>, String> {
    let mut cmd = Command::new("gh");
    cmd.current_dir(repo).args(["pr", "view", branch, "--json", FIELDS]);
    let out = output_capped(&mut cmd, None, ANSWERS_WITHIN).map_err(|e| format!("run gh: {e}"))?;
    let out = out.ok_or("gh pr view took longer than 30 seconds, so Hearth stopped it.")?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        if err.contains("no pull requests found") {
            return Ok(None);
        }
        return Err(format!("gh pr view: {}", err.trim()));
    }
    parse_pr(&String::from_utf8_lossy(&out.stdout)).map(Some)
}

fn parse_pr(json: &str) -> Result<BranchPr, String> {
    let pr: GhPr = serde_json::from_str(json).map_err(|e| format!("gh's answer: {e}"))?;
    let state = match (pr.state.as_str(), pr.is_draft) {
        ("MERGED", _) => PrState::Merged,
        ("CLOSED", _) => PrState::Closed,
        (_, true) => PrState::Draft,
        _ => PrState::Open,
    };
    Ok(BranchPr { number: pr.number, title: pr.title, url: pr.url, state, checks: checks_of(&pr.status_check_rollup) })
}

/// Failing wins over pending, pending over passing; skipped and neutral checks count as passing.
fn checks_of(checks: &[GhCheck]) -> ChecksState {
    if checks.is_empty() {
        return ChecksState::None;
    }
    let mut pending = false;
    for c in checks {
        let verdict = c.conclusion.as_deref().or(c.state.as_deref()).unwrap_or("");
        match verdict {
            "FAILURE" | "ERROR" | "TIMED_OUT" | "CANCELLED" | "ACTION_REQUIRED" | "STARTUP_FAILURE" => {
                return ChecksState::Failing
            }
            "PENDING" | "EXPECTED" => pending = true,
            "" => pending |= c.status.as_deref() != Some("COMPLETED"),
            _ => {}
        }
    }
    if pending {
        ChecksState::Pending
    } else {
        ChecksState::Passing
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pr_and_its_checks_are_read_from_gh() {
        let json = r#"{"number":12,"title":"Paste","url":"https://github.com/o/r/pull/12","state":"OPEN","isDraft":false,
            "statusCheckRollup":[{"__typename":"CheckRun","status":"COMPLETED","conclusion":"SUCCESS"},
                                 {"__typename":"CheckRun","status":"IN_PROGRESS","conclusion":""}]}"#;
        let pr = parse_pr(json).unwrap();
        assert_eq!((pr.number, pr.state, pr.checks), (12, PrState::Open, ChecksState::Pending));
    }

    #[test]
    fn failing_beats_pending_and_drafts_and_merges_are_told_apart() {
        let check = |status: Option<&str>, conclusion: Option<&str>, state: Option<&str>| GhCheck {
            status: status.map(Into::into),
            conclusion: conclusion.map(Into::into),
            state: state.map(Into::into),
        };
        assert_eq!(checks_of(&[]), ChecksState::None);
        assert_eq!(checks_of(&[check(None, None, Some("PENDING")), check(Some("COMPLETED"), Some("FAILURE"), None)]), ChecksState::Failing);
        assert_eq!(checks_of(&[check(Some("COMPLETED"), Some("SKIPPED"), None), check(None, None, Some("SUCCESS"))]), ChecksState::Passing);
        let draft = r#"{"number":1,"title":"t","url":"u","state":"OPEN","isDraft":true}"#;
        assert_eq!(parse_pr(draft).unwrap().state, PrState::Draft);
        let merged = r#"{"number":1,"title":"t","url":"u","state":"MERGED","isDraft":true}"#;
        assert_eq!(parse_pr(merged).unwrap().state, PrState::Merged);
    }
}
