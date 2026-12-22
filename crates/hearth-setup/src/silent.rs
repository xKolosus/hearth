//! Installing and uninstalling without a window, for scripts. Where the window would ask, this does nothing and says
//! why.

use crate::install::{install, plan, registered, Plan, Progress, Stop, Wanted};
use crate::payload::Payload;
use crate::place::Place;
use crate::running::{self, How};
use crate::uninstall::{uninstall, Uninstalled};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// What the command line asked for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Options {
    pub folder: Option<PathBuf>,
    pub no_startup: bool,
    pub no_path: bool,
    pub with_tools: bool,
}

/// `--dir` moves nothing: a Hearth that is installed is updated where it is.
pub fn check_dir(from: &Plan, dir: Option<&Path>) -> Result<(), String> {
    let (Plan::Update { from } | Plan::Repair { from } | Plan::TooOld { from }) = from else { return Ok(()) };
    match dir {
        Some(dir) if dir != from.folder => {
            Err(format!("Hearth is already installed in {}. Uninstall it first to move it.", from.folder.display()))
        }
        _ => Ok(()),
    }
}

/// Installs or updates; `Ok` holds what to print.
pub fn run_install(place: &Place, payload: &Payload, options: &Options) -> Result<Vec<String>, String> {
    let plan = plan(place, payload.version());
    check_dir(&plan, options.folder.as_deref())?;
    let (folder, update) = match &plan {
        Plan::TooOld { from } => return Err(format!("A newer Hearth ({}) is installed. Nothing was changed.", from.version)),
        Plan::Install => (options.folder.clone().unwrap_or_else(|| place.folder.clone()), false),
        Plan::Update { from } | Plan::Repair { from } => (from.folder.clone(), true),
    };
    refuse_if_working(place, &folder)?;
    let wanted = Wanted {
        folder,
        startup: !options.no_startup,
        path: !options.no_path,
        tools: options.with_tools,
        update,
        how: How::WhenIdle,
    };
    let progress = Progress { tell: &|_, _| {}, cancel: &AtomicBool::new(false) };
    match install(place, payload, &wanted, &progress) {
        Ok(notes) => {
            let done = format!("Hearth {} is installed in {}.", payload.version(), wanted.folder.display());
            Ok(std::iter::once(done).chain(notes).collect())
        }
        Err(Stop::Failed(why)) => Err(why),
        Err(Stop::Cancelled) => Err("Cancelled".into()),
    }
}

/// Uninstalls and keeps Hearth's own data: only a person may tick that away.
pub fn run_uninstall(place: &Place) -> Result<Uninstalled, String> {
    let Some(from) = registered(place) else { return Err("Hearth is not installed.".into()) };
    refuse_if_working(place, &from.folder)?;
    uninstall(place, &from.folder, false)
}

fn refuse_if_working(place: &Place, folder: &Path) -> Result<(), String> {
    if running::look(folder, &place.paths).may_be_working() {
        return Err("An agent may be working in Hearth. Close Hearth's window first; nothing was changed.".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::install::{installed, RUN_VALUE};
    use crate::payload::tests::packed;
    use crate::place::tests::TestPlace;
    use crate::registry;

    fn payload(version: &str) -> Payload {
        Payload::open(packed(version)).unwrap()
    }

    #[test]
    fn a_script_installs_updates_and_uninstalls() {
        let t = TestPlace::new();
        let dir = t.dir.path().join("Hearth");
        let options = Options { folder: Some(dir.clone()), no_startup: true, no_path: true, with_tools: false };
        run_install(&t.place, &payload("0.2.0"), &options).unwrap();
        assert_eq!(installed(&t.place).unwrap().folder, dir);
        assert_eq!(registry::get(&t.place.run_key, RUN_VALUE), Ok(None));
        assert_eq!(registry::get(&t.place.environment_key, "Path"), Ok(None));
        assert_eq!(t.said(), Vec::<String>::new(), "nothing was started or added");

        assert!(run_install(&t.place, &payload("0.1.0"), &Options::default()).unwrap_err().contains("newer"));
        let elsewhere = Options { folder: Some(t.dir.path().join("Other")), ..Options::default() };
        assert!(run_install(&t.place, &payload("0.3.0"), &elsewhere).unwrap_err().contains("already installed"));
        run_install(&t.place, &payload("0.3.0"), &Options::default()).unwrap();
        assert_eq!(installed(&t.place).unwrap().version, "0.3.0");

        run_uninstall(&t.place).unwrap();
        assert!(!dir.exists());
        assert!(run_uninstall(&t.place).unwrap_err().contains("not installed"));
    }
}
