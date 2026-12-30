//! Where Android's own tools are on this PC, and how they are started: hidden.

use crate::model::hide_console_window;
use std::path::{Path, PathBuf};
use std::process::Command;

pub fn adb_path(sdk: &Path) -> PathBuf {
    sdk.join("platform-tools").join(if cfg!(windows) { "adb.exe" } else { "adb" })
}

pub fn emulator_path(sdk: &Path) -> PathBuf {
    sdk.join("emulator").join(if cfg!(windows) { "emulator.exe" } else { "emulator" })
}

/// The one the settings name, else where Android's own tools say it is, else where Android Studio puts it.
pub fn find_sdk(set: &str) -> Option<PathBuf> {
    let env = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let set = Some(set.trim()).filter(|s| !s.is_empty()).map(PathBuf::from);
    let usual = env("LOCALAPPDATA").map(|d| d.join("Android").join("Sdk"));
    [set, env("ANDROID_HOME"), env("ANDROID_SDK_ROOT"), usual].into_iter().flatten().find(|d| adb_path(d).is_file())
}

/// The person's own folder for the SDK, as it is used. An error says why it cannot be one.
pub fn sdk_folder(said: &str) -> Result<String, String> {
    let folder = folder_of(said);
    if folder.is_empty() || adb_path(Path::new(folder)).is_file() {
        return Ok(folder.to_string());
    }
    Err("Android's tools are not there: the folder has one named platform-tools in it".into())
}

pub fn emulators_folder(said: &str) -> Result<String, String> {
    let folder = folder_of(said);
    if folder.is_empty() || Path::new(folder).is_dir() {
        return Ok(folder.to_string());
    }
    Err("that folder is not there".into())
}

fn folder_of(said: &str) -> &str {
    said.trim().trim_matches('"').trim()
}

/// `program` with `args`, without a window.
pub fn tool(program: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(program);
    c.args(args);
    hide_console_window(&mut c);
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_in_the_settings_is_taken_only_with_androids_tools_in_it() {
        let tmp = tempfile::tempdir().unwrap();
        let said = format!(" \"{}\" ", tmp.path().display());
        assert!(sdk_folder(&said).is_err());
        assert_eq!(emulators_folder(&said).unwrap(), tmp.path().display().to_string());
        let adb = adb_path(tmp.path());
        std::fs::create_dir_all(adb.parent().unwrap()).unwrap();
        std::fs::write(&adb, "").unwrap();
        assert_eq!(sdk_folder(&said).unwrap(), tmp.path().display().to_string());
        assert_eq!(find_sdk(&tmp.path().display().to_string()).as_deref(), Some(tmp.path()));
        assert_eq!((sdk_folder("  ").unwrap(), emulators_folder("\"\"").unwrap()), (String::new(), String::new()));
        assert!(emulators_folder(&tmp.path().join("no").display().to_string()).is_err());
    }
}
