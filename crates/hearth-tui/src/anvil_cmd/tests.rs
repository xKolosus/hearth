use super::format::{format_message, format_outbox, weight_label};
use super::*;
use chrono::TimeZone;
use hearth_core::anvil::{Budget, Load, Slot};
use hearth_core::serve::{HoldAge, StatusView};
use hearth_core::NeedsAction;

fn slot(id: u64, state: SlotState, holder: &str, w: Weight) -> Slot {
    let t0 = Utc.with_ymd_and_hms(2026, 12, 13, 17, 0, 0).unwrap();
    Slot {
        id,
        holder: holder.into(),
        provider: None,
        repo: "hearth".into(),
        command: "cargo test -p hearth-core".into(),
        kind: JobKind::Test,
        weight: w,
        pid: 1,
        expected_secs: Some(900),
        state,
        lease_expires_at: t0,
        created_at: t0,
        started_at: (state == SlotState::Running).then_some(t0),
        ended_at: None,
        night_only: false,
        night_skip: false,
        failed: None,
        session: None,
        name: None,
    }
}

#[test]
fn a_job_counted_for_less_still_gets_the_cores_it_asked_for() {
    assert_eq!(jobs_at_once(Some(3), 1, 4), 3, "the queue counts it for one, as it uses on average");
    assert_eq!(jobs_at_once(None, 2, 4), 2);
    assert_eq!(jobs_at_once(Some(64), 4, 4), 4, "never the cores kept for the person");
}

#[test]
fn weights_read_as_cores_ram_and_disk_or_alone() {
    assert_eq!(weight_label(&Weight::new(4, 4096, DiskLoad::Heavy)), "4c 4.0G disk");
    assert_eq!(weight_label(&Weight::new(1, 512, DiskLoad::Light)), "1c 0.5G");
    assert_eq!(weight_label(&Weight::exclusive()), "alone");
}

#[test]
fn the_queue_prints_a_summary_and_a_table_in_status_style() {
    let w = Weight::new(4, 4096, DiskLoad::Heavy);
    let status = StatusView {
        summary: hearth_core::anvil::BudgetSummary {
            budget: Budget { cores: 4, ram_mb: 13 * 1024 },
            in_use: Load { cores: 4, ram_mb: 4096, disk_heavy: 1, exclusive: false, running: 1 },
            queued: 1,
            free_cores: 0,
            free_ram_mb: 9 * 1024,
        },
        slots: vec![
            SlotView { slot: slot(12, SlotState::Running, "hearth", w), position: None, deferred: None, waits_for: None },
            SlotView { slot: slot(13, SlotState::Queued, "props", w), position: Some(1), deferred: None, waits_for: None },
        ],
        unread: vec![("neon-1".into(), 2)],
        holds: vec![],
    };
    let now = Utc.with_ymd_and_hms(2026, 12, 13, 17, 12, 5).unwrap();
    let text = format_status(&status, now);
    assert!(text.starts_with(
        "ANVIL · 4 cores, 13.0 GB for jobs · in use 4 cores, 4.0 GB · 1 running · 1 queued\n"
    ));
    assert!(text.contains("MAILBOX · 2 unread for 1 sessions"));
    assert!(text.contains("RUNNING"));
    assert!(text.contains("QUEUED #1"));
    assert!(text.contains("4c 4.0G disk"));
    assert!(text.contains("cargo test -p hearth-core"));
    assert!(text.contains("HELD"), "each hold's age has its column");
    assert!(!text.contains("keep limit"), "12 min is within a 15 min job's 30 min keep");
}

#[test]
fn a_hold_past_its_keep_limit_is_flagged_with_its_age() {
    let w = Weight::new(4, 4096, DiskLoad::Heavy);
    let status = StatusView {
        summary: hearth_core::anvil::BudgetSummary {
            budget: Budget { cores: 4, ram_mb: 13 * 1024 },
            in_use: Load { cores: 4, ram_mb: 4096, disk_heavy: 1, exclusive: false, running: 1 },
            queued: 0,
            free_cores: 0,
            free_ram_mb: 9 * 1024,
        },
        slots: vec![SlotView {
            slot: slot(12, SlotState::Running, "hearth (mcp)", w),
            position: None,
            deferred: None, waits_for: None,
        }],
        unread: vec![],
        holds: vec![],
    };
    let now = Utc.with_ymd_and_hms(2026, 12, 13, 18, 5, 0).unwrap();
    let text = format_status(&status, now);
    assert!(
        text.contains("Slot 12 (hearth (mcp)) has been held 1h 05m, past its 30 min keep limit"),
        "{text}"
    );
    let served = StatusView {
        holds: vec![HoldAge { id: 12, held_secs: 600, past_keep_limit: false, backfilled: false }],
        ..status
    };
    assert!(
        !format_status(&served, now).contains("keep limit"),
        "serve's own figure is used when sent"
    );
}

#[test]
fn a_backfilled_slot_says_so_under_its_row() {
    let w = Weight::new(1, 1024, DiskLoad::Light);
    let status = StatusView {
        summary: hearth_core::anvil::BudgetSummary {
            budget: Budget { cores: 4, ram_mb: 13 * 1024 },
            in_use: Load { cores: 1, ram_mb: 1024, disk_heavy: 0, exclusive: false, running: 1 },
            queued: 1,
            free_cores: 3,
            free_ram_mb: 12 * 1024,
        },
        slots: vec![
            SlotView { slot: slot(20, SlotState::Running, "gate", w), position: None, deferred: None, waits_for: None },
            SlotView { slot: slot(21, SlotState::Queued, "props", w), position: Some(1), deferred: None, waits_for: None },
        ],
        unread: vec![],
        holds: vec![
            HoldAge { id: 20, held_secs: 60, past_keep_limit: false, backfilled: true },
            HoldAge { id: 21, held_secs: 600, past_keep_limit: false, backfilled: false },
        ],
    };
    let now = Utc.with_ymd_and_hms(2026, 12, 13, 17, 1, 0).unwrap();
    let text = format_status(&status, now);
    let lines: Vec<&str> = text.lines().collect();
    let row = lines.iter().position(|l| l.starts_with("20 ")).unwrap();
    assert!(lines[row + 1].contains("backfilled"), "{text}");
    assert_eq!(text.matches("backfilled").count(), 1, "only the backfilled slot says so: {text}");
    let older = StatusView { holds: vec![], ..status };
    assert!(!format_status(&older, now).contains("backfilled"), "an older serve sends no flag");
}

#[test]
fn the_outbox_shows_who_got_what_and_when_it_was_read() {
    let t0 = Utc.with_ymd_and_hms(2026, 12, 13, 17, 0, 0).unwrap();
    let msg = |id, read: Option<i64>| hearth_core::AgentMessage {
        id,
        from_provider: Some(Provider::Anthropic),
        from_session_id: Some("claude-1".into()),
        to_provider: Some(Provider::Google),
        to_session_id: "neon-1".into(),
        repo: Some("hearth".into()),
        body: "Anvil landed:\nrun hearth anvil".into(),
        created_at: t0,
        read_at: read.map(|s| t0 + chrono::Duration::seconds(s)),
        needs_action: NeedsAction::None,
        depth: 0,
        sender: hearth_core::mailbox::SenderCheck::Checked,
        from_person: false,
    };
    let flagged = hearth_core::AgentMessage { needs_action: NeedsAction::Build, ..msg(3, None) };
    let one = format_message(&flagged, t0 + chrono::Duration::seconds(90));
    assert!(one.contains(" · hearth\n[Hearth mail #3 from claude-1 (claude) [build], "), "{one}");
    assert!(one.contains(hearth_core::mailbox::NOTICE), "the body comes in its frame: {one}");
    assert!(
        one.ends_with("Anvil landed:\nrun hearth anvil\n>>> end of Hearth message #3\n\n"),
        "the whole body: {one}"
    );
    let away = std::collections::HashSet::from([4]);
    let text = format_outbox(&[msg(4, None), msg(1, Some(4))], &away);
    assert!(text.contains("put away") && !text.contains("unread"), "{text}");
    assert!(text.ends_with("put away: the session stayed closed. It is shown if the session opens again.\n"), "{text}");
    let text = format_outbox(&[msg(2, None), msg(1, Some(4))], &away);
    assert!(!text.contains("put away"), "{text}");
    assert!(text.starts_with("ID     TO"));
    assert!(text.contains("unread"));
    assert!(text.contains("Anvil landed: run hearth anvil"), "newlines folded: {text}");
    assert!(format_outbox(&[], &away).starts_with("Nothing sent yet"));
}

fn sample_run() -> RunArgs {
    RunArgs {
        kind: KindArg::Test,
        cores: None,
        ram_mb: None,
        disk: None,
        exclusive: false,
        repo: Some("hearth".into()),
        holder: None,
        name: Some("Tests for the search page".into()),
        provider: None,
        minutes: Some(15),
        max_minutes: None,
        now: false,
        build_lock: false,
        no_wait: false,
        wait_minutes: None,
        command: vec!["cargo".into(), "test".into()],
    }
}

#[test]
fn run_flags_set_a_weight_only_when_given() {
    let base = sample_run();
    assert_eq!(base.weight(), None);
    let ask = base.ask(7);
    assert_eq!(
        (ask.holder.as_str(), ask.command.as_str(), ask.expected_secs, ask.pid, ask.strict),
        ("hearth", "cargo test", Some(900), 7, false)
    );
    assert_eq!(ask.name.as_deref(), Some("Tests for the search page"));
    assert!(RunArgs { build_lock: true, ..base.clone() }.ask(7).strict, "--build-lock keeps its place");
    let two = RunArgs { cores: Some(2), ..base.clone() };
    assert_eq!(two.weight(), Some(Weight::new(2, 4096, DiskLoad::Heavy)));
    assert!(RunArgs { exclusive: true, ..base }.weight().unwrap().exclusive);
}

#[test]
fn the_build_lock_is_written_only_for_allowed_repos_and_a_known_file() {
    let lock = PathBuf::from(r"D:\tools\parrots\build.lock");
    let mut s = AnvilSettings::default();
    assert!(build_lock_path(&s, "hearth").unwrap_err().contains("needs the lock file"));
    s.external_lock = Some(lock.clone());
    assert!(
        build_lock_path(&s, "hearth").unwrap_err().contains("not allowed for hearth"),
        "empty list: never"
    );
    s.write_lock_for = vec!["hearth".into()];
    assert_eq!(build_lock_path(&s, "hearth"), Ok(lock));
    assert!(build_lock_path(&s, "parrots").is_err(), "the pilot is Hearth's builds only");
}

#[test]
fn a_no_wait_run_never_waits_in_the_queue_but_a_plain_run_does() {
    let w = Weight::new(4, 4096, DiskLoad::Heavy);
    let queued = SlotView { slot: slot(14, SlotState::Queued, "hearth", w), position: Some(1), deferred: None, waits_for: None };
    let running = SlotView { slot: slot(15, SlotState::Running, "hearth", w), position: None, deferred: None, waits_for: None };
    let why = may_start(true, &queued).unwrap_err();
    assert!(why.starts_with("MACHINE BUSY: slot 14 would wait #1"), "{why}");
    assert_eq!(may_start(true, &running), Ok(()));
    assert_eq!(may_start(false, &queued), Ok(()), "without --no-wait, waiting is the point");
}

/// A serve that answers from a script and records what it was asked.
pub(super) struct Scripted<F: FnMut(&Request) -> Result<Response, String>> {
    answer: F,
    pub(super) asked: Vec<Request>,
}

impl<F: FnMut(&Request) -> Result<Response, String>> Serve for Scripted<F> {
    fn call(&mut self, req: Request) -> Result<Response, String> {
        self.asked.push(req.clone());
        (self.answer)(&req)
    }
}

pub(super) fn scripted<F: FnMut(&Request) -> Result<Response, String>>(answer: F) -> Scripted<F> {
    Scripted { answer, asked: Vec::new() }
}

const QUICK: Pace = Pace {
    poll: Duration::from_millis(1),
    progress: Duration::from_secs(60),
    retry_for: Duration::from_millis(50),
    heartbeat: Duration::from_millis(5),
};

pub(super) fn view(id: u64, state: SlotState, position: Option<usize>) -> SlotView {
    SlotView { slot: slot(id, state, "hearth", Weight::new(4, 4096, DiskLoad::Heavy)), position, deferred: None, waits_for: None }
}

fn as_slot(v: SlotView) -> Result<Response, String> {
    Ok(Response::Slot { view: v, secret: None })
}

fn plan<'a>(lock: Option<&'a Path>, others: &'a [PathBuf]) -> TurnPlan<'a> {
    TurnPlan { no_wait: false, wait: None, lock: lock.map(|p| (p, 15)), others }
}

fn released(asked: &[Request], id: u64) -> bool {
    asked.iter().any(|r| matches!(r, Request::Release { id: i, secret: Some(s), .. } if *i == id && s == "s3"))
}

#[test]
fn wait_minutes_cancels_the_slot_and_exits_75() {
    let mut srv = scripted(|_| as_slot(view(20, SlotState::Queued, Some(2))));
    let wait = TurnPlan { wait: Some((5, Instant::now())), ..plan(None, &[]) };
    let mut out = Vec::new();
    let turn = take_turn(&mut srv, view(20, SlotState::Queued, Some(2)), &Some("s3".into()), &wait, QUICK, &mut out);
    assert!(matches!(turn, Ok(Turn::Out(75))), "{turn:?}");
    assert!(released(&srv.asked, 20), "{:?}", srv.asked);
    let text = String::from_utf8(out).unwrap();
    assert_eq!(text.matches("hearth wait 10m --slot 20").count(), 1, "named once: {text}");
    assert!(text.contains("Slot 20 queued #2") && text.contains("Waited 5 min without a turn: cancelled slot 20."), "{text}");
}

/// Seen on 26 Dec: this PC ran out of memory, the waiting run could not say that it was still there, and it gave up.
#[test]
fn a_run_whose_slot_lapsed_while_it_waited_asks_again() {
    let mut id = 30;
    let mut srv = scripted(|req| match req {
        Request::RequestSlot { .. } => {
            id += 1;
            Ok(Response::Slot { view: view(id, SlotState::Queued, Some(1)), secret: Some("s3".into()) })
        }
        Request::Heartbeat { id: 31 } => Ok(Response::error("slot 31 is already expired")),
        Request::Heartbeat { id: 32 } => as_slot(view(32, SlotState::Running, None)),
        other => Err(format!("unexpected {other:?}")),
    });
    let ask = sample_run().ask(1);
    let mut out = Vec::new();
    let mut readied = Vec::new();
    let ready = |id| Ok(readied.push(id));
    let turn = turn_for(&mut srv, &ask, &plan(None, &[]), QUICK, &mut out, ready);
    let Ok((Turn::Go(v, None), Some(_), ())) = turn else { panic!("{turn:?}") };
    let tokens: Vec<_> = srv.asked.iter().filter_map(|r| if let Request::RequestSlot { ask } = r { ask.client_token.clone() } else { None }).collect();
    assert_eq!((v.slot.id, readied), (32, vec![31, 32]));
    assert!(tokens.len() == 2 && tokens[0] != tokens[1], "a new request, not the lapsed slot again");
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("Slot 31 lapsed while this PC was too busy to answer: asking again."), "{text}");
}

#[test]
fn a_waiting_run_speaks_when_something_changed_and_seldom_otherwise() {
    let run = |progress: Duration, whys: &[(usize, &str)]| {
        let views: Vec<SlotView> = whys
            .iter()
            .map(|(place, why)| SlotView { waits_for: Some(why.to_string()), ..view(20, SlotState::Queued, Some(*place)) })
            .collect();
        let mut next = views[1..].to_vec().into_iter();
        let mut srv = scripted(move |_| as_slot(next.next().unwrap_or_else(|| view(20, SlotState::Running, None))));
        let mut out = Vec::new();
        let pace = Pace { progress, ..QUICK };
        let turn = take_turn(&mut srv, views[0].clone(), &Some("s3".into()), &plan(None, &[]), pace, &mut out);
        assert!(matches!(turn, Ok(Turn::Go(..))), "{turn:?}");
        let text = String::from_utf8(out).unwrap();
        text.lines().filter(|l| l.starts_with("Slot 20 queued")).map(str::to_string).collect::<Vec<_>>()
    };
    let cores = "waits for cores: needs 4, 1 free";
    let said = run(
        Duration::from_secs(60),
        &[(2, cores), (2, cores), (2, "waits for cores: needs 4, 2 free"), (2, "waits behind #1 in line, which goes next"), (1, cores), (1, cores)],
    );
    assert_eq!(said.len(), 3, "the start, the new reason, the new place: {said:?}");
    assert!(said[0].ends_with(cores) && said[1].contains("#2") && said[1].ends_with("goes next") && said[2].contains("#1"), "{said:?}");
    let said = run(Duration::ZERO, &[(1, cores), (1, cores)]);
    assert!(said.len() == 2 && said[1].ends_with(" so far"), "a sign of life: {said:?}");
}

#[test]
fn no_wait_leaves_at_once_when_queued_or_when_the_lock_is_held() {
    let mut srv = scripted(|_| Ok(Response::Released { id: 21, state: SlotState::Cancelled }));
    let no_wait = TurnPlan { no_wait: true, ..plan(None, &[]) };
    let mut out = Vec::new();
    let turn = take_turn(&mut srv, view(21, SlotState::Queued, Some(1)), &Some("s3".into()), &no_wait, QUICK, &mut out);
    assert!(matches!(turn, Ok(Turn::Out(75))), "{turn:?}");
    assert_eq!(srv.asked.len(), 1, "one release, no waiting: {:?}", srv.asked);
    assert!(String::from_utf8(out).unwrap().contains("MACHINE BUSY: slot 21 would wait #1; --no-wait"));

    let dir = tempfile::TempDir::new().unwrap();
    let lock = dir.path().join("build.lock");
    std::fs::write(&lock, "props 2026-12-13T18:00:00Z bathroom fixes, cap 25\n").unwrap();
    let mut srv = scripted(|_| Ok(Response::Released { id: 22, state: SlotState::Done }));
    let no_wait = TurnPlan { no_wait: true, ..plan(Some(&lock), &[]) };
    let mut out = Vec::new();
    let turn = take_turn(&mut srv, view(22, SlotState::Running, None), &Some("s3".into()), &no_wait, QUICK, &mut out);
    assert!(matches!(turn, Ok(Turn::Out(75))), "{turn:?}");
    assert!(released(&srv.asked, 22));
    assert!(String::from_utf8(out).unwrap().contains("LOCK HELD: props"));
    assert!(std::fs::read_to_string(&lock).unwrap().starts_with("props "), "the holder's line is untouched");
}

#[test]
fn a_lock_held_by_hand_puts_the_slot_back_in_line_until_the_lock_is_free() {
    let dir = tempfile::TempDir::new().unwrap();
    let lock = dir.path().join("build.lock");
    std::fs::write(&lock, "props 2026-12-13T18:00:00Z bathroom fixes, cap 25\n").unwrap();
    let mut beats = 0;
    let hand = lock.clone();
    let mut srv = scripted(|req| match req {
        // The hand holder finishes while the slot waits at the head of the line.
        Request::Requeue { id: 23, secret: Some(s) } if s == "s3" => {
            std::fs::remove_file(&hand).unwrap();
            as_slot(view(23, SlotState::Queued, Some(1)))
        }
        // Serve restarts once: the queued loop tries again instead of giving up.
        Request::Heartbeat { id: 23 } => {
            beats += 1;
            match beats {
                1 => Err("hearth serve does not answer".into()),
                _ => as_slot(view(23, SlotState::Running, None)),
            }
        }
        other => Err(format!("unexpected {other:?}")),
    });
    let mut out = Vec::new();
    let turn = take_turn(&mut srv, view(23, SlotState::Running, None), &Some("s3".into()), &plan(Some(&lock), &[]), QUICK, &mut out);
    let Ok(Turn::Go(v, Some(line))) = turn else { panic!("{turn:?}") };
    assert_eq!(v.slot.state, SlotState::Running);
    assert!(line.ends_with("(anvil slot 23)"), "{line}");
    assert_eq!(std::fs::read_to_string(&lock).unwrap().trim(), line, "the lock is this slot's now");
    assert!(!released(&srv.asked, 23), "{:?}", srv.asked);
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("LOCK HELD: props") && text.contains("Slot 23 goes back in line"), "{text}");
}

#[test]
fn another_heavy_lock_is_waited_out_holding_the_turn_without_requeueing() {
    let dir = tempfile::TempDir::new().unwrap();
    let lock = dir.path().join("build.lock");
    let other = dir.path().join("round5-heavy.lock");
    std::fs::create_dir(&other).unwrap();
    let others = vec![other.clone()];
    let mut beats = 0;
    let gone = other.clone();
    let mut srv = scripted(|req| match req {
        // The other heavy job ends while the slot keeps its turn.
        Request::Heartbeat { id: 24 } => {
            beats += 1;
            if beats == 2 {
                std::fs::remove_dir(&gone).unwrap();
            }
            as_slot(view(24, SlotState::Running, None))
        }
        other => Err(format!("unexpected {other:?}")),
    });
    let mut out = Vec::new();
    let turn = take_turn(&mut srv, view(24, SlotState::Running, None), &Some("s3".into()), &plan(Some(&lock), &others), QUICK, &mut out);
    let Ok(Turn::Go(_, Some(line))) = turn else { panic!("{turn:?}") };
    assert_eq!(std::fs::read_to_string(&lock).unwrap().trim(), line);
    assert!(srv.asked.iter().all(|r| matches!(r, Request::Heartbeat { .. })), "no requeue spin: {:?}", srv.asked);
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("OTHER LOCK") && text.contains("keeps its turn"), "{text}");

    // --wait-minutes still applies while waiting it out.
    std::fs::remove_file(&lock).unwrap();
    std::fs::create_dir(&other).unwrap();
    let mut srv = scripted(|req| match req {
        Request::Release { .. } => Ok(Response::Released { id: 24, state: SlotState::Done }),
        _ => as_slot(view(24, SlotState::Running, None)),
    });
    let wait = TurnPlan { wait: Some((1, Instant::now() + Duration::from_millis(30))), ..plan(Some(&lock), &others) };
    let turn = take_turn(&mut srv, view(24, SlotState::Running, None), &Some("s3".into()), &wait, QUICK, &mut Vec::<u8>::new());
    assert!(matches!(turn, Ok(Turn::Out(75))), "{turn:?}");
    assert!(released(&srv.asked, 24) && !lock.exists());
}

#[test]
fn a_lock_taken_as_another_appears_is_given_back_or_the_run_stops() {
    let dir = tempfile::TempDir::new().unwrap();
    let lock = dir.path().join("build.lock");
    // The other lock "appears" the moment build.lock is created: the recheck after Created sees it.
    let others = vec![lock.clone()];
    let mine = format!("hearth 2026-12-13T18:00:00+01:00 cargo test, cap 15 {}", hearth_core::serve::slot_marker(24));
    assert_eq!(take_lock(&lock, &mine, 24, &others, QUICK), Ok(LockTry::Other(lock.clone())));
    assert!(!lock.exists(), "given back");
    // A lock that cannot be given back (here its line is not this slot's) stops the run instead of spinning.
    let err = take_lock(&lock, "hearth no marker", 24, &others, QUICK).unwrap_err();
    assert!(err.contains("could not be given back"), "{err}");
    assert!(lock.exists());
}

#[test]
fn an_empty_build_lock_stops_the_run_and_releases_the_slot() {
    let dir = tempfile::TempDir::new().unwrap();
    let lock = dir.path().join("build.lock");
    std::fs::write(&lock, "").unwrap();
    let mut srv = scripted(|_| Ok(Response::Released { id: 25, state: SlotState::Done }));
    let turn = take_turn(&mut srv, view(25, SlotState::Running, None), &Some("s3".into()), &plan(Some(&lock), &[]), QUICK, &mut Vec::<u8>::new());
    assert!(matches!(&turn, Err(e) if e.contains("empty or unreadable")), "{turn:?}");
    assert!(released(&srv.asked, 25));
    assert!(!srv.asked.iter().any(|r| matches!(r, Request::Requeue { .. })), "no re-grant spin");
}

#[test]
fn a_requeue_granted_again_at_once_or_answered_late_carries_on() {
    // Serve grants it again in the same answer: the lock is looked at again.
    let dir = tempfile::TempDir::new().unwrap();
    let lock = dir.path().join("build.lock");
    std::fs::write(&lock, "props 2026-12-13T18:00:00Z bathroom fixes, cap 25\n").unwrap();
    let hand = lock.clone();
    let mut srv = scripted(|req| match req {
        Request::Requeue { id: 26, .. } => {
            std::fs::remove_file(&hand).unwrap();
            as_slot(view(26, SlotState::Running, None))
        }
        other => Err(format!("unexpected {other:?}")),
    });
    let turn = take_turn(&mut srv, view(26, SlotState::Running, None), &Some("s3".into()), &plan(Some(&lock), &[]), QUICK, &mut Vec::<u8>::new());
    assert!(matches!(turn, Ok(Turn::Go(_, Some(_)))), "{turn:?}");

    // The first reply is lost; the retry finds the slot already queued, which is what was asked.
    std::fs::write(&lock, "props 2026-12-13T18:00:00Z bathroom fixes, cap 25\n").unwrap();
    let (mut requeues, mut beats) = (0, 0);
    let hand = lock.clone();
    let mut srv = scripted(|req| match req {
        Request::Requeue { id: 27, .. } => {
            requeues += 1;
            match requeues {
                1 => {
                    std::fs::remove_file(&hand).unwrap();
                    Err("receive: connection reset".into())
                }
                _ => Ok(Response::error("slot 27 is already queued")),
            }
        }
        Request::Heartbeat { id: 27 } => {
            beats += 1;
            match beats {
                1 => as_slot(view(27, SlotState::Queued, Some(1))),
                _ => as_slot(view(27, SlotState::Running, None)),
            }
        }
        other => Err(format!("unexpected {other:?}")),
    });
    let turn = take_turn(&mut srv, view(27, SlotState::Running, None), &Some("s3".into()), &plan(Some(&lock), &[]), QUICK, &mut Vec::<u8>::new());
    assert!(matches!(turn, Ok(Turn::Go(_, Some(_)))), "{turn:?}");
    assert!(!released(&srv.asked, 27), "{:?}", srv.asked);
}

#[test]
fn an_old_serve_that_cannot_requeue_means_release_and_exit_75() {
    let dir = tempfile::TempDir::new().unwrap();
    let lock = dir.path().join("build.lock");
    std::fs::write(&lock, "props 2026-12-13T18:00:00Z bathroom fixes, cap 25\n").unwrap();
    let mut srv = scripted(|req| match req {
        Request::Requeue { .. } => Ok(Response::error("bad request: unknown variant `requeue`")),
        _ => Ok(Response::Released { id: 25, state: SlotState::Done }),
    });
    let mut out = Vec::new();
    let turn = take_turn(&mut srv, view(25, SlotState::Running, None), &Some("s3".into()), &plan(Some(&lock), &[]), QUICK, &mut out);
    assert!(matches!(turn, Ok(Turn::Out(75))), "{turn:?}");
    assert!(released(&srv.asked, 25));
    assert!(String::from_utf8(out).unwrap().contains("too old to requeue"));
}

#[test]
fn a_run_that_could_not_start_or_exited_badly_has_a_reason() {
    assert_eq!(why_failed(&Err("could not start forge: program not found".into())).as_deref(), Some("could not start forge: program not found"));
    assert_eq!(why_failed(&Ok(Waited::TimedOut)), None, "that is a state of its own");
    #[cfg(windows)]
    {
        use std::os::windows::process::ExitStatusExt;
        let ended = |code| Ok(Waited::Exited(std::process::ExitStatus::from_raw(code)));
        assert_eq!(why_failed(&ended(0)), None);
        assert_eq!(why_failed(&ended(101)).as_deref(), Some("exit code 101"));
    }
}

#[test]
fn a_deferred_slot_shows_what_it_waits_for_and_a_skipped_window_is_named() {
    let w = Weight::exclusive();
    let rule = hearth_core::anvil::NightRule::default();
    let mut waiting = view(20, SlotState::Queued, Some(1));
    waiting.slot.weight = w;
    waiting.slot.kind = JobKind::Bench;
    waiting.slot.night_only = true;
    waiting.deferred = Some(rule.deferral(JobKind::Bench));
    let line = queued_line(&waiting);
    assert!(line.ends_with("waits for 22:00 (bench > 20 min)"), "{line}");
    assert!(queued_line(&view(21, SlotState::Queued, Some(1))).ends_with("waiting for its turn"));
    let mut urgent = view(22, SlotState::Running, None);
    urgent.slot.night_skip = true;
    urgent.slot.holder = "cosmin".into();
    let status = StatusView {
        summary: hearth_core::anvil::BudgetSummary {
            budget: Budget { cores: 4, ram_mb: 13 * 1024 },
            in_use: Load { cores: 0, ram_mb: 0, disk_heavy: 0, exclusive: true, running: 1 },
            queued: 1,
            free_cores: 0,
            free_ram_mb: 0,
        },
        slots: vec![urgent, waiting],
        unread: vec![],
        holds: vec![],
    };
    let text = format_status(&status, Utc.with_ymd_and_hms(2026, 12, 13, 17, 5, 0).unwrap());
    assert!(text.contains("DEFERRED"), "{text}");
    assert!(!text.contains("QUEUED #"), "{text}");
    assert!(text.contains("waits for 22:00 (bench > 20 min)"), "{text}");
    assert!(text.contains("Slot 22 (cosmin) skipped the night window (--now)."), "{text}");
}

#[test]
fn a_job_from_a_worktree_goes_under_its_projects_name() {
    let dir = tempfile::tempdir().unwrap();
    let (shop, tree) = (dir.path().join("Shop"), dir.path().join("festive-bardeen-85bf0c"));
    let own = shop.join(".git").join("worktrees").join("festive");
    std::fs::create_dir_all(&own).unwrap();
    std::fs::create_dir_all(tree.join("src")).unwrap();
    std::fs::write(own.join("commondir"), "../..").unwrap();
    std::fs::write(tree.join(".git"), format!("gitdir: {}", own.display())).unwrap();
    assert_eq!(project_name(Some(&tree.join("src"))), "shop");
    assert_eq!(project_name(Some(&shop)), "shop");
    assert_eq!(folder_name(Some(&tree)), "festive-bardeen-85bf0c", "who holds it stays apart");
    let plain = dir.path().join("Notes");
    std::fs::create_dir_all(&plain).unwrap();
    assert_eq!((project_name(Some(&plain)).as_str(), project_name(None).as_str()), ("notes", "unknown"));
}

#[test]
fn a_job_names_the_claude_session_that_asked_unless_it_is_another_providers() {
    let id = || Some("abc-1".to_string());
    assert_eq!(session_asking(None, id()), id());
    assert_eq!(session_asking(Some(Provider::Anthropic), id()), id());
    assert_eq!(session_asking(Some(Provider::Google), id()), None);
    assert_eq!(session_asking(None, Some(" ".into())), None);
}

// The focus: what the person types, and what an older serve or an agent gets.

fn hearth_first() -> hearth_core::anvil::Focus {
    hearth_core::anvil::Focus {
        project: "hearth".into(),
        folder: Some("/code/hearth".into()),
        until: Utc.with_ymd_and_hms(2026, 12, 23, 20, 45, 0).unwrap(),
        only: false,
        why: Some("the release".into()),
        set_by: Some("ana".into()),
    }
}

#[test]
fn setting_a_focus_says_what_everyone_will_see() {
    let mut serve = scripted(|req| match req {
        Request::SetFocus { focus } => Ok(Response::Focus { focus: Some(focus.clone()) }),
        Request::EndFocus => Ok(Response::Focus { focus: None }),
        other => panic!("{other:?}"),
    });
    let mut out = Vec::new();
    super::focus::set(&mut serve, hearth_first(), &mut out).unwrap();
    let ends_at = hearth_first().until.with_timezone(&Local).format("%H:%M").to_string();
    let text = String::from_utf8(out).unwrap();
    assert!(text.starts_with(&format!("FOCUS · Hearth goes first until {ends_at} · set by ana · the release\n")), "{text}");
    assert!(!text.contains("No repository"), "{text}");
    let mut out = Vec::new();
    let unknown = hearth_core::anvil::Focus { folder: None, ..hearth_first() };
    super::focus::set(&mut serve, unknown, &mut out).unwrap();
    assert!(String::from_utf8(out).unwrap().contains("No repository named hearth was found"));
    let mut out = Vec::new();
    super::focus::end(&mut serve, &mut out).unwrap();
    assert!(String::from_utf8(out).unwrap().contains("No project goes first any more"));
    assert_eq!(serve.asked.len(), 3);
}

#[test]
fn an_older_serve_is_named_as_the_reason_a_focus_cannot_be_set() {
    let mut serve = scripted(|_| Ok(Response::error("bad request: unknown variant `set_focus`")));
    let err = super::focus::set(&mut serve, hearth_first(), &mut Vec::new()).unwrap_err();
    assert!(err.contains("hearth serve --stop"), "{err}");
    let mut serve = scripted(|_| Ok(Response::error("no project goes first right now")));
    assert_eq!(super::focus::end(&mut serve, &mut Vec::new()).unwrap_err(), "no project goes first right now");
}

#[test]
fn a_focus_set_from_inside_an_agents_session_says_so() {
    let set_by = super::focus::setter;
    assert_eq!(set_by("ana", None, false), "ana");
    assert_eq!(set_by("ana", Some("1a2b3c4d-5e6f".into()), true), "ana, through Claude session 1a2b3c4d");
    assert_eq!(set_by("ana", Some(" ".into()), true), "ana, through a Claude session");
}

#[test]
fn a_project_is_found_by_its_name_in_any_case_or_by_a_folder_of_it() {
    let tmp = tempfile::TempDir::new().unwrap();
    let shop = tmp.path().join("shop");
    std::fs::create_dir_all(shop.join(".git")).unwrap();
    std::fs::create_dir_all(shop.join("src")).unwrap();
    let main = hearth_core::repo::main_folder(&shop);
    assert!(main.is_some());
    let known = [("Shop".to_string(), shop.clone())];
    let find = |asked: &str| super::focus::find_project(asked, &known).unwrap();
    assert_eq!(find(" shop "), ("Shop".to_string(), main.clone()));
    assert_eq!(find(shop.join("src").to_str().unwrap()), ("shop".to_string(), main));
    assert_eq!(find("till"), ("till".to_string(), None), "kept as it is: some jobs may say so");
}

#[test]
fn an_expired_queued_slot_is_shown_as_abandoned_not_expired() {
    let t0 = chrono::DateTime::parse_from_rfc3339("2026-12-26T21:00:00Z").unwrap().with_timezone(&chrono::Utc);
    let mut queued_exp = view(41, SlotState::Expired, None);
    queued_exp.slot.created_at = t0;
    queued_exp.slot.started_at = None;
    queued_exp.slot.ended_at = Some(t0 + chrono::Duration::minutes(12));

    let mut run_exp = view(42, SlotState::Expired, None);
    run_exp.slot.created_at = t0;
    run_exp.slot.started_at = Some(t0 + chrono::Duration::minutes(1));
    run_exp.slot.ended_at = Some(t0 + chrono::Duration::minutes(5));

    let status = StatusView {
        summary: hearth_core::anvil::BudgetSummary {
            budget: Budget { cores: 4, ram_mb: 13 * 1024 },
            in_use: Load { cores: 0, ram_mb: 0, disk_heavy: 0, exclusive: false, running: 0 },
            queued: 0,
            free_cores: 4,
            free_ram_mb: 13 * 1024,
        },
        slots: vec![queued_exp, run_exp],
        unread: vec![],
        holds: vec![],
    };
    let rendered = format_status(&status, t0 + chrono::Duration::minutes(15));
    let lines: Vec<&str> = rendered.lines().collect();
    let line41 = lines.iter().find(|l| l.starts_with("41 ")).copied().unwrap();
    let line42 = lines.iter().find(|l| l.starts_with("42 ")).copied().unwrap();
    assert!(line41.contains("ABANDONED") && !line41.contains("EXPIRED"), "{rendered}");
    assert!(line42.contains("EXPIRED"), "{rendered}");
    assert!(rendered.contains("never started: program closed or lease lapsed while queued"), "{rendered}");
    assert!(rendered.contains("program closed or lease lapsed while running"), "{rendered}");
}
