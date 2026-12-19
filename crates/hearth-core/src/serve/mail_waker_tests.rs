//! The mail waker without processes or the runner: a temp hearth.db and anvil.json, a fake probe, a fake lock and
//! a starter that only records what it was asked to run.

use super::external_lock::LockSource;
use super::mail_waker::{pass_due, MailWaker};
use super::settings::AnvilSettings;
use super::woken_turn::{TurnStarter, WokenTurn};
use crate::db::HearthDb;
use crate::mailbox::{AutoSwitch, Decision, HoldReason, NeedsAction, NewMessage, SessionProbe, TurnMode, TurnOutcome};
use crate::model::{Provider, SessionRecord, SessionStatus, TokenUsage};
use crate::paths::HearthPaths;
use crate::run_mode::RunMode;
use crate::session_prefs::RunChoice;
use chrono::{DateTime, Duration, TimeZone, Utc};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use tempfile::TempDir;

const NEON: &str = "aaaa1111-neon-0000-0000-000000000001";
const CLAUDE: &str = "bbbb2222-clde-0000-0000-000000000002";

fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 14, 12, 0, 0).unwrap()
}

struct FakeProbe(Vec<String>);
impl SessionProbe for FakeProbe {
    fn command_lines(&self) -> Vec<String> {
        self.0.clone()
    }
    fn written_at(&self, _: &Path) -> Option<DateTime<Utc>> {
        None
    }
}

struct FixedLock(Option<String>);
impl LockSource for FixedLock {
    fn read(&self) -> Option<String> {
        self.0.clone()
    }
}

#[derive(Clone, Default)]
struct Recorder(Arc<Mutex<Vec<WokenTurn>>>);
impl TurnStarter for Recorder {
    fn start(&self, turn: WokenTurn, _busy: Arc<AtomicBool>) {
        self.0.lock().unwrap().push(turn);
    }
}
impl Recorder {
    fn started(&self) -> Vec<WokenTurn> {
        self.0.lock().unwrap().clone()
    }
}

struct Rig {
    _dir: TempDir,
    paths: HearthPaths,
    started: Recorder,
    waker: MailWaker,
}

fn rig(auto: AutoSwitch, lock: Option<&str>, command_lines: Vec<String>) -> Rig {
    let dir = TempDir::new().unwrap();
    let paths = HearthPaths {
        agy_brain_dir: dir.path().join("agy"),
        claude_projects_dir: dir.path().join("claude"),
        hearth_state_dir: dir.path().join("state"),
        code_roots: vec![],
    };
    AnvilSettings { mail_auto: auto, ..AnvilSettings::default() }.save(&paths).unwrap();
    let started = Recorder::default();
    let lock = lock.map(|l| Box::new(FixedLock(Some(l.to_string()))) as Box<dyn LockSource>);
    let waker = MailWaker::new(
        paths.clone(),
        HearthDb::open(&paths).unwrap(),
        lock,
        Box::new(FakeProbe(command_lines)),
        Box::new(started.clone()),
    );
    Rig { _dir: dir, paths, started, waker }
}

impl Rig {
    fn db(&self) -> HearthDb {
        HearthDb::open(&self.paths).unwrap()
    }

    fn mail(&self, to: &str, needs: NeedsAction) -> i64 {
        let msg = NewMessage {
            from_provider: Some(Provider::Anthropic),
            from_session_id: Some(CLAUDE.into()),
            to_provider: None,
            to_session_id: to.into(),
            repo: Some("hearth".into()),
            body: "Can you check the scan planner?".into(),
            needs_action: needs,
        };
        self.db().send_agent_message(msg, now() - Duration::minutes(5)).unwrap()
    }
}

fn session(id: &str, provider: Provider, idle_minutes: i64) -> SessionRecord {
    SessionRecord {
        id: id.into(),
        provider,
        model: "Gemini 4 Neon".into(),
        title: "Neon".into(),
        repo: "hearth".into(),
        cwd: Some(PathBuf::from(r"D:\code\hearth")),
        branch: None,
        status: SessionStatus::Idle,
        last_role: "assistant".into(),
        last_message: String::new(),
        recent_messages: Vec::new(),
        started_at: None,
        updated_at: Some(now() - Duration::minutes(idle_minutes)),
        last_turn_secs: None,
        active_secs: 0.0,
        turn_count: 3,
        tokens: TokenUsage::default(),
        images: Vec::new(),
        source_path: None,
        is_subagent: false,
        pending_questions: Vec::new(),
        archived: false,
        pinned: false,
        notes: String::new(),
        parent_session_id: None,
        custom_title: None,
        live: None,
    }
}

#[test]
fn switched_off_the_waker_does_nothing_at_all() {
    let mut r = rig(AutoSwitch::Off, None, vec![]);
    r.mail(NEON, NeedsAction::None);
    assert_eq!(r.waker.pass_with(&[session(NEON, Provider::Google, 10)], &[], now()), None);
    assert!(r.started.started().is_empty());
    assert!(r.db().recent_auto_turns(10).unwrap().is_empty(), "not even a hold is written");
    assert_eq!(r.db().unread_message_counts().unwrap().len(), 1);
}

#[test]
fn an_idle_closed_session_is_woken_once_to_answer_only_and_its_mail_is_delivered() {
    let mut r = rig(AutoSwitch::On, Some("parrots 2026-12-14T11:00:00+01:00 cargo build"), vec![]);
    let id = r.mail(NEON, NeedsAction::None);
    let sessions = [session(NEON, Provider::Google, 10)];
    assert_eq!(r.waker.pass_with(&sessions, &[], now()), Some(NEON.to_string()), "a build lock is no reason to wait");
    assert!(r.waker.is_busy());

    let started = r.started.started();
    assert_eq!(started.len(), 1);
    let req = &started[0].request;
    assert_eq!((req.provider, req.session_id.as_deref(), req.mode), (Provider::Google, Some(NEON), RunMode::Plan));
    assert!(!req.skip_permissions, "never always-proceed");
    assert_eq!(req.cwd, Some(PathBuf::from(r"D:\code\hearth")), "in its own folder");
    assert!(req.prompt.contains(&format!("#{id} from {CLAUDE}")), "{}", req.prompt);
    assert!(req.prompt.contains(&format!("from_session_id: {NEON}")));
    assert_eq!(started[0].message_ids, vec![id]);

    let db = r.db();
    assert!(db.unread_message_counts().unwrap().is_empty(), "delivered");
    let log = db.recent_auto_turns(10).unwrap();
    assert_eq!(log.len(), 1);
    assert_eq!((log[0].outcome, log[0].decision), (Some(TurnOutcome::Running), Some(Decision::Deliver { mode: TurnMode::AnswerOnly })));

    // One at a time: more mail waits while the turn runs.
    r.mail(CLAUDE, NeedsAction::None);
    let both = [session(NEON, Provider::Google, 10), session(CLAUDE, Provider::Anthropic, 10)];
    assert_eq!(r.waker.pass_with(&both, &[], now()), None);
    assert_eq!(r.started.started().len(), 1);
    r.waker.free();
    assert_eq!(r.waker.pass_with(&both, &[], now()), Some(CLAUDE.to_string()));
}

#[test]
fn a_reply_from_the_woken_session_is_one_level_deeper() {
    let mut r = rig(AutoSwitch::On, None, vec![]);
    r.mail(NEON, NeedsAction::None);
    r.waker.pass_with(&[session(NEON, Provider::Google, 10)], &[], now()).unwrap();
    let reply = NewMessage {
        from_provider: Some(Provider::Google),
        from_session_id: Some(NEON.into()),
        to_provider: None,
        to_session_id: CLAUDE.into(),
        repo: None,
        body: "checked".into(),
        needs_action: NeedsAction::None,
    };
    let db = r.db();
    let id = db.send_agent_message(reply, now() + Duration::seconds(30)).unwrap();
    assert_eq!(db.agent_message(id, false, now()).unwrap().unwrap().depth, 1);
}

#[test]
fn flagged_mail_runs_in_the_sessions_own_mode_and_plain_claude_mail_in_its_default_mode() {
    let mut r = rig(AutoSwitch::On, None, vec![]);
    let own = RunChoice { model: Some("sonnet".into()), effort: Some("low".into()), mode: RunMode::Plan };
    r.db().save_session_run_prefs(CLAUDE, &own, now()).unwrap();
    r.mail(CLAUDE, NeedsAction::Write);
    r.waker.pass_with(&[session(CLAUDE, Provider::Anthropic, 10)], &[], now()).unwrap();
    let req = r.started.started()[0].request.clone();
    assert_eq!((req.mode, req.model.as_deref(), req.effort.as_deref()), (RunMode::Plan, Some("sonnet"), Some("low")));
    assert!(!req.skip_permissions);
    assert!(req.prompt.contains("own permission mode"));

    let mut r = rig(AutoSwitch::On, None, vec![]);
    r.mail(CLAUDE, NeedsAction::None);
    r.waker.pass_with(&[session(CLAUDE, Provider::Anthropic, 10)], &[], now()).unwrap();
    let req = r.started.started()[0].request.clone();
    assert_eq!((req.mode, req.model), (RunMode::Default, None), "Claude's default permission mode, no flag");
}

#[test]
fn an_open_session_keeps_its_mail_and_the_hold_is_logged_once() {
    let line = format!(r"C:\Users\c\.local\bin\claude.exe --resume {NEON}");
    let mut r = rig(AutoSwitch::On, None, vec![line]);
    r.mail(NEON, NeedsAction::None);
    let sessions = [session(NEON, Provider::Google, 10)];
    for _ in 0..3 {
        assert_eq!(r.waker.pass_with(&sessions, &[], now()), None);
    }
    assert!(r.started.started().is_empty());
    let log = r.db().recent_auto_turns(10).unwrap();
    assert_eq!(log.len(), 1, "a change is logged, not every pass");
    assert_eq!((log[0].outcome, log[0].decision), (Some(TurnOutcome::Held), Some(Decision::Hold(HoldReason::SessionOpen))));
    assert_eq!(r.db().unread_message_counts().unwrap().len(), 1, "held mail stays unread");
}

#[test]
fn a_session_live_in_claude_or_held_by_a_hearth_run_is_not_woken() {
    use crate::model::{LiveState, LiveStatus};
    // No command line names it: only Claude's registry (as serve stored it) says the session is open.
    let mut r = rig(AutoSwitch::On, None, vec![]);
    r.mail(CLAUDE, NeedsAction::None);
    let mut open = session(CLAUDE, Provider::Anthropic, 10);
    open.live = Some(LiveState { status: LiveStatus::Idle, since: None, name: None });
    for _ in 0..3 {
        assert_eq!(r.waker.pass_with(std::slice::from_ref(&open), &[], now()), None);
    }
    assert!(r.started.started().is_empty());
    let decisions: Vec<Decision> = r.db().recent_auto_turns(10).unwrap().iter().filter_map(|t| t.decision).collect();
    assert_eq!(decisions, vec![Decision::Hold(HoldReason::SessionOpen)]);
    assert_eq!(r.db().unread_message_counts().unwrap().len(), 1, "its mail waits for the turn-end hook");

    // A Hearth run holds the session's lock.
    let mut r = rig(AutoSwitch::On, None, vec![]);
    r.mail(NEON, NeedsAction::None);
    let held = crate::session_guard::try_lock(&r.paths.hearth_state_dir, NEON, (777, None)).unwrap();
    assert_eq!(r.waker.pass_with(&[session(NEON, Provider::Google, 10)], &[], now()), None);
    assert!(r.started.started().is_empty());
    drop(held);
}

#[test]
fn a_busy_or_unknown_session_and_a_timed_lock_hold_the_mail() {
    let mut r = rig(AutoSwitch::On, None, vec![]);
    r.mail(NEON, NeedsAction::None);
    let mut working = session(NEON, Provider::Google, 10);
    working.status = SessionStatus::Answering;
    assert_eq!(r.waker.pass_with(&[working], &[], now()), None);
    assert_eq!(r.waker.pass_with(&[session(NEON, Provider::Google, 1)], &[], now()), None, "idle 1 min");
    assert_eq!(r.waker.pass_with(&[], &[], now()), None, "a session the snapshot does not know");
    let log = r.db().recent_auto_turns(10).unwrap();
    assert_eq!(log.iter().filter_map(|t| t.decision).collect::<Vec<_>>(), vec![Decision::Hold(HoldReason::NotIdle)]);

    let mut r = rig(AutoSwitch::On, Some("timed: hyperpane A/B round 3"), vec![]);
    r.mail(NEON, NeedsAction::None);
    assert_eq!(r.waker.pass_with(&[session(NEON, Provider::Google, 10)], &[], now()), None);
    assert!(r.db().recent_auto_turns(10).unwrap().is_empty(), "nothing at all under a timed run");
}

#[test]
fn passes_come_after_a_generation_at_most_every_15_s_and_once_a_minute_without_one() {
    let t0 = now();
    assert!(pass_due(None, false, t0), "the first pass");
    assert!(!pass_due(Some(t0), true, t0 + Duration::seconds(10)));
    assert!(pass_due(Some(t0), true, t0 + Duration::seconds(15)));
    assert!(!pass_due(Some(t0), false, t0 + Duration::seconds(59)));
    assert!(pass_due(Some(t0), false, t0 + Duration::seconds(60)));
}
