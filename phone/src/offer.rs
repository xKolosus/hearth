//! Reads the code Hearth shows on the PC: `HEARTH1/<fingerprint>/<code>/<port>/<address>+<address>`. The PC writes it in
//! `hearth-core/src/gateway/offer.rs`, which explains the form; the test there and the one here read the same example.
//! For the camera it is a link, `hearth://` and the same text.

use std::net::{IpAddr, SocketAddr};

const FORM: &str = "HEARTH1";
const MAX_TEXT: usize = 600;
pub(crate) const MAX_ADDRESSES: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub addresses: Vec<SocketAddr>,
    pub code: String,
    /// SHA-256 of the PC's certificate, in hex: the app talks to no machine with another one.
    pub fingerprint: String,
}

pub fn read(text: &str) -> Result<Offer, String> {
    let unknown = || "This is no code of Hearth's. On the PC, open Settings, Phones, Add a phone.".to_string();
    let broken = || "This code is incomplete. Have the PC show a new one.".to_string();
    let text: String = text.split_whitespace().collect();
    if text.len() > MAX_TEXT || !text.is_ascii() {
        return Err(unknown());
    }
    let mut parts = text.strip_prefix("hearth://").unwrap_or(&text).split('/');
    // Some readers write the first part of a link in small letters.
    match parts.next().map(str::to_ascii_uppercase).as_deref() {
        Some(FORM) => {}
        Some(other) if other.strip_prefix("HEARTH").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) => {
            return Err("This code is from another version of Hearth. Update the app and Hearth on the PC.".into());
        }
        _ => return Err(unknown()),
    }
    let [Some(fingerprint), Some(code), Some(port), Some(addresses), None] = std::array::from_fn(|_| parts.next()) else {
        return Err(broken());
    };
    let fingerprint = from_base32(fingerprint).ok_or_else(broken)?;
    if code.len() != 20 || !code.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(broken());
    }
    let port: u16 = port.parse().ok().filter(|p| *p != 0).ok_or_else(broken)?;
    let addresses: Option<Vec<IpAddr>> = addresses.split('+').map(|a| a.parse().ok()).collect();
    let addresses = addresses.filter(|a| a.len() <= MAX_ADDRESSES).ok_or_else(broken)?;
    if !addresses.iter().all(|ip| is_near(*ip)) {
        return Err("This code leads to a machine outside your network.".into());
    }
    Ok(Offer {
        addresses: addresses.into_iter().map(|ip| SocketAddr::new(ip, port)).collect(),
        code: code.to_lowercase(),
        fingerprint: fingerprint.iter().map(|b| format!("{b:02x}")).collect(),
    })
}

/// This device, a home or office network, or a private one such as Tailscale's: never a machine on the internet.
pub(crate) fn is_near(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => a.is_loopback() || a.is_private() || a.is_link_local() || (a.octets()[0] == 100 && a.octets()[1] & 0xC0 == 64),
        IpAddr::V6(a) => a.is_loopback() || a.segments()[0] & 0xFE00 == 0xFC00 || a.segments()[0] & 0xFFC0 == 0xFE80,
    }
}

/// 52 characters of five bits each; the last one carries a single bit, and bits that mean nothing must be 0.
fn from_base32(text: &str) -> Option<[u8; 32]> {
    if text.len() != 52 {
        return None;
    }
    let mut out = [0u8; 32];
    for (c, letter) in text.bytes().enumerate() {
        let value = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".iter().position(|b| *b == letter)?;
        for n in 0..5 {
            if value >> (4 - n) & 1 == 1 {
                let bit = c * 5 + n;
                *out.get_mut(bit / 8)? |= 1 << (7 - bit % 8);
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(addresses: &str) -> String {
        format!("HEARTH1/{}A/0F3A0F3A0F3A0F3A0F3A/7480/{addresses}", "A".repeat(51))
    }

    #[test]
    fn it_reads_the_pcs_code_also_when_it_was_copied_with_line_breaks() {
        let o = read(&text("192.168.1.20+100.101.102.103")).unwrap();
        assert_eq!(o.addresses, ["192.168.1.20:7480".parse().unwrap(), "100.101.102.103:7480".parse().unwrap()]);
        assert_eq!((o.code.as_str(), o.fingerprint.as_str()), ("0f3a0f3a0f3a0f3a0f3a", "0".repeat(64).as_str()));
        let broken_up = text("192.168.1.20").replace("/7480", "\n/7480 ");
        assert_eq!(read(&broken_up).unwrap().addresses.len(), 1);
        let link = format!("hearth://{}", text("192.168.1.20"));
        assert_eq!(read(&link), read(&text("192.168.1.20")));
        assert_eq!(read(&link.replace("HEARTH1", "hearth1")), read(&link));
    }

    #[test]
    fn it_refuses_a_machine_on_the_internet_and_anything_that_is_no_code() {
        assert!(read(&text("192.168.1.20+8.8.8.8")).unwrap_err().contains("outside your network"));
        assert!(read(&text("172.32.0.1")).is_err());
        assert!(read("https://example.com").unwrap_err().contains("no code of Hearth's"));
        assert!(read("HEARTH2/x").unwrap_err().contains("another version"));
        assert!(read(&text("192.168.1.20")[..60]).unwrap_err().contains("incomplete"));
    }
}
