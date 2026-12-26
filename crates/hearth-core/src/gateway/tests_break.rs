//! Attacks that got through once, by one who set out to break in. None of them does now.
use super::tests::{get, paths, rec};
use super::tests_watch::{Desk, OPEN};
use crate::model::SessionStatus;
use std::time::{Duration, Instant};

/// What is kept for the next caller was made for the projects as they were.
#[test]
fn a_project_made_private_is_gone_from_every_answer_at_once() {
    let desk = Desk::new();
    let p = paths(&desk.tmp);
    let mut busy = rec("seen", Some(OPEN), "open");
    busy.status = SessionStatus::Answering;
    desk.scanned(vec![busy]);
    let before = desk.ok("/env");
    assert!(before["projects"].to_string().contains("\"open\"") && before["sessions_running"] == 1, "{before}");

    let mut cfg = crate::HearthConfig::load(&p);
    cfg.machine.projects[0].private = true;
    cfg.save(&p).unwrap();
    assert_eq!(get(desk.addr, "/session?id=seen", Some(&desk.token)).0, 404, "the conversation is kept back at once");
    assert!(!desk.ok("/sessions").to_string().contains("seen"));

    let after = desk.ok("/env");
    assert!(!after["projects"].to_string().contains("\"open\"") && after["sessions_running"] == 0, "{after}");
}

/// Any program of any account on this PC can knock at a holder's door. Without the secret it is sent away, however slowly
/// it speaks, and the turn's own orders still get through.
#[test]
fn whoever_drips_bytes_at_a_holders_door_is_sent_away() {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpStream;
    let tmp = tempfile::TempDir::new().unwrap();
    let p = paths(&tmp);
    let run = crate::holder::tests::StandIn::new(&p, "s1");
    let dir = std::fs::read_dir(p.hearth_state_dir.join("held")).unwrap().next().unwrap().unwrap().path();
    let door: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("door.json")).unwrap()).unwrap();
    let port = door["port"].as_u64().unwrap() as u16;
    let mut held: Vec<TcpStream> = (0..200).map(|_| TcpStream::connect(("127.0.0.1", port)).unwrap()).collect();
    for _ in 0..6 {
        for s in &mut held {
            let _ = s.write_all(b" ");
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    let mut still_heard = 0;
    for s in &mut held {
        let _ = s.write_all(b"{\"token\":\"not-it\",\"order\":\"stop\"}\n");
        s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut reply = String::new();
        still_heard += usize::from(BufReader::new(&*s).read_line(&mut reply).is_ok() && !reply.is_empty());
    }
    assert_eq!(still_heard, 0);
    assert!(crate::holder::say(&dir, "m1", "Are you still there?"), "its own orders still get through");
    assert!(run.told().contains("Are you still there?"));
}

/// Each answer looks at the held runs, and a phone that begins turns while no window is open leaves a folder for each.
#[test]
fn a_run_that_has_ended_is_read_once() {
    let tmp = tempfile::TempDir::new().unwrap();
    let p = paths(&tmp);
    let run = crate::holder::tests::StandIn::new(&p, "s1");
    let held = p.hearth_state_dir.join("held");
    let first = std::fs::read_dir(&held).unwrap().next().unwrap().unwrap().path();
    run.told();
    for n in 0..400 {
        let copy = held.join(format!("20261225-000000000-1-{n}"));
        std::fs::create_dir_all(&copy).unwrap();
        for name in ["task.json", "log.jsonl"] {
            std::fs::copy(first.join(name), copy.join(name)).unwrap();
        }
    }
    let mut look = crate::holder::HeldLook::default();
    let t = Instant::now();
    assert!(look.now(&p).is_empty(), "all of them have ended");
    let first_look = t.elapsed();
    let t = Instant::now();
    for _ in 0..10 {
        look.now(&p);
    }
    let each = t.elapsed() / 10;
    assert!(each * 5 < first_look, "first {first_look:?}, each later one {each:?}");
}
