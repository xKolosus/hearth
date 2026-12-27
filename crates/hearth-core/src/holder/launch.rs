//! Starting a run in a program of its own.

use super::follow::{follow, LogReader};
use super::{held_dir, warm, HeldTask, DOOR, LOG, OFFERED, TAKEN_BACK};
use crate::ledger::Ledger;
use crate::paths::HearthPaths;
use crate::run_control::RunControl;
use crate::runner::{execute_run_with_control, RunEvent};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

/// How long a holder may take to start: a virus scanner looks at a new program first.
const START_WITHIN: Duration = Duration::from_secs(10);
const LOOK_AGAIN: Duration = Duration::from_millis(5);

/// Runs `task` in a holder, one that waits with the conversation open if there is one for it, and passes its events on
/// until it ends. Where no holder can be started it runs here, as part
/// of this program, and ends with it.
pub fn start_held(ledger: &Ledger, dir: &Path, task: HeldTask, events: Sender<RunEvent>, control: &RunControl) {
    let held = if warm::hand_to(ledger.paths(), dir, &task) {
        Ok(())
    } else {
        crate::serve::hearth_exe().and_then(|exe| offer(&exe, dir, &task))
    };
    if held.is_ok() {
        // It listens before it starts the agent.
        let failed = || std::fs::metadata(dir.join(LOG)).is_ok_and(|m| m.len() > 0);
        wait_for(|| dir.join(DOOR).exists() || failed());
        control.hand_to(dir.to_path_buf());
        follow(dir, LogReader::new(dir), &events);
    } else {
        let _ = std::fs::remove_dir_all(dir);
        let _ = execute_run_with_control(task.request, ledger, Some(events), control);
    }
}

/// A new held run's folder, still empty.
pub fn new_held_dir(paths: &HearthPaths) -> Result<PathBuf, String> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let id = format!("{}-{}-{n}", chrono::Utc::now().format("%Y%m%d-%H%M%S%3f"), std::process::id());
    let dir = held_dir(paths).join(id);
    std::fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    Ok(dir)
}

/// Puts the task down and starts a holder for it. An error means that no holder runs it, nor will.
fn offer(exe: &Path, dir: &Path, task: &HeldTask) -> Result<(), String> {
    let id = dir.file_name().ok_or("no name")?;
    let text = serde_json::to_string(task).map_err(|e| e.to_string())?;
    std::fs::write(dir.join(OFFERED), text).map_err(|e| format!("write the task: {e}"))?;
    let mut cmd = Command::new(exe);
    cmd.arg("hold").arg(id).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    // Not in the project's folder: Windows would keep that from being moved or removed.
    cmd.current_dir(dir.parent().unwrap_or(dir));
    crate::model::hide_console_window(&mut cmd);
    let started = cmd.spawn().map_err(|e| format!("start {}: {e}", exe.display()));
    let mut child = started?;
    let taken = || !dir.join(OFFERED).exists();
    wait_for(|| taken() || matches!(child.try_wait(), Ok(Some(_))));
    if taken() {
        return Ok(());
    }
    // Whoever moves the task away has it: if this fails, the holder was quicker.
    match std::fs::rename(dir.join(OFFERED), dir.join(TAKEN_BACK)) {
        Ok(()) => Err("its holder did not start".into()),
        Err(_) => Ok(()),
    }
}

fn wait_for(there: impl FnMut() -> bool) {
    let (mut there, until) = (there, Instant::now() + START_WITHIN);
    while !there() && Instant::now() < until {
        std::thread::sleep(LOOK_AGAIN);
    }
}
