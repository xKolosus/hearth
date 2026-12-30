//! Desktop use-case action handlers: concurrent runs, stop, diff panel,
//! per-session queue dispatch, handoffs, permissions, questions, file picker,
//! interactive terminal launch, and area claims / build lock coordination.

use crate::folder_box::FolderAnswer;
use crate::files_tab::without_git;
use std::path::PathBuf;
use super::open_again::FirstAnswer;
use super::HearthApp;
use crate::diff_view::DiffTarget;
use crate::picker;
use crate::runs::{ActiveRun, Admission, Ended, Ending, RunKey, RunKind, StopRequest};
use crate::ui::{format_prompt_with_attachments, in_front, AskButton, QueuedMessage, ViewMode};
use hearth_core::{
    AskReply,
    build_handoff_prompt, execute_run_with_control, launch_interactive_terminal, Provider,
    RunChoice, RunControl, RunOutcome, RunRequest, SessionRecord,
};
use hearth_core::holder::{has_seat, held_runs, held_since, leave_session, new_held_dir, start_held, HeldRun, HeldTask};
use hyperpane::widgets::Ui;
use std::cell::RefCell;
use std::sync::mpsc;
use std::thread;
use std::time::Instant;

thread_local! {
    /// What came of opening a terminal that had to wait for a program to leave the conversation first.
    static TERMINAL: RefCell<Option<mpsc::Receiver<String>>> = const { RefCell::new(None) };
    /// The session that is being ended in another app, and what came of it.
    static ENDING: RefCell<Option<(String, mpsc::Receiver<Result<(), String>>)>> = const { RefCell::new(None) };
}

/// Opens the session's own program in a terminal; what to tell the person.
fn open_terminal(session: &SessionRecord) -> String {
    match launch_interactive_terminal(session) {
        Ok(()) => format!("Opened {} session {} in terminal.", session.provider.cli_name(), session.short_id()),
        Err(e) => format!("Terminal error: {e}"),
    }
}

impl HearthApp {
    pub(crate) fn start_background_run(&mut self, ui: &mut Ui, req: RunRequest) {
        self.start_run(ui, req, false);
    }

    /// [`Self::start_background_run`]; one that is `aside` leaves what is open as it is.
    pub(super) fn start_run(&mut self, ui: &mut Ui, req: RunRequest, aside: bool) {
        if self.state.runs.admit(req.session_id.as_deref()) == Admission::Queue {
            // Never reject or drop follow-ups: the session is running, so this waits behind it.
            let repo_label = req.repo.clone();
            self.persist_enqueue(
                ui,
                req.provider,
                req.session_id,
                req.repo,
                req.cwd,
                req.prompt,
                Vec::new(),
            );
            self.state.toast = Some(format!(
                "Session busy — queued message for {} ({}).",
                req.provider.short(),
                repo_label
            ));
            self.state.refresh_banner(ui, &self.ids);
            return;
        }
        self.state.toast = None;
        self.state.failures.remove(&req.session_id);
        if let Some(id) = &req.session_id {
            self.state.ended_here.remove(id);
        }
        // Someone sits at this window, so a Claude turn asks here instead of being refused.
        let control = RunControl::answering();
        let (tx, rx) = mpsc::channel();
        let named = |id: &String| crate::run_menus::listed_name(req.provider, self.model_lists.models(req.provider), id);
        let mut run = ActiveRun::with_model(
            req.provider,
            req.model.as_ref().map(named),
            req.repo.clone(),
            req.session_id.clone(),
            control.clone(),
        );
        run.prompt = req.prompt.clone();
        run.mode = req.mode;
        if let Some(id) = &req.session_id {
            self.state.goes_on(id);
            self.state.bringing.take_if(|(session, _)| session == id);
        }
        let repo_path = || self.state.snapshot.repos.iter().find(|r| r.name == req.repo).and_then(|r| r.path.clone());
        let folder = req.cwd.clone().or_else(repo_path);
        run.cwd.clone_from(&folder);
        // In a program of its own, so that quitting Hearth, a crash or an update does not end the answer.
        let held = new_held_dir(self.ledger.paths());
        self.held_known.extend(held.iter().cloned());
        self.turn_begins(run.sent_at, folder, held.as_deref().ok());
        let task = HeldTask { request: req.clone(), answers: true, sent_at: run.sent_at, model_shown: run.model.clone() };
        // One that waited its turn does not take the page someone is writing on.
        let writing = req.tag.as_deref() == Some("hearth-queue") && !ui.field_text(self.ids.composer).trim().is_empty();
        let page = self.state.runs.page.clone();
        let key = self.state.runs.start(run, rx);
        if writing || aside {
            self.state.runs.page = page;
        }
        // A new session's choice is saved once the CLI names the session (see drain_background).
        self.run_choices.hold_for_new_session(key, RunChoice::of_request(&req));
        if self.state.view != ViewMode::Focus && !aside {
            self.state.switch_view(ui, &mut self.ids, ViewMode::Focus);
        } else {
            self.refresh_run_views(ui);
            // The message shows at once, before the assistant has written a word.
            self.state.refresh_inspector(ui, &mut self.ids);
        }
        // What waits there goes with the end of this turn again.
        self.state.refresh_queue_tray(ui, &mut self.ids);

        let ledger = self.ledger.clone();
        thread::spawn(move || match held {
            Ok(dir) => start_held(&ledger, &dir, task, tx, &control),
            Err(_) => drop(execute_run_with_control(req, &ledger, Some(tx), &control)),
        });
    }

    /// The answers that went on, or ended, while no window was open: shown as if it had been open all along.
    pub(crate) fn take_up_held_runs(&mut self, ui: &mut Ui) {
        let found = held_runs(self.ledger.paths());
        if let Some(first_answer) = self.take_up(ui, found) {
            self.open_first_answer(ui, first_answer);
            self.refresh_run_views(ui);
            self.state.refresh_inspector(ui, &mut self.ids);
        }
    }

    /// The answers that began outside this window, from a phone: they show here as they come.
    pub(crate) fn take_up_new_runs(&mut self, ui: &mut Ui) {
        let found = held_since(self.ledger.paths(), &self.held_known);
        self.take_up(ui, found);
    }

    /// The newest of them that is a new session's first answer, if any.
    fn take_up(&mut self, ui: &mut Ui, found: Vec<HeldRun>) -> Option<FirstAnswer> {
        if found.is_empty() {
            return None;
        }
        let mut first_answer = None;
        for held in found {
            let (task, dir) = (held.task.clone(), held.dir().to_path_buf());
            self.held_known.insert(dir.clone());
            let req = task.request;
            let control = RunControl::answering();
            let mut run = ActiveRun::with_model(req.provider, task.model_shown, req.repo.clone(), req.session_id.clone(), control.clone());
            run.prompt = req.prompt.clone();
            run.mode = req.mode;
            run.cwd.clone_from(&req.cwd);
            run.sent_at = task.sent_at;
            let gone_by = (chrono::Utc::now() - task.sent_at).to_std().unwrap_or_default();
            run.started_at = Instant::now().checked_sub(gone_by).unwrap_or_else(Instant::now);
            run.catch_up(&held.so_far);
            let new_session = req.session_id.is_none().then(|| run.session_id.clone()).flatten();
            let events = held.take_up(&control);
            let page = self.state.runs.page.take();
            let key = self.state.runs.start(run, events);
            self.state.runs.page = page;
            if let Some((id, run)) = new_session.as_ref().and_then(|id| Some((id, self.state.runs.for_session(id)?.clone()))) {
                self.state.session_begins(id, &run);
            }
            if matches!(key, RunKey::Fresh(_)) {
                first_answer = Some((key.clone(), req.provider, req.cwd.clone()));
            }
            match (&new_session, self.db.as_ref()) {
                // Its window may have ended before it could save the choice.
                (Some(id), Some(db)) => drop(db.save_session_run_prefs(id, &RunChoice::of_request(&req), task.sent_at)),
                _ => self.run_choices.hold_for_new_session(key, RunChoice::of_request(&req)),
            }
            self.turn_goes_on(task.sent_at, &dir);
        }
        self.refresh_run_views(ui);
        self.state.refresh_question_panel(ui, &mut self.ids);
        self.state.refresh_inspector(ui, &mut self.ids);
        first_answer
    }

    /// "Continue here": ends the session's process in the other app, then the composer sends to it as to any session.
    pub(crate) fn continue_here(&mut self, ui: &mut Ui, sid: &str) {
        // Its process may take seconds to end, and the window must not stand still.
        let started = ENDING.with_borrow_mut(|ending| {
            if ending.is_some() {
                return false;
            }
            let (tx, rx) = mpsc::channel();
            let (dir, id) = (self.base_paths.claude_sessions_dir(), sid.to_string());
            thread::spawn(move || drop(tx.send(hearth_core::claude::live::end_elsewhere(&dir, &id))));
            *ending = Some((sid.to_string(), rx));
            true
        });
        self.state.toast = Some(if started { "Ending it in the other app\u{2026}" } else { "Another session is still being ended. Try again in a moment." }.into());
        self.state.refresh_banner(ui, &self.ids);
    }

    fn drain_ending(&mut self, ui: &mut Ui) {
        let ended = ENDING.with_borrow_mut(|ending| {
            let answer = match ending.as_ref()?.1.try_recv() {
                Err(mpsc::TryRecvError::Empty) => return None,
                Err(mpsc::TryRecvError::Disconnected) => Err("It could not be ended there. Close it in the other app.".to_string()),
                Ok(answer) => answer,
            };
            ending.take().map(|(sid, _)| (sid, answer))
        });
        let Some((sid, ended)) = ended else { return };
        self.state.toast = Some(match &ended {
            Ok(()) => "This session now runs from Hearth. If you write to it in the other app again, close it there first.".into(),
            Err(e) => e.clone(),
        });
        if ended.is_ok() {
            self.state.ended_elsewhere(ui, &self.ids, &sid);
            if self.state.selected_session_id.as_deref() == Some(sid.as_str()) {
                ui.focus(Some(self.ids.composer), false);
            }
        }
        self.state.refresh_banner(ui, &self.ids);
    }

    /// Redraws everything that shows which sessions are running: the status bar, the live strip and the
    /// sidebar's run badges.
    pub(crate) fn refresh_run_views(&mut self, ui: &mut Ui) {
        self.state.sync_running();
        self.state.refresh_banner(ui, &self.ids);
        self.state.refresh_running_chip(ui, &self.ids);
        if self.state.view == ViewMode::Focus {
            self.state.refresh_live_strip(ui, &self.ids);
            self.state.refresh_sidebar_threads(ui, &mut self.ids);
        }
    }

    /// Stops the run shown for the selected session (the Stop button and the keymap's stop key).
    pub(crate) fn handle_stop_run(&mut self, ui: &mut Ui) {
        let message = match self.state.shown_run() {
            None => "Nothing is running in this session.".to_string(),
            Some(run) => {
                let who = format!("{} ({})", crate::ui::provider_display_name(run.provider), run.repo);
                match run.request_stop() {
                    StopRequest::Sent => format!("Stopping {who} and everything it started…"),
                    StopRequest::AlreadyStopping => format!("{who} is already stopping."),
                }
            }
        };
        self.state.toast = Some(message);
        self.refresh_run_views(ui);
    }

    /// Opens the diff panel on the selected session's checkout (the header's Changes button and the keymap's diff
    /// key). The checkout is the session's folder, else its repository's.
    pub(crate) fn open_diff_panel(&mut self, ui: &mut Ui) {
        let Some(sel) = self.state.selected_session().cloned() else {
            self.state.toast = Some("Select a session to see what it changed.".into());
            self.state.refresh_banner(ui, &self.ids);
            return;
        };
        let Some(checkout) = self.folder_of(&sel) else {
            self.state.toast = Some(format!("Session {} has no folder to read its changes from.", sel.short_id()));
            self.state.refresh_banner(ui, &self.ids);
            return;
        };
        if !without_git(&checkout) {
            self.show_changes(ui, DiffTarget { session_id: sel.id.clone(), checkout, begun: sel.started_at });
        } else if self.state.page_fits_beside(ui, &self.ids) {
            // It has no changes to show, and it has files. What the tab showed before is another session's.
            self.diff_panel.leave_tab(ui);
            self.changes_of = None;
            self.state.show_changes_tab(ui, &self.ids);
            self.follow_changes(ui);
        } else {
            self.open_files_sheet(ui, &checkout, Some(&sel), None);
        }
    }

    /// The folder `s` works in, else its repository's.
    pub(crate) fn folder_of(&self, s: &SessionRecord) -> Option<PathBuf> {
        let repo = || self.state.snapshot.repos.iter().find(|r| r.name == s.repo).and_then(|r| r.path.clone());
        s.cwd.clone().or_else(repo)
    }

    /// Shows `target`'s changes in the Inspector's tab, or large when there is no room beside the conversation.
    pub(crate) fn show_changes(&mut self, ui: &mut Ui, target: DiffTarget) {
        if self.state.page_fits_beside(ui, &self.ids) && self.state.selected_session_id.as_deref() == Some(target.session_id.as_str()) {
            self.state.show_changes_tab(ui, &self.ids);
            self.state.show_files(ui, &self.ids, false);
            self.changes_of = Some(target.session_id.clone());
            self.changes_read = self.state.selected_session().map(|s| s.updated_at);
            self.diff_panel.open_beside(ui, target, self.ids.pages.changes);
            self.follow_changes(ui);
        } else {
            self.diff_panel.open(ui, target);
        }
    }

    /// Keeps the Changes tab on the chosen session, and reads its changes again when the session went on. Cheap when
    /// nothing changed: it runs after each frame. While the tab shows all files, git is left alone.
    pub(crate) fn follow_changes(&mut self, ui: &mut Ui) {
        if !self.state.changes_seen() && !self.state.files_seen() {
            (self.changes_read, self.changes_of) = (None, None);
            self.files_tab.out_of_sight();
            return;
        }
        self.choose_files_without_git(ui);
        if self.state.files_seen() {
            self.changes_read = None;
            self.diff_panel.rest();
            self.follow_files(ui);
            return;
        }
        self.files_tab.out_of_sight();
        self.diff_panel.wake();
        if self.diff_panel.is_large() {
            return;
        }
        let chosen = self.state.selected_session().and_then(|s| {
            let same = self.diff_panel.beside_session() == Some(s.id.as_str());
            let target = if same { None } else { Some((s.id.clone(), self.folder_of(s)?, s.started_at)) };
            Some((s.updated_at, target))
        });
        let some = chosen.is_some();
        match chosen {
            None => self.diff_panel.leave_tab(ui),
            Some((at, Some((session_id, checkout, begun)))) => {
                self.changes_read = Some(at);
                self.diff_panel.open_beside(ui, DiffTarget { session_id, checkout, begun }, self.ids.pages.changes);
            }
            Some((at, None)) if self.changes_read != Some(at) && self.diff_panel.may_read_again(ui) => {
                self.changes_read = Some(at);
                self.diff_panel.read_again(ui);
            }
            Some(_) => {}
        }
        self.state.tell_changes(ui, &self.ids, some, self.diff_panel.changed().filter(|_| some));
    }

    /// A session whose folder has no git shows its files at once; the next one with git shows its changes again, unless
    /// the person chose the files. Looked at once for each session that comes into the tab.
    fn choose_files_without_git(&mut self, ui: &mut Ui) {
        let Some(s) = self.state.selected_session() else {
            self.changes_of = None;
            return;
        };
        if self.changes_of.as_deref() == Some(s.id.as_str()) {
            return;
        }
        let no_git = self.folder_of(s).is_some_and(|folder| without_git(&folder));
        self.changes_of = Some(s.id.clone());
        let alone = no_git && (self.state.pages.files_alone || !self.state.pages.files);
        if alone != self.state.pages.files_alone {
            self.state.show_files(ui, &self.ids, alone);
            self.state.pages.files_alone = alone;
        }
    }

    /// Keeps the tab's files on the chosen session; they are read again when its turn ends.
    fn follow_files(&mut self, ui: &mut Ui) {
        let chosen = self.state.selected_session().and_then(|s| {
            let works = s.status.is_active() || self.state.runs.is_running(&s.id);
            let same = self.files_tab.session() == Some(s.id.as_str());
            let other = if same { None } else { Some((s.id.clone(), self.folder_of(s)?)) };
            Some((works, other))
        });
        let some = chosen.is_some();
        match chosen {
            None => self.files_tab.leave(ui, self.ids.pages.files),
            Some((works, Some((session, folder)))) => self.files_tab.open(ui, self.ids.pages.files, session, &folder, works),
            Some((works, None)) => self.files_tab.went_on(ui, works),
        }
        // The count on the tab is of the changes read last, if they are this session's.
        let own = some && self.diff_panel.beside_session() == self.state.selected_session_id.as_deref();
        self.state.tell_changes(ui, &self.ids, some, self.diff_panel.changed().filter(|_| own));
    }

    /// What the app does when a run ends: say how, show a new session once it exists, and start the next
    /// queued send that may now run.
    pub(crate) fn on_run_ended(&mut self, ui: &mut Ui, ended: Ended) {
        self.run_choices.release(&ended.key);
        ended.run.control.let_go();
        let session = ended.session_id().map(str::to_string);
        self.turn_ended(ended.run.sent_at, session.as_deref());
        // The page this run was begun on is still open.
        let on_its_page = self.state.runs.page.as_ref() == Some(&ended.key);
        if let (Some(id), Ending::Finished { .. }) = (&session, &ended.ending) {
            let now = chrono::Utc::now();
            self.state.snapshot.settle(id, now);
            self.state.ended_here.insert(id.clone(), now);
        }
        self.state.toast = Some(match &ended.ending {
            Ending::Finished { ledger, outcome } => {
                let detail = match outcome {
                    RunOutcome::Failed { exit_code } => {
                        exit_code.map(|c| format!(" (exit {c})")).unwrap_or_default()
                    }
                    RunOutcome::Completed | RunOutcome::StoppedByUser => String::new(),
                };
                format!(
                    "{} {} ({}){detail} in {}",
                    outcome.label(),
                    crate::ui::provider_display_short(ledger.provider),
                    ledger.repo,
                    hearth_core::format_duration(ledger.duration_secs)
                )
            }
            // Not a failure: the session is open in another app, and the message is on its way there.
            Ending::Failed(err) if err.contains(hearth_core::session_guard::WAITS) => err.clone(),
            Ending::Failed(err) if session.is_none() && !on_its_page => {
                self.state.unsent = Some(in_front(self.state.unsent.as_deref().unwrap_or_default(), &ended.run.prompt));
                let first = hearth_core::model::truncate_clean(&ended.run.prompt, 40);
                format!("\u{201c}{first}\u{201d} did not start: {err}. New session has it ready to send again.")
            }
            Ending::Failed(err) => format!("Run failed: {err}"),
        });
        if ended.run.unanswered {
            self.state.toast = Some(format!("The answer in {} was stopped: it asked you something and Hearth was closed for 12 hours.", ended.run.repo));
        }
        if matches!(&ended.ending, Ending::Failed(err) if err.contains(hearth_core::session_guard::WAITS)) {
            self.sync_sent_mail();
            self.state.refresh_inspector(ui, &mut self.ids);
        }
        // A reply leaves the selection alone (several sessions may be running); a new session is shown once
        // it exists, since nothing else would lead to it.
        // Someone who went on to read another session, or to write another new one, stays there.
        if ended.run.kind == RunKind::NewSession && session.is_some() && on_its_page {
            self.state.page_became(session.as_deref().unwrap_or_default());
        }
        let waits = matches!(&ended.ending, Ending::Failed(err) if err.contains(hearth_core::session_guard::WAITS));
        let by_person = matches!(ended.ending, Ending::Finished { outcome: RunOutcome::StoppedByUser, .. });
        // Not a word came back: what was written returns to where it was written, to send again or to another model.
        let stopped = by_person && ended.run.last_tool.is_none();
        let why = if waits { None } else { ended.why_it_failed() };
        let refused = (stopped || (why.is_some() && ended.run.last_tool.is_none())) && ended.run.stream_text.is_empty();
        let there = if session.is_none() { on_its_page } else { session == self.state.selected_session_id };
        // Stop stops: what the answer had not taken up yet comes back too, and nothing starts by itself. A stop that came as
        // the answer ended is still a stop.
        let halted = by_person || ended.run.is_stopping();
        let unheard = ended.run.said.iter().filter(|s| halted && !s.heard).map(|s| s.text.as_str());
        let back = refused.then_some(ended.run.prompt.as_str()).into_iter().chain(unheard).collect::<Vec<_>>().join("\n\n");
        if there && !back.is_empty() {
            self.state.put_back(ui, &self.ids, &back);
        } else if session.is_none() && by_person && !back.is_empty() {
            self.state.unsent = Some(in_front(self.state.unsent.as_deref().unwrap_or_default(), &back));
        }
        if let Some(id) = &session {
            self.state.begun_ended(id, refused && there);
        }
        if let Some(id) = session.as_deref().filter(|_| !there) {
            if !back.is_empty() {
                self.state.give_back(id, &back);
            }
            if why.is_some() {
                self.state.failed_unseen.insert(id.to_string());
            }
        }
        if let (Some(id), None, false) = (&session, &why, waits || (there && self.state.view == ViewMode::Focus)) {
            if matches!(ended.ending, Ending::Finished { outcome: RunOutcome::Completed, .. }) {
                let answer = ended.run.parts.last().unwrap_or(&ended.run.stream_text);
                self.state.finished_unseen.insert(id.clone(), crate::ui::ends_asking(answer));
            }
        }
        let failed = why.is_some();
        match why {
            Some(_) if session.is_none() && !on_its_page => {}
            Some(why) => drop(self.state.failures.insert(session.clone(), (ended.run.provider, why))),
            None => {
                self.state.failures.remove(&session);
                self.state.failed_unseen.retain(|id| Some(id) != session.as_ref());
            }
        }
        if let Some(id) = &session {
            self.state.landed.remove(id);
            if !waits && !(stopped && refused) {
                self.state.landed.insert(id.clone(), crate::runs::ActiveRun { session_id: session.clone(), ..ended.run.clone() });
            }
            if let Ending::Finished { ledger, outcome: RunOutcome::StoppedByUser } = &ended.ending {
                let part = crate::stopped::StoppedAnswer { session: id.clone(), sent_at: ended.run.sent_at, ended_at: ledger.timestamp, parts: ended.run.parts.clone() };
                if let Err(why) = self.state.stopped.keep(part) {
                    self.state.toast = Some(why);
                }
            }
        }
        if self.state.view == ViewMode::Focus && (session.is_none() || session == self.state.selected_session_id) {
            self.state.refresh_inspector(ui, &mut self.ids);
        }
        // The turn may have changed files: an open diff panel on this session reads them again, once.
        self.diff_panel.run_ended(ui, session.as_deref());
        self.files_tab.run_ended(ui, session.as_deref());
        if halted {
            self.state.refresh_queue_tray(ui, &mut self.ids);
            return;
        }
        self.keep_unheard(ui, session.as_deref(), &ended.run);
        // The next one would fail as this one did. It waits, and the person sends it once that is mended.
        if failed {
            self.state.refresh_queue_tray(ui, &mut self.ids);
            return;
        }
        let next = {
            let queue = self.state.message_queue.iter().map(|q| (q.id, q.session_id.as_deref()));
            self.state.runs.next_queued(queue, session.as_deref())
        };
        let Some(qid) = next else { return };
        if let Some(item) = self.state.take_queued_by_id(ui, &mut self.ids, qid) {
            self.delete_persisted_queue_id(item.id);
            self.dispatch_queued_item(ui, item);
        }
    }

    pub(crate) fn dispatch_queued_item(&mut self, ui: &mut Ui, item: QueuedMessage) {
        let full_prompt = format_prompt_with_attachments(&item.prompt, &item.attachments);
        let (choice, skip_permissions) = self.run_settings(item.provider, item.session_id.as_deref());
        self.start_background_run(
            ui,
            RunRequest {
                provider: item.provider,
                session_id: item.session_id,
                repo: item.repo,
                cwd: item.cwd,
                model: choice.model,
                effort: choice.effort,
                mode: choice.mode,
                tag: Some("hearth-queue".into()),
                prompt: full_prompt,
                skip_permissions,
                handoff_from: None,
            },
        );
    }

    pub(crate) fn handle_send_selected(&mut self, ui: &mut Ui) {
        // Its message box does not show, so nothing in it is meant to go anywhere.
        if self.state.other_talk().is_some() {
            return;
        }
        let raw_prompt = ui.field_text(self.ids.composer).trim().to_string();
        let attachments = self.state.pending_attachments.clone();
        if raw_prompt.is_empty() && attachments.is_empty() {
            self.state.toast = Some("Type a prompt or attach a file first.".into());
            self.state.refresh_banner(ui, &self.ids);
            return;
        }
        // While a run waits on a question, what is written is the answer to it.
        if attachments.is_empty() && self.state.live_ask().is_some() && !self.state.open_questions().is_empty() {
            self.handle_submit_questions(ui);
            return;
        }
        let Some(sel) = self.state.selected_session().cloned() else {
            // The session this belongs to is only just beginning: a second one is not meant.
            if self.state.shown_run().is_some_and(|r| r.kind == RunKind::NewSession) {
                self.state.toast = Some("The session is still starting. Send this in a moment.".into());
                self.state.refresh_banner(ui, &self.ids);
                return;
            }
            self.handle_new_session(ui, self.state.draft_provider);
            return;
        };
        if self.try_send_switched(ui, &sel, &raw_prompt, &attachments) {
            return;
        }
        ui.set_field_text(self.ids.composer, "");
        self.state.clear_attachments(ui, &mut self.ids);

        // Only this session's own run makes a send wait; other sessions' runs never do.
        if self.state.runs.admit(Some(&sel.id)) == Admission::Queue {
            if self.say_into_turn(ui, &sel.id, &format_prompt_with_attachments(&raw_prompt, &attachments)) {
                return;
            }
            self.persist_enqueue(
                ui,
                sel.provider,
                Some(sel.id),
                sel.repo,
                sel.cwd,
                raw_prompt,
                attachments,
            );
            self.state.toast = Some(format!(
                "{} takes no message while it works: yours goes in when this turn ends.",
                crate::ui::provider_display_short(sel.provider)
            ));
            self.state.refresh_banner(ui, &self.ids);
            return;
        }

        self.send_to(ui, &sel, format_prompt_with_attachments(&raw_prompt, &attachments));
        self.state.show_newest(ui, &mut self.ids);
    }

    /// Sends a message to a session as its next turn.
    pub(crate) fn send_to(&mut self, ui: &mut Ui, sel: &hearth_core::SessionRecord, prompt: String) {
        let sel = sel.clone();
        let (choice, skip_permissions) = self.run_settings(sel.provider, Some(&sel.id));
        self.start_background_run(
            ui,
            RunRequest {
                provider: sel.provider,
                session_id: Some(sel.id),
                repo: sel.repo,
                cwd: sel.cwd,
                model: choice.model,
                effort: choice.effort,
                mode: choice.mode,
                tag: Some("hearth-desktop".into()),
                prompt,
                skip_permissions,
                handoff_from: None,
            },
        );
    }

    /// What was sent into a turn that ended without reading it waits for the next one.
    pub(crate) fn keep_unheard(&mut self, ui: &mut Ui, session: Option<&str>, run: &ActiveRun) {
        let cwd = session.and_then(|id| self.state.snapshot.find_session(id)).and_then(|s| s.cwd.clone());
        for said in run.said.iter().filter(|s| !s.heard) {
            self.persist_enqueue(ui, run.provider, session.map(str::to_string), run.repo.clone(), cwd.clone(), said.text.clone(), Vec::new());
        }
    }

    /// Sends a message into the turn that runs in `session`, if its assistant can take one.
    fn say_into_turn(&mut self, ui: &mut Ui, session: &str, text: &str) -> bool {
        let sent = self.state.runs.say(session, text);
        if sent {
            self.state.toast = None;
            self.state.refresh_banner(ui, &self.ids);
            self.state.refresh_inspector(ui, &mut self.ids);
            self.state.show_newest(ui, &mut self.ids);
        }
        sent
    }

    pub(crate) fn handle_queue_explicit(&mut self, ui: &mut Ui) {
        if self.state.other_talk().is_some() {
            return;
        }
        // With no turn to wait for it goes now.
        let sel = self.state.selected_session().cloned();
        let Some(sel) = sel.filter(|s| self.state.runs.admit(Some(&s.id)) == Admission::Queue) else {
            return self.handle_send_selected(ui);
        };
        let raw_prompt = ui.field_text(self.ids.composer).trim().to_string();
        let attachments = self.state.pending_attachments.clone();
        if raw_prompt.is_empty() && attachments.is_empty() {
            self.state.toast = Some("Type a prompt or attach a file to queue.".into());
            self.state.refresh_banner(ui, &self.ids);
            return;
        }
        let (provider, session_id, repo, cwd) = (sel.provider, Some(sel.id), sel.repo, sel.cwd);
        ui.set_field_text(self.ids.composer, "");
        self.state.clear_attachments(ui, &mut self.ids);
        let repo_label = repo.clone();
        self.persist_enqueue(
            ui,
            provider,
            session_id,
            repo,
            cwd,
            raw_prompt,
            attachments,
        );
        self.state.toast = Some(format!("Added to queue for {} ({repo_label}).", provider.short()));
        self.state.refresh_banner(ui, &self.ids);
    }

    pub(crate) fn handle_queue_send_now(&mut self, ui: &mut Ui, qid: i64) {
        let session_busy = self
            .state
            .message_queue
            .iter()
            .find(|q| q.id == qid)
            .is_some_and(|q| self.state.runs.admit(q.session_id.as_deref()) == Admission::Queue);
        if session_busy {
            let item = self.state.message_queue.iter().find(|q| q.id == qid);
            let now = item.and_then(|q| Some((q.session_id.clone()?, format_prompt_with_attachments(&q.prompt, &q.attachments))));
            if now.is_some_and(|(session, text)| self.say_into_turn(ui, &session, &text)) {
                self.state.remove_queued(ui, &mut self.ids, qid);
                self.delete_persisted_queue_id(qid);
                return;
            }
            // Its session is running: move it to the front so it runs as soon as that session is free.
            if let Some(pos) = self.state.message_queue.iter().position(|q| q.id == qid) {
                if let Some(item) = self.state.message_queue.remove(pos) {
                    self.state.message_queue.push_front(item);
                    self.state.refresh_queue_tray(ui, &mut self.ids);
                    self.state.toast = Some("Moved to front of queue — will dispatch next.".into());
                    self.state.refresh_banner(ui, &self.ids);
                    ui.damage_all();
                }
            }
            return;
        }
        if let Some(item) = self.state.take_queued_by_id(ui, &mut self.ids, qid) {
            self.delete_persisted_queue_id(item.id);
            self.dispatch_queued_item(ui, item);
        }
    }

    pub(crate) fn handle_permission_reply(&mut self, ui: &mut Ui, approved: bool) {
        let Some(sel) = self.state.selected_session().cloned() else {
            return;
        };
        let prompt = if approved {
            "Approved — proceed with the requested action.".to_string()
        } else {
            "Denied — do not perform that action; suggest a safer alternative.".to_string()
        };
        // S2: Approve never silently turns on --dangerously-skip-permissions for the whole turn;
        // it honours the session's own RunMode (Plan never skips) and explicit Perm setting.
        let (choice, skip_permissions) = self.run_settings(sel.provider, Some(&sel.id));
        self.start_background_run(
            ui,
            RunRequest {
                provider: sel.provider,
                session_id: Some(sel.id),
                repo: sel.repo,
                cwd: sel.cwd,
                model: choice.model,
                effort: choice.effort,
                mode: choice.mode,
                tag: Some("hearth-permission".into()),
                prompt,
                skip_permissions,
                handoff_from: None,
            },
        );
    }

    /// A click on Allow, Allow for this turn or Deny. A refusal takes what is written in the composer along.
    pub(crate) fn handle_ask_click(&mut self, ui: &mut Ui, button: AskButton) {
        let reply = match button {
            AskButton::Allow => AskReply::Allow,
            AskButton::AllowForTurn => AskReply::AllowForTurn,
            AskButton::Deny => {
                let note = ui.field_text(self.ids.composer).trim().to_string();
                ui.set_field_text(self.ids.composer, "");
                AskReply::Deny(note)
            }
        };
        self.send_reply(ui, &reply);
    }

    fn send_reply(&mut self, ui: &mut Ui, reply: &AskReply) {
        if !self.state.answer_live_ask(ui, &mut self.ids, reply) {
            self.state.toast = Some("That turn has ended, so the answer was not needed.".into());
        }
        self.refresh_run_views(ui);
    }

    pub(crate) fn handle_submit_questions(&mut self, ui: &mut Ui) {
        let extra = ui.field_text(self.ids.composer).trim().to_string();
        if self.state.live_ask().is_some() {
            match self.state.live_answers(&extra) {
                Some(answers) => {
                    ui.set_field_text(self.ids.composer, "");
                    self.send_reply(ui, &AskReply::Answers(answers));
                }
                None => {
                    self.state.toast = Some("Choose an answer for each question, or write one below.".into());
                    self.state.refresh_banner(ui, &self.ids);
                }
            }
            return;
        }
        let Some(answer) = self.state.build_question_answer_prompt(&extra) else {
            self.state.toast = Some("Select at least one option (or type a note) first.".into());
            self.state.refresh_banner(ui, &self.ids);
            return;
        };
        let Some(sel) = self.state.selected_session().cloned() else {
            return;
        };
        ui.set_field_text(self.ids.composer, "");
        self.state.question_selections.clear();
        let (choice, skip_permissions) = self.run_settings(sel.provider, Some(&sel.id));
        self.start_background_run(
            ui,
            RunRequest {
                provider: sel.provider,
                session_id: Some(sel.id),
                repo: sel.repo,
                cwd: sel.cwd,
                model: choice.model,
                effort: choice.effort,
                mode: choice.mode,
                tag: Some("hearth-answer".into()),
                prompt: answer,
                skip_permissions,
                handoff_from: None,
            },
        );
    }

    /// Looks up which providers this PC can use, and offers those.
    pub(crate) fn offer_what_is_set_up(&mut self, ui: &mut Ui) {
        // A test has its made-up projects, and none of this PC's programs.
        if !cfg!(test) {
            self.state.show_set_up(ui, &self.ids, hearth_core::sign_in::set_up(&self.config));
            self.run_picker.forget();
        }
    }

    /// A new session begins with the assistant set for it, else with that of the newest one.
    pub(crate) fn start_with_the_last_used(&mut self, ui: &mut Ui) {
        self.offer_what_is_set_up(ui);
        let offered = self.state.offered_providers();
        let always = self.config.new_session_with.filter(|p| offered.contains(p));
        let newest = self.state.snapshot.all_sessions.iter().filter(|s| !s.is_subagent).max_by_key(|s| s.updated_at);
        let newest = newest.map(|s| s.provider).filter(|p| self.config.provider(*p).enabled);
        // Nothing used yet, or turned off since: the first that is set up and on, in the setup page's order.
        let first = || {
            self.state.set_up.as_ref()?;
            [Provider::Anthropic, Provider::Google].into_iter().find(|p| offered.contains(p)).or(offered.first().copied())
        };
        if let Some(provider) = always.or(newest).or_else(first) {
            self.state.draft_provider = provider;
            self.state.sync_draft_provider_ui(ui, &self.ids);
        }
    }

    /// Asks for a new session's folder in Windows' own dialog; `then_send` sends the message once there is one.
    /// Asks which folder to work in, and sends what is written once it is chosen if `then_send`.
    pub(crate) fn choose_folder(&mut self, ui: &mut Ui, then_send: bool) {
        if self.folder_rx.is_some() {
            return;
        }
        let now = self.state.draft_folder.clone();
        self.folder_box.open(ui, now.as_deref(), then_send, &self.state.palette);
    }

    pub(crate) fn on_folder_event(&mut self, ui: &mut Ui, ev: hyperpane::widgets::UiEvent) -> bool {
        let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
        match self.folder_box.handle(ui, ev, home.as_deref(), &self.state.palette) {
            FolderAnswer::Ignored => return false,
            FolderAnswer::Handled => {}
            FolderAnswer::Browse => self.browse_folder(ui, self.folder_box.then_send),
            FolderAnswer::Use(folder, then_send) => self.use_folder(ui, folder, then_send),
        }
        true
    }

    /// Windows' own dialog.
    fn browse_folder(&mut self, ui: &mut Ui, then_send: bool) {
        if self.folder_rx.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.folder_rx = Some((rx, then_send));
        if then_send {
            self.state.toast = Some("Choose the folder to work in. Your message goes then.".into());
            self.state.refresh_banner(ui, &self.ids);
        }
        // A test never opens a dialog.
        if !cfg!(test) {
            let owner = picker::front_window();
            thread::spawn(move || drop(tx.send(picker::pick_folder(owner))));
        }
    }

    pub(crate) fn drain_folder(&mut self, ui: &mut Ui) {
        let Some((rx, then_send)) = &self.folder_rx else { return };
        let (chosen, then_send) = match rx.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return,
            other => (other.ok().flatten(), *then_send),
        };
        self.folder_rx = None;
        self.state.toast = None;
        self.state.refresh_banner(ui, &self.ids);
        if let Some(folder) = chosen {
            self.use_folder(ui, folder, then_send);
        }
    }

    fn use_folder(&mut self, ui: &mut Ui, folder: PathBuf, then_send: bool) {
        if self.continue_switch_with_folder(ui, folder.clone(), then_send) {
            return;
        }
        self.state.set_repo_filter(ui, &mut self.ids, None);
        if let Some(name) = folder.file_name() {
            self.keep_project(ui, &name.to_string_lossy());
        }
        self.state.draft_folder = Some(folder);
        let own = self.state.own_worktree;
        self.state.open_new_page();
        self.state.own_worktree = own;
        self.state.refresh_inspector(ui, &mut self.ids);
        if then_send {
            self.handle_new_session(ui, self.state.draft_provider);
        } else {
            ui.focus(Some(self.ids.composer), false);
        }
    }

    pub(crate) fn spawn_file_picker(&mut self, ui: &mut Ui) {
        if self.picker_rx.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.picker_rx = Some(rx);
        self.state.toast = Some("Opening file picker…".into());
        self.state.refresh_banner(ui, &self.ids);
        let owner = picker::front_window();
        thread::spawn(move || {
            let paths = picker::pick_files_multi(owner);
            let _ = tx.send(paths);
        });
    }

    /// Attaches the clipboard's files or picture. `false` when it holds text, which the field pastes itself.
    pub(crate) fn paste_into_composer(&mut self, ui: &mut Ui) -> bool {
        use crate::paste::{read_clipboard, save, Pasted};
        match read_clipboard() {
            None => return false,
            Some(Pasted::Files(paths)) => self.state.add_attachments(ui, &mut self.ids, paths),
            Some(Pasted::Picture(picture)) => {
                let (tx, rx) = mpsc::channel();
                self.paste_rx.push(rx);
                thread::spawn(move || {
                    let _ = tx.send(save(&picture, &hearth_core::pasted_dir()));
                });
            }
        }
        true
    }

    pub(crate) fn drain_pasted(&mut self, ui: &mut Ui) {
        let mut done = Vec::new();
        self.paste_rx.retain(|rx| match rx.try_recv() {
            Ok(saved) => {
                done.push(saved);
                false
            }
            Err(e) => e == mpsc::TryRecvError::Empty,
        });
        for saved in done {
            match saved {
                Ok(path) => self.state.add_attachments(ui, &mut self.ids, vec![path]),
                Err(e) => {
                    self.state.toast = Some(format!("The picture was not pasted: {e}."));
                    self.state.refresh_banner(ui, &self.ids);
                }
            }
        }
    }

    pub(crate) fn drain_picker(&mut self, ui: &mut Ui) {
        self.drain_folder(ui);
        self.drain_terminal(ui);
        self.drain_ending(ui);
        let mut received = None;
        if let Some(rx) = &self.picker_rx {
            if let Ok(paths) = rx.try_recv() {
                received = Some(paths);
            }
        }
        if let Some(paths) = received {
            self.picker_rx = None;
            if !paths.is_empty() {
                let n = paths.len();
                self.state.add_attachments(ui, &mut self.ids, paths);
                self.state.toast = Some(format!(
                    "Attached {n} file{} to prompt.",
                    if n == 1 { "" } else { "s" }
                ));
            } else {
                self.state.toast = None;
            }
            self.state.refresh_banner(ui, &self.ids);
        }
    }

    /// Whether this hand-off may start now. It is asked about first when `ask` says so, or when the receiver has nothing
    /// left for `model`; the same hand-off again within 6 seconds is the yes.
    pub(crate) fn may_hand_off(&mut self, ui: &mut Ui, from: &SessionRecord, to: Provider, model: Option<&str>, ask: bool) -> bool {
        let now = chrono::Utc::now();
        let counting = hearth_core::counting_windows(&self.state.snapshot.quota, |p| model.filter(|_| p == to).map(String::from), now);
        let spent = hearth_core::used_up(&counting, to).map(|b| hearth_core::used_up_words(b, now));
        let armed = self.handoff_armed.take();
        if !ask && spent.is_none() {
            return true;
        }
        if armed.is_some_and(|(at, id, p)| at.elapsed() <= std::time::Duration::from_secs(6) && id == from.id && p == to) {
            return true;
        }
        self.handoff_armed = Some((Instant::now(), from.id.clone(), to));
        self.state.toast = Some(match spent {
            Some(why) => format!("{}: {why}. Hand off again within 6s to do it anyway.", crate::ui::provider_display_name(to)),
            None => format!(
                "Hand off {} to {}? Click Handoff / press Ctrl+H again within 6s to confirm, or type an instruction.",
                from.short_id(),
                to.short()
            ),
        });
        self.state.refresh_banner(ui, &self.ids);
        false
    }

    pub(crate) fn handle_handoff(&mut self, ui: &mut Ui) {
        let Some(sel) = self.state.selected_session().cloned() else {
            self.state.toast = Some("Select a session to hand off to the other provider.".into());
            self.state.refresh_banner(ui, &self.ids);
            return;
        };
        let instruction = ui.field_text(self.ids.composer).trim().to_string();
        let target_provider = sel.provider.other();
        let (choice, skip_permissions) = self.run_settings(target_provider, None);
        // U7: with an empty composer a stray Ctrl+H or button click never launches an unprompted paid turn on the
        // other provider.
        if !self.may_hand_off(ui, &sel, target_provider, choice.model.as_deref(), instruction.is_empty()) {
            return;
        }
        let note = if instruction.is_empty() {
            "Continue from the source session's latest output in this repository."
        } else {
            &instruction
        };
        let mut prompt = build_handoff_prompt(&sel, note);
        // The cached probe: probing here would block the click on a TCP connect.
        if let Some(hint) = hearth_core::lore_handoff_hint(&sel.repo, &self.state.diagnostics.lore_status) {
            prompt.push_str("\n\n");
            prompt.push_str(&hint);
        }
        let handoff_from = format!("{}:{}", sel.provider.cli_name(), sel.short_id());
        ui.set_field_text(self.ids.composer, "");
        self.start_background_run(
            ui,
            RunRequest {
                provider: target_provider,
                session_id: None,
                repo: sel.repo,
                cwd: sel.cwd,
                model: choice.model,
                effort: choice.effort,
                mode: choice.mode,
                tag: Some("handoff".into()),
                prompt,
                skip_permissions,
                handoff_from: Some(handoff_from),
            },
        );
    }

    /// Shows another provider's models in the open model list; nothing is picked yet.
    pub(crate) fn look_at_provider(&mut self, ui: &mut Ui, i: usize) {
        let Some(provider) = self.run_picker.offered(i) else { return };
        self.model_lists.want(provider, &self.config);
        let listed = self.model_lists.models(provider).to_vec();
        let choice = self.run_choices.shown_for(self.db.as_ref(), &self.config, &crate::run_choices::PickerTarget::NewSession(provider), None, &listed);
        let defaults = crate::run_choices::RunChoices::defaults(&self.config, provider);
        let (items, chosen) = self.run_picker.look_at(provider, choice, &defaults, &listed);
        self.state.pickers.show_items(ui, i, items, chosen);
    }

    /// A model of another provider was picked: the new session (or next turn of the open one) is that provider's.
    pub(crate) fn pick_provider(&mut self, ui: &mut Ui, item: usize) {
        let Some((provider, choice)) = self.run_picker.picked_there(item) else { return };
        if self.state.selected_session().is_some() {
            self.pick_provider_for_session(ui, provider, choice);
            return;
        }
        // A draft is only kept in memory: nothing to fail.
        let _ = self.run_choices.edited(None, &crate::run_choices::PickerTarget::NewSession(provider), choice, None);
        self.state.draft_provider = provider;
        self.state.sync_draft_provider_ui(ui, &self.ids);
        self.state.refresh_inspector(ui, &mut self.ids);
        self.run_picker.forget();
        self.sync_run_picker(ui);
        ui.focus(Some(self.ids.composer), false);
        ui.damage_all();
    }

    /// The lists the providers sent since the last tick take the place of the last ones, in an open list too.
    pub(crate) fn show_arrived_models(&mut self, ui: &mut Ui, listed: &[Provider]) {
        self.offer_models_in_settings(ui, false);
        let looked = self.state.pickers.shown_owner();
        let shown = self.run_picker.target().is_some_and(|t| listed.contains(&t.provider()));
        if shown {
            self.run_picker.forget();
            self.sync_run_picker(ui);
            if let (Some(_), Some(trigger)) = (looked, self.run_picker.trigger()) {
                self.state.pickers.open(ui, trigger);
            }
        }
        if let Some(i) = looked.filter(|i| shown || self.run_picker.offered(*i).is_some_and(|p| listed.contains(&p))) {
            self.look_at_provider(ui, i);
        }
    }

    /// An empty page for a new session, in the project of the one that is open.
    pub(crate) fn draft_session(&mut self, ui: &mut Ui) {
        if self.state.view != ViewMode::Focus {
            self.state.switch_view(ui, &mut self.ids, ViewMode::Focus);
        }
        if self.state.selected_repo.is_none() {
            if let Some((_, Some(dir))) = self.state.selected_session().map(|_| self.state.active_repo_for_new_session()) {
                self.state.draft_folder = Some(dir);
            }
        }
        self.state.open_new_page();
        self.state.keep_drafts(ui, &mut self.ids);
        if ui.field_text(self.ids.composer).trim().is_empty() {
            if let Some(unsent) = self.state.unsent.take() {
                ui.set_field_text(self.ids.composer, &unsent);
            }
        }
        self.state.refresh_inspector(ui, &mut self.ids);
        self.state.refresh_aux_pane(ui, &mut self.ids);
        self.state.refresh_sidebar_threads(ui, &mut self.ids);
        self.state.refresh_topbar_breadcrumb(ui, &self.ids);
        // An assistant may have been installed since, and be the one this session is for.
        self.offer_what_is_set_up(ui);
        self.run_picker.forget();
        self.sync_run_picker(ui);
        ui.focus(Some(self.ids.composer), false);
        ui.damage_all();
    }

    pub(crate) fn handle_new_session(&mut self, ui: &mut Ui, provider: Provider) {
        // The message box is out of sight, and may hold what was written for another session.
        if self.state.other_talk().is_some() || self.is_making(ui) {
            return;
        }
        if let Some(req) = self.new_session_request(ui, provider) {
            self.start_background_run(ui, req);
        }
    }

    /// What Send on a new session starts, taken out of its form. `None` when something is missing, and the form says
    /// what, or when its worktree is made first.
    pub(crate) fn new_session_request(&mut self, ui: &mut Ui, provider: Provider) -> Option<RunRequest> {
        self.state.draft_provider = provider;
        self.state.sync_draft_provider_ui(ui, &self.ids);
        let raw_prompt = ui.field_text(self.ids.composer).trim().to_string();
        let attachments = self.state.pending_attachments.clone();
        if raw_prompt.is_empty() && attachments.is_empty() {
            self.state.toast = Some(format!(
                "Type an opening prompt to start a new {} session.",
                provider.label()
            ));
            self.state.refresh_banner(ui, &self.ids);
            ui.focus(Some(self.ids.composer), true);
            return None;
        }
        // An assistant works in a folder: with none it would work in Hearth's own.
        if self.state.needs_folder() {
            self.choose_folder(ui, true);
            return None;
        }
        let prompt = format_prompt_with_attachments(&raw_prompt, &attachments);
        let own = self.state.in_own_worktree();
        let (repo, cwd) = self.state.active_repo_for_new_session();
        let (choice, skip_permissions) = self.run_settings(provider, None);
        let request = RunRequest {
            provider,
            session_id: None,
            repo,
            cwd,
            model: choice.model,
            effort: choice.effort,
            mode: choice.mode,
            tag: Some(if own { "hearth-worktree" } else { "hearth-new" }.into()),
            prompt,
            skip_permissions,
            handoff_from: None,
        };
        if let Some(root) = self.wants_worktree_of() {
            self.make_places(ui, vec![request], root);
            return None;
        }
        // Its own page, whatever session was open.
        self.state.open_new_page();
        ui.set_field_text(self.ids.composer, "");
        self.state.clear_attachments(ui, &mut self.ids);
        Some(request)
    }

    pub(crate) fn handle_open_terminal(&mut self, ui: &mut Ui) {
        let Some(sel) = self.state.selected_session().cloned() else {
            self.state.toast = Some("Select a session to open in a terminal.".into());
            self.state.refresh_banner(ui, &self.ids);
            return;
        };
        self.open_terminal_for_session(ui, &sel);
    }

    /// Opens `session` in a terminal and tells what came of it, now or once the program that waits for its next message
    /// has left.
    pub(super) fn open_terminal_for_session(&mut self, ui: &mut Ui, session: &SessionRecord) {
        self.state.toast = Some(if has_seat(&self.base_paths, &session.id) {
            // The program that waits for the next message may take seconds to leave, and the window must not stand still.
            let (tx, rx) = mpsc::channel();
            let (paths, session) = (self.base_paths.clone(), session.clone());
            thread::spawn(move || {
                leave_session(&paths, &session.id);
                let _ = tx.send(open_terminal(&session));
            });
            TERMINAL.with_borrow_mut(|opening| *opening = Some(rx));
            "Opening a terminal\u{2026}".into()
        } else {
            open_terminal(session)
        });
        self.state.refresh_banner(ui, &self.ids);
    }

    fn drain_terminal(&mut self, ui: &mut Ui) {
        let opened = TERMINAL.with_borrow_mut(|opening| {
            let said = opening.as_ref()?.try_recv();
            if !matches!(said, Err(mpsc::TryRecvError::Empty)) {
                *opening = None;
            }
            said.ok()
        });
        if let Some(said) = opened {
            self.state.toast = Some(said);
            self.state.refresh_banner(ui, &self.ids);
        }
    }

    pub(crate) fn handle_add_claim(&mut self, ui: &mut Ui) {
        let repo = ui.field_text(self.ids.claim_repo_field).trim().to_string();
        let area = ui.field_text(self.ids.claim_area_field).trim().to_string();
        let purpose = ui.field_text(self.ids.claim_purpose_field).trim().to_string();
        if repo.is_empty() || area.is_empty() {
            ui.set_invalid(self.ids.claim_repo_field, repo.is_empty());
            ui.set_invalid(self.ids.claim_area_field, area.is_empty());
            self.state.toast = Some("Enter both Repo and Area to add a claim.".into());
            self.state.refresh_banner(ui, &self.ids);
            return;
        }
        ui.set_invalid(self.ids.claim_repo_field, false);
        ui.set_invalid(self.ids.claim_area_field, false);
        let provider = Provider::ALL
            .get(self.state.pickers.selected(self.ids.claim_provider_choice))
            .copied()
            .unwrap_or(Provider::Google);
        let sid = self.state.selected_session_id.clone();
        match self.ledger.add_claim(&repo, &area, provider, sid, &purpose) {
            Ok((claim, overlaps)) => {
                ui.set_field_text(self.ids.claim_area_field, "");
                ui.set_field_text(self.ids.claim_purpose_field, "");
                self.state.toast = if overlaps.is_empty() {
                    Some(format!("Added claim {} on {}/{}.", claim.id, claim.repo, claim.area))
                } else {
                    Some(format!(
                        "Added claim {} — WARNING: {} overlap(s) detected!",
                        claim.id,
                        overlaps.len()
                    ))
                };
                self.refresh_ledger_only(ui);
            }
            Err(e) => {
                self.state.toast = Some(format!("Failed to add claim: {e}"));
                self.state.refresh_banner(ui, &self.ids);
            }
        }
    }

    pub(crate) fn handle_release_claim(&mut self, ui: &mut Ui, claim_id: &str) {
        match self.ledger.remove_claim(claim_id) {
            Ok(true) => {
                self.state.toast = Some(format!("Released claim {claim_id}."));
                self.refresh_ledger_only(ui);
            }
            Ok(false) => {
                self.state.toast = Some(format!("Claim {claim_id} already released."));
                self.refresh_ledger_only(ui);
            }
            Err(e) => {
                self.state.toast = Some(format!("Release failed: {e}"));
                self.state.refresh_banner(ui, &self.ids);
            }
        }
    }

    pub(crate) fn handle_acquire_lock(&mut self, ui: &mut Ui) {
        let repo_raw = ui.field_text(self.ids.lock_repo_field).trim().to_string();
        let repo = if repo_raw.is_empty() {
            self.state.active_repo_for_new_session().0
        } else {
            repo_raw
        };
        let cmd_raw = ui.field_text(self.ids.lock_cmd_field).trim().to_string();
        let cmd = if cmd_raw.is_empty() {
            "manual build".to_string()
        } else {
            cmd_raw
        };
        match self
            .ledger
            .acquire_build_lock("hearth-desktop", None, &repo, &cmd, 0)
        {
            Ok(_) => {
                self.state.toast = Some(format!("Acquired manual build lock for {repo} ({cmd})."));
                self.refresh_ledger_only(ui);
            }
            Err(existing) => {
                self.state.toast = Some(format!(
                    "Lock already held by {} on {} ({}).",
                    existing.holder, existing.repo, existing.command
                ));
                self.refresh_ledger_only(ui);
            }
        }
    }

    pub(crate) fn handle_release_lock(&mut self, ui: &mut Ui) {
        match self.ledger.release_build_lock() {
            Ok(true) => {
                self.state.toast = Some("Released global build lock.".into());
                self.refresh_ledger_only(ui);
            }
            Ok(false) => {
                self.state.toast = Some("Global build lock is already free.".into());
                self.refresh_ledger_only(ui);
            }
            Err(e) => {
                self.state.toast = Some(format!("Failed to release lock: {e}"));
                self.state.refresh_banner(ui, &self.ids);
            }
        }
    }

    /// Fast local-only refresh of claims, overlaps, and build lock right after a mutation.
    pub(crate) fn refresh_ledger_only(&mut self, ui: &mut Ui) {
        let claims = self.ledger.list_claims();
        let overlaps = hearth_core::detect_overlaps(&claims);
        let build_lock =
            hearth_core::serve::effective_build_lock(&self.paths, self.ledger.read_build_lock());
        self.state.snapshot.claims = claims;
        self.state.snapshot.overlaps = overlaps;
        self.state.snapshot.build_lock = build_lock;
        if let Some(ref anvil) = self.state.anvil_status {
            crate::serve_follow::overlay_anvil_status(&mut self.state.snapshot, anvil);
        }
        self.state.refresh_banner(ui, &self.ids);
        self.state.refresh_kpis(ui, &self.ids);
        self.state.refresh_running_chip(ui, &self.ids);
        match self.state.view {
            ViewMode::Claims => self.state.refresh_claims_view(ui, &mut self.ids),
            ViewMode::Focus => self.state.refresh_aux_pane(ui, &mut self.ids),
            _ => {}
        }
    }
}
