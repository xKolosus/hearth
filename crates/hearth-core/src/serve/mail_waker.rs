//! Serve's mail waker: after scan generations (and once a minute, since mail and idle time arrive without one),
//! it runs the delivery policy for each session with unread mail and starts at most one woken turn at a time
//! through Hearth's runner, resuming that session in its own folder. Every turn, and every change in why a
//! session's mail is held, goes to `auto_turns`, and each message's holds to its delivery record. With the switch
//! off (the default) a pass reads anvil.json, notes the unread mail as held (auto off) and stops; under a "timed:"
//! lock line it stops before touching anything else. Its thread also puts old mail of closed sessions away (`mail_away`).
//!
//! A session is woken only when `session_guard::open_state` finds it closed by every sign it reads (Hearth's lock,
//! Claude's live registry or agy's log, a process naming it, a fresh transcript): one that is open, or whose state
//! cannot be told, keeps its mail for its own hooks. The woken turn's claim reads the same signs again.

use super::external_lock::LockSource;
use super::mail_away;
use super::scan::{lock_state, LockState, ScanBoard, MAX_WAIT};
use super::settings::AnvilSettings;
use super::woken_turn::{RunnerStarter, TurnStarter, WokenTurn};
use crate::db::HearthDb;
use crate::mailbox::{
    build_digest, decide, quota_view, wake_prompt, AgentMessage, AutoSwitch, Decision, DeliveryInputs, DeliveryRoute,
    HoldReason, KeptLines, NewAutoTurn, OncePerPass, SessionProbe, SystemSessionProbe, TurnMode, TurnOutcome,
    HELD_NO_SESSION, HELD_SUBAGENT,
};
use crate::model::{QuotaBucket, SessionRecord};
use crate::paths::HearthPaths;
use crate::run_mode::RunMode;
use crate::runner::RunRequest;
use crate::session_guard::{open_state, Check, Openness};
use chrono::{DateTime, Duration, Utc};
use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

/// Passes after a scan generation come at most this often: a busy session publishes one every few seconds.
const MIN_GAP_SECS: i64 = 15;
/// A pass this often without a generation: idle sessions publish none, and that is when they may be woken.
const RECHECK_SECS: i64 = 60;
/// How long one read of the process's command lines serves later passes.
const KEEP_COMMAND_LINES: std::time::Duration = std::time::Duration::from_secs(45);
/// The ledger's tag for woken turns.
const TAG: &str = "mail-wake";

/// Starts the waker on its own thread, following `board`'s generations. `lock` is the machine's build lock.
pub fn start(paths: HearthPaths, board: Arc<ScanBoard>, lock: Option<Box<dyn LockSource>>) {
    std::thread::spawn(move || {
        let Ok(db) = HearthDb::open(&paths) else { return };
        // A turn still marked running was started by an earlier serve that never saw it end: its mail goes back.
        if let Err(e) = db.abandon_open_auto_turns(Utc::now()) {
            eprintln!("hearth serve: sweeping unfinished woken turns failed ({e}); the first pass tries again");
        }
        let starter = Box::new(RunnerStarter { paths: paths.clone() });
        // The process list is kept between passes for a while: a PowerShell start each minute is most of the cost.
        let probe = Box::new(KeptLines::new(Box::new(SystemSessionProbe), KEEP_COMMAND_LINES));
        let mut waker = MailWaker::new(paths, db, lock, probe, starter);
        let mut seen = 0u64;
        loop {
            let asked = Instant::now();
            let published = board.wait_past(seen, None, MAX_WAIT);
            let fresh = published.generation > seen;
            seen = seen.max(published.generation);
            let now = Utc::now();
            if pass_due(waker.last_pass, fresh, now) {
                waker.last_pass = Some(now);
                let _ = catch_unwind(AssertUnwindSafe(|| waker.pass(now)));
                let _ = catch_unwind(AssertUnwindSafe(|| waker.put_away_old_mail(now)));
            }
            // A board that answers at once without news (a poisoned lock) must not turn this into a spin.
            if !fresh && asked.elapsed() < std::time::Duration::from_millis(100) {
                std::thread::sleep(std::time::Duration::from_secs(1));
            }
        }
    });
}

/// Whether a pass is due: the first one, one a minute, or a new generation after the short gap.
pub(crate) fn pass_due(last: Option<DateTime<Utc>>, fresh: bool, now: DateTime<Utc>) -> bool {
    match last.map(|t| (now - t).num_seconds()) {
        None => true,
        Some(s) => s >= RECHECK_SECS || (fresh && s >= MIN_GAP_SECS),
    }
}

pub(crate) struct MailWaker {
    paths: HearthPaths,
    db: HearthDb,
    lock: Option<Box<dyn LockSource>>,
    probe: Arc<dyn SessionProbe>,
    starter: Box<dyn TurnStarter>,
    /// True while a woken turn runs: one at a time.
    busy: Arc<AtomicBool>,
    /// The last hold recorded per session, so the log shows changes, not every pass.
    held: HashMap<String, HoldReason>,
    /// The last hold noted on each session's mail records, with its newest message: the store is written again
    /// only when the reason or the mail changes.
    noted: HashMap<String, (&'static str, i64)>,
    /// Switched off: the unread mail (count, newest id) last noted as held for that.
    off_noted: Option<(i64, i64)>,
    last_pass: Option<DateTime<Utc>>,
    /// When mail for closed sessions was last looked for.
    last_away: Option<DateTime<Utc>>,
}

impl MailWaker {
    pub(crate) fn new(
        paths: HearthPaths,
        db: HearthDb,
        lock: Option<Box<dyn LockSource>>,
        probe: Box<dyn SessionProbe>,
        starter: Box<dyn TurnStarter>,
    ) -> Self {
        MailWaker {
            paths,
            db,
            lock,
            probe: Arc::from(probe),
            starter,
            busy: Arc::new(AtomicBool::new(false)),
            held: HashMap::new(),
            noted: HashMap::new(),
            off_noted: None,
            last_pass: None,
            last_away: None,
        }
    }

    /// One pass over the stored snapshot; the id of the session it woke, if any.
    pub(crate) fn pass(&mut self, now: DateTime<Utc>) -> Option<String> {
        let (settings, lock) = self.may_look(now)?;
        let snap = self.db.load_fast_snapshot(&self.paths).ok().flatten()?;
        self.pass_over(&settings, lock, &snap.all_sessions, &snap.quota, now)
    }

    /// [`MailWaker::pass`] over sessions and quota handed in (tests).
    #[cfg(test)]
    pub(crate) fn pass_with(&mut self, sessions: &[SessionRecord], quota: &[QuotaBucket], now: DateTime<Utc>) -> Option<String> {
        let (settings, lock) = self.may_look(now)?;
        self.pass_over(&settings, lock, sessions, quota, now)
    }

    /// Once an hour, puts away what waited for days in closed sessions, whether the switch is on or off: it wakes
    /// nobody. Here and not in serve's tick, as it may list the machine's processes, which takes a while.
    pub(crate) fn put_away_old_mail(&mut self, now: DateTime<Utc>) {
        let every = Duration::minutes(mail_away::LOOK_EVERY_MINUTES);
        let timed = || lock_state(self.lock.as_ref().and_then(|l| l.read()).as_deref()) == LockState::Timed;
        if self.last_away.is_some_and(|at| now - at < every) || timed() {
            return;
        }
        // Without a list of sessions nothing can be told, so nothing is put away; the next pass tries again.
        let Ok(Some(snap)) = self.db.load_fast_snapshot(&self.paths) else { return };
        self.last_away = Some(now);
        mail_away::put_away(&self.paths, &self.db, &snap.all_sessions, self.probe.as_ref(), now);
    }

    /// Cheap checks first: a woken turn already running, the switch, then a timed run (under which nothing at all
    /// happens). The settings and lock are read fresh every pass, so `hearth mail auto` needs no restart. Switched
    /// off, the unread mail is noted as held for that (once per message), so its record says why it waited.
    fn may_look(&mut self, now: DateTime<Utc>) -> Option<(AnvilSettings, LockState)> {
        if self.busy.load(Ordering::SeqCst) {
            return None;
        }
        // No turn of ours runs, so a turn still marked running never wrote its end (its thread could not reach the
        // store): abandon it and put its mail back. Retried every pass until it goes through; until then nothing is
        // woken, since a wake beside an unswept turn could deliver its mail a third time once the sweep succeeds.
        if let Err(e) = self.db.abandon_open_auto_turns(now) {
            eprintln!("hearth serve: sweeping unfinished woken turns failed ({e}); no wake until a pass gets through");
            return None;
        }
        let settings = AnvilSettings::load(&self.paths);
        if settings.mail_auto == AutoSwitch::Off {
            self.held.clear();
            self.noted.clear();
            let unread = self.db.unread_high_water().ok();
            if unread.is_some() && unread != self.off_noted {
                if self.db.note_all_unread_held(HoldReason::AutoOff.db_text(), now).is_ok() {
                    self.off_noted = unread;
                }
            }
            return None;
        }
        self.off_noted = None;
        let lock = lock_state(self.lock.as_ref().and_then(|l| l.read()).as_deref());
        (lock != LockState::Timed).then_some((settings, lock))
    }

    fn pass_over(
        &mut self,
        settings: &AnvilSettings,
        lock: LockState,
        sessions: &[SessionRecord],
        quota: &[QuotaBucket],
        now: DateTime<Utc>,
    ) -> Option<String> {
        let unread = self.db.unread_message_counts().ok()?;
        self.held.retain(|id, _| unread.iter().any(|(u, _)| u == id));
        self.noted.retain(|id, _| unread.iter().any(|(u, _)| u == id));
        // Process command lines cost a PowerShell start: read once a pass, and only for a session every other
        // guard already lets through.
        let machine = Arc::clone(&self.probe);
        let probe = OncePerPass::new(machine.as_ref());
        for (session_id, _) in &unread {
            let Ok(mail) = self.db.read_inbox(session_id, false, false, now) else { continue };
            // The person's own mail waits for Hearth's window.
            if mail.is_empty() || session_id.is_empty() {
                continue;
            }
            // Mail for a session the snapshot does not know cannot be resumed anywhere: it waits for a reader.
            let Some(session) = sessions.iter().find(|s| &s.id == session_id) else {
                self.note_once(session_id, &mail, HELD_NO_SESSION, None, now);
                continue;
            };
            // A subagent runs inside its parent's process, which no sign ties to the subagent's id: it would look closed.
            if session.is_subagent {
                self.note_once(session_id, &mail, HELD_SUBAGENT, None, now);
                continue;
            }
            let mut inputs = self.inputs(settings.mail_auto, lock, session, &mail, quota, now);
            let mut decision = decide(&inputs, &settings.mail_limits);
            let mut why = None;
            if matches!(decision, Decision::Deliver { .. }) {
                let check = Check::Mail { transcript: session.source_path.as_deref() };
                match open_state(&self.paths, session.provider, session_id, &check, &probe, now) {
                    Openness::Closed => {}
                    Openness::Open(_) => {
                        inputs.session_open = true;
                        decision = decide(&inputs, &settings.mail_limits);
                    }
                    Openness::Unknown(cannot) => {
                        decision = Decision::Hold(HoldReason::OpenUnknown);
                        why = Some(cannot);
                    }
                }
            }
            match decision {
                Decision::Hold(reason) => self.note_hold(session, &mail, reason, why.as_deref(), now),
                Decision::Deliver { mode } => {
                    if self.wake(session, &mail, mode, now).is_some() {
                        return Some(session.id.clone());
                    }
                }
            }
        }
        None
    }

    fn inputs(
        &self,
        auto: AutoSwitch,
        lock: LockState,
        session: &SessionRecord,
        mail: &[AgentMessage],
        quota: &[QuotaBucket],
        now: DateTime<Utc>,
    ) -> DeliveryInputs {
        // A session shown as working or waiting on a question is someone's, whatever its last write says.
        let idle_secs = if session.status.is_active() {
            0
        } else {
            session.updated_at.map_or(i64::MAX, |t| (now - t).num_seconds())
        };
        DeliveryInputs {
            auto,
            lock,
            provider: session.provider,
            // Open in a live process, as serve's last scan of Claude's registry saw it: the cheap sign. The full check
            // (`open_state`) runs only for a session every other guard lets through.
            session_open: session.live.is_some(),
            idle_secs,
            // Unknown counts as the limit reached: a store error must not open the gate.
            turns_last_hour: self.db.auto_turns_since(&session.id, now - Duration::hours(1)).unwrap_or(u32::MAX),
            depth: mail.iter().map(|m| m.depth).min().unwrap_or(0),
            needs_action: mail.iter().map(|m| m.needs_action).max().unwrap_or_default(),
            quota: quota_view(session.provider, &session.model, quota),
        }
    }

    /// Notes `reason` on the records of `mail` (`why`: what could not be read), unless this session's mail was
    /// last noted for it with the same newest message. The store notes each reason once per message anyway; this
    /// spares it the write every pass.
    fn note_once(
        &mut self,
        session_id: &str,
        mail: &[AgentMessage],
        reason: &'static str,
        why: Option<&str>,
        now: DateTime<Utc>,
    ) {
        let newest = mail.iter().map(|m| m.id).max().unwrap_or(0);
        if self.noted.get(session_id) == Some(&(reason, newest)) {
            return;
        }
        let ids: Vec<i64> = mail.iter().map(|m| m.id).collect();
        if self.db.note_held(session_id, &ids, reason, why, now).is_ok() {
            self.noted.insert(session_id.to_string(), (reason, newest));
        }
    }

    fn note_hold(
        &mut self,
        session: &SessionRecord,
        mail: &[AgentMessage],
        reason: HoldReason,
        why: Option<&str>,
        now: DateTime<Utc>,
    ) {
        // Each message's record notes the reason once (new mail under an old hold included).
        self.note_once(&session.id, mail, reason.db_text(), why, now);
        if self.held.get(&session.id) == Some(&reason) {
            return;
        }
        self.held.insert(session.id.clone(), reason);
        let turn = NewAutoTurn {
            session_id: session.id.clone(),
            provider: session.provider,
            message_ids: mail.iter().map(|m| m.id).collect(),
            depth: mail.iter().map(|m| m.depth).max().unwrap_or(0),
            decision: Decision::Hold(reason),
        };
        let _ = self.db.record_held_turn(&turn, now);
    }

    /// Records the turn, marks the mail the digest names as delivered, and hands the run to the starter.
    fn wake(&mut self, session: &SessionRecord, mail: &[AgentMessage], mode: TurnMode, now: DateTime<Utc>) -> Option<i64> {
        let digest = build_digest(&session.id, mail, now)?;
        let depth = mail.iter().filter(|m| digest.listed.contains(&m.id)).map(|m| m.depth).max().unwrap_or(0);
        let own = {
            let runs = session.source_path.as_deref().and_then(crate::transcript_model_id);
            let listed = crate::saved_models(&self.paths.hearth_state_dir, session.provider);
            self.db.session_run_prefs_now(&session.id, runs.as_deref(), &listed).ok().flatten()
        };
        let request = RunRequest {
            provider: session.provider,
            session_id: Some(session.id.clone()),
            repo: session.repo.clone(),
            cwd: session.cwd.clone(),
            model: own.as_ref().and_then(|c| c.model.clone()),
            effort: own.as_ref().and_then(|c| c.effort.clone()),
            mode: mode.run_mode(session.provider, own.as_ref().map_or(RunMode::Default, |c| c.mode)),
            tag: Some(TAG.to_string()),
            prompt: wake_prompt(&session.id, &digest, mode),
            // Never always-proceed, whatever the session's own settings say (Cosmin, 14 Dec).
            skip_permissions: false,
            handoff_from: None,
        };
        let turn = NewAutoTurn {
            session_id: session.id.clone(),
            provider: session.provider,
            message_ids: digest.listed.clone(),
            depth,
            decision: Decision::Deliver { mode },
        };
        // Recorded before anything is sent, so a reply the session sends is already one level deeper.
        let turn_id = self.db.start_auto_turn(&turn, now).ok()?;
        // Only what this wake marks is its to deliver (and to put back): the session's own hook may have shown some,
        // or all, since the inbox was read. With nothing left, there is no turn to run.
        let marked = self.db.mark_delivered_ids(&session.id, &digest.listed, Some(DeliveryRoute::Wake), false, now);
        let message_ids = match marked {
            Ok(ids) if !ids.is_empty() => ids,
            Ok(_) => {
                let _ = self.db.finish_auto_turn(turn_id, TurnOutcome::Abandoned, 0, now);
                return None;
            }
            Err(_) => {
                let _ = self.db.finish_auto_turn(turn_id, TurnOutcome::Failed, 0, now);
                return None;
            }
        };
        self.held.remove(&session.id);
        // Mail the turn puts back may be held again, and that is noted afresh.
        self.noted.remove(&session.id);
        self.busy.store(true, Ordering::SeqCst);
        let turn = WokenTurn { turn_id, request, message_ids, transcript: session.source_path.clone() };
        self.starter.start(turn, Arc::clone(&self.busy));
        Some(turn_id)
    }

    /// Whether a woken turn is running (tests).
    #[cfg(test)]
    pub(crate) fn is_busy(&self) -> bool {
        self.busy.load(Ordering::SeqCst)
    }

    /// Frees the waker as a turn whose thread never reached the store would: its row still running (tests).
    #[cfg(test)]
    pub(crate) fn lose_turn(&self) {
        self.busy.store(false, Ordering::SeqCst);
    }

    /// Frees the waker as a finished turn would, its end written first (tests).
    #[cfg(test)]
    pub(crate) fn free(&self) {
        for t in self.db.recent_auto_turns(100).unwrap_or_default() {
            if t.outcome == Some(TurnOutcome::Running) {
                let _ = self.db.finish_auto_turn(t.id, TurnOutcome::Completed, 0, Utc::now());
            }
        }
        self.busy.store(false, Ordering::SeqCst);
    }
}
