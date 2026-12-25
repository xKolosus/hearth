//! `hearth gateway`, `hearth pair` and `hearth machines`: the read-only gateway's switch, device pairing, and
//! the paired machines on the client side. Nothing here listens or starts serve, which runs the gateway.

use super::{GatewayCmd, MachinesCmd, PairCmd};
use hearth_core::gateway::{self, Closed, GatewayStatus, PairOffer, Store};
use hearth_core::{HearthConfig, HearthEngine};
use std::io::Write;

/// How another device gets to an address that only this PC has.
const REACHED_BY: &str = "An Android phone reaches it by cable (`adb reverse tcp:7480 tcp:7480`, with your port), the \
                          emulator at 10.0.2.2, anything else through a tunnel program on this PC.";

fn io(e: std::io::Error) -> String {
    e.to_string()
}

/// How the gateway stands and what to do about it.
fn say(status: &GatewayStatus, out: &mut impl Write) -> Result<(), String> {
    writeln!(out, "gateway: {}", status.words()).map_err(io)?;
    if let Some(then) = status.what_to_do() {
        writeln!(out, "{then}").map_err(io)?;
    }
    if matches!(status, GatewayStatus::On { .. }) && !status.is_on_a_network() {
        writeln!(out, "{REACHED_BY}").map_err(io)?;
    }
    Ok(())
}

pub(super) fn cmd_gateway(engine: &HearthEngine, action: GatewayCmd, out: &mut impl Write) -> Result<(), String> {
    let paths = &engine.paths.raw;
    match action {
        GatewayCmd::Status => {
            say(&gateway::status(paths), out)?;
            writeln!(out, "It only reads, and only for paired devices: {}.", Store::open(paths)?.list(chrono::Utc::now().timestamp())?.len()).map_err(io)
        }
        GatewayCmd::On { phones } => {
            let status = if phones { gateway::turn_on_for_phones(paths)? } else { gateway::turn_on(paths)? };
            if status == GatewayStatus::Closed(Closed::ServiceOff) {
                return writeln!(out, "gateway: turned on. It opens when Hearth's service starts.").map_err(io);
            }
            say(&status, out)
        }
        GatewayCmd::Off => say(&gateway::turn_off(paths)?, out),
        GatewayCmd::Renew => {
            let status = gateway::renew(paths)?;
            writeln!(out, "This PC has a new certificate. Pair every phone again.").map_err(io)?;
            say(&status, out)
        }
    }
}

/// What a device needs, for somebody who reads it.
fn show(offer: &PairOffer, out: &mut impl Write) -> Result<(), String> {
    let addresses: Vec<String> = offer.addresses.iter().map(|a| a.to_string()).collect();
    writeln!(out, "address: {}", addresses.join(", ")).map_err(io)?;
    writeln!(out, "code:    {}", offer.code).map_err(io)?;
    if let Some(f) = &offer.fingerprint {
        writeln!(out, "certificate (SHA-256): {f}").map_err(io)?;
    }
    if let Some(text) = offer.text() {
        writeln!(out, "all in one, as in the QR code: {text}").map_err(io)?;
    }
    let is_for_cable = offer.addresses.iter().all(|a| a.ip().is_loopback());
    let how = if is_for_cable { REACHED_BY } else { "The device must be on the same network, or in the same Tailscale network." };
    writeln!(out, "One use, valid 10 minutes. {how}").map_err(io)
}

pub(super) fn cmd_pair(engine: &HearthEngine, name: Option<String>, action: Option<PairCmd>, out: &mut impl Write) -> Result<(), String> {
    let store = Store::open(&engine.paths.raw)?;
    let now = chrono::Utc::now().timestamp();
    match action {
        Some(PairCmd::List) => {
            let list = store.list(now)?;
            if list.is_empty() {
                return writeln!(out, "no paired devices").map_err(io);
            }
            for t in list {
                let ago = (now - t.last_used).max(0) / 60;
                writeln!(out, "{}  scope {}  last used {ago} min ago", t.device, t.scope).map_err(io)?;
            }
            Ok(())
        }
        Some(PairCmd::Revoke { device }) => {
            if store.revoke(&device)? {
                writeln!(out, "revoked {device}").map_err(io)
            } else {
                Err(format!("no paired device named {device}"))
            }
        }
        None => {
            let config = HearthConfig::load_strict(&engine.paths.raw)?;
            show(&gateway::new_pair_code(&engine.paths.raw, &config.gateway, name.as_deref().unwrap_or(""))?, out)?;
            match gateway::status(&engine.paths.raw) {
                GatewayStatus::On { .. } => Ok(()),
                GatewayStatus::Off => writeln!(out, "Note: the gateway is off. `hearth gateway on` turns it on.").map_err(io),
                other => writeln!(out, "Note: {}", other.words()).map_err(io),
            }
        }
    }
}

pub(super) fn cmd_machines(engine: &HearthEngine, action: Option<MachinesCmd>, out: &mut impl Write) -> Result<(), String> {
    match action {
        Some(MachinesCmd::Add { code }) => {
            let me = HearthConfig::load(&engine.paths.raw).machine.effective_name();
            let name = gateway::add_machine(&engine.paths.raw, &code, &me)?;
            writeln!(out, "connected to {name}").map_err(io)
        }
        Some(MachinesCmd::Rm { name }) => {
            gateway::remove_machine(&engine.paths.raw, &name)?;
            writeln!(out, "removed {name}").map_err(io)
        }
        None => {
            let list = gateway::list_machines(&engine.paths.raw)?;
            if list.is_empty() {
                return writeln!(out, "no other PC is connected (hearth machines add <code>)").map_err(io);
            }
            for m in list {
                match gateway::probe(&m) {
                    Ok(took) => writeln!(out, "{}  online  {} ms", m.name, took.as_millis()),
                    Err(e) => writeln!(out, "{}  offline  ({e})", m.name),
                }
                .map_err(io)?;
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{run_cli, test_engine};
    use hearth_core::HearthConfig;

    #[test]
    fn a_network_address_is_refused_before_the_connection_is_encrypted() {
        let tmp = tempfile::TempDir::new().unwrap();
        let engine = test_engine(&tmp);
        let mut config = HearthConfig::load(&engine.paths.raw);
        config.gateway.bind = Some("192.168.1.42".into());
        config.save(&engine.paths.raw).unwrap();
        let refused = run_cli(&engine, &["hearth", "gateway", "on"]).unwrap_err();
        assert!(refused.contains("192.168.1.42") && refused.contains("not before the connection is encrypted"), "{refused}");
        assert!(!HearthConfig::load(&engine.paths.raw).gateway.enabled);
        let code = run_cli(&engine, &["hearth", "pair"]).unwrap();
        assert!(code.contains("address: 127.0.0.1:7480") && !code.contains("192.168"), "{code}");
        assert!(code.contains("Note: the gateway is off"), "{code}");
    }

    #[test]
    fn it_never_says_on_while_nothing_listens() {
        let tmp = tempfile::TempDir::new().unwrap();
        let engine = test_engine(&tmp);
        let status = || run_cli(&engine, &["hearth", "gateway", "status"]).unwrap();
        assert!(status().starts_with("gateway: Off."), "{}", status());
        // No serve runs on this folder.
        let on = run_cli(&engine, &["hearth", "gateway", "on"]).unwrap();
        assert!(on.contains("opens when Hearth's service starts"), "{on}");
        assert!(HearthConfig::load(&engine.paths.raw).gateway.enabled);
        assert!(status().contains("no phone can reach it. Hearth's service does not run."), "{}", status());
        assert!(run_cli(&engine, &["hearth", "gateway", "off"]).unwrap().starts_with("gateway: Off."));
        assert!(!HearthConfig::load(&engine.paths.raw).gateway.enabled);
    }

    #[test]
    fn another_pc_is_connected_with_its_whole_code_only() {
        let tmp = tempfile::TempDir::new().unwrap();
        let engine = test_engine(&tmp);
        assert!(run_cli(&engine, &["hearth", "machines"]).unwrap().contains("no other PC is connected"));
        let add = |code: &str| run_cli(&engine, &["hearth", "machines", "add", code]).unwrap_err();
        assert!(add("192.168.1.20:7480").contains("no code of Hearth's"));
        // A test has no encrypted store: the code is not spent.
        let code = format!("HEARTH1/{}/0F3A0F3A0F3A0F3A0F3A/7480/192.168.1.20", "A".repeat(52));
        assert!(add(&code).contains("encrypted store"), "{}", add(&code));
    }

    #[test]
    fn nothing_is_paired_or_renewed_without_the_encrypted_store() {
        let tmp = tempfile::TempDir::new().unwrap();
        let engine = test_engine(&tmp);
        let on = run_cli(&engine, &["hearth", "gateway", "on", "--phones"]).unwrap();
        assert!(on.contains("turned on") && HearthConfig::load(&engine.paths.raw).gateway.tls, "{on}");
        let mut config = HearthConfig::load(&engine.paths.raw);
        config.gateway.bind = Some("127.0.0.1".into());
        config.save(&engine.paths.raw).unwrap();
        // A test has no encrypted store, so there is no certificate to give with a code.
        for cmd in [vec!["hearth", "pair"], vec!["hearth", "gateway", "renew"]] {
            let refused = run_cli(&engine, &cmd).unwrap_err();
            assert!(refused.contains("encrypted store"), "{refused}");
        }
    }
}
