//! The gateway's wire: a small hand-written HTTP/1.1 handler on `std::net`, inside TLS or, on this PC only, without it.
//! One request per connection, one 5 s deadline for the TLS handshake and reading the request together, 8 KB request
//! cap, JSON answers. What is asked and answered is in `answers`.

use super::answers::Gateway;
use super::certificate::Certificate;
use super::limits::{Guest, Origin};
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use serde_json::{json, Value};
use std::io::{self, ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const MAX_REQUEST: usize = 8 * 1024;
/// Total time one connection may take to agree on TLS and send its request (not per read: a slow drip gets no more).
const DEADLINE: Duration = Duration::from_secs(5);
/// The time an answer may take to a phone that showed its token: up to 256 KB over a weak mobile line.
const PHONE_DEADLINE: Duration = Duration::from_secs(20);

/// The bytes of a connection. Each read and write gets only the time left until `deadline`, counted anew, so a slow
/// other side gets no more: inside a TLS handshake too.
struct Wire {
    tcp: TcpStream,
    deadline: Instant,
}

impl Wire {
    fn left(&self) -> io::Result<Duration> {
        let left = self.deadline.checked_duration_since(Instant::now()).filter(|d| !d.is_zero());
        left.ok_or_else(|| ErrorKind::TimedOut.into())
    }
}

/// Unix calls a time that ran out "would block", which TLS takes for "ask again".
fn timed_out(e: io::Error) -> io::Error {
    if e.kind() == ErrorKind::WouldBlock { ErrorKind::TimedOut.into() } else { e }
}

impl Read for Wire {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.tcp.set_read_timeout(Some(self.left()?))?;
        self.tcp.read(buf).map_err(timed_out)
    }
}

impl Write for Wire {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.tcp.set_write_timeout(Some(self.left()?))?;
        self.tcp.write(&buf[..buf.len().min(16 * 1024)]).map_err(timed_out)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.tcp.flush()
    }
}

/// One connection as the requests see it.
enum Line {
    Plain(Wire),
    Tls(Box<StreamOwned<ServerConnection, Wire>>),
}

impl Line {
    /// With `tls`, the handshake is done when this returns. Whoever does not speak TLS 1.3 gets no answer.
    fn open(tcp: TcpStream, tls: Option<Arc<ServerConfig>>, deadline: Instant) -> io::Result<Line> {
        let mut wire = Wire { tcp, deadline };
        let Some(tls) = tls else { return Ok(Line::Plain(wire)) };
        let mut conn = ServerConnection::new(tls).map_err(io::Error::other)?;
        conn.complete_io(&mut wire)?;
        Ok(Line::Tls(Box::new(StreamOwned::new(conn, wire))))
    }

    fn set_deadline(&mut self, deadline: Instant) {
        match self {
            Line::Plain(wire) => wire.deadline = deadline,
            Line::Tls(tls) => tls.sock.deadline = deadline,
        }
    }

    /// Sends all of `bytes`, and in TLS that they were all: the other side can tell the end from a cut connection.
    fn send_last(&mut self, bytes: &[u8]) -> io::Result<()> {
        match self {
            Line::Plain(wire) => wire.write_all(bytes).and_then(|_| wire.flush()),
            Line::Tls(tls) => {
                tls.write_all(bytes)?;
                tls.conn.send_close_notify();
                tls.flush()
            }
        }
    }
}

impl Read for Line {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Line::Plain(wire) => wire.read(buf),
            Line::Tls(tls) => tls.read(buf),
        }
    }
}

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

fn send(line: &mut Line, code: u16, body: &Value) {
    let text = body.to_string();
    let allow = body.get("allow").and_then(|a| a.as_str()).map(|a| format!("Allow: {a}\r\n")).unwrap_or_default();
    let head = format!(
        "HTTP/1.1 {code} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{allow}Cache-Control: no-store\r\nConnection: close\r\n\r\n",
        reason(code),
        text.len()
    );
    let _ = line.send_last(format!("{head}{text}").as_bytes());
}

/// Reads one request, within the size cap and the line's deadline. Err carries the status to answer with.
fn read_request(line: &mut impl Read) -> Result<Request, (u16, &'static str)> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    let mut fill = |buf: &mut Vec<u8>| -> Result<(), (u16, &'static str)> {
        match line.read(&mut chunk) {
            Err(e) if e.kind() == ErrorKind::TimedOut => Err((408, "request timed out")),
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
        fill(&mut buf)?;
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
        fill(&mut buf)?;
    }
    req.body = String::from_utf8_lossy(&buf[body_start..body_start + want]).into_owned();
    Ok(req)
}

fn handle(gw: &Gateway, stream: TcpStream, tls: Option<Arc<ServerConfig>>, mut guest: Guest) {
    let Ok(mut line) = Line::open(stream, tls, Instant::now() + DEADLINE) else { return };
    match read_request(&mut line) {
        Ok(req) => {
            let reply = gw.respond(&mut guest, &req);
            if guest.is_known() {
                line.set_deadline(Instant::now() + PHONE_DEADLINE);
            }
            send(&mut line, reply.code, &reply.body);
            // The phone has its answer and its place is free; the log may take its time.
            drop((line, guest));
            gw.write_log(&reply);
        }
        Err((code, msg)) => send(&mut line, code, &json!({"error": msg})),
    }
}

/// Serves plain HTTP at `addr`; returns the bound address. Whoever can read the network would read the token and every
/// text, so it refuses any address but this PC's own.
pub fn start(addr: SocketAddr, gw: Arc<Gateway>) -> Result<SocketAddr, String> {
    if !addr.ip().is_loopback() {
        return Err(format!("{addr} is not this PC's own address, and the connection is not encrypted"));
    }
    listen(addr, gw, None)
}

/// Serves at `addr` inside TLS, with this PC's certificate; plain HTTP gets no answer there. Returns the bound address.
pub fn start_tls(addr: SocketAddr, gw: Arc<Gateway>, certificate: &Certificate) -> Result<SocketAddr, String> {
    listen(addr, gw, Some(Arc::clone(&certificate.tls)))
}

/// Binds `addr` and serves on background threads.
fn listen(addr: SocketAddr, gw: Arc<Gateway>, tls: Option<Arc<ServerConfig>>) -> Result<SocketAddr, String> {
    let listener = TcpListener::bind(addr).map_err(|e| format!("gateway bind {addr}: {e}"))?;
    let local = listener.local_addr().map_err(|e| e.to_string())?;
    std::thread::Builder::new().name("hearth-gateway".into()).spawn(move || {
        let mut backoff = Duration::from_millis(50);
        for stream in listener.incoming() {
            match stream {
                Ok(s) => {
                    backoff = Duration::from_millis(50);
                    receive(&gw, s, tls.clone());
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
fn receive(gw: &Arc<Gateway>, stream: TcpStream, tls: Option<Arc<ServerConfig>>) {
    let (Ok(peer), Ok(ours), Ok(other)) = (stream.peer_addr(), stream.local_addr(), stream.try_clone()) else { return };
    let close = Box::new(move || {
        let _ = other.shutdown(Shutdown::Both);
    });
    let guest = gw.gate.arrive(Origin::new(peer.ip(), ours.ip()), close);
    let gw = Arc::clone(gw);
    // A failed spawn drops the closure, and with it the place and the connection.
    let _ = std::thread::Builder::new().spawn(move || handle(&gw, stream, tls, guest));
}
