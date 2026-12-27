use super::present::Session;
use super::HearthEngine;
use crate::model::{Provider, TokenUsage};
use crate::agy_box::{self, BoxMode, BoxedRun};
use crate::run_control::RunControl;
use crate::runner::{
    build_handoff_prompt, execute_boxed_agy_run, execute_run_guarded, launch_interactive_terminal, RunEvent, RunRequest,
    WhenOpen,
};
use crate::db::{DelegationSource, HearthDb};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Sender};

#[derive(Debug, Clone)]
pub struct SendRequest {
    pub provider: Provider,
    pub repo_name: String,
    pub cwd: Option<PathBuf>,
    pub resume_session_id: Option<String>,
    pub model: Option<String>,
    pub prompt: String,
    pub handoff_from: Option<String>,
    /// The session whose agent asks for this run, so lists can show the new session under it.
    pub started_by: Option<String>,
    /// Run an agy send boxed (`agy_box`): no shell, in a fresh worktree of the checkout `cwd` (or the repo) names,
    /// checked afterwards. Every agy run Hearth starts to delegate work sets it; `None` is a person's own chat.
    pub boxed: Option<BoxMode>,
}

#[derive(Debug, Clone)]
pub struct SendOutcome {
    pub provider: Provider,
    pub session_id: String,
    pub duration_ms: u64,
    pub tokens: TokenUsage,
    pub response: String,
    /// Set when the run did not succeed: the provider reported an error (status `ERROR`, e.g. agy's error event) or
    /// its CLI exited non-zero. `response` then holds what it said.
    pub error: Option<String>,
    /// A boxed run's mode, worktree and the check after it.
    pub boxed: Option<BoxedRun>,
}

/// The error a finished run's ledger status and reply stand for, if it failed.
pub fn run_error(status: &str, response: &str) -> Option<String> {
    let failed = status.eq_ignore_ascii_case("error") || status.starts_with("EXIT(");
    failed.then(|| if response.trim().is_empty() { status.to_string() } else { format!("{status}: {}", response.trim()) })
}

#[derive(Debug, Clone)]
pub struct HandoffRequest {
    pub source: Session,
    pub target_provider: Provider,
    pub target_session_id: Option<String>,
    pub target_model: Option<String>,
    pub instruction: String,
    pub attach_artifacts: bool,
    /// As [`SendRequest::boxed`], for a handoff to agy.
    pub boxed: Option<BoxMode>,
}

impl HearthEngine {
    pub fn send(&self, req: &SendRequest) -> Result<SendOutcome, String> {
        if let Some(mode) = req.boxed {
            return self.send_boxed(req, mode);
        }
        let run_req = RunRequest {
            provider: req.provider,
            session_id: req.resume_session_id.clone(),
            repo: req.repo_name.clone(),
            cwd: req.cwd.clone(),
            model: req.model.clone(),
            effort: None,
            mode: crate::run_mode::RunMode::Default,
            tag: None,
            prompt: req.prompt.clone(),
            skip_permissions: false,
            handoff_from: req.handoff_from.clone(),
        };
        let done = execute_run_guarded(run_req, &self.ledger(), self.starter_link(req), &RunControl::new(), WhenOpen::Queue)?;
        let run = done.run;
        Ok(SendOutcome {
            error: run_error(&run.status, &run.response_preview),
            provider: run.provider,
            session_id: run.session_id,
            duration_ms: (run.duration_secs * 1000.0).round() as u64,
            tokens: run.tokens,
            response: done.reply,
            boxed: None,
        })
    }

    /// Listens to a run for its new session's id and hangs that session under the one that asked for the run, while it
    /// still works. A resumed session keeps its place. A link that cannot be written costs the run nothing.
    fn starter_link(&self, req: &SendRequest) -> Option<Sender<RunEvent>> {
        let parent = req.started_by.clone().filter(|_| req.resume_session_id.is_none())?;
        let paths = self.paths.raw.clone();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            for event in rx {
                if let RunEvent::SessionKnown(child) = event {
                    let _ = HearthDb::open(&paths)
                        .and_then(|db| db.record_delegation(&child, &parent, DelegationSource::Run, chrono::Utc::now()));
                }
            }
        });
        Some(tx)
    }

    /// A boxed agy send: a fresh worktree of the source checkout, a run confined to it, the check after it. A resumed
    /// conversation is refused before any worktree is made.
    fn send_boxed(&self, req: &SendRequest, mode: BoxMode) -> Result<SendOutcome, String> {
        if req.provider != Provider::Google {
            return Err(format!("--mode {} applies to agy runs only, not {}", mode.as_str(), req.provider.label()));
        }
        if req.resume_session_id.as_deref().is_some_and(|s| !s.trim().is_empty()) {
            return Err(agy_box::RESUME_REFUSED.into());
        }
        let paths = &self.paths.raw;
        let source = agy_box::source_checkout(paths, req.cwd.as_deref(), &req.repo_name)?;
        let job = agy_box::prepare(paths, &source, mode)?;
        let run_req = RunRequest {
            provider: Provider::Google,
            session_id: None,
            repo: req.repo_name.clone(),
            cwd: Some(job.worktree.clone()),
            model: req.model.clone(),
            effort: None,
            mode: crate::run_mode::RunMode::Default,
            tag: Some(format!("agy-{}", mode.as_str())),
            prompt: job.in_copy(&req.prompt),
            skip_permissions: false,
            handoff_from: req.handoff_from.clone(),
        };
        let done = execute_boxed_agy_run(run_req, &job, &self.ledger(), self.starter_link(req), &RunControl::new())?;
        let run = &done.run;
        Ok(SendOutcome {
            provider: run.provider,
            session_id: run.session_id.clone(),
            duration_ms: (run.duration_secs * 1000.0).round() as u64,
            tokens: run.tokens,
            response: done.reply.clone(),
            error: done.error.clone(),
            boxed: run.boxed.clone(),
        })
    }

    pub fn handoff(&self, req: &HandoffRequest) -> Result<SendOutcome, String> {
        let mut rec = req.source.to_record();
        if !req.attach_artifacts {
            rec.images.clear();
        }
        let prompt = build_handoff_prompt(&rec, &req.instruction);
        let send_req = SendRequest {
            provider: req.target_provider,
            repo_name: req.source.repo_name.clone(),
            cwd: req
                .source
                .repo_root
                .clone()
                .or_else(|| req.source.cwd.clone()),
            resume_session_id: req.target_session_id.clone(),
            model: req.target_model.clone(),
            prompt,
            handoff_from: Some(req.source.id.clone()),
            started_by: None,
            boxed: req.boxed,
        };
        self.send(&send_req)
    }

    /// May take seconds: a program that waits for the session's next message leaves first. Not for a window's own thread.
    pub fn open_terminal(&self, session: &Session) -> Result<(), String> {
        launch_interactive_terminal(&session.to_record())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::EnginePaths;
    use crate::paths::HearthPaths;

    fn engine(root: &std::path::Path) -> HearthEngine {
        HearthEngine {
            paths: EnginePaths {
                raw: HearthPaths {
                    agy_brain_dir: root.join("agy"),
                    claude_projects_dir: root.join("claude"),
                    hearth_state_dir: root.join("state"),
                    code_roots: vec![root.join("code")],
                },
                agy_bin: None,
                claude_bin: None,
            },
        }
    }

    fn send(provider: Provider, resume: Option<&str>, boxed: Option<BoxMode>) -> SendRequest {
        SendRequest {
            provider,
            repo_name: "demo".into(),
            cwd: None,
            resume_session_id: resume.map(str::to_string),
            model: None,
            prompt: "look".into(),
            handoff_from: None,
            started_by: None,
            boxed,
        }
    }

    #[test]
    fn a_boxed_send_is_refused_before_any_worktree_for_a_resume_another_provider_or_no_checkout() {
        let tmp = tempfile::tempdir().unwrap();
        let e = engine(tmp.path());
        let err = e.send(&send(Provider::Google, Some("conv-1"), Some(BoxMode::Fix))).unwrap_err();
        assert_eq!(err, agy_box::RESUME_REFUSED);
        let err = e.send(&send(Provider::Anthropic, None, Some(BoxMode::Review))).unwrap_err();
        assert!(err.contains("agy runs only"), "{err}");
        let err = e.send(&send(Provider::Google, None, Some(BoxMode::Review))).unwrap_err();
        assert!(err.contains("pass --cwd"), "no `demo` under the code roots: {err}");
        assert!(!tmp.path().join("state").join("worktrees").exists());
    }

    #[test]
    fn a_reported_error_or_a_failed_exit_is_a_send_error_and_success_is_not() {
        assert_eq!(run_error("SUCCESS", "done"), None);
        assert_eq!(run_error("success", ""), None);
        assert_eq!(run_error("ERROR", "agy error: quota exhausted"), Some("ERROR: agy error: quota exhausted".into()));
        assert_eq!(run_error("EXIT(3)", ""), Some("EXIT(3)".into()));
        assert_eq!(run_error("STOPPED", ""), None, "a run stopped by its user is not an error");
    }
}
