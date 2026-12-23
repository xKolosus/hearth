//! What changed since a phone last looked. Each thing a phone can read has a stamp; a stamp that differs from the one
//! seen before gives that thing a new number. A mark is the highest number the phone knows. Nobody looks while nobody
//! waits: the waiting requests themselves look, one of them at a time, and no lock is held between two looks.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// How long a request may wait for a change.
pub const LONGEST_WAIT: Duration = Duration::from_secs(25);
/// Two looks at the sessions and the queue are at least this far apart.
const LOOK_EVERY: Duration = Duration::from_secs(1);
/// How soon a waiting request notices that its phone was removed.
const CHECK_EVERY: Duration = Duration::from_millis(250);

/// Something a phone can read again.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Thing {
    /// The list of sessions.
    Sessions,
    Anvil,
    /// One conversation, by its session's id.
    Session(String),
}

/// A number for each thing's state: another number means that it changed.
pub type Stamps = HashMap<Thing, u64>;

#[derive(Default)]
struct Seen {
    last: u64,
    /// Each thing's stamp and the number of its last change.
    things: HashMap<Thing, (u64, u64)>,
    looked: Option<Instant>,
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

    /// Waits until something changed after `since`, at most until `until`. A mark this board did not give is answered
    /// at once: read everything again. `ended` is asked while waiting; its answer ends the wait.
    pub fn wait<E>(
        &self,
        since: Option<&str>,
        until: Instant,
        look: impl Fn() -> Stamps,
        ended: impl Fn() -> Option<E>,
    ) -> Result<Value, E> {
        loop {
            if let Some(e) = ended() {
                return Err(e);
            }
            self.look_when_due(&look);
            let seen = self.lock();
            if seen.last > 0 {
                let Some(from) = since.and_then(|m| self.number_of(m)).filter(|n| *n <= seen.last) else {
                    return Ok(json!({"mark": self.mark(seen.last), "read": ["sessions", "anvil"], "fresh": true}));
                };
                if seen.last > from || Instant::now() >= until {
                    return Ok(json!({"mark": self.mark(seen.last), "read": changed_after(&seen, from)}));
                }
            }
            let _ = self.looked.wait_timeout(seen, CHECK_EVERY);
        }
    }

    fn lock(&self) -> MutexGuard<'_, Seen> {
        self.seen.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn look_when_due(&self, look: &impl Fn() -> Stamps) {
        {
            let mut seen = self.lock();
            if seen.looked.is_some_and(|t| t.elapsed() < LOOK_EVERY) {
                return;
            }
            // Taken before the look itself, so that the others do not look too.
            seen.looked = Some(Instant::now());
        }
        let now = look();
        self.lock().take(now);
        self.looked.notify_all();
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
            Thing::Session(id) => id.as_str(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;

    fn stamps(list: u64, a: u64) -> Stamps {
        HashMap::from([(Thing::Sessions, list), (Thing::Anvil, 1), (Thing::Session("a".into()), a)])
    }

    fn never() -> Option<()> {
        None
    }

    fn soon(ms: u64) -> Instant {
        Instant::now() + Duration::from_millis(ms)
    }

    #[test]
    fn an_unknown_mark_is_answered_at_once_and_a_known_one_waits() {
        let board = ChangeBoard::new("r1".into());
        for odd in [None, Some(""), Some("r0-1"), Some("r1-9"), Some("r1-x"), Some("r1--1"), Some("r1")] {
            let v = board.wait(odd, soon(5_000), || stamps(1, 1), never).unwrap();
            assert_eq!(v, json!({"mark": "r1-1", "read": ["sessions", "anvil"], "fresh": true}), "{odd:?}");
        }
        let t = Instant::now();
        let v = board.wait(Some("r1-1"), soon(300), || stamps(1, 1), never).unwrap();
        assert_eq!(v, json!({"mark": "r1-1", "read": []}));
        assert!(t.elapsed() >= Duration::from_millis(300));
    }

    #[test]
    fn a_change_ends_every_wait_and_names_what_to_read() {
        let board = Arc::new(ChangeBoard::new("r".into()));
        let a = Arc::new(AtomicU64::new(1));
        let wait = |mark: Option<&str>| {
            let a = Arc::clone(&a);
            board.wait(mark, soon(8_000), move || stamps(1, a.load(Ordering::SeqCst)), never).unwrap()
        };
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
        let board = ChangeBoard::new("r".into());
        board.wait(None, soon(0), || stamps(1, 1), never).unwrap();
        let t = Instant::now();
        let got = board.wait(Some("r-1"), soon(20_000), || stamps(1, 1), || (t.elapsed() > Duration::from_millis(200)).then_some("removed"));
        assert_eq!(got, Err("removed"));
        assert!(t.elapsed() < Duration::from_secs(2));
    }
}
