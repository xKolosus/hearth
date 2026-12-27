//! Settings: sections on the left with a search, one section at a time beside them, and a row for every setting: what
//! it is, a few words on it, and its control on the right. A change is kept at once; there is nothing to press.

use super::settings_icons::{draw_back, draw_page_icon};
use super::settings_table::{half_hour, keepable, Key, Page, Part, ARCHIVE_DAYS, HALF_HOURS, KEEP_FREE, LONG_MINUTES, PLANS, POLL_INTERVAL_SECS};
#[allow(unused_imports)]
use super::*;

const NAV_W: f32 = 212.0;
/// Every section's width: a row's control stays near its words however wide the window is.
const PAGE_W: f32 = 700.0;
const FIELD_W: f32 = 300.0;

/// A setting's nodes.
pub struct OptIds {
    pub key: Key,
    pub control: Id,
    /// A two-way switch's sides.
    pub sides: Option<[Id; 2]>,
    /// What is said under its name, for the ones that say how things are.
    pub help: Id,
    /// The arrow back to the usual, shown while it is something else.
    pub back: Id,
}

/// A row, or a block that is found as one.
pub struct CellIds {
    pub page: Page,
    pub group: usize,
    pub cell: Id,
    /// The hairline above it, not shown for the first one on its card.
    pub line: Id,
    /// What the search looks through, in lowercase.
    pub words: String,
    /// The assistant whose card it folds with.
    pub fold: Option<Provider>,
}

pub struct PageIds {
    pub page: Page,
    pub column: Id,
    pub subtitle: Id,
    pub nav: Id,
    pub nav_label: Id,
    pub dot: Id,
    pub count: Id,
}

pub struct AssistantIds {
    pub provider: Provider,
    /// The line with its name, that opens and closes its card.
    pub head: Id,
    pub chevron: Id,
    pub open: Rc<Cell<bool>>,
    pub words: Id,
    pub pill: Id,
    /// "Sign In" or "Install", while it cannot work yet.
    pub fix: Id,
    pub sign_in: Option<Id>,
    pub sessions: Id,
}

pub struct SetIds {
    pub search: Id,
    pub list: Id,
    pub nothing: Id,
    pub error_banner: Id,
    pub error_text: Id,
    pub pages: Vec<PageIds>,
    /// Each group's column and its title.
    pub groups: Vec<(Id, Option<Id>)>,
    pub cells: Vec<CellIds>,
    pub opts: Vec<OptIds>,
    pub assistants: Vec<AssistantIds>,
    pub setup: Id,
    pub check: Id,
    pub projects: Id,
    pub private: Id,
    /// Who does what kind of work.
    pub roles: super::roles::RoleIds,
    /// The row that tells of a newer Hearth, there only while one is known; its words, and the button to its page.
    pub update_row: Id,
    pub update_words: Id,
    pub update_page: Id,
    pub open_folder: Id,
    pub file: Id,
    pub reset: Id,
    /// Each provider with a key: its model, where the key is, whether there is one.
    pub key_rows: Vec<(Provider, Id, Id, Id)>,
    /// "Add key" on each of those rows, or "Change".
    pub key_buttons: Vec<(Id, Provider)>,
    pub mcp_pill: Id,
    pub mcp_words: Id,
    pub mcp_link: Id,
    pub hooks_pill: Id,
    pub hooks_words: Id,
    pub lore_pill: Id,
    pub lore_words: Id,
}

impl SetIds {
    pub fn opt(&self, key: Key) -> &OptIds {
        self.opts.iter().find(|o| o.key == key).expect("every key has its row")
    }

    #[cfg(test)]
    pub fn assistant(&self, provider: Provider) -> &AssistantIds {
        self.assistants.iter().find(|a| a.provider == provider).expect("an assistant has its card")
    }
}

/// Which assistants' cards start open, and the page and search that are on.
pub struct SettingsState {
    pub page: Page,
    pub query: String,
    pub open: Vec<Provider>,
    /// Each assistant's models to choose from, as the picker shows them.
    pub models: HashMap<Provider, crate::run_menus::Menu>,
    /// A field that was typed in and is not saved yet.
    pub typed: Option<Key>,
    /// Windows starts Hearth, as Windows says.
    pub starts_up: bool,
    /// Anvil lets short jobs go first, as its file says.
    pub short_first: bool,
    /// The newer Hearth that is out, as far as is known.
    pub update: Option<hearth_core::updates::Version>,
    /// "Reset Every Setting" was pressed once.
    pub reset_asked: bool,
    pub roles: super::roles::RolesState,
}

impl Default for SettingsState {
    fn default() -> Self {
        SettingsState { page: Page::General, query: String::new(), open: vec![Provider::Anthropic], models: HashMap::new(), typed: None, starts_up: false, short_first: false, update: None, reset_asked: false, roles: Default::default() }
    }
}

enum Kind {
    Switch,
    Two([&'static str; 2]),
    Pick(Vec<PickItem>),
    /// A list whose rows come later, with room for a model's name.
    Models,
    Text(String),
}

struct Build<'a> {
    ui: &'a mut Ui,
    pickers: &'a mut Pickers,
    p: Palette,
    f: crate::theme::Fonts,
    nav: Id,
    content: Id,
    page: Page,
    page_words: String,
    column: Id,
    card: Id,
    fold: Option<Provider>,
    pages: Vec<PageIds>,
    groups: Vec<(Id, Option<Id>)>,
    cells: Vec<CellIds>,
    opts: Vec<OptIds>,
}

fn wide() -> Style {
    Style::new().w(Len::Fill(1.0))
}

impl Build<'_> {
    fn nav_heading(&mut self, text: &str) {
        let row = self.ui.row(self.nav, wide().h(Len::Px(30.0)).pad(10.0, 0.0, 0.0, 5.0).cross(Align::End));
        self.ui.text(row, Label::new(text, self.f.sans_med, TEXT_SECONDARY, self.p.muted), Style::new());
    }

    /// Starts a section: its line on the left and its head. What follows goes into it. Gives the head's row.
    fn page(&mut self, page: Page, title: &str, subtitle: &str) -> Id {
        let (p, f) = (self.p, self.f);
        let nav = self.ui.row(self.nav, wide().h(Len::Px(32.0)).pad(10.0, 0.0, 10.0, 0.0).gap(10.0).cross(Align::Center).radius(RADII.control).clickable());
        self.ui.set_name(nav, &format!("Settings: {title}"));
        self.ui.custom(nav, Rc::new(move |c: &mut dyn Canvas, r: Rect| draw_page_icon(c, r, page, p.muted)), Style::new().size(16.0, 16.0));
        let nav_label = self.ui.text(nav, Label::new(title, f.sans_med, TEXT_UI, p.body).ellipsis(Ellipsis::End), wide());
        let count = self.ui.text(nav, Label::new("", f.sans, TEXT_SECONDARY, p.muted), Style::new());
        let dot = self.ui.column(nav, Style::new().size(7.0, 7.0).radius(3.5).fill(p.green));
        self.ui.set_visible(count, false);
        self.ui.set_visible(dot, false);

        self.column = self.ui.column(self.content, wide().gap(18.0));
        let head = self.ui.row(self.column, wide().gap(8.0).cross(Align::Center));
        let words = self.ui.column(head, wide().gap(4.0));
        self.ui.text(words, Label::new(title, f.sans_semi, crate::theme::TEXT_DISPLAY, p.ink), Style::new());
        let subtitle_id = self.ui.text(words, Label::new(subtitle, f.sans, TEXT_UI, p.body), Style::new());
        self.pages.push(PageIds { page, column: self.column, subtitle: subtitle_id, nav, nav_label, dot, count });
        self.page = page;
        self.page_words = title.to_lowercase();
        head
    }

    /// Starts a card, with a title above it or none.
    fn group(&mut self, title: Option<&str>) {
        let (p, f) = (self.p, self.f);
        let column = self.ui.column(self.column, wide().gap(8.0));
        let title = title.map(|t| self.ui.text(column, Label::new(t, f.sans_semi, TEXT_UI, p.ink), Style::new()));
        self.card = self.ui.column(column, wide().radius(RADII.card).fill(p.surface).border(1.0, p.line));
        self.groups.push((column, title));
        self.fold = None;
    }

    /// Room for one row on the card, found by `words`.
    fn cell(&mut self, words: &str) -> Id {
        let cell = self.ui.column(self.card, wide());
        let line = self.ui.column(cell, wide().h(Len::Px(1.0)).fill(self.p.line));
        let group = self.groups.len() - 1;
        self.cells.push(CellIds { page: self.page, group, cell, line, words: format!("{} {}", self.page_words, words.to_lowercase()), fold: self.fold });
        cell
    }

    /// A row's words on the left. Gives the row, for its control, and the words under its name.
    fn row(&mut self, title: &str, help: &str, more: &str) -> (Id, Id) {
        let cell = self.cell(&format!("{title} {help} {more}"));
        self.row_in(cell, title, help)
    }

    fn row_in(&mut self, cell: Id, title: &str, help: &str) -> (Id, Id) {
        let (p, f) = (self.p, self.f);
        let row = self.ui.row(cell, wide().pad(16.0, 10.0, 16.0, 10.0).gap(12.0).cross(Align::Center));
        let words = self.ui.column(row, wide().gap(2.0));
        self.ui.text(words, Label::new(title, f.sans_med, TEXT_UI, p.ink).ellipsis(Ellipsis::End), wide());
        let help_id = self.ui.text(words, Label::new(help, f.sans, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::Middle), wide());
        self.ui.set_visible(help_id, !help.is_empty());
        (row, help_id)
    }

    fn button(&mut self, row: Id, text: &str, name: &str) -> Id {
        let (p, f) = (self.p, self.f);
        let id = self.ui.button(
            row,
            btn(text, f.sans_med, TEXT_UI, p.ink, p.surface_hover),
            Style::new().h(Len::Px(CONTROL_H)).pad(12.0, 0.0, 12.0, 0.0).radius(RADII.control).fill(p.surface_alt).border(1.0, p.line),
        );
        self.ui.set_name(id, name);
        id
    }

    /// The arrow back to the usual, not shown yet.
    fn back(&mut self, row: Id, name: &str) -> Id {
        let ink = self.p.muted;
        let back = self.ui.row(row, Style::new().size(24.0, 24.0).main(Align::Center).cross(Align::Center).radius(RADII.badge).clickable());
        self.ui.custom(back, Rc::new(move |c: &mut dyn Canvas, r: Rect| draw_back(c, r, ink)), Style::new().size(14.0, 14.0));
        self.ui.set_name(back, &format!("{name}: back to the usual"));
        self.ui.set_visible(back, false);
        back
    }

    /// A kind of work's card: what it is, and under it the models that do it, which come later.
    fn role(&mut self, role: String) -> super::roles::RoleCard {
        let (title, help) = super::roles::role_words(&role);
        self.group(None);
        let words = format!("{title} {help} {role} model effort order role agents");
        let cell = self.cell(&words);
        let (row, _) = self.row_in(cell, &title, help);
        let back = self.back(row, &title);
        let add = self.button(row, "Add a Model", &format!("{title}: add a model"));
        let list = self.ui.column(cell, wide());
        super::roles::RoleCard { role, list, add, back }
    }

    fn opt(&mut self, key: Key, title: &str, help: &str, kind: Kind) {
        let of = match key {
            Key::Of(provider, _) => provider_display_name(provider),
            _ => "",
        };
        let (row, help_id) = self.row(title, help, of);
        self.control(row, key, title, help_id, kind);
    }

    fn control(&mut self, row: Id, key: Key, title: &str, help: Id, kind: Kind) {
        let (p, f) = (self.p, self.f);
        let name = match key {
            Key::Of(provider, _) => format!("{}: {title}", provider_display_name(provider)),
            _ => title.to_string(),
        };
        let back = self.back(row, &name);
        let mut sides = None;
        let control = match kind {
            Kind::Switch => self.ui.toggle(row, Toggle { on: false, on_color: Some(p.accent), off_color: Some(p.hairline_strong) }, Style::new()),
            Kind::Two(words) => {
                let both = self.ui.row(row, Style::new().h(Len::Px(CONTROL_H)).pad(2.0, 2.0, 2.0, 2.0).gap(2.0).radius(RADII.control).fill(p.bg).border(1.0, p.line));
                sides = Some(words.map(|word| {
                    let side = self.ui.button(
                        both,
                        btn(word, f.sans_med, TEXT_UI, p.muted, p.surface_hover),
                        Style::new().h(Len::Fill(1.0)).pad(11.0, 0.0, 11.0, 0.0).radius(RADII.badge),
                    );
                    self.ui.set_name(side, &format!("{name}: {word}"));
                    side
                }));
                both
            }
            Kind::Pick(items) => {
                let w = Pickers::fit_width(&items, 84.0, 260.0);
                self.pickers.add(self.ui, row, items, 0, Len::Px(w), &name)
            }
            Kind::Models => self.pickers.add(self.ui, row, vec![PickItem::new("\u{2026}")], 0, Len::Px(210.0), &name),
            Kind::Text(hint) => self.ui.field(
                row,
                Field::new("", f.sans, TEXT_UI, p.ink).placeholder(&hint, p.muted),
                Style::new().w(Len::Px(FIELD_W)).h(Len::Px(CONTROL_H)).pad(9.0, 0.0, 9.0, 0.0).radius(RADII.control).fill(p.bg).border(1.0, p.line),
            ),
        };
        self.ui.set_name(control, &name);
        self.opts.push(OptIds { key, control, sides, help, back });
    }

    /// An assistant's card: one line that opens to the rest.
    fn assistant(&mut self, provider: Provider) -> AssistantIds {
        let (p, f) = (self.p, self.f);
        let name = provider_display_name(provider);
        self.group(None);
        let cell = self.cell(&format!("{name} assistant sign in install"));
        let head = self.ui.row(cell, wide().pad(16.0, 11.0, 12.0, 11.0).gap(12.0).cross(Align::Center).radius(RADII.card).clickable());
        self.ui.set_name(head, &format!("{name}: more settings"));
        self.ui.custom(head, Rc::new(move |c: &mut dyn Canvas, r: Rect| draw_provider_logo(c, r, provider)), Style::new().size(20.0, 20.0));
        let said = self.ui.column(head, wide().gap(2.0));
        self.ui.text(said, Label::new(name, f.sans_semi, TEXT_UI, p.ink), Style::new());
        let words = self.ui.text(said, Label::new("Checking\u{2026}", f.sans, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End), wide());
        let pill = pill(self.ui, head, Tone::Amber, "Checking\u{2026}", &p);
        let fix = self.button(head, "Sign In", &format!("{name}: make it work"));
        self.ui.set_visible(fix, false);
        self.control(head, Key::Of(provider, Part::On), "Use it in Hearth", words, Kind::Switch);
        let open = Rc::new(Cell::new(false));
        let is_open = open.clone();
        let chevron = self.ui.custom(
            head,
            Rc::new(move |c: &mut dyn Canvas, r: Rect| super::team_icons::draw_chevron(c, r, is_open.get(), p.muted)),
            Style::new().size(14.0, 14.0),
        );

        self.fold = Some(provider);
        let subscription = provider.is_subscription();
        if subscription {
            self.opt(Key::Of(provider, Part::Model), "Model", "For new sessions", Kind::Models);
            self.opt(Key::Of(provider, Part::Effort), "Effort", "For new sessions: more thinks longer and uses more of your plan", Kind::Pick(effort_pick_items()));
        }
        let (about, asks) = match provider {
            Provider::Google => ("It cannot ask you in Hearth: its own settings decide what it may do", "Its own rules"),
            _ => ("Before it changes files or runs commands", "Ask me"),
        };
        self.opt(Key::Of(provider, Part::Ask), "Permission", about, Kind::Two([asks, "Never ask"]));
        let sign_in = subscription.then(|| {
            let (row, _) = self.row("Account", "", &format!("{name} sign in login"));
            self.button(row, "Sign In Again", &format!("{name}: sign in again"))
        });
        self.opt(Key::Of(provider, Part::Program), "Program", "Checking\u{2026}", Kind::Text("Found by itself".into()));
        let (_, sessions) = self.row("Its Sessions", "Checking\u{2026}", &format!("{name} folder"));
        self.fold = None;
        AssistantIds { provider, head, chevron, open, words, pill, fix, sign_in, sessions }
    }

    /// One provider with a key.
    fn key_row(&mut self, provider: Provider) -> ((Provider, Id, Id, Id), (Id, Provider)) {
        let (p, f) = (self.p, self.f);
        let cell = self.cell(&format!("{} api key", provider.label()));
        let row = self.ui.row(cell, wide().pad(16.0, 9.0, 16.0, 9.0).gap(12.0).cross(Align::Center));
        self.ui.custom(row, Rc::new(move |c: &mut dyn Canvas, r: Rect| draw_provider_logo(c, r, provider)), Style::new().size(16.0, 16.0));
        self.ui.text(row, Label::new(provider.label(), f.sans_med, TEXT_UI, p.ink).ellipsis(Ellipsis::End), Style::new().w(Len::Px(176.0)));
        let small = |ink| Label::new("-", f.sans, TEXT_SECONDARY, ink).ellipsis(Ellipsis::End);
        let model = self.ui.text(row, small(p.body), wide());
        let place = self.ui.text(row, small(p.muted), Style::new());
        let state = pill(self.ui, row, Tone::Idle, "Missing", &p);
        let add = self.button(row, "Add Key", "Add a key");
        ((provider, model, place, state), (add, provider))
    }
}

pub(super) struct SettingsPart {
    pub view_settings: Id,
    pub set: SetIds,
    pub platforms: super::platforms::PlatformForm,
    pub phone: super::phone_card::PhoneCard,
    pub other_card: super::other_pc_card::OtherPcCard,
}

pub(super) fn build_settings_view(ui: &mut Ui, main_stage: Id, p: Palette, f: crate::theme::Fonts, config: &HearthConfig, pickers: &mut Pickers) -> SettingsPart {
    let full = || Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0));
    let view_settings = ui.row(main_stage, full().fill(p.bg));
    ui.set_visible(view_settings, false);

    let side = ui.column(view_settings, Style::new().w(Len::Px(NAV_W)).h(Len::Fill(1.0)).pad(10.0, 12.0, 10.0, 8.0).gap(8.0));
    let search = ui.field(
        side,
        Field::new("", f.sans, TEXT_UI, p.ink).placeholder("Search settings\u{2026} (Ctrl+F)", p.muted),
        wide().h(Len::Px(CONTROL_H)).pad(10.0, 0.0, 10.0, 0.0).radius(RADII.control).fill(p.surface).border(1.0, p.line),
    );
    ui.set_name(search, "Search settings");
    let nav_list = ui.list(side, full().pad(0.0, 0.0, crate::theme::SCROLL_CLEARANCE, 0.0));
    ui.set_name(nav_list, "Settings sections");
    let nav = ui.column(nav_list, wide().gap(2.0));
    ui.text(side, Label::new("Changes are saved at once", f.sans, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End), wide());
    ui.column(view_settings, Style::new().w(Len::Px(1.0)).h(Len::Fill(1.0)).fill(p.line));

    let stage = ui.column(view_settings, full());
    // One line across the page while config.json cannot be read.
    let error_banner = ui.row(stage, wide().pad(20.0, 7.0, 20.0, 7.0).cross(Align::Center).fill(p.red_bg).border(1.0, p.red.alpha(90)));
    let error_text = ui.text(error_banner, Label::new("", f.sans_med, TEXT_UI, p.red).ellipsis(Ellipsis::End), wide());
    ui.set_visible(error_banner, false);
    let list = ui.list(stage, full().pad(24.0, 0.0, crate::theme::SCROLL_CLEARANCE, 0.0).fill(p.bg));
    ui.set_name(list, "Settings");
    let content = ui.column(list, Style::new().w(Len::Px(PAGE_W)).pad(0.0, 20.0, 0.0, 28.0).gap(28.0));
    let nothing = ui.text(content, Label::new("", f.sans, TEXT_UI, p.body), Style::new());
    ui.set_visible(nothing, false);

    let mut b = Build {
        ui,
        pickers,
        p,
        f,
        nav,
        content,
        page: Page::General,
        page_words: String::new(),
        column: content,
        card: content,
        fold: None,
        pages: Vec::new(),
        groups: Vec::new(),
        cells: Vec::new(),
        opts: Vec::new(),
    };

    b.page(Page::General, "General", "How Hearth looks, starts and behaves.");
    b.group(Some("Look"));
    let zooms = crate::theme::ZOOM_LEVELS.iter().map(|&z| PickItem::new(crate::theme::zoom_label(z))).collect();
    b.opt(Key::Zoom, "Zoom", "Ctrl+= and Ctrl+- change it too", Kind::Pick(zooms));
    let sizes = ["Small", "Normal", "Large", "Very large"].map(PickItem::new).into();
    b.opt(Key::TextSize, "Conversation Text", "What you read in a session, and what you write", Kind::Pick(sizes));
    b.group(Some("Start"));
    b.opt(Key::StartUp, "Start with Windows", "Hearth waits by the clock and tells you when it needs you", Kind::Switch);
    let views = vec![PickItem::new("Workspace").detail("One session and what it did"), PickItem::new("Board").detail("Every session side by side")];
    b.opt(Key::OpenOn, "Open On", "", Kind::Pick(views));
    b.opt(Key::SidePanel, "Show the Panel on the Right", "Plan, changes, pages and builds of the session", Kind::Switch);

    b.group(Some("Sessions"));
    let assistants = ["The one used last", "Claude", "Antigravity", "OpenCode"].map(PickItem::new).into();
    b.opt(Key::NewWith, "Start New Sessions With", "", Kind::Pick(assistants));
    b.opt(Key::EnterSends, "Send Messages With", "The other one starts a new line", Kind::Two(["Enter", "Ctrl+Enter"]));
    let days = ARCHIVE_DAYS.iter().map(|n| PickItem::new(format!("{n} days"))).collect();
    b.opt(Key::ArchiveAfter, "Archive a Session After", "This long without use. Nothing is deleted.", Kind::Pick(days));
    b.group(Some("This PC"));
    b.opt(Key::KeepAwake, "Stay Awake While Agents Work", "Uses more power: the PC does not sleep until they are done", Kind::Switch);
    let ready = ["Off", "1 session", "2 sessions"].map(PickItem::new).into();
    b.opt(Key::WarmSessions, "Keep Claude Ready", "Answers start sooner. Each one keeps a few hundred MB for 4 minutes.", Kind::Pick(ready));

    let hours = || (0..HALF_HOURS).map(|i| PickItem::new(half_hour(i))).collect();
    b.page(Page::Notifications, "Notifications", "What Windows tells you when you are doing something else.");
    b.group(Some("Tell Me When"));
    b.opt(Key::TellNeeds, "An Agent Needs Me", "It asks something, or wants your permission", Kind::Switch);
    b.opt(Key::TellFailed, "An Agent Stops with an Error", "", Kind::Switch);
    b.opt(Key::TellFinished, "An Agent Finishes", "", Kind::Switch);
    b.group(Some("How"));
    b.opt(Key::Sound, "Play a Sound", "Windows' own sound for notifications", Kind::Switch);
    b.opt(Key::Quiet, "Quiet Hours", "Nothing pops up. The icon by the clock still shows who waits for you.", Kind::Switch);
    b.opt(Key::QuietStarts, "Quiet From", "", Kind::Pick(hours()));
    b.opt(Key::QuietEnds, "Quiet Until", "", Kind::Pick(hours()));

    b.nav_heading("AI");
    let head = b.page(Page::Assistants, "Assistants", "The AI tools that work in Hearth.");
    let check = b.button(head, "Check Again", "Check the assistants again");
    let setup = b.button(head, "Guided Setup\u{2026}", "Guided setup");
    let assistants = [Provider::Anthropic, Provider::Google, Provider::OpenCode].map(|provider| b.assistant(provider)).into();

    b.page(Page::Keys, "API Keys", "Services you pay by use, or their free models. A key is never shown again.");
    b.group(Some("Providers"));
    let (key_rows, key_buttons) = API_PROVIDERS.iter().map(|&provider| b.key_row(provider)).unzip();
    b.group(Some("Other Platforms"));
    let cell = b.cell("platform openai compatible address server local add");
    let body = b.ui.column(cell, wide().pad(16.0, 12.0, 16.0, 14.0).gap(10.0));
    let platforms = super::platforms::build_platform_form(b.ui, body, p, f);
    b.group(Some("Advanced"));
    b.opt(Key::KeysFolder, "Folder with Your Key Files", "Optional", Kind::Text("None".into()));

    b.page(Page::Roles, "Who Does What", "For work that one agent hands to another: the first model on the list with room left on its plan.");
    let cards = super::roles::role_names(&config.routes).into_iter().map(|role| b.role(role)).collect();
    let roles = super::roles::RoleIds { cards, rows: Vec::new() };

    b.page(Page::Limits, "Usage Limits", "How much of each plan Hearth may use, and when it looks.");
    b.group(Some("Keep Free for You"));
    let shares = || KEEP_FREE.iter().map(|n| PickItem::new(if *n == 0 { "Nothing".to_string() } else { format!("{n}%") }));
    b.opt(Key::KeepFree, "On Every Plan", "Agents that pick a plan by themselves stop there", Kind::Pick(shares().collect()));
    for provider in PLANS {
        let own = std::iter::once(PickItem::new("As every plan")).chain(shares()).collect();
        b.opt(Key::KeepFreeOf(provider), &format!("On {}", provider_display_name(provider)), "", Kind::Pick(own));
    }
    b.group(Some("Reading Them"));
    b.opt(Key::ShowAs, "Show Each Plan As", "The icon by the clock always says what is left", Kind::Two(["Left", "Used"]));
    b.opt(Key::ReadLimits, "Read the Limits by Itself", "When Hearth opens, then every 10 minutes. Off: only when you ask.", Kind::Switch);

    b.nav_heading("Work");
    b.page(Page::Projects, "Projects", "Where your projects are, and which ones you see.");
    b.group(None);
    let (row, _) = b.row("Projects in Your Lists", "Hide the ones you don't want to see. Nothing is moved or deleted.", "show hidden choose");
    let projects = b.button(row, "Choose\u{2026}", "Choose projects");
    let (row, _) = b.row("Private Projects", "Never on a phone, and no free model works there", "secret hide choose");
    let private = b.button(row, "Choose\u{2026}", "Choose the private projects");
    b.opt(Key::ProjectFolders, "Folders with Your Projects", "With ; between them", Kind::Text("Found from your sessions".into()));
    b.group(Some("Sessions with a Worktree of Their Own"));
    b.opt(Key::CopiesFolder, "Keep Them In", "For new ones; those there now stay", Kind::Text("Hearth's own folder".into()));
    b.opt(Key::BranchStart, "Branch Names Start With", "The task's words come after it", Kind::Text(hearth_core::git::BRANCH_PREFIX.into()));

    b.page(Page::Builds, "Builds and Tests", "How Anvil shares this PC between the jobs of your agents.");
    b.group(Some("Always Kept for You"));
    let [cores, memory] = keepable();
    let cores = cores.iter().map(|n| PickItem::new(match n { 0 => "None".into(), 1 => "1 core".into(), n => format!("{n} cores") })).collect();
    let memory = memory.iter().map(|n| PickItem::new(format!("{n} GB"))).collect();
    b.opt(Key::KeepCores, "Processor", "More kept: the PC stays quicker, and jobs take longer", Kind::Pick(cores));
    b.opt(Key::KeepMemory, "Memory", "More kept: other programs have room, and fewer jobs run at once", Kind::Pick(memory));
    b.group(Some("Order"));
    b.opt(Key::ShortFirst, "Let Short Jobs Go First", "Only while a long one waits, and if it would not start later for it", Kind::Switch);
    b.group(Some("Night"));
    let minutes = LONG_MINUTES.iter().map(|n| PickItem::new(format!("{n} minutes"))).collect();
    b.opt(Key::LongMeans, "Long Jobs Wait for the Night", "Those that need the whole PC for more than this", Kind::Pick(minutes));
    b.opt(Key::NightStarts, "Night Starts", "", Kind::Pick(hours()));
    b.opt(Key::NightEnds, "Night Ends", "", Kind::Pick(hours()));

    b.page(Page::Browser, "Browser and Programs", "Where pages, code and terminals open.");
    b.group(Some("Browser"));
    b.opt(Key::CheckWebsites, "Check Websites for Harm", "Their addresses go to Microsoft. A website already open follows once you close it.", Kind::Switch);
    b.group(Some("Code"));
    let editors = crate::open_with::EDITORS.iter().map(|(name, _)| {
        let item = PickItem::new(*name);
        if crate::open_with::find_editor(name).is_some() { item } else { item.detail("Not found on this PC") }
    });
    let editors = std::iter::once(PickItem::new("Found by itself")).chain(editors).collect();
    b.opt(Key::Editor, "Open Code In", "Pages, pictures and documents open where Windows says", Kind::Pick(editors));
    b.group(Some("Terminal"));
    b.opt(Key::Terminal, "Open Terminals In", "", Kind::Pick(["Found by itself", "WezTerm", "PowerShell"].map(PickItem::new).into()));
    b.opt(Key::WezTerm, "WezTerm's Program", "Checking\u{2026}", Kind::Text("Found by itself".into()));
    b.group(Some("Android Phones, for the Phone Tab"));
    b.opt(Key::AndroidSdk, "Android's Tools", "The Android SDK's folder", Kind::Text("Where Android Studio puts it".into()));
    b.opt(Key::AndroidEmulators, "Emulators", "The folder with the phones you made", Kind::Text("Where Android Studio puts them".into()));

    b.nav_heading("Connected");
    b.page(Page::Phones, "Phones", "Follow your sessions from your phone, and other PCs from here.");
    b.group(None);
    let cell = b.cell("phone add pair code connect remove projects certificate wifi network mobile android iphone");
    let phone = super::phone_card::build_phone_card(b.ui, cell, p, f);
    b.group(Some("Other PCs"));
    let cell = b.cell("other pcs computer laptop connect code watch remove machines");
    let other_card = super::other_pc_card::build_other_pc_card(b.ui, cell, p, f);

    b.page(Page::Tools, "Agent Tools", "What Hearth and Lore give the agents to work with.");
    b.group(None);
    let link = |b: &mut Build, title: &str, more: &str| {
        let (row, words) = b.row(title, "Checking\u{2026}", more);
        (row, words, pill(b.ui, row, Tone::Idle, "Unknown", &p))
    };
    let (row, mcp_words, mcp_pill) = link(&mut b, "Hearth's Tools in Antigravity", "mcp connect");
    let mcp_link = b.button(row, "Connect", "Connect Hearth's tools to Antigravity");
    let (_, hooks_words, hooks_pill) = link(&mut b, "Messages During a Turn", "agent chat hooks mail");
    let (_, lore_words, lore_pill) = link(&mut b, "Lore", "memory knowledge mcp skills");

    b.nav_heading("Hearth");
    b.page(Page::About, "About", &format!("Hearth {}", env!("CARGO_PKG_VERSION")));
    b.group(Some("This PC"));
    b.opt(Key::PcName, "Name", "What your phone and other PCs see", Kind::Text(config.machine.effective_name()));
    b.group(Some("Updates"));
    b.opt(Key::CheckUpdates, "Check for Updates", "Checks GitHub Releases once a day. Off by default.", Kind::Switch);
    let update_row = b.cell("newer version release download");
    let (row, update_words) = b.row_in(update_row, "A Newer Hearth Is Out", "Checking\u{2026}");
    let update_page = b.button(row, "Open Its Page", "Open the newer Hearth's page");
    b.ui.set_visible(update_row, false);
    b.group(Some("Advanced"));
    let (row, file) = b.row("Settings File", "~/.hearth/config.json", "folder config json state");
    let open_folder = b.button(row, "Open Folder", "Open Hearth's folder");
    let every = POLL_INTERVAL_SECS.iter().map(|n| PickItem::new(format!("{n} seconds"))).collect();
    b.opt(Key::LookEvery, "Look for Changes Every", "Only while Hearth's background service is off", Kind::Pick(every));
    let (row, _) = b.row("Reset Every Setting", "Your projects, keys, phones and sessions stay", "defaults");
    let reset = b.button(row, RESET, RESET);

    let set = SetIds {
        search,
        list,
        nothing,
        error_banner,
        error_text,
        pages: b.pages,
        groups: b.groups,
        cells: b.cells,
        opts: b.opts,
        assistants,
        setup,
        check,
        projects,
        private,
        roles,
        update_row,
        update_words,
        update_page,
        open_folder,
        file,
        reset,
        key_rows,
        key_buttons,
        mcp_pill,
        mcp_words,
        mcp_link,
        hooks_pill,
        hooks_words,
        lore_pill,
        lore_words,
    };
    SettingsPart { view_settings, set, platforms, phone, other_card }
}

pub(super) const RESET: &str = "Reset\u{2026}";
pub(super) const RESET_SURE: &str = "Yes, Reset Everything";

/// The providers with a key of the person's own.
const API_PROVIDERS: &[Provider] = &[
    Provider::OpenCode,
    Provider::OpenRouter,
    Provider::Mistral,
    Provider::Groq,
    Provider::GoogleApi,
    Provider::Vercel,
];
