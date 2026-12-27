//! What changed since a phone last looked. Each thing a phone can read has a stamp; a stamp that differs from the one
//! seen before gives that thing a new number. A mark is the highest number the phone knows. Nobody looks while nobody
//! waits: the waiting requests ask for each look, one at a time and on a thread of its own, so that a slow one holds up
//! no answer.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// How long a request may wait for a change.
pub const LONGEST_WAIT: Duration = Duration::from_secs(25);
/// Two looks at the sessions and the queue are at least this far apart.
const LOOK_EVERY: Duration = Duration::from_secs(1);
/// How soon a waiting request notices that its phone was removed, or that a look is due. A change that was seen wakes it at
/// once.
const CHECK_EVERY: Duration = Duration::from_secs(1);

/// Something a phone can read again.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Thing {
    /// The list of sessions.
    Sessions,
    Anvil,
    /// Where this PC can be reached.
    Addresses,
    /// One conversation, by its session's id.
    Session(String),
}

/// A number for each thing's state: another number means that it changed.
pub type Stamps = HashMap<Thing, u64>;

/// Takes the stamps as they are now.
pub type Look = Arc<dyn Fn() -> Stamps + Send + Sync>;

#[derive(Default)]
struct Seen {
    last: u64,
    /// Each thing's stamp and the number of its last change.
    things: HashMap<Thing, (u64, u64)>,
    looked: Option<Instant>,
    looking: bool,
}

pub struct ChangeBoard {
    /// Marks of an earlier run of Hearth mean nothing in this one.
    run: String,
    seen: Mutex<Seen>,
    looked: Condvar,
}

impl ChangeBoard {
    pub fn new(run: String) -> ChangeBoard {
        ChangeBoard { run, seen: Mutex::new(Seen::default()), looked: Condvar::new() }
    }

    /// Waits until something changed after `since`, at most until `until`, even when nothing was seen by then. A mark this
    /// board did not give is answered at once: read everything again. `ended` is asked while waiting; its answer ends
    /// the wait.
    pub fn wait<E>(self: &Arc<Self>, since: Option<&str>, until: Instant, look: &Look, ended: impl Fn() -> Option<E>) -> Result<Value, E> {
        loop {
            if let Some(e) = ended() {
                return Err(e);
            }
            self.look_when_due(look);
            let seen = self.lock();
            let left = until.saturating_duration_since(Instant::now());
            if seen.last > 0 || left.is_zero() {
                let Some(from) = since.and_then(|m| self.number_of(m)).filter(|n| *n <= seen.last) else {
                    let mut read = vec!["sessions", "anvil"];
                    read.extend(seen.things.contains_key(&Thing::Addresses).then_some("addresses"));
                    return Ok(json!({"mark": self.mark(seen.last), "read": read, "fresh": true}));
                };
                if seen.last > from || left.is_zero() {
                    return Ok(json!({"mark": self.mark(seen.last), "read": changed_after(&seen, from)}));
                }
            }
            drop(self.looked.wait_timeout(seen, left.min(CHECK_EVERY)));
        }
    }

    fn lock(&self) -> MutexGuard<'_, Seen> {
        self.seen.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn look_when_due(self: &Arc<Self>, look: &Look) {
        /// The next look may begin once this is dropped, however this one ends.
        struct Looking(Arc<ChangeBoard>);
        impl Drop for Looking {
            fn drop(&mut self) {
                self.0.lock().looking = false;
                self.0.looked.notify_all();
            }
        }
        {
            let mut seen = self.lock();
            if seen.looking || seen.looked.is_some_and(|t| t.elapsed() < LOOK_EVERY) {
                return;
            }
            (seen.looking, seen.looked) = (true, Some(Instant::now()));
        }
        let (looking, look) = (Looking(Arc::clone(self)), Arc::clone(look));
        // A failed start drops it all, and the look with it: the next one is due in a second.
        let _ = std::thread::Builder::new().name("hearth-gateway-look".into()).spawn(move || {
            let now = look();
            looking.0.lock().take(now);
        });
    }

    fn mark(&self, n: u64) -> String {
        format!("{}-{n}", self.run)
    }

    fn number_of(&self, mark: &str) -> Option<u64> {
        mark.strip_prefix(self.run.as_str())?.strip_prefix('-')?.parse().ok()
    }
}

impl Seen {
    fn take(&mut self, now: Stamps) {
        let next = self.last + 1;
        // What is gone is not named again: the list of sessions changed with it.
        self.things.retain(|t, _| now.contains_key(t));
        for (thing, stamp) in now {
            let known = self.things.entry(thing).or_insert((stamp, 0));
            if known.0 != stamp || known.1 == 0 {
                *known = (stamp, next);
                self.last = next;
            }
        }
    }
}

fn changed_after(seen: &Seen, from: u64) -> Vec<&str> {
    let mut things: Vec<&Thing> = seen.things.iter().filter(|(_, (_, n))| *n > from).map(|(t, _)| t).collect();
    things.sort();
    things
        .into_iter()
        .map(|t| match t {
            Thing::Sessions => "sessions",
            Thing::Anvil => "anvil",
            Thing::Addresses => "addresses",
            Thing::Session(id) => id.as_str(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn stamps(list: u64, a: u64) -> Stamps {
        HashMap::from([(Thing::Sessions, list), (Thing::Anvil, 1), (Thing::Session("a".into()), a)])
    }

    fn same() -> Look {
        Arc::new(|| stamps(1, 1))
    }

    fn never() -> Option<()> {
        None
    }

    fn soon(ms: u64) -> Instant {
        Instant::now() + Duration::from_millis(ms)
    }

    #[test]
    fn an_unknown_mark_is_answered_at_once_and_a_known_one_waits() {
        let board = Arc::new(ChangeBoard::new("r1".into()));
        for odd in [None, Some(""), Some("r0-1"), Some("r1-9"), Some("r1-x"), Some("r1--1"), Some("r1")] {
            let v = board.wait(odd, soon(5_000), &same(), never).unwrap();
            assert_eq!(v, json!({"mark": "r1-1", "read": ["sessions", "anvil"], "fresh": true}), "{odd:?}");
        }
        let t = Instant::now();
        let v = board.wait(Some("r1-1"), soon(300), &same(), never).unwrap();
        assert_eq!(v, json!({"mark": "r1-1", "read": []}));
        assert!(t.elapsed() >= Duration::from_millis(300));
    }

    #[test]
    fn a_change_ends_every_wait_and_names_what_to_read() {
        let board = Arc::new(ChangeBoard::new("r".into()));
        let a = Arc::new(AtomicU64::new(1));
        let look: Look = {
            let a = Arc::clone(&a);
            Arc::new(move || stamps(1, a.load(Ordering::SeqCst)))
        };
        let wait = |mark: Option<&str>| board.wait(mark, soon(8_000), &look, never).unwrap();
        assert_eq!(wait(None)["mark"], "r-1");
        std::thread::scope(|s| {
            let waits: Vec<_> = (0..3).map(|_| s.spawn(|| wait(Some("r-1")))).collect();
            std::thread::sleep(Duration::from_millis(100));
            a.store(2, Ordering::SeqCst);
            for w in waits {
                assert_eq!(w.join().unwrap(), json!({"mark": "r-2", "read": ["a"]}));
            }
        });
    }

    #[test]
    fn a_session_that_is_gone_is_never_named() {
        let mut seen = Seen::default();
        seen.take(stamps(1, 1));
        seen.take(stamps(1, 2));
        assert_eq!((seen.last, changed_after(&seen, 1)), (2, vec!["a"]));
        seen.take(HashMap::from([(Thing::Sessions, 2), (Thing::Anvil, 1)]));
        assert_eq!((seen.last, changed_after(&seen, 1)), (3, vec!["sessions"]));
        seen.take(HashMap::from([(Thing::Sessions, 2), (Thing::Anvil, 1)]));
        assert_eq!(seen.last, 3, "nothing changed");
    }

    #[test]
    fn whoever_ends_a_wait_ends_it_soon() {
        let board = Arc::new(ChangeBoard::new("r".into()));
        board.wait(None, soon(5_000), &same(), never).unwrap();
        let t = Instant::now();
        let got = board.wait(Some("r-1"), soon(20_000), &same(), || (t.elapsed() > Duration::from_millis(200)).then_some("removed"));
        assert_eq!(got, Err("removed"));
        assert!(t.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn a_first_look_that_does_not_end_holds_up_nobody_past_the_time() {
        let board = Arc::new(ChangeBoard::new("r".into()));
        let (free, stuck) = std::sync::mpsc::channel::<()>();
        let stuck = Mutex::new(stuck);
        let look: Look = Arc::new(move || {
            let _ = stuck.lock().unwrap().recv();
            stamps(1, 1)
        });
        let t = Instant::now();
        let first = board.wait(None, soon(200), &look, never).unwrap();
        assert_eq!(first, json!({"mark": "r-0", "read": ["sessions", "anvil"], "fresh": true}));
        assert_eq!(board.wait(Some("r-0"), soon(200), &look, never).unwrap(), json!({"mark": "r-0", "read": []}));
        assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
        // It ends after all: the mark still tells what there is.
        free.send(()).unwrap();
        assert_eq!(board.wait(Some("r-0"), soon(5_000), &look, never).unwrap(), json!({"mark": "r-1", "read": ["sessions", "anvil", "a"]}));
    }

    #[test]
    fn a_look_that_fails_is_made_again() {
        let board = Arc::new(ChangeBoard::new("r".into()));
        let tries = Arc::new(AtomicU64::new(0));
        let look: Look = {
            let tries = Arc::clone(&tries);
            Arc::new(move || if tries.fetch_add(1, Ordering::SeqCst) == 0 { panic!("a made-up failure") } else { stamps(1, 1) })
        };
        assert_eq!(board.wait(None, soon(8_000), &look, never).unwrap()["mark"], "r-1");
        assert_eq!(tries.load(Ordering::SeqCst), 2);
    }
}
