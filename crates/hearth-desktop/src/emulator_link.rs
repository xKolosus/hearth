//! The Android emulator's own channel for programs on this PC: its screen as it changes, and fingers and keys as they
//! happen. It is gRPC over HTTP/2 without encryption, on this PC only, and asks for the word the running emulator left in
//! its file for them. Only the four calls Hearth needs, so no library: the emulator's `emulator_controller.proto` is the
//! reference.

use std::io::{self, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::PathBuf;
use std::time::Duration;

const DATA: u8 = 0;
const HEADERS: u8 = 1;
const RESET: u8 = 3;
const SETTINGS: u8 = 4;
const PING: u8 = 6;
const GO_AWAY: u8 = 7;
const WINDOW: u8 = 8;
const LAST: u8 = 1;
const HEADERS_END: u8 = 4;
const ACK: u8 = 1;
/// A picture of the largest size asked for, with room to spare.
const MOST: usize = 40_000_000;

/// A running emulator's port and word.
pub struct Door {
    port: u16,
    word: String,
}

/// Execution states accepted by `EmulatorController/setVmState` (`VmRunState.RunState`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VmState {
    Running = 1,
    Paused = 3,
    Shutdown = 5,
}

/// One connection: a stream of pictures, or calls one after the other.
pub struct Link {
    out: TcpStream,
    read: BufReader<TcpStream>,
    authority: String,
    word: String,
    call: u32,
    /// Bytes of the answer not yet taken apart.
    held: Vec<u8>,
}

pub struct Picture {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

/// The door of the emulator that adb names `serial`; `None` when it keeps none.
pub fn door(serial: &str) -> Option<Door> {
    find_note(serial, read_door)
}

/// What the person called that emulator, where adb knows only the kind of phone it plays.
pub fn name(serial: &str) -> Option<String> {
    find_note(serial, read_name)
}

/// The host PID of the running emulator process (`pid_<N>.ini`) for `serial`.
pub fn pid(serial: &str) -> Option<u32> {
    let console = serial.strip_prefix("emulator-")?;
    let notes = std::fs::read_dir(running_folder()?).ok()?.flatten().map(|e| e.path());
    notes.filter(|p| p.extension().is_some_and(|e| e == "ini")).find_map(|p| {
        let note = std::fs::read_to_string(&p).ok()?;
        let pid = pid_from_filename(p.file_name()?.to_str()?)?;
        (of(&note, "port.serial")? == console).then_some(pid)
    })
}

fn pid_from_filename(name: &str) -> Option<u32> {
    name.strip_prefix("pid_")?.strip_suffix(".ini")?.parse().ok()
}

/// Asks Windows to trim the working set of a paused emulator process so idle RAM returns to the PC and Anvil.
#[cfg(windows)]
pub fn trim_working_set(pid: u32) -> bool {
    use std::ffi::c_void;
    const PROCESS_SET_QUOTA: u32 = 0x0100;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        fn SetProcessWorkingSetSize(process: *mut c_void, min: usize, max: usize) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }
    // SAFETY: valid Win32 handle opened for `pid` and closed once before returning.
    unsafe {
        let handle = OpenProcess(PROCESS_SET_QUOTA | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return false;
        }
        let ok = SetProcessWorkingSetSize(handle, usize::MAX, usize::MAX) != 0;
        CloseHandle(handle);
        ok
    }
}

#[cfg(not(windows))]
pub fn trim_working_set(_pid: u32) -> bool {
    false
}

fn find_note<T>(serial: &str, read: fn(&str, &str) -> Option<T>) -> Option<T> {
    let console = serial.strip_prefix("emulator-")?;
    let notes = std::fs::read_dir(running_folder()?).ok()?.flatten().map(|e| e.path());
    notes.filter(|p| p.extension().is_some_and(|e| e == "ini")).find_map(|p| read(&std::fs::read_to_string(p).ok()?, console))
}

fn running_folder() -> Option<PathBuf> {
    let env = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let own = if cfg!(windows) { env("LOCALAPPDATA").map(|d| d.join("Temp")) } else { env("XDG_RUNTIME_DIR") };
    own.map(|d| d.join("avd").join("running")).filter(|d| d.is_dir())
}

fn of<'a>(note: &'a str, key: &str) -> Option<&'a str> {
    note.lines().find_map(|l| l.trim().strip_prefix(key)?.strip_prefix('=')).map(str::trim)
}

fn read_name(note: &str, console: &str) -> Option<String> {
    let name = of(note, "avd.name").filter(|n| !n.is_empty())?;
    (of(note, "port.serial")? == console).then(|| name.replace('_', " "))
}

fn read_door(note: &str, console: &str) -> Option<Door> {
    let of = |key: &str| of(note, key);
    (of("port.serial")? == console).then_some(())?;
    Some(Door { port: of("grpc.port")?.parse().ok()?, word: of("grpc.token").unwrap_or_default().to_string() })
}

impl Link {
    pub fn open(door: &Door) -> io::Result<Link> {
        let to = SocketAddr::from((Ipv4Addr::LOCALHOST, door.port));
        let mut out = TcpStream::connect_timeout(&to, Duration::from_secs(2))?;
        out.set_nodelay(true)?;
        out.set_write_timeout(Some(Duration::from_secs(5)))?;
        let mut hello = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n".to_vec();
        // Room for whole pictures at once, in large pieces.
        let mut settings = vec![0, 4];
        settings.extend(0x7fff_ffffu32.to_be_bytes());
        settings.extend([0, 5]);
        settings.extend(0x00ff_ffffu32.to_be_bytes());
        frame(&mut hello, SETTINGS, 0, 0, &settings);
        frame(&mut hello, WINDOW, 0, 0, &0x7fff_0000u32.to_be_bytes());
        out.write_all(&hello)?;
        let read = BufReader::with_capacity(1 << 18, out.try_clone()?);
        Ok(Link { out, read, authority: to.to_string(), word: door.word.clone(), call: u32::MAX, held: Vec::new() })
    }

    fn ask(&mut self, method: &str, message: &[u8]) -> io::Result<()> {
        self.call = self.call.wrapping_add(2);
        self.held.clear();
        let mut head = Vec::new();
        let path = format!("/android.emulation.control.EmulatorController/{method}");
        let word = format!("Bearer {}", self.word);
        let all = [(":method", "POST"), (":scheme", "http"), (":path", &path), (":authority", &self.authority)];
        for (name, value) in all.into_iter().chain([("content-type", "application/grpc"), ("te", "trailers"), ("authorization", &word)]) {
            // As plain text, and not to be remembered.
            head.push(0x10);
            text(&mut head, name);
            text(&mut head, value);
        }
        let mut body = vec![0];
        body.extend((message.len() as u32).to_be_bytes());
        body.extend(message);
        let mut all = Vec::new();
        frame(&mut all, HEADERS, HEADERS_END, self.call, &head);
        frame(&mut all, DATA, LAST, self.call, &body);
        self.out.write_all(&all)
    }

    /// The next message of the answer, `None` at its end.
    fn next(&mut self) -> io::Result<Option<Vec<u8>>> {
        loop {
            if let Some(size) = self.held.get(1..5) {
                let size = u32::from_be_bytes([size[0], size[1], size[2], size[3]]) as usize;
                if size > MOST {
                    return Err(bad("more than a picture"));
                }
                if self.held.len() >= size + 5 {
                    let rest = self.held.split_off(size + 5);
                    let mut whole = std::mem::replace(&mut self.held, rest);
                    whole.drain(..5);
                    return Ok(Some(whole));
                }
                self.held.reserve(size + 5 - self.held.len());
            }
            let mut head = [0u8; 9];
            self.read.read_exact(&mut head)?;
            let size = u32::from_be_bytes([0, head[0], head[1], head[2]]) as usize;
            let (kind, flags, call) = (head[3], head[4], u32::from_be_bytes([head[5], head[6], head[7], head[8]]) & 0x7fff_ffff);
            if kind == DATA && call == self.call && flags & 8 == 0 {
                let at = self.held.len();
                self.held.resize(at + size, 0);
                self.read.read_exact(&mut self.held[at..])?;
                if size > 0 {
                    // What was read makes room for as much again.
                    let mut more = Vec::new();
                    frame(&mut more, WINDOW, 0, 0, &(size as u32).to_be_bytes());
                    frame(&mut more, WINDOW, 0, call, &(size as u32).to_be_bytes());
                    self.out.write_all(&more)?;
                }
                continue;
            }
            let mut rest = vec![0; size];
            self.read.read_exact(&mut rest)?;
            match kind {
                SETTINGS | PING if flags & ACK == 0 => {
                    let mut back = Vec::new();
                    frame(&mut back, kind, ACK, 0, if kind == PING { &rest } else { &[] });
                    self.out.write_all(&back)?;
                }
                GO_AWAY => return Err(bad("the emulator closed its door")),
                RESET if call == self.call => return Err(bad("the emulator refused")),
                HEADERS if call == self.call && flags & LAST != 0 => return Ok(None),
                _ => {}
            }
        }
    }

    /// Asks for the screen, no larger than `side` each way: a picture now and each time something on it changes.
    pub fn pictures(&mut self, side: u32) -> io::Result<()> {
        // RGBA; the shape stays the phone's own.
        let mut wanted = Vec::new();
        for (field, n) in [(1, 1), (3, side), (4, side)] {
            number(&mut wanted, field, n);
        }
        self.ask("streamScreenshot", &wanted)
    }

    /// The next picture. `Err` of the kind `TimedOut` or `WouldBlock` before its first byte only means that nothing changed.
    pub fn picture(&mut self) -> io::Result<Picture> {
        let message = self.next()?.ok_or_else(|| bad("no more pictures"))?;
        read_picture(message).ok_or_else(|| bad("no picture"))
    }

    /// Whether something waits to be read, for at most `wait`.
    pub fn waits(&mut self, wait: Duration) -> io::Result<bool> {
        if self.held.len() > 4 || !self.read.buffer().is_empty() {
            return Ok(true);
        }
        self.out.set_read_timeout(Some(wait))?;
        let got = self.out.peek(&mut [0]);
        self.out.set_read_timeout(Some(Duration::from_secs(5)))?;
        match got {
            Ok(0) => Err(bad("the emulator closed its door")),
            Ok(_) => Ok(true),
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => Ok(false),
            Err(e) => Err(e),
        }
    }

    fn done(&mut self, method: &str, message: &[u8]) -> io::Result<()> {
        self.out.set_read_timeout(Some(Duration::from_secs(5)))?;
        self.ask(method, message)?;
        while self.next()?.is_some() {}
        Ok(())
    }

    /// A finger on the screen at this pixel of the phone, or lifted there.
    pub fn finger(&mut self, x: u32, y: u32, down: bool) -> io::Result<()> {
        let mut touch = Vec::new();
        for (field, n) in [(1, x), (2, y), (4, u32::from(down))] {
            number(&mut touch, field, n);
        }
        let mut event = Vec::new();
        bytes(&mut event, 1, &touch);
        self.done("sendTouch", &event)
    }

    /// A key by the web's name for it, such as `Enter` or `GoBack`.
    pub fn key(&mut self, name: &str) -> io::Result<()> {
        let mut event = Vec::new();
        number(&mut event, 2, 2);
        bytes(&mut event, 4, name.as_bytes());
        self.done("sendKey", &event)
    }

    /// Typed text: it takes only what a plain keyboard has.
    pub fn text(&mut self, text: &str) -> io::Result<()> {
        let mut event = Vec::new();
        bytes(&mut event, 5, text.as_bytes());
        self.done("sendKey", &event)
    }

    /// Pauses, resumes or cleanly shuts down the emulator's VM (`VmRunState`).
    pub fn set_vm_state(&mut self, state: VmState) -> io::Result<()> {
        let mut event = Vec::new();
        number(&mut event, 1, state as u32);
        if state == VmState::Shutdown {
            // The emulator may close its door before replying to `SHUTDOWN`.
            return self.ask("setVmState", &event);
        }
        self.done("setVmState", &event)
    }
}

fn bad(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why.to_string())
}

fn frame(out: &mut Vec<u8>, kind: u8, flags: u8, call: u32, body: &[u8]) {
    out.extend(&(body.len() as u32).to_be_bytes()[1..]);
    out.extend([kind, flags]);
    out.extend(call.to_be_bytes());
    out.extend(body);
}

/// A header's name or value: its length in HTTP/2's own way of writing numbers, then its bytes as they are.
fn text(out: &mut Vec<u8>, s: &str) {
    if s.len() < 127 {
        out.push(s.len() as u8);
    } else {
        out.push(127);
        varint(out, (s.len() - 127) as u64);
    }
    out.extend(s.as_bytes());
}

fn varint(out: &mut Vec<u8>, mut n: u64) {
    while n > 127 {
        out.push(n as u8 | 128);
        n >>= 7;
    }
    out.push(n as u8);
}

fn number(out: &mut Vec<u8>, field: u8, n: u32) {
    out.push(field << 3);
    varint(out, n.into());
}

fn bytes(out: &mut Vec<u8>, field: u8, b: &[u8]) {
    out.push(field << 3 | 2);
    varint(out, b.len() as u64);
    out.extend(b);
}

/// A message's next field: its number, a number's value or where its bytes are.
fn field(m: &[u8], at: &mut usize) -> Option<(u64, u64, std::ops::Range<usize>)> {
    fn read(m: &[u8], at: &mut usize) -> Option<u64> {
        let mut n = 0u64;
        for shift in (0..64).step_by(7) {
            let b = *m.get(*at)?;
            *at += 1;
            n |= u64::from(b & 127) << shift;
            if b < 128 {
                return Some(n);
            }
        }
        None
    }
    let key = read(m, at)?;
    let skip = |at: &mut usize, n: u64| {
        let from = *at;
        *at = from.checked_add(usize::try_from(n).ok()?).filter(|end| *end <= m.len())?;
        Some(from..*at)
    };
    Some(match key & 7 {
        0 => (key >> 3, read(m, at)?, 0..0),
        1 => (key >> 3, 0, skip(at, 8)?),
        2 => {
            let size = read(m, at)?;
            (key >> 3, 0, skip(at, size)?)
        }
        5 => (key >> 3, 0, skip(at, 4)?),
        _ => return None,
    })
}

fn read_picture(mut m: Vec<u8>) -> Option<Picture> {
    let (mut at, mut w, mut h, mut pixels) = (0, 0, 0, 0..0);
    while at < m.len() {
        match field(&m, &mut at)? {
            (1, _, format) => {
                let mut i = 0;
                let format = &m[format];
                while i < format.len() {
                    match field(format, &mut i)? {
                        (3, n, _) => w = u32::try_from(n).ok()?,
                        (4, n, _) => h = u32::try_from(n).ok()?,
                        _ => {}
                    }
                }
            }
            (4, _, range) => pixels = range,
            _ => {}
        }
    }
    if w == 0 || h == 0 || (w as usize).checked_mul(h as usize)?.checked_mul(4)? != pixels.len() {
        return None;
    }
    m.truncate(pixels.end);
    m.drain(..pixels.start);
    Some(Picture { w, h, rgba: m })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn only_the_emulator_asked_for_opens_its_door() {
        let note = "port.serial=5554\ngrpc.token=abc=\ngrpc.port=8554\n";
        let door = read_door(note, "5554").unwrap();
        assert_eq!((door.port, door.word.as_str()), (8554, "abc="));
        assert_eq!(read_name("avd.name=Pixel_9\nport.serial=5554", "5554").as_deref(), Some("Pixel 9"));
        assert!(read_name(note, "5554").is_none());
        assert!(read_door(note, "5556").is_none() && read_door("port.serial=5554", "5554").is_none());
        assert_eq!(pid_from_filename("pid_47184.ini"), Some(47184));
        assert_eq!(pid_from_filename("other.ini"), None);
        assert!(super::door("ZY22").is_none(), "a real phone has none");
    }

    #[test]
    fn vm_state_sends_expected_grpc_method_and_enum_tag() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let door = Door { port: listener.local_addr().unwrap().port(), word: "tok".into() };
        let phone = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut preface = vec![0; 24 + 9 + 12 + 9 + 4];
            s.read_exact(&mut preface).unwrap();
            // Read HEADERS + DATA for Pause (call 1)
            let mut h1 = [0; 9];
            s.read_exact(&mut h1).unwrap();
            let mut hb = vec![0; h1[2] as usize + ((h1[1] as usize) << 8)];
            s.read_exact(&mut hb).unwrap();
            assert!(String::from_utf8_lossy(&hb).contains("setVmState"));
            let mut d1 = [0; 9];
            s.read_exact(&mut d1).unwrap();
            let mut db = vec![0; d1[2] as usize];
            s.read_exact(&mut db).unwrap();
            // gRPC frame: 0 (uncompressed), length=2, proto field 1 varint 3 (PAUSED)
            assert_eq!(db, [0, 0, 0, 0, 2, 0x08, 3]);
            let mut reply = Vec::new();
            frame(&mut reply, HEADERS, HEADERS_END | LAST, 1, &[0x88]);
            s.write_all(&reply).unwrap();
            // Read HEADERS + DATA for Shutdown (call 3, no reply required)
            let mut h2 = [0; 9];
            s.read_exact(&mut h2).unwrap();
            let mut hb2 = vec![0; h2[2] as usize + ((h2[1] as usize) << 8)];
            s.read_exact(&mut hb2).unwrap();
            let mut d2 = [0; 9];
            s.read_exact(&mut d2).unwrap();
            let mut db2 = vec![0; d2[2] as usize];
            s.read_exact(&mut db2).unwrap();
            assert_eq!(db2, [0, 0, 0, 0, 2, 0x08, 5]);
        });
        let mut link = Link::open(&door).unwrap();
        link.set_vm_state(VmState::Paused).unwrap();
        link.set_vm_state(VmState::Shutdown).unwrap();
        drop(link);
        phone.join().unwrap();
    }

    fn message(w: u32, h: u32, pixels: &[u8]) -> Vec<u8> {
        let (mut format, mut m) = (Vec::new(), Vec::new());
        // Its turn: a fraction in the middle that is not needed.
        format.extend([0x08, 1, 0x12, 9, 0x11, 0, 0, 0, 0x20, 0, 0, 0x13, 0xc0]);
        number(&mut format, 3, w);
        number(&mut format, 4, h);
        bytes(&mut m, 1, &format);
        bytes(&mut m, 4, pixels);
        number(&mut m, 5, 300);
        m
    }

    #[test]
    fn a_picture_is_taken_only_whole() {
        let p = read_picture(message(2, 1, &[1, 2, 3, 4, 5, 6, 7, 8])).unwrap();
        assert_eq!((p.w, p.h, p.rgba), (2, 1, vec![1, 2, 3, 4, 5, 6, 7, 8]));
        assert!(read_picture(message(2, 1, &[1, 2, 3])).is_none());
        let mut cut = message(2, 1, &[0; 8]);
        cut.truncate(20);
        assert!(read_picture(cut).is_none());
    }

    #[test]
    fn pictures_come_in_pieces_between_other_talk() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let door = Door { port: listener.local_addr().unwrap().port(), word: "w".repeat(200) };
        let phone = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut got = vec![0; 24 + 9 + 12 + 9 + 4];
            s.read_exact(&mut got).unwrap();
            assert!(got.starts_with(b"PRI * HTTP/2.0"));
            let mut head = [0; 9];
            s.read_exact(&mut head).unwrap();
            let mut asked = vec![0; head[2] as usize + ((head[1] as usize) << 8)];
            s.read_exact(&mut asked).unwrap();
            assert_eq!((head[3], head[8]), (HEADERS, 1));
            let said = String::from_utf8_lossy(&asked).into_owned();
            assert!(said.contains("streamScreenshot") && said.contains(&format!("Bearer {}", "w".repeat(200))));
            let mut answer = Vec::new();
            for n in [1u8, 2] {
                let m = message(2, 1, &[n; 8]);
                answer.push(0);
                answer.extend((m.len() as u32).to_be_bytes());
                answer.extend(m);
            }
            let mut all = Vec::new();
            frame(&mut all, SETTINGS, 0, 0, &[]);
            frame(&mut all, HEADERS, HEADERS_END, 1, &[0x88]);
            // The first ends in the middle of a piece that begins the second.
            let (a, b) = answer.split_at(answer.len() / 2 + 7);
            frame(&mut all, DATA, 0, 1, &a[..3]);
            frame(&mut all, PING, 0, 0, &[7; 8]);
            frame(&mut all, DATA, 0, 1, &a[3..]);
            s.write_all(&all).unwrap();
            std::thread::sleep(Duration::from_millis(80));
            let mut all = Vec::new();
            frame(&mut all, DATA, 0, 1, b);
            frame(&mut all, HEADERS, HEADERS_END | LAST, 1, &[]);
            s.write_all(&all).unwrap();
            let mut rest = Vec::new();
            let _ = s.read_to_end(&mut rest);
            rest
        });
        let mut link = Link::open(&door).unwrap();
        link.pictures(960).unwrap();
        assert!(link.waits(Duration::from_secs(5)).unwrap());
        assert_eq!(link.picture().unwrap().rgba, [1; 8]);
        assert_eq!(link.picture().unwrap().rgba, [2; 8]);
        assert!(link.picture().is_err(), "it said that was all");
        drop(link);
        let rest = phone.join().unwrap();
        assert!(rest.windows(17).any(|w| w[3] == PING && w[4] == ACK && w[9..] == [7; 8]), "its ping is answered");
    }
}
