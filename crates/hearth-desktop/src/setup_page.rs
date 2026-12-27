//! Getting ready: signing in to the assistants and adding API keys. The first start opens it before the project picker;
//! later it is a dialog, from Settings. It draws and remembers; the window asks the programs and the providers, off the
//! UI thread. A key typed here goes out once to be tested, then to the system's encrypted store, and is never drawn.

use crate::logos::draw_provider_logo;
use crate::project_picker::{plain_button, primary_button};
use crate::theme::{fonts, ghost_btn, pill, Palette, Tone, RADII, TEXT_DISPLAY, TEXT_SECONDARY, TEXT_UI};
use hearth_core::key_store::key_statuses;
use hearth_core::key_vault;
use hearth_core::install::install_site;
use hearth_core::sign_in::{in_browser_only, install_command, SignIn, PROGRAMS};
use hearth_core::{HearthConfig, Provider};
use hyperpane::canvas::{Canvas, Rect};
use hyperpane::widgets::{Align, Ellipsis, Field, Id, Label, Len, Style, Ui, UiEvent};
use std::rc::Rc;

const WIDTH: f32 = 640.0;
const DIALOG_PAD: f32 = 22.0;
const ROW_H: f32 = 38.0;
const NAME_W: f32 = 150.0;
const LIST_PAD: f32 = 5.0;
/// Key rows on screen before their list scrolls: the platforms a person added come after the six Hearth knows.
const KEYS_SHOWN: usize = 6;
const WHAT: &str = "Sign in to the assistants you use. Everything here can wait.";
/// For someone with no assistant and no key.
const WHAT_FIRST: &str = "To start a session you need one of these assistants, or an API key.";
const KEY_HINT: &str = "A key is tested before it is saved, and never shown.";

#[derive(Debug, Clone, PartialEq)]
enum ToolState {
    Checking,
    /// Its sign-in is open in a terminal: the person says when it is done.
    Waiting,
    /// Its maker's installer runs, out of sight.
    Installing,
    /// The person installs it: from its maker's page, or with the command when Hearth's own try failed.
    Getting,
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
    in_vault: bool,
    /// Only a file has it, so it can be copied into the store.
    in_folder: bool,
}

impl KeyRow {
    /// What it says before any test.
    fn untested(&self) -> KeyState {
        if self.in_vault { KeyState::Found(format!("Encrypted by {}", key_vault::NAME)) } else { KeyState::Missing }
    }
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
    /// Run its maker's installer.
    Install(Provider),
    /// Open the page to install it from.
    Get(Provider),
    /// Put the command that installs it on the clipboard.
    CopyCommand(Provider),
    /// Test the key that is there.
    TestKey(Provider),
    /// Test this key, and save it if it works.
    AddKey(Provider, TypedKey),
    /// Test these keys of the folder, and copy those that work into the store.
    CopyKeys(Vec<Provider>),
    /// Take this key out of the store.
    RemoveKey(Provider),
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
    /// A sign-in in the browser is over.
    SignInOver(Provider, SignIn),
    /// What a program says while the person installs it or signs in, asked without them.
    Seen(Provider, SignIn),
    /// The installer is done: what the program says now, or why it is not there.
    Installed(Provider, Result<SignIn, String>),
    /// What the provider said of a key, and whether it was one typed here.
    Key { provider: Provider, typed: bool, said: Result<String, String> },
    /// The same of a key of the folder; if it works, it is in the store too now.
    Copied { provider: Provider, said: Result<String, String> },
    /// A key was to be taken out of the store: whether there was one. `platform`: together with the platform it was for.
    Forgot { provider: Provider, platform: bool, said: Result<bool, String> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Press {
    SignIn(Provider),
    Install(Provider),
    Get(Provider),
    /// The maker's page, beside the command.
    Page(Provider),
    CopyCommand(Provider),
    Check(Provider),
    CheckAll,
    Test(Provider),
    Open(Open),
    Copy,
    Remove(Provider),
    Save,
    Close,
    Done,
}

struct Widgets {
    /// The dialog, or the first start's column in the window.
    root: Id,
    what: Id,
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
    /// What is being installed, also while the page is closed.
    installing: Vec<Provider>,
    tools: Vec<Tool>,
    keys: Vec<KeyRow>,
    /// Empty when there is none.
    folder: String,
    /// Keys typed here go to the system's encrypted store.
    vault: bool,
    /// Keys of the folder still being copied, and how many made it.
    copying: usize,
    copied: usize,
    open: Option<Open>,
    /// What went wrong last, in place of the hint under the keys.
    problem: Option<String>,
    /// What was done last, there too.
    told: Option<String>,
    /// A key was saved while the page was open.
    added: bool,
    widgets: Option<Widgets>,
}

impl SetupPage {
    pub fn new(palette: Palette) -> SetupPage {
        SetupPage {
            palette,
            first: false,
            installing: Vec::new(),
            tools: Vec::new(),
            keys: Vec::new(),
            folder: String::new(),
            vault: key_vault::vault().is_some(),
            copying: 0,
            copied: 0,
            open: None,
            problem: None,
            told: None,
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

    /// The first of the page's lines that can answer now.
    pub fn first_ready(&self) -> Option<Provider> {
        let tool = self.tools.iter().find(|t| matches!(t.state, ToolState::Known(SignIn::In(_)))).map(|t| t.provider);
        tool.or_else(|| self.keys.iter().find(|k| matches!(k.state, KeyState::Works(_))).map(|k| k.provider))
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
                crate::theme::modal_overlay(),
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

    /// The dialog with the field for `provider`'s key open, ready to paste in.
    pub fn open_for_key(&mut self, ui: &mut Ui, cfg: &HearthConfig, provider: Provider) -> Ask {
        let ask = self.open_again(ui, cfg);
        self.press(ui, Press::Open(Open::Key(provider)));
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
        self.told = None;
        self.copying = 0;
        self.added = false;
        self.look_for_keys(cfg);

        let head = ui.column(body, Style::new().w(Len::Fill(1.0)).gap(5.0));
        ui.text(head, Label::new("Set up Hearth", f.sans_semi, TEXT_DISPLAY, p.ink), Style::new());
        let what = ui.text(head, Label::new(WHAT, f.sans, TEXT_UI, p.body).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));

        let frame = Style::new().w(Len::Fill(1.0)).radius(10.0).fill(if self.first { p.surface } else { p.bg }).border(1.0, p.line);
        let tools = ui.column(body, frame.clone().pad_all(LIST_PAD));

        let keys_part = ui.column(body, Style::new().w(Len::Fill(1.0)).gap(7.0));
        let folder = ui.row(keys_part, Style::new().w(Len::Fill(1.0)).h(Len::Px(28.0)).gap(8.0).cross(Align::Center));
        // The border is in the height: without it, a zoomed list that fits would still scroll.
        let tall = self.keys.len().min(KEYS_SHOWN) as f32 * ROW_H + 2.0 * LIST_PAD + 2.0;
        let keys = ui.list(keys_part, frame.h(Len::Px(tall)));
        ui.set_name(keys, "API keys");
        let hint = Label::new(&self.hint(), f.sans, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End);
        let note = ui.text(keys_part, hint, Style::new().w(Len::Fill(1.0)));

        let foot = ui.row(body, Style::new().w(Len::Fill(1.0)).gap(8.0).cross(Align::Center));
        let later = if self.first { "Settings opens this page again." } else { "" };
        ui.text(foot, Label::new(later, f.sans, TEXT_UI, p.muted).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
        let again = plain_button(ui, foot, "Check again", &p);
        let done = primary_button(ui, foot, if self.first { "Continue" } else { "Done" }, &p);
        let fixed = vec![(again, Press::CheckAll), (done, Press::Done)];
        self.widgets = Some(Widgets { root, what, tools, keys, folder, note, fixed, rows: Vec::new(), field: None });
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
        let folder = if self.vault { cfg.effective_keys_dir() } else { cfg.keys_dir_to_write() };
        self.folder = folder.map(|d| short(&d)).unwrap_or_default();
        let before = std::mem::take(&mut self.keys);
        self.keys = key_statuses(cfg)
            .into_iter()
            .map(|k| {
                let state = match before.iter().find(|b| b.provider == k.provider).map(|b| &b.state) {
                    Some(s @ (KeyState::Testing | KeyState::Works(_))) if k.found => s.clone(),
                    _ if !k.found => KeyState::Missing,
                    _ if k.in_vault => KeyState::Found(format!("Encrypted by {}", key_vault::NAME)),
                    _ if k.path.is_file() => KeyState::Found(format!("Found in {}", k.env_file)),
                    _ => KeyState::Found("Found in your environment".to_string()),
                };
                KeyRow { provider: k.provider, state, in_vault: k.in_vault, in_folder: !k.in_vault && k.path.is_file() }
            })
            .collect();
    }

    /// A key was taken out of the store. The folder may still have one.
    pub fn removed(&mut self, ui: &mut Ui, provider: Provider, cfg: &HearthConfig) {
        self.open = None;
        self.set_key(provider, KeyState::Missing);
        self.look_for_keys(cfg);
        self.told = Some(format!("The {} key is removed from Hearth. It still works until you delete it at the provider.", name(provider)));
        self.render(ui);
    }

    /// The keys folder changed.
    pub fn moved(&mut self, ui: &mut Ui, cfg: &HearthConfig) {
        self.open = None;
        self.problem = None;
        self.told = None;
        self.copying = 0;
        self.keys.clear();
        self.look_for_keys(cfg);
        self.render(ui);
    }

    pub fn failed(&mut self, ui: &mut Ui, text: String) {
        self.problem = Some(text);
        self.sync_note(ui);
    }

    /// The programs being installed, or signed in to in a terminal: they are asked now and then, so nobody has to press
    /// "I'm done". A sign-in in the browser tells by itself.
    pub fn unfinished(&self) -> Vec<Provider> {
        let open = |t: &&Tool| t.state == ToolState::Getting || (t.state == ToolState::Waiting && !in_browser_only(t.provider));
        self.tools.iter().filter(open).map(|t| t.provider).collect()
    }

    pub fn answer(&mut self, ui: &mut Ui, answer: Answer) {
        match answer {
            Answer::SignIn(provider, said) => {
                // One whose sign-in is still open in the terminal keeps its "I'm done" button.
                if let Some(t) = self.tools.iter_mut().find(|t| t.provider == provider && t.state == ToolState::Checking) {
                    let runs = said == SignIn::NotInstalled && self.installing.contains(&provider);
                    t.state = if runs { ToolState::Installing } else { ToolState::Known(said) };
                }
            }
            Answer::Installed(provider, said) => {
                self.installing.retain(|p| *p != provider);
                self.told = None;
                let Some(t) = self.tools.iter_mut().find(|t| t.provider == provider) else { return };
                t.state = match said {
                    Ok(said) => ToolState::Known(said),
                    Err(why) => {
                        self.problem = Some(format!("{} was not installed. {why}", name(provider)));
                        ToolState::Getting
                    }
                };
            }
            Answer::SignInOver(provider, said) => {
                if let Some(t) = self.tools.iter_mut().find(|t| t.provider == provider) {
                    if t.state == ToolState::Waiting || matches!(said, SignIn::In(_)) {
                        t.state = ToolState::Known(said);
                    }
                }
            }
            Answer::Seen(provider, said) => {
                let Some(t) = self.tools.iter_mut().find(|t| t.provider == provider) else { return };
                let news = match t.state {
                    ToolState::Getting => said != SignIn::NotInstalled,
                    ToolState::Waiting => matches!(said, SignIn::In(_)),
                    _ => false,
                };
                if !news {
                    return;
                }
                t.state = ToolState::Known(said);
            }
            Answer::Key { provider, typed, said } => {
                let ours = self.open == Some(Open::Key(provider));
                let Some(row) = self.keys.iter_mut().find(|k| k.provider == provider) else { return };
                match said {
                    Ok(text) => {
                        row.state = KeyState::Works(text);
                        row.in_vault |= typed && self.vault;
                        row.in_folder &= !row.in_vault;
                        self.added |= typed;
                        if typed && ours {
                            self.open = None;
                            self.problem = None;
                        }
                    }
                    // Nothing was saved: the field stays, with what was typed, and a key that was there too.
                    Err(text) if typed => {
                        row.state = row.untested();
                        if ours {
                            self.problem = Some(text);
                        }
                    }
                    Err(text) => row.state = KeyState::Failed(text),
                }
            }
            // The window takes it before: `HearthApp::drain_setup`.
            Answer::Forgot { .. } => return,
            Answer::Copied { provider, said } => {
                let Some(row) = self.keys.iter_mut().find(|k| k.provider == provider) else { return };
                let worked = said.is_ok();
                match said {
                    Ok(text) => {
                        (row.state, row.in_vault, row.in_folder) = (KeyState::Works(text), true, false);
                        self.added = true;
                    }
                    Err(text) => row.state = KeyState::Failed(text),
                }
                if self.copying > 0 {
                    self.copying -= 1;
                    self.copied += usize::from(worked);
                    if self.copying == 0 {
                        self.told = Some(self.copy_result());
                    }
                }
            }
        }
        if self.is_open(ui) {
            self.render(ui);
        }
    }

    fn copy_result(&self) -> String {
        let files = "The files are still in the folder: delete them when you like.";
        match self.copied {
            0 => "No key was copied: each line says why.".to_string(),
            1 => format!("1 key is encrypted by {} now. {files}", key_vault::NAME),
            n => format!("{n} keys are encrypted by {} now. {files}", key_vault::NAME),
        }
    }

    fn hint(&self) -> String {
        if self.vault { format!("A key is tested before it is saved, never shown, and encrypted by {}.", key_vault::NAME) } else { KEY_HINT.to_string() }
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
            Press::Install(p) => {
                self.problem = None;
                self.told = install_command(p).map(|c| format!("Running its maker's own installer: {c}"));
                self.installing.push(p);
                self.set_tool(p, ToolState::Installing);
                Ask::Install(p)
            }
            Press::Get(p) => {
                self.problem = None;
                self.set_tool(p, ToolState::Getting);
                Ask::Get(p)
            }
            Press::Page(p) => {
                self.problem = None;
                Ask::Get(p)
            }
            Press::CopyCommand(p) => {
                self.problem = None;
                self.told = install_command(p).map(|c| format!("Copied. Paste it in PowerShell: {c}"));
                Ask::CopyCommand(p)
            }
            Press::Check(p) => {
                self.told = None;
                self.set_tool(p, ToolState::Checking);
                Ask::Check(vec![p])
            }
            Press::CheckAll => {
                // One already being asked is not asked twice, and one being installed tells by itself.
                let ask: Vec<Provider> = self.tools.iter().filter(|t| !matches!(t.state, ToolState::Checking | ToolState::Installing)).map(|t| t.provider).collect();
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
                self.told = None;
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
            Press::Copy => {
                let these = |k: &&mut KeyRow| k.in_folder && k.state != KeyState::Testing;
                let copy: Vec<Provider> = self.keys.iter_mut().filter(these).map(|k| {
                    k.state = KeyState::Testing;
                    k.provider
                }).collect();
                (self.copying, self.copied, self.told, self.problem) = (copy.len(), 0, None, None);
                Ask::CopyKeys(copy)
            }
            Press::Remove(p) => {
                self.problem = None;
                Ask::RemoveKey(p)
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
        let p = &self.palette;
        let (text, ink) = match (&self.problem, &self.told) {
            (Some(problem), _) => (problem.clone(), p.red),
            (None, Some(told)) => (told.clone(), p.ink),
            (None, None) => (self.hint(), p.muted),
        };
        ui.set_text(w.note, &text);
        ui.set_color(w.note, ink);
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
        let nothing = self.tools.iter().all(|t| matches!(t.state, ToolState::Getting | ToolState::Known(SignIn::NotInstalled)));
        let no_key = self.keys.iter().all(|k| k.state == KeyState::Missing);
        ui.set_text(w.what, if nothing && no_key { WHAT_FIRST } else { WHAT });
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
                let place = if in_browser_only(t.provider) { "your browser" } else { "the window that opened" };
                self.detail(ui, row, &format!("Sign in in {place}."));
                self.button(ui, w, row, "I'm done", &format!("{who}: I'm done signing in"), Press::Check(t.provider));
            }
            ToolState::Installing => {
                let from = install_site(t.provider).unwrap_or_default();
                self.detail(ui, row, &format!("Installing it from {from}. This can take some minutes\u{2026}"));
            }
            ToolState::Getting => {
                if install_command(t.provider).is_some() {
                    self.detail(ui, row, "");
                    self.button(ui, w, row, "Try again", &format!("Install {who} again"), Press::Install(t.provider));
                    self.button(ui, w, row, "Its page", &format!("Open {who}'s page in your browser"), Press::Page(t.provider));
                    self.button(ui, w, row, "Copy command", &format!("Copy the command that installs {who}"), Press::CopyCommand(t.provider));
                } else {
                    self.detail(ui, row, "Install it from the page that opened.");
                }
                self.button(ui, w, row, "I'm done", &format!("{who}: I'm done installing"), Press::Check(t.provider));
            }
            ToolState::Known(SignIn::NotInstalled) => {
                match install_site(t.provider) {
                    Some(from) => {
                        self.detail(ui, row, &format!("Not on this PC. Its installer is at {from}."));
                        self.button(ui, w, row, "Install", &format!("Install {who} from {from}"), Press::Install(t.provider));
                    }
                    None => {
                        self.detail(ui, row, "Not on this PC");
                        self.button(ui, w, row, "Get it", &format!("Get {who}"), Press::Get(t.provider));
                    }
                }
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
        let place = match (self.vault, self.folder.as_str()) {
            (true, "") => format!("encrypted by {}", key_vault::NAME),
            (true, folder) => format!("encrypted by {}, or files in {folder}", key_vault::NAME),
            (false, folder) => format!("in {folder}"),
        };
        ui.text(row, Label::new(&place, f.tab, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::Middle), Style::new().w(Len::Fill(1.0)));
        if self.vault && self.keys.iter().any(|k| k.in_folder && k.state != KeyState::Testing) {
            let spoken = format!("Copy the keys in the folder into {}' encrypted store", key_vault::NAME);
            self.button(ui, w, row, &format!("Copy to {}", key_vault::NAME), &spoken, Press::Copy);
        }
        let style = Style::new().h(Len::Px(28.0)).pad(11.0, 0.0, 11.0, 0.0).radius(RADII.control);
        let change = if self.folder.is_empty() { "Use a folder" } else { "Change folder" };
        let b = ui.button(row, ghost_btn(change, f.sans_med, TEXT_UI, p.body, &p), style);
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
                if k.in_vault {
                    self.button(ui, w, row, "Remove", &format!("Remove the {who} key from Hearth"), Press::Remove(k.provider));
                }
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
        // A new key takes the place of the one in the store; a file is the person's to change.
        if k.in_vault && k.state != KeyState::Testing {
            self.button(ui, w, row, "Change", &format!("Change or remove the {who} key"), Press::Open(Open::Key(k.provider)));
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
pub(crate) fn name(provider: Provider) -> &'static str {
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
    /// No assistant yet: Claude is being installed, and `failed` says Antigravity could not be.
    pub(crate) fn get_for_picture(&mut self, ui: &mut Ui, failed: bool) {
        for p in PROGRAMS {
            self.answer(ui, Answer::SignIn(p, SignIn::NotInstalled));
        }
        self.press(ui, Press::Install(Provider::Anthropic));
        if failed {
            self.press(ui, Press::Install(Provider::Google));
            let why = "antigravity.google did not answer. Look at the internet connection.";
            self.answer(ui, Answer::Installed(Provider::Google, Err(why.to_string())));
        }
    }

    /// The first start's page with made-up answers, no program asked; `typing` has a refused key in its field.
    pub(crate) fn open_first_for_picture(&mut self, ui: &mut Ui, cfg: &HearthConfig, typing: bool) {
        let host = ui.root;
        self.vault = true;
        self.open_first(ui, host, cfg);
        self.folder = "~/.hearth/keys".to_string();
        self.answer(ui, Answer::SignIn(Provider::Anthropic, SignIn::In("Ends in 21d".to_string())));
        self.answer(ui, Answer::SignIn(Provider::Google, SignIn::Out("Not signed in, or no connection".to_string())));
        self.answer(ui, Answer::SignIn(Provider::OpenCode, SignIn::NotInstalled));
        self.answer(ui, Answer::Key { provider: Provider::OpenRouter, typed: true, said: Ok("No limit, $1.20 this month".to_string()) });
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
        assert_eq!(page.first_ready(), Some(Provider::Google));
        // The browser's sign-in ends by itself: nothing to press.
        page.answer(&mut ui, Answer::SignInOver(Provider::Anthropic, SignIn::Out("Not signed in".into())));
        assert!(!has(&page, Press::SignIn(Provider::Anthropic)), "the question on its way says it");
        page.answer(&mut ui, Answer::SignInOver(Provider::Anthropic, SignIn::In(String::new())));
        assert!(!has(&page, Press::SignIn(Provider::Anthropic)) && !has(&page, Press::Check(Provider::Anthropic)));
        // What another one says while the person signs in counts once it is good news.
        page.set_tool(Provider::OpenCode, ToolState::Waiting);
        assert_eq!(page.unfinished(), [Provider::OpenCode]);
        page.answer(&mut ui, Answer::Seen(Provider::OpenCode, SignIn::Out("Not signed in".into())));
        assert_eq!(page.unfinished(), [Provider::OpenCode]);
        page.answer(&mut ui, Answer::Seen(Provider::OpenCode, SignIn::In(String::new())));
        assert!(page.unfinished().is_empty());
        page.set_tool(Provider::OpenCode, ToolState::Getting);
        page.answer(&mut ui, Answer::Seen(Provider::OpenCode, SignIn::NotInstalled));
        assert_eq!(page.unfinished(), [Provider::OpenCode]);
        page.answer(&mut ui, Answer::Seen(Provider::OpenCode, SignIn::Out("Not signed in to any provider".into())));
        assert!(has(&page, Press::SignIn(Provider::OpenCode)), "installed: signing in is next");
        page.set_tool(Provider::Anthropic, ToolState::Checking);
        let rest = vec![Provider::Google, Provider::OpenCode];
        assert_eq!(click(&mut ui, &mut page, Press::CheckAll), Ask::Check(rest), "Claude is being asked already");
    }

    #[test]
    fn someone_with_no_assistant_is_told_what_they_need_and_where_to_get_it() {
        let (_dir, _cfg, mut ui, mut page) = page("get");
        page.keys.iter_mut().for_each(|k| k.state = KeyState::Missing);
        for p in PROGRAMS {
            page.answer(&mut ui, Answer::SignIn(p, SignIn::NotInstalled));
            assert!(hearth_core::sign_in::install_page(p).is_some_and(|u| u.starts_with("https://")));
        }
        assert_eq!(ui.nodes[w(&page).what].text(), WHAT_FIRST);
        let claude = Provider::Anthropic;
        if let Some(command) = install_command(claude) {
            assert_eq!(click(&mut ui, &mut page, Press::Install(claude)), Ask::Install(claude));
            assert!(note(&ui, &page).contains(command), "what runs is shown");
            assert!(!has(&page, Press::Install(claude)), "once is enough");
            let rest = vec![Provider::Google, Provider::OpenCode];
            assert_eq!(click(&mut ui, &mut page, Press::CheckAll), Ask::Check(rest));
            // The page was closed and opened again meanwhile.
            page.set_tool(claude, ToolState::Checking);
            page.answer(&mut ui, Answer::SignIn(claude, SignIn::NotInstalled));
            assert!(!has(&page, Press::Install(claude)), "it still runs");
            page.answer(&mut ui, Answer::Installed(claude, Err("claude.ai did not answer.".into())));
            assert_eq!(note(&ui, &page), "Claude was not installed. claude.ai did not answer.");
            assert!(has(&page, Press::Install(claude)), "it can be tried again");
            page.answer(&mut ui, Answer::SignIn(Provider::Google, SignIn::NotInstalled));
            page.answer(&mut ui, Answer::SignIn(Provider::OpenCode, SignIn::NotInstalled));
            assert_eq!(click(&mut ui, &mut page, Press::Page(claude)), Ask::Get(claude));
            assert_eq!(click(&mut ui, &mut page, Press::CopyCommand(claude)), Ask::CopyCommand(claude));
            assert!(note(&ui, &page).contains(command), "what was copied is shown");
        } else {
            assert_eq!(click(&mut ui, &mut page, Press::Get(claude)), Ask::Get(claude));
        }
        assert_eq!(click(&mut ui, &mut page, Press::Get(Provider::OpenCode)), Ask::Get(Provider::OpenCode));
        assert_eq!(click(&mut ui, &mut page, Press::Check(claude)), Ask::Check(vec![claude]));
        page.answer(&mut ui, Answer::SignIn(claude, SignIn::Out("Not signed in".into())));
        assert!(has(&page, Press::SignIn(claude)));
        assert_eq!(ui.nodes[w(&page).what].text(), WHAT);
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
    fn the_folders_keys_are_copied_into_the_store_and_can_then_be_changed_or_removed() {
        let (_dir, cfg, mut ui, mut page) = page("copy");
        let (mistral, groq) = (Provider::Mistral, Provider::Groq);
        assert!(!has(&page, Press::Copy), "a system with no store has nowhere to copy to");
        page.vault = true;
        page.keys.iter_mut().for_each(|k| k.in_folder = k.provider == mistral || k.provider == groq);
        page.render(&mut ui);
        let Ask::CopyKeys(asked) = click(&mut ui, &mut page, Press::Copy) else { panic!("asks to copy") };
        assert!(asked.len() == 2 && asked.contains(&mistral) && asked.contains(&groq));
        assert!(!has(&page, Press::Copy), "not twice");
        page.answer(&mut ui, Answer::Copied { provider: groq, said: Err("The key was refused".into()) });
        page.answer(&mut ui, Answer::Copied { provider: mistral, said: Ok("The key works".into()) });
        assert!(note(&ui, &page).starts_with("1 key is encrypted by") && page.take_added());
        assert!(has(&page, Press::Copy), "the refused one is still only in the folder");

        // A refused new key leaves the one in the store.
        click(&mut ui, &mut page, Press::Open(Open::Key(mistral)));
        assert!(has(&page, Press::Remove(mistral)));
        ui.set_field_text(w(&page).field.unwrap(), "made-up-new");
        click(&mut ui, &mut page, Press::Save);
        page.answer(&mut ui, Answer::Key { provider: mistral, typed: true, said: Err("The key was refused".into()) });
        let state = page.keys.iter().find(|k| k.provider == mistral).unwrap().state.clone();
        assert!(matches!(state, KeyState::Found(s) if s.starts_with("Encrypted by")));

        assert_eq!(click(&mut ui, &mut page, Press::Remove(mistral)), Ask::RemoveKey(mistral));
        page.removed(&mut ui, mistral, &cfg);
        let row = page.keys.iter().find(|k| k.provider == mistral).unwrap();
        assert!(row.in_folder && row.state == KeyState::Found("Found in mistral.txt".into()), "its file is still there");
        assert!(note(&ui, &page).contains("removed from Hearth"));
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
