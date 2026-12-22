//! Getting ready: signing in to the assistants and adding API keys. The first start opens it before the project picker;
//! later it is a dialog, from Settings. It draws and remembers; the window asks the programs and the providers, off the
//! UI thread. A key typed here goes out once to be tested, then to its own file, and is never drawn.

use crate::logos::draw_provider_logo;
use crate::project_picker::{plain_button, primary_button};
use crate::theme::{fonts, ghost_btn, pill, Palette, Tone, RADII, TEXT_DISPLAY, TEXT_SECONDARY, TEXT_UI};
use hearth_core::key_store::key_statuses;
use hearth_core::sign_in::{SignIn, PROGRAMS};
use hearth_core::{HearthConfig, Provider};
use hyperpane::canvas::{Canvas, Rect};
use hyperpane::widgets::{Align, Ellipsis, Field, Id, Label, Len, Overlay, Style, Ui, UiEvent};
use std::rc::Rc;

const WIDTH: f32 = 640.0;
const DIALOG_PAD: f32 = 22.0;
const ROW_H: f32 = 38.0;
const NAME_W: f32 = 150.0;
const LIST_PAD: f32 = 5.0;
/// Key rows on screen before their list scrolls: the platforms a person added come after the six Hearth knows.
const KEYS_SHOWN: usize = 6;
const KEY_HINT: &str = "A key is tested before it is saved, and never shown.";

#[derive(Debug, Clone, PartialEq)]
enum ToolState {
    Checking,
    /// Its sign-in is open in a terminal: the person says when it is done.
    Waiting,
    Known(SignIn),
}

#[derive(Debug, Clone, PartialEq)]
enum KeyState {
    Missing,
    /// There, and where; not tested.
    Found(String),
    Testing,
    Works(String),
    Failed(String),
}

struct Tool {
    provider: Provider,
    state: ToolState,
}

struct KeyRow {
    provider: Provider,
    state: KeyState,
}

/// The one line with a field in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Open {
    Key(Provider),
    Folder,
}

/// What the window does for the page.
#[derive(Debug, PartialEq)]
pub enum Ask {
    /// Not the page's event.
    Ignored,
    Handled,
    Check(Vec<Provider>),
    SignIn(Provider),
    /// Test the key that is there.
    TestKey(Provider),
    /// Test this key, and save it if it works.
    AddKey(Provider, TypedKey),
    Folder(String),
    Done,
}

/// A key on its way from the field to its test.
#[derive(PartialEq)]
pub struct TypedKey(pub String);

impl std::fmt::Debug for TypedKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TypedKey([hidden])")
    }
}

/// What came back.
pub enum Answer {
    SignIn(Provider, SignIn),
    /// What the provider said of a key, and whether it was one typed here.
    Key { provider: Provider, typed: bool, said: Result<String, String> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Press {
    SignIn(Provider),
    Check(Provider),
    CheckAll,
    Test(Provider),
    Open(Open),
    Save,
    Close,
    Done,
}

struct Widgets {
    /// The dialog, or the first start's column in the window.
    root: Id,
    tools: Id,
    keys: Id,
    folder: Id,
    note: Id,
    fixed: Vec<(Id, Press)>,
    /// The buttons of the rows, made anew with them.
    rows: Vec<(Id, Press)>,
    field: Option<Id>,
}

pub struct SetupPage {
    palette: Palette,
    first: bool,
    tools: Vec<Tool>,
    keys: Vec<KeyRow>,
    folder: String,
    open: Option<Open>,
    /// What went wrong last, in place of the hint under the keys.
    problem: Option<String>,
    /// A key was saved while the page was open.
    added: bool,
    widgets: Option<Widgets>,
}

impl SetupPage {
    pub fn new(palette: Palette) -> SetupPage {
        SetupPage {
            palette,
            first: false,
            tools: Vec::new(),
            keys: Vec::new(),
            folder: String::new(),
            open: None,
            problem: None,
            added: false,
            widgets: None,
        }
    }

    pub fn is_open(&self, ui: &Ui) -> bool {
        self.widgets.as_ref().is_some_and(|w| if self.first { ui.nodes[w.root].visible } else { ui.is_open(w.root) })
    }

    /// Whether it is up as the first start's screen.
    pub fn is_first(&self, ui: &Ui) -> bool {
        self.first && self.is_open(ui)
    }

    /// Whether a key was saved since it opened; told once.
    pub fn take_added(&mut self) -> bool {
        std::mem::take(&mut self.added)
    }

    /// The first start: fills `host`, the window under its title bar.
    pub fn open_first(&mut self, ui: &mut Ui, host: Id, cfg: &HearthConfig) -> Ask {
        let fill = Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).fill(self.palette.bg).main(Align::Center).cross(Align::Center);
        let root = ui.column(host, fill);
        let body = ui.column(root, Style::new().w(Len::Px(WIDTH)).gap(14.0));
        self.first = true;
        self.build(ui, root, body, cfg)
    }

    /// The dialog, from Settings.
    pub fn open_again(&mut self, ui: &mut Ui, cfg: &HearthConfig) -> Ask {
        if self.is_open(ui) {
            return Ask::Handled;
        }
        let p = self.palette;
        let root = match &self.widgets {
            Some(w) if !self.first => {
                ui.clear(w.root);
                w.root
            }
            _ => ui.overlay(
                Overlay::dialog(),
                Style::new().w(Len::Px(WIDTH + 2.0 * DIALOG_PAD)).pad_all(DIALOG_PAD).fill(p.surface).border(1.0, p.line).radius(RADII.card),
            ),
        };
        let body = ui.column(root, Style::new().w(Len::Fill(1.0)).gap(14.0));
        self.first = false;
        let ask = self.build(ui, root, body, cfg);
        ui.open(root);
        self.focus_done(ui);
        ask
    }

    fn build(&mut self, ui: &mut Ui, root: Id, body: Id, cfg: &HearthConfig) -> Ask {
        let (p, f) = (self.palette, fonts());
        ui.set_name(root, "Set up Hearth");
        self.tools = PROGRAMS
            .into_iter()
            .filter(|t| cfg.provider(*t).enabled)
            .map(|provider| Tool { provider, state: ToolState::Checking })
            .collect();
        self.open = None;
        self.problem = None;
        self.added = false;
        self.look_for_keys(cfg);

        let head = ui.column(body, Style::new().w(Len::Fill(1.0)).gap(5.0));
        ui.text(head, Label::new("Set up Hearth", f.sans_semi, TEXT_DISPLAY, p.ink), Style::new());
        let what = "Sign in to the assistants you use. Everything here can wait.";
        ui.text(head, Label::new(what, f.sans, TEXT_UI, p.body).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));

        let frame = Style::new().w(Len::Fill(1.0)).radius(10.0).fill(if self.first { p.surface } else { p.bg }).border(1.0, p.line);
        let tools = ui.column(body, frame.clone().pad_all(LIST_PAD));

        let keys_part = ui.column(body, Style::new().w(Len::Fill(1.0)).gap(7.0));
        let folder = ui.row(keys_part, Style::new().w(Len::Fill(1.0)).h(Len::Px(28.0)).gap(8.0).cross(Align::Center));
        let tall = self.keys.len().min(KEYS_SHOWN) as f32 * ROW_H + 2.0 * LIST_PAD;
        let keys = ui.list(keys_part, frame.h(Len::Px(tall)));
        ui.set_name(keys, "API keys");
        let hint = Label::new(KEY_HINT, f.sans, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End);
        let note = ui.text(keys_part, hint, Style::new().w(Len::Fill(1.0)));

        let foot = ui.row(body, Style::new().w(Len::Fill(1.0)).gap(8.0).cross(Align::Center));
        let later = if self.first { "Settings opens this page again." } else { "" };
        ui.text(foot, Label::new(later, f.sans, TEXT_UI, p.muted).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
        let again = plain_button(ui, foot, "Check again", &p);
        let done = primary_button(ui, foot, if self.first { "Continue" } else { "Done" }, &p);
        let fixed = vec![(again, Press::CheckAll), (done, Press::Done)];
        self.widgets = Some(Widgets { root, tools, keys, folder, note, fixed, rows: Vec::new(), field: None });
        self.render(ui);
        self.focus_done(ui);
        Ask::Check(self.tools.iter().map(|t| t.provider).collect())
    }

    fn focus_done(&self, ui: &mut Ui) {
        let done = self.widgets.as_ref().and_then(|w| w.fixed.last()).map(|(id, _)| *id);
        ui.focus(done, false);
    }

    /// Which keys are there: file names and variables only, no file is opened. What a test said of one stays.
    fn look_for_keys(&mut self, cfg: &HearthConfig) {
        self.folder = cfg.keys_dir_to_write().map(|d| short(&d)).unwrap_or_default();
        let before = std::mem::take(&mut self.keys);
        self.keys = key_statuses(cfg)
            .into_iter()
            .map(|k| {
                let state = match before.iter().find(|b| b.provider == k.provider).map(|b| &b.state) {
                    Some(s @ (KeyState::Testing | KeyState::Works(_))) if k.found => s.clone(),
                    _ if !k.found => KeyState::Missing,
                    _ if k.path.is_file() => KeyState::Found(format!("Found in {}", k.env_file)),
                    _ => KeyState::Found("Found in your environment".to_string()),
                };
                KeyRow { provider: k.provider, state }
            })
            .collect();
    }

    /// The keys folder changed.
    pub fn moved(&mut self, ui: &mut Ui, cfg: &HearthConfig) {
        self.open = None;
        self.problem = None;
        self.keys.clear();
        self.look_for_keys(cfg);
        self.render(ui);
    }

    pub fn failed(&mut self, ui: &mut Ui, text: String) {
        self.problem = Some(text);
        self.sync_note(ui);
    }

    pub fn answer(&mut self, ui: &mut Ui, answer: Answer) {
        match answer {
            Answer::SignIn(provider, said) => {
                // One whose sign-in is still open in the terminal keeps its "I'm done" button.
                if let Some(t) = self.tools.iter_mut().find(|t| t.provider == provider && t.state == ToolState::Checking) {
                    t.state = ToolState::Known(said);
                }
            }
            Answer::Key { provider, typed, said } => {
                let ours = self.open == Some(Open::Key(provider));
                let Some(row) = self.keys.iter_mut().find(|k| k.provider == provider) else { return };
                match said {
                    Ok(text) => {
                        row.state = KeyState::Works(text);
                        self.added |= typed;
                        if typed && ours {
                            self.open = None;
                            self.problem = None;
                        }
                    }
                    // Nothing was saved: the field stays, with what was typed.
                    Err(text) if typed => {
                        row.state = KeyState::Missing;
                        if ours {
                            self.problem = Some(text);
                        }
                    }
                    Err(text) => row.state = KeyState::Failed(text),
                }
            }
        }
        if self.is_open(ui) {
            self.render(ui);
        }
    }

    pub fn close(&mut self, ui: &mut Ui) {
        let Some(w) = &self.widgets else { return };
        // What was typed and not saved does not stay behind.
        if let Some(field) = w.field {
            ui.set_field_text(field, "");
        }
        if self.first {
            ui.set_visible(w.root, false);
        } else {
            ui.close(w.root);
        }
        self.open = None;
    }

    pub fn handle(&mut self, ui: &mut Ui, ev: UiEvent) -> Ask {
        let Some(w) = &self.widgets else { return Ask::Ignored };
        let press = match ev {
            UiEvent::Closed(id) if id == w.root => Press::Done,
            UiEvent::Submit(id) if Some(id) == w.field => Press::Save,
            UiEvent::Cancel(id) if Some(id) == w.field => Press::Close,
            UiEvent::Changed(id) if Some(id) == w.field => {
                if self.problem.take().is_some() {
                    self.sync_note(ui);
                }
                return Ask::Handled;
            }
            UiEvent::Clicked(id) => match w.rows.iter().chain(&w.fixed).find(|(b, _)| *b == id) {
                Some((_, press)) => *press,
                None => return Ask::Ignored,
            },
            _ => return Ask::Ignored,
        };
        self.press(ui, press)
    }

    fn press(&mut self, ui: &mut Ui, press: Press) -> Ask {
        let ask = match press {
            Press::SignIn(p) => {
                self.problem = None;
                self.set_tool(p, ToolState::Waiting);
                Ask::SignIn(p)
            }
            Press::Check(p) => {
                self.set_tool(p, ToolState::Checking);
                Ask::Check(vec![p])
            }
            Press::CheckAll => {
                // One already being asked is not asked twice.
                let ask: Vec<Provider> = self.tools.iter().filter(|t| t.state != ToolState::Checking).map(|t| t.provider).collect();
                for p in &ask {
                    self.set_tool(*p, ToolState::Checking);
                }
                Ask::Check(ask)
            }
            Press::Test(p) => {
                self.set_key(p, KeyState::Testing);
                Ask::TestKey(p)
            }
            Press::Open(what) => {
                self.problem = None;
                // Another line's field, and what was typed in it, goes.
                self.open = None;
                self.render(ui);
                self.open = Some(what);
                Ask::Handled
            }
            Press::Close => {
                self.open = None;
                self.problem = None;
                Ask::Handled
            }
            Press::Save => self.save(ui),
            Press::Done => {
                self.close(ui);
                return Ask::Done;
            }
        };
        self.render(ui);
        if matches!(press, Press::Open(_)) {
            let field = self.widgets.as_ref().and_then(|w| w.field);
            ui.focus(field, false);
        }
        ask
    }

    fn save(&mut self, ui: &Ui) -> Ask {
        let field = self.widgets.as_ref().and_then(|w| w.field);
        let typed = field.map(|f| ui.field_text(f).trim().to_string()).unwrap_or_default();
        match self.open {
            Some(Open::Folder) => Ask::Folder(typed),
            Some(Open::Key(_)) if typed.is_empty() => {
                self.problem = Some("Paste the key first.".to_string());
                Ask::Handled
            }
            Some(Open::Key(p)) if self.keys.iter().all(|k| k.provider != p || k.state != KeyState::Testing) => {
                self.problem = None;
                self.set_key(p, KeyState::Testing);
                Ask::AddKey(p, TypedKey(typed))
            }
            _ => Ask::Handled,
        }
    }

    fn set_tool(&mut self, provider: Provider, state: ToolState) {
        if let Some(t) = self.tools.iter_mut().find(|t| t.provider == provider) {
            t.state = state;
        }
    }

    fn set_key(&mut self, provider: Provider, state: KeyState) {
        if let Some(k) = self.keys.iter_mut().find(|k| k.provider == provider) {
            k.state = state;
        }
    }

    fn sync_note(&self, ui: &mut Ui) {
        let Some(w) = &self.widgets else { return };
        ui.set_text(w.note, self.problem.as_deref().unwrap_or(KEY_HINT));
        ui.set_color(w.note, if self.problem.is_some() { self.palette.red } else { self.palette.muted });
        ui.damage_all();
    }

    /// Fills the rows again. What is typed in the open field stays, and the keyboard stays where it was.
    fn render(&mut self, ui: &mut Ui) {
        let Some(mut w) = self.widgets.take() else { return };
        let typed = w.field.map(|f| (ui.field_text(f).to_string(), ui.focused == Some(f)));
        let at = ui.focused.and_then(|f| w.rows.iter().position(|(b, _)| *b == f));
        w.rows.clear();
        w.field = None;
        for part in [w.tools, w.keys, w.folder] {
            ui.clear(part);
        }
        for t in &self.tools {
            self.tool_row(ui, &mut w, t);
        }
        self.folder_row(ui, &mut w);
        // The list clips at its content's edge: the padding is in here, so a row's focus ring shows whole.
        let list = ui.column(w.keys, Style::new().w(Len::Fill(1.0)).pad_all(LIST_PAD));
        for k in &self.keys {
            self.key_row(ui, &mut w, list, k);
        }
        let done = w.fixed.last().map(|(b, _)| *b);
        match (w.field, typed) {
            (Some(field), Some((text, focused))) => {
                ui.set_field_text(field, &text);
                if focused {
                    ui.focus(Some(field), false);
                }
            }
            (None, Some((_, true))) => ui.focus(done, false),
            _ => {
                if let Some(at) = at {
                    ui.focus(w.rows.get(at).map(|(b, _)| *b).or(done), false);
                }
            }
        }
        self.widgets = Some(w);
        self.sync_note(ui);
    }

    fn row(&self, ui: &mut Ui, parent: Id, provider: Provider) -> Id {
        let (p, f) = (self.palette, fonts());
        let style = Style::new().w(Len::Fill(1.0)).h(Len::Px(ROW_H)).pad(10.0, 0.0, 5.0, 0.0).gap(10.0).cross(Align::Center);
        let row = ui.row(parent, style);
        ui.custom(row, Rc::new(move |c: &mut dyn Canvas, r: Rect| draw_provider_logo(c, r, provider)), Style::new().size(15.0, 15.0));
        let name = Label::new(name(provider), f.sans_med, TEXT_UI, p.ink).ellipsis(Ellipsis::End);
        ui.text(row, name, Style::new().w(Len::Px(NAME_W)));
        row
    }

    fn detail(&self, ui: &mut Ui, row: Id, text: &str) {
        let label = Label::new(text, fonts().sans, TEXT_SECONDARY, self.palette.muted).ellipsis(Ellipsis::End);
        ui.text(row, label, Style::new().w(Len::Fill(1.0)));
    }

    fn button(&self, ui: &mut Ui, w: &mut Widgets, row: Id, text: &str, spoken: &str, press: Press) {
        let b = plain_button(ui, row, text, &self.palette);
        ui.set_name(b, spoken);
        w.rows.push((b, press));
    }

    fn tool_row(&self, ui: &mut Ui, w: &mut Widgets, t: &Tool) {
        let (p, who) = (self.palette, name(t.provider));
        let row = self.row(ui, w.tools, t.provider);
        match &t.state {
            ToolState::Checking => self.detail(ui, row, "Asking it\u{2026}"),
            ToolState::Waiting => {
                self.detail(ui, row, "Sign in in the window that opened.");
                self.button(ui, w, row, "I'm done", &format!("{who}: I'm done signing in"), Press::Check(t.provider));
            }
            ToolState::Known(SignIn::NotInstalled) => {
                self.detail(ui, row, "Not on this PC. Hearth works without it.");
                pill(ui, row, Tone::Idle, "Not installed", &p);
            }
            ToolState::Known(SignIn::In(more)) => {
                self.detail(ui, row, more);
                pill(ui, row, Tone::Green, "Signed in", &p);
            }
            ToolState::Known(SignIn::Out(why) | SignIn::Unknown(why)) => {
                self.detail(ui, row, why);
                self.button(ui, w, row, "Sign in", &format!("Sign in to {who}"), Press::SignIn(t.provider));
            }
        }
    }

    fn folder_row(&self, ui: &mut Ui, w: &mut Widgets) {
        let (p, f) = (self.palette, fonts());
        let row = w.folder;
        ui.text(row, Label::new("API keys", f.sans_med, TEXT_UI, p.ink), Style::new());
        if self.open == Some(Open::Folder) {
            self.field(ui, w, row, "The folder with your key files", false);
            self.button(ui, w, row, "Use it", "Use this keys folder", Press::Save);
            self.close_button(ui, w, row);
            return;
        }
        let label = Label::new(&format!("in {}", self.folder), f.tab, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::Middle);
        ui.text(row, label, Style::new().w(Len::Fill(1.0)));
        let style = Style::new().h(Len::Px(28.0)).pad(11.0, 0.0, 11.0, 0.0).radius(RADII.control);
        let b = ui.button(row, ghost_btn("Change folder", f.sans_med, TEXT_UI, p.body, &p), style);
        w.rows.push((b, Press::Open(Open::Folder)));
    }

    fn key_row(&self, ui: &mut Ui, w: &mut Widgets, list: Id, k: &KeyRow) {
        let (p, who) = (self.palette, name(k.provider));
        let row = self.row(ui, list, k.provider);
        if self.open == Some(Open::Key(k.provider)) {
            self.field(ui, w, row, "Paste the key", true);
            if k.state == KeyState::Testing {
                ui.text(row, Label::new("Testing\u{2026}", fonts().sans, TEXT_SECONDARY, p.muted), Style::new());
            } else {
                self.button(ui, w, row, "Test and save", &format!("Test and save the {who} key"), Press::Save);
            }
            self.close_button(ui, w, row);
            return;
        }
        match &k.state {
            KeyState::Missing => {
                self.detail(ui, row, "No key");
                self.button(ui, w, row, "Add key", &format!("Add a {who} key"), Press::Open(Open::Key(k.provider)));
            }
            KeyState::Found(place) => {
                self.detail(ui, row, place);
                self.button(ui, w, row, "Test", &format!("Test the {who} key"), Press::Test(k.provider));
            }
            KeyState::Testing => self.detail(ui, row, "Testing\u{2026}"),
            KeyState::Works(said) => {
                self.detail(ui, row, said);
                pill(ui, row, Tone::Green, "Connected", &p);
            }
            KeyState::Failed(why) => {
                let label = Label::new(why, fonts().sans, TEXT_SECONDARY, p.red).ellipsis(Ellipsis::End);
                ui.text(row, label, Style::new().w(Len::Fill(1.0)));
                self.button(ui, w, row, "Test again", &format!("Test the {who} key again"), Press::Test(k.provider));
            }
        }
    }

    fn field(&self, ui: &mut Ui, w: &mut Widgets, row: Id, hint: &str, secret: bool) {
        let p = self.palette;
        let field = Field::new("", fonts().tab, TEXT_UI, p.ink).placeholder(hint, p.muted);
        let style = Style::new().w(Len::Fill(1.0)).h(Len::Px(28.0)).pad(8.0, 0.0, 8.0, 0.0).radius(RADII.control).border(1.0, p.line);
        let id = ui.field(row, if secret { field.password() } else { field }, style.fill(if self.first { p.bg } else { p.surface }));
        ui.set_name(id, hint);
        w.field = Some(id);
    }

    fn close_button(&self, ui: &mut Ui, w: &mut Widgets, row: Id) {
        let p = self.palette;
        let b = ui.button(row, ghost_btn("\u{d7}", fonts().sans, TEXT_UI, p.muted, &p), Style::new().size(28.0, 28.0).radius(RADII.control));
        ui.set_name(b, "Cancel");
        w.rows.push((b, Press::Close));
    }
}

/// As the rest of the page's text says it: `Provider::label` puts the maker first.
fn name(provider: Provider) -> &'static str {
    match provider {
        Provider::Anthropic => "Claude",
        Provider::Google => "Antigravity",
        other => other.label(),
    }
}

/// A folder under the home folder starts with `~`.
fn short(dir: &std::path::Path) -> String {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"));
    match home.and_then(|h| dir.strip_prefix(h).ok().map(|r| r.to_path_buf())) {
        Some(rest) => format!("~/{}", rest.to_string_lossy().replace('\\', "/")),
        None => dir.to_string_lossy().into_owned(),
    }
}

#[cfg(test)]
impl SetupPage {
    /// The first start's page with made-up answers, no program asked; `typing` has a refused key in its field.
    pub(crate) fn open_first_for_picture(&mut self, ui: &mut Ui, cfg: &HearthConfig, typing: bool) {
        let host = ui.root;
        self.open_first(ui, host, cfg);
        self.folder = "~/.hearth/keys".to_string();
        self.answer(ui, Answer::SignIn(Provider::Anthropic, SignIn::In("Ends in 21d".to_string())));
        self.answer(ui, Answer::SignIn(Provider::Google, SignIn::Out("Not signed in, or no connection".to_string())));
        self.answer(ui, Answer::SignIn(Provider::OpenCode, SignIn::NotInstalled));
        self.answer(ui, Answer::Key { provider: Provider::OpenRouter, typed: false, said: Ok("No limit, $1.20 this month".to_string()) });
        if typing {
            self.set_key(Provider::Groq, KeyState::Missing);
            self.press(ui, Press::Open(Open::Key(Provider::Groq)));
            let field = self.widgets.as_ref().and_then(|w| w.field).expect("a field");
            ui.set_field_text(field, "gsk-made-up-for-a-picture");
            self.answer(ui, Answer::Key { provider: Provider::Groq, typed: true, said: Err("The key was refused".to_string()) });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{theme_for, DARK};

    struct Folder(std::path::PathBuf);
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A page over its own made-up keys folder, with one key file in it.
    fn page(name: &str) -> (Folder, HearthConfig, Ui, SetupPage) {
        let dir = std::env::temp_dir().join(format!("hearth-setup-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("mistral.txt"), "made-up").unwrap();
        let cfg = HearthConfig { keys_dir: Some(dir.to_string_lossy().into_owned()), ..Default::default() };
        let mut ui = Ui::new(theme_for(&DARK));
        ui.size = (1020.0, 640.0);
        let mut page = SetupPage::new(DARK);
        let host = ui.root;
        assert_eq!(page.open_first(&mut ui, host, &cfg), Ask::Check(PROGRAMS.to_vec()));
        ui.layout();
        (Folder(dir), cfg, ui, page)
    }

    fn w(page: &SetupPage) -> &Widgets {
        page.widgets.as_ref().expect("built")
    }

    fn click(ui: &mut Ui, page: &mut SetupPage, press: Press) -> Ask {
        let id = w(page).rows.iter().chain(&w(page).fixed).find(|(_, q)| *q == press).unwrap_or_else(|| panic!("no {press:?} button")).0;
        page.handle(ui, UiEvent::Clicked(id))
    }

    fn has(page: &SetupPage, press: Press) -> bool {
        w(page).rows.iter().any(|(_, q)| *q == press)
    }

    fn note(ui: &Ui, page: &SetupPage) -> String {
        ui.nodes[w(page).note].text().to_string()
    }

    #[test]
    fn signing_in_waits_for_the_person_and_then_asks_the_program() {
        let (_dir, _cfg, mut ui, mut page) = page("sign-in");
        page.answer(&mut ui, Answer::SignIn(Provider::Anthropic, SignIn::Out("Not signed in".into())));
        page.answer(&mut ui, Answer::SignIn(Provider::Google, SignIn::In(String::new())));
        page.answer(&mut ui, Answer::SignIn(Provider::OpenCode, SignIn::NotInstalled));
        assert!(!has(&page, Press::SignIn(Provider::Google)) && !has(&page, Press::SignIn(Provider::OpenCode)));
        assert_eq!(click(&mut ui, &mut page, Press::SignIn(Provider::Anthropic)), Ask::SignIn(Provider::Anthropic));
        // A late answer from before does not take the button away.
        page.answer(&mut ui, Answer::SignIn(Provider::Anthropic, SignIn::Out("Not signed in".into())));
        assert_eq!(click(&mut ui, &mut page, Press::Check(Provider::Anthropic)), Ask::Check(vec![Provider::Anthropic]));
        let rest = vec![Provider::Google, Provider::OpenCode];
        assert_eq!(click(&mut ui, &mut page, Press::CheckAll), Ask::Check(rest), "Claude is being asked already");
    }

    #[test]
    fn a_typed_key_is_tested_then_saved_and_a_refused_one_stays_in_its_field() {
        let (_dir, _cfg, mut ui, mut page) = page("typed");
        let groq = Provider::Groq;
        page.set_key(groq, KeyState::Missing);
        page.render(&mut ui);
        click(&mut ui, &mut page, Press::Open(Open::Key(groq)));
        assert!(w(&page).field.is_some() && ui.focused == w(&page).field);
        assert_eq!(click(&mut ui, &mut page, Press::Save), Ask::Handled);
        assert_eq!(note(&ui, &page), "Paste the key first.");
        let field = w(&page).field.unwrap();
        ui.set_field_text(field, " gsk-made-up ");
        let ask = page.handle(&mut ui, UiEvent::Submit(field));
        assert!(!format!("{ask:?}").contains("gsk"), "a key is never printed");
        assert_eq!(ask, Ask::AddKey(groq, TypedKey("gsk-made-up".into())));
        // Another answer in the meantime leaves what was typed alone.
        page.answer(&mut ui, Answer::SignIn(Provider::Google, SignIn::In(String::new())));
        page.answer(&mut ui, Answer::Key { provider: groq, typed: true, said: Err("The key was refused".into()) });
        assert_eq!(note(&ui, &page), "The key was refused");
        assert_eq!(ui.field_text(w(&page).field.unwrap()), " gsk-made-up ");
        assert!(!page.take_added());
        page.answer(&mut ui, Answer::Key { provider: groq, typed: true, said: Ok("The key works".into()) });
        assert!(w(&page).field.is_none() && page.take_added());
        assert_eq!(note(&ui, &page), KEY_HINT);
        assert!(!has(&page, Press::Open(Open::Key(groq))));
    }

    #[test]
    fn a_key_in_the_folder_is_found_and_only_tested_when_asked() {
        let (dir, mut cfg, mut ui, mut page) = page("found");
        let mistral = Provider::Mistral;
        let state = |page: &SetupPage| page.keys.iter().find(|k| k.provider == mistral).unwrap().state.clone();
        assert_eq!(state(&page), KeyState::Found("Found in mistral.txt".into()));
        assert_eq!(click(&mut ui, &mut page, Press::Test(mistral)), Ask::TestKey(mistral));
        page.answer(&mut ui, Answer::Key { provider: mistral, typed: false, said: Err("The key was refused".into()) });
        assert_eq!(click(&mut ui, &mut page, Press::Test(mistral)), Ask::TestKey(mistral), "it can be tested again");
        let other = dir.0.join("other");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("groq.env"), "GROQ_API_KEY=made-up").unwrap();
        cfg.keys_dir = Some(other.to_string_lossy().into_owned());
        page.moved(&mut ui, &cfg);
        assert_ne!(state(&page), KeyState::Found("Found in mistral.txt".into()));
        assert!(has(&page, Press::Test(Provider::Groq)));
    }

    #[test]
    fn it_fits_the_smallest_window_with_many_platforms_and_closing_forgets_what_was_typed() {
        let (_dir, mut cfg, mut ui, mut page) = page("fits");
        for i in 0..30 {
            let made = hearth_core::platforms::PlatformConfig::new(&format!("Setup Test {i}"), "https://api.example.com/v1", &cfg).unwrap();
            cfg.platforms.push(made);
        }
        page.close(&mut ui);
        assert_eq!(page.open_again(&mut ui, &cfg), Ask::Check(PROGRAMS.to_vec()));
        ui.layout();
        let root = ui.nodes[w(&page).root].rect;
        assert!(root.y >= 0.0 && root.bottom() <= 640.0, "{root:?}");
        assert!(page.keys.len() >= KEYS_SHOWN);
        page.set_key(Provider::Groq, KeyState::Missing);
        page.render(&mut ui);
        click(&mut ui, &mut page, Press::Open(Open::Key(Provider::Groq)));
        let field = w(&page).field.unwrap();
        ui.set_field_text(field, "gsk-made-up");
        assert_eq!(click(&mut ui, &mut page, Press::Done), Ask::Done);
        assert_eq!(ui.field_text(field), "");
        assert!(!page.is_open(&ui));
        page.open_again(&mut ui, &cfg);
        assert!(page.is_open(&ui) && w(&page).field.is_none());
    }
}
