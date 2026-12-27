//! Where a holder takes orders: loopback, one line in, one line out, with a secret kept in the folder it is for. A turn has
//! one, and a program that waits for the next turn has another with a secret of its own; each carries out its own orders
//! only.

use super::{Order, DOOR};
use crate::loopback::{Room, Until};
use crate::os::{random_token, same_secret};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Longer than the longest message a turn takes, written as JSON.
const MAX_LINE: u64 = 256 * 1024;
const CONNECT_WITHIN: Duration = Duration::from_millis(500);
const REPLY_WITHIN: Duration = Duration::from_secs(2);
/// Orders taken at once: a window, a phone and what else may ask, with room to spare.
const AT_ONCE: usize = 16;
/// How long a door that closes waits for the replies it owes.
const LAST_REPLIES_WITHIN: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Door {
    port: u16,
    token: String,
    pub(super) pid: u32,
    pub(super) started: Option<u64>,
}

impl Door {
    pub(super) fn read(dir: &Path) -> Option<Door> {
        serde_json::from_str(&std::fs::read_to_string(dir.join(DOOR)).ok()?).ok()
    }
}

#[derive(Serialize, Deserialize)]
struct Envelope {
    token: String,
    order: Order,
}

/// A door that takes orders. Dropped, it closes, once those it has taken have their replies.
pub(super) struct Open {
    port: u16,
    closed: Arc<AtomicBool>,
    answering: Arc<AtomicUsize>,
}

/// One order being answered.
struct Answering(Arc<AtomicUsize>);

impl Answering {
    fn new(count: &Arc<AtomicUsize>) -> Answering {
        count.fetch_add(1, Ordering::SeqCst);
        Answering(Arc::clone(count))
    }
}

impl Drop for Answering {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Opens one for `dir`. `carry_out` gets every order that came with the secret and says whether it was done.
pub(super) fn open(dir: &Path, carry_out: impl Fn(Order) -> bool + Send + Sync + 'static) -> Result<Open, String> {
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| format!("listen: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let pid = std::process::id();
    let door = Door { port, token: random_token()?, pid, started: crate::os::process_started_filetime(pid) };
    let text = serde_json::to_string(&door).map_err(|e| e.to_string())?;
    // Whole or not at all: a window reads it the moment it is there.
    let tmp = dir.join("door.tmp");
    std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, dir.join(DOOR))).map_err(|e| format!("write where it listens: {e}"))?;
    let open = Open { port, closed: Arc::default(), answering: Arc::default() };
    let (closed, answering, carry_out) = (Arc::clone(&open.closed), Arc::clone(&open.answering), Arc::new(carry_out));
    std::thread::spawn(move || {
        let room = Room::new(AT_ONCE);
        for stream in listener.incoming().flatten() {
            if closed.load(Ordering::SeqCst) {
                return;
            }
            let Some(place) = room.enter() else { continue };
            let (carry_out, token, answering) = (Arc::clone(&carry_out), door.token.clone(), Arc::clone(&answering));
            // Without a thread for it the order is lost, not the turn.
            let _ = std::thread::Builder::new().spawn(move || {
                let _place = place;
                take_order(stream, &token, &answering, &*carry_out)
            });
        }
    });
    Ok(open)
}

impl Drop for Open {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::SeqCst);
        // Wakes the thread that listens, which then goes.
        let _ = TcpStream::connect_timeout(&at(self.port), CONNECT_WITHIN);
        let until = Instant::now() + LAST_REPLIES_WITHIN;
        while self.answering.load(Ordering::SeqCst) > 0 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

fn take_order(mut stream: TcpStream, token: &str, answering: &Arc<AtomicUsize>, carry_out: &dyn Fn(Order) -> bool) -> Option<()> {
    let caller = Until { stream: stream.try_clone().ok()?, end: Some(Instant::now() + REPLY_WITHIN) };
    let mut line = String::new();
    BufReader::new(caller.take(MAX_LINE)).read_line(&mut line).ok()?;
    stream.set_write_timeout(Some(REPLY_WITHIN)).ok()?;
    let asked: Envelope = serde_json::from_str(line.trim()).ok()?;
    if !same_secret(&asked.token, token) {
        return writeln!(stream, "false").ok();
    }
    let _answering = Answering::new(answering);
    let done = carry_out(asked.order);
    writeln!(stream, "{done}").ok()
}

fn at(port: u16) -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], port))
}

/// Gives `order` to the holder of `dir`; `None` when nobody took it.
pub(super) fn tell(dir: &Path, order: Order) -> Option<bool> {
    tell_within(dir, order, REPLY_WITHIN)
}

/// The same for one that may take `within` to carry it out.
pub(super) fn tell_within(dir: &Path, order: Order, within: Duration) -> Option<bool> {
    let door = Door::read(dir)?;
    let mut stream = TcpStream::connect_timeout(&at(door.port), CONNECT_WITHIN).ok()?;
    stream.set_read_timeout(Some(within)).ok()?;
    stream.set_write_timeout(Some(REPLY_WITHIN)).ok()?;
    let line = serde_json::to_string(&Envelope { token: door.token, order }).ok()?;
    writeln!(stream, "{line}").ok()?;
    let mut reply = String::new();
    BufReader::new(stream.take(16)).read_line(&mut reply).ok()?;
    reply.trim().parse().ok()
}
