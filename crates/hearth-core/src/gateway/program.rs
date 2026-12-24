//! The gateway's own program, `hearth gateway-program`: hidden, and started by `hearth serve` while the gateway is on.
//! Whatever goes wrong in it, serve and the build queue go on, and serve starts it again (`serve::gateway_keeper`).
//!
//! It writes how it stands on its output, a [`GatewayStatus`] on each line, and ends when its input ends: serve holds the
//! other end, so that is when serve ends, however it ends. The first line of the input says where serve answers. It also ends when the settings or the certificate are no longer
//! those it started with; serve then starts it anew.

use super::addresses::for_phones;
use super::doors::Doors;
use super::queue::ServeLink;
use super::status::{Closed, GatewayStatus};
use super::{Certificate, Gateway, GatewayConfig, GatewaySource, LiveSource, Store};
use crate::key_vault::{self, Vault};
use crate::os::{adapter_addresses, keep_handles_from_children};
use crate::paths::HearthPaths;
use crate::serve::Endpoint;
use crate::HearthConfig;
use std::io::{ErrorKind, Read, Write};
use std::net::IpAddr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// How often the addresses, the settings and the certificate are looked at.
const LOOK_EVERY: Duration = Duration::from_secs(4);
/// How soon what was found is acted on, and a door that did not open is tried again.
const ACT_EVERY: Duration = Duration::from_secs(1);
/// After this long without a look the networks count as unknown: Windows' answer does not come.
const LOOK_IS_OLD: Duration = LOOK_EVERY.saturating_mul(3);
/// Looks in a row at settings that cannot be read, until the program ends. Serve then says what is wrong with them.
const UNREADABLE_LOOKS: u32 = 3;
/// How long a certificate that cannot be used is left alone.
const TRY_CERTIFICATE_EVERY: Duration = Duration::from_secs(10);

/// `hearth gateway-program`: runs until serve ends or the settings change.
pub fn run_program(paths: &HearthPaths) -> Result<(), String> {
    keep_handles_from_children();
    // Serve says first where it answers, and with which token.
    let mut first = String::new();
    let serve = std::io::stdin().read_line(&mut first).ok().and_then(|_| serde_json::from_str::<Endpoint>(&first).ok());
    let serve = serve.ok_or("only `hearth serve` starts the gateway's program")?;
    std::thread::spawn(|| {
        let mut nothing = [0u8; 64];
        while !matches!(std::io::stdin().read(&mut nothing), Ok(0) | Err(_)) {}
        std::process::exit(0);
    });
    let program = Program {
        paths: paths.clone(),
        vault: key_vault::vault(),
        source: Arc::new(LiveSource::new(paths.clone(), ServeLink::new(serve))),
        find: Arc::new(|| for_phones(&adapter_addresses().unwrap_or_default())),
        look_every: LOOK_EVERY,
        look_is_old: LOOK_IS_OLD,
    };
    let say = |status: &GatewayStatus| {
        let mut out = std::io::stdout().lock();
        let line = serde_json::to_string(status).unwrap_or_default();
        if writeln!(out, "{line}").and_then(|()| out.flush()).is_err() {
            // Nobody listens any more: serve is gone.
            std::process::exit(0);
        }
    };
    program.run(say).inspect_err(|e| say(&GatewayStatus::Closed(Closed::Other(format!("The gateway could not start: {e}.")))))
}

/// Finds the addresses a phone may use now.
pub(super) type Find = Arc<dyn Fn() -> Vec<IpAddr> + Send + Sync>;

/// The program with all it takes from outside, so that a test can give it something else.
pub(super) struct Program<'a> {
    pub paths: HearthPaths,
    pub vault: Option<&'a Vault>,
    pub source: Arc<dyn GatewaySource>,
    pub find: Find,
    pub look_every: Duration,
    pub look_is_old: Duration,
}

impl Program<'_> {
    /// Listens until the settings or the certificate change. `say` is given each new state.
    pub(super) fn run(&self, mut say: impl FnMut(&GatewayStatus)) -> Result<(), String> {
        let cfg = HearthConfig::load_strict(&self.paths)?.gateway;
        if !cfg.enabled {
            return Ok(());
        }
        let Some(certificate) = self.certificate(&cfg, &mut say) else { return Ok(()) };
        let gw = Gateway::new(Store::open(&self.paths)?, Arc::clone(&self.source));
        let fingerprint = certificate.as_ref().map(|c| c.fingerprint.clone());
        let mut settings = Settings { paths: self.paths.clone(), cfg: cfg.clone(), fingerprint, unreadable: 0 };
        let found = self.keep_looking(settings.clone(), &gw);
        let mut doors = Doors::new(Arc::clone(&gw), certificate.as_ref(), cfg.port);
        let mut told = None;
        loop {
            let now = found.lock().unwrap_or_else(PoisonError::into_inner).clone();
            // A look that does not end shows no change either, so the settings are looked at here.
            let is_old = now.at.elapsed() >= self.look_is_old;
            if now.is_out_of_date || (is_old && settings.are_out_of_date(&gw)) {
                return Ok(());
            }
            let network: Option<&[IpAddr]> = if is_old { Some(&[]) } else { now.ips.as_deref() };
            let failed = doors.keep(&cfg.wanted(network.unwrap_or_default()));
            let at = doors.at();
            gw.set_addresses(&at);
            let status = match status_of(&cfg, network, at, failed) {
                Some(GatewayStatus::Closed(Closed::NoPrivateNetwork | Closed::AddressNotHere(_))) if is_old => {
                    Some(GatewayStatus::Closed(Closed::NetworksNotKnown))
                }
                status => status,
            };
            if let Some(status) = status {
                if told.as_ref() != Some(&status) {
                    say(&status);
                    told = Some(status);
                }
            }
            // Until the first look is done, only a moment.
            let pause = if network.is_some() { ACT_EVERY } else { Duration::from_millis(20) };
            doors.let_in(Instant::now() + pause);
        }
    }

    /// The certificate, tried again until it can be used. `None`: the settings changed meanwhile.
    fn certificate(&self, cfg: &GatewayConfig, say: &mut impl FnMut(&GatewayStatus)) -> Option<Option<Certificate>> {
        let mut told = None;
        loop {
            match cfg.certificate(&self.paths, self.vault) {
                Ok(c) => return Some(c),
                Err(why) if told.as_ref() == Some(&why) => {}
                Err(why) => {
                    say(&GatewayStatus::Closed(why.clone()));
                    told = Some(why);
                }
            }
            let again = Instant::now() + TRY_CERTIFICATE_EVERY;
            while Instant::now() < again {
                if has_other_settings(&self.paths, cfg) {
                    return None;
                }
                std::thread::sleep(self.look_every.min(ACT_EVERY));
            }
        }
    }

    /// Looks on a thread of its own, so that a slow answer of the system's holds up no phone. It ends with `gw`.
    fn keep_looking(&self, mut settings: Settings, gw: &Arc<Gateway>) -> Arc<Mutex<Found>> {
        // This PC's own address needs no look at the networks, only the settings do.
        let looks_at_networks = settings.cfg.looks_at_networks();
        let ips = (!looks_at_networks).then(Vec::new);
        let found = Arc::new(Mutex::new(Found { ips, is_out_of_date: false, at: Instant::now() }));
        let (into, gw) = (Arc::clone(&found), Arc::downgrade(gw));
        let (find, every) = (Arc::clone(&self.find), self.look_every);
        std::thread::spawn(move || loop {
            let ips = if looks_at_networks { find() } else { Vec::new() };
            let Some(is_out_of_date) = gw.upgrade().map(|gw| settings.are_out_of_date(&gw)) else { return };
            *into.lock().unwrap_or_else(PoisonError::into_inner) = Found { ips: Some(ips), is_out_of_date, at: Instant::now() };
            std::thread::sleep(every);
        });
        found
    }
}

#[derive(Clone)]
struct Found {
    /// The addresses on a network; `None` before the first look is done.
    ips: Option<Vec<IpAddr>>,
    is_out_of_date: bool,
    /// When this look ended, or the first one began.
    at: Instant,
}

/// Settings that cannot be read right now are no other ones.
fn has_other_settings(paths: &HearthPaths, cfg: &GatewayConfig) -> bool {
    HearthConfig::load_strict(paths).is_ok_and(|now| now.gateway != *cfg)
}

/// What the program began with, to see when it has to begin anew.
#[derive(Clone)]
struct Settings {
    paths: HearthPaths,
    cfg: GatewayConfig,
    fingerprint: Option<String>,
    /// Looks in a row at a file that could not be read. One can fall into the moment it is written.
    unreadable: u32,
}

impl Settings {
    fn are_out_of_date(&mut self, gw: &Gateway) -> bool {
        let fingerprint = self.fingerprint.as_deref();
        if fingerprint.is_some() && gw.store.known_certificate().is_ok_and(|k| k.as_deref() != fingerprint) {
            return true;
        }
        match HearthConfig::load_strict(&self.paths) {
            Ok(now) => {
                self.unreadable = 0;
                now.gateway != self.cfg
            }
            Err(_) => {
                self.unreadable += 1;
                self.unreadable >= UNREADABLE_LOOKS
            }
        }
    }
}

/// `None` before the first look: there is nothing to say yet.
fn status_of(
    cfg: &GatewayConfig,
    found: Option<&[IpAddr]>,
    addresses: Vec<std::net::SocketAddr>,
    mut failed: Vec<(IpAddr, std::io::Error)>,
) -> Option<GatewayStatus> {
    let found = found?;
    if let Err(why) = cfg.check_address() {
        return Some(GatewayStatus::Closed(Closed::AddressRefused(why)));
    }
    let is_open = if cfg.finds_addresses() { addresses.iter().any(|a| found.contains(&a.ip())) } else { !addresses.is_empty() };
    if is_open {
        return Some(GatewayStatus::On { addresses, encrypted: cfg.tls });
    }
    if cfg.finds_addresses() {
        if found.is_empty() {
            return Some(GatewayStatus::Closed(Closed::NoPrivateNetwork));
        }
        failed.retain(|(ip, _)| found.contains(ip));
    } else if cfg.looks_at_networks() && !found.contains(&cfg.listen_addr().ip()) {
        return Some(GatewayStatus::Closed(Closed::AddressNotHere(cfg.listen_addr().ip())));
    }
    let (ip, e) = failed.pop()?;
    Some(GatewayStatus::Closed(match e.kind() {
        // Windows refuses access to a port that it keeps for another program.
        ErrorKind::AddrInUse | ErrorKind::PermissionDenied => Closed::PortTaken(cfg.port),
        ErrorKind::AddrNotAvailable => Closed::AddressNotHere(ip),
        _ => Closed::Other(format!("Hearth cannot listen on {ip}: {e}.")),
    }))
}
