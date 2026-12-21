//! The gateway's real data source: this machine's descriptor without paths, a metadata-only session list for the
//! allow-listed projects, and Anvil's status read without side effects.

use super::http::GatewaySource;
use crate::anvil::SlotState;
use crate::config::HearthConfig;
use crate::engine::{Session, Snapshot};
use crate::db::HearthDb;
use crate::machine::{self, MachineDescriptor, MachineProject, ProviderProbe};
use crate::model::SessionStatus;
use crate::paths::HearthPaths;
use crate::serve::Service;
use crate::HearthEngine;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The descriptor as the gateway shows it: no project path anywhere.
/// `probes_ready` false: the provider probes have not finished yet, so `providers` is empty and says so.
pub fn gateway_env(d: &MachineDescriptor, probes_ready: bool) -> Value {
    let projects: Vec<Value> =
        d.projects.iter().map(|p| json!({"name": p.name, "spawn": p.spawn.label(), "private": p.private})).collect();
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

/// The project a session belongs to, if any: by working folder (whole path components, never a string prefix; the
/// longest project path wins; the shared matcher in `path_key`), and by name only when the session has no folder at
/// all. Projects with no path never match a folder.
fn project_of<'a>(s: &Session, projects: &'a [MachineProject]) -> Option<&'a MachineProject> {
    match s.cwd.as_deref().or(s.repo_root.as_deref()) {
        Some(dir) => crate::path_key::project_for_path(dir, projects),
        None => projects.iter().find(|p| s.repo_name.eq_ignore_ascii_case(&p.display_name())),
    }
}

/// Listed only when it belongs to a project that is not private.
fn on_allow_list(s: &Session, projects: &[MachineProject]) -> bool {
    project_of(s, projects).is_some_and(|p| !p.private)
}

/// Metadata only: title, project, provider, state, needs-you, last activity. Never a transcript, a last message or a
/// path. Only sessions of allow-listed projects (an empty list means none). The title is the user's own custom title
/// when there is one, else "(untitled)": the parsers fall back to the first user message, which is transcript text,
/// and a title carries no mark of where it came from.
pub fn session_rows(snap: &Snapshot, projects: &[MachineProject], titles: &HashMap<String, String>) -> Value {
    let rows: Vec<Value> = snap
        .sessions
        .iter()
        .filter(|s| on_allow_list(s, projects))
        .map(|s| {
            json!({
                "id": s.id.chars().take(8).collect::<String>(),
                "title": titles.get(&s.id).cloned().unwrap_or_else(|| "(untitled)".to_string()),
                "project": s.repo_name,
                "provider": s.provider.db_text(),
                "state": s.status.human_label(),
                "active": s.status.is_active(),
                "needs_you": matches!(s.status, SessionStatus::Waiting),
                "last_activity": s.updated_at.to_rfc3339(),
            })
        })
        .collect();
    json!({ "sessions": rows })
}

/// Live jobs shown at most; the counts beside them are of all.
const MAX_LIVE_JOBS: usize = 40;
const MAX_ENDED_JOBS: usize = 6;

/// Anvil's queue for the phone: who, which project (its folder's name), what kind and how long. Never the command, a path
/// or a process id.
pub fn anvil_view(s: &crate::serve::StatusView, now: chrono::DateTime<chrono::Utc>) -> Value {
    let row = |v: &crate::serve::SlotView| {
        let s = &v.slot;
        json!({
            "id": s.id,
            "state": s.state.as_str(),
            "position": v.position,
            "who": s.holder.rsplit(['/', '\\']).next().unwrap_or_default().chars().take(60).collect::<String>(),
            "project": s.repo.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or_default().chars().take(60).collect::<String>(),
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

const TTL: Duration = Duration::from_secs(5);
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
    env_cache: Mutex<Option<(Instant, Value)>>,
    sessions_cache: Mutex<Option<(Instant, Value)>>,
    anvil_cache: Mutex<Option<(Instant, Value)>>,
}

impl LiveSource {
    pub fn new(paths: HearthPaths, service: Arc<Mutex<Service>>) -> LiveSource {
        LiveSource {
            engine: HearthEngine::from_paths(paths.clone()),
            paths,
            service,
            db: Mutex::new(None),
            probes: Arc::new(Mutex::new(ProbeCache::default())),
            env_cache: Mutex::new(None),
            sessions_cache: Mutex::new(None),
            anvil_cache: Mutex::new(None),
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
    fn snapshot(&self) -> Snapshot {
        let started = Instant::now();
        self.with_db(|db| db.load_fast_snapshot(&self.paths).ok().flatten())
            .flatten()
            .map(|ws| self.engine.present(&ws, started.elapsed().as_secs_f64() * 1000.0, None))
            .unwrap_or_else(empty_snapshot)
    }

    fn status(&self) -> Option<crate::serve::StatusView> {
        self.service.lock().ok()?.read_status(chrono::Utc::now())
    }

    fn custom_titles(&self) -> HashMap<String, String> {
        self.with_db(|db| {
            db.load_user_session_prefs()
                .into_iter()
                .filter_map(|(id, p)| p.custom_title.map(|t| (id, t.chars().take(72).collect())))
                .collect()
        })
        .unwrap_or_default()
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

/// A fresh cached value, or one built without the cache lock held.
fn cached(slot: &Mutex<Option<(Instant, Value)>>, ttl: Duration, build: impl FnOnce() -> Value) -> Value {
    if let Some((at, v)) = slot.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        if at.elapsed() < ttl {
            return v.clone();
        }
    }
    let v = build();
    *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), v.clone()));
    v
}

impl GatewaySource for LiveSource {
    fn machine_name(&self) -> String {
        HearthConfig::load(&self.paths).machine.effective_name()
    }

    fn env(&self) -> Value {
        cached(&self.env_cache, ENV_TTL, || {
            let config = HearthConfig::load(&self.paths);
            let (probes, ready) = self.probe_result();
            let d = machine::descriptor(&config, machine::local_os(), probes, &self.snapshot(), self.status().as_ref());
            gateway_env(&d, ready)
        })
    }

    fn sessions(&self) -> Value {
        cached(&self.sessions_cache, TTL, || {
            let config = HearthConfig::load(&self.paths);
            session_rows(&self.snapshot(), &config.machine.projects, &self.custom_titles())
        })
    }

    fn anvil(&self) -> Value {
        cached(&self.anvil_cache, ANVIL_TTL, || match self.status() {
            Some(s) => anvil_view(&s, chrono::Utc::now()),
            None => json!({"error": "anvil status unavailable"}),
        })
    }
}
