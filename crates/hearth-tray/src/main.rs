//! hearth-tray: Hearth's icon in the Windows notification area. It follows `hearth serve`'s shared scan (one long
//! poll, no timers of its own), badges the icon when a session needs Cosmin or a run is live, lists those sessions
//! and Anvil's state in its menu, and raises a notice when a session starts needing him or a run finishes.
//!
//! Pure modules (`tray_state`, `anvil_line`, `feed`, `view`, `menu_model`, `popup_layout`, `notices`, `icon_art`,
//! `instance`, `trace`) hold every decision and are unit-tested; `follow` talks to serve; `win` is the Windows shell
//! around them.

// No console window flashes up for a tray; the unit tests' harness keeps its console so `cargo test` reports.
#![cfg_attr(not(test), windows_subsystem = "windows")]
#![cfg_attr(not(windows), allow(dead_code))]

mod anvil_line;
mod feed;
mod follow;
mod icon_art;
mod instance;
mod menu_model;
mod notices;
mod popup_layout;
mod supervise;
mod trace;
mod tray_state;
mod view;
#[cfg(windows)]
mod win;

use hearth_core::{HearthDb, HearthPaths};
use instance::Claim;

fn main() {
    hearth_core::key_vault::open();
    let paths = HearthPaths::discover();
    // On a first run hearth.db creates ~/.hearth with its private ACL; a plain create_dir here would not.
    if !paths.hearth_state_dir.exists() {
        let _ = HearthDb::open(&paths);
    }
    // One tray per user: a second one leaves at once, quietly. The lock goes with this process.
    let _instance = match instance::claim(&paths.hearth_state_dir) {
        Ok(Claim::Ours(held)) => held,
        Ok(Claim::HeldByAnother) => return,
        Err(e) => fail(&e),
    };
    trace::init(&paths.hearth_state_dir);
    if let Err(e) = run(paths) {
        fail(&e);
    }
}

#[cfg(windows)]
fn run(paths: HearthPaths) -> Result<(), String> {
    win::run(paths)
}

#[cfg(not(windows))]
fn run(_paths: HearthPaths) -> Result<(), String> {
    Err("hearth-tray runs on Windows only".into())
}

/// The tray has no console, so a failure to start is shown in a message box rather than lost.
fn fail(why: &str) -> ! {
    #[cfg(windows)]
    win::ffi::error_box("Hearth tray", &format!("Hearth's tray could not start:\n{why}"));
    #[cfg(not(windows))]
    eprintln!("hearth-tray: {why}");
    std::process::exit(1)
}
