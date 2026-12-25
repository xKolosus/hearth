//! A run that outlives the window which started it. A small hidden program, `hearth hold`, starts the agent and holds
//! its input; the window follows what it writes down, and another window can take it up later. One program per run: a
//! crash or an update of anything else ends none of them.
//!
//! A held run is a folder in `~/.hearth/held`: its task, a log of all that happens (one JSON line each), a lock that the
//! holder keeps while it lives, and where it listens. Orders (stop, an answer, a message) go over loopback with a secret,
//! never through a file: an agent that may write files must not be able to allow itself something.

mod door;
mod follow;
mod launch;
mod look;

#[cfg(test)]
pub(crate) mod tests;

use crate::ledger::Ledger;
use crate::paths::HearthPaths;
use crate::run_control::RunControl;
use crate::runner::{execute_run_with_control, Ask, AskReply, RunEvent, RunRequest};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions, TryLockError};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub use follow::{held_count, held_runs, held_since, stop_held, HeldRun};
pub(crate) use follow::{answer, let_go, say, stop};
pub use launch::{new_held_dir, start_held};
pub use look::{HeldLook, HeldNow};

const TASK: &str = "task.json";
/// The task's name until a holder takes it. Renaming it decides who runs the task: the holder, or a window that gave up
/// waiting for one. Never both.
const OFFERED: &str = "offered.json";
const LOG: &str = "log.jsonl";
const ALIVE: &str = "alive.lock";
const DOOR: &str = "door.json";
/// A window has taken the ending in; the folder may go.
const DONE: &str = "done";

/// How long a question waits with no window open before the run is stopped.
const UNANSWERED_MAX: chrono::Duration = chrono::Duration::hours(12);
const LOOK_FOR_UNANSWERED: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HeldTask {
    pub request: RunRequest,
    /// Someone answers what it asks.
    pub answers: bool,
    pub sent_at: DateTime<Utc>,
    /// The model's name as the window shows it.
    pub model_shown: Option<String>,
}

/// One line of a held run's log.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Noted {
    Event(RunEvent),
    /// A message sent into the turn.
    Said { id: String, text: String, at: DateTime<Utc> },
    /// The request with this id has its answer.
    Answered(String),
    StopAsked,
    /// Stopped because a question waited too long with nobody there.
    Unanswered,
}

/// What a window tells a holder.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Order {
    Stop,
    Say { id: String, text: String },
    Answer { ask: String, reply: AskReply },
}

fn held_dir(paths: &HearthPaths) -> PathBuf {
    paths.hearth_state_dir.join("held")
}

/// A run's folder, if `id` is one this module made.
fn run_dir(paths: &HearthPaths, id: &str) -> Result<PathBuf, String> {
    if id.is_empty() || id.len() > 64 || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return Err("not a held run's name".into());
    }
    Ok(held_dir(paths).join(id))
}

/// The lock a holder keeps while it lives; `None` while another process has it.
fn claim_alive(dir: &Path) -> std::io::Result<Option<File>> {
    let file = OpenOptions::new().create(true).write(true).truncate(false).open(dir.join(ALIVE))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

fn is_alive(dir: &Path) -> bool {
    dir.is_dir() && matches!(claim_alive(dir), Ok(None))
}

/// The log, and the questions that wait: kept together, so that a message's line always stands before the line that says
/// it was read.
struct Log {
    file: File,
    asks: Vec<(Ask, DateTime<Utc>)>,
}

impl Log {
    fn note(&mut self, line: &Noted) {
        match line {
            Noted::Event(RunEvent::Asked(ask)) => self.asks.push(((**ask).clone(), Utc::now())),
            Noted::Event(RunEvent::AskWithdrawn(id)) | Noted::Answered(id) => self.asks.retain(|(a, _)| a.id != *id),
            _ => {}
        }
        if let Ok(mut text) = serde_json::to_string(line) {
            text.push('\n');
            // One write for a line: whoever reads meanwhile takes whole lines only.
            let _ = self.file.write_all(text.as_bytes());
        }
    }
}

/// `hearth hold <id>`: runs the task to its end.
pub fn hold(paths: &HearthPaths, id: &str) -> Result<(), String> {
    let ledger = Ledger::new(paths.clone());
    hold_with(paths, id, |request, events, control| {
        let _ = execute_run_with_control(request, &ledger, Some(events), control);
    })
}

fn hold_with(paths: &HearthPaths, id: &str, run: impl FnOnce(RunRequest, Sender<RunEvent>, &RunControl)) -> Result<(), String> {
    let dir = run_dir(paths, id)?;
    let said = |what: &str, e: std::io::Error| format!("held run {id}: {what}: {e}");
    // The lock before the task: from the moment a window sees the task taken, it can tell whether the holder lives.
    let _alive = claim_alive(&dir).map_err(|e| said("lock", e))?.ok_or("this run is held already")?;
    std::fs::rename(dir.join(OFFERED), dir.join(TASK)).map_err(|e| said("its task is gone", e))?;
    let text = std::fs::read_to_string(dir.join(TASK)).map_err(|e| said("read its task", e))?;
    let file = OpenOptions::new().create(true).append(true).open(dir.join(LOG)).map_err(|e| said("log", e))?;
    let log = Arc::new(Mutex::new(Log { file, asks: Vec::new() }));
    let task: HeldTask = match serde_json::from_str(&text) {
        Ok(task) => task,
        Err(e) => {
            note(&log, &Noted::Event(RunEvent::Failed(format!("Hearth could not read what to run: {e}"))));
            return Err(e.to_string());
        }
    };
    let control = if task.answers { RunControl::answering() } else { RunControl::new() };
    if let Err(why) = door::open(&dir, Arc::clone(&log), control.clone()) {
        // Nothing could stop it or answer it.
        note(&log, &Noted::Event(RunEvent::Failed(format!("The answer could not start: {why}"))));
        return Err(why);
    }
    stop_if_unanswered(paths.hearth_state_dir.clone(), Arc::clone(&log), control.clone());

    let (tx, rx) = std::sync::mpsc::channel();
    let writer = {
        let log = Arc::clone(&log);
        std::thread::spawn(move || {
            let mut ended = false;
            for event in rx {
                ended |= matches!(event, RunEvent::Finished { .. } | RunEvent::Failed(_));
                note(&log, &Noted::Event(event));
            }
            ended
        })
    };
    run(task.request, tx, &control);
    if !writer.join().unwrap_or(false) {
        note(&log, &Noted::Event(RunEvent::Failed("the run ended without reporting how".into())));
    }
    Ok(())
}

fn note(log: &Mutex<Log>, line: &Noted) {
    log.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).note(line);
}

/// A question nobody can see must not keep an agent for ever. With a window open it waits as long as it takes.
fn stop_if_unanswered(state_dir: PathBuf, log: Arc<Mutex<Log>>, control: RunControl) {
    std::thread::spawn(move || loop {
        std::thread::sleep(LOOK_FOR_UNANSWERED);
        let oldest = log.lock().unwrap_or_else(|p| p.into_inner()).asks.iter().map(|(_, at)| *at).min();
        if waited_too_long(oldest, Utc::now()) && !crate::desktop_window::is_open(&state_dir) {
            note(&log, &Noted::Unanswered);
            control.stop();
            return;
        }
    });
}

fn waited_too_long(oldest: Option<DateTime<Utc>>, now: DateTime<Utc>) -> bool {
    oldest.is_some_and(|at| now - at > UNANSWERED_MAX)
}
