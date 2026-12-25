//! The gateway's switch, for the settings page and the command line. Each of these works while `hearth serve` runs and
//! takes effect within about two seconds. None of them starts serve.

use super::addresses::{for_phones, to_tell};
use super::status::{Closed, GatewayStatus};
use super::{certificate, GatewayConfig, PairOffer, Store};
use crate::key_vault::{self, Vault};
use crate::paths::HearthPaths;
use crate::serve::{Client, GatewayOrder, Request, Response};
use crate::HearthConfig;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

/// How long a change is waited for: past the time a certificate that seems gone is looked for. Mostly it is an instant.
const SETTLED_WITHIN: Duration = Duration::from_secs(key_vault::PATIENCE.as_secs() + 2);
const SERVE_WITHIN: Duration = Duration::from_secs(2);

/// How the gateway stands now.
pub fn status(paths: &HearthPaths) -> GatewayStatus {
    ask(paths, GatewayOrder::Look)
}

/// Turns the gateway on as the settings have it, and says how it then stands.
pub fn turn_on(paths: &HearthPaths) -> Result<GatewayStatus, String> {
    change(paths, |g| {
        g.check_address()?;
        g.enabled = true;
        Ok(())
    })
}

/// Turns it on for the phones on this PC's networks: encrypted, and at the addresses it finds by itself unless one is
/// written in the settings.
pub fn turn_on_for_phones(paths: &HearthPaths) -> Result<GatewayStatus, String> {
    change(paths, |g| {
        g.tls = true;
        g.check_address()?;
        g.enabled = true;
        Ok(())
    })
}

/// Off closes the gateway also when that cannot be written down. The error then says both.
pub fn turn_off(paths: &HearthPaths) -> Result<GatewayStatus, String> {
    let saved = change(paths, |g| {
        g.enabled = false;
        Ok(())
    });
    let Err(e) = saved else { return saved };
    ask(paths, GatewayOrder::Apply);
    Err(match settled(paths) {
        GatewayStatus::Off | GatewayStatus::Closed(Closed::SettingsUnreadable(_) | Closed::ServiceOff) => format!(
            "No phone can reach this PC now. But \"off\" could not be saved, so the gateway may open again once the \
             settings can be read: {e}. Correct ~/.hearth/config.json, then turn it off again."
        ),
        still => format!("\"Off\" could not be saved: {e}. {}", still.words()),
    })
}

/// Has a new certificate made. It removes every phone and open code: they know the old one.
pub fn renew(paths: &HearthPaths) -> Result<GatewayStatus, String> {
    certificate::renew_certificate(paths)?;
    ask(paths, GatewayOrder::StartAnew);
    Ok(settled(paths))
}

/// The one button: turns the gateway on for phones if it is not, and gives what the QR code shows
/// ([`PairOffer::text`]). `name` empty: the phone names itself. It can take some seconds. The error says in words why no
/// phone could use the code, and what to do.
pub fn add_phone(paths: &HearthPaths, name: &str) -> Result<PairOffer, String> {
    match turn_on_for_phones(paths)? {
        GatewayStatus::On { addresses, .. } => {
            let cfg = HearthConfig::load_strict(paths)?.gateway;
            offer(paths, &cfg, to_tell(&addresses), name, key_vault::vault())
        }
        GatewayStatus::Closed(why) => Err(why.into()),
        other => Err(format!("{} Try again in a moment.", other.words())),
    }
}

/// `hearth pair`: a one-time code and what goes with it, whether or not the gateway runs now.
pub fn new_pair_code(paths: &HearthPaths, cfg: &GatewayConfig, name: &str) -> Result<PairOffer, String> {
    let addresses = match status(paths) {
        GatewayStatus::On { addresses, .. } => to_tell(&addresses),
        // Those it would have.
        _ => {
            let found = if cfg.looks_at_networks() { for_phones(&crate::os::adapter_addresses()?) } else { Vec::new() };
            let wanted: Vec<_> = cfg.wanted(&found).into_iter().map(|ip| SocketAddr::new(ip, cfg.port)).collect();
            if wanted.is_empty() {
                return Err(Closed::AddressNotHere(cfg.listen_addr().ip()).into());
            }
            if cfg.finds_addresses() && found.is_empty() {
                return Err(Closed::NoPrivateNetwork.into());
            }
            to_tell(&wanted)
        }
    };
    offer(paths, cfg, addresses, name, key_vault::vault())
}

pub(super) fn offer(
    paths: &HearthPaths,
    cfg: &GatewayConfig,
    addresses: Vec<SocketAddr>,
    name: &str,
    vault: Option<&Vault>,
) -> Result<PairOffer, String> {
    let fingerprint = cfg.certificate(paths, vault)?.map(|c| c.fingerprint);
    let code = Store::open(paths)?.create_code(name, chrono::Utc::now().timestamp())?;
    Ok(PairOffer { addresses, code, fingerprint })
}

fn change(paths: &HearthPaths, edit: impl FnOnce(&mut GatewayConfig) -> Result<(), String>) -> Result<GatewayStatus, String> {
    let mut config = HearthConfig::load_strict(paths)?;
    let before = config.gateway.clone();
    edit(&mut config.gateway)?;
    if config.gateway != before {
        config.save(paths)?;
    }
    ask(paths, GatewayOrder::Apply);
    Ok(settled(paths))
}

/// The state once nothing changes any more, or after [`SETTLED_WITHIN`].
fn settled(paths: &HearthPaths) -> GatewayStatus {
    let until = Instant::now() + SETTLED_WITHIN;
    loop {
        let now = status(paths);
        if now != GatewayStatus::Changing || Instant::now() >= until {
            return now;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn ask(paths: &HearthPaths, order: GatewayOrder) -> GatewayStatus {
    let is_on = || HearthConfig::load_strict(paths).map(|c| c.gateway.enabled);
    let without_serve = |why| match is_on() {
        Ok(false) => GatewayStatus::Off,
        Ok(true) => GatewayStatus::Closed(why),
        Err(e) => GatewayStatus::Closed(Closed::SettingsUnreadable(e)),
    };
    let Ok(mut serve) = Client::connect_within(paths, SERVE_WITHIN) else { return without_serve(Closed::ServiceOff) };
    match serve.call(Request::Gateway { order }) {
        Ok(Response::Gateway { status, .. }) => status,
        // It answered, and knows no such request.
        Ok(_) => without_serve(Closed::ServiceOld),
        Err(e) => without_serve(Closed::Other(format!("Hearth's service does not answer: {e}."))),
    }
}
