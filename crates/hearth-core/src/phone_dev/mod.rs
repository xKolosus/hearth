//! Phones to try an app on: the emulators of this PC, and real phones by cable. Whoever needs one (the window, the
//! `hearth` program, an agent's tool) finds it here, sees its screen and touches it. Which session may use which phone is
//! kept by serve (`serve::PhoneLease`).
//!
//! What a phone shows and logs comes from any app on it: it is stripped, cleared of keys and framed before an agent reads
//! it (`tree`, `Adb::logcat`). What goes to a phone's shell is only made of [`ShellWord`]s.

pub mod adb;
pub mod link;
pub mod refs;
pub mod running;
pub mod sdk;
pub mod tree;

use std::path::PathBuf;

pub use adb::{Adb, Key, ShellWord};
pub use link::{Door, Link, Picture, VmState};
pub use refs::{Refs, Target};
pub use running::Running;
pub use sdk::{adb_path, emulator_path, emulators_folder, find_sdk, sdk_folder, tool};
pub use tree::Screen;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    /// What adb calls it.
    pub serial: String,
    pub name: String,
}

impl Device {
    pub fn is_emulator(&self) -> bool {
        self.serial.starts_with("emulator-")
    }
}

/// What can be shown on this PC.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Phones {
    /// `None`: this PC has no Android SDK that Hearth finds.
    pub sdk: Option<PathBuf>,
    pub connected: Vec<Device>,
    /// The emulators that can be started, by name.
    pub emulators: Vec<String>,
}

/// Where the SDK and its emulators are, when the settings say so. Blank: where they usually are.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Places {
    pub sdk: String,
    pub emulators: String,
}
