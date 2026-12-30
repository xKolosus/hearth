//! Where Hearth's window takes orders about pages: loopback, one line in, one line out, with a secret from a file only this
//! user can read. The file also says which process listens and when that started, so that a client never gives the secret to
//! a program that came to use the port later.

use super::protocol::{Envelope, ErrorCode, Fail, Reply, VERSION};
use super::Desk;
use crate::loopback::{Room, Until};
use crate::os::{process_started_filetime, random_token, same_secret};
use crate::paths::HearthPaths;
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Of an order and of an answer.
pub(super) const MAX_LINE: usize = 64 * 1024;
pub(super) const CONNECT_WITHIN: Duration = Duration::from_millis(500);
/// For a whole order to arrive, and for an answer to be taken.
pub(super) const LINE_WITHIN: Duration = Duration::from_secs(2);
const AT_ONCE: usize = 16;
/// How long a door that closes waits for the answers it owes.
const LAST_ANSWERS_WITHIN: Duration = Duration::from_secs(1);

/// What `dev-pages.json` says. No `Debug`: it holds the secret.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Listens {
    pub(super) port: u16,
    pub(super) token: String,
    pub(super) pid: u32,
    pub(super) started: Option<u64>,
}

pub(super) fn listens_path(paths: &HearthPaths) -> PathBuf {
    paths.hearth_state_dir.join("dev-pages.json")
}

impl Listens {
    pub(super) fn read(path: &Path) -> Option<Listens> {
        serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
    }

    /// Whether the process that wrote this still runs, and not another one that got its number.
    pub(super) fn is_alive(&self) -> bool {
        match (self.started, process_started_filetime(self.pid)) {
            (Some(then), Some(now)) => then == now,
            // Only Windows tells when a process started.
            (None, None) => !cfg!(windows) && crate::os::is_pid_alive(self.pid),
            _ => false,
        }
    }
}

/// What is read of an order before its secret is checked.
#[derive(Deserialize)]
struct Head {
    v: u32,
    token: String,
}

/// The open door. Dropped, it closes: its file goes, and what it was asked before still gets its answer.
pub struct DevDoor {
    port: u16,
    path: PathBuf,
    listens: Listens,
    closed: Arc<AtomicBool>,
    answering: Arc<AtomicUsize>,
}

struct Answering(Arc<AtomicUsize>);

impl Drop for Answering {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl DevDoor {
    /// Opens it for `desk`, which from then on lets no page load this door's port.
    pub fn open(paths: &HearthPaths, desk: Arc<Desk>) -> Result<DevDoor, String> {
        let ports = desk.ports().clone();
        open_with(paths, move |port| ports.add(port), move |asked| desk.handle(&asked))
    }

    pub fn port(&self) -> u16 {
        self.port
    }
}

/// `learn_port` is called before anyone can know of the door; `carry_out` gets every order that came with the secret.
pub(super) fn open_with(
    paths: &HearthPaths,
    learn_port: impl FnOnce(u16),
    carry_out: impl Fn(Envelope) -> Reply + Send + Sync + 'static,
) -> Result<DevDoor, String> {
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| format!("listen: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    learn_port(port);
    let pid = std::process::id();
    let listens = Listens { port, token: random_token()?, pid, started: process_started_filetime(pid) };
    let path = listens_path(paths);
    let text = serde_json::to_string(&listens).map_err(|e| e.to_string())?;
    write_private(&path, &text).map_err(|e| format!("write {}: {e}", path.display()))?;
    let door = DevDoor { port, path, listens, closed: Arc::default(), answering: Arc::default() };
    let (closed, answering, token) = (Arc::clone(&door.closed), Arc::clone(&door.answering), door.listens.token.clone());
    let carry_out = Arc::new(carry_out);
    let listen = move || {
        let room = Room::new(AT_ONCE);
        for next in listener.incoming() {
            if closed.load(Ordering::SeqCst) {
                return;
            }
            let stream = match next {
                Ok(s) => s,
                Err(_) => {
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                }
            };
            let Some(place) = room.enter() else { continue };
            let (carry_out, token, answering) = (Arc::clone(&carry_out), token.clone(), Arc::clone(&answering));
            // Without a thread for it the order is lost; whoever sent it sees the connection close.
            let _ = std::thread::Builder::new().name("page-order".into()).spawn(move || {
                let _place = place;
                take_order(stream, &token, &answering, &*carry_out)
            });
        }
    };
    // Without it nobody would answer: then the door that is dropped here takes its file along.
    std::thread::Builder::new().name("page-door".into()).spawn(listen).map_err(|e| format!("start the door: {e}"))?;
    Ok(door)
}

impl Drop for DevDoor {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::SeqCst);
        // Another window may have put its own there since.
        if Listens::read(&self.path).as_ref() == Some(&self.listens) {
            let _ = std::fs::remove_file(&self.path);
        }
        // Wakes the thread that listens, which then goes.
        let _ = TcpStream::connect_timeout(&at(self.port), CONNECT_WITHIN);
        let until = Instant::now() + LAST_ANSWERS_WITHIN;
        while self.answering.load(Ordering::SeqCst) > 0 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

pub(super) fn at(port: u16) -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], port))
}

/// One line of at most [`MAX_LINE`] bytes that is whole before `end`.
pub(super) fn read_line(stream: &TcpStream, end: Instant) -> std::io::Result<String> {
    let from = Until { stream: stream.try_clone()?, end: Some(end) };
    let mut line = String::new();
    BufReader::new(from.take(MAX_LINE as u64 + 1)).read_line(&mut line)?;
    if line.len() > MAX_LINE {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    // One that ends without its line break was cut off.
    if line.ends_with('\n') { Ok(line) } else { Err(std::io::ErrorKind::UnexpectedEof.into()) }
}

fn take_order(mut stream: TcpStream, token: &str, answering: &Arc<AtomicUsize>, carry_out: &dyn Fn(Envelope) -> Reply) -> Option<()> {
    stream.set_write_timeout(Some(LINE_WITHIN)).ok()?;
    let line = match read_line(&stream, Instant::now() + LINE_WITHIN) {
        Ok(line) => line,
        Err(e) if e.kind() == std::io::ErrorKind::InvalidData => return answer(&mut stream, &no(ErrorCode::BadRequest, "The order is too long, or not text.")),
        Err(_) => return None,
    };
    let right = |h: &Head| same_secret(&h.token, token);
    let Some(head) = serde_json::from_str::<Head>(&line).ok().filter(right) else {
        return answer(&mut stream, &no(ErrorCode::Refused, "The secret is not the right one."));
    };
    if head.v != VERSION {
        return answer(&mut stream, &no(ErrorCode::BadRequest, "This program and Hearth's window are of different versions. Install one version, then open Hearth again."));
    }
    let Ok(asked) = serde_json::from_str::<Envelope>(&line) else {
        return answer(&mut stream, &no(ErrorCode::BadRequest, "Hearth's window does not know this order."));
    };
    answering.fetch_add(1, Ordering::SeqCst);
    let _answering = Answering(Arc::clone(answering));
    let reply = carry_out(asked);
    answer(&mut stream, &reply)
}

fn no(code: ErrorCode, say: &str) -> Reply {
    Err(Fail::new(code, say)).into()
}

fn answer(stream: &mut TcpStream, reply: &Reply) -> Option<()> {
    let mut line = serde_json::to_string(reply).ok()?;
    if line.len() >= MAX_LINE {
        line = serde_json::to_string(&no(ErrorCode::Engine, "The answer is too long to pass on.")).ok()?;
    }
    line.push('\n');
    stream.write_all(line.as_bytes()).ok()
}

/// Whole or not at all, and for this user alone before the secret is in it.
fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    let _ = std::fs::remove_file(&tmp);
    std::fs::File::create(&tmp)?;
    only_for_this_user(&tmp);
    let kept = std::fs::write(&tmp, text).and_then(|()| std::fs::read_to_string(&tmp)).is_ok_and(|t| t == text);
    if !kept {
        // The rights went to someone else, by a name that means another account too. The folder's own are what `serve.json`
        // has: `~/.hearth` is private already.
        let _ = std::fs::remove_file(&tmp);
        std::fs::write(&tmp, text)?;
    }
    std::fs::rename(&tmp, path)
}

fn only_for_this_user(file: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o600));
    }
    #[cfg(windows)]
    {
        let named = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty() && !v.contains(['"', '&', '|', ';', ':']));
        let Some(user) = named("USERNAME") else { return };
        let user = named("USERDOMAIN").map_or(user.clone(), |domain| format!("{domain}\\{user}"));
        let icacls = std::env::var_os("SystemRoot").map(|root| PathBuf::from(root).join("System32").join("icacls.exe"));
        let mut cmd = std::process::Command::new(icacls.unwrap_or_else(|| "icacls.exe".into()));
        cmd.arg(file).args(["/inheritance:r", "/grant:r"]).arg(format!("{user}:F"));
        crate::model::hide_console_window(&mut cmd);
        let _ = cmd.output();
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::client::DevClient;
    use super::super::protocol::{Op, TabId};
    use super::*;
    use serde_json::{json, Value};

    pub(crate) fn paths(dir: &Path) -> HearthPaths {
        HearthPaths { agy_brain_dir: dir.join("agy"), claude_projects_dir: dir.join("claude"), hearth_state_dir: dir.join("state"), code_roots: Vec::new() }
    }

    /// A door that says who asked, and for what.
    fn echo(paths: &HearthPaths) -> DevDoor {
        open_with(paths, |_| {}, |asked| Reply::Ok { data: json!({ "session": asked.session, "project": asked.project, "op": asked.op }) }).unwrap()
    }

    fn close(tab: &str) -> Op {
        Op::Close { tab: TabId(tab.into()) }
    }

    /// Sends `line` as it is and reads the answer.
    fn knock(port: u16, line: &str) -> Option<Reply> {
        let mut stream = TcpStream::connect_timeout(&at(port), CONNECT_WITHIN).unwrap();
        stream.write_all(line.as_bytes()).ok()?;
        serde_json::from_str(&read_line(&stream, Instant::now() + LINE_WITHIN * 2).ok()?).ok()
    }

    fn envelope(token: &str, v: u32, op: Value) -> String {
        format!("{}\n", json!({ "v": v, "token": token, "session": "s", "op": op }))
    }

    fn refused(reply: Option<Reply>) -> ErrorCode {
        reply.expect("an answer").into_result().unwrap_err().code
    }

    #[test]
    fn an_order_goes_over_and_its_answer_comes_back() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = paths(tmp.path());
        let door = echo(&paths);
        let client = DevClient::find(&paths).unwrap();
        let said = client.ask("me", Some("proj"), close("t4")).unwrap();
        assert_eq!(said, json!({ "session": "me", "project": "proj", "op": { "close": { "tab": "t4" } } }));
        assert_eq!(client.ask("me", None, close("t5")).unwrap()["project"], Value::Null, "one client asks more than once");
        drop(door);
        assert!(!listens_path(&paths).exists() && !listens_path(&paths).with_extension("tmp").exists());
        assert!(client.ask("me", None, close("t5")).unwrap_err().say.contains("not open"));
    }

    #[test]
    fn only_the_secret_opens() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = paths(tmp.path());
        let door = echo(&paths);
        let token = door.listens.token.clone();
        let op = || json!({ "list": {} });
        let almost = format!("{}x", &token[..token.len() - 1]);
        for wrong in ["", "x", &almost, &format!("{token}0")] {
            assert_eq!(refused(knock(door.port(), &envelope(wrong, VERSION, op()))), ErrorCode::Refused);
        }
        assert_eq!(refused(knock(door.port(), "what?\n")), ErrorCode::Refused);
        assert_eq!(refused(knock(door.port(), &envelope("x", 9, json!("unknown")))), ErrorCode::Refused, "a stranger learns nothing else");
        assert_eq!(refused(knock(door.port(), &envelope(&token, 9, op()))), ErrorCode::BadRequest);
        assert_eq!(refused(knock(door.port(), &envelope(&token, VERSION, json!({ "format_disk": {} })))), ErrorCode::BadRequest);
        assert!(knock(door.port(), &envelope(&token, VERSION, op())).unwrap().into_result().is_ok());
    }

    #[test]
    fn an_order_too_long_is_not_read_to_its_end() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = paths(tmp.path());
        let door = echo(&paths);
        let long = envelope(&door.listens.token, VERSION, json!({ "list": {}, "pad": "x".repeat(MAX_LINE) }));
        // Windows may drop the answer with the rest that was not read.
        assert!(!matches!(knock(door.port(), &long), Some(Reply::Ok { .. })));
        let big = Op::Open { url: "x".repeat(MAX_LINE), viewport: Default::default(), label: None };
        let client = DevClient::find(&paths).unwrap();
        assert_eq!(client.ask("s", None, big).unwrap_err().code, ErrorCode::BadRequest);
        assert!(client.ask("s", None, close("t1")).is_ok(), "the door still answers");
    }

    #[test]
    fn an_answer_too_long_is_said_to_be() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = paths(tmp.path());
        let _door = open_with(&paths, |_| {}, |_| Reply::Ok { data: json!("x".repeat(MAX_LINE)) }).unwrap();
        let fail = DevClient::find(&paths).unwrap().ask("s", None, close("t1")).unwrap_err();
        assert!(fail.say.contains("too long"), "{fail:?}");
    }

    #[test]
    fn a_caller_that_drips_is_sent_away_and_keeps_nobody_waiting() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = paths(tmp.path());
        let door = echo(&paths);
        let mut slow = TcpStream::connect_timeout(&at(door.port()), CONNECT_WITHIN).unwrap();
        let mut other = slow.try_clone().unwrap();
        let dripping = std::thread::spawn(move || (0..100).all(|_| {
            std::thread::sleep(Duration::from_millis(50));
            slow.write_all(b" ").is_ok()
        }));
        assert!(DevClient::find(&paths).unwrap().ask("s", None, close("t1")).is_ok());
        let started = Instant::now();
        other.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
        let ended = other.read(&mut [0; 8]);
        assert!(!matches!(ended, Ok(n) if n > 0), "{ended:?}");
        assert!(started.elapsed() < Duration::from_secs(4), "{:?}", started.elapsed());
        assert!(!dripping.join().unwrap(), "its connection is closed");
    }

    #[test]
    fn the_secret_is_not_given_to_a_process_that_came_later() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = paths(tmp.path());
        let stranger = TcpListener::bind("127.0.0.1:0").unwrap();
        stranger.set_nonblocking(true).unwrap();
        let port = stranger.local_addr().unwrap().port();
        let pid = std::process::id();
        let started = process_started_filetime(pid);
        std::fs::create_dir_all(&paths.hearth_state_dir).unwrap();
        // The same number with another start, one without a start, and one that runs no more.
        for (pid, started) in [(pid, Some(started.unwrap_or(5) + 1)), (0xFFFF_FFF0, started), (0xFFFF_FFF0, None)] {
            let old = Listens { port, token: "secret".into(), pid, started };
            std::fs::write(listens_path(&paths), serde_json::to_string(&old).unwrap()).unwrap();
            let said = DevClient::find(&paths).and_then(|c| c.ask("s", None, close("t1"))).unwrap_err().say;
            assert_eq!(said, "Hearth's window is not open, so there is no page browser. Open Hearth and run this again.");
            assert_eq!(stranger.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock, "nobody even knocked");
        }
    }

    #[test]
    fn a_door_that_closes_leaves_the_file_of_a_newer_one() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = paths(tmp.path());
        let (old, new) = (echo(&paths), echo(&paths));
        drop(old);
        assert!(DevClient::find(&paths).unwrap().ask("s", None, close("t1")).is_ok());
        drop(new);
        assert!(!listens_path(&paths).exists());
    }

    #[test]
    fn the_port_is_known_before_the_door_answers() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = paths(tmp.path());
        let mut learned = 0;
        let door = open_with(&paths, |port| learned = port, |_| Reply::Ok { data: Value::Null }).unwrap();
        assert_eq!(learned, door.port());
    }
}
