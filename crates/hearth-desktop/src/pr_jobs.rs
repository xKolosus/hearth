//! The git and `gh` work behind the PR badges, off the UI thread. One batch at a time, its checkouts one after
//! another, so the window never runs more than one `gh` at once; answers are taken in by polling, like the diff
//! panel's.

use crate::pr_schedule::Checked;
use hearth_core::git::{branch_pr, git, is_own_branch};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

/// Looks at one checkout, on the calling thread: its branch from git, then, only on a branch Hearth made, its pull
/// request from `gh`.
pub fn check(checkout: &Path) -> Checked {
    let Ok(branch) = git(checkout, &["rev-parse", "--abbrev-ref", "HEAD"]) else {
        // Gone, or not a git checkout: there is no branch to ask about.
        return Checked::OtherBranch;
    };
    if !is_own_branch(checkout, &branch) {
        return Checked::OtherBranch;
    }
    match branch_pr(checkout, &branch) {
        Ok(Some(pr)) => Checked::Pr(pr),
        Ok(None) => Checked::NoPr,
        Err(e) => Checked::GhUnavailable(e),
    }
}

/// The batch in flight, if any.
pub struct PrWorker {
    /// Looks at a checkout; tests pass their own.
    runner: fn(&Path) -> Checked,
    rx: Option<Receiver<(PathBuf, Checked)>>,
}

impl PrWorker {
    pub fn new(runner: fn(&Path) -> Checked) -> PrWorker {
        PrWorker { runner, rx: None }
    }

    pub fn is_busy(&self) -> bool {
        self.rx.is_some()
    }

    /// Looks at `checkouts` in the background, in order. A `gh` that cannot answer ends the batch: the next
    /// checkout's `gh` would fail the same way.
    pub fn start(&mut self, checkouts: Vec<PathBuf>) {
        let (tx, rx) = mpsc::channel();
        let runner = self.runner;
        thread::spawn(move || {
            for checkout in checkouts {
                let checked = runner(&checkout);
                let gh_down = matches!(checked, Checked::GhUnavailable(_));
                if tx.send((checkout, checked)).is_err() || gh_down {
                    return;
                }
            }
        });
        self.rx = Some(rx);
    }

    /// The answers that have come. The batch is over once its thread has gone, whether it finished or died (a
    /// checkout it never answered is asked again at its next turn).
    pub fn poll(&mut self) -> Vec<(PathBuf, Checked)> {
        let mut got = Vec::new();
        let mut over = false;
        if let Some(rx) = &self.rx {
            loop {
                match rx.try_recv() {
                    Ok(answer) => got.push(answer),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        over = true;
                        break;
                    }
                }
            }
        }
        if over {
            self.rx = None;
        }
        got
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn drain(worker: &mut PrWorker) -> Vec<(PathBuf, Checked)> {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut all = Vec::new();
        while worker.is_busy() && Instant::now() < deadline {
            all.extend(worker.poll());
            thread::sleep(Duration::from_millis(5));
        }
        assert!(!worker.is_busy(), "the batch ended");
        all
    }

    fn no_pr(_: &Path) -> Checked {
        Checked::NoPr
    }

    fn gh_missing(_: &Path) -> Checked {
        Checked::GhUnavailable("run gh: program not found".into())
    }

    fn falls_over(_: &Path) -> Checked {
        panic!("gh fell over")
    }

    #[test]
    fn a_batch_answers_each_checkout_in_order() {
        let mut worker = PrWorker::new(no_pr);
        assert!(!worker.is_busy() && worker.poll().is_empty());
        worker.start(vec!["a".into(), "b".into()]);
        assert!(worker.is_busy());
        let got = drain(&mut worker);
        assert_eq!(got, [(PathBuf::from("a"), Checked::NoPr), (PathBuf::from("b"), Checked::NoPr)]);
    }

    #[test]
    fn a_missing_gh_ends_the_batch_after_one_try() {
        let mut worker = PrWorker::new(gh_missing);
        worker.start(vec!["a".into(), "b".into(), "c".into()]);
        let got = drain(&mut worker);
        assert_eq!(got.len(), 1, "b and c are not asked");
    }

    #[test]
    fn a_batch_whose_thread_dies_still_ends() {
        let mut worker = PrWorker::new(falls_over);
        worker.start(vec!["a".into()]);
        assert!(drain(&mut worker).is_empty());
    }

    #[test]
    fn a_folder_outside_git_is_on_no_hearth_branch() {
        let tmp = std::env::temp_dir().join("hearth-pr-jobs-no-such-folder");
        assert_eq!(check(&tmp), Checked::OtherBranch, "gh is never asked");
    }
}
