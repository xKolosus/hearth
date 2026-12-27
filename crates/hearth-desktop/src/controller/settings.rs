//! Settings: a change is saved as it is made and in force at once. There is no Save button.

use super::{save_config_guarded, HearthApp};
use crate::ui::{checked_setting, read_setting, set_entries, usual_setting, write_setting, RoleAct, SetKey, SetPart, SetVal};
use hearth_core::route::{Route, RoleEntry};
use hearth_core::serve::AnvilSettings;
use hearth_core::updates::Version;
use hearth_core::{db::HearthDb, split_effort, with_effort, HearthConfig, Provider};
use hyperpane::widgets::{Ui, UiEvent};
use std::collections::HashSet;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

/// Windows' entry that starts Hearth: read, and set.
#[derive(Clone, Copy)]
pub(crate) struct StartUp {
    pub is: fn() -> bool,
    pub set: fn(bool) -> Result<bool, String>,
}

impl StartUp {
    /// The entry itself; a test's window has one of its own.
    pub fn of_windows() -> StartUp {
        #[cfg(all(windows, not(test)))]
        return StartUp { is: hearth_core::os::startup::is_enabled, set: hearth_core::os::startup::set };
        #[cfg(any(not(windows), test))]
        StartUp { is: || false, set: |_| Err("not on this system".into()) }
    }
}

/// The look for a newer Hearth: on a thread of its own, and only while the person has it on.
pub(crate) struct UpdateWatch {
    /// Knows by itself whether GitHub is asked again or the last answer still counts.
    look: fn(&HearthConfig, &Path) -> Option<Version>,
    answer: Option<Receiver<Option<Version>>>,
    looked: Option<Instant>,
}

/// GitHub is asked once a day; this is how soon a window that stays open notices that the day is over.
const LOOK_FOR_UPDATE_EVERY: Duration = Duration::from_secs(60 * 60);

impl Default for UpdateWatch {
    /// A test's window never uses the network.
    fn default() -> Self {
        #[cfg(not(test))]
        let look = |cfg: &HearthConfig, state_dir: &Path| hearth_core::updates::check_if_due(cfg, state_dir, env!("CARGO_PKG_VERSION"));
        #[cfg(test)]
        let look = |_: &HearthConfig, _: &Path| None;
        UpdateWatch { look, answer: None, looked: None }
    }
}

/// The assistants whose models Settings offers.
const WITH_MODELS: [Provider; 2] = [Provider::Anthropic, Provider::Google];

/// Puts in force, on this thread, what every view looks up as it draws.
pub(crate) fn look_as_set(config: &HearthConfig) {
    crate::theme::set_shows_used(config.show_used);
    hearth_core::model::set_archive_after_days(config.archive_after_days);
}

impl HearthApp {
    /// Takes an event if it is Settings' own. Lists are handled by [`Self::on_setting_picked`].
    pub(crate) fn on_settings_event(&mut self, ui: &mut Ui, ev: &UiEvent) -> bool {
        let id = match *ev {
            UiEvent::Clicked(id) | UiEvent::Changed(id) | UiEvent::Submit(id) | UiEvent::Cancel(id) => id,
            _ => return false,
        };
        let set = &self.ids.set;
        let of_opt = set.opts.iter().find(|o| o.control == id).map(|o| o.key);
        match *ev {
            UiEvent::Changed(_) if id == set.search => self.state.search_settings(ui, &self.ids),
            UiEvent::Cancel(_) if id == set.search => self.state.open_settings_page(ui, &self.ids, self.state.settings.page),
            UiEvent::Submit(_) if id == set.search => {}
            // A field is saved with Enter or on leaving it, not at every letter.
            UiEvent::Changed(_) => match of_opt {
                Some(key) if matches!(read_setting(key, &self.config), SetVal::Text(_)) => self.state.settings.typed = Some(key),
                Some(key) => self.save_setting(ui, key),
                None => return false,
            },
            UiEvent::Submit(_) => {
                let Some(key) = of_opt else { return false };
                self.state.settings.typed = None;
                self.save_setting(ui, key);
            }
            UiEvent::Cancel(_) => {
                let Some(key) = of_opt else { return false };
                self.state.settings.typed = None;
                self.state.show_setting(ui, &self.ids, key);
            }
            _ => return self.on_settings_click(ui, id),
        }
        true
    }

    fn on_settings_click(&mut self, ui: &mut Ui, id: hyperpane::widgets::Id) -> bool {
        let set = &self.ids.set;
        let asked = std::mem::take(&mut self.state.settings.reset_asked);
        if asked && id != set.reset {
            self.state.ask_reset(ui, &self.ids, false);
        }
        if let Some(page) = set.pages.iter().find(|p| p.nav == id).map(|p| p.page) {
            self.state.open_settings_page(ui, &self.ids, page);
        } else if let Some(key) = set.opts.iter().find(|o| o.back == id).map(|o| o.key) {
            self.state.settings.typed = None;
            self.put_setting(ui, key, usual_setting(key));
        } else if let Some((key, side)) = set.opts.iter().find_map(|o| Some((o.key, o.sides?.iter().position(|s| *s == id)?))) {
            self.put_setting(ui, key, SetVal::Pick(side));
        } else if let Some(provider) = set.assistants.iter().find(|a| a.head == id).map(|a| a.provider) {
            self.state.fold_assistant(ui, &self.ids, provider);
        } else if let Some((provider, install)) = set.assistants.iter().find(|a| a.fix == id || a.sign_in == Some(id)).map(|a| (a.provider, ui.nodes[id].text() == "Install")) {
            if install {
                self.open_setup(ui);
            } else {
                let said = self.sign_in(provider, self.config.clone());
                self.say(ui, said.map_or_else(|e| format!("The sign-in did not start: {e}"), str::to_string));
            }
        } else if let Some((role, entries, to)) = self.state.role_pressed(&self.ids, id) {
            self.put_role(ui, &role, entries);
            // The keyboard goes along with the model that moved.
            if let Some((place, act)) = to {
                let row = self.ids.set.roles.rows.iter().find(|r| r.role == role && r.place == place);
                ui.focus(row.map(|r| match act { RoleAct::Up => r.up, RoleAct::Down => r.down, RoleAct::Remove => r.remove }), false);
            }
        } else if set.roles.cards.iter().any(|c| c.add == id) {
            self.add_to_role(ui, id);
        } else if id == set.check {
            self.spawn_diagnostics_probe(ui, self.config.clone(), true);
        } else if id == set.setup {
            self.open_setup(ui);
        } else if id == set.projects {
            self.open_projects(ui);
        } else if id == set.private {
            self.open_private_projects(ui);
        } else if id == set.mcp_link {
            self.spawn_mcp_registration(ui, self.config.clone());
        } else if id == set.update_page {
            let page = self.state.settings.update.map(hearth_core::updates::release_url);
            if let Some(Err(e)) = page.map(|url| crate::platform_os::open_in_browser(&url)) {
                self.say(ui, e);
            }
        } else if id == set.open_folder {
            if let Err(e) = crate::platform_os::open_folder_in_explorer(&self.paths.hearth_state_dir) {
                self.say(ui, e);
            }
        } else if id == set.reset {
            if asked {
                self.reset_settings(ui);
            }
            self.state.ask_reset(ui, &self.ids, !asked);
        } else if let Some(provider) = set.key_buttons.iter().find(|(b, _)| *b == id).map(|(_, p)| *p) {
            self.open_setup_for_key(ui, provider);
        } else {
            return false;
        }
        true
    }

    /// A row of a list was chosen: true when the list is a setting's.
    pub(crate) fn on_setting_picked(&mut self, ui: &mut Ui, trigger: hyperpane::widgets::Id) -> bool {
        let key = self.ids.set.opts.iter().find(|o| o.control == trigger).map(|o| o.key);
        if let Some(key) = key {
            self.save_setting(ui, key);
        }
        key.is_some()
    }

    /// Shows who does what, once the models or the settings have changed.
    pub(crate) fn show_roles(&mut self, ui: &mut Ui) {
        self.state.show_roles(ui, &mut self.ids, &self.model_lists);
    }

    fn put_role(&mut self, ui: &mut Ui, role: &str, entries: Vec<RoleEntry>) {
        let written = |cfg: &HearthConfig| cfg.routes.entries_for(role, None).map(<[RoleEntry]>::to_vec);
        let shown = written(&self.config);
        let mut other = false;
        self.change_config(ui, &[], |cfg| {
            // `entries` was made from the list on screen: over another one it would undo what somebody wrote since.
            other = written(cfg) != shown;
            if !other {
                set_entries(&mut cfg.routes, role, entries);
            }
        });
        if other {
            self.say(ui, "Not changed: this list was changed outside this window. It is up to date now: make your change again.".into());
        }
        self.show_roles(ui);
    }

    /// One more model for a kind of work, with its list open to choose another.
    fn add_to_role(&mut self, ui: &mut Ui, add: hyperpane::widgets::Id) {
        let Some((role, entries)) = self.state.role_added(&self.ids, add, &self.model_lists) else {
            return self.say(ui, "No assistant has listed its models yet. Set one up first, under Assistants.".into());
        };
        self.put_role(ui, &role, entries);
        if let Some(model) = self.ids.set.roles.rows.iter().rfind(|r| r.role == role).and_then(|r| r.model) {
            self.state.pickers.open(ui, model);
        }
    }

    /// Another provider's models are looked at in a list of "Who Does What": true when it is one of those lists.
    pub(crate) fn look_at_role(&mut self, ui: &mut Ui, trigger: hyperpane::widgets::Id, owner: usize) -> bool {
        let looked = self.state.look_at_role_provider(ui, &self.ids, trigger, owner, &self.model_lists);
        if let Some(provider) = looked {
            self.model_lists.want(provider, &self.config);
            // Read from the disk just now.
            self.state.look_at_role_provider(ui, &self.ids, trigger, owner, &self.model_lists);
        }
        looked.is_some()
    }

    /// A choice in "Who Does What", `item` of another provider's models or in the list's own: true when it was there.
    pub(crate) fn on_role_picked(&mut self, ui: &mut Ui, trigger: hyperpane::widgets::Id, item: Option<usize>) -> bool {
        let ours = self.ids.set.roles.rows.iter().any(|r| [r.model, r.effort, r.keep].contains(&Some(trigger)));
        if let Some((role, entries)) = self.state.role_picked(&self.ids, trigger, item, &self.model_lists) {
            self.put_role(ui, &role, entries);
        }
        ours
    }

    /// Saves the field that was typed in once the keyboard is somewhere else. Called after every event.
    pub(crate) fn save_typed_setting(&mut self, ui: &mut Ui) {
        if let Some(key) = self.state.settings.typed {
            if ui.focused != Some(self.ids.set.opt(key).control) {
                self.state.settings.typed = None;
                self.save_setting(ui, key);
            }
        }
    }

    fn save_setting(&mut self, ui: &mut Ui, key: SetKey) {
        let val = self.state.setting_in_control(ui, &self.ids, key);
        self.put_setting(ui, key, val);
    }

    fn put_setting(&mut self, ui: &mut Ui, key: SetKey, val: SetVal) {
        if let (SetKey::Zoom, SetVal::Pick(level)) = (key, &val) {
            return self.set_ui_zoom(ui, crate::theme::ZOOM_LEVELS.get(*level).copied().unwrap_or(1.0));
        }
        if let (SetKey::StartUp, &SetVal::On(on)) = (key, &val) {
            match (self.start_up.set)(on) {
                Ok(now) => self.state.settings.starts_up = now,
                Err(why) => self.say(ui, format!("Windows did not change it: {why}")),
            }
            return self.state.show_setting(ui, &self.ids, key);
        }
        if let (SetKey::ShortFirst, &SetVal::On(on)) = (key, &val) {
            match AnvilSettings::set_backfill(&self.base_paths, on) {
                Ok(now) => self.state.settings.short_first = now,
                Err(why) => self.say(ui, format!("Not saved: {why}")),
            }
            return self.state.show_setting(ui, &self.ids, key);
        }
        if let Some((model, _)) = split_effort(&self.config.google.default_model).filter(|_| key == SetKey::Of(Provider::Google, SetPart::Effort)) {
            // The level is part of the model's name: the same model at the other level.
            let mut with = self.config.clone();
            write_setting(key, &mut with, val);
            return match with_effort(self.model_lists.models(Provider::Google), model, Some(&with.google.default_effort)) {
                Some(id) => self.put_setting(ui, SetKey::Of(Provider::Google, SetPart::Model), SetVal::Text(id)),
                None => {
                    self.say(ui, "Not changed: Antigravity has not listed this model's levels. Choose the model again.".into());
                    self.state.show_setting(ui, &self.ids, key);
                }
            };
        }
        let val = match checked_setting(key, val) {
            Ok(val) => val,
            Err(why) => {
                self.say(ui, format!("Not saved: {why}."));
                return self.state.show_setting(ui, &self.ids, key);
            }
        };
        if val != read_setting(key, &self.config) {
            self.change_config(ui, &[key], |cfg| write_setting(key, cfg, val));
        }
        self.state.show_setting(ui, &self.ids, key);
        if key == SetKey::Of(Provider::Google, SetPart::Model) {
            self.state.show_setting(ui, &self.ids, SetKey::Of(Provider::Google, SetPart::Effort));
        }
    }

    /// Puts every setting back to the usual, except where the person's own things are.
    pub(crate) fn reset_settings(&mut self, ui: &mut Ui) {
        let keys: Vec<SetKey> = self.ids.set.opts.iter().map(|o| o.key).filter(|k| !k.is_theirs()).collect();
        self.state.settings.typed = None;
        self.change_config(ui, &keys, |cfg| {
            keys.iter().for_each(|&key| write_setting(key, cfg, usual_setting(key)));
            cfg.routes.roles = HearthConfig::default().routes.roles;
        });
        self.show_roles(ui);
        if self.state.settings.short_first {
            self.put_setting(ui, SetKey::ShortFirst, usual_setting(SetKey::ShortFirst));
        }
        self.set_ui_zoom(ui, self.config.ui_zoom);
        self.state.populate_settings_form(ui, &self.ids);
        if self.state.config_parse_error.is_none() {
            self.say(ui, "Every setting is as usual again.".into());
        }
    }

    /// Writes a change to the file and puts it in force. A file that cannot be read is left alone, and said.
    fn change_config(&mut self, ui: &mut Ui, keys: &[SetKey], change: impl FnOnce(&mut HearthConfig)) {
        let (saved, path) = match save_config_guarded(&self.base_paths, change) {
            Ok(done) => done,
            Err(err) => {
                self.state.set_config_parse_error(ui, &self.ids, Some(err));
                return self.say(ui, "Not saved: the settings file cannot be read.".into());
            }
        };
        self.state.set_config_parse_error(ui, &self.ids, None);
        self.state.diagnostics.config_path = path;
        self.state.diagnostics.config_exists = true;
        self.put_in_force(ui, saved, keys);
        self.state.refresh_settings_diagnostics(ui, &self.ids);
        self.state.refresh_platforms(ui, &mut self.ids);
    }

    /// Makes `config` the one in force: `keys` were set, and whatever else is other than before was changed in the file
    /// by something else.
    pub(crate) fn put_in_force(&mut self, ui: &mut Ui, config: HearthConfig, keys: &[SetKey]) {
        let all = self.ids.set.opts.iter().map(|o| o.key);
        let keys: Vec<SetKey> = all.filter(|k| keys.contains(k) || read_setting(*k, &config) != read_setting(*k, &self.config)).collect();
        self.config = config.clone();
        self.state.config = config;
        let hidden: HashSet<String> = self.config.hidden_projects.iter().map(|n| n.to_lowercase()).collect();
        if hidden != self.state.hidden_projects {
            self.state.set_hidden_projects(ui, &mut self.ids, hidden);
        }
        for key in &keys {
            if let SetKey::Of(provider, SetPart::Model | SetPart::Effort) = *key {
                self.run_choices.follow_defaults(&self.config, provider);
            }
        }
        let is = |f: fn(&SetKey) -> bool| keys.iter().any(f);
        if is(|k| matches!(k, SetKey::Of(..))) {
            // Sessions without a choice of their own follow these.
            self.run_picker.forget();
            self.state.sync_perm_mode_button(ui, &self.ids);
        }
        if is(|k| matches!(k, SetKey::ShowAs | SetKey::ArchiveAfter)) {
            look_as_set(&self.config);
            self.state.sync_all(ui, &mut self.ids);
            // More of the older sessions are read, or fewer.
            self.spawn_snapshot_refresh();
        }
        if is(|k| matches!(k, SetKey::Zoom)) {
            self.chosen_zoom = crate::theme::clamp_zoom(self.config.ui_zoom);
        }
        if is(|k| matches!(k, SetKey::TextSize | SetKey::Zoom)) {
            self.apply_zoom(ui);
        }
        if is(|k| matches!(k, SetKey::SidePanel)) && self.state.show_aux_pane != self.config.show_aux_pane_by_default {
            self.state.toggle_aux_pane(ui, &self.ids);
        }
        if is(|k| matches!(k, SetKey::LookEvery)) {
            self.fallback_poll_ticks = self.config.poll_interval_secs.clamp(5, 60) as u32;
        }
        if is(|k| matches!(k, SetKey::CheckUpdates)) {
            // Turned on, the next tick looks; turned off, nothing is said any more.
            self.updates.looked = None;
            if !self.config.check_updates {
                self.state.show_update(ui, &self.ids, None);
            }
        }
        let places = is(|k| matches!(k, SetKey::ProjectFolders | SetKey::KeysFolder));
        if places {
            self.paths = self.config.apply_to_paths(&self.base_paths);
            self.state.tasks_paths = Some(self.paths.clone());
            self.ledger = hearth_core::Ledger::new(self.paths.clone());
            self.db = HearthDb::open(&self.paths).ok();
            self.spawn_snapshot_refresh();
        }
        if places || is(|k| matches!(k, SetKey::Of(_, SetPart::On | SetPart::Program) | SetKey::WezTerm)) {
            self.spawn_diagnostics_probe(ui, self.config.clone(), false);
        }
        // Which plans show, their numbers and their colours go by the settings.
        self.state.refresh_kpis(ui, &self.ids);
    }

    /// Takes in what the look for a newer Hearth found, and starts the next one when it is time. Called every second.
    pub(crate) fn watch_updates(&mut self, ui: &mut Ui) {
        if let Some(answer) = &self.updates.answer {
            let found = match answer.try_recv() {
                Err(TryRecvError::Empty) => return,
                Ok(found) => found,
                Err(TryRecvError::Disconnected) => None,
            };
            self.updates.answer = None;
            // It may have been turned off in the meantime.
            if self.config.check_updates {
                self.state.show_update(ui, &self.ids, found);
            }
        }
        if !self.config.check_updates || self.updates.looked.is_some_and(|at| at.elapsed() < LOOK_FOR_UPDATE_EVERY) {
            return;
        }
        self.updates.looked = Some(Instant::now());
        let (tx, rx) = mpsc::channel();
        self.updates.answer = Some(rx);
        let (look, cfg, state_dir) = (self.updates.look, self.config.clone(), self.base_paths.hearth_state_dir.clone());
        std::thread::spawn(move || {
            let _ = tx.send(look(&cfg, &state_dir));
        });
    }

    /// The two settings that are not in Hearth's file: the tray's menu changes one too, and Anvil has the other.
    pub(crate) fn ask_outside_config(&mut self, ui: &mut Ui) {
        self.state.settings.starts_up = (self.start_up.is)();
        self.state.settings.short_first = AnvilSettings::load(&self.base_paths).backfill;
        self.state.show_setting(ui, &self.ids, SetKey::StartUp);
        self.state.show_setting(ui, &self.ids, SetKey::ShortFirst);
    }

    /// Asks the assistants for their models, for the lists in Settings.
    pub(crate) fn offer_models_in_settings(&mut self, ui: &mut Ui, ask: bool) {
        for provider in WITH_MODELS.into_iter().filter(|p| self.config.provider(*p).enabled) {
            if ask {
                self.model_lists.want(provider, &self.config);
            }
            self.state.offer_models(ui, &self.ids, provider, self.model_lists.models(provider));
        }
        if ask {
            let named = self.config.routes.roles.iter().flat_map(|l| &l.entries).filter_map(|e| Route::parse(&e.route)?.provider());
            for provider in named.collect::<HashSet<_>>() {
                if self.config.provider(provider).enabled {
                    self.model_lists.want(provider, &self.config);
                }
            }
        }
        self.show_roles(ui);
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{test_app, TempStateDir};
    use super::*;
    use crate::ui::tests_fixtures::{multi_repo_snapshot, sample_diagnostics};
    use crate::ui::{SetPage, ViewMode};
    use hearth_core::ModelOption;

    fn in_settings(tmp: &TempStateDir) -> (Ui, HearthApp) {
        let (mut ui, mut app) = test_app(tmp, multi_repo_snapshot(), 1420.0, 860.0);
        app.state.apply_diagnostics(&mut ui, &app.ids, sample_diagnostics());
        app.state.switch_view(&mut ui, &mut app.ids, ViewMode::Settings);
        (ui, app)
    }

    fn on_disk(tmp: &TempStateDir) -> HearthConfig {
        HearthConfig::load_strict(&tmp.paths).unwrap()
    }

    /// The titles of the rows on screen.
    fn rows(ui: &Ui, app: &HearthApp) -> Vec<String> {
        let shown = |mut id: hyperpane::widgets::Id| loop {
            if !ui.nodes[id].visible {
                return false;
            }
            match ui.nodes[id].parent {
                Some(up) if up != app.ids.view_settings => id = up,
                _ => return true,
            }
        };
        let name = |o: &crate::ui::OptIds| ui.name(o.control).unwrap_or_default().to_string();
        app.ids.set.opts.iter().filter(|o| shown(o.control)).map(name).collect()
    }

    #[test]
    fn a_change_is_saved_at_once_and_alone() {
        let tmp = TempStateDir::new("set-once");
        let (mut ui, mut app) = in_settings(&tmp);
        // Something else wrote to the file since.
        save_config_guarded(&tmp.paths, |cfg| cfg.poll_interval_secs = 10).unwrap();
        let switch = app.ids.set.opt(SetKey::CheckWebsites).control;
        ui.set_toggle(switch, false);
        assert!(app.on_settings_event(&mut ui, &UiEvent::Changed(switch)));
        assert!(!on_disk(&tmp).check_websites && !app.config.check_websites);
        assert_eq!(on_disk(&tmp).poll_interval_secs, 10, "what others wrote stays");

        let ask = app.ids.set.opt(SetKey::Of(Provider::OpenCode, SetPart::Ask)).sides.unwrap();
        assert!(app.on_settings_event(&mut ui, &UiEvent::Clicked(ask[1])));
        assert!(on_disk(&tmp).opencode.skip_permissions_headless);
        assert!(app.on_settings_event(&mut ui, &UiEvent::Clicked(ask[0])));
        assert!(!on_disk(&tmp).opencode.skip_permissions_headless);
    }

    #[test]
    fn a_list_shows_the_way_back_once_it_is_not_the_usual() {
        let tmp = TempStateDir::new("set-back");
        let (mut ui, mut app) = in_settings(&tmp);
        let (list, back) = (app.ids.set.opt(SetKey::NightStarts).control, app.ids.set.opt(SetKey::NightStarts).back);
        assert!(!ui.nodes[back].visible);
        app.state.pickers.set_selected(&mut ui, list, 46);
        assert!(app.on_setting_picked(&mut ui, list));
        assert_eq!(on_disk(&tmp).anvil_night_window, "23:00-08:00");
        assert!(ui.nodes[back].visible);
        // A night as long as the day is not kept, and the list goes back to what is.
        app.state.pickers.set_selected(&mut ui, list, 16);
        app.on_setting_picked(&mut ui, list);
        assert_eq!((on_disk(&tmp).anvil_night_window.as_str(), app.state.pickers.selected(list)), ("23:00-08:00", 46));
        assert!(app.on_settings_event(&mut ui, &UiEvent::Clicked(back)));
        assert_eq!(on_disk(&tmp).anvil_night_window, HearthConfig::default().anvil_night_window);
        assert!(!ui.nodes[back].visible);
    }

    #[test]
    fn a_field_is_saved_on_leaving_it_and_not_before() {
        let tmp = TempStateDir::new("set-field");
        let (mut ui, mut app) = in_settings(&tmp);
        let field = app.ids.set.opt(SetKey::PcName).control;
        let kind = |ui: &mut Ui, app: &mut HearthApp, text: &str| {
            ui.focus(Some(field), false);
            ui.set_field_text(field, text);
            assert!(app.on_settings_event(ui, &UiEvent::Changed(field)));
            app.save_typed_setting(ui);
        };
        kind(&mut ui, &mut app, "Desk");
        assert_eq!(on_disk(&tmp).machine.name, None, "still being typed");
        ui.focus(None, false);
        app.save_typed_setting(&mut ui);
        assert_eq!(on_disk(&tmp).machine.name.as_deref(), Some("Desk"));
        // Esc leaves it as it was.
        kind(&mut ui, &mut app, "Desk of an");
        assert!(app.on_settings_event(&mut ui, &UiEvent::Cancel(field)));
        ui.focus(None, false);
        app.save_typed_setting(&mut ui);
        assert_eq!((ui.field_text(field), on_disk(&tmp).machine.name.as_deref()), ("Desk", Some("Desk")));
        // Emptied, a program is found by its usual name again.
        let program = app.ids.set.opt(SetKey::Of(Provider::Anthropic, SetPart::Program)).control;
        for (typed, kept) in [("D:/mine/claude.exe", "D:/mine/claude.exe".to_string()), ("  ", HearthConfig::default().anthropic.binary_path)] {
            ui.set_field_text(program, typed);
            assert!(app.on_settings_event(&mut ui, &UiEvent::Submit(program)));
            assert_eq!(on_disk(&tmp).anthropic.binary_path, kept);
        }
    }

    #[test]
    fn the_search_finds_a_setting_in_whichever_section_it_is() {
        let tmp = TempStateDir::new("set-search");
        let (mut ui, mut app) = in_settings(&tmp);
        assert_eq!(rows(&ui, &app), ["Zoom", "Conversation Text", "Start with Windows", "Open On", "Show the Panel on the Right", "Start New Sessions With", "Send Messages With", "Archive a Session After", "Stay Awake While Agents Work", "Keep Claude Ready"]);
        let tools = app.ids.set.pages.iter().find(|p| p.page == SetPage::Assistants).unwrap().nav;
        assert!(app.on_settings_event(&mut ui, &UiEvent::Clicked(tools)));
        assert!(rows(&ui, &app).contains(&"Claude: Model".to_string()));
        assert!(!rows(&ui, &app).contains(&"Antigravity: Model".to_string()), "its card is folded");
        let head = app.ids.set.assistant(Provider::Google).head;
        assert!(app.on_settings_event(&mut ui, &UiEvent::Clicked(head)));
        assert!(rows(&ui, &app).contains(&"Antigravity: Model".to_string()));

        app.run_command(&mut ui, hearth_core::keymap::Command::Search);
        let search = app.ids.set.search;
        assert_eq!(ui.focused, Some(search));
        let look = |ui: &mut Ui, app: &mut HearthApp, words: &str| {
            ui.set_field_text(search, words);
            assert!(app.on_settings_event(ui, &UiEvent::Changed(search)));
            rows(ui, app)
        };
        assert_eq!(look(&mut ui, &mut app, "night"), ["Long Jobs Wait for the Night", "Night Starts", "Night Ends"]);
        assert_eq!(look(&mut ui, &mut app, "opencode program"), ["OpenCode: Use it in Hearth", "OpenCode: Program"], "found on a folded card, under its name");
        assert!(look(&mut ui, &mut app, "wifi").is_empty() && !ui.nodes[app.ids.set.nothing].visible, "the phones are found as one");
        assert!(look(&mut ui, &mut app, "zebra").is_empty() && ui.nodes[app.ids.set.nothing].visible);
        assert!(app.on_settings_event(&mut ui, &UiEvent::Cancel(search)));
        assert!(rows(&ui, &app).contains(&"Claude: Model".to_string()) && !ui.nodes[app.ids.set.nothing].visible, "back to the section that was open");
    }

    #[test]
    fn the_models_are_the_ones_each_assistant_lists() {
        let tmp = TempStateDir::new("set-models");
        let (mut ui, mut app) = in_settings(&tmp);
        app.model_lists.set(Provider::Anthropic, vec![ModelOption::new("default", "Default"), ModelOption::new("opus", "Opus 9"), ModelOption::new("sonnet", "Sonnet 9")]);
        app.offer_models_in_settings(&mut ui, false);
        let list = app.ids.set.opt(SetKey::Of(Provider::Anthropic, SetPart::Model)).control;
        let at = app.state.pickers.items(list).iter().position(|i| i.label.contains("Sonnet 9")).expect("it is offered");
        app.state.pickers.set_selected(&mut ui, list, at);
        assert!(app.on_setting_picked(&mut ui, list));
        assert_eq!(on_disk(&tmp).anthropic.default_model, "sonnet");
        assert_eq!(app.state.pickers.selected(list), at);
    }

    #[test]
    fn antigravitys_effort_changes_the_level_its_model_runs_at() {
        let tmp = TempStateDir::new("set-agy-effort");
        let (mut ui, mut app) = in_settings(&tmp);
        with_role_models(&mut ui, &mut app);
        let (model, effort) = (SetKey::Of(Provider::Google, SetPart::Model), SetKey::Of(Provider::Google, SetPart::Effort));
        app.put_setting(&mut ui, model, SetVal::Text("gemini-9-neon-low".into()));
        let shown = |app: &HearthApp| app.state.pickers.selected(app.ids.set.opt(effort).control);
        assert_eq!((on_disk(&tmp).google.default_effort.as_str(), shown(&app)), ("low", 0), "the model names its level");
        app.put_setting(&mut ui, effort, SetVal::Pick(2));
        let now = on_disk(&tmp).google;
        assert_eq!((now.default_model.as_str(), now.default_effort.as_str(), shown(&app)), ("gemini-9-neon-high", "high", 2));
    }

    #[test]
    fn new_defaults_are_followed_by_the_next_session_though_another_was_picked() {
        let tmp = TempStateDir::new("set-draft");
        let (mut ui, mut app) = in_settings(&tmp);
        with_role_models(&mut ui, &mut app);
        let target = crate::run_choices::PickerTarget::NewSession(Provider::Anthropic);
        let next = |app: &HearthApp| app.run_choices.shown_for(None, &app.config, &target, None, &[]).model;
        let mut picked = crate::run_choices::RunChoices::defaults(&app.config, Provider::Anthropic);
        picked.model = Some("opus".into());
        app.run_choices.edited(None, &target, picked, None).unwrap();
        assert_eq!(next(&app).as_deref(), Some("opus"));
        app.put_setting(&mut ui, SetKey::Of(Provider::Anthropic, SetPart::Model), SetVal::Text("sonnet".into()));
        assert_eq!(next(&app).as_deref(), Some("sonnet"));
    }

    #[test]
    fn what_something_else_wrote_shows_on_opening_settings_and_is_not_undone() {
        let tmp = TempStateDir::new("set-outside");
        let (mut ui, mut app) = in_settings(&tmp);
        with_role_models(&mut ui, &mut app);
        app.put_setting(&mut ui, SetKey::SidePanel, SetVal::On(true));
        assert!(app.state.show_aux_pane);
        save_config_guarded(&tmp.paths, |cfg| cfg.show_aux_pane_by_default = false).unwrap();
        app.read_config_again(&mut ui);
        assert!(!ui.toggle_on(app.ids.set.opt(SetKey::SidePanel).control) && !app.state.show_aux_pane, "shown, and in force");

        // A list of "Who Does What" that was changed while this one was on screen.
        save_config_guarded(&tmp.paths, |cfg| {
            let mut entries = cfg.routes.entries_for("deep", None).unwrap().to_vec();
            entries.truncate(1);
            set_entries(&mut cfg.routes, "deep", entries);
        })
        .unwrap();
        let down = app.ids.set.roles.rows.iter().find(|r| r.role == "deep" && r.place == 0).unwrap().down;
        assert!(app.on_settings_event(&mut ui, &UiEvent::Clicked(down)));
        assert_eq!(written(&tmp, "deep"), ["fable claude-plan"], "theirs stays");
        assert_eq!(app.ids.set.roles.rows.iter().filter(|r| r.role == "deep").count(), 1, "and is shown");
        assert!(app.state.toast.as_deref().unwrap().starts_with("Not changed: this list"));
    }

    #[test]
    fn everything_goes_back_to_the_usual_when_asked_twice() {
        let tmp = TempStateDir::new("set-reset");
        let (mut ui, mut app) = in_settings(&tmp);
        app.put_setting(&mut ui, SetKey::SidePanel, SetVal::On(false));
        app.put_setting(&mut ui, SetKey::ProjectFolders, SetVal::Text("D:/work; D:/play".into()));
        app.put_setting(&mut ui, SetKey::Zoom, SetVal::Pick(3));
        assert_eq!(on_disk(&tmp).ui_zoom, crate::theme::ZOOM_LEVELS[3]);
        let (reset, check) = (app.ids.set.reset, app.ids.set.pages[0].nav);
        for id in [reset, check, reset] {
            assert!(app.on_settings_event(&mut ui, &UiEvent::Clicked(id)));
        }
        assert!(!on_disk(&tmp).show_aux_pane_by_default, "another press in between forgets the first");
        assert!(app.on_settings_event(&mut ui, &UiEvent::Clicked(reset)));
        let now = on_disk(&tmp);
        assert!(now.show_aux_pane_by_default && now.ui_zoom == 1.0);
        assert_eq!(now.code_roots, ["D:/work", "D:/play"], "where the projects are is the person's own");
        assert_eq!(ui.nodes[reset].text(), "Reset\u{2026}");
        crate::theme::set_zoom(1.0);
    }

    #[test]
    fn a_file_that_cannot_be_read_is_left_alone() {
        let tmp = TempStateDir::new("set-broken");
        let (mut ui, mut app) = in_settings(&tmp);
        let file = HearthConfig::config_path(&tmp.paths);
        std::fs::write(&file, "{ not json").unwrap();
        let switch = app.ids.set.opt(SetKey::ReadLimits).control;
        ui.set_toggle(switch, false);
        assert!(app.on_settings_event(&mut ui, &UiEvent::Changed(switch)));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{ not json");
        assert!(ui.toggle_on(switch), "the switch says what is so");
        assert!(ui.nodes[app.ids.set.error_banner].visible);
    }

    #[test]
    fn a_newer_hearth_is_looked_for_only_while_that_is_on() {
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        static LOOKS: AtomicUsize = AtomicUsize::new(0);
        let tmp = TempStateDir::new("set-updates");
        let (mut ui, mut app) = in_settings(&tmp);
        app.updates.look = |cfg, _| {
            assert!(cfg.check_updates);
            LOOKS.fetch_add(1, SeqCst);
            Some((999, 0, 1))
        };
        let answered = |ui: &mut Ui, app: &mut HearthApp| {
            for _ in 0..1000 {
                app.watch_updates(ui);
                if app.updates.answer.is_none() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("no answer");
        };
        app.watch_updates(&mut ui);
        assert!(app.updates.answer.is_none() && LOOKS.load(SeqCst) == 0, "off until the person turns it on");
        let row = app.ids.set.update_row;
        app.state.open_settings_page(&mut ui, &app.ids, SetPage::About);
        assert!(!ui.nodes[row].visible);

        app.put_setting(&mut ui, SetKey::CheckUpdates, SetVal::On(true));
        assert!(on_disk(&tmp).check_updates);
        answered(&mut ui, &mut app);
        assert!(ui.nodes[row].visible);
        assert!(ui.nodes[app.ids.set.update_words].text().starts_with("Hearth 999.0.1."));
        app.watch_updates(&mut ui);
        assert!(app.updates.answer.is_none() && LOOKS.load(SeqCst) == 1, "not again within the hour");

        app.put_setting(&mut ui, SetKey::CheckUpdates, SetVal::On(false));
        assert!(!ui.nodes[row].visible);
        // Turned off while the answer is on its way: it is not shown.
        app.put_setting(&mut ui, SetKey::CheckUpdates, SetVal::On(true));
        app.watch_updates(&mut ui);
        app.put_setting(&mut ui, SetKey::CheckUpdates, SetVal::On(false));
        answered(&mut ui, &mut app);
        assert!(!ui.nodes[row].visible && app.state.settings.update.is_none());
    }

    #[test]
    fn how_many_claudes_wait_is_chosen_from_a_list() {
        let tmp = TempStateDir::new("set-warm");
        let (mut ui, mut app) = in_settings(&tmp);
        let (list, back) = (app.ids.set.opt(SetKey::WarmSessions).control, app.ids.set.opt(SetKey::WarmSessions).back);
        assert_eq!((app.state.pickers.selected(list), ui.nodes[back].visible), (1, false));
        for pick in [0, 2] {
            app.state.pickers.set_selected(&mut ui, list, pick);
            assert!(app.on_setting_picked(&mut ui, list));
            assert_eq!((usize::from(on_disk(&tmp).warm_sessions), ui.nodes[back].visible), (pick, true));
        }
    }

    #[test]
    fn starting_with_windows_shows_what_windows_says() {
        use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
        static ENTRY: AtomicBool = AtomicBool::new(true);
        let tmp = TempStateDir::new("set-startup");
        let (mut ui, mut app) = in_settings(&tmp);
        app.start_up = StartUp {
            is: || ENTRY.load(SeqCst),
            set: |on| {
                ENTRY.store(on, SeqCst);
                Ok(on)
            },
        };
        let switch = app.ids.set.opt(SetKey::StartUp).control;
        app.ask_outside_config(&mut ui);
        assert!(ui.toggle_on(switch));
        ui.set_toggle(switch, false);
        assert!(app.on_settings_event(&mut ui, &UiEvent::Changed(switch)));
        assert!(!ENTRY.load(SeqCst));
        app.reset_settings(&mut ui);
        assert!(!ENTRY.load(SeqCst) && !ui.toggle_on(switch), "resetting Hearth leaves Windows' entry");
        app.start_up.set = |_| Err("no".into());
        ui.set_toggle(switch, true);
        app.on_settings_event(&mut ui, &UiEvent::Changed(switch));
        assert!(!ui.toggle_on(switch), "refused, the switch goes back");
    }

    #[test]
    fn what_a_new_session_starts_with_and_what_sends_can_be_set() {
        let tmp = TempStateDir::new("set-new");
        let (mut ui, mut app) = in_settings(&tmp);
        let hint = |ui: &Ui, id: hyperpane::widgets::Id| match &ui.nodes[id].kind {
            hyperpane::widgets::Kind::Field(f) => f.placeholder.as_ref().unwrap().text.clone(),
            _ => unreachable!(),
        };
        assert!(hint(&ui, app.ids.composer).ends_with("(Enter to send)"));
        app.put_setting(&mut ui, SetKey::EnterSends, SetVal::Pick(1));
        assert!(on_disk(&tmp).ctrl_enter_sends);
        assert!(hint(&ui, app.ids.composer).ends_with("(Ctrl+Enter to send)") && hint(&ui, app.ids.chat.field).ends_with("(Ctrl+Enter to send)"));

        app.state.set_up = Some(vec![Provider::Anthropic, Provider::Google, Provider::OpenCode]);
        for (pick, starts) in [(2, Provider::Google), (3, Provider::OpenCode), (1, Provider::Anthropic)] {
            app.put_setting(&mut ui, SetKey::NewWith, SetVal::Pick(pick));
            app.start_with_the_last_used(&mut ui);
            assert_eq!(app.state.draft_provider, starts);
        }
        // Turned off, it is not the one to start with.
        app.put_setting(&mut ui, SetKey::Of(Provider::Anthropic, SetPart::On), SetVal::On(false));
        app.start_with_the_last_used(&mut ui);
        assert_ne!(app.state.draft_provider, Provider::Anthropic);
    }

    #[test]
    fn a_plan_says_what_is_used_and_the_text_grows_at_once() {
        let tmp = TempStateDir::new("set-look");
        let (mut ui, mut app) = in_settings(&tmp);
        let left = crate::theme::plan_words(0.27);
        app.put_setting(&mut ui, SetKey::ShowAs, SetVal::Pick(1));
        assert_eq!((left.as_str(), crate::theme::plan_words(0.27).as_str()), ("27% left", "73% used"));
        assert_eq!([0.0, 0.005, 1.0].map(crate::theme::plan_words), ["100% used", "99% used", "0% used"]);
        assert!((crate::theme::plan_share(0.27) - 0.73).abs() < 1e-9, "the bar goes with the words");
        app.put_setting(&mut ui, SetKey::ShowAs, SetVal::Pick(0));
        assert_eq!(crate::theme::plan_words(0.27), "27% left");

        let size = |ui: &Ui, id: hyperpane::widgets::Id| ui.field_ref(id).unwrap().size;
        app.put_setting(&mut ui, SetKey::TextSize, SetVal::Pick(2));
        assert_eq!((crate::theme::prose(), size(&ui, app.ids.composer), size(&ui, app.ids.chat.field)), (17.0, 17.0, 17.0));
        app.put_setting(&mut ui, SetKey::TextSize, usual_setting(SetKey::TextSize));
        assert_eq!((crate::theme::prose(), size(&ui, app.ids.composer)), (15.0, 15.0));

        app.put_setting(&mut ui, SetKey::ArchiveAfter, SetVal::Pick(3));
        assert_eq!((hearth_core::model::archive_after_days(), on_disk(&tmp).archive_after_days), (30, 30));
        hearth_core::model::set_archive_after_days(7);
    }

    #[test]
    fn a_folder_or_a_branch_name_that_cannot_be_used_is_not_kept_and_says_why() {
        let tmp = TempStateDir::new("set-copies");
        let (mut ui, mut app) = in_settings(&tmp);
        let shown = |ui: &Ui, app: &HearthApp, key| ui.field_text(app.ids.set.opt(key).control).to_string();
        app.put_setting(&mut ui, SetKey::BranchStart, SetVal::Text("cosmin".into()));
        assert_eq!((on_disk(&tmp).branch_prefix.as_str(), shown(&ui, &app, SetKey::BranchStart).as_str()), ("cosmin/", "cosmin/"));
        app.put_setting(&mut ui, SetKey::BranchStart, SetVal::Text("not a name".into()));
        assert!(app.state.toast.as_deref().unwrap().starts_with("Not saved: a branch name takes"));
        app.put_setting(&mut ui, SetKey::CopiesFolder, SetVal::Text("copies".into()));
        assert!(app.state.toast.as_deref().unwrap().starts_with("Not saved: write the whole path"));
        assert_eq!((shown(&ui, &app, SetKey::BranchStart).as_str(), shown(&ui, &app, SetKey::CopiesFolder).as_str()), ("cosmin/", ""));
        assert_eq!(on_disk(&tmp).copies_folder, "");
        let folder = tmp.paths.hearth_state_dir.join("copies").display().to_string();
        app.put_setting(&mut ui, SetKey::CopiesFolder, SetVal::Text(folder.clone()));
        assert_eq!(app.config.copies_root(&app.paths).display().to_string(), folder);
        assert_eq!(app.config.new_branch_prefix(), "cosmin/");
    }

    #[test]
    fn short_jobs_first_is_kept_in_anvils_own_file() {
        let tmp = TempStateDir::new("set-short");
        AnvilSettings { lock_handoff_secs: 9, backfill: true, ..Default::default() }.save(&tmp.paths).unwrap();
        let (mut ui, mut app) = in_settings(&tmp);
        app.ask_outside_config(&mut ui);
        let switch = app.ids.set.opt(SetKey::ShortFirst).control;
        assert!(ui.toggle_on(switch), "as the file has it");
        app.put_setting(&mut ui, SetKey::ShortFirst, SetVal::On(false));
        let file = AnvilSettings::load_strict(&tmp.paths).unwrap();
        assert_eq!((file.backfill, file.lock_handoff_secs, ui.toggle_on(switch)), (false, 9, false));
        std::fs::write(AnvilSettings::path(&tmp.paths), "{ broken").unwrap();
        app.put_setting(&mut ui, SetKey::ShortFirst, SetVal::On(true));
        assert!(app.state.toast.as_deref().unwrap().starts_with("Not saved") && !ui.toggle_on(switch));
        assert_eq!(std::fs::read_to_string(AnvilSettings::path(&tmp.paths)).unwrap(), "{ broken");
    }

    #[test]
    fn private_projects_are_ticked_and_unticked_from_settings() {
        use crate::project_picker::Outcome;
        let tmp = TempStateDir::new("set-private");
        let (mut ui, mut app) = test_app(&tmp, private_ones(), 1420.0, 860.0);
        let button = app.ids.set.private;
        assert!(app.on_settings_event(&mut ui, &UiEvent::Clicked(button)));
        assert!(app.projects.is_open(&ui));
        let done = app.projects.key(&mut ui, hyperpane::widgets::Key::Enter, hyperpane::widgets::Mods::NONE);
        assert_eq!(done, Outcome::Private { off: vec!["orchard".into(), "vault".into()] }, "none until somebody says so");
        app.finish_projects(&mut ui, Outcome::Private { off: vec!["orchard".into()] });
        let cfg = on_disk(&tmp);
        assert!(cfg.is_private_folder("/work/vault") && !cfg.is_private_folder("/work/orchard"));
        assert_eq!(app.state.toast.as_deref(), Some("1 project is private now."));
        app.finish_projects(&mut ui, Outcome::Private { off: vec!["orchard".into(), "vault".into()] });
        assert!(on_disk(&tmp).machine.projects.is_empty(), "and no free model gets it");
    }

    /// One session each in two projects.
    fn private_ones() -> hearth_core::model::WorkspaceSnapshot {
        let mut snap = multi_repo_snapshot();
        snap.repos.clear();
        snap.all_sessions.truncate(2);
        for (s, name) in snap.all_sessions.iter_mut().zip(["orchard", "vault"]) {
            s.repo = name.into();
            s.cwd = Some(format!("/work/{name}").into());
            s.is_subagent = false;
        }
        snap
    }

    /// "opus claude-plan" and so on, as the file has them.
    fn written(tmp: &TempStateDir, role: &str) -> Vec<String> {
        on_disk(tmp).routes.entries_for(role, None).unwrap().iter().map(|e| format!("{} {}", e.model, e.route)).collect()
    }

    fn with_role_models(ui: &mut Ui, app: &mut HearthApp) {
        let option = ModelOption::new;
        app.state.show_set_up(ui, &app.ids, vec![Provider::Google, Provider::Anthropic]);
        app.model_lists.set(Provider::Anthropic, vec![option("default", "Default"), option("fable", "Fable 9"), option("opus", "Opus 9"), option("sonnet", "Sonnet 9"), option("haiku", "Haiku 9")]);
        let agy = [("gemini-9-neon-high", "Gemini 9 Neon (High)"), ("gemini-9-neon-low", "Gemini 9 Neon (Low)"), ("gemini-helium-high", "Gemini Helium (High)"), ("claude-opus-8-high", "Claude Opus 8 (High)"), ("claude-opus-9-high", "Claude Opus 9 (High)"), ("claude-sonnet-9-high", "Claude Sonnet 9 (High)")];
        app.model_lists.set(Provider::Google, agy.map(|(id, name)| option(id, name)).into());
        app.offer_models_in_settings(ui, false);
    }

    #[test]
    fn who_does_what_is_ordered_changed_and_put_back_by_hand() {
        let tmp = TempStateDir::new("set-roles");
        let (mut ui, mut app) = in_settings(&tmp);
        with_role_models(&mut ui, &mut app);
        let row = |app: &HearthApp, role: &str, place: usize| app.ids.set.roles.rows.iter().position(|r| r.role == role && r.place == place).unwrap();
        let click = |ui: &mut Ui, app: &mut HearthApp, id| assert!(app.on_settings_event(ui, &UiEvent::Clicked(id)));
        let usual = written(&tmp, "deep");
        assert_eq!(usual, ["fable claude-plan", "opus claude-plan", "Claude Opus agy"]);

        let down = app.ids.set.roles.rows[row(&app, "deep", 0)].down;
        click(&mut ui, &mut app, down);
        assert_eq!(written(&tmp, "deep"), ["opus claude-plan", "fable claude-plan", "Claude Opus agy"]);
        let now = app.ids.set.roles.rows[row(&app, "deep", 1)].down;
        assert_eq!(ui.focused, Some(now), "the same model can be moved on at once");
        let remove = app.ids.set.roles.rows[row(&app, "deep", 2)].remove;
        click(&mut ui, &mut app, remove);
        assert_eq!(written(&tmp, "deep"), ["opus claude-plan", "fable claude-plan"]);

        // An effort, and more of the plan kept.
        let r = &app.ids.set.roles.rows[row(&app, "deep", 0)];
        let (effort, keep) = (r.effort.unwrap(), r.keep.unwrap());
        app.state.pickers.set_selected(&mut ui, effort, 1);
        assert!(app.on_role_picked(&mut ui, effort, None));
        let keep = app.ids.set.roles.rows[row(&app, "deep", 0)].keep.filter(|k| *k != keep).unwrap();
        app.state.pickers.set_selected(&mut ui, keep, 6);
        assert!(app.on_role_picked(&mut ui, keep, None));
        let first = on_disk(&tmp).routes.entries_for("deep", None).unwrap()[0].clone();
        assert_eq!((first.effort.as_deref(), first.floor_percent), (Some("low"), Some(30)));
        assert_eq!(written(&tmp, "lead"), ["opus claude-plan", "Gemini Neon agy"], "the others stay as they are");

        let back = app.ids.set.roles.cards.iter().find(|c| c.role == "deep").unwrap().back;
        assert!(ui.nodes[back].visible);
        click(&mut ui, &mut app, back);
        assert_eq!(written(&tmp, "deep"), usual);
        let back = app.ids.set.roles.cards.iter().find(|c| c.role == "deep").unwrap().back;
        assert!(!ui.nodes[back].visible);
    }

    #[test]
    fn work_is_given_to_a_model_of_another_provider() {
        use crate::pickers::PickerOutcome;
        let tmp = TempStateDir::new("set-roles-other");
        let (mut ui, mut app) = in_settings(&tmp);
        with_role_models(&mut ui, &mut app);
        let add = app.ids.set.roles.cards.iter().find(|c| c.role == "chores").unwrap().add;
        assert!(app.on_settings_event(&mut ui, &UiEvent::Clicked(add)));
        assert_eq!(written(&tmp, "chores").len(), 3);
        let model = app.ids.set.roles.rows.iter().rfind(|r| r.role == "chores").unwrap().model.unwrap();
        ui.layout();
        let (owners, _) = app.state.pickers.owner_rows();
        let shown = app.state.pickers.shown_owner().expect("its list is open");
        let other = 1 - shown;
        assert_eq!(app.state.pickers.handle(&mut ui, &UiEvent::Clicked(owners[other])), PickerOutcome::Owner(model, other));
        assert!(app.look_at_role(&mut ui, model, other));
        assert_eq!(written(&tmp, "chores").len(), 3, "looking changes nothing");
        let wanted = if app.state.offered_providers()[other] == Provider::Google { ("neon", "Gemini Neon (High) agy") } else { ("sonnet", "sonnet claude-plan") };
        app.state.pickers.typed(&mut ui, wanted.0);
        let search = ui.focused.unwrap();
        let PickerOutcome::ChangedOwner(_, _, item) = app.state.pickers.handle(&mut ui, &UiEvent::Submit(search)) else { panic!("not picked") };
        assert!(app.on_role_picked(&mut ui, model, Some(item)));
        assert_eq!(written(&tmp, "chores")[2], wanted.1);
        assert_eq!(written(&tmp, "chores")[..2], ["haiku claude-plan", "Gemini Helium agy"]);
    }

    #[test]
    fn a_model_that_is_added_is_not_one_the_list_has_under_another_name() {
        let tmp = TempStateDir::new("set-roles-twice");
        let (mut ui, mut app) = in_settings(&tmp);
        with_role_models(&mut ui, &mut app);
        app.change_config(&mut ui, &[], |cfg| set_entries(&mut cfg.routes, "lead", vec![RoleEntry::new("Gemini Neon", Route::Agy, None)]));
        let add = app.ids.set.roles.cards.iter().find(|c| c.role == "lead").unwrap().add;
        assert!(app.on_settings_event(&mut ui, &UiEvent::Clicked(add)));
        let now = written(&tmp, "lead");
        assert!(now.len() == 2 && now[1] != "Gemini Neon (High) agy", "{now:?}");
    }

    #[test]
    fn a_model_nobody_lists_is_said_and_kept() {
        let tmp = TempStateDir::new("set-roles-unlisted");
        let (mut ui, mut app) = in_settings(&tmp);
        app.change_config(&mut ui, &[], |cfg| set_entries(&mut cfg.routes, "docs", vec![RoleEntry::new("Gemini Pro", Route::Agy, None), RoleEntry::new("qwen", Route::Local, None)]));
        with_role_models(&mut ui, &mut app);
        let texts: Vec<String> = ui.nodes.iter().map(|n| n.text().to_string()).collect();
        assert!(texts.iter().any(|t| t == "Antigravity does not list this model now. Choose another one."));
        assert!(texts.iter().any(|t| t == "qwen (local)"));
        assert_eq!(written(&tmp, "docs"), ["Gemini Pro agy", "qwen local"], "showing it writes nothing");
        // Another level of a model that is not there is no choice; the order still is.
        let up = app.ids.set.roles.rows.iter().find(|r| r.role == "docs" && r.place == 1).unwrap().up;
        assert!(app.on_settings_event(&mut ui, &UiEvent::Clicked(up)));
        assert_eq!(written(&tmp, "docs"), ["qwen local", "Gemini Pro agy"]);
    }

    #[test]
    fn settings_pictures() {
        let Some(dir) = std::env::var_os("HEARTH_SETTINGS_PICTURES").map(std::path::PathBuf::from) else { return };
        std::fs::create_dir_all(&dir).unwrap();
        let tmp = TempStateDir::new("set-pictures");
        let (mut ui, mut app) = in_settings(&tmp);
        with_role_models(&mut ui, &mut app);
        app.put_setting(&mut ui, SetKey::NightStarts, SetVal::Pick(46));
        let pages: Vec<_> = app.ids.set.pages.iter().map(|p| p.page).collect();
        let draw = |ui: &mut Ui, app: &mut HearthApp, name: String, (w, h): (u32, u32)| {
            ui.size = (w as f32, h as f32);
            app.zoom_pass.sync(ui);
            let (_, map) = hyperpane::skia::render_offscreen(ui, w * 3 / 2, h * 3 / 2, 1.5);
            crate::platform_os::write_png(&dir.join(name + ".png"), map.width(), map.height(), map.data()).unwrap();
        };
        for (i, page) in pages.into_iter().enumerate() {
            app.state.open_settings_page(&mut ui, &app.ids, page);
            draw(&mut ui, &mut app, format!("{i:02}-{page:?}"), (1420, 860));
        }
        app.state.open_settings_page(&mut ui, &app.ids, SetPage::Assistants);
        draw(&mut ui, &mut app, "20-small".into(), (1020, 640));
        ui.set_field_text(app.ids.set.search, "program");
        app.state.search_settings(&mut ui, &app.ids);
        draw(&mut ui, &mut app, "21-search".into(), (1420, 860));
        app.open_private_projects(&mut ui);
        draw(&mut ui, &mut app, "22-private".into(), (1420, 860));
        app.projects.close(&mut ui);
        app.put_setting(&mut ui, SetKey::ShowAs, SetVal::Pick(1));
        app.state.snapshot.quota = crate::ui::tests_titlebar::six_provider_quota();
        app.state.sync_all(&mut ui, &mut app.ids);
        app.state.switch_view(&mut ui, &mut app.ids, ViewMode::Charts);
        draw(&mut ui, &mut app, "23-used".into(), (1420, 860));
        app.state.switch_view(&mut ui, &mut app.ids, ViewMode::Focus);
        for (n, size) in [(24, 1), (25, 3)] {
            app.put_setting(&mut ui, SetKey::TextSize, SetVal::Pick(size));
            draw(&mut ui, &mut app, format!("{n}-text"), (1420, 860));
        }
    }
}
