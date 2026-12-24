//! `hearth serve`: listens on loopback, checks each request's token, hands it to the one [`Service`], and runs its
//! ticker (see `ticker`: every second while a slot is live, asleep otherwise). One instance per user: a second
//! start finds the first and leaves.

use super::client::Client;
use super::endpoint::Endpoint;
use super::external_lock::{LockFile, LockSource};
use super::protocol::{Envelope, Request, Response};
use super::instance::claim_instance;
use super::mail_waker;
use super::scan::{self, ScanBoard};
use super::service::{Service, SystemRam};
use super::settings::AnvilSettings;
use super::ticker::{self, Bell};
use crate::anvil::{Budget, NightRule, Policy, Scheduler};
use crate::db::HearthDb;
use crate::os::{machine_totals, random_token, same_secret, SystemProbe};
use crate::paths::HearthPaths;
use chrono::Utc;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Longest request line accepted (a message body is capped well below this).
const MAX_LINE: usize = 64 * 1024;

/// Runs until a client sends `shutdown`. Returns at once if another serve already answers.
pub fn serve(paths: &HearthPaths) -> Result<(), String> {
    if Client::connect(paths).is_ok() {
        return Err("hearth serve is already running (`hearth serve --stop` first to apply new settings)".into());
    }
    // Held until serve exits: a second serve started at the same moment stops here.
    let _instance = claim_instance(paths)?;
    let db = HearthDb::open(paths)?;
    let totals = machine_totals();
    let config = crate::config::HearthConfig::load(paths);
    let night = NightRule::from_settings(&config.anvil_night_window, config.anvil_long_exclusive_minutes);
    let settings = AnvilSettings::load(paths);
    let sched = Scheduler::new(Budget::for_machine(totals.cores, totals.ram_mb), Policy::default())
        .with_night(night)
        .with_backfill(settings.backfill_rule());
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
    let service = Service::new(sched, db, Box::new(SystemProbe), Box::new(SystemRam), lock)?
        .with_lock_handoff(settings.lock_handoff_secs);
    let service = Arc::new(Mutex::new(service));

    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| format!("bind loopback: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let endpoint = Endpoint { port, token: random_token()?, pid: std::process::id() };
    endpoint.write(paths)?;

    // The read-only gateway: a separate listener, off unless `hearth gateway on`, and on loopback only unless it is
    // encrypted. Serve's own control port above is not exposed through it. Hearth never touches firewall rules.
    // On a thread of its own: reading its certificate can take seconds, and serve answers meanwhile.
    if config.gateway.enabled {
        let source = Arc::new(crate::gateway::LiveSource::new(paths.clone(), Arc::clone(&service)));
        let (gateway, paths) = (config.gateway.clone(), paths.clone());
        std::thread::spawn(move || match crate::gateway::start_if_enabled(&gateway, &paths, source) {
            Ok(Some(addr)) => eprintln!("hearth gateway (read only) listening on {addr}"),
            Ok(None) => {}
            Err(e) => eprintln!("hearth gateway not started: {e}"),
        });
    }

    ticker::start(Arc::clone(&service), Arc::clone(&bell), Arc::clone(&board));
    super::quota_refresh::start(paths.clone(), Arc::clone(&service));
    super::artifact_refresh::start(paths.clone(), Arc::clone(&service));

    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let service = Arc::clone(&service);
        let token = endpoint.token.clone();
        let paths = paths.clone();
        let ep = endpoint.clone();
        let board = Arc::clone(&board);
        let bell = Arc::clone(&bell);
        std::thread::spawn(move || {
            if serve_connection(stream, &token, &service, &board, &bell) {
                ep.remove_if_mine(&paths);
                std::process::exit(0);
            }
        });
    }
    Ok(())
}

/// Answers one connection's requests; true when it asked serve to stop. Each answered request rings the ticker's
/// bell, so a slot just asked for starts the ticking.
fn serve_connection(stream: TcpStream, token: &str, service: &Mutex<Service>, board: &ScanBoard, bell: &Bell) -> bool {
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
            Ok(env) if !same_secret(&env.token, token) => (Response::error("bad token"), false),
            Ok(Envelope { request: Request::Snapshot { after, wait_secs, queue }, .. }) => {
                let published = board.wait_past(after, queue, Duration::from_secs(u64::from(wait_secs)));
                (Response::Snapshot { published }, false)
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
