//! One process per session. Resuming a session that another process holds open (`claude --resume`, `agy -r`,
//! `opencode -s`, an API thread) starts a second copy of it, and both then write the same transcript and worktree.
//! So before Hearth resumes a session it claims it here, and gives up when someone already holds it:
//!
//! - every provider: a Hearth-held lock, an OS lock on `~/.hearth/session-locks/<id>.lock` that each Hearth run
//!   holds while it runs (the OS frees it with the process, so nothing goes stale); `<id>.pid` beside it names
//!   the holder for the message only. A program that only waits for the next message (`holder::warm`) holds it too, and
//!   leaves when someone comes for the session;
//! - Claude: its live registry (`claude::live`) naming a running process for the session;
//! - agy: a process holding the conversation's presence lock (`presence/<id>.lock`, kept open by the agy that has
//!   it open; asked of Windows' Restart Manager, never opened or locked here), or an agy whose flags name it
//!   (`-r <id>`; its prompt is never read for flags). agy's SQLite store keeps no write-ahead log to go by.
//!
//! A resume made for mail ([`Check::Mail`]: serve's waker deciding, then the woken turn's own claim) also reads
//! signs a person's resume does not: an interactive agy naming no conversation, a process naming the session on its
//! command line, a process of the session's agent whose command line cannot be read (unknown), and a transcript
//! written in the last two minutes. A Claude desktop app session keeps no id on its command line unless it was resumed, so for
//! it the registry is the sign that counts; the other two catch what the registry may miss.
//!
//! Anything that cannot be checked counts as held ([`Openness::Unknown`]). A refused send can still reach the
//! session: [`deliver_to_inbox`] queues it in Hearth's mailbox, which Claude and agy hand to the open session at
//! its turn's end.

use crate::claude::live::{read_live_with, same_session, LiveSession};
use std::collections::HashSet;
use crate::db::HearthDb;
use crate::mailbox::{
    command_args, ownership, HoldReason, NewMessage, OncePerPass, OpenBecause, Ownership, RunningProcess,
    shell_sender, SessionProbe, SystemSessionProbe, MAX_BODY_CHARS,
};
use crate::model::Provider;
use crate::os::process_started_filetime;
use crate::paths::HearthPaths;
use chrono::{DateTime, Utc};
use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};

const LOCK_DIR: &str = "session-locks";
/// A taken lock is tried this many more times, this far apart, before the session counts as held.
const CONTENDED_TRIES: u32 = 3;
const CONTENDED_WAIT: std::time::Duration = std::time::Duration::from_millis(25);
/// Session ids are UUIDs; anything much shorter would match command lines by accident.
const MIN_ID_LEN: usize = 8;

/// A refused send's fate when nothing queued it.
const NOT_SENT: &str = "not sent";
/// How a refusal says the session could not be checked.
const UNCHECKED: &str = " could not be checked for another process ";

/// What a refusal says of a conversation only the Antigravity app can go on with.
const IN_THE_APP: &str = " is a conversation of the Antigravity app: go on with it there";
/// What a refusal says of a conversation owned by T3 Code's Antigravity ACP host.
const IN_T3_CODE: &str = " is a conversation of T3 Code: go on with it there";

/// Who holds a session open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Holder {
    /// A Claude Code process, as its live registry says.
    Claude { pid: u32 },
    /// An agy process has the conversation open: its pid when agy's presence lock names it.
    Agy { pid: Option<u32> },
    /// A Hearth run (desktop, serve or CLI) holds the session's lock; its pid when its stamp could be read.
    Hearth { pid: Option<u32> },
    /// A running process names the session on its command line (a mail check only).
    CommandLine,
    /// Its transcript was written in the last two minutes (a mail check only).
    FreshTranscript,
    /// The conversation is the Antigravity app's, which agy cannot go on with.
    AntigravityApp,
    /// The conversation is T3 Code's Antigravity ACP session, which agy CLI cannot go on with.
    T3Code,
    /// The lock could not be taken or checked, so the session counts as held.
    Unchecked(String),
}

/// What becomes of a prompt for a session open in another app.
pub const WAITS: &str = "your message waits in its inbox, and it reads it at its next turn";

/// A session someone else holds open, or one that could not be checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Busy {
    /// What to call the session: its own name if its agent gave one, else its short id.
    pub name: String,
    pub holder: Holder,
}

impl Busy {
    /// "<name> is open in another process (pid N)", then what became of the message.
    pub fn message(&self, queued: bool) -> String {
        let fate = if queued { WAITS } else { NOT_SENT };
        self.said(fate)
    }

    /// The same, for a session that was to be opened in a terminal.
    pub fn not_opened(&self) -> String {
        self.said("not opened")
    }

    /// What a refusal of a woken turn holds its mail for: the session open, or its state unknown. Read back from
    /// [`Busy::message`]`(false)`, the text the runner's claim returns.
    pub fn held_for(refusal: &str) -> Option<HoldReason> {
        let lead = refusal.strip_suffix(&format!("; {NOT_SENT}"))?;
        if lead.contains(UNCHECKED) {
            Some(HoldReason::OpenUnknown)
        } else {
            (lead.contains(" is open in another process (") || lead.ends_with(IN_THE_APP) || lead.ends_with(IN_T3_CODE))
                .then_some(HoldReason::SessionOpen)
        }
    }

    fn said(&self, fate: &str) -> String {
        let name = &self.name;
        let who = match &self.holder {
            Holder::Claude { pid } | Holder::Hearth { pid: Some(pid) } => format!("pid {pid}"),
            Holder::Hearth { pid: None } => "another Hearth run".to_string(),
            Holder::Agy { pid: Some(pid) } => format!("agy, pid {pid}"),
            Holder::Agy { pid: None } => "agy".to_string(),
            Holder::CommandLine => "a process naming it".to_string(),
            Holder::FreshTranscript => "its transcript was written in the last 2 minutes".to_string(),
            Holder::AntigravityApp => return format!("{name}{IN_THE_APP}; {fate}"),
            Holder::T3Code => return format!("{name}{IN_T3_CODE}; {fate}"),
            Holder::Unchecked(why) => return format!("{name}{UNCHECKED}({why}); {fate}"),
        };
        format!("{name} is open in another process ({who}); {fate}")
    }
}

/// Why a lock was not taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// Another handle holds it; the holder's pid when its stamp could be read.
    Held(Option<u32>),
    /// It could not be taken at all.
    Failed(String),
}

/// Held while a Hearth run has a session; dropping it frees the session.
#[derive(Debug)]
pub struct SessionLock {
    file: File,
    stamp_path: PathBuf,
}

impl SessionLock {
    /// Whether this is `session_id`'s lock.
    pub(crate) fn is_of(&self, session_id: &str) -> bool {
        self.stamp_path.file_name().is_some_and(|name| name.to_string_lossy() == format!("{session_id}.pid"))
    }
}

impl Drop for SessionLock {
    fn drop(&mut self) {
        // The stamp is written only under the lock, so while we still hold it the stamp is ours.
        let _ = std::fs::remove_file(&self.stamp_path);
        let _ = self.file.unlock();
    }
}

/// The lock file for `session_id` under `state_dir` (`~/.hearth`).
pub fn lock_path(state_dir: &Path, session_id: &str) -> PathBuf {
    state_dir.join(LOCK_DIR).join(format!("{session_id}.lock"))
}

fn stamp_path(state_dir: &Path, session_id: &str) -> PathBuf {
    state_dir.join(LOCK_DIR).join(format!("{session_id}.pid"))
}

/// Takes `session_id`'s lock for process `me` (pid, start). The OS lock decides who holds it; the stamp beside it
/// only names the holder for a refusal's message. A lock found taken is tried again briefly, since a probe
/// ([`held_by_hearth`]) holds it for a moment.
pub fn try_lock(state_dir: &Path, session_id: &str, me: (u32, Option<u64>)) -> Result<SessionLock, Refused> {
    let stamp_path = stamp_path(state_dir, session_id);
    let mut tries = 0;
    let file = loop {
        match lock_file(state_dir, session_id) {
            Ok(file) => break file,
            Err(Refused::Held(_)) if tries < CONTENDED_TRIES => {
                tries += 1;
                std::thread::sleep(CONTENDED_WAIT);
            }
            Err(Refused::Held(_)) => return Err(Refused::Held(read_stamp(&stamp_path))),
            Err(failed) => return Err(failed),
        }
    };
    let stamp = match me.1 {
        Some(t) => format!("{} {t}", me.0),
        None => me.0.to_string(),
    };
    // Only the message reads it: a stamp that cannot be written leaves the holder unnamed, not the lock open.
    let _ = std::fs::write(&stamp_path, stamp);
    Ok(SessionLock { file, stamp_path })
}

/// The lock file, locked by this handle.
fn lock_file(state_dir: &Path, session_id: &str) -> Result<File, Refused> {
    let path = lock_path(state_dir, session_id);
    let failed = |what: &str, e: &dyn std::fmt::Display| Refused::Failed(format!("{what} {}: {e}", path.display()));
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| failed("create the folder of", &e))?;
    }
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&path)
        .map_err(|e| failed("open", &e))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(Refused::Held(None)),
        Err(TryLockError::Error(e)) => Err(failed("lock", &e)),
    }
}

fn read_stamp(path: &Path) -> Option<u32> {
    std::fs::read_to_string(path).ok()?.split_whitespace().next()?.parse().ok()
}

/// Takes the lock with `take`, and once more when only a program that waits for the next message had it
/// (`holder::leave_session`): that one leaves for whoever claims the session. A working turn never does. Not for a look
/// ([`open_state`]), which would send programs away for nothing.
fn after_a_waiting_one<T>(paths: &HearthPaths, session_id: &str, take: impl Fn() -> Result<T, Refused>) -> Result<T, Refused> {
    match take() {
        Err(Refused::Held(_)) if crate::holder::leave_session(paths, session_id) => take(),
        taken => taken,
    }
}

/// Whether a Hearth run holds `session_id` now. The lock is taken and let go at once when free, writing nothing,
/// so a claimant meeting the probe only waits a moment.
pub fn held_by_hearth(state_dir: &Path, session_id: &str) -> bool {
    match lock_file(state_dir, session_id) {
        Ok(file) => {
            let _ = file.unlock();
            false
        }
        Err(_) => true,
    }
}

/// The Claude process holding `session_id`, among the live registry's running entries.
pub fn claude_holder<'a>(live: &'a [LiveSession], session_id: &str) -> Option<&'a LiveSession> {
    live.iter().find(|s| same_session(&s.session_id, session_id))
}

/// agy flags whose next argument is a prompt: text, never read as flags.
const AGY_PROMPT_FLAGS: [&str; 5] = ["-p", "--prompt", "--print", "-i", "--prompt-interactive"];
/// Of those, the ones that run one prompt and end: a new conversation, never one a person is in.
const AGY_PRINT_FLAGS: [&str; 3] = ["-p", "--prompt", "--print"];

/// What an agy process's command line says, its prompts left out: the arguments after the program (each prompt
/// flag kept, its text dropped). `None` for any other program (by its image name, as the mail check's filter
/// decides it too) and for a command line that cannot be read.
fn agy_args(p: &RunningProcess) -> Option<Vec<String>> {
    if !p.is("agy") {
        return None;
    }
    let rest = command_args(after_program(p.command_line.as_deref()?, &p.name));
    let mut out = Vec::new();
    let mut prompt_next = false;
    for arg in rest {
        if std::mem::take(&mut prompt_next) {
            continue;
        }
        if AGY_PROMPT_FLAGS.contains(&arg.as_str()) {
            prompt_next = true;
            out.push(arg.clone());
            continue;
        }
        // `--prompt=<text>`: the flag stays, its text goes.
        if let Some(flag) = AGY_PROMPT_FLAGS.iter().find(|f| f.starts_with("--") && arg.starts_with(&format!("{f}="))) {
            out.push((*flag).to_string());
            continue;
        }
        out.push(arg.clone());
    }
    Some(out)
}

/// A command line past its program. A quoted program ends at its closing quote. An unquoted one may hold spaces
/// (`C:\Program Files\Agy\agy.exe -r <id>` starts fine), so it ends where the line first names the image itself
/// (`agy.exe`, or `agy`) followed by a space or the end; failing that, at the first space.
fn after_program<'a>(line: &'a str, image: &str) -> &'a str {
    let line = line.trim_start();
    if let Some(quoted) = line.strip_prefix('"') {
        return quoted.split_once('"').map_or("", |(_, rest)| rest);
    }
    // ASCII lower-casing keeps every byte where it was, so an index into `lower` is one into `line`.
    let lower = line.to_ascii_lowercase();
    let image = image.trim().to_ascii_lowercase();
    let stem = image.strip_suffix(".exe").unwrap_or(&image).to_string();
    for name in [image.as_str(), stem.as_str()].into_iter().filter(|n| !n.is_empty()) {
        let mut from = 0;
        while let Some(at) = lower[from..].find(name) {
            let end = from + at + name.len();
            if lower[end..].chars().next().is_none_or(char::is_whitespace) {
                return &line[end..];
            }
            from = end;
        }
    }
    line.split_once(char::is_whitespace).map_or("", |(_, rest)| rest)
}

fn resumes(args: &[String]) -> bool {
    args.iter().any(|t| t == "-r" || t == "--resume" || t.starts_with("--resume="))
}

/// Whether some running agy names `session_id` outside its prompt (`-r <id>`, `--resume=<id>`, any other flag).
pub fn agy_names(session_id: &str, processes: &[RunningProcess]) -> bool {
    let id = session_id.trim().to_ascii_lowercase();
    id.len() >= MIN_ID_LEN
        && processes.iter().filter_map(agy_args).any(|args| args.iter().any(|a| a.to_ascii_lowercase().contains(&id)))
}

/// Whether some interactive agy runs that names no conversation: it keeps the one it has open to itself (until its
/// presence lock says), so for mail it may hold any. A one-prompt run (`-p`) starts a new conversation.
pub fn bare_agy_runs(processes: &[RunningProcess]) -> bool {
    processes.iter().filter_map(agy_args).any(|args| {
        !resumes(&args) && !args.iter().any(|a| AGY_PRINT_FLAGS.contains(&a.as_str()))
    })
}

/// The first process of `program` (`agy`, `claude`) whose command line Windows would not give: it could hold any
/// session of its provider, and nothing says which.
fn unreadable(processes: &[RunningProcess], program: &str) -> Option<u32> {
    processes.iter().find(|p| p.is(program) && p.command_line.is_none()).map(|p| p.pid)
}

/// agy's conversations folder, beside its brain folder.
pub fn agy_conversations_dir(paths: &HearthPaths) -> PathBuf {
    paths.agy_brain_dir.with_file_name("conversations")
}

/// agy's presence lock for a conversation: `presence/<id>.lock` beside its brain folder. The file stays once made;
/// an agy process keeps it open while it has the conversation open (seen 20 Dec: the interactive agy with
/// conversation a3ea2d32 open held its lock, and no other of the 66 was held). It is the one sign agy gives; its
/// SQLite store keeps no `-wal` (182 conversations, none with one).
pub fn agy_presence_lock(paths: &HearthPaths, session_id: &str) -> PathBuf {
    let brain = paths
        .agy_session_dir(session_id)
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| paths.agy_brain_dir.clone());
    brain.with_file_name("presence").join(format!("{}.lock", session_id.trim()))
}

/// The processes holding agy's presence lock for `session_id`; an error when that cannot be asked.
fn agy_presence(paths: &HearthPaths, session_id: &str, probe: &dyn SessionProbe) -> Result<Vec<u32>, String> {
    probe.holders(&agy_presence_lock(paths, session_id))
}

/// The same asked of this PC. A conversation of `agy acp` may have no lock at all (seen with 1.6.4): then nobody holds it.
pub(crate) fn agy_holders(paths: &HearthPaths, session_id: &str) -> Result<Vec<u32>, String> {
    agy_presence(paths, session_id, &SystemSessionProbe)
}

/// Where agy writes a conversation down.
pub(crate) fn agy_transcript(paths: &HearthPaths, session_id: &str) -> PathBuf {
    paths.agy_session_dir(session_id).join(".system_generated").join("logs").join("transcript.jsonl")
}

/// At most this many presence locks are asked about at once.
const PRESENCE_ASKS_AT_ONCE: usize = 8;

/// The agy conversations among `ids` that agy has open, by its presence lock. Lenient, for views: a lock that
/// cannot be asked about is not shown as open. Only ids with a lock file are asked about, a few at a time in
/// parallel. Restart Manager answers which processes hold any of the files registered, not which file each holds,
/// so each lock needs its own session. What each costs is Windows walking every open handle for the file (13-15 ms
/// a file on the dev machine, 20 Dec, the same through NtQueryInformationFile directly); one session over ten
/// locks took 67 ms and still needs this pass whenever it finds a holder, so it saves nothing while agy runs.
pub fn agy_open_ids<'a>(paths: &HearthPaths, ids: impl IntoIterator<Item = &'a str>, probe: &dyn SessionProbe) -> HashSet<String> {
    let candidates: Vec<&str> = ids.into_iter().filter(|id| agy_presence_lock(paths, id).is_file()).collect();
    let mut open = HashSet::new();
    for batch in candidates.chunks(PRESENCE_ASKS_AT_ONCE) {
        std::thread::scope(|scope| {
            let asks: Vec<_> = batch
                .iter()
                .map(|id| (id, scope.spawn(move || agy_presence(paths, id, probe).is_ok_and(|pids| !pids.is_empty()))))
                .collect();
            for (id, ask) in asks {
                if ask.join().unwrap_or(false) {
                    open.insert(id.to_string());
                }
            }
        });
    }
    open
}

/// The provider's own sign that another process has `session_id` open; an error when that sign cannot be read. A
/// mail check is stricter: a missing Claude registry while a `claude` runs cannot be read as "nobody", and an
/// interactive agy that names no conversation may hold any.
fn held_outside(
    paths: &HearthPaths,
    provider: Provider,
    session_id: &str,
    check: &Check<'_>,
    probe: &dyn SessionProbe,
) -> Result<Option<Busy>, String> {
    let mail = matches!(check, Check::Mail { .. });
    match provider {
        Provider::Anthropic => {
            let dir = paths.claude_sessions_dir();
            if mail && !exists(&dir)? && probe.processes()?.iter().any(|p| p.is("claude")) {
                return Err(format!("no Claude live registry at {} while a claude process runs", dir.display()));
            }
            let live = read_live_with(&dir, Some(session_id), |entry| probe.runs(entry))?;
            Ok(claude_holder(&live, session_id).map(|s| Busy {
                name: s.name.clone().unwrap_or_else(|| short(session_id)),
                holder: Holder::Claude { pid: s.pid },
            }))
        }
        Provider::Google => {
            if paths.is_t3_agy_session(session_id) {
                return Ok(Some(Busy { name: short(session_id), holder: Holder::T3Code }));
            }
            if paths.is_agy_app_session(session_id) {
                return Ok(Some(Busy { name: short(session_id), holder: Holder::AntigravityApp }));
            }
            let agy = |pid| Ok(Some(Busy { name: short(session_id), holder: Holder::Agy { pid } }));
            // agy's own sign first: a file's holders, no process list.
            if let Some(&pid) = agy_presence(paths, session_id, probe)?.first() {
                return agy(Some(pid));
            }
            // A process resuming it by name, before it has taken the lock (a person's send must not fork it).
            let processes = probe.processes()?;
            if agy_names(session_id, &processes) {
                return agy(None);
            }
            // For mail, an interactive agy naming nothing is given the benefit of the doubt it may need. Not one that
            // waits in Hearth for a message: which conversation it has is known, and that one's lock is Hearth's.
            if mail {
                let waiting = crate::holder::parked_pids(paths);
                // The note that names it is only a file, and a number is given out again: its own command line must say so too.
                let waits = |p: &RunningProcess| waiting.contains(&p.pid) && agy_args(p).is_some_and(|args| args.first().is_some_and(|a| a == "acp"));
                let others: Vec<RunningProcess> = processes.into_iter().filter(|p| !waits(p)).collect();
                if bare_agy_runs(&others) {
                    return agy(None);
                }
            }
            Ok(None)
        }
        // Hearth runs these itself: its own lock is the whole story.
        Provider::OpenCode | Provider::OpenRouter | Provider::Mistral | Provider::Groq | Provider::GoogleApi | Provider::Vercel | Provider::Added(_) => Ok(None),
    }
}

/// Whether `path` exists; an error when that cannot be asked (anything but "not found").
fn exists(path: &Path) -> Result<bool, String> {
    match std::fs::metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("stat {}: {e}", path.display())),
    }
}

/// Which signs a check reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check<'a> {
    /// Before any resume: Hearth's lock and the provider's own sign (Claude's registry; agy's presence lock or an
    /// agy process naming the conversation).
    Resume,
    /// Before a resume made for mail: those, then a process naming the session on its command line, then its
    /// transcript (when known) written in the last two minutes.
    Mail { transcript: Option<&'a Path> },
}

/// Whether a session is open, by every sign a check reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Openness {
    /// Some sign says another process has it: who, as a refusal names it.
    Open(Busy),
    /// Every sign was read and none says open.
    Closed,
    /// A sign could not be read: never resume on it.
    Unknown(String),
}

impl Openness {
    /// Whether a resume may go ahead: only when every sign was read and none says open.
    pub fn is_closed(&self) -> bool {
        matches!(self, Openness::Closed)
    }
}

/// The signs past Hearth's own lock, in order, cheapest first; the first that says open or cannot be read decides.
fn outside(
    paths: &HearthPaths,
    provider: Provider,
    session_id: &str,
    check: &Check<'_>,
    probe: &dyn SessionProbe,
    now: DateTime<Utc>,
) -> Openness {
    match held_outside(paths, provider, session_id, check, probe) {
        Ok(Some(busy)) => return Openness::Open(busy),
        Ok(None) => {}
        Err(why) => return Openness::Unknown(why),
    }
    let Check::Mail { transcript } = check else { return Openness::Closed };
    let busy = |holder| Openness::Open(Busy { name: short(session_id), holder });
    // The transcript first: a file's time is cheaper than the process list.
    let written = match transcript.map(|t| probe.written_at(t)).transpose() {
        Ok(at) => at.flatten(),
        Err(why) => return Openness::Unknown(why),
    };
    if ownership(session_id, &[], written, now) == Ownership::Open(OpenBecause::FreshTranscript) {
        return busy(Holder::FreshTranscript);
    }
    let processes = match probe.processes() {
        Ok(all) => all,
        Err(why) => return Openness::Unknown(why),
    };
    // A process of the session's own agent whose command line cannot be read could be holding it.
    let program = match provider {
        Provider::Anthropic => Some("claude"),
        Provider::Google => Some("agy"),
        _ => None,
    };
    if let Some(pid) = program.and_then(|p| unreadable(&processes, p)) {
        return Openness::Unknown(format!(
            "the command line of {} process {pid} cannot be read",
            program.unwrap_or_default()
        ));
    }
    // agy's own command lines were read for its flags above; their prompts may name any session.
    let lines: Vec<String> = processes
        .into_iter()
        .filter(|p| !(provider == Provider::Google && agy_args(p).is_some()))
        .filter_map(|p| p.command_line)
        .collect();
    match ownership(session_id, &lines, None, now) {
        Ownership::Open(_) => busy(Holder::CommandLine),
        Ownership::Free => Openness::Closed,
    }
}

/// Whether `session_id` is open, by every sign `check` reads, taking nothing: Hearth's lock is probed and let go.
/// What serve's waker asks before it resumes a session for its mail. A program that waits for the next message has the
/// session open, and stays.
pub fn open_state(
    paths: &HearthPaths,
    provider: Provider,
    session_id: &str,
    check: &Check<'_>,
    probe: &dyn SessionProbe,
    now: DateTime<Utc>,
) -> Openness {
    match lock_file(&paths.hearth_state_dir, session_id) {
        Ok(file) => {
            let _ = file.unlock();
        }
        Err(Refused::Held(_)) => {
            let pid = read_stamp(&stamp_path(&paths.hearth_state_dir, session_id));
            return Openness::Open(Busy { name: short(session_id), holder: Holder::Hearth { pid } });
        }
        Err(Refused::Failed(why)) => return Openness::Unknown(why),
    }
    outside(paths, provider, session_id, check, probe, now)
}

/// Claims `session_id` for a Hearth run that resumes it: its lock, held until dropped, or who holds it already.
pub fn claim(paths: &HearthPaths, provider: Provider, session_id: &str) -> Result<SessionLock, Busy> {
    let probe = OncePerPass::new(&SystemSessionProbe);
    claim_checked(paths, provider, session_id, &Check::Resume, &probe, Utc::now())
}

/// [`claim`] against `probe`, reading the signs `check` names. The lock is taken first, so no other Hearth run can
/// start the session while the other signs are read; any sign that says open, or cannot be read, refuses.
pub fn claim_checked(
    paths: &HearthPaths,
    provider: Provider,
    session_id: &str,
    check: &Check<'_>,
    probe: &dyn SessionProbe,
    now: DateTime<Utc>,
) -> Result<SessionLock, Busy> {
    let me = (std::process::id(), process_started_filetime(std::process::id()));
    let lock = after_a_waiting_one(paths, session_id, || try_lock(&paths.hearth_state_dir, session_id, me)).map_err(|r| {
        let holder = match r {
            Refused::Held(pid) => Holder::Hearth { pid },
            Refused::Failed(why) => Holder::Unchecked(why),
        };
        Busy { name: short(session_id), holder }
    })?;
    match outside(paths, provider, session_id, check, probe, now) {
        Openness::Closed => Ok(lock),
        Openness::Open(busy) => Err(busy),
        Openness::Unknown(why) => Err(Busy { name: short(session_id), holder: Holder::Unchecked(why) }),
    }
}

/// Whether another process holds `session_id` open, before opening it in a terminal (no lock is kept: the
/// terminal outlives the call).
pub fn check_open(paths: &HearthPaths, provider: Provider, session_id: &str) -> Result<(), Busy> {
    claim(paths, provider, session_id).map(drop)
}

/// Queues `prompt` in the mailbox for the open session, for the agents whose hooks hand mail over (Claude, agy).
/// True when it was queued. `by_person`: sent from Hearth's window; from a shell it is signed as `hearth msg` signs.
pub fn deliver_to_inbox(
    paths: &HearthPaths,
    provider: Provider,
    session_id: &str,
    repo: &str,
    prompt: &str,
    by_person: bool,
) -> bool {
    if !matches!(provider, Provider::Anthropic | Provider::Google) || prompt.chars().count() > MAX_BODY_CHARS {
        return false;
    }
    let msg = NewMessage {
        from_provider: None,
        from_session_id: (!by_person).then(shell_sender),
        to_provider: Some(provider),
        to_session_id: session_id.to_string(),
        repo: (!repo.is_empty()).then(|| repo.to_string()),
        body: prompt.to_string(),
        needs_action: Default::default(),
    };
    let Ok(db) = HearthDb::open(paths) else { return false };
    if by_person { db.send_person_message(msg, Utc::now()) } else { db.send_agent_message(msg, Utc::now()) }.is_ok()
}

fn short(session_id: &str) -> String {
    session_id.chars().take(8).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::claude::live::EntryProcess;
    use std::sync::{Arc, Barrier};

    const ID: &str = "5747cee4-ef4c-4285-b84d-27dcefa0b650";

    fn paths(root: &Path) -> HearthPaths {
        HearthPaths {
            agy_brain_dir: root.join("agy").join("brain"),
            claude_projects_dir: root.join("claude").join("projects"),
            hearth_state_dir: root.join("hearth"),
            code_roots: Vec::new(),
        }
    }

    fn registry(p: &HearthPaths, pid: u32, session: &str) {
        let dir = p.claude_sessions_dir();
        std::fs::create_dir_all(&dir).unwrap();
        let entry = format!(r#"{{"pid":{pid},"sessionId":"{session}","status":"idle","name":"Demo"}}"#);
        std::fs::write(dir.join(format!("{pid}.json")), entry).unwrap();
    }

    /// The machine as a test sets it: which pids run (`None`: cannot tell), the command lines (or why they could
    /// not be read), processes whose command line Windows would not give, a transcript's write time, and who holds
    /// any file (`None`: ask the real machine).
    struct Fake {
        runs: fn(u32) -> Option<bool>,
        lines: Result<Vec<String>, String>,
        hidden: Vec<RunningProcess>,
        written: Result<Option<DateTime<Utc>>, String>,
        holders: Option<Result<Vec<u32>, String>>,
    }

    impl SessionProbe for Fake {
        fn processes(&self) -> Result<Vec<RunningProcess>, String> {
            let lines = self.lines.clone()?;
            let shown = lines.iter().enumerate().map(|(i, l)| RunningProcess::from_line(1000 + i as u32, l));
            Ok(shown.chain(self.hidden.iter().cloned()).collect())
        }
        fn written_at(&self, _: &Path) -> Result<Option<DateTime<Utc>>, String> {
            self.written.clone()
        }
        /// A running pid is the registry's process only when the entry's start is [`STARTED`] (or unrecorded); one
        /// with another start is a reused pid's when it started after the entry was written, else cannot be told.
        fn runs(&self, entry: &EntryProcess) -> Option<bool> {
            if !(self.runs)(entry.pid)? {
                return Some(false);
            }
            match entry.proc_start {
                None => Some(true),
                Some(s) if s == STARTED => Some(true),
                Some(_) => entry.written.is_some_and(|w| STARTED > w).then_some(false),
            }
        }
        fn holders(&self, path: &Path) -> Result<Vec<u32>, String> {
            self.holders.clone().unwrap_or_else(|| crate::mailbox::file_holders(path))
        }
    }

    fn fake(runs: fn(u32) -> Option<bool>, lines: &[&str]) -> Fake {
        Fake {
            runs,
            lines: Ok(lines.iter().map(|l| l.to_string()).collect()),
            hidden: Vec::new(),
            written: Ok(None),
            holders: Some(Ok(Vec::new())),
        }
    }

    fn claim_on(p: &HearthPaths, provider: Provider, runs: fn(u32) -> Option<bool>, lines: &[&str]) -> Result<SessionLock, Busy> {
        claim_checked(p, provider, ID, &Check::Resume, &fake(runs, lines), Utc::now())
    }

    fn all_run(_: u32) -> Option<bool> {
        Some(true)
    }

    /// The process start of the desktop fixture's live pids.
    const STARTED: u64 = 134421370458845081;

    #[test]
    fn a_live_claude_registry_entry_blocks_a_resume() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(tmp.path());
        registry(&p, 4242, ID);
        let busy = claim_on(&p, Provider::Anthropic, all_run, &[]).unwrap_err();
        assert_eq!(busy, Busy { name: "Demo".into(), holder: Holder::Claude { pid: 4242 } });
        assert_eq!(busy.message(true), "Demo is open in another process (pid 4242); your message waits in its inbox, and it reads it at its next turn");
        assert_eq!(busy.message(false), "Demo is open in another process (pid 4242); not sent");
        assert_eq!(busy.not_opened(), "Demo is open in another process (pid 4242); not opened");
        assert!(!held_by_hearth(&p.hearth_state_dir, ID), "a refused claim keeps no lock");
        // A woken turn's refusal reads back as the reason its mail waits.
        assert_eq!(Busy::held_for(&busy.message(false)), Some(HoldReason::SessionOpen));
        let unchecked = Busy { name: "x".into(), holder: Holder::Unchecked("no CIM".into()) };
        assert_eq!(Busy::held_for(&unchecked.message(false)), Some(HoldReason::OpenUnknown));
        assert_eq!(Busy::held_for(&busy.message(true)), None, "queued, not refused");
        assert_eq!(Busy::held_for("claude: not found; not sent"), None);

        // The registry's id in another case, or padded, is the same session.
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(tmp.path());
        registry(&p, 4242, &format!(" {} ", ID.to_ascii_uppercase()));
        assert!(claim_on(&p, Provider::Anthropic, all_run, &[]).is_err());
    }

    #[test]
    fn a_dead_claude_process_allows_the_resume_and_the_lock_goes_with_the_run() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(tmp.path());
        registry(&p, 4242, ID);
        registry(&p, 4343, "another-session-0000");
        let lock = claim_on(&p, Provider::Anthropic, |pid| Some(pid != 4242), &[]).expect("a dead pid holds nothing");
        assert!(held_by_hearth(&p.hearth_state_dir, ID));
        drop(lock);
        assert!(!held_by_hearth(&p.hearth_state_dir, ID), "the lock is freed when the run ends");
        assert!(!stamp_path(&p.hearth_state_dir, ID).exists(), "and its stamp goes with it");
    }

    #[test]
    fn a_held_lock_blocks_every_provider_and_names_its_holder() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(tmp.path());
        let _held = try_lock(&p.hearth_state_dir, ID, (777, Some(5))).unwrap();
        for provider in Provider::ALL {
            let busy = claim_on(&p, *provider, all_run, &[]).unwrap_err();
            assert_eq!(busy.holder, Holder::Hearth { pid: Some(777) }, "{provider:?}");
            assert_eq!(busy.message(false), "5747cee4 is open in another process (pid 777); not sent");
        }
    }

    #[test]
    fn a_look_leaves_a_waiting_program_alone_and_a_claim_sends_it_away() {
        use crate::holder::has_seat;
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(tmp.path());
        registry(&p, 4343, "another-session-0000");
        let _seat = crate::holder::tests::waiting_seat(&p, ID);
        for check in [Check::Resume, Check::Mail { transcript: None }] {
            let state = open_state(&p, Provider::Anthropic, ID, &check, &fake(all_run, &[]), Utc::now());
            let holder = Holder::Hearth { pid: Some(std::process::id()) };
            assert_eq!(state, Openness::Open(Busy { name: short(ID), holder }), "{check:?}");
            assert!(has_seat(&p, ID), "{check:?}: it still waits");
        }
        let lock = claim_on(&p, Provider::Anthropic, all_run, &[]).expect("it leaves for whoever claims the session");
        assert!(!has_seat(&p, ID) && held_by_hearth(&p.hearth_state_dir, ID));
        drop(lock);
        assert!(!held_by_hearth(&p.hearth_state_dir, ID));
    }

    #[test]
    fn a_lock_file_left_by_a_dead_process_is_free_and_a_missing_stamp_still_refuses() {
        let tmp = tempfile::tempdir().unwrap();
        let state = tmp.path().join("hearth");
        // A crash leaves the files, but the OS lock went with the process.
        std::fs::create_dir_all(state.join(LOCK_DIR)).unwrap();
        std::fs::write(lock_path(&state, ID), "").unwrap();
        std::fs::write(stamp_path(&state, ID), "777 5").unwrap();
        let held = try_lock(&state, ID, (888, None)).expect("no process holds it");
        assert_eq!(std::fs::read_to_string(stamp_path(&state, ID)).unwrap(), "888");
        // The stamp is only a name: without it the lock still refuses.
        std::fs::remove_file(stamp_path(&state, ID)).unwrap();
        assert_eq!(try_lock(&state, ID, (999, None)).unwrap_err(), Refused::Held(None));
        let busy = Busy { name: "x".into(), holder: Holder::Hearth { pid: None } };
        assert_eq!(busy.message(false), "x is open in another process (another Hearth run); not sent");
        drop(held);
        assert!(try_lock(&state, ID, (999, None)).is_ok());
    }

    #[test]
    fn two_claimants_racing_get_one_lock_between_them() {
        let tmp = tempfile::tempdir().unwrap();
        let state = Arc::new(tmp.path().join("hearth"));
        let n = 8;
        let start = Arc::new(Barrier::new(n));
        let threads: Vec<_> = (0..n as u32)
            .map(|i| {
                let (state, start) = (Arc::clone(&state), Arc::clone(&start));
                std::thread::spawn(move || {
                    start.wait();
                    try_lock(&state, ID, (1000 + i, None)).ok()
                })
            })
            .collect();
        // Every lock taken stays alive until all are counted.
        let won: Vec<SessionLock> = threads.into_iter().filter_map(|t| t.join().unwrap()).collect();
        assert_eq!(won.len(), 1, "exactly one claimant holds the session");
        drop(won);
        assert!(!held_by_hearth(&state, ID));
    }

    #[test]
    fn a_lock_that_cannot_be_taken_counts_as_held() {
        let tmp = tempfile::tempdir().unwrap();
        // The state dir is a file: no lock folder can be made under it.
        let state = tmp.path().join("hearth");
        std::fs::write(&state, b"").unwrap();
        assert!(matches!(try_lock(&state, ID, (1, None)), Err(Refused::Failed(_))));
        let mut p = paths(tmp.path());
        p.hearth_state_dir = state;
        let busy = claim_on(&p, Provider::Groq, all_run, &[]).unwrap_err();
        assert!(matches!(busy.holder, Holder::Unchecked(_)));
        assert!(busy.message(false).starts_with("5747cee4 could not be checked for another process ("));
    }

    #[test]
    fn a_conversation_of_the_antigravity_app_is_never_resumed_by_agy() {
        let tmp = tempfile::tempdir().unwrap();
        let mut p = paths(tmp.path());
        p.agy_brain_dir = tmp.path().join("antigravity-cli").join("brain");
        std::fs::create_dir_all(tmp.path().join("antigravity").join("brain").join(ID)).unwrap();
        assert_eq!(agy_presence_lock(&p, ID), tmp.path().join("antigravity").join("presence").join(format!("{ID}.lock")));
        let busy = claim_checked(&p, Provider::Google, ID, &Check::Resume, &fake(all_run, &[]), Utc::now()).unwrap_err();
        assert_eq!(busy.holder, Holder::AntigravityApp);
        let said = busy.message(false);
        assert!(said.contains("go on with it there"), "{said}");
        assert_eq!(Busy::held_for(&said), Some(HoldReason::SessionOpen), "its mail waits");
        // The same conversation in agy's own folder is agy's.
        std::fs::create_dir_all(p.agy_brain_dir.join(ID)).unwrap();
        assert!(claim_checked(&p, Provider::Google, ID, &Check::Resume, &fake(all_run, &[]), Utc::now()).is_ok());

        // T3 Code's Antigravity ACP conversation is also never resumed by agy CLI.
        let t3_id = "7457a036-5f32-4adb-bbc6-cc263efa15b4";
        p.agy_brain_dir = tmp.path().join(".gemini").join("antigravity-cli").join("brain");
        let t3_acp = tmp.path().join(".t3").join("userdata").join("providers").join("antigravity").join("abc").join("antigravity-acp");
        std::fs::create_dir_all(t3_acp.join("brain").join(t3_id)).unwrap();
        assert_eq!(agy_presence_lock(&p, t3_id), t3_acp.join("presence").join(format!("{t3_id}.lock")));
        let busy = claim_checked(&p, Provider::Google, t3_id, &Check::Resume, &fake(all_run, &[]), Utc::now()).unwrap_err();
        assert_eq!(busy.holder, Holder::T3Code);
        let t3_said = busy.message(false);
        assert!(t3_said.contains("T3 Code") && t3_said.contains("go on with it there"), "{t3_said}");
        assert_eq!(Busy::held_for(&t3_said), Some(HoldReason::SessionOpen));
    }

    #[test]
    fn an_agy_conversation_is_open_while_an_agy_process_holds_its_presence_lock_or_names_it() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(tmp.path());
        assert_eq!(agy_conversations_dir(&p), tmp.path().join("agy").join("conversations"));
        let lock = agy_presence_lock(&p, ID);
        assert_eq!(lock, tmp.path().join("agy").join("presence").join(format!("{ID}.lock")));
        let resume = |probe: &Fake| claim_checked(&p, Provider::Google, ID, &Check::Resume, probe, Utc::now());
        let mail = |probe: &Fake| open_state(&p, Provider::Google, ID, &Check::Mail { transcript: None }, probe, Utc::now());

        // The presence lock, held: open for a person's send and for mail, by that pid.
        let held = Fake { holders: Some(Ok(vec![777])), ..fake(all_run, &[]) };
        let busy = resume(&held).unwrap_err();
        assert_eq!(busy.message(true), "5747cee4 is open in another process (agy, pid 777); your message waits in its inbox, and it reads it at its next turn");
        assert!(matches!(mail(&held), Openness::Open(Busy { holder: Holder::Agy { pid: Some(777) }, .. })));
        // The real machine: a process holding the lock file open (this test) is found.
        std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
        std::fs::write(&lock, b"").unwrap();
        let machine = Fake { holders: None, ..fake(all_run, &[]) };
        assert!(resume(&machine).is_ok(), "the lock file left behind, held by no one");
        let open = std::fs::File::open(&lock).unwrap();
        assert_eq!(resume(&machine).unwrap_err().holder, Holder::Agy { pid: Some(std::process::id()) });
        drop(open);

        // `agy -r <id>` before it takes the lock: a person's send must not fork it.
        let named = format!(r#""D:\tools\agy\bin\agy.exe" -r {ID}"#);
        assert_eq!(resume(&fake(all_run, &[&named])).unwrap_err().holder, Holder::Agy { pid: None });
        // An interactive agy naming nothing: it holds this conversation only if its lock says so. Mail waits for it.
        let bare = r#""D:\tools\agy\bin\agy.exe" --model m -i "Read the brief -r and go""#;
        assert!(resume(&fake(all_run, &[bare])).is_ok(), "a person's send goes ahead: the lock is agy's own sign");
        assert!(matches!(mail(&fake(all_run, &[bare])), Openness::Open(Busy { holder: Holder::Agy { pid: None }, .. })));
        assert_eq!(mail(&fake(all_run, &[])), Openness::Closed);
        // A one-prompt run whose prompt names the conversation and `-r` neither holds it nor waits mail.
        let print = format!(r#"agy.exe -p "answer {ID} with -r" --model m"#);
        assert_eq!(mail(&fake(all_run, &[print.as_str()])), Openness::Closed);

        // What cannot be read leaves it unchecked.
        let no_lock = Fake { holders: Some(Err("restart manager: error 5".into())), ..fake(all_run, &[]) };
        assert!(matches!(resume(&no_lock).unwrap_err().holder, Holder::Unchecked(_)));
        let blind = Fake { lines: Err("no CIM".into()), ..fake(all_run, &[]) };
        assert_eq!(resume(&blind).unwrap_err().holder, Holder::Unchecked("no CIM".into()));
        // An agy whose command line Windows will not give (agy's daemon, which serves remote-control clients
        // conversations): mail cannot tell, a person's send goes by the lock.
        let daemon = RunningProcess { pid: 8940, name: "agy.exe".into(), command_line: None };
        let hidden = Fake { hidden: vec![daemon], ..fake(all_run, &[]) };
        assert!(matches!(mail(&hidden), Openness::Unknown(why) if why.contains("agy process 8940")));
        assert!(resume(&hidden).is_ok());
    }

    #[test]
    fn an_agy_that_a_seat_names_is_passed_over_only_when_it_is_an_acp_one() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(tmp.path());
        // The first process that `fake` lists.
        let _seat = crate::holder::tests::waiting_seat_of(&p, "another-session-0000", &[1000]);
        let mail = |line: &str| open_state(&p, Provider::Google, ID, &Check::Mail { transcript: None }, &fake(all_run, &[line]), Utc::now());
        assert_eq!(mail(r#""D:\tools\agy\bin\agy.exe" acp --stdio --add-dir D:\asks"#), Openness::Closed);
        for other in [r#""D:\tools\agy\bin\agy.exe" --model m"#, r#"agy.exe -i "acp""#, "agy.exe --model acp"] {
            assert!(matches!(mail(other), Openness::Open(Busy { holder: Holder::Agy { pid: None }, .. })), "{other}");
        }
    }

    #[test]
    fn agy_command_lines_are_read_for_their_flags_never_their_prompts() {
        let lines = |ls: &[&str]| ls.iter().map(|l| RunningProcess::from_line(1, l)).collect::<Vec<_>>();
        assert!(agy_names(ID, &lines(&[&format!(r#""C:\Program Files\agy\agy.exe" -p hi -r {ID}"#)])));
        assert!(agy_names(ID, &lines(&[&format!("agy --resume={}", ID.to_ascii_uppercase())])), "case ignored");
        assert!(!agy_names(ID, &lines(&[&format!(r#"agy -i "look at {ID}""#)])), "in the prompt only");
        assert!(!agy_names(ID, &lines(&[&format!(r"C:\bin\claude.exe --resume {ID}")])), "not agy");
        assert!(!agy_names("short", &lines(&["agy -r short"])), "too short to match safely");
        assert!(bare_agy_runs(&lines(&["agy"])), "interactive, conversation unknown");
        assert!(bare_agy_runs(&lines(&[r#"agy.exe -i "then -r it""#])), "a -r inside the prompt is text");
        assert!(bare_agy_runs(&lines(&[r#"agy.exe --prompt-interactive="go -r""#])));
        assert!(!bare_agy_runs(&lines(&[r#"agy.exe -r 11111111-2222 -i "go""#])));
        assert!(!bare_agy_runs(&lines(&[r#"agy.exe -p "hi""#])), "one prompt: a new conversation");
        assert!(!bare_agy_runs(&lines(&["notagy.exe", "agyx.exe"])));
        assert!(!bare_agy_runs(&[]));
        // A prompt ending in a backslash: `\\"` closes the quote, so the flags after it are flags.
        assert!(agy_names(ID, &lines(&[&format!(r#"agy -i "look in D:\code\\" -r {ID}"#)])));
    }

    #[test]
    fn an_agy_started_from_an_unquoted_path_with_spaces_is_still_agy() {
        // Windows starts it all the same; argv[0] then splits at the space, so the image name decides.
        let spaced = |line: String| RunningProcess { pid: 9, name: "agy.exe".into(), command_line: Some(line) };
        let named = spaced(format!(r"C:\Program Files\Agy\agy.exe -r {ID}"));
        assert!(agy_names(ID, std::slice::from_ref(&named)));
        assert!(!bare_agy_runs(std::slice::from_ref(&named)));
        let bare = spaced(r#"C:\Program Files\Agy\agy.exe -i "go""#.into());
        assert!(bare_agy_runs(std::slice::from_ref(&bare)));
        assert!(agy_names(ID, &[spaced(format!(r"C:\Program Files\Agy\agy -r {ID}"))]), "named without .exe");
        // The mail check leaves its line out of the generic id match only because it was read as agy's.
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(tmp.path());
        let probe = Fake { lines: Ok(Vec::new()), hidden: vec![named], ..fake(all_run, &[]) };
        let state = open_state(&p, Provider::Google, ID, &Check::Mail { transcript: None }, &probe, Utc::now());
        assert!(matches!(state, Openness::Open(Busy { holder: Holder::Agy { pid: None }, .. })), "{state:?}");
        assert!(claim_checked(&p, Provider::Google, ID, &Check::Resume, &probe, Utc::now()).is_err());
        assert_eq!(after_program(r#""C:\a b\agy.exe" -r x"#, "agy.exe"), " -r x");
        assert_eq!(after_program("agy", "agy.exe"), "");
        assert_eq!(after_program(r"C:\agyhome\agy.exe -r x", "agy.exe"), " -r x", "a folder starting with agy");
    }

    #[cfg(windows)]
    #[test]
    fn the_open_agy_conversations_are_found_among_many_by_the_locks_held() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(tmp.path());
        let ids: Vec<String> = (0..12).map(|i| format!("{i:08x}-4f48-41c9-84d4-047ef816f03d")).collect();
        // Ten conversations with a lock, two without; this process holds two of the locks.
        for id in &ids[..10] {
            let lock = agy_presence_lock(&p, id);
            std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
            std::fs::write(&lock, b"").unwrap();
        }
        let held = [3, 9].map(|i| std::fs::File::open(agy_presence_lock(&p, &ids[i])).unwrap());
        let probe = Fake { holders: None, ..fake(all_run, &[]) };
        let started = std::time::Instant::now();
        let open = agy_open_ids(&p, ids.iter().map(String::as_str), &probe);
        // Measured 20 Dec: 132-140 ms here, 181 ms one lock after another (`--nocapture` shows it).
        eprintln!("agy_open_ids over 10 presence locks: {:?}", started.elapsed());
        assert_eq!(open, HashSet::from([ids[3].clone(), ids[9].clone()]));
        drop(held);
        assert!(agy_open_ids(&p, ids.iter().map(String::as_str), &probe).is_empty());
    }

    /// A Claude desktop app (Code tab) session's registry entry, as Claude Code 2.1.345 writes it (values neutral):
    /// started fresh from the app, its process carries no session id on its command line.
    fn desktop_entry(p: &HearthPaths, pid: u32, session: &str) {
        let dir = p.claude_sessions_dir();
        std::fs::create_dir_all(&dir).unwrap();
        let entry = format!(
            r#"{{"pid":{pid},"sessionId":"{session}","cwd":"D:\\code\\demo","procStart":"134421370458845081","version":"2.1.345","kind":"interactive","entrypoint":"claude-desktop","hostSessionId":"local_8c0b","name":"Desk","status":"idle","statusUpdatedAt":1797673428151}}"#
        );
        std::fs::write(dir.join(format!("{pid}.json")), entry).unwrap();
    }

    /// The desktop app's own command line for a session it started (no `--resume`), and an unrelated one.
    const DESKTOP_LINES: [&str; 2] = [
        r"C:\Users\c\AppData\Local\Claude-Data\claude-code\2.1.345\claude.exe --output-format stream-json --verbose --input-format stream-json --model=claude-opus-5-5 --permission-prompt-tool=stdio",
        r"C:\Windows\system32\svchost.exe -k netsvcs",
    ];

    fn mail_state(p: &HearthPaths, probe: &Fake) -> Openness {
        let transcript = p.claude_projects_dir.join("demo").join(format!("{ID}.jsonl"));
        open_state(p, Provider::Anthropic, ID, &Check::Mail { transcript: Some(&transcript) }, probe, Utc::now())
    }

    #[test]
    fn an_idle_desktop_session_with_a_live_pid_file_and_no_id_on_any_command_line_is_open() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(tmp.path());
        desktop_entry(&p, 4242, ID);
        // Idle for ten minutes: neither the transcript nor any command line says open; the registry does.
        let idle = Fake { written: Ok(Some(Utc::now() - chrono::Duration::minutes(10))), ..fake(all_run, &DESKTOP_LINES) };
        let state = mail_state(&p, &idle);
        assert_eq!(state, Openness::Open(Busy { name: "Desk".into(), holder: Holder::Claude { pid: 4242 } }));
        assert!(!state.is_closed());
        // The woken turn's own claim reads the same signs and refuses too.
        let transcript = p.claude_projects_dir.join("x.jsonl");
        let check = Check::Mail { transcript: Some(&transcript) };
        let busy = claim_checked(&p, Provider::Anthropic, ID, &check, &idle, Utc::now()).unwrap_err();
        assert_eq!(busy.holder, Holder::Claude { pid: 4242 });
    }

    #[test]
    fn a_dead_pid_file_and_an_old_transcript_are_closed_and_each_live_sign_opens() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(tmp.path());
        desktop_entry(&p, 4242, ID);
        let old = Ok(Some(Utc::now() - chrono::Duration::minutes(10)));
        let dead = Fake { written: old.clone(), ..fake(|_| Some(false), &DESKTOP_LINES) };
        assert_eq!(mail_state(&p, &dead), Openness::Closed);
        // A running pid that started at another time is a reused pid: closed too.
        let reused = tempfile::tempdir().unwrap();
        let q = paths(reused.path());
        std::fs::create_dir_all(q.claude_sessions_dir()).unwrap();
        let entry = format!(r#"{{"pid":4242,"sessionId":"{ID}","procStart":"{}"}}"#, STARTED + 1);
        let file = q.claude_sessions_dir().join("4242.json");
        std::fs::write(&file, entry).unwrap();
        let alive = Fake { written: old.clone(), ..fake(all_run, &DESKTOP_LINES) };
        // Written just now, by a process the pid's (older) start cannot be: what procStart means is in doubt.
        assert!(matches!(mail_state(&q, &alive), Openness::Unknown(why) if why.contains("pid 4242")));
        // Written before the running process started: the pid was reused since.
        let before = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        std::fs::File::options().write(true).open(&file).unwrap().set_modified(before).unwrap();
        assert_eq!(mail_state(&q, &alive), Openness::Closed);

        let fresh = Fake { written: Ok(Some(Utc::now() - chrono::Duration::seconds(30))), ..fake(|_| Some(false), &[]) };
        assert!(matches!(mail_state(&p, &fresh), Openness::Open(Busy { holder: Holder::FreshTranscript, .. })));
        let resumed = format!(r"C:\bin\claude.exe --resume={ID} --verbose");
        let named = Fake { written: old.clone(), ..fake(|_| Some(false), &[resumed.as_str()]) };
        assert!(matches!(mail_state(&p, &named), Openness::Open(Busy { holder: Holder::CommandLine, .. })));
        let _held = try_lock(&p.hearth_state_dir, ID, (777, None)).unwrap();
        assert!(matches!(mail_state(&p, &dead), Openness::Open(Busy { holder: Holder::Hearth { pid: Some(777) }, .. })));
    }

    #[test]
    fn a_sign_that_cannot_be_read_leaves_the_session_unknown_never_closed() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(tmp.path());
        let old = Ok(Some(Utc::now() - chrono::Duration::minutes(10)));
        let quiet = || Fake { written: old.clone(), ..fake(|_| Some(false), &DESKTOP_LINES) };
        // No registry folder while a claude runs: the registry is somewhere this cannot see.
        assert!(matches!(mail_state(&p, &quiet()), Openness::Unknown(why) if why.contains("no Claude live registry")));
        let no_claude = Fake { written: old.clone(), ..fake(|_| Some(false), &DESKTOP_LINES[1..]) };
        assert_eq!(mail_state(&p, &no_claude), Openness::Closed, "no registry and no claude: nobody holds it");
        std::fs::create_dir_all(p.claude_sessions_dir()).unwrap();
        assert_eq!(mail_state(&p, &quiet()), Openness::Closed, "an empty registry: nobody holds it");

        let no_lines = Fake { lines: Err("no CIM".into()), ..quiet() };
        assert_eq!(mail_state(&p, &no_lines), Openness::Unknown("no CIM".into()));
        let no_stat = Fake { written: Err("stat failed".into()), ..quiet() };
        assert_eq!(mail_state(&p, &no_stat), Openness::Unknown("stat failed".into()));

        // A registry entry whose process cannot be asked about.
        desktop_entry(&p, 4242, ID);
        let blind = Fake { runs: |_| None, ..quiet() };
        assert!(matches!(mail_state(&p, &blind), Openness::Unknown(why) if why.contains("pid 4242")));
        // A half-written entry whose pid may still run.
        std::fs::write(p.claude_sessions_dir().join("5151.json"), r#"{"pid":5151,"sessionId":"#).unwrap();
        let other_runs = Fake { runs: |pid| Some(pid == 5151), ..quiet() };
        assert!(matches!(mail_state(&p, &other_runs), Openness::Unknown(why) if why.contains("5151.json")));
        assert!(claim_on(&p, Provider::Anthropic, |pid| Some(pid == 5151), &[]).is_err(), "a resume is refused too");
        // Gone with its process, the same file is no reason to wait.
        assert_eq!(mail_state(&p, &quiet()), Openness::Closed);

        // Hearth's lock folder cannot be made.
        let mut broken = paths(tmp.path());
        broken.hearth_state_dir = tmp.path().join("state-file");
        std::fs::write(&broken.hearth_state_dir, b"").unwrap();
        assert!(matches!(mail_state(&broken, &quiet()), Openness::Unknown(_)));
    }

    #[test]
    fn a_persons_resume_reads_neither_command_lines_nor_the_transcript() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(tmp.path());
        let blind = Fake { lines: Err("no CIM".into()), written: Err("no stat".into()), ..fake(all_run, &[]) };
        assert!(claim_checked(&p, Provider::Anthropic, ID, &Check::Resume, &blind, Utc::now()).is_ok());
    }

    #[test]
    fn a_refused_send_is_queued_for_claude_and_agy_only() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(tmp.path());
        assert!(deliver_to_inbox(&p, Provider::Anthropic, ID, "hearth", "please look at the diff", true));
        assert!(!deliver_to_inbox(&p, Provider::Groq, ID, "hearth", "hello", true), "API threads read no mailbox");
        assert!(!deliver_to_inbox(&p, Provider::Anthropic, ID, "hearth", &"x".repeat(MAX_BODY_CHARS + 1), true));
        assert!(deliver_to_inbox(&p, Provider::Anthropic, ID, "hearth", "from a shell", false));
        let db = HearthDb::open(&p).unwrap();
        let inbox = db.read_inbox(ID, false, false, Utc::now()).unwrap();
        assert_eq!(inbox.len(), 2);
        assert_eq!(inbox[0].body, "please look at the diff");
        assert!(inbox[0].from_person && inbox[0].from_session_id.is_none());
        assert!(!inbox[1].from_person && inbox[1].from_session_id == Some(shell_sender()), "an agent has a shell too");
        assert_eq!(inbox[0].repo.as_deref(), Some("hearth"));
    }
}
