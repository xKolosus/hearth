//! How much of the gateway one caller may take. Behind a tunnel everybody comes from this PC's own address, so an
//! address alone decides nothing there, and a header that names another address is never believed. The rule that keeps
//! a stranger from locking out a phone: whoever has not shown a token yet gives way to whoever comes next.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard};

/// Connections that have not shown a token.
const MAX_STRANGERS: usize = 32;
const MAX_STRANGERS_PER_ADDRESS: usize = 4;
/// Requests of one phone at a time, those that wait for a change apart.
const MAX_PER_PHONE: usize = 4;
pub const MAX_WAITS_PER_PHONE: usize = 2;
const MAX_WAITS: usize = 16;

/// Where a connection comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Origin {
    ip: IpAddr,
    shared: bool,
}

impl Origin {
    /// `ours` is the address the connection arrived at. Whoever comes from this PC itself, by loopback or by that same
    /// address, can be a tunnel program with many callers behind it.
    pub fn new(peer: IpAddr, ours: IpAddr) -> Origin {
        let ip = peer.to_canonical();
        Origin { ip, shared: ip.is_loopback() || ip == ours.to_canonical() }
    }

    /// The address, when it stands for one caller. `None` when many may share it.
    pub fn one_caller(self) -> Option<IpAddr> {
        (!self.shared).then_some(self.ip)
    }
}

type Close = Box<dyn FnOnce() + Send>;

struct Stranger {
    id: u64,
    from: Origin,
    close: Close,
}

#[derive(Default)]
struct Places {
    last_id: u64,
    /// Oldest first.
    strangers: Vec<Stranger>,
    phones: HashMap<String, usize>,
    /// Oldest first, for each phone.
    waits: HashMap<String, Vec<u64>>,
}

/// Every open connection's place.
#[derive(Default)]
pub struct Gate {
    places: Mutex<Places>,
}

enum Place {
    Stranger,
    Phone(String),
    Waiting(String),
}

/// One connection. Its place is free again when this is dropped, however the request ends.
pub struct Guest {
    gate: Arc<Gate>,
    id: u64,
    pub from: Origin,
    place: Place,
}

impl Gate {
    /// A new connection. When there is no room the oldest stranger's is closed: a phone shows its token within
    /// milliseconds, so only those who hold a connection open lose it.
    pub fn arrive(self: &Arc<Self>, from: Origin, close: Close) -> Guest {
        let mut p = self.lock();
        let from_here = p.strangers.iter().filter(|s| s.from == from).count();
        let out = if from.one_caller().is_some() && from_here >= MAX_STRANGERS_PER_ADDRESS {
            p.strangers.iter().position(|s| s.from == from)
        } else {
            (p.strangers.len() >= MAX_STRANGERS).then_some(0)
        };
        let out = out.map(|n| p.strangers.remove(n));
        p.last_id += 1;
        let id = p.last_id;
        p.strangers.push(Stranger { id, from, close });
        drop(p);
        if let Some(old) = out {
            (old.close)();
        }
        Guest { gate: Arc::clone(self), id, from, place: Place::Stranger }
    }

    fn lock(&self) -> MutexGuard<'_, Places> {
        self.places.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Guest {
    /// The connection showed the token of `phone`. False: that phone has too many requests open.
    pub fn is_phone(&mut self, phone: &str) -> bool {
        let gate = Arc::clone(&self.gate);
        let mut p = gate.lock();
        let open = p.phones.entry(phone.to_string()).or_insert(0);
        if *open >= MAX_PER_PHONE {
            return false;
        }
        *open += 1;
        self.leave(&mut p);
        self.place = Place::Phone(phone.to_string());
        true
    }

    /// Moves a phone's request among those that wait. The phone's oldest wait ends when it has too many: a phone that
    /// lost its connection asks again long before the lost request ends. False: too many wait in all.
    pub fn waits(&mut self) -> bool {
        let Place::Phone(phone) = &self.place else { return false };
        let phone = phone.clone();
        let gate = Arc::clone(&self.gate);
        let mut p = gate.lock();
        let all: usize = p.waits.values().map(Vec::len).sum();
        let mine = p.waits.entry(phone.clone()).or_default();
        if mine.len() >= MAX_WAITS_PER_PHONE {
            mine.remove(0);
        } else if all >= MAX_WAITS {
            return false;
        }
        mine.push(self.id);
        self.leave(&mut p);
        self.place = Place::Waiting(phone);
        true
    }

    pub fn is_known(&self) -> bool {
        !matches!(self.place, Place::Stranger)
    }

    /// Whether a waiting request still has its place.
    pub fn may_wait_on(&self) -> bool {
        match &self.place {
            Place::Waiting(phone) => self.gate.lock().waits.get(phone).is_some_and(|w| w.contains(&self.id)),
            _ => false,
        }
    }

    fn leave(&self, p: &mut Places) {
        match &self.place {
            Place::Stranger => p.strangers.retain(|s| s.id != self.id),
            Place::Phone(phone) => {
                if let Some(n) = p.phones.get_mut(phone) {
                    *n = n.saturating_sub(1);
                }
                p.phones.retain(|_, n| *n > 0);
            }
            Place::Waiting(phone) => {
                if let Some(w) = p.waits.get_mut(phone) {
                    w.retain(|id| *id != self.id);
                }
                p.waits.retain(|_, w| !w.is_empty());
            }
        }
    }
}

impl Drop for Guest {
    fn drop(&mut self) {
        let gate = Arc::clone(&self.gate);
        self.leave(&mut gate.lock());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const OURS: &str = "192.168.1.2";

    fn origin(peer: &str) -> Origin {
        Origin::new(peer.parse().unwrap(), OURS.parse().unwrap())
    }

    /// Arrives, and counts in `closed` when the connection is closed to make room.
    fn come(gate: &Arc<Gate>, from: &str, closed: &Arc<AtomicUsize>) -> Guest {
        let closed = Arc::clone(closed);
        gate.arrive(origin(from), Box::new(move || {
            closed.fetch_add(1, Ordering::SeqCst);
        }))
    }

    #[test]
    fn an_address_of_this_pc_never_stands_for_one_caller() {
        for shared in ["127.0.0.1", "::1", "::ffff:127.0.0.1", OURS, "::ffff:192.168.1.2"] {
            assert_eq!(origin(shared).one_caller(), None, "{shared}");
        }
        assert_eq!(origin("::ffff:192.168.1.3").one_caller(), Some("192.168.1.3".parse().unwrap()));
        let (gate, closed) = (Arc::new(Gate::default()), Arc::new(AtomicUsize::new(0)));
        let crowd: Vec<Guest> = (0..MAX_STRANGERS).map(|_| come(&gate, OURS, &closed)).collect();
        assert_eq!((crowd.len(), closed.load(Ordering::SeqCst)), (MAX_STRANGERS, 0), "a tunnel holds more than four");
    }

    #[test]
    fn a_crowd_of_strangers_gives_way_and_a_phone_keeps_its_place() {
        let (gate, closed) = (Arc::new(Gate::default()), Arc::new(AtomicUsize::new(0)));
        let mut phone = come(&gate, "127.0.0.1", &closed);
        assert!(phone.is_phone("p"));
        let crowd: Vec<Guest> = (0..MAX_STRANGERS * 3).map(|_| come(&gate, "127.0.0.1", &closed)).collect();
        assert_eq!(closed.load(Ordering::SeqCst), MAX_STRANGERS * 2, "the oldest ones only");
        assert!(come(&gate, "::ffff:127.0.0.1", &closed).is_phone("p"), "there is always room for a phone");
        drop(crowd);
        assert!(gate.lock().strangers.is_empty());
    }

    #[test]
    fn one_address_on_the_network_holds_four_and_its_own_oldest_gives_way() {
        let (gate, closed) = (Arc::new(Gate::default()), Arc::new(AtomicUsize::new(0)));
        let other = come(&gate, "192.168.1.9", &closed);
        let many: Vec<Guest> = (0..6).map(|_| come(&gate, "192.168.1.5", &closed)).collect();
        assert_eq!(closed.load(Ordering::SeqCst), 2);
        let left: Vec<u64> = gate.lock().strangers.iter().map(|s| s.id).collect();
        assert!(left.contains(&other.id) && !left.contains(&many[0].id) && left.len() == 5);
    }

    #[test]
    fn a_phone_has_its_own_limits_and_its_newest_waits_win() {
        let (gate, closed) = (Arc::new(Gate::default()), Arc::new(AtomicUsize::new(0)));
        let phone = |key: &str| {
            let mut g = come(&gate, "127.0.0.1", &closed);
            let got_in = g.is_phone(key);
            (g, got_in)
        };
        let mut waits: Vec<Guest> = (0..MAX_WAITS_PER_PHONE + 1).map(|_| phone("a").0).collect();
        assert!(waits.iter_mut().all(Guest::waits));
        assert_eq!(waits.iter().map(Guest::may_wait_on).collect::<Vec<_>>(), [false, true, true]);
        let normal: Vec<_> = (0..MAX_PER_PHONE).map(|_| phone("a")).collect();
        assert!(normal.iter().all(|(_, got_in)| *got_in), "waiting takes none of the normal places");
        assert!(!phone("a").1 && phone("b").1, "full for this phone only");
        drop(normal);
        assert!(phone("a").1);
        drop(waits);
        assert!(gate.lock().waits.is_empty() && gate.lock().phones.is_empty() && gate.lock().strangers.is_empty());
    }

    #[test]
    fn all_waits_together_have_a_limit() {
        let (gate, closed) = (Arc::new(Gate::default()), Arc::new(AtomicUsize::new(0)));
        let mut held = Vec::new();
        for n in 0..MAX_WAITS + 1 {
            let mut g = come(&gate, "127.0.0.1", &closed);
            assert!(!g.waits(), "a stranger never waits");
            assert!(g.is_phone(&format!("p{n}")));
            assert_eq!(g.waits(), n < MAX_WAITS);
            held.push(g);
        }
    }
}
