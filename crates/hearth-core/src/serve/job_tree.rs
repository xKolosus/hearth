//! Ending a reaped slot's whole process tree before its lock line is cleared (Parrots master's condition):
//! otherwise a stalled but living build would lose the lock while still compiling, and the next job would start
//! beside it. `hearth run` puts its command in a job object named after its slot, so serve can open and end it.

use crate::anvil::SlotId;
use crate::os::{is_pid_alive, JobMeter};
use std::time::Duration;

/// How long serve waits for an ended job to empty before it gives up and keeps the lock.
const CONFIRM_WITHIN: Duration = Duration::from_secs(10);

/// The job object `hearth run` creates for slot `id` (per logon session, like serve itself).
pub fn slot_job_name(id: SlotId) -> String {
    format!(r"Local\hearth-anvil-slot-{id}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeEnd {
    /// No process of the slot's job is left.
    Gone,
    /// It could not be confirmed: the lock must stay.
    NotConfirmed,
}

/// Ends a slot's process tree: the OS in serve, a fake in tests. Shared with the helper thread that ends it.
pub trait JobTrees: Send + Sync {
    fn end_tree(&self, id: SlotId, holder_pid: u32) -> TreeEnd;
}

pub struct SystemJobTrees;

impl JobTrees for SystemJobTrees {
    fn end_tree(&self, id: SlotId, holder_pid: u32) -> TreeEnd {
        match JobMeter::open(&slot_job_name(id)) {
            Some(job) if job.end_and_confirm(CONFIRM_WITHIN) => TreeEnd::Gone,
            Some(_) => TreeEnd::NotConfirmed,
            // No job left: if its holder is gone too, kill-on-close ended the tree with it. A living holder whose
            // job cannot be found cannot be confirmed.
            None if !is_pid_alive(holder_pid) => TreeEnd::Gone,
            None => TreeEnd::NotConfirmed,
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    fn cmd(script: &str) -> std::process::Command {
        let mut c = std::process::Command::new("cmd.exe");
        c.args(["/C", script]);
        crate::model::hide_console_window(&mut c);
        c
    }

    /// A slot id no other test or real run uses.
    fn unused_id(salt: u64) -> SlotId {
        9_000_000_000 + u64::from(std::process::id()) * 10 + salt
    }

    #[test]
    fn a_stalled_runs_tree_is_ended_through_its_named_job_and_confirmed_gone() {
        let id = unused_id(1);
        let meter = JobMeter::named(&slot_job_name(id)).unwrap();
        let mut child = cmd("ping -n 60 127.0.0.1 >NUL").spawn().unwrap();
        meter.assign(&child).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert!(meter.active_processes().unwrap_or(0) >= 1, "the build is still running");

        // Its holder (this process) is alive but stalled: serve ends the tree itself.
        assert_eq!(SystemJobTrees.end_tree(id, std::process::id()), TreeEnd::Gone);
        assert_eq!(meter.active_processes(), Some(0), "cmd and the ping it started are both gone");
        assert!(child.wait().is_ok());
    }

    #[test]
    fn a_living_holder_without_its_job_is_never_reported_gone() {
        let id = unused_id(2);
        assert_eq!(SystemJobTrees.end_tree(id, std::process::id()), TreeEnd::NotConfirmed);
        let mut done = cmd("exit 0").spawn().unwrap();
        let pid = done.id();
        done.wait().unwrap();
        assert_eq!(SystemJobTrees.end_tree(id, pid), TreeEnd::Gone, "holder and job both gone");
    }
}
