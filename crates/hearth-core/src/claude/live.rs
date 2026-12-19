//! Claude Code's live registry: each running Claude process keeps `~/.claude/sessions/<pid>.json` saying which
//! session it runs and whether it is in a turn (`busy`) or waiting for a prompt (`idle`). A process that crashed
//! leaves its file behind, so an entry counts only while its pid runs and, when the entry says when the process
//! started (`procStart`, a FILETIME), only while that same process does.

use crate::model::{LiveState, LiveStatus};
use crate::os::{is_pid_alive, process_started_filetime};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use std::path::{Path, PathBuf};

/// A registry file larger than this is not one of Claude's (they are about 1 KB).
const MAX_ENTRY_BYTES: u64 = 64 * 1024;

/// One running Claude process and the session it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveSession {
    pub session_id: String,
    pub pid: u32,
    pub status: LiveStatus,
    pub status_at: Option<DateTime<Utc>>,
    pub name: Option<String>,
    pub cwd: Option<PathBuf>,
}

impl LiveSession {
    pub fn state(&self) -> LiveState {
        LiveState { status: self.status, since: self.status_at, name: self.name.clone() }
    }
}

/// The fields Hearth reads; the registry has many more, which are ignored.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    pid: u32,
    session_id: String,
    #[serde(default)]
    cwd: Option<PathBuf>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    status: Option<String>,
    /// Milliseconds since the Unix epoch.
    #[serde(default)]
    status_updated_at: Option<i64>,
    /// The process's start as a decimal FILETIME.
    #[serde(default)]
    proc_start: Option<String>,
}

/// One registry file's session, with the process start it claims; `None` if it is not a session entry.
pub fn parse_entry(text: &str) -> Option<(LiveSession, Option<u64>)> {
    let e: Entry = serde_json::from_str(text).ok()?;
    if e.session_id.trim().is_empty() || e.pid == 0 {
        return None;
    }
    let status = match e.status.as_deref() {
        Some("busy") => LiveStatus::Busy,
        _ => LiveStatus::Idle,
    };
    let session = LiveSession {
        session_id: e.session_id,
        pid: e.pid,
        status,
        status_at: e.status_updated_at.and_then(DateTime::<Utc>::from_timestamp_millis),
        name: e.name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty()),
        cwd: e.cwd,
    };
    Some((session, e.proc_start.and_then(|s| s.trim().parse().ok())))
}

/// The sessions whose Claude process runs now, one per session id, sorted by it.
pub fn scan_live(dir: &Path) -> Vec<LiveSession> {
    scan_live_with(dir, process_runs)
}

/// As [`scan_live`], with `runs(pid, proc_start)` saying whether an entry's process still runs.
pub fn scan_live_with(dir: &Path, runs: impl Fn(u32, Option<u64>) -> bool) -> Vec<LiveSession> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<LiveSession> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        if !entry.metadata().is_ok_and(|m| m.is_file() && m.len() <= MAX_ENTRY_BYTES) {
            continue;
        }
        let Some((session, started)) = std::fs::read_to_string(&path).ok().as_deref().and_then(parse_entry) else {
            continue;
        };
        if !runs(session.pid, started) {
            continue;
        }
        merge(&mut out, session);
    }
    out.sort_by(|a, b| a.session_id.cmp(&b.session_id));
    out
}

/// Two processes can hold one session (a resumed one beside the original): busy wins, then the newer status.
fn merge(out: &mut Vec<LiveSession>, session: LiveSession) {
    let Some(have) = out.iter_mut().find(|s| s.session_id == session.session_id) else {
        out.push(session);
        return;
    };
    let rank = |s: &LiveSession| (s.status == LiveStatus::Busy, s.status_at);
    if rank(&session) > rank(have) {
        *have = session;
    }
}

/// The real check: the pid runs and, when the entry says when its process started, it is that same process.
pub(crate) fn process_runs(pid: u32, proc_start: Option<u64>) -> bool {
    match proc_start {
        Some(start) => process_started_filetime(pid).map_or_else(|| is_pid_alive(pid), |t| t == start),
        None => is_pid_alive(pid),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A real registry entry (from Claude Code 2.1.345), its peer and socket fields kept, the names neutral.
    const REAL: &str = r#"{"pid":14916,"sessionId":"5747cee4-ef4c-4285-b84d-27dcefa0b650","cwd":"D:\\code\\demo","startedAt":1797663447202,"procStart":"134421370458845081","version":"2.1.345","peerProtocol":1,"peerFeatures":["notify_idle","artifact_yield"],"kind":"interactive","entrypoint":"claude-desktop","hostSessionId":"local_8c0b","pidDomain":"win32:desktop","asksForConvertedSkills":null,"messagingSocketPath":"\\\\.\\pipe\\LOCAL\\cc-msg-5","name":"Demo: open-world game","nameSince":1797663447202,"updatedAt":1797673428151,"status":"idle","statusUpdatedAt":1797673428151,"bridgeSessionId":"session_01"}"#;

    #[test]
    fn a_real_entry_is_read_and_its_other_keys_ignored() {
        let (s, started) = parse_entry(REAL).unwrap();
        assert_eq!(s.session_id, "5747cee4-ef4c-4285-b84d-27dcefa0b650");
        assert_eq!(s.pid, 14916);
        assert_eq!(s.status, LiveStatus::Idle);
        assert_eq!(s.status_at.map(|t| t.timestamp_millis()), Some(1797673428151));
        assert_eq!(s.name.as_deref(), Some("Demo: open-world game"));
        assert_eq!(s.cwd, Some(PathBuf::from(r"D:\code\demo")));
        assert_eq!(started, Some(134421370458845081));
        assert_eq!(s.state(), LiveState { status: LiveStatus::Idle, since: s.status_at, name: s.name.clone() });
    }

    #[test]
    fn busy_is_read_and_anything_else_is_idle_and_strangers_are_refused() {
        let busy = r#"{"pid":7,"sessionId":"a","status":"busy","newKey":{"x":1}}"#;
        assert_eq!(parse_entry(busy).unwrap().0.status, LiveStatus::Busy);
        assert_eq!(parse_entry(r#"{"pid":7,"sessionId":"a","status":"thinking"}"#).unwrap().0.status, LiveStatus::Idle);
        let bare = parse_entry(r#"{"pid":7,"sessionId":"a"}"#).unwrap();
        assert_eq!((bare.0.status, bare.0.status_at, bare.1), (LiveStatus::Idle, None, None));
        // The `.key` companions and anything without a session are not entries.
        assert!(parse_entry(r#"{"peerToken":"9","procStartFt":"1","pidDomain":"w"}"#).is_none());
        assert!(parse_entry(r#"{"pid":0,"sessionId":"a"}"#).is_none());
        assert!(parse_entry(r#"{"pid":7,"sessionId":" "}"#).is_none());
        assert!(parse_entry("not json").is_none());
    }

    #[test]
    fn only_running_processes_count_and_a_shared_session_is_busy_if_either_is() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, text: &str| std::fs::write(dir.path().join(name), text).unwrap();
        write("1.json", r#"{"pid":1,"sessionId":"s","status":"idle","statusUpdatedAt":2000,"procStart":"11"}"#);
        write("2.json", r#"{"pid":2,"sessionId":"s","status":"busy","statusUpdatedAt":1000}"#);
        write("3.json", r#"{"pid":3,"sessionId":"dead","status":"busy"}"#);
        write("4.json", r#"{"pid":4,"sessionId":"reused","status":"busy","procStart":"40"}"#);
        write("5.json", r#"{"pid":5,"sessionId":"b","status":"idle"}"#);
        write("1.abc.key", r#"{"pid":1,"sessionId":"key"}"#);
        // Pid 3 is gone; pid 4 runs, but it is a later process than the one that wrote its entry.
        let runs = |pid: u32, started: Option<u64>| match pid {
            3 => false,
            4 => started == Some(41),
            _ => true,
        };
        let live = scan_live_with(dir.path(), runs);
        let ids: Vec<(&str, LiveStatus, u32)> = live.iter().map(|s| (s.session_id.as_str(), s.status, s.pid)).collect();
        assert_eq!(ids, vec![("b", LiveStatus::Idle, 5), ("s", LiveStatus::Busy, 2)]);
        assert!(scan_live(&dir.path().join("missing")).is_empty());
    }

    #[test]
    fn this_process_runs_by_its_own_start_and_not_by_another() {
        let me = std::process::id();
        assert!(process_runs(me, None));
        if let Some(start) = process_started_filetime(me) {
            assert!(process_runs(me, Some(start)));
            assert!(!process_runs(me, Some(start + 1)), "a reused pid is not the process that wrote the entry");
        }
        assert!(!process_runs(0, None));
    }
}
