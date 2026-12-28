//! Claude Code's live registry: each running Claude process keeps `~/.claude/sessions/<pid>.json` saying which
//! session it runs and whether it is in a turn (`busy`), in one that waits for the person (`waiting`), or waiting for a
//! prompt (`idle`). A process that crashed
//! leaves its file behind, so an entry counts only while its pid runs and, when the entry says when the process
//! started (`procStart`, a FILETIME), only while that same process does.

use crate::model::{LiveState, LiveStatus};
use crate::os::{pid_state, process_started_filetime};
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// A registry file larger than this is not one of Claude's (they are about 1 KB).
const MAX_ENTRY_BYTES: u64 = 64 * 1024;

/// One running Claude process and the session it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveSession {
    pub session_id: String,
    pub pid: u32,
    pub status: LiveStatus,
    /// [`LiveState::asks`].
    pub asks: bool,
    pub status_at: Option<DateTime<Utc>>,
    pub name: Option<String>,
    pub cwd: Option<PathBuf>,
}

impl LiveSession {
    pub fn state(&self) -> LiveState {
        LiveState { status: self.status, since: self.status_at, name: self.name.clone(), asks: self.asks }
    }
}

/// One registry file's session, with the process start it claims; `None` if it is not a session entry. Read
/// field by field from the JSON, so a field Claude changes the type of costs that field, not the whole entry: only
/// `pid` and `sessionId` are needed.
pub fn parse_entry(text: &str) -> Option<(LiveSession, Option<u64>)> {
    entry_of(&serde_json::from_str(text).ok()?)
}

fn entry_of(v: &Value) -> Option<(LiveSession, Option<u64>)> {
    let pid = pid_of(v)?;
    let session_id = v.get("sessionId")?.as_str()?.trim().to_string();
    if session_id.is_empty() || pid == 0 {
        return None;
    }
    let text = |key: &str| v.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    let status = match text("status") {
        Some("busy" | "waiting") => LiveStatus::Busy,
        _ => LiveStatus::Idle,
    };
    let session = LiveSession {
        session_id,
        pid,
        status,
        asks: text("status") == Some("waiting"),
        status_at: v.get("statusUpdatedAt").and_then(Value::as_i64).and_then(DateTime::<Utc>::from_timestamp_millis),
        name: text("name").map(str::to_string),
        cwd: text("cwd").map(PathBuf::from),
    };
    Some((session, number_of(v.get("procStart"))))
}

/// The `pid` field, as a number or a decimal string.
fn pid_of(v: &Value) -> Option<u32> {
    number_of(v.get("pid")).and_then(|n| u32::try_from(n).ok())
}

fn number_of(v: Option<&Value>) -> Option<u64> {
    match v? {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// Ends the Claude process that has `session` open in another app, so that this one can go on with it. Refused while a
/// turn runs there. Only a process the registry names, started when it says, is ended, with what it started; the
/// conversation itself is on disk. `Ok` when nothing holds it (any more).
pub fn end_elsewhere(dir: &Path, session: &str) -> Result<(), String> {
    end_elsewhere_with(session, || read_live(dir, Some(session)), crate::os::end_process_tree)
}

fn end_elsewhere_with(
    session: &str,
    read: impl Fn() -> Result<Vec<LiveSession>, String>,
    end: impl Fn(u32) -> Result<(), String>,
) -> Result<(), String> {
    let holders = || -> Result<Vec<LiveSession>, String> {
        Ok(read()?.into_iter().filter(|l| same_session(&l.session_id, session)).collect())
    };
    let open = holders()?;
    if open.iter().any(|l| l.asks) {
        return Err("It waits for your answer there. Answer it in that app, then continue here.".into());
    }
    if open.iter().any(|l| l.status == LiveStatus::Busy) {
        return Err("It is working there now. Wait for its turn to end, then continue here.".into());
    }
    for l in &open {
        end(l.pid)?;
    }
    if holders()?.is_empty() {
        Ok(())
    } else {
        Err("It is still open in the other app. Close it there, then send from here.".into())
    }
}

/// Whether two session ids name the same session (Claude writes lower-case UUIDs; nothing else is trusted to).
pub fn same_session(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

/// What a registry entry says of the process that wrote it, for asking whether that process still runs: its pid,
/// its start (`procStart`, a FILETIME) when the entry has one, and when the entry file was last written (a FILETIME).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EntryProcess {
    pub pid: u32,
    pub proc_start: Option<u64>,
    pub written: Option<u64>,
}

impl EntryProcess {
    /// Only a pid (a file that could not be read, named after its writer).
    pub fn pid(pid: u32) -> Self {
        EntryProcess { pid, proc_start: None, written: None }
    }
}

/// The sessions whose Claude process runs now, one per session id, sorted by it. Lenient, for views: an entry
/// that cannot be read, or whose process cannot be asked about, is left out. A guard uses [`read_live`].
pub fn scan_live(dir: &Path) -> Vec<LiveSession> {
    scan_live_with(dir, process_runs)
}

/// As [`scan_live`], with `runs` saying whether an entry's process still runs.
pub fn scan_live_with(dir: &Path, runs: impl Fn(&EntryProcess) -> bool) -> Vec<LiveSession> {
    walk(dir, |p| Some(runs(p)), None).unwrap_or_default()
}

/// The sessions whose Claude process runs now, or why that cannot be told: for guards, which must never take a
/// live session for a closed one. A registry folder that does not exist holds no one (a guard that has more to go
/// on checks that itself); one that cannot be listed is an error, and so is any file that does not yield an entry
/// while the pid it names (in the JSON or the file name) may still run, and an entry whose process cannot be asked
/// about. With `target`, entries of other sessions may be left out when their process cannot be asked about.
pub fn read_live(dir: &Path, target: Option<&str>) -> Result<Vec<LiveSession>, String> {
    read_live_with(dir, target, process_state)
}

/// As [`read_live`], with `runs` saying whether an entry's process runs (`None`: cannot tell).
pub fn read_live_with(
    dir: &Path,
    target: Option<&str>,
    runs: impl Fn(&EntryProcess) -> Option<bool>,
) -> Result<Vec<LiveSession>, String> {
    walk(dir, runs, Some(target))
}

/// Every process that may hold `session`, by pid: those `holds` says may still run (two or more: the session is
/// forked). Entries that cannot be read are left out.
pub fn live_pids_of(dir: &Path, session: &str, holds: impl Fn(&EntryProcess) -> bool) -> Vec<u32> {
    let mut pids: Vec<u32> = entries(dir)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(_, read)| read.ok().flatten())
        .filter_map(|(v, written)| entry_of(&v).map(|(s, started)| (s, started, written)))
        .filter(|(s, started, written)| {
            same_session(&s.session_id, session)
                && holds(&EntryProcess { pid: s.pid, proc_start: *started, written: *written })
        })
        .map(|(s, _, _)| s.pid)
        .collect();
    pids.sort_unstable();
    pids.dedup();
    pids
}

/// The session Claude Code's process `pid` is in now, as its own registry entry says.
pub fn session_of_process(dir: &Path, pid: u32) -> Option<String> {
    let (v, written) = read_json(&dir.join(format!("{pid}.json"))).ok()??;
    let (session, started) = entry_of(&v)?;
    let runs = session.pid == pid && process_runs(&EntryProcess { pid, proc_start: started, written });
    runs.then_some(session.session_id)
}

/// One registry file: its JSON and when it was last written (a FILETIME, when known).
type Read = Result<Option<(Value, Option<u64>)>, String>;

/// The registry's `.json` files, each read as JSON: `Ok(None)` when it went away (or is not a file), `Err` when it
/// could not be read or parsed. `Err` overall when the folder cannot be listed; a missing folder lists nothing.
fn entries(dir: &Path) -> Result<Vec<(PathBuf, Read)>, String> {
    let listing = match std::fs::read_dir(dir) {
        Ok(listing) => listing,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("list {}: {e}", dir.display())),
    };
    let mut out = Vec::new();
    for entry in listing {
        let path = entry.map_err(|e| format!("list {}: {e}", dir.display()))?.path();
        if path.extension().and_then(|e| e.to_str()) == Some("json") {
            let read = read_json(&path);
            out.push((path, read));
        }
    }
    Ok(out)
}

/// One walk for both readers. `strict` is `Some(target)` for a guard: what cannot be read becomes an error
/// instead of being skipped, except entries of a session other than `target` (when given).
fn walk(
    dir: &Path,
    runs: impl Fn(&EntryProcess) -> Option<bool>,
    strict: Option<Option<&str>>,
) -> Result<Vec<LiveSession>, String> {
    let listed = match entries(dir) {
        Ok(listed) => listed,
        Err(e) if strict.is_some() => return Err(e),
        Err(_) => return Ok(Vec::new()),
    };
    let mut out: Vec<LiveSession> = Vec::new();
    for (path, read) in listed {
        let parsed = match read {
            // Gone since the listing (its process ended).
            Ok(None) => continue,
            Ok(Some((v, written))) => match entry_of(&v) {
                Some((session, started)) => Ok((session, started, written)),
                // Whole JSON that yields no entry: the pid it names, if any, says whether it matters.
                None => Err((pid_of(&v), "no pid and sessionId in it".to_string())),
            },
            Err(why) => Err((None, why)),
        };
        let (session, started, written) = match parsed {
            Ok(found) => found,
            Err((named, why)) => {
                // The file's name is its writer's pid: an entry that cannot be read matters while that pid may run.
                // A file naming no pid at all, in it or as its name, is not one of the registry's.
                let named = named.or_else(|| path.file_stem().and_then(|s| s.to_str()).and_then(|s| s.parse().ok()));
                let gone = named.is_none_or(|pid| runs(&EntryProcess::pid(pid)) == Some(false));
                if strict.is_some() && !gone {
                    return Err(format!("unreadable live registry entry {}: {why}", path.display()));
                }
                continue;
            }
        };
        match runs(&EntryProcess { pid: session.pid, proc_start: started, written }) {
            Some(true) => merge(&mut out, session),
            Some(false) => {}
            None => match strict {
                // Another session's process: whatever it is, it does not hold this one.
                Some(Some(target)) if !same_session(&session.session_id, target) => {}
                Some(_) => {
                    return Err(format!("cannot tell whether pid {} (session {}) runs", session.pid, session.session_id))
                }
                None => {}
            },
        }
    }
    out.sort_by(|a, b| a.session_id.cmp(&b.session_id));
    Ok(out)
}

/// One registry file as JSON, with its write time: `Ok(None)` when it is gone or not a file, `Err` when it cannot be
/// read or parsed.
fn read_json(path: &Path) -> Read {
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    if !meta.is_file() {
        return Ok(None);
    }
    if meta.len() > MAX_ENTRY_BYTES {
        return Err(format!("{} bytes, more than an entry holds", meta.len()));
    }
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    // Half-written JSON is an error: the writer may be mid-save.
    let v = serde_json::from_str::<Value>(&text).map_err(|e| format!("not JSON: {e}"))?;
    Ok(Some((v, meta.modified().ok().and_then(filetime_of))))
}

/// A time as a Windows FILETIME: 100 ns ticks since 1601.
pub fn filetime_of(t: std::time::SystemTime) -> Option<u64> {
    /// 1601 to 1970 in 100 ns ticks.
    const EPOCH_GAP: u64 = 116_444_736_000_000_000;
    let since = t.duration_since(std::time::UNIX_EPOCH).ok()?;
    u64::try_from(since.as_nanos() / 100).ok()?.checked_add(EPOCH_GAP)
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

/// The real check, lenient: [`process_state`] with "cannot tell" read as gone. For views; guards use
/// [`process_state`].
pub(crate) fn process_runs(entry: &EntryProcess) -> bool {
    process_state(entry).unwrap_or(false)
}

/// Whether the process that wrote an entry still runs: `None` when that cannot be told. A pid that runs is that
/// process when the entry has no start, when the start cannot be read, or when it matches; one with another start
/// is a reused pid only when it started after the entry was last written (the writer kept writing while it ran).
/// Any other mismatch (an entry with no write time, or a process older than its entry with another start: what
/// Claude means by `procStart` changed) cannot be told, never taken for gone.
pub fn process_state(entry: &EntryProcess) -> Option<bool> {
    started_state(entry, pid_state(entry.pid)?, || process_started_filetime(entry.pid))
}

/// How much later than its entry's last write a process must have started before it counts as a reused pid: a
/// small clock step (a time sync between the write and the start) must read as cannot-tell, never as gone.
const START_SLACK: u64 = 2 * 10_000_000; // 2 s in 100 ns FILETIME ticks

/// [`process_state`]'s rule, given whether the pid runs and how to read its real start.
fn started_state(entry: &EntryProcess, pid_runs: bool, real_start: impl FnOnce() -> Option<u64>) -> Option<bool> {
    if !pid_runs {
        return Some(false);
    }
    let Some(claimed) = entry.proc_start else { return Some(true) };
    let Some(real) = real_start() else { return Some(true) };
    if real == claimed {
        return Some(true);
    }
    match entry.written {
        Some(written) if real > written.saturating_add(START_SLACK) => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A real registry entry (from Claude Code 2.1.345), its peer and socket fields kept, the names neutral.
    const REAL: &str = r#"{"pid":14916,"sessionId":"5747cee4-ef4c-4285-b84d-27dcefa0b650","cwd":"D:\\code\\demo","startedAt":1797663447202,"procStart":"134421370458845081","version":"2.1.345","peerProtocol":1,"peerFeatures":["notify_idle","artifact_yield"],"kind":"interactive","entrypoint":"claude-desktop","hostSessionId":"local_8c0b","pidDomain":"win32:desktop","asksForConvertedSkills":null,"messagingSocketPath":"\\\\.\\pipe\\LOCAL\\cc-msg-5","name":"Demo: open-world game","nameSince":1797663447202,"updatedAt":1797673428151,"status":"idle","statusUpdatedAt":1797673428151,"bridgeSessionId":"session_01"}"#;

    #[test]
    fn a_session_is_ended_elsewhere_only_while_idle_and_only_its_own_process() {
        use std::cell::RefCell;
        let live = |id: &str, pid: u32, status| LiveSession {
            session_id: id.into(),
            pid,
            status,
            asks: false,
            status_at: None,
            name: None,
            cwd: None,
        };
        let open = RefCell::new(vec![live("s-1", 10, LiveStatus::Busy), live("s-2", 20, LiveStatus::Idle)]);
        let read = || Ok(open.borrow().clone());
        let end = |pid: u32| {
            open.borrow_mut().retain(|l| l.pid != pid);
            Ok(())
        };
        assert!(end_elsewhere_with("s-1", read, end).unwrap_err().contains("working there now"));
        assert_eq!(open.borrow().len(), 2, "a running turn is never cut off");
        end_elsewhere_with("s-2", read, end).unwrap();
        assert_eq!(open.borrow().iter().map(|l| l.pid).collect::<Vec<_>>(), [10]);
        end_elsewhere_with("s-3", read, |_| panic!("nothing to end")).unwrap();
        open.borrow_mut()[0].status = LiveStatus::Idle;
        assert!(end_elsewhere_with("s-1", read, |_| Ok(())).unwrap_err().contains("still open"));
    }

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
        assert_eq!(s.state(), LiveState { status: LiveStatus::Idle, since: s.status_at, name: s.name.clone(), asks: false });
    }

    #[test]
    fn busy_is_read_and_anything_else_is_idle_and_strangers_are_refused() {
        let busy = r#"{"pid":7,"sessionId":"a","status":"busy","newKey":{"x":1}}"#;
        assert_eq!(parse_entry(busy).unwrap().0.status, LiveStatus::Busy);
        // One that waits for leave in the middle of a turn was told as idle, and could be ended.
        let asks = parse_entry(r#"{"pid":7,"sessionId":"a","status":"waiting","waitingFor":"permission prompt"}"#).unwrap().0;
        assert_eq!((asks.status, asks.asks), (LiveStatus::Busy, true));
        let end = |_| panic!("it is in a turn");
        assert!(end_elsewhere_with("a", || Ok(vec![asks.clone()]), end).unwrap_err().contains("waits for your answer"));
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
        let runs = |p: &EntryProcess| match p.pid {
            3 => false,
            4 => p.proc_start == Some(41),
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
        let entry = |proc_start: Option<u64>, written: Option<u64>| EntryProcess { pid: me, proc_start, written };
        assert!(process_runs(&EntryProcess::pid(me)));
        if let Some(start) = process_started_filetime(me) {
            assert!(process_runs(&entry(Some(start), None)));
            // Started over 2 s after its entry was last written: a reused pid, not the writer.
            assert_eq!(process_state(&entry(Some(start + 1), Some(start - START_SLACK - 10))), Some(false));
            // Within 2 s of the write: maybe a clock step, cannot be told.
            assert_eq!(process_state(&entry(Some(start + 1), Some(start - 10))), None);
            // Started before the entry was written, yet the entry names another start: cannot be told.
            assert_eq!(process_state(&entry(Some(start + 1), Some(start + 10))), None);
            assert_eq!(process_state(&entry(Some(start + 1), None)), None, "no write time");
        }
        assert!(!process_runs(&EntryProcess::pid(0)));
        assert_eq!(process_state(&EntryProcess::pid(me)), Some(true));
        assert_eq!(process_state(&EntryProcess::pid(0)), Some(false));
    }

    #[test]
    fn the_strict_reader_fails_on_what_it_cannot_read_while_its_writer_may_run() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, text: &str| std::fs::write(dir.path().join(name), text).unwrap();
        write("10.json", r#"{"pid":10,"sessionId":"desk","status":"idle","procStart":"5"}"#);
        write("11.json", r#"{"pid":11,"sessionId":"gone","status":"idle"}"#);
        write("12.json", r#"{"pid":12,"sess"#); // half-written
        write("notes.json", "not a registry entry");
        write("13.json", r#"{"peerToken":"x"}"#); // whole JSON, no session
        let only = |alive: &'static [u32]| move |p: &EntryProcess| Some(alive.contains(&p.pid));
        let live = read_live_with(dir.path(), None, only(&[10])).unwrap();
        assert_eq!(live.iter().map(|s| s.session_id.as_str()).collect::<Vec<_>>(), vec!["desk"]);
        assert!(read_live_with(&dir.path().join("missing"), None, only(&[10])).unwrap().is_empty(), "no registry, no one");

        // A file that yields no entry while the pid in its name runs: nobody can say whom that process holds.
        let err = read_live_with(dir.path(), None, only(&[10, 13])).unwrap_err();
        assert!(err.contains("13.json"), "{err}");
        let err = read_live_with(dir.path(), Some("desk"), only(&[10, 12])).unwrap_err();
        assert!(err.contains("12.json"), "{err}");
        // A process that cannot be asked about is not taken for gone when it may hold the target...
        let blind = |p: &EntryProcess| if p.pid == 10 { None } else { Some(false) };
        assert!(read_live_with(dir.path(), None, blind).unwrap_err().contains("pid 10"));
        assert!(read_live_with(dir.path(), Some(" DESK "), blind).unwrap_err().contains("pid 10"), "ids compare loosely");
        // ...but an entry naming another session does not block this one.
        assert!(read_live_with(dir.path(), Some("other"), blind).unwrap().is_empty());
        // The lenient reader skips all of these.
        assert_eq!(scan_live_with(dir.path(), |p| p.pid == 12 || p.pid == 13).len(), 0);
        // A registry path that is a file cannot be listed.
        assert!(read_live_with(&dir.path().join("10.json"), None, only(&[10])).is_err());
    }

    #[test]
    fn an_entry_whose_other_fields_changed_type_still_names_its_session() {
        // A later Claude Code writing `status` as an object and `procStart` as a number keeps pid and sessionId.
        let changed = r#"{"pid":"4242","sessionId":"desk","status":{"kind":"busy"},"procStart":77,"statusUpdatedAt":"soon","cwd":7}"#;
        let (s, started) = parse_entry(changed).unwrap();
        assert_eq!((s.session_id.as_str(), s.pid, s.status, s.status_at, s.cwd, started), ("desk", 4242, LiveStatus::Idle, None, None, Some(77)));
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("4242.json"), changed).unwrap();
        let live = read_live_with(dir.path(), Some("desk"), |p| Some(p.pid == 4242 && p.proc_start == Some(77))).unwrap();
        assert_eq!(live.len(), 1);
    }

    #[test]
    fn every_live_pid_of_a_session_is_listed() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, text: &str| std::fs::write(dir.path().join(name), text).unwrap();
        write("1.json", r#"{"pid":1,"sessionId":"s"}"#);
        write("2.json", r#"{"pid":2,"sessionId":"S"}"#);
        write("3.json", r#"{"pid":3,"sessionId":"s"}"#);
        write("4.json", r#"{"pid":4,"sessionId":"t"}"#);
        assert_eq!(live_pids_of(dir.path(), "s", |p| p.pid != 3), vec![1, 2]);
        assert!(live_pids_of(&dir.path().join("missing"), "s", |_| true).is_empty());
        // Every entry carries its file's write time, for telling a reused pid.
        assert!(live_pids_of(dir.path(), "s", |p| p.written.is_some()).len() == 3);
    }
}

#[cfg(test)]
mod start_tests {
    use super::*;

    #[test]
    fn a_start_that_does_not_match_is_gone_only_when_the_process_is_newer_than_its_entry() {
        let e = |proc_start: Option<u64>, written: Option<u64>| EntryProcess { pid: 7, proc_start, written };
        assert_eq!(started_state(&e(Some(100), Some(500)), false, || Some(100)), Some(false), "not running");
        assert_eq!(started_state(&e(Some(100), Some(500)), true, || Some(100)), Some(true), "same start");
        assert_eq!(started_state(&e(None, Some(500)), true, || Some(900)), Some(true), "no claimed start");
        assert_eq!(started_state(&e(Some(100), Some(500)), true, || None), Some(true), "start unreadable");
        let after = 500 + START_SLACK;
        assert_eq!(started_state(&e(Some(100), Some(500)), true, || Some(after + 1)), Some(false), "reused after the write");
        assert_eq!(started_state(&e(Some(100), Some(500)), true, || Some(300)), None, "older than its entry");
        assert_eq!(started_state(&e(Some(100), None), true, || Some(after + 1)), None, "no write time");
        // A start up to 2 s after the write may be a clock step: cannot tell.
        assert_eq!(started_state(&e(Some(100), Some(500)), true, || Some(900)), None, "within the slack");
        assert_eq!(started_state(&e(Some(100), Some(500)), true, || Some(after)), None, "at the slack's edge");
        assert_eq!(started_state(&e(Some(100), Some(u64::MAX)), true, || Some(u64::MAX - 1)), None, "no overflow");
    }

    #[test]
    fn a_file_time_is_counted_from_1601() {
        assert_eq!(filetime_of(std::time::UNIX_EPOCH), Some(116_444_736_000_000_000));
    }
}
