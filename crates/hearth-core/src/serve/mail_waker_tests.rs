//! The mail waker without processes or the runner: a temp hearth.db and anvil.json, a fake probe, a fake lock and
//! a starter that only records what it was asked to run.

use super::external_lock::LockSource;
use super::mail_waker::{pass_due, MailWaker};
use super::settings::AnvilSettings;
use super::woken_turn::{TurnStarter, WokenTurn};
use crate::claude::live::EntryProcess;
use crate::db::HearthDb;
use crate::mailbox::{
    AutoSwitch, Decision, DeliveryFilter, DeliveryRoute, HoldReason, NeedsAction, NewMessage, RunningProcess,
    SessionProbe, TurnMode, TurnOutcome,
};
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
pub(super) const CLAUDE: &str = "bbbb2222-clde-0000-0000-000000000002";

pub(super) fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 14, 12, 0, 0).unwrap()
}

/// The machine as a test sets it: the command lines (or why they could not be read), which pids run (`None`:
/// cannot tell; pids not listed are gone) and when the transcript was written.
#[derive(Clone)]
pub(super) struct FakeProbe {
    pub(super) lines: Result<Vec<String>, String>,
    pub(super) alive: Vec<(u32, Option<bool>)>,
    pub(super) written: Option<DateTime<Utc>>,
}

impl FakeProbe {
    pub(super) fn lines(lines: Vec<String>) -> Self {
        FakeProbe { lines: Ok(lines), alive: Vec::new(), written: None }
    }
}

impl SessionProbe for FakeProbe {
    fn processes(&self) -> Result<Vec<RunningProcess>, String> {
        Ok(self.lines.clone()?.iter().enumerate().map(|(i, l)| RunningProcess::from_line(1000 + i as u32, l)).collect())
    }
    fn holders(&self, _: &Path) -> Result<Vec<u32>, String> {
        Ok(Vec::new())
    }
    fn written_at(&self, _: &Path) -> Result<Option<DateTime<Utc>>, String> {
        Ok(self.written)
    }
    /// A live pid is the process the registry names only when the entry's start matches [`STARTED`]: an entry
    /// with another start is a reused pid's.
    /// ...and with another start, a reused pid's when that process started after the entry was written.
    fn runs(&self, entry: &EntryProcess) -> Option<bool> {
        let state = self.alive.iter().find(|(p, _)| *p == entry.pid).map_or(Some(false), |(_, state)| *state)?;
        match entry.proc_start {
            _ if !state => Some(false),
            None => Some(true),
            Some(s) if s == STARTED => Some(true),
            Some(_) => entry.written.is_some_and(|w| STARTED > w).then_some(false),
        }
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

pub(super) struct Rig {
    pub(super) waker: MailWaker,
    started: Recorder,
    pub(super) paths: HearthPaths,
    /// Last: Windows deletes a folder only once the database in it is closed.
    _dir: TempDir,
}

fn rig(auto: AutoSwitch, lock: Option<&str>, command_lines: Vec<String>) -> Rig {
    rig_with(auto, lock, FakeProbe::lines(command_lines))
}

pub(super) fn rig_with(auto: AutoSwitch, lock: Option<&str>, probe: FakeProbe) -> Rig {
    rig_boxed(auto, lock, Box::new(probe))
}

fn rig_boxed(auto: AutoSwitch, lock: Option<&str>, probe: Box<dyn SessionProbe>) -> Rig {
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
        probe,
        Box::new(started.clone()),
    );
    Rig { waker, started, paths, _dir: dir }
}

impl Rig {
    pub(super) fn db(&self) -> HearthDb {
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

pub(super) fn session(id: &str, provider: Provider, idle_minutes: i64) -> SessionRecord {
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
        work: Default::default(),
        archived: false,
        pinned: false,
        notes: String::new(),
        parent_session_id: None,
        custom_title: None,
        live: None,
    }
}

#[test]
fn switched_off_the_waker_wakes_nothing_and_only_notes_why_the_mail_waits() {
    let mut r = rig(AutoSwitch::Off, None, vec![]);
    r.mail(NEON, NeedsAction::None);
    for _ in 0..2 {
        assert_eq!(r.waker.pass_with(&[session(NEON, Provider::Google, 10)], &[], now()), None);
    }
    assert!(r.started.started().is_empty());
    assert!(r.db().recent_auto_turns(10).unwrap().is_empty(), "no turn and no hold row");
    assert_eq!(r.db().unread_message_counts().unwrap().len(), 1);
    assert_eq!(held_reasons(&r), vec!["auto_off"], "noted once however many passes");
    // Mail that comes while it is off is noted on the next pass.
    r.mail(CLAUDE, NeedsAction::None);
    r.waker.pass_with(&[session(NEON, Provider::Google, 10)], &[], now());
    assert_eq!(held_reasons(&r), vec!["auto_off"]);
}

/// The hold reasons in the newest message's delivery record.
fn held_reasons(r: &Rig) -> Vec<String> {
    let records = r.db().delivery_records(&DeliveryFilter { limit: 1, ..Default::default() }).unwrap();
    records[0].held.iter().map(|h| h.reason.clone()).collect()
}

/// The process start the fake probe's live pids have.
const STARTED: u64 = 134421370458845081;

/// A Claude desktop app session's registry entry, as Claude Code writes it: no session id on its command line.
pub(super) fn desktop_registry(r: &Rig, pid: u32, session: &str) {
    desktop_registry_started(r, pid, session, STARTED);
}

fn desktop_registry_started(r: &Rig, pid: u32, session: &str, started: u64) {
    let dir = r.paths.claude_sessions_dir();
    std::fs::create_dir_all(&dir).unwrap();
    let entry = format!(
        r#"{{"pid":{pid},"sessionId":"{session}","procStart":"{started}","kind":"interactive","entrypoint":"claude-desktop","status":"idle","statusUpdatedAt":1797673428151}}"#
    );
    std::fs::write(dir.join(format!("{pid}.json")), entry).unwrap();
}

/// The desktop app's command line for a session it started itself: no `--resume`, no id.
pub(super) fn desktop_line() -> String {
    r"C:\Users\c\AppData\Local\Claude-Data\claude-code\2.1.345\claude.exe --output-format stream-json --input-format stream-json --permission-prompt-tool=stdio".to_string()
}

#[test]
fn an_idle_desktop_session_with_a_live_pid_file_and_no_id_on_any_command_line_is_open_and_not_woken() {
    // Idle ten minutes, its transcript old, nothing on any command line, and serve's snapshot has not seen it
    // live: only the registry entry and its running pid say it is open. That is enough.
    let probe = FakeProbe {
        lines: Ok(vec![desktop_line()]),
        alive: vec![(4242, Some(true))],
        written: Some(now() - Duration::minutes(10)),
    };
    let mut r = rig_with(AutoSwitch::On, None, probe);
    desktop_registry(&r, 4242, CLAUDE);
    r.mail(CLAUDE, NeedsAction::None);
    let mut desk = session(CLAUDE, Provider::Anthropic, 10);
    desk.source_path = Some(PathBuf::from(r"C:\claude\projects\demo\bbbb2222.jsonl"));
    for _ in 0..3 {
        assert_eq!(r.waker.pass_with(std::slice::from_ref(&desk), &[], now()), None);
    }
    assert!(r.started.started().is_empty(), "never resumed");
    let decisions: Vec<Decision> = r.db().recent_auto_turns(10).unwrap().iter().filter_map(|t| t.decision).collect();
    assert_eq!(decisions, vec![Decision::Hold(HoldReason::SessionOpen)]);
    assert_eq!(held_reasons(&r), vec!["session_open"]);
    assert_eq!(r.db().unread_message_counts().unwrap().len(), 1, "left for the session's own hooks");
}

#[test]
fn a_dead_pid_file_and_an_old_transcript_are_closed_and_the_session_is_woken() {
    let probe = FakeProbe { lines: Ok(vec![desktop_line()]), alive: vec![], written: Some(now() - Duration::minutes(10)) };
    let mut r = rig_with(AutoSwitch::On, None, probe);
    desktop_registry(&r, 4242, CLAUDE);
    let id = r.mail(CLAUDE, NeedsAction::None);
    let mut desk = session(CLAUDE, Provider::Anthropic, 10);
    desk.source_path = Some(PathBuf::from(r"C:\claude\projects\demo\bbbb2222.jsonl"));
    assert_eq!(r.waker.pass_with(std::slice::from_ref(&desk), &[], now()), Some(CLAUDE.to_string()));
    let started = r.started.started();
    assert_eq!(started[0].transcript, desk.source_path, "the turn's own claim checks the same transcript");
    let rec = &r.db().delivery_records(&DeliveryFilter { limit: 5, ..Default::default() }).unwrap()[0];
    assert_eq!((rec.id, rec.route, rec.delivered_at), (id, Some(DeliveryRoute::Wake), Some(now())));

    // A live pid whose process started at another time is a reused pid, not the session's process.
    let probe = FakeProbe { lines: Ok(vec![desktop_line()]), alive: vec![(4242, Some(true))], written: None };
    let mut r = rig_with(AutoSwitch::On, None, probe);
    desktop_registry_started(&r, 4242, CLAUDE, STARTED + 1);
    // ...one that started after its entry was last written.
    let before = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
    let entry = r.paths.claude_sessions_dir().join("4242.json");
    std::fs::File::options().write(true).open(entry).unwrap().set_modified(before).unwrap();
    r.mail(CLAUDE, NeedsAction::None);
    assert_eq!(r.waker.pass_with(std::slice::from_ref(&desk), &[], now()), Some(CLAUDE.to_string()), "reused pid");
    // Another session's process that cannot be asked about holds this one no more than a dead one.
    let probe = FakeProbe { lines: Ok(vec![desktop_line()]), alive: vec![(5151, None)], written: None };
    let mut r = rig_with(AutoSwitch::On, None, probe);
    desktop_registry(&r, 5151, "cccc3333-other-session");
    r.mail(CLAUDE, NeedsAction::None);
    assert_eq!(r.waker.pass_with(std::slice::from_ref(&desk), &[], now()), Some(CLAUDE.to_string()), "another's pid");
}

#[test]
fn a_sign_that_cannot_be_read_counts_as_unknown_and_wakes_no_one() {
    let mut desk = session(CLAUDE, Provider::Anthropic, 10);
    desk.source_path = Some(PathBuf::from(r"C:\claude\projects\demo\bbbb2222.jsonl"));
    let old = Some(now() - Duration::minutes(10));
    let cases = [
        ("no command lines", FakeProbe { lines: Err("no CIM".into()), alive: vec![], written: old }, true, "no CIM"),
        (
            "its own pid cannot be asked about",
            FakeProbe { lines: Ok(vec![]), alive: vec![(4242, None)], written: old },
            true,
            "cannot tell whether pid 4242",
        ),
        (
            "no registry while a claude runs",
            FakeProbe { lines: Ok(vec![desktop_line()]), alive: vec![], written: old },
            false,
            "no Claude live registry",
        ),
    ];
    for (what, probe, with_entry, why) in cases {
        let mut r = rig_with(AutoSwitch::On, None, probe);
        if with_entry {
            desktop_registry(&r, 4242, CLAUDE);
        }
        r.mail(CLAUDE, NeedsAction::None);
        for _ in 0..3 {
            assert_eq!(r.waker.pass_with(std::slice::from_ref(&desk), &[], now()), None, "{what}");
        }
        assert!(r.started.started().is_empty(), "{what}");
        let decisions: Vec<Decision> = r.db().recent_auto_turns(10).unwrap().iter().filter_map(|t| t.decision).collect();
        assert_eq!(decisions, vec![Decision::Hold(HoldReason::OpenUnknown)], "{what}");
        let records = r.db().delivery_records(&DeliveryFilter { limit: 1, ..Default::default() }).unwrap();
        let held = &records[0].held;
        assert_eq!(held.len(), 1, "{what}: noted once over three passes");
        assert_eq!(held[0].reason, "open_unknown", "{what}");
        assert!(held[0].why.as_deref().is_some_and(|w| w.contains(why)), "{what}: {:?}", held[0].why);
    }
    // A half-written registry entry whose pid runs: nobody can say whom it holds.
    let probe = FakeProbe { lines: Ok(vec![]), alive: vec![(5151, Some(true))], written: old };
    let mut r = rig_with(AutoSwitch::On, None, probe);
    let dir = r.paths.claude_sessions_dir();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("5151.json"), r#"{"pid":5151,"sessionId":"#).unwrap();
    r.mail(CLAUDE, NeedsAction::None);
    assert_eq!(r.waker.pass_with(std::slice::from_ref(&desk), &[], now()), None);
    assert_eq!(held_reasons(&r), vec!["open_unknown"]);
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
    assert!(req.prompt.contains(&format!("id, session_id: {NEON}")));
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
    open.live = Some(LiveState { status: LiveStatus::Idle, since: None, name: None, asks: false });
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

/// A Claude session idle for ten minutes, with its transcript.
fn idle_claude() -> SessionRecord {
    let mut s = session(CLAUDE, Provider::Anthropic, 10);
    s.source_path = Some(PathBuf::from(r"C:\claude\projects\demo\bbbb2222.jsonl"));
    s
}

#[test]
fn whatever_says_a_claude_session_is_open_or_cannot_be_told_leaves_it_asleep_with_its_mail() {
    let old = Some(now() - Duration::minutes(10));
    let line = |l: &str| FakeProbe { written: old, ..FakeProbe::lines(vec![l.to_string()]) };
    // What the machine says, whether the registry names the session (pid 4242), and what its mail waits for.
    let cases = [
        ("open in the Claude app", FakeProbe { alive: vec![(4242, Some(true))], ..line(&desktop_line()) }, true, "session_open"),
        ("open in a terminal, no id on its line", FakeProbe { alive: vec![(4242, Some(true))], ..line("claude") }, true, "session_open"),
        ("resumed in a terminal, its entry not there yet", line(&format!("claude --resume {CLAUDE}")), false, "open_unknown"),
        ("resumed in a terminal, only an old entry there", line(&format!("claude --resume {CLAUDE}")), true, "session_open"),
        ("no process list", FakeProbe { lines: Err("no CIM".into()), alive: vec![], written: old }, true, "open_unknown"),
        ("written a moment ago", FakeProbe { written: Some(now() - Duration::seconds(20)), ..FakeProbe::lines(vec![]) }, true, "session_open"),
    ];
    for (what, probe, entry, reason) in cases {
        let mut r = rig_with(AutoSwitch::On, None, probe);
        if entry {
            desktop_registry(&r, 4242, CLAUDE);
        }
        r.mail(CLAUDE, NeedsAction::Write);
        for _ in 0..3 {
            assert_eq!(r.waker.pass_with(&[idle_claude()], &[], now()), None, "{what}");
        }
        assert!(r.started.started().is_empty(), "{what}");
        assert_eq!(held_reasons(&r), vec![reason], "{what}");
        assert_eq!(r.db().unread_message_counts().unwrap(), vec![(CLAUDE.to_string(), 1)], "{what}: the mail stays");
    }

    // Open in Hearth's own window, which holds Hearth's lock and nothing else.
    let mut r = rig_with(AutoSwitch::On, None, FakeProbe { written: old, ..FakeProbe::lines(vec![]) });
    r.mail(CLAUDE, NeedsAction::Write);
    let held = crate::session_guard::try_lock(&r.paths.hearth_state_dir, CLAUDE, (777, None)).unwrap();
    assert_eq!(r.waker.pass_with(&[idle_claude()], &[], now()), None);
    assert_eq!(held_reasons(&r), vec!["session_open"]);
    drop(held);
    assert_eq!(r.waker.pass_with(&[idle_claude()], &[], now()), Some(CLAUDE.to_string()), "and closed, it is woken");
}

#[test]
fn a_subagent_is_never_woken_and_its_mail_stays() {
    for provider in [Provider::Anthropic, Provider::Google] {
        let mut r = rig(AutoSwitch::On, None, vec![]);
        r.mail(NEON, NeedsAction::None);
        let mut sub = session(NEON, provider, 10);
        sub.is_subagent = true;
        for _ in 0..2 {
            assert_eq!(r.waker.pass_with(std::slice::from_ref(&sub), &[], now()), None);
        }
        assert!(r.started.started().is_empty());
        assert_eq!(held_reasons(&r), vec!["subagent"]);
        assert_eq!(r.db().unread_message_counts().unwrap().len(), 1);
    }
}

#[test]
fn a_session_opened_between_the_look_and_the_start_is_not_resumed_and_gets_its_mail_back() {
    use super::woken_turn::{ended, fate, record_end};
    use crate::runner::{guarded, WhenOpen};
    // By another app (its registry entry; this test's own pid runs) and by Hearth's window (its lock).
    for by_app in [true, false] {
        let mut r = rig(AutoSwitch::On, None, vec![]);
        let id = r.mail(CLAUDE, NeedsAction::None);
        let closed = session(CLAUDE, Provider::Anthropic, 10);
        assert_eq!(r.waker.pass_with(&[closed], &[], now()), Some(CLAUDE.to_string()), "closed when looked at");
        assert!(r.db().unread_message_counts().unwrap().is_empty(), "marked delivered before the start");

        std::fs::create_dir_all(r.paths.claude_sessions_dir()).unwrap();
        let _window = if by_app {
            let pid = std::process::id();
            let entry = format!(r#"{{"pid":{pid},"sessionId":"{CLAUDE}","status":"idle"}}"#);
            std::fs::write(r.paths.claude_sessions_dir().join(format!("{pid}.json")), entry).unwrap();
            None
        } else {
            Some(crate::session_guard::try_lock(&r.paths.hearth_state_dir, CLAUDE, (777, None)).unwrap())
        };
        // What the real starter does, with a run that must never begin.
        let turn = r.started.started().remove(0);
        let when_open = WhenOpen::Mail { transcript: turn.transcript };
        let result = guarded(turn.request, &r.paths, None, when_open, |_, _| panic!("a second copy was started"));
        let fate = fate(&ended(&result), None);
        record_end(&r.paths, turn.turn_id, &turn.message_ids, TurnOutcome::Failed, 0, &fate).unwrap();

        assert_eq!(r.db().unread_message_counts().unwrap(), vec![(CLAUDE.to_string(), 1)], "back in its inbox");
        assert_eq!(turn.message_ids, vec![id]);
        assert_eq!(held_reasons(&r), vec!["session_open"]);
    }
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
    assert_eq!(held_reasons(&r), vec!["not_idle", "no_session"]);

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

/// A probe whose transcript look stands in for the session's own prompt hook delivering its mail meanwhile: after
/// the waker read the inbox, before it marks anything.
struct HookMeanwhile(Arc<Mutex<Option<HearthPaths>>>);

impl SessionProbe for HookMeanwhile {
    fn processes(&self) -> Result<Vec<RunningProcess>, String> {
        Ok(Vec::new())
    }
    fn written_at(&self, _: &Path) -> Result<Option<DateTime<Utc>>, String> {
        if let Some(paths) = self.0.lock().unwrap().as_ref() {
            let db = HearthDb::open(paths).unwrap();
            let ids: Vec<i64> = db.read_inbox(CLAUDE, false, false, now()).unwrap().iter().map(|m| m.id).collect();
            db.mark_delivered(CLAUDE, &ids, Some(DeliveryRoute::PromptHook), false, now()).unwrap();
        }
        Ok(None)
    }
    fn holders(&self, _: &Path) -> Result<Vec<u32>, String> {
        Ok(Vec::new())
    }
}

#[test]
fn mail_its_own_hook_delivered_meanwhile_is_neither_woken_for_nor_put_back() {
    let slot = Arc::new(Mutex::new(None));
    let mut r = rig_boxed(AutoSwitch::On, None, Box::new(HookMeanwhile(Arc::clone(&slot))));
    *slot.lock().unwrap() = Some(r.paths.clone());
    let id = r.mail(CLAUDE, NeedsAction::None);
    let mut desk = session(CLAUDE, Provider::Anthropic, 10);
    desk.source_path = Some(PathBuf::from(r"C:\claude\projects\demo\bbbb2222.jsonl"));
    assert_eq!(r.waker.pass_with(std::slice::from_ref(&desk), &[], now()), None, "nothing left to wake it for");
    assert!(r.started.started().is_empty());
    assert!(!r.waker.is_busy());
    let turns = r.db().recent_auto_turns(5).unwrap();
    assert_eq!(turns[0].outcome, Some(TurnOutcome::Abandoned), "the turn row says it never ran");
    let rec = &r.db().delivery_records(&DeliveryFilter { limit: 1, ..Default::default() }).unwrap()[0];
    assert_eq!((rec.id, rec.route, rec.held.len()), (id, Some(DeliveryRoute::PromptHook), 0), "delivered once, by the hook");
}

#[test]
fn a_turn_that_never_wrote_its_end_is_swept_and_its_mail_put_back() {
    let mut r = rig(AutoSwitch::On, None, vec![]);
    let id = r.mail(NEON, NeedsAction::None);
    let sessions = [session(NEON, Provider::Google, 10)];
    assert_eq!(r.waker.pass_with(&sessions, &[], now()), Some(NEON.to_string()));
    // Its thread ended without reaching the store: the flag is down, the row still says running.
    r.waker.lose_turn();
    let later = now() + Duration::minutes(5);
    assert_eq!(r.waker.pass_with(&[], &[], later), None);
    let turns = r.db().recent_auto_turns(5).unwrap();
    assert_eq!(turns[0].outcome, Some(TurnOutcome::Abandoned));
    let rec = &r.db().delivery_records(&DeliveryFilter { limit: 1, ..Default::default() }).unwrap()[0];
    assert_eq!((rec.id, rec.delivered_at, rec.read_at), (id, None, None), "back in the inbox");
    let swept = rec.held.iter().find(|h| h.reason == "wake_failed").expect("put back as a failed wake");
    assert_eq!(swept.why.as_deref(), Some("its woken turn never finished"));
}

#[test]
fn no_session_is_woken_while_an_unfinished_turn_cannot_be_swept() {
    let mut r = rig(AutoSwitch::On, None, vec![]);
    let first = r.mail(NEON, NeedsAction::None);
    let sessions = [session(NEON, Provider::Google, 10)];
    assert_eq!(r.waker.pass_with(&sessions, &[], now()), Some(NEON.to_string()));
    r.waker.lose_turn();
    // The store refuses the sweep's writes; new mail waits rather than being woken for beside the unswept turn.
    r.db()
        .conn
        .execute_batch(
            "CREATE TRIGGER refuse BEFORE UPDATE ON auto_turns WHEN NEW.outcome = 'abandoned'
             BEGIN SELECT RAISE(ABORT, 'refused'); END;",
        )
        .unwrap();
    let second = r.mail(NEON, NeedsAction::None);
    let later = now() + Duration::minutes(5);
    assert_eq!(r.waker.pass_with(&sessions, &[], later), None);
    assert_eq!(r.started.started().len(), 1, "no second wake");
    // Once the sweep gets through, the lost turn's mail is back and one wake takes both.
    r.db().conn.execute_batch("DROP TRIGGER refuse;").unwrap();
    let after = later + Duration::minutes(5);
    assert_eq!(r.waker.pass_with(&sessions, &[], after), Some(NEON.to_string()));
    let started = r.started.started();
    assert_eq!(started.len(), 2);
    let mut ids = started[1].message_ids.clone();
    ids.sort_unstable();
    assert_eq!(ids, vec![first, second]);
}
