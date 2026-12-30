//! A holder whose answer is over keeps the program of Claude Code or Antigravity for the next message: a seat. It is a folder in
//! `~/.hearth/warm` with a lock that the holder keeps while the program waits, where it takes orders, and a note that says
//! which conversation it has. The note is a hint only: the lock, the door's secret and what the holder itself knows decide.
//!
//! A seat costs memory and holds the conversation's lock, so it leaves on any sign that it is in the way: somebody else wants
//! the conversation or its folder, memory gets too short for it and the builds, another conversation needs the place, or nobody
//! wrote for a few minutes. Leaving costs nothing but the half second that the next answer then takes to begin.

use super::{claim_alive, claim_task, door, is_alive, take, HeldTask, Order, Taken, OFFERED, TAKEN_BACK};
use crate::anvil::SlotState;
use crate::claude::live::{live_pids_of, process_state, same_session};
use crate::config::HearthConfig;
use crate::ledger::Ledger;
use crate::mailbox::{SessionProbe, SystemSessionProbe};
use crate::model::Provider;
use crate::path_key::{canonical_path, is_within, path_parts};
use crate::paths::HearthPaths;
use crate::runner::live_cli::{suits, Kept, Key};
use crate::runner::{execute_held_run_with, execute_run_with_control, shown_in, Keeping};
use crate::serve::{Client, Endpoint, Request, Response};
use crate::session_guard::{agy_holders, agy_transcript};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

pub(super) const SEAT: &str = "seat.json";

/// How long a program waits for a message.
const STAYS: Duration = Duration::from_secs(4 * 60);
/// Between two looks at whether the PC still has room for it, and whether somebody else went on with the conversation.
const LOOK_EVERY: Duration = Duration::from_secs(30);
/// How long after an answer the program may still write the last lines of the conversation down.
const SETTLES_WITHIN: Duration = Duration::from_secs(2);
/// Memory that must be free beyond what builds leave free (`anvil_keep_ram_mb`).
const SPARE_RAM_MB: u32 = 512;
/// The queue is on this PC and answers at once, or it is not to be waited for.
const QUEUE_ANSWERS_WITHIN: Duration = Duration::from_millis(300);
/// How long an order waits for its seat, which may still be writing down how the last answer ended.
const SEAT_ANSWERS_WITHIN: Duration = Duration::from_secs(10);
const NEXT_WITHIN: Duration = Duration::from_secs(5);
/// Longer than a program may take to end.
const LEAVES_WITHIN: Duration = Duration::from_secs(6);
/// A folder with no note this old belongs to a holder that ended while it made it.
const UNFINISHED_AFTER: Duration = Duration::from_secs(60);

/// What a holder asks of the PC. A test puts its own in.
pub(super) struct World {
    /// The program of an assistant.
    pub(super) bin: Box<dyn Fn(Provider) -> String + Send + Sync>,
    pub(super) free_ram_mb: Box<dyn Fn() -> Option<u32> + Send + Sync>,
    /// The memory to keep for the builds in the queue; `None` when it does not say.
    pub(super) builds_need_mb: Box<dyn Fn() -> Option<u32> + Send + Sync>,
    /// What says whether another program has a conversation open, before a new one is started for it.
    pub(super) probe: Box<dyn SessionProbe>,
    pub(super) stays: Duration,
    pub(super) look_every: Duration,
    pub(super) settles_within: Duration,
}

impl World {
    pub(super) fn here(paths: &HearthPaths) -> World {
        let paths = paths.clone();
        World {
            bin: Box::new(crate::config::assistant_binary),
            free_ram_mb: Box::new(crate::os::free_ram_mb),
            builds_need_mb: Box::new(move || builds_need_mb(&paths)),
            probe: Box::new(SystemSessionProbe),
            stays: STAYS,
            look_every: LOOK_EVERY,
            settles_within: SETTLES_WITHIN,
        }
    }

    /// Whether a program may wait now. What cannot be told counts as no.
    fn has_room(&self, paths: &HearthPaths) -> bool {
        let config = HearthConfig::load(paths);
        let needs = config.anvil_keep_ram_mb.saturating_add(SPARE_RAM_MB);
        let Some(free) = (self.free_ram_mb)().filter(|&free| config.warm_sessions_cap() > 0 && free >= needs) else { return false };
        (self.builds_need_mb)().is_some_and(|builds| free >= needs.saturating_add(builds))
    }
}

/// What the builds in the queue may still take: all that those which run need, as a build may take most of it only when it
/// links, and as much as the largest one that waits. With no queue there are none; one that does not answer may be full.
pub(super) fn builds_need_mb(paths: &HearthPaths) -> Option<u32> {
    let Some(queue) = Endpoint::read(paths) else { return Some(0) };
    if crate::os::pid_state(queue.pid) == Some(false) {
        return Some(0);
    }
    match Client::at(&queue, QUEUE_ANSWERS_WITHIN).and_then(|mut c| c.call(Request::ReadQueue { all: false })) {
        Ok(Response::Queue { queue }) => Some(need_of(queue.live.iter().map(|(slot, _)| (slot.state == SlotState::Running, slot.weight.ram_mb)))),
        _ => None,
    }
}

/// [`builds_need_mb`] of jobs, each as whether it runs and what it needs.
pub(super) fn need_of(jobs: impl Iterator<Item = (bool, u32)>) -> u32 {
    let (running, largest) = jobs.fold((0u32, 0), |(sum, most), (runs, mb)| if runs { (sum.saturating_add(mb), most) } else { (sum, most.max(mb)) });
    running.saturating_add(largest)
}

/// Runs the task `id`, and then every one that comes for its program while that waits.
pub(super) fn hold(paths: &HearthPaths, id: &str, world: &World) -> Result<(), String> {
    let (mut task, mut kept) = (take(paths, id)?, None);
    loop {
        let (ended, seat) = turn(paths, task, kept, world);
        let Some(next) = seat.and_then(|seat| seat.wait(paths, world)) else { return ended };
        task = next.task;
        kept = Some((next.kept, next.tell));
    }
}

/// Those whose program can wait.
fn can_wait(provider: Provider) -> bool {
    matches!(provider, Provider::Anthropic | Provider::Google)
}

/// One turn, with the program that waited if there is one, and whether that is to be told about Hearth.
fn turn(paths: &HearthPaths, taken: Taken, kept: Option<(Kept, bool)>, world: &World) -> (Result<(), String>, Option<Seat>) {
    let ledger = Ledger::new(paths.clone());
    let seat: Arc<Mutex<Option<Seat>>> = Arc::default();
    let name = taken.dir.file_name().map(PathBuf::from).unwrap_or_default();
    let ended = taken.hold(&paths.hearth_state_dir, |request, events, control| {
        if !can_wait(request.provider) {
            let _ = execute_run_with_control(request, &ledger, Some(events), control);
            return;
        }
        let bin = (world.bin)(request.provider);
        let (kept, tell) = kept.unzip();
        let (into, all) = (Arc::clone(&seat), paths.clone());
        let park = Box::new(move |kept: Kept| {
            *into.lock().unwrap_or_else(PoisonError::into_inner) = Seat::take(&all, &name, kept);
        });
        let keeping = Keeping { bin: &bin, kept, tell, room: &|| world.has_room(paths), park };
        let _ = execute_held_run_with(request, &ledger, events, control, keeping, world.probe.as_ref());
    });
    let seat = seat.lock().unwrap_or_else(PoisonError::into_inner).take();
    (ended, seat)
}

/// What a seat says of itself.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Note {
    session: String,
    cwd: Option<PathBuf>,
    /// The processes that have the conversation open by waiting here. Antigravity's is the program itself and no other.
    pids: Vec<u32>,
    since: DateTime<Utc>,
}

/// The conversation as it was when its program began to wait. Changed since, somebody else went on with it, and the program
/// does not know.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Seen {
    transcript: Option<(u64, SystemTime)>,
    /// Every program of its assistant that has it open. `None`: that could not be asked, and somebody new may have.
    pids: Option<Vec<u32>>,
}

impl Seen {
    fn now(paths: &HearthPaths, provider: Provider, session: &str) -> Seen {
        let written = |file: PathBuf| std::fs::metadata(file).and_then(|m| Ok((m.len(), m.modified()?))).ok();
        let (transcript, pids) = match provider {
            Provider::Google => (Some(agy_transcript(paths, session)), agy_holders(paths, session).ok()),
            _ => (shown_in::transcript(paths, session), Some(open_in(paths, session))),
        };
        Seen { transcript: transcript.and_then(written), pids }
    }

    fn of(paths: &HearthPaths, kept: &Kept) -> Seen {
        Seen::now(paths, kept.cli.provider(), kept.cli.session())
    }

    /// `settling`: the program itself may still have written since.
    fn is_still(&self, now: &Seen, settling: bool) -> bool {
        let grew = match (self.transcript, now.transcript) {
            (Some((before, _)), Some((after, _))) => after >= before,
            (before, _) => before.is_none(),
        };
        let (Some(had), Some(have)) = (&self.pids, &now.pids) else { return false };
        have.iter().all(|p| had.contains(p)) && (self.transcript == now.transcript || (settling && grew))
    }
}

fn open_in(paths: &HearthPaths, session: &str) -> Vec<u32> {
    // One that cannot be asked about may well run.
    live_pids_of(&paths.claude_sessions_dir(), session, |entry| process_state(entry) != Some(false))
}

/// An order and where its answer goes.
type Asked = (Order, Sender<bool>);

/// A program that waits, in the hands of its holder.
struct Seat {
    dir: PathBuf,
    alive: File,
    door: door::Open,
    orders: Receiver<Asked>,
    kept: Kept,
    seen: Seen,
    since: Instant,
}

/// The next turn for a program that waited.
struct Next {
    task: Taken,
    kept: Kept,
    tell: bool,
}

impl Seat {
    /// Takes the program in. `None`: it had to leave, and has left.
    fn take(paths: &HearthPaths, name: &Path, kept: Kept) -> Option<Seat> {
        let mut seen = Seen::of(paths, &kept);
        if kept.cli.provider() == Provider::Anthropic && seen.pids.as_ref().is_some_and(Vec::is_empty) {
            // Claude Code writes its own entry anew as a turn ends, and half of one cannot be read.
            std::thread::sleep(Duration::from_millis(20));
            seen.pids = Some(open_in(paths, kept.cli.session()));
        }
        let dir = warm_dir(&paths.hearth_state_dir).join(name);
        let (own, is_agy) = (kept.cli.pid(), kept.cli.provider() == Provider::Google);
        let open = match &seen.pids {
            None => Err("who has it open cannot be told".to_string()),
            // Its lock may have no holder while this program has the conversation, so the only one can be somebody else. Taken
            // for this program it would go into the note, and be passed over from then on.
            Some(pids) if is_agy && pids.iter().any(|pid| *pid != own) => Err("open elsewhere".to_string()),
            // Whatever the other one does, this one would not know.
            Some(pids) if pids.len() > 1 => Err("open twice".to_string()),
            Some(pids) => publish(&dir, &kept, pids),
        };
        match open {
            Ok((alive, door, orders)) => Some(Seat { dir, alive, door, orders, kept, seen, since: Instant::now() }),
            Err(_) => {
                kept.leave();
                let _ = std::fs::remove_dir_all(&dir);
                None
            }
        }
    }

    /// Waits for the next message. `None`: the program has left.
    fn wait(mut self, paths: &HearthPaths, world: &World) -> Option<Next> {
        {
            // Beside the waiting: another seat may be making room for a third at the same moment.
            let paths = paths.clone();
            // With no thread for it the next seat makes room.
            let _ = std::thread::Builder::new().spawn(move || make_room(&paths));
        }
        let mut looked = Instant::now();
        let mut settling = !world.settles_within.is_zero();
        loop {
            if let Ok((order, reply)) = self.orders.try_recv() {
                match order {
                    Order::Leave => {
                        self.end(Kept::leave, Some(reply));
                        return None;
                    }
                    Order::Next { run, task } => {
                        // What it said since it last was listened to comes first.
                        if !self.kept.cli.waited() {
                            self.end(Kept::cut, None);
                            return None;
                        }
                        if let Some((task, tell)) = self.accepts(paths, &run, *task, world, settling) {
                            return Some(Next { task, tell, kept: self.gets_up(reply) });
                        }
                        let _ = reply.send(false);
                    }
                    Order::Stop | Order::Say { .. } | Order::Answer { .. } | Order::Mode { .. } => drop(reply.send(false)),
                }
                continue;
            }
            let waited = self.since.elapsed();
            if waited >= world.stays {
                self.end(Kept::leave, None);
                return None;
            }
            if looked.elapsed() >= world.look_every {
                looked = Instant::now();
                // Went on elsewhere, the conversation is not the one it knows: no message would be given to it any more.
                let still = self.seen.is_still(&Seen::of(paths, &self.kept), settling);
                if !still || !world.has_room(paths) {
                    self.end(Kept::leave, None);
                    return None;
                }
            }
            if settling && waited >= world.settles_within {
                settling = false;
                let now = Seen::of(paths, &self.kept);
                if self.seen.is_still(&now, true) {
                    self.seen.transcript = now.transcript;
                }
            }
            let mut within = (world.stays - waited).min(world.look_every.saturating_sub(looked.elapsed()));
            if settling {
                within = within.min(world.settles_within - waited);
            }
            if !self.kept.cli.waits(within) {
                self.end(Kept::cut, None);
                return None;
            }
        }
    }

    /// Whether the program can do this one just as a new one would. If so the task is taken, and with it comes whether
    /// Claude is to be told about Hearth.
    fn accepts(&self, paths: &HearthPaths, run: &str, task: HeldTask, world: &World, settling: bool) -> Option<(Taken, bool)> {
        let (cli, request) = (&self.kept.cli, &task.request);
        let session = request.session_id.as_deref().filter(|s| *s == cli.session() && self.kept.lock.is_of(s))?;
        let same = suits(request, task.answers)
            && cli.was_started_as(&Key::of(request, &(world.bin)(request.provider)))
            && self.seen.is_still(&Seen::of(paths, &self.kept), settling);
        let tell = request.provider == Provider::Anthropic && shown_in::must_tell(paths, Some(session));
        if !same || (tell && !cli.has_note_hook()) {
            return None;
        }
        let (dir, alive) = claim_task(paths, run).ok()?;
        Some((Taken { dir, alive, task }, tell))
    }

    /// The program goes on to work: the seat is gone before anyone hears that the task is taken.
    fn gets_up(self, reply: Sender<bool>) -> Kept {
        let Seat { dir, alive, door, orders, kept, .. } = self;
        close(&dir, alive, Some(reply), orders, door);
        kept
    }

    /// Ends the program with `end`, then the seat.
    fn end(self, end: impl FnOnce(Kept), reply: Option<Sender<bool>>) {
        let Seat { dir, alive, door, orders, kept, .. } = self;
        end(kept);
        close(&dir, alive, reply, orders, door);
    }
}

/// Takes a seat away. Its lock goes first and its door last: an order that comes too late finds nobody there.
fn close(dir: &Path, alive: File, reply: Option<Sender<bool>>, orders: Receiver<Asked>, door: door::Open) {
    drop(alive);
    let _ = std::fs::remove_dir_all(dir);
    if let Some(reply) = reply {
        let _ = reply.send(true);
    }
    drop(orders);
    drop(door);
}

/// Makes the seat's folder. The note comes last: with it the seat can be found.
fn publish(dir: &Path, kept: &Kept, open: &[u32]) -> Result<(File, door::Open, Receiver<Asked>), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let alive = claim_alive(dir).map_err(|e| e.to_string())?.ok_or("this seat is taken")?;
    let (to, orders) = channel::<Asked>();
    let bell = kept.cli.bell();
    let door = door::open(dir, move |order| {
        // What a turn takes is not for one that waits: nobody asked anything here, and a message begins a turn.
        if !matches!(order, Order::Next { .. } | Order::Leave) {
            return false;
        }
        let (reply, answer) = channel();
        if to.send((order, reply)).is_err() {
            return false;
        }
        bell();
        answer.recv_timeout(SEAT_ANSWERS_WITHIN).unwrap_or(false)
    })?;
    let pids: HashSet<u32> = open.iter().copied().chain([kept.cli.pid()]).collect();
    let note = Note {
        session: kept.cli.session().to_string(),
        cwd: kept.cli.cwd().cloned(),
        pids: pids.into_iter().collect(),
        since: Utc::now(),
    };
    let text = serde_json::to_string(&note).map_err(|e| e.to_string())?;
    let tmp = dir.join("seat.tmp");
    std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, dir.join(SEAT))).map_err(|e| format!("write the note: {e}"))?;
    Ok((alive, door, orders))
}

pub(super) fn warm_dir(state_dir: &Path) -> PathBuf {
    state_dir.join("warm")
}

fn folders(state_dir: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(warm_dir(state_dir)).into_iter().flatten().flatten();
    entries.map(|e| e.path()).filter(|p| p.is_dir()).collect()
}

/// The programs that wait now, the one that has waited longest first.
fn seats(state_dir: &Path) -> Vec<(PathBuf, Note)> {
    // The note first: to look at the lock of a seat that is still being made would take it from its holder.
    let noted = |dir: PathBuf| -> Option<(PathBuf, Note)> {
        let note = serde_json::from_str(&std::fs::read_to_string(dir.join(SEAT)).ok()?).ok()?;
        Some((dir, note))
    };
    let mut seats: Vec<_> = folders(state_dir).into_iter().filter_map(noted).filter(|(dir, _)| is_alive(dir)).collect();
    seats.sort_by_key(|(_, note)| note.since);
    seats
}

/// Leaves only as many programs waiting as the settings allow, and clears what holders left behind that ended badly.
fn make_room(paths: &HearthPaths) {
    let state_dir = &paths.hearth_state_dir;
    let lock = OpenOptions::new().create(true).write(true).truncate(false).open(warm_dir(state_dir).join("pool.lock"));
    // One at a time, or two would both send the same one away, and one each too many.
    let Ok(lock) = lock else { return };
    if lock.lock().is_err() {
        return;
    }
    for dir in folders(state_dir) {
        let age = std::fs::metadata(&dir).and_then(|m| m.modified()).ok().and_then(|at| at.elapsed().ok());
        let finished = dir.join(SEAT).exists() || age.is_some_and(|age| age > UNFINISHED_AFTER);
        if finished && !is_alive(&dir) {
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
    let seats = seats(state_dir);
    let too_many = seats.len().saturating_sub(HearthConfig::load(paths).warm_sessions_cap());
    for (dir, _) in &seats[..too_many] {
        leave(dir);
    }
}

/// Sends the program of this seat away; true when it no longer waits there.
fn leave(dir: &Path) -> bool {
    door::tell_within(dir, Order::Leave, LEAVES_WITHIN) == Some(true) || !is_alive(dir)
}

/// Gives `task`, whose folder is `dir`, to the program that waits with its conversation open. False: there is none, or it
/// would not do; then nobody runs the task yet, nor will, and nothing of Hearth's has the conversation open.
pub(super) fn hand_to(paths: &HearthPaths, dir: &Path, task: &HeldTask) -> bool {
    let request = &task.request;
    let Some(session) = request.session_id.as_deref().filter(|_| can_wait(request.provider)) else { return false };
    let Some((seat, _)) = seats(&paths.hearth_state_dir).into_iter().find(|(_, note)| same_session(&note.session, session)) else { return false };
    let put_down = |run: String| -> Option<Order> {
        let text = serde_json::to_string(task).ok()?;
        std::fs::write(dir.join(OFFERED), text).ok()?;
        Some(Order::Next { run, task: Box::new(task.clone()) })
    };
    let Some(order) = dir.file_name().and_then(|n| put_down(n.to_string_lossy().into_owned())) else {
        leave(&seat);
        return false;
    };
    if door::tell_within(&seat, order, NEXT_WITHIN) == Some(true) {
        return true;
    }
    // Perhaps its yes was lost. Whoever moves the task away has it: if this fails, the seat was quicker.
    if std::fs::rename(dir.join(OFFERED), dir.join(TAKEN_BACK)).is_err() {
        return true;
    }
    leave(&seat);
    false
}

/// Whether a program waits for this conversation's next message.
pub fn has_seat(paths: &HearthPaths, session: &str) -> bool {
    seats(&paths.hearth_state_dir).iter().any(|(_, note)| same_session(&note.session, session))
}

/// Frees a conversation that a waiting program has open; false when none had, or it did not leave. A working turn is never
/// touched.
pub fn leave_session(paths: &HearthPaths, session: &str) -> bool {
    leave_those(&paths.hearth_state_dir, |note| same_session(&note.session, session))
}

/// Sends every waiting program away.
pub fn leave_all(paths: &HearthPaths) {
    leave_all_in(&paths.hearth_state_dir);
}

pub(crate) fn leave_all_in(state_dir: &Path) {
    leave_those(state_dir, |_| true);
}

/// Sends away those that wait in `folder` or below it: Windows removes no folder that a program is in.
pub fn leave_under(paths: &HearthPaths, folder: &Path) {
    let root = path_parts(&canonical_path(folder));
    leave_those(&paths.hearth_state_dir, |note| note.cwd.as_ref().is_some_and(|dir| is_within(&path_parts(&canonical_path(dir)), &root)));
}

/// Sends away those that `which` names; true when one has left.
fn leave_those(state_dir: &Path, which: impl Fn(&Note) -> bool) -> bool {
    let named: Vec<PathBuf> = seats(state_dir).into_iter().filter(|(_, note)| which(note)).map(|(dir, _)| dir).collect();
    // At once, as each may take seconds. One there is no thread for is told from here.
    std::thread::scope(|all| {
        let leaving: Vec<_> = named
            .iter()
            .map(|dir| std::thread::Builder::new().spawn_scoped(all, move || leave(dir)).map_err(|_| leave(dir)))
            .collect();
        leaving.into_iter().fold(false, |left, one| one.map_or_else(|here| here, |there| there.join().unwrap_or(false)) || left)
    })
}

/// The processes that only wait: for a view that tells which conversations are open.
pub(crate) fn parked_pids(paths: &HearthPaths) -> HashSet<u32> {
    seats(&paths.hearth_state_dir).into_iter().flat_map(|(_, note)| note.pids).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lock_that_cannot_be_asked_about_counts_as_somebody_else() {
        let seen = |pids: Option<Vec<u32>>| Seen { transcript: None, pids };
        assert!(seen(Some(vec![7])).is_still(&seen(Some(vec![7])), false));
        assert!(seen(Some(vec![7])).is_still(&seen(Some(vec![])), false), "nobody new");
        assert!(!seen(Some(vec![])).is_still(&seen(Some(vec![7])), true));
        assert!(!seen(Some(vec![])).is_still(&seen(None), true));
        assert!(!seen(None).is_still(&seen(Some(vec![])), true));
    }
}
