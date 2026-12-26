//! What the held runs do now, for one who only looks: the phone's door. It changes no folder and takes no run up.

use super::follow::{is_end, LogReader};
use super::{held_dir, is_alive, HeldTask, Noted, DONE, TASK};
use crate::paths::HearthPaths;
use crate::run_mode::RunMode;
use crate::runner::{Ask, RunEvent};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

/// Each log is read on from where the last look ended.
#[derive(Default)]
pub struct HeldLook {
    seen: HashMap<PathBuf, Seen>,
}

struct Seen {
    log: LogReader,
    session: Option<String>,
    asks: Vec<Ask>,
    asks_first: bool,
    ended: bool,
}

/// A run that goes on.
#[derive(Debug, Clone, PartialEq)]
pub struct HeldNow {
    pub dir: PathBuf,
    pub session: String,
    /// What it waits for, the oldest first.
    pub asks: Vec<Ask>,
    /// It asks before it acts: it was not started to go ahead on its own.
    pub asks_first: bool,
}

impl HeldLook {
    pub fn now(&mut self, paths: &HearthPaths) -> Vec<HeldNow> {
        let folders = std::fs::read_dir(held_dir(paths)).into_iter().flatten().flatten().map(|e| e.path());
        // Without its task no holder has the lock yet, and to look at that would take it from the one that starts. One that
        // has ended is not looked at again.
        let (ended, mut there): (Vec<PathBuf>, Vec<PathBuf>) = folders.partition(|d| self.seen.get(d).is_some_and(|s| s.ended));
        there.retain(|d| d.join(TASK).exists() && !d.join(DONE).exists());
        there.sort();
        let known: HashSet<&PathBuf> = ended.iter().chain(&there).collect();
        self.seen.retain(|dir, _| known.contains(dir));
        there.into_iter().filter_map(|dir| self.look(dir)).collect()
    }

    fn look(&mut self, dir: PathBuf) -> Option<HeldNow> {
        let seen = self.seen.entry(dir.clone()).or_insert_with(|| {
            let task = std::fs::read(dir.join(TASK)).ok().and_then(|t| serde_json::from_slice::<HeldTask>(&t).ok());
            let asks_first = task.as_ref().is_some_and(|t| t.answers && !t.request.skip_permissions && t.request.mode != RunMode::Auto);
            Seen { log: LogReader::new(&dir), session: task.and_then(|t| t.request.session_id), asks: Vec::new(), asks_first, ended: false }
        });
        for line in seen.log.read() {
            match line {
                Noted::Event(RunEvent::SessionKnown(id)) => seen.session = Some(id),
                Noted::Event(RunEvent::Asked(ask)) => seen.asks.push(*ask),
                Noted::Event(RunEvent::AskWithdrawn(id)) | Noted::Answered(id) => seen.asks.retain(|a| a.id != id),
                Noted::Event(e) => seen.ended |= is_end(&e),
                _ => {}
            }
        }
        let goes_on = !seen.ended && is_alive(&dir);
        seen.session.clone().filter(|_| goes_on).map(|session| HeldNow { dir, session, asks: seen.asks.clone(), asks_first: seen.asks_first })
    }
}
