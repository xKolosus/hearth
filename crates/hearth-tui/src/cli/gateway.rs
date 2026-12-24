//! `hearth gateway`, `hearth pair` and `hearth machines`: the read-only gateway's switch, device pairing, and
//! the paired machines on the client side. Config and files only: nothing here starts a listener (serve does).

use super::{GatewayCmd, MachinesCmd, PairCmd};
use hearth_core::gateway::{self, Store};
use hearth_core::{HearthConfig, HearthEngine};
use std::io::Write;

/// How another device gets to an address that only this PC has.
const REACHED_BY: &str = "An Android phone reaches it by cable (`adb reverse tcp:7480 tcp:7480`, with your port), the \
                          emulator at 10.0.2.2, anything else through a tunnel program on this PC.";

fn io(e: std::io::Error) -> String {
    e.to_string()
}

pub(super) fn cmd_gateway(engine: &HearthEngine, action: GatewayCmd, out: &mut impl Write) -> Result<(), String> {
    let mut config = HearthConfig::load_strict(&engine.paths.raw)?;
    match action {
        GatewayCmd::Status => {
            let g = &config.gateway;
            let addr = g.listen_addr();
            let place = if addr.ip().is_loopback() { "this PC only" } else { "your network" };
            let encrypted = if g.tls { "encrypted" } else { "not encrypted" };
            writeln!(out, "gateway: {} ({addr}, {place}; read only, {encrypted}, with a device token)", if g.enabled { "on" } else { "off" }).map_err(io)?;
            if let Err(e) = g.check_address() {
                writeln!(out, "Note: {e}").map_err(io)?;
            }
            let now = chrono::Utc::now().timestamp();
            writeln!(out, "paired devices: {}", Store::open(&engine.paths.raw)?.list(now)?.len()).map_err(io)
        }
        GatewayCmd::On | GatewayCmd::Off => {
            let on = matches!(action, GatewayCmd::On);
            if on {
                config.gateway.check_address()?;
            }
            config.gateway.enabled = on;
            config.save(&engine.paths.raw)?;
            writeln!(out, "gateway {}. Restart serve to apply: `hearth serve --stop`, then it starts again on next use.", if on { "on" } else { "off" }).map_err(io)?;
            let addr = config.gateway.listen_addr();
            if on && !addr.ip().is_loopback() {
                writeln!(out, "It listens on {addr}, encrypted, for your network.").map_err(io)?;
            } else if on {
                let until = if config.gateway.tls { "" } else { ", until the connection is encrypted" };
                writeln!(out, "It listens on {addr}, on this PC only{until}. {REACHED_BY}").map_err(io)?;
            }
            Ok(())
        }
    }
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
            let config = HearthConfig::load(&engine.paths.raw);
            let offer = gateway::new_pair_code(&engine.paths.raw, &config.gateway, name.as_deref().unwrap_or(""))?;
            writeln!(out, "address: {}", offer.address).map_err(io)?;
            writeln!(out, "code:    {}", offer.code).map_err(io)?;
            if let Some(f) = &offer.fingerprint {
                writeln!(out, "certificate (SHA-256): {f}").map_err(io)?;
            }
            let how = if config.gateway.listen_addr().ip().is_loopback() { REACHED_BY } else { "The device must be on the same network." };
            writeln!(out, "One use, valid 10 minutes. {how}").map_err(io)?;
            if !config.gateway.enabled {
                writeln!(out, "Note: the gateway is off. `hearth gateway on` and restart serve first.").map_err(io)?;
            }
            Ok(())
        }
    }
}

pub(super) fn cmd_machines(engine: &HearthEngine, action: Option<MachinesCmd>, out: &mut impl Write) -> Result<(), String> {
    match action {
        Some(MachinesCmd::Add { addr, code }) => {
            let me = HearthConfig::load(&engine.paths.raw).machine.effective_name();
            let name = gateway::add_machine(&engine.paths.raw, &addr, &code, &me)?;
            writeln!(out, "paired with {name}").map_err(io)
        }
        Some(MachinesCmd::Rm { name }) => {
            gateway::remove_machine(&engine.paths.raw, &name)?;
            writeln!(out, "removed {name}").map_err(io)
        }
        None => {
            let list = gateway::list_machines(&engine.paths.raw)?;
            if list.is_empty() {
                return writeln!(out, "no machines paired (hearth machines add <host:port> <code>)").map_err(io);
            }
            for m in list {
                match gateway::probe(&m) {
                    Ok((_, took)) => writeln!(out, "{}  {}  online  {} ms", m.name, m.addr, took.as_millis()),
                    Err(e) => writeln!(out, "{}  {}  offline  ({e})", m.name, m.addr),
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
        // One that an older version turned on listens on this PC only, and says so.
        config.gateway.enabled = true;
        config.save(&engine.paths.raw).unwrap();
        let status = run_cli(&engine, &["hearth", "gateway", "status"]).unwrap();
        assert!(status.contains("on (127.0.0.1:7480, this PC only") && status.contains("Note: "), "{status}");
        let code = run_cli(&engine, &["hearth", "pair"]).unwrap();
        assert!(code.contains("address: 127.0.0.1:7480") && !code.contains("192.168"), "{code}");
    }

    #[test]
    fn encrypted_it_says_so_and_pairs_nothing_without_the_encrypted_store() {
        let tmp = tempfile::TempDir::new().unwrap();
        let engine = test_engine(&tmp);
        let mut config = HearthConfig::load(&engine.paths.raw);
        (config.gateway.tls, config.gateway.bind) = (true, Some("192.168.1.42".into()));
        config.save(&engine.paths.raw).unwrap();
        let status = run_cli(&engine, &["hearth", "gateway", "status"]).unwrap();
        assert!(status.contains("off (192.168.1.42:7480, your network; read only, encrypted,"), "{status}");
        // A test has no encrypted store, so there is no certificate to give with a code.
        let refused = run_cli(&engine, &["hearth", "pair"]).unwrap_err();
        assert!(refused.contains("encrypted store"), "{refused}");
    }
}
