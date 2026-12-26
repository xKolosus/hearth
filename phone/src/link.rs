//! The connection to the PC. It runs on its own threads and tells the screens what came ([`Said`]).
//!
//! It asks for nothing while the app is off the screen. While it is on it, one request waits at the PC for the next
//! change, and only what changed is read again. The conversation on the screen is asked for on a thread of its own.
//!
//! The PC proves with its certificate that it is the one whose code was read; the app proves with its token that it was
//! allowed in. Both are kept in the app's own folder, which no other app can read and no backup copies.

use crate::offer::Offer;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::aws_lc_rs::default_provider;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, ClientConnection, DigitallySignedStruct, Error, SignatureScheme, StreamOwned};
use serde_json::{json, Value};
use std::io::{self, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// The PC answers a waiting request after 25 s at the latest.
const LONGEST_ANSWER: Duration = Duration::from_secs(35);
const LONGEST_CONNECT: Duration = Duration::from_secs(3);
/// How long the address that answered last is tried alone.
const HEAD_START: Duration = Duration::from_millis(400);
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
    Reached,
    Lost,
    /// What became of the act with this mark: a word about it, or why it was not done.
    Acted(String, Result<Option<String>, String>),
    /// The PC no longer knows this phone.
    PutOut,
}

type Fail = Box<dyn std::error::Error + Send + Sync>;
type Line = StreamOwned<ClientConnection, Wire>;

/// The connection, with one moment by which all must be over: a byte now and then does not keep it going.
struct Wire {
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

/// This one certificate, and proof that the other side holds its key.
#[derive(Debug)]
struct Pin(String);

impl ServerCertVerifier for Pin {
    fn verify_server_cert(&self, c: &CertificateDer<'_>, _: &[CertificateDer<'_>], _: &ServerName<'_>, _: &[u8], _: UnixTime) -> Result<ServerCertVerified, Error> {
        let seen: String = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, c).as_ref().iter().map(|b| format!("{b:02x}")).collect();
        if seen == self.0 { Ok(ServerCertVerified::assertion()) } else { Err(Error::General("this is another machine".into())) }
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
struct Pc {
    config: Arc<ClientConfig>,
    addresses: Vec<SocketAddr>,
    /// The one of them that answered last.
    good: Arc<Mutex<Option<SocketAddr>>>,
    fingerprint: String,
    token: String,
    name: String,
}

enum Answer {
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
        Ok(Pc { config: Arc::new(config), addresses, good: Arc::default(), fingerprint: fingerprint.to_lowercase(), token: String::new(), name: String::new() })
    }

    fn saved(file: &Path) -> Option<Pc> {
        let v: Value = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
        let addresses: Vec<SocketAddr> = v["addresses"].as_array()?.iter().filter_map(|a| a.as_str()?.parse().ok()).collect();
        let mut pc = Pc::new(v["fingerprint"].as_str()?, addresses).ok()?;
        pc.token = v["token"].as_str()?.to_string();
        pc.name = v["name"].as_str()?.to_string();
        Some(pc)
    }

    /// Names the PC on this phone, whatever it is called and wherever it is.
    fn key(&self) -> String {
        self.fingerprint.chars().take(16).collect()
    }

    fn save(&self, file: &Path) -> std::io::Result<()> {
        let addresses: Vec<String> = self.addresses.iter().map(SocketAddr::to_string).collect();
        write_whole(file, &json!({"fingerprint": self.fingerprint, "addresses": addresses, "token": self.token, "name": self.name}).to_string())
    }

    fn connect(config: Arc<ClientConfig>, address: SocketAddr) -> Result<Line, Fail> {
        let tcp = TcpStream::connect_timeout(&address, LONGEST_CONNECT)?;
        tcp.set_nodelay(true)?;
        let mut wire = Wire { tcp, until: Instant::now() + LONGEST_CONNECT };
        let mut c = ClientConnection::new(config, ServerName::try_from("hearth")?)?;
        while c.is_handshaking() {
            c.complete_io(&mut wire)?;
        }
        wire.until = Instant::now() + LONGEST_ANSWER;
        Ok(StreamOwned::new(c, wire))
    }

    /// The address that answered last, and when it stays silent or fails all the others at once: the first that proves to
    /// be the PC wins. Each address tried costs both sides a handshake.
    fn first(&self) -> Result<Line, Fail> {
        let known = *self.good.lock().unwrap_or_else(PoisonError::into_inner);
        let (tx, rx) = mpsc::channel();
        let try_at = |address: SocketAddr| {
            let (tx, config) = (tx.clone(), self.config.clone());
            // Without room for one more thread the program would end; this way only this address is left out.
            let _ = std::thread::Builder::new().spawn(move || tx.send((address, Pc::connect(config, address))));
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
        self.addresses.iter().filter(|a| Some(**a) != known).for_each(|a| try_at(*a));
        drop(tx);
        for (address, tried) in rx {
            match tried {
                Ok(line) => {
                    *self.good.lock().unwrap_or_else(PoisonError::into_inner) = Some(address);
                    return Ok(line);
                }
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    fn ask(&self, request: &str) -> Result<(u16, Value), Fail> {
        let mut line = self.first()?;
        line.write_all(request.as_bytes())?;
        line.flush()?;
        let mut out = Vec::new();
        line.take(MAX_ANSWER).read_to_end(&mut out)?;
        let text = String::from_utf8(out)?;
        let (head, body) = text.split_once("\r\n\r\n").ok_or("half an answer")?;
        let status = head.split(' ').nth(1).and_then(|c| c.parse().ok()).ok_or("no answer")?;
        Ok((status, serde_json::from_str(body)?))
    }

    fn get(&self, path: &str) -> Result<Answer, Fail> {
        match self.ask(&format!("GET {path} HTTP/1.1\r\nHost: hearth\r\nAuthorization: Bearer {}\r\n\r\n", self.token))? {
            (200, v) => Ok(Answer::Ok(v)),
            (401, _) => Ok(Answer::PutOut),
            (404, _) => Ok(Answer::NotFound),
            (code, _) => Err(format!("answer {code}").into()),
        }
    }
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
    talk: Option<Talk>,
    /// The PC told of something new in the open conversation, or was asked to do something in it.
    talk_moved: bool,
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
        let files = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path());
        let ours = |p: &PathBuf| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("pc-") && n.ends_with(".json"));
        let mut known: Vec<(Pc, PathBuf)> = files.filter(ours).filter_map(|f| Some((Pc::saved(&f)?, f))).collect();
        known.sort_by(|a, b| (a.0.name.to_lowercase(), a.0.key()).cmp(&(b.0.name.to_lowercase(), b.0.key())));
        known.into_iter().map(|(pc, file)| Link::new(pc.key(), file, Some(pc))).collect()
    }

    pub fn pc_name(&self) -> Option<String> {
        self.shared.wanted().pc.as_ref().map(|p| p.name.clone())
    }

    /// Everything that came since the last time. Called every moment while the app is on the screen, which keeps it asking.
    pub fn hear(&self) -> Vec<Said> {
        let was_gone = {
            let mut w = self.shared.wanted();
            let gone = !w.seen.is_some_and(|t| t.elapsed() < GONE_AFTER);
            w.seen = Some(Instant::now());
            gone
        };
        if was_gone {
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
    pub fn act(&self, path: &'static str, mark: String, mut body: Value) {
        let shared = self.shared.clone();
        let Some(pc) = shared.wanted().pc.clone() else { return };
        body["mark"] = json!(mark);
        std::thread::spawn(move || {
            let body = body.to_string();
            let head = format!("POST {path} HTTP/1.1\r\nHost: hearth\r\nAuthorization: Bearer {}\r\nContent-Length: {}\r\n\r\n", pc.token, body.len());
            let request = head + &body;
            let answer = pc.ask(&request).or_else(|_| pc.ask(&request));
            let done = match answer {
                Ok((200, v)) => Ok(v["note"].as_str().map(str::to_string)),
                Ok((401, _)) => Err("The PC no longer knows this phone.".into()),
                Ok((404, _)) => Err("The PC does not show this conversation to this phone, or its Hearth is older.".into()),
                Ok((_, v)) => Err(v["error"].as_str().unwrap_or("The PC did not do it.").to_string()),
                Err(_) => Err("The PC does not answer. Try again: it is never done twice.".into()),
            };
            shared.say(Said::Acted(mark, done));
            shared.wanted().talk_moved = true;
            shared.changed.notify_all();
        });
    }

    /// Forgets the PC. The PC goes on listing this phone until it is removed there.
    pub fn disconnect(&self) {
        let mut w = self.shared.wanted();
        (w.round, w.pc, w.talk) = (w.round + 1, None, None);
        let _ = std::fs::remove_file(&self.shared.file);
        drop(w);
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
        self.shared.wanted().round += 1;
        self.shared.changed.notify_all();
    }
}

fn pair(shared: &Arc<Shared>, offer: Offer, phone: &str) -> Result<String, String> {
    let far = |_: Fail| "The PC does not answer. Is this phone on the same network?".to_string();
    let mut pc = Pc::new(&offer.fingerprint, offer.addresses).map_err(far)?;
    let body = json!({"code": offer.code, "name": phone}).to_string();
    let request = format!("POST /pair HTTP/1.1\r\nHost: hearth\r\nContent-Length: {}\r\n\r\n{body}", body.len());
    let (code, v) = pc.ask(&request).map_err(far)?;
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
    let mut usage_due = Instant::now();
    while shared.on_screen(round) {
        let step = || -> Result<Option<String>, Fail> {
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
            Ok(Some(v["mark"].as_str().unwrap_or_default().to_string()))
        };
        match step() {
            Ok(Some(next)) => {
                if Instant::now() >= usage_due {
                    usage_due = Instant::now() + USAGE_EVERY;
                }
                (mark, failed) = (next, 0);
                shared.say(Said::Reached);
            }
            Ok(None) => return shared.put_out(round),
            Err(_) => {
                failed += 1;
                // Once is a change of network or the app's own rest; twice is out of reach.
                if failed == 2 {
                    shared.say(Said::Lost);
                }
                // What happened meanwhile is not known: all is read again.
                mark.clear();
                shared.rest(Duration::from_millis(match failed {
                    0..20 => 300,
                    20..100 => 2_000,
                    _ => 5_000,
                }));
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
        let id: String = id.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
        let after = next.map_or_else(String::new, |n| format!("&after={n}"));
        let mut every = QUIET_TALK_EVERY;
        match pc.get(&format!("/session?id={id}{after}")) {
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
mod tests {
    use super::*;
    use std::net::TcpListener;

    /// Every request had tried every address, each with a handshake of its own.
    #[test]
    fn the_address_that_answered_is_asked_alone_and_a_dead_one_is_left_behind() {
        let doors = [0, 1].map(|_| TcpListener::bind("127.0.0.1:0").unwrap());
        let at = doors.each_ref().map(|d| d.local_addr().unwrap());
        doors.each_ref().map(|d| d.set_nonblocking(true).unwrap());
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
}
