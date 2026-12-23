//! The gateway's wire: a small hand-written HTTP/1.1 handler on `std::net`. One request per connection, one 5 s
//! deadline for reading the request, 8 KB request cap, JSON answers. What is asked and answered is in `answers`.

use super::answers::Gateway;
use super::limits::{Guest, Origin};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const MAX_REQUEST: usize = 8 * 1024;
/// Total time one connection may take to send its request (not per read: a slow drip gets no more).
const DEADLINE: Duration = Duration::from_secs(5);
/// The time an answer may take to a phone that showed its token: up to 256 KB over a weak mobile line.
const PHONE_DEADLINE: Duration = Duration::from_secs(20);

#[derive(Debug, Default)]
pub struct Request {
    pub method: String,
    pub path: String,
    query: String,
    headers: Vec<(String, String)>,
    pub body: String,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    /// A named value after the `?`, decoded. The first one of that name counts.
    pub fn query(&self, name: &str) -> Option<String> {
        let (_, v) = self.query.split('&').filter_map(|p| p.split_once('=')).find(|(k, _)| *k == name)?;
        Some(percent_decode(v))
    }

    pub fn bearer(&self) -> Option<String> {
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
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let headers = lines
            .filter_map(|l| l.split_once(':'))
            .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
            .collect();
        Some(Request { method: method.to_string(), path: path.to_string(), query: query.to_string(), headers, body: String::new() })
    }
}

/// `%41` becomes `A`; anything that is not such a pair stays as it is.
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = b.get(i + 1..i + 3).filter(|_| b[i] == b'%').and_then(|h| std::str::from_utf8(h).ok());
        match hex.filter(|h| h.bytes().all(|c| c.is_ascii_hexdigit())).and_then(|h| u8::from_str_radix(h, 16).ok()) {
            Some(c) => {
                out.push(c);
                i += 3;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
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
    let text = body.to_string();
    let allow = body.get("allow").and_then(|a| a.as_str()).map(|a| format!("Allow: {a}\r\n")).unwrap_or_default();
    let head = format!(
        "HTTP/1.1 {code} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{allow}Cache-Control: no-store\r\nConnection: close\r\n\r\n",
        reason(code),
        text.len()
    );
    let _ = write_until(stream, format!("{head}{text}").as_bytes(), deadline);
}

/// Writes all of `bytes` before `deadline`, however slowly the other side reads: the time left is counted anew for each
/// piece.
fn write_until(stream: &mut TcpStream, bytes: &[u8], deadline: Instant) -> std::io::Result<()> {
    for piece in bytes.chunks(16 * 1024) {
        let left = deadline.checked_duration_since(Instant::now()).filter(|d| !d.is_zero());
        stream.set_write_timeout(Some(left.ok_or(std::io::ErrorKind::TimedOut)?))?;
        stream.write_all(piece)?;
    }
    stream.flush()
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

fn handle(gw: &Gateway, mut stream: TcpStream, mut guest: Guest) {
    let deadline = Instant::now() + DEADLINE;
    match read_request(&mut stream, deadline) {
        Ok(req) => {
            let reply = gw.respond(&mut guest, &req);
            let deadline = if guest.is_known() { Instant::now() + PHONE_DEADLINE } else { deadline };
            send(&mut stream, reply.code, &reply.body, deadline);
            // The phone has its answer and its place is free; the log may take its time.
            drop((stream, guest));
            gw.write_log(&reply);
        }
        Err((code, msg)) => send(&mut stream, code, &json!({"error": msg}), deadline),
    }
}

/// Binds `addr` and serves on background threads; returns the bound address.
///
/// This listener is plain HTTP: whoever can read the network reads the token and every text. So it refuses any address
/// but this PC's own, until it speaks TLS.
pub fn start(addr: SocketAddr, gw: Arc<Gateway>) -> Result<SocketAddr, String> {
    if !addr.ip().is_loopback() {
        return Err(format!("{addr} is not this PC's own address, and the connection is not encrypted"));
    }
    let listener = TcpListener::bind(addr).map_err(|e| format!("gateway bind {addr}: {e}"))?;
    let local = listener.local_addr().map_err(|e| e.to_string())?;
    std::thread::Builder::new().name("hearth-gateway".into()).spawn(move || {
        let mut backoff = Duration::from_millis(50);
        for stream in listener.incoming() {
            match stream {
                Ok(s) => {
                    backoff = Duration::from_millis(50);
                    receive(&gw, s);
                }
                Err(_) => {
                    // A persistent accept error (out of handles, say) must not spin.
                    std::thread::sleep(backoff);
                    backoff = (backoff * 2).min(Duration::from_secs(2));
                }
            }
        }
    })
    .map_err(|e| format!("gateway thread: {e}"))?;
    Ok(local)
}

/// Gives a new connection its place and its thread. Without a second handle to close it by, it is dropped.
fn receive(gw: &Arc<Gateway>, stream: TcpStream) {
    let (Ok(peer), Ok(ours), Ok(other)) = (stream.peer_addr(), stream.local_addr(), stream.try_clone()) else { return };
    let close = Box::new(move || {
        let _ = other.shutdown(Shutdown::Both);
    });
    let guest = gw.gate.arrive(Origin::new(peer.ip(), ours.ip()), close);
    let gw = Arc::clone(gw);
    // A failed spawn drops the closure, and with it the place and the connection.
    let _ = std::thread::Builder::new().spawn(move || handle(&gw, stream, guest));
}
