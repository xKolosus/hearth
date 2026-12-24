//! Settings: a change is saved as it is made and in force at once. There is no Save button.

use super::{save_config_guarded, HearthApp};
use crate::ui::{read_setting, usual_setting, write_setting, SetKey, SetPart, SetVal};
use hearth_core::{db::HearthDb, HearthConfig, Provider};
use hyperpane::widgets::{Ui, UiEvent};

/// The assistants whose models Settings offers.
const WITH_MODELS: [Provider; 2] = [Provider::Anthropic, Provider::Google];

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
        } else if id == set.check {
            self.spawn_diagnostics_probe(ui, self.config.clone(), true);
        } else if id == set.setup {
            self.open_setup(ui);
        } else if id == set.projects {
            self.open_projects(ui);
        } else if id == set.mcp_link {
            self.spawn_mcp_registration(ui, self.config.clone());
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
        if val != read_setting(key, &self.config) {
            self.change_config(ui, &[key], |cfg| write_setting(key, cfg, val));
        }
        self.state.show_setting(ui, &self.ids, key);
    }

    /// Puts every setting back to the usual, except where the person's own things are.
    pub(crate) fn reset_settings(&mut self, ui: &mut Ui) {
        let keys: Vec<SetKey> = self.ids.set.opts.iter().map(|o| o.key).filter(|k| !k.is_theirs()).collect();
        self.state.settings.typed = None;
        self.change_config(ui, &keys, |cfg| keys.iter().for_each(|&key| write_setting(key, cfg, usual_setting(key))));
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
        self.config = saved.clone();
        self.state.config = saved;
        self.state.diagnostics.config_path = path;
        self.state.diagnostics.config_exists = true;
        let is = |f: fn(&SetKey) -> bool| keys.iter().any(f);
        if is(|k| matches!(k, SetKey::Of(..))) {
            // Sessions without a choice of their own follow these.
            self.run_picker.forget();
            self.state.sync_perm_mode_button(ui, &self.ids);
        }
        if is(|k| matches!(k, SetKey::LookEvery)) {
            self.fallback_poll_ticks = self.config.poll_interval_secs.clamp(5, 60) as u32;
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
        self.state.refresh_settings_diagnostics(ui, &self.ids);
        self.state.refresh_platforms(ui, &mut self.ids);
    }

    /// Asks the assistants for their models, for the lists in Settings.
    pub(crate) fn offer_models_in_settings(&mut self, ui: &mut Ui, ask: bool) {
        for provider in WITH_MODELS.into_iter().filter(|p| self.config.provider(*p).enabled) {
            if ask {
                self.model_lists.want(provider, &self.config);
            }
            self.state.offer_models(ui, &self.ids, provider, self.model_lists.models(provider));
        }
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
        assert_eq!(rows(&ui, &app), ["Zoom", "Open On", "Show the Panel on the Right"]);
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
    fn settings_pictures() {
        let Some(dir) = std::env::var_os("HEARTH_SETTINGS_PICTURES").map(std::path::PathBuf::from) else { return };
        std::fs::create_dir_all(&dir).unwrap();
        let tmp = TempStateDir::new("set-pictures");
        let (mut ui, mut app) = in_settings(&tmp);
        app.model_lists.set(Provider::Anthropic, vec![ModelOption::new("default", "Default"), ModelOption::new("opus", "Opus 9")]);
        app.offer_models_in_settings(&mut ui, false);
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
    }
}
