//! The other PCs this one watches: connecting to them, and what they tell on its way to the window. It only reads; each
//! PC is asked while somebody could see the answer.

use super::HearthApp;
use crate::ui::{OtherPc, PcState, ViewMode};
use hearth_core::gateway::{self, Link, MachineEntry, OtherSession, Said};
use hyperpane::widgets::{Ui, UiEvent};
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::SystemTime;

pub(crate) enum Answer {
    List(Result<Vec<MachineEntry>, String>),
    Added(Result<String, String>),
    Removed(Result<(), String>),
}

struct Watched {
    entry: MachineEntry,
    link: Option<Link>,
    state: PcState,
    sessions: Vec<OtherSession>,
}

pub(crate) struct OtherSide {
    tx: Sender<Answer>,
    rx: Receiver<Answer>,
    pcs: Vec<Watched>,
    /// The list's file as it was read last.
    file: Option<SystemTime>,
    /// A code is being tried.
    busy: bool,
    /// The conversation that was asked for, and the number of the request.
    asked: Option<(u64, String, u64)>,
}

fn key_of(m: &MachineEntry) -> u64 {
    m.fingerprint.as_ref().and_then(|f| u64::from_str_radix(f.get(..16)?, 16).ok()).unwrap_or_else(|| {
        let mut h = DefaultHasher::new();
        m.name.hash(&mut h);
        h.finish()
    })
}

impl OtherSide {
    pub(crate) fn new() -> OtherSide {
        let (tx, rx) = mpsc::channel();
        OtherSide { tx, rx, pcs: Vec::new(), file: None, busy: false, asked: None }
    }

    fn work(&self, work: impl FnOnce() -> Answer + Send + 'static) {
        let tx = self.tx.clone();
        thread::spawn(move || tx.send(work()));
    }

    /// One that is as it was goes on; the others begin anew.
    fn take(&mut self, list: Vec<MachineEntry>) {
        let mut before: HashMap<u64, Watched> = self.pcs.drain(..).map(|w| (key_of(&w.entry), w)).collect();
        for entry in list {
            let kept = before.remove(&key_of(&entry));
            let same = kept.as_ref().is_some_and(|w| w.entry == entry && w.state != PcState::Again);
            let sessions = kept.as_ref().map(|w| w.sessions.clone()).unwrap_or_default();
            let new = |entry: MachineEntry| Watched { link: Some(Link::new(&entry)), entry, state: PcState::Connecting, sessions };
            self.pcs.push(if let Some(w) = kept.filter(|_| same) { w } else { new(entry) });
        }
        // A new link has not been asked for a conversation yet.
        self.asked = None;
    }

    fn look(&self) -> Vec<OtherPc> {
        self.pcs.iter().map(|w| OtherPc { key: key_of(&w.entry), name: w.entry.name.clone(), state: w.state, sessions: w.sessions.clone() }).collect()
    }
}

impl HearthApp {
    /// Each second.
    pub(crate) fn tick_other_pcs(&mut self, ui: &mut Ui) {
        let written = std::fs::metadata(self.base_paths.hearth_state_dir.join("machines.json")).and_then(|m| m.modified()).ok();
        if written != self.others.file {
            // Also after `hearth machines` in a terminal.
            self.others.file = written;
            let paths = self.base_paths.clone();
            self.others.work(move || Answer::List(gateway::list_machines(&paths)));
        }
        while let Ok(answer) = self.others.rx.try_recv() {
            self.on_other_answer(ui, answer);
        }
        let seen = self.state.other.shown.is_some() || self.state.other_talk().is_some() || self.state.view == ViewMode::Settings || self.ids.filters.open.is_some();
        let mut heard = Vec::new();
        for w in &self.others.pcs {
            let link = w.link.as_ref().filter(|_| seen || w.state == PcState::Connecting);
            heard.push((key_of(&w.entry), link.map(Link::hear).unwrap_or_default()));
        }
        for (key, said) in heard {
            self.on_said(ui, key, said);
        }
        self.show_other_pcs(ui);
        self.ask_for_other_talk();
    }

    fn on_said(&mut self, ui: &mut Ui, key: u64, all: Vec<Said>) {
        for said in all {
            let number = self.others.asked.as_ref().filter(|a| a.0 == key).map(|a| a.2);
            let Some(w) = self.others.pcs.iter_mut().find(|w| key_of(&w.entry) == key) else { return };
            match said {
                Said::Sessions(sessions) => w.sessions = sessions,
                Said::Reached => w.state = PcState::Reached,
                Said::Lost => w.state = PcState::Lost,
                Said::PutOut => {
                    (w.link, w.state, w.sessions) = (None, PcState::Again, Vec::new());
                    if self.state.other.shown == Some(key) || self.state.other_talk().is_some_and(|t| t.0 == key) {
                        let words = format!("{} no longer lets this PC look. Connect it again in Settings, Phones.", w.entry.name);
                        self.say_other(ui, words);
                    }
                }
                Said::Page(n, page) if Some(n) == number => self.state.add_other_page(ui, &mut self.ids, Some(page)),
                Said::NoPage(n) if Some(n) == number => self.state.add_other_page(ui, &mut self.ids, None),
                Said::Page(..) | Said::NoPage(_) => {}
            }
        }
    }

    fn show_other_pcs(&mut self, ui: &mut Ui) {
        let look = self.others.look();
        self.ids.other_card.show(ui, &look, &self.state.palette);
        self.state.set_other_pcs(ui, &mut self.ids, look);
    }

    /// Asks for the conversation that is open, once, and for none when it was left.
    fn ask_for_other_talk(&mut self) {
        let wanted = self.state.other_talk().map(|(pc, id)| (pc, id.to_string()));
        if self.others.asked.as_ref().map(|(pc, id, _)| (*pc, id.clone())) == wanted {
            return;
        }
        if wanted.is_none() {
            self.state.close_other_talk();
        }
        self.others.asked = None;
        for w in &mut self.others.pcs {
            let Some(link) = &mut w.link else { continue };
            let id = wanted.as_ref().filter(|(pc, _)| *pc == key_of(&w.entry)).map(|(_, id)| id.clone());
            let n = link.talk(id.as_deref());
            if let Some(id) = id {
                self.others.asked = Some((key_of(&w.entry), id, n));
            }
        }
    }

    fn on_other_answer(&mut self, ui: &mut Ui, answer: Answer) {
        match answer {
            Answer::List(Ok(list)) => self.others.take(list),
            Answer::List(Err(why)) => self.ids.other_card.say(ui, Err(&why), &self.state.palette),
            Answer::Added(done) => {
                self.others.busy = false;
                self.ids.other_card.show_busy(ui, false);
                let words = done.as_ref().map(|name| format!("Connected to {name}. To see its sessions, open Filters above your sessions and choose it."));
                self.ids.other_card.say(ui, words.as_deref().map_err(|why| why.as_str()), &self.state.palette);
                if done.is_ok() {
                    ui.set_field_text(self.ids.other_card.field, "");
                    // Read again, also when the file says the same as before.
                    self.others.file = None;
                }
            }
            Answer::Removed(done) => {
                self.others.file = None;
                if let Err(why) = done {
                    self.ids.other_card.say(ui, Err(&why), &self.state.palette);
                }
            }
        }
    }

    /// Takes an event if it is the card's or the other PC's list's.
    pub(crate) fn on_other_event(&mut self, ui: &mut Ui, ev: UiEvent) -> bool {
        let (UiEvent::Clicked(id) | UiEvent::Submit(id)) = ev else { return false };
        let card = &self.ids.other_card;
        if id == card.connect || id == card.field {
            self.connect_other_pc(ui);
        } else if let Some(name) = card.remove.iter().find(|(b, _)| *b == id).map(|(_, n)| n.clone()) {
            // It stops now; its key takes a moment to go.
            self.others.pcs.retain(|w| w.entry.name != name);
            self.show_other_pcs(ui);
            self.ids.other_card.say(ui, Ok(""), &self.state.palette);
            let paths = self.base_paths.clone();
            self.others.work(move || Answer::Removed(gateway::remove_machine(&paths, &name)));
        } else if let Some((_, sid)) = self.ids.other_rows.iter().find(|(row, _)| *row == id).cloned() {
            self.state.open_other_talk(ui, &mut self.ids, &sid);
            self.ask_for_other_talk();
        } else {
            return false;
        }
        true
    }

    fn connect_other_pc(&mut self, ui: &mut Ui) {
        let code = ui.field_text(self.ids.other_card.field).trim().to_string();
        if self.others.busy || code.is_empty() {
            return;
        }
        self.others.busy = true;
        self.ids.other_card.show_busy(ui, true);
        self.ids.other_card.say(ui, Ok(""), &self.state.palette);
        let (paths, me) = (self.base_paths.clone(), self.config.machine.effective_name());
        self.others.work(move || Answer::Added(gateway::add_machine(&paths, &code, &me)));
    }

    fn say_other(&mut self, ui: &mut Ui, words: String) {
        self.state.toast = Some(words);
        self.state.refresh_banner(ui, &self.ids);
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{test_app, TempStateDir};
    use super::*;
    use crate::ui::tests_fixtures::multi_repo_snapshot;
    use crate::ui::{FilterAct, SessionShow, SetPage};
    use hearth_core::gateway::{OtherItem, OtherPage, Who};
    use hearth_core::Provider;
    use hyperpane::widgets::Id;
    use std::time::{Duration, Instant};

    fn entry(name: &str, fingerprint: &str) -> MachineEntry {
        MachineEntry { name: name.into(), addresses: vec!["192.168.1.30:7480".parse().unwrap()], fingerprint: Some(fingerprint.repeat(64)) }
    }

    fn session(id: &str, title: &str, project: &str, needs_you: bool, doing: Option<&str>, minutes: i64) -> OtherSession {
        OtherSession {
            id: id.into(),
            title: title.into(),
            project: project.into(),
            provider: Provider::Anthropic,
            needs_you,
            doing: doing.map(Into::into),
            last: Some(chrono::Utc::now() - chrono::Duration::minutes(minutes)),
        }
    }

    /// As if the PC had been read: no test opens a connection.
    fn watch(ui: &mut Ui, app: &mut HearthApp, name: &str, fingerprint: &str, sessions: Vec<OtherSession>) -> u64 {
        let entry = entry(name, fingerprint);
        let key = key_of(&entry);
        app.others.pcs.push(Watched { entry, link: None, state: PcState::Connecting, sessions: Vec::new() });
        app.on_said(ui, key, vec![Said::Sessions(sessions), Said::Reached]);
        app.show_other_pcs(ui);
        key
    }

    fn some() -> Vec<OtherSession> {
        vec![
            session("w-1", "Tidy the paper kites", "paper-kite", false, None, 200),
            session("w-2", "Fix the lantern", "lantern-api", false, Some("Runs the tests"), 1),
            session("w-3", "Name the harbour", "paper-kite", true, Some("Waiting for your answer"), 5),
            session("w-4", "Old notes", "field-notes", false, None, 9_000),
        ]
    }

    fn rows(app: &HearthApp) -> Vec<&str> {
        app.ids.other_rows.iter().map(|(_, id)| id.as_str()).collect()
    }

    fn press(ui: &mut Ui, app: &mut HearthApp, id: Id) {
        assert!(app.on_other_event(ui, UiEvent::Clicked(id)));
    }

    /// The panel's choices, by name; opened for the look and closed again.
    fn choose(ui: &mut Ui, app: &mut HearthApp, wanted: impl Fn(&FilterAct) -> bool) -> bool {
        app.state.toggle_filters(ui, &mut app.ids);
        let row = app.ids.filters.open.as_ref().unwrap().rows.iter().find(|(_, act)| wanted(act)).map(|(b, _)| *b);
        if let Some(row) = row {
            assert!(app.state.handle_filter_event(ui, &mut app.ids, &UiEvent::Clicked(row)));
        }
        app.state.close_filters(ui, &mut app.ids);
        row.is_some()
    }

    fn all_text(ui: &Ui, of: Id) -> String {
        let node = &ui.nodes[of];
        std::iter::once(node.text().to_string()).chain(node.children.clone().into_iter().map(|c| all_text(ui, c))).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn the_filters_offer_another_pc_only_when_one_is_connected_and_its_sessions_take_the_lists_place() {
        let tmp = TempStateDir::new("other-list");
        let (mut ui, mut app) = test_app(&tmp, multi_repo_snapshot(), 1420.0, 860.0);
        assert!(!choose(&mut ui, &mut app, |a| matches!(a, FilterAct::Pc(_))));
        let own = app.ids.thread_rows.len();
        assert!(own > 0);
        let key = watch(&mut ui, &mut app, "Workshop", "a", some());
        assert_eq!(app.ids.thread_rows.len(), own, "nothing changes before it is chosen");
        assert!(choose(&mut ui, &mut app, |a| *a == FilterAct::Pc(Some(key))));
        assert!(app.ids.thread_rows.is_empty() && app.ids.repo_new_buttons.is_empty());
        assert_eq!(rows(&app), ["w-3", "w-1", "w-2", "w-4"], "by project, those that ask and work first");
        assert!(rows(&app).iter().all(|id| app.state.snapshot.find_session(id).is_none()));
        app.state.set_show(&mut ui, &mut app.ids, SessionShow::Waiting);
        assert_eq!(rows(&app), ["w-3"]);
        app.state.set_show(&mut ui, &mut app.ids, SessionShow::Working);
        assert_eq!(rows(&app), ["w-2"]);
        app.state.set_show(&mut ui, &mut app.ids, SessionShow::Recent);
        app.state.set_search_query(&mut ui, &mut app.ids, "NOTES".into());
        assert_eq!(rows(&app), ["w-4"]);
        app.state.set_search_query(&mut ui, &mut app.ids, String::new());
        // Out of reach, it says so and keeps what it knew.
        app.on_said(&mut ui, key, vec![Said::Lost]);
        app.show_other_pcs(&mut ui);
        assert_eq!(rows(&app).len(), 4);
        assert!(all_text(&ui, app.ids.sidebar_threads_list).contains("Workshop does not answer."));
        let chip = app.ids.filters.chip_buttons[0];
        assert_eq!(chip.1, FilterAct::Pc(None));
        assert!(app.state.handle_filter_event(&mut ui, &mut app.ids, &UiEvent::Clicked(chip.0)));
        assert_eq!((app.ids.thread_rows.len(), rows(&app).len()), (own, 0));
    }

    #[test]
    fn a_conversation_of_another_pc_is_only_text_and_nothing_can_be_sent() {
        let tmp = TempStateDir::new("other-talk");
        let (mut ui, mut app) = test_app(&tmp, multi_repo_snapshot(), 1420.0, 860.0);
        let own = app.state.selected_session_id.clone().unwrap();
        let key = watch(&mut ui, &mut app, "Workshop", "a", some());
        choose(&mut ui, &mut app, |a| *a == FilterAct::Pc(Some(key)));
        let row = app.ids.other_rows[0].0;
        press(&mut ui, &mut app, row);
        assert_eq!((app.state.other_talk(), app.state.selected_session().is_none()), (Some((key, "w-3")), true));
        let said = |who, text: &str| OtherItem { who, text: text.into(), at: None };
        let evil = "Open [this](file:///C:/Windows/notes.txt) or https://example.com\n\n![x](C:\\shots\\a.png)\n\nC:\\shots\\b.png";
        let page = OtherPage {
            items: vec![said(Who::Person, "Name it"), said(Who::Tool, "Read · C:\\code\\x.rs"), said(Who::Tool, "Bash · del x"), said(Who::Agent, evil)],
            questions: vec![("Which name?".into(), vec!["Harbour".into(), "Quay".into()])],
            fresh: true,
            ..OtherPage::default()
        };
        app.others.asked = Some((key, "w-3".into(), 7));
        app.on_said(&mut ui, key, vec![Said::Page(6, OtherPage { items: vec![said(Who::Agent, "of another")], fresh: true, ..OtherPage::default() })]);
        assert!(all_text(&ui, app.ids.insp_messages_list).contains("Reading the conversation"));
        app.on_said(&mut ui, key, vec![Said::Page(7, page)]);
        let text = all_text(&ui, app.ids.insp_messages_list);
        for part in ["Name it", "2 tools", "Asks you. Answer it on Workshop.", "Which name?", "Quay"] {
            assert!(text.contains(part), "{part}: {text}");
        }
        assert!(!text.contains("of another"));
        let ids = &app.ids;
        assert!(ids.message_link_buttons.is_empty() && ids.image_preview_buttons.is_empty() && ids.feed_thumb_canvases.is_empty() && ids.message_copy_buttons.is_empty());
        let feed = ui.nodes[ids.insp_messages_list].children.clone();
        assert!(feed.iter().all(|n| !ids.context_targets.contains_key(n)), "no menu offers to run or open something of it");
        // The box is gone, and what is in it goes nowhere.
        ui.layout();
        assert_eq!(ui.nodes[ids.composer].rect.h, 0.0);
        assert!(all_text(&ui, app.ids.view_focus).contains("This conversation is on Workshop. Here you can only read it."));
        assert_eq!(ui.nodes[ids.aux_pane].rect.w, 0.0, "the Inspector knows nothing of it");
        ui.set_field_text(app.ids.composer, "send me");
        app.handle_send_selected(&mut ui);
        app.handle_queue_explicit(&mut ui);
        app.handle_race_both(&mut ui);
        app.handle_new_session(&mut ui, Provider::Anthropic);
        ui.focus(None, false);
        app.run_command(&mut ui, hearth_core::keymap::Command::Compose);
        assert_ne!(ui.focused, Some(app.ids.composer), "nobody writes in a box that does not show");
        assert_eq!((ui.field_text(app.ids.composer), app.state.runs.banner_run(None).is_none()), ("send me", true));
        ui.set_field_text(app.ids.composer, "");
        // More comes under it.
        app.on_said(&mut ui, key, vec![Said::Page(7, OtherPage { items: vec![said(Who::Agent, "Quay it is")], ..OtherPage::default() })]);
        let text = all_text(&ui, app.ids.insp_messages_list);
        assert!(text.contains("Name it") && text.contains("Quay it is") && !text.contains("Which name?"), "{text}");
        // This PC's next look at its own sessions leaves it open; a session of this PC takes its place.
        let snap = app.state.snapshot.clone();
        app.state.apply_snapshot(&mut ui, &mut app.ids, snap);
        assert!(app.state.other_talk().is_some());
        app.state.open_session_in_focus(&mut ui, &mut app.ids, own.clone());
        ui.layout();
        assert!(app.state.other_talk().is_none() && app.state.other.shown.is_none() && ui.nodes[app.ids.composer].rect.h > 0.0 && ui.nodes[app.ids.aux_pane].rect.w > 0.0);
        assert_eq!(app.state.selected_session_id, Some(own));
    }

    #[test]
    fn a_pc_that_was_removed_there_leaves_the_window_and_says_what_to_do() {
        let tmp = TempStateDir::new("other-out");
        let (mut ui, mut app) = test_app(&tmp, multi_repo_snapshot(), 1420.0, 860.0);
        let key = watch(&mut ui, &mut app, "Workshop", "a", some());
        choose(&mut ui, &mut app, |a| *a == FilterAct::Pc(Some(key)));
        let row = app.ids.other_rows[0].0;
        press(&mut ui, &mut app, row);
        app.on_said(&mut ui, key, vec![Said::PutOut]);
        app.show_other_pcs(&mut ui);
        assert!(app.state.other_talk().is_none() && app.state.other.shown.is_none() && !app.ids.thread_rows.is_empty() && rows(&app).is_empty());
        assert!(app.state.toast.as_deref().unwrap().contains("Workshop no longer lets this PC look."));
        assert!(all_text(&ui, app.ids.view_settings).contains("Connect it again with a new code"));
        assert!(!choose(&mut ui, &mut app, |a| matches!(a, FilterAct::Pc(_))));
    }

    #[test]
    fn a_code_that_does_not_work_says_why_and_remove_takes_a_pc_away_at_once() {
        let tmp = TempStateDir::new("other-card");
        let (mut ui, mut app) = test_app(&tmp, multi_repo_snapshot(), 1420.0, 860.0);
        let (field, connect) = (app.ids.other_card.field, app.ids.other_card.connect);
        press(&mut ui, &mut app, connect);
        assert!(!app.others.busy, "an empty field asks for nothing");
        let tried = |ui: &mut Ui, app: &mut HearthApp, code: &str| {
            ui.set_field_text(field, code);
            press(ui, app, connect);
            assert_eq!((app.others.busy, ui.nodes[connect].text()), (true, "Connecting\u{2026}"));
            let end = Instant::now() + Duration::from_secs(10);
            while app.others.busy {
                assert!(Instant::now() < end, "no answer");
                thread::sleep(Duration::from_millis(10));
                app.tick_other_pcs(ui);
            }
            assert_eq!(ui.nodes[connect].text(), "Connect");
            all_text(ui, app.ids.view_settings)
        };
        assert!(tried(&mut ui, &mut app, "hello").contains("no code of Hearth's"));
        // A test has no encrypted store, so there is nowhere to keep the key.
        let code = format!("HEARTH1/{}/0F3A0F3A0F3A0F3A0F3A/7480/192.168.1.20", "A".repeat(52));
        assert!(tried(&mut ui, &mut app, &code).contains("encrypted store"));
        assert_eq!(ui.field_text(field), code, "it stays, to be tried again");

        // The list is read from its file, also what a terminal wrote.
        let state = &tmp.paths.hearth_state_dir;
        std::fs::create_dir_all(state).unwrap();
        std::fs::write(state.join("machines.json"), serde_json::to_string(&[entry("Workshop", "a"), entry("Attic", "b")]).unwrap()).unwrap();
        let end = Instant::now() + Duration::from_secs(10);
        while app.ids.other_card.remove.len() != 2 || app.others.pcs.iter().any(|w| w.state != PcState::Again) {
            assert!(Instant::now() < end, "without a key both say to connect again");
            thread::sleep(Duration::from_millis(10));
            app.tick_other_pcs(&mut ui);
        }
        let remove = app.ids.other_card.remove[0].0;
        press(&mut ui, &mut app, remove);
        assert_eq!(app.ids.other_card.remove.iter().map(|(_, n)| n.as_str()).collect::<Vec<_>>(), ["Attic"]);
        while gateway::list_machines(&tmp.paths).unwrap().len() != 1 {
            assert!(Instant::now() < end + Duration::from_secs(10), "it stays in the file");
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn other_pc_pictures() {
        let Some(dir) = std::env::var_os("HEARTH_PHONE_PICTURES").map(std::path::PathBuf::from) else { return };
        std::fs::create_dir_all(&dir).unwrap();
        for zoom in [1.0, 1.3] {
            let tmp = TempStateDir::new("other-pictures");
            let (mut ui, mut app) = test_app(&tmp, multi_repo_snapshot(), 1420.0, 860.0);
            let draw = |ui: &mut Ui, app: &mut HearthApp, file: &str| {
                crate::theme::set_zoom(zoom);
                app.zoom_pass.sync(ui);
                ui.layout();
                let (_, map) = hyperpane::skia::render_offscreen(ui, 1420, 860, 1.0);
                crate::platform_os::write_png(&dir.join(format!("other-{file}-{zoom}.png")), map.width(), map.height(), map.data()).unwrap();
                crate::theme::set_zoom(1.0);
            };
            let key = watch(&mut ui, &mut app, "Workshop", "a", some());
            watch(&mut ui, &mut app, "Attic", "b", Vec::new());
            app.on_said(&mut ui, key_of(&entry("Attic", "b")), vec![Said::Lost]);
            app.show_other_pcs(&mut ui);
            app.state.switch_view(&mut ui, &mut app.ids, ViewMode::Settings);
            app.state.open_settings_page(&mut ui, &app.ids, SetPage::Phones);
            draw(&mut ui, &mut app, "1-settings");
            choose(&mut ui, &mut app, |a| *a == FilterAct::Pc(Some(key)));
            let row = app.ids.other_rows[0].0;
            press(&mut ui, &mut app, row);
            app.others.asked = Some((key, "w-3".into(), 1));
            let said = |who, text: &str| OtherItem { who, text: text.into(), at: None };
            let page = OtherPage {
                items: vec![
                    said(Who::Person, "Find a name for the new harbour page."),
                    said(Who::Tool, "Read · harbour.md"),
                    said(Who::Agent, "Two names fit what is on the page:\n\n- **Harbour**, as it is called in the menu\n- **Quay**, which is shorter\n\nSee https://example.com for the old one."),
                ],
                questions: vec![("Which name do you want?".into(), vec!["Harbour".into(), "Quay".into()])],
                fresh: true,
                older: true,
                ..OtherPage::default()
            };
            app.on_said(&mut ui, key, vec![Said::Page(1, page)]);
            draw(&mut ui, &mut app, "2-conversation");
            app.state.toggle_filters(&mut ui, &mut app.ids);
            draw(&mut ui, &mut app, "3-filters");
        }
    }
}
