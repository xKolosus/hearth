//! Talking to `hearth serve` from the CLI, hearth-mcp or the tray: connect with the endpoint's token, send one line,
//! read one line. `connect_or_start` starts a hidden serve when none answers.

use super::endpoint::Endpoint;
use super::protocol::{Envelope, Request, Response};
use crate::paths::HearthPaths;
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub struct Client {
    reader: BufReader<TcpStream>,
    writer: TcpStream,
    token: String,
}

impl Client {
    /// Connects to the running serve, if any.
    pub fn connect(paths: &HearthPaths) -> Result<Client, String> {
        Client::connect_within(paths, Duration::from_secs(30))
    }

    /// Connects to the running serve, which may take `reply_within` for each answer. After an answer that did not come in
    /// time the connection is of no more use.
    pub fn connect_within(paths: &HearthPaths, reply_within: Duration) -> Result<Client, String> {
        let mut c = Client::at(&Endpoint::read(paths).ok_or("hearth serve is not running")?, reply_within)?;
        // A stale serve.json may point at a port someone else now uses: make sure serve answers.
        match c.call(Request::Ping)? {
            Response::Ok => Ok(c),
            Response::Error { message } => Err(format!("hearth serve refused: {message}")),
            other => Err(format!("unexpected reply to ping: {other:?}")),
        }
    }

    /// Connects to the serve at `ep`, and asks it nothing yet.
    pub(crate) fn at(ep: &Endpoint, reply_within: Duration) -> Result<Client, String> {
        let addr = SocketAddr::from(([127, 0, 0, 1], ep.port));
        let stream = TcpStream::connect_timeout(&addr, Duration::from_millis(500))
            .map_err(|e| format!("hearth serve does not answer: {e}"))?;
        let _ = stream.set_read_timeout(Some(reply_within));
        let writer = stream.try_clone().map_err(|e| e.to_string())?;
        Ok(Client { reader: BufReader::new(stream), writer, token: ep.token.clone() })
    }

    /// Connects, starting `hearth serve` hidden in the background if none answers.
    pub fn connect_or_start(paths: &HearthPaths) -> Result<Client, String> {
        if let Ok(c) = Client::connect(paths) {
            return Ok(c);
        }
        start_serve(&hearth_exe()?)?;
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            std::thread::sleep(Duration::from_millis(150));
            match Client::connect(paths) {
                Ok(c) => return Ok(c),
                Err(e) if Instant::now() > deadline => return Err(format!("started hearth serve, but {e}")),
                Err(_) => {}
            }
        }
    }

    pub fn call(&mut self, request: Request) -> Result<Response, String> {
        let env = Envelope { token: self.token.clone(), request };
        let line = serde_json::to_string(&env).map_err(|e| e.to_string())?;
        writeln!(self.writer, "{line}").and_then(|_| self.writer.flush()).map_err(|e| format!("send: {e}"))?;
        let mut reply = String::new();
        self.reader.read_line(&mut reply).map_err(|e| format!("receive: {e}"))?;
        if reply.is_empty() {
            return Err("hearth serve closed the connection".into());
        }
        serde_json::from_str(reply.trim()).map_err(|e| format!("bad reply: {e}"))
    }
}

/// `hearth` (the CLI binary) beside the running executable: the CLI itself, hearth-mcp or the tray.
pub fn hearth_exe() -> Result<PathBuf, String> {
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = me.parent().ok_or("no folder for the running executable")?;
    let name = if cfg!(windows) { "hearth.exe" } else { "hearth" };
    let exe = dir.join(name);
    if exe.exists() {
        Ok(exe)
    } else {
        Err(format!("{} not found beside {}", name, me.display()))
    }
}

fn start_serve(exe: &Path) -> Result<(), String> {
    // serve stays: with our output in its hands, whoever reads it would wait until serve stops.
    crate::os::keep_handles_from_children();
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("serve")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    crate::model::hide_console_window(&mut cmd);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        // Its own process group, so a Ctrl+C meant for the build that started it does not stop serve.
        cmd.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
    }
    cmd.spawn().map(|_| ()).map_err(|e| format!("start {}: {e}", exe.display()))
}
