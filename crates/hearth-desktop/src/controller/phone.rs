//! The phone's side of the window: which projects a phone sees, the code it scans, and the card in Settings. Everything
//! that asks the service or the store runs in the background.

use super::{save_config_guarded, HearthApp};
use crate::phone_code::{CodeBox, Said};
use crate::project_picker::plural;
use crate::theme::Palette;
use crate::ui::{PageMark, PhoneLook, SetPage, ViewMode};
use hearth_core::gateway::{self, holds, GatewayStatus, Store, Tick, Ticked};
use hearth_core::{HearthConfig, HearthPaths};
use hyperpane::widgets::{Ui, UiEvent};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;

/// Ticks (seconds) between two looks while Settings is on screen.
const LOOK_EVERY: u32 = 3;

pub(crate) enum Answer {
    Look(PhoneLook),
    /// The code's text, or why there is none, with the phones there were before it.
    Offer { attempt: u64, before: Vec<(String, i64)>, said: Result<String, String> },
    /// What a button of the card did wrong.
    Failed(String),
}

/// Only one thread at a time turns the connection on or off.
#[derive(Default)]
struct Shared {
    changing: Mutex<()>,
    /// Rises with every code asked for.
    attempt: AtomicU64,
    /// The connection was off before the dialog turned it on, and no phone has come yet.
    turned_on: AtomicBool,
}

pub(crate) struct PhoneSide {
    pub(crate) code: CodeBox,
    tx: Sender<Answer>,
    rx: Receiver<Answer>,
    /// Shared with the look that is on its way.
    looking: Arc<()>,
    shared: Arc<Shared>,
    look: Option<PhoneLook>,
    /// The list of ticks as it was opened: each project's name and folder.
    listed: Vec<(String, String)>,
    before: Vec<(String, i64)>,
    /// "New Certificate" was pressed once.
    renew_asked: bool,
}

impl PhoneSide {
    pub(crate) fn new(palette: Palette) -> PhoneSide {
        let (tx, rx) = mpsc::channel();
        PhoneSide {
            code: CodeBox::new(palette),
            tx,
            rx,
            looking: Arc::default(),
            shared: Arc::default(),
            look: None,
            listed: Vec::new(),
            before: Vec::new(),
            renew_asked: false,
        }
    }

    fn work(&self, work: impl FnOnce(&Shared) -> Option<Answer> + Send + 'static) {
        let (tx, shared) = (self.tx.clone(), self.shared.clone());
        thread::spawn(move || {
            let answer = {
                let _alone = shared.changing.lock().unwrap_or_else(|e| e.into_inner());
                work(&shared)
            };
            if let Some(answer) = answer {
                let _ = tx.send(answer);
            }
        });
    }
}

fn phones(paths: &HearthPaths) -> Vec<gateway::TokenRec> {
    // A look must not be what makes the store.
    if !paths.hearth_state_dir.join("hearth.db").is_file() {
        return Vec::new();
    }
    Store::open(paths).and_then(|s| s.list(chrono::Utc::now().timestamp())).unwrap_or_default()
}

fn marks(phones: &[gateway::TokenRec]) -> Vec<(String, i64)> {
    phones.iter().map(|t| (t.device.clone(), t.created)).collect()
}

impl HearthApp {
    /// The list of ticks. `adding`: the code comes after it.
    pub(crate) fn open_phone_projects(&mut self, ui: &mut Ui, adding: bool) {
        let cfg = match HearthConfig::load_strict(&self.base_paths) {
            Ok(cfg) => cfg,
            Err(e) => return self.tell(ui, format!("Hearth's settings cannot be read: {e}")),
        };
        let folders = self.project_folders();
        let known: Vec<_> = self.project_list().into_iter().filter_map(|q| folders.get(&q.name).map(|path| (q, path.clone()))).collect();
        let mut off = HashSet::new();
        let mut projects = Vec::new();
        self.phone.listed.clear();
        for (q, path) in &known {
            let on = match cfg.phone_tick(path) {
                Tick::Private => continue,
                Tick::On => true,
                Tick::Off => false,
                // A folder that holds other projects would bring them all along.
                Tick::NotAsked => !q.other && !self.state.is_hidden_project(&q.name) && !known.iter().any(|(_, other)| holds(path, other)),
            };
            if !on {
                off.insert(q.name.to_lowercase());
            }
            projects.push(q.clone());
            self.phone.listed.push((q.name.clone(), path.clone()));
        }
        if projects.is_empty() {
            return self.tell(ui, "Hearth has found no project yet that a phone could show. Start a session first.".into());
        }
        self.projects.open_phone(ui, projects, &off, adding);
    }

    /// Each project's folder: the one in the index, else the outermost its sessions ran in.
    pub(crate) fn project_folders(&self) -> HashMap<String, String> {
        let mut found = HashMap::new();
        for s in self.state.snapshot.all_sessions.iter() {
            let Some(cwd) = s.cwd.as_ref().map(|c| c.to_string_lossy().into_owned()).filter(|c| !c.is_empty()) else { continue };
            let kept = found.entry(s.repo.clone()).or_insert_with(|| cwd.clone());
            if cwd.len() < kept.len() {
                *kept = cwd;
            }
        }
        let rows = self.db.as_ref().and_then(|db| db.project_rows().ok()).unwrap_or_default();
        let repos = self.state.snapshot.repos.iter().map(|r| (r.name.clone(), r.path.clone()));
        for (name, path) in repos.chain(rows.into_iter().map(|r| (r.name, r.path))) {
            if let Some(path) = path.filter(|p| !p.as_os_str().is_empty()) {
                found.insert(name, path.to_string_lossy().into_owned());
            }
        }
        found
    }

    /// The list is closed: keep the ticks, then show the code.
    pub(crate) fn keep_phone_projects(&mut self, ui: &mut Ui, off: &[String], adding: bool) {
        let on = |name: &str| !off.contains(&name.to_lowercase());
        let list: Vec<Ticked> = self.phone.listed.iter().map(|(name, path)| Ticked { name: name.clone(), path: path.clone(), on: on(name) }).collect();
        let shown = list.iter().filter(|t| t.on).count();
        match save_config_guarded(&self.base_paths, |cfg| cfg.set_phone_projects(&list)) {
            Ok((cfg, _)) => {
                self.state.config.phone = cfg.phone.clone();
                self.config.phone = cfg.phone;
            }
            Err(e) => return self.tell(ui, format!("Your choice was not saved: {e}")),
        }
        if adding {
            self.phone.code.open(ui, shown);
            self.ask_for_code();
        } else {
            self.tell(ui, format!("Your phones show {} now.", plural(shown, "project")));
        }
    }

    fn ask_for_code(&mut self) {
        let attempt = self.phone.shared.attempt.fetch_add(1, Ordering::SeqCst) + 1;
        let paths = self.base_paths.clone();
        self.phone.work(move |shared| {
            let before = marks(&phones(&paths));
            if before.is_empty() && gateway::status(&paths) == GatewayStatus::Off {
                shared.turned_on.store(true, Ordering::SeqCst);
            }
            let said = gateway::add_phone(&paths, "").and_then(|o| o.text().ok_or_else(|| "The connection is not encrypted.".to_string()));
            Some(Answer::Offer { attempt, before, said })
        });
    }

    /// The dialog closed. If it turned the connection on and no phone came, it goes off again.
    fn leave_code(&mut self) {
        let paths = self.base_paths.clone();
        let mine = self.phone.shared.attempt.load(Ordering::SeqCst);
        self.phone.work(move |shared| {
            let newer = shared.attempt.load(Ordering::SeqCst) != mine;
            if newer || !shared.turned_on.swap(false, Ordering::SeqCst) || !phones(&paths).is_empty() {
                // A newer code still needs to know.
                return None;
            }
            gateway::turn_off(&paths).err().map(Answer::Failed)
        });
        self.look_at_phones();
    }

    /// Something else needs the window.
    pub(crate) fn leave_phone(&mut self, ui: &mut Ui) {
        if self.phone.code.is_open(ui) {
            self.phone.code.close(ui);
            self.leave_code();
        }
    }

    /// Asks how the connection stands and which phones there are. One look at a time.
    pub(crate) fn look_at_phones(&self) {
        if Arc::strong_count(&self.phone.looking) > 1 {
            return;
        }
        let (tx, paths, looking) = (self.phone.tx.clone(), self.base_paths.clone(), self.phone.looking.clone());
        thread::spawn(move || {
            let look = PhoneLook { status: gateway::status(&paths), phones: phones(&paths) };
            drop(looking);
            let _ = tx.send(Answer::Look(look));
        });
    }

    /// Each second: looks while someone could see a change, and shows what came back.
    pub(crate) fn tick_phone(&mut self, ui: &mut Ui) {
        while let Ok(answer) = self.phone.rx.try_recv() {
            match answer {
                Answer::Look(look) => {
                    if self.phone.code.waits(ui) {
                        let new = look.phones.iter().find(|t| !self.phone.before.contains(&(t.device.clone(), t.created)));
                        if let Some(phone) = new {
                            self.phone.shared.turned_on.store(false, Ordering::SeqCst);
                            self.phone.code.paired(ui, &phone.device);
                        }
                    }
                    self.phone.look = Some(look);
                    self.show_phone_card(ui);
                }
                Answer::Offer { attempt, before, said } => {
                    if self.phone.code.is_open(ui) && attempt == self.phone.shared.attempt.load(Ordering::SeqCst) {
                        self.phone.before = before;
                        self.phone.code.offer(ui, said);
                    }
                }
                Answer::Failed(why) => self.tell(ui, why),
            }
        }
        self.phone.code.tick(ui);
        let in_settings = self.state.view == ViewMode::Settings && self.tick_counter.is_multiple_of(LOOK_EVERY);
        if in_settings || self.phone.code.waits(ui) {
            self.look_at_phones();
        }
    }

    pub(crate) fn show_phone_card(&mut self, ui: &mut Ui) {
        if let Some(look) = &self.phone.look {
            self.ids.phone.show(ui, look, self.phone.renew_asked, &self.state.palette);
            let mark = match look.status {
                GatewayStatus::On { .. } if look.status.is_on_a_network() => PageMark::Well,
                GatewayStatus::Closed(_) => PageMark::Look,
                _ => PageMark::None,
            };
            self.state.mark_settings_page(ui, &self.ids, SetPage::Phones, mark);
        }
    }

    /// Takes an event if it is the dialog's or the card's.
    pub(crate) fn on_phone_event(&mut self, ui: &mut Ui, ev: UiEvent) -> bool {
        match self.phone.code.handle(ui, ev) {
            Said::Ignored => {}
            Said::Again => {
                let shown = self.config.phone.projects.iter().flatten().filter(|t| !t.hidden).count();
                self.phone.code.open(ui, shown);
                self.ask_for_code();
                return true;
            }
            Said::Copy(text) => {
                self.copy_text_with_toast(ui, &text, "Copied. Paste it on the other PC, in Settings, Phones.".into());
                return true;
            }
            Said::Closed => {
                self.leave_code();
                return true;
            }
        }
        let UiEvent::Clicked(id) = ev else { return false };
        let sure = std::mem::replace(&mut self.phone.renew_asked, false);
        let card = &self.ids.phone;
        let paths = self.base_paths.clone();
        if id == card.add {
            self.open_phone_projects(ui, true);
        } else if id == card.projects {
            self.open_phone_projects(ui, false);
        } else if id == card.switch {
            let off = self.phone.look.as_ref().is_some_and(|l| l.status == GatewayStatus::Off);
            self.change_phones(ui, move || if off { gateway::turn_on_for_phones(&paths) } else { gateway::turn_off(&paths) }.map(drop));
        } else if id == card.renew && !sure {
            self.phone.renew_asked = true;
        } else if id == card.renew {
            self.change_phones(ui, move || gateway::renew(&paths).map(drop));
        } else if let Some(device) = card.level.iter().find(|(b, _)| *b == id).map(|(_, d)| d.clone()) {
            let now = self.phone.look.iter().flat_map(|l| &l.phones).find(|t| t.device == device).map(|t| t.level);
            let next = if now == Some(gateway::Level::Watch) { gateway::Level::Full } else { gateway::Level::Watch };
            self.change_phones(ui, move || Store::open(&paths)?.set_level(&device, next).map(drop));
        } else if let Some(device) = card.remove.iter().find(|(b, _)| *b == id).map(|(_, d)| d.clone()) {
            self.change_phones(ui, move || Store::open(&paths)?.revoke(&device).map(drop));
        } else {
            if sure {
                self.show_phone_card(ui);
            }
            return false;
        }
        self.show_phone_card(ui);
        true
    }

    fn change_phones(&mut self, ui: &mut Ui, change: impl FnOnce() -> Result<(), String> + Send + 'static) {
        if let Some(look) = self.phone.look.as_mut() {
            look.status = GatewayStatus::Changing;
        }
        self.show_phone_card(ui);
        let paths = self.base_paths.clone();
        let tx = self.phone.tx.clone();
        self.phone.work(move |_| {
            if let Err(why) = change() {
                let _ = tx.send(Answer::Failed(why));
            }
            Some(Answer::Look(PhoneLook { status: gateway::status(&paths), phones: phones(&paths) }))
        });
    }

    fn tell(&mut self, ui: &mut Ui, words: String) {
        self.state.toast = Some(words);
        self.state.refresh_banner(ui, &self.ids);
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{test_app, TempStateDir};
    use super::*;
    use crate::project_picker::Outcome;
    use crate::ui::tests_fixtures::{make_session, multi_repo_snapshot};
    use hearth_core::gateway::{Level, TokenRec};
    use hearth_core::machine::MachineProject;
    use hearth_core::{Provider, SessionStatus};
    use std::time::{Duration, Instant};

    /// Sessions of these projects, each in `<root>/<name>`.
    fn app_with(tmp: &TempStateDir, names: &[&str]) -> (Ui, HearthApp) {
        let mut snap = multi_repo_snapshot();
        snap.repos.clear();
        snap.all_sessions.clear();
        for (i, name) in names.iter().enumerate() {
            let short = name.rsplit('/').next().unwrap();
            let mut s = make_session(&format!("s-{i}"), Provider::Anthropic, short, "Claude Opus 5.6", "Fix the search", "Done", SessionStatus::Idle, 60 + i as i64 * 4_000);
            s.cwd = Some(format!("/work/{name}").into());
            snap.all_sessions.push(s);
        }
        test_app(tmp, snap, 1420.0, 860.0)
    }

    fn token(device: &str, created: i64, ago: i64) -> TokenRec {
        TokenRec { device: device.into(), scope: "read".into(), level: Level::Watch, created, last_used: chrono::Utc::now().timestamp() - ago }
    }

    fn on() -> GatewayStatus {
        GatewayStatus::On { addresses: vec!["127.0.0.1:7480".parse().unwrap(), "192.168.1.20:7480".parse().unwrap()], encrypted: true }
    }

    fn until(app: &mut HearthApp, ui: &mut Ui, what: &str, done: impl Fn(&HearthApp) -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !done(app) {
            assert!(Instant::now() < end, "{what}: {}", app.phone.code.state());
            thread::sleep(Duration::from_millis(20));
            app.tick_phone(ui);
        }
    }

    #[test]
    fn the_list_starts_with_the_projects_ticked_and_leaves_private_ones_out() {
        let tmp = TempStateDir::new("phone-list");
        let (mut ui, mut app) = app_with(&tmp, &["orchard", "vault", "house", "house/diary"]);
        save_config_guarded(&tmp.paths, |cfg| cfg.machine.projects = vec![MachineProject { path: "/work/vault".into(), private: true, ..Default::default() }]).unwrap();
        app.open_phone_projects(&mut ui, false);
        let mut names: Vec<&str> = app.phone.listed.iter().map(|(n, _)| n.as_str()).collect();
        names.sort_unstable();
        assert_eq!(names, ["diary", "house", "orchard"]);
        let done = app.projects.key(&mut ui, hyperpane::widgets::Key::Enter, hyperpane::widgets::Mods::NONE);
        assert_eq!(done, Outcome::Phone { off: vec!["house".into()], adding: false }, "a folder around another project waits for its tick");
        app.finish_projects(&mut ui, Outcome::Phone { off: vec!["diary".into()], adding: false });
        let cfg = HearthConfig::load_strict(&tmp.paths).unwrap();
        assert_eq!(["/work/orchard", "/work/house", "/work/house/diary", "/work/vault"].map(|p| cfg.phone_tick(p)), [Tick::On, Tick::On, Tick::Off, Tick::Private]);
        assert_eq!((cfg.machine.projects.len(), cfg.gateway.enabled), (1, false), "nothing else changes, and nothing is turned on");
        assert_eq!(app.state.toast.as_deref(), Some("Your phones show 2 projects now."));
        // Opened again it stands as it was left.
        app.open_phone_projects(&mut ui, false);
        let done = app.projects.key(&mut ui, hyperpane::widgets::Key::Enter, hyperpane::widgets::Mods::NONE);
        assert_eq!(done, Outcome::Phone { off: vec!["diary".into()], adding: false });
    }

    #[test]
    fn without_a_project_or_with_none_ticked_no_code_is_shown() {
        let tmp = TempStateDir::new("phone-none");
        let (mut ui, mut app) = app_with(&tmp, &[]);
        app.open_phone_projects(&mut ui, true);
        assert!(!app.projects.is_open(&ui) && app.state.toast.as_deref().unwrap().contains("no project yet"));
        let (mut ui, mut app) = app_with(&tmp, &["orchard"]);
        save_config_guarded(&tmp.paths, |cfg| cfg.set_phone_projects(&[])).unwrap();
        app.open_phone_projects(&mut ui, true);
        assert_eq!(app.projects.key(&mut ui, hyperpane::widgets::Key::Enter, hyperpane::widgets::Mods::NONE), Outcome::Handled);
        assert!(app.projects.is_open(&ui) && !app.phone.code.is_open(&ui));
    }

    /// With no service in this folder: the real calls, and what they say when they cannot work.
    #[test]
    fn a_code_that_cannot_be_given_says_why_and_leaves_the_connection_off() {
        let tmp = TempStateDir::new("phone-offer");
        let (mut ui, mut app) = app_with(&tmp, &["orchard"]);
        app.open_phone_projects(&mut ui, true);
        app.finish_projects(&mut ui, Outcome::Phone { off: Vec::new(), adding: true });
        assert_eq!(app.phone.code.state(), "opening");
        until(&mut app, &mut ui, "no answer", |a| a.phone.code.state() != "opening");
        assert!(app.phone.code.state().starts_with("failed: Hearth's service does not run."), "{}", app.phone.code.state());
        let enabled = || HearthConfig::load_strict(&tmp.paths).unwrap().gateway.enabled;
        assert!(enabled());
        let close = app.phone.code.buttons().0.unwrap();
        assert!(app.on_phone_event(&mut ui, UiEvent::Clicked(close)) && !app.phone.code.is_open(&ui));
        until(&mut app, &mut ui, "it stays on", |_| !enabled());
    }

    #[test]
    fn the_dialog_names_the_phone_that_came_and_not_one_that_was_there() {
        let tmp = TempStateDir::new("phone-came");
        let (mut ui, mut app) = app_with(&tmp, &["orchard"]);
        // No look of its own in between: it would find the connection off.
        let _looking = app.phone.looking.clone();
        app.phone.code.open(&mut ui, 1);
        let send = |app: &mut HearthApp, ui: &mut Ui, answer| {
            app.phone.tx.send(answer).unwrap();
            app.tick_phone(ui);
        };
        let text = || Ok("HEARTH1/A/B/7480/192.168.1.20".to_string());
        send(&mut app, &mut ui, Answer::Offer { attempt: 9, before: Vec::new(), said: text() });
        assert_eq!(app.phone.code.state(), "opening", "the answer to an older question");
        send(&mut app, &mut ui, Answer::Offer { attempt: 0, before: vec![("pixel-8".into(), 100)], said: text() });
        let look = |phones| Answer::Look(PhoneLook { status: on(), phones });
        send(&mut app, &mut ui, look(vec![token("pixel-8", 100, 5)]));
        assert_eq!(app.phone.code.state(), "code");
        send(&mut app, &mut ui, look(vec![token("pixel-8", 200, 5)]));
        assert_eq!(app.phone.code.state(), "paired: pixel-8", "the same phone, paired anew");
        assert_eq!(app.ids.phone.said(&ui), ("On".into(), "On, encrypted. Phones reach this PC at 192.168.1.20:7480.".into()));
        assert_eq!(app.ids.phone.remove.len(), 1);
    }

    #[test]
    fn a_new_certificate_needs_two_presses_and_another_press_forgets_the_first() {
        let tmp = TempStateDir::new("phone-renew");
        let (mut ui, mut app) = app_with(&tmp, &["orchard"]);
        app.phone.look = Some(PhoneLook { status: on(), phones: vec![token("pixel-8", 1, 5)] });
        app.show_phone_card(&mut ui);
        let renew = app.ids.phone.renew;
        assert!(app.on_phone_event(&mut ui, UiEvent::Clicked(renew)));
        assert_eq!((ui.nodes[renew].text(), app.phone.look.as_ref().unwrap().status.clone()), ("Remove All Phones and Renew", on()));
        assert!(!app.on_phone_event(&mut ui, UiEvent::Clicked(app.ids.set.check)));
        assert_eq!(ui.nodes[renew].text(), "New Certificate\u{2026}");
    }

    #[test]
    fn a_phone_only_watches_until_the_person_lets_it_answer_here() {
        let tmp = TempStateDir::new("phone-level");
        let (mut ui, mut app) = app_with(&tmp, &["orchard"]);
        app.state.switch_view(&mut ui, &mut app.ids, ViewMode::Settings);
        let mut full = token("pixel-8", 1, 20);
        full.level = Level::Full;
        let show = |ui: &mut Ui, app: &mut HearthApp, phones: Vec<TokenRec>| {
            app.phone.look = Some(PhoneLook { status: on(), phones });
            app.show_phone_card(ui);
            let button = app.ids.phone.level[0].0;
            (button, ui.nodes[button].text().to_string())
        };
        let (button, words) = show(&mut ui, &mut app, vec![token("pixel-8", 1, 20)]);
        assert_eq!(words, "Let It Answer");
        // The same button says the other thing once the PC has changed it, so the keyboard keeps its place.
        assert_eq!(show(&mut ui, &mut app, vec![full]), (button, "Only Watch".to_string()));
        assert!(app.on_phone_event(&mut ui, UiEvent::Clicked(button)));
        assert_eq!(app.phone.look.as_ref().unwrap().status, GatewayStatus::Changing);
    }

    #[test]
    fn phone_pictures() {
        let Some(dir) = std::env::var_os("HEARTH_PHONE_PICTURES").map(std::path::PathBuf::from) else { return };
        std::fs::create_dir_all(&dir).unwrap();
        let names = ["orchard", "lantern-api", "tidepool", "paper-kite", "night-market", "field-notes"];
        for zoom in [1.0, 1.3] {
            let tmp = TempStateDir::new("phone-pictures");
            let (mut ui, mut app) = app_with(&tmp, &names);
            app.state.switch_view(&mut ui, &mut app.ids, ViewMode::Settings);
            app.phone.look = Some(PhoneLook { status: on(), phones: vec![TokenRec { level: Level::Full, ..token("pixel-8", 1, 20) }, token("kitchen-tablet", 1, 90_000)] });
            app.show_phone_card(&mut ui);
            app.state.open_settings_page(&mut ui, &app.ids, SetPage::Phones);
            let draw = |ui: &mut Ui, app: &mut HearthApp, file: &str| {
                crate::theme::set_zoom(zoom);
                app.zoom_pass.sync(ui);
                ui.layout();
                ui.scroll_into_view(app.ids.phone.switch);
                let (_, map) = hyperpane::skia::render_offscreen(ui, 1420, 860, 1.0);
                let file = dir.join(format!("{file}-{zoom}.png"));
                crate::platform_os::write_png(&file, map.width(), map.height(), map.data()).unwrap();
                crate::theme::set_zoom(1.0);
            };
            draw(&mut ui, &mut app, "1-card");
            app.open_phone_projects(&mut ui, true);
            draw(&mut ui, &mut app, "2-projects");
            app.projects.close(&mut ui);
            app.phone.code.open(&mut ui, 6);
            app.phone.code.offer(&mut ui, Ok("HEARTH1/ABCDEFGHIJKLMNOPQRSTUVWXYZ234567ABCDEFGHIJKLMNOPQRST/0F3A5C7E9B1D2F4A6C8E/7480/192.168.1.20".into()));
            draw(&mut ui, &mut app, "3-code");
            app.phone.code.paired(&mut ui, "pixel-8");
            draw(&mut ui, &mut app, "4-paired");
        }
    }
}
