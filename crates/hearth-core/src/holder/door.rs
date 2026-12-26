//! Where a holder takes orders: loopback, one line in, one line out, with a secret kept in the run's folder.

use super::{note, Log, Noted, Order, DOOR};
use crate::loopback::{Room, Until};
use crate::os::{random_token, same_secret};
use crate::run_control::RunControl;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Longer than the longest message a turn takes, written as JSON.
const MAX_LINE: u64 = 256 * 1024;
const CONNECT_WITHIN: Duration = Duration::from_millis(500);
const REPLY_WITHIN: Duration = Duration::from_secs(2);
/// Orders taken at once: a window, a phone and what else may ask, with room to spare.
const AT_ONCE: usize = 16;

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

pub(super) fn open(dir: &Path, log: Arc<Mutex<Log>>, control: RunControl) -> Result<(), String> {
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| format!("listen: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let pid = std::process::id();
    let door = Door { port, token: random_token()?, pid, started: crate::os::process_started_filetime(pid) };
    let text = serde_json::to_string(&door).map_err(|e| e.to_string())?;
    // Whole or not at all: a window reads it the moment it is there.
    let tmp = dir.join("door.tmp");
    std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, dir.join(DOOR))).map_err(|e| format!("write where it listens: {e}"))?;
    std::thread::spawn(move || {
        let room = Room::new(AT_ONCE);
        for stream in listener.incoming().flatten() {
            let Some(place) = room.enter() else { continue };
            let (log, control, token) = (Arc::clone(&log), control.clone(), door.token.clone());
            // Without a thread for it the order is lost, not the turn.
            let _ = std::thread::Builder::new().spawn(move || {
                let _place = place;
                take_order(stream, &token, &log, &control)
            });
        }
    });
    Ok(())
}

fn take_order(mut stream: TcpStream, token: &str, log: &Mutex<Log>, control: &RunControl) -> Option<()> {
    let caller = Until { stream: stream.try_clone().ok()?, end: Some(Instant::now() + REPLY_WITHIN) };
    let mut line = String::new();
    BufReader::new(caller.take(MAX_LINE)).read_line(&mut line).ok()?;
    stream.set_write_timeout(Some(REPLY_WITHIN)).ok()?;
    let asked: Envelope = serde_json::from_str(line.trim()).ok()?;
    let done = same_secret(&asked.token, token) && carry_out(asked.order, log, control);
    writeln!(stream, "{done}").ok()
}

fn carry_out(order: Order, log: &Mutex<Log>, control: &RunControl) -> bool {
    match order {
        Order::Stop => {
            note(log, &Noted::StopAsked);
            control.stop();
            true
        }
        Order::Say { id, text } => {
            // Held until its line is written, so that it stands before the line that says it was read.
            let mut log = log.lock().unwrap_or_else(|p| p.into_inner());
            let sent = control.say(&id, &text);
            if sent {
                log.note(&Noted::Said { id, text, at: Utc::now() });
            }
            sent
        }
        Order::Answer { ask, reply } => {
            let mut log = log.lock().unwrap_or_else(|p| p.into_inner());
            // Taken out first: two windows, or two clicks, answer it once.
            let Some(at) = log.asks.iter().position(|(a, _)| a.id == ask) else { return false };
            let sent = control.answer(&log.asks[at].0, &reply);
            log.note(&Noted::Answered(ask));
            sent
        }
    }
}

/// Gives `order` to the holder of `dir`; `None` when nobody took it.
pub(super) fn tell(dir: &Path, order: Order) -> Option<bool> {
    let door = Door::read(dir)?;
    let mut stream = TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], door.port)), CONNECT_WITHIN).ok()?;
    stream.set_read_timeout(Some(REPLY_WITHIN)).ok()?;
    stream.set_write_timeout(Some(REPLY_WITHIN)).ok()?;
    let line = serde_json::to_string(&Envelope { token: door.token, order }).ok()?;
    writeln!(stream, "{line}").ok()?;
    let mut reply = String::new();
    BufReader::new(stream.take(16)).read_line(&mut reply).ok()?;
    reply.trim().parse().ok()
}
