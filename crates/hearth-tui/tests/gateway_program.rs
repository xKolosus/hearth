//! The gateway in its own program, started and watched by a real `hearth serve`. Everything is in a temporary folder and on
//! 127.0.0.1, with made-up data: no other Hearth is touched.
#![cfg(windows)]

use hearth_core::gateway::{self, Closed, GatewayConfig, GatewayStatus, Store};
use hearth_core::key_vault::Vault;
use hearth_core::os::{end_process_tree, is_pid_alive};
use hearth_core::serve::{Client, GatewayOrder, Request, Response};
use hearth_core::{HearthConfig, HearthPaths};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use tempfile::TempDir;

struct Serve {
    child: Child,
    paths: HearthPaths,
    port: u16,
    /// Last, so that the programs are gone when the folder goes.
    tmp: TempDir,
}

fn hearth(tmp: &TempDir) -> Command {
    let at = |name: &str| tmp.path().join(name);
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_hearth"));
    cmd.env("HEARTH_STATE_DIR", at("state")).env("HEARTH_AGY_BRAIN", at("agy")).env("HEARTH_CLAUDE_PROJECTS", at("claude/projects"));
    cmd.env("HEARTH_CODE_ROOTS", at("code")).env("HEARTH_KEYS_DIR", at("keys")).env("HEARTH_OPENCODE_DB", at("opencode.db"));
    cmd.env("USERPROFILE", tmp.path()).env("HOME", tmp.path()).current_dir(tmp.path());
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    hearth_core::hide_console_window(&mut cmd);
    cmd
}

impl Serve {
    /// With the gateway off, or on from the start.
    fn start(enabled: bool, tls: bool) -> Serve {
        let tmp = TempDir::new().unwrap();
        let paths = HearthPaths {
            agy_brain_dir: tmp.path().join("agy"),
            claude_projects_dir: tmp.path().join("claude/projects"),
            hearth_state_dir: tmp.path().join("state"),
            code_roots: Vec::new(),
        };
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let mut config = HearthConfig::default();
        // No provider's program is started.
        for p in [&mut config.google, &mut config.anthropic, &mut config.opencode, &mut config.openrouter] {
            p.enabled = false;
        }
        for p in [&mut config.mistral, &mut config.groq, &mut config.google_api, &mut config.vercel] {
            p.enabled = false;
        }
        // The address is written: a test opens no door on the network.
        config.gateway = GatewayConfig { enabled, port, bind: Some("127.0.0.1".into()), tls };
        config.save(&paths).unwrap();
        let child = hearth(&tmp).arg("serve").spawn().unwrap();
        let serve = Serve { child, paths, port, tmp };
        until("serve answers", 20, || Client::connect(&serve.paths).is_ok());
        serve
    }

    /// The gateway's state and its program.
    fn gateway(&self) -> (GatewayStatus, Option<u32>) {
        match Client::connect(&self.paths).unwrap().call(Request::Gateway { order: GatewayOrder::Look }).unwrap() {
            Response::Gateway { status, pid } => (status, pid),
            other => panic!("{other:?}"),
        }
    }

    fn is_on(&self) -> bool {
        matches!(self.gateway().0, GatewayStatus::On { .. })
    }

    fn listens(&self) -> bool {
        TcpStream::connect_timeout(&([127, 0, 0, 1], self.port).into(), Duration::from_millis(500)).is_ok()
    }

    /// Sends one request that is not encrypted, and gives the answer's body.
    fn ask(&self, request: &str) -> serde_json::Value {
        let mut line = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        line.write_all(request.as_bytes()).unwrap();
        let mut answer = String::new();
        line.read_to_string(&mut answer).unwrap();
        serde_json::from_str(answer.split_once("\r\n\r\n").unwrap().1).unwrap()
    }

    /// Runs a command of the real program and gives what it printed.
    fn run(&self, args: &[&str]) -> String {
        let out = hearth(&self.tmp).args(args).stdout(Stdio::piped()).stderr(Stdio::piped()).output().unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap()
    }
}

impl Drop for Serve {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let vault = Vault::of(Some(self.paths.hearth_state_dir.as_os_str()));
        // An entry can read as missing for a moment, and would then stay.
        for _ in 0..3 {
            let _ = vault.clear();
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

fn until(what: &str, secs: u64, mut there: impl FnMut() -> bool) -> Duration {
    let t = Instant::now();
    while !there() {
        assert!(t.elapsed() < Duration::from_secs(secs), "never came: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
    t.elapsed()
}

#[test]
fn a_killed_gateway_leaves_serve_answering_and_comes_back() {
    let serve = Serve::start(true, false);
    until("on", 20, || serve.is_on());
    let first = serve.gateway().1.unwrap();
    end_process_tree(first).unwrap();
    // Never "on" with nothing behind it, and serve answers at once all the while.
    let mut slowest = Duration::ZERO;
    let back = until("back", 20, || {
        let t = Instant::now();
        let (status, pid) = serve.gateway();
        assert!(!matches!(Client::connect(&serve.paths).unwrap().call(Request::Status).unwrap(), Response::Error { .. }));
        slowest = slowest.max(t.elapsed());
        let is_on = matches!(status, GatewayStatus::On { .. });
        assert!(is_on || matches!(status, GatewayStatus::Closed(Closed::Stopped)) || pid == Some(first), "{status:?}");
        is_on && pid.is_some_and(|p| p != first)
    });
    println!("MEASURED back after {back:?}, serve's slowest answer {slowest:?}");
    assert!(slowest < Duration::from_secs(2), "{slowest:?}");
    assert!(serve.listens());
}

#[test]
fn it_ends_with_serve_whichever_way_serve_ends() {
    for is_killed in [false, true] {
        let mut serve = Serve::start(true, false);
        until("on", 20, || serve.is_on());
        let pid = serve.gateway().1.unwrap();
        if is_killed {
            serve.child.kill().unwrap();
        } else {
            Client::connect(&serve.paths).unwrap().call(Request::Shutdown).unwrap();
        }
        let took = until("the gateway's program is gone", 5, || !is_pid_alive(pid));
        println!("MEASURED gone after {took:?} (killed: {is_killed})");
        until("nothing listens", 5, || !serve.listens());
        assert_eq!(gateway::status(&serve.paths), GatewayStatus::Closed(Closed::ServiceOff));
        assert!(serve.child.wait().is_ok());
    }
}

#[test]
fn on_and_off_need_no_restart_of_serve() {
    let serve = Serve::start(false, false);
    until("off", 5, || serve.gateway() == (GatewayStatus::Off, None));
    assert!(!serve.listens());
    let ours = Client::connect(&serve.paths).unwrap();
    for _ in 0..3 {
        let t = Instant::now();
        assert!(matches!(gateway::turn_on(&serve.paths).unwrap(), GatewayStatus::On { encrypted: false, .. }));
        assert!(serve.listens());
        let (on, pid) = (t.elapsed(), serve.gateway().1);
        gateway::turn_on(&serve.paths).unwrap();
        assert_eq!(serve.gateway().1, pid, "on already: nothing starts anew");
        let t = Instant::now();
        assert_eq!(gateway::turn_off(&serve.paths).unwrap(), GatewayStatus::Off);
        assert!(!serve.listens() && serve.gateway().1.is_none());
        println!("MEASURED on in {on:?}, off in {:?}", t.elapsed());
        assert!(on < Duration::from_secs(4) && t.elapsed() < Duration::from_secs(3));
    }
    drop(ours);
    // Written by hand while it is on: it notices by itself.
    gateway::turn_on(&serve.paths).unwrap();
    let mut config = HearthConfig::load(&serve.paths);
    config.gateway.enabled = false;
    config.save(&serve.paths).unwrap();
    until("off by hand", 10, || serve.gateway().0 == GatewayStatus::Off && !serve.listens());
}

#[test]
fn off_closes_it_also_when_the_settings_are_broken() {
    let serve = Serve::start(true, false);
    until("on", 20, || serve.is_on() && serve.listens());
    let file = HearthConfig::config_path(&serve.paths);
    let good = std::fs::read(&file).unwrap();
    std::fs::write(&file, "{ broken").unwrap();
    let out = hearth(&serve.tmp).args(["gateway", "off"]).stderr(Stdio::piped()).output().unwrap();
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(!out.status.success() && said.contains("No phone can reach this PC now") && said.contains("Correct"), "{said}");
    assert!(!serve.listens() && serve.gateway().1.is_none());
    assert!(matches!(serve.gateway().0, GatewayStatus::Closed(Closed::SettingsUnreadable(_))));
    std::fs::write(&file, good).unwrap();
    assert_eq!(gateway::turn_off(&serve.paths).unwrap(), GatewayStatus::Off);
}

#[test]
fn a_paired_device_reads_serves_queue_through_the_gateway() {
    let serve = Serve::start(true, false);
    until("on", 20, || serve.is_on());
    let code = Store::open(&serve.paths).unwrap().create_code("laptop", chrono::Utc::now().timestamp()).unwrap();
    let t = Instant::now();
    let body = format!(r#"{{"code": "{code}", "name": "laptop"}}"#);
    let paired = serve.ask(&format!("POST /pair HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\n\r\n{body}", body.len()));
    let env = serve.ask(&format!("GET /env HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {}\r\n\r\n", paired["token"].as_str().unwrap()));
    println!("MEASURED paired, and the first /env, in {:?}", t.elapsed());
    assert_eq!(env["anvil"], serde_json::json!({"running": 0, "queued": 0, "deferred": 0}), "{env}");
}

#[test]
fn a_new_certificate_removes_every_phone_and_is_shown_at_once() {
    let serve = Serve::start(false, true);
    let on = serve.run(&["gateway", "on"]);
    assert!(on.contains("On, encrypted, on this PC only"), "{on}");
    let certificate = |text: &str| text.lines().find_map(|l| l.strip_prefix("certificate (SHA-256): ")).unwrap().to_string();
    let pair = serve.run(&["pair"]);
    assert!(pair.contains("HEARTH1/"), "{pair}");
    let store = Store::open(&serve.paths).unwrap();
    let now = chrono::Utc::now().timestamp();
    let code = store.create_code("phone", now).unwrap();
    store.redeem(&code, "", now).unwrap().unwrap();
    assert_eq!(store.list(now).unwrap().len(), 1);
    let (_, before) = serve.gateway();
    let t = Instant::now();
    let renewed = serve.run(&["gateway", "renew"]);
    println!("MEASURED renewed in {:?}", t.elapsed());
    assert!(renewed.contains("Pair every phone again") && renewed.contains("gateway: On, encrypted"), "{renewed}");
    assert!(store.list(now).unwrap().is_empty());
    assert_ne!(serve.gateway().1, before, "another program, with the new one");
    assert_ne!(certificate(&serve.run(&["pair"])), certificate(&pair));
    assert!(serve.run(&["gateway", "status"]).contains("On, encrypted"));
}

/// Whoever runs a `hearth` command that has to start `serve` reads its output to the end: that end must come with the
/// command's own, not when `serve` stops.
#[test]
fn a_command_that_starts_serve_does_not_keep_its_caller_waiting() {
    let mut serve = Serve::start(false, false);
    serve.child.kill().unwrap();
    serve.child.wait().unwrap();
    let mut asked = hearth(&serve.tmp).args(["inbox", "--session", "s1"]).stdout(Stdio::piped()).spawn().unwrap();
    let mut out = asked.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut said = String::new();
        let _ = out.read_to_string(&mut said);
        let _ = tx.send(said);
    });
    asked.wait().unwrap();
    let said = rx.recv_timeout(Duration::from_secs(10));
    let runs = Client::connect(&serve.paths).is_ok();
    serve.run(&["serve", "--stop"]);
    assert!(runs, "the command started serve");
    assert!(said.expect("the output ends with the command").contains("No new messages"));
}

/// Run by hand with `--ignored --nocapture`: the memory of the gateway's program after a phone read everything.
#[test]
#[ignore]
fn measured_memory_at_rest() {
    let serve = Serve::start(false, true);
    serve.run(&["gateway", "on"]);
    std::thread::sleep(Duration::from_secs(10));
    let pid = serve.gateway().1.unwrap();
    for pid in [pid, serve.child.id()] {
        let ask = format!("$p = Get-Process -Id {pid}; '{{0:N1}} MB private, {{1:N1}} MB working set, {{2}} threads, {{3:N2}} s of CPU' -f ($p.PrivateMemorySize64/1MB), ($p.WorkingSet64/1MB), $p.Threads.Count, $p.CPU");
        let out = Command::new("powershell").args(["-NoProfile", "-Command", &ask]).output().unwrap();
        println!("MEASURED {}: {}", if pid == serve.child.id() { "serve" } else { "gateway" }, String::from_utf8_lossy(&out.stdout).trim());
    }
}
