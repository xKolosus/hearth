//! The setup page's side of the window: asks the programs and the providers in the background, starts the sign-ins,
//! and saves a key that works.

use super::{save_config_guarded, HearthApp};
use crate::setup_page::{Answer, Ask};
use hearth_core::key_store::{load_key_file, load_provider_key, SecretKey};
use hearth_core::platforms::{forget_key, keep_key};
use hearth_core::provider_limits::test_key;
use hearth_core::sign_in::{in_browser, in_browser_only, SignIn};
use hearth_core::{launch_provider_login, HearthConfig, Provider};
use hyperpane::widgets::{Ui, UiEvent};
use std::path::Path;
use std::sync::Arc;
use std::thread;

/// Ticks (seconds) between two looks at an unfinished sign-in.
const LOOK_EVERY: u32 = 3;

impl HearthApp {
    /// The workspace with its part of the title bar. A first start hides them: nothing there means anything yet.
    pub(crate) fn show_workspace(&self, ui: &mut Ui, shown: bool) {
        for part in [self.ids.workspace_body, self.ids.bar_place, self.ids.bar_tools] {
            ui.set_visible(part, shown);
        }
    }

    /// The first start: setting up, then the projects.
    pub(crate) fn open_first_setup(&mut self, ui: &mut Ui) {
        self.show_workspace(ui, false);
        let host = ui.root;
        let ask = self.setup.open_first(ui, host, &self.config);
        self.carry_out_setup(ui, ask);
    }

    pub(crate) fn open_setup(&mut self, ui: &mut Ui) {
        let ask = self.setup.open_again(ui, &self.config);
        self.carry_out_setup(ui, ask);
    }

    /// "Add key" on a provider's row in Settings.
    pub(crate) fn open_setup_for_key(&mut self, ui: &mut Ui, provider: Provider) {
        let ask = self.setup.open_for_key(ui, &self.config, provider);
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
        self.offer_what_is_set_up(ui);
        if self.setup.take_added() {
            // The new key's provider is asked what it has left.
            self.spawn_quota_refresh(ui);
        }
        if first {
            if let Some(provider) = self.setup.first_ready() {
                self.state.draft_provider = provider;
                self.state.sync_draft_provider_ui(ui, &self.ids);
            }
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
                let cfg = self.config.clone();
                if let Err(e) = self.sign_in(provider, cfg) {
                    self.setup.failed(ui, e);
                }
            }
            Ask::Install(provider) => {
                let cfg = self.config.clone();
                self.setup_work(move || {
                    let done = hearth_core::install::install(provider, &cfg);
                    Answer::Installed(provider, done.map(|()| hearth_core::sign_in::check(provider, &cfg)))
                });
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
            Ask::RemoveKey(provider) => self.forget_key_of(provider, false),
            Ask::Folder(folder) => self.set_keys_folder(ui, folder),
        }
    }

    /// Starts `provider`'s sign-in, and says where the person goes on.
    pub(crate) fn sign_in(&self, provider: Provider, cfg: HearthConfig) -> Result<&'static str, String> {
        if !in_browser_only(provider) {
            return launch_provider_login(provider, &cfg).map(|()| "Sign in in the window that opened.");
        }
        let tx = self.setup_tx.clone();
        thread::spawn(move || {
            if let Some(said) = in_browser(provider, &cfg) {
                let _ = tx.send(Answer::SignInOver(provider, said));
            }
        });
        Ok("Sign in in your browser.")
    }

    /// Takes a key out of the store, off the window's thread: a busy Windows can take seconds to find it.
    pub(super) fn forget_key_of(&self, provider: Provider, platform: bool) {
        self.setup_work(move || Answer::Forgot { provider, platform, said: forget_key(provider) });
    }

    fn setup_work(&self, work: impl FnOnce() -> Answer + Send + 'static) {
        let tx = self.setup_tx.clone();
        thread::spawn(move || drop(tx.send(work())));
    }

    /// While the person installs an assistant or signs in: looks now and then whether they are done. One look at a time.
    pub(crate) fn watch_setup(&mut self, ui: &Ui) {
        if !self.setup.is_open(ui) || self.tick_counter % LOOK_EVERY != 0 || Arc::strong_count(&self.setup_look) > 1 {
            return;
        }
        let open = self.setup.unfinished();
        if open.is_empty() {
            return;
        }
        let (tx, cfg, looking) = (self.setup_tx.clone(), self.config.clone(), self.setup_look.clone());
        thread::spawn(move || {
            for provider in open {
                let _ = tx.send(Answer::Seen(provider, hearth_core::sign_in::check(provider, &cfg)));
            }
            drop(looking);
        });
    }

    /// Shows what came back since the last tick.
    pub(crate) fn drain_setup(&mut self, ui: &mut Ui) {
        while let Ok(answer) = self.setup_rx.try_recv() {
            let answer = match answer {
                Answer::Forgot { provider, platform: true, said } => {
                    self.platform_key_forgotten(ui, provider, said);
                    continue;
                }
                Answer::Forgot { provider, said, .. } => {
                    match said {
                        Ok(_) => self.setup.removed(ui, provider, &self.config),
                        Err(e) => self.setup.failed(ui, e),
                    }
                    continue;
                }
                answer => answer,
            };
            if let Answer::SignIn(p, SignIn::In(_)) | Answer::SignInOver(p, SignIn::In(_)) | Answer::Seen(p, SignIn::In(_)) | Answer::Installed(p, Ok(SignIn::In(_))) = &answer {
                self.model_lists.signed_in(*p, &self.config);
            }
            if let Answer::Installed(p, said) = &answer {
                self.offer_what_is_set_up(ui);
                if !self.setup.is_open(ui) {
                    let who = crate::setup_page::name(*p);
                    self.state.toast = Some(match said {
                        Ok(_) => format!("{who} is installed. Sign in to it in Settings."),
                        Err(why) => format!("{who} was not installed. {why}"),
                    });
                    self.state.refresh_banner(ui, &self.ids);
                }
            }
            if matches!(answer, Answer::SignInOver(..) | Answer::Installed(..)) {
                // Settings shows who is signed in.
                let cfg = self.config.clone();
                self.spawn_diagnostics_probe(ui, cfg, false);
            }
            if let Answer::SignInOver(p, SignIn::In(_)) = &answer {
                // The first session goes to the assistant that is ready.
                if self.state.snapshot.all_sessions.is_empty() {
                    self.state.draft_provider = *p;
                    self.state.sync_draft_provider_ui(ui, &self.ids);
                    self.run_picker.forget();
                }
                // What the new sign-in has left.
                self.spawn_quota_refresh(ui);
            }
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
        self.state.show_setting(ui, &self.ids, crate::ui::SetKey::KeysFolder);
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
