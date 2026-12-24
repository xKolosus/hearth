//! The window opens on the conversation that was open last.

use super::HearthApp;
use crate::ui::{Ids, RelayUiState};
use hearth_core::HearthPaths;
use hyperpane::widgets::Ui;
use std::path::PathBuf;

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

impl HearthApp {
    /// Notes which conversation is open; writes only when it is another one.
    pub(crate) fn remember_open(&mut self) {
        let open = &self.state.selected_session_id;
        if open.is_some() && *open != self.remembered {
            self.remembered.clone_from(open);
            let _ = std::fs::write(file(&self.base_paths), open.as_deref().unwrap_or_default());
        }
    }
}
