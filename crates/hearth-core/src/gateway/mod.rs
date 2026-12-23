//! The read-only gateway and device pairing: what a phone or another of the user's machines reads. Off unless
//! `gateway.enabled`; a listener separate from serve's loopback control protocol, which it never widens.
//!
//! - `http`: the wire. `limits`: how much of it one caller may take. `wrong_codes`: tries at pairing that fail.
//! - `answers`: what is asked and answered. `live`: where the answers come from.
//! - `conversation`, `changes`, `usage`: one session's text, what changed since, what each plan has left.
//! - `secrets`: hides keys in every text before it leaves.
//! - `store`: codes, tokens and levels. `log`: what each phone asked. `machines`: the client side (`hearth machines`).

mod answers;
mod changes;
mod conversation;
mod http;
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
mod usage;
mod wrong_codes;

pub use answers::{Gateway, GatewaySource, MAX_PAIR_FAILURES};
pub use changes::{Stamps, Thing};
pub use http::{start, MAX_REQUEST};
pub use log::{LogRec, MAX_LOG};
pub use live::{anvil_view, gateway_env, session_page, session_rows, LiveSource};
pub use machines::{add_machine, list_machines, probe, remove_machine, MachineEntry};
pub use sha256::{sha256, sha256_hex};
pub(crate) use store::{migrate_v11, migrate_v6};
pub use store::{clean_device, Caller, Level, Store, TokenRec, CODE_TTL_SECS, TOKEN_IDLE_SECS};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GatewayConfig {
    /// Off by default: nothing listens beyond loopback until the user turns it on.
    pub enabled: bool,
    pub port: u16,
    /// The address to listen on. `hearth gateway on` fills it in with this machine's private LAN address; an unset
    /// value is auto-picked at start only when that address is RFC 1918. Never all interfaces unless written here.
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
) -> Result<Option<std::net::SocketAddr>, String> {
    if !cfg.enabled {
        return Ok(None);
    }
    let gw = Gateway::new(Store::open(paths)?, source);
    start(&cfg.listen_addr()?, gw).map(Some)
}

/// RFC 1918 only. Tailscale's 100.64.0.0/10 is never picked for the user: it needs an explicit `bind`.
fn is_rfc1918(ip: std::net::IpAddr) -> bool {
    matches!(ip, std::net::IpAddr::V4(v) if v.is_private())
}

fn host_port(host: &str, port: u16) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

impl GatewayConfig {
    fn explicit_bind(&self) -> Option<&str> {
        self.bind.as_deref().map(str::trim).filter(|b| !b.is_empty())
    }

    /// This machine's RFC 1918 LAN address, if it has one.
    pub fn auto_bind() -> Result<String, String> {
        lan_ip().filter(|ip| is_rfc1918(*ip)).map(|ip| ip.to_string()).ok_or_else(|| {
            "no 10.x / 172.16-31.x / 192.168.x LAN address found; set gateway.bind in ~/.hearth/config.json to the \
             address to listen on (a Tailscale 100.x address always needs an explicit bind)"
                .to_string()
        })
    }

    /// Where to listen. An explicit `bind` is used as given. Unset, only an RFC 1918 LAN address is used (never all
    /// interfaces); with none, the gateway refuses to start.
    pub fn listen_addr(&self) -> Result<String, String> {
        match self.explicit_bind() {
            Some(b) => Ok(host_port(b, self.port)),
            None => Ok(host_port(&Self::auto_bind()?, self.port)),
        }
    }

    /// The host a pairing link should name: the configured bind, else this machine's LAN address.
    pub fn link_host(&self) -> String {
        match self.explicit_bind().filter(|b| *b != "0.0.0.0" && *b != "::") {
            Some(b) if b.contains(':') && !b.starts_with('[') => format!("[{b}]"),
            Some(b) => b.to_string(),
            None => lan_ip().map(|ip| ip.to_string()).unwrap_or_else(|| "127.0.0.1".to_string()),
        }
    }
}

/// The address this machine would use to reach the LAN. Sends nothing: a UDP "connect" only picks a route.
fn lan_ip() -> Option<std::net::IpAddr> {
    let sock = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("192.0.2.1:9").ok()?;
    let ip = sock.local_addr().ok()?.ip();
    (!ip.is_unspecified() && !ip.is_loopback()).then_some(ip)
}

/// `hearth pair`: a one-time code, and the `host:port` to give the other machine with it. The code is not put in
/// a URL: it travels only in a request body.
pub fn new_pair_code(
    paths: &crate::paths::HearthPaths,
    cfg: &GatewayConfig,
    device: &str,
) -> Result<(String, String), String> {
    let code = Store::open(paths)?.create_code(device, chrono::Utc::now().timestamp())?;
    Ok((format!("{}:{}", cfg.link_host(), cfg.port), code))
}

#[cfg(test)]
mod addr_tests {
    use super::*;

    #[test]
    fn only_rfc1918_addresses_are_auto_picked() {
        for ok in ["10.1.2.3", "172.16.0.1", "172.31.255.1", "192.168.1.5"] {
            assert!(is_rfc1918(ok.parse().unwrap()), "{ok}");
        }
        for no in ["8.8.8.8", "172.32.0.1", "100.64.0.1", "100.127.1.1", "::1", "fd00::1"] {
            assert!(!is_rfc1918(no.parse().unwrap()), "{no}");
        }
        assert_eq!(host_port("fe80::1", 7480), "[fe80::1]:7480");
        assert_eq!(host_port("10.0.0.2", 7480), "10.0.0.2:7480");
        let cfg = GatewayConfig { bind: Some("100.100.1.1".into()), ..Default::default() };
        assert_eq!(cfg.listen_addr().unwrap(), "100.100.1.1:7480", "an explicit Tailscale bind is honoured");
    }
}
