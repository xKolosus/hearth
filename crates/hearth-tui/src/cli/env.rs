//! `hearth env`: this machine's identity, and the config edits behind it. Local only.

use super::{EnvCmd, EnvProjectCmd};
use hearth_core::machine::{self, MachineDescriptor};
use hearth_core::serve::{Client, Request, Response};
use hearth_core::{HearthConfig, HearthEngine};
use std::io::Write;

fn anvil_status(engine: &HearthEngine) -> Option<hearth_core::serve::StatusView> {
    // Connect only: `hearth env` never starts the service.
    match Client::connect(&engine.paths.raw).ok()?.call(Request::Status).ok()? {
        Response::Status { status } => Some(status),
        _ => None,
    }
}

pub(super) fn build(engine: &HearthEngine, demo: bool) -> MachineDescriptor {
    let config = HearthConfig::load(&engine.paths.raw);
    let snap = if demo {
        HearthEngine::demo_snapshot(Vec::new())
    } else {
        crate::follow::current_snapshot(engine)
    };
    let probes = machine::probe_providers(&config, &engine.paths.raw);
    let anvil = anvil_status(engine);
    machine::descriptor(&config, machine::local_os(), probes, &snap, anvil.as_ref())
}

pub(super) fn cmd_env(
    engine: &HearthEngine,
    demo: bool,
    json: bool,
    action: Option<EnvCmd>,
    out: &mut impl Write,
) -> Result<(), String> {
    if let Some(action) = action {
        return edit(engine, action, out);
    }
    let d = build(engine, demo);
    let text = if json {
        serde_json::to_string_pretty(&d).map_err(|e| e.to_string())? + "\n"
    } else {
        machine::format_descriptor(&d)
    };
    write!(out, "{text}").map_err(|e| e.to_string())
}

fn edit(engine: &HearthEngine, action: EnvCmd, out: &mut impl Write) -> Result<(), String> {
    let mut config = HearthConfig::load_strict(&engine.paths.raw)?;
    let line = match action {
        EnvCmd::Name { name } => format!("machine name: {}", config.machine.set_name(&name)?),
        EnvCmd::Project(EnvProjectCmd::Add { path, private, same_folder }) => {
            let p = config.machine.add_project(&path, private, same_folder)?;
            format!("added {} ({})", p.display_name(), p.spawn.label())
        }
        EnvCmd::Project(EnvProjectCmd::Rm { name }) => {
            config.machine.remove_project(&name)?;
            format!("removed {name}")
        }
    };
    config.save(&engine.paths.raw)?;
    writeln!(out, "{line}").map_err(|e| e.to_string())
}
