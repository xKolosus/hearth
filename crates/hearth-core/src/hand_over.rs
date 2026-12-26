//! One agent gives a task to a new one, of whichever assistant: `hearth_hand_over`. The new agent works in a program of
//! its own, so the asker may go on, or end, meanwhile. Its answer comes to the asker as a message.

use crate::agy_box::BoxMode;
use crate::db::{DelegationSource, HearthDb, TrackedWorktree, WorktreeStatus};
use crate::engine::{fmt_tokens, HearthEngine, SendRequest};
use crate::git::create_task_worktree;
use crate::holder::{new_held_dir, start_held, HeldTask};
use crate::mailbox::{NewMessage, MAX_BODY_CHARS};
use crate::model::Provider;
use crate::paths::HearthPaths;
use crate::run_control::RunControl;
use crate::run_mode::RunMode;
use crate::runner::{Ask, RunEvent, RunRequest};
use crate::serve::{Client, Request, Response};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::channel;

/// The hidden command that does the work; the task comes on its stdin.
pub const PROGRAM: &str = "hand-over-program";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HandOver {
    pub provider: Provider,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub task: String,
    /// It may change files, in a copy of the project made for it.
    pub write: bool,
    pub folder: PathBuf,
    pub repo: String,
    /// The session that asks. The answer goes there.
    pub asker: String,
    /// Whether the asker works without asking its person. The new agent never gets more than that.
    pub unasked: bool,
}

impl HandOver {
    /// What would make it fail later is said now, while the asker still listens.
    pub fn check(&self, projects: &[crate::machine::MachineProject]) -> Result<(), String> {
        if self.task.trim().is_empty() {
            return Err("The task is empty.".into());
        }
        if !self.folder.is_dir() {
            return Err(format!("{} is not a folder.", self.folder.display()));
        }
        if matches!(self.provider, Provider::Anthropic | Provider::Google) {
            return Ok(());
        }
        if self.write {
            return Err(format!("{} can only read here. Claude and agy can also write.", self.provider.label()));
        }
        // A worktree is as private as its project.
        let main = crate::repo::main_folder(&self.folder).unwrap_or_else(|| self.folder.clone());
        let holds = |p: &crate::machine::MachineProject| [&self.folder, &main].iter().any(|f| f.starts_with(&p.path));
        let open = projects.iter().any(|p| !p.private && holds(p));
        let shut = projects.iter().any(|p| p.private && holds(p));
        if shut || !open {
            return Err(format!("This project is private or not on Hearth's list, so {} may not see it.", self.provider.label()));
        }
        Ok(())
    }

    /// Starts the program that sees it through.
    pub fn start(&self) -> Result<(), String> {
        let mut cmd = Command::new(crate::serve::hearth_exe()?);
        cmd.arg(PROGRAM).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null());
        crate::model::hide_console_window(&mut cmd);
        let mut child = cmd.spawn().map_err(|e| format!("Hearth could not start it: {e}"))?;
        let text = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        child.stdin.take().ok_or("no way to pass the task on")?.write_all(&text).map_err(|e| format!("Hearth could not pass the task on: {e}"))
    }
}

struct Answer {
    session: Option<String>,
    text: String,
}

/// Runs the task to its end and tells the asker, also when it failed.
pub fn run(engine: &HearthEngine, h: &HandOver) -> Result<(), String> {
    let answer = match h.provider {
        Provider::Anthropic => ask_claude(engine, h),
        _ => ask_other(engine, h),
    };
    tell(&engine.paths.raw, h, answer)
}

fn tell(paths: &HearthPaths, h: &HandOver, answer: Answer) -> Result<(), String> {
    let message = NewMessage {
        from_provider: Some(h.provider),
        from_session_id: answer.session,
        to_provider: None,
        to_session_id: h.asker.clone(),
        repo: Some(h.repo.clone()),
        body: fit(&answer.text),
        needs_action: Default::default(),
    };
    match Client::connect_or_start(paths)?.call(Request::Send { message, key: None })? {
        Response::Sent { .. } => Ok(()),
        Response::Error { message } => Err(message),
        other => Err(format!("unexpected reply: {other:?}")),
    }
}

/// A message holds only so much; the whole answer stays in the new agent's conversation.
fn fit(text: &str) -> String {
    const CUT: &str = "\n[Cut here: the rest is in this agent's conversation.]";
    if text.chars().count() <= MAX_BODY_CHARS {
        return text.to_string();
    }
    text.chars().take(MAX_BODY_CHARS - CUT.chars().count()).chain(CUT.chars()).collect()
}

fn ask_other(engine: &HearthEngine, h: &HandOver) -> Answer {
    let boxed = (h.provider == Provider::Google).then_some(if h.write { BoxMode::Fix } else { BoxMode::Review });
    let request = SendRequest {
        provider: h.provider,
        repo_name: h.repo.clone(),
        cwd: Some(h.folder.clone()),
        resume_session_id: None,
        model: h.model.clone(),
        prompt: h.task.clone(),
        handoff_from: None,
        started_by: Some(h.asker.clone()),
        boxed,
    };
    match engine.send(&request) {
        Err(why) => Answer { session: None, text: format!("The task you handed over failed: {why}") },
        Ok(done) => {
            let took = took(done.duration_ms / 1000, done.tokens.effective_total());
            let mut text = match &done.error {
                Some(why) => format!("The task you handed over failed ({took}): {why}"),
                None => format!("Done ({took}).\n{}", done.response),
            };
            if let Some(b) = &done.boxed {
                text = format!("{text}\n{}", b.summary());
            }
            Answer { session: Some(done.session_id), text }
        }
    }
}

fn took(secs: u64, tokens: u64) -> String {
    format!("{secs} s, {} tokens", fmt_tokens(tokens))
}

/// Claude can ask its person, so it runs as a turn of the window does: seen, answered and stopped in Hearth.
fn ask_claude(engine: &HearthEngine, h: &HandOver) -> Answer {
    let paths = &engine.paths.raw;
    let failed = |why: String| Answer { session: None, text: format!("The task you handed over failed: {why}") };
    let (folder, branch) = match place(paths, h) {
        Ok(place) => place,
        Err(why) => return failed(why),
    };
    let task = if h.write { h.task.clone() } else { format!("{}\n\nOnly read: change no files.", h.task) };
    let request = RunRequest {
        provider: h.provider,
        session_id: None,
        repo: h.repo.clone(),
        cwd: Some(folder.clone()),
        model: h.model.clone(),
        effort: h.effort.clone(),
        mode: if h.write && h.unasked { RunMode::Auto } else { RunMode::Default },
        tag: Some("hand-over".into()),
        prompt: task,
        skip_permissions: false,
        handoff_from: None,
    };
    let dir = match new_held_dir(paths) {
        Ok(dir) => dir,
        Err(why) => return failed(why),
    };
    let (tx, events) = channel();
    let (ledger, held) = (engine.ledger(), HeldTask { request, answers: true, sent_at: Utc::now(), model_shown: None });
    std::thread::spawn(move || start_held(&ledger, &dir, held, tx, &RunControl::answering()));
    let mut told = false;
    let mut answer = read_answer(events, |child, ask| match ask {
        None => {
            let _ = HearthDb::open(paths).and_then(|db| db.record_delegation(child, &h.asker, DelegationSource::Run, Utc::now()));
        }
        // Once is enough: nobody may be looking at Hearth's window, and the asker would wait for nothing.
        Some(ask) if !told => {
            let text = format!("Not done yet: I wait for the person, who must answer in Hearth's window. I want to {}: {}", ask.wants, ask.detail);
            told = tell(paths, h, Answer { session: Some(child.to_string()), text }).is_ok();
        }
        Some(_) => {}
    });
    if let Some(branch) = branch {
        answer.text = format!("{}\nIts changes are in {} (branch {branch}).", answer.text, folder.display());
    }
    answer
}

/// Where Claude works: the folder itself to read, a copy of its own to write.
fn place(paths: &HearthPaths, h: &HandOver) -> Result<(PathBuf, Option<String>), String> {
    if !h.write {
        return Ok((h.folder.clone(), None));
    }
    let config = crate::HearthConfig::load(paths);
    let title: String = h.task.lines().next().unwrap_or_default().chars().take(40).collect();
    let (slug, made) = create_task_worktree(&config.copies_root(paths), config.new_branch_prefix(), &h.folder, &title)?;
    let _ = HearthDb::open(paths).and_then(|db| {
        db.register_worktree(&TrackedWorktree {
            path: made.path.clone(),
            repo_name: h.repo.clone(),
            repo_root: h.folder.clone(),
            branch: made.branch.clone(),
            slug: slug.as_str().to_string(),
            session_id: None,
            provider: Some(h.provider),
            status: WorktreeStatus::Active,
            created_at: Utc::now(),
            cleaned_at: None,
        })
    });
    Ok((made.path, Some(made.branch)))
}

fn read_answer(events: impl IntoIterator<Item = RunEvent>, mut heard: impl FnMut(&str, Option<&Ask>)) -> Answer {
    let (mut session, mut words) = (None, String::new());
    for event in events {
        match event {
            RunEvent::SessionKnown(id) => {
                heard(&id, None);
                session = Some(id);
            }
            RunEvent::Asked(ask) => heard(session.as_deref().unwrap_or_default(), Some(&ask)),
            // Only its last words are the answer.
            RunEvent::NewWords => words.clear(),
            RunEvent::Delta(more) => words.push_str(&more),
            RunEvent::Finished { run, .. } => {
                let took = took(run.duration_secs as u64, run.tokens.effective_total());
                let text = match crate::engine::run_error(&run.status, &run.response_preview) {
                    Some(why) => format!("The task you handed over failed ({took}): {why}"),
                    None if words.trim().is_empty() => format!("It ended without an answer ({took}): {}", run.status),
                    None => format!("Done ({took}).\n{}", words.trim()),
                };
                return Answer { session: session.or(Some(run.session_id)), text };
            }
            RunEvent::Failed(why) => return Answer { session, text: format!("The task you handed over failed: {why}") },
            _ => {}
        }
    }
    Answer { session, text: "The task you handed over ended without saying how.".into() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine::MachineProject;

    fn to(provider: Provider, write: bool, folder: &std::path::Path) -> HandOver {
        let (task, repo, asker) = ("Look at it".to_string(), "pear".to_string(), "asker-1".to_string());
        HandOver { provider, model: None, effort: None, task, write, folder: folder.into(), repo, asker, unasked: false }
    }

    #[test]
    fn only_the_last_words_are_the_answer_and_the_new_session_is_told_at_once() {
        let mut known = Vec::new();
        let said = |t: &str| RunEvent::Delta(t.into());
        let events = [
            RunEvent::SessionKnown("child-1".into()), said("I will look."), RunEvent::NewWords, said("It is "), said("fine."),
            RunEvent::Failed("cut off".into()),
        ];
        let answer = read_answer(events, |id, _| known.push(id.to_string()));
        assert_eq!((known, answer.session.as_deref()), (vec!["child-1".to_string()], Some("child-1")));
        assert!(answer.text.contains("failed: cut off"));
    }

    #[test]
    fn private_code_goes_to_no_other_provider_and_only_claude_and_agy_write() {
        let tmp = tempfile::TempDir::new().unwrap();
        let on_list = |private| [MachineProject { path: tmp.path().to_string_lossy().into_owned(), private, ..Default::default() }];
        assert!(to(Provider::Google, true, tmp.path()).check(&on_list(true)).is_ok());
        assert!(to(Provider::OpenCode, false, tmp.path()).check(&on_list(false)).is_ok());
        assert!(to(Provider::OpenCode, false, tmp.path()).check(&on_list(true)).is_err());
        assert!(to(Provider::OpenCode, false, tmp.path()).check(&[]).is_err());
        assert!(to(Provider::OpenCode, true, tmp.path()).check(&on_list(false)).is_err());
    }

    #[test]
    fn a_long_answer_fits_a_message_and_says_that_it_was_cut() {
        let cut = fit(&"é".repeat(MAX_BODY_CHARS + 5));
        assert_eq!(cut.chars().count(), MAX_BODY_CHARS);
        assert!(cut.ends_with("conversation.]"));
    }
}
