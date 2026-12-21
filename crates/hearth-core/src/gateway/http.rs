//! The read-only LAN gateway: a small hand-written HTTP/1.1 handler on `std::net`. One request per connection,
//! one 5 s deadline for reading the request and writing the answer, 8 KB request cap, JSON answers. Read scope
//! only: `GET /env`, `/sessions`, `/anvil`, each behind a device token, and `POST /pair` (code in the JSON body) to
//! trade a one-time code for that token. `GET /` is the phone's page: fixed text with no data in it, so it needs none. Nothing here can change state on the machine other than the pairing rows
//! in hearth.db.

use super::store::Store;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const MAX_REQUEST: usize = 8 * 1024;
/// Total time one connection may take to send its request (not per read: a slow drip gets no more).
const DEADLINE: Duration = Duration::from_secs(5);
const MAX_CONNECTIONS: usize = 32;
const MAX_PER_IP: usize = 4;
const MAX_TRACKED_IPS: usize = 1024;
/// Failed /pair attempts allowed per source address in [`WINDOW`].
pub const MAX_PAIR_FAILURES: usize = 5;
const WINDOW: Duration = Duration::from_secs(60);

/// What the gateway may show. Each answer is built field by field by the implementor; none may carry transcript
/// text, keys or tokens.
pub trait GatewaySource: Send + Sync {
    fn machine_name(&self) -> String;
    fn env(&self) -> Value;
    fn sessions(&self) -> Value;
    fn anvil(&self) -> Value;
}

pub struct Gateway {
    store: Store,
    source: Arc<dyn GatewaySource>,
    failures: Mutex<HashMap<IpAddr, Vec<Instant>>>,
    open: Mutex<(usize, HashMap<IpAddr, usize>)>,
}

/// Counts one open connection; released on drop, however the handler ends.
struct ConnGuard {
    gw: Arc<Gateway>,
    ip: IpAddr,
}

impl Drop for ConnGuard {
    fn drop(&mut self) {
        let mut o = self.gw.open.lock().unwrap_or_else(|e| e.into_inner());
        o.0 = o.0.saturating_sub(1);
        if let Some(n) = o.1.get_mut(&self.ip) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                o.1.remove(&self.ip);
            }
        }
    }
}

fn now_secs() -> i64 {
    chrono::Utc::now().timestamp()
}

impl Gateway {
    pub fn new(store: Store, source: Arc<dyn GatewaySource>) -> Arc<Gateway> {
        Arc::new(Gateway { store, source, failures: Mutex::new(HashMap::new()), open: Mutex::new((0, HashMap::new())) })
    }

    fn try_enter(self: &Arc<Self>, ip: IpAddr) -> Option<ConnGuard> {
        let mut o = self.open.lock().unwrap_or_else(|e| e.into_inner());
        if o.0 >= MAX_CONNECTIONS || o.1.get(&ip).copied().unwrap_or(0) >= MAX_PER_IP {
            return None;
        }
        o.0 += 1;
        *o.1.entry(ip).or_insert(0) += 1;
        Some(ConnGuard { gw: Arc::clone(self), ip })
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

    /// The whole policy, apart from the socket: (status, JSON body).
    pub fn respond(&self, ip: IpAddr, req: &Request) -> (u16, Value) {
        let path = req.path.as_str();
        let known = matches!(path, "/env" | "/sessions" | "/anvil" | "/pair");
        if !known {
            return (404, json!({"error": "not found"}));
        }
        let allowed = if path == "/pair" { "POST" } else { "GET" };
        if req.method != allowed {
            return (405, json!({"error": "method not allowed", "allow": allowed}));
        }
        if path == "/pair" {
            return self.pair(ip, req);
        }
        let token = req.bearer().unwrap_or_default();
        if token.is_empty() {
            return (401, json!({"error": "unauthorized"}));
        }
        match self.store.authorize(&token, now_secs()) {
            Ok(true) => {}
            Ok(false) => return (401, json!({"error": "unauthorized"})),
            Err(_) => return (503, json!({"error": "unavailable"})),
        }
        match path {
            "/env" => (200, self.source.env()),
            "/sessions" => (200, self.source.sessions()),
            _ => (200, self.source.anvil()),
        }
    }

    fn pair(&self, ip: IpAddr, req: &Request) -> (u16, Value) {
        if self.pair_blocked(ip) {
            return (429, json!({"error": "too many failed attempts; wait a minute"}));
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
            Err(_) => (503, json!({"error": "unavailable"})),
            Ok(Some((device, token))) => {
                (200, json!({"token": token, "device": device, "machine": self.source.machine_name(), "scope": "read"}))
            }
            Ok(None) => {
                self.pair_failed(ip);
                (403, json!({"error": "code not valid"}))
            }
        }
    }
}

#[derive(Debug, Default)]
pub struct Request {
    pub method: String,
    pub path: String,
    headers: Vec<(String, String)>,
    pub body: String,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    fn bearer(&self) -> Option<String> {
        let v = self.header("authorization")?;
        let (scheme, rest) = v.split_once(' ')?;
        (scheme.eq_ignore_ascii_case("bearer") && rest.len() <= 200).then(|| rest.trim().to_string())
    }

    /// Parses the head (up to the blank line). `None` when it is not HTTP.
    fn parse_head(head: &str) -> Option<Request> {
        let mut lines = head.split("\r\n");
        let mut first = lines.next()?.split(' ');
        let (method, target, version) = (first.next()?, first.next()?, first.next()?);
        if !version.starts_with("HTTP/1.") {
            return None;
        }
        let path = target.split_once('?').map_or(target, |(p, _)| p);
        let headers = lines
            .filter_map(|l| l.split_once(':'))
            .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
            .collect();
        Some(Request { method: method.to_string(), path: path.to_string(), headers, body: String::new() })
    }
}

/// The phone's page: the build queue, read from `/anvil` with the token its own pairing gave it.
const PAGE: &str = include_str!("page.html");
/// The page loads nothing from elsewhere, talks to this PC only, and cannot be put inside another page.
const PAGE_POLICY: &str = "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

fn send_page(stream: &mut TcpStream, deadline: Instant) {
    let Some(left) = deadline.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()) else { return };
    let _ = stream.set_write_timeout(Some(left));
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nContent-Security-Policy: {PAGE_POLICY}\r\n\
         X-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        PAGE.len()
    );
    let _ = stream.write_all(head.as_bytes()).and_then(|_| stream.write_all(PAGE.as_bytes()));
    let _ = stream.flush();
}

fn reason(code: u16) -> &'static str {
    match code {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        413 => "Payload Too Large",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        503 => "Service Unavailable",
        _ => "Error",
    }
}

fn send(stream: &mut TcpStream, code: u16, body: &Value, deadline: Instant) {
    // The write shares the request's deadline: what is left of it, not a fresh 5 s.
    let Some(left) = deadline.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()) else { return };
    let _ = stream.set_write_timeout(Some(left));
    let text = body.to_string();
    let allow = body.get("allow").and_then(|a| a.as_str()).map(|a| format!("Allow: {a}\r\n")).unwrap_or_default();
    let head = format!(
        "HTTP/1.1 {code} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{allow}Cache-Control: no-store\r\nConnection: close\r\n\r\n",
        reason(code),
        text.len()
    );
    let _ = stream.write_all(head.as_bytes()).and_then(|_| stream.write_all(text.as_bytes()));
    let _ = stream.flush();
}

/// Reads one request, within the size cap and the total deadline. Err carries the status to answer with.
fn read_request(stream: &mut TcpStream, deadline: Instant) -> Result<Request, (u16, &'static str)> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    let mut fill = |buf: &mut Vec<u8>, stream: &mut TcpStream| -> Result<(), (u16, &'static str)> {
        let left = deadline.checked_duration_since(Instant::now()).filter(|d| !d.is_zero());
        let left = left.ok_or((408u16, "request timed out"))?;
        let _ = stream.set_read_timeout(Some(left));
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => Err((400, "incomplete request")),
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                Ok(())
            }
        }
    };
    let head_end = loop {
        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break p;
        }
        if buf.len() >= MAX_REQUEST {
            return Err((431, "request too large"));
        }
        fill(&mut buf, stream)?;
    };
    if head_end + 4 > MAX_REQUEST {
        return Err((431, "request too large"));
    }
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let mut req = Request::parse_head(&head).ok_or((400, "not HTTP"))?;
    // Checked before any arithmetic: a huge or unparsable length must not wrap.
    let want: usize = match req.header("content-length") {
        None => 0,
        Some(v) => v.parse().map_err(|_| (400u16, "bad content-length"))?,
    };
    if want > MAX_REQUEST || head_end + 4 + want > MAX_REQUEST {
        return Err((413, "request too large"));
    }
    let body_start = head_end + 4;
    while buf.len() < body_start + want {
        fill(&mut buf, stream)?;
    }
    req.body = String::from_utf8_lossy(&buf[body_start..body_start + want]).into_owned();
    Ok(req)
}

fn handle(gw: &Gateway, mut stream: TcpStream) {
    let deadline = Instant::now() + DEADLINE;
    let Ok(peer) = stream.peer_addr() else { return };
    match read_request(&mut stream, deadline) {
        Ok(req) if req.method == "GET" && req.path == "/" => send_page(&mut stream, deadline),
        Ok(req) => {
            let (code, body) = gw.respond(peer.ip(), &req);
            send(&mut stream, code, &body, deadline);
        }
        Err((code, msg)) => send(&mut stream, code, &json!({"error": msg}), deadline),
    }
}

/// Binds `addr` and serves on background threads; returns the bound address.
///
/// TLS before any write scope (E3): this listener is plain HTTP with a bearer token, which is acceptable only
/// because it is read only.
pub fn start(addr: &str, gw: Arc<Gateway>) -> Result<SocketAddr, String> {
    let listener = TcpListener::bind(addr).map_err(|e| format!("gateway bind {addr}: {e}"))?;
    let local = listener.local_addr().map_err(|e| e.to_string())?;
    std::thread::Builder::new().name("hearth-gateway".into()).spawn(move || {
        let mut backoff = Duration::from_millis(50);
        for stream in listener.incoming() {
            let stream = match stream {
                Ok(s) => {
                    backoff = Duration::from_millis(50);
                    s
                }
                Err(_) => {
                    // A persistent accept error (out of handles, say) must not spin.
                    std::thread::sleep(backoff);
                    backoff = (backoff * 2).min(Duration::from_secs(2));
                    continue;
                }
            };
            let Some(guard) = stream.peer_addr().ok().and_then(|p| gw.try_enter(p.ip())) else {
                continue; // dropped: too many at once
            };
            let gw = Arc::clone(&gw);
            // A failed spawn drops the closure, and with it the guard and the connection.
            let _ = std::thread::Builder::new().spawn(move || {
                let _guard = guard;
                handle(&gw, stream);
            });
        }
    })
    .map_err(|e| format!("gateway thread: {e}"))?;
    Ok(local)
}
