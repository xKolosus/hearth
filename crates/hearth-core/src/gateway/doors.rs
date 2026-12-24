//! Where the gateway listens: one door for each address, opened and closed while it runs. One thread waits at all of
//! them, and each connection gets a thread of its own, up to a limit.

use super::answers::Gateway;
use super::certificate::Certificate;
use super::http::handle;
use super::limits::Origin;
use crate::os::{listen_alone, wait_for_connection};
use rustls::ServerConfig;
use std::io::{self, ErrorKind};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};

/// Connections answered at once, whoever they are from. The limits for strangers and phones (`limits`) come first; past
/// this one, new connections wait in the system's own line.
pub(super) const MAX_THREADS: usize = 96;
/// How long the doors are left alone when that many are answered.
const WAIT_FOR_ROOM: Duration = Duration::from_millis(250);
/// The pause after a door said that somebody is there and nobody was: whatever Windows says of an address that this PC
/// lost, the loop does not run hot.
const NOBODY_THERE: Duration = Duration::from_millis(20);
/// Taken from one door before the others have their turn.
const IN_ONE_GO: usize = 16;

pub(super) struct Doors {
    gw: Arc<Gateway>,
    tls: Option<Arc<ServerConfig>>,
    port: u16,
    open: Vec<Door>,
    threads: Arc<Threads>,
}

struct Door {
    /// As it was asked for.
    ip: IpAddr,
    at: SocketAddr,
    listener: TcpListener,
    is_closed: Arc<AtomicBool>,
    /// The connections that came in by it. Each lives as long as its thread.
    inside: RefCell<Vec<Weak<TcpStream>>>,
}

/// Whoever came in by it goes with it: the network it was on may no longer be one to trust.
impl Drop for Door {
    fn drop(&mut self) {
        self.is_closed.store(true, Ordering::SeqCst);
        for connection in self.inside.borrow().iter().filter_map(Weak::upgrade) {
            let _ = connection.shutdown(Shutdown::Both);
        }
    }
}

impl Doors {
    /// None is open yet. Without a certificate they can only be on this PC's own address.
    pub(super) fn new(gw: Arc<Gateway>, certificate: Option<&Certificate>, port: u16) -> Doors {
        Doors { gw, tls: certificate.map(|c| Arc::clone(&c.tls)), port, open: Vec::new(), threads: Arc::default() }
    }

    /// Leaves a door open at each of `wanted` and at no other address; the connections of a door that closes end with it.
    /// Gives back those that did not open; they are tried again the next time.
    pub(super) fn keep(&mut self, wanted: &[IpAddr]) -> Vec<(IpAddr, io::Error)> {
        self.open.retain(|d| wanted.contains(&d.ip));
        let missing: Vec<IpAddr> = wanted.iter().copied().filter(|ip| self.open.iter().all(|d| d.ip != *ip)).collect();
        missing.into_iter().filter_map(|ip| self.open_at(ip).err().map(|e| (ip, e))).collect()
    }

    fn open_at(&mut self, ip: IpAddr) -> io::Result<()> {
        // Whoever can read the network would read the token and every text.
        if self.tls.is_none() && !ip.is_loopback() {
            return Err(io::Error::other(format!("{ip} is not this PC's own address, and the connection is not encrypted")));
        }
        let listener = listen_alone(SocketAddr::new(ip, self.port))?;
        listener.set_nonblocking(true)?;
        self.open.push(Door { ip, at: listener.local_addr()?, listener, is_closed: Arc::default(), inside: RefCell::default() });
        Ok(())
    }

    /// Where it listens now.
    pub(super) fn at(&self) -> Vec<SocketAddr> {
        self.open.iter().map(|d| d.at).collect()
    }

    /// Lets in whoever comes, until `until`.
    pub(super) fn let_in(&self, until: Instant) {
        loop {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            if self.threads.wait_for_room(left.min(WAIT_FOR_ROOM)) && wait_for_connection(self.open.iter().map(|d| &d.listener), left) {
                let taken: usize = self.open.iter().map(|d| self.take_from(d)).sum();
                if taken == 0 {
                    std::thread::sleep(NOBODY_THERE);
                }
            }
        }
    }

    /// How many came in.
    fn take_from(&self, door: &Door) -> usize {
        for taken in 0..IN_ONE_GO {
            // Counted before the connection is taken: without room it stays in line.
            let Some(place) = Threads::enter(&self.threads) else { return taken };
            match door.listener.accept() {
                Ok((stream, peer)) => self.receive(stream, peer.ip(), door, place),
                Err(e) if e.kind() == ErrorKind::WouldBlock => return taken,
                // Somebody who left before the door was opened, or a lasting trouble. The others have their turn first.
                Err(_) => {
                    std::thread::sleep(NOBODY_THERE);
                    return taken;
                }
            }
        }
        IN_ONE_GO
    }

    /// Gives a new connection its place and its thread. Without a second handle to close it by, it is dropped.
    fn receive(&self, stream: TcpStream, peer: IpAddr, door: &Door, place: ThreadPlace) {
        let from = Origin::new(peer, door.ip);
        if !self.gw.gate.may_come(from) {
            return;
        }
        // On Windows a connection starts out as its door is: not blocking.
        let (Ok(()), Ok(other)) = (stream.set_nonblocking(false), stream.try_clone()) else { return };
        let other = Arc::new(other);
        let mut inside = door.inside.borrow_mut();
        inside.retain(|c| c.strong_count() > 0);
        inside.push(Arc::downgrade(&other));
        let same = Arc::clone(&other);
        let close = Box::new(move || {
            let _ = same.shutdown(Shutdown::Both);
        });
        let mut guest = self.gw.gate.arrive(from, close);
        guest.came_by(Arc::clone(&door.is_closed));
        let (gw, tls) = (Arc::clone(&self.gw), self.tls.clone());
        // A failed start drops all of it, and with it the places and the connection.
        let _ = std::thread::Builder::new().name("hearth-gateway-answer".into()).spawn(move || {
            let _until_done = (place, other);
            handle(&gw, stream, tls, guest);
        });
    }
}

/// How many connections are answered now.
#[derive(Default)]
struct Threads {
    live: Mutex<usize>,
    fewer: Condvar,
}

/// One of them, until it is dropped.
struct ThreadPlace(Arc<Threads>);

impl Threads {
    fn enter(this: &Arc<Threads>) -> Option<ThreadPlace> {
        let mut live = this.live.lock().unwrap_or_else(PoisonError::into_inner);
        if *live >= MAX_THREADS {
            return None;
        }
        *live += 1;
        Some(ThreadPlace(Arc::clone(this)))
    }

    /// False when there is none after `for_at_most`.
    fn wait_for_room(&self, for_at_most: Duration) -> bool {
        let live = self.live.lock().unwrap_or_else(PoisonError::into_inner);
        let (live, _) = self.fewer.wait_timeout_while(live, for_at_most, |n| *n >= MAX_THREADS).unwrap_or_else(PoisonError::into_inner);
        *live < MAX_THREADS
    }
}

impl Drop for ThreadPlace {
    fn drop(&mut self) {
        *self.0.live.lock().unwrap_or_else(PoisonError::into_inner) -= 1;
        self.0.fewer.notify_all();
    }
}

/// Opens one door on a thread that never closes it, for the tests; returns where it is.
#[cfg(test)]
pub(super) fn start(addr: SocketAddr, gw: Arc<Gateway>, certificate: Option<&Certificate>) -> Result<SocketAddr, String> {
    let mut doors = Doors::new(gw, certificate, addr.port());
    if let Some((_, e)) = doors.keep(&[addr.ip()]).pop() {
        return Err(e.to_string());
    }
    let at = doors.at()[0];
    std::thread::spawn(move || loop {
        doors.let_in(Instant::now() + Duration::from_secs(60));
    });
    Ok(at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn past_the_limit_nobody_new_is_taken_until_one_is_done() {
        let threads = Arc::new(Threads::default());
        let mut all: Vec<ThreadPlace> = std::iter::from_fn(|| Threads::enter(&threads)).take(MAX_THREADS + 1).collect();
        assert_eq!(all.len(), MAX_THREADS);
        assert!(!threads.wait_for_room(Duration::from_millis(30)));
        std::thread::scope(|scope| {
            let waits = scope.spawn(|| threads.wait_for_room(Duration::from_secs(10)));
            std::thread::sleep(Duration::from_millis(50));
            all.pop();
            assert!(waits.join().unwrap());
        });
        assert!(Threads::enter(&threads).is_some());
    }
}
