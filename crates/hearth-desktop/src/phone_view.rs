//! Between the Phone tab (`ui::phone_tab`) and the phone (`phone_screen`): its pictures, and the person's clicks, drags
//! and typing on their way to it.

use crate::controller::HearthApp;
use crate::phone_screen::{Button, PhoneScreen, Want};
use crate::ui::phone_tab::PhoneAct;
use crate::ui::RelayUiState;
use hearth_core::phone_dev::Places;
use hyperpane::platform::Ctx;
use hyperpane::widgets::{Id, Key, Mods, Ui};

pub(crate) const TIMER_PHONE: usize = 142;
const TICK_MS: u32 = 16;

#[derive(Default)]
pub(crate) struct PhoneView {
    /// There once the tab was opened, with the folders it looks in.
    screen: Option<(PhoneScreen, Places)>,
    ticking: bool,
    /// The window's own handle, to say where in it the pointer is.
    window: isize,
    /// The button is down on the phone: where it was last.
    down: Option<(f32, f32)>,
    /// What is typed goes to the phone: from a click on it until something else takes the keyboard.
    keys: bool,
}

impl PhoneView {
    /// Follows whether the tab can be seen; runs after every layout.
    pub(crate) fn placed(&mut self, ui: &Ui, state: &RelayUiState, node: Id, ctx: &Ctx) {
        self.window = ctx.hwnd() as isize;
        if let Some((screen, _)) = &self.screen {
            let r = ui.nodes[node].rect;
            // In steps, so that a panel's edge being moved does not ask for another picture each time.
            let side = (r.w.max(r.h) / 160.0).ceil() as u32 * 160;
            screen.seen(state.phone_on_screen() && ui.top_overlay().is_none(), side);
        }
        let tick = state.phone_tab_seen();
        if tick != self.ticking {
            self.ticking = tick;
            if tick {
                ctx.set_timer(TIMER_PHONE, TICK_MS);
            } else {
                ctx.kill_timer(TIMER_PHONE);
            }
        }
    }

    fn ask(&self, want: Want) {
        if let Some((screen, _)) = &self.screen {
            screen.ask(want);
        }
    }
}

impl HearthApp {
    /// What was asked in the tab since the last time.
    pub(crate) fn do_phone_acts(&mut self) {
        for act in std::mem::take(&mut self.state.phone_tab.acts) {
            let places = Places { sdk: self.state.config.android_sdk.clone(), emulators: self.state.config.android_emulators.clone() };
            // Other folders in Settings: the next look uses them. It never happens while a phone is shown.
            if self.phone_view.screen.as_ref().is_none_or(|(_, p)| act == PhoneAct::Look && *p != places) {
                self.phone_view.screen = Some((PhoneScreen::new(places.clone(), self.paths.clone()), places));
            }
            self.phone_view.ask(match act {
                PhoneAct::Look => Want::Look,
                PhoneAct::Start(name) => Want::Start(name),
                PhoneAct::Show(device) => Want::Show(device),
                PhoneAct::Key(key) => Want::Key(key),
                PhoneAct::Pause(on) => Want::Pause(on),
                PhoneAct::Stop => Want::Stop,
            });
        }
    }

    pub(crate) fn phone_tick(&mut self, ui: &mut Ui, ctx: &Ctx) {
        self.follow_finger(ui);
        while let Some(said) = self.phone_view.screen.as_ref().and_then(|(s, _)| s.said.try_recv().ok()) {
            self.state.hear_phone(ui, &mut self.ids, said);
        }
        if let Some(picture) = self.phone_view.screen.as_ref().and_then(|(s, _)| s.picture()) {
            self.state.draw_phone(ui, &self.ids, picture);
        }
        self.do_phone_acts();
        self.phone_view.placed(ui, &self.state, self.ids.phone_tab.screen, ctx);
    }

    /// A press on the phone is followed until it ends, also outside of it.
    fn follow_finger(&mut self, ui: &mut Ui) {
        let held = ui.pressed == Some(self.ids.phone_tab.screen);
        match self.phone_view.down {
            None if held => self.finger_down(ui),
            Some(_) if !held => self.finger_up(ui),
            Some(last) => {
                if let Some(at) = self.finger(ui).filter(|at| *at != last) {
                    self.phone_view.down = Some(at);
                    self.phone_view.ask(Want::Move(at.0, at.1));
                }
            }
            None => {}
        }
    }

    /// A press that began and ended on the phone.
    pub(crate) fn phone_clicked(&mut self, ui: &mut Ui) {
        if self.phone_view.down.is_none() {
            self.finger_down(ui);
        }
        self.finger_up(ui);
    }

    fn finger_down(&mut self, ui: &Ui) {
        if let Some(at) = self.finger(ui) {
            self.phone_view.down = Some(at);
            self.phone_view.ask(Want::Down(at.0, at.1));
        }
    }

    fn finger_up(&mut self, ui: &mut Ui) {
        let Some(last) = self.phone_view.down.take() else { return };
        let (x, y) = self.finger(ui).unwrap_or(last);
        ui.focus(None, false);
        self.phone_view.keys = true;
        self.phone_view.ask(Want::Up(x, y));
    }

    /// The place on the phone's screen under the pointer.
    fn finger(&self, ui: &Ui) -> Option<(f32, f32)> {
        let (x, y) = pointer(self.phone_view.window)?;
        self.state.phone_tab.at(ui.nodes[self.ids.phone_tab.screen].rect, x, y)
    }

    fn phone_has_keys(&mut self, ui: &Ui) -> bool {
        self.phone_view.keys &= ui.focused.is_none() && ui.top_overlay().is_none() && self.state.phone_on_screen();
        self.phone_view.keys
    }

    pub(crate) fn phone_text(&mut self, ui: &Ui, text: &str) -> bool {
        let takes = self.phone_has_keys(ui);
        if takes {
            self.phone_view.ask(Want::Text(text.to_string()));
        }
        takes
    }

    /// The keys a phone has too. Esc gives the keyboard back to the message box.
    pub(crate) fn phone_key(&mut self, ui: &mut Ui, key: Key, mods: Mods) -> bool {
        if mods != Mods::NONE || !self.phone_has_keys(ui) {
            return false;
        }
        let name = match key {
            Key::Escape => {
                self.phone_view.keys = false;
                ui.focus(Some(self.ids.composer), true);
                return true;
            }
            Key::Backspace => Button::Erase,
            Key::Delete => Button::EraseNext,
            Key::Enter => Button::Enter,
            Key::Left => Button::Left,
            Key::Right => Button::Right,
            Key::Up => Button::Up,
            Key::Down => Button::Down,
            _ => return false,
        };
        self.phone_view.ask(Want::Key(name));
        true
    }
}

/// Where the pointer is in the window, as its layout counts.
fn pointer(window: isize) -> Option<(f32, f32)> {
    #[cfg(windows)]
    {
        #[repr(C)]
        struct Point {
            x: i32,
            y: i32,
        }
        #[link(name = "user32")]
        extern "system" {
            fn GetCursorPos(p: *mut Point) -> i32;
            fn ScreenToClient(window: isize, p: *mut Point) -> i32;
            fn GetDpiForWindow(window: isize) -> u32;
        }
        let mut p = Point { x: 0, y: 0 };
        // SAFETY: both only write the point given to them.
        let there = unsafe { GetCursorPos(&mut p) != 0 && ScreenToClient(window, &mut p) != 0 };
        // SAFETY: only asks; 0 for a window that is gone.
        let scale = unsafe { GetDpiForWindow(window) }.max(96) as f32 / 96.0;
        there.then_some((p.x as f32 / scale, p.y as f32 / scale))
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        None
    }
}
