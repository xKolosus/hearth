use super::present::Session;
use super::HearthEngine;
use crate::model::{Provider, TokenUsage};
use crate::runner::{build_handoff_prompt, execute_run, launch_interactive_terminal, RunRequest};
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct SendRequest {
    pub provider: Provider,
    pub repo_name: String,
    pub cwd: Option<PathBuf>,
    pub resume_session_id: Option<String>,
    pub model: Option<String>,
    pub prompt: String,
    pub handoff_from: Option<String>,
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
}

impl HearthEngine {
    pub fn send(&self, req: &SendRequest) -> Result<SendOutcome, String> {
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
        let run = execute_run(run_req, &self.ledger(), None)?;
        Ok(SendOutcome {
            error: run_error(&run.status, &run.response_preview),
            provider: run.provider,
            session_id: run.session_id,
            duration_ms: (run.duration_secs * 1000.0).round() as u64,
            tokens: run.tokens,
            response: run.response_preview,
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
        };
        self.send(&send_req)
    }

    pub fn open_terminal(&self, session: &Session) -> Result<(), String> {
        launch_interactive_terminal(&session.to_record())
    }
}

#[cfg(test)]
mod tests {
    use super::run_error;

    #[test]
    fn a_reported_error_or_a_failed_exit_is_a_send_error_and_success_is_not() {
        assert_eq!(run_error("SUCCESS", "done"), None);
        assert_eq!(run_error("success", ""), None);
        assert_eq!(run_error("ERROR", "agy error: quota exhausted"), Some("ERROR: agy error: quota exhausted".into()));
        assert_eq!(run_error("EXIT(3)", ""), Some("EXIT(3)".into()));
        assert_eq!(run_error("STOPPED", ""), None, "a run stopped by its user is not an error");
    }
}
