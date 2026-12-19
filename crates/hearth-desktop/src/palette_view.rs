//! The command palette's state as plain data: the query, the commands it matches and the chosen row. The search
//! is the keymap's own (`hearth_core::keymap::palette`); only commands the desktop can run are listed.

use crate::command_dispatch::{available, desktop_key};
use crate::stop_key::key_hint;
use hearth_core::keymap::{palette, Command, Scope};

/// One command as the palette lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteRow {
    pub command: Command,
    pub label: &'static str,
    /// Its key as help writes it ("Ctrl+K"), or empty when no key runs it on the desktop.
    pub key: String,
}

/// Which way Up and Down move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Up,
    Down,
}

#[derive(Debug, Default)]
pub struct PaletteView {
    query: String,
    rows: Vec<PaletteRow>,
    selected: Option<usize>,
}

impl PaletteView {
    /// Lists what `query` matches, best first, and chooses the first.
    pub fn search(&mut self, query: &str) {
        self.query = query.to_string();
        self.rows = rows_for(query);
        self.selected = (!self.rows.is_empty()).then_some(0);
    }

    pub fn rows(&self) -> &[PaletteRow] {
        &self.rows
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    /// Moves the choice, wrapping at either end as palettes do.
    pub fn step(&mut self, step: Step) {
        let n = self.rows.len();
        if n == 0 {
            return;
        }
        self.selected = Some(match (self.selected, step) {
            (None, Step::Down) => 0,
            (None, Step::Up) => n - 1,
            (Some(i), Step::Down) => (i + 1) % n,
            (Some(i), Step::Up) => (i + n - 1) % n,
        });
    }

    /// Chooses a row (a click on it).
    pub fn select(&mut self, index: Option<usize>) {
        self.selected = index.filter(|i| *i < self.rows.len());
    }

    /// The command Enter would run.
    pub fn chosen(&self) -> Option<Command> {
        self.selected.and_then(|i| self.rows.get(i)).map(|row| row.command)
    }

    /// What the palette says when nothing matches.
    pub fn notice(&self) -> Option<String> {
        self.rows.is_empty().then(|| format!("No command matches \u{201c}{}\u{201d}.", self.query.trim()))
    }
}

/// The desktop's commands matching `query`. The palette leaves itself out: it is already open.
pub fn rows_for(query: &str) -> Vec<PaletteRow> {
    palette(query, Scope::Desktop)
        .into_iter()
        .filter(|bnd| bnd.command != Command::Palette && available(bnd.command))
        .map(|bnd| PaletteRow {
            command: bnd.command,
            label: bnd.label,
            key: desktop_key(bnd.command).map(key_hint).unwrap_or_default(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commands(view: &PaletteView) -> Vec<Command> {
        view.rows().iter().map(|r| r.command).collect()
    }

    #[test]
    fn an_empty_query_lists_every_desktop_command_but_itself() {
        let mut view = PaletteView::default();
        view.search("");
        let all = commands(&view);
        assert!(all.contains(&Command::StopRun) && all.contains(&Command::ShowDiff));
        assert!(!all.contains(&Command::Palette), "the palette is already open");
        assert!(all.contains(&Command::NewWorktree));
        assert!(all.iter().all(|c| available(*c)));
        assert_eq!(view.selected(), Some(0));
        assert_eq!(view.notice(), None);
    }

    #[test]
    fn rows_show_their_label_and_working_key() {
        let rows = rows_for("stop");
        assert_eq!(rows[0].command, Command::StopRun);
        assert_eq!(rows[0].label, "Stop the running turn");
        assert_eq!(rows[0].key, "Ctrl+Shift+X");
        assert_eq!(rows_for("changes")[0].key, "D");
        let claude = rows_for("send claude");
        assert_eq!(claude[0].command, Command::TargetClaude);
        assert_eq!(claude[0].key, "", "2 does not send from a typed key on the desktop");
    }

    #[test]
    fn up_and_down_move_and_wrap() {
        let mut view = PaletteView::default();
        view.search("session");
        let n = view.rows().len();
        assert!(n >= 2, "several commands mention sessions");
        view.step(Step::Up);
        assert_eq!(view.selected(), Some(n - 1), "up from the first wraps to the last");
        view.step(Step::Down);
        assert_eq!(view.selected(), Some(0));
        view.step(Step::Down);
        assert_eq!(view.chosen(), Some(view.rows()[1].command));
        view.select(Some(n + 4));
        assert_eq!(view.chosen(), None, "a row that is not there is not chosen");
    }

    #[test]
    fn nothing_matching_is_said_and_runs_nothing() {
        let mut view = PaletteView::default();
        view.search("zzz");
        assert!(view.rows().is_empty());
        assert_eq!(view.chosen(), None);
        view.step(Step::Down);
        assert_eq!(view.selected(), None);
        assert_eq!(view.notice().as_deref(), Some("No command matches \u{201c}zzz\u{201d}."));
        view.search("worktree");
        assert_eq!(view.rows().len(), 1);
        assert_eq!(view.rows()[0].command, Command::NewWorktree);
        assert_eq!(view.rows()[0].key, "Ctrl+Shift+N");
    }
}
