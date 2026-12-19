//! One process per session. Resuming a session that another process holds open (`claude --resume`, `agy -r`,
//! `opencode -s`, an API thread) starts a second copy of it, and both then write the same transcript and worktree.
//! So before Hearth resumes a session it claims it here, and gives up when someone already holds it:
//!
//! - every provider: a Hearth-held lock, an OS lock on `~/.hearth/session-locks/<id>.lock` that each Hearth run
//!   holds while it runs (the OS frees it with the process, so nothing goes stale); `<id>.pid` beside it names
//!   the holder for the message only;
//! - Claude: its live registry (`claude::live`) naming a running process for the session;
//! - agy: the conversation's SQLite database open (`conversations/<id>.db-wal` exists) while an agy process that
//!   may hold it runs. A run that was stopped leaves its write-ahead log behind, so the log alone proves nothing.
//!
//! Anything that cannot be checked counts as held. A refused send can still reach the session:
//! [`deliver_to_inbox`] queues it in Hearth's mailbox, which Claude and agy hand to the open session at its
//! turn's end.

use crate::claude::live::{process_runs, scan_live_with, LiveSession};
use crate::db::HearthDb;
use crate::mailbox::{NewMessage, SessionProbe, SystemSessionProbe, MAX_BODY_CHARS};
use crate::model::Provider;
use crate::os::process_started_filetime;
use crate::paths::HearthPaths;
use chrono::Utc;
use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};

const LOCK_DIR: &str = "session-locks";
/// A taken lock is tried this many more times, this far apart, before the session counts as held.
const CONTENDED_TRIES: u32 = 3;
const CONTENDED_WAIT: std::time::Duration = std::time::Duration::from_millis(25);
/// Session ids are UUIDs; anything much shorter would match command lines by accident.
const MIN_ID_LEN: usize = 8;

/// Who holds a session open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Holder {
    /// A Claude Code process, as its live registry says.
    Claude { pid: u32 },
    /// An agy process has the conversation open; agy does not say which.
    Agy,
    /// A Hearth run (desktop, serve or CLI) holds the session's lock; its pid when its stamp could be read.
    Hearth { pid: Option<u32> },
    /// The lock could not be taken or checked, so the session counts as held.
    Unchecked(String),
}

/// A session someone else holds open, or one that could not be checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Busy {
    /// What to call the session: its own name if its agent gave one, else its short id.
    pub name: String,
    pub holder: Holder,
}

impl Busy {
    /// "<name> is open in another process (pid N)", then what became of the message.
    pub fn message(&self, queued: bool) -> String {
        let fate = if queued { "message queued in its inbox" } else { "not sent" };
        self.said(fate)
    }

    /// The same, for a session that was to be opened in a terminal.
    pub fn not_opened(&self) -> String {
        self.said("not opened")
    }

    fn said(&self, fate: &str) -> String {
        let name = &self.name;
        let who = match &self.holder {
            Holder::Claude { pid } | Holder::Hearth { pid: Some(pid) } => format!("pid {pid}"),
            Holder::Hearth { pid: None } => "another Hearth run".to_string(),
            Holder::Agy => "agy".to_string(),
            Holder::Unchecked(why) => return format!("{name} could not be checked for another process ({why}); {fate}"),
        };
        format!("{name} is open in another process ({who}); {fate}")
    }
}

/// Why a lock was not taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// Another handle holds it; the holder's pid when its stamp could be read.
    Held(Option<u32>),
    /// It could not be taken at all.
    Failed(String),
}

/// Held while a Hearth run has a session; dropping it frees the session.
#[derive(Debug)]
pub struct SessionLock {
    file: File,
    stamp_path: PathBuf,
}

impl Drop for SessionLock {
    fn drop(&mut self) {
        // The stamp is written only under the lock, so while we still hold it the stamp is ours.
        let _ = std::fs::remove_file(&self.stamp_path);
        let _ = self.file.unlock();
    }
}

/// The lock file for `session_id` under `state_dir` (`~/.hearth`).
pub fn lock_path(state_dir: &Path, session_id: &str) -> PathBuf {
    state_dir.join(LOCK_DIR).join(format!("{session_id}.lock"))
}

fn stamp_path(state_dir: &Path, session_id: &str) -> PathBuf {
    state_dir.join(LOCK_DIR).join(format!("{session_id}.pid"))
}

/// Takes `session_id`'s lock for process `me` (pid, start). The OS lock decides who holds it; the stamp beside it
/// only names the holder for a refusal's message. A lock found taken is tried again briefly, since a probe
/// ([`held_by_hearth`]) holds it for a moment.
pub fn try_lock(state_dir: &Path, session_id: &str, me: (u32, Option<u64>)) -> Result<SessionLock, Refused> {
    let stamp_path = stamp_path(state_dir, session_id);
    let mut tries = 0;
    let file = loop {
        match lock_file(state_dir, session_id) {
            Ok(file) => break file,
            Err(Refused::Held(_)) if tries < CONTENDED_TRIES => {
                tries += 1;
                std::thread::sleep(CONTENDED_WAIT);
            }
            Err(Refused::Held(_)) => return Err(Refused::Held(read_stamp(&stamp_path))),
            Err(failed) => return Err(failed),
        }
    };
    let stamp = match me.1 {
        Some(t) => format!("{} {t}", me.0),
        None => me.0.to_string(),
    };
    // Only the message reads it: a stamp that cannot be written leaves the holder unnamed, not the lock open.
    let _ = std::fs::write(&stamp_path, stamp);
    Ok(SessionLock { file, stamp_path })
}

/// The lock file, locked by this handle.
fn lock_file(state_dir: &Path, session_id: &str) -> Result<File, Refused> {
    let path = lock_path(state_dir, session_id);
    let failed = |what: &str, e: &dyn std::fmt::Display| Refused::Failed(format!("{what} {}: {e}", path.display()));
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| failed("create the folder of", &e))?;
    }
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&path)
        .map_err(|e| failed("open", &e))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(Refused::Held(None)),
        Err(TryLockError::Error(e)) => Err(failed("lock", &e)),
    }
}

fn read_stamp(path: &Path) -> Option<u32> {
    std::fs::read_to_string(path).ok()?.split_whitespace().next()?.parse().ok()
}

/// Whether a Hearth run holds `session_id` now. The lock is taken and let go at once when free, writing nothing,
/// so a claimant meeting the probe only waits a moment.
pub fn held_by_hearth(state_dir: &Path, session_id: &str) -> bool {
    match lock_file(state_dir, session_id) {
        Ok(file) => {
            let _ = file.unlock();
            false
        }
        Err(_) => true,
    }
}

/// The Claude process holding `session_id`, among the live registry's running entries.
pub fn claude_holder<'a>(live: &'a [LiveSession], session_id: &str) -> Option<&'a LiveSession> {
    live.iter().find(|s| s.session_id == session_id)
}

/// Whether some running agy process may hold `session_id`: one naming it on its command line, or one naming no
/// session at all (an interactive `agy` keeps its conversation's id to itself).
pub fn agy_process_may_hold(session_id: &str, command_lines: &[String]) -> bool {
    let id = session_id.trim();
    command_lines.iter().any(|line| {
        let line = line.trim();
        let (program, rest) = match line.strip_prefix('"') {
            Some(quoted) => quoted.split_once('"').unwrap_or((quoted, "")),
            None => line.split_once(char::is_whitespace).unwrap_or((line, "")),
        };
        let name = Path::new(program).file_name().map(|n| n.to_string_lossy().to_ascii_lowercase());
        if !matches!(name.as_deref(), Some("agy" | "agy.exe")) {
            return false;
        }
        if id.len() >= MIN_ID_LEN && rest.contains(id) {
            return true;
        }
        !rest.split_whitespace().any(|t| t == "-r" || t == "--resume" || t.starts_with("--resume="))
    })
}

/// Whether agy has `session_id`'s conversation open: its write-ahead log exists and an agy process that may hold
/// it runs. `command_lines` is asked only when the log exists.
pub fn agy_open(conversations_dir: &Path, session_id: &str, command_lines: impl FnOnce() -> Vec<String>) -> bool {
    conversations_dir.join(format!("{session_id}.db-wal")).is_file()
        && agy_process_may_hold(session_id, &command_lines())
}

/// agy's conversations folder, beside its brain folder.
pub fn agy_conversations_dir(paths: &HearthPaths) -> PathBuf {
    paths.agy_brain_dir.with_file_name("conversations")
}

/// What the machine says about processes: whether one runs (pid, start), and every command line.
pub struct Machine<'a> {
    pub runs: &'a dyn Fn(u32, Option<u64>) -> bool,
    pub command_lines: &'a dyn Fn() -> Vec<String>,
}

/// The provider's own sign that another process has `session_id` open.
fn held_outside(paths: &HearthPaths, provider: Provider, session_id: &str, machine: &Machine<'_>) -> Option<Busy> {
    match provider {
        Provider::Anthropic => {
            let live = scan_live_with(&paths.claude_sessions_dir(), machine.runs);
            claude_holder(&live, session_id).map(|s| Busy {
                name: s.name.clone().unwrap_or_else(|| short(session_id)),
                holder: Holder::Claude { pid: s.pid },
            })
        }
        Provider::Google => agy_open(&agy_conversations_dir(paths), session_id, machine.command_lines)
            .then(|| Busy { name: short(session_id), holder: Holder::Agy }),
        // Hearth runs these itself: its own lock is the whole story.
        Provider::OpenCode | Provider::OpenRouter | Provider::Mistral | Provider::Groq | Provider::GoogleApi => None,
    }
}

/// Claims `session_id` for a Hearth run that resumes it: its lock, held until dropped, or who holds it already.
pub fn claim(paths: &HearthPaths, provider: Provider, session_id: &str) -> Result<SessionLock, Busy> {
    let lines = || SystemSessionProbe.command_lines();
    claim_with(paths, provider, session_id, &Machine { runs: &process_runs, command_lines: &lines })
}

/// [`claim`] against `machine`.
pub fn claim_with(
    paths: &HearthPaths,
    provider: Provider,
    session_id: &str,
    machine: &Machine<'_>,
) -> Result<SessionLock, Busy> {
    let me = std::process::id();
    let lock = try_lock(&paths.hearth_state_dir, session_id, (me, process_started_filetime(me))).map_err(|r| {
        let holder = match r {
            Refused::Held(pid) => Holder::Hearth { pid },
            Refused::Failed(why) => Holder::Unchecked(why),
        };
        Busy { name: short(session_id), holder }
    })?;
    match held_outside(paths, provider, session_id, machine) {
        Some(busy) => Err(busy),
        None => Ok(lock),
    }
}

/// Whether another process holds `session_id` open, before opening it in a terminal (no lock is kept: the
/// terminal outlives the call).
pub fn check_open(paths: &HearthPaths, provider: Provider, session_id: &str) -> Result<(), Busy> {
    claim(paths, provider, session_id).map(drop)
}

/// Queues `prompt` in the mailbox for the open session, for the agents whose hooks hand mail over (Claude, agy).
/// True when it was queued.
pub fn deliver_to_inbox(paths: &HearthPaths, provider: Provider, session_id: &str, repo: &str, prompt: &str) -> bool {
    if !matches!(provider, Provider::Anthropic | Provider::Google) || prompt.chars().count() > MAX_BODY_CHARS {
        return false;
    }
    let msg = NewMessage {
        from_provider: None,
        from_session_id: None,
        to_provider: Some(provider),
        to_session_id: session_id.to_string(),
        repo: (!repo.is_empty()).then(|| repo.to_string()),
        body: prompt.to_string(),
        needs_action: Default::default(),
    };
    HearthDb::open(paths).is_ok_and(|db| db.send_agent_message(msg, Utc::now()).is_ok())
}

fn short(session_id: &str) -> String {
    session_id.chars().take(8).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};

    const ID: &str = "5747cee4-ef4c-4285-b84d-27dcefa0b650";

    fn paths(root: &Path) -> HearthPaths {
        HearthPaths {
            agy_brain_dir: root.join("agy").join("brain"),
            claude_projects_dir: root.join("claude").join("projects"),
            hearth_state_dir: root.join("hearth"),
            code_roots: Vec::new(),
        }
    }

    fn registry(p: &HearthPaths, pid: u32, session: &str) {
        let dir = p.claude_sessions_dir();
        std::fs::create_dir_all(&dir).unwrap();
        let entry = format!(r#"{{"pid":{pid},"sessionId":"{session}","status":"idle","name":"Demo"}}"#);
        std::fs::write(dir.join(format!("{pid}.json")), entry).unwrap();
    }

    fn claim_on(
        p: &HearthPaths,
        provider: Provider,
        runs: impl Fn(u32, Option<u64>) -> bool,
        lines: &[&str],
    ) -> Result<SessionLock, Busy> {
        let lines: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
        let command_lines = move || lines.clone();
        claim_with(p, provider, ID, &Machine { runs: &runs, command_lines: &command_lines })
    }

    #[test]
    fn a_live_claude_registry_entry_blocks_a_resume() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(tmp.path());
        registry(&p, 4242, ID);
        let busy = claim_on(&p, Provider::Anthropic, |_, _| true, &[]).unwrap_err();
        assert_eq!(busy, Busy { name: "Demo".into(), holder: Holder::Claude { pid: 4242 } });
        assert_eq!(busy.message(true), "Demo is open in another process (pid 4242); message queued in its inbox");
        assert_eq!(busy.message(false), "Demo is open in another process (pid 4242); not sent");
        assert_eq!(busy.not_opened(), "Demo is open in another process (pid 4242); not opened");
        assert!(!held_by_hearth(&p.hearth_state_dir, ID), "a refused claim keeps no lock");
    }

    #[test]
    fn a_dead_claude_process_allows_the_resume_and_the_lock_goes_with_the_run() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(tmp.path());
        registry(&p, 4242, ID);
        registry(&p, 4343, "another-session-0000");
        let lock = claim_on(&p, Provider::Anthropic, |pid, _| pid != 4242, &[]).expect("a dead pid holds nothing");
        assert!(held_by_hearth(&p.hearth_state_dir, ID));
        drop(lock);
        assert!(!held_by_hearth(&p.hearth_state_dir, ID), "the lock is freed when the run ends");
        assert!(!stamp_path(&p.hearth_state_dir, ID).exists(), "and its stamp goes with it");
    }

    #[test]
    fn a_held_lock_blocks_every_provider_and_names_its_holder() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(tmp.path());
        let _held = try_lock(&p.hearth_state_dir, ID, (777, Some(5))).unwrap();
        for provider in Provider::ALL {
            let busy = claim_on(&p, *provider, |_, _| true, &[]).unwrap_err();
            assert_eq!(busy.holder, Holder::Hearth { pid: Some(777) }, "{provider:?}");
            assert_eq!(busy.message(false), "5747cee4 is open in another process (pid 777); not sent");
        }
    }

    #[test]
    fn a_lock_file_left_by_a_dead_process_is_free_and_a_missing_stamp_still_refuses() {
        let tmp = tempfile::tempdir().unwrap();
        let state = tmp.path().join("hearth");
        // A crash leaves the files, but the OS lock went with the process.
        std::fs::create_dir_all(state.join(LOCK_DIR)).unwrap();
        std::fs::write(lock_path(&state, ID), "").unwrap();
        std::fs::write(stamp_path(&state, ID), "777 5").unwrap();
        let held = try_lock(&state, ID, (888, None)).expect("no process holds it");
        assert_eq!(std::fs::read_to_string(stamp_path(&state, ID)).unwrap(), "888");
        // The stamp is only a name: without it the lock still refuses.
        std::fs::remove_file(stamp_path(&state, ID)).unwrap();
        assert_eq!(try_lock(&state, ID, (999, None)).unwrap_err(), Refused::Held(None));
        let busy = Busy { name: "x".into(), holder: Holder::Hearth { pid: None } };
        assert_eq!(busy.message(false), "x is open in another process (another Hearth run); not sent");
        drop(held);
        assert!(try_lock(&state, ID, (999, None)).is_ok());
    }

    #[test]
    fn two_claimants_racing_get_one_lock_between_them() {
        let tmp = tempfile::tempdir().unwrap();
        let state = Arc::new(tmp.path().join("hearth"));
        let n = 8;
        let start = Arc::new(Barrier::new(n));
        let threads: Vec<_> = (0..n as u32)
            .map(|i| {
                let (state, start) = (Arc::clone(&state), Arc::clone(&start));
                std::thread::spawn(move || {
                    start.wait();
                    try_lock(&state, ID, (1000 + i, None)).ok()
                })
            })
            .collect();
        // Every lock taken stays alive until all are counted.
        let won: Vec<SessionLock> = threads.into_iter().filter_map(|t| t.join().unwrap()).collect();
        assert_eq!(won.len(), 1, "exactly one claimant holds the session");
        drop(won);
        assert!(!held_by_hearth(&state, ID));
    }

    #[test]
    fn a_lock_that_cannot_be_taken_counts_as_held() {
        let tmp = tempfile::tempdir().unwrap();
        // The state dir is a file: no lock folder can be made under it.
        let state = tmp.path().join("hearth");
        std::fs::write(&state, b"").unwrap();
        assert!(matches!(try_lock(&state, ID, (1, None)), Err(Refused::Failed(_))));
        let mut p = paths(tmp.path());
        p.hearth_state_dir = state;
        let busy = claim_on(&p, Provider::Groq, |_, _| true, &[]).unwrap_err();
        assert!(matches!(busy.holder, Holder::Unchecked(_)));
        assert!(busy.message(false).starts_with("5747cee4 could not be checked for another process ("));
    }

    #[test]
    fn an_agy_conversation_is_open_only_while_an_agy_process_may_hold_it() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(tmp.path());
        let conv = agy_conversations_dir(&p);
        assert_eq!(conv, tmp.path().join("agy").join("conversations"));
        std::fs::create_dir_all(&conv).unwrap();
        std::fs::write(conv.join(format!("{ID}.db")), b"").unwrap();
        let bare_agy = r"C:\Users\c\.local\bin\agy.exe";
        assert!(claim_on(&p, Provider::Google, |_, _| true, &[bare_agy]).is_ok(), "closed: no write-ahead log");
        std::fs::write(conv.join(format!("{ID}.db-wal")), b"").unwrap();
        // A stopped run's leftover log, with no agy running: free.
        assert!(claim_on(&p, Provider::Google, |_, _| true, &[]).is_ok());
        // An interactive agy names no conversation, so it may hold this one.
        let busy = claim_on(&p, Provider::Google, |_, _| true, &[bare_agy]).unwrap_err();
        assert_eq!(busy.message(true), "5747cee4 is open in another process (agy); message queued in its inbox");
    }

    #[test]
    fn agy_command_lines_are_read_for_the_session_they_may_hold() {
        let lines = |ls: &[&str]| ls.iter().map(|l| l.to_string()).collect::<Vec<_>>();
        assert!(agy_process_may_hold(ID, &lines(&[&format!(r#""C:\Program Files\agy\agy.exe" -p hi -r {ID}"#)])));
        assert!(agy_process_may_hold(ID, &lines(&["agy"])), "interactive, conversation unknown");
        assert!(!agy_process_may_hold(ID, &lines(&[r#""C:\Program Files\agy\agy.exe" -p hi -r 11111111-2222"#])));
        assert!(!agy_process_may_hold(ID, &lines(&[&format!(r"C:\bin\claude.exe --resume {ID}")])), "not agy");
        assert!(!agy_process_may_hold(ID, &lines(&["notagy.exe", "agyx.exe"])));
        assert!(!agy_process_may_hold(ID, &[]));
    }

    #[test]
    fn a_refused_send_is_queued_for_claude_and_agy_only() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(tmp.path());
        assert!(deliver_to_inbox(&p, Provider::Anthropic, ID, "hearth", "please look at the diff"));
        assert!(!deliver_to_inbox(&p, Provider::Groq, ID, "hearth", "hello"), "API threads read no mailbox");
        assert!(!deliver_to_inbox(&p, Provider::Anthropic, ID, "hearth", &"x".repeat(MAX_BODY_CHARS + 1)));
        let db = HearthDb::open(&p).unwrap();
        let inbox = db.read_inbox(ID, false, false, Utc::now()).unwrap();
        assert_eq!(inbox.len(), 1);
        assert_eq!(inbox[0].body, "please look at the diff");
        assert_eq!(inbox[0].repo.as_deref(), Some("hearth"));
    }
}
