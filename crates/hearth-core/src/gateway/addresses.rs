//! The addresses of this PC that a phone may use, found without anybody typing one: on networks that Windows marks as
//! private, and Tailscale's. A public network, or one Windows says nothing about, is never among them.

use super::{is_private_network, GatewayConfig, THIS_PC};
use crate::os::{AdapterAddress, NetworkKind};
use std::net::{IpAddr, SocketAddr};

/// The gateway listens on no more than this many that it found, the likeliest: a QR code has to stay easy to scan.
pub(super) const MAX_ADDRESSES: usize = 8;

impl GatewayConfig {
    /// Whether the gateway looks for its addresses by itself: encrypted, and none is written in the settings.
    pub(super) fn finds_addresses(&self) -> bool {
        self.tls && self.bind.as_deref().is_none_or(|b| b.trim().is_empty())
    }

    /// Whether it matters which networks this PC is on. A written address has to be on a private one too, unless it is
    /// this PC's own.
    pub(super) fn looks_at_networks(&self) -> bool {
        self.finds_addresses() || !self.listen_addr().ip().is_loopback()
    }

    /// Where to listen, when `found` are the addresses a phone may use now. Those come beside this PC's own, for a phone
    /// on a cable; an address in the settings takes the place of all of them, once it is among them.
    pub(super) fn wanted(&self, found: &[IpAddr]) -> Vec<IpAddr> {
        let written = self.listen_addr().ip();
        if self.finds_addresses() {
            return std::iter::once(THIS_PC).chain(found.iter().copied().take(MAX_ADDRESSES)).collect();
        }
        if written.is_loopback() || found.contains(&written) { vec![written] } else { Vec::new() }
    }
}

/// Windows often marks Tailscale's network as public, though only the person's own devices are in it.
fn is_tailscale(a: &AdapterAddress) -> bool {
    let theirs = match a.ip {
        IpAddr::V4(v4) => v4.octets()[0] == 100 && v4.octets()[1] & 0xC0 == 64,
        // fd7a:115c:a1e0::/48
        IpAddr::V6(v6) => v6.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0],
    };
    // Such an address on another adapter is an internet provider's, with strangers in the same network.
    theirs && a.adapter.to_lowercase().starts_with("tailscale")
}

fn is_at_home(a: &AdapterAddress) -> bool {
    let shared = matches!(a.ip, IpAddr::V4(v4) if !v4.is_private());
    a.network == NetworkKind::Private && is_private_network(a.ip) && !shared
}

/// Those a phone may use, the likeliest first: the home network, Tailscale, then IPv6.
pub(super) fn for_phones(all: &[AdapterAddress]) -> Vec<IpAddr> {
    let mut found: Vec<(u8, IpAddr)> = all
        .iter()
        .filter_map(|a| match a.ip {
            _ if is_tailscale(a) => Some((1, a.ip)),
            IpAddr::V4(_) if is_at_home(a) => Some((0, a.ip)),
            IpAddr::V6(_) if is_at_home(a) => Some((2, a.ip)),
            _ => None,
        })
        .collect();
    found.sort();
    found.dedup();
    found.into_iter().map(|(_, ip)| ip).collect()
}

/// Of the addresses the gateway listens on, those a phone is told: the ones on a network, else this PC's own, which a
/// phone reaches by cable.
pub(super) fn to_tell(listens: &[SocketAddr]) -> Vec<SocketAddr> {
    let network: Vec<SocketAddr> = listens.iter().copied().filter(|a| !a.ip().is_loopback()).collect();
    if network.is_empty() { listens.to_vec() } else { network }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(ip: &str, adapter: &str, network: NetworkKind) -> AdapterAddress {
        AdapterAddress { ip: ip.parse().unwrap(), adapter: adapter.into(), network }
    }

    fn found(all: &[AdapterAddress]) -> Vec<String> {
        for_phones(all).iter().map(IpAddr::to_string).collect()
    }

    #[test]
    fn only_a_network_marked_private_and_tailscale_give_addresses() {
        use NetworkKind::*;
        let all = [
            at("127.0.0.1", "Software Loopback Interface 1", Private),
            at("fd12::7", "Wireless Adapter", Private),
            at("192.168.1.20", "Wireless Adapter", Private),
            at("192.168.1.20", "Wireless Adapter", Private),
            at("10.0.0.5", "Ethernet Controller", Private),
            at("fd7a:115c:a1e0::ab12:cd34", "Tailscale Tunnel", Public),
            at("100.101.102.103", "Tailscale Tunnel", Public),
            // Not one of these.
            at("192.168.43.9", "Wireless Adapter", Public),
            at("172.28.0.1", "Hyper-V Virtual Ethernet Adapter", Other),
            at("fd12::8", "Wireless Adapter", Public),
            at("fe80::1", "Wireless Adapter", Private),
            at("2001:db8::1", "Wireless Adapter", Private),
            at("81.2.69.142", "Ethernet Controller", Private),
            at("169.254.10.10", "Ethernet Controller", Private),
            at("0.0.0.0", "Ethernet Controller", Private),
            // An internet provider's shared network, and an address of Tailscale's that is none of its phones'.
            at("100.64.0.9", "Mobile Broadband Adapter", Private),
            at("8.8.8.8", "Tailscale Tunnel", Private),
            // Tailscale's kind of address on another adapter, and another private one on Tailscale's.
            at("fd7a:115c:a1e0::9", "Wireless Adapter", Public),
            at("fd7a:115c:a1e1::9", "Tailscale Tunnel", Public),
            at("fd12::9", "Tailscale Tunnel", Public),
        ];
        assert_eq!(found(&all), ["10.0.0.5", "192.168.1.20", "100.101.102.103", "fd7a:115c:a1e0::ab12:cd34", "fd12::7"]);
        assert!(found(&all[7..]).is_empty());
    }

    #[test]
    fn a_written_address_is_used_only_while_it_is_on_a_private_network() {
        let with = |bind: Option<&str>, tls| GatewayConfig { tls, bind: bind.map(Into::into), ..Default::default() };
        let ips = |list: &[&str]| list.iter().map(|ip| ip.parse().unwrap()).collect::<Vec<IpAddr>>();
        let found = ips(&["192.168.1.20", "10.0.0.5"]);
        let written = with(Some("10.0.0.5"), true);
        assert!(written.looks_at_networks());
        assert_eq!(written.wanted(&found), ips(&["10.0.0.5"]));
        assert!(written.wanted(&found[..1]).is_empty(), "the same rule as for those it finds");
        // This PC's own is on no network, and without encryption it is the only one.
        for own in [with(Some("127.0.0.1"), true), with(Some("10.0.0.5"), false), with(None, false)] {
            assert!(!own.looks_at_networks());
            assert_eq!(own.wanted(&found), ips(&["127.0.0.1"]));
        }
        assert_eq!(with(None, true).wanted(&found), ips(&["127.0.0.1", "192.168.1.20", "10.0.0.5"]));
        let many: Vec<IpAddr> = (1..40).map(|n| IpAddr::from([10, 0, 0, n])).collect();
        assert_eq!(with(None, true).wanted(&many).len(), 1 + MAX_ADDRESSES);
    }

    #[test]
    fn it_looks_for_addresses_only_when_encrypted_and_none_is_written() {
        let cfg = |tls, bind: Option<&str>| GatewayConfig { tls, bind: bind.map(Into::into), ..Default::default() }.finds_addresses();
        assert!(cfg(true, None) && cfg(true, Some(" ")));
        assert!(!cfg(false, None) && !cfg(true, Some("localhost")) && !cfg(true, Some("192.168.1.20")));
    }

    #[test]
    fn a_phone_is_told_of_the_network_or_else_of_the_cable() {
        let of = |list: &[&str]| to_tell(&list.iter().map(|a| a.parse().unwrap()).collect::<Vec<_>>());
        assert_eq!(of(&["127.0.0.1:1", "10.0.0.5:1"]), of(&["10.0.0.5:1"]));
        assert_eq!(of(&["127.0.0.1:1"]).len(), 1);
        assert!(of(&[]).is_empty());
    }
}
