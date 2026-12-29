//! The connection to the PC. It runs on its own threads and tells the screens what came ([`Said`]).
//!
//! It asks for nothing while the app is off the screen. While it is on it, one request waits at the PC for the next
//! change, and only what changed is read again. The conversation on the screen is asked for on a thread of its own.
//!
//! The PC proves with its certificate that it is the one whose code was read; the app proves with its token that it was
//! allowed in. Both are kept in the app's own folder, which no other app can read and no backup copies.

use crate::data::encoded;
use crate::offer::{is_near, Offer, MAX_ADDRESSES};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::aws_lc_rs::default_provider;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, ClientConnection, DigitallySignedStruct, Error, SignatureScheme, StreamOwned};
use serde_json::{json, Value};
use std::io::{self, ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Shutdown, SocketAddr, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

/// The PC answers a waiting request after 25 s at the latest.
const LONGEST_ANSWER: Duration = Duration::from_secs(35);
const LONGEST_CONNECT: Duration = Duration::from_secs(3);
/// A PC on the same Wi-Fi takes a call within this. The search for one that moved goes on for no longer than
/// [`LONGEST_SEARCH`], calls this many at a time, and rests in between unless the person asks for it.
const NEXT_DOOR: Duration = Duration::from_millis(500);
const LONGEST_SEARCH: Duration = Duration::from_secs(8);
const SEARCHERS: usize = 32;
const SEARCH_EVERY: Duration = Duration::from_secs(5 * 60);
/// How long the address that answered last is tried alone.
const HEAD_START: Duration = Duration::from_millis(400);
/// A PC is out of reach once nothing got through for this long: a phone that wakes has no network at first.
pub(crate) const LOST_AFTER: Duration = Duration::from_secs(5);
/// A message or an answer is sent again for this long, and the pause between.
const KEEPS_SENDING: Duration = Duration::from_secs(10);
const BREATHER: Duration = Duration::from_millis(400);
/// Parts of a conversation that are read one after another without a rest, and the breath between them.
const PARTS_AT_ONCE: u32 = 20;
const BREATH: Duration = Duration::from_millis(40);
/// Larger than any answer of the PC's.
const MAX_ANSWER: u64 = 4 << 20;
/// The screens tell every moment that they are there; after this long without a word the app is off the screen.
const GONE_AFTER: Duration = Duration::from_secs(3);
/// How often the open conversation is asked for while something works in it. Each time costs a connection.
const TALK_EVERY: Duration = Duration::from_millis(1_500);
/// While nothing does: the PC tells of a change by itself, so this is only for what it missed.
const QUIET_TALK_EVERY: Duration = Duration::from_secs(10);
/// How often the plans are asked for.
const USAGE_EVERY: Duration = Duration::from_secs(60);

/// Why a mutating POST failed, and whether its idempotency mark should be kept for retry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PostError {
    pub why: String,
    pub keep_mark: bool,
}

const IN_FLIGHT_MSG: &str = "This is being sent already.";
const IN_FLIGHT_RETRY_WAIT: Duration = Duration::from_millis(1_500);

/// What the connection tells the screens.
#[derive(Debug, PartialEq)]
pub enum Said {
    /// The PC let this phone in; its name.
    Paired(String),
    NotPaired(String),
    Sessions(Value),
    Queue(Value),
    Usage(Value),
    /// The open conversation, for the request with this number.
    Page(u64, Value),
    /// The open conversation can no longer be seen.
    NoPage(u64),
    /// The PC answered, and whether this phone may do more than watch, where the PC says so.
    Reached(Option<bool>),
    Lost(Why),
    /// What became of the act with this mark: a word about it, or why it was not done.
    Acted(String, Result<Option<String>, String>),
    /// The PC no longer knows this phone.
    PutOut,
    /// Its projects, as asked for; or a word about why they are not there.
    Projects(Result<Value, String>),
    /// What the session changed, with the lines of `file` when one was asked for.
    Diff { id: String, file: Option<String>, got: Result<Value, String> },
    /// What a project's main folder changed, with the lines of `file` when one was asked for.
    ProjectDiff { project: String, file: Option<String>, got: Result<Value, String> },
    /// What one folder of a project holds.
    ProjectFiles { project: String, path: String, got: Result<Value, String> },
    /// One file of a project.
    ProjectFile { project: String, path: String, got: Result<Value, String> },
    /// What became of the clean-up with this mark: a word about it, or why it was not done.
    CleanedWorktree(String, Result<Option<String>, String>),
    /// Models the PC can start a new session with.
    Models(Result<Value, String>),
    /// What became of starting a new session with this mark.
    StartedSession(String, Result<Value, PostError>),
    /// What would happen if a worktree branch were brought into the main branch.
    LandingPlan { project: String, branch: String, got: Result<Value, String> },
    /// What became of bringing a branch in with this mark.
    LandedWorktree(String, Result<Value, PostError>),
}

/// Why a PC is out of reach, as far as the phone can tell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Why {
    /// Nobody answers on its network: it sleeps, is off, or takes no connections.
    #[default]
    Silent,
    /// This phone is on another network.
    Elsewhere,
    /// Who answers has another certificate.
    OtherCertificate,
}

pub(crate) type Fail = Box<dyn std::error::Error + Send + Sync>;
type Line = StreamOwned<ClientConnection, Wire>;

/// Tracks active sockets and a generation counter so blocked reads wake immediately with zero polling.
#[derive(Clone, Default)]
pub(crate) struct CancelSlot {
    returns: Arc<AtomicUsize>,
    active: Arc<Mutex<Vec<(u64, ActiveSocket)>>>,
    next_id: Arc<AtomicU64>,
}

struct ActiveSocket {
    stream: TcpStream,
    #[cfg(windows)]
    raw_owner: usize,
}

#[cfg(windows)]
fn cancel_socket_io(raw_socket: usize) {
    #[link(name = "kernel32")]
    extern "system" {
        fn CancelIoEx(h_file: *mut std::ffi::c_void, lp_overlapped: *const std::ffi::c_void) -> i32;
    }
    // SAFETY: `raw_socket` is the live Win32 SOCKET handle owned by `Wire`, which cannot be closed
    // while `CancelSlot::active` is locked because `Wire._guard` is dropped before `Wire.tcp`.
    unsafe {
        let _ = CancelIoEx(raw_socket as *mut std::ffi::c_void, std::ptr::null());
    }
}

struct CancelGuard {
    active: Arc<Mutex<Vec<(u64, ActiveSocket)>>>,
    id: u64,
}

impl Drop for CancelGuard {
    fn drop(&mut self) {
        let mut active = self.active.lock().unwrap_or_else(PoisonError::into_inner);
        active.retain(|(id, _)| *id != self.id);
    }
}

impl CancelSlot {
    pub(crate) fn generation(&self) -> usize {
        self.returns.load(Ordering::SeqCst)
    }

    pub(crate) fn same(&self, other: &CancelSlot) -> bool {
        Arc::ptr_eq(&self.returns, &other.returns)
    }

    /// Increments the generation and wakes every active blocked socket read in < 1 ms.
    pub(crate) fn cut(&self) {
        let streams: Vec<TcpStream> = {
            let mut active = self.active.lock().unwrap_or_else(PoisonError::into_inner);
            self.returns.fetch_add(1, Ordering::SeqCst);
            #[cfg(windows)]
            for (_, entry) in active.iter() {
                cancel_socket_io(entry.raw_owner);
            }
            active.drain(..).map(|(_, entry)| entry.stream).collect()
        };
        for stream in streams {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }

    /// Registers `tcp` while the generation is still `born`; otherwise shuts it down immediately.
    fn guard(&self, born: usize, tcp: &TcpStream) -> io::Result<Option<CancelGuard>> {
        let cloned = tcp.try_clone()?;
        #[cfg(windows)]
        let raw_owner = {
            use std::os::windows::io::AsRawSocket;
            tcp.as_raw_socket() as usize
        };
        let mut active = self.active.lock().unwrap_or_else(PoisonError::into_inner);
        if self.returns.load(Ordering::SeqCst) != born {
            drop(active);
            let _ = tcp.shutdown(Shutdown::Both);
            return Ok(None);
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        active.push((
            id,
            ActiveSocket {
                stream: cloned,
                #[cfg(windows)]
                raw_owner,
            },
        ));
        Ok(Some(CancelGuard { active: self.active.clone(), id }))
    }
}

/// The connection, with one moment by which all must be over: a byte now and then does not keep it going.
/// `_guard` MUST stay declared before `tcp` so the guard unregisters `raw_owner` before `tcp` closes.
struct Wire {
    _guard: Option<CancelGuard>,
    tcp: TcpStream,
    until: Instant,
}

impl Wire {
    fn left(&self) -> io::Result<Duration> {
        self.until.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()).ok_or_else(|| ErrorKind::TimedOut.into())
    }
}

/// A time that ran out is called "would block" here, which TLS takes for "ask again".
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
        self.tcp.write(buf).map_err(timed_out)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.tcp.flush()
    }
}

const STRANGER: &str = "this is another machine";

/// Whoever answered has another certificate.
fn is_stranger(e: &Fail) -> bool {
    let inner = e.downcast_ref::<io::Error>().and_then(|e| e.get_ref()).and_then(|e| e.downcast_ref::<Error>());
    matches!(inner, Some(Error::General(why)) if why == STRANGER)
}

/// This one certificate, and proof that the other side holds its key.
#[derive(Debug)]
struct Pin(String);

impl ServerCertVerifier for Pin {
    fn verify_server_cert(&self, c: &CertificateDer<'_>, _: &[CertificateDer<'_>], _: &ServerName<'_>, _: &[u8], _: UnixTime) -> Result<ServerCertVerified, Error> {
        let seen: String = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, c).as_ref().iter().map(|b| format!("{b:02x}")).collect();
        if seen == self.0 { Ok(ServerCertVerified::assertion()) } else { Err(Error::General(STRANGER.into())) }
    }
    fn verify_tls12_signature(&self, _: &[u8], _: &CertificateDer<'_>, _: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, Error> {
        Err(Error::General("TLS 1.3 only".into()))
    }
    fn verify_tls13_signature(&self, m: &[u8], c: &CertificateDer<'_>, s: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, Error> {
        rustls::crypto::verify_tls13_signature(m, c, s, &default_provider().signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        default_provider().signature_verification_algorithms.supported_schemes()
    }
}

/// A PC this phone may talk to.
#[derive(Clone)]
pub(crate) struct Pc {
    config: Arc<ClientConfig>,
    addresses: Arc<Mutex<Vec<SocketAddr>>>,
    /// The one of them that answered last.
    pub(crate) good: Arc<Mutex<Option<SocketAddr>>>,
    /// Cancels in-flight reads immediately on wake, retry, disconnect, or watcher state change.
    pub(crate) cancel: CancelSlot,
    /// Cancels in-flight mutating POST requests only on disconnect or drop.
    pub(crate) write_cancel: CancelSlot,
    fingerprint: String,
    token: String,
    pub(crate) name: String,
}

pub(crate) enum Answer {
    Ok(Value),
    /// The token is no longer good.
    PutOut,
    NotFound,
}

impl Pc {
    fn new(fingerprint: &str, addresses: Vec<SocketAddr>) -> Result<Pc, Fail> {
        let config = ClientConfig::builder_with_provider(Arc::new(default_provider()))
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(Pin(fingerprint.to_lowercase())))
            .with_no_client_auth();
        Ok(Pc { config: Arc::new(config), addresses: Arc::new(Mutex::new(addresses)), good: Arc::default(), cancel: CancelSlot::default(), write_cancel: CancelSlot::default(), fingerprint: fingerprint.to_lowercase(), token: String::new(), name: String::new() })
    }

    pub(crate) fn saved(file: &Path) -> Option<Pc> {
        let v: Value = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
        let addresses: Vec<SocketAddr> = v["addresses"].as_array()?.iter().filter_map(|a| a.as_str()?.parse().ok()).collect();
        let mut pc = Pc::new(v["fingerprint"].as_str()?, addresses).ok()?;
        pc.token = v["token"].as_str()?.to_string();
        pc.name = v["name"].as_str()?.to_string();
        Some(pc)
    }

    /// Names the PC on this phone, whatever it is called and wherever it is.
    pub(crate) fn key(&self) -> String {
        self.fingerprint.chars().take(16).collect()
    }

    fn addresses(&self) -> Vec<SocketAddr> {
        self.addresses.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn save(&self, file: &Path) -> std::io::Result<()> {
        let addresses: Vec<String> = self.addresses().iter().map(SocketAddr::to_string).collect();
        write_whole(file, &json!({"fingerprint": self.fingerprint, "addresses": addresses, "token": self.token, "name": self.name}).to_string())
    }

    fn connect(&self, address: SocketAddr, patience: Duration) -> Result<Line, Fail> {
        self.connect_with(address, patience, &self.cancel)
    }

    fn connect_with(&self, address: SocketAddr, patience: Duration, cancel: &CancelSlot) -> Result<Line, Fail> {
        let born = cancel.generation();
        let tcp = TcpStream::connect_timeout(&address, patience)?;
        tcp.set_nodelay(true)?;
        let Some(guard) = cancel.guard(born, &tcp)? else {
            return Err(io::Error::new(ErrorKind::Interrupted, "cancelled").into());
        };
        let mut wire = Wire { tcp, until: Instant::now() + LONGEST_CONNECT, _guard: Some(guard) };
        let mut c = ClientConnection::new(self.config.clone(), ServerName::try_from("hearth")?)?;
        while c.is_handshaking() {
            c.complete_io(&mut wire)?;
        }
        wire.until = Instant::now() + LONGEST_ANSWER;
        Ok(StreamOwned::new(c, wire))
    }

    /// The address that answered last, and when it stays silent or fails all the others at once: the first that proves to
    /// be the PC wins. Each address tried costs both sides a handshake.
    #[cfg(test)]
    fn first(&self) -> Result<Line, Fail> {
        self.first_with(&self.cancel)
    }

    fn first_with(&self, cancel: &CancelSlot) -> Result<Line, Fail> {
        let known = *self.good.lock().unwrap_or_else(PoisonError::into_inner);
        let (tx, rx) = mpsc::channel();
        let try_at = |address: SocketAddr| {
            let (tx, pc, cancel) = (tx.clone(), self.clone(), cancel.clone());
            // Without room for one more thread the program would end; this way only this address is left out.
            let _ = std::thread::Builder::new().spawn(move || tx.send((address, pc.connect_with(address, LONGEST_CONNECT, &cancel))));
        };
        let mut last: Fail = "no address".into();
        if let Some(address) = known {
            try_at(address);
            match rx.recv_timeout(HEAD_START) {
                Ok((_, Ok(line))) => return Ok(line),
                Ok((_, Err(e))) => last = e,
                Err(_) => {}
            }
        }
        self.addresses().into_iter().filter(|a| Some(*a) != known).for_each(try_at);
        drop(tx);
        for (address, tried) in rx {
            match tried {
                Ok(line) => {
                    *self.good.lock().unwrap_or_else(PoisonError::into_inner) = Some(address);
                    return Ok(line);
                }
                Err(e) if !is_stranger(&last) => last = e,
                Err(_) => {}
            }
        }
        Err(last)
    }

    /// This phone's own address on the network where it knows the PC, and the PC's there. None anywhere else, and none on
    /// mobile data or Tailscale.
    fn at_home(&self) -> Option<(Ipv4Addr, SocketAddr)> {
        self.addresses().into_iter().find_map(|at| {
            let IpAddr::V4(ip) = at.ip() else { return None };
            // Nothing is sent: the system only says which of its addresses it would use.
            let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
            socket.connect(at).ok()?;
            let IpAddr::V4(own) = socket.local_addr().ok()?.ip() else { return None };
            (ip.is_private() && own.octets()[..3] == ip.octets()[..3] && is_wifi_or_cable(own)).then_some((own, at))
        })
    }

    /// Whether any known address of this PC is on Tailscale (`100.64.0.0/10` or `fd7a:115c:a1e0::/48`).
    fn has_tailscale(&self) -> bool {
        self.addresses().into_iter().any(|at| is_tailscale(at.ip()))
    }

    fn why(&self, e: &Fail) -> Why {
        match self.at_home() {
            _ if is_stranger(e) => Why::OtherCertificate,
            Some(_) => Why::Silent,
            None => Why::Elsewhere,
        }
    }

    /// The first of `places` that proves to be this PC. No other machine is told anything: the token goes out only after
    /// the certificate was checked.
    fn search(&self, places: &[SocketAddr], go_on: &(dyn Fn() -> bool + Sync)) -> Option<SocketAddr> {
        let (next, found, until) = (AtomicUsize::new(0), Mutex::new(None), Instant::now() + LONGEST_SEARCH);
        let found_it = || found.lock().unwrap_or_else(PoisonError::into_inner);
        std::thread::scope(|s| {
            for _ in 0..SEARCHERS.min(places.len()) {
                let _ = std::thread::Builder::new().spawn_scoped(s, || {
                    while Instant::now() < until && found_it().is_none() && go_on() {
                        let Some(&at) = places.get(next.fetch_add(1, Ordering::Relaxed)) else { return };
                        if self.connect(at, NEXT_DOOR).is_ok() {
                            *found_it() = Some(at);
                        }
                    }
                });
            }
        });
        let at = *found_it();
        at
    }

    fn ask(&self, request: &str) -> Result<(u16, Value), Fail> {
        self.ask_with(request, &self.cancel)
    }

    fn ask_write(&self, request: &str) -> Result<(u16, Value), Fail> {
        self.ask_with(request, &self.write_cancel)
    }

    fn ask_with(&self, request: &str, cancel: &CancelSlot) -> Result<(u16, Value), Fail> {
        let mut line = self.first_with(cancel)?;
        line.write_all(request.as_bytes())?;
        line.flush()?;
        let mut out = Vec::new();
        line.take(MAX_ANSWER).read_to_end(&mut out)?;
        let text = String::from_utf8(out)?;
        let (head, body) = text.split_once("\r\n\r\n").ok_or("half an answer")?;
        let status = head.split(' ').nth(1).and_then(|c| c.parse().ok()).ok_or("no answer")?;
        Ok((status, serde_json::from_str(body)?))
    }

    pub(crate) fn get(&self, path: &str) -> Result<Answer, Fail> {
        match self.ask(&format!("GET {path} HTTP/1.1\r\nHost: hearth\r\nAuthorization: Bearer {}\r\n\r\n", self.token))? {
            (200, v) => Ok(Answer::Ok(v)),
            (401, _) => Ok(Answer::PutOut),
            (404, _) => Ok(Answer::NotFound),
            (code, _) => Err(format!("answer {code}").into()),
        }
    }
}

/// Whether `ip` belongs to Tailscale's IPv4 (`100.64.0.0/10`) or IPv6 (`fd7a:115c:a1e0::/48`) range.
pub(crate) fn is_tailscale(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => a.octets()[0] == 100 && a.octets()[1] & 0xC0 == 64,
        IpAddr::V6(a) => {
            let seg = a.segments();
            seg[0] == 0xfd7a && seg[1] == 0x115c && seg[2] == 0xa1e0
        }
    }
}

/// The other machines of a small home network, on the PC's port.
fn neighbours(own: Ipv4Addr, pc: SocketAddr) -> Vec<SocketAddr> {
    let [a, b, c, me] = own.octets();
    (1..255).filter(|d| *d != me).map(|d| SocketAddr::new(Ipv4Addr::new(a, b, c, d).into(), pc.port())).filter(|at| *at != pc).collect()
}

/// Whether this address of the phone's is one on Wi-Fi or on a cable. On mobile data the neighbours are strangers' phones.
#[cfg(target_os = "android")]
fn is_wifi_or_cable(own: Ipv4Addr) -> bool {
    use std::ffi::{c_char, c_int, c_uint, c_void, CStr};
    /// `struct ifaddrs` of Android's C library. An IPv4 address: its family, the port, then its four numbers.
    #[repr(C)]
    struct Adapter {
        next: *mut Adapter,
        name: *const c_char,
        flags: c_uint,
        address: *const [u8; 8],
        rest: [*const c_void; 3],
    }
    extern "C" {
        fn getifaddrs(all: *mut *mut Adapter) -> c_int;
        fn freeifaddrs(all: *mut Adapter);
    }
    let (mut all, mut found) = (std::ptr::null_mut(), false);
    // SAFETY: the list is the system's own, read only until it is given back, and each pointer in it is checked for null.
    unsafe {
        if getifaddrs(&mut all) != 0 {
            return false;
        }
        let mut at = all;
        while let Some(adapter) = at.as_ref() {
            let is_own = adapter.address.as_ref().is_some_and(|a| a[..2] == 2u16.to_ne_bytes() && a[4..] == own.octets());
            if is_own && !adapter.name.is_null() {
                let name = CStr::from_ptr(adapter.name).to_bytes();
                found |= name.starts_with(b"wlan") || name.starts_with(b"eth");
            }
            at = adapter.next;
        }
        freeifaddrs(all);
    }
    found
}
#[cfg(not(target_os = "android"))]
fn is_wifi_or_cable(_own: Ipv4Addr) -> bool {
    true
}

/// The files in the app's folder that each keep one PC.
pub(crate) fn pc_files(dir: &Path) -> impl Iterator<Item = PathBuf> {
    let ours = |p: &PathBuf| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("pc-") && n.ends_with(".json"));
    std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(ours)
}

/// Whole or not at all, whenever the system ends the app.
pub fn write_whole(file: &Path, text: &str) -> std::io::Result<()> {
    let new = file.with_extension("new");
    std::fs::write(&new, text)?;
    std::fs::rename(&new, file)
}

#[derive(Default)]
struct Wanted {
    pc: Option<Pc>,
    /// Rises with every pairing and disconnecting: a thread of an earlier one ends.
    round: u64,
    seen: Option<Instant>,
    /// The same by the clock on the wall: the other one stands still while the phone sleeps.
    seen_at: Option<SystemTime>,
    talk: Option<Talk>,
    /// The PC told of something new in the open conversation, or was asked to do something in it.
    talk_moved: bool,
    /// The person pressed Try again.
    try_again: bool,
}

struct Talk {
    id: String,
    number: u64,
}

struct Shared {
    wanted: Mutex<Wanted>,
    /// The app came back, or another conversation was opened.
    changed: Condvar,
    say: Mutex<Sender<Said>>,
    file: PathBuf,
}

impl Shared {
    fn wanted(&self) -> MutexGuard<'_, Wanted> {
        self.wanted.lock().unwrap_or_else(PoisonError::into_inner)
    }
    fn say(&self, s: Said) {
        let _ = self.say.lock().unwrap_or_else(PoisonError::into_inner).send(s);
    }
    /// Waits until the app is on the screen. False when this round is over.
    fn on_screen(&self, round: u64) -> bool {
        let mut w = self.wanted();
        loop {
            if w.round != round {
                return false;
            }
            if w.seen.is_some_and(|t| t.elapsed() < GONE_AFTER) {
                return true;
            }
            w = self.changed.wait(w).unwrap_or_else(PoisonError::into_inner);
        }
    }
    /// This round goes on and the app is on the screen now.
    fn is_watched(&self, round: u64) -> bool {
        let w = self.wanted();
        w.round == round && w.seen.is_some_and(|t| t.elapsed() < GONE_AFTER)
    }
    /// Keeps where the PC can be reached: the address that answered last, what the PC `told`, then those known before.
    fn learn(&self, pc: &Pc, round: u64, told: Vec<SocketAddr>) {
        let good = *pc.good.lock().unwrap_or_else(PoisonError::into_inner);
        let before = pc.addresses();
        let mut all: Vec<SocketAddr> = Vec::new();
        for at in good.into_iter().chain(told).chain(before.iter().copied()) {
            if is_near(at.ip()) && !all.contains(&at) && all.len() < MAX_ADDRESSES {
                all.push(at);
            }
        }
        let w = self.wanted();
        // Disconnected or connected anew meanwhile, the file is no longer this connection's.
        if w.round == round && all != before && Pc::saved(&self.file).is_some_and(|kept| kept.token == pc.token) {
            *pc.addresses.lock().unwrap_or_else(PoisonError::into_inner) = all;
            let _ = pc.save(&self.file);
        }
    }
    /// Rests at most this long: something new to do ends it.
    fn rest(&self, time: Duration) {
        let _ = self.changed.wait_timeout(self.wanted(), time);
    }
    /// The PC no longer knows this phone: nothing of it stays here.
    fn put_out(&self, round: u64) {
        let mut w = self.wanted();
        if w.round == round {
            // Connected anew meanwhile, the file is the new connection's.
            let own = Pc::saved(&self.file).zip(w.pc.as_ref()).is_some_and(|(kept, pc)| kept.token == pc.token);
            (w.round, w.pc, w.talk) = (round + 1, None, None);
            if own {
                let _ = std::fs::remove_file(&self.file);
            }
            drop(w);
            self.say(Said::PutOut);
        }
    }
}

/// The connection to one PC. It ends when this is dropped; the phone still knows the PC the next time.
pub struct Link {
    pub key: String,
    shared: Arc<Shared>,
    said: Receiver<Said>,
    talks: u64,
}

impl Link {
    fn new(key: String, file: PathBuf, pc: Option<Pc>) -> Link {
        let (say, said) = mpsc::channel();
        let shared = Arc::new(Shared { wanted: Mutex::new(Wanted { pc: pc.clone(), ..Wanted::default() }), changed: Condvar::new(), say: Mutex::new(say), file });
        if let Some(pc) = pc {
            follow(&shared, pc, 0);
        }
        Link { key, shared, said, talks: 0 }
    }

    /// Every PC that this phone knows, by name. `dir`: the app's own folder. They are followed from now on.
    pub fn all(dir: &Path) -> Vec<Link> {
        // The first app knew one PC only and had another name for its file.
        let first = dir.join("pc.json");
        if let Some(pc) = Pc::saved(&first) {
            let file = dir.join(format!("pc-{}.json", pc.key()));
            let _ = if file.exists() { std::fs::remove_file(&first) } else { std::fs::rename(&first, &file) };
        }
        let mut known: Vec<(Pc, PathBuf)> = pc_files(dir).filter_map(|f| Some((Pc::saved(&f)?, f))).collect();
        known.sort_by(|a, b| (a.0.name.to_lowercase(), a.0.key()).cmp(&(b.0.name.to_lowercase(), b.0.key())));
        known.into_iter().map(|(pc, file)| Link::new(pc.key(), file, Some(pc))).collect()
    }

    pub fn pc_name(&self) -> Option<String> {
        self.shared.wanted().pc.as_ref().map(|p| p.name.clone())
    }

    /// Everything that came since the last time. Called every moment while the app is on the screen, which keeps it asking.
    pub fn hear(&self) -> Vec<Said> {
        let cut = {
            let mut w = self.shared.wanted();
            let gone = !w.seen_at.is_some_and(|t| t.elapsed().is_ok_and(|gone| gone < GONE_AFTER));
            (w.seen, w.seen_at) = (Some(Instant::now()), Some(SystemTime::now()));
            if gone { w.pc.as_ref().map(|pc| pc.cancel.clone()) } else { None }
        };
        if let Some(cancel) = cut {
            cancel.cut();
            self.shared.changed.notify_all();
        }
        self.said.try_iter().collect()
    }

    /// Trades the code for a token; [`Said::Paired`] or [`Said::NotPaired`] follows.
    pub fn pair(dir: &Path, offer: Offer, phone: &str) -> Link {
        let key: String = offer.fingerprint.to_lowercase().chars().take(16).collect();
        let link = Link::new(key.clone(), dir.join(format!("pc-{key}.json")), None);
        let (shared, phone) = (link.shared.clone(), phone.to_string());
        std::thread::spawn(move || match pair(&shared, offer, &phone) {
            Ok(name) => shared.say(Said::Paired(name)),
            Err(why) => shared.say(Said::NotPaired(why)),
        });
        link
    }

    /// Has the PC do something. `mark` names it: the PC does what carries the same mark once, so it can be sent again
    /// after an answer that never came.
    pub fn act(&self, path: &'static str, mark: String, body: Value) {
        let missing = |_: &str| "The PC does not show this conversation to this phone, or its Hearth is older.".to_string();
        self.post(path, mark, body, missing, Said::Acted);
    }

    /// Has the PC remove a merged, clean copy of a project; [`Said::CleanedWorktree`] follows.
    pub fn clean_worktree(&self, project: &str, branch: &str, mark: String) {
        // An older Hearth has no such address and says only "not found".
        let missing = |why: &str| match why {
            "" | "not found" => "Update Hearth on this PC to clean worktrees.".to_string(),
            why => why.to_string(),
        };
        self.post("/worktree/clean", mark, json!({"id": project, "branch": branch}), missing, Said::CleanedWorktree);
    }

    /// Asks for the models the PC can start a new session with, once; [`Said::Models`] follows.
    pub fn models(&self) {
        self.fetch("/models".into(), "Update Hearth on this PC to start new sessions.", Said::Models);
    }

    /// Starts a new session on the PC; [`Said::StartedSession`] follows.
    pub fn new_session(&self, mark: String, body: Value) {
        let missing = |why: &str| match why {
            "" | "not found" => "Update Hearth on this PC to start new sessions.".to_string(),
            why => why.to_string(),
        };
        self.post_json("/session/new", mark, body, missing, Said::StartedSession);
    }

    /// Plans bringing `branch` into the project's main branch; [`Said::LandingPlan`] follows.
    pub fn plan_land(&self, project: &str, branch: &str) {
        let missing = |why: &str| match why {
            "" | "not found" => "Update Hearth on this PC to bring branches in.".to_string(),
            why => why.to_string(),
        };
        let (project_owned, branch_owned) = (project.to_string(), branch.to_string());
        let body = json!({"id": project, "branch": branch});
        self.post_read("/worktree/plan", body, missing, move |got| Said::LandingPlan { project: project_owned, branch: branch_owned, got });
    }

    /// Brings a branch into the project's main branch; [`Said::LandedWorktree`] follows.
    pub fn land_worktree(&self, project: &str, branch: &str, expected_head: &str, expected_base_head: &str, mark: String) {
        let missing = |why: &str| match why {
            "" | "not found" => "Update Hearth on this PC to bring branches in.".to_string(),
            why => why.to_string(),
        };
        let body = json!({
            "id": project,
            "branch": branch,
            "expected_head": expected_head,
            "expected_base_head": expected_base_head,
        });
        self.post_json("/worktree/land", mark, body, missing, Said::LandedWorktree);
    }

    /// One thing for the PC to do. `missing`: what to say when it answers "not found", given its own word.
    fn post(&self, path: &'static str, mark: String, body: Value, missing: fn(&str) -> String, said: fn(String, Result<Option<String>, String>) -> Said) {
        self.post_json(path, mark, body, missing, move |m, done| said(m, done.map(|v| v["note"].as_str().map(str::to_string)).map_err(|e| e.why)));
    }

    /// One idempotent action whose full JSON answer is passed to `said`.
    fn post_json(&self, path: &'static str, mark: String, mut body: Value, missing: fn(&str) -> String, said: impl FnOnce(String, Result<Value, PostError>) -> Said + Send + 'static) {
        let shared = self.shared.clone();
        let Some(pc) = shared.wanted().pc.clone() else { return };
        body["mark"] = json!(mark);
        std::thread::spawn(move || {
            let body = body.to_string();
            let head = format!("POST {path} HTTP/1.1\r\nHost: hearth\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n", pc.token, body.len());
            let request = head + &body;
            let born = pc.write_cancel.generation();
            // The phone may have slept in the middle of it, and its Wi-Fi takes a moment to wake.
            let first = Instant::now();
            let mut retried_in_flight = false;
            let answer = loop {
                match pc.ask_write(&request) {
                    Err(_) if pc.write_cancel.generation() == born && first.elapsed() < KEEPS_SENDING => std::thread::sleep(BREATHER),
                    Ok((409, ref v))
                        if !retried_in_flight
                            && pc.write_cancel.generation() == born
                            && v["error"].as_str() == Some(IN_FLIGHT_MSG)
                            && first.elapsed() + IN_FLIGHT_RETRY_WAIT < LONGEST_ANSWER =>
                    {
                        retried_in_flight = true;
                        std::thread::sleep(IN_FLIGHT_RETRY_WAIT);
                    }
                    done => break done,
                }
            };
            let done = match answer {
                Ok((200, v)) => Ok(v),
                Ok((401, _)) => Err(PostError { why: "The PC no longer knows this phone.".into(), keep_mark: false }),
                Ok((404, v)) => Err(PostError { why: missing(v["error"].as_str().unwrap_or_default()), keep_mark: false }),
                Ok((409, v)) if v["error"].as_str() == Some(IN_FLIGHT_MSG) => Err(PostError {
                    why: "The PC is still working on this request. Try again in a moment.".into(),
                    keep_mark: true,
                }),
                Ok((_, v)) => Err(PostError {
                    why: v["error"].as_str().unwrap_or("The PC did not do it.").to_string(),
                    keep_mark: false,
                }),
                Err(_) => Err(PostError {
                    why: "The PC does not answer. Try again: it is never done twice.".into(),
                    keep_mark: true,
                }),
            };
            shared.say(said(mark, done));
            shared.wanted().talk_moved = true;
            shared.changed.notify_all();
        });
    }

    /// A read-only POST whose answer is awaited on demand.
    fn post_read(&self, path: &'static str, body: Value, missing: fn(&str) -> String, said: impl FnOnce(Result<Value, String>) -> Said + Send + 'static) {
        let shared = self.shared.clone();
        let Some(pc) = shared.wanted().pc.clone() else { return };
        std::thread::spawn(move || {
            let body = body.to_string();
            let head = format!("POST {path} HTTP/1.1\r\nHost: hearth\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n", pc.token, body.len());
            let request = head + &body;
            let first = Instant::now();
            let answer = loop {
                match pc.ask(&request) {
                    Err(_) if first.elapsed() < KEEPS_SENDING => std::thread::sleep(BREATHER),
                    done => break done,
                }
            };
            shared.say(said(match answer {
                Ok((200, v)) => Ok(v),
                Ok((401, _)) => Err("The PC no longer knows this phone.".into()),
                Ok((404, v)) => Err(missing(v["error"].as_str().unwrap_or_default())),
                Ok((_, v)) => Err(v["error"].as_str().unwrap_or("This could not be read from the PC.").to_string()),
                Err(_) => Err("This could not be read from the PC. Press Refresh to try again.".into()),
            }));
        });
    }

    /// Asks for the PC's sessions, once; [`Said::Sessions`] follows.
    pub fn sessions(&self) {
        let shared = self.shared.clone();
        let Some(pc) = shared.wanted().pc.clone() else { return };
        std::thread::spawn(move || {
            let first = Instant::now();
            let answer = loop {
                match pc.get("/sessions") {
                    Err(_) if first.elapsed() < KEEPS_SENDING => std::thread::sleep(BREATHER),
                    done => break done,
                }
            };
            if let Ok(Answer::Ok(v)) = answer {
                shared.say(Said::Sessions(v));
            }
        });
    }

    /// Asks for the PC's projects, once; [`Said::Projects`] follows.
    pub fn projects(&self) {
        self.fetch("/projects".into(), "Update Hearth on this PC to see projects.", Said::Projects);
    }

    /// Asks what a session changed, once; [`Said::Diff`] follows.
    pub fn diff(&self, id: &str, file: Option<&str>) {
        let more = file.map_or_else(String::new, |f| format!("&file={}", encoded(f)));
        let (path, id, file) = (format!("/diff?id={}{more}", encoded(id)), id.to_string(), file.map(str::to_string));
        self.fetch(path, "Update Hearth on this PC to see changes.", move |got| Said::Diff { id, file, got });
    }

    /// Asks what a project's main folder changed, once; [`Said::ProjectDiff`] follows.
    pub fn project_diff(&self, project: &str, file: Option<&str>) {
        let more = file.map_or_else(String::new, |f| format!("&file={}", encoded(f)));
        let (path, project, file) = (format!("/project/diff?project={}{more}", encoded(project)), project.to_string(), file.map(str::to_string));
        self.fetch(path, "Update Hearth on this PC to see changes.", move |got| Said::ProjectDiff { project, file, got });
    }

    /// Asks what a folder of a project holds, once; [`Said::ProjectFiles`] follows. `path`: empty for the main folder.
    pub fn project_files(&self, project: &str, path: &str) {
        let more = if path.is_empty() { String::new() } else { format!("&path={}", encoded(path)) };
        let (asked, project, path) = (format!("/project/files?project={}{more}", encoded(project)), project.to_string(), path.to_string());
        self.fetch(asked, "Update Hearth on this PC to see files.", move |got| Said::ProjectFiles { project, path, got });
    }

    /// Asks for one file of a project, once; [`Said::ProjectFile`] follows.
    pub fn project_file(&self, project: &str, path: &str) {
        let (asked, project, path) = (format!("/project/file?project={}&path={}", encoded(project), encoded(path)), project.to_string(), path.to_string());
        let missing = "This file can not be read. It may be gone, or Hearth on this PC needs an update.";
        self.fetch(asked, missing, move |got| Said::ProjectFile { project, path, got });
    }

    /// One read that the person waits for. `missing`: what to say when the PC has no such page.
    fn fetch(&self, path: String, missing: &'static str, said: impl FnOnce(Result<Value, String>) -> Said + Send + 'static) {
        let shared = self.shared.clone();
        let Some(pc) = shared.wanted().pc.clone() else { return };
        std::thread::spawn(move || {
            let first = Instant::now();
            let answer = loop {
                match pc.get(&path) {
                    Err(_) if first.elapsed() < KEEPS_SENDING => std::thread::sleep(BREATHER),
                    done => break done,
                }
            };
            shared.say(said(match answer {
                Ok(Answer::Ok(v)) => Ok(v),
                Ok(Answer::NotFound) => Err(missing.into()),
                // The thread that follows the changes sees to forgetting the PC.
                Ok(Answer::PutOut) => Err("The PC no longer knows this phone.".into()),
                Err(_) => Err("This could not be read from the PC. Press Refresh to try again.".into()),
            }));
        });
    }

    /// Tries once more now, on the whole home network too; [`Said::Reached`] or [`Said::Lost`] follows.
    pub fn try_again(&self) {
        let cancel = {
            let mut w = self.shared.wanted();
            w.try_again = true;
            w.pc.as_ref().map(|pc| {
                *pc.good.lock().unwrap_or_else(PoisonError::into_inner) = None;
                pc.cancel.clone()
            })
        };
        if let Some(cancel) = cancel {
            cancel.cut();
        }
        self.shared.changed.notify_all();
    }

    /// Forgets the PC. The PC goes on listing this phone until it is removed there.
    pub fn disconnect(&self) {
        let cancels = {
            let mut w = self.shared.wanted();
            let cancels = w.pc.as_ref().map(|pc| (pc.cancel.clone(), pc.write_cancel.clone()));
            (w.round, w.pc, w.talk) = (w.round + 1, None, None);
            let _ = std::fs::remove_file(&self.shared.file);
            cancels
        };
        if let Some((read_cancel, write_cancel)) = cancels {
            read_cancel.cut();
            write_cancel.cut();
        }
        self.shared.changed.notify_all();
    }

    /// The conversation on the screen from now on; its pages carry the number this returns.
    pub fn talk(&mut self, id: Option<&str>) -> u64 {
        self.talks += 1;
        self.shared.wanted().talk = id.map(|id| Talk { id: id.to_string(), number: self.talks });
        self.shared.changed.notify_all();
        self.talks
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        let cancels = {
            let mut w = self.shared.wanted();
            w.round += 1;
            w.pc.as_ref().map(|pc| (pc.cancel.clone(), pc.write_cancel.clone()))
        };
        if let Some((read_cancel, write_cancel)) = cancels {
            read_cancel.cut();
            write_cancel.cut();
        }
        self.shared.changed.notify_all();
    }
}

fn pair(shared: &Arc<Shared>, offer: Offer, phone: &str) -> Result<String, String> {
    let mut pc = Pc::new(&offer.fingerprint, offer.addresses).map_err(|e| e.to_string())?;
    let body = json!({"code": offer.code, "name": phone}).to_string();
    let request = format!("POST /pair HTTP/1.1\r\nHost: hearth\r\nContent-Length: {}\r\n\r\n{body}", body.len());
    let far = |e: Fail| match pc.why(&e) {
        Why::OtherCertificate => "This code is no longer right for this PC. Have the PC show a new one.",
        Why::Elsewhere if pc.has_tailscale() => "This phone is not on the PC's network. Connect both to the same Wi-Fi or Tailscale, then try again.",
        Why::Elsewhere => "This phone is not on the PC's network. Connect both to the same Wi-Fi, then try again.",
        Why::Silent => "The PC does not answer. Windows' firewall may be blocking Hearth: on the PC, allow Hearth on private networks, then try again.",
    };
    let (code, v) = pc.ask(&request).map_err(|e| far(e).to_string())?;
    let Some(token) = v["token"].as_str().filter(|_| code == 200) else {
        return Err("This code no longer works. Have the PC show a new one.".into());
    };
    pc.token = token.to_string();
    pc.name = v["machine"].as_str().filter(|m| !m.is_empty()).unwrap_or("Your PC").to_string();
    pc.save(&shared.file).map_err(|e| format!("This phone could not keep the connection: {e}"))?;
    let mut w = shared.wanted();
    (w.round, w.pc, w.talk) = (w.round + 1, Some(pc.clone()), None);
    let round = w.round;
    drop(w);
    shared.changed.notify_all();
    let name = pc.name.clone();
    follow(shared, pc, round);
    Ok(name)
}

/// The two threads that keep the screens up to date while this round lasts.
fn follow(shared: &Arc<Shared>, pc: Pc, round: u64) {
    let (a, b, other) = (shared.clone(), shared.clone(), pc.clone());
    std::thread::spawn(move || follow_changes(&a, &pc, round));
    std::thread::spawn(move || follow_talk(&b, &other, round));
}

fn follow_changes(shared: &Shared, pc: &Pc, round: u64) {
    let (mut mark, mut failed) = (String::new(), 0u32);
    // When the first try in a row failed, and how often the app had come back by then.
    let mut failing = None::<(Instant, usize)>;
    let mut usage_due = Instant::now();
    // The PC's addresses are to be read; when its network was last searched.
    let (mut moved, mut searched) = (true, None::<Instant>);
    while shared.on_screen(round) {
        let step = || -> Result<Option<(String, Option<bool>, bool)>, Fail> {
            // Without a mark everything is read, and at the same time.
            let path = if mark.is_empty() { "/changes".into() } else { format!("/changes?since={mark}") };
            let Answer::Ok(v) = pc.get(&path)? else { return Ok(None) };
            let changed = |what: &str| v["read"].as_array().is_some_and(|a| a.iter().any(|x| x == what));
            {
                let mut w = shared.wanted();
                if w.talk.as_ref().is_some_and(|t| mark.is_empty() || changed(&t.id)) {
                    w.talk_moved = true;
                    shared.changed.notify_all();
                }
            }
            let usage = Instant::now() >= usage_due;
            let wanted = [("/sessions", changed("sessions")), ("/anvil", changed("anvil")), ("/usage", usage)];
            let read = |path: &'static str| pc.get(path);
            let answers: Vec<(&str, Result<Answer, Fail>)> = std::thread::scope(|s| {
                let asked: Vec<_> = wanted.iter().filter(|w| w.1).map(|&(path, _)| (path, s.spawn(move || read(path)))).collect();
                asked.into_iter().map(|(path, t)| (path, t.join().unwrap_or_else(|_| Err("stopped".into())))).collect()
            });
            for (path, answer) in answers {
                match (path, answer?) {
                    (_, Answer::PutOut) => return Ok(None),
                    ("/sessions", Answer::Ok(v)) => shared.say(Said::Sessions(v)),
                    ("/anvil", Answer::Ok(v)) => shared.say(Said::Queue(v)),
                    ("/usage", Answer::Ok(v)) => shared.say(Said::Usage(v)),
                    _ => {}
                }
            }
            Ok(Some((v["mark"].as_str().unwrap_or_default().to_string(), v["may_act"].as_bool(), changed("addresses"))))
        };
        match step() {
            Ok(Some((next, may_act, new_address))) => {
                if Instant::now() >= usage_due {
                    usage_due = Instant::now() + USAGE_EVERY;
                }
                (mark, failed, failing) = (next, 0, None);
                shared.wanted().try_again = false;
                shared.say(Said::Reached(may_act));
                moved |= new_address;
                // Asked alone: the PC answers only a few requests of one phone at a time.
                if moved {
                    let told = pc.get("/addresses");
                    moved = told.is_err();
                    if let Ok(Answer::Ok(v)) = told {
                        shared.learn(pc, round, v["addresses"].as_array().into_iter().flatten().filter_map(|a| a.as_str()?.parse().ok()).collect());
                    }
                }
            }
            Ok(None) => return shared.put_out(round),
            Err(e) => {
                // What failed before the app was away says nothing about now.
                let returns = pc.cancel.generation();
                if failing.is_none_or(|f| f.1 != returns) {
                    (failed, failing) = (0, Some((Instant::now(), returns)));
                }
                failed += 1;
                let lost = failing.is_some_and(|f| f.0.elapsed() >= LOST_AFTER);
                // What happened meanwhile is not known: all is read again.
                mark.clear();
                moved = true;
                let asked = std::mem::take(&mut shared.wanted().try_again);
                if lost && !asked {
                    shared.say(Said::Lost(pc.why(&e)));
                }
                // The router may have given the PC another address.
                let due = asked || lost && searched.is_none_or(|t| t.elapsed() > SEARCH_EVERY);
                if let Some((own, at)) = pc.at_home().filter(|_| due) {
                    searched = Some(Instant::now());
                    if let Some(found) = pc.search(&neighbours(own, at), &|| shared.is_watched(round)) {
                        *pc.good.lock().unwrap_or_else(PoisonError::into_inner) = Some(found);
                        shared.learn(pc, round, Vec::new());
                        continue;
                    }
                }
                if asked {
                    shared.say(Said::Lost(pc.why(&e)));
                }
                if !shared.wanted().try_again {
                    shared.rest(Duration::from_millis(match failed {
                        0..20 => 300,
                        20..100 => 2_000,
                        _ => 5_000,
                    }));
                }
            }
        }
    }
}

fn follow_talk(shared: &Shared, pc: &Pc, round: u64) {
    let (mut number, mut next, mut parts) = (0, None::<u64>, 0);
    while shared.on_screen(round) {
        let talk = {
            let mut w = shared.wanted();
            w.talk_moved = false;
            w.talk.as_ref().map(|t| (t.id.clone(), t.number))
        };
        let Some((id, n)) = talk else {
            shared.rest(Duration::from_secs(60));
            continue;
        };
        if n != number {
            (number, next) = (n, None);
        }
        let id = encoded(&id);
        let after = next.map_or_else(String::new, |n| format!("&after={n}"));
        let mut every = QUIET_TALK_EVERY;
        match pc.get(&format!("/session?id={id}{after}&thoughts=1")) {
            Ok(Answer::Ok(v)) => {
                let before = next;
                next = v["next"].as_u64().or(next);
                let more = v["more"] == true && next != before && parts < PARTS_AT_ONCE;
                parts = if more { parts + 1 } else { 0 };
                if !v["doing"].is_null() || v["items"].as_array().is_some_and(|a| !a.is_empty()) {
                    every = TALK_EVERY;
                }
                shared.say(Said::Page(n, v));
                if more {
                    std::thread::sleep(BREATH);
                    continue;
                }
            }
            Ok(Answer::NotFound) => shared.say(Said::NoPage(n)),
            // The other thread sees to being put out or out of reach.
            Ok(Answer::PutOut) | Err(_) => {}
        }
        // Another conversation is asked for at once.
        let w = shared.wanted();
        let same = |w: &mut Wanted| w.round == round && !w.talk_moved && w.talk.as_ref().is_some_and(|t| t.number == n);
        let _ = shared.changed.wait_timeout_while(w, every, same);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use aws_lc_rs::signature::{EcdsaKeyPair, KeyPair, ECDSA_P256_SHA256_ASN1_SIGNING};
    use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
    use rustls::sign::{CertifiedKey, SingleCertAndKey};
    use rustls::{ServerConfig, ServerConnection};
    use std::net::TcpListener;

    fn der(tag: u8, parts: &[&[u8]]) -> Vec<u8> {
        let inside = parts.concat();
        let size: &[u8] = if inside.len() < 128 { &[] } else { &[0x81] };
        [&[tag], size, &[inside.len() as u8], &inside].concat()
    }

    /// A PC with a certificate of its own, made here, that answers at this address; its fingerprint.
    fn a_pc(door: TcpListener, answer: fn(&str) -> Value) -> String {
        a_server(door, move |path| (200, answer(path)))
    }

    /// The same, where the answer also says its status.
    pub(crate) fn a_server(door: TcpListener, answer: impl Fn(&str) -> (u16, Value) + Send + Sync + 'static) -> String {
        const SIGNED: &[u8] = &[6, 8, 0x2A, 0x86, 0x48, 0xCE, 0x3D, 4, 3, 2];
        const KEY: &[u8] = &[6, 7, 0x2A, 0x86, 0x48, 0xCE, 0x3D, 2, 1, 6, 8, 0x2A, 0x86, 0x48, 0xCE, 0x3D, 3, 1, 7];
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &aws_lc_rs::rand::SystemRandom::new()).unwrap();
        let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8.as_ref()).unwrap();
        let day: &[u8] = &der(0x17, &[b"260101000000Z"]);
        let public = der(0x30, &[&der(0x30, &[KEY]), &der(3, &[&[0], pair.public_key().as_ref()])]);
        let signed = der(0x30, &[SIGNED]);
        let body = der(0x30, &[&[0xA0, 3, 2, 1, 2, 2, 1, 1], &signed, &[0x30, 0], &der(0x30, &[day, day]), &[0x30, 0], &public]);
        let certificate = der(0x30, &[&body, &signed, &der(3, &[&[0, 1]])]);
        let fingerprint = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, &certificate).as_ref().iter().map(|b| format!("{b:02x}")).collect();
        let key = rustls::crypto::aws_lc_rs::sign::any_ecdsa_type(&PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(pkcs8.as_ref()))).unwrap();
        let shown = SingleCertAndKey::from(CertifiedKey::new(vec![CertificateDer::from(certificate)], key));
        let config = ServerConfig::builder_with_provider(Arc::new(default_provider())).with_protocol_versions(&[&rustls::version::TLS13]).unwrap();
        let config = Arc::new(config.with_no_client_auth().with_cert_resolver(Arc::new(shown)));
        let answer = Arc::new(answer);
        std::thread::spawn(move || {
            for tcp in door.incoming().flatten() {
                let answer = answer.clone();
                let mut line = StreamOwned::new(ServerConnection::new(config.clone()).unwrap(), tcp);
                std::thread::spawn(move || -> io::Result<()> {
                    let mut asked = [0; 2_000];
                    let n = line.read(&mut asked)?;
                    let asked = String::from_utf8_lossy(&asked[..n]).to_string();
                    let (status, body) = answer(asked.split(' ').nth(1).unwrap_or_default());
                    write!(line, "HTTP/1.1 {status} OK\r\n\r\n{body}")?;
                    line.conn.send_close_notify();
                    line.flush()
                });
            }
        });
        fingerprint
    }

    /// The router gave the PC another address: it was out of reach for good.
    #[test]
    fn a_pc_that_moved_is_found_among_its_neighbours_and_only_by_its_certificate() {
        let pc_door = TcpListener::bind("127.0.0.3:0").unwrap();
        let port = pc_door.local_addr().unwrap().port();
        let at = |n: u8| SocketAddr::from(([127, 0, 0, n], port));
        a_pc(TcpListener::bind(at(2)).unwrap(), |_| Value::Null);
        let pc = Pc::new(&a_pc(pc_door, |_| Value::Null), vec![at(2)]).unwrap();
        assert_eq!(pc.why(&pc.first().err().unwrap()), Why::OtherCertificate, "another PC has its old address now");
        assert_eq!(pc.search(&[at(2), at(4), at(3)], &|| true), Some(at(3)));
        assert_eq!(pc.search(&[at(2), at(4)], &|| true), None);
        assert_eq!(pc.search(&[at(3)], &|| false), None, "the app left the screen");

        let around = neighbours(Ipv4Addr::new(192, 168, 1, 30), "192.168.1.20:7480".parse().unwrap());
        assert_eq!((around.len(), around[0], around[251]), (252, "192.168.1.1:7480".parse().unwrap(), "192.168.1.254:7480".parse().unwrap()));
        let far = Pc::new(&"ab".repeat(32), vec!["100.101.102.103:7480".parse().unwrap(), "127.0.0.1:7480".parse().unwrap()]).unwrap();
        assert_eq!(far.at_home(), None, "only a home network is searched");
    }

    #[test]
    fn the_pcs_addresses_are_read_and_kept_and_so_is_what_this_phone_may_do() {
        let door = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = door.local_addr().unwrap();
        let dir = std::env::temp_dir().join(format!("hearth-phone-test-{}-{}", std::process::id(), at.port()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut pc = Pc::new(&a_pc(door, |path| match path {
            "/changes" => json!({"mark": "a-1", "read": ["sessions", "addresses"], "may_act": true}),
            "/addresses" => json!({"addresses": ["192.168.1.77:7480", "8.8.8.8:7480", "[fd12::7]:7480"]}),
            _ => {
                std::thread::sleep(Duration::from_millis(100));
                json!({"mark": "a-1", "read": []})
            }
        }), vec![at]).unwrap();
        (pc.token, pc.name) = ("t".into(), "demo-pc".into());
        let file = dir.join(format!("pc-{}.json", pc.key()));
        pc.save(&file).unwrap();
        let links = Link::all(&dir);
        let (until, mut said) = (Instant::now() + Duration::from_secs(10), Vec::new());
        let kept = || Pc::saved(&file).unwrap().addresses();
        while Instant::now() < until && kept().len() < 2 {
            said.extend(links[0].hear());
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(kept(), [at, "192.168.1.77:7480".parse().unwrap(), "[fd12::7]:7480".parse().unwrap()]);
        // It is said before the addresses are read.
        said.extend(links[0].hear());
        assert!(said.contains(&Said::Reached(Some(true))), "{said:?}");
        links[0].disconnect();
        assert!(!file.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The phone slept while a request waited at the PC: the app went on waiting for the answer that was long gone.
    #[test]
    fn back_on_the_screen_it_asks_anew_at_once() {
        static ASKED: AtomicUsize = AtomicUsize::new(0);
        let door = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = door.local_addr().unwrap();
        let dir = std::env::temp_dir().join(format!("hearth-phone-back-{}-{}", std::process::id(), at.port()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut pc = Pc::new(&a_pc(door, |path| {
            if path.starts_with("/changes?") {
                ASKED.fetch_add(1, Ordering::Relaxed);
                std::thread::sleep(Duration::from_secs(30));
            }
            json!({"mark": "a-1", "read": [], "addresses": []})
        }), vec![at]).unwrap();
        (pc.token, pc.name) = ("t".into(), "demo-pc".into());
        pc.save(&dir.join(format!("pc-{}.json", pc.key()))).unwrap();
        let links = Link::all(&dir);
        let look_until = |n: usize, within: u64| {
            let until = Instant::now() + Duration::from_secs(within);
            while Instant::now() < until && ASKED.load(Ordering::Relaxed) < n {
                links[0].hear();
                std::thread::sleep(Duration::from_millis(20));
            }
            ASKED.load(Ordering::Relaxed)
        };
        assert_eq!(look_until(1, 5), 1);
        assert_eq!(look_until(2, 1), 1, "it waits while it is looked at");
        // As after a sleep: only the clock on the wall went on.
        links[0].shared.wanted().seen_at = Some(SystemTime::now() - Duration::from_secs(90));
        assert_eq!(look_until(2, 3), 2);
        links[0].disconnect();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_older_pc_gets_a_calm_word_and_stays_paired() {
        let door = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = door.local_addr().unwrap();
        let dir = std::env::temp_dir().join(format!("hearth-phone-older-{}-{}", std::process::id(), at.port()));
        std::fs::create_dir_all(&dir).unwrap();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = asked.clone();
        let fingerprint = a_server(door, move |path| {
            log.lock().unwrap().push(path.to_string());
            if path.starts_with("/projects") || path.starts_with("/diff") {
                return (404, json!({"error": "not found"}));
            }
            std::thread::sleep(Duration::from_millis(100));
            (200, json!({"mark": "a-1", "read": [], "addresses": []}))
        });
        let mut pc = Pc::new(&fingerprint, vec![at]).unwrap();
        (pc.token, pc.name) = ("t".into(), "demo-pc".into());
        let file = dir.join(format!("pc-{}.json", pc.key()));
        pc.save(&file).unwrap();
        let links = Link::all(&dir);
        links[0].projects();
        links[0].diff("a b", Some("src/x&y.rs"));
        let (until, mut said) = (Instant::now() + Duration::from_secs(10), Vec::new());
        let answers = |said: &[Said]| said.iter().filter(|s| matches!(s, Said::Projects(_) | Said::Diff { .. })).count();
        while Instant::now() < until && answers(&said) < 2 {
            said.extend(links[0].hear());
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(said.contains(&Said::Projects(Err("Update Hearth on this PC to see projects.".into()))), "{said:?}");
        let got = Err("Update Hearth on this PC to see changes.".into());
        assert!(said.contains(&Said::Diff { id: "a b".into(), file: Some("src/x&y.rs".into()), got }), "{said:?}");
        assert!(asked.lock().unwrap().iter().any(|p| p == "/diff?id=a%20b&file=src%2Fx%26y.rs"));
        assert!(file.exists() && !said.contains(&Said::PutOut));
        links[0].disconnect();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A PC that answers at once, with what this phone knows of it written in a folder of its own.
    fn known(name: &str, answer: impl Fn(&str) -> (u16, Value) + Send + Sync + 'static) -> (PathBuf, PathBuf, Vec<Link>) {
        let door = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = door.local_addr().unwrap();
        let dir = std::env::temp_dir().join(format!("hearth-phone-{name}-{}-{}", std::process::id(), at.port()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut pc = Pc::new(&a_server(door, answer), vec![at]).unwrap();
        (pc.token, pc.name) = ("t".into(), "demo-pc".into());
        let file = dir.join(format!("pc-{}.json", pc.key()));
        pc.save(&file).unwrap();
        let links = Link::all(&dir);
        (dir, file, links)
    }

    /// Hears until `n` of what `counts` picks have come.
    fn hear_until(link: &Link, n: usize, counts: fn(&Said) -> bool) -> Vec<Said> {
        let (until, mut said) = (Instant::now() + Duration::from_secs(10), Vec::new());
        while Instant::now() < until && said.iter().filter(|s| counts(s)).count() < n {
            said.extend(link.hear());
            std::thread::sleep(Duration::from_millis(20));
        }
        said
    }

    fn quiet() -> (u16, Value) {
        std::thread::sleep(Duration::from_millis(100));
        (200, json!({"mark": "a-1", "read": [], "addresses": []}))
    }

    #[test]
    fn an_older_pc_has_no_project_pages_and_stays_paired() {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = asked.clone();
        let (dir, file, links) = known("older-project", move |path| {
            log.lock().unwrap().push(path.to_string());
            if path.starts_with("/project") || path.starts_with("/worktree") {
                return (404, json!({"error": "not found"}));
            }
            quiet()
        });
        links[0].project_diff("my app", None);
        links[0].project_files("my app", "src/a&b");
        links[0].project_file("my app", "src/x y.rs");
        links[0].clean_worktree("my app", "hearth/x", "m-1".into());
        let said = hear_until(&links[0], 4, |s| matches!(s, Said::ProjectDiff { .. } | Said::ProjectFiles { .. } | Said::ProjectFile { .. } | Said::CleanedWorktree(..)));
        let project = || "my app".to_string();
        assert!(said.contains(&Said::ProjectDiff { project: project(), file: None, got: Err("Update Hearth on this PC to see changes.".into()) }), "{said:?}");
        assert!(said.contains(&Said::ProjectFiles { project: project(), path: "src/a&b".into(), got: Err("Update Hearth on this PC to see files.".into()) }), "{said:?}");
        assert!(said.iter().any(|s| matches!(s, Said::ProjectFile { got: Err(_), .. })), "{said:?}");
        assert!(said.contains(&Said::CleanedWorktree("m-1".into(), Err("Update Hearth on this PC to clean worktrees.".into()))), "{said:?}");
        let asked = asked.lock().unwrap().clone();
        for path in ["/project/diff?project=my%20app", "/project/files?project=my%20app&path=src%2Fa%26b", "/project/file?project=my%20app&path=src%2Fx%20y.rs"] {
            assert!(asked.iter().any(|p| p == path), "{path}: {asked:?}");
        }
        assert!(file.exists() && !said.contains(&Said::PutOut));
        links[0].disconnect();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_worktree_is_cleaned_with_a_post_and_the_pcs_words_come_back() {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = asked.clone();
        let (dir, _, links) = known("clean", move |path| {
            log.lock().unwrap().push(path.to_string());
            if path != "/worktree/clean" {
                return quiet();
            }
            match log.lock().unwrap().iter().filter(|p| *p == "/worktree/clean").count() {
                1 => (200, json!({"done": true, "note": "Cleaned worktree and deleted merged branch hearth/x."})),
                2 => (409, json!({"error": "A session is still running in this worktree."})),
                _ => (404, json!({"error": "worktree not found"})),
            }
        });
        let ask = |mark: &str| {
            links[0].clean_worktree("app", "hearth/x", mark.into());
            let said = hear_until(&links[0], 1, |s| matches!(s, Said::CleanedWorktree(..)));
            said.into_iter().find_map(|s| match s {
                Said::CleanedWorktree(m, done) if m == mark => Some(done),
                _ => None,
            })
        };
        assert_eq!(ask("m-1"), Some(Ok(Some("Cleaned worktree and deleted merged branch hearth/x.".into()))));
        assert_eq!(ask("m-2"), Some(Err("A session is still running in this worktree.".into())));
        assert_eq!(ask("m-3"), Some(Err("worktree not found".into())));
        assert_eq!(asked.lock().unwrap().iter().filter(|p| *p == "/worktree/clean").count(), 3);
        links[0].disconnect();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A phone that wakes has no network for a moment. That is not "out of reach".
    #[test]
    fn a_short_silence_is_not_called_out_of_reach() {
        let at = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let dir = std::env::temp_dir().join(format!("hearth-phone-short-{}-{}", std::process::id(), at.port()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut pc = Pc::new(&"ab".repeat(32), vec![at]).unwrap();
        (pc.token, pc.name) = ("t".into(), "demo-pc".into());
        pc.save(&dir.join(format!("pc-{}.json", pc.key()))).unwrap();
        let (links, began) = (Link::all(&dir), Instant::now());
        let lost = loop {
            if links[0].hear().iter().any(|s| matches!(s, Said::Lost(_))) {
                break began.elapsed();
            }
            assert!(began.elapsed() < LOST_AFTER * 4, "it never says so");
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(lost >= LOST_AFTER, "{lost:?}");
        links[0].disconnect();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Every request had tried every address, each with a handshake of its own.
    #[test]
    fn the_address_that_answered_is_asked_alone_and_a_dead_one_is_left_behind() {
        let doors = [0, 1].map(|_| TcpListener::bind("127.0.0.1:0").unwrap());
        let at = doors.each_ref().map(|d| d.local_addr().unwrap());
        let _ = doors.each_ref().map(|d| d.set_nonblocking(true).unwrap());
        // Neither is the PC, so all fail; what counts is who was called.
        let called = || {
            std::thread::sleep(Duration::from_millis(100));
            doors.each_ref().map(|d| std::iter::from_fn(|| d.accept().ok()).count())
        };
        let pc = Pc::new(&"ab".repeat(32), at.to_vec()).unwrap();
        *pc.good.lock().unwrap() = Some(at[1]);
        let asked = pc.clone();
        std::thread::spawn(move || drop(asked.first()));
        std::thread::sleep(HEAD_START / 4);
        assert_eq!(called(), [0, 1], "only the one that answered last");
        std::thread::sleep(HEAD_START);
        assert_eq!(called(), [1, 0], "it stays silent: the other one too");
    }

    /// Whoever has the PC's address on another network, or stands between, and says a byte now and then.
    #[test]
    fn one_that_only_trickles_is_given_up() {
        let there = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = there.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut line, _) = there.accept().unwrap();
            for byte in [22, 3, 3, 0x40, 0].into_iter().chain(std::iter::repeat_n(0, 60)) {
                if line.write_all(&[byte]).is_err() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        });
        let t = Instant::now();
        assert!(Pc::new(&"ab".repeat(32), vec![address]).unwrap().get("/sessions").is_err());
        assert!(t.elapsed() < LONGEST_CONNECT + Duration::from_secs(2), "{:?}", t.elapsed());
    }

    fn a_server_with_body(door: TcpListener, answer: impl Fn(&str, &str) -> (u16, Value) + Send + Sync + 'static) -> String {
        const SIGNED: &[u8] = &[6, 8, 0x2A, 0x86, 0x48, 0xCE, 0x3D, 4, 3, 2];
        const KEY: &[u8] = &[6, 7, 0x2A, 0x86, 0x48, 0xCE, 0x3D, 2, 1, 6, 8, 0x2A, 0x86, 0x48, 0xCE, 0x3D, 3, 1, 7];
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &aws_lc_rs::rand::SystemRandom::new()).unwrap();
        let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8.as_ref()).unwrap();
        let day: &[u8] = &der(0x17, &[b"260101000000Z"]);
        let public = der(0x30, &[&der(0x30, &[KEY]), &der(3, &[&[0], pair.public_key().as_ref()])]);
        let signed = der(0x30, &[SIGNED]);
        let body = der(0x30, &[&[0xA0, 3, 2, 1, 2, 2, 1, 1], &signed, &[0x30, 0], &der(0x30, &[day, day]), &[0x30, 0], &public]);
        let certificate = der(0x30, &[&body, &signed, &der(3, &[&[0, 1]])]);
        let fingerprint = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, &certificate).as_ref().iter().map(|b| format!("{b:02x}")).collect();
        let key = rustls::crypto::aws_lc_rs::sign::any_ecdsa_type(&PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(pkcs8.as_ref()))).unwrap();
        let shown = SingleCertAndKey::from(CertifiedKey::new(vec![CertificateDer::from(certificate)], key));
        let config = ServerConfig::builder_with_provider(Arc::new(default_provider())).with_protocol_versions(&[&rustls::version::TLS13]).unwrap();
        let config = Arc::new(config.with_no_client_auth().with_cert_resolver(Arc::new(shown)));
        let answer = Arc::new(answer);
        std::thread::spawn(move || {
            for tcp in door.incoming().flatten() {
                let answer = answer.clone();
                let mut line = StreamOwned::new(ServerConnection::new(config.clone()).unwrap(), tcp);
                std::thread::spawn(move || -> io::Result<()> {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 1024];
                    let (head_end, content_len) = loop {
                        let n = line.read(&mut chunk)?;
                        if n == 0 {
                            return Ok(());
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            let head = String::from_utf8_lossy(&buf[..pos]);
                            let len = head
                                .lines()
                                .find_map(|l| {
                                    let (k, v) = l.split_once(':')?;
                                    k.eq_ignore_ascii_case("content-length").then(|| v.trim().parse::<usize>().ok()).flatten()
                                })
                                .unwrap_or(0);
                            break (pos + 4, len);
                        }
                    };
                    while buf.len() < head_end + content_len {
                        let n = line.read(&mut chunk)?;
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                    }
                    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                    let path = head.split(' ').nth(1).unwrap_or_default().to_string();
                    let req_body = String::from_utf8_lossy(&buf[head_end..(head_end + content_len).min(buf.len())]).to_string();
                    let (status, resp) = answer(&path, &req_body);
                    write!(line, "HTTP/1.1 {status} OK\r\n\r\n{resp}")?;
                    line.conn.send_close_notify();
                    line.flush()
                });
            }
        });
        fingerprint
    }

    #[test]
    fn wire_read_cancels_immediately_on_retry_without_polling() {
        let door = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = door.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (_sock, _) = door.accept().unwrap();
            std::thread::sleep(Duration::from_secs(10));
        });
        let cancel = CancelSlot::default();
        let born = cancel.generation();
        let tcp = TcpStream::connect(addr).unwrap();
        let guard = cancel.guard(born, &tcp).unwrap().expect("registered");
        let mut wire = Wire { tcp, until: Instant::now() + Duration::from_secs(30), _guard: Some(guard) };
        let cutter = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            cutter.cut();
        });
        let started = Instant::now();
        let mut buf = [0u8; 64];
        let res = wire.read(&mut buf);
        let elapsed = started.elapsed();
        assert!(elapsed < Duration::from_millis(500), "read took {elapsed:?}: {res:?}");
        assert!(matches!(res, Ok(0) | Err(_)));
        drop(wire);
        assert!(cancel.active.lock().unwrap().is_empty());
        // Dropping a guard clears its slot even without cut().
        let door2 = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr2 = door2.local_addr().unwrap();
        let server2 = std::thread::spawn(move || {
            let (_sock, _) = door2.accept().unwrap();
            std::thread::sleep(Duration::from_millis(200));
        });
        let cancel2 = CancelSlot::default();
        let tcp2 = TcpStream::connect(addr2).unwrap();
        let guard2 = cancel2.guard(cancel2.generation(), &tcp2).unwrap().expect("registered");
        assert_eq!(cancel2.active.lock().unwrap().len(), 1);
        drop(guard2);
        assert!(cancel2.active.lock().unwrap().is_empty());
        drop(server);
        drop(server2);
    }

    #[test]
    fn new_session_plan_and_land_post_expected_bodies_and_handle_older_pc_404() {
        let seen = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
        let log = seen.clone();
        let door = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = door.local_addr().unwrap();
        let dir = std::env::temp_dir().join(format!("hearth-phone-b2-{}-{}", std::process::id(), at.port()));
        std::fs::create_dir_all(&dir).unwrap();
        let fingerprint = a_server_with_body(door, move |path, body| {
            let parsed = serde_json::from_str::<Value>(body).unwrap_or(Value::Null);
            log.lock().unwrap().push((path.to_string(), parsed));
            match path {
                "/models" => (200, json!({"providers": [{"provider": "anthropic", "startable": true, "models": []}]})),
                "/session/new" => (200, json!({"session_id": "s-new", "branch": "hearth/new", "note": "Started."})),
                "/worktree/plan" => (200, json!({"project": "harbour", "branch": "hearth/fix", "into": "main", "head": "h1", "base_head": "b1", "ready": true})),
                "/worktree/land" => (200, json!({"done": true, "into": "main", "branch": "hearth/fix", "note": "Landed."})),
                _ => quiet(),
            }
        });
        let mut pc = Pc::new(&fingerprint, vec![at]).unwrap();
        (pc.token, pc.name) = ("t".into(), "demo-pc".into());
        pc.save(&dir.join(format!("pc-{}.json", pc.key()))).unwrap();
        let links = Link::all(&dir);
        links[0].models();
        links[0].new_session("m-new".into(), json!({"id": "harbour", "provider": "anthropic", "model": "claude-next", "effort": "high", "worktree": true, "prompt": "Ship it"}));
        links[0].plan_land("harbour", "hearth/fix");
        links[0].land_worktree("harbour", "hearth/fix", "h1", "b1", "m-land".into());
        let said = hear_until(&links[0], 4, |s| matches!(s, Said::Models(_) | Said::StartedSession(..) | Said::LandingPlan { .. } | Said::LandedWorktree(..)));
        assert!(said.iter().any(|s| matches!(s, Said::Models(Ok(_)))), "{said:?}");
        assert!(said.iter().any(|s| matches!(s, Said::StartedSession(m, Ok(v)) if m == "m-new" && v["session_id"] == "s-new")), "{said:?}");
        assert!(said.iter().any(|s| matches!(s, Said::LandingPlan { project, branch, got: Ok(v) } if project == "harbour" && branch == "hearth/fix" && v["ready"] == true)), "{said:?}");
        assert!(said.iter().any(|s| matches!(s, Said::LandedWorktree(m, Ok(v)) if m == "m-land" && v["done"] == true)), "{said:?}");
        let recorded = seen.lock().unwrap().clone();
        let body_of = |path: &str| recorded.iter().find(|(p, _)| p == path).map(|(_, b)| b.clone()).unwrap_or_else(|| panic!("missing {path}: {recorded:?}"));
        assert_eq!(body_of("/session/new"), json!({"id": "harbour", "mark": "m-new", "provider": "anthropic", "model": "claude-next", "effort": "high", "worktree": true, "prompt": "Ship it"}));
        assert_eq!(body_of("/worktree/plan"), json!({"id": "harbour", "branch": "hearth/fix"}));
        assert_eq!(body_of("/worktree/land"), json!({"id": "harbour", "mark": "m-land", "branch": "hearth/fix", "expected_head": "h1", "expected_base_head": "b1"}));
        links[0].disconnect();
        let _ = std::fs::remove_dir_all(&dir);

        // Older PC returning 404 keeps pairing and answers calmly.
        let (dir404, file404, links404) = known("older-b2", |path| {
            if matches!(path, "/models" | "/session/new" | "/worktree/plan" | "/worktree/land") {
                return (404, json!({"error": "not found"}));
            }
            quiet()
        });
        links404[0].models();
        links404[0].new_session("m1".into(), json!({"id": "harbour", "provider": "anthropic", "worktree": true, "prompt": "Hi"}));
        links404[0].plan_land("harbour", "hearth/fix");
        links404[0].land_worktree("harbour", "hearth/fix", "h1", "b1", "m2".into());
        let said404 = hear_until(&links404[0], 4, |s| matches!(s, Said::Models(_) | Said::StartedSession(..) | Said::LandingPlan { .. } | Said::LandedWorktree(..)));
        assert!(said404.contains(&Said::Models(Err("Update Hearth on this PC to start new sessions.".into()))), "{said404:?}");
        assert!(said404.contains(&Said::StartedSession("m1".into(), Err(PostError { why: "Update Hearth on this PC to start new sessions.".into(), keep_mark: false }))), "{said404:?}");
        assert!(said404.contains(&Said::LandingPlan { project: "harbour".into(), branch: "hearth/fix".into(), got: Err("Update Hearth on this PC to bring branches in.".into()) }), "{said404:?}");
        assert!(said404.contains(&Said::LandedWorktree("m2".into(), Err(PostError { why: "Update Hearth on this PC to bring branches in.".into(), keep_mark: false }))), "{said404:?}");
        assert!(file404.exists() && !said404.contains(&Said::PutOut));
        links404[0].disconnect();
        let _ = std::fs::remove_dir_all(&dir404);
    }

    #[test]
    fn post_json_distinguishes_refusal_from_in_flight_and_survives_try_again() {
        let attempts = Arc::new(AtomicUsize::new(0));
        let count = attempts.clone();
        let (dir, _, links) = known("post-err", move |path| {
            match path {
                "/session/new" => {
                    let n = count.fetch_add(1, Ordering::Relaxed);
                    match n {
                        0 => (400, json!({"error": "Invalid model."})),
                        1 | 2 => (409, json!({"error": "This is being sent already."})),
                        _ => (200, json!({"done": true, "session_id": "s-ok"})),
                    }
                }
                "/worktree/land" => {
                    std::thread::sleep(Duration::from_millis(300));
                    (200, json!({"done": true, "into": "main"}))
                }
                _ => quiet(),
            }
        });
        links[0].new_session("m-refuse".into(), json!({"id": "app"}));
        let refused = hear_until(&links[0], 1, |s| matches!(s, Said::StartedSession(m, _) if m == "m-refuse"));
        assert!(refused.contains(&Said::StartedSession("m-refuse".into(), Err(PostError { why: "Invalid model.".into(), keep_mark: false }))), "{refused:?}");

        links[0].new_session("m-inflight".into(), json!({"id": "app"}));
        let inflight = hear_until(&links[0], 1, |s| matches!(s, Said::StartedSession(m, _) if m == "m-inflight"));
        assert_eq!(attempts.load(Ordering::Relaxed), 3, "retried once on 409 in-flight");
        assert!(inflight.iter().any(|s| matches!(s, Said::StartedSession(m, Err(e)) if m == "m-inflight" && e.keep_mark)), "{inflight:?}");

        links[0].land_worktree("app", "hearth/fix", "h1", "b1", "m-land".into());
        std::thread::sleep(Duration::from_millis(60));
        links[0].try_again();
        let landed = hear_until(&links[0], 1, |s| matches!(s, Said::LandedWorktree(m, _) if m == "m-land"));
        assert!(landed.iter().any(|s| matches!(s, Said::LandedWorktree(m, Ok(v)) if m == "m-land" && v["done"] == true)), "{landed:?}");
        links[0].disconnect();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tailscale_address_does_not_enable_lan_neighbour_scan() {
        let ts_v4 = Pc::new(&"ab".repeat(32), vec!["100.101.102.103:7480".parse().unwrap()]).unwrap();
        assert!(ts_v4.has_tailscale() && ts_v4.at_home().is_none());
        let ts_v6 = Pc::new(&"ab".repeat(32), vec!["[fd7a:115c:a1e0::42]:7480".parse().unwrap()]).unwrap();
        assert!(ts_v6.has_tailscale() && ts_v6.at_home().is_none());
        let lan = Pc::new(&"ab".repeat(32), vec!["192.168.1.20:7480".parse().unwrap()]).unwrap();
        assert!(!lan.has_tailscale());
        let non_ts = Pc::new(&"ab".repeat(32), vec!["100.63.255.1:7480".parse().unwrap(), "100.128.0.1:7480".parse().unwrap()]).unwrap();
        assert!(!non_ts.has_tailscale());
    }
}
