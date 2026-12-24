//! The gateway's program without its process: its addresses, its states, and what nobody should send it. On 127.0.0.x,
//! which only this PC has.

use super::http::{read_request, Request};
use super::limits::Origin;
use super::program::{Find, Program};
use super::tests::{now, paths, raw, store, token_in, Fake};
use super::*;
use crate::paths::HearthPaths;
use crate::HearthConfig;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tempfile::TempDir;

/// A program that runs on a thread, with a list of addresses that the test changes.
struct Running {
    said: Receiver<GatewayStatus>,
    ends: JoinHandle<Result<(), String>>,
    networks: Arc<Mutex<Vec<IpAddr>>>,
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn save(p: &HearthPaths, gateway: GatewayConfig) {
    HearthConfig { gateway, ..HearthConfig::load(p) }.save(p).unwrap();
}

/// Turned on without encryption, on a free port.
fn plain() -> GatewayConfig {
    GatewayConfig { enabled: true, port: free_port(), bind: None, tls: false }
}

fn run(p: &HearthPaths, vault: Option<&'static Vault>) -> Running {
    run_with(p, vault, usize::MAX, Duration::from_secs(10))
}

/// Its look at the networks never ends once it was done `looks` times.
fn run_with(p: &HearthPaths, vault: Option<&'static Vault>, looks: usize, look_is_old: Duration) -> Running {
    let networks: Arc<Mutex<Vec<IpAddr>>> = Arc::default();
    let find: Find = {
        let networks = Arc::clone(&networks);
        let left = AtomicUsize::new(looks);
        Arc::new(move || {
            if left.try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1)).is_err() {
                std::thread::sleep(Duration::from_secs(3_600));
            }
            networks.lock().unwrap().clone()
        })
    };
    let program = Program { paths: p.clone(), vault, source: Arc::new(Fake), find, look_every: Duration::from_millis(100), look_is_old };
    let (say, said) = channel();
    let ends = std::thread::spawn(move || {
        program.run(|s| {
            let _ = say.send(s.clone());
        })
    });
    Running { said, ends, networks }
}

impl Running {
    fn next(&self) -> GatewayStatus {
        self.said.recv_timeout(Duration::from_secs(15)).expect("it says how it stands")
    }

    fn ends_soon(self) -> Result<(), String> {
        let t = Instant::now();
        while !self.ends.is_finished() {
            assert!(t.elapsed() < Duration::from_secs(5), "it goes on");
            std::thread::sleep(Duration::from_millis(20));
        }
        self.ends.join().unwrap()
    }
}

fn on(port: u16, ips: &[&str], encrypted: bool) -> GatewayStatus {
    GatewayStatus::On { addresses: ips.iter().map(|ip| SocketAddr::new(ip.parse().unwrap(), port)).collect(), encrypted }
}

#[test]
fn turned_off_it_ends_and_opens_nothing() {
    let tmp = TempDir::new().unwrap();
    let p = paths(&tmp);
    let off = GatewayConfig { enabled: false, ..plain() };
    save(&p, off.clone());
    let running = run(&p, None);
    assert!(running.said.recv_timeout(Duration::from_secs(5)).is_err(), "it says nothing");
    assert_eq!(running.ends_soon(), Ok(()));
    assert!(TcpStream::connect(("127.0.0.1", off.port)).is_err());
}

#[test]
fn without_encryption_it_is_on_this_pc_only_and_ends_when_the_settings_change() {
    let tmp = TempDir::new().unwrap();
    let p = paths(&tmp);
    let cfg = plain();
    save(&p, cfg.clone());
    let running = run(&p, None);
    running.networks.lock().unwrap().push("127.0.0.2".parse().unwrap());
    assert_eq!(running.next(), on(cfg.port, &["127.0.0.1"], false));
    assert!(TcpStream::connect(("127.0.0.1", cfg.port)).is_ok() && TcpStream::connect(("127.0.0.2", cfg.port)).is_err());
    // Settings that cannot be read for a moment change nothing; other ones end it.
    let file = HearthConfig::config_path(&p);
    let good = std::fs::read(&file).unwrap();
    std::fs::write(&file, "{ half").unwrap();
    std::thread::sleep(Duration::from_millis(80));
    std::fs::write(&file, good).unwrap();
    let mut other = HearthConfig::load(&p);
    other.poll_interval_secs += 1;
    other.save(&p).unwrap();
    std::thread::sleep(Duration::from_millis(400));
    assert!(!running.ends.is_finished(), "another part of the settings is not its business");
    save(&p, GatewayConfig { enabled: false, ..cfg.clone() });
    assert_eq!(running.ends_soon(), Ok(()));
    let t = Instant::now();
    while TcpStream::connect(("127.0.0.1", cfg.port)).is_ok() {
        assert!(t.elapsed() < Duration::from_secs(3), "its door is closed");
    }
}

#[test]
fn without_encryption_a_network_address_in_the_settings_is_refused() {
    let tmp = TempDir::new().unwrap();
    let p = paths(&tmp);
    let cfg = GatewayConfig { bind: Some("10.200.200.201".into()), ..plain() };
    save(&p, cfg.clone());
    let running = run(&p, None);
    assert!(matches!(running.next(), GatewayStatus::Closed(Closed::AddressRefused(_))));
    save(&p, GatewayConfig { enabled: false, ..cfg });
    assert_eq!(running.ends_soon(), Ok(()));
}

#[test]
fn a_port_that_is_taken_is_said_and_tried_again() {
    let tmp = TempDir::new().unwrap();
    let p = paths(&tmp);
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = other.local_addr().unwrap().port();
    save(&p, GatewayConfig { port, ..plain() });
    let running = run(&p, None);
    assert_eq!(running.next(), GatewayStatus::Closed(Closed::PortTaken(port)));
    drop(other);
    let t = Instant::now();
    assert_eq!(running.next(), on(port, &["127.0.0.1"], false));
    assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
}

#[test]
fn without_the_encrypted_store_it_says_so_and_opens_nothing() {
    let tmp = TempDir::new().unwrap();
    let p = paths(&tmp);
    let cfg = GatewayConfig { tls: true, ..plain() };
    save(&p, cfg.clone());
    let running = run(&p, None);
    assert_eq!(running.next(), GatewayStatus::Closed(Closed::NoStore));
    assert!(TcpStream::connect(("127.0.0.1", cfg.port)).is_err());
    save(&p, GatewayConfig { enabled: false, ..cfg });
    assert_eq!(running.ends_soon(), Ok(()));
}

#[test]
fn settings_that_stay_unreadable_end_it() {
    let tmp = TempDir::new().unwrap();
    let p = paths(&tmp);
    let cfg = plain();
    save(&p, cfg.clone());
    let running = run(&p, None);
    running.next();
    std::fs::write(HearthConfig::config_path(&p), "{ half").unwrap();
    assert_eq!(running.ends_soon(), Ok(()));
    assert!(TcpStream::connect(("127.0.0.1", cfg.port)).is_err());
}

/// With the real encrypted store of Windows, under a name of the test's own.
#[cfg(windows)]
mod encrypted {
    use super::super::certificate::{certificate_in, renew_certificate_in};
    use super::super::tests_tls::kept::OwnVault;
    use super::super::tests_tls::{connect, get, paired};
    use super::*;
    use serde_json::json;

    /// The vault, for a thread that outlives the test when it fails. The entries go with `OwnVault`.
    fn shared(name: &str) -> (OwnVault, &'static Vault) {
        (OwnVault::new(name), Box::leak(Box::new(Vault::for_test(name))))
    }

    fn at(ip: &str, port: u16) -> SocketAddr {
        SocketAddr::new(ip.parse().unwrap(), port)
    }

    #[test]
    fn it_follows_the_addresses_and_tells_the_phone() {
        let (tmp, (_own, vault)) = (TempDir::new().unwrap(), shared("gateway-follow"));
        let p = paths(&tmp);
        let cfg = GatewayConfig { tls: true, ..plain() };
        let port = cfg.port;
        save(&p, cfg.clone());
        let pin = certificate_in(&p, Some(vault)).unwrap().fingerprint;
        let running = run(&p, Some(vault));
        // No network yet, as when Wi-Fi comes up late: a phone on a cable gets in all the same.
        assert_eq!(running.next(), GatewayStatus::Closed(Closed::NoPrivateNetwork));
        let token = paired(at("127.0.0.1", port), &pin, &p);
        assert_eq!(get(at("127.0.0.1", port), &pin, "/addresses", &token), (200, json!({"addresses": [format!("127.0.0.1:{port}")]})));

        let set = |ips: &[&str]| *running.networks.lock().unwrap() = ips.iter().map(|ip| ip.parse().unwrap()).collect();
        let t = Instant::now();
        set(&["127.0.0.2"]);
        assert_eq!(running.next(), on(port, &["127.0.0.1", "127.0.0.2"], true));
        assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
        assert_eq!(get(at("127.0.0.2", port), &pin, "/env", &token).0, 200);

        // A phone that waits over one address learns of the next one.
        let mark = get(at("127.0.0.2", port), &pin, "/changes", &token).1;
        assert_eq!(mark["read"], json!(["sessions", "anvil", "addresses"]));
        let wait = format!("/changes?since={}", mark["mark"].as_str().unwrap());
        std::thread::scope(|scope| {
            let told = scope.spawn(|| get(at("127.0.0.2", port), &pin, &wait, &token).1);
            set(&["127.0.0.2", "127.0.0.3"]);
            assert_eq!(running.next(), on(port, &["127.0.0.1", "127.0.0.2", "127.0.0.3"], true));
            assert_eq!(told.join().unwrap()["read"], json!(["addresses"]));
        });
        let all: Vec<String> = [1, 2, 3].map(|n| format!("127.0.0.{n}:{port}")).into();
        assert_eq!(get(at("127.0.0.3", port), &pin, "/addresses", &token).1, json!({ "addresses": all }));

        // Gone, and back.
        set(&[]);
        assert_eq!(running.next(), GatewayStatus::Closed(Closed::NoPrivateNetwork));
        assert!(TcpStream::connect(at("127.0.0.2", port)).is_err());
        set(&["127.0.0.2"]);
        assert_eq!(running.next(), on(port, &["127.0.0.1", "127.0.0.2"], true));
        assert_eq!(get(at("127.0.0.2", port), &pin, "/env", &token).0, 200);

        // Its port is taken at every address but this PC's own.
        set(&[]);
        running.next();
        let other = TcpListener::bind(at("127.0.0.4", port)).unwrap();
        set(&["127.0.0.4"]);
        assert_eq!(running.next(), GatewayStatus::Closed(Closed::PortTaken(port)));
        drop(other);
        assert_eq!(running.next(), on(port, &["127.0.0.1", "127.0.0.4"], true));

        // A new certificate: it ends, so that serve starts one that shows it, and no phone is left.
        let new_pin = renew_certificate_in(&p, Some(vault)).unwrap();
        assert_eq!(running.ends_soon(), Ok(()));
        assert!(new_pin != pin && store(&p).list(now()).unwrap().is_empty());
        let running = run(&p, Some(vault));
        running.next();
        assert_eq!(get(at("127.0.0.1", port), &new_pin, "/env", &token).0, 401);
        save(&p, GatewayConfig { enabled: false, ..cfg });
        assert_eq!(running.ends_soon(), Ok(()));
    }

    #[test]
    fn a_look_that_never_ends_closes_the_network_and_who_came_by_it() {
        let (tmp, (_own, vault)) = (TempDir::new().unwrap(), shared("gateway-stuck"));
        let p = paths(&tmp);
        let cfg = GatewayConfig { tls: true, ..plain() };
        save(&p, cfg.clone());
        let pin = certificate_in(&p, Some(vault)).unwrap().fingerprint;
        // Some looks see the network, then none ends any more.
        let running = run_with(&p, Some(vault), 40, Duration::from_secs(4));
        *running.networks.lock().unwrap() = vec!["127.0.0.2".parse().unwrap()];
        let open = on(cfg.port, &["127.0.0.1", "127.0.0.2"], true);
        while running.next() != open {}
        let token = paired(at("127.0.0.2", cfg.port), &pin, &p);
        let mut held = connect(at("127.0.0.2", cfg.port), &pin).unwrap();
        held.sock.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        let mark = get(at("127.0.0.2", cfg.port), &pin, "/changes", &token).1;
        let ask = format!("GET /changes?since={} HTTP/1.1\r\nAuthorization: Bearer {token}\r\n\r\n", mark["mark"].as_str().unwrap());
        held.write_all(ask.as_bytes()).and_then(|()| held.flush()).unwrap();
        assert_eq!(running.next(), GatewayStatus::Closed(Closed::NetworksNotKnown));
        assert!(TcpStream::connect(at("127.0.0.2", cfg.port)).is_err(), "the door is closed");
        let t = Instant::now();
        let mut answer = Vec::new();
        let _ = held.read_to_end(&mut answer);
        assert!(answer.is_empty() && t.elapsed() < Duration::from_secs(3), "the wait ended with it: {:?}", t.elapsed());
        assert_eq!(get(at("127.0.0.1", cfg.port), &pin, "/env", &token).0, 200, "a cable still works");
        // And the settings are still followed.
        save(&p, GatewayConfig { enabled: false, ..cfg });
        assert_eq!(running.ends_soon(), Ok(()));
    }

    #[test]
    fn a_first_look_that_never_ends_is_said_too() {
        let (tmp, (_own, vault)) = (TempDir::new().unwrap(), shared("gateway-stuck-first"));
        let p = paths(&tmp);
        let cfg = GatewayConfig { tls: true, ..plain() };
        save(&p, cfg.clone());
        let running = run_with(&p, Some(vault), 0, Duration::from_millis(500));
        assert_eq!(running.next(), GatewayStatus::Closed(Closed::NetworksNotKnown));
        assert!(TcpStream::connect(at("127.0.0.1", cfg.port)).is_ok());
        save(&p, GatewayConfig { enabled: false, ..cfg });
        assert_eq!(running.ends_soon(), Ok(()));
    }

    #[test]
    fn a_written_address_is_opened_only_while_its_network_is_private() {
        let (tmp, (_own, vault)) = (TempDir::new().unwrap(), shared("gateway-written"));
        let p = paths(&tmp);
        // No PC of anybody's here has it: with a private network of that name, the bind itself fails.
        let written = "10.200.200.201";
        let cfg = GatewayConfig { tls: true, bind: Some(written.into()), ..plain() };
        save(&p, cfg.clone());
        let running = run(&p, Some(vault));
        *running.networks.lock().unwrap() = vec!["127.0.0.2".parse().unwrap()];
        let status = running.next();
        assert_eq!(status, GatewayStatus::Closed(Closed::AddressNotHere(written.parse().unwrap())));
        assert!(status.words().contains(written) && status.what_to_do().unwrap().contains("choose Private"));
        for ip in ["127.0.0.1", "127.0.0.2"] {
            assert!(TcpStream::connect(at(ip, cfg.port)).is_err(), "no other address takes its place");
        }
        save(&p, GatewayConfig { enabled: false, ..cfg });
        assert_eq!(running.ends_soon(), Ok(()));
    }

    #[test]
    fn a_damaged_certificate_opens_nothing_and_is_said() {
        let (tmp, (_own, vault)) = (TempDir::new().unwrap(), shared("gateway-damaged"));
        let p = paths(&tmp);
        let cfg = GatewayConfig { tls: true, ..plain() };
        save(&p, cfg.clone());
        certificate_in(&p, Some(vault)).unwrap();
        vault.save_gateway_certificate("no certificate").unwrap();
        let running = run(&p, Some(vault));
        let status = running.next();
        assert!(matches!(status, GatewayStatus::Closed(Closed::CertificateDamaged(_))), "{status:?}");
        assert!(status.what_to_do().unwrap().contains("pair every phone again"));
        assert!(TcpStream::connect(("127.0.0.1", cfg.port)).is_err());
    }
}

/// A made-up row of numbers, the same each time (xorshift).
struct Numbers(u64);

impl Numbers {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }

    fn bytes(&mut self, at_most: usize) -> Vec<u8> {
        (0..self.below(at_most + 1)).map(|_| self.below(256) as u8).collect()
    }

    /// A real request with parts changed, doubled, taken out or cut off, or only noise.
    fn request(&mut self, token: &str) -> Vec<u8> {
        const PIECES: [&str; 18] = [
            "\r\n", "\r\n\r\n", ":", "?", "&", "=", "%", "%zz", "%C3", "Content-Length: 18446744073709551615\r\n", "Content-Length: -1\r\n",
            "Content-Length: 9000\r\n", "HTTP/1.1", "id=one", "since=", "after=99999999999999999999", "{\"code\":\"é\"}", "\u{0}",
        ];
        let paths = ["/env", "/sessions", "/session?id=one&after=3", "/anvil", "/usage", "/addresses", "/pair", "/changes?since=x-1"];
        let path = paths[self.below(paths.len())];
        let method = ["GET", "GET", "GET", "POST", "PUT", ""][self.below(6)];
        let body = ["", "{}", "{\"code\":\"0123456789abcdef0123\",\"name\":\"x\"}", "[[[[", "\"é"][self.below(5)];
        let shown = if self.below(2) == 0 { token } else { "no" };
        let mut r = format!("{method} {path} HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {shown}\r\nContent-Length: {}\r\n\r\n{body}", body.len())
            .into_bytes();
        for _ in 0..self.below(5) {
            let at = self.below(r.len() + 1);
            match self.below(5) {
                0 => drop(r.splice(at..at, PIECES[self.below(PIECES.len())].bytes())),
                1 => drop(r.drain(at..(at + self.below(20)).min(r.len()))),
                2 => r.truncate(at),
                3 => {
                    let noise = self.bytes(40);
                    r.splice(at..at, noise);
                }
                _ if at < r.len() => r[at] = self.below(256) as u8,
                _ => r = self.bytes(200),
            }
        }
        r
    }
}

#[test]
fn no_request_however_odd_makes_it_fail() {
    let tmp = TempDir::new().unwrap();
    let p = paths(&tmp);
    let token = token_in(&store(&p), "phone", now());
    let gw = Gateway::new(store(&p), Arc::new(Fake));
    let mut numbers = Numbers(0x5EED_0024_1224);
    let from = Origin::new("10.0.0.7".parse().unwrap(), "10.0.0.1".parse().unwrap());
    let (mut read, mut answered) = (0, 0);
    for _ in 0..20_000 {
        let bytes = numbers.request(&token);
        let Ok(request) = read_request(&mut bytes.as_slice()) else { continue };
        read += 1;
        // A wait would take its time.
        if request.path == "/changes" {
            continue;
        }
        let mut guest = gw.gate.arrive(from, Box::new(|| {}));
        answered += (gw.respond(&mut guest, &request).code == 200) as u32;
    }
    assert!(read > 5_000 && answered > 500, "the odd ones are near enough to real ones: {read}, {answered}");
    for _ in 0..20_000 {
        let mut text = "HEARTH1/AAAA/0F3A/7480/192.168.1.20+10.0.0.1".as_bytes().to_vec();
        let at = numbers.below(text.len());
        let noise = numbers.bytes(6);
        text.splice(at..at, noise);
        let _ = PairOffer::read(&String::from_utf8_lossy(&text));
    }
}

#[test]
fn cut_off_connections_leave_it_answering() {
    let tmp = TempDir::new().unwrap();
    let p = paths(&tmp);
    let cfg = plain();
    save(&p, cfg.clone());
    let running = run(&p, None);
    running.next();
    let addr = SocketAddr::from(([127, 0, 0, 1], cfg.port));
    let token = token_in(&store(&p), "phone", now());
    let mut numbers = Numbers(24_12_2026);
    for n in 0..300 {
        let mut s = TcpStream::connect(addr).unwrap();
        let _ = s.write_all(&numbers.request(&token));
        // Some go at once, others when they are pushed out.
        if n % 3 == 0 {
            std::mem::forget(s);
        }
    }
    let ask = format!("GET /env HTTP/1.1\r\nAuthorization: Bearer {token}\r\n\r\n");
    let t = Instant::now();
    // The phone's own places can still be taken by its odd requests from before.
    while raw(addr, ask.as_bytes()).0 != 200 {
        assert!(t.elapsed() < Duration::from_secs(10), "a phone still gets its answer");
    }
    assert!(!running.ends.is_finished());
}

#[test]
fn a_token_a_code_and_a_body_are_in_no_debug_text() {
    let text = "POST /pair?id=QUERY-MARK HTTP/1.1\r\nAuthorization: Bearer TOKEN-MARK\r\nContent-Length: 9\r\n\r\nBODY-MARK";
    let request: Request = read_request(&mut text.as_bytes()).unwrap();
    let shown = format!("{request:?} {request:#?}");
    assert!(shown.contains("/pair") && !shown.contains("MARK"), "{shown}");
}

#[test]
fn a_busy_log_holds_up_no_answer() {
    let tmp = TempDir::new().unwrap();
    let (addr, p) = super::tests::up(&tmp);
    let token = token_in(&store(&p), "phone", now());
    let busy = crate::db::HearthDb::open(&p).unwrap();
    busy.conn.execute_batch("BEGIN IMMEDIATE").unwrap();
    let t = Instant::now();
    for _ in 0..150 {
        assert_eq!(super::tests::get(addr, "/env", Some(&token)).0, 200);
    }
    assert!(t.elapsed() < Duration::from_secs(4), "{:?}", t.elapsed());
    busy.conn.execute_batch("COMMIT").unwrap();
    // What had its place in the line is written, the rest is lost.
    let written = || store(&p).read_log(500).unwrap().iter().map(|r| r.times).sum::<u32>();
    while written() < 10 {
        assert!(t.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(50));
    }
}
