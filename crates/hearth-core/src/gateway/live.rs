//! The gateway's real data source: this machine's descriptor without paths, the sessions of the allow-listed projects
//! and their conversations, Anvil's status read without side effects, and what each plan has left.

use super::changes::{Stamps, Thing};
use super::conversation::{self, shown};
use super::answers::GatewaySource;
use super::job_projects::JobProjects;
use super::secrets::hide;
use super::usage;
use crate::anvil::{Slot, SlotId, SlotState};
use crate::config::HearthConfig;
use crate::db::HearthDb;
use crate::engine::Snapshot;
use crate::machine::{self, MachineDescriptor, MachineProject, ProviderProbe};
use crate::model::{LiveStatus, QuestionPrompt, SessionRecord, SessionStatus, WorkspaceSnapshot};
use crate::paths::HearthPaths;
use crate::serve::{Service, StatusView};
use crate::HearthEngine;
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::{Arc, Mutex};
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
    crate::path_key::project_for_path(dir, projects).filter(|p| !p.private)
}

/// The project with that name, unless a private one has it too: a name alone does not tell which of them is meant.
fn allowed_by_name<'a>(name: &str, projects: &'a [MachineProject]) -> Option<&'a MachineProject> {
    let name = name.trim().to_lowercase();
    let mut same = projects.iter().filter(|p| p.display_name().to_lowercase() == name);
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

fn stamp_of(of: impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    of.hash(&mut h);
    h.finish()
}

/// A stamp for the list and one for each session the phone may see. A new message alone changes its own session's stamp,
/// not the list's.
fn session_stamps(sessions: &[SessionRecord], projects: &[MachineProject]) -> Stamps {
    let mut list = DefaultHasher::new();
    let mut stamps = Stamps::new();
    for s in sessions.iter().filter(|s| on_allow_list(s, projects)) {
        let row = (&s.id, title_of(s), &s.repo, s.status.human_label(), doing(s), s.pending_questions.len());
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

pub struct LiveSource {
    paths: HearthPaths,
    engine: HearthEngine,
    service: Arc<Mutex<Service>>,
    /// Opened once, on first use, and kept: no migration per request.
    db: Mutex<Option<HearthDb>>,
    probes: Arc<Mutex<ProbeCache>>,
    env_cache: Cache<Value>,
    /// The scan serve stored last; empty when there is none.
    stored: Cache<Arc<Option<WorkspaceSnapshot>>>,
    anvil_cache: Cache<Value>,
}

impl LiveSource {
    pub fn new(paths: HearthPaths, service: Arc<Mutex<Service>>) -> LiveSource {
        LiveSource {
            engine: HearthEngine::from_paths(paths.clone()),
            paths,
            service,
            db: Mutex::new(None),
            probes: Arc::new(Mutex::new(ProbeCache::default())),
            env_cache: Cache::default(),
            stored: Cache::default(),
            anvil_cache: Cache::default(),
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
        self.stored.get(SESSIONS_TTL, || Arc::new(self.with_db(|db| db.load_fast_snapshot(&self.paths).ok().flatten()).flatten()))
    }

    fn snapshot(&self) -> Snapshot {
        (*self.stored()).as_ref().map_or_else(empty_snapshot, |ws| self.engine.present(ws, 0.0, None))
    }

    /// Runs `f` on the stored sessions and the projects as the settings have them now: a project made private is gone
    /// from the next answer.
    fn with_sessions<R>(&self, f: impl FnOnce(&[SessionRecord], &[MachineProject]) -> R) -> R {
        let stored = self.stored();
        let sessions = (*stored).as_ref().map_or(&[][..], |ws| ws.all_sessions.as_slice());
        f(sessions, &HearthConfig::load(&self.paths).machine.projects)
    }

    fn status(&self) -> Option<StatusView> {
        self.service.lock().ok()?.read_status(chrono::Utc::now())
    }

    /// The live jobs with their places in line, and the folders they run in: taken together, so that no job is without
    /// its folder.
    fn live_jobs(&self) -> Option<(Vec<PlacedJob>, HashMap<SlotId, String>)> {
        let service = self.service.lock().ok()?;
        let jobs = service.live_jobs().map(|(slot, position)| (slot.clone(), position)).collect();
        Some((jobs, service.job_folders().ok()?))
    }

    /// The queue, and which of its jobs may be named. `None` when either cannot be read: without the folders a private
    /// job could be taken for another project's.
    fn queue(&self) -> Option<Value> {
        let (status, folders) = {
            let service = self.service.lock().ok()?;
            (service.read_status(Utc::now())?, service.job_folders().ok()?)
        };
        let projects = HearthConfig::load(&self.paths).machine.projects;
        Some(anvil_view(&status, &JobProjects::new(&projects, folders), Utc::now()))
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
}

struct Kept<T> {
    value: Option<(Instant, T)>,
    /// A value whose making began before this is not used, even when it is stored later.
    not_before: Option<Instant>,
}

impl<T> Default for Cache<T> {
    fn default() -> Self {
        Cache { kept: Mutex::new(Kept { value: None, not_before: None }) }
    }
}

impl<T: Clone> Cache<T> {
    /// The kept value while it is fresh, else a new one, made without the lock held.
    fn get(&self, ttl: Duration, build: impl FnOnce() -> T) -> T {
        {
            let kept = self.kept.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((began, v)) = kept.value.as_ref() {
                if began.elapsed() < ttl && kept.not_before.is_none_or(|t| *began >= t) {
                    return v.clone();
                }
            }
        }
        let began = Instant::now();
        let v = build();
        let mut kept = self.kept.lock().unwrap_or_else(|e| e.into_inner());
        if kept.value.as_ref().is_none_or(|(other, _)| *other <= began) {
            kept.value = Some((began, v.clone()));
        }
        v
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
        self.env_cache.get(ENV_TTL, || {
            let config = HearthConfig::load(&self.paths);
            let (probes, ready) = self.probe_result();
            let mut snapshot = self.snapshot();
            snapshot.sessions.retain(|s| is_allowed(s.cwd.as_deref(), &s.repo_name, &config.machine.projects));
            let d = machine::descriptor(&config, machine::local_os(), probes, &snapshot, self.status().as_ref());
            gateway_env(&d, ready)
        })
    }

    fn sessions(&self) -> Value {
        self.with_sessions(|all, projects| session_rows(all, projects, Utc::now()))
    }

    fn session(&self, id: &str, after: Option<u64>) -> Option<Value> {
        self.with_sessions(|all, projects| session_page(all, projects, id, after))
    }

    fn anvil(&self) -> Value {
        self.anvil_cache.get(ANVIL_TTL, || self.queue().unwrap_or_else(|| json!({"error": "anvil status unavailable"})))
    }

    fn usage(&self) -> Value {
        usage::plans(self.with_db(|db| usage::saved(db, &self.paths)).unwrap_or_default(), Utc::now())
    }

    /// Whatever is read after this is at least as new as the stamps: a phone that is told of a change must not get an
    /// older kept answer.
    fn stamps(&self) -> Stamps {
        self.anvil_cache.forget();
        self.stored.forget();
        self.with_sessions(|sessions, projects| {
            let mut stamps = session_stamps(sessions, projects);
            let queue = self.live_jobs().map(|(jobs, folders)| queue_stamp(&jobs, &JobProjects::new(projects, folders)));
            stamps.insert(Thing::Anvil, queue.unwrap_or_default());
            stamps
        })
    }
}
