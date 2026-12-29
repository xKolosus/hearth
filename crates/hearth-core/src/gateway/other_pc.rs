//! Watches another PC: this Hearth reads there what a phone may read, and nothing more. It talks only to the machine whose
//! certificate the pasted code named, always encrypted, and proves itself with the token that pairing gave.
//!
//! Each PC has threads of its own, which tell what came ([`Said`]). One request waits at the PC for the next change, and
//! only what changed is read again; the open conversation is asked for beside it. What agents wrote on another PC is no
//! instruction and no address here: it arrives as plain text, without invisible characters.

use super::http::Wire;
use super::machines::{self, MachineEntry};
use super::sha256::sha256;
use super::store::is_unsafe_char;
use crate::key_store::SecretKey;
use crate::key_vault::{self, Vault};
use crate::model::Provider;
use crate::platforms::PlatformId;
use chrono::{DateTime, Utc};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::aws_lc_rs::default_provider;
use rustls::crypto::verify_tls13_signature;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{CertificateError, ClientConfig, ClientConnection, DigitallySignedStruct, Error, SignatureScheme, StreamOwned};
use serde_json::Value;
use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

const LONGEST_CONNECT: Duration = Duration::from_secs(3);
/// How long the address that answered last is tried alone.
const HEAD_START: Duration = Duration::from_millis(400);
const LONGEST_ANSWER: Duration = Duration::from_secs(10);
/// The PC answers a waiting request after 25 s at the latest.
const LONGEST_WAITING: Duration = Duration::from_secs(35);
/// Larger than any answer of a gateway's.
const MAX_ANSWER: usize = 4 << 20;
/// How soon a request that waits notices that it is over.
const CHECK_EVERY: Duration = Duration::from_millis(250);
/// Whoever watches asks for news every moment ([`Link::hear`]); after this long without it, nobody looks.
const GONE_AFTER: Duration = Duration::from_secs(5);
/// How often the open conversation is asked for.
const TALK_EVERY: Duration = Duration::from_millis(1_500);
/// How often a PC is asked whether it is still there. A request that waits there does not notice when it falls asleep.
const PULSE_EVERY: Duration = Duration::from_secs(5);
const MAX_SESSIONS: usize = 1_000;
/// At least this long between two requests of one kind, whatever the PC answers.
const BREATH: Duration = Duration::from_millis(60);
/// Told of changes this fast many times in a row, it asks less and less often, down to about once a second.
const TOO_FAST: Duration = Duration::from_millis(500);
const LONGEST_BREATH: u32 = 16;
/// More parts than a long conversation has: from here on they come once a second.
const MANY_PARTS: u32 = 60;
/// What may wait to be heard; a PC that says more is not listened to meanwhile.
const MAX_UNHEARD: usize = 16;
const MAX_ITEMS: usize = 500;
const MAX_TEXT: usize = 60_000;
const MAX_QUESTIONS: usize = 10;
const MAX_OPTIONS: usize = 20;

/// What another PC told.
#[derive(Debug, Clone, PartialEq)]
pub enum Said {
    Sessions(Vec<OtherSession>),
    /// The open conversation, for the request with this number.
    Page(u64, OtherPage),
    /// The open conversation can no longer be seen.
    NoPage(u64),
    Reached,
    Lost,
    /// This PC has no token for it, or it no longer knows this PC: it has to be connected again.
    PutOut,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OtherSession {
    pub id: String,
    pub title: String,
    pub project: String,
    pub provider: Provider,
    /// It waits for its person.
    pub needs_you: bool,
    /// What it does now; `None` when it rests.
    pub doing: Option<String>,
    pub last: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Who {
    Person,
    Agent,
    Tool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OtherItem {
    pub who: Who,
    pub text: String,
    pub at: Option<DateTime<Utc>>,
}

/// What is new in a conversation since the page before, or all of its end when `fresh`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OtherPage {
    pub items: Vec<OtherItem>,
    /// Questions that wait for the person, each with its choices.
    pub questions: Vec<(String, Vec<String>)>,
    /// There is more before the first item, on that PC.
    pub older: bool,
    pub fresh: bool,
    pub note: Option<String>,
}

fn list<'a>(v: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    v[key].as_array().into_iter().flatten()
}

fn line(v: &Value, max: usize) -> Option<String> {
    let clean: String = v.as_str()?.chars().filter(|c| !is_unsafe_char(*c)).take(max).collect();
    Some(clean.trim().to_string()).filter(|s| !s.is_empty())
}

/// Several lines. The two joiners stay: some scripts are not written without them.
fn text(v: &Value, max: usize) -> String {
    v.as_str().unwrap_or_default().chars().filter(|c| !is_unsafe_char(*c) || matches!(c, '\n' | '\t' | '\u{200C}' | '\u{200D}')).take(max).collect()
}

/// Never by [`Provider::from_db_text`], which keeps every platform's name it is given for good.
fn provider(v: &Value) -> Option<Provider> {
    let s = v.as_str()?;
    Provider::ALL.iter().copied().find(|p| p.db_text() == s).or_else(|| PlatformId::known_from_db_text(s).map(Provider::Added))
}

fn time(v: &Value) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(v.as_str()?).ok().map(|t| t.with_timezone(&Utc))
}

/// A session of an assistant this Hearth does not know is left out: it comes from a newer one.
fn sessions(v: &Value) -> Vec<OtherSession> {
    let one = |s: &Value| {
        Some(OtherSession {
            id: s["id"].as_str().filter(|id| id.len() <= 200)?.to_string(),
            title: line(&s["title"], 200).unwrap_or_else(|| "Untitled".into()),
            project: line(&s["project"], 80).unwrap_or_default(),
            provider: provider(&s["provider"])?,
            needs_you: s["needs_you"] == true || s["question"] == true,
            doing: line(&s["doing"], 300),
            last: time(&s["last_activity"]),
        })
    };
    list(v, "sessions").filter_map(one).take(MAX_SESSIONS).collect()
}

fn page(v: &Value) -> OtherPage {
    let item = |i: &Value| {
        let who = match i["who"].as_str()? {
            "you" => Who::Person,
            "tool" => Who::Tool,
            "agent" => Who::Agent,
            _ => return None,
        };
        let text = text(&i["text"], MAX_TEXT);
        (!text.is_empty()).then(|| OtherItem { who, text, at: time(&i["at"]) })
    };
    OtherPage {
        items: list(v, "items").take(MAX_ITEMS).filter_map(item).collect(),
        questions: list(v, "questions")
            .take(MAX_QUESTIONS)
            .map(|q| (text(&q["text"], 4_000), list(q, "options").take(MAX_OPTIONS).filter_map(|o| line(o, 300)).collect()))
            .collect(),
        older: v["older"] == true,
        fresh: v["fresh"] == true,
        note: line(&v["note"], 300),
    }
}

type Fail = Box<dyn std::error::Error + Send + Sync>;

/// This one certificate, and proof that the other side holds its key.
#[derive(Debug)]
struct Pin(String);

impl ServerCertVerifier for Pin {
    fn verify_server_cert(&self, shown: &CertificateDer<'_>, _: &[CertificateDer<'_>], _: &ServerName<'_>, _: &[u8], _: UnixTime) -> Result<ServerCertVerified, Error> {
        let fingerprint: String = sha256(shown).iter().map(|b| format!("{b:02x}")).collect();
        if fingerprint == self.0 {
            return Ok(ServerCertVerified::assertion());
        }
        Err(CertificateError::ApplicationVerificationFailure.into())
    }

    fn verify_tls12_signature(&self, _: &[u8], _: &CertificateDer<'_>, _: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, Error> {
        Err(Error::General("TLS 1.3 only".into()))
    }

    fn verify_tls13_signature(&self, said: &[u8], by: &CertificateDer<'_>, signed: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(said, by, signed, &default_provider().signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        default_provider().signature_verification_algorithms.supported_schemes()
    }
}

type Secured = StreamOwned<ClientConnection, Wire>;

/// Where another PC is, and how it is known.
#[derive(Clone)]
pub(super) struct Pc {
    config: Arc<ClientConfig>,
    addresses: Vec<SocketAddr>,
    /// The one of them that answered last.
    good: Arc<Mutex<Option<SocketAddr>>>,
}

enum Answer {
    Ok(Value),
    /// The token is no longer good.
    PutOut,
    NotFound,
}

impl Pc {
    pub(super) fn new(fingerprint: &str, addresses: Vec<SocketAddr>) -> Result<Pc, String> {
        let config = ClientConfig::builder_with_provider(Arc::new(default_provider()))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|e| e.to_string())?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(Pin(fingerprint.to_lowercase())))
            .with_no_client_auth();
        Ok(Pc { config: Arc::new(config), addresses, good: Arc::default() })
    }

    fn connect(config: Arc<ClientConfig>, address: SocketAddr) -> Result<Secured, Fail> {
        let tcp = TcpStream::connect_timeout(&address, LONGEST_CONNECT)?;
        tcp.set_nodelay(true)?;
        // For the whole of it: one that sends a byte now and then gets no more time.
        let mut wire = Wire { tcp, deadline: Instant::now() + LONGEST_CONNECT };
        let mut tls = ClientConnection::new(config, ServerName::try_from("hearth")?)?;
        while tls.is_handshaking() {
            tls.complete_io(&mut wire)?;
        }
        Ok(StreamOwned::new(tls, wire))
    }

    /// The address that answered last, and when it stays silent or fails all the others at once: the first that proves to
    /// be the PC wins. Each address tried costs both sides a handshake.
    fn first(&self) -> Result<Secured, Fail> {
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

    /// `goes_on` is asked all the while: false ends it. Closing the socket from another thread would not, on Windows, when
    /// the other side is asleep.
    fn ask(&self, request: &str, longest: Duration, goes_on: impl Fn() -> bool) -> Result<(u16, Value), Fail> {
        let mut line = self.first()?;
        line.sock.deadline = Instant::now() + LONGEST_CONNECT;
        line.write_all(request.as_bytes())?;
        line.flush()?;
        let until = Instant::now() + longest;
        let (mut out, mut part) = (Vec::new(), [0u8; 16 * 1024]);
        loop {
            if Instant::now() > until || !goes_on() {
                return Err("no answer".into());
            }
            line.sock.deadline = Instant::now() + CHECK_EVERY;
            match line.read(&mut part) {
                Ok(0) => break,
                Ok(n) => out.extend_from_slice(&part[..n]),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => {}
                Err(e) => return Err(e.into()),
            }
            if out.len() > MAX_ANSWER {
                return Err("too long".into());
            }
        }
        let text = String::from_utf8(out)?;
        let (head, body) = text.split_once("\r\n\r\n").ok_or("half an answer")?;
        let status = head.split(' ').nth(1).and_then(|c| c.parse().ok()).ok_or("no answer")?;
        Ok((status, serde_json::from_str(body)?))
    }

    pub(super) fn post(&self, path: &str, body: &Value) -> Result<(u16, Value), String> {
        let body = body.to_string();
        let request = format!("POST {path} HTTP/1.1\r\nHost: hearth\r\nContent-Length: {}\r\n\r\n{body}", body.len());
        self.ask(&request, LONGEST_ANSWER, || true).map_err(|e| e.to_string())
    }

    fn get_with(&self, path: &str, token: &SecretKey, longest: Duration, goes_on: impl Fn() -> bool) -> Result<Answer, Fail> {
        let request = format!("GET {path} HTTP/1.1\r\nHost: hearth\r\nAuthorization: Bearer {}\r\n\r\n", token.expose());
        match self.ask(&request, longest, goes_on)? {
            (200, v) => Ok(Answer::Ok(v)),
            (401, _) => Ok(Answer::PutOut),
            (404, _) => Ok(Answer::NotFound),
            (code, _) => Err(format!("answer {code}").into()),
        }
    }

    fn get(&self, path: &str, token: &SecretKey) -> Result<Answer, Fail> {
        self.get_with(path, token, LONGEST_ANSWER, || true)
    }
}

/// How long another PC takes to answer, or why it does not.
pub fn probe(m: &MachineEntry) -> Result<Duration, String> {
    probe_in(m, key_vault::vault())
}

pub(super) fn probe_in(m: &MachineEntry, vault: Option<&Vault>) -> Result<Duration, String> {
    const AGAIN: &str = "connect it again";
    let fingerprint = m.fingerprint.as_deref().ok_or(AGAIN)?;
    let token = machines::token(vault, fingerprint)?.ok_or(AGAIN)?;
    let pc = Pc::new(fingerprint, m.addresses.clone())?;
    let t = Instant::now();
    match pc.get("/env", &token).map_err(|e| e.to_string())? {
        Answer::Ok(_) => Ok(t.elapsed()),
        _ => Err(AGAIN.into()),
    }
}

#[derive(Default)]
struct Wanted {
    /// Nobody watches this PC any more: its threads end.
    over: bool,
    seen: Option<Instant>,
    /// The open conversation and the number of the request for it.
    talk: Option<(String, u64)>,
    /// The request that waits for a change is to end: the PC did not answer another one.
    cut: bool,
}

struct Shared {
    wanted: Mutex<Wanted>,
    changed: Condvar,
    say: Mutex<SyncSender<Said>>,
}

impl Shared {
    fn wanted(&self) -> MutexGuard<'_, Wanted> {
        self.wanted.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn say(&self, said: Said) {
        let _ = self.say.lock().unwrap_or_else(PoisonError::into_inner).send(said);
    }

    /// Waits until somebody looks. False when it is over.
    fn is_watched(&self) -> bool {
        let mut w = self.wanted();
        loop {
            if w.over {
                return false;
            }
            if w.seen.is_some_and(|t| t.elapsed() < GONE_AFTER) {
                return true;
            }
            w = self.changed.wait(w).unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Rests at most this long, less when it is over.
    fn rest(&self, time: Duration) {
        let _ = self.changed.wait_timeout_while(self.wanted(), time, |w| !w.over);
    }

    fn waits_on(&self) -> bool {
        let w = self.wanted();
        !w.over && !w.cut
    }

    fn end(&self) {
        self.wanted().over = true;
        self.changed.notify_all();
    }
}

/// Another PC that is being watched. Dropped, it is no longer asked for anything.
pub struct Link {
    shared: Arc<Shared>,
    said: Receiver<Said>,
    talks: u64,
}

impl Link {
    pub fn new(pc: &MachineEntry) -> Link {
        Link::with(pc, key_vault::vault())
    }

    pub(super) fn with(m: &MachineEntry, vault: Option<&'static Vault>) -> Link {
        let (say, said) = mpsc::sync_channel(MAX_UNHEARD);
        let shared = Arc::new(Shared { wanted: Mutex::default(), changed: Condvar::new(), say: Mutex::new(say) });
        let (s, m) = (shared.clone(), m.clone());
        std::thread::spawn(move || {
            let pc = m.fingerprint.as_deref().and_then(|f| Some((f, Pc::new(f, m.addresses.clone()).ok()?)));
            // The store can take seconds, so it is not asked on the window's thread.
            let known = pc.and_then(|(fingerprint, pc)| Some((fingerprint, pc, token_of(&s, vault, fingerprint)?)));
            let Some((fingerprint, pc, token)) = known else { return s.say(Said::PutOut) };
            let token = Arc::new(token);
            let (beside, other, its) = (s.clone(), pc.clone(), token.clone());
            std::thread::spawn(move || follow_talk(&beside, &other, &its));
            if follow_changes(&s, &pc, &token) {
                machines::forget_token(vault, fingerprint, &token);
                s.end();
                s.say(Said::PutOut);
            }
        });
        Link { shared, said, talks: 0 }
    }

    /// Everything that came since the last time. Called every second or so, which keeps it asking.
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
        // The parts of one conversation as one, so it is drawn once. No more than there can be now: it goes on sending.
        let mut out: Vec<Said> = Vec::new();
        for said in self.said.try_iter().take(MAX_UNHEARD) {
            match (out.last_mut(), said) {
                (Some(Said::Page(a, before)), Said::Page(b, mut page)) if *a == b && !page.fresh => {
                    before.items.append(&mut page.items);
                    (before.questions, before.note) = (page.questions, page.note);
                }
                (_, said) => out.push(said),
            }
        }
        out
    }

    /// The open conversation from now on, or none; its pages carry the number this returns.
    pub fn talk(&mut self, id: Option<&str>) -> u64 {
        self.talks += 1;
        self.shared.wanted().talk = id.map(|id| (id.to_string(), self.talks));
        self.shared.changed.notify_all();
        self.talks
    }

    /// Says whether its threads have ended, also once it is dropped.
    #[cfg(test)]
    pub(super) fn has_ended(&self) -> impl Fn() -> bool {
        let shared = Arc::downgrade(&self.shared);
        move || shared.strong_count() == 0
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.shared.end();
    }
}

/// The token, or `None` when there is none. A store that cannot be read now is asked again.
fn token_of(shared: &Shared, vault: Option<&Vault>, fingerprint: &str) -> Option<SecretKey> {
    while shared.is_watched() {
        match machines::token(vault, fingerprint) {
            Ok(token) => return token,
            Err(_) => shared.say(Said::Lost),
        }
        shared.rest(Duration::from_secs(5));
    }
    None
}

/// Until it is over, or true when the PC no longer knows this one.
fn follow_changes(shared: &Shared, pc: &Pc, token: &SecretKey) -> bool {
    let (mut mark, mut failed) = (String::new(), 0u32);
    let (mut heard, mut fast) = (Instant::now(), 0u32);
    while shared.is_watched() {
        let step = || -> Result<Option<String>, Fail> {
            // Without a mark everything is read.
            let path = if mark.is_empty() { "/changes".into() } else { format!("/changes?since={mark}") };
            shared.wanted().cut = false;
            let v = match pc.get_with(&path, token, LONGEST_WAITING, || shared.waits_on())? {
                Answer::Ok(v) => v,
                Answer::PutOut => return Ok(None),
                Answer::NotFound => return Err("this is no gateway".into()),
            };
            if list(&v, "read").any(|r| r == "sessions") {
                match pc.get("/sessions", token)? {
                    Answer::Ok(v) => shared.say(Said::Sessions(sessions(&v))),
                    Answer::PutOut => return Ok(None),
                    Answer::NotFound => {}
                }
            }
            // It goes back into a request line.
            let next = v["mark"].as_str().filter(|m| m.len() <= 100 && m.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)));
            Ok(Some(next.ok_or("no mark")?.to_string()))
        };
        match step() {
            Ok(Some(next)) => {
                if mark.is_empty() {
                    shared.say(Said::Reached);
                }
                (mark, failed) = (next, 0);
                fast = if heard.elapsed() < TOO_FAST { (fast + 1).min(LONGEST_BREATH) } else { 1 };
                shared.rest(BREATH * fast);
                heard = Instant::now();
            }
            Ok(None) => return true,
            Err(_) => {
                failed += 1;
                // Once is a change of network; twice is out of reach.
                if failed == 2 {
                    shared.say(Said::Lost);
                }
                // What happened meanwhile is not known: all is read again.
                mark.clear();
                shared.rest(Duration::from_millis(if failed < 20 { 300 } else { 3_000 }));
            }
        }
    }
    false
}

/// Asks for the open conversation, or with none open only whether the PC is there.
fn follow_talk(shared: &Shared, pc: &Pc, token: &SecretKey) {
    let (mut number, mut next, mut parts) = (0, None::<u64>, 0u32);
    while shared.is_watched() {
        let talk = shared.wanted().talk.clone();
        let n = talk.as_ref().map_or(0, |(_, n)| *n);
        if n != number {
            (number, next, parts) = (n, None, 0);
        }
        let path = match &talk {
            Some((id, _)) => {
                let id: String = id.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
                format!("/session?id={id}{}", next.map_or_else(String::new, |n| format!("&after={n}")))
            }
            None => "/env".into(),
        };
        match pc.get(&path, token) {
            Ok(Answer::Ok(v)) if talk.is_some() => {
                next = v["next"].as_u64().or(next);
                shared.say(Said::Page(n, page(&v)));
                if v["more"] == true {
                    parts += 1;
                    shared.rest(if parts < MANY_PARTS { BREATH } else { BREATH * LONGEST_BREATH });
                    continue;
                }
            }
            Ok(Answer::NotFound) if talk.is_some() => shared.say(Said::NoPage(n)),
            // The other thread learns the same when it asks.
            Ok(Answer::PutOut) | Err(_) => shared.wanted().cut = true,
            Ok(_) => {}
        }
        // Another conversation is asked for at once.
        let same = |w: &mut Wanted| !w.over && w.talk.as_ref().map_or(0, |(_, now)| *now) == n;
        let _ = shared.changed.wait_timeout_while(shared.wanted(), if talk.is_some() { TALK_EVERY } else { PULSE_EVERY }, same);
    }
}
