//! The setup page's side of the window: asks the programs and the providers in the background, opens the sign-in
//! terminals, and saves a key that works.

use super::{save_config_guarded, HearthApp};
use crate::setup_page::{Answer, Ask};
use hearth_core::key_store::{load_key_file, load_provider_key, SecretKey};
use hearth_core::platforms::{forget_key, keep_key};
use hearth_core::provider_limits::test_key;
use hearth_core::{launch_provider_login, HearthConfig, Provider};
use hyperpane::widgets::{Ui, UiEvent};
use std::path::Path;
use std::thread;

impl HearthApp {
    /// The first start: setting up, then the projects.
    pub(crate) fn open_first_setup(&mut self, ui: &mut Ui) {
        ui.set_visible(self.ids.workspace_body, false);
        let host = ui.root;
        let ask = self.setup.open_first(ui, host, &self.config);
        self.carry_out_setup(ui, ask);
    }

    pub(crate) fn open_setup(&mut self, ui: &mut Ui) {
        let ask = self.setup.open_again(ui, &self.config);
        self.carry_out_setup(ui, ask);
    }

    /// Takes an event if it is the page's.
    pub(crate) fn on_setup_event(&mut self, ui: &mut Ui, ev: UiEvent) -> bool {
        let first = self.setup.is_first(ui);
        match self.setup.handle(ui, ev) {
            Ask::Ignored => return false,
            Ask::Done => self.finish_setup(ui, first),
            ask => self.carry_out_setup(ui, ask),
        }
        true
    }

    fn finish_setup(&mut self, ui: &mut Ui, first: bool) {
        if self.setup.take_added() {
            // The new key's provider is asked what it has left.
            self.spawn_quota_refresh(ui);
        }
        if first {
            self.open_first_projects(ui);
            // The first scan may have answered while this page was up: ask again, for the picker.
            self.spawn_snapshot_refresh();
        } else {
            self.state.refresh_platforms(ui, &mut self.ids);
            let cfg = self.config.clone();
            self.spawn_diagnostics_probe(ui, cfg, false);
        }
    }

    fn carry_out_setup(&mut self, ui: &mut Ui, ask: Ask) {
        match ask {
            Ask::Ignored | Ask::Handled | Ask::Done => {}
            Ask::Check(providers) => {
                for provider in providers {
                    let cfg = self.config.clone();
                    self.setup_work(move || Answer::SignIn(provider, hearth_core::sign_in::check(provider, &cfg)));
                }
            }
            Ask::SignIn(provider) => {
                if let Err(e) = launch_provider_login(provider, &self.config) {
                    self.setup.failed(ui, e);
                }
            }
            Ask::Get(provider) => {
                let page = hearth_core::sign_in::install_page(provider).ok_or_else(|| "It has no page".to_string());
                if let Err(e) = page.and_then(crate::platform_os::open_in_browser) {
                    self.setup.failed(ui, e);
                }
            }
            Ask::CopyCommand(provider) => {
                let command = hearth_core::sign_in::install_command(provider).unwrap_or_default();
                if let Err(e) = crate::platform_os::copy_to_clipboard(command) {
                    self.setup.failed(ui, format!("The command was not copied: {e}"));
                }
            }
            Ask::TestKey(provider) => {
                let dir = self.config.effective_keys_dir();
                self.setup_work(move || {
                    let said = load_provider_key(provider, dir.as_deref()).and_then(|key| test_key(provider, &key));
                    Answer::Key { provider, typed: false, said }
                });
            }
            Ask::AddKey(provider, typed) => {
                let cfg = self.config.clone();
                let key = SecretKey::new(typed.0);
                self.setup_work(move || Answer::Key { provider, typed: true, said: add_key(provider, &cfg, &key) });
            }
            Ask::CopyKeys(providers) => {
                for provider in providers {
                    let cfg = self.config.clone();
                    self.setup_work(move || {
                        let key = load_key_file(provider, cfg.effective_keys_dir().as_deref());
                        Answer::Copied { provider, said: key.and_then(|key| add_key(provider, &cfg, &key)) }
                    });
                }
            }
            Ask::RemoveKey(provider) => match forget_key(provider) {
                Ok(_) => self.setup.removed(ui, provider, &self.config),
                Err(e) => self.setup.failed(ui, e),
            },
            Ask::Folder(folder) => self.set_keys_folder(ui, folder),
        }
    }

    fn setup_work(&self, work: impl FnOnce() -> Answer + Send + 'static) {
        let tx = self.setup_tx.clone();
        thread::spawn(move || drop(tx.send(work())));
    }

    /// Shows what came back since the last tick.
    pub(crate) fn drain_setup(&mut self, ui: &mut Ui) {
        while let Ok(answer) = self.setup_rx.try_recv() {
            self.setup.answer(ui, answer);
        }
    }

    /// Saved at once, also on a first start: the next one is then no first start any more.
    fn set_keys_folder(&mut self, ui: &mut Ui, folder: String) {
        let path = Path::new(&folder);
        if !path.is_absolute() || !path.is_dir() {
            return self.setup.failed(ui, "That folder is not there. Paste its whole path.".to_string());
        }
        let to = folder.clone();
        if let Err(e) = save_config_guarded(&self.base_paths, move |cfg| cfg.keys_dir = Some(to)) {
            return self.setup.failed(ui, format!("The folder was not saved: {e}"));
        }
        self.config.keys_dir = Some(folder.clone());
        self.state.config.keys_dir = Some(folder.clone());
        ui.set_field_text(self.ids.set_keys_dir, &folder);
        self.setup.moved(ui, &self.config);
    }

    /// Something else needs the window (a notification opened a session, say).
    pub(crate) fn leave_setup(&mut self, ui: &mut Ui) {
        if self.setup.is_first(ui) {
            self.setup.close(ui);
            self.finish_projects(ui, crate::project_picker::Outcome::Done(Vec::new()));
        } else if self.setup.is_open(ui) {
            self.setup.close(ui);
        }
    }
}

/// Only a key the provider takes is kept.
fn add_key(provider: Provider, cfg: &HearthConfig, key: &SecretKey) -> Result<String, String> {
    let said = test_key(provider, key)?;
    keep_key(provider, cfg, key.expose()).map(|_| said).map_err(|e| format!("It works, but it was not saved: {e}"))
}
