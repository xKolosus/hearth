//! The project picker's side of the window: what it lists, when it opens, and where the choice is kept.

use super::{save_config_guarded, HearthApp};
use crate::project_picker::{Outcome, Place, Project};
use crate::ui::ViewMode;
use hearth_core::config::resolve_binary;
use hyperpane::widgets::{Ui, UiEvent};
use std::collections::HashSet;

impl HearthApp {
    /// Every project with a session. Counted in the index, as the lists hold only recent sessions; without an index,
    /// from what the lists hold.
    pub(crate) fn project_list(&self) -> Vec<Project> {
        if let Some(rows) = self.db.as_ref().and_then(|db| db.project_rows().ok()) {
            let other = |name: &str| self.state.is_other(name);
            return rows.into_iter().map(|r| Project { other: other(&r.name), name: r.name, sessions: r.sessions, last: r.last }).collect();
        }
        let mut list: Vec<Project> = Vec::new();
        for s in self.state.snapshot.all_sessions.iter().filter(|s| !s.is_subagent) {
            match list.iter_mut().find(|q| q.name == s.repo) {
                Some(q) => {
                    q.sessions += 1;
                    q.last = q.last.max(s.updated_at);
                }
                None => list.push(Project { other: self.state.is_other(&s.repo), name: s.repo.clone(), sessions: 1, last: s.updated_at }),
            }
        }
        list.sort_by_key(|q| std::cmp::Reverse(q.last));
        list
    }

    /// Where sessions are read from, for the screen that found none.
    fn session_places(&self) -> Vec<Place> {
        let short = |path: &std::path::Path| {
            let home = self.base_paths.claude_projects_dir.parent().and_then(|p| p.parent());
            match home.and_then(|h| path.strip_prefix(h).ok()) {
                Some(rest) => format!("~/{}", rest.to_string_lossy().replace('\\', "/")),
                None => path.to_string_lossy().into_owned(),
            }
        };
        let agy = self.base_paths.agy_brain_dir.parent().unwrap_or(&self.base_paths.agy_brain_dir);
        let opencode = self.base_paths.opencode_db_path();
        let has = |binary: &str| resolve_binary(binary).is_some();
        vec![
            Place { tool: "Claude Code", folder: short(&self.base_paths.claude_projects_dir), installed: has(&self.config.anthropic.binary_path) },
            Place { tool: "Antigravity", folder: short(agy), installed: has(&self.config.google.binary_path) },
            Place { tool: "OpenCode", folder: short(opencode.parent().unwrap_or(&opencode)), installed: has(&self.config.opencode.binary_path) },
        ]
    }

    /// The first start: the picker in place of the workspace, until the person opens Hearth.
    pub(crate) fn open_first_projects(&mut self, ui: &mut Ui) {
        self.show_workspace(ui, false);
        let places = self.session_places();
        let host = ui.root;
        self.projects.open_first(ui, host, places);
        let known = self.project_list();
        if !known.is_empty() {
            self.projects.found(ui, known);
        }
    }

    pub(crate) fn open_projects(&mut self, ui: &mut Ui) {
        let list = self.project_list();
        self.projects.open_edit(ui, list, &self.state.hidden_projects);
    }

    /// The private marks, from Settings.
    pub(crate) fn open_private_projects(&mut self, ui: &mut Ui) {
        let folders = self.project_folders();
        let listed: Vec<_> = self.project_list().into_iter().filter(|q| folders.contains_key(&q.name)).collect();
        if listed.is_empty() {
            self.state.toast = Some("Hearth has found no project yet. Start a session first.".into());
            return self.state.refresh_banner(ui, &self.ids);
        }
        let private = |name: &str| self.config.is_private_folder(&folders[name]);
        let off = listed.iter().filter(|q| !private(&q.name)).map(|q| q.name.to_lowercase()).collect();
        self.projects.open_private(ui, listed, &off);
    }

    fn keep_private_projects(&mut self, ui: &mut Ui, off: &[String]) {
        let folders = self.project_folders().into_iter();
        let list: Vec<_> = folders.map(|(name, path)| hearth_core::gateway::Ticked { on: !off.contains(&name.to_lowercase()), name, path }).collect();
        // One without a line in the list was not asked about.
        let asked: HashSet<String> = self.project_list().into_iter().map(|q| q.name).collect();
        let list: Vec<_> = list.into_iter().filter(|t| asked.contains(&t.name)).collect();
        let private = list.iter().filter(|t| t.on).count();
        let said = match save_config_guarded(&self.base_paths, |cfg| cfg.set_private_projects(&list)) {
            Ok((cfg, _)) => {
                self.state.config.machine = cfg.machine.clone();
                self.config.machine = cfg.machine;
                format!("{} private now.", match private { 0 => "No project is".into(), 1 => "1 project is".into(), n => format!("{n} projects are") })
            }
            Err(e) => format!("Your choice was not saved: {e}"),
        };
        self.state.toast = Some(said);
        self.state.refresh_banner(ui, &self.ids);
    }

    /// Fresh lists arrived: the first start's screen counts again.
    pub(crate) fn refresh_first_projects(&mut self, ui: &mut Ui) {
        if self.projects.is_first(ui) {
            let list = self.project_list();
            self.projects.found(ui, list);
        }
    }

    /// Leaves the first start's screen with every project shown (a notification opened a session, say).
    pub(crate) fn leave_projects(&mut self, ui: &mut Ui) {
        if self.projects.is_first(ui) {
            self.projects.close(ui);
            self.finish_projects(ui, Outcome::Done(Vec::new()));
        } else if self.projects.is_open(ui) {
            self.projects.close(ui);
        }
    }

    /// Asks for a project's picture. The dialog waits for the person, and the file is read: both on a thread.
    pub(crate) fn choose_project_icon(&mut self, repo: &str) {
        if self.icon_rx.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.icon_rx = Some((rx, repo.to_string()));
        // A test never opens a dialog.
        if !cfg!(test) {
            let owner = crate::picker::front_window();
            std::thread::spawn(move || {
                let chosen = crate::picker::pick_image(owner).map(|path| (crate::project_icons::can_show(&path), path));
                drop(tx.send(chosen));
            });
        }
    }

    /// Takes in the picture that was chosen, and what was read for the list.
    pub(crate) fn drain_project_icons(&mut self, ui: &mut Ui) {
        self.state.drain_sidebar(ui, &mut self.ids);
        let Some((rx, repo)) = &self.icon_rx else { return };
        let (chosen, repo) = match rx.try_recv() {
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            other => (other.ok().flatten(), repo.clone()),
        };
        self.icon_rx = None;
        match chosen {
            Some((true, path)) => self.save_project_icon(ui, &repo, Some(&path)),
            Some((false, _)) => {
                self.state.toast = Some("Hearth cannot show that picture. Choose a PNG, JPEG, ICO or simple SVG file on this PC.".into());
                self.state.refresh_banner(ui, &self.ids);
            }
            None => {}
        }
    }

    pub(crate) fn save_project_icon(&mut self, ui: &mut Ui, repo: &str, image: Option<&std::path::Path>) {
        match save_config_guarded(&self.base_paths, |cfg| cfg.set_project_icon(repo, image)) {
            Ok(_) => {
                self.config.set_project_icon(repo, image);
                self.state.set_project_icon(ui, &mut self.ids, repo, image);
            }
            Err(e) => {
                self.state.toast = Some(format!("The project's picture was not saved: {e}"));
                self.state.refresh_banner(ui, &self.ids);
            }
        }
    }

    /// Takes an event if it is the picker's.
    pub(crate) fn on_projects_event(&mut self, ui: &mut Ui, ev: UiEvent) -> bool {
        let outcome = self.projects.handle(ui, ev);
        self.finish_projects(ui, outcome)
    }

    /// Carries out what the picker decided; false when the key or event was not its own.
    pub(crate) fn finish_projects(&mut self, ui: &mut Ui, outcome: Outcome) -> bool {
        match outcome {
            Outcome::Ignored => return false,
            Outcome::Handled => {}
            Outcome::Phone { off, adding } => self.keep_phone_projects(ui, &off, adding),
            Outcome::Private { off } => self.keep_private_projects(ui, &off),
            Outcome::LookAgain => self.spawn_snapshot_refresh(),
            Outcome::Done(hidden) => {
                self.show_workspace(ui, true);
                self.save_hidden_projects(ui, hidden);
            }
            Outcome::StartSession => {
                self.show_workspace(ui, true);
                self.save_hidden_projects(ui, Vec::new());
                self.state.open_new_page();
                self.state.switch_view(ui, &mut self.ids, ViewMode::Focus);
                ui.focus(Some(self.ids.composer), false);
            }
        }
        true
    }

    /// Hides one project, from its menu in the sidebar.
    pub(crate) fn hide_project(&mut self, ui: &mut Ui, name: &str) {
        let mut hidden: Vec<String> = self.state.hidden_projects.iter().cloned().collect();
        hidden.push(name.to_lowercase());
        if self.save_hidden_projects(ui, hidden) {
            self.state.toast = Some(format!("{name} is hidden. Choose, at the bottom of the sidebar, brings it back."));
            self.state.refresh_banner(ui, &self.ids);
        }
    }

    /// Saves the choice and shows it. A config file Hearth cannot read is never written over: then nothing changes.
    /// A folder the person chose is one of their projects: listed, with Git or without, and no longer hidden.
    pub(crate) fn keep_project(&mut self, ui: &mut Ui, name: &str) {
        let same = |n: &String| n.eq_ignore_ascii_case(name);
        if !self.config.kept_projects.iter().any(same) {
            // Not saved, it is listed until Hearth closes.
            let _ = save_config_guarded(&self.base_paths, |cfg| cfg.kept_projects.push(name.to_string()));
            self.config.kept_projects.push(name.to_string());
            self.state.config.kept_projects.push(name.to_string());
        }
        if self.state.is_hidden_project(name) {
            let hidden = self.state.hidden_projects.iter().filter(|n| !same(n)).cloned().collect();
            self.save_hidden_projects(ui, hidden);
        }
    }

    fn save_hidden_projects(&mut self, ui: &mut Ui, mut hidden: Vec<String>) -> bool {
        hidden.sort_unstable();
        hidden.dedup();
        match save_config_guarded(&self.base_paths, |cfg| cfg.hidden_projects = hidden.clone()) {
            Ok(_) => {
                self.config.hidden_projects = hidden.clone();
                self.state.config.hidden_projects = hidden.clone();
                let hidden: HashSet<String> = hidden.into_iter().collect();
                self.state.set_hidden_projects(ui, &mut self.ids, hidden);
                true
            }
            Err(e) => {
                self.state.toast = Some(format!("Could not save which projects to show: {e}"));
                self.state.refresh_banner(ui, &self.ids);
                false
            }
        }
    }
}
