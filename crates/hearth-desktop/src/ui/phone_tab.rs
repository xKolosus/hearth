//! The Phone tab beside the conversation: an emulator or a phone by cable, live, to click in and type into. The phone
//! itself is `phone_screen`'s; here is what the tab looks like and what was asked in it.

use super::*;
use crate::phone_screen::{Button, Said};
use crate::theme::{btn, ghost_btn, leading, LINE_UI};
use hearth_core::phone_dev::{Device, Phones, Picture};

pub struct PhoneTabIds {
    pub tab: Id,
    view: Id,
    /// The buttons over the phone.
    bar: Id,
    name: Id,
    pub btn_back: Id,
    pub btn_home: Id,
    pub btn_pause: Id,
    pub btn_stop: Id,
    /// What can be shown, while nothing is.
    list: Id,
    pub screen: Id,
    rows: Vec<(Id, PhoneAct)>,
}

/// The picture on the phone's screen, which the tab draws.
pub type Shown = Rc<RefCell<Option<Image>>>;

/// What the person asked for in the tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PhoneAct {
    Look,
    Start(String),
    Show(Device),
    Key(Button),
    Pause(bool),
    Stop,
}

pub struct PhoneTab {
    /// The Phone tab is the one shown.
    pub on: bool,
    /// Waiting for the window to do it.
    pub acts: Vec<PhoneAct>,
    pub shown: Option<Device>,
    pub paused: bool,
    /// The agent that uses the shown phone now.
    leased: Option<String>,
    phones: Option<Phones>,
    busy: Option<String>,
    failed: Option<String>,
    picture: Shown,
}

pub(super) fn build_phone(ui: &mut Ui, side: Id, tab: Id, picture: &Shown, p: &Palette, f: &crate::theme::Fonts) -> PhoneTabIds {
    let view = ui.column(side, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)));
    ui.set_name(view, "A phone");
    let bar = ui.row(view, Style::new().w(Len::Fill(1.0)).h(Len::Px(38.0)).pad(8.0, 0.0, 8.0, 0.0).gap(5.0).cross(Align::Center));
    let mut button = |text: &str, name: &str| {
        let style = Style::new().h(Len::Px(CONTROL_H)).pad(9.0, 0.0, 9.0, 0.0).radius(RADII.control).fill(p.surface);
        let b = ui.button(bar, ghost_btn(text, f.sans_med, TEXT_SECONDARY, p.body, p), style);
        ui.set_name(b, name);
        b
    };
    let btn_back = button("Back", "The phone's Back");
    let btn_home = button("Home", "The phone's Home");
    let btn_pause = button("Pause", "Pause this phone");
    let btn_stop = button("Close", "Close this phone");
    let name = ui.text(bar, Label::new("", f.sans_med, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)).pad(4.0, 0.0, 4.0, 0.0));
    let list = ui.list(view, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).pad(14.0, 12.0, crate::theme::SCROLL_CLEARANCE, 12.0).gap(8.0));
    let (picture, edge, ground) = (Rc::clone(picture), p.hairline_strong, p.surface);
    let screen = ui.custom(
        view,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            let picture = picture.borrow();
            let size = picture.as_ref().map_or((9.0, 20.0), |i| (i.width as f32, i.height as f32));
            let at = place(r, size);
            c.fill_round_rect(at.inset(-5.0, -5.0, -5.0, -5.0), 14.0, ground);
            match &*picture {
                Some(image) => c.draw_image(image, at),
                None => c.fill_rect(at, Color::hex(0x000000)),
            }
            c.stroke_round_rect(at.inset(-5.0, -5.0, -5.0, -5.0), 14.0, edge, 1.0);
        }),
        Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).clickable(),
    );
    ui.set_name(screen, "The phone's screen");
    ui.set_visible(view, false);
    PhoneTabIds { tab, view, bar, name, btn_back, btn_home, btn_pause, btn_stop, list, screen, rows: Vec::new() }
}

/// Where a phone of this size is drawn in `r`: whole, in the middle, with room for its edge.
fn place(r: Rect, (w, h): (f32, f32)) -> Rect {
    let room = r.inset(14.0, 8.0, 14.0, 14.0);
    let k = (room.w / w).min(room.h / h).max(0.01);
    let (w, h) = (w * k, h * k);
    Rect::new(r.x + (r.w - w) / 2.0, room.y, w, h)
}

impl PhoneTab {
    pub fn new(picture: Shown) -> PhoneTab {
        PhoneTab { on: false, acts: Vec::new(), shown: None, paused: false, leased: None, phones: None, busy: None, failed: None, picture }
    }

    /// The place on the phone's screen at a point of the window, as parts of its width and height.
    pub fn at(&self, node: Rect, x: f32, y: f32) -> Option<(f32, f32)> {
        let picture = self.picture.borrow();
        let image = picture.as_ref()?;
        let on = place(node, (image.width as f32, image.height as f32));
        let (a, b) = ((x - on.x) / on.w, (y - on.y) / on.h);
        // A drag may end a little outside.
        ((-0.2..1.2).contains(&a) && (-0.2..1.2).contains(&b)).then_some((a.clamp(0.0, 1.0), b.clamp(0.0, 1.0)))
    }
}

impl RelayUiState {
    pub fn show_phone_tab(&mut self, ui: &mut Ui, ids: &mut Ids) {
        if self.phone_tab.shown.is_none() && self.phone_tab.busy.is_none() {
            self.phone_tab.acts.push(PhoneAct::Look);
        }
        self.show_pages_tab(ui, ids, false);
        self.phone_tab.on = true;
        self.list_phones(ui, ids);
        self.sync_pages(ui, ids);
    }

    /// The phone's screen can be seen now.
    pub fn phone_on_screen(&self) -> bool {
        self.phone_tab_seen() && self.phone_tab.shown.is_some() && !self.lightbox_open
    }

    pub fn phone_tab_seen(&self) -> bool {
        self.phone_tab.on && self.view == ViewMode::Focus && self.show_aux_pane
    }

    /// What the phone's threads told.
    pub fn hear_phone(&mut self, ui: &mut Ui, ids: &mut Ids, said: Said) {
        let t = &mut self.phone_tab;
        match said {
            Said::Phones(phones) => t.phones = Some(phones),
            Said::Busy(what) => (t.busy, t.failed) = (Some(what), None),
            Said::Shown(device) => (t.shown, t.paused, t.leased, t.busy, t.failed) = (Some(device), false, None, None, None),
            Said::Paused(on) => t.paused = on,
            Said::Leased(who) => t.leased = who,
            Said::Ended(why) => {
                (t.shown, t.paused, t.leased, t.busy, t.failed) = (None, false, None, None, why);
                *t.picture.borrow_mut() = None;
                t.acts.push(PhoneAct::Look);
            }
        }
        self.list_phones(ui, ids);
        self.sync_pages(ui, ids);
    }

    /// Its screen as it is now.
    pub fn draw_phone(&mut self, ui: &mut Ui, ids: &Ids, picture: Picture) {
        if self.phone_tab.shown.is_some() {
            *self.phone_tab.picture.borrow_mut() = Some(Image::premultiplied(picture.w, picture.h, picture.rgba));
            ui.mark_dirty(ids.phone_tab.screen);
        }
    }

    pub(super) fn sync_phone(&self, ui: &mut Ui, ids: &Ids) {
        let (t, i, p) = (&self.phone_tab, &ids.phone_tab, &self.palette);
        ui.set_fill(i.tab, t.on.then_some(p.selection));
        ui.set_color(i.tab, if t.on { p.ink } else { p.body });
        ui.set_name(i.tab, if t.on { "Phone tab, selected" } else { "Phone tab" });
        ui.set_visible(i.view, t.on);
        let shown = t.shown.is_some();
        let is_emu = t.shown.as_ref().is_some_and(Device::is_emulator);
        ui.set_visible(i.bar, shown);
        ui.set_visible(i.btn_pause, is_emu);
        ui.set_text(i.btn_pause, if t.paused { "Resume" } else { "Pause" });
        ui.set_name(i.btn_pause, if t.paused { "Resume this phone" } else { "Pause this phone" });
        ui.set_fill(i.btn_pause, Some(if t.paused { p.accent } else { p.surface }));
        ui.set_color(i.btn_pause, if t.paused { p.on_accent } else { p.body });
        ui.set_visible(i.screen, shown);
        ui.set_visible(i.list, !shown);
        let label = match (&t.shown, &t.leased, t.paused) {
            (Some(d), Some(_), _) => format!("{} \u{b7} agent driving", d.name),
            (Some(d), None, true) => format!("{} \u{b7} paused", d.name),
            (Some(d), None, false) => d.name.clone(),
            (None, ..) => String::new(),
        };
        ui.set_text(i.name, &label);
        ui.set_name(i.name, &t.leased.as_ref().map_or_else(|| label.clone(), |who| format!("{label}: {who}")));
    }

    fn list_phones(&mut self, ui: &mut Ui, ids: &mut Ids) {
        let (p, f, t) = (self.palette, fonts(), &self.phone_tab);
        let list = ids.phone_tab.list;
        ui.clear(list);
        ids.phone_tab.rows.clear();
        let say = |ui: &mut Ui, text: &str, ink: Color| {
            ui.paragraph(list, Paragraph::new(text, f.sans, TEXT_UI, ink).leading(leading(f.sans, LINE_UI)), Style::new().w(Len::Fill(1.0)).pad(0.0, 2.0, 0.0, 4.0));
        };
        if let Some(why) = &t.failed {
            say(ui, why, p.amber);
        }
        if let Some(what) = &t.busy {
            say(ui, what, p.body);
            return;
        }
        let Some(phones) = &t.phones else { return say(ui, "Looking for phones…", p.body) };
        if phones.sdk.is_none() {
            say(ui, "To show a phone here, this PC needs Android's own tools (the Android SDK). Hearth looks for them where Android Studio puts them, and in ANDROID_HOME.", p.body);
        } else if phones.connected.is_empty() && phones.emulators.is_empty() {
            say(ui, "No phone is connected and this PC has no emulator. Connect a phone by cable with USB debugging on, or make an emulator in Android Studio.", p.body);
        } else {
            say(ui, "See and use a phone here, beside the conversation.", p.body);
        }
        let mut acts: Vec<(String, PhoneAct)> = phones.connected.iter().map(|d| (format!("Show {}", d.name), PhoneAct::Show(d.clone()))).collect();
        if !phones.connected.iter().any(Device::is_emulator) {
            acts.extend(phones.emulators.iter().map(|n| (format!("Start {}", n.replace(['_', '-'], " ")), PhoneAct::Start(n.clone()))));
        }
        acts.push(("Look again".into(), PhoneAct::Look));
        for (i, (text, act)) in acts.into_iter().enumerate() {
            let main = i == 0 && act != PhoneAct::Look;
            let look = if main { btn(&text, f.sans_med, TEXT_UI, p.on_accent, p.accent_hover) } else { ghost_btn(&text, f.sans_med, TEXT_UI, p.body, &p) };
            let b = ui.button(list, look, Style::new().h(Len::Px(32.0)).pad(14.0, 0.0, 14.0, 0.0).radius(RADII.control).fill(if main { p.accent } else { p.surface }));
            ids.phone_tab.rows.push((b, act));
        }
    }

    /// Takes the tab's clicks. True when it was one.
    pub fn handle_phone_tab_click(&mut self, ui: &mut Ui, ids: &mut Ids, id: Id) -> bool {
        let t = &ids.phone_tab;
        let act = match id {
            _ if id == t.tab => {
                self.show_phone_tab(ui, ids);
                return true;
            }
            _ if id == t.btn_back => PhoneAct::Key(Button::Back),
            _ if id == t.btn_home => PhoneAct::Key(Button::Home),
            _ if id == t.btn_pause => PhoneAct::Pause(!self.phone_tab.paused),
            _ if id == t.btn_stop => PhoneAct::Stop,
            _ => match t.rows.iter().find(|r| r.0 == id) {
                Some(r) => r.1.clone(),
                None => return false,
            },
        };
        self.phone_tab.acts.push(act);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::tests_fixtures::*;
    use super::tests_jobs::picture;
    use super::*;

    fn device(serial: &str) -> Device {
        Device { serial: serial.into(), name: "Pixel 9".into() }
    }

    fn start() -> (Ui, Ids, RelayUiState) {
        let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
        state.switch_view(&mut ui, &mut ids, ViewMode::Focus);
        ui.size = (1420.0, 860.0);
        ui.layout();
        let tab = ids.phone_tab.tab;
        assert!(state.handle_phone_tab_click(&mut ui, &mut ids, tab));
        (ui, ids, state)
    }

    #[test]
    fn the_phone_tab_offers_what_this_pc_has_then_shows_it_live() {
        let (mut ui, mut ids, mut state) = start();
        assert_eq!(std::mem::take(&mut state.phone_tab.acts), [PhoneAct::Look]);
        assert!(!ui.nodes[ids.aux_list].visible && !ui.nodes[ids.pages.view].visible);
        assert_eq!(ui.name(ids.pages.tab_session), Some("Session tab"));
        picture(&mut ui, "phone-looking");
        let phones = Phones { sdk: Some("D:/sdk".into()), connected: Vec::new(), emulators: vec!["Pixel_9".into()] };
        state.hear_phone(&mut ui, &mut ids, Said::Phones(phones));
        picture(&mut ui, "phone-list");
        let (row, act) = ids.phone_tab.rows[0].clone();
        assert_eq!((ui.nodes[row].text(), &act), ("Start Pixel 9", &PhoneAct::Start("Pixel_9".into())));
        assert!(state.handle_phone_tab_click(&mut ui, &mut ids, row));
        assert_eq!(std::mem::take(&mut state.phone_tab.acts), [act]);
        state.hear_phone(&mut ui, &mut ids, Said::Busy("Starting the phone.".into()));
        assert!(ids.phone_tab.rows.is_empty() && !state.phone_on_screen());

        state.hear_phone(&mut ui, &mut ids, Said::Shown(device("emulator-5554")));
        let rgba = (0..90 * 200).flat_map(|i| [(i / 90) as u8, 90, 160, 255]).collect();
        state.draw_phone(&mut ui, &ids, Picture { w: 90, h: 200, rgba });
        assert!(state.phone_on_screen());
        ui.layout();
        picture(&mut ui, "phone-shown");
        // The middle of the picture is the middle of the phone, and beside it is nothing.
        let r = ui.nodes[ids.phone_tab.screen].rect;
        let on = place(r, (90.0, 200.0));
        assert!((on.w / on.h - 0.45).abs() < 0.01 && on.y >= r.y && on.bottom() <= r.bottom());
        assert_eq!(state.phone_tab.at(r, on.x + on.w / 2.0, on.y + on.h / 2.0), Some((0.5, 0.5)));
        assert_eq!(state.phone_tab.at(r, on.x - on.w, on.y), None);
        let pause = ids.phone_tab.btn_pause;
        assert!(ui.nodes[pause].visible);
        assert!(state.handle_phone_tab_click(&mut ui, &mut ids, pause));
        assert_eq!(std::mem::take(&mut state.phone_tab.acts), [PhoneAct::Pause(true)]);
        state.hear_phone(&mut ui, &mut ids, Said::Paused(true));
        assert_eq!(ui.nodes[pause].text(), "Resume");
        assert!(ui.nodes[ids.phone_tab.name].text().contains("paused"));
        assert!(state.handle_phone_tab_click(&mut ui, &mut ids, pause));
        assert_eq!(std::mem::take(&mut state.phone_tab.acts), [PhoneAct::Pause(false)]);
        state.hear_phone(&mut ui, &mut ids, Said::Paused(false));
        assert_eq!(ui.nodes[pause].text(), "Pause");

        // Session and back: the phone is still there, and nothing is looked for again.
        let session = ids.pages.tab_session;
        assert!(state.handle_pages_click(&mut ui, &ids, session) && !state.phone_on_screen() && ui.nodes[ids.aux_list].visible);
        state.step_tabs(&mut ui, &mut ids, false);
        assert!(state.phone_on_screen() && state.phone_tab.acts.is_empty());
        assert_eq!(ui.focused, Some(ids.phone_tab.tab));

        state.hear_phone(&mut ui, &mut ids, Said::Ended(Some("The phone is no longer connected.".into())));
        assert!(!state.phone_on_screen() && state.phone_tab.picture.borrow().is_none());
        assert_eq!(state.phone_tab.acts, [PhoneAct::Look]);
    }

    #[test]
    fn the_tab_says_when_an_agent_drives_and_its_buttons_still_work() {
        let (mut ui, mut ids, mut state) = start();
        let (name, pause, stop) = (ids.phone_tab.name, ids.phone_tab.btn_pause, ids.phone_tab.btn_stop);
        state.hear_phone(&mut ui, &mut ids, Said::Shown(device("emulator-5554")));
        assert_eq!((ui.nodes[name].text(), ui.name(name)), ("Pixel 9", Some("Pixel 9")));
        state.hear_phone(&mut ui, &mut ids, Said::Leased(Some("Fix the list".into())));
        ui.layout();
        picture(&mut ui, "phone-agent");
        assert_eq!(ui.nodes[name].text(), "Pixel 9 \u{b7} agent driving");
        assert_eq!(ui.name(name), Some("Pixel 9 \u{b7} agent driving: Fix the list"));
        state.phone_tab.acts.clear();
        for button in [pause, stop] {
            assert!(ui.nodes[button].visible && state.handle_phone_tab_click(&mut ui, &mut ids, button));
        }
        assert_eq!(std::mem::take(&mut state.phone_tab.acts), [PhoneAct::Pause(true), PhoneAct::Stop]);
        state.hear_phone(&mut ui, &mut ids, Said::Paused(true));
        assert_eq!((ui.nodes[name].text(), ui.nodes[pause].text()), ("Pixel 9 \u{b7} agent driving", "Resume"));
        state.hear_phone(&mut ui, &mut ids, Said::Leased(None));
        assert_eq!((ui.nodes[name].text(), ui.name(name)), ("Pixel 9 \u{b7} paused", Some("Pixel 9 \u{b7} paused")));
        // Another phone has nothing of the last one's.
        state.hear_phone(&mut ui, &mut ids, Said::Leased(Some("Fix the list".into())));
        state.hear_phone(&mut ui, &mut ids, Said::Shown(device("ZY22")));
        assert_eq!(ui.nodes[name].text(), "Pixel 9");
    }

    #[test]
    fn a_pc_without_android_s_tools_is_told_what_it_needs() {
        let (mut ui, mut ids, mut state) = start();
        state.hear_phone(&mut ui, &mut ids, Said::Phones(Phones::default()));
        picture(&mut ui, "phone-none");
        assert_eq!(ids.phone_tab.rows.iter().map(|r| r.1.clone()).collect::<Vec<_>>(), [PhoneAct::Look]);
    }
}
