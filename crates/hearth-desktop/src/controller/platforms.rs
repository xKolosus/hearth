//! Adding and removing a platform from Settings. The config keeps its name and address; its key goes where keys go.

use super::{save_config_guarded, HearthApp};
use hearth_core::platforms::{keep_key, PlatformConfig};
use hearth_core::{HearthConfig, Provider};
use hyperpane::widgets::Ui;

impl HearthApp {
    pub(crate) fn add_platform(&mut self, ui: &mut Ui) {
        let form = &self.ids.platforms;
        let (name, url, key) = (form.name, form.url, form.key);
        let typed = ui.field_text(key).trim().to_string();
        let made = match PlatformConfig::new(ui.field_text(name), ui.field_text(url), &self.config) {
            Ok(made) => made,
            Err(e) => return self.say(ui, e),
        };
        let Some(provider) = made.provider() else { return };
        let label = made.name.clone();
        let saved = save_config_guarded(&self.base_paths, move |cfg| {
            if cfg.platforms.iter().all(|p| p.id != made.id) {
                cfg.platforms.push(made);
            }
        });
        let cfg = match saved {
            Ok((cfg, _)) => cfg,
            Err(e) => return self.say(ui, format!("{label} was not added: {e}")),
        };
        let key_problem = match provider {
            Provider::Added(_) if !typed.is_empty() => keep_key(provider, &cfg, &typed).err(),
            _ => None,
        };
        for id in [name, url, key] {
            ui.set_field_text(id, "");
        }
        self.take_platforms(ui, cfg);
        match key_problem {
            Some(e) => self.say(ui, format!("{label} is added, but its key was not saved: {e}")),
            None => {
                self.say(ui, format!("{label} is added. Asking it for its models\u{2026}"));
                self.model_lists.check(provider, &self.config);
            }
        }
    }

    pub(crate) fn remove_platform(&mut self, ui: &mut Ui, provider: Provider) {
        let saved = save_config_guarded(&self.base_paths, |cfg| cfg.platforms.retain(|p| p.provider() != Some(provider)));
        match saved {
            Ok((cfg, _)) => {
                self.take_platforms(ui, cfg);
                self.say(ui, format!("{} is removed. Its conversations stay.", provider.label()));
                self.forget_key_of(provider, true);
            }
            Err(e) => self.say(ui, format!("{} was not removed: {e}", provider.label())),
        }
    }

    pub(super) fn platform_key_forgotten(&mut self, ui: &mut Ui, provider: Provider, said: Result<bool, String>) {
        let text = match said {
            Ok(true) => format!("{} is removed, and its key too. Its conversations stay.", provider.label()),
            Ok(false) => format!("{} is removed. Its conversations stay, and its key file if it has one.", provider.label()),
            Err(e) => format!("{} is removed, but not its key: {e}", provider.label()),
        };
        self.say(ui, text);
    }

    /// What a platform just added answered when asked for its models.
    pub(crate) fn tell_platform_check(&mut self, ui: &mut Ui) {
        let Some((provider, answer)) = self.model_lists.take_checked() else { return };
        let text = match answer {
            Ok(1) => format!("{} answers, with 1 model. Pick it beside the message box.", provider.label()),
            Ok(n) => format!("{} answers, with {n} models. Pick one beside the message box.", provider.label()),
            Err(e) => format!("{} is added, but it did not answer: {e}", provider.label()),
        };
        self.say(ui, text);
    }

    /// Only the platforms: what else is typed in the form stays unsaved.
    fn take_platforms(&mut self, ui: &mut Ui, saved: HearthConfig) {
        self.state.config.platforms = saved.platforms.clone();
        self.config.platforms = saved.platforms;
        self.state.refresh_platforms(ui, &mut self.ids);
        self.run_picker.forget();
        ui.damage_all();
    }

    pub(super) fn say(&mut self, ui: &mut Ui, text: String) {
        self.state.toast = Some(text);
        self.state.refresh_banner(ui, &self.ids);
        ui.damage_all();
    }
}
