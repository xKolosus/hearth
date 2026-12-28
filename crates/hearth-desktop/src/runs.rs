//! The agent runs in flight, at most one per session: a send in one session never waits on another session's
//! run, and a second send in a session that is already running is queued behind it.

use hearth_core::{
    format_duration, Ask, AskKind, AskReply, LedgerRun, Provider, RunControl, RunEvent, RunMode, RunOutcome, SessionStatus,
};
use hearth_core::holder::Noted;
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Instant;

/// How much streamed text a run keeps for its live preview, and what it trims back to past that.
const STREAM_KEEP_MAX: usize = 16_000;
const STREAM_KEEP_AFTER_TRIM: usize = 8_000;

/// Which run: a session's, or a new session's whose id the CLI has not told us yet.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RunKey {
    Session(String),
    Fresh(u64),
}

/// What a run was started for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunKind {
    /// A turn in a session that already exists.
    Reply,
    /// The first turn of a new session (a new chat or a handoff).
    NewSession,
}

/// What to do with a new send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admission {
    Start,
    /// The session is running; the send waits in the queue behind it.
    Queue,
}

/// What a stop request did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopRequest {
    Sent,
    AlreadyStopping,
}

/// A message sent into a running turn.
#[derive(Debug, Clone)]
pub struct Said {
    pub id: String,
    pub text: String,
    pub at: chrono::DateTime<chrono::Utc>,
    /// The agent has read it.
    pub heard: bool,
}

/// One run as the UI shows it.
#[derive(Debug, Clone)]
pub struct ActiveRun {
    pub provider: Provider,
    pub model: Option<String>,
    pub repo: String,
    /// The folder it works in, when known.
    pub cwd: Option<std::path::PathBuf>,
    pub session_id: Option<String>,
    pub kind: RunKind,
    pub status: SessionStatus,
    pub started_at: Instant,
    /// What was sent, and when: the conversation shows it until the transcript does.
    pub prompt: String,
    pub sent_at: chrono::DateTime<chrono::Utc>,
    pub stream_text: String,
    /// The same words whole, one part for each stretch between tools, as a transcript keeps them.
    pub parts: Vec<String>,
    pub last_tool: Option<String>,
    /// The next words begin a part of their own.
    pub new_words: bool,
    /// How many things in the background it waits for, its answer over.
    pub waits_for: usize,
    /// What it may do without asking.
    pub mode: RunMode,
    /// Its provider does not answer and it tries again: why.
    pub retrying: Option<String>,
    /// What it waits for its person to answer, oldest first.
    pub asks: Vec<Ask>,
    /// What was sent into it while it worked, oldest first.
    pub said: Vec<Said>,
    /// It was stopped because it asked something and no window was open for hours.
    pub unanswered: bool,
    pub control: RunControl,
}

impl ActiveRun {
    #[cfg(test)]
    pub fn new(
        provider: Provider,
        repo: String,
        session_id: Option<String>,
        control: RunControl,
    ) -> Self {
        Self::with_model(provider, None, repo, session_id, control)
    }

    pub fn with_model(
        provider: Provider,
        model: Option<String>,
        repo: String,
        session_id: Option<String>,
        control: RunControl,
    ) -> Self {
        let session_id = session_id.filter(|sid| !sid.is_empty());
        let model = model.filter(|m| !m.trim().is_empty());
        let kind = if session_id.is_some() { RunKind::Reply } else { RunKind::NewSession };
        ActiveRun {
            provider,
            model,
            repo,
            cwd: None,
            session_id,
            kind,
            status: SessionStatus::Answering,
            started_at: Instant::now(),
            prompt: String::new(),
            sent_at: chrono::Utc::now(),
            stream_text: String::new(),
            parts: Vec::new(),
            last_tool: None,
            new_words: false,
            waits_for: 0,
            mode: RunMode::Default,
            retrying: None,
            asks: Vec::new(),
            said: Vec::new(),
            unanswered: false,
            control,
        }
    }

    /// Takes in a progress event. The ending events (`Finished`, `Failed`) are the registry's to handle.
    pub fn apply(&mut self, event: &RunEvent) {
        match event {
            RunEvent::Started { provider, repo } => {
                self.provider = *provider;
                self.repo = repo.clone();
            }
            RunEvent::Status(status) => self.status = status.clone(),
            RunEvent::SessionKnown(sid) => self.session_id = Some(sid.clone()),
            RunEvent::Model(m) => {
                if !m.trim().is_empty() {
                    self.model = Some(m.clone());
                }
            }
            RunEvent::Tool(name) => self.last_tool = Some(name.clone()),
            RunEvent::NewWords => self.new_words = true,
            RunEvent::WaitsFor(n) => self.waits_for = *n,
            RunEvent::Retrying(why) => self.retrying.clone_from(why),
            RunEvent::Delta(chunk) => {
                let goes_on = self.last_tool.is_none() && !std::mem::take(&mut self.new_words);
                match self.parts.last_mut().filter(|_| goes_on) {
                    Some(part) => part.push_str(chunk),
                    None => {
                        if !self.stream_text.is_empty() {
                            self.push_text("\n\n");
                        }
                        self.parts.push(chunk.clone());
                    }
                }
                // Words again: the tool before them is done.
                self.status = SessionStatus::Answering;
                self.last_tool = None;
                self.push_text(chunk);
            }
            RunEvent::Asked(ask) => self.asks.push((**ask).clone()),
            RunEvent::AskWithdrawn(id) => self.asks.retain(|a| a.id != *id),
            RunEvent::Heard(id) => self.said.iter_mut().filter(|s| s.id == *id).for_each(|s| s.heard = true),
            RunEvent::Finished { .. } | RunEvent::Failed(_) => {}
        }
    }

    /// Takes in what happened before this window took the run up.
    pub fn catch_up(&mut self, so_far: &[Noted]) {
        for line in so_far {
            match line {
                Noted::Event(event) => self.apply(event),
                Noted::Said { id, text, at } => {
                    self.said.push(Said { id: id.clone(), text: text.trim().to_string(), at: *at, heard: false });
                }
                Noted::Answered(id) => self.asks.retain(|a| a.id != *id),
                Noted::Unanswered => self.unanswered = true,
                Noted::StopAsked => {}
            }
        }
    }

    fn display_actor(&self) -> String {
        match self.model.as_deref().filter(|m| !m.trim().is_empty()) {
            Some(m) => hearth_core::normalize_model_name(m),
            None => crate::ui::provider_display_name(self.provider).to_string(),
        }
    }

    /// Appends streamed text, keeping only a recent window so a long run's preview stays cheap.
    pub fn push_text(&mut self, chunk: &str) {
        self.stream_text.push_str(chunk);
        if self.stream_text.len() > STREAM_KEEP_MAX {
            let keep_from = self.stream_text.len() - STREAM_KEEP_AFTER_TRIM;
            if let Some((idx, _)) = self.stream_text.char_indices().find(|(i, _)| *i >= keep_from) {
                self.stream_text.drain(..idx);
            }
        }
    }

    pub fn request_stop(&self) -> StopRequest {
        if self.is_stopping() {
            return StopRequest::AlreadyStopping;
        }
        self.control.stop();
        StopRequest::Sent
    }

    pub fn is_stopping(&self) -> bool {
        self.control.is_stop_requested()
    }

    /// The status bar's line for this run.
    pub fn banner_text(&self) -> String {
        let actor = self.display_actor();
        if self.is_stopping() {
            return format!("Stopping {actor} ({})…", self.repo);
        }
        if !self.asks.is_empty() {
            return format!("{actor} ({}) waits for your answer", self.repo);
        }
        if self.waits_for > 0 {
            return format!("{actor} ({}) waits for its work in the background", self.repo);
        }
        if let Some(why) = &self.retrying {
            return format!("{actor} ({}) · {why}", self.repo);
        }
        let tool_part = self.last_tool.as_deref().map(|t| format!(" · {}", hearth_core::work::describe(t, None))).unwrap_or_default();
        format!(
            "Running {actor} ({}) · {}{tool_part}",
            self.repo,
            // Whole seconds, as the strip counts: tenths only flicker.
            format_duration(self.started_at.elapsed().as_secs() as f64).replace(".0s", "s")
        )
    }

    /// What the Focus view's live strip says of this run while its transcript says nothing yet; the time stands beside it.
    pub fn strip_text(&self) -> String {
        if self.is_stopping() {
            return "Stopping…".to_string();
        }
        if self.waits_for > 0 {
            return "Waiting for its work in the background".to_string();
        }
        if let Some(why) = &self.retrying {
            return why.clone();
        }
        match (&self.status, &self.last_tool) {
            (SessionStatus::ToolUse(t), _) | (_, Some(t)) if !t.is_empty() => hearth_core::work::describe(t, None),
            _ if self.stream_text.trim().is_empty() => "Thinking".to_string(),
            _ => "Writing".to_string(),
        }
    }

}

/// How a run ended.
#[derive(Debug, Clone)]
pub enum Ending {
    Finished { ledger: LedgerRun, outcome: RunOutcome },
    /// It could not be launched or followed (no ledger entry), or its thread ended without saying.
    Failed(String),
}

/// A run that ended, taken out of the registry.
#[derive(Debug, Clone)]
pub struct Ended {
    /// The key it ran under when it ended (a new session's run that never learned its id keeps its fresh key).
    pub key: RunKey,
    pub run: ActiveRun,
    pub ending: Ending,
}

impl Ended {
    /// Why it gave no answer, or stopped before the end; none for one that finished or was stopped.
    pub fn why_it_failed(&self) -> Option<String> {
        match &self.ending {
            Ending::Failed(err) => Some(err.clone()),
            Ending::Finished { ledger, outcome: RunOutcome::Failed { exit_code } } => {
                // With words written and no known error, the ledger holds the words again.
                let said = ledger.response_preview.trim();
                let written: String = self.run.parts.concat();
                Some(if said.is_empty() || written.trim().starts_with(said.trim_end_matches('\u{2026}')) {
                    format!("It ended with an error{} and gave no reason.", exit_code.map(|c| format!(" (exit {c})")).unwrap_or_default())
                } else {
                    said.to_string()
                })
            }
            Ending::Finished { .. } => None,
        }
    }

    /// The session the run belonged to, as far as anyone knows.
    pub fn session_id(&self) -> Option<&str> {
        match &self.ending {
            Ending::Finished { ledger, .. } if !ledger.session_id.is_empty() => Some(ledger.session_id.as_str()),
            _ => self.run.session_id.as_deref(),
        }
    }
}

/// What one look at the runs' events found.
#[derive(Debug, Default)]
pub struct Drained {
    /// Some run reported progress.
    pub progressed: bool,
    /// Some run asked for something, or no longer waits for it.
    pub asks_changed: bool,
    /// A run read what was sent into it.
    pub heard: bool,
    /// A new session's run learned its session, so it now shows under that session.
    pub rekeyed: bool,
    /// New sessions' runs that learned their session id: the fresh key each started under, and the id. Listed even
    /// when the run also ended in the same look.
    pub learned: Vec<(RunKey, String)>,
    pub ended: Vec<Ended>,
}

struct LiveRun {
    run: ActiveRun,
    events: Receiver<RunEvent>,
}

/// Every run in flight, keyed by session.
#[derive(Default)]
pub struct Runs {
    live: HashMap<RunKey, LiveRun>,
    next_fresh: u64,
    /// The run that the open new-session page began: it alone shows there and may open its session. None on an empty page.
    pub page: Option<RunKey>,
}

impl Runs {
    /// Whether a send to `session_id` may start now or must wait behind that session's run. A new session
    /// (`None`) never waits.
    pub fn admit(&self, session_id: Option<&str>) -> Admission {
        match session_id.filter(|sid| !sid.is_empty()) {
            Some(sid) if self.is_running(sid) => Admission::Queue,
            _ => Admission::Start,
        }
    }

    /// Registers a run that has just started, with the channel its thread reports on.
    pub fn start(&mut self, run: ActiveRun, events: Receiver<RunEvent>) -> RunKey {
        let key = match run.session_id.as_deref() {
            Some(sid) => RunKey::Session(sid.to_string()),
            None => {
                self.next_fresh += 1;
                self.page = Some(RunKey::Fresh(self.next_fresh));
                RunKey::Fresh(self.next_fresh)
            }
        };
        self.live.insert(key.clone(), LiveRun { run, events });
        key
    }

    pub fn is_running(&self, session_id: &str) -> bool {
        self.live.contains_key(&RunKey::Session(session_id.to_string()))
    }

    pub fn for_session(&self, session_id: &str) -> Option<&ActiveRun> {
        self.live.get(&RunKey::Session(session_id.to_string())).map(|live| &live.run)
    }

    /// The run the Focus view shows (and Stop ends): the selected session's own, or on a new session's page the one
    /// that was begun there.
    pub fn shown_for(&self, selected: Option<&str>) -> Option<&ActiveRun> {
        match selected {
            Some(sid) => self.for_session(sid),
            None => self.live.get(self.page.as_ref()?).map(|live| &live.run),
        }
    }

    /// Sends `text` into the session's running turn; false when that turn takes nothing in, so it must wait.
    pub fn say(&mut self, session_id: &str, text: &str) -> bool {
        let Some(live) = self.live.get_mut(&RunKey::Session(session_id.to_string())) else { return false };
        let (at, id) = (chrono::Utc::now(), message_id());
        let sent = live.run.control.say(&id, text);
        if sent {
            live.run.said.push(Said { id, text: text.trim().to_string(), at, heard: false });
        }
        sent
    }

    /// Gives the run shown for `selected` another mode; with Auto, also a yes to what it waits for, but for questions with
    /// answers to choose from. Its key, and whether the run took the mode; `None` when nothing changed.
    pub fn set_mode(&mut self, selected: Option<&str>, mode: RunMode) -> Option<(RunKey, bool)> {
        let key = selected.map_or_else(|| self.page.clone(), |sid| Some(RunKey::Session(sid.to_string())))?;
        let run = &mut self.live.get_mut(&key)?.run;
        if run.mode == mode {
            return None;
        }
        run.mode = mode;
        let took = run.control.set_mode(mode);
        if took && mode == RunMode::Auto {
            let (choose, allow): (Vec<Ask>, Vec<Ask>) = run.asks.drain(..).partition(|a| matches!(a.kind, AskKind::Questions(_)));
            run.asks = choose;
            for ask in allow {
                run.control.answer(&ask, &AskReply::Allow);
            }
        }
        Some((key, took))
    }

    /// Answers `ask`; false when its run is gone. Either way it is off the card.
    pub fn answer(&mut self, ask: &Ask, reply: &AskReply) -> bool {
        let Some(live) = self.live.values_mut().find(|l| l.run.asks.iter().any(|a| a.id == ask.id)) else { return false };
        live.run.asks.retain(|a| a.id != ask.id);
        live.run.control.answer(ask, reply)
    }

    /// The run the status bar names: the shown one, else one that waits for an answer, else the newest of any.
    pub fn banner_run(&self, selected: Option<&str>) -> Option<&ActiveRun> {
        self.shown_for(selected)
            .or_else(|| self.live.values().map(|live| &live.run).max_by_key(|run| (!run.asks.is_empty(), run.started_at)))
    }

    /// The status bar's line: the named run, and how many others are going.
    pub fn banner_text(&self, selected: Option<&str>) -> Option<String> {
        let run = self.banner_run(selected)?;
        let others = self.live.len() - 1;
        Some(match others {
            0 => run.banner_text(),
            n => format!("{} · {n} more running", run.banner_text()),
        })
    }

    /// Runs that end when this program does.
    pub fn ending_with_window(&self) -> usize {
        self.live.values().filter(|live| !live.run.control.is_held()).count()
    }

    pub fn is_empty(&self) -> bool {
        self.live.is_empty()
    }

    pub fn len(&self) -> usize {
        self.live.len()
    }

    /// Questions of any run that wait for an answer.
    pub fn waiting_asks(&self) -> usize {
        self.live.values().map(|live| live.run.asks.len()).sum()
    }

    /// Takes in every event the runs sent since the last call. Ended runs leave the registry and are returned;
    /// a run whose thread went away without its last word ends as failed, so it never shows as running for ever.
    pub fn drain(&mut self) -> Drained {
        let mut drained = Drained::default();
        let keys: Vec<RunKey> = self.live.keys().cloned().collect();
        for key in keys {
            let Some(live) = self.live.get_mut(&key) else { continue };
            let mut ending = None;
            let mut learned_session = None;
            loop {
                match live.events.try_recv() {
                    Ok(RunEvent::Finished { run, outcome }) => {
                        ending = Some(Ending::Finished { ledger: run, outcome });
                        break;
                    }
                    Ok(RunEvent::Failed(err)) => {
                        ending = Some(Ending::Failed(err));
                        break;
                    }
                    Ok(event) => {
                        if let RunEvent::SessionKnown(sid) = &event {
                            learned_session = Some(sid.clone());
                        }
                        drained.asks_changed |= matches!(event, RunEvent::Asked(_) | RunEvent::AskWithdrawn(_));
                        drained.heard |= matches!(event, RunEvent::Heard(_));
                        live.run.apply(&event);
                        drained.progressed = true;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        ending = Some(Ending::Failed("the run ended without reporting how".into()));
                        break;
                    }
                }
            }
            let learned_session = learned_session.filter(|_| matches!(key, RunKey::Fresh(_)));
            if let Some(sid) = &learned_session {
                drained.learned.push((key.clone(), sid.clone()));
            }
            if let Some(ending) = ending {
                if let Some(live) = self.live.remove(&key) {
                    drained.ended.push(Ended { key, run: live.run, ending });
                }
            } else if let Some(sid) = learned_session {
                drained.rekeyed |= self.rekey(&key, sid);
            }
        }
        // One notice shows at a time: a new session that never began is told last, as no row says so.
        drained.ended.sort_by_key(|e| matches!(e.key, RunKey::Fresh(_)));
        drained
    }

    /// Files a new session's run under the session it turned out to be. False if that session already has a
    /// run (it cannot, for a session that did not exist), in which case it stays where it was.
    fn rekey(&mut self, from: &RunKey, session_id: String) -> bool {
        let to = RunKey::Session(session_id);
        if self.live.contains_key(&to) {
            return false;
        }
        match self.live.remove(from) {
            Some(live) => {
                self.live.insert(to, live);
                true
            }
            None => false,
        }
    }

    /// Which queued send to start next, given the queue in order as (id, session): the first one for `ended`, the session
    /// whose run just ended. What waits in another session waits for that one's own end.
    pub fn next_queued<'a>(
        &self,
        queue: impl IntoIterator<Item = (i64, Option<&'a str>)>,
        ended: Option<&str>,
    ) -> Option<i64> {
        let ended = ended.filter(|sid| self.admit(Some(sid)) == Admission::Start)?;
        queue.into_iter().find(|(_, sid)| *sid == Some(ended)).map(|(id, _)| id)
    }
}

/// A new id for a message, in the form of a UUID, as Claude Code expects.
fn message_id() -> String {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let at = chrono::Utc::now().timestamp_micros();
    format!("{n:08x}-{:04x}-4000-8000-{:012x}", std::process::id() & 0xffff, at & 0xffff_ffff_ffff)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use chrono::Utc;
    use hearth_core::TokenUsage;
    use std::sync::mpsc::{self, Sender};

    fn run_in(session: Option<&str>) -> ActiveRun {
        ActiveRun::new(Provider::Anthropic, "hearth".into(), session.map(str::to_string), RunControl::new())
    }

    fn start(runs: &mut Runs, session: Option<&str>) -> (RunKey, Sender<RunEvent>) {
        let (tx, rx) = mpsc::channel();
        (runs.start(run_in(session), rx), tx)
    }

    #[test]
    fn a_run_with_no_model_told_yet_goes_by_its_assistant_s_everyday_name() {
        let run = ActiveRun::new(Provider::Google, "tide".into(), None, RunControl::new());
        assert!(run.banner_text().starts_with("Running Antigravity (tide)"), "{}", run.banner_text());
    }

    #[test]
    fn the_strip_says_what_the_run_does_now() {
        let mut run = run_in(None);
        assert_eq!(run.strip_text(), "Thinking");
        run.apply(&RunEvent::Tool("Bash".into()));
        run.apply(&RunEvent::Status(SessionStatus::ToolUse("Bash".into())));
        assert_eq!(run.strip_text(), "Running a command");
        run.apply(&RunEvent::Delta("Three".into()));
        run.apply(&RunEvent::Delta(" files".into()));
        run.apply(&RunEvent::Tool("Write".into()));
        assert_eq!(run.strip_text(), "Writing a file");
        run.apply(&RunEvent::Delta("Done".into()));
        assert_eq!(run.parts, ["Three files", "Done"]);
        assert_eq!(run.strip_text(), "Writing", "the tool is done once words come");
        run.apply(&RunEvent::Retrying(Some("Claude is overloaded, trying again (2 of 10)".into())));
        assert_eq!(run.strip_text(), "Claude is overloaded, trying again (2 of 10)");
        assert!(run.banner_text().ends_with("trying again (2 of 10)"));
        run.apply(&RunEvent::Retrying(None));
        assert_eq!(run.strip_text(), "Writing");
    }

    #[test]
    fn a_second_answer_is_a_part_of_its_own_and_a_wait_is_not_called_writing() {
        let mut run = run_in(None);
        let say = |run: &mut ActiveRun, words: &str| {
            run.apply(&RunEvent::NewWords);
            words.split_inclusive(' ').for_each(|w| run.apply(&RunEvent::Delta(w.into())));
        };
        say(&mut run, "It has started");
        run.apply(&RunEvent::WaitsFor(1));
        assert_eq!(run.strip_text(), "Waiting for its work in the background");
        assert!(run.banner_text().ends_with("waits for its work in the background"), "{}", run.banner_text());
        run.apply(&RunEvent::WaitsFor(0));
        say(&mut run, "42");
        assert_eq!(run.parts, ["It has started", "42"]);
        assert_eq!(run.stream_text, "It has started\n\n42");
        assert_eq!(run.strip_text(), "Writing");
    }

    pub(crate) fn ledger_run(session_id: &str) -> LedgerRun {
        LedgerRun {
            run_id: "run-1".into(),
            timestamp: Utc::now(),
            provider: Provider::Anthropic,
            session_id: session_id.into(),
            repo: "hearth".into(),
            tag: None,
            model: "claude".into(),
            prompt: "hi".into(),
            response_preview: String::new(),
            status: "SUCCESS".into(),
            duration_secs: 1.0,
            tokens: TokenUsage::default(),
            images: Vec::new(),
            handoff_from: None,
            boxed: None,
        }
    }

    #[test]
    fn a_send_in_another_session_starts_while_one_runs() {
        let mut runs = Runs::default();
        let _a = start(&mut runs, Some("A"));
        assert_eq!(runs.admit(Some("B")), Admission::Start);
        let _b = start(&mut runs, Some("B"));
        assert!(runs.is_running("A") && runs.is_running("B"));
        assert_eq!(runs.admit(Some("A")), Admission::Queue, "A is still busy");
    }

    #[test]
    fn a_second_send_in_a_running_session_queues() {
        let mut runs = Runs::default();
        let _a = start(&mut runs, Some("A"));
        assert_eq!(runs.admit(Some("A")), Admission::Queue);
    }

    #[test]
    fn new_sessions_never_wait_and_get_their_own_keys() {
        let mut runs = Runs::default();
        let (k1, _t1) = start(&mut runs, None);
        assert_eq!(runs.admit(None), Admission::Start);
        let (k2, _t2) = start(&mut runs, Some(""));
        assert_ne!(k1, k2);
        assert!(matches!(k1, RunKey::Fresh(_)) && matches!(k2, RunKey::Fresh(_)));
        assert_eq!(run_in(Some("")).kind, RunKind::NewSession);
        assert_eq!(run_in(Some("A")).kind, RunKind::Reply);
    }

    #[test]
    fn a_finished_run_leaves_and_frees_its_session() {
        let mut runs = Runs::default();
        let (_k, tx) = start(&mut runs, Some("A"));
        tx.send(RunEvent::Delta("hello".into())).unwrap();
        tx.send(RunEvent::Finished { run: ledger_run("A"), outcome: RunOutcome::Completed }).unwrap();
        let drained = runs.drain();
        assert!(drained.progressed);
        assert_eq!(drained.ended.len(), 1);
        assert_eq!(drained.ended[0].run.stream_text, "hello");
        assert_eq!(drained.ended[0].session_id(), Some("A"));
        assert_eq!(runs.admit(Some("A")), Admission::Start);
    }

    #[test]
    fn a_stopped_run_ends_with_the_stop_outcome() {
        let mut runs = Runs::default();
        let (_k, tx) = start(&mut runs, Some("A"));
        assert_eq!(runs.for_session("A").unwrap().request_stop(), StopRequest::Sent);
        assert_eq!(runs.for_session("A").unwrap().request_stop(), StopRequest::AlreadyStopping);
        assert!(runs.for_session("A").unwrap().is_stopping());
        tx.send(RunEvent::Finished { run: ledger_run("A"), outcome: RunOutcome::StoppedByUser }).unwrap();
        let drained = runs.drain();
        assert!(matches!(
            drained.ended[0].ending,
            Ending::Finished { outcome: RunOutcome::StoppedByUser, .. }
        ));
        assert!(runs.is_empty());
    }

    #[test]
    fn a_run_whose_thread_vanished_ends_as_failed() {
        let mut runs = Runs::default();
        let (_k, tx) = start(&mut runs, Some("A"));
        drop(tx);
        let drained = runs.drain();
        assert!(matches!(drained.ended[0].ending, Ending::Failed(_)));
        assert!(!runs.is_running("A"));
    }

    #[test]
    fn a_new_session_run_moves_under_its_session_once_known() {
        let mut runs = Runs::default();
        let (_k, tx) = start(&mut runs, None);
        assert!(runs.shown_for(None).is_some(), "a new session's run shows on the page that began it");
        assert!(runs.shown_for(Some("other")).is_none(), "and in no other session");
        tx.send(RunEvent::SessionKnown("N".into())).unwrap();
        let drained = runs.drain();
        assert!(drained.rekeyed);
        assert!(runs.is_running("N"));
        assert_eq!(runs.admit(Some("N")), Admission::Queue);
        assert!(runs.shown_for(Some("other")).is_none());
        assert_eq!(runs.shown_for(Some("N")).unwrap().session_id.as_deref(), Some("N"));
    }

    #[test]
    fn a_new_session_reports_the_id_it_learned_under_its_fresh_key() {
        let mut runs = Runs::default();
        let (fresh, tx) = start(&mut runs, None);
        tx.send(RunEvent::SessionKnown("N".into())).unwrap();
        let drained = runs.drain();
        assert_eq!(drained.learned, vec![(fresh.clone(), "N".to_string())]);
        assert!(runs.drain().learned.is_empty(), "reported once");

        let (fresh2, tx2) = start(&mut runs, None);
        tx2.send(RunEvent::SessionKnown("M".into())).unwrap();
        tx2.send(RunEvent::Finished { run: ledger_run("M"), outcome: RunOutcome::Completed }).unwrap();
        let drained = runs.drain();
        assert_eq!(drained.learned, vec![(fresh2.clone(), "M".to_string())], "learned even as it ended");
        assert_eq!(drained.ended[0].key, fresh2);
    }

    #[test]
    fn a_known_sessions_run_learns_nothing_new() {
        let mut runs = Runs::default();
        let (_k, tx) = start(&mut runs, Some("A"));
        tx.send(RunEvent::SessionKnown("A".into())).unwrap();
        assert!(runs.drain().learned.is_empty());
    }

    #[test]
    fn the_shown_run_is_the_selected_sessions_own() {
        let mut runs = Runs::default();
        let _a = start(&mut runs, Some("A"));
        let _b = start(&mut runs, Some("B"));
        assert_eq!(runs.shown_for(Some("B")).unwrap().session_id.as_deref(), Some("B"));
        assert!(runs.shown_for(Some("C")).is_none());
        assert!(runs.banner_text(Some("A")).unwrap().ends_with("1 more running"));
    }

    #[test]
    fn a_waiting_message_goes_only_when_its_own_session_s_answer_ends() {
        let mut runs = Runs::default();
        let _b = start(&mut runs, Some("B"));
        let queue = [(1, Some("B")), (2, Some("A")), (3, Some("C"))];
        assert_eq!(runs.next_queued(queue, Some("A")), Some(2));
        assert_eq!(runs.next_queued(queue, Some("Z")), None, "the others wait for their own");
        assert_eq!(runs.next_queued(queue, Some("B")), None, "it works again already");
        assert_eq!(runs.next_queued([(4, None)], None), None);
    }

    #[test]
    fn the_live_preview_keeps_a_recent_window() {
        let mut run = run_in(Some("A"));
        run.push_text(&"x".repeat(STREAM_KEEP_MAX));
        run.push_text("tail");
        assert!(run.stream_text.len() <= STREAM_KEEP_AFTER_TRIM);
        assert!(run.stream_text.ends_with("tail"));
    }
}
