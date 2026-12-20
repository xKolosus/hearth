//! Running one woken turn through Hearth's runner, off the waker's thread, and writing how it ended to
//! `auto_turns`. The waker decides; this only carries a decision out.

use crate::claude::live::{live_pids_of, process_runs};
use crate::db::HearthDb;
use crate::ledger::Ledger;
use crate::mailbox::{HoldReason, TurnOutcome, HELD_WAKE_FAILED};
use crate::model::Provider;
use crate::paths::HearthPaths;
use crate::run_control::RunControl;
use crate::runner::{execute_run_guarded, RunRequest, WhenOpen};
use crate::session_guard::Busy;
use chrono::Utc;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How often, and how many times, a started woken Claude turn's session is looked up in the live registry for a
/// second process holding it (a person who opened it in the moment between the claim and the start).
const FORK_LOOK_EVERY: Duration = Duration::from_secs(2);
const FORK_LOOKS: u32 = 30;

/// A turn the waker started: its `auto_turns` row, the request to run, the messages it delivers and the session's
/// transcript (for the claim's mail check).
#[derive(Debug, Clone)]
pub struct WokenTurn {
    pub turn_id: i64,
    pub request: RunRequest,
    pub message_ids: Vec<i64>,
    pub transcript: Option<std::path::PathBuf>,
}

/// Starts a woken turn; `busy` must read false again once it has ended, so the next one may start.
pub trait TurnStarter: Send {
    fn start(&self, turn: WokenTurn, busy: Arc<AtomicBool>);
}

/// The real starter: the runner on a thread of its own.
pub struct RunnerStarter {
    pub paths: HearthPaths,
}

impl TurnStarter for RunnerStarter {
    fn start(&self, turn: WokenTurn, busy: Arc<AtomicBool>) {
        let paths = self.paths.clone();
        std::thread::spawn(move || {
            // Freed however the thread ends, a panic included: a stuck flag would stop every later wake.
            let _free = FreeOnDrop(busy);
            let ledger = Ledger::new(paths.clone());
            // The session's own mail woke it: if it turned out open after all (the claim reads every sign the waker
            // read, again), that mail waits in its inbox.
            let when_open = WhenOpen::Mail { transcript: turn.transcript };
            let control = RunControl::new();
            // A Claude session resumed twice is forked: if another process takes it up after the claim, ours stops.
            let watch = match (turn.request.provider, turn.request.session_id.clone()) {
                (Provider::Anthropic, Some(sid)) => Some(ForkWatch::start(paths.claude_sessions_dir(), sid, control.clone())),
                _ => None,
            };
            let result = execute_run_guarded(turn.request, &ledger, None, &control, when_open);
            let forked = watch.and_then(ForkWatch::finish);
            let (outcome, tokens) = match &result {
                Ok(r) => (TurnOutcome::of_run(r.outcome), r.run.tokens.total()),
                Err(_) => (TurnOutcome::Failed, 0),
            };
            if let Ok(db) = HearthDb::open(&paths) {
                let _ = db.finish_auto_turn(turn.turn_id, outcome, tokens, Utc::now());
                // A turn refused, failed to start or stopped as a fork delivered nothing: its mail goes back.
                let ran = result.as_ref().map(drop).map_err(String::as_str);
                if let Some((reason, why)) = put_back(ran, forked.as_deref()) {
                    let _ = db.return_messages(&turn.message_ids, &reason, Some(&why), Utc::now());
                }
            }
        });
    }
}

/// Why a woken turn's mail goes back, and the words for its record; `None` when the turn ran. A claim refused for
/// the session being open (or its state unknown) says so; anything else that kept the turn from running is a
/// failed wake.
fn put_back(result: Result<(), &str>, forked: Option<&[u32]>) -> Option<(String, String)> {
    if let Some(pids) = forked {
        let pids = pids.iter().map(u32::to_string).collect::<Vec<_>>().join(", ");
        return Some((HoldReason::SessionOpen.db_text().into(), format!("pids {pids} held it at once; ours was stopped")));
    }
    let refusal = result.err()?;
    let reason = Busy::held_for(refusal).map_or(HELD_WAKE_FAILED, HoldReason::db_text);
    Some((reason.to_string(), refusal.to_string()))
}

/// A thread looking for a second process holding a woken turn's session; it stops the run when it finds one.
struct ForkWatch {
    done: Arc<AtomicBool>,
    found: Arc<Mutex<Option<Vec<u32>>>>,
    thread: std::thread::JoinHandle<()>,
}

impl ForkWatch {
    fn start(registry: std::path::PathBuf, session_id: String, control: RunControl) -> Self {
        let done = Arc::new(AtomicBool::new(false));
        let found = Arc::new(Mutex::new(None));
        let (d, f) = (Arc::clone(&done), Arc::clone(&found));
        let thread = std::thread::spawn(move || {
            let pids = watch_for_fork(&registry, &session_id, process_runs, &d, FORK_LOOK_EVERY, FORK_LOOKS);
            if let Some(pids) = pids {
                if let Ok(mut slot) = f.lock() {
                    *slot = Some(pids);
                }
                control.stop();
            }
        });
        ForkWatch { done, found, thread }
    }

    /// Ends the watch once the run has ended; the pids found holding the session, if it was forked.
    fn finish(self) -> Option<Vec<u32>> {
        self.done.store(true, Ordering::SeqCst);
        let _ = self.thread.join();
        self.found.lock().ok().and_then(|mut f| f.take())
    }
}

/// Looks `looks` times, `every` apart, until `done`, for two or more running processes holding `session_id` in
/// Claude's live registry: ours is one at most, so another has it open. The pids when found.
fn watch_for_fork(
    registry: &Path,
    session_id: &str,
    runs: impl Fn(u32, Option<u64>) -> bool,
    done: &AtomicBool,
    every: Duration,
    looks: u32,
) -> Option<Vec<u32>> {
    for _ in 0..looks {
        // Sleep in short steps so a finished run is not kept waiting for the watch.
        let until = std::time::Instant::now() + every;
        while std::time::Instant::now() < until {
            if done.load(Ordering::SeqCst) {
                return None;
            }
            std::thread::sleep(Duration::from_millis(50).min(every));
        }
        let pids = live_pids_of(registry, session_id, &runs);
        if pids.len() >= 2 {
            return Some(pids);
        }
    }
    None
}

struct FreeOnDrop(Arc<AtomicBool>);

impl Drop for FreeOnDrop {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_held_by_two_processes_is_found_and_one_holder_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let entry = |pid: u32, sid: &str| {
            std::fs::write(dir.path().join(format!("{pid}.json")), format!(r#"{{"pid":{pid},"sessionId":"{sid}"}}"#))
                .unwrap()
        };
        entry(100, "desk");
        entry(200, "other");
        let done = AtomicBool::new(false);
        let quick = Duration::from_millis(1);
        assert_eq!(watch_for_fork(dir.path(), "desk", |_, _| true, &done, quick, 3), None, "ours alone");
        entry(300, "DESK");
        assert_eq!(watch_for_fork(dir.path(), "desk", |_, _| true, &done, quick, 3), Some(vec![100, 300]));
        assert_eq!(watch_for_fork(dir.path(), "desk", |pid, _| pid != 300, &done, quick, 3), None, "a dead entry");
        done.store(true, Ordering::SeqCst);
        assert_eq!(watch_for_fork(dir.path(), "desk", |_, _| true, &done, quick, 3), None, "the run ended first");
    }

    #[test]
    fn a_refused_wake_puts_its_mail_back_for_the_real_reason() {
        let open = Err("Desk is open in another process (its transcript was written in the last 2 minutes); not sent");
        let (reason, why) = put_back(open, None).unwrap();
        assert_eq!(reason, "session_open");
        assert!(why.contains("transcript"), "{why}");
        let unknown = Err("Desk could not be checked for another process (no CIM); not sent");
        assert_eq!(put_back(unknown, None).unwrap().0, "open_unknown");
        assert_eq!(put_back(Err("claude not found"), None).unwrap().0, HELD_WAKE_FAILED);
        assert_eq!(put_back(Ok(()), None), None, "it ran");
        let (reason, why) = put_back(Ok(()), Some(&[100, 300])).unwrap();
        assert_eq!((reason.as_str(), why.as_str()), ("session_open", "pids 100, 300 held it at once; ours was stopped"));
    }

    #[test]
    fn the_busy_flag_is_freed_when_its_guard_goes() {
        let busy = Arc::new(AtomicBool::new(true));
        drop(FreeOnDrop(Arc::clone(&busy)));
        assert!(!busy.load(Ordering::SeqCst));
    }
}
