mod ask;
pub(crate) mod live_cli;
pub(crate) mod shown_in;
mod boxed;
mod stream;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_boxed;

use crate::ledger::Ledger;
use crate::mailbox::{OncePerPass, SessionProbe, SystemSessionProbe};
use crate::model::{
    extract_png_paths, truncate_clean, LedgerRun, Provider, SessionRecord,
    SessionStatus,
};
use crate::os::{process_started_filetime, start_tracked};
use crate::paths::HearthPaths;
use crate::run_control::{RunControl, RunOutcome};
use crate::run_mode::RunMode;
use crate::session_guard::{self, SessionLock};
use crate::stderr_tail::{drain_tail, STDERR_TAIL_BYTES};
use chrono::Utc;
use live_cli::{FromCli, Kept, Key, LiveCli, LiveProcess, Watch, Wire};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;
use stream::StreamAccumulator;

pub(crate) use ask::{mode_line, said};
pub use ask::{sample as sample_ask, Ask, AskKind, AskQuestion, AskReply};
pub use boxed::{execute_boxed_agy_run, BoxedRunResult};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunRequest {
    pub provider: Provider,
    pub session_id: Option<String>,
    pub repo: String,
    pub cwd: Option<PathBuf>,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// Default or plan mode. Plan mode drops `skip_permissions`, so it never turns into an unprompted run.
    pub mode: RunMode,
    pub tag: Option<String>,
    pub prompt: String,
    pub skip_permissions: bool,
    pub handoff_from: Option<String>,
}

/// Rejects malformed or flag-like session IDs before they reach CLI arguments or terminal launchers (S8).
pub fn validate_session_id(id: &str) -> Result<(), String> {
    let trimmed = id.trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return Err("invalid session id length".into());
    }
    if trimmed.starts_with('-') {
        return Err("session id must not start with '-'".into());
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        return Err("session id contains disallowed characters".into());
    }
    Ok(())
}

/// Prompts larger than this are piped over stdin instead of `-p <prompt>` to stay well clear
/// of Windows's 32,767-character CreateProcess command-line limit (S8).
const STDIN_PROMPT_THRESHOLD: usize = 12_000;

/// Marks a turn that a phone began. It is asked about everything the CLI asks about, whatever mode the settings of the
/// CLI name, and its words open no folder.
pub(crate) const PHONE_TAG: &str = "hearth-phone";

/// Marks a task that one agent gave to another (`crate::hand_over`).
pub(crate) const HAND_OVER_TAG: &str = "hand-over";

pub(crate) fn from_phone(req: &RunRequest) -> bool {
    req.tag.as_deref() == Some(PHONE_TAG)
}

/// What follows the `/` of a command; `None`: it is none. Blanks and what cannot be seen before the `/` do not count: the
/// program may leave them out too, and then runs the command.
pub(crate) fn command_in(text: &str) -> Option<&str> {
    text.trim_start_matches(|c: char| c.is_whitespace() || crate::gateway::is_unsafe_char(c)).strip_prefix('/')
}

/// Whether a program would take this message for a command.
pub(crate) fn is_slash_command(text: &str) -> bool {
    command_in(text).is_some()
}

/// Whether this turn goes to Antigravity over `agy acp`, where it asks its person before it uses a tool: a task of
/// another agent, and any turn that somebody can answer. In another mode, or with nobody there, agy's own settings decide.
fn speaks_acp(req: &RunRequest, can_answer: bool) -> bool {
    let asks = can_answer && req.mode == RunMode::Default && !req.skip_permissions;
    req.provider == Provider::Google && (req.tag.as_deref() == Some(HAND_OVER_TAG) || asks)
}

/// Whatever is wrong elsewhere, a phone's words never reach an Antigravity that does not ask.
fn refused_from_phone(req: &RunRequest, can_answer: bool) -> Result<(), String> {
    if req.provider == Provider::Google && from_phone(req) && !speaks_acp(req, can_answer) {
        return Err("From a phone, Antigravity works only when it asks first, and here it could not. Hearth did not begin.".into());
    }
    Ok(())
}

/// A long prompt, and one that the CLI would read as an option of its own. agy takes none on its input.
fn via_stdin(req: &RunRequest) -> bool {
    req.provider != Provider::Google && (req.prompt.len() > STDIN_PROMPT_THRESHOLD || req.prompt.starts_with('-'))
}

/// What fits on a command line beside the other arguments, in the units Windows counts.
const MOST_ON_A_LINE: usize = 30_000;

/// Why this prompt cannot be handed to the CLI at all.
fn too_long(req: &RunRequest) -> Option<String> {
    let size = req.prompt.encode_utf16().count() + req.prompt.matches('"').count();
    (req.provider == Provider::Google && size > MOST_ON_A_LINE)
        .then(|| format!("This message is too long for Antigravity: it takes about {MOST_ON_A_LINE} characters. Put the text in a file of the project and name the file."))
}

/// The arguments a run passes to its provider's CLI, after the binary: the prompt in `stream-json` print mode, the
/// session to resume, model, effort, mode, and whether to skip permission prompts.
pub(crate) fn cli_args(req: &RunRequest) -> Vec<String> {
    let mut args: Vec<String> = if req.provider == Provider::Google {
        // In one piece with its flag, whatever it starts with.
        vec![format!("--prompt={}", req.prompt), "--output-format".into(), "stream-json".into()]
    } else if via_stdin(req) {
        vec!["-p".into(), "--output-format".into(), "stream-json".into()]
    } else {
        vec!["-p".into(), req.prompt.clone(), "--output-format".into(), "stream-json".into()]
    };
    let resume_flag = match req.provider {
        Provider::Google => "-r",
        Provider::Anthropic => {
            // Claude Code prints stream-json in print mode only with --verbose, and
            // --include-partial-messages enables real-time token-by-token streaming deltas.
            args.push("--verbose".into());
            args.push("--include-partial-messages".into());
            "--resume"
        }
        Provider::OpenCode => "-s",
        Provider::OpenRouter | Provider::Mistral | Provider::Groq | Provider::GoogleApi | Provider::Vercel | Provider::Added(_) => "-r",
    };
    let mut flag = |name: &str, value: &Option<String>| {
        if let Some(v) = value.as_deref().filter(|v| !v.is_empty()) {
            args.push(name.into());
            args.push(v.into());
        }
    };
    flag(resume_flag, &req.session_id);
    flag("--model", &req.model);
    flag("--effort", &req.effort);
    args.extend(pasted_args(req));
    args.extend(req.mode.cli_args(req.provider).iter().map(|a| a.to_string()));
    if req.skip_permissions && req.mode.allows_skip_permissions() {
        args.push("--dangerously-skip-permissions".into());
    }
    args
}

/// Lets Claude open a picture pasted into this message: it lies outside the project, so Claude would ask first.
fn pasted_args(req: &RunRequest) -> Vec<String> {
    let dir = crate::pasted_dir().display().to_string();
    if req.provider == Provider::Anthropic && !from_phone(req) && req.prompt.contains(&dir) {
        vec!["--add-dir".into(), dir]
    } else {
        Vec::new()
    }
}

/// [`cli_args`] for a Claude turn that asks its person: the prompt goes in on its input, and so do the answers.
pub(crate) fn asking_cli_args(req: &RunRequest) -> Vec<String> {
    let mut args = cli_args(&RunRequest { prompt: String::new(), ..req.clone() });
    // The empty prompt after `-p`.
    args.remove(1);
    args.extend(pasted_args(req));
    if from_phone(req) && req.mode == RunMode::Default {
        args.extend(["--permission-mode", "default"].map(String::from));
    }
    args.extend(["--input-format", "stream-json", "--replay-user-messages", "--permission-prompt-tool", "stdio"].map(String::from));
    args
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum RunEvent {
    Started {
        provider: Provider,
        repo: String,
    },
    Status(SessionStatus),
    /// The CLI named the session this run belongs to (sent once, when a new session's id first appears).
    SessionKnown(String),
    /// The CLI reported the active model name for this turn.
    Model(String),
    Delta(String),
    /// The words that follow are a text of their own, not the rest of the one before.
    NewWords,
    Tool(String),
    /// The provider did not answer and the CLI tries again: why, in words. `None` once it answers.
    Retrying(Option<String>),
    /// The answer is over, but this many commands or helpers of its go on in the background; 0 once it works again.
    WaitsFor(usize),
    /// The turn waits for an answer ([`RunControl::answer`]).
    Asked(Box<Ask>),
    /// It no longer waits for the request with this id.
    AskWithdrawn(String),
    /// It took up the message sent into the turn with this id ([`RunControl::say`]).
    Heard(String),
    /// The run ended: completed, failed with an exit code, or stopped by the user.
    Finished {
        run: LedgerRun,
        outcome: RunOutcome,
    },
    /// The run could not be launched or followed, so there is no ledger entry.
    Failed(String),
}

/// A finished run and how it ended.
#[derive(Debug, Clone)]
pub struct RunResult {
    pub run: LedgerRun,
    pub outcome: RunOutcome,
    /// The whole reply (`run.response_preview` is its first 400 characters on one line).
    pub reply: String,
}

/// Format a user prompt with optional attached files (images, code, logs, PDFs, etc.)
/// so both Antigravity (`agy`) and Claude (`claude`) can inspect every attached path.
pub fn format_prompt_with_attachments(prompt: &str, attachments: &[PathBuf]) -> String {
    let trimmed = prompt.trim();
    if attachments.is_empty() {
        return trimmed.to_string();
    }
    let mut out = String::new();
    out.push_str(
        "[Attached files — inspect these paths directly with your file/image reading tools]\n",
    );
    for path in attachments {
        out.push_str(&format!("- {}\n", path.display()));
    }
    if !trimmed.is_empty() {
        out.push('\n');
        out.push_str(trimmed);
    }
    out
}

/// Build a compact, structured cross-provider handoff prompt carrying the full
/// session ID, resume command, lifecycle state, user session notes, latest output,
/// and any generated image paths from one provider to the other.
pub fn build_handoff_prompt(source: &SessionRecord, user_instruction: &str) -> String {
    let mut out = String::new();
    let lifecycle = source.lifecycle(Utc::now()).label();
    let resume_hint = match source.provider {
        Provider::Google => format!("agy -r {}", source.id),
        Provider::Anthropic => format!("claude --resume {}", source.id),
        Provider::OpenCode => format!("opencode run -s {}", source.id),
        Provider::OpenRouter | Provider::Mistral | Provider::Groq | Provider::GoogleApi | Provider::Vercel | Provider::Added(_) => {
            format!("hearth focus {}", source.short_id())
        }
    };
    out.push_str(&format!(
        "[Hearth Handoff from {} ({}) | repo: {} | session: {} | state: {}]\n",
        source.provider.label(),
        source.model,
        source.repo,
        source.short_id(),
        lifecycle,
    ));
    out.push_str(&format!("Session ID: {} (resume: `{}`)\n", source.id, resume_hint));
    if let Some(br) = &source.branch {
        out.push_str(&format!("Branch: {br}\n"));
    }
    if !source.notes.trim().is_empty() {
        out.push_str("\nSession notes:\n");
        out.push_str(source.notes.trim());
        out.push('\n');
    }
    let latest_output = if source.last_message.starts_with("Calling ") {
        source
            .recent_messages
            .iter()
            .rev()
            .find(|m| {
                m.role == "assistant"
                    && !m.text.trim().is_empty()
                    && !m.text.starts_with("Calling ")
            })
            .map(|m| m.text.as_str())
            .unwrap_or(source.last_message.as_str())
    } else {
        source.last_message.as_str()
    };
    if !latest_output.is_empty() {
        out.push_str("\nLatest output from source session:\n");
        out.push_str(latest_output);
        out.push('\n');
    }
    if !source.images.is_empty() {
        out.push_str("\nReferenced / generated image files:\n");
        for img in source.images.iter().take(6) {
            out.push_str(&format!("- {}\n", img.display()));
        }
    }
    out.push_str("\nTask for you:\n");
    out.push_str(user_instruction.trim());
    out
}

/// Execute a prompt against `agy` (Google) or `claude` (Anthropic) using their
/// official non-interactive `stream-json` interfaces, emitting live `RunEvent`s
/// and recording exact timing + token usage into `Ledger`.
pub fn execute_run(
    req: RunRequest,
    ledger: &Ledger,
    events: Option<Sender<RunEvent>>,
) -> Result<LedgerRun, String> {
    execute_run_guarded(req, ledger, events, &RunControl::new(), WhenOpen::Queue).map(|result| result.run)
}

/// What a run does when its session is open in another process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WhenOpen {
    /// Queue the prompt in the session's inbox (Claude, agy), else refuse: a send from a shell, by whoever typed there.
    Queue,
    /// The same for what the person sends from Hearth's window: the message says it is theirs.
    QueueAsPerson,
    /// Refuse only: a task from another agent, whose words must not pass for the person's.
    Refuse,
    /// Refuse only, after the mail check (`session_guard::Check::Mail`, the one serve's waker made): a woken turn,
    /// whose mail goes back in the inbox. `transcript` is the session's transcript, when known.
    Mail { transcript: Option<PathBuf> },
}

/// A run of Hearth's window, that `control` can stop from another thread; a stopped run ends with
/// [`RunOutcome::StoppedByUser`]. A session open in another process is not resumed (see [`WhenOpen::Queue`]).
pub fn execute_run_with_control(
    req: RunRequest,
    ledger: &Ledger,
    events: Option<Sender<RunEvent>>,
    control: &RunControl,
) -> Result<RunResult, String> {
    let when_open = sent_by(&req);
    execute_run_guarded(req, ledger, events, control, when_open)
}

fn sent_by(req: &RunRequest) -> WhenOpen {
    if req.tag.as_deref() == Some(HAND_OVER_TAG) { WhenOpen::Refuse } else { WhenOpen::QueueAsPerson }
}

/// [`execute_run_with_control`], saying what to do when the session is open in another process: resuming it
/// would start a second copy writing the same transcript and worktree (`session_guard`).
pub fn execute_run_guarded(
    req: RunRequest,
    ledger: &Ledger,
    events: Option<Sender<RunEvent>>,
    control: &RunControl,
    when_open: WhenOpen,
) -> Result<RunResult, String> {
    guarded(req, ledger.paths(), events, when_open, |req, events| run_to_end(req, ledger, events, control))
}

/// The guard around a run, whatever runs it: the session is claimed first (or the run refused), and the claim
/// travels with the run's events (see [`relay`]).
pub(crate) fn guarded(
    req: RunRequest,
    paths: &HearthPaths,
    events: Option<Sender<RunEvent>>,
    when_open: WhenOpen,
    run: impl FnOnce(RunRequest, Option<Sender<RunEvent>>) -> Result<RunResult, String>,
) -> Result<RunResult, String> {
    let claim = match claim_session(&req, paths, &when_open, &SystemSessionProbe) {
        Ok(claim) => claim,
        Err(msg) => {
            send(&events, RunEvent::Failed(msg.clone()));
            return Err(msg);
        }
    };
    claimed(req, claim, paths, events, drop, run)
}

/// [`guarded`] once the session is claimed. `at_end` gets the claim just before the run's last event is passed on.
fn claimed(
    req: RunRequest,
    claim: Option<SessionLock>,
    paths: &HearthPaths,
    events: Option<Sender<RunEvent>>,
    at_end: impl FnOnce(Option<SessionLock>) + Send + 'static,
    run: impl FnOnce(RunRequest, Option<Sender<RunEvent>>) -> Result<RunResult, String>,
) -> Result<RunResult, String> {
    let (tx, rx) = channel();
    let state_dir = paths.hearth_state_dir.clone();
    let relaying = std::thread::spawn(move || relay(rx, events, claim, &state_dir, at_end));
    let result = run(req, Some(tx.clone()));
    // Every way a run can end sends one last event, so a front end never shows it running for ever.
    if let Err(msg) = &result {
        let friendly = classify_run_error(msg, None).unwrap_or_else(|| msg.clone());
        let _ = tx.send(RunEvent::Failed(friendly));
    }
    drop(tx);
    // The claim is gone once the relay ends, before this returns.
    let _ = relaying.join();
    result
}

/// Passes a run's events on, holding its session's claim: taken when a new session's id first appears, and let go
/// (to `at_end`) just before the run's last event is passed on, so a follow-up sent on that event finds the session free,
/// or a program that waits for it.
fn relay(
    rx: Receiver<RunEvent>,
    out: Option<Sender<RunEvent>>,
    mut claim: Option<SessionLock>,
    state_dir: &Path,
    at_end: impl FnOnce(Option<SessionLock>),
) {
    let mut at_end = Some(at_end);
    let pid = std::process::id();
    let me = (pid, process_started_filetime(pid));
    for event in rx {
        match &event {
            RunEvent::SessionKnown(sid) if claim.is_none() && validate_session_id(sid).is_ok() => {
                // Only our own child knows a brand-new session, so Hearth's lock is all there is to take (the
                // registry or agy's log would name that child).
                claim = session_guard::try_lock(state_dir, sid, me).ok();
            }
            RunEvent::Finished { .. } | RunEvent::Failed(_) => {
                let claim = claim.take();
                if let Some(at_end) = at_end.take() {
                    at_end(claim);
                }
            }
            _ => {}
        }
        send(&out, event);
    }
}

/// Claims a resumed session for this run; a new session is claimed by [`relay`] once its id is known. A session
/// open elsewhere gets the prompt in its inbox when `when_open` allows and its agent reads mail, and the run is
/// refused either way. `probe` says what else runs on the PC.
fn claim_session(req: &RunRequest, paths: &HearthPaths, when_open: &WhenOpen, probe: &dyn SessionProbe) -> Result<Option<SessionLock>, String> {
    let Some(sid) = req.session_id.as_deref().filter(|s| !s.trim().is_empty()) else { return Ok(None) };
    validate_session_id(sid)?;
    let check = match when_open {
        WhenOpen::Queue | WhenOpen::QueueAsPerson | WhenOpen::Refuse => session_guard::Check::Resume,
        WhenOpen::Mail { transcript } => session_guard::Check::Mail { transcript: transcript.as_deref() },
    };
    // One claim, one look at the process list whatever the signs ask.
    let probe = OncePerPass::new(probe);
    match session_guard::claim_checked(paths, req.provider, sid, &check, &probe, Utc::now()) {
        Ok(lock) => Ok(Some(lock)),
        Err(busy) => {
            // Neither the Antigravity app nor T3 Code reads Hearth's inbox, so nothing is promised for them.
            let by_person = *when_open == WhenOpen::QueueAsPerson;
            let queued = !matches!(when_open, WhenOpen::Mail { .. } | WhenOpen::Refuse)
                && !matches!(busy.holder, session_guard::Holder::AntigravityApp | session_guard::Holder::T3Code)
                && session_guard::deliver_to_inbox(paths, req.provider, sid, &req.repo, &req.prompt, by_person);
            Err(busy.message(queued))
        }
    }
}

/// Classifies raw provider CLI errors (stderr / stdout error text) into a crisp,
/// user-friendly message when the failure matches a known quota or rate-limit signature.
pub fn classify_run_error(stderr: &str, stdout_err: Option<&str>) -> Option<String> {
    let combined = match stdout_err {
        Some(out) if !out.trim().is_empty() => format!("{stderr}\n{out}"),
        _ => stderr.to_string(),
    };
    let lower = combined.to_ascii_lowercase();
    const LIMIT_SIGNATURES: &[&str] = &[
        "rate limit",
        "rate_limit",
        "weekly limit",
        "7-day limit",
        "5-hour limit",
        "usage limit",
        "hit your limit",
        "resets at",
        "429",
        "overloaded",
        "credit balance",
        "insufficient_quota",
    ];
    if LIMIT_SIGNATURES.iter().any(|sig| lower.contains(sig)) {
        if lower.contains("credit balance") || lower.contains("insufficient_quota") {
            Some("Quota exhausted / insufficient credit balance — switch provider or top up billing".to_string())
        } else if lower.contains("overloaded") {
            Some("Provider is temporarily overloaded — retry shortly or switch provider".to_string())
        } else {
            Some("Rate / quota limit reached — switch provider or wait for reset".to_string())
        }
    } else {
        None
    }
}

fn run_to_end(
    req: RunRequest,
    ledger: &Ledger,
    events: Option<Sender<RunEvent>>,
    control: &RunControl,
) -> Result<RunResult, String> {
    refused_from_phone(&req, control.can_answer())?;
    match req.provider {
        Provider::OpenCode => {
            return crate::opencode::execute_opencode_run(
                ledger.paths(),
                &req,
                events,
                Some(control.clone()),
            );
        }
        Provider::OpenRouter | Provider::Mistral | Provider::Groq | Provider::GoogleApi | Provider::Vercel | Provider::Added(_) => {
            return crate::openai_compat::execute_openai_compat_run(
                ledger.paths(),
                &req,
                events,
                Some(control.clone()),
            );
        }
        // A task that only reads runs boxed and never comes here.
        Provider::Google if speaks_acp(&req, control.can_answer()) => {
            return crate::acp::run(&crate::config::assistant_binary(req.provider), req, ledger, &events, control);
        }
        Provider::Google | Provider::Anthropic => {}
    }
    let tell = req.provider == Provider::Anthropic && control.can_answer() && shown_in::must_tell(ledger.paths(), req.session_id.as_deref());
    let mut cli = run_cli(req, &CliExtras { tell, ..CliExtras::default() }, &events, control)?;
    fail_if_unanswered(&mut cli);
    let _ = ledger.append_run(&cli.run);
    send(&events, RunEvent::Finished { run: cli.run.clone(), outcome: cli.outcome });
    Ok(RunResult { run: cli.run, outcome: cli.outcome, reply: cli.reply })
}

/// How a holder runs a turn of Claude Code or Antigravity whose program may stay for the next one.
pub(crate) struct Keeping<'a> {
    pub(crate) bin: &'a str,
    /// The program that waited, for this turn to use.
    pub(crate) kept: Option<Kept>,
    /// Whether to tell Claude about Hearth, where that is known already ([`shown_in::must_tell`]).
    pub(crate) tell: Option<bool>,
    /// Asked once the answer is over and the program could stay: has the PC room for it?
    pub(crate) room: &'a dyn Fn() -> bool,
    /// Takes the program in, before the turn's end is told: whoever sends the next message on that finds it.
    pub(crate) park: Box<dyn FnOnce(Kept) + Send>,
}

/// [`execute_run_with_control`] for a turn of Claude Code or Antigravity in a holder. `probe` says whether another program
/// has its conversation open.
pub(crate) fn execute_held_run_with(
    req: RunRequest,
    ledger: &Ledger,
    events: Sender<RunEvent>,
    control: &RunControl,
    keeping: Keeping<'_>,
    probe: &dyn SessionProbe,
) -> Result<RunResult, String> {
    let Keeping { bin, kept, tell, room, park } = keeping;
    let events = Some(events);
    let (live, claim) = match kept {
        Some(Kept { cli, lock }) => (Some(cli), Some(lock)),
        None => match claim_session(&req, ledger.paths(), &sent_by(&req), probe) {
            Ok(claim) => (None, claim),
            Err(msg) => {
                send(&events, RunEvent::Failed(msg.clone()));
                return Err(msg);
            }
        },
    };
    let stays: Arc<Mutex<Option<LiveProcess>>> = Arc::default();
    let left = Arc::clone(&stays);
    let at_end = move |lock: Option<SessionLock>| {
        let cli = left.lock().unwrap_or_else(PoisonError::into_inner).take();
        match (cli, lock) {
            (Some(cli), Some(lock)) if lock.is_of(cli.session()) => park(Kept { cli, lock }),
            // Without its conversation's lock it must not wait: anyone could open a second one beside it. It ends first.
            (cli, lock) => {
                drop(cli);
                drop(lock);
            }
        }
    };
    claimed(req, claim, ledger.paths(), events, at_end, |req, events| {
        let can_answer = control.can_answer();
        refused_from_phone(&req, can_answer)?;
        let room = live_cli::suits(&req, can_answer).then_some(room);
        let (run, outcome, reply, live) = if speaks_acp(&req, can_answer) {
            let live = live.and_then(|live| if let LiveProcess::Agy(acp) = live { Some(acp) } else { None });
            let (run, outcome, reply, live) = crate::acp::turn(bin, req, &ledger.paths().hearth_state_dir, &events, control, live, room)?;
            (run, outcome, reply, live.map(LiveProcess::Agy))
        } else {
            let live = live.and_then(|live| if let LiveProcess::Claude(cli) = live { Some(cli) } else { None });
            let must_tell = || can_answer && shown_in::must_tell(ledger.paths(), req.session_id.as_deref());
            let tell = req.provider == Provider::Anthropic && tell.unwrap_or_else(must_tell);
            let (mut cli, live) = run_cli_with(req, &CliExtras { tell, ..CliExtras::default() }, &events, control, bin, live, room)?;
            fail_if_unanswered(&mut cli);
            (cli.run, cli.outcome, cli.reply, live.map(LiveProcess::Claude))
        };
        let _ = ledger.append_run(&run);
        *stays.lock().unwrap_or_else(PoisonError::into_inner) = live;
        send(&events, RunEvent::Finished { run: run.clone(), outcome });
        Ok(RunResult { run, outcome, reply })
    })
}

/// [`execute_held_run_with`] that asks this PC.
#[cfg(test)]
pub(crate) fn execute_held_run(
    req: RunRequest,
    ledger: &Ledger,
    events: Sender<RunEvent>,
    control: &RunControl,
    keeping: Keeping<'_>,
) -> Result<RunResult, String> {
    execute_held_run_with(req, ledger, events, control, keeping, &SystemSessionProbe)
}

/// agy ends a turn whose tool its own settings refused as if all were well, only without an answer. That is no success.
fn fail_if_unanswered(cli: &mut CliRun) {
    if cli.run.provider != Provider::Google || cli.outcome != RunOutcome::Completed || cli.agy_finished {
        return;
    }
    cli.outcome = RunOutcome::Failed { exit_code: None };
    // An error that agy named itself is said already.
    if cli.run.status != "ERROR" {
        cli.run.status = "ERROR".into();
        // After the tool's name agy only advises to switch its permissions off.
        let last = cli.stderr.lines().map(str::trim).rfind(|l| !l.is_empty());
        let said = last.map(|l| l.find("\" permission").map_or(l, |end| &l[..end + "\" permission".len()]));
        let why = said.map_or("Its own settings may not allow what it wanted to do.".to_string(), |s| format!("It says: {s}"));
        cli.run.response_preview = truncate_clean(&format!("Antigravity ended without an answer. {why}"), 400);
    }
}

/// What a run adds to its CLI's usual arguments, and the permission mode its stream must report.
#[derive(Debug, Default)]
pub(crate) struct CliExtras {
    pub(crate) args: Vec<String>,
    /// When set, a stream that reports another permission mode is stopped at once.
    pub(crate) require_permission_mode: Option<&'static str>,
    /// Claude is told with this message that it is read in Hearth ([`shown_in`]).
    pub(crate) tell: bool,
}

/// An agy or Claude CLI run that has ended, before its ledger entry is written.
#[derive(Debug, Clone)]
pub(crate) struct CliRun {
    pub(crate) run: LedgerRun,
    pub(crate) outcome: RunOutcome,
    /// The whole reply (`run.response_preview` is its first 400 characters on one line).
    pub(crate) reply: String,
    pub(crate) stderr: String,
    /// The permission mode the stream reported (agy's init record).
    pub(crate) permission_mode: Option<String>,
    /// The run was stopped because it left its box: another permission mode, or a refused tool that ran.
    pub(crate) stopped_for_mode: bool,
    /// The tools the box refuses that agy's stream says ran; the first one stops a boxed run.
    pub(crate) refused_tools: Vec<String>,
    /// agy ended with a whole answer (`StreamAccumulator::agy_finished`).
    pub(crate) agy_finished: bool,
}

/// Runs the provider's CLI to its end and builds the run's ledger entry, which the caller writes.
fn run_cli(
    req: RunRequest,
    extras: &CliExtras,
    events: &Option<Sender<RunEvent>>,
    control: &RunControl,
) -> Result<CliRun, String> {
    let bin = crate::config::assistant_binary(req.provider);
    run_cli_with(req, extras, events, control, &bin, None, None).map(|(cli, _)| cli)
}

/// What a person reads when a program that waited came back as another than it was.
const CAME_BACK_OTHERWISE: &str = "Claude Code went on with other permissions or another model than before, so Hearth ended it. Send the message again.";

/// [`run_cli`] with the program `bin`, or with `live`, which had a turn before. With `room` the program may stay after
/// this turn: it then comes back beside the run.
fn run_cli_with(
    req: RunRequest,
    extras: &CliExtras,
    events: &Option<Sender<RunEvent>>,
    control: &RunControl,
    bin: &str,
    live: Option<LiveCli>,
    room: Option<&dyn Fn() -> bool>,
) -> Result<(CliRun, Option<LiveCli>), String> {
    let started = Instant::now();
    if let Some(sid) = req.session_id.as_deref().filter(|s| !s.is_empty()) {
        validate_session_id(sid)?;
    }
    send(
        events,
        RunEvent::Started {
            provider: req.provider,
            repo: req.repo.clone(),
        },
    );
    send(events, RunEvent::Status(SessionStatus::Answering));

    if let Some(why) = too_long(&req) {
        return Err(why);
    }
    let asks = control.can_answer() && req.provider == Provider::Anthropic;
    let mut wire = match live {
        Some(live) => {
            let (tree, stdin, wire) = live.wakes();
            control.take_over(tree, stdin, ask::next_turn(&req.prompt));
            wire
        }
        None => start_cli(&req, extras, control, bin, asks, room.is_some())?,
    };
    let mut watch = Watch::new(&wire);
    if asks && !from_phone(&req) && !req.skip_permissions && extras.require_permission_mode.is_none() {
        control.begins_in(req.mode);
    }

    let mut acc = StreamAccumulator::new(
        req.session_id.clone().unwrap_or_default(),
        req.model.clone().unwrap_or_default(),
    );
    let mut stopped_for_mode = false;
    let mut came_back_otherwise = false;
    let mut waits_for = 0;
    let mut tell = extras.tell;
    let mut rested = None;
    while rested.is_none() {
        let line = match wire.from.recv() {
            Ok(FromCli::Line(line)) => line,
            Ok(FromCli::Ring) => continue,
            Ok(FromCli::Ended) | Err(_) => break,
        };
        if came_back_otherwise {
            continue;
        }
        if !watch.see(&line) {
            // Before it uses a tool, and before a word of it shows.
            came_back_otherwise = true;
            control.end_tree();
            continue;
        }
        acc.ingest_line(&line, events);
        match asks.then(|| ask::event(&line)).flatten() {
            Some(ask::AskEvent::Asked(ask)) if ask.only_notes || (ask.kind == AskKind::Plan && control.is_auto()) => {
                // A plan ends in the mode from before it: said once more, so that what it plans is not asked about.
                if ask.kind == AskKind::Plan {
                    control.set_mode(RunMode::Auto);
                }
                control.write_input(&format!("{}\n", ask.response(&AskReply::Allow)));
            }
            Some(ask::AskEvent::Asked(ask)) => {
                control.asked(&ask.id);
                send(events, RunEvent::Asked(Box::new(ask)));
            }
            Some(ask::AskEvent::Withdrawn(id)) => {
                control.ask_withdrawn(&id);
                send(events, RunEvent::AskWithdrawn(id));
            }
            Some(ask::AskEvent::Reply(reply)) => {
                control.write_input(&format!("{reply}\n"));
            }
            Some(ask::AskEvent::NoteAsked(id)) => {
                control.write_input(&format!("{}\n", shown_in::answer(&id, std::mem::take(&mut tell))));
            }
            Some(ask::AskEvent::Heard(id)) => {
                if control.heard(&id) {
                    send(events, RunEvent::Heard(id));
                }
            }
            Some(ask::AskEvent::TurnOver) => {
                let stays = room.is_some_and(|room| watch.may_stay(&line, &acc.session_id) && room());
                rested = if stays { control.rest() } else { None };
                if rested.is_none() {
                    control.turn_over();
                }
            }
            Some(ask::AskEvent::ModeIs(word)) => {
                control.mode_is(&word);
                watch.told_mode(word);
            }
            Some(ask::AskEvent::TurnBegins) => control.turn_begins(),
            Some(ask::AskEvent::Background(going_on)) => control.in_background(going_on),
            None => {}
        }
        let waits_now = control.waits_for();
        if waits_now != waits_for {
            waits_for = waits_now;
            send(events, RunEvent::WaitsFor(waits_for));
        }
        if !stopped_for_mode && permission_mode_breaks(extras.require_permission_mode, acc.permission_mode.as_deref()) {
            // The run is not in the mode it must be: end it before it uses a tool.
            stopped_for_mode = true;
            control.stop();
        }
        if !stopped_for_mode && extras.require_permission_mode.is_some() && !acc.refused_tools.is_empty() {
            stopped_for_mode = true;
            control.stop();
        }
    }
    acc.surface_error();

    let (outcome, stderr, live) = match rested {
        Some(program) => (RunOutcome::Completed, String::new(), Some(LiveCli::rests(program, wire, watch))),
        None => {
            control.close_input();
            let exit = control.wait().map_err(|e| format!("wait failed: {e}"))?;
            let tail = wire.stderr.take().and_then(|handle| handle.join().ok());
            let stderr = tail.map(|tail| tail.text()).unwrap_or_default();
            (RunOutcome::from_exit(control.is_stop_requested(), exit.success(), exit.code()), stderr, None)
        }
    };
    let duration_secs = started.elapsed().as_secs_f64();
    let outcome = match outcome {
        RunOutcome::Completed if came_back_otherwise => RunOutcome::Failed { exit_code: None },
        outcome => outcome,
    };
    let status_label = outcome.ledger_status(&acc.status_label);
    if matches!(outcome, RunOutcome::Failed { .. }) {
        let stdout_err = if acc.final_response.is_empty() {
            if acc.streamed_text.is_empty() {
                None
            } else {
                Some(acc.streamed_text.as_str())
            }
        } else {
            Some(acc.final_response.as_str())
        };
        if let Some(friendly) = classify_run_error(&stderr, stdout_err) {
            acc.final_response = friendly;
        } else if acc.final_response.is_empty()
            && acc.streamed_text.is_empty()
            && !stderr.trim().is_empty()
        {
            acc.final_response = stderr.trim().to_string();
        }
    }

    if came_back_otherwise && outcome != RunOutcome::StoppedByUser {
        acc.final_response = CAME_BACK_OTHERWISE.to_string();
    }

    let full_text = reply_text(&acc.final_response, &acc.streamed_text);
    for p in extract_png_paths(&full_text) {
        if !acc.images.contains(&p) {
            acc.images.push(p);
        }
    }

    let model = if acc.model.is_empty() {
        req.provider.cli_name().to_string()
    } else {
        acc.model
    };

    let run = LedgerRun {
        run_id: format!("run-{}", Utc::now().timestamp_millis()),
        timestamp: Utc::now(),
        provider: req.provider,
        session_id: acc.session_id,
        repo: req.repo,
        tag: req.tag,
        model,
        prompt: req.prompt,
        response_preview: truncate_clean(&full_text, 400),
        status: status_label,
        duration_secs,
        tokens: acc.tokens,
        images: acc.images,
        handoff_from: req.handoff_from,
        boxed: None,
    };
    let cli = CliRun { run, outcome, reply: full_text, stderr, permission_mode: acc.permission_mode, stopped_for_mode, refused_tools: acc.refused_tools, agy_finished: acc.agy_finished };
    Ok((cli, live))
}

/// Starts the program for `req`, its first words written. `keeps`: it may stay for a turn after this one.
fn start_cli(req: &RunRequest, extras: &CliExtras, control: &RunControl, bin: &str, asks: bool, keeps: bool) -> Result<Wire, String> {
    let mut cmd = Command::new(bin);
    crate::model::ignore_programs_in_folder(&mut cmd);
    cmd.args(if asks { asking_cli_args(req) } else { cli_args(req) });
    cmd.args(&extras.args);
    if let Some(dir) = live_cli::folder_of(req) {
        cmd.current_dir(dir);
    }
    let via_stdin = via_stdin(req);
    cmd.stdin(if via_stdin || asks { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let (mut child, job) = start_tracked(&mut cmd).map_err(|e| format!("failed to launch {}: {e}", req.provider.cli_name()))?;
    if asks {
        if let Some(pipe) = child.stdin.take() {
            control.open_input(pipe, ask::opening(&req.prompt, extras.tell));
        }
    } else if via_stdin {
        if let Some(mut stdin_pipe) = child.stdin.take() {
            let prompt_bytes = req.prompt.as_bytes().to_vec();
            std::thread::spawn(move || {
                use std::io::Write;
                let _ = stdin_pipe.write_all(&prompt_bytes);
                let _ = stdin_pipe.flush();
            });
        }
    }
    let stdout = child.stdout.take();
    // stderr is read on its own thread: left unread, a chatty run fills the pipe and hangs for ever.
    let stderr_tail = child
        .stderr
        .take()
        .map(|pipe| drain_tail(pipe, STDERR_TAIL_BYTES));
    control.adopt((child, job));
    let Some(stdout) = stdout else {
        control.stop();
        return Err("missing stdout pipe".to_string());
    };
    Ok(Wire::new(stdout, stderr_tail, keeps.then(|| Key::of(req, bin)), extras.tell))
}

/// A run's reply: the final response, or the streamed text when that is empty (a tool the box denied blanks it).
pub(crate) fn reply_text(final_response: &str, streamed: &str) -> String {
    if !final_response.is_empty() {
        final_response.to_string()
    } else {
        streamed.to_string()
    }
}

/// Whether a stream's reported permission mode breaks the one required (none required, or none reported yet, is
/// no break).
fn permission_mode_breaks(required: Option<&str>, reported: Option<&str>) -> bool {
    matches!((required, reported), (Some(want), Some(got)) if want != got)
}

/// Open an interactive terminal session for a given provider & session ID (Windows PowerShell / WezTerm).
pub fn launch_interactive_terminal(session: &SessionRecord) -> Result<(), String> {
    validate_session_id(&session.id)?;
    // A second interactive copy of an open session forks it as surely as a headless resume.
    session_guard::check_open(&HearthPaths::discover(), session.provider, &session.id)
        .map_err(|busy| busy.not_opened())?;
    let (bin, resume_flag) = match session.provider {
        Provider::Google => {
            (crate::config::assistant_binary(Provider::Google), "-r")
        }
        Provider::Anthropic => {
            (crate::config::assistant_binary(Provider::Anthropic), "--resume")
        }
        Provider::OpenCode => {
            let b = crate::opencode::resolve_opencode_binary()
                .ok_or_else(|| "OpenCode CLI (`opencode`) not found on PATH".to_string())?;
            (b, "-s")
        }
        Provider::OpenRouter | Provider::Mistral | Provider::Groq | Provider::GoogleApi | Provider::Vercel | Provider::Added(_) => {
            return Err(format!(
                "{} is a direct API session and runs inside Hearth (no external terminal CLI)",
                session.provider.label()
            ));
        }
    };
    let args: Vec<String> = vec![bin, resume_flag.into(), session.id.clone()];

    #[cfg(windows)]
    {
        let cfg = crate::config::HearthConfig::load(&crate::paths::HearthPaths::discover());
        let mut cmd = if let Some(wez) = cfg.wezterm() {
            let mut c = Command::new(wez);
            c.arg("start");
            if let Some(dir) = &session.cwd {
                if dir.is_dir() {
                    c.args(["--cwd", &dir.to_string_lossy()]);
                }
            }
            c.arg("--");
            let lower = args[0].to_ascii_lowercase();
            if lower.ends_with(".cmd") || lower.ends_with(".bat") {
                c.args(["cmd.exe", "/C"]);
            } else if lower.ends_with(".ps1") {
                c.args(["powershell.exe", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File"]);
            }
            for a in &args {
                c.arg(a);
            }
            c
        } else {
            let esc = |s: &str| format!("'{}'", s.replace('\'', "''"));
            let script = format!("& {} {} {}", esc(&args[0]), esc(&args[1]), esc(&args[2]));
            let mut c = Command::new("powershell.exe");
            c.args(["-NoExit", "-Command", &script]);
            if let Some(dir) = &session.cwd {
                if dir.is_dir() {
                    c.current_dir(dir);
                }
            }
            c
        };
        crate::model::ignore_programs_in_folder(&mut cmd);
        crate::os::spawn_in_window(&mut cmd)
            .map_err(|e| format!("failed to launch terminal: {e}"))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = args;
        Err("interactive terminal launch is only wired for Windows today".into())
    }
}

pub(super) fn send(tx: &Option<Sender<RunEvent>>, ev: RunEvent) {
    if let Some(s) = tx {
        let _ = s.send(ev);
    }
}
