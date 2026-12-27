//! The gateway's real data source: this machine's descriptor without paths, the sessions of the allow-listed projects
//! and their conversations, Anvil's status read without side effects, and what each plan has left.

use super::acts::{Act, Done};
use super::changes::{Stamps, Thing};
use super::conversation::{self, shown};
use super::answers::GatewaySource;
use super::job_projects::JobProjects;
use super::queue::QueueSource;
use super::secrets::hide;
use super::usage;
use crate::anvil::{Slot, SlotState};
use crate::config::HearthConfig;
use crate::db::HearthDb;
use crate::engine::Snapshot;
use crate::machine::{self, MachineDescriptor, MachineProject, ProviderProbe};
use crate::model::{LiveStatus, Provider, QuestionPrompt, SessionRecord, SessionStatus, WorkspaceSnapshot};
use crate::holder::{self, HeldLook, HeldNow, HeldTask};
use crate::ledger::Ledger;
use crate::paths::HearthPaths;
use crate::run_control::RunControl;
use crate::path_key::{canonical_path, is_within, path_parts};
use crate::run_mode::RunMode;
use crate::runner::{Ask, AskKind, AskReply, RunEvent, RunRequest};
use crate::serve::StatusView;
use crate::session_guard;
use crate::HearthEngine;
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::channel;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// The descriptor as the gateway shows it: no project path anywhere, and no word of a private project.
/// `probes_ready` false: the provider probes have not finished yet, so `providers` is empty and says so.
pub fn gateway_env(d: &MachineDescriptor, probes_ready: bool) -> Value {
    let projects: Vec<Value> = d
        .projects
        .iter()
        .filter(|p| !p.private)
        .map(|p| json!({"name": p.name, "spawn": p.spawn.label(), "private": false}))
        .collect();
    json!({
        "name": d.name,
        "os": {"family": d.os.family, "version": d.os.version},
        "hearth_version": d.hearth_version,
        "providers_state": if probes_ready { "ready" } else { "unknown" },
        "providers": d.providers.iter().map(|p| json!({
            "provider": p.provider, "installed": p.installed, "logged_in": p.logged_in, "version": p.version,
        })).collect::<Vec<_>>(),
        "projects": projects,
        "max_sessions": d.max_sessions,
        "sessions_running": d.sessions_running,
        "anvil": d.anvil.as_ref().map(|a| json!({"running": a.running, "queued": a.queued, "deferred": a.deferred})),
    })
}

/// The project a folder belongs to, unless that is private: by whole path components, never a string prefix, and the
/// longest project path wins (the shared matcher in `path_key`). A project with no path has no folders.
fn allowed_by_folder<'a>(dir: &Path, projects: &'a [MachineProject]) -> Option<&'a MachineProject> {
    crate::path_key::project_for_path(dir, projects).filter(|p| !p.private && !leads_into_a_private_one(dir, projects))
}

/// Whether the folder is really in a private project, by a link in its path or in the one the settings name.
fn leads_into_a_private_one(dir: &Path, projects: &[MachineProject]) -> bool {
    if projects.iter().all(|p| !p.private) {
        return false;
    }
    let dir = real_parts(dir);
    let real = projects.iter().filter(|p| !p.path.is_empty()).map(|p| (real_parts(Path::new(&p.path)), p.private));
    real.filter(|(root, _)| is_within(&dir, root)).max_by_key(|(root, private)| (root.len(), *private)).is_some_and(|(_, private)| private)
}

/// The folder a path leads to, looked up once a minute: every answer asks for those of all sessions.
fn real_parts(path: &Path) -> Arc<Vec<String>> {
    type Known = HashMap<PathBuf, (Instant, Arc<Vec<String>>)>;
    static KNOWN: LazyLock<Mutex<Known>> = LazyLock::new(Mutex::default);
    let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((at, parts)) = known.get(path) {
        if at.elapsed() < Duration::from_secs(60) {
            return Arc::clone(parts);
        }
    }
    if known.len() > 5_000 {
        known.clear();
    }
    let parts = Arc::new(path_parts(&canonical_path(path)));
    known.insert(path.to_path_buf(), (Instant::now(), Arc::clone(&parts)));
    parts
}

/// The project with that name, unless a private one has it too: a name alone does not tell which of them is meant.
fn allowed_by_name<'a>(name: &str, projects: &'a [MachineProject]) -> Option<&'a MachineProject> {
    let name = name.trim().to_lowercase();
    let folder = |p: &MachineProject| Path::new(&p.path).file_name().is_some_and(|n| n.to_string_lossy().to_lowercase() == name);
    let mut same = projects.iter().filter(|p| p.display_name().to_lowercase() == name || (p.private && folder(p)));
    let first = same.next().filter(|p| !p.private)?;
    same.all(|p| !p.private).then_some(first)
}

/// Whether a session in `folder` belongs to a project that is not private: by name only when it has no folder.
fn is_allowed(folder: Option<&Path>, name: &str, projects: &[MachineProject]) -> bool {
    match folder {
        Some(dir) => allowed_by_folder(dir, projects).is_some(),
        None => allowed_by_name(name, projects).is_some(),
    }
}

fn on_allow_list(s: &SessionRecord, projects: &[MachineProject]) -> bool {
    is_allowed(s.cwd.as_deref(), &s.repo, projects)
}

/// The title the desktop app shows. It can be the first message; the phone may read that anyway.
fn title_of(s: &SessionRecord) -> String {
    shown(&s.display_title(), 72).0
}

fn is_working(s: &SessionRecord) -> bool {
    let busy = s.live.as_ref().is_some_and(|l| l.status == LiveStatus::Busy);
    busy || matches!(s.status, SessionStatus::Answering | SessionStatus::ToolUse(_))
}

/// Whether a session's last turn has ended (not merely quiet in the middle of a build or tool call).
/// Without a live registry entry, a session whose last recorded step is `"user"` or `"tool"` may still be running a
/// slow command rather than finished.
fn turn_ended(s: &SessionRecord) -> bool {
    let waiting = !s.pending_questions.is_empty() || matches!(s.status, SessionStatus::Waiting);
    !is_working(s) && !waiting && (s.live.is_some() || !matches!(s.last_role.as_str(), "user" | "tool"))
}

/// The short line the desktop app shows for what a session does now; `None` when it does nothing.
fn doing(s: &SessionRecord) -> Option<String> {
    if !s.pending_questions.is_empty() || matches!(s.status, SessionStatus::Waiting) {
        return Some("Waiting for your answer".into());
    }
    is_working(s).then(|| s.work.doing.as_deref().map_or_else(|| "Thinking".to_string(), hide))
}

/// Title, project, provider, state, what it does now, whether a question waits, last activity. Never a message or a
/// path. Only sessions of allow-listed projects (an empty list means none).
pub fn session_rows(sessions: &[SessionRecord], projects: &[MachineProject], now: DateTime<Utc>) -> Value {
    let rows: Vec<Value> = sessions
        .iter()
        .filter(|s| on_allow_list(s, projects))
        .map(|s| {
            json!({
                "id": s.id,
                "title": title_of(s),
                "project": s.repo,
                "provider": s.provider.db_text(),
                "state": s.status.human_label(),
                "active": s.status.is_active(),
                "needs_you": matches!(s.status, SessionStatus::Waiting),
                "last_activity": s.updated_at.unwrap_or(now).to_rfc3339(),
                "doing": doing(s),
                "question": !s.pending_questions.is_empty(),
                "ended": turn_ended(s),
            })
        })
        .collect();
    json!({ "sessions": rows })
}

const MAX_QUESTIONS: usize = 4;
const MAX_OPTIONS: usize = 6;

fn questions(s: &SessionRecord) -> Vec<Value> {
    let options = |all: &[String]| all.iter().take(MAX_OPTIONS).map(|o| shown(o, 200).0).collect::<Vec<_>>();
    let one = |q: &QuestionPrompt| json!({"text": shown(&q.question, 1_000).0, "options": options(&q.options)});
    s.pending_questions.iter().take(MAX_QUESTIONS).map(one).collect()
}

/// One conversation. `None`: no such session, or one the phone may not see; the caller cannot tell which.
pub fn session_page(
    sessions: &[SessionRecord],
    projects: &[MachineProject],
    id: &str,
    after: Option<u64>,
) -> Option<Value> {
    let s = sessions.iter().find(|s| s.id == id).filter(|s| on_allow_list(s, projects))?;
    let mut v = json!({
        "id": s.id,
        "title": title_of(s),
        "project": s.repo,
        "provider": s.provider.db_text(),
        "state": s.status.human_label(),
        "doing": doing(s),
        "questions": questions(s),
        "items": [], "next": after, "more": false, "older": false, "fresh": false,
    });
    match s.source_path.as_deref().map(|p| conversation::read(p, s.provider, after)) {
        Some(Ok(page)) => {
            v["items"] = Value::Array(page.items);
            v["next"] = json!(page.next);
            v["more"] = json!(page.more);
            v["older"] = json!(page.older);
            v["fresh"] = json!(page.fresh);
        }
        Some(Err(_)) => v["note"] = json!("The conversation could not be read. Try again."),
        None => v["note"] = json!("The text of this conversation can only be read on the PC."),
    }
    Some(v)
}

/// What a run waits for, as the phone shows it. `whole`: nothing of it is hidden or cut, so it can be allowed from there.
fn ask_view(ask: &Ask) -> Value {
    let (detail, was_cut) = shown(&ask.detail, 4_000);
    let kind = match &ask.kind {
        AskKind::Permission => "permission",
        AskKind::Plan => "plan",
        AskKind::Questions(_) => "questions",
    };
    let questions: Vec<Value> = match &ask.kind {
        AskKind::Questions(all) => all
            .iter()
            .map(|q| {
                let options: Vec<Value> = q.options.iter().take(MAX_OPTIONS).map(|(label, means)| json!({"label": shown(label, 200).0, "means": shown(means, 300).0})).collect();
                json!({"text": shown(&q.question, 1_000).0, "options": options, "multi": q.multi})
            })
            .collect(),
        _ => Vec::new(),
    };
    let whole = !was_cut && detail == ask.detail && !ask.is_cut() && shown(&ask.wants, 300).0 == ask.wants;
    json!({"id": ask.id, "kind": kind, "wants": shown(&ask.wants, 300).0, "detail": detail, "whole": whole, "questions": questions})
}

fn stamp_of(of: impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    of.hash(&mut h);
    h.finish()
}

/// A stamp for the list and one for each session the phone may see. A new message alone changes its own session's stamp,
/// not the list's.
pub(super) fn session_stamps(sessions: &[SessionRecord], projects: &[MachineProject]) -> Stamps {
    let mut list = DefaultHasher::new();
    let mut stamps = Stamps::new();
    for s in sessions.iter().filter(|s| on_allow_list(s, projects)) {
        let row = (&s.id, title_of(s), &s.repo, s.status.human_label(), doing(s), s.pending_questions.len(), turn_ended(s));
        row.hash(&mut list);
        stamps.insert(Thing::Session(s.id.clone()), stamp_of((row, s.updated_at, s.turn_count, &s.last_message)));
    }
    stamps.insert(Thing::Sessions, list.finish());
    stamps
}

/// Live jobs shown at most; the counts beside them are of all.
const MAX_LIVE_JOBS: usize = 40;
const MAX_ENDED_JOBS: usize = 6;

/// A job and its place in line, if it waits.
type PlacedJob = (Slot, Option<usize>);

/// Another number whenever a job of an allowed project joined, started, moved in line or ended. A private job's own moves
/// and the agents' mail change nothing here: a phone must not learn from it when they happen.
pub(super) fn queue_stamp(jobs: &[PlacedJob], projects: &JobProjects) -> u64 {
    let named = jobs.iter().filter(|(job, _)| projects.of(job).is_some());
    stamp_of(named.map(|(job, position)| (job.id, job.state, position)).collect::<Vec<_>>())
}

/// Anvil's queue for the phone: who, which project (by its name in the settings), what kind and how long. Never the
/// command, a path or a process id. A job that may not be named keeps its place in the queue. It says `private` whether
/// its project is a private one or an unknown one: the difference would tell that a private project exists.
pub(super) fn anvil_view(s: &StatusView, projects: &JobProjects, now: DateTime<Utc>) -> Value {
    let last = |path: &str| -> String {
        let name = path.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or_default();
        name.chars().take(60).collect()
    };
    let row = |v: &crate::serve::SlotView| {
        let s = &v.slot;
        let project = projects.of(s);
        json!({
            "id": s.id,
            "state": s.state.as_str(),
            "position": v.position,
            "who": project.map(|_| last(&s.holder)).unwrap_or_default(),
            "project": project.map(|p| p.display_name()).unwrap_or_default(),
            "private": project.is_none(),
            "kind": s.kind.as_str(),
            "secs": crate::serve::HoldAge::of(s, now).held_secs,
            "expected": s.expected_secs,
            "tonight": v.deferred.is_some(),
        })
    };
    let (live, ended): (Vec<_>, Vec<_>) = s.slots.iter().partition(|v| v.slot.state.is_live());
    let mut live = live;
    live.sort_by_key(|v| (v.slot.state != SlotState::Running, v.position, v.slot.id));
    let jobs: Vec<Value> = live.into_iter().take(MAX_LIVE_JOBS).chain(ended.into_iter().take(MAX_ENDED_JOBS)).map(row).collect();
    json!({
        "running": s.summary.in_use.running,
        "queued": s.summary.queued,
        "free_cores": s.summary.free_cores,
        "free_ram_mb": s.summary.free_ram_mb,
        "jobs": jobs,
    })
}

/// How old the stored sessions an answer is made from may be.
const SESSIONS_TTL: Duration = Duration::from_secs(1);
/// While nothing is written to hearth.db the sessions are not read again before this: a waiting phone asks each second.
/// Not longer, as a session that is quiet for a while counts as idle without a word in it.
const SAME_FOR: Duration = Duration::from_secs(5);
/// The page counts on from what it got, so an old answer must not be much older than its own asking.
const ANVIL_TTL: Duration = Duration::from_secs(2);
/// Rebuilt this often (the probes inside are not: see [`PROBE_TTL`]).
const ENV_TTL: Duration = Duration::from_secs(10);
/// Provider probes run the providers' binaries (`--version`), so they are refreshed this rarely, off the request path.
const PROBE_TTL: Duration = Duration::from_secs(10 * 60);

fn empty_snapshot() -> Snapshot {
    Snapshot {
        sessions: Vec::new(),
        repos: Vec::new(),
        gallery: Vec::new(),
        claims: Vec::new(),
        build_lock: None,
        google_quota: Default::default(),
        stats: Default::default(),
    }
}

#[derive(Default)]
struct ProbeCache {
    value: Option<Vec<ProviderProbe>>,
    at: Option<Instant>,
    refreshing: bool,
}

/// The stored sessions as last read, what [`HearthDb::written`] said just before, and when that was.
struct LastRead {
    written: (i64, i64),
    at: Instant,
    sessions: Arc<Option<WorkspaceSnapshot>>,
}

pub struct LiveSource {
    paths: HearthPaths,
    engine: HearthEngine,
    queue: Box<dyn QueueSource>,
    /// Opened once, on first use, and kept: no migration per request.
    db: Mutex<Option<HearthDb>>,
    probes: Arc<Mutex<ProbeCache>>,
    env_cache: Cache<Value>,
    /// The scan serve stored last; empty when there is none.
    stored: Cache<Arc<Option<WorkspaceSnapshot>>>,
    read: Mutex<Option<LastRead>>,
    anvil_cache: Cache<Value>,
    held: Mutex<HeldLook>,
    /// Sessions whose turn a phone started a moment ago.
    starting: Mutex<HashSet<String>>,
    /// Sessions whose turn a phone stopped, and when.
    stopped: Mutex<HashMap<String, Instant>>,
}

/// A record that ends in the middle of a turn counts as work for this long (`infer_claude_status`).
const LOOKS_AT_WORK: Duration = Duration::from_secs(30);

/// How long a phone waits to hear that its turn began.
const BEGINS_WITHIN: Duration = Duration::from_secs(8);

impl LiveSource {
    pub fn new(paths: HearthPaths, queue: impl QueueSource + 'static) -> LiveSource {
        LiveSource {
            engine: HearthEngine::from_paths(paths.clone()),
            paths,
            queue: Box::new(queue),
            db: Mutex::new(None),
            probes: Arc::new(Mutex::new(ProbeCache::default())),
            env_cache: Cache::default(),
            stored: Cache::default(),
            read: Mutex::default(),
            anvil_cache: Cache::default(),
            held: Mutex::default(),
            starting: Mutex::default(),
            stopped: Mutex::default(),
        }
    }

    /// Runs `f` on the gateway's one database connection.
    fn with_db<R>(&self, f: impl FnOnce(&HearthDb) -> R) -> Option<R> {
        let mut slot = self.db.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() {
            *slot = HearthDb::open(&self.paths).ok();
        }
        slot.as_ref().map(f)
    }

    /// The scan serve already stored. No fallback to a full transcript walk: a request must stay cheap.
    fn stored(&self) -> Arc<Option<WorkspaceSnapshot>> {
        self.stored.get(SESSIONS_TTL, || self.with_db(|db| self.read_if_written(db)).unwrap_or_default())
    }

    fn read_if_written(&self, db: &HearthDb) -> Arc<Option<WorkspaceSnapshot>> {
        let mut last = self.read.lock().unwrap_or_else(PoisonError::into_inner);
        let (written, at) = (db.written(), Instant::now());
        if let Some(l) = last.as_ref().filter(|l| Some(l.written) == written && l.at.elapsed() < SAME_FOR) {
            return Arc::clone(&l.sessions);
        }
        let read = db.load_fast_snapshot(&self.paths);
        let whole = read.is_ok();
        let sessions = Arc::new(read.ok().flatten());
        *last = written.filter(|_| whole).map(|written| LastRead { written, at, sessions: Arc::clone(&sessions) });
        sessions
    }

    fn snapshot(&self) -> Snapshot {
        (*self.stored()).as_ref().map_or_else(empty_snapshot, |ws| self.engine.present(ws, 0.0, None))
    }

    /// Runs `f` on the stored sessions and the projects as the settings have them now: a project made private is gone
    /// from the next answer.
    fn with_sessions<R>(&self, f: impl FnOnce(&[SessionRecord], &[MachineProject]) -> R) -> R {
        let stored = self.stored();
        let sessions = (*stored).as_ref().map_or(&[][..], |ws| ws.all_sessions.as_slice());
        f(sessions, &HearthConfig::load(&self.paths).phone_projects())
    }

    /// The runs in programs of their own that go on now.
    fn held(&self) -> Vec<HeldNow> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner).now(&self.paths)
    }

    fn was_stopped(&self, id: &str) -> bool {
        let mut stopped = self.stopped.lock().unwrap_or_else(PoisonError::into_inner);
        stopped.retain(|_, at| at.elapsed() < LOOKS_AT_WORK);
        stopped.contains_key(id)
    }

    fn starting(&self) -> MutexGuard<'_, HashSet<String>> {
        self.starting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The session's next turn, with the model, effort and mode it has in Hearth. It never skips the checks, whatever the
    /// PC's own settings say: what it wants to do, it asks.
    fn start_turn(&self, s: &SessionRecord, text: String) -> Done {
        let not_started = |code| Err((code, "The PC could not start it. Look there.".to_string()));
        let probe = crate::mailbox::OncePerPass::new(&crate::mailbox::SystemSessionProbe);
        match session_guard::claim_checked(&self.paths, s.provider, &s.id, &session_guard::Check::Resume, &probe, Utc::now()) {
            // The run takes it again.
            Ok(lock) => drop(lock),
            Err(_) => {
                let waits = session_guard::deliver_to_inbox(&self.paths, s.provider, &s.id, &s.repo, &text, true);
                return if waits { Ok(Some("It is open in another app. Your message waits there for its next step.".into())) } else { Err((409, "It is in use on the PC.".into())) };
            }
        }
        // Only Claude asks before it acts when nobody sits at the PC.
        if s.provider != Provider::Anthropic {
            return Err((409, "From a phone, only Claude can begin a new turn for now.".into()));
        }
        let own = self.with_db(|db| {
            let runs = s.source_path.as_deref().and_then(crate::transcript_model_id);
            let listed = crate::saved_models(&self.paths.hearth_state_dir, s.provider);
            db.session_run_prefs_now(&s.id, runs.as_deref(), &listed).ok().flatten()
        });
        let own = own.flatten().unwrap_or_default();
        let request = RunRequest {
            provider: s.provider,
            session_id: Some(s.id.clone()),
            repo: s.repo.clone(),
            cwd: s.cwd.clone(),
            model: own.model,
            effort: own.effort,
            mode: if own.mode == RunMode::Plan { RunMode::Plan } else { RunMode::Default },
            tag: Some(crate::runner::PHONE_TAG.into()),
            prompt: text,
            skip_permissions: false,
            handoff_from: None,
        };
        let Ok(dir) = holder::new_held_dir(&self.paths) else { return not_started(503) };
        let task = HeldTask { request, answers: true, sent_at: Utc::now(), model_shown: None };
        let ledger = Ledger::new(self.paths.clone());
        let (tx, events) = channel();
        std::thread::spawn(move || holder::start_held(&ledger, &dir, task, tx, &RunControl::answering()));
        match events.recv_timeout(BEGINS_WITHIN) {
            Ok(RunEvent::Failed(_)) => not_started(409),
            // It goes on in its own program; nobody listens here.
            _ => Ok(None),
        }
    }

    fn act_on(&self, s: &SessionRecord, act: Act) -> Done {
        let run = self.held().into_iter().find(|r| r.session == s.id);
        let gone = || Err((409, "It no longer waits for this.".to_string()));
        match (act, run) {
            (Act::Stop, Some(run)) => {
                holder::stop(&run.dir);
                self.stopped.lock().unwrap_or_else(PoisonError::into_inner).insert(s.id.clone(), Instant::now());
                Ok(None)
            }
            (Act::Stop, None) => Err((409, "Nothing that Hearth started works there now.".into())),
            (Act::Answer { ask, reply }, Some(run)) => {
                let Some(asked) = run.asks.iter().find(|a| a.id == ask) else { return gone() };
                match (&asked.kind, &reply) {
                    (AskKind::Questions(all), AskReply::Answers(given)) if all.len() == given.len() => {}
                    (AskKind::Permission | AskKind::Plan, AskReply::Deny(_)) => {}
                    (AskKind::Permission | AskKind::Plan, AskReply::Allow) if ask_view(asked)["whole"] == true => {}
                    (AskKind::Permission | AskKind::Plan, AskReply::Allow) => {
                        return Err((409, "Not all of it can be shown here. Allow it on the PC.".into()));
                    }
                    _ => return Err((400, "This does not answer what it asks.".into())),
                }
                if holder::answer(&run.dir, &ask, &reply) { Ok(None) } else { gone() }
            }
            (Act::Answer { .. }, None) => gone(),
            (Act::Say(text), Some(run)) => {
                let mark = format!("phone-{:x}", Utc::now().timestamp_micros());
                match holder::say(&run.dir, &mark, &text) {
                    true => Ok(Some("It reads this at its next step.".into())),
                    false => Err((409, "It takes no message while it works. Send it when it has finished.".into())),
                }
            }
            (Act::Say(text), None) => {
                if !self.starting().insert(s.id.clone()) {
                    return Err((409, "Another message is on its way there.".into()));
                }
                let done = self.start_turn(s, text);
                self.starting().remove(&s.id);
                done
            }
        }
    }

    /// The queue, and which of its jobs may be named. `None` when either cannot be read: without the folders a private
    /// job could be taken for another project's.
    fn anvil_now(&self, projects: &[MachineProject]) -> Option<Value> {
        let queue = self.queue.queue(true)?;
        Some(anvil_view(&queue.status?, &JobProjects::new(projects, queue.folders.into_iter().collect()), Utc::now()))
    }

    /// What the probes found so far, and whether it is a result at all. A stale or missing result starts one refresh
    /// on a background thread; this call never waits for it and never holds the lock while probing.
    fn probe_result(&self) -> (Vec<ProviderProbe>, bool) {
        let (value, start) = {
            let mut c = self.probes.lock().unwrap_or_else(|e| e.into_inner());
            let stale = c.at.is_none_or(|at| at.elapsed() >= PROBE_TTL);
            let start = stale && !c.refreshing;
            if start {
                c.refreshing = true;
            }
            (c.value.clone(), start)
        };
        if start {
            let (cache, paths) = (Arc::clone(&self.probes), self.paths.clone());
            let spawned = std::thread::Builder::new().name("hearth-gateway-probe".into()).spawn(move || {
                let config = HearthConfig::load(&paths);
                let found = machine::probe_providers(&config, &paths);
                let mut c = cache.lock().unwrap_or_else(|e| e.into_inner());
                c.value = Some(found);
                c.at = Some(Instant::now());
                c.refreshing = false;
            });
            if spawned.is_err() {
                self.probes.lock().unwrap_or_else(|e| e.into_inner()).refreshing = false;
            }
        }
        match value {
            Some(v) => (v, true),
            None => (Vec::new(), false),
        }
    }
}

/// A value kept for a short time, with the moment its making began.
struct Cache<T> {
    kept: Mutex<Kept<T>>,
    /// Held by the one that makes a new value, so that all who ask meanwhile take that one.
    making: Mutex<()>,
}

struct Kept<T> {
    /// With what it was made for: the projects a phone may see, where that matters.
    value: Option<(Instant, String, T)>,
    /// A value whose making began before this is not used, even when it is stored later.
    not_before: Option<Instant>,
}

impl<T> Default for Cache<T> {
    fn default() -> Self {
        Cache { kept: Mutex::new(Kept { value: None, not_before: None }), making: Mutex::default() }
    }
}

impl<T: Clone> Cache<T> {
    /// The kept value while it is fresh, else a new one.
    fn get(&self, ttl: Duration, build: impl FnOnce() -> T) -> T {
        self.get_for("", ttl, build)
    }

    /// Like [`get`](Self::get), and never one that was made for something else.
    fn get_for(&self, what: &str, ttl: Duration, build: impl FnOnce() -> T) -> T {
        if let Some(v) = self.fresh(what, ttl) {
            return v;
        }
        let _one = self.making.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(v) = self.fresh(what, ttl) {
            return v;
        }
        let began = Instant::now();
        let v = build();
        self.kept.lock().unwrap_or_else(|e| e.into_inner()).value = Some((began, what.to_string(), v.clone()));
        v
    }

    fn fresh(&self, what: &str, ttl: Duration) -> Option<T> {
        let kept = self.kept.lock().unwrap_or_else(|e| e.into_inner());
        let (began, of, v) = kept.value.as_ref()?;
        (of == what && began.elapsed() < ttl && kept.not_before.is_none_or(|t| *began >= t)).then(|| v.clone())
    }

    fn forget(&self) {
        self.kept.lock().unwrap_or_else(|e| e.into_inner()).not_before = Some(Instant::now());
    }
}

impl GatewaySource for LiveSource {
    fn machine_name(&self) -> String {
        HearthConfig::load(&self.paths).machine.effective_name()
    }

    fn env(&self) -> Value {
        let mut config = HearthConfig::load(&self.paths);
        config.machine.projects = config.phone_projects();
        let seen = serde_json::to_string(&config.machine.projects).unwrap_or_default();
        self.env_cache.get_for(&seen, ENV_TTL, || {
            let (probes, ready) = self.probe_result();
            let mut snapshot = self.snapshot();
            snapshot.sessions.retain(|s| is_allowed(s.cwd.as_deref(), &s.repo_name, &config.machine.projects));
            let status = self.queue.queue(true).and_then(|q| q.status);
            let d = machine::descriptor(&config, machine::local_os(), probes, &snapshot, status.as_ref());
            gateway_env(&d, ready)
        })
    }

    fn sessions(&self) -> Value {
        let mut v = self.with_sessions(|all, projects| session_rows(all, projects, Utc::now()));
        let held = self.held();
        for row in v["sessions"].as_array_mut().into_iter().flatten() {
            let Some(run) = held.iter().find(|r| row["id"] == r.session.as_str()) else {
                if row["id"].as_str().is_some_and(|id| self.was_stopped(id)) {
                    row["doing"] = Value::Null;
                    row["ended"] = json!(false);
                }
                continue;
            };
            row["active"] = json!(true);
            row["ended"] = json!(false);
            if !run.asks.is_empty() {
                (row["needs_you"], row["doing"]) = (json!(true), json!("Waiting for your answer"));
            } else if row["doing"].is_null() {
                row["doing"] = json!("Thinking");
            }
        }
        v
    }

    fn session(&self, id: &str, after: Option<u64>) -> Option<Value> {
        let mut v = self.with_sessions(|all, projects| session_page(all, projects, id, after))?;
        let run = self.held().into_iter().find(|r| r.session == id);
        v["runs_here"] = json!(run.is_some());
        if let Some(run) = run {
            if let Some(ask) = run.asks.first() {
                v["ask"] = ask_view(ask);
                v["questions"] = json!([]);
            } else if v["doing"].is_null() {
                v["doing"] = json!("Thinking");
            }
        } else if self.was_stopped(id) {
            v["doing"] = Value::Null;
        }
        Some(v)
    }

    fn act(&self, id: &str, act: Act) -> Done {
        let found = self.with_sessions(|all, projects| all.iter().find(|s| s.id == id).filter(|s| on_allow_list(s, projects)).cloned());
        let s = found.ok_or((404, "not found".to_string()))?;
        self.act_on(&s, act)
    }

    fn anvil(&self) -> Value {
        let projects = HearthConfig::load(&self.paths).phone_projects();
        let seen = serde_json::to_string(&projects).unwrap_or_default();
        self.anvil_cache.get_for(&seen, ANVIL_TTL, || self.anvil_now(&projects).unwrap_or_else(|| json!({"error": "anvil status unavailable"})))
    }

    fn usage(&self) -> Value {
        usage::plans(self.with_db(|db| usage::saved(db, &self.paths)).unwrap_or_default(), Utc::now())
    }

    /// Whatever is read after this is at least as new as the stamps: a phone that is told of a change must not get an
    /// older kept answer.
    fn stamps(&self) -> Stamps {
        self.anvil_cache.forget();
        self.stored.forget();
        let held = self.held();
        self.with_sessions(|sessions, projects| {
            let mut stamps = session_stamps(sessions, projects);
            for run in &held {
                let of = stamp_of((&run.session, run.asks.iter().map(|a| &a.id).collect::<Vec<_>>()));
                // Only one that the phone may see is in there.
                if let Some(own) = stamps.get_mut(&Thing::Session(run.session.clone())) {
                    *own ^= of;
                    *stamps.entry(Thing::Sessions).or_default() ^= of;
                }
            }
            // A queue that cannot be read has no stamp. Once it can be read again it counts as changed.
            if let Some(queue) = self.queue.queue(false) {
                stamps.insert(Thing::Anvil, queue_stamp(&queue.live, &JobProjects::new(projects, queue.folders.into_iter().collect())));
            }
            stamps
        })
    }
}
