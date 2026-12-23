//! What the gateway answers. Read only: `GET /env`, `/sessions`, `/session`, `/changes`, `/anvil` and `/usage`, each
//! behind a device token, and `POST /pair` (code in the JSON body) to trade a one-time code for that token. Nothing here
//! can change state on the machine other than the gateway's own rows in hearth.db.

use super::changes::{ChangeBoard, Stamps, LONGEST_WAIT};
use super::http::Request;
use super::limits::{Gate, Guest};
use super::secrets::hide_all;
use super::store::{Caller, Store};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MAX_TRACKED_IPS: usize = 1024;
/// Failed /pair attempts allowed per source address in [`WINDOW`].
pub const MAX_PAIR_FAILURES: usize = 5;
const WINDOW: Duration = Duration::from_secs(60);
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

pub struct Gateway {
    store: Store,
    source: Arc<dyn GatewaySource>,
    failures: Mutex<HashMap<IpAddr, Vec<Instant>>>,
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
            failures: Mutex::new(HashMap::new()),
            gate: Arc::default(),
            changes: ChangeBoard::new(run),
        })
    }

    /// The whole policy, apart from the socket: (status, JSON body).
    pub fn respond(&self, guest: &mut Guest, req: &Request) -> Answer {
        let path = req.path.as_str();
        let allowed = match path {
            "/env" | "/sessions" | "/session" | "/changes" | "/anvil" | "/usage" => "GET",
            "/pair" => "POST",
            _ => return not_found(),
        };
        if req.method != allowed {
            return (405, json!({"error": "method not allowed", "allow": allowed}));
        }
        if path == "/pair" {
            return self.pair(guest.ip, req);
        }
        let caller = match self.caller(req) {
            Ok(c) => c,
            Err(refused) => return refused,
        };
        if !guest.is_phone(&caller.key) {
            return error(429, "too many requests at once");
        }
        let (code, body) = match path {
            "/env" => (200, self.source.env()),
            "/sessions" => (200, self.source.sessions()),
            "/session" => self.session(req),
            "/changes" => self.changes(guest, &caller, req),
            "/usage" => (200, self.source.usage()),
            _ => (200, self.source.anvil()),
        };
        (code, hide_all(body))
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

    fn pair_blocked(&self, ip: IpAddr) -> bool {
        let mut map = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        map.retain(|_, v| {
            v.retain(|t| t.elapsed() < WINDOW);
            !v.is_empty()
        });
        map.get(&ip).is_some_and(|v| v.len() >= MAX_PAIR_FAILURES)
    }

    fn pair_failed(&self, ip: IpAddr) {
        let mut map = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() >= MAX_TRACKED_IPS && !map.contains_key(&ip) {
            // Oldest first-failure out.
            let oldest = map.iter().min_by_key(|(_, v)| v.first().copied()).map(|(k, _)| *k);
            if let Some(k) = oldest {
                map.remove(&k);
            }
        }
        map.entry(ip).or_default().push(Instant::now());
    }

    fn pair(&self, ip: IpAddr, req: &Request) -> Answer {
        if self.pair_blocked(ip) {
            return error(429, "too many failed attempts; wait a minute");
        }
        let body: Value = serde_json::from_str(&req.body).unwrap_or(Value::Null);
        // The body only: a URL ends up in logs, proxies and history.
        let pick = |key: &str| -> String { body.get(key).and_then(|v| v.as_str()).map(str::to_string).unwrap_or_default() };
        let (code, name) = (pick("code"), pick("name"));
        let redeemed = if code.is_empty() || code.len() > 64 {
            Ok(None)
        } else {
            self.store.redeem(&code, &name, now_secs())
        };
        match redeemed {
            Err(_) => unavailable(),
            Ok(Some((device, token))) => {
                (200, json!({"token": token, "device": device, "machine": self.source.machine_name(), "scope": "read"}))
            }
            Ok(None) => {
                self.pair_failed(ip);
                error(403, "code not valid")
            }
        }
    }
}
