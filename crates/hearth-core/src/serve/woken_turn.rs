//! Running one woken turn through Hearth's runner, off the waker's thread, and writing how it ended to
//! `auto_turns`. The waker decides; this only carries a decision out.

use crate::claude::live::{live_pids_of, process_state, EntryProcess};
use crate::db::HearthDb;
use crate::ledger::Ledger;
use crate::mailbox::{HoldReason, TurnOutcome, HELD_WAKE_FAILED, NOTED_FORKED};
use crate::model::{truncate_clean, Provider};
use crate::paths::HearthPaths;
use crate::run_control::{RunControl, RunOutcome};
use crate::runner::{execute_run_guarded, RunRequest, RunResult, WhenOpen};
use crate::session_guard::Busy;
use chrono::Utc;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How often a running woken Claude turn's session is looked up in the live registry for a second process holding
/// it (a person who opened it after the claim): one folder read each time, for as long as the turn runs.
const FORK_LOOK_EVERY: Duration = Duration::from_secs(2);
/// Tries at writing how a turn ended before leaving it to the waker's sweep, and the wait between them.
const RECORD_TRIES: u32 = 3;
const RECORD_WAIT: Duration = Duration::from_secs(1);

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
        let turn_id = turn.turn_id;
        // Freed however the thread ends, a panic included: a stuck flag would stop every later wake. It is freed
        // last, after the turn's end is written, so the waker's sweep never takes a live turn for a lost one.
        let spawned = run_freeing(busy, spawn_named, move || {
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
            let fate = fate(&ended(&result), forked.as_deref());
            if let Err(e) = record_end(&paths, turn.turn_id, &turn.message_ids, outcome, tokens, &fate) {
                // Left "running": the waker's next pass abandons it and puts its mail back.
                eprintln!("hearth serve: woken turn {} could not record its end ({e}); the next pass sweeps it", turn.turn_id);
            }
        });
        if let Err(e) = spawned {
            // Never ran: left "running", so the waker's next pass abandons it and puts its mail back.
            eprintln!("hearth serve: woken turn {turn_id} could not start ({e}); the next pass sweeps it");
        }
    }
}

/// A job to run on a thread of its own.
type Job = Box<dyn FnOnce() + Send + 'static>;

/// Starts a woken turn's thread; an error when the system would not give one.
fn spawn_named(job: Job) -> std::io::Result<()> {
    std::thread::Builder::new().name("hearth-woken-turn".into()).spawn(job).map(drop)
}

/// Runs `work` by `spawn` with `busy` freed once it ends, or at once when it could not be started: the guard is
/// made before the spawn, and a refused spawn frees the flag itself.
fn run_freeing(
    busy: Arc<AtomicBool>,
    spawn: impl FnOnce(Job) -> std::io::Result<()>,
    work: impl FnOnce() + Send + 'static,
) -> std::io::Result<()> {
    let free = FreeOnDrop(Arc::clone(&busy));
    spawn(Box::new(move || {
        let _free = free;
        work();
    }))
    .inspect_err(|_| busy.store(false, Ordering::SeqCst))
}

/// How a woken turn ended, as its mail's fate reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Ended {
    /// It never ran: the claim refused it, or the CLI could not start. The words say why.
    NotRun(String),
    /// It ran and ended so; the words describe a failure.
    Ran(RunOutcome, String),
}

pub(super) fn ended(result: &Result<RunResult, String>) -> Ended {
    match result {
        Err(why) => Ended::NotRun(why.clone()),
        Ok(r) => {
            let words = [r.run.status.trim(), r.run.response_preview.trim()]
                .into_iter()
                .filter(|w| !w.is_empty())
                .collect::<Vec<_>>()
                .join(": ");
            Ended::Ran(r.outcome, truncate_clean(&words, 200))
        }
    }
}

/// What becomes of a woken turn's mail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Fate {
    /// The turn ran: its mail stays delivered.
    Keep,
    /// The turn ran to its end, but beside another process holding the session: delivered, with a note saying so.
    Note(String),
    /// The turn did not deliver it: back in the inbox, for this reason, in these words.
    Return { reason: String, why: String },
}

/// The mail's fate. A turn that completed keeps its mail, forked or not (a fork is noted). A claim refused for the
/// session being open (or its state unknown) says so; a turn stopped because another process took the session up
/// is "session open"; anything else that kept it from running, or made it fail, is a failed wake.
pub(super) fn fate(ended: &Ended, forked: Option<&[u32]>) -> Fate {
    let fork = forked.map(|pids| format!("pids {} held it at once", pids.iter().map(u32::to_string).collect::<Vec<_>>().join(", ")));
    let back = |reason: &str, why: String| Fate::Return { reason: reason.to_string(), why };
    match ended {
        Ended::Ran(RunOutcome::Completed, _) => fork.map_or(Fate::Keep, Fate::Note),
        _ if fork.is_some() => back(HoldReason::SessionOpen.db_text(), format!("{}; ours was stopped", fork.unwrap_or_default())),
        Ended::NotRun(why) => back(Busy::held_for(why).map_or(HELD_WAKE_FAILED, HoldReason::db_text), why.clone()),
        Ended::Ran(RunOutcome::Failed { .. }, words) => back(HELD_WAKE_FAILED, words.clone()),
        Ended::Ran(RunOutcome::StoppedByUser, _) => back(HELD_WAKE_FAILED, "stopped before it ended".into()),
    }
}

/// Writes a turn's end: its mail's fate first, then the turn's outcome. Each step is tried a few times; a step
/// done is not done again. An error when a step never went through: the turn is then still "running", and the
/// waker's sweep puts its mail back.
pub(super) fn record_end(
    paths: &HearthPaths,
    turn_id: i64,
    ids: &[i64],
    outcome: TurnOutcome,
    tokens: u64,
    fate: &Fate,
) -> Result<(), String> {
    let mut mail_done = matches!(fate, Fate::Keep);
    let mut last = String::new();
    for attempt in 0..RECORD_TRIES {
        if attempt > 0 {
            std::thread::sleep(RECORD_WAIT);
        }
        let db = match HearthDb::open(paths) {
            Ok(db) => db,
            Err(e) => {
                last = e;
                continue;
            }
        };
        let now = Utc::now();
        if !mail_done {
            let wrote = match fate {
                Fate::Return { reason, why } => db.return_messages(ids, reason, Some(why), now),
                Fate::Note(why) => db.note_mail(ids, NOTED_FORKED, Some(why), now),
                Fate::Keep => Ok(()),
            };
            match wrote {
                Ok(()) => mail_done = true,
                Err(e) => {
                    last = e;
                    continue;
                }
            }
        }
        match db.finish_auto_turn(turn_id, outcome, tokens, now) {
            Ok(()) => return Ok(()),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// A thread looking, for as long as a woken turn runs, for a second process holding its session; it stops the run
/// when it finds one.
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
            if let Some(pids) = watch_for_fork(&registry, &session_id, may_hold, &d, FORK_LOOK_EVERY) {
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

/// Whether an entry's process may hold its session: running, or not known to be gone.
fn may_hold(entry: &EntryProcess) -> bool {
    process_state(entry) != Some(false)
}

/// Looks every `every` until `done` for two or more processes that may hold `session_id` in Claude's live
/// registry (`holds` says which may): ours is one at most, so another has it open. The pids when found.
fn watch_for_fork(
    registry: &Path,
    session_id: &str,
    holds: impl Fn(&EntryProcess) -> bool,
    done: &AtomicBool,
    every: Duration,
) -> Option<Vec<u32>> {
    loop {
        // Sleep in short steps so a finished run is not kept waiting for the watch.
        let until = std::time::Instant::now() + every;
        while std::time::Instant::now() < until {
            if done.load(Ordering::SeqCst) {
                return None;
            }
            std::thread::sleep(Duration::from_millis(50).min(every));
        }
        let pids = live_pids_of(registry, session_id, &holds);
        if pids.len() >= 2 {
            return Some(pids);
        }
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
    fn a_session_held_by_two_processes_is_found_for_as_long_as_the_turn_runs() {
        let dir = tempfile::tempdir().unwrap();
        let entry = |pid: u32, sid: &str| {
            std::fs::write(dir.path().join(format!("{pid}.json")), format!(r#"{{"pid":{pid},"sessionId":"{sid}"}}"#))
                .unwrap()
        };
        entry(100, "desk");
        entry(200, "other");
        let quick = Duration::from_millis(1);
        // Ours alone, looked at long past any fixed count of looks: still watching until the run ends.
        let done = Arc::new(AtomicBool::new(false));
        let (d, path) = (Arc::clone(&done), dir.path().to_path_buf());
        let watching = std::thread::spawn(move || watch_for_fork(&path, "desk", |_| true, &d, quick));
        std::thread::sleep(Duration::from_millis(300));
        assert!(!watching.is_finished(), "still watching while the turn runs");
        // A second holder turns up mid-run.
        entry(300, "DESK");
        assert_eq!(watching.join().unwrap(), Some(vec![100, 300]));
        let ended = AtomicBool::new(true);
        assert_eq!(watch_for_fork(dir.path(), "desk", |_| true, &ended, quick), None, "the run ended first");
        // A holder that cannot be asked about counts; only one known gone does not.
        let never = AtomicBool::new(false);
        let unknown_300 = |e: &EntryProcess| if e.pid == 300 { None } else { Some(true) };
        assert_eq!(watch_for_fork(dir.path(), "desk", |e| unknown_300(e) != Some(false), &never, quick), Some(vec![100, 300]));
        let done_soon = Arc::new(AtomicBool::new(false));
        let (d, path) = (Arc::clone(&done_soon), dir.path().to_path_buf());
        let gone = std::thread::spawn(move || watch_for_fork(&path, "desk", |e| e.pid != 300, &d, quick));
        std::thread::sleep(Duration::from_millis(100));
        done_soon.store(true, Ordering::SeqCst);
        assert_eq!(gone.join().unwrap(), None, "a dead entry is no holder");
        // The real rule: a pid that cannot be told gone may hold it.
        assert!(may_hold(&EntryProcess::pid(std::process::id())));
        assert!(!may_hold(&EntryProcess::pid(0)));
    }

    #[test]
    fn a_turns_mail_goes_back_unless_it_ran_and_a_fork_that_completed_is_only_noted() {
        let open = Ended::NotRun("Desk is open in another process (its transcript was written in the last 2 minutes); not sent".into());
        assert!(matches!(fate(&open, None), Fate::Return { reason, why } if reason == "session_open" && why.contains("transcript")));
        let unknown = Ended::NotRun("Desk could not be checked for another process (no CIM); not sent".into());
        assert!(matches!(fate(&unknown, None), Fate::Return { reason, .. } if reason == "open_unknown"));
        let not_started = Ended::NotRun("failed to launch claude: not found".into());
        assert!(matches!(fate(&not_started, None), Fate::Return { reason, .. } if reason == HELD_WAKE_FAILED));
        // Started, then failed: its mail was never answered.
        let failed = Ended::Ran(RunOutcome::Failed { exit_code: Some(1) }, "failed: weekly limit reached".into());
        assert_eq!(fate(&failed, None), Fate::Return { reason: HELD_WAKE_FAILED.into(), why: "failed: weekly limit reached".into() });
        let done = Ended::Ran(RunOutcome::Completed, String::new());
        assert_eq!(fate(&done, None), Fate::Keep);
        // Forked: a turn that completed keeps its mail and says so; one we stopped gives it back.
        assert_eq!(fate(&done, Some(&[100, 300])), Fate::Note("pids 100, 300 held it at once".into()));
        let stopped = Ended::Ran(RunOutcome::StoppedByUser, String::new());
        assert_eq!(
            fate(&stopped, Some(&[100, 300])),
            Fate::Return { reason: "session_open".into(), why: "pids 100, 300 held it at once; ours was stopped".into() }
        );
        assert!(matches!(fate(&stopped, None), Fate::Return { reason, .. } if reason == HELD_WAKE_FAILED));
    }

    #[test]
    fn a_turns_end_is_written_with_its_mails_fate_or_left_for_the_sweep() {
        use crate::mailbox::{Decision, DeliveryFilter, DeliveryRoute, NeedsAction, NewAutoTurn, NewMessage, TurnMode};
        let dir = tempfile::tempdir().unwrap();
        let paths = HearthPaths {
            agy_brain_dir: dir.path().join("agy"),
            claude_projects_dir: dir.path().join("claude"),
            hearth_state_dir: dir.path().join("state"),
            code_roots: Vec::new(),
        };
        let db = HearthDb::open(&paths).unwrap();
        let msg = NewMessage {
            from_provider: Some(Provider::Anthropic),
            from_session_id: Some("lead".into()),
            to_provider: None,
            to_session_id: "kid".into(),
            repo: None,
            body: "Please look.\nAt the planner.".into(),
            needs_action: NeedsAction::None,
        };
        let id = db.send_agent_message(msg, Utc::now()).unwrap();
        let turn = NewAutoTurn {
            session_id: "kid".into(),
            provider: Provider::Anthropic,
            message_ids: vec![id],
            depth: 0,
            decision: Decision::Deliver { mode: TurnMode::AnswerOnly },
        };
        let turn_id = db.start_auto_turn(&turn, Utc::now()).unwrap();
        db.mark_delivered("kid", &[id], Some(DeliveryRoute::Wake), false, Utc::now()).unwrap();
        let fate = Fate::Return { reason: HELD_WAKE_FAILED.into(), why: "failed: exit 1".into() };
        record_end(&paths, turn_id, &[id], TurnOutcome::Failed, 0, &fate).unwrap();
        let rec = &db.delivery_records(&DeliveryFilter { limit: 1, ..Default::default() }).unwrap()[0];
        assert_eq!((rec.delivered_at, rec.read_at), (None, None), "back in the inbox, unread");
        assert_eq!(rec.held[0].why.as_deref(), Some("failed: exit 1"));
        assert_eq!(db.recent_auto_turns(1).unwrap()[0].outcome, Some(TurnOutcome::Failed));

        // A store that cannot be opened: the turn stays running, and the sweep puts its mail back.
        let turn_id = db.start_auto_turn(&turn, Utc::now()).unwrap();
        db.mark_delivered("kid", &[id], Some(DeliveryRoute::Wake), false, Utc::now()).unwrap();
        let mut broken = paths.clone();
        broken.hearth_state_dir = dir.path().join("state-file");
        std::fs::write(&broken.hearth_state_dir, b"").unwrap();
        assert!(record_end(&broken, turn_id, &[id], TurnOutcome::Completed, 0, &Fate::Keep).is_err());
        assert_eq!(db.abandon_open_auto_turns(Utc::now()).unwrap(), 1);
        assert_eq!(db.unread_message_counts().unwrap().len(), 1, "swept back");
    }

    #[test]
    fn the_busy_flag_is_freed_when_its_guard_goes() {
        let busy = Arc::new(AtomicBool::new(true));
        drop(FreeOnDrop(Arc::clone(&busy)));
        assert!(!busy.load(Ordering::SeqCst));
    }

    #[test]
    fn a_turn_whose_thread_cannot_start_frees_the_busy_flag() {
        let busy = Arc::new(AtomicBool::new(true));
        // A spawn the system refuses, keeping the job alive meanwhile: the flag is freed all the same.
        let kept = Arc::new(Mutex::new(None::<Job>));
        let k = Arc::clone(&kept);
        let refused = run_freeing(
            Arc::clone(&busy),
            move |job| {
                *k.lock().unwrap() = Some(job);
                Err(std::io::Error::other("no threads left"))
            },
            || panic!("never runs"),
        );
        assert!(refused.is_err());
        assert!(!busy.load(Ordering::SeqCst));
        // One that starts holds the flag until its work ends.
        busy.store(true, Ordering::SeqCst);
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let b = Arc::clone(&busy);
        let ran = run_freeing(Arc::clone(&busy), spawn_named, move || {
            wait.recv().unwrap();
            assert!(b.load(Ordering::SeqCst), "busy while it runs");
        });
        assert!(ran.is_ok());
        assert!(busy.load(Ordering::SeqCst));
        go.send(()).unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while busy.load(Ordering::SeqCst) && std::time::Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!busy.load(Ordering::SeqCst), "freed once it ended");
    }
}
