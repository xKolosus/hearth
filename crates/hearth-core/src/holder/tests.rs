use super::launch::new_held_dir;
use super::*;
use crate::model::{LedgerRun, Provider, TokenUsage};
use crate::run_control::RunOutcome;
use crate::run_mode::RunMode;
use std::sync::mpsc::{channel, Receiver};
use std::time::Instant;

fn paths(home: &Path) -> HearthPaths {
    HearthPaths {
        agy_brain_dir: home.join("agy"),
        claude_projects_dir: home.join("claude"),
        hearth_state_dir: home.join("hearth"),
        code_roots: Vec::new(),
    }
}

fn request() -> RunRequest {
    RunRequest {
        provider: Provider::Anthropic,
        session_id: None,
        repo: "tide".into(),
        cwd: None,
        model: None,
        effort: None,
        mode: RunMode::Default,
        tag: None,
        prompt: "Sort the shells".into(),
        skip_permissions: false,
        handoff_from: None,
    }
}

fn finished(outcome: RunOutcome) -> RunEvent {
    let run = LedgerRun {
        run_id: "r".into(),
        timestamp: Utc::now(),
        provider: Provider::Anthropic,
        session_id: "s1".into(),
        repo: "tide".into(),
        tag: None,
        model: "m".into(),
        prompt: "Sort the shells".into(),
        response_preview: "Sorted".into(),
        status: "SUCCESS".into(),
        duration_secs: 1.0,
        tokens: TokenUsage::default(),
        images: Vec::new(),
        handoff_from: None,
        boxed: None,
    };
    RunEvent::Finished { run, outcome }
}

/// A program that waits for the next message of `session`, as far as anyone else can tell: it has the session's lock, and
/// gives it up when it is told to leave.
pub(crate) struct WaitingSeat {
    _door: door::Open,
}

pub(crate) fn waiting_seat(paths: &HearthPaths, session: &str) -> WaitingSeat {
    waiting_seat_of(paths, session, &[])
}

/// The same; its note names these processes.
pub(crate) fn waiting_seat_of(paths: &HearthPaths, session: &str, pids: &[u32]) -> WaitingSeat {
    let dir = warm::warm_dir(&paths.hearth_state_dir).join("waits");
    std::fs::create_dir_all(&dir).unwrap();
    let alive = claim_alive(&dir).unwrap().unwrap();
    let lock = crate::session_guard::try_lock(&paths.hearth_state_dir, session, (std::process::id(), None)).unwrap();
    let held = Mutex::new(Some((lock, alive)));
    let door = door::open(&dir, move |order| matches!(order, Order::Leave) && held.lock().unwrap().take().is_some()).unwrap();
    let note = serde_json::json!({ "session": session, "cwd": null, "pids": pids, "since": Utc::now() });
    std::fs::write(dir.join(warm::SEAT), note.to_string()).unwrap();
    WaitingSeat { _door: door }
}

#[test]
fn asking_whether_a_holder_lives_makes_no_lock() {
    let dir = tempfile::tempdir().unwrap();
    assert!(!is_alive(dir.path()) && !dir.path().join(ALIVE).exists());
    let held = claim_alive(dir.path()).unwrap().unwrap();
    assert!(is_alive(dir.path()));
    drop(held);
    assert!(!is_alive(dir.path()));
    assert!(!is_alive(&dir.path().join("gone")));
}

/// A task put down for a holder, as a window does.
fn offered(paths: &HearthPaths) -> (PathBuf, String) {
    let dir = new_held_dir(paths).unwrap();
    let task = HeldTask { request: request(), answers: true, sent_at: Utc::now(), model_shown: Some("Opus".into()) };
    std::fs::write(dir.join(OFFERED), serde_json::to_string(&task).unwrap()).unwrap();
    let id = dir.file_name().unwrap().to_string_lossy().to_string();
    (dir, id)
}

/// A holder on a thread, whose agent does what the test sends and ends when it is stopped or the test says so.
fn holder(paths: &HearthPaths, id: &str) -> (Sender<RunEvent>, std::thread::JoinHandle<Result<(), String>>) {
    let (say, script): (Sender<RunEvent>, Receiver<RunEvent>) = channel();
    let (paths, id) = (paths.clone(), id.to_string());
    let door = held_dir(&paths).join(&id).join(DOOR);
    let holding = std::thread::spawn(move || {
        hold_with(&paths, &id, |_, events, control| loop {
            if control.is_stop_requested() {
                let _ = events.send(finished(RunOutcome::StoppedByUser));
                return;
            }
            match script.recv_timeout(Duration::from_millis(5)) {
                Ok(event) => {
                    let end = matches!(event, RunEvent::Finished { .. });
                    let _ = events.send(event);
                    if end {
                        return;
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                // The agent went away without a word.
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
            }
        })
    });
    // A window that looked before it took its task would take that for one nobody will run.
    wait_for("its door", || door.exists());
    (say, holding)
}

fn wait_for(what: &str, mut there: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(10);
    while !there() {
        assert!(Instant::now() < until, "never came: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn words(noted: &[Noted]) -> String {
    noted.iter().filter_map(|n| match n { Noted::Event(RunEvent::Delta(t)) => Some(t.as_str()), _ => None }).collect()
}

#[test]
fn another_window_goes_on_where_the_first_one_was() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = paths(tmp.path());
    let (dir, id) = offered(&paths);
    let (agent, holding) = holder(&paths, &id);
    agent.send(RunEvent::SessionKnown("s1".into())).unwrap();
    agent.send(RunEvent::Delta("The shells\n\u{e9}".into())).unwrap();
    wait_for("its words", || held_runs(&paths).first().is_some_and(|r| words(&r.so_far).ends_with('\u{e9}')));
    assert_eq!(held_count(&paths), 1);
    assert!(hold(&paths, &id).is_err(), "one holder for a run");

    // The first window is gone. This one takes it up in the middle.
    let run = held_runs(&paths).remove(0);
    assert_eq!((run.task.request.prompt.as_str(), run.task.model_shown.as_deref()), ("Sort the shells", Some("Opus")));
    let control = RunControl::answering();
    let events = run.take_up(&control);
    assert!(control.is_held() && !control.is_stop_requested());
    agent.send(RunEvent::Delta(" are sorted".into())).unwrap();
    assert!(matches!(events.recv_timeout(Duration::from_secs(5)), Ok(RunEvent::Delta(t)) if t == " are sorted"), "only what is new");
    agent.send(finished(RunOutcome::Completed)).unwrap();
    assert!(matches!(events.recv_timeout(Duration::from_secs(5)), Ok(RunEvent::Finished { outcome: RunOutcome::Completed, .. })));
    holding.join().unwrap().unwrap();
    assert_eq!(held_count(&paths), 0);

    // Its end is known until a window has taken it in, then nothing is left.
    assert_eq!(held_runs(&paths).len(), 1);
    control.let_go();
    wait_for("its folder gone", || !dir.exists());
    assert!(held_runs(&paths).is_empty());
}

#[test]
fn a_stop_and_an_answer_reach_the_agent_and_only_with_the_secret() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = paths(tmp.path());
    let (dir, id) = offered(&paths);
    let (agent, holding) = holder(&paths, &id);
    let ask = crate::runner::sample_ask("Bash", serde_json::json!({ "command": "ls" }), serde_json::json!([]));
    agent.send(RunEvent::Asked(Box::new(ask.clone()))).unwrap();
    wait_for("the question", || held_runs(&paths).first().is_some_and(|r| r.so_far.len() == 1));

    // Someone who knows where it listens, and not the secret.
    let door = std::fs::read_to_string(dir.join(DOOR)).unwrap();
    let mut other: serde_json::Value = serde_json::from_str(&door).unwrap();
    other["token"] = "0".repeat(64).into();
    std::fs::write(dir.join(DOOR), other.to_string()).unwrap();
    assert_eq!(door::tell(&dir, Order::Stop), Some(false));
    std::fs::write(dir.join(DOOR), door).unwrap();
    assert!(!holding.is_finished());

    let control = RunControl::answering();
    let events = held_runs(&paths).remove(0).take_up(&control);
    // This agent has no input to write to, so nothing gets there; the question is taken off all the same, once.
    assert!(!control.answer(&ask, &AskReply::Allow));
    assert!(!control.say("m1", "and the pearls"));
    wait_for("the answer noted", || held_runs(&paths)[0].so_far.iter().any(|n| matches!(n, Noted::Answered(id) if *id == ask.id)));
    let noted = held_runs(&paths).remove(0).so_far.len();
    assert!(!control.answer(&ask, &AskReply::Allow));
    assert_eq!(held_runs(&paths)[0].so_far.len(), noted, "answered once");

    control.stop();
    assert!(matches!(events.recv_timeout(Duration::from_secs(5)), Ok(RunEvent::AskWithdrawn(id)) if id == ask.id), "every window hears of it");
    assert!(matches!(events.recv_timeout(Duration::from_secs(5)), Ok(RunEvent::Finished { outcome: RunOutcome::StoppedByUser, .. })));
    holding.join().unwrap().unwrap();
}

#[test]
fn a_run_nobody_took_never_starts_and_one_cut_off_says_so() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = paths(tmp.path());
    let (_, id) = offered(&paths);
    // The window ended right after it put the task down; the next one finds it.
    let run = held_runs(&paths).remove(0);
    assert!(hold_with(&paths, &id, |_, _, _| panic!("it must not run")).is_err());
    let events = run.take_up(&RunControl::answering());
    assert!(matches!(events.try_recv(), Ok(RunEvent::Failed(why)) if why.contains("before it began")));

    // A holder that was killed: its log just stops.
    let (dir, _) = offered(&paths);
    std::fs::rename(dir.join(OFFERED), dir.join(TASK)).unwrap();
    std::fs::write(dir.join(LOG), format!("{}\n{{\"event\":{{\"Del", serde_json::to_string(&Noted::Event(RunEvent::Delta("Half".into()))).unwrap())).unwrap();
    let run = held_runs(&paths).into_iter().find(|r| r.dir() == dir).unwrap();
    assert_eq!(words(&run.so_far), "Half");
    let events = run.take_up(&RunControl::answering());
    assert!(matches!(events.recv_timeout(Duration::from_secs(5)), Ok(RunEvent::Failed(why)) if why.contains("ended from outside")));
}

#[test]
fn an_agent_that_goes_away_without_a_word_ends_the_run() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = paths(tmp.path());
    let (_, id) = offered(&paths);
    let (agent, holding) = holder(&paths, &id);
    drop(agent);
    holding.join().unwrap().unwrap();
    let events = held_runs(&paths).remove(0).take_up(&RunControl::answering());
    assert!(matches!(events.try_recv(), Ok(RunEvent::Failed(_))));
}

/// A task handed over to Antigravity, held as a Claude turn is: the question comes to a window, its answer goes back.
#[cfg(windows)]
#[test]
fn what_antigravity_asks_is_answered_from_a_window() {
    use crate::acp::tests::{agy, Home};
    let home = Home::new();
    let dir = new_held_dir(&home.paths).unwrap();
    let task = HeldTask { request: home.request("tool run_command a.txt; say All is done"), answers: true, sent_at: Utc::now(), model_shown: None };
    std::fs::write(dir.join(OFFERED), serde_json::to_string(&task).unwrap()).unwrap();
    let (paths, bin, id) = (home.paths.clone(), agy(&home.root, ""), dir.file_name().unwrap().to_string_lossy().to_string());
    let holding = std::thread::spawn(move || {
        let ledger = Ledger::new(paths.clone());
        hold_with(&paths, &id, |request, events, control| drop(crate::acp::run(&bin, request, &ledger, &Some(events), control)))
    });
    wait_for("its door", || dir.join(DOOR).exists());

    let mut look = HeldLook::default();
    wait_for("the question on the phone", || look.now(&home.paths).first().is_some_and(|now| now.asks.len() == 1));
    let control = RunControl::answering();
    let events = held_since(&home.paths, &Default::default()).remove(0).take_up(&control);
    let ask = look.now(&home.paths).remove(0).asks.remove(0);
    assert_eq!((ask.wants.as_str(), ask.detail.as_str()), ("run a command", "write a.txt"));
    assert!(!control.say("m1", "and this"), "it takes no message while it works");
    assert!(!home.has("a.txt") && control.answer(&ask, &AskReply::Allow));
    let end = events.iter().find(|e| matches!(e, RunEvent::Finished { .. } | RunEvent::Failed(_)));
    assert!(matches!(&end, Some(RunEvent::Finished { run, outcome: RunOutcome::Completed }) if run.response_preview == "All is done"), "{end:?}");
    assert!(home.has("a.txt"));
    holding.join().unwrap().unwrap();
}

#[test]
fn quitting_stops_every_held_run() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = paths(tmp.path());
    let holders: Vec<_> = (0..3).map(|_| holder(&paths, &offered(&paths).1)).collect();
    wait_for("all three", || held_count(&paths) == 3 && folders_with_a_door(&paths) == 3);
    assert!(stop_held(&paths, Duration::from_secs(10)));
    for (_, holding) in holders {
        holding.join().unwrap().unwrap();
    }
}

fn folders_with_a_door(paths: &HearthPaths) -> usize {
    std::fs::read_dir(held_dir(paths)).unwrap().flatten().filter(|d| d.path().join(DOOR).exists()).count()
}

#[test]
fn a_question_waits_twelve_hours_and_names_stay_inside_the_folder() {
    let now = Utc::now();
    assert!(!waited_too_long(None, now));
    assert!(!waited_too_long(Some(now - chrono::Duration::hours(11)), now));
    assert!(waited_too_long(Some(now - chrono::Duration::hours(13)), now));
    let tmp = tempfile::tempdir().unwrap();
    for bad in ["", "..", "../other", "a\\b", "c:x"] {
        assert!(run_dir(&paths(tmp.path()), bad).is_err(), "{bad}");
    }
}

#[test]
fn everything_a_run_reports_can_be_written_down_and_read_again() {
    let ask = crate::runner::sample_ask("Bash", serde_json::json!({ "command": "ls" }), serde_json::json!([]));
    let all = vec![
        Noted::Event(RunEvent::Started { provider: Provider::Anthropic, repo: "tide".into() }),
        Noted::Event(RunEvent::Status(crate::model::SessionStatus::ToolUse("Bash".into()))),
        Noted::Event(RunEvent::Status(crate::model::SessionStatus::Answering)),
        Noted::Event(RunEvent::Asked(Box::new(ask.clone()))),
        Noted::Event(finished(RunOutcome::Failed { exit_code: Some(1) })),
        Noted::Said { id: "m".into(), text: "two\nlines".into(), at: Utc::now() },
        Noted::Answered("a".into()),
        Noted::StopAsked,
        Noted::Unanswered,
    ];
    for noted in all {
        let line = serde_json::to_string(&noted).unwrap();
        assert!(!line.contains('\n'));
        let again: Noted = serde_json::from_str(&line).unwrap();
        assert_eq!(format!("{again:?}"), format!("{noted:?}"));
    }
}

/// A run of `session` whose agent does what the test sends. What it is told comes out at the end.
pub(crate) struct StandIn {
    pub(crate) say: Sender<RunEvent>,
    holding: std::thread::JoinHandle<String>,
}

impl StandIn {
    pub(crate) fn new(paths: &HearthPaths, session: &str) -> StandIn {
        StandIn::in_mode(paths, session, RunMode::Default)
    }

    pub(crate) fn in_mode(paths: &HearthPaths, session: &str, mode: RunMode) -> StandIn {
        let dir = new_held_dir(paths).unwrap();
        let request = RunRequest { session_id: Some(session.into()), mode, ..request() };
        let task = HeldTask { request, answers: true, sent_at: Utc::now(), model_shown: None };
        std::fs::write(dir.join(OFFERED), serde_json::to_string(&task).unwrap()).unwrap();
        let id = dir.file_name().unwrap().to_string_lossy().to_string();
        let (say, script): (Sender<RunEvent>, Receiver<RunEvent>) = channel();
        let paths = paths.clone();
        let holding = std::thread::spawn(move || {
            let mut told = String::new();
            hold_with(&paths, &id, |_, events, control| {
                // Gives back every line it is given.
                let mut agent = std::process::Command::new("findstr");
                agent.arg("^").stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped());
                crate::model::hide_console_window(&mut agent);
                let mut agent = agent.spawn().unwrap();
                control.open_input(agent.stdin.take().unwrap(), String::new());
                while !control.is_stop_requested() {
                    match script.recv_timeout(Duration::from_millis(5)) {
                        Ok(event) => drop(events.send(event)),
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                        Err(_) => break,
                    }
                }
                control.close_input();
                std::io::Read::read_to_string(&mut agent.stdout.take().unwrap(), &mut told).unwrap();
                let _ = agent.wait();
                let _ = events.send(finished(RunOutcome::StoppedByUser));
            })
            .unwrap();
            told
        });
        wait_for("its door", || dir.join(DOOR).exists());
        StandIn { say, holding }
    }

    /// Everything the agent was told, once it has ended.
    pub(crate) fn told(self) -> String {
        drop(self.say);
        self.holding.join().unwrap()
    }
}

#[test]
fn whoever_only_looks_changes_nothing_and_sees_each_question_come_and_go() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = paths(tmp.path());
    let mut look = HeldLook::default();
    let (waits, _) = offered(&paths);
    assert!(look.now(&paths).is_empty() && waits.join(OFFERED).exists(), "it is its starter's still");
    let run = StandIn::new(&paths, "s1");
    assert_eq!(look.now(&paths)[0].session, "s1");
    let ask = crate::runner::sample_ask("Bash", serde_json::json!({ "command": "ls" }), serde_json::json!([]));
    run.say.send(RunEvent::Asked(Box::new(ask.clone()))).unwrap();
    wait_for("the question", || look.now(&paths)[0].asks == [ask.clone()]);

    // A window that is open takes it up, and learns of an answer given elsewhere.
    let known = std::collections::HashSet::new();
    let mut found = held_since(&paths, &known);
    assert_eq!(found.len(), 1, "not the one that waits for its starter");
    let events = found.remove(0).take_up(&RunControl::answering());
    let dir = look.now(&paths).remove(0).dir;
    assert!(held_since(&paths, &[dir.clone()].into()).is_empty());
    assert!(answer(&dir, &ask.id, &AskReply::Allow));
    assert!(matches!(events.recv_timeout(Duration::from_secs(5)), Ok(RunEvent::AskWithdrawn(id)) if id == ask.id));
    assert!(look.now(&paths)[0].asks.is_empty());
    assert!(run.told().contains("\"behavior\":\"allow\""));
    assert!(look.now(&paths).is_empty() && !waits.join(DONE).exists());
}
