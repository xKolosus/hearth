//! `hearth gateway`, `hearth pair` and `hearth machines`: the read-only LAN gateway's switch, device pairing, and
//! the paired machines on the client side. Config and files only: nothing here starts a listener (serve does).

use super::{GatewayCmd, MachinesCmd, PairCmd};
use hearth_core::gateway::{self, Store};
use hearth_core::{HearthConfig, HearthEngine};
use std::io::Write;

fn io(e: std::io::Error) -> String {
    e.to_string()
}

pub(super) fn cmd_gateway(engine: &HearthEngine, action: GatewayCmd, out: &mut impl Write) -> Result<(), String> {
    let mut config = HearthConfig::load_strict(&engine.paths.raw)?;
    match action {
        GatewayCmd::Status => {
            let g = &config.gateway;
            let addr = g.listen_addr().unwrap_or_else(|e| format!("not usable: {e}"));
            writeln!(out, "gateway: {} ({addr}; read only, plain HTTP with a device token)", if g.enabled { "on" } else { "off" }).map_err(io)?;
            let now = chrono::Utc::now().timestamp();
            writeln!(out, "paired devices: {}", Store::open(&engine.paths.raw)?.list(now)?.len()).map_err(io)
        }
        GatewayCmd::On | GatewayCmd::Off => {
            let on = matches!(action, GatewayCmd::On);
            config.gateway.enabled = on;
            let mut chosen = None;
            if on && config.gateway.bind.as_deref().map_or(true, |b| b.trim().is_empty()) {
                // Remember the address now, so a later network change cannot silently move the listener.
                if let Ok(a) = hearth_core::gateway::GatewayConfig::auto_bind() {
                    config.gateway.bind = Some(a.clone());
                    chosen = Some(a);
                }
            }
            config.save(&engine.paths.raw)?;
            if let Some(a) = chosen {
                writeln!(out, "gateway.bind set to {a} (saved in the config).").map_err(io)?;
            }
            writeln!(out, "gateway {}. Restart serve to apply: `hearth serve --stop`, then it starts again on next use.", if on { "on" } else { "off" }).map_err(io)?;
            if on {
                if let Err(e) = config.gateway.listen_addr() {
                    writeln!(out, "Warning: serve will not start the gateway yet: {e}").map_err(io)?;
                }
                writeln!(out, "Windows may ask about the firewall the first time: answer it yourself (Private networks only). Hearth never changes firewall rules.").map_err(io)?;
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
            let (addr, code) = gateway::new_pair_code(&engine.paths.raw, &config.gateway, name.as_deref().unwrap_or(""))?;
            writeln!(out, "address: {addr}").map_err(io)?;
            writeln!(out, "code:    {code}").map_err(io)?;
            writeln!(out, "One use, valid 10 minutes. On the other machine: hearth machines add {addr} {code}").map_err(io)?;
            writeln!(out, "On a phone on the same Wi-Fi: http://{addr}/#{code}").map_err(io)?;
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
