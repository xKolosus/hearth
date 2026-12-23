//! The window: keys, clicks and time go to [`Flow`], and what it answers is drawn.

use crate::draw::{self, View};
use crate::flow::{Flow, Wish};
use crate::look;
use crate::page::{Act, Page};
use crate::win;
use hyperpane::platform::{self, App, Ctx, Options, SystemSettings};
use hyperpane::widgets::{Key, Mods, Ui, UiEvent};
use hyperpane::SystemColors;
use std::cell::RefCell;
use std::ffi::c_void;
use std::path::PathBuf;
use std::rc::Rc;

const TICK: usize = 100;
const TICK_MS: u32 = 50;

struct Setup {
    flow: Flow,
    page: Page,
    view: View,
    contrast: Option<SystemColors>,
    height: f32,
    /// [`Flow::own_file`], for [`run`] once the window is gone.
    own_file: Rc<RefCell<Option<(PathBuf, PathBuf)>>>,
}

impl Setup {
    fn act(&mut self, ui: &mut Ui, act: Act, ctx: &Ctx) {
        match self.flow.act(act) {
            Wish::Nothing => {}
            Wish::Close => return ctx.close(),
            Wish::PickFolder => {
                if let Some(folder) = win::pick_folder(ctx.hwnd() as *mut c_void, "Choose where Hearth goes", self.flow.folder()) {
                    self.flow.picked(&folder);
                }
            }
        }
        win::hold_open(self.flow.working());
        self.show(ui, ctx);
    }

    /// Draws the page if it is another one now.
    fn show(&mut self, ui: &mut Ui, ctx: &Ctx) {
        let page = self.flow.page();
        if page != self.page {
            self.view = draw::change(ui, &self.view, &page, self.contrast.as_ref());
            self.page = page;
            self.fit(ui, ctx);
        }
    }

    fn fit(&mut self, ui: &mut Ui, ctx: &Ctx) {
        let height = self.view.height(ui, &self.page);
        if height != self.height {
            self.height = height;
            ctx.set_size(draw::width(), height);
        }
    }
}

/// What a key does on `page`, before the focused control sees it. Enter on a button and Space are the control's own.
pub fn key_act(page: &Page, focused: Option<Act>, key: Key) -> Option<Act> {
    match key {
        Key::Enter if focused.is_none_or(Act::is_tick) => page.main_act(),
        Key::Escape => page.escape,
        _ => None,
    }
}

impl App for Setup {
    fn key(&mut self, ui: &mut Ui, key: Key, mods: Mods, ctx: &Ctx) -> bool {
        let focused = ui.focused.and_then(|id| self.view.act_of(id));
        let Some(act) = key_act(&self.page, focused, key).filter(|_| mods == Mods::NONE) else { return false };
        self.act(ui, act, ctx);
        true
    }

    fn event(&mut self, ui: &mut Ui, ev: UiEvent, ctx: &Ctx) {
        if let UiEvent::Clicked(id) = ev {
            if let Some(act) = self.view.act_of(id) {
                self.act(ui, act, ctx);
            }
        }
    }

    fn timer(&mut self, ui: &mut Ui, id: usize, ctx: &Ctx) {
        if id != TICK {
            return;
        }
        if win::close_asked() {
            self.flow.leave();
        }
        let working = self.flow.working();
        let (changed, close) = self.flow.tick();
        if working != self.flow.working() {
            win::hold_open(self.flow.working());
        }
        self.own_file.replace(self.flow.own_file.clone());
        if close {
            return ctx.close();
        }
        if changed {
            self.show(ui, ctx);
        }
    }

    /// Before the first frame, and when a contrast theme or the text size changes.
    fn system_changed(&mut self, ui: &mut Ui, s: &SystemSettings, ctx: &Ctx) {
        win::prepare_window(ctx.hwnd() as *mut c_void);
        ctx.set_timer(TICK, TICK_MS);
        self.contrast = s.high_contrast;
        self.view = draw::repaint(ui, &self.view, &self.page, self.contrast.as_ref());
        self.height = self.view.height(ui, &self.page);
        ctx.set_size(draw::width(), self.height);
    }

    fn end_session(&mut self, _ui: &mut Ui, _ctx: &Ctx) {
        self.flow.stop_and_wait();
    }
}

/// Shows the window until it closes. Returns the program's exit code and [`Flow::own_file`].
pub fn run(flow: Flow) -> (i32, Option<(PathBuf, PathBuf)>) {
    let system = platform::system_settings();
    hyperpane::text::set_text_scale(system.text_scale);
    let page = flow.page();
    let mut ui = Ui::new(look::theme(&look::palette(system.high_contrast.as_ref())));
    let view = draw::build(&mut ui, &page, system.high_contrast.as_ref());
    let height = view.height(&mut ui, &page);
    let own_file = Rc::new(RefCell::new(None));
    // The least size is the smallest page's: the window follows the pages.
    let options =
        Options { title: "Hearth Setup".into(), width: draw::width(), height, min_width: draw::width(), min_height: 120.0, maximized: false };
    let bar = view.bar;
    let app = Setup { flow, page, view, contrast: system.high_contrast, height, own_file: Rc::clone(&own_file) };
    let code = platform::run(options, ui, bar.title_bar(), Box::new(app));
    let own_file = own_file.take();
    (code, own_file)
}
