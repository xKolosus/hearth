//! What the gateway answers. Read only: `GET /env`, `/sessions`, `/session`, `/changes`, `/anvil` and `/usage`, each
//! behind a device token, and `POST /pair` (code in the JSON body) to trade a one-time code for that token. Nothing here
//! can change state on the machine other than the gateway's own rows in hearth.db.

use super::changes::{ChangeBoard, Stamps, LONGEST_WAIT};
use super::http::Request;
use super::limits::{Gate, Guest, Origin};
use super::secrets::hide_all;
use super::log::LogRec;
use super::store::{Caller, Level, Store};
use super::wrong_codes::WrongCodes;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Wrong tries allowed on one open code, and from one address in a minute.
pub const MAX_PAIR_FAILURES: usize = 5;
/// A phone's waiting requests are logged once in this time.
const WAITS_LOG_EVERY: Duration = Duration::from_secs(10 * 60);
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
    fn anvil(&self) -> Value;
    fn usage(&self) -> Value;
    fn stamps(&self) -> Stamps;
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

pub struct Gateway {
    store: Store,
    source: Arc<dyn GatewaySource>,
    wrong_codes: Mutex<WrongCodes>,
    /// When each phone's waiting was last logged, by its key.
    waits_logged: Mutex<HashMap<String, Instant>>,
    pub(super) gate: Arc<Gate>,
    changes: ChangeBoard,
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

impl Gateway {
    pub fn new(store: Store, source: Arc<dyn GatewaySource>) -> Arc<Gateway> {
        // Which run of Hearth a mark belongs to. It guards nothing, so the clock is enough.
        let run = format!("{:x}", chrono::Utc::now().timestamp_micros());
        Arc::new(Gateway {
            store,
            source,
            wrong_codes: Mutex::default(),
            waits_logged: Mutex::default(),
            gate: Arc::default(),
            changes: ChangeBoard::new(run),
        })
    }

    /// The whole policy, apart from the socket.
    pub fn respond(&self, guest: &mut Guest, req: &Request) -> Reply {
        let path = req.path.as_str();
        let allowed = match path {
            "/env" | "/sessions" | "/session" | "/changes" | "/anvil" | "/usage" => "GET",
            "/pair" => "POST",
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
        let (code, body) = self.answer(guest, &caller, req);
        let reply = Reply::from((code, hide_all(body)));
        match self.asked(&caller, req, code) {
            Some(asked) => reply.logged(&caller.device, &asked),
            None => reply,
        }
    }

    /// Writes what the log keeps of an answer that was sent: a busy store must not hold up the phone. A log that cannot
    /// be written stops nobody from reading.
    pub fn write_log(&self, reply: &Reply) {
        if let Some(r) = &reply.log {
            let _ = self.store.write_log(r);
        }
    }

    fn answer(&self, guest: &mut Guest, caller: &Caller, req: &Request) -> Answer {
        if !guest.is_phone(&caller.key) {
            return error(429, "too many requests at once");
        }
        match req.path.as_str() {
            "/env" => (200, self.source.env()),
            "/sessions" => (200, self.source.sessions()),
            "/session" => self.session(req),
            "/changes" => self.changes(guest, caller, req),
            "/usage" => (200, self.source.usage()),
            _ => (200, self.source.anvil()),
        }
    }

    fn caller(&self, req: &Request) -> Result<Caller, Answer> {
        let token = req.bearer().filter(|t| !t.is_empty()).ok_or_else(unauthorized)?;
        self.store.caller(&token, now_secs()).map_err(|_| unavailable())?.ok_or_else(unauthorized)
    }

    fn session(&self, req: &Request) -> Answer {
        let after = match req.query("after").filter(|a| !a.is_empty()).map(|a| a.parse::<u64>()) {
            None => None,
            Some(Ok(n)) => Some(n),
            Some(Err(_)) => return error(400, "after is not a cursor"),
        };
        let id = req.query("id").filter(|id| !id.is_empty() && id.len() <= MAX_ID);
        id.and_then(|id| self.source.session(&id, after)).map_or_else(not_found, |v| (200, v))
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
        match self.changes.wait(req.query("since").as_deref(), until, || self.source.stamps(), ended) {
            Ok(v) => (200, v),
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
        match req.query("id").filter(|_| req.path == "/session" && code == 200) {
            Some(id) => Some(format!("/session {id}")),
            None => Some(req.path.clone()),
        }
    }
}
