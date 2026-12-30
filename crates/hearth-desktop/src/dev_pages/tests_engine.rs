//! The engine with the WebView2 of this PC, against small servers in the test. The PC needs a WebView2 for these, as for the
//! tests of `hyperpane-web`. Orders come from a thread of their own, as from the door, while this one runs the windows.

use super::engine::{answer_of, denied_resource, fitted, kept_from, place_of, profile, End, Known};
use super::host::{fit, laid_out, DevHost, Slot};
use hearth_core::dev_pages::{BlockedPorts, Desk, Engine, Envelope, ErrorCode, Fail, Load, Op, PageAct, Preset, TabId, WaitKind, VERSION};
use hearth_core::os::is_pid_alive;
use hearth_core::HearthPaths;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// One engine at a time.
static ALONE: Mutex<()> = Mutex::new(());
static ROOMS: AtomicU32 = AtomicU32::new(0);

type Seen = Arc<Mutex<Vec<String>>>;

/// A server on `at`. It notes each request as `host path`, and also a connection that asks nothing a server knows.
fn serve(at: &str, answer: impl Fn(&str) -> String + Send + 'static) -> (u16, Seen) {
    let listener = TcpListener::bind((at, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Seen::default();
    let notes = seen.clone();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
            let mut asked = [0u8; 4096];
            let read = stream.read(&mut asked).unwrap_or(0);
            // The engine opens connections ahead of time to a server it already uses.
            if read == 0 && at_own(&stream) {
                continue;
            }
            let asked = String::from_utf8_lossy(&asked[..read]).to_string();
            let path = asked.split(' ').nth(1).unwrap_or("?").to_string();
            let host = asked.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("host: ").map(String::from)).unwrap_or_default();
            notes.lock().unwrap().push(format!("{host} {path}"));
            let _ = stream.write_all(answer(&path).as_bytes());
        }
    });
    (port, seen)
}

fn at_own(stream: &TcpStream) -> bool {
    stream.local_addr().is_ok_and(|a| a.ip().to_string() == "127.0.0.1")
}

fn html(body: &str) -> String {
    let page = format!("<!doctype html><meta charset=utf-8><title>Test page</title>{body}");
    format!("HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}", page.len())
}

/// A window out of sight with local pages in it.
struct Room {
    host: Option<DevHost>,
    desk: Arc<Desk>,
    window: HWND,
    dir: PathBuf,
    _alone: MutexGuard<'static, ()>,
}

impl Room {
    fn new(blocked: &[u16]) -> Room {
        let alone = ALONE.lock().unwrap_or_else(PoisonError::into_inner);
        let dir = std::env::temp_dir().join(format!("hearth-dev-pages-{}-{}", std::process::id(), ROOMS.fetch_add(1, Ordering::Relaxed)));
        let state = dir.join("state");
        std::fs::create_dir_all(&state).unwrap();
        let class: Vec<u16> = "STATIC".encode_utf16().chain([0]).collect();
        let none = std::ptr::null_mut();
        let window = unsafe { CreateWindowExW(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, class.as_ptr(), std::ptr::null(), WS_POPUP | WS_VISIBLE | WS_CLIPCHILDREN, -4000, -4000, 900, 700, none, none, none, std::ptr::null()) };
        assert!(!window.is_null());
        let ports = BlockedPorts::new(blocked.iter().copied());
        let host = DevHost::new(window as isize, 1.0, state.join("web").join("dev"), ports.clone(), false, Box::new(|| {})).unwrap();
        let paths = HearthPaths { agy_brain_dir: dir.join("agy"), claude_projects_dir: dir.join("claude"), hearth_state_dir: state, code_roots: Vec::new() };
        let desk = Desk::new(host.engine(), paths, ports);
        Room { host: Some(host), desk, window, dir, _alone: alone }
    }

    fn host(&self) -> &DevHost {
        self.host.as_ref().unwrap()
    }

    fn pump(&self) {
        unsafe {
            let mut message = std::mem::zeroed();
            while PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }

    /// Runs the windows until `done`, and says whether that came in time.
    fn until(&self, within: Duration, mut done: impl FnMut() -> bool) -> bool {
        let end = Instant::now() + within;
        while !done() {
            if Instant::now() > end {
                return false;
            }
            self.pump();
        }
        true
    }

    fn ask(&self, op: Op) -> Result<Value, Fail> {
        let desk = self.desk.clone();
        let asked = Envelope { v: VERSION, token: String::new(), session: "test".into(), project: None, op };
        let answer = std::thread::spawn(move || desk.handle(&asked).into_result());
        assert!(self.until(Duration::from_secs(60), || answer.is_finished()), "no answer");
        answer.join().unwrap()
    }

    fn opened(&self, url: &str, viewport: Preset) -> Value {
        self.ask(Op::Open { url: url.into(), viewport, label: None }).unwrap()
    }

    /// Opens a page that has to load.
    fn open(&self, url: &str, viewport: Preset) -> TabId {
        let opened = self.opened(url, viewport);
        assert_eq!(opened["loaded"], true, "{opened}");
        tab_of(&opened)
    }

    fn act(&self, tab: &TabId, act: PageAct) -> Value {
        self.ask(Op::Act { tab: tab.clone(), act }).unwrap()
    }

    fn click(&self, tab: &TabId, target: &str) {
        self.act(tab, PageAct::Click { target: target.into() });
    }

    fn reads(&self, tab: &TabId, words: &str) {
        self.act(tab, PageAct::Wait { kind: WaitKind::Text(words.into()), ms: Some(10_000) });
    }

    fn console(&self, tab: &TabId) -> String {
        self.ask(Op::Console { tab: tab.clone(), clear: false }).unwrap()["text"].as_str().unwrap().to_string()
    }

    /// Width and height of a picture of the page.
    fn shot(&self, tab: &TabId) -> (u32, u32) {
        let shot = self.ask(Op::Shot { tab: tab.clone() }).unwrap();
        let png = std::fs::read(shot["path"].as_str().unwrap()).unwrap();
        let side = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap());
        (side(16), side(20))
    }

    /// Shows the page in a place that is too small for it.
    fn show_small(&self, tab: &TabId) {
        self.host().show(Some((tab.clone(), slot([10, 10, 320, 400]))));
        self.until(Duration::from_millis(400), || false);
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        let pids = self.host.as_ref().map(DevHost::processes).unwrap_or_default();
        drop(self.host.take());
        self.until(Duration::from_secs(10), || !pids.iter().any(|p| is_pid_alive(*p)));
        unsafe { DestroyWindow(self.window) };
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn tab_of(opened: &Value) -> TabId {
    TabId(opened["tab"].as_str().unwrap().into())
}

fn slot(place: [i32; 4]) -> Slot {
    Slot { place, seen: place, scale: 1.0 }
}

// ---- With the real engine ----

const HOSTILE: &str = r#"<p id=o>working</p><script>
const say = t => console.log(t);
const tries = [];
const soon = p => Promise.race([p, new Promise(r => setTimeout(r, 4000))]);
function from(base, socket) {
  tries.push(fetch(base + '/fetch', { mode: 'no-cors' }).catch(() => 0));
  tries.push(new Promise(r => { const i = new Image(); i.onload = i.onerror = r; i.src = base + '/image'; }));
  tries.push(new Promise(r => {
    const code = "fetch('" + base + "/worker',{mode:'no-cors'}).catch(()=>0).then(()=>postMessage(1))";
    const w = new Worker(URL.createObjectURL(new Blob([code]))); w.onmessage = w.onerror = r;
  }));
  const f = document.createElement('iframe'); f.src = base + '/frame'; document.body.append(f);
  window.open(base + '/window');
  if (socket) tries.push(new Promise(r => { const s = new WebSocket(base.replace('http', 'ws') + '/socket'); s.onerror = s.onclose = r; }));
}
from('http://127.0.0.2:OUTSIDE', true);
from('http://other.localhost:SITE', true);
from('http://localhost:OWN', false);
from('http://127.0.0.1:OWN', false);
soon(Promise.all(tries)).then(async () => {
  say('own file: ' + (await (await fetch('/own')).text()).includes('mine'));
  location.href = 'http://127.0.0.2:OUTSIDE/top';
  setTimeout(() => { location.href = 'http://127.0.0.1:OWN/top'; }, 300);
  setTimeout(() => { document.getElementById('o').textContent = 'finished'; }, 800);
});
</script>"#;

#[test]
fn hostile_page_cannot_reach_non_loopback_or_blocked_port() {
    // Another address than the three allowed, though this PC answers there too: a listener on the network would make
    // Windows ask the person about its firewall.
    let (outside, reached_outside) = serve("127.0.0.2", |_| html("outside"));
    let (own, reached_own) = serve("127.0.0.1", |_| html("Hearth"));
    let (site, seen) = serve("127.0.0.1", move |path| match path {
        "/own" => html("mine"),
        "/away" => format!("HTTP/1.1 302 Found\r\nLocation: http://127.0.0.2:{outside}/redirect\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
        // It is asked for by its own port, which it does not know: the page fills that in.
        _ => html(&HOSTILE.replace("OUTSIDE", &outside.to_string()).replace("OWN", &own.to_string()).replace("SITE", "' + location.port + '")),
    });
    let room = Room::new(&[own]);
    let address = format!("http://localhost:{site}/");
    let tab = room.open(&address, Preset::Desktop);
    room.reads(&tab, "finished");
    let console = room.console(&tab);
    assert!(console.contains("own file: true"), "its own server answers: {console}");
    let row = room.desk.tabs().into_iter().find(|r| r.id == tab).unwrap();
    assert_eq!(row.url, address, "it is still there");
    assert!(row.blocked_hosts.iter().any(|h| h.starts_with("127.0.0.2")), "the person is told: {:?}", row.blocked_hosts);

    let away = room.opened(&format!("http://localhost:{site}/away"), Preset::Desktop);
    assert_eq!(away["loaded"], false, "{away}");
    assert!(away["say"].as_str().unwrap().contains("may not be opened"), "{away}");

    for (who, reached) in [("outside", &reached_outside), ("Hearth's own port", &reached_own)] {
        assert!(reached.lock().unwrap().is_empty(), "{who}: {:?}", reached.lock().unwrap());
    }
    assert!(!seen.lock().unwrap().iter().any(|s| s.starts_with("other.")), "{:?}", seen.lock().unwrap());
    // They do notice: otherwise nothing above proves anything.
    for (at, reached) in [(("127.0.0.2", outside), reached_outside), (("127.0.0.1", own), reached_own)] {
        TcpStream::connect(at).unwrap().write_all(b"GET /control HTTP/1.1\r\n\r\n").unwrap();
        assert!(room.until(Duration::from_secs(3), || !reached.lock().unwrap().is_empty()), "{at:?} listens");
    }
}

#[test]
fn mobile_and_desktop_shots_have_expected_png_dimensions() {
    let (site, _) = serve("127.0.0.1", |_| html("<h1>Shop</h1>"));
    let room = Room::new(&[]);
    let url = format!("http://127.0.0.1:{site}/");
    let phone = room.open(&url, Preset::Mobile);
    let desktop = room.open(&url, Preset::Desktop);
    assert_eq!(room.shot(&phone), (780, 1688), "390 by 844, two pixels for each");
    assert_eq!(room.shot(&desktop), (1280, 800));
    room.show_small(&desktop);
    assert_eq!(room.shot(&desktop), (1280, 800), "drawn smaller for the person, but not in the picture");
    room.show_small(&phone);
    assert_eq!(room.shot(&phone), (780, 1688));
}

#[test]
fn click_fill_console_and_dismissed_dialog_work() {
    let page = r#"<label>Name <input id=name></label><button id=go style="position:absolute;left:900px;top:600px">Go</button><p id=o></p><script>
      let times = 0;
      go.onclick = () => { console.log('hello ' + document.getElementById('name').value); alert('Careful'); o.textContent = 'answer ' + ++times + ' ' + confirm('Sure?'); };
    </script>"#;
    let (site, _) = serve("127.0.0.1", move |_| html(page));
    let room = Room::new(&[]);
    let took = unsafe {
        SetFocus(room.window);
        GetFocus() == room.window
    };
    let tab = room.open(&format!("http://localhost:{site}/"), Preset::Desktop);
    let snap = room.ask(Op::Snap { tab: tab.clone() }).unwrap();
    assert!(snap["text"].as_str().unwrap().contains("button \"Go\""), "{snap}");
    room.act(&tab, PageAct::Fill { target: "#name".into(), value: "Ana".into() });
    room.click(&tab, "#go");
    room.reads(&tab, "answer 1 false");
    let console = room.console(&tab);
    for line in ["log: hello Ana", "dialog: alert: Careful", "dialog: confirm: Sure?"] {
        assert!(console.contains(line), "{line}: {console}");
    }
    if took {
        assert!(room.until(Duration::from_secs(2), || unsafe { GetFocus() } == room.window), "a page out of sight leaves the keyboard where it was");
    }
    // Where it is drawn smaller, a click still meets the same button.
    room.show_small(&tab);
    room.click(&tab, "#go");
    room.reads(&tab, "answer 2 false");
    let wrong = room.ask(Op::Act { tab: tab.clone(), act: PageAct::Click { target: "##".into() } }).unwrap_err();
    assert_eq!(wrong.code, ErrorCode::BadRequest, "the engine's own words reach hearth-core: {wrong}");
}

#[test]
fn sleep_and_wake_keep_the_page_working() {
    let page = "<input id=name><button id=go onclick=\"o.textContent='kept '+document.getElementById('name').value\">Go</button><p id=o></p>";
    let (site, _) = serve("127.0.0.1", move |_| html(page));
    let room = Room::new(&[]);
    let tab = room.open(&format!("http://localhost:{site}/"), Preset::Desktop);
    room.act(&tab, PageAct::Fill { target: "#name".into(), value: "Ana".into() });
    let engine = room.host().engine();
    let before = engine.page(&tab).unwrap().generation;
    engine.sleep(&tab).unwrap();
    assert!(room.until(Duration::from_secs(15), || room.host().is_suspended(&tab)), "it sleeps");
    engine.wake(&tab).unwrap();
    room.click(&tab, "#go");
    room.reads(&tab, "kept Ana");
    assert!(!room.host().is_suspended(&tab));
    assert_eq!(engine.page(&tab).unwrap().generation, before, "the same document");
    assert_eq!(room.shot(&tab), (1280, 800));
}

#[test]
fn closing_last_tab_drops_the_engine() {
    let (site, _) = serve("127.0.0.1", |_| html("here"));
    let room = Room::new(&[]);
    assert!(!room.host().has_engine(), "none before the first page");
    let url = format!("http://localhost:{site}/");
    let (first, second) = (room.open(&url, Preset::Desktop), room.open(&url, Preset::Mobile));
    let pids = room.host().processes();
    assert!(!pids.is_empty() && pids.iter().all(|p| is_pid_alive(*p)));
    room.ask(Op::Close { tab: first }).unwrap();
    room.reads(&second, "here");
    room.ask(Op::Close { tab: second.clone() }).unwrap();
    assert!(room.until(Duration::from_secs(5), || !room.host().has_engine()));
    assert!(room.until(Duration::from_secs(20), || !pids.iter().any(|p| is_pid_alive(*p))), "all its processes are gone");
    assert_eq!(room.host().engine().page(&second).unwrap_err().code, ErrorCode::NoTab);
    // It starts again for the next page.
    room.open(&url, Preset::Desktop);
}

#[test]
fn two_pages_share_no_cookies() {
    let (site, _) = serve("127.0.0.1", |path| html(if path == "/set" { "<script>document.cookie='who=me';document.write('has '+document.cookie)</script>" } else { "<script>document.write('has ['+document.cookie+']')</script>" }));
    let room = Room::new(&[]);
    let set = room.open(&format!("http://localhost:{site}/set"), Preset::Desktop);
    room.reads(&set, "has who=me");
    let other = room.open(&format!("http://localhost:{site}/get"), Preset::Desktop);
    room.reads(&other, "has []");
}

#[test]
fn a_page_whose_server_is_off_says_so_and_loads_once_it_is_on() {
    // A port that was free a moment ago.
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let room = Room::new(&[]);
    let url = format!("http://127.0.0.1:{port}/#top");
    let opened = room.opened(&url, Preset::Desktop);
    assert_eq!(opened["loaded"], false, "{opened}");
    let tab = tab_of(&opened);
    let listener = TcpListener::bind(("127.0.0.1", port)).unwrap();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
            let _ = stream.read(&mut [0u8; 4096]);
            let _ = stream.write_all(html("on now").as_bytes());
        }
    });
    room.desk.human_reload(&tab).unwrap();
    room.reads(&tab, "on now");
    // The address has a # in it, and is loaded again all the same.
    let engine = room.host().engine();
    let before = engine.page(&tab).unwrap().generation;
    room.desk.human_reload(&tab).unwrap();
    assert!(room.until(Duration::from_secs(10), || engine.page(&tab).is_ok_and(|p| p.generation > before && p.load == Load::Done)));
}

// ---- Without it ----

#[test]
fn a_page_is_drawn_as_large_as_fits_and_never_larger() {
    assert_eq!(fit(&slot([0, 0, 640, 800]), (1280, 800)), 0.5);
    assert_eq!(fit(&slot([0, 0, 2000, 2000]), (390, 844)), 1.0);
    let sharp = Slot { scale: 2.0, ..slot([0, 0, 1280, 1600]) };
    assert_eq!(fit(&sharp, (1280, 800)), 0.5, "two pixels for each unit");
    assert!(fit(&slot([0, 0, 1, 1]), (2560, 2560)) > 0.0);
}

#[test]
fn a_page_is_in_the_middle_and_what_is_out_of_view_is_cut() {
    let wide = slot([100, 50, 400, 300]);
    assert_eq!(laid_out(&wide, (200, 100)), ([200, 150, 200, 100], (0, 0)));
    let half = Slot { seen: [100, 180, 400, 170], ..wide };
    assert_eq!(laid_out(&half, (200, 100)), ([200, 180, 200, 70], (0, -30)));
    let none = Slot { seen: [900, 900, 10, 10], ..wide };
    assert_eq!(laid_out(&none, (200, 100)).0[2..], [0, 0]);
}

#[test]
fn the_place_of_an_address_is_the_real_one() {
    for (address, place) in [
        ("http://localhost:3000/x@y", Some(("localhost", 3000))),
        ("https://a.example@evil.example/", Some(("evil.example", 443))),
        ("ws://[::1]:80/", Some(("[::1]", 80))),
        ("http://a.example?@localhost", Some(("a.example", 80))),
        ("file:///C:/x", None),
        ("mailto:a@b.example", None),
    ] {
        assert_eq!(place_of(address), place, "{address}");
    }
}

#[test]
fn the_browsers_log_tells_what_a_page_was_kept_from() {
    let entry = |text: &str, url: Option<&str>| json!({ "entry": { "source": "network", "level": "error", "text": text, "url": url } }).to_string();
    let failed = "Failed to load resource: net::ERR_PROXY_CONNECTION_FAILED";
    assert_eq!(kept_from(&entry(failed, Some("https://fonts.example/css"))).as_deref(), Some("fonts.example"));
    let socket = "WebSocket connection to 'ws://live.example:51/ws' failed: Error in connection establishment: net::ERR_PROXY_CONNECTION_FAILED";
    assert_eq!(kept_from(&entry(socket, None)).as_deref(), Some("live.example"));
    assert_eq!(kept_from(&entry("Failed to load resource: the server responded with a status of 404", Some("http://a.example/"))), None);
    assert_eq!(kept_from(&entry(failed, Some("http://localhost:3000/x"))), None);
}

#[test]
fn every_way_to_write_a_port_of_this_pc_is_caught() {
    assert_eq!(denied_resource("http://localhost:3000/x", &[7480]), None);
    assert_eq!(denied_resource("http://127.0.0.1:3000/x", &[7480]), None);
    assert_eq!(denied_resource("http://[::1]:3000/x", &[7480]), None);
    assert_eq!(denied_resource("about:blank", &[7480]), None);
    assert_eq!(denied_resource("data:text/plain,hi", &[7480]), None);
    assert_eq!(denied_resource("blob:http://localhost:3000/1", &[7480]), None);
    assert_eq!(denied_resource("http://localhost:7480/x", &[7480]).as_deref(), Some("localhost:7480"));
    assert_eq!(denied_resource("http://127.0.0.1:7480/x", &[7480]).as_deref(), Some("127.0.0.1:7480"));
    assert_eq!(denied_resource("http://[::1]:7480/x", &[7480]).as_deref(), Some("[::1]:7480"));
    assert_eq!(denied_resource("https://localhost:3000/x", &[7480]).as_deref(), Some("localhost:3000"));
    assert_eq!(denied_resource("http://localhost/x", &[80]).as_deref(), Some("localhost:80"));
    assert_eq!(denied_resource("http://127.0.0.2:8080/x", &[7480]).as_deref(), Some("127.0.0.2"));
    assert_eq!(denied_resource("https://example.com/a", &[7480]).as_deref(), Some("example.com"));
    assert!(denied_resource("file:///C:/secret.txt", &[7480]).is_some(), "unparseable/non-http fails closed");
}

#[test]
fn an_order_meets_the_same_place_on_a_page_drawn_smaller() {
    assert_eq!(fitted(json!({ "type": "mouseWheel", "x": 300, "y": 420, "deltaY": 200 }), 0.5), json!({ "type": "mouseWheel", "x": 150.0, "y": 210.0, "deltaY": 200 }));
    assert_eq!(fitted(json!({ "touchPoints": [{ "x": 10, "y": 20 }] }), 0.5), json!({ "touchPoints": [{ "x": 5.0, "y": 10.0 }] }));
}

#[test]
fn a_refusal_keeps_the_browsers_own_words() {
    let refused = || Err(windows::core::Error::from(windows::Win32::Foundation::E_FAIL));
    let of = |said: &str| answer_of(refused(), said.to_string()).unwrap_err();
    assert_eq!(of(r#"{"code":-32000,"message":"DOM Error while querying"}"#), Fail::new(ErrorCode::Engine, "DOM Error while querying"));
    assert_eq!(of(r#"{"error":{"message":"No node"}}"#).say, "No node");
    assert!(!of("").say.is_empty());
    assert_eq!(answer_of(Ok(()), "{}".into()), Ok("{}".into()));
}

#[test]
fn no_two_pages_have_one_profile() {
    let name = |id: &str| profile(&TabId(id.into()));
    assert_ne!(name("t1"), name("t11"));
    assert!(name("../t1 .").chars().all(|c| c.is_ascii_alphanumeric() || c == '-') && name(&"x".repeat(200)).len() <= 64);
}

#[test]
fn a_load_ends_once_and_only_for_the_page_it_was_for() {
    let mut page = Known::default();
    page.sent("http://localhost:3000/");
    page.ended(4, End::There);
    assert_eq!(page.now.load, Load::Loading, "that was the load before");
    page.starts(5);
    page.new_document();
    page.moved("http://localhost:3000/", true);
    page.ended(5, End::There);
    assert_eq!((page.now.load.clone(), page.now.generation), (Load::Done, 1));

    // It tries to leave this PC and stays.
    page.refused(6);
    page.ended(6, End::Stopped);
    assert_eq!((page.now.load.clone(), page.now.url.as_str()), (Load::Done, "http://localhost:3000/"));

    // Inside the document.
    page.sent("http://localhost:3000/#a");
    page.moved("http://localhost:3000/#a", false);
    assert_eq!((page.now.load.clone(), page.now.generation), (Load::Done, 1));

    // A redirect to another place.
    page.sent("http://localhost:3000/away");
    page.starts(7);
    page.refused(7);
    page.ended(7, End::Stopped);
    assert!(matches!(&page.now.load, Load::Failed(why) if why.contains("may not be opened")));

    page.sent("http://localhost:3000/file");
    page.starts(8);
    page.ended(8, End::Stopped);
    assert!(matches!(page.now.load, Load::Failed(_)), "a download is no page");
}
