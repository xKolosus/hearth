//! Following a held run from a window: live, or from its start when the window opened after it.

use super::{door, held_dir, is_alive, HeldTask, Noted, Order, DONE, LOG, OFFERED, TASK};
use crate::paths::HearthPaths;
use crate::run_control::RunControl;
use crate::runner::RunEvent;
use std::collections::HashSet;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

/// Between two looks at the log: short while words come, longer once it has been quiet.
const LOOK_SOON: Duration = Duration::from_millis(15);
const LOOK_LATER: Duration = Duration::from_millis(60);
const QUIET_AFTER: Duration = Duration::from_secs(2);
const LOOK_IF_ALIVE: Duration = Duration::from_millis(500);
const ENDED_FROM_OUTSIDE: &str = "it was ended from outside Hearth. What it had written is in the conversation";

pub(super) struct LogReader {
    path: PathBuf,
    at: u64,
    /// The start of a line whose end is not written yet.
    part: Vec<u8>,
}

impl LogReader {
    pub(super) fn new(dir: &Path) -> Self {
        LogReader { path: dir.join(LOG), at: 0, part: Vec::new() }
    }

    /// The whole lines written since the last look. One this version does not know is left out.
    pub(super) fn read(&mut self) -> Vec<Noted> {
        let mut new = Vec::new();
        let read = File::open(&self.path).and_then(|mut f| {
            f.seek(SeekFrom::Start(self.at))?;
            f.read_to_end(&mut new)
        });
        if read.is_err() || new.is_empty() {
            return Vec::new();
        }
        self.at += new.len() as u64;
        self.part.append(&mut new);
        let Some(end) = self.part.iter().rposition(|&b| b == b'\n') else { return Vec::new() };
        let rest = self.part.split_off(end + 1);
        let whole = std::mem::replace(&mut self.part, rest);
        whole.split(|&b| b == b'\n').filter_map(|line| serde_json::from_slice(line).ok()).collect()
    }
}

pub(super) fn is_end(event: &RunEvent) -> bool {
    matches!(event, RunEvent::Finished { .. } | RunEvent::Failed(_))
}

/// Passes on what the holder of `dir` writes down until the run ends. `control` is the window's own: what it asked, said
/// and answered it knows already.
pub(super) fn follow(dir: &Path, mut log: LogReader, events: &Sender<RunEvent>) {
    let (mut heard, mut looked) = (Instant::now(), Instant::now());
    loop {
        // Asked before reading: a holder that ended since has written its last line by then.
        let gone = looked.elapsed() >= LOOK_IF_ALIVE && {
            looked = Instant::now();
            !is_alive(dir)
        };
        let lines = log.read();
        if !lines.is_empty() {
            heard = Instant::now();
        }
        for line in lines {
            let event = match line {
                Noted::Event(event) => event,
                // Perhaps from a phone.
                Noted::Answered(id) => RunEvent::AskWithdrawn(id),
                _ => continue,
            };
            let end = is_end(&event);
            if events.send(event).is_err() || end {
                return;
            }
        }
        if gone {
            let _ = events.send(RunEvent::Failed(ENDED_FROM_OUTSIDE.into()));
            return;
        }
        std::thread::sleep(if heard.elapsed() < QUIET_AFTER { LOOK_SOON } else { LOOK_LATER });
    }
}

/// A run found when the window opened: one that goes on, or one that ended while no window was there.
pub struct HeldRun {
    pub task: HeldTask,
    /// What happened so far, but for its end.
    pub so_far: Vec<Noted>,
    end: Option<RunEvent>,
    dir: PathBuf,
    log: LogReader,
}

impl HeldRun {
    /// Goes on with it from here: its events, and `control` to stop it and answer it.
    pub fn take_up(self, control: &RunControl) -> Receiver<RunEvent> {
        let (tx, rx) = channel();
        if self.so_far.iter().any(|n| matches!(n, Noted::StopAsked | Noted::Unanswered)) {
            control.mark_stopping();
        }
        control.hand_to(self.dir.clone());
        match self.end {
            Some(end) => drop(tx.send(end)),
            None => drop(std::thread::spawn(move || follow(&self.dir, self.log, &tx))),
        }
        rx
    }

    /// The run's own folder, for what a window keeps about it.
    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

/// Every held run that no window has taken to its end, oldest first. Folders that are done with are removed.
pub fn held_runs(paths: &HearthPaths) -> Vec<HeldRun> {
    let mut found: Vec<HeldRun> = folders(paths).into_iter().filter_map(|dir| read_run(&dir)).collect();
    found.sort_by_key(|run| run.task.sent_at);
    found
}

/// The held runs that began elsewhere while this window was open, as from a phone. `known`: the folders it has already.
pub fn held_since(paths: &HearthPaths, known: &HashSet<PathBuf>) -> Vec<HeldRun> {
    // One whose task nobody took yet is its starter's still.
    let taken = |dir: &PathBuf| !known.contains(dir) && dir.join(TASK).exists() && !dir.join(DONE).exists();
    folders(paths).into_iter().filter(taken).filter_map(|dir| read_run(&dir)).collect()
}

fn folders(paths: &HearthPaths) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(held_dir(paths)).into_iter().flatten().flatten();
    entries.map(|e| e.path()).filter(|p| p.is_dir()).collect()
}

fn read_run(dir: &Path) -> Option<HeldRun> {
    if dir.join(DONE).exists() {
        if !is_alive(dir) {
            let _ = std::fs::remove_dir_all(dir);
        }
        return None;
    }
    // Its window ended before a holder took it: nothing ran, and from here on nothing will.
    let never = std::fs::rename(dir.join(OFFERED), dir.join(TASK)).is_ok();
    let task = std::fs::read_to_string(dir.join(TASK)).ok().and_then(|t| serde_json::from_str(&t).ok());
    let Some(task) = task else {
        if !is_alive(dir) {
            let _ = std::fs::remove_dir_all(dir);
        }
        return None;
    };
    let mut log = LogReader::new(dir);
    let mut so_far = log.read();
    let end = match so_far.iter().position(|n| matches!(n, Noted::Event(e) if is_end(e))) {
        Some(at) => match so_far.remove(at) {
            Noted::Event(end) => Some(end),
            _ => None,
        },
        None => never.then(|| RunEvent::Failed("Hearth closed before it began".into())),
    };
    Some(HeldRun { task, so_far, end, dir: dir.to_path_buf(), log })
}

/// How many agents work now in programs of their own.
pub fn held_count(paths: &HearthPaths) -> usize {
    folders(paths).iter().filter(|dir| dir.join(TASK).exists() && is_alive(dir)).count()
}

/// Stops every held run and waits up to `within` for them to end; true when none is left.
pub fn stop_held(paths: &HearthPaths, within: Duration) -> bool {
    let until = Instant::now() + within;
    folders(paths).iter().filter(|dir| is_alive(dir)).for_each(|dir| stop(dir));
    while held_count(paths) > 0 {
        if Instant::now() >= until {
            return false;
        }
        std::thread::sleep(LOOK_LATER);
    }
    true
}

/// Asks the holder to stop, and ends it if it does not answer: the agent goes with it, being in its job.
pub(crate) fn stop(dir: &Path) {
    if door::tell(dir, Order::Stop) == Some(true) || !is_alive(dir) {
        return;
    }
    // Its pid may be another program's by now: only with the same start time is it the holder.
    let Some(door) = door::Door::read(dir) else { return };
    if door.started.is_some() && crate::os::process_started_filetime(door.pid) == door.started {
        let _ = crate::os::end_process_tree(door.pid);
    }
}

pub(crate) fn say(dir: &Path, id: &str, text: &str) -> bool {
    door::tell(dir, Order::Say { id: id.into(), text: text.into() }) == Some(true)
}

pub(crate) fn answer(dir: &Path, ask: &str, reply: &crate::runner::AskReply) -> bool {
    door::tell(dir, Order::Answer { ask: ask.into(), reply: reply.clone() }) == Some(true)
}

pub(crate) fn set_mode(dir: &Path, mode: crate::run_mode::RunMode) -> bool {
    door::tell(dir, Order::Mode { mode }) == Some(true)
}

/// The window has taken in how the run ended: its folder goes, once the holder let go of it.
pub(crate) fn let_go(dir: &Path) {
    let _ = File::create(dir.join(DONE));
    let dir = dir.to_path_buf();
    std::thread::spawn(move || {
        for _ in 0..40 {
            if !is_alive(&dir) && (std::fs::remove_dir_all(&dir).is_ok() || !dir.exists()) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        // The next start removes it.
    });
}
