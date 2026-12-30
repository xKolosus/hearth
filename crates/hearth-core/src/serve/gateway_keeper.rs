//! Serve's side of the gateway for phones: it starts the gateway's program while the settings turn it on, keeps what that
//! program says of itself, and starts it again when it crashes. All of it happens on one thread that sleeps until the
//! program says something or somebody gives an order, so nothing here holds up serve. While the gateway is off, no
//! program runs.

use super::endpoint::Endpoint;
use super::protocol::{GatewayOrder, Request};
use crate::gateway::{Closed, GatewayConfig, GatewayStatus};
use crate::os::{end_process_tree, random_token, same_secret, start_tracked, JobMeter};
use crate::paths::HearthPaths;
use crate::HearthConfig;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// The pause before a crashed program is started again; it doubles each time, up to [`LONGEST_PAUSE`].
const FIRST_PAUSE: Duration = Duration::from_millis(500);
const LONGEST_PAUSE: Duration = Duration::from_secs(60);
/// A program that ran this long did not crash because of how it starts.
const STEADY: Duration = Duration::from_secs(60);

/// The hidden subcommand of `hearth` that is the gateway's program.
pub const GATEWAY_PROGRAM: &str = "gateway-program";

pub struct GatewayKeeper {
    paths: HearthPaths,
    exe: PathBuf,
    /// Serve as its program sees it, with a token of its own: the one in `serve.json` can do everything.
    serve: Endpoint,
    state: Mutex<State>,
    ordered: Condvar,
}

struct State {
    /// Rises with each order that ends the program or needs a new one: what an earlier program still says is old.
    turn: u64,
    status: GatewayStatus,
    running: Option<Running>,
}

struct Running {
    cfg: GatewayConfig,
    pid: u32,
    /// The program and all it started; they end when this is dropped, and with serve, however serve ends.
    job: Option<JobMeter>,
}

impl Running {
    fn end(self) {
        if self.job.as_ref().is_none_or(|job| job.terminate(1).is_err()) {
            // Not under a lock that serve waits for: this one can take seconds.
            std::thread::spawn(move || end_process_tree(self.pid));
        }
    }
}

impl GatewayKeeper {
    /// `exe` is `hearth` itself, and `port` the one where serve answers.
    pub fn start(paths: HearthPaths, exe: PathBuf, port: u16) -> Result<Arc<GatewayKeeper>, String> {
        let serve = Endpoint { port, token: random_token()?, pid: std::process::id() };
        let state = State { turn: 0, status: GatewayStatus::Changing, running: None };
        let keeper = Arc::new(GatewayKeeper { paths, exe, serve, state: Mutex::new(state), ordered: Condvar::new() });
        let this = Arc::clone(&keeper);
        std::thread::spawn(move || this.keep());
        Ok(keeper)
    }

    /// Whether the gateway's program may ask that: it faces the network, so its token reads the queue and does nothing
    /// else.
    pub fn may_ask(&self, token: &str, request: &Request) -> bool {
        may_ask(&self.serve.token, token, request)
    }

    /// Takes `order` and says how the gateway stands then, with the program's process id. It waits for nothing.
    pub fn take(&self, order: GatewayOrder) -> (GatewayStatus, Option<u32>) {
        if order != GatewayOrder::Look {
            let settings = self.settings();
            let mut s = self.lock();
            let is_as_ordered = order == GatewayOrder::Apply
                && match (&settings, &s.running) {
                    (Ok(cfg), Some(running)) => *cfg == running.cfg,
                    (Ok(cfg), None) => !cfg.enabled && s.status == GatewayStatus::Off,
                    (Err(_), _) => false,
                };
            if !is_as_ordered {
                s.turn += 1;
                s.status = GatewayStatus::Changing;
                if let Some(running) = s.running.take() {
                    running.end();
                }
                self.ordered.notify_all();
            }
        }
        let s = self.lock();
        (s.status.clone(), s.running.as_ref().map(|r| r.pid))
    }

    fn settings(&self) -> Result<GatewayConfig, String> {
        HearthConfig::load_strict(&self.paths).map(|c| c.gateway)
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes the state unless another order came since `turn`.
    fn set(&self, turn: u64, status: GatewayStatus) {
        let mut s = self.lock();
        if s.turn == turn {
            s.status = status;
        }
    }

    /// Sleeps until an order after `turn` comes, at most `for_at_most`.
    fn wait(&self, turn: u64, for_at_most: Option<Duration>) {
        let is_old = |s: &mut State| s.turn == turn;
        match for_at_most {
            None => drop(self.ordered.wait_while(self.lock(), is_old)),
            Some(t) => drop(self.ordered.wait_timeout_while(self.lock(), t, is_old)),
        }
    }

    fn keep(&self) {
        let mut pause = FIRST_PAUSE;
        loop {
            let turn = self.lock().turn;
            let cfg = match self.settings() {
                Ok(cfg) if cfg.enabled => cfg,
                Ok(_) => {
                    self.set(turn, GatewayStatus::Off);
                    self.wait(turn, None);
                    continue;
                }
                Err(e) => {
                    self.set(turn, GatewayStatus::Closed(Closed::SettingsUnreadable(e)));
                    self.wait(turn, Some(LONGEST_PAUSE));
                    continue;
                }
            };
            let began = Instant::now();
            let ended_well = self.run_once(turn, cfg);
            if began.elapsed() >= STEADY {
                pause = FIRST_PAUSE;
            }
            if self.lock().turn != turn {
                pause = FIRST_PAUSE;
                continue;
            }
            if ended_well && began.elapsed() >= FIRST_PAUSE {
                // The settings changed under it, and it made room for one that knows the new ones.
                self.set(turn, GatewayStatus::Changing);
                continue;
            }
            let mut s = self.lock();
            // What it said last can be the reason.
            if s.turn == turn && !matches!(s.status, GatewayStatus::Closed(_)) {
                s.status = GatewayStatus::Closed(Closed::Stopped);
            }
            drop(s);
            self.wait(turn, Some(pause));
            pause = (pause * 2).min(LONGEST_PAUSE);
        }
    }

    /// Runs the program until it ends. True when it ended because it was time to.
    fn run_once(&self, turn: u64, cfg: GatewayConfig) -> bool {
        let (mut child, job) = match self.spawn() {
            Ok(started) => started,
            Err(e) => {
                self.set(turn, GatewayStatus::Closed(Closed::Other(format!("The gateway's program did not start: {e}."))));
                return false;
            }
        };
        // Its input ends with serve too, so it ends even where the job could not be made.
        let (mut lifeline, said) = (child.stdin.take(), child.stdout.take());
        if let (Some(line), Ok(serve)) = (&mut lifeline, serde_json::to_string(&self.serve)) {
            // A program that is gone already is seen below.
            let _ = writeln!(line, "{serve}");
        }
        let running = Running { cfg, pid: child.id(), job };
        {
            let mut s = self.lock();
            if s.turn == turn {
                s.running = Some(running);
            } else {
                drop(s);
                running.end();
            }
        }
        for line in said.into_iter().flat_map(|out| BufReader::new(out).lines()).map_while(Result::ok) {
            if let Ok(status) = serde_json::from_str(&line) {
                self.set(turn, status);
            }
        }
        // Its output ended, so it did, or it is of no more use.
        drop(lifeline);
        let ended_well = child.try_wait().is_ok_and(|e| e.is_some_and(|e| e.success())) || {
            // The process is a moment behind its output.
            std::thread::sleep(Duration::from_millis(50));
            let ended = child.try_wait();
            let _ = child.kill();
            ended.is_ok_and(|e| e.is_some_and(|e| e.success()))
        };
        let _ = child.wait();
        let mut s = self.lock();
        if s.turn == turn {
            s.running = None;
        }
        ended_well
    }

    fn spawn(&self) -> Result<(Child, Option<JobMeter>), String> {
        let mut cmd = Command::new(&self.exe);
        cmd.arg(GATEWAY_PROGRAM).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        start_tracked(&mut cmd).map_err(|e| format!("{}: {e}", self.exe.display()))
    }
}

fn may_ask(ours: &str, token: &str, request: &Request) -> bool {
    matches!(request, Request::ReadQueue { .. }) && same_secret(token, ours)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::serve::PhoneHolder;

    #[test]
    fn the_programs_token_reads_the_queue_and_does_nothing_else() {
        assert!(may_ask("theirs", "theirs", &Request::ReadQueue { all: true }));
        assert!(!may_ask("theirs", "other", &Request::ReadQueue { all: true }) && !may_ask("theirs", "", &Request::ReadQueue { all: false }));
        for other in [Request::Ping, Request::Status, Request::Shutdown, Request::Gateway { order: GatewayOrder::Look }] {
            assert!(!may_ask("theirs", "theirs", &other), "{other:?}");
        }
        // Nor does it see or take the phones that agents work with.
        let holder = PhoneHolder { session: "s-1".into(), seat: None, name: None, pid: None };
        for phone in [
            Request::PhoneAcquire { device: "emulator-5554".into(), holder: holder.clone(), seconds: None },
            Request::PhoneRelease { device: "emulator-5554".into(), holder },
            Request::PhoneLeases,
        ] {
            assert!(!may_ask("theirs", "theirs", &phone), "{phone:?}");
        }
    }
}
