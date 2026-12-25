//! One PC watching another: a real gateway inside TLS over 127.0.0.1, and the encrypted store's stand-in in memory.

use super::certificate::{new_text, read, Certificate};
use super::doors::start;
use super::machines::{add_machine_in, remove_machine_in, token};
use super::other_pc::probe_in;
use super::tests::{now, paths, store};
use super::*;
use crate::key_vault::Vault;
use crate::model::Provider;
use crate::paths::HearthPaths;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tempfile::TempDir;

/// What the other PC has now: its sessions, and what was said in each.
#[derive(Default)]
struct Board {
    name: String,
    sessions: Mutex<Vec<Value>>,
    said: Mutex<Vec<&'static str>>,
}

impl GatewaySource for Board {
    fn machine_name(&self) -> String {
        self.name.clone()
    }
    fn env(&self) -> Value {
        json!({"name": self.name})
    }
    fn sessions(&self) -> Value {
        json!({"sessions": *self.sessions.lock().unwrap()})
    }
    fn anvil(&self) -> Value {
        json!({})
    }
    fn session(&self, id: &str, after: Option<u64>) -> Option<Value> {
        self.sessions.lock().unwrap().iter().find(|s| s["id"] == id)?;
        let said = self.said.lock().unwrap();
        let from = after.unwrap_or(0) as usize;
        let items: Vec<Value> = said[from..].iter().map(|t| json!({"who": "agent", "text": t})).collect();
        Some(json!({"id": id, "items": items, "next": said.len(), "fresh": after.is_none(), "questions": [{"text": "Which?", "options": ["A", "B"]}]}))
    }
    fn usage(&self) -> Value {
        json!({})
    }
    fn stamps(&self) -> Stamps {
        HashMap::from([(Thing::Sessions, self.sessions.lock().unwrap().len() as u64 + 1)])
    }
}

fn row(id: &str, title: &str, needs_you: bool) -> Value {
    json!({"id": id, "title": title, "project": "orchard", "provider": "anthropic", "needs_you": needs_you, "doing": "Runs the tests", "last_activity": "2026-12-25T10:00:00Z"})
}

/// The PC that is watched.
struct Theirs {
    _tmp: TempDir,
    paths: HearthPaths,
    board: Arc<Board>,
    addr: SocketAddr,
    certificate: Certificate,
}

impl Theirs {
    fn new(name: &str) -> Theirs {
        let tmp = TempDir::new().unwrap();
        let (paths, certificate) = (paths(&tmp), read(&new_text().unwrap()).unwrap());
        let board = Arc::new(Board { name: name.into(), ..Board::default() });
        board.sessions.lock().unwrap().push(row("one", "Fix the search", false));
        let addr = start("127.0.0.1:0".parse().unwrap(), Gateway::new(store(&paths), board.clone()), Some(&certificate)).unwrap();
        Theirs { _tmp: tmp, paths, board, addr, certificate }
    }

    fn offer(&self, addr: SocketAddr, fingerprint: &str) -> String {
        let code = store(&self.paths).create_code("", now()).unwrap();
        PairOffer { addresses: vec![addr], code, fingerprint: Some(fingerprint.into()) }.text().unwrap()
    }

    fn code(&self) -> String {
        self.offer(self.addr, &self.certificate.fingerprint)
    }

    fn watchers(&self) -> Vec<String> {
        store(&self.paths).list(now()).unwrap().into_iter().map(|t| t.device).collect()
    }
}

/// The PC that watches.
struct Mine {
    _tmp: TempDir,
    paths: HearthPaths,
    vault: &'static Vault,
}

impl Mine {
    fn new() -> Mine {
        let tmp = TempDir::new().unwrap();
        // A link's threads can outlast the test.
        let vault = Box::leak(Box::new(Vault::for_test_in_memory(tmp.path().join("saved-keys"), Duration::from_millis(50))));
        Mine { paths: paths(&tmp), _tmp: tmp, vault }
    }

    fn add(&self, code: &str) -> Result<String, String> {
        add_machine_in(&self.paths, Some(self.vault), code, "Studio PC")
    }

    fn list(&self) -> Vec<MachineEntry> {
        list_machines(&self.paths).unwrap()
    }

    fn has_token(&self, fingerprint: &str) -> bool {
        token(Some(self.vault), fingerprint).unwrap().is_some()
    }

    fn file(&self) -> std::path::PathBuf {
        self.paths.hearth_state_dir.join("machines.json")
    }
}

/// Listens until `wanted` came, and gives everything up to it.
fn until(link: &Link, secs: u64, wanted: impl Fn(&Said) -> bool) -> Vec<Said> {
    let end = Instant::now() + Duration::from_secs(secs);
    let mut all = Vec::new();
    loop {
        all.extend(link.hear());
        if all.iter().any(&wanted) {
            return all;
        }
        assert!(Instant::now() < end, "after {secs} s only {all:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn titles(said: &[Said]) -> Vec<String> {
    let last = said.iter().rev().find_map(|s| match s {
        Said::Sessions(all) => Some(all),
        _ => None,
    });
    last.into_iter().flatten().map(|s| s.title.clone()).collect()
}

#[test]
fn a_pc_connects_with_the_code_and_follows_what_the_other_one_does() {
    let (theirs, mine) = (Theirs::new("Workshop"), Mine::new());
    let code = theirs.code();
    assert_eq!(mine.add(&format!("{}\n{}", &code[..40], &code[40..])).unwrap(), "Workshop", "also copied with a line break");
    assert_eq!(theirs.watchers(), ["studio-pc"]);
    let pc = mine.list().remove(0);
    let kept = token(Some(mine.vault), &theirs.certificate.fingerprint).unwrap().unwrap();
    assert!(!std::fs::read_to_string(mine.file()).unwrap().contains(kept.expose()), "the file holds no token");
    assert!(probe_in(&pc, Some(mine.vault)).unwrap() < Duration::from_secs(5));
    assert!(mine.add(&code).unwrap_err().contains("no longer works"), "a code works once");
    assert!(mine.has_token(&theirs.certificate.fingerprint), "and a spent one breaks nothing");

    let mut link = Link::with(&pc, Some(mine.vault));
    let said = until(&link, 10, |s| *s == Said::Reached);
    assert_eq!(titles(&said), ["Fix the search"]);
    theirs.board.sessions.lock().unwrap().push(row("two", "Second", true));
    let said = until(&link, 10, |s| matches!(s, Said::Sessions(all) if all.len() == 2));
    assert!(said.iter().any(|s| matches!(s, Said::Sessions(all) if all.last().is_some_and(|s| s.needs_you && s.provider == Provider::Anthropic))));

    // A conversation, and what is said in it next.
    theirs.board.said.lock().unwrap().push("Hello");
    let n = link.talk(Some("one"));
    let said = until(&link, 10, |s| matches!(s, Said::Page(..)));
    let Some(Said::Page(number, page)) = said.last() else { panic!("{said:?}") };
    assert_eq!((*number, page.fresh, page.items[0].text.as_str(), page.questions.len()), (n, true, "Hello", 1));
    theirs.board.said.lock().unwrap().push("Done");
    let new = |s: &Said| matches!(s, Said::Page(_, p) if !p.fresh && p.items.iter().map(|i| i.text.as_str()).eq(["Done"]));
    until(&link, 10, new);
    let n = link.talk(Some("gone"));
    until(&link, 10, |s| *s == Said::NoPage(n));
}

#[test]
fn another_machine_that_answers_gets_neither_the_code_nor_the_token() {
    let (theirs, stranger, mine) = (Theirs::new("Workshop"), Theirs::new("Workshop"), Mine::new());
    // The code names one PC, and another answers at its address.
    let refused = mine.add(&theirs.offer(stranger.addr, &theirs.certificate.fingerprint)).unwrap_err();
    assert!(refused.contains("does not answer"), "{refused}");
    assert!(mine.list().is_empty() && !mine.has_token(&theirs.certificate.fingerprint) && stranger.watchers().is_empty());
    // The same later, with a token that is good.
    mine.add(&theirs.code()).unwrap();
    let mut pc = mine.list().remove(0);
    pc.addresses = vec![stranger.addr];
    assert!(probe_in(&pc, Some(mine.vault)).is_err());
    let link = Link::with(&pc, Some(mine.vault));
    let said = until(&link, 15, |s| *s == Said::Lost);
    assert_eq!(said, [Said::Lost], "nothing of the stranger's is shown");
    assert!(mine.has_token(&theirs.certificate.fingerprint));
}

#[test]
fn removed_there_or_here_it_stops_at_once_and_the_key_is_gone() {
    let (theirs, mine) = (Theirs::new("Workshop"), Mine::new());
    mine.add(&theirs.code()).unwrap();
    let pc = mine.list().remove(0);
    let link = Link::with(&pc, Some(mine.vault));
    until(&link, 10, |s| *s == Said::Reached);
    store(&theirs.paths).revoke("studio-pc").unwrap();
    let t = Instant::now();
    until(&link, 5, |s| *s == Said::PutOut);
    assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
    assert!(!mine.has_token(&theirs.certificate.fingerprint));
    assert_eq!(mine.list(), std::slice::from_ref(&pc), "it stays listed, to be connected again");
    assert_eq!(probe_in(&pc, Some(mine.vault)).unwrap_err(), "connect it again");
    until(&Link::with(&pc, Some(mine.vault)), 5, |s| *s == Said::PutOut);

    // Connected again it is still one PC.
    assert_eq!(mine.add(&theirs.code()).unwrap(), "Workshop");
    assert_eq!(mine.list().len(), 1);
    let link = Link::with(&pc, Some(mine.vault));
    until(&link, 10, |s| *s == Said::Reached);
    let ends = link.has_ended();
    drop(link);
    let t = Instant::now();
    while !ends() {
        assert!(t.elapsed() < Duration::from_secs(3), "its threads go on");
        std::thread::sleep(Duration::from_millis(10));
    }
    remove_machine_in(&mine.paths, Some(mine.vault), "WORKSHOP").unwrap();
    assert!(mine.list().is_empty() && !mine.has_token(&theirs.certificate.fingerprint));
    assert!(remove_machine_in(&mine.paths, Some(mine.vault), "Workshop").unwrap_err().contains("no PC named"));
}

/// Stands between the two PCs. While `asleep` it takes everything and answers nothing, as a cable that was pulled.
fn wire(to: SocketAddr) -> (SocketAddr, Arc<AtomicBool>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let (at, asleep) = (listener.local_addr().unwrap(), Arc::new(AtomicBool::new(false)));
    let flag = asleep.clone();
    std::thread::spawn(move || {
        for near in listener.incoming().flatten() {
            let far = TcpStream::connect(to).unwrap();
            for (mut from, mut to) in [(near.try_clone().unwrap(), far.try_clone().unwrap()), (far, near)] {
                let asleep = flag.clone();
                std::thread::spawn(move || {
                    let mut buf = [0u8; 4096];
                    while let Ok(n @ 1..) = from.read(&mut buf) {
                        if asleep.load(SeqCst) {
                            continue;
                        }
                        if to.write_all(&buf[..n]).is_err() {
                            break;
                        }
                    }
                    if !asleep.load(SeqCst) {
                        let _ = to.shutdown(std::net::Shutdown::Write);
                    }
                });
            }
        }
    });
    (at, asleep)
}

#[test]
fn a_pc_that_falls_asleep_is_noticed_within_seconds_and_read_again_when_it_wakes() {
    let (theirs, mine) = (Theirs::new("Workshop"), Mine::new());
    let (at, asleep) = wire(theirs.addr);
    mine.add(&theirs.offer(at, &theirs.certificate.fingerprint)).unwrap();
    let link = Link::with(&mine.list()[0], Some(mine.vault));
    until(&link, 10, |s| *s == Said::Reached);
    asleep.store(true, SeqCst);
    let t = Instant::now();
    until(&link, 30, |s| *s == Said::Lost);
    println!("MEASURED out of reach after {:?}", t.elapsed());
    assert!(t.elapsed() < Duration::from_secs(25), "a waiting request alone would take longer: {:?}", t.elapsed());
    theirs.board.sessions.lock().unwrap().push(row("two", "Meanwhile", false));
    asleep.store(false, SeqCst);
    let said = until(&link, 20, |s| *s == Said::Reached);
    assert_eq!(titles(&said), ["Fix the search", "Meanwhile"]);
}

#[test]
fn an_entry_from_before_the_encryption_loses_its_token_and_is_connected_again() {
    let (theirs, mine) = (Theirs::new("Workshop"), Mine::new());
    std::fs::create_dir_all(&mine.paths.hearth_state_dir).unwrap();
    std::fs::write(mine.file(), r#"[{"name": "workshop", "addr": "192.168.1.20:7480", "token": "made-up-old-token"}]"#).unwrap();
    let old = mine.list();
    assert_eq!((old[0].name.as_str(), &old[0].fingerprint), ("workshop", &None));
    assert!(!std::fs::read_to_string(mine.file()).unwrap().contains("made-up-old-token"));
    assert_eq!(probe_in(&old[0], Some(mine.vault)).unwrap_err(), "connect it again");
    until(&Link::with(&old[0], Some(mine.vault)), 5, |s| *s == Said::PutOut);
    mine.add(&theirs.code()).unwrap();
    assert_eq!(mine.list().len(), 1, "in the old one's place");
    // Two PCs of one name are told apart.
    let other = Theirs::new("Workshop");
    assert_eq!(mine.add(&other.code()).unwrap(), "Workshop 2");
    assert_eq!(mine.list().len(), 2);
}

#[test]
fn nothing_is_spent_or_overwritten_when_it_cannot_be_kept() {
    let (theirs, mine) = (Theirs::new("Workshop"), Mine::new());
    let code = theirs.code();
    assert!(add_machine_in(&mine.paths, None, &code, "me").unwrap_err().contains("encrypted store"));
    std::fs::create_dir_all(&mine.paths.hearth_state_dir).unwrap();
    std::fs::write(mine.file(), "{ not json").unwrap();
    assert!(list_machines(&mine.paths).is_err() && mine.add(&code).is_err());
    assert!(remove_machine_in(&mine.paths, Some(mine.vault), "x").is_err());
    assert_eq!(std::fs::read_to_string(mine.file()).unwrap(), "{ not json");
    // What is wrong in it is not quoted: an old file holds tokens.
    std::fs::write(mine.file(), r#"[{"name": {"token": "made-up-old-token"}}]"#).unwrap();
    assert!(!list_machines(&mine.paths).unwrap_err().contains("made-up"));
    std::fs::remove_file(mine.file()).unwrap();
    assert!(theirs.watchers().is_empty());
    assert_eq!(mine.add(&code).unwrap(), "Workshop", "the code is still good");
}

/// One that sends a byte now and then never lets a single wait run out.
#[test]
fn a_connection_that_only_trickles_is_given_up() {
    let there = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = there.local_addr().unwrap();
    std::thread::spawn(move || {
        let Ok((mut line, _)) = there.accept() else { return };
        let long_record = [22, 3, 3, 0x40, 0].into_iter().chain(std::iter::repeat(0));
        for byte in long_record.take(100) {
            if line.write_all(&[byte]).is_err() {
                return;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    });
    let t = Instant::now();
    assert!(super::other_pc::Pc::new(&"ab".repeat(32), vec![addr]).unwrap().post("/pair", &json!({})).is_err());
    assert!(t.elapsed() < Duration::from_secs(6), "{:?}", t.elapsed());
}

#[test]
fn what_the_other_pc_says_arrives_without_characters_that_deceive() {
    let (theirs, mine) = (Theirs::new("ev\u{202e}il\u{7} PC"), Mine::new());
    *theirs.board.sessions.lock().unwrap() = vec![
        row("one", "Pay\u{202e}fdp.\u{1b}[31m\nnow", false),
        json!({"id": "two", "provider": "of-another-time"}),
        // A platform that was never added here: its name would be kept for good.
        json!({"id": "three", "title": "T", "provider": "api-of-the-other-pc"}),
        json!({"title": 7}),
    ];
    theirs.board.said.lock().unwrap().push("a\u{202e}b\n\u{1b}]8;;x\u{7}c");
    assert_eq!(mine.add(&theirs.code()).unwrap(), "evil PC");
    let mut link = Link::with(&mine.list()[0], Some(mine.vault));
    link.talk(Some("one"));
    // The two come in any order.
    let (mut said, end) = (Vec::new(), Instant::now() + Duration::from_secs(10));
    let page = loop {
        said.extend(link.hear());
        let page = said.iter().find_map(|s| if let Said::Page(_, p) = s { Some(p.clone()) } else { None });
        if let Some(page) = page.filter(|_| !titles(&said).is_empty()) {
            break page;
        }
        assert!(Instant::now() < end, "{said:?}");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(titles(&said), ["Payfdp.[31mnow"]);
    assert_eq!(page.items[0].text, "ab\n]8;;xc");
}
