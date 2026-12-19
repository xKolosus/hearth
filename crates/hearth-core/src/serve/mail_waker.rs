//! Serve's mail waker: after scan generations (and once a minute, since mail and idle time arrive without one),
//! it runs the delivery policy for each session with unread mail and starts at most one woken turn at a time
//! through Hearth's runner, resuming that session in its own folder. Every turn, and every change in why a
//! session's mail is held, goes to `auto_turns`. With the switch off (the default) a pass reads anvil.json and
//! stops; under a "timed:" lock line it stops before touching anything else.

use super::external_lock::LockSource;
use super::scan::{lock_state, LockState, ScanBoard, MAX_WAIT};
use super::settings::AnvilSettings;
use super::woken_turn::{RunnerStarter, TurnStarter, WokenTurn};
use crate::db::HearthDb;
use crate::mailbox::{
    build_digest, decide, ownership, quota_view, wake_prompt, AgentMessage, AutoSwitch, Decision, DeliveryInputs,
    HoldReason, NewAutoTurn, SessionProbe, SystemSessionProbe, TurnMode, TurnOutcome,
};
use crate::model::{QuotaBucket, SessionRecord};
use crate::paths::HearthPaths;
use crate::run_mode::RunMode;
use crate::runner::RunRequest;
use crate::session_guard::held_by_hearth;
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
/// The ledger's tag for woken turns.
const TAG: &str = "mail-wake";

/// Starts the waker on its own thread, following `board`'s generations. `lock` is the machine's build lock.
pub fn start(paths: HearthPaths, board: Arc<ScanBoard>, lock: Option<Box<dyn LockSource>>) {
    std::thread::spawn(move || {
        let Ok(db) = HearthDb::open(&paths) else { return };
        // A turn still marked running was started by an earlier serve that never saw it end.
        let _ = db.abandon_open_auto_turns(Utc::now());
        let starter = Box::new(RunnerStarter { paths: paths.clone() });
        let mut waker = MailWaker::new(paths, db, lock, Box::new(SystemSessionProbe), starter);
        let mut seen = 0u64;
        loop {
            let asked = Instant::now();
            let published = board.wait_past(seen, MAX_WAIT);
            let fresh = published.generation > seen;
            seen = seen.max(published.generation);
            let now = Utc::now();
            if pass_due(waker.last_pass, fresh, now) {
                waker.last_pass = Some(now);
                let _ = catch_unwind(AssertUnwindSafe(|| waker.pass(now)));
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
    probe: Box<dyn SessionProbe>,
    starter: Box<dyn TurnStarter>,
    /// True while a woken turn runs: one at a time.
    busy: Arc<AtomicBool>,
    /// The last hold recorded per session, so the log shows changes, not every pass.
    held: HashMap<String, HoldReason>,
    last_pass: Option<DateTime<Utc>>,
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
            probe,
            starter,
            busy: Arc::new(AtomicBool::new(false)),
            held: HashMap::new(),
            last_pass: None,
        }
    }

    /// One pass over the stored snapshot; the id of the session it woke, if any.
    pub(crate) fn pass(&mut self, now: DateTime<Utc>) -> Option<String> {
        let (settings, lock) = self.may_look()?;
        let snap = self.db.load_fast_snapshot(&self.paths).ok().flatten()?;
        self.pass_over(&settings, lock, &snap.all_sessions, &snap.quota, now)
    }

    /// [`MailWaker::pass`] over sessions and quota handed in (tests).
    #[cfg(test)]
    pub(crate) fn pass_with(&mut self, sessions: &[SessionRecord], quota: &[QuotaBucket], now: DateTime<Utc>) -> Option<String> {
        let (settings, lock) = self.may_look()?;
        self.pass_over(&settings, lock, sessions, quota, now)
    }

    /// Cheap checks first: a woken turn already running, the switch, then a timed run (under which nothing at all
    /// happens). The settings and lock are read fresh every pass, so `hearth mail auto` needs no restart.
    fn may_look(&mut self) -> Option<(AnvilSettings, LockState)> {
        if self.busy.load(Ordering::SeqCst) {
            return None;
        }
        let settings = AnvilSettings::load(&self.paths);
        if settings.mail_auto == AutoSwitch::Off {
            self.held.clear();
            return None;
        }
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
        // Process command lines cost a PowerShell start: read once a pass, and only for a session every other
        // guard already lets through.
        let mut command_lines: Option<Vec<String>> = None;
        for (session_id, _) in &unread {
            // Mail for a session the snapshot does not know cannot be resumed anywhere: it waits for a reader.
            let Some(session) = sessions.iter().find(|s| &s.id == session_id) else { continue };
            let Ok(mail) = self.db.read_inbox(session_id, false, false, now) else { continue };
            if mail.is_empty() {
                continue;
            }
            let mut inputs = self.inputs(settings.mail_auto, lock, session, &mail, quota, now);
            let mut decision = decide(&inputs, &settings.mail_limits);
            if matches!(decision, Decision::Deliver { .. }) {
                let lines = command_lines.get_or_insert_with(|| self.probe.command_lines());
                let written = session.source_path.as_deref().and_then(|p| self.probe.written_at(p));
                inputs.session_open |= ownership(session_id, lines.as_slice(), written, now).is_open();
                decision = decide(&inputs, &settings.mail_limits);
            }
            match decision {
                Decision::Hold(reason) => self.note_hold(session, &mail, reason, now),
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
            // Open in a live process (Claude's registry, as serve stored it) or in a Hearth run: a woken turn would
            // only be refused, and its mail put back.
            session_open: session.live.is_some() || held_by_hearth(&self.paths.hearth_state_dir, &session.id),
            idle_secs,
            // Unknown counts as the limit reached: a store error must not open the gate.
            turns_last_hour: self.db.auto_turns_since(&session.id, now - Duration::hours(1)).unwrap_or(u32::MAX),
            depth: mail.iter().map(|m| m.depth).min().unwrap_or(0),
            needs_action: mail.iter().map(|m| m.needs_action).max().unwrap_or_default(),
            quota: quota_view(session.provider, &session.model, quota),
        }
    }

    fn note_hold(&mut self, session: &SessionRecord, mail: &[AgentMessage], reason: HoldReason, now: DateTime<Utc>) {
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
        let digest = build_digest(&session.id, mail)?;
        let depth = mail.iter().filter(|m| digest.listed.contains(&m.id)).map(|m| m.depth).max().unwrap_or(0);
        let own = self.db.session_run_prefs(&session.id).ok().flatten();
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
        if self.db.mark_messages_read(&session.id, &digest.listed, now).is_err() {
            let _ = self.db.finish_auto_turn(turn_id, TurnOutcome::Failed, 0, now);
            return None;
        }
        self.held.remove(&session.id);
        self.busy.store(true, Ordering::SeqCst);
        self.starter.start(WokenTurn { turn_id, request, message_ids: digest.listed }, Arc::clone(&self.busy));
        Some(turn_id)
    }

    /// Whether a woken turn is running (tests).
    #[cfg(test)]
    pub(crate) fn is_busy(&self) -> bool {
        self.busy.load(Ordering::SeqCst)
    }

    /// Frees the waker as a finished turn would (tests).
    #[cfg(test)]
    pub(crate) fn free(&self) {
        self.busy.store(false, Ordering::SeqCst);
    }
}
