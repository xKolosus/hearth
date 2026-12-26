//! Running a boxed agy job (see `agy_box`): the request is checked against its job, agy gets the box's settings, a
//! stream reporting any other permission mode is stopped, and the check after the run goes into the run's ledger entry
//! before it is written.

use super::{guarded, run_cli, send, CliExtras, CliRun, RunEvent, RunRequest, RunResult, WhenOpen};
use crate::agy_box::{self, BoxedJob, BoxedRun, RunFacts};
use crate::copy_links::lead_home;
use crate::ledger::Ledger;
use crate::model::{truncate_clean, LedgerRun};
use crate::run_control::{RunControl, RunOutcome};
use std::sync::mpsc::Sender;

/// A finished boxed run: its ledger entry (with `boxed` set), how it ended, the whole reply, and the job's error
/// when the run or the check after it failed.
#[derive(Debug, Clone)]
pub struct BoxedRunResult {
    pub run: LedgerRun,
    pub outcome: RunOutcome,
    pub reply: String,
    pub error: Option<String>,
}

impl BoxedRunResult {
    pub fn boxed(&self) -> Option<&BoxedRun> {
        self.run.boxed.as_ref()
    }
}

/// Runs `req` as the boxed agy job `job`. Refused unless `req` is an agy run in the job's own worktree
/// ([`agy_box::check_request`]).
pub fn execute_boxed_agy_run(
    req: RunRequest,
    job: &BoxedJob,
    ledger: &Ledger,
    events: Option<Sender<RunEvent>>,
    control: &RunControl,
) -> Result<BoxedRunResult, String> {
    let mut whole = None;
    guarded(req, ledger.paths(), events, WhenOpen::Queue, |req, events| {
        let done = boxed_run_with(req, job, ledger, events, |req, args, events| {
            run_cli(req, &CliExtras { args, require_permission_mode: Some(agy_box::BOX_PERMISSION), tell: false }, events, control)
        })?;
        let result = RunResult { run: done.run.clone(), outcome: done.outcome, reply: done.reply.clone() };
        whole = Some(done);
        Ok(result)
    })?;
    whole.ok_or_else(|| "the boxed run ended without a result".to_string())
}

/// [`execute_boxed_agy_run`] with the CLI run given: `cli` gets the request and the arguments the box adds.
pub(crate) fn boxed_run_with(
    req: RunRequest,
    job: &BoxedJob,
    ledger: &Ledger,
    events: Option<Sender<RunEvent>>,
    cli: impl FnOnce(RunRequest, Vec<String>, &Option<Sender<RunEvent>>) -> Result<CliRun, String>,
) -> Result<BoxedRunResult, String> {
    if let Err(refused) = agy_box::check_request(&req, job) {
        agy_box::discard(job);
        return Err(refused);
    }
    let ran = cli(req, agy_box::settings_args(job), &events);
    let mut done = match ran {
        Ok(done) => done,
        Err(e) => {
            // No ledger entry: the CLI did not start, or could not be followed. Its writes are checked all the same.
            let (record, error) = agy_box::conclude(job, &RunFacts { ran: false, ..RunFacts::default() });
            let mut msg = e;
            if let Some(more) = error {
                msg.push_str(&format!("; {more}"));
            }
            return Err(format!("{msg}\n{}", record.summary().trim_end()));
        }
    };
    let run_ok = done.outcome == RunOutcome::Completed && !done.run.status.eq_ignore_ascii_case("error");
    let facts = RunFacts {
        permission_mode: done.permission_mode.as_deref(),
        stderr: &done.stderr,
        refused_tools: &done.refused_tools,
        run_ok,
        ran: true,
    };
    let (record, check_error) = agy_box::conclude(job, &facts);
    if !record.kept {
        // The copy is gone. A fix's that is kept has the changes, which the project does not have yet.
        done.reply = lead_home(&done.reply, &job.worktree, &job.source);
        done.run.response_preview = lead_home(&done.run.response_preview, &job.worktree, &job.source);
    }
    if done.stopped_for_mode {
        done.outcome = RunOutcome::Failed { exit_code: None };
    }
    let mut error = check_error;
    if error.is_none() && run_ok && !done.agy_finished {
        // A denied tool ends agy's turn with its status still SUCCESS and no answer. What it streamed before ("Let me
        // read the files first.") is no review, so the job fails, saying why when agy did.
        let why = record.notes.iter().find(|n| n.starts_with("agy: ")).map(|n| format!(": {n}")).unwrap_or_default();
        error = Some(format!("agy did not finish its answer{why}"));
    }
    if let Some(e) = &error {
        done.run.status = "ERROR".into();
        done.run.response_preview = truncate_clean(&format!("{e} | {}", done.run.response_preview), 400);
    } else if let Some(failed) = crate::engine::run_error(&done.run.status, &done.run.response_preview) {
        error = Some(failed);
    }
    done.run.boxed = Some(record);
    let _ = ledger.append_run(&done.run);
    send(&events, RunEvent::Finished { run: done.run.clone(), outcome: done.outcome });
    Ok(BoxedRunResult { run: done.run, outcome: done.outcome, reply: done.reply, error })
}
