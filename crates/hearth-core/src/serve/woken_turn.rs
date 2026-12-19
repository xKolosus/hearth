//! Running one woken turn through Hearth's runner, off the waker's thread, and writing how it ended to
//! `auto_turns`. The waker decides; this only carries a decision out.

use crate::db::HearthDb;
use crate::ledger::Ledger;
use crate::mailbox::TurnOutcome;
use crate::paths::HearthPaths;
use crate::run_control::RunControl;
use crate::runner::{execute_run_guarded, RunRequest, WhenOpen};
use chrono::Utc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// A turn the waker started: its `auto_turns` row, the request to run and the messages it delivers.
#[derive(Debug, Clone)]
pub struct WokenTurn {
    pub turn_id: i64,
    pub request: RunRequest,
    pub message_ids: Vec<i64>,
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
            // The session's own mail woke it: if it turned out open after all, that mail waits in its inbox.
            let result = execute_run_guarded(turn.request, &ledger, None, &RunControl::new(), WhenOpen::Refuse);
            let (outcome, tokens) = match &result {
                Ok(r) => (TurnOutcome::of_run(r.outcome), r.run.tokens.total()),
                Err(_) => (TurnOutcome::Failed, 0),
            };
            if let Ok(db) = HearthDb::open(&paths) {
                let _ = db.finish_auto_turn(turn.turn_id, outcome, tokens, Utc::now());
                // A turn that could not even start delivered nothing: its mail goes back in the inbox.
                if result.is_err() {
                    let _ = db.mark_messages_unread(&turn.message_ids);
                }
            }
        });
    }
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
    fn the_busy_flag_is_freed_when_its_guard_goes() {
        let busy = Arc::new(AtomicBool::new(true));
        drop(FreeOnDrop(Arc::clone(&busy)));
        assert!(!busy.load(Ordering::SeqCst));
    }
}
