//! The window opens on the conversation that was open last.

use super::HearthApp;
use crate::ui::{Ids, RelayUiState};
use crate::runs::RunKey;
use hearth_core::{HearthPaths, Provider};
use hyperpane::widgets::Ui;
use std::path::PathBuf;

/// Stands in the file while the page of a new session shows its first answer: the session has no id yet.
const NEW: &str = "new";

/// A new session's first answer that goes on: its run, its assistant and its folder.
pub(super) type FirstAnswer = (RunKey, Provider, Option<PathBuf>);

fn file(paths: &HearthPaths) -> PathBuf {
    paths.hearth_state_dir.join("last-session.txt")
}

/// Opens it, if it is still in the list.
pub(crate) fn open_last(paths: &HearthPaths, ui: &mut Ui, ids: &mut Ids, state: &mut RelayUiState) {
    let Ok(id) = std::fs::read_to_string(file(paths)) else { return };
    let listed = state.snapshot.find_session(id.trim()).is_some_and(|s| !s.archived && !state.is_hidden_project(&s.repo));
    if listed {
        state.open_session_in_focus(ui, ids, id.trim().to_string());
    }
}

fn unread_file(paths: &HearthPaths) -> PathBuf {
    paths.hearth_state_dir.join("unread.txt")
}

/// The answers nobody had opened when the window closed: a line each, its session and a "?" when it ends with a question.
pub(crate) fn load_unread(paths: &HearthPaths, state: &mut RelayUiState) {
    let Ok(text) = std::fs::read_to_string(unread_file(paths)) else { return };
    let lines = text.lines().take(500).filter_map(|l| l.split_whitespace().next().map(|id| (id.to_string(), l.ends_with('?'))));
    state.finished_unseen.extend(lines);
}

impl HearthApp {
    /// Keeps which answers nobody has opened, for the next window; writes only when that changed.
    pub(crate) fn remember_unread(&mut self) {
        if self.unread_kept == self.state.finished_unseen {
            return;
        }
        self.unread_kept.clone_from(&self.state.finished_unseen);
        let lines: Vec<String> = self.unread_kept.iter().map(|(id, asks)| format!("{id}{}", if *asks { " ?" } else { "" })).collect();
        let _ = std::fs::write(unread_file(&self.base_paths), lines.join("\n"));
    }

    /// The page of a new session, if that was open last and its first answer still goes on.
    pub(super) fn open_first_answer(&mut self, ui: &mut Ui, (key, provider, folder): FirstAnswer) {
        if std::fs::read_to_string(file(&self.base_paths)).ok().as_deref() != Some(NEW) {
            return;
        }
        (self.state.draft_provider, self.state.draft_folder) = (provider, folder);
        self.state.open_new_page();
        self.state.runs.page = Some(key);
        self.state.keep_drafts(ui, &mut self.ids);
        self.state.refresh_aux_pane(ui, &mut self.ids);
        self.state.refresh_sidebar_threads(ui, &mut self.ids);
        self.state.refresh_topbar_breadcrumb(ui, &self.ids);
        self.sync_run_picker(ui);
    }

    /// Notes which conversation is open; writes only when it is another one.
    pub(crate) fn remember_open(&mut self) {
        let first_answer = || self.state.runs.shown_for(None).map(|_| NEW.to_string());
        let open = self.state.selected_session_id.clone().or_else(first_answer);
        if open.is_some() && open != self.remembered {
            self.remembered.clone_from(&open);
            let _ = std::fs::write(file(&self.base_paths), open.as_deref().unwrap_or_default());
        }
    }
}
