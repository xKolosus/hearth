//! Ending an ended slot's process tree off the service's lock. Confirming a tree gone can take up to 10 s; done
//! inside a request or a tick it held the one service mutex, so every client (status, heartbeats, mail) waited.
//! Now the end runs on a helper thread and its answer is picked up by the next tick or request, which only then
//! clears the slot's lock line. Until then the line stays, so the machine stays held: nothing starts beside a build
//! that may still run.

use super::job_tree::{JobTrees, TreeEnd};
use crate::anvil::SlotId;
use std::collections::HashSet;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

/// Where ends run: a thread of their own in serve, the caller's thread in tests that want a fixed order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndOn {
    HelperThread,
    CallerThread,
}

/// One tree's end, as confirmed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ended {
    pub id: SlotId,
    pub end: TreeEnd,
}

pub struct TreeEnder {
    trees: Arc<dyn JobTrees>,
    on: EndOn,
    tx: Sender<Ended>,
    rx: Receiver<Ended>,
    /// Slots whose end has begun and not been picked up: one end per slot at a time.
    pending: HashSet<SlotId>,
}

impl TreeEnder {
    pub fn new(trees: Arc<dyn JobTrees>, on: EndOn) -> Self {
        let (tx, rx) = channel();
        TreeEnder { trees, on, tx, rx, pending: HashSet::new() }
    }

    /// Starts ending slot `id`'s tree (`holder_pid` is the run that held it). Returns at once on a helper thread.
    pub fn begin(&mut self, id: SlotId, holder_pid: u32) {
        if !self.pending.insert(id) {
            return;
        }
        let (trees, tx) = (Arc::clone(&self.trees), self.tx.clone());
        let run = move || {
            let _ = tx.send(Ended { id, end: trees.end_tree(id, holder_pid) });
        };
        match self.on {
            EndOn::HelperThread => {
                std::thread::spawn(run);
            }
            EndOn::CallerThread => run(),
        }
    }

    /// The ends confirmed since the last call.
    pub fn finished(&mut self) -> Vec<Ended> {
        let done: Vec<Ended> = self.rx.try_iter().collect();
        for e in &done {
            self.pending.remove(&e.id);
        }
        done
    }

    /// Whether an end is still running: serve keeps ticking until it is picked up.
    pub fn is_busy(&self) -> bool {
        !self.pending.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Condvar, Mutex};
    use std::time::Duration;

    /// Answers only once the test opens its gate, like a tree that takes long to end.
    struct Gated(Arc<(Mutex<bool>, Condvar)>);
    impl JobTrees for Gated {
        fn end_tree(&self, _id: SlotId, _pid: u32) -> TreeEnd {
            let (open, cv) = &*self.0;
            let mut g = open.lock().unwrap();
            while !*g {
                g = cv.wait(g).unwrap();
            }
            TreeEnd::Gone
        }
    }

    #[test]
    fn a_slow_end_runs_off_the_callers_thread_and_is_picked_up_once_done() {
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let mut ender = TreeEnder::new(Arc::new(Gated(Arc::clone(&gate))), EndOn::HelperThread);
        ender.begin(7, 0);
        ender.begin(7, 0);
        assert!(ender.is_busy(), "begun and returned at once, still ending");
        assert!(ender.finished().is_empty());
        {
            let (open, cv) = &*gate;
            *open.lock().unwrap() = true;
            cv.notify_all();
        }
        let mut got = Vec::new();
        for _ in 0..100 {
            got.extend(ender.finished());
            if !got.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(got, vec![Ended { id: 7, end: TreeEnd::Gone }], "one end, though begun twice");
        assert!(!ender.is_busy());
    }
}
