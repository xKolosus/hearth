//! `hearth-setup`: Hearth's own installer for Windows. One program that installs, updates and uninstalls, for the
//! person who runs it only, without an administrator.
//!
//! It carries Hearth's programs behind its own bytes ([`payload`]). Everything it changes on the PC goes through one
//! [`place::Place`], so the tests run whole installs in a temp folder and under a throwaway registry key. Until an
//! install is whole, every change is written down and can be undone ([`journal`]).
//!
//! The window: [`page`] says what each screen holds, [`flow`] what the controls do, [`draw`] and [`look`] how it
//! looks, and [`app`] joins them to Hyperpane.

#![cfg_attr(not(test), windows_subsystem = "windows")]

mod agents;
mod app;
mod draw;
mod elsewhere;
mod flow;
#[cfg(test)]
mod hyperpane_pin;
mod install;
mod journal;
mod look;
mod page;
mod path_list;
mod payload;
mod pe;
mod place;
mod registry;
mod running;
#[cfg(test)]
mod screens;
mod silent;
mod uninstall;
mod version;
mod win;

use flow::Flow;
use page::{Facts, State};
use payload::Payload;
use place::Place;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const USAGE: &str = "\
hearth-setup                      install or update Hearth
hearth-setup --uninstall          uninstall it
  --dir <folder>                  where to install it
  --silent                        without a window; the exit code says whether it worked
  --no-startup                    with --silent: do not start the tray icon with Windows
  --no-path                       with --silent: do not add the folder to your PATH
  --with-tools                    with --silent: add Hearth's tools to Claude Code and Antigravity
hearth-setup pack --from <release folder> --version <x.y.z> --out <file>
                                  make an installer from Hearth's built programs";

#[derive(Debug, PartialEq, Eq)]
enum Command {
    Help,
    Pack { from: PathBuf, version: String, out: PathBuf },
    Install { silent: bool, options: silent::Options },
    Uninstall { silent: bool },
}

fn main() {
    hearth_core::key_vault::open();
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(match parse(&args) {
        Ok(Command::Help) => say(Ok(vec![USAGE.into()])),
        Ok(Command::Pack { from, version, out }) => say(pack(&from, &version, &out)),
        Ok(Command::Install { silent: true, options }) => say(install_silently(&options)),
        Ok(Command::Uninstall { silent: true }) => say(uninstall_silently()),
        Ok(Command::Install { options, .. }) => show(|p| install_flow(p, options.folder)),
        Ok(Command::Uninstall { .. }) => show(uninstall_flow),
        Err(why) => say(Err(format!("{why}\n{USAGE}"))),
    });
}

fn parse(args: &[String]) -> Result<Command, String> {
    let mut rest = args.iter();
    let pack = args.first().is_some_and(|a| a == "pack");
    if pack {
        rest.next();
    }
    let (mut from, mut version, mut out) = (None, None, None);
    let (mut uninstall, mut silent, mut options) = (false, false, silent::Options::default());
    while let Some(arg) = rest.next() {
        let mut value = || rest.next().cloned().ok_or(format!("{arg} needs a value."));
        match (arg.as_str(), pack) {
            ("--help" | "-h" | "/?", _) => return Ok(Command::Help),
            ("--from", true) => from = Some(value()?),
            ("--version", true) => version = Some(value()?),
            ("--out", true) => out = Some(value()?),
            ("--uninstall", false) => uninstall = true,
            ("--silent", false) => silent = true,
            ("--no-startup", false) => options.no_startup = true,
            ("--no-path", false) => options.no_path = true,
            ("--with-tools", false) => options.with_tools = true,
            ("--dir", false) => options.folder = Some(std::path::absolute(value()?).map_err(|e| format!("--dir: {e}"))?),
            _ => return Err(format!("Unknown option {arg}.")),
        }
    }
    if pack {
        let need = |v: Option<String>, name: &str| v.ok_or(format!("Could not pack needs {name}."));
        return Ok(Command::Pack { from: need(from, "--from")?.into(), version: need(version, "--version")?, out: need(out, "--out")?.into() });
    }
    if uninstall {
        return if options == silent::Options::default() {
            Ok(Command::Uninstall { silent })
        } else {
            Err("--uninstall takes only --silent.".into())
        };
    }
    Ok(Command::Install { silent, options })
}

/// Prints to the terminal this was started from; the exit code.
fn say(result: Result<Vec<String>, String>) -> i32 {
    win::attach_console();
    match result {
        Ok(lines) => {
            lines.iter().for_each(|l| println!("{l}"));
            0
        }
        Err(why) => {
            eprintln!("{why}");
            1
        }
    }
}

fn pack(from: &Path, version: &str, out: &Path) -> Result<Vec<String>, String> {
    let bytes = payload::pack(&own_bytes()?, from, version)?;
    // Read back before it is called an installer.
    let files = Payload::open(bytes.clone()).and_then(|p| p.unpack()).map_err(|e| e.to_string())?;
    std::fs::write(out, &bytes).map_err(|e| format!("Could not write {}: {e}", out.display()))?;
    let size = bytes.len() as f64 / (1024.0 * 1024.0);
    Ok(vec![format!("{}: Hearth {version}, {} programs, {size:.1} MB", out.display(), files.len())])
}

fn own_bytes() -> Result<Vec<u8>, String> {
    let me = std::env::current_exe().map_err(|e| format!("Could not find this program: {e}"))?;
    std::fs::read(&me).map_err(|e| format!("Could not read {}: {e}", me.display()))
}

fn own_payload() -> Result<Payload, String> {
    let payload = Payload::open(own_bytes()?).map_err(|e| e.to_string())?;
    // Checked before the first question, and again when it is written.
    payload.unpack().map_err(|e| e.to_string())?;
    Ok(payload)
}

fn install_silently(options: &silent::Options) -> Result<Vec<String>, String> {
    silent::run_install(&Place::real()?, &own_payload()?, options)
}

fn uninstall_silently() -> Result<Vec<String>, String> {
    let done = silent::run_uninstall(&Place::real()?)?;
    if let Some((file, folder)) = &done.own_file {
        win::delete_after_exit(file, folder);
    }
    Ok(std::iter::once("Hearth is uninstalled.".to_string()).chain(done.notes).collect())
}

/// Opens the window on what `first` finds, or on what is wrong with this installer.
fn show(first: impl FnOnce(Place) -> Result<Flow, String>) -> i32 {
    let flow = Place::real().and_then(first).or_else(|why| {
        let facts = facts("", 0);
        Place::real().map(|p| Flow::new(Arc::new(p), None, facts, State::Broken(why)))
    });
    let flow = match flow {
        Ok(flow) => flow,
        Err(why) => {
            win::say_in_a_box(&why);
            return say(Err(why));
        }
    };
    let (code, own_file) = app::run(flow);
    if let Some((file, folder)) = own_file {
        win::delete_after_exit(&file, &folder);
    }
    code
}

fn install_flow(place: Place, dir: Option<PathBuf>) -> Result<Flow, String> {
    let payload = own_payload()?;
    let plan = install::plan(&place, payload.version());
    silent::check_dir(&plan, dir.as_deref())?;
    let facts = facts(payload.version(), payload.installed_size());
    let first = page::first(plan, dir.unwrap_or_else(|| place.folder.clone()));
    Ok(Flow::new(Arc::new(place), Some(Arc::new(payload)), facts, first))
}

fn uninstall_flow(place: Place) -> Result<Flow, String> {
    let from = install::registered(&place).ok_or("Hearth is not installed on this PC.")?;
    let tools = install::added_tools(&place);
    let ask = State::AskUninstall { from, delete_data: false, tools, window: Default::default() };
    Ok(Flow::new(Arc::new(place), None, facts("", 0), ask))
}

fn facts(version: &str, size: u64) -> Facts {
    Facts { version: version.into(), size, home: std::env::home_dir().unwrap_or_default() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(line: &str) -> Result<Command, String> {
        parse(&line.split_whitespace().map(String::from).collect::<Vec<_>>())
    }

    #[test]
    fn the_command_line_is_read_whole_or_refused() {
        assert_eq!(parsed(""), Ok(Command::Install { silent: false, options: Default::default() }));
        assert_eq!(
            parsed(r"--silent --dir D:\x\Hearth --no-startup --no-path --with-tools"),
            Ok(Command::Install {
                silent: true,
                options: silent::Options { folder: Some(r"D:\x\Hearth".into()), no_startup: true, no_path: true, with_tools: true },
            })
        );
        assert_eq!(parsed("--uninstall --silent"), Ok(Command::Uninstall { silent: true }));
        assert_eq!(
            parsed("pack --from a --version 1.2.3 --out b.exe"),
            Ok(Command::Pack { from: "a".into(), version: "1.2.3".into(), out: "b.exe".into() })
        );
        for bad in ["--slient", "pack --from a", "--dir", "--uninstall --no-path", "pack --silent", "--from a"] {
            assert!(parsed(bad).is_err(), "{bad}");
        }
    }
}
