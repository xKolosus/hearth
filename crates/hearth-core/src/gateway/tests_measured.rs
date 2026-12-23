//! Run by hand with `--ignored --nocapture`: real answers and numbers for a report.

use super::tests::{get, raw, rec};
use super::tests_watch::{mark_of, session, Desk, OPEN};
use crate::model::{MessagePreview, QuestionPrompt, SessionStatus};
use std::time::{Duration, Instant};

#[test]
#[ignore]
fn measured_one_answer_of_each_request() {
    let desk = Desk::new();
    let path = desk.transcript("a.jsonl", &[("user", "Use ghp_Ab3dEf6hIj9kLm2nOp5q to look"), ("assistant", "The tests pass.")]);
    let mut s = session("6f1c2d3e-0001", OPEN, &path);
    s.status = SessionStatus::Waiting;
    s.pending_questions = vec![QuestionPrompt { question: "Which one?".into(), options: vec!["A".into(), "B".into()], is_multi_select: false }];
    let mut busy = rec("6f1c2d3e-0002", Some(OPEN), "open");
    busy.status = SessionStatus::Answering;
    busy.work.doing = Some("Reading b.rs".into());
    let first = desk.ok("/changes");
    desk.scanned(vec![s, busy]);
    let changed = desk.ok(&format!("/changes?since={}", mark_of(&first)));
    let page = desk.ok("/session?id=6f1c2d3e-0001");
    let next = format!("/session?id=6f1c2d3e-0001&after={}", page["next"]);
    for path in ["/sessions", "/session?id=6f1c2d3e-0001", &next, "/anvil", "/usage", "/session?id=nobody"] {
        println!("ANSWER GET {path}\n{:?}", get(desk.addr, path, Some(&desk.token)));
    }
    println!("ANSWER GET /changes\n{first}\nANSWER GET /changes?since={}\n{changed}", mark_of(&first));
    let code = desk.store().create_code("tablet", chrono::Utc::now().timestamp()).unwrap();
    let body = format!("{{\"code\":\"{code}\"}}");
    println!("ANSWER POST /pair\n{:?}", raw(desk.addr, format!("POST /pair HTTP/1.1\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes()));
}

/// 400 stored sessions with the messages and plans a real store holds, and one phone that waits half a minute.
#[test]
#[ignore]
fn measured_reading_while_one_phone_waits() {
    let desk = Desk::new();
    let text = "A line of an answer, as long as most of them are in practice. ".repeat(12);
    let sessions = (0..400)
        .map(|n| {
            let mut s = rec(&format!("s-{n}"), Some(OPEN), "open");
            s.last_message = text.clone();
            s.recent_messages = (0..6)
                .map(|_| MessagePreview { role: "assistant".into(), text: text.clone(), timestamp: None, tool_name: None })
                .collect();
            s
        })
        .collect();
    desk.scanned(sessions);
    let mut mark = mark_of(&desk.ok("/changes"));
    desk.looks.lock().unwrap().clear();
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(30) {
        mark = mark_of(&desk.ok(&format!("/changes?since={mark}")));
    }
    let mut looks = desk.looks.lock().unwrap().clone();
    let (all, busy) = (t.elapsed().as_secs_f64(), looks.iter().sum::<Duration>().as_secs_f64());
    looks.sort();
    println!(
        "MEASURED {all:.0} s waiting: {} looks, {:.1} ms in the middle, {:.1} ms at most, {:.2}% of the time",
        looks.len(),
        looks[looks.len() / 2].as_secs_f64() * 1e3,
        looks[looks.len() - 1].as_secs_f64() * 1e3,
        busy / all * 100.0
    );
}
