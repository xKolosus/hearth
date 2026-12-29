//! What the gateway answers. Reading: `GET /env`, `/sessions`, `/session`, `/changes`, `/anvil`, `/usage`, `/models` and
//! `/addresses`, each behind a device token, and `POST /pair` (code in the JSON body) to trade a one-time code for that
//! token. What `is_act` names is in `acts`; nothing else here can change state on the machine other than the gateway's own
//! rows in hearth.db. `POST /worktree/plan` only looks, but only for a phone that may also bring the work in.

use super::acts::{self, is_act, Act, Acts, Done, DoneWith, Landable, NewSession};
use super::addresses::to_tell;
use super::changes::{ChangeBoard, Look, Stamps, Thing, LONGEST_WAIT};
use super::http::Request;
use super::limits::{Gate, Guest, Origin};
use super::secrets::hide_all;
use super::log::LogRec;
use super::store::{Caller, Level, Store};
use super::wrong_codes::WrongCodes;
use serde_json::{json, Value};
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::net::SocketAddr;
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Wrong tries allowed on one open code, and from one address in a minute.
pub const MAX_PAIR_FAILURES: usize = 5;
/// A phone's waiting requests are logged once in this time.
const WAITS_LOG_EVERY: Duration = Duration::from_secs(10 * 60);
/// Log entries that wait to be written. Past it, new ones are dropped: a busy log holds up nobody.
const LOG_QUEUE: usize = 64;
/// The longest pairing code that is looked at.
const MAX_CODE: usize = 64;
/// The longest session id that is looked up.
const MAX_ID: usize = 200;

/// What the gateway may show. Each answer is built field by field by the implementor; only `session` may carry
/// conversation text, and none may carry a path. Secrets are hidden once more in every answer before it leaves.
pub trait GatewaySource: Send + Sync {
    fn machine_name(&self) -> String;
    fn env(&self) -> Value;
    fn sessions(&self) -> Value;
    /// One conversation from a cursor on. `None` when there is none or it is not for the phone.
    fn session(&self, id: &str, after: Option<u64>) -> Option<Value>;
    /// Like [`GatewaySource::session`], including redacted `"thought"` items only when the caller asks (`?thoughts=1`).
    fn session_with_thoughts(&self, id: &str, after: Option<u64>, _thoughts: bool) -> Option<Value> {
        self.session(id, after)
    }
    fn anvil(&self) -> Value;
    fn usage(&self) -> Value;
    fn stamps(&self) -> Stamps;
    /// Allowed projects with their default branch, main dirty count, and worktrees (never local paths).
    fn projects(&self) -> Value {
        json!({ "projects": [] })
    }
    /// Changed files (and optional bounded unified patch for one relative file) of one allowed session.
    fn diff(&self, _id: &str, _file: Option<&str>) -> Option<Value> {
        None
    }
    /// Lists one directory inside an allowed project (never absolute paths or private subfolders).
    fn project_files(&self, _project: &str, _path: &str) -> Option<Value> {
        None
    }
    /// Bounded read-only preview of one repo-relative file inside an allowed project.
    fn project_file(&self, _project: &str, _path: &str) -> Option<Value> {
        None
    }
    /// Changed files (and optional bounded patch) of an allowed project's main checkout.
    fn project_diff(&self, _project: &str, _file: Option<&str>) -> Option<Value> {
        None
    }
    /// Each provider's models as it last listed them, and which of them a phone may begin a session with.
    fn models(&self) -> Value {
        json!({ "providers": [] })
    }
    /// Begins a conversation in an allowed project. It asks before it acts, whatever the phone or the PC's settings say.
    fn new_session(&self, _project: &str, _wanted: NewSession) -> DoneWith {
        Err((404, "not found".into()))
    }
    /// What bringing a worktree's branch into the main branch would do. Changes nothing.
    fn plan_worktree(&self, _project: &str, _branch: &str) -> DoneWith {
        Err((404, "not found".into()))
    }
    /// Brings it in, if both branches are still where the phone saw them.
    fn land_worktree(&self, _project: &str, _wanted: Landable) -> DoneWith {
        Err((404, "not found".into()))
    }
    /// Safely removes a clean, merged Hearth-owned worktree of an allowed project (never forced).
    fn clean_worktree(&self, _project: &str, _branch: &str) -> Done {
        Err((404, "not found".into()))
    }
    /// Carries out what a phone that may do so wants of a session. A session that is not for the phone is not found.
    fn act(&self, _id: &str, _act: Act) -> Done {
        Err((404, "not found".into()))
    }
}

type Answer = (u16, Value);

/// An answer, and what the log keeps of it.
pub struct Reply {
    pub code: u16,
    pub body: Value,
    log: Option<LogRec>,
}

impl From<Answer> for Reply {
    fn from((code, body): Answer) -> Reply {
        Reply { code, body, log: None }
    }
}

impl Reply {
    fn logged(mut self, phone: &str, asked: &str) -> Reply {
        self.log = Some(LogRec { at: now_secs(), phone: phone.into(), asked: asked.into(), status: self.code, times: 1 });
        self
    }
}

type Addresses = Arc<Mutex<Vec<SocketAddr>>>;

pub struct Gateway {
    pub(super) store: Arc<Store>,
    source: Arc<dyn GatewaySource>,
    wrong_codes: Mutex<WrongCodes>,
    /// When each phone's waiting was last logged, by its key.
    waits_logged: Mutex<HashMap<String, Instant>>,
    pub(super) gate: Arc<Gate>,
    changes: Arc<ChangeBoard>,
    look: Look,
    /// Where a phone reaches this PC now.
    addresses: Addresses,
    log: SyncSender<LogRec>,
    acts: Acts,
}

/// Writes the log on a thread of its own, which ends with the gateway. A log that cannot be written stops nobody from
/// reading.
fn start_log(store: Arc<Store>) -> SyncSender<LogRec> {
    let (log, entries) = sync_channel::<LogRec>(LOG_QUEUE);
    let _ = std::thread::Builder::new().name("hearth-gateway-log".into()).spawn(move || {
        for entry in entries {
            let _ = store.write_log(&entry);
        }
    });
    log
}

fn now_secs() -> i64 {
    chrono::Utc::now().timestamp()
}

fn error(code: u16, what: &str) -> Answer {
    (code, json!({ "error": what }))
}

fn unauthorized() -> Answer {
    error(401, "unauthorized")
}

fn not_found() -> Answer {
    error(404, "not found")
}

/// The answer to any code that does not work, one that was not even looked at included: a second answer would tell a
/// guesser how far a guess got.
fn wrong_code() -> Answer {
    error(403, "code not valid")
}

fn unavailable() -> Answer {
    error(503, "unavailable")
}

fn may_act(caller: &Caller, req: &Request) -> bool {
    caller.level == Level::Full && req.encrypted
}

impl Gateway {
    pub fn new(store: Store, source: Arc<dyn GatewaySource>) -> Arc<Gateway> {
        // Which run of Hearth a mark belongs to. It guards nothing, so the clock is enough.
        let run = format!("{:x}", chrono::Utc::now().timestamp_micros());
        let store = Arc::new(store);
        let addresses = Addresses::default();
        let look: Look = {
            let (source, addresses) = (Arc::clone(&source), Arc::clone(&addresses));
            Arc::new(move || {
                let mut stamps = source.stamps();
                let now = addresses.lock().unwrap_or_else(PoisonError::into_inner);
                if !now.is_empty() {
                    let mut h = DefaultHasher::new();
                    now.hash(&mut h);
                    stamps.insert(Thing::Addresses, h.finish());
                }
                stamps
            })
        };
        Arc::new(Gateway {
            log: start_log(Arc::clone(&store)),
            store,
            source,
            wrong_codes: Mutex::default(),
            waits_logged: Mutex::default(),
            gate: Arc::default(),
            changes: Arc::new(ChangeBoard::new(run)),
            look,
            addresses,
            acts: Acts::default(),
        })
    }

    /// What phones are told of where this PC can be reached: they learn a new address over the one they know.
    pub(super) fn set_addresses(&self, listens: &[SocketAddr]) {
        *self.addresses.lock().unwrap_or_else(PoisonError::into_inner) = to_tell(listens);
    }

    /// The whole policy, apart from the socket.
    pub fn respond(&self, guest: &mut Guest, req: &Request) -> Reply {
        let path = req.path.as_str();
        let allowed = match path {
            "/env" | "/sessions" | "/session" | "/changes" | "/anvil" | "/usage" | "/addresses" | "/projects" | "/diff"
            | "/project/files" | "/project/file" | "/project/diff" | "/models" => "GET",
            "/pair" | "/worktree/plan" => "POST",
            _ if is_act(path) => "POST",
            _ => return not_found().into(),
        };
        if req.method != allowed {
            return (405, json!({"error": "method not allowed", "allow": allowed})).into();
        }
        if path == "/pair" {
            return self.pair(guest.from, req);
        }
        let caller = match self.caller(req) {
            Ok(c) => c,
            Err(refused) => return refused.into(),
        };
        if is_act(path) {
            return self.act(guest, &caller, req);
        }
        if path == "/worktree/plan" {
            return self.plan_worktree(guest, &caller, req);
        }
        let (code, body) = self.answer(guest, &caller, req);
        let reply = Reply::from((code, hide_all(body)));
        match self.asked(&caller, req, code) {
            Some(asked) => reply.logged(&caller.device, &asked),
            None => reply,
        }
    }

    /// Hands over what the log keeps of an answer that was sent. It never waits: while the log is busy for long, entries are
    /// dropped.
    pub fn note(&self, reply: Reply) {
        if let Some(r) = reply.log {
            let _ = self.log.try_send(r);
        }
    }

    fn answer(&self, guest: &mut Guest, caller: &Caller, req: &Request) -> Answer {
        if !guest.is_phone(&caller.key) {
            return error(429, "too many requests at once");
        }
        match req.path.as_str() {
            "/env" => (200, self.source.env()),
            "/sessions" => (200, self.source.sessions()),
            "/session" => self.session(caller, req),
            "/changes" => self.changes(guest, caller, req),
            "/usage" => (200, self.source.usage()),
            "/models" => (200, self.source.models()),
            "/projects" => (200, self.source.projects()),
            "/diff" => self.diff(req),
            "/project/files" => self.project_files(req),
            "/project/file" => self.project_file(req),
            "/project/diff" => self.project_diff(req),
            "/addresses" => (200, json!({"addresses": *self.addresses.lock().unwrap_or_else(PoisonError::into_inner)})),
            _ => (200, self.source.anvil()),
        }
    }

    fn act(&self, guest: &mut Guest, caller: &Caller, req: &Request) -> Reply {
        if !guest.is_phone(&caller.key) {
            return error(429, "too many requests at once").into();
        }
        let mut of = String::new();
        // An id is a phone's own words until a session or project was found by it.
        let mut found = |id: &str, missing: bool| {
            if !missing {
                of = format!(" {id}");
            }
        };
        let (code, body) = match req.path.as_str() {
            "/session/new" => self.acts.take_json(caller, req, acts::read_new_session, |id, wanted| {
                let done = self.source.new_session(id, wanted);
                found(id, matches!(done, Err((404, _))));
                done
            }),
            "/worktree/land" => self.acts.take_json(caller, req, acts::read_landable, |id, wanted| {
                let done = self.source.land_worktree(id, wanted);
                found(id, matches!(done, Err((404, _))));
                done
            }),
            _ => self.acts.take(caller, req, |id, act| {
                let done = match act {
                    Act::CleanWorktree { branch } => self.source.clean_worktree(id, &branch),
                    other => self.source.act(id, other),
                };
                found(id, matches!(done, Err((404, _))));
                done
            }),
        };
        Reply::from((code, hide_all(body))).logged(&caller.device, &format!("{}{of}", req.path))
    }

    /// What bringing a branch in would do. It asks for the same right as doing it, and needs no mark: nothing changes.
    fn plan_worktree(&self, guest: &mut Guest, caller: &Caller, req: &Request) -> Reply {
        if !guest.is_phone(&caller.key) {
            return error(429, "too many requests at once").into();
        }
        let mut asked = req.path.clone();
        let answer = match acts::refused(caller, req) {
            Some(refused) => refused,
            None => match acts::read_plan(req) {
                Err(refused) => refused,
                Ok((project, branch)) => {
                    let done = self.source.plan_worktree(&project, &branch);
                    if !matches!(done, Err((404, _))) {
                        asked = format!("{asked} {project}");
                    }
                    done.map_or_else(|(code, why)| error(code, &why), |v| (200, v))
                }
            },
        };
        Reply::from((answer.0, hide_all(answer.1))).logged(&caller.device, &asked)
    }

    fn caller(&self, req: &Request) -> Result<Caller, Answer> {
        let token = req.bearer().filter(|t| !t.is_empty()).ok_or_else(unauthorized)?;
        self.store.caller(&token, now_secs()).map_err(|_| unavailable())?.ok_or_else(unauthorized)
    }

    fn session(&self, caller: &Caller, req: &Request) -> Answer {
        let after = match req.query("after").filter(|a| !a.is_empty()).map(|a| a.parse::<u64>()) {
            None => None,
            Some(Ok(n)) => Some(n),
            Some(Err(_)) => return error(400, "after is not a cursor"),
        };
        let thoughts = req.query("thoughts").as_deref() == Some("1");
        let id = req.query("id").filter(|id| !id.is_empty() && id.len() <= MAX_ID);
        id.and_then(|id| self.source.session_with_thoughts(&id, after, thoughts)).map_or_else(not_found, |mut v| {
            // What this phone may do with it; the PC can change that at any time.
            v["may_act"] = json!(may_act(caller, req));
            (200, v)
        })
    }

    fn diff(&self, req: &Request) -> Answer {
        let Some(id) = req.query("id").filter(|id| !id.is_empty() && id.len() <= MAX_ID) else {
            return not_found();
        };
        let file = match req.query("file").filter(|f| !f.is_empty()) {
            None => None,
            Some(f) if is_safe_rel_path(&f) => Some(f),
            Some(_) => return error(400, "file must be a relative path inside the project"),
        };
        self.source.diff(&id, file.as_deref()).map_or_else(not_found, |v| (200, v))
    }

    fn project_files(&self, req: &Request) -> Answer {
        let Some(project) = req.query("project").filter(|p| !p.is_empty() && p.len() <= MAX_ID) else {
            return not_found();
        };
        let path = match req.query("path").filter(|p| !p.is_empty()) {
            None => String::new(),
            Some(p) if is_safe_rel_path(&p) => p,
            Some(_) => return error(400, "path must stay inside the project"),
        };
        self.source.project_files(&project, &path).map_or_else(not_found, |v| (200, v))
    }

    fn project_file(&self, req: &Request) -> Answer {
        let Some(project) = req.query("project").filter(|p| !p.is_empty() && p.len() <= MAX_ID) else {
            return not_found();
        };
        let Some(path) = req.query("path").filter(|p| !p.is_empty()) else {
            return error(400, "which file");
        };
        if !is_safe_rel_path(&path) {
            return error(400, "path must stay inside the project");
        }
        self.source.project_file(&project, &path).map_or_else(not_found, |v| (200, v))
    }

    fn project_diff(&self, req: &Request) -> Answer {
        let Some(project) = req.query("project").filter(|p| !p.is_empty() && p.len() <= MAX_ID) else {
            return not_found();
        };
        let file = match req.query("file").filter(|f| !f.is_empty()) {
            None => None,
            Some(f) if is_safe_rel_path(&f) => Some(f),
            Some(_) => return error(400, "file must be a relative path inside the project"),
        };
        self.source.project_diff(&project, file.as_deref()).map_or_else(not_found, |v| (200, v))
    }

    fn changes(&self, guest: &mut Guest, caller: &Caller, req: &Request) -> Answer {
        if !guest.waits() {
            return error(429, "too many requests are waiting");
        }
        let ended = || match self.store.is_paired(&caller.key) {
            _ if !guest.may_wait_on() => Some(error(429, "a newer request waits in this one's place")),
            Ok(true) => None,
            Ok(false) => Some(unauthorized()),
            Err(_) => Some(unavailable()),
        };
        let until = Instant::now() + LONGEST_WAIT;
        match self.changes.wait(req.query("since").as_deref(), until, &self.look, ended) {
            // The PC may have changed it during the wait.
            Ok(mut v) => match self.caller(req) {
                Ok(caller) => {
                    v["may_act"] = json!(may_act(&caller, req));
                    (200, v)
                }
                Err(refused) => refused,
            },
            Err(refused) => refused,
        }
    }

    /// Trades a code for a token. The right code always gets through, however many wrong ones strangers send: those are
    /// counted against the code they were tried on, the address they came from, and all together.
    fn pair(&self, from: Origin, req: &Request) -> Reply {
        let body: Value = serde_json::from_str(&req.body).unwrap_or(Value::Null);
        // The body only: a URL ends up in logs, proxies and history.
        let pick = |key: &str| -> String { body.get(key).and_then(|v| v.as_str()).map(str::to_string).unwrap_or_default() };
        let (code, name) = (pick("code"), pick("name"));
        let redeemed = match self.try_code(from, &code, &name) {
            Ok(r) => r,
            Err(refused) => return refused.into(),
        };
        let Some((device, token)) = redeemed else {
            self.wrong_codes().add(from);
            return Reply::from(wrong_code()).logged("", "/pair");
        };
        let machine = self.source.machine_name();
        let level = Level::Watch.as_str();
        let body = json!({"token": token, "device": device, "machine": machine, "scope": "read", "level": level});
        Reply::from((200, body)).logged(&device, "/pair")
    }

    /// The new device and its token; `Ok(None)` for a wrong code. Past the limit for all together only a code that
    /// starts like an open one is tried, and each open code ends after a few wrong tries.
    fn try_code(&self, from: Origin, code: &str, name: &str) -> Result<Option<(String, String)>, Answer> {
        let now = now_secs();
        if self.wrong_codes().too_many_from(from) {
            return Err(wrong_code());
        }
        let crowded = self.wrong_codes().too_many_in_all();
        if crowded && !self.store.resembles_an_open_code(code, now).map_err(|_| unavailable())? {
            self.wrong_codes().add(from);
            return Err(wrong_code());
        }
        if code.is_empty() || code.len() > MAX_CODE {
            return Ok(None);
        }
        self.store.redeem(code, name, now).map_err(|_| unavailable())
    }

    fn wrong_codes(&self) -> MutexGuard<'_, WrongCodes> {
        self.wrong_codes.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// What the log says a phone asked. A phone asks `/changes` all day: one entry stands for all it asks in
    /// [`WAITS_LOG_EVERY`], and `None` for the others.
    fn asked(&self, caller: &Caller, req: &Request, code: u16) -> Option<String> {
        if req.path == "/changes" && code == 200 {
            let mut logged = self.waits_logged.lock().unwrap_or_else(|e| e.into_inner());
            logged.retain(|_, at| at.elapsed() < WAITS_LOG_EVERY);
            if logged.contains_key(&caller.key) {
                return None;
            }
            logged.insert(caller.key.clone(), Instant::now());
        }
        // An id is a phone's own words until a session was found by it.
        match req.query("id").filter(|_| matches!(req.path.as_str(), "/session" | "/diff") && code == 200) {
            Some(id) => Some(format!("{} {id}", req.path)),
            None => Some(req.path.clone()),
        }
    }
}

/// A repo-relative file path for `/diff?file=...` and `/project/*`: rejects absolute paths, drive prefixes, `..`,
/// `.git` internals, trailing dots/spaces (Windows aliases), and control chars.
fn is_safe_rel_path(raw: &str) -> bool {
    use std::path::{Component, Path};
    if raw.is_empty() || raw.len() > 300 || raw.chars().any(|c| c.is_control() || c == ':') {
        return false;
    }
    let mut saw = false;
    for comp in Path::new(raw).components() {
        match comp {
            Component::Normal(seg) => {
                let s = seg.to_string_lossy();
                if s.ends_with('.') || s.ends_with(' ') || s.eq_ignore_ascii_case(".git") {
                    return false;
                }
                saw = true;
            }
            _ => return false,
        }
    }
    saw
}
