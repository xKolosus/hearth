//! `hearth serve`: listens on loopback, checks each request's token, hands it to the one [`Service`], and runs its
//! ticker (see `ticker`: every second while a slot is live, asleep otherwise). One instance per user: a second
//! start finds the first and leaves.

use super::client::Client;
use super::endpoint::Endpoint;
use super::external_lock::{LockFile, LockSource};
use super::gateway_keeper::GatewayKeeper;
use super::protocol::{Envelope, Request, Response};
use super::rules::RulesFile;
use super::instance::claim_instance;
use super::mail_waker;
use super::scan::{self, ScanBoard};
use super::service::{Service, SystemRam};
use super::settings::AnvilSettings;
use super::ticker::{self, Bell};
use crate::anvil::{Policy, Scheduler};
use crate::db::HearthDb;
use crate::loopback::{Place, Room, Until};
use crate::os::{machine_totals, random_token, same_secret, SystemProbe};
use crate::paths::HearthPaths;
use chrono::Utc;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Longest request line accepted (a message body is capped well below this).
const MAX_LINE: usize = 64 * 1024;
/// A caller shows the token within this, or is sent away. As many at once are waited for.
const SHOWS_TOKEN_WITHIN: Duration = Duration::from_secs(10);
const STRANGERS: usize = 64;
/// How long a caller that has shown it may be silent.
const SILENT: Duration = Duration::from_secs(300);

/// Runs until a client sends `shutdown`. Returns at once if another serve already answers.
pub fn serve(paths: &HearthPaths) -> Result<(), String> {
    if Client::connect(paths).is_ok() {
        return Err("hearth serve is already running (`hearth serve --stop` first to apply new settings)".into());
    }
    // Held until serve exits: a second serve started at the same moment stops here.
    let _instance = claim_instance(paths)?;
    let db = HearthDb::open(paths)?;
    let rules = RulesFile::new(paths, machine_totals());
    let settings = AnvilSettings::load(paths);
    let sched = Scheduler::new(rules.now().budget, Policy::default())
        .with_night(rules.now().night)
        .with_backfill(rules.now().backfill);
    let board = scan::start(paths.clone(), settings.external_lock.clone());
    // The waker reads anvil.json each pass: off (the default), it does nothing.
    let waker_lock = settings.external_lock.clone().map(|p| Box::new(LockFile(p)) as Box<dyn LockSource>);
    mail_waker::start(paths.clone(), Arc::clone(&board), waker_lock);
    let bell = Arc::new(Bell::default());
    if let Some(p) = &settings.external_lock {
        ticker::ring_on_lock_changes(p, Arc::clone(&bell));
    }
    let lock: Option<Box<dyn LockSource>> =
        settings.external_lock.map(|p| Box::new(LockFile(p)) as Box<dyn LockSource>);
    let mut service = Service::new(sched, db, Box::new(SystemProbe), Box::new(SystemRam), lock)?
        .with_lock_handoff(settings.lock_handoff_secs);
    service.follow(&rules.now());
    let service = Arc::new(Mutex::new(service));

    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| format!("bind loopback: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let endpoint = Endpoint { port, token: random_token()?, pid: std::process::id() };
    endpoint.write(paths)?;

    // The gateway for phones: a program of its own, off unless the settings turn it on. Serve's own control port
    // above is not exposed through it. Hearth never touches firewall rules.
    let gateway = GatewayKeeper::start(paths.clone(), std::env::current_exe().map_err(|e| e.to_string())?, port)?;

    ticker::start(Arc::clone(&service), Arc::clone(&bell), Arc::clone(&board), rules);
    super::quota_refresh::start(paths.clone(), Arc::clone(&service));
    super::artifact_refresh::start(paths.clone(), Arc::clone(&service));

    let room = Room::new(STRANGERS);
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let Some(place) = room.enter() else { continue };
        let service = Arc::clone(&service);
        let token = endpoint.token.clone();
        let paths = paths.clone();
        let ep = endpoint.clone();
        let board = Arc::clone(&board);
        let bell = Arc::clone(&bell);
        let gateway = Arc::clone(&gateway);
        // Without a thread for it this one call is lost, not the queue.
        let _ = std::thread::Builder::new().spawn(move || {
            if serve_connection(stream, place, &token, &service, &board, &bell, &gateway) {
                ep.remove_if_mine(&paths);
                std::process::exit(0);
            }
        });
    }
    Ok(())
}

/// Answers one connection's requests; true when it asked serve to stop. Each answered request rings the ticker's
/// bell, so a slot just asked for starts the ticking.
fn serve_connection(
    stream: TcpStream,
    place: Place,
    token: &str,
    service: &Mutex<Service>,
    board: &ScanBoard,
    bell: &Bell,
    gateway: &GatewayKeeper,
) -> bool {
    let Ok(mut writer) = stream.try_clone() else { return false };
    let mut reader = BufReader::new(Until { stream, end: Some(Instant::now() + SHOWS_TOKEN_WITHIN) });
    let mut stranger = Some(place);
    let mut line = String::new();
    loop {
        line.clear();
        match reader.by_ref().take(MAX_LINE as u64).read_line(&mut line) {
            Ok(0) | Err(_) => return false,
            Ok(_) => {}
        }
        let asked = serde_json::from_str::<Envelope>(line.trim());
        let known = asked.as_ref().is_ok_and(|env| same_secret(&env.token, token) || gateway.may_ask(&env.token, &env.request));
        if known && stranger.take().is_some() {
            reader.get_mut().end = None;
            let _ = writer.set_read_timeout(Some(SILENT));
        }
        let (resp, stop) = match asked {
            Err(e) => (Response::error(format!("bad request: {e}")), false),
            Ok(_) if !known => (Response::error("bad token"), false),
            Ok(Envelope { request: Request::Snapshot { after, wait_secs, queue }, .. }) => {
                let published = board.wait_past(after, queue, Duration::from_secs(u64::from(wait_secs)));
                (Response::Snapshot { published }, false)
            }
            Ok(Envelope { request: Request::Gateway { order }, .. }) => {
                let (status, pid) = gateway.take(order);
                (Response::Gateway { status, pid }, false)
            }
            // These change nothing in the queue, and come every second while a phone waits or the window shows which phones are
            // in use: the ticker sleeps on.
            Ok(Envelope { request: request @ (Request::ReadQueue { .. } | Request::PhoneLeases), .. }) => {
                let resp = service.lock().map(|mut s| s.handle(request, Utc::now()));
                (resp.unwrap_or_else(|_| Response::error("serve is in a bad state; restart it")), false)
            }
            Ok(env) => {
                let stop = env.request == Request::Shutdown;
                let resp = match service.lock() {
                    Ok(mut s) => {
                        let resp = s.handle(env.request, Utc::now());
                        board.publish_queue(s.queue_stamp());
                        resp
                    }
                    Err(_) => Response::error("serve is in a bad state; restart it"),
                };
                bell.ring();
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anvil::Budget;

    #[test]
    fn asking_which_phones_are_in_use_does_not_wake_the_ticker() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = |name: &str| tmp.path().join(name);
        let paths = HearthPaths { agy_brain_dir: dir("agy"), claude_projects_dir: dir("claude"), hearth_state_dir: dir("hearth"), code_roots: Vec::new() };
        std::fs::create_dir_all(&paths.hearth_state_dir).unwrap();
        let sched = Scheduler::new(Budget::for_machine(6, 16 * 1024), Policy::default());
        let db = HearthDb::open_path(&dir("hearth.db")).unwrap();
        let service = Mutex::new(Service::new(sched, db, Box::new(SystemProbe), Box::new(SystemRam), None).unwrap());
        // The settings of a new folder have it off: it starts nothing.
        let gateway = GatewayKeeper::start(paths, dir("no-such-program"), 0).unwrap();
        let (bell, board) = (Bell::default(), ScanBoard::default());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let caller = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (stream, _) = listener.accept().unwrap();
        let place = Room::new(1).enter().unwrap();
        std::thread::scope(|s| {
            // It ends with this block, and the connection's thread with it, also when a check fails.
            let mut caller = caller;
            s.spawn(|| serve_connection(stream, place, "word", &service, &board, &bell, &gateway));
            let mut answers = BufReader::new(caller.try_clone().unwrap());
            let mut ask = |request: Request| {
                let line = serde_json::to_string(&Envelope { token: "word".into(), request }).unwrap();
                writeln!(caller, "{line}").unwrap();
                let mut answer = String::new();
                answers.read_line(&mut answer).unwrap();
                serde_json::from_str::<Response>(&answer).unwrap()
            };
            let rings = |within: Duration| {
                let asked = Instant::now();
                bell.wait(Some(within));
                asked.elapsed() < within
            };
            assert_eq!(ask(Request::PhoneLeases), Response::PhoneLeases { leases: vec![] });
            assert!(!rings(Duration::from_millis(300)));
            assert_eq!(ask(Request::Ping), Response::Ok);
            assert!(rings(Duration::from_secs(20)), "as any other request does");
        });
    }
}
