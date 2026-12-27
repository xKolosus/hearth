//! Tries at getting in, or at keeping a phone out. Everything comes from 127.0.0.1, as it does through a tunnel.

use super::http::Request;
use super::limits::Origin;
use super::log::LogRec;
use super::tests::{get, job, now, pair, paths, post_pair, raw, store, token_in, up, Fake};
use super::wrong_codes::MAX_WRONG_CODES;
use super::*;
use crate::anvil::{FocusBook, SlotProject, SlotState};
use crate::db::HearthDb;
use crate::paths::HearthPaths;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tempfile::TempDir;

/// `code` with its last character changed: it names the open code, and is wrong.
fn nearly(code: &str) -> String {
    let last = if code.ends_with('0') { "1" } else { "0" };
    format!("{}{last}", &code[..code.len() - 1])
}

/// The log once it holds `n` entries: it is written after the answer is sent.
fn log_of(p: &HearthPaths, n: usize) -> Vec<LogRec> {
    let s = store(p);
    let t = Instant::now();
    loop {
        let all = s.read_log(1_000).unwrap();
        if all.len() >= n || t.elapsed() > Duration::from_secs(5) {
            return all;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn hold(addr: SocketAddr, bytes: &[u8]) -> TcpStream {
    let mut s = TcpStream::connect(addr).unwrap();
    let _ = s.write_all(bytes);
    s
}

#[test]
fn a_flood_of_wrong_codes_neither_gets_in_nor_keeps_a_phone_out() {
    let tmp = TempDir::new().unwrap();
    let (addr, p) = up(&tmp);
    let paired = pair(addr, &p, "old-phone");
    let code = store(&p).create_code("new-phone", now()).unwrap();
    for n in 0..MAX_WRONG_CODES {
        assert_eq!(post_pair(addr, &format!("{n:020x}"), "x").0, 403, "{n}");
    }
    // Past the limit, as below it, no answer tells whether a guess starts like the open code.
    let wrong = (403, json!({"error": "code not valid"}));
    for n in 0..10 {
        assert_eq!(post_pair(addr, &format!("{n:020x}"), "x"), wrong);
    }
    for guess in [nearly(&code), nearly(&code), code[..6].to_string()] {
        assert_eq!(post_pair(addr, &guess, "x"), wrong);
    }
    assert_eq!(get(addr, "/env", Some(&paired)).0, 200, "a paired phone notices nothing");
    let (st, v) = post_pair(addr, &code, "");
    assert_eq!((st, v["device"].as_str()), (200, Some("new-phone")), "and the right code still works");
}

#[test]
fn an_open_code_ends_after_five_wrong_tries_and_the_others_stay() {
    let tmp = TempDir::new().unwrap();
    let (addr, p) = up(&tmp);
    let (hit, other) = (store(&p).create_code("hit", now()).unwrap(), store(&p).create_code("other", now()).unwrap());
    for _ in 0..MAX_PAIR_FAILURES - 1 {
        assert_eq!(post_pair(addr, &nearly(&other), "").0, 403);
    }
    for _ in 0..MAX_PAIR_FAILURES {
        assert_eq!(post_pair(addr, &nearly(&hit), "").0, 403);
    }
    assert_eq!(post_pair(addr, &hit, "").0, 403, "guessed at too often: it is over");
    assert_eq!(post_pair(addr, &other, "").0, 200, "four wrong tries leave it open");
}

#[test]
fn old_reused_shortened_and_odd_codes_are_refused() {
    let tmp = TempDir::new().unwrap();
    let (addr, p) = up(&tmp);
    let s = store(&p);
    let old = s.create_code("old", now() - CODE_TTL_SECS - 1).unwrap();
    assert_eq!(post_pair(addr, &old, "").0, 403);
    let used = s.create_code("used", now()).unwrap();
    assert_eq!((post_pair(addr, &used, "").0, post_pair(addr, &used, "").0), (200, 403));
    let code = s.create_code("open", now()).unwrap();
    for odd in ["", &code[..6], &code[..19], &format!("{code}0"), "' OR 1=1 --", "%", &sha256_hex(&code), &"a".repeat(3_000)] {
        assert_eq!(post_pair(addr, odd, "").0, 403, "{odd}");
    }
    for body in ["", "[]", "null", "{\"code\":", "{\"code\":[\"a\"]}", "{\"code\":1}", "\u{0}"] {
        let req = format!("POST /pair HTTP/1.1\r\nContent-Length: {}\r\n\r\n{body}", body.len());
        assert_eq!(raw(addr, req.as_bytes()).0, 403, "{body}");
    }
    assert_eq!(store(&p).list(now()).unwrap().len(), 1, "one phone came in");
}

#[test]
fn a_header_that_names_another_address_is_not_believed() {
    let tmp = TempDir::new().unwrap();
    let (addr, p) = up(&tmp);
    let from = |n: usize| {
        let body = "{\"code\":\"wrong\"}";
        let req = format!(
            "POST /pair HTTP/1.1\r\nX-Forwarded-For: 10.0.0.{n}\r\nCF-Connecting-IP: 10.0.0.{n}\r\nForwarded: for=10.0.0.{n}\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        raw(addr, req.as_bytes()).0
    };
    assert!((0..MAX_WRONG_CODES).all(|n| from(n) == 403));
    assert_eq!(from(99), 403);
    // The log counts the codes that were looked at, and is written after the answer.
    let looked_at = || store(&p).read_log(10).unwrap().iter().map(|r| r.times as usize).sum::<usize>();
    let t = Instant::now();
    while looked_at() < MAX_WRONG_CODES && t.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(looked_at(), MAX_WRONG_CODES, "a new name in the header is no new caller");
}

/// The answer to a pairing code that comes from `peer` to `ours`.
fn pair_from(gw: &Gateway, peer: &str, ours: &str, code: &str) -> (u16, Value) {
    let mut guest = gw.gate.arrive(Origin::new(peer.parse().unwrap(), ours.parse().unwrap()), Box::new(|| ()));
    let mut req = Request::default();
    (req.method, req.path, req.body) = ("POST".into(), "/pair".into(), json!({"code": code}).to_string());
    let reply = gw.respond(&mut guest, &req);
    (reply.code, reply.body)
}

#[test]
fn wrong_codes_through_a_tunnel_on_the_pcs_own_address_never_keep_out_the_right_one() {
    let tmp = TempDir::new().unwrap();
    let p = paths(&tmp);
    let gw = Gateway::new(store(&p), Arc::new(Fake));
    let code = store(&p).create_code("phone", now()).unwrap();
    let (ours, other) = ("192.168.1.2", "192.168.1.9");
    let wrong = (403, json!({"error": "code not valid"}));
    // Another device's address stands for one caller: it is kept out for a minute, with the same words.
    for n in 0..MAX_PAIR_FAILURES {
        assert_eq!(pair_from(&gw, other, ours, &format!("{n:020x}")), wrong);
    }
    assert_eq!(pair_from(&gw, other, ours, &code), wrong);
    for n in 0..MAX_WRONG_CODES + 5 {
        assert_eq!(pair_from(&gw, ours, ours, &format!("{n:020x}")), wrong);
    }
    assert_eq!(pair_from(&gw, ours, ours, &code).0, 200);
}

#[test]
fn a_removed_phone_is_out_at_once_even_while_it_waits() {
    let tmp = TempDir::new().unwrap();
    let (addr, p) = up(&tmp);
    let (lost, kept) = (pair(addr, &p, "lost"), pair(addr, &p, "kept"));
    let mark = get(addr, "/changes", Some(&lost)).1["mark"].as_str().unwrap().to_string();
    let path = format!("/changes?since={mark}");
    std::thread::scope(|scope| {
        let waits: Vec<_> = (0..2).map(|_| scope.spawn(|| get(addr, &path, Some(&lost)))).collect();
        let other = scope.spawn(|| get(addr, &path, Some(&kept)));
        std::thread::sleep(Duration::from_millis(600));
        assert!(waits.iter().all(|w| !w.is_finished()));
        let t = Instant::now();
        assert!(store(&p).revoke("lost").unwrap());
        for w in waits {
            assert_eq!(w.join().unwrap(), (401, json!({"error": "unauthorized"})));
        }
        // A waiting request looks once a second.
        assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
        assert!(!other.is_finished(), "the other phone waits on");
        assert_eq!(get(addr, "/sessions", Some(&lost)).0, 401);
        // The same name again is another phone.
        let anew = pair(addr, &p, "lost");
        assert_eq!((get(addr, "/env", Some(&anew)).0, get(addr, "/env", Some(&lost)).0), (200, 401));
        store(&p).revoke("kept").unwrap();
        assert_eq!(other.join().unwrap().0, 401);
    });
}

#[test]
fn a_third_wait_of_one_phone_ends_its_oldest_and_its_other_requests_go_on() {
    let tmp = TempDir::new().unwrap();
    let (addr, p) = up(&tmp);
    let token = pair(addr, &p, "phone");
    let mark = get(addr, "/changes", Some(&token)).1["mark"].as_str().unwrap().to_string();
    let path = format!("/changes?since={mark}");
    std::thread::scope(|scope| {
        let mut waits = Vec::new();
        for _ in 0..3 {
            waits.push(scope.spawn(|| get(addr, &path, Some(&token))));
            std::thread::sleep(Duration::from_millis(400));
        }
        // On a busy PC its answer can take a while to arrive.
        let given_up = Instant::now() + Duration::from_secs(5);
        while !waits[0].is_finished() && Instant::now() < given_up {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(waits[0].is_finished() && !waits[1].is_finished() && !waits[2].is_finished());
        assert_eq!(waits.remove(0).join().unwrap().0, 429);
        assert!((0..8).all(|_| get(addr, "/sessions", Some(&token)).0 == 200));
        store(&p).revoke("phone").unwrap();
    });
}

#[test]
fn connections_held_open_by_strangers_give_way_to_a_phone() {
    let tmp = TempDir::new().unwrap();
    let (addr, p) = up(&tmp);
    let token = pair(addr, &p, "phone");
    let mut held: Vec<TcpStream> = (0..80).map(|n| hold(addr, &b"GET /env HTTP/1.1\r\n"[..if n % 2 == 0 { 19 } else { 0 }])).collect();
    let t = Instant::now();
    assert!((0..10).all(|_| get(addr, "/env", Some(&token)).0 == 200));
    assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
    held[0].set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let mut buf = [0u8; 16];
    let closed = match held[0].read(&mut buf) {
        Ok(n) => n == 0,
        Err(e) => !matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut),
    };
    assert!(closed, "the oldest one was closed");
}

#[test]
fn many_bad_requests_at_once_leave_the_phone_its_answers() {
    let tmp = TempDir::new().unwrap();
    let (addr, p) = up(&tmp);
    let token = pair(addr, &p, "phone");
    let bad: [&[u8]; 5] = [
        b"GET /sessions HTTP/1.1\r\nAuthorization: Bearer 00\r\n\r\n",
        b"\x16\x03\x01\x02\x00\x01\x00\x01\xfc\x03\x03",
        b"POST /pair HTTP/1.1\r\nContent-Length: 9\r\n\r\n{\"code\":1",
        b"GET /session?id=../../x HTTP/1.1\r\n\r\n",
        b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n",
    ];
    std::thread::scope(|scope| {
        for n in 0..16 {
            scope.spawn(move || {
                for k in 0..15 {
                    if let Ok(mut s) = TcpStream::connect(addr) {
                        let _ = s.write_all(bad[(n + k) % bad.len()]);
                        let _ = s.set_read_timeout(Some(Duration::from_millis(300)));
                        let _ = s.read(&mut [0u8; 64]);
                    }
                }
            });
        }
        for n in 0..30 {
            assert_eq!(get(addr, "/sessions", Some(&token)).0, 200, "{n}");
        }
    });
}

#[test]
fn huge_and_broken_requests_from_a_phone_are_refused_too() {
    let tmp = TempDir::new().unwrap();
    let (addr, p) = up(&tmp);
    let token = pair(addr, &p, "phone");
    let auth = format!("Authorization: Bearer {token}\r\n");
    let ask = |head: String| raw(addr, head.as_bytes()).0;
    // A reset can eat the answer on Windows (status 0); either way it is refused.
    assert!(matches!(ask(format!("GET /env?{} HTTP/1.1\r\n{auth}\r\n", "a=b&".repeat(MAX_REQUEST / 4))), 431 | 0));
    assert!(matches!(ask(format!("GET /env HTTP/1.1\r\n{}{auth}\r\n", "A: b\r\n".repeat(MAX_REQUEST / 6))), 431 | 0));
    assert_eq!(ask(format!("GET /env HTTP/1.1\r\nAuthorization: Bearer {token}{}\r\n\r\n", "0".repeat(400))), 401);
    assert_eq!(ask(format!("GET /env HTTP/1.1\r\nAuthorization: Basic {token}\r\n\r\n")), 401);
    assert_eq!(ask(format!("GET /env?token={token} HTTP/1.1\r\n\r\n")), 401, "a token in the address is not read");
    assert_eq!(ask(format!("GET /env/ HTTP/1.1\r\n{auth}\r\n")), 404);
    assert_eq!(ask(format!("GET //env HTTP/1.1\r\n{auth}\r\n")), 404);
    assert_eq!(ask(format!("GET /env HTTP/1.1\r\n{auth}")), 400, "it never ended");
    assert_eq!(ask(format!("GET /env HTTP/1.1\r\n{auth}\r\n")), 200);
}

#[test]
fn a_phone_starts_with_watching_and_only_the_pc_can_change_that() {
    let tmp = TempDir::new().unwrap();
    let (addr, p) = up(&tmp);
    let code = store(&p).create_code("", now()).unwrap();
    let body = json!({"code": code, "name": "My Phone", "level": "full", "scope": "full"}).to_string();
    let (st, v) = raw(addr, format!("POST /pair HTTP/1.1\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes());
    assert_eq!((st, v["level"].as_str(), v["scope"].as_str()), (200, Some("watch"), Some("read")));
    let token = v["token"].as_str().unwrap();
    let level = || store(&p).list(now()).unwrap()[0].level;
    for path in ["/level", "/pair", "/env?level=full", "/devices"] {
        let req = format!("POST {path} HTTP/1.1\r\nAuthorization: Bearer {token}\r\nContent-Length: 16\r\n\r\n{{\"level\":\"full\"}}");
        assert_ne!(raw(addr, req.as_bytes()).0, 200, "{path}");
    }
    assert_eq!(level(), Level::Watch);
    assert!(store(&p).set_level("My Phone", Level::Full).unwrap());
    assert_eq!(level(), Level::Full);
    assert_eq!(store(&p).caller(token, now()).unwrap().unwrap().level, Level::Full);
    assert!(!store(&p).set_level("nobody", Level::Full).unwrap());
}

#[test]
fn the_log_says_who_asked_what_and_never_a_text() {
    let tmp = TempDir::new().unwrap();
    let (addr, p) = up(&tmp);
    let token = pair(addr, &p, "phone");
    post_pair(addr, "guess-guess", "stranger's words");
    get(addr, "/session?id=one", Some(&token));
    get(addr, "/session?id=my%20own%20words", Some(&token));
    for _ in 0..3 {
        assert_eq!(get(addr, "/changes", Some(&token)).0, 200);
    }
    get(addr, "/usage?note=words", Some(&token));
    get(addr, "/env", Some("no-token"));
    let mut seen: Vec<(String, String, u16)> = log_of(&p, 6).into_iter().map(|r| (r.phone, r.asked, r.status)).collect();
    seen.sort();
    let of = |phone: &str, asked: &str, status: u16| (phone.to_string(), asked.to_string(), status);
    assert_eq!(
        seen,
        [
            of("", "/pair", 403),
            of("phone", "/changes", 200),
            of("phone", "/pair", 200),
            of("phone", "/session", 404),
            of("phone", "/session one", 200),
            of("phone", "/usage", 200),
        ]
    );
    let text = format!("{:?}", store(&p).read_log(100).unwrap());
    assert!(!text.contains("words") && !text.contains(&token) && !text.contains("guess"), "{text}");
}

#[test]
fn a_database_from_before_keeps_its_phones_its_focus_and_its_jobs() {
    let tmp = TempDir::new().unwrap();
    let p = paths(&tmp);
    let token = token_in(&store(&p), "phone", now());
    let slot = job(7, SlotState::Queued, None).slot;
    let folder = SlotProject { folder: Some("/code/shop".into()), passed: 1 };
    let book = FocusBook { since: Some(slot.created_at), ..FocusBook::default() };
    {
        let db = HearthDb::open(&p).unwrap();
        db.save_anvil_slot(&slot).unwrap();
        db.save_anvil_project(7, &folder).unwrap();
        db.save_anvil_focus(&book).unwrap();
        db.conn
            .execute_batch(
                "DROP TABLE gateway_log;
                 ALTER TABLE gateway_tokens DROP COLUMN level;
                 ALTER TABLE gateway_codes DROP COLUMN head;
                 ALTER TABLE gateway_codes DROP COLUMN wrong;
                 UPDATE schema_meta SET value = '10' WHERE key = 'schema_version';",
            )
            .unwrap();
    }
    let s = store(&p);
    assert_eq!(s.caller(&token, now()).unwrap().map(|c| (c.device, c.level)), Some(("phone".to_string(), Level::Watch)));
    assert!(s.read_log(10).unwrap().is_empty());
    let db = HearthDb::open(&p).unwrap();
    assert_eq!(db.schema_version(), crate::db::SCHEMA_VERSION);
    assert_eq!(db.load_anvil_focus(), Ok(book));
    assert_eq!(db.load_live_anvil_projects(), Ok(HashMap::from([(7, folder)])));
    assert_eq!(db.list_anvil_slots().unwrap(), [slot]);
}

#[test]
fn a_code_is_never_kept_whole() {
    let tmp = TempDir::new().unwrap();
    let p = paths(&tmp);
    let code = store(&p).create_code("phone", now()).unwrap();
    let db = HearthDb::open(&p).unwrap();
    let row: Vec<Value> = db
        .conn
        .query_row("SELECT hash, head, name FROM gateway_codes", [], |r| Ok((0..3).map(|n| r.get::<_, String>(n).unwrap().into()).collect()))
        .unwrap();
    assert_eq!(row[1], &code[..6], "what is kept as it is names the code and leaves 56 bits to guess");
    assert!(!Value::from(row).to_string().contains(&code[..7]));
}
