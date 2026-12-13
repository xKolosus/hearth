//! `hearth serve`: listens on loopback, checks each request's token, hands it to the one [`Service`], and ticks it
//! once a second. One instance per user: a second start finds the first and leaves.

use super::client::Client;
use super::endpoint::Endpoint;
use super::external_lock::{LockFile, LockSource};
use super::protocol::{Envelope, Request, Response};
use super::instance::claim_instance;
use super::scan::{self, ScanBoard};
use super::service::{Service, SystemRam};
use super::settings::AnvilSettings;
use crate::anvil::{Budget, Policy, Scheduler};
use crate::db::HearthDb;
use crate::os::{machine_totals, random_token, SystemProbe};
use crate::paths::HearthPaths;
use chrono::Utc;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Longest request line accepted (a message body is capped well below this).
const MAX_LINE: usize = 64 * 1024;

/// Runs until a client sends `shutdown`. Returns at once if another serve already answers.
/// Ticks run every second; a gap longer than this means the PC slept or serve stalled.
const PAUSE_SECS: i64 = 5;

pub fn serve(paths: &HearthPaths) -> Result<(), String> {
    if Client::connect(paths).is_ok() {
        return Err("hearth serve is already running (`hearth serve --stop` first to apply new settings)".into());
    }
    // Held until serve exits: a second serve started at the same moment stops here.
    let _instance = claim_instance(paths)?;
    let db = HearthDb::open(paths)?;
    let totals = machine_totals();
    let sched = Scheduler::new(Budget::for_machine(totals.cores, totals.ram_mb), Policy::default());
    let settings = AnvilSettings::load(paths);
    let board = scan::start(paths.clone(), settings.external_lock.clone());
    let lock: Option<Box<dyn LockSource>> =
        settings.external_lock.map(|p| Box::new(LockFile(p)) as Box<dyn LockSource>);
    let service = Arc::new(Mutex::new(Service::new(sched, db, Box::new(SystemProbe), Box::new(SystemRam), lock)?));

    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| format!("bind loopback: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let endpoint = Endpoint { port, token: random_token()?, pid: std::process::id() };
    endpoint.write(paths)?;

    let ticker = Arc::clone(&service);
    std::thread::spawn(move || {
        let mut last = Utc::now();
        loop {
            std::thread::sleep(Duration::from_secs(1));
            let now = Utc::now();
            if let Ok(mut s) = ticker.lock() {
                // A tick runs every second: a longer gap means the PC slept or serve stalled, and no holder could
                // heartbeat meanwhile.
                let lost = now - last;
                if lost > chrono::Duration::seconds(PAUSE_SECS) {
                    s.forgive_pause(lost);
                }
                s.tick(now);
            }
            last = now;
        }
    });

    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let service = Arc::clone(&service);
        let token = endpoint.token.clone();
        let paths = paths.clone();
        let ep = endpoint.clone();
        let board = Arc::clone(&board);
        std::thread::spawn(move || {
            if serve_connection(stream, &token, &service, &board) {
                ep.remove_if_mine(&paths);
                std::process::exit(0);
            }
        });
    }
    Ok(())
}

/// Answers one connection's requests; true when it asked serve to stop.
fn serve_connection(stream: TcpStream, token: &str, service: &Mutex<Service>, board: &ScanBoard) -> bool {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(300)));
    let Ok(mut writer) = stream.try_clone() else { return false };
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    loop {
        line.clear();
        match reader.by_ref().take(MAX_LINE as u64).read_line(&mut line) {
            Ok(0) | Err(_) => return false,
            Ok(_) => {}
        }
        let (resp, stop) = match serde_json::from_str::<Envelope>(line.trim()) {
            Err(e) => (Response::error(format!("bad request: {e}")), false),
            Ok(env) if !same_token(&env.token, token) => (Response::error("bad token"), false),
            Ok(Envelope { request: Request::Snapshot { after, wait_secs }, .. }) => {
                let published = board.wait_past(after, Duration::from_secs(u64::from(wait_secs)));
                (Response::Snapshot { published }, false)
            }
            Ok(env) => {
                let stop = env.request == Request::Shutdown;
                let resp = match service.lock() {
                    Ok(mut s) => s.handle(env.request, Utc::now()),
                    Err(_) => Response::error("serve is in a bad state; restart it"),
                };
                (resp, stop)
            }
        };
        let Ok(text) = serde_json::to_string(&resp) else { return false };
        if writeln!(writer, "{text}").and_then(|_| writer.flush()).is_err() {
            return false;
        }
        if stop {
            return true;
        }
    }
}

/// Compares tokens without stopping at the first difference.
fn same_token(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_must_match_exactly() {
        assert!(same_token("abc", "abc"));
        assert!(!same_token("abc", "abd"));
        assert!(!same_token("abc", "abcd"));
    }
}
