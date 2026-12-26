//! What another device needs to pair with this PC, and its form for a QR code.
//!
//! `HEARTH1/<fingerprint>/<code>/<port>/<address>+<address>`, for example
//! `HEARTH1/ME…52 letters and digits/0F3A…20 digits/7480/192.168.1.20+100.101.102.103`. The fingerprint is in base32, the
//! code in hex. Only capitals, digits and `/ + . :` occur, which a QR code packs tightest: about 115 characters. The
//! number after `HEARTH` rises when an app that reads this form could not read the next one.

use super::addresses::MAX_ADDRESSES;
use super::is_private_network;
use std::net::{IpAddr, SocketAddr};

const FORM: &str = "HEARTH1";
/// Before the same text it is a link for a phone's camera: the app opens on it and connects.
pub const LINK: &str = "hearth://";
/// Longer than any offer.
const MAX_TEXT: usize = 600;
const CODE_DIGITS: usize = 20;
const BASE32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// Its owner carries it over by eye or as a QR code, never through the connection it protects.
#[derive(Clone, PartialEq, Eq)]
pub struct PairOffer {
    /// Every address this PC can be reached at now, the likeliest first, all with the same port. The device tries them
    /// all at once.
    pub addresses: Vec<SocketAddr>,
    /// Works once. It is not put in a URL: it travels only in a request body.
    pub code: String,
    /// [`super::Certificate::fingerprint`]: the device talks to no machine with another one. `None` when the connection
    /// is not encrypted; a phone does not take such an offer.
    pub fingerprint: Option<String>,
}

impl std::fmt::Debug for PairOffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut shown = f.debug_struct("PairOffer");
        shown.field("addresses", &self.addresses).field("code", &"<hidden>").field("fingerprint", &self.fingerprint).finish()
    }
}

impl PairOffer {
    /// The text for the QR code. `None` when the connection is not encrypted.
    pub fn text(&self) -> Option<String> {
        let fingerprint = base32(&bytes_of(self.fingerprint.as_deref()?)?);
        let port = self.addresses.first()?.port();
        let addresses: Vec<String> = self.addresses.iter().take(MAX_ADDRESSES).map(|a| a.ip().to_string().to_uppercase()).collect();
        Some(format!("{FORM}/{fingerprint}/{}/{port}/{}", self.code.to_uppercase(), addresses.join("+")))
    }

    /// Reads what [`PairOffer::text`] wrote: the phone's side. It refuses an offer without a fingerprint, since such a
    /// phone could not tell this PC from any other machine that answers.
    pub fn read(text: &str) -> Result<PairOffer, String> {
        let unknown = || "This is no code of Hearth's. On the PC, open Settings, Phones, Add a phone.".to_string();
        let broken = || "This code is incomplete. Have the PC show a new one.".to_string();
        let text = text.trim();
        if text.len() > MAX_TEXT || !text.is_ascii() {
            return Err(unknown());
        }
        let mut parts = text.strip_prefix(LINK).unwrap_or(text).split('/');
        match parts.next() {
            Some(FORM) => {}
            Some(other) if other.strip_prefix("HEARTH").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) => {
                return Err("This code is from another version of Hearth. Update the app and Hearth on the PC.".into());
            }
            _ => return Err(unknown()),
        }
        let [Some(fingerprint), Some(code), Some(port), Some(addresses), None] = std::array::from_fn(|_| parts.next()) else {
            return Err(broken());
        };
        if fingerprint.is_empty() {
            return Err("This code does not say how to know the PC, so it is not safe to use.".into());
        }
        let fingerprint = from_base32(fingerprint).ok_or_else(broken)?;
        if code.len() != CODE_DIGITS || !code.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(broken());
        }
        let port: u16 = port.parse().ok().filter(|p| *p != 0).ok_or_else(broken)?;
        let addresses: Option<Vec<IpAddr>> = addresses.split('+').map(|a| a.parse().ok()).collect();
        let addresses = addresses.filter(|a| a.len() <= MAX_ADDRESSES).ok_or_else(broken)?;
        // A phone is never sent to a machine on the internet.
        if !addresses.iter().all(|ip| ip.is_loopback() || is_private_network(*ip)) {
            return Err("This code leads to a machine outside your network.".into());
        }
        Ok(PairOffer {
            addresses: addresses.into_iter().map(|ip| SocketAddr::new(ip, port)).collect(),
            code: code.to_lowercase(),
            fingerprint: Some(fingerprint.iter().map(|b| format!("{b:02x}")).collect()),
        })
    }
}

/// The 32 bytes that 64 hex digits stand for.
fn bytes_of(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0; 32];
    for (n, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[n * 2..n * 2 + 2], 16).ok()?;
    }
    Some(out)
}

/// Five bits for each character, 52 in all; the last one carries a single bit.
fn base32(bytes: &[u8; 32]) -> String {
    let bit = |n: usize| bytes.get(n / 8).is_some_and(|b| b >> (7 - n % 8) & 1 == 1) as usize;
    (0..256usize.div_ceil(5)).map(|c| BASE32[(0..5).fold(0, |v, n| v << 1 | bit(c * 5 + n))] as char).collect()
}

/// One text for each fingerprint: bits that mean nothing must be 0.
fn from_base32(text: &str) -> Option<[u8; 32]> {
    let mut out = [0; 32];
    for (c, letter) in text.bytes().enumerate() {
        let value = BASE32.iter().position(|b| *b == letter)?;
        for n in (0..5).filter(|n| value >> (4 - n) & 1 == 1) {
            *out.get_mut((c * 5 + n) / 8)? |= 0x80 >> ((c * 5 + n) % 8);
        }
    }
    (base32(&out) == text).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer(addresses: &[&str]) -> PairOffer {
        PairOffer {
            addresses: addresses.iter().map(|a| a.parse().unwrap()).collect(),
            code: "0f3a55aa00ff11ee22dd".into(),
            fingerprint: Some(super::super::sha256_hex("a certificate")),
        }
    }

    #[test]
    fn an_offer_comes_back_from_its_text_which_fits_a_small_qr_code() {
        let home = offer(&["192.168.1.120:7480", "100.101.102.103:7480"]);
        let text = home.text().unwrap();
        // What the tightest form of a QR code can hold.
        assert!(text.bytes().all(|b| b.is_ascii_digit() || b.is_ascii_uppercase() || b" $%*+-./:".contains(&b)), "{text}");
        assert!(text.len() <= 122, "more than a code of 37 by 37 holds: {}", text.len());
        assert_eq!(PairOffer::read(&format!(" {text}\n")).unwrap(), home);
        let more = offer(&["10.0.0.5:81", "[fd7a:115c:a1e0::53]:81", "127.0.0.1:81"]);
        assert_eq!(PairOffer::read(&more.text().unwrap()).unwrap(), more);
        assert!(!format!("{home:?}").contains(&home.code), "a code is in no message");
    }

    #[test]
    fn an_offer_without_a_fingerprint_is_neither_written_nor_read() {
        let plain = PairOffer { fingerprint: None, ..offer(&["127.0.0.1:7480"]) };
        assert_eq!(plain.text(), None);
        assert!(PairOffer::read("HEARTH1//0F3A55AA00FF11EE22DD/7480/192.168.1.20").unwrap_err().contains("not safe"));
    }

    #[test]
    fn a_damaged_or_foreign_code_is_refused() {
        let text = offer(&["192.168.1.20:7480"]).text().unwrap();
        for cut in 0..text.len() - 1 {
            // Cut within the last address it can still be one: 192.168.1.2.
            assert!(PairOffer::read(&text[..cut]).is_err() || cut > text.len() - 3, "{}", &text[..cut]);
        }
        let parts: Vec<&str> = text.split('/').collect();
        let with = |n: usize, part: &str| {
            let mut p = parts.clone();
            p[n] = part;
            PairOffer::read(&p.join("/"))
        };
        assert!(with(0, "HEARTH2").unwrap_err().contains("Update"));
        for other in ["", "HEARTH", "HEARTHX", "hearth1", "https:"] {
            assert!(with(0, other).unwrap_err().contains("no code of Hearth's"), "{other}");
        }
        let long = format!("{}A", parts[1]);
        for odd in ["A", &parts[1][1..], &long, &parts[1].to_lowercase(), &format!("{}B", &parts[1][..51])] {
            assert!(with(1, odd).is_err(), "{odd}");
        }
        for odd in ["", "0F3A", "0F3A55AA00FF11EE22DG", "0F3A55AA00FF11EE22DD0"] {
            assert!(with(2, odd).is_err(), "{odd}");
        }
        for odd in ["", "0", "65536", "-1", "x"] {
            assert!(with(3, odd).is_err(), "{odd}");
        }
        let nine = ["10.0.0.1"; 9].join("+");
        for odd in ["", "my-pc", "192.168.1", "10.0.0.1+", "8.8.8.8", "0.0.0.0", "10.0.0.1+1.1.1.1", "2001:DB8::1", &nine] {
            assert!(with(4, odd).is_err(), "{odd}");
        }
        assert!(PairOffer::read(&format!("{text}/")).is_err() && PairOffer::read(&"HEARTH1/".repeat(200)).is_err());
        assert!(PairOffer::read("é").is_err());
    }
}
