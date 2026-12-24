//! How the gateway stands, in one form for the settings page, the command line and serve. It never says "on" while
//! nothing listens: the program that listens is the one that says so, and serve takes it back when that program ends.

use super::addresses::to_tell;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::net::{IpAddr, SocketAddr};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GatewayStatus {
    Off,
    /// It is being turned on or off, or starts anew. This lasts a moment.
    Changing,
    /// It listens, at each of these.
    On { addresses: Vec<SocketAddr>, encrypted: bool },
    /// It is turned on, and no phone can reach it.
    Closed(Closed),
}

/// Why no phone can reach the gateway though it is turned on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Closed {
    /// This system has no encrypted store for the private key.
    NoStore,
    CertificateGone,
    CertificateDamaged(String),
    /// Phones know another one.
    CertificateNotKnown,
    NoPrivateNetwork,
    /// Windows does not answer what networks there are.
    NetworksNotKnown,
    PortTaken(u16),
    /// The address in the settings is none of this PC's now, or its network is not private.
    AddressNotHere(IpAddr),
    /// The address in the settings is one the gateway may not use; the text says why.
    AddressRefused(String),
    /// `hearth serve` does not run.
    ServiceOff,
    /// `hearth serve` is from before it could be asked.
    ServiceOld,
    /// The gateway's program ended by itself. Serve starts it again.
    Stopped,
    SettingsUnreadable(String),
    Other(String),
}

const NEW_CERTIFICATE: &str = "Have a new certificate made (`hearth gateway renew`), then pair every phone again.";

impl fmt::Display for Closed {
    /// What is wrong, in a sentence.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Closed::NoStore => f.write_str(
                "The connection cannot be encrypted here: its private key needs the system's encrypted store, which Hearth cannot use.",
            ),
            Closed::CertificateGone => f.write_str("This PC's certificate is gone from the encrypted store."),
            Closed::CertificateDamaged(e) => write!(f, "This PC's certificate is damaged: {e}."),
            Closed::CertificateNotKnown => f.write_str("The certificate on this PC is not the one its phones know."),
            Closed::NoPrivateNetwork => f.write_str("This PC is on no network that Windows marks as private."),
            Closed::NetworksNotKnown => f.write_str("Windows does not tell which networks this PC is on, so none is used."),
            Closed::PortTaken(port) => write!(f, "Another program on this PC uses port {port}."),
            Closed::AddressNotHere(ip) => write!(f, "This PC does not have the address {ip} on a private network right now."),
            Closed::AddressRefused(e) => f.write_str(e),
            Closed::ServiceOff => f.write_str("Hearth's service does not run."),
            Closed::ServiceOld => f.write_str("Hearth's service is still the one from before the last update."),
            Closed::Stopped => f.write_str("The program that answers phones ended by itself. Hearth starts it again."),
            Closed::SettingsUnreadable(e) => write!(f, "Hearth's settings cannot be read: {e}."),
            Closed::Other(e) => f.write_str(e),
        }
    }
}

impl Closed {
    pub fn what_to_do(&self) -> Option<&'static str> {
        Some(match self {
            Closed::CertificateGone | Closed::CertificateDamaged(_) | Closed::CertificateNotKnown => NEW_CERTIFICATE,
            Closed::NoPrivateNetwork => {
                "Connect it to your home network. If it is connected, open that network in Windows' settings under \
                 Network and Internet, and choose Private."
            }
            Closed::NetworksNotKnown => "Hearth goes on asking. If this lasts, restart the PC.",
            Closed::PortTaken(_) => {
                "Close that program, or give \"port\" in \"gateway\" in ~/.hearth/config.json another number and pair \
                 your phones again."
            }
            Closed::AddressNotHere(_) => {
                "Take \"bind\" out of \"gateway\" in ~/.hearth/config.json: Hearth then finds the right one by itself. If the \
                 address is right, open its network in Windows' settings and choose Private."
            }
            Closed::ServiceOff => "Open Hearth: it starts its service.",
            Closed::ServiceOld => "Run `hearth serve --stop`. Hearth starts it again by itself.",
            Closed::SettingsUnreadable(_) => "Correct ~/.hearth/config.json.",
            Closed::NoStore | Closed::AddressRefused(_) | Closed::Stopped | Closed::Other(_) => return None,
        })
    }
}

impl From<Closed> for String {
    fn from(why: Closed) -> String {
        match why.what_to_do() {
            Some(then) => format!("{why} {then}"),
            None => why.to_string(),
        }
    }
}

/// Any other trouble keeps its own words.
impl From<String> for Closed {
    fn from(e: String) -> Closed {
        Closed::Other(e)
    }
}

impl GatewayStatus {
    /// What the page says.
    pub fn words(&self) -> String {
        match self {
            GatewayStatus::Off => "Off. No phone can reach this PC.".into(),
            GatewayStatus::Changing => "Hearth is changing the connection for phones. This takes a few seconds.".into(),
            GatewayStatus::On { addresses, encrypted } => {
                let list = to_tell(addresses).iter().map(SocketAddr::to_string).collect::<Vec<_>>().join(", ");
                match (self.is_on_a_network(), encrypted) {
                    (true, _) => format!("On, encrypted. Phones reach this PC at {list}."),
                    (false, true) => format!("On, encrypted, on this PC only: {list}."),
                    (false, false) => format!("On, not encrypted, so on this PC only: {list}."),
                }
            }
            GatewayStatus::Closed(why) => format!("On, but no phone can reach it. {why}"),
        }
    }

    /// What the user can do about it, when there is something.
    pub fn what_to_do(&self) -> Option<&'static str> {
        match self {
            GatewayStatus::Closed(why) => why.what_to_do(),
            _ => None,
        }
    }

    /// Whether a phone on one of this PC's networks can reach it, not only one on a cable.
    pub fn is_on_a_network(&self) -> bool {
        matches!(self, GatewayStatus::On { addresses, .. } if addresses.iter().any(|a| !a.ip().is_loopback()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on(list: &[&str], encrypted: bool) -> GatewayStatus {
        GatewayStatus::On { addresses: list.iter().map(|a| a.parse().unwrap()).collect(), encrypted }
    }

    #[test]
    fn each_state_travels_and_has_words() {
        let closed = [
            Closed::NoStore,
            Closed::CertificateGone,
            Closed::CertificateDamaged("it is incomplete".into()),
            Closed::CertificateNotKnown,
            Closed::NoPrivateNetwork,
            Closed::NetworksNotKnown,
            Closed::PortTaken(7480),
            Closed::AddressNotHere("192.168.1.20".parse().unwrap()),
            Closed::AddressRefused("No.".into()),
            Closed::ServiceOff,
            Closed::ServiceOld,
            Closed::Stopped,
            Closed::SettingsUnreadable("a comma".into()),
            Closed::Other("Something.".into()),
        ];
        let open = [GatewayStatus::Off, GatewayStatus::Changing, on(&["127.0.0.1:7480"], false), on(&["127.0.0.1:7480"], true)];
        for s in open.into_iter().chain(closed.into_iter().map(GatewayStatus::Closed)) {
            let line = serde_json::to_string(&s).unwrap();
            assert_eq!(serde_json::from_str::<GatewayStatus>(&line).unwrap(), s, "{line}");
            assert!(s.words().ends_with('.') && !s.words().contains('\n') && !s.is_on_a_network(), "{}", s.words());
        }
    }

    #[test]
    fn on_names_the_addresses_a_phone_can_use() {
        let s = on(&["127.0.0.1:7480", "192.168.1.20:7480", "[fd12::7]:7480"], true);
        assert!(s.is_on_a_network());
        assert_eq!(s.words(), "On, encrypted. Phones reach this PC at 192.168.1.20:7480, [fd12::7]:7480.");
    }
}
