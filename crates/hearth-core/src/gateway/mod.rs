//! The read-only gateway and device pairing: what a phone or another of the user's machines reads. Off unless
//! `gateway.enabled`; a listener separate from serve's loopback control protocol, which it never widens.
//!
//! - `http`: the wire. `limits`: how much of it one caller may take. `wrong_codes`: tries at pairing that fail.
//! - `answers`: what is asked and answered. `live`: where the answers come from. `job_projects`: which
//!   project a job of Anvil's belongs to.
//! - `conversation`, `changes`, `usage`: one session's text, what changed since, what each plan has left.
//! - `transcript`: reads a bounded part of a conversation's file.
//! - `secrets`: hides keys in every text before it leaves.
//! - `store`: codes, tokens and levels. `log`: what each phone asked. `machines`: the client side (`hearth machines`).

mod answers;
mod changes;
mod conversation;
mod http;
mod job_projects;
mod limits;
mod live;
mod log;
mod machines;
mod secrets;
mod sha256;
mod store;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_attack;
#[cfg(test)]
mod tests_measured;
#[cfg(test)]
mod tests_watch;
mod transcript;
mod usage;
mod wrong_codes;

pub use answers::{Gateway, GatewaySource, MAX_PAIR_FAILURES};
pub use changes::{Stamps, Thing};
pub use http::{start, MAX_REQUEST};
pub use log::{LogRec, MAX_LOG};
pub use live::{gateway_env, session_page, session_rows, LiveSource};
pub use machines::{add_machine, list_machines, probe, remove_machine, MachineEntry};
pub use sha256::{sha256, sha256_hex};
pub(crate) use store::{migrate_v11, migrate_v6};
pub use store::{clean_device, Caller, Level, Store, TokenRec, CODE_TTL_SECS, TOKEN_IDLE_SECS};

use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GatewayConfig {
    /// Off by default: nothing listens until the user turns it on.
    pub enabled: bool,
    pub port: u16,
    /// The address to listen on. Until the connection is encrypted only this PC's own (127.0.0.1) is used, whatever is
    /// written here; unset means that one.
    pub bind: Option<String>,
}

impl Default for GatewayConfig {
    fn default() -> Self {
        Self { enabled: false, port: 7480, bind: None }
    }
}

/// Starts the listener only when the config turns it on; `Ok(None)` when off.
pub fn start_if_enabled(
    cfg: &GatewayConfig,
    paths: &crate::paths::HearthPaths,
    source: std::sync::Arc<dyn GatewaySource>,
) -> Result<Option<SocketAddr>, String> {
    if !cfg.enabled {
        return Ok(None);
    }
    let gw = Gateway::new(Store::open(paths)?, source);
    start(cfg.listen_addr(), gw).map(Some)
}

/// Where the gateway listens: this PC's own address, which no other device on the network can reach.
const THIS_PC: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

impl GatewayConfig {
    /// The address in the settings: `None` when there is none, `Err` with its text when it is not this PC's own.
    fn written_address(&self) -> Result<Option<IpAddr>, &str> {
        match self.bind.as_deref().map(str::trim).filter(|b| !b.is_empty()) {
            None | Some("localhost") => Ok(None),
            Some(b) => match b.trim_matches(['[', ']']).parse::<IpAddr>() {
                Ok(ip) if ip.is_loopback() => Ok(Some(ip)),
                _ => Err(b),
            },
        }
    }

    /// Why the gateway may not be turned on with the address in the settings.
    pub fn check_address(&self) -> Result<(), String> {
        self.written_address().map(|_| ()).map_err(|b| {
            format!(
                "the gateway does not listen on {b}: not before the connection is encrypted, because anyone on the same \
                 network could read it. Until then it listens on this PC only. Take \"bind\" out of \"gateway\" in \
                 ~/.hearth/config.json, then turn it on again."
            )
        })
    }

    /// Where to listen. An older setting that names a network address leads to this PC's own, never to the network.
    pub fn listen_addr(&self) -> SocketAddr {
        SocketAddr::new(self.written_address().ok().flatten().unwrap_or(THIS_PC), self.port)
    }
}

/// `hearth pair`: a one-time code, and the `host:port` to give the other machine with it. The code is not put in
/// a URL: it travels only in a request body.
pub fn new_pair_code(
    paths: &crate::paths::HearthPaths,
    cfg: &GatewayConfig,
    device: &str,
) -> Result<(String, String), String> {
    let code = Store::open(paths)?.create_code(device, chrono::Utc::now().timestamp())?;
    Ok((cfg.listen_addr().to_string(), code))
}

#[cfg(test)]
mod addr_tests {
    use super::*;

    fn with(bind: Option<&str>) -> GatewayConfig {
        GatewayConfig { bind: bind.map(Into::into), ..Default::default() }
    }

    #[test]
    fn it_listens_on_this_pc_only_whatever_the_settings_name() {
        for own in [None, Some(""), Some(" localhost "), Some("127.0.0.1")] {
            assert_eq!(with(own).listen_addr().to_string(), "127.0.0.1:7480", "{own:?}");
            assert_eq!(with(own).check_address(), Ok(()));
        }
        assert_eq!(with(Some("[::1]")).listen_addr().to_string(), "[::1]:7480");
        for open in ["192.168.1.42", "10.0.0.2", "100.100.1.1", "0.0.0.0", "::", "fd00::1", "8.8.8.8", "my-pc", "127.0.0.1.example.com"] {
            let cfg = with(Some(open));
            assert_eq!(cfg.listen_addr().to_string(), "127.0.0.1:7480", "{open}");
            let why = cfg.check_address().unwrap_err();
            assert!(why.contains(open) && why.contains("not before the connection is encrypted"), "{why}");
        }
    }
}
