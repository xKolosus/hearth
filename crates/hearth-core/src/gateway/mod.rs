//! The gateway and device pairing: what a phone or another of the user's machines reads, and what a phone may do. Off unless
//! `gateway.enabled`; its listeners are apart from serve's loopback control protocol, which it never widens.
//!
//! - `switch`: on, off, a new certificate, a new phone: what the settings page and the command line call. `status`: how it
//!   stands, in words. `offer`: what a QR code holds.
//! - `program`: the hidden program that answers phones, which serve starts and watches. `doors`: where it listens.
//!   `addresses`: which addresses those are.
//! - `http`: the wire. `limits`: how much of it one caller may take. `wrong_codes`: tries at pairing that fail.
//! - `certificate`: what encrypts the wire, and shows a phone that it talks to this PC.
//! - `answers`: what is asked and answered. `live`: where the answers come from. `bring_in`: a worktree's work into the main
//!   branch. `job_projects`: which project a job of Anvil's belongs to. `queue`: Anvil's queue, asked of serve.
//! - `conversation`, `changes`, `usage`: one session's text, what changed since, what each plan has left.
//! - `transcript`: reads a bounded part of a conversation's file.
//! - `secrets`: hides keys in every text before it leaves.
//! - `store`: codes, tokens and levels. `log`: what each phone asked.
//! - `machines`: the other PCs this one watches (`hearth machines`). `other_pc`: how it reads them.

mod acts;
mod addresses;
mod answers;
mod bring_in;
mod certificate;
mod changes;
mod conversation;
mod doors;
mod http;
mod job_projects;
mod limits;
mod live;
mod log;
mod machines;
mod offer;
mod other_pc;
mod phone_projects;
mod program;
mod queue;
pub(crate) mod secrets;
mod sha256;
mod status;
mod store;
mod switch;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_attack;
#[cfg(test)]
mod tests_acts;
#[cfg(test)]
mod tests_break;
#[cfg(test)]
mod tests_measured;
#[cfg(test)]
mod tests_other_pc;
#[cfg(test)]
mod tests_program;
#[cfg(test)]
mod tests_tls;
#[cfg(test)]
mod tests_watch;
mod transcript;
mod usage;
mod wrong_codes;

pub use acts::{Act, Done, DoneWith, Landable, NewSession};
pub use answers::{Gateway, GatewaySource, MAX_PAIR_FAILURES};
pub use certificate::{renew_certificate, Certificate};
pub use changes::{Stamps, Thing};
pub use http::MAX_REQUEST;
pub use log::{LogRec, MAX_LOG};
pub use live::{gateway_env, session_page, session_rows, LiveSource};
pub use machines::{add_machine, list_machines, remove_machine, MachineEntry};
pub use offer::{PairOffer, LINK};
pub use other_pc::{probe, Link, OtherItem, OtherPage, OtherSession, Said, Who};
pub use phone_projects::{holds, PhoneConfig, PhoneProject, Tick, Ticked};
pub use program::run_program;
pub use queue::{QueueSource, QueueView, ServeLink};
pub use sha256::{sha256, sha256_hex};
pub use status::{Closed, GatewayStatus};
pub(crate) use store::{migrate_v11, migrate_v6};
pub use store::{clean_device, Caller, Level, Store, TokenRec, CODE_TTL_SECS, TOKEN_IDLE_SECS};
pub(crate) use store::is_unsafe_char;
pub use switch::{add_phone, new_pair_code, renew, status, turn_off, turn_on, turn_on_for_phones};

use crate::key_vault::Vault;
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GatewayConfig {
    /// Off by default: nothing listens until the user turns it on.
    pub enabled: bool,
    pub port: u16,
    /// The address to listen on. Unset: with `tls`, every address of this PC on a private network, found by itself, and its
    /// own (127.0.0.1); without `tls`, only its own, whatever is written here. An address written here is used only while
    /// its network is private too.
    pub bind: Option<String>,
    /// Encrypts the connection with this PC's certificate, which is made when it is first needed. Off by default.
    pub tls: bool,
}

impl Default for GatewayConfig {
    fn default() -> Self {
        Self { enabled: false, port: 7480, bind: None, tls: false }
    }
}

/// Where the gateway listens: this PC's own address, which no other device on the network can reach.
const THIS_PC: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

/// Whether `ip` is one address of a home network or a private one like Tailscale's. "All addresses" (0.0.0.0) is not: it
/// would also open the gateway on every network this PC joins later.
fn is_private_network(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_private() || (v4.octets()[0] == 100 && v4.octets()[1] & 0xC0 == 64),
        IpAddr::V6(v6) => v6.is_unique_local(),
    }
}

impl GatewayConfig {
    /// The certificate to show; `None` without `tls`.
    fn certificate(&self, paths: &crate::paths::HearthPaths, vault: Option<&Vault>) -> Result<Option<Certificate>, Closed> {
        self.tls.then(|| certificate::certificate_in(paths, vault)).transpose()
    }

    /// The address in the settings: `None` when there is none, `Err` with its text when the gateway may not use it.
    fn written_address(&self) -> Result<Option<IpAddr>, &str> {
        match self.bind.as_deref().map(str::trim).filter(|b| !b.is_empty()) {
            None | Some("localhost") => Ok(None),
            Some(b) => match b.trim_matches(['[', ']']).parse::<IpAddr>() {
                Ok(ip) if ip.is_loopback() || (self.tls && is_private_network(ip)) => Ok(Some(ip)),
                _ => Err(b),
            },
        }
    }

    /// Why the gateway may not be turned on with the address in the settings.
    pub fn check_address(&self) -> Result<(), String> {
        self.written_address().map(|_| ()).map_err(|b| {
            if self.tls {
                return format!(
                    "the gateway does not listen on {b}: only on this PC's own address on a home network, such as \
                     192.168.1.20. Correct \"bind\" in \"gateway\" in ~/.hearth/config.json, then turn it on again."
                );
            }
            format!(
                "the gateway does not listen on {b}: not before the connection is encrypted, because anyone on the same \
                 network could read it. Until then it listens on this PC only. Take \"bind\" out of \"gateway\" in \
                 ~/.hearth/config.json, then turn it on again."
            )
        })
    }

    /// The one address to listen on when none is looked for. A setting the gateway may not use leads to this PC's own
    /// address, never to the network.
    pub fn listen_addr(&self) -> SocketAddr {
        SocketAddr::new(self.written_address().ok().flatten().unwrap_or(THIS_PC), self.port)
    }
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

    #[test]
    fn encrypted_it_listens_on_one_address_of_a_private_network_too() {
        let with = |bind: Option<&str>| GatewayConfig { tls: true, ..with(bind) };
        assert_eq!(with(None).listen_addr().to_string(), "127.0.0.1:7480");
        for (home, listens) in [("192.168.1.42", "192.168.1.42:7480"), ("10.0.0.2", "10.0.0.2:7480"), ("100.100.1.1", "100.100.1.1:7480"), ("[fd00::1]", "[fd00::1]:7480")] {
            assert_eq!(with(Some(home)).listen_addr().to_string(), listens);
            assert_eq!(with(Some(home)).check_address(), Ok(()));
        }
        for open in ["0.0.0.0", "::", "8.8.8.8", "100.128.0.1", "2001:db8::1", "224.0.0.1", "my-pc"] {
            assert_eq!(with(Some(open)).listen_addr().to_string(), "127.0.0.1:7480", "{open}");
            let why = with(Some(open)).check_address().unwrap_err();
            assert!(why.contains(open) && !why.contains("encrypted"), "{why}");
        }
    }
}

/// Where the next request of a phone goes on in this transcript.
#[cfg(test)]
pub(crate) fn speed_page(path: &std::path::Path, after: Option<u64>) -> u64 {
    conversation::read(path, crate::model::Provider::Anthropic, after, false).unwrap().next
}

/// What the program for phones does each second while one phone waits.
#[cfg(test)]
pub(crate) fn speed_look(paths: &crate::paths::HearthPaths) -> impl Fn() -> usize {
    struct NoQueue;
    impl queue::QueueSource for NoQueue {
        fn queue(&self, _: bool) -> Option<queue::QueueView> {
            None
        }
    }
    let live = live::LiveSource::new(paths.clone(), NoQueue);
    move || live.stamps().len()
}
