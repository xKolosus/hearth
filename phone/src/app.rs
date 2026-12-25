//! The screens: Now, Sessions, Queue, Usage, one conversation, the PC, and connecting to it. No system in here: the tests
//! drive and draw them as they are.

use crate::data::{self, Item, Page, Plan, Queue, Session, Who, Window};
use crate::link::Said;
use crate::marks::{self, Sign};
use crate::offer::{self, Offer};
use crate::parts::{dot, fonts, ink::*, press, sign, theme, Do, Filter, Pages, Part, Row, Tab, ALL, SIDE, TOUCH};
use crate::prose::blocks;
use crate::words::{ago, many, now};
use hyperpane::canvas::{Canvas, Image, Rect};
use hyperpane::platform::Insets;
use hyperpane::text::shape;
use hyperpane::widgets::{Align, Field, Id, Kind, Label, Len, Paragraph, Style, Ui, UiEvent};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::rc::Rc;

/// Rows of Sessions at first, and with every "Show more".
const ROWS: usize = 40;
/// The most of a conversation that is kept on the phone.
const MOST_ITEMS: usize = 300;
/// Seconds without the PC until the app says so.
const SOON: i64 = 4;

/// What the screens ask of the connection.
#[derive(Debug, PartialEq)]
pub enum Ask {
    Pair(Offer),
    /// This conversation is on the screen, or none.
    Talk(Option<String>),
    Disconnect,
}

#[derive(Clone, Debug, PartialEq)]
enum View {
    Tab(Tab),
    Talk,
    Pc,
    Pair,
}

#[derive(Default)]
struct Talk {
    id: String,
    page: Page,
    items: Vec<Item>,
    opened: HashSet<usize>,
    read: bool,
    gone: bool,
}

pub struct App {
    view: View,
    tab: Tab,
    /// The PC this phone is connected to.
    pc: Option<String>,
    reached: bool,
    /// Since when it is not. A moment without it, as when the phone changes networks, is not worth a word.
    lost: i64,
    /// When the PC was last heard.
    heard: i64,
    /// The last answers as they came, kept for the next start.
    raw: [Value; 3],
    sessions: Option<Vec<Session>>,
    queue: Option<Queue>,
    plans: Option<Vec<Plan>>,
    filter: Filter,
    search: String,
    rows: usize,
    talk: Talk,
    /// Pages with another number answer an earlier request.
    pub talk_number: u64,
    pairing: bool,
    pair_note: String,
    typed: String,
    asks: Vec<Ask>,
    insets: Insets,

    body: Id,
    list: Id,
    pages: Pages,
    /// Taps outside the list.
    acts: Vec<(Id, Do)>,
    nav: Option<Id>,
    nav_shows: Option<(Tab, usize)>,
    stale: Option<Id>,
    dot: Option<Id>,
    field: Option<Id>,
}

impl App {
    pub fn new(pc: Option<String>) -> (Ui, App) {
        let mut ui = Ui::new(theme());
        let body = ui.column(ui.root, Style::new().w(ALL).h(ALL).fill(BG));
        let view = if pc.is_some() { View::Tab(Tab::Now) } else { View::Pair };
        let mut app = App {
            view,
            tab: Tab::Now,
            pc,
            reached: true,
            lost: 0,
            heard: now(),
            raw: [Value::Null, Value::Null, Value::Null],
            sessions: None,
            queue: None,
            plans: None,
            filter: Filter::All,
            search: String::new(),
            rows: ROWS,
            talk: Talk::default(),
            talk_number: 0,
            pairing: false,
            pair_note: String::new(),
            typed: String::new(),
            asks: Vec::new(),
            insets: Insets::default(),
            body,
            list: body,
            pages: Pages::default(),
            acts: Vec::new(),
            nav: None,
            nav_shows: None,
            stale: None,
            dot: None,
            field: None,
        };
        app.build(&mut ui);
        (ui, app)
    }

    pub fn asks(&mut self) -> Vec<Ask> {
        std::mem::take(&mut self.asks)
    }

    /// What is on the screen, for the next start: it then shows at once, before the PC answers.
    pub fn saved(&self) -> Option<String> {
        self.pc.as_ref()?;
        let [sessions, queue, usage] = &self.raw;
        Some(json!({"at": self.heard, "sessions": sessions, "queue": queue, "usage": usage}).to_string())
    }

    pub fn restore(&mut self, ui: &mut Ui, saved: &str) {
        let Ok(v) = serde_json::from_str::<Value>(saved) else { return };
        let at = v["at"].as_i64().unwrap_or(0);
        for (which, key) in ["sessions", "queue", "usage"].into_iter().enumerate() {
            if v[key].is_object() {
                self.take(which, v[key].clone(), at);
            }
        }
        self.heard = at;
        self.refresh(ui);
    }

    fn take(&mut self, which: usize, v: Value, at: i64) {
        match which {
            0 => self.sessions = Some(data::sessions(&v)),
            1 => self.queue = Some(data::queue(&v, at)),
            _ => self.plans = Some(data::plans(&v)),
        }
        self.raw[which] = v;
    }

    /// Puts what the connection told on the screen.
    pub fn hear(&mut self, ui: &mut Ui, all: Vec<Said>) {
        if all.is_empty() {
            return;
        }
        let mut rebuild = false;
        for said in all {
            match said {
                Said::Sessions(v) => self.take(0, v, now()),
                Said::Queue(v) if v["error"].is_null() => self.take(1, v, now()),
                Said::Queue(_) => {}
                Said::Usage(v) => self.take(2, v, now()),
                Said::Page(n, v) if n == self.talk_number => self.take_page(data::page(&v)),
                Said::NoPage(n) if n == self.talk_number => self.talk.gone = true,
                Said::Page(..) | Said::NoPage(_) => {}
                Said::Reached => (self.reached, self.heard) = (true, now()),
                Said::Lost if self.reached => (self.reached, self.lost) = (false, now()),
                Said::Lost => {}
                Said::Paired(name) => {
                    (self.pc, self.pairing, self.reached, self.heard) = (Some(name), false, true, now());
                    self.typed.clear();
                    self.forget_data();
                    self.view = View::Tab(Tab::Now);
                    self.tab = Tab::Now;
                    rebuild = true;
                }
                Said::NotPaired(why) => {
                    (self.pairing, self.pair_note) = (false, why);
                    rebuild |= self.view == View::Pair;
                }
                Said::PutOut => {
                    self.leave_pc("The PC no longer knows this phone. Connect it again.");
                    rebuild = true;
                }
            }
        }
        if rebuild { self.build(ui) } else { self.refresh(ui) }
    }

    fn take_page(&mut self, page: Page) {
        let t = &mut self.talk;
        if page.fresh || !t.read {
            t.items.clear();
            t.opened.clear();
        }
        let older = if page.fresh || !t.read { page.older } else { t.page.older };
        t.items.extend(page.items.iter().cloned());
        t.page = Page { items: Vec::new(), older, ..page };
        if t.items.len() > MOST_ITEMS {
            t.items.drain(..t.items.len() - MOST_ITEMS);
            t.opened.clear();
            t.page.older = true;
        }
        t.read = true;
    }

    fn forget_data(&mut self) {
        self.raw = [Value::Null, Value::Null, Value::Null];
        (self.sessions, self.queue, self.plans) = (None, None, None);
        self.talk = Talk::default();
    }

    fn leave_pc(&mut self, why: &str) {
        self.pc = None;
        self.pair_note = why.to_string();
        self.forget_data();
        self.view = View::Pair;
    }

    /// A code that came from outside: another app shared it. The person still says Connect.
    pub fn offered(&mut self, ui: &mut Ui, text: &str) {
        (self.typed, self.pair_note) = (text.trim().to_string(), String::new());
        self.go(ui, View::Pair);
    }

    /// Each second: the times on the screen.
    pub fn tick(&mut self, ui: &mut Ui) {
        self.pages.tick(ui);
        self.show_link(ui);
    }

    /// The colour goes on under the phone's own bars; what is tapped stays clear of them and of its keyboard.
    pub fn keep_clear(&mut self, ui: &mut Ui, i: Insets) {
        self.insets = i;
        let under = if self.nav.is_some() && i.keyboard == 0.0 { 0.0 } else { i.bottom.max(i.keyboard) };
        ui.set_pad(self.body, [i.left, i.top, i.right, under]);
        if let Some(nav) = self.nav {
            ui.set_visible(nav, i.keyboard == 0.0);
            ui.set_pad(nav, [0.0, 0.0, 0.0, i.bottom]);
        }
    }

    /// A page back; false on the app's first one.
    pub fn back(&mut self, ui: &mut Ui) -> bool {
        match self.view {
            View::Talk | View::Pc => self.go(ui, View::Tab(self.tab)),
            View::Pair if self.pc.is_some() => self.go(ui, View::Tab(self.tab)),
            View::Tab(Tab::Now) | View::Pair => return false,
            View::Tab(_) => {
                self.tab = Tab::Now;
                self.go(ui, View::Tab(Tab::Now));
            }
        }
        true
    }

    fn go(&mut self, ui: &mut Ui, view: View) {
        if self.view == View::Talk && view != View::Talk {
            self.asks.push(Ask::Talk(None));
            self.talk = Talk::default();
        }
        self.view = view;
        self.build(ui);
    }

    pub fn event(&mut self, ui: &mut Ui, ev: UiEvent) {
        match ev {
            UiEvent::Clicked(id) => {
                let act = self.acts.iter().find(|a| a.0 == id).map(|a| &a.1).or_else(|| self.pages.act(id));
                if let Some(act) = act.cloned() {
                    self.act(ui, act);
                }
            }
            UiEvent::Changed(id) if Some(id) == self.field => {
                let text = ui.field_text(id).to_string();
                if self.view == View::Pair {
                    self.typed = text;
                } else {
                    (self.search, self.rows) = (text, ROWS);
                    self.refresh(ui);
                }
            }
            UiEvent::Submit(id) if Some(id) == self.field && self.view == View::Pair => self.act(ui, Do::Pair),
            _ => {}
        }
    }

    fn act(&mut self, ui: &mut Ui, act: Do) {
        match act {
            Do::Tab(tab) => {
                if tab == Tab::Sessions && self.tab != tab {
                    (self.search, self.rows) = (String::new(), ROWS);
                }
                self.tab = tab;
                self.go(ui, View::Tab(tab));
            }
            Do::Open(id) => {
                self.asks.push(Ask::Talk(Some(id.clone())));
                self.talk = Talk { id, ..Talk::default() };
                self.view = View::Talk;
                self.build(ui);
            }
            Do::Back => {
                self.back(ui);
            }
            Do::Show(filter) => {
                (self.filter, self.rows, self.tab) = (filter, ROWS, Tab::Sessions);
                self.go(ui, View::Tab(Tab::Sessions));
            }
            Do::More => {
                self.rows += ROWS;
                self.refresh(ui);
            }
            Do::Pc => self.go(ui, View::Pc),
            Do::Steps(first) => {
                if !self.talk.opened.remove(&first) {
                    self.talk.opened.insert(first);
                }
                self.refresh(ui);
            }
            Do::Disconnect => {
                self.asks.push(Ask::Disconnect);
                self.leave_pc("");
                self.build(ui);
            }
            Do::Pair => {
                if self.pairing {
                    return;
                }
                if self.view != View::Pair {
                    self.pair_note.clear();
                    self.go(ui, View::Pair);
                    return;
                }
                match offer::read(&self.typed) {
                    Ok(offer) => {
                        self.asks.push(Ask::Pair(offer));
                        (self.pairing, self.pair_note) = (true, String::new());
                    }
                    Err(why) => self.pair_note = why,
                }
                self.build(ui);
            }
        }
    }

    // ---- The frame around a page.

    fn build(&mut self, ui: &mut Ui) {
        ui.clear(self.body);
        self.pages.forget();
        self.acts.clear();
        (self.nav, self.nav_shows, self.stale, self.dot, self.field) = (None, None, None, None, None);
        if self.view == View::Pair {
            self.pair_page(ui);
        } else {
            self.header(ui);
            let stale = ui.text(self.body, Label::new("", fonts().sans, 14.0, AMBER), Style::new().w(ALL).pad(SIDE, 9.0, SIDE, 9.0).fill(AMBER_BG));
            self.stale = Some(stale);
            if self.view == View::Tab(Tab::Sessions) {
                self.finder(ui);
            }
            self.list = ui.list(self.body, Style::new().w(ALL).h(ALL).pad(SIDE, 6.0, SIDE, 0.0));
            if let View::Tab(_) = self.view {
                self.nav = Some(ui.column(self.body, Style::new().w(ALL).fill(BAR)));
            }
            self.refresh(ui);
        }
        self.keep_clear(ui, self.insets);
    }

    fn header(&mut self, ui: &mut Ui) {
        let f = fonts();
        let row = ui.row(self.body, Style::new().w(ALL).pad(SIDE, 6.0, 8.0, 4.0).h(Len::Px(60.0)).gap(8.0).cross(Align::Center));
        let title = match self.view {
            View::Tab(Tab::Now) => "Now",
            View::Tab(Tab::Sessions) => "Sessions",
            View::Tab(Tab::Queue) => "Queue",
            View::Tab(Tab::Usage) => "Usage",
            View::Pc => "Your PC",
            View::Talk | View::Pair => "",
        };
        if matches!(self.view, View::Tab(_)) {
            ui.text(row, Label::new(title, f.semi, 27.0, INK), Style::new().w(ALL));
            let link = ui.row(row, Style::new().h(Len::Px(TOUCH)).pad(10.0, 0.0, 10.0, 0.0).gap(8.0).radius(12.0).cross(Align::Center).clickable());
            self.dot = Some(dot(ui, link, GREEN));
            let name = self.pc.clone().unwrap_or_default();
            ui.text(link, Label::new(&name, f.sans, 15.0, BODY), Style::new());
            ui.set_name(link, &format!("Connected to {name}"));
            self.acts.push((link, Do::Pc));
            return;
        }
        ui.nodes[row].style.pad[0] = 4.0;
        self.back_button(ui, row);
        if self.view == View::Pc {
            ui.text(row, Label::new(title, f.semi, 20.0, INK), Style::new().w(ALL));
            return;
        }
        let known = self.sessions.iter().flatten().find(|s| s.id == self.talk.id).cloned().unwrap_or_default();
        let text = ui.column(row, Style::new().w(ALL));
        ui.text(text, Label::new(&known.title, f.medium, 17.0, INK), Style::new().w(ALL));
        let of = [known.project.as_str(), data::provider_name(&known.provider)].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" · ");
        ui.text(text, Label::new(&of, f.sans, 13.5, MUTED), Style::new().w(ALL));
    }

    fn back_button(&mut self, ui: &mut Ui, row: Id) {
        let b = ui.row(row, Style::new().size(TOUCH, TOUCH).radius(24.0).cross(Align::Center).main(Align::Center).clickable());
        sign(ui, b, Sign::Back, BODY, 24.0);
        ui.set_name(b, "Back");
        self.acts.push((b, Do::Back));
    }

    /// The search and the three filters over Sessions.
    fn finder(&mut self, ui: &mut Ui) {
        let f = fonts();
        let top = ui.column(self.body, Style::new().w(ALL).pad(SIDE, 4.0, SIDE, 8.0).gap(10.0));
        let row = ui.row(top, Style::new().w(ALL).h(Len::Px(TOUCH)).radius(14.0).fill(SURFACE).pad(14.0, 0.0, 6.0, 0.0).gap(4.0).cross(Align::Center));
        sign(ui, row, Sign::Find, MUTED, 20.0);
        let mut field = Field::new(&self.search, f.sans, 16.0, INK).placeholder("Search sessions", MUTED);
        field.focus_ring = false;
        let field = ui.field(row, field, Style::new().w(ALL).h(Len::Px(TOUCH)).pad(8.0, 0.0, 8.0, 0.0));
        ui.set_name(field, "Search sessions");
        self.field = Some(field);
        let chips = ui.row(top, Style::new().w(ALL).gap(8.0));
        for (filter, words) in [(Filter::All, "All"), (Filter::Working, "Working"), (Filter::NeedsYou, "Needs you")] {
            let on = self.filter == filter;
            let style = Style::new().h(Len::Px(40.0)).pad(16.0, 0.0, 16.0, 0.0).radius(12.0).fill(if on { HOVER } else { SURFACE });
            let chip = ui.button(chips, press(words, f.medium, 15.0, if on { INK } else { MUTED }, HOVER), style);
            self.acts.push((chip, Do::Show(filter)));
        }
    }

    fn show_nav(&mut self, ui: &mut Ui) {
        let Some(nav) = self.nav else { return };
        let need = self.sessions.iter().flatten().filter(|s| s.needs_you).count();
        if self.nav_shows == Some((self.tab, need)) {
            return;
        }
        self.nav_shows = Some((self.tab, need));
        ui.clear(nav);
        self.acts.retain(|a| !matches!(a.1, Do::Tab(_)));
        ui.column(nav, Style::new().w(ALL).h(Len::Px(1.0)).fill(LINE));
        let row = ui.row(nav, Style::new().w(ALL));
        for (tab, what, words) in [(Tab::Now, Sign::Now, "Now"), (Tab::Sessions, Sign::Sessions, "Sessions"), (Tab::Queue, Sign::Queue, "Queue"), (Tab::Usage, Sign::Usage, "Usage")] {
            let ink = if tab == self.tab { ACCENT } else { MUTED };
            let b = ui.column(row, Style::new().w(ALL).pad(0.0, 9.0, 0.0, 8.0).gap(2.0).cross(Align::Center).clickable());
            let badge = if tab == Tab::Now { need } else { 0 };
            ui.custom(b, Rc::new(move |c: &mut dyn Canvas, r: Rect| {
                marks::sign(c, Rect::new(r.x + 16.0, r.y + 1.0, 24.0, 24.0), what, ink);
                if badge > 0 {
                    let run = shape(fonts().semi, 11.5, &badge.min(99).to_string());
                    let w = (run.width + 10.0).max(18.0);
                    c.fill_round_rect(Rect::new(r.x + 32.0, r.y, w, 18.0), 9.0, ACCENT);
                    c.draw_text(&run, r.x + 32.0 + (w - run.width) / 2.0, r.y + 13.0, ON_ACCENT);
                }
            }), Style::new().size(56.0, 26.0));
            ui.text(b, Label::new(words, fonts().medium, 12.0, ink).align(Align::Center), Style::new().w(ALL));
            ui.set_name(b, &if badge > 0 { format!("{words}, {badge} waiting for you") } else { words.to_string() });
            self.acts.push((b, Do::Tab(tab)));
        }
    }

    /// Whether the PC answers. Out of reach, what is on the screen says how old it is.
    fn show_link(&mut self, ui: &mut Ui) {
        if let Some(stale) = self.stale {
            let old = now() - self.heard;
            let words = if self.reached || now() - self.lost < SOON {
                String::new()
            } else if self.sessions.is_none() {
                format!("{} is out of reach.", self.pc.as_deref().unwrap_or("Your PC"))
            } else {
                format!("Out of reach. This is from {}.", if old < 60 { "a moment ago".into() } else { format!("{} ago", ago(old)) })
            };
            ui.set_visible(stale, !words.is_empty());
            if ui.nodes[stale].text() != words {
                ui.set_text(stale, &words);
            }
        }
        if let Some(dot) = self.dot {
            ui.set_fill(dot, Some(if self.reached || now() - self.lost < SOON { GREEN } else { AMBER }));
        }
    }

    // ---- What is on each page.

    /// Shows the data as it is now, in the page that is open.
    fn refresh(&mut self, ui: &mut Ui) {
        if self.view == View::Pair {
            return;
        }
        self.show_link(ui);
        self.show_nav(ui);
        let parts = match self.view {
            View::Tab(Tab::Now) => self.now_page(),
            View::Tab(Tab::Sessions) => self.sessions_page(),
            View::Tab(Tab::Queue) => self.queue_page(),
            View::Tab(Tab::Usage) => self.usage_page(),
            View::Talk => self.talk_page(),
            View::Pc => self.pc_page(),
            View::Pair => return,
        };
        let follows = self.view == View::Talk && is_at_end(ui, self.list);
        self.pages.show(ui, self.list, parts);
        // Someone reading further up is left where they are.
        if follows {
            ui.layout();
            if let Some(&last) = ui.nodes[self.list].children.last() {
                ui.scroll_into_view(last);
            }
        }
    }

    fn now_page(&self) -> Vec<Part> {
        let Some(sessions) = &self.sessions else { return vec![calm("", "Reading from your PC…")] };
        let need: Vec<Row> = sessions.iter().filter(|s| s.needs_you).cloned().map(Row::Session).collect();
        let work: Vec<Row> = sessions.iter().filter(|s| s.works()).cloned().map(Row::Session).collect();
        let mut out = Vec::new();
        if need.is_empty() {
            let text = if work.is_empty() { "No agent is working right now.".to_string() } else { format!("{} working.", many(work.len(), "agent is", "agents are")) };
            out.push(calm("Nothing needs you", &text));
        } else {
            out.push(head(&if need.len() == 1 { "Needs you".into() } else { format!("Needs you · {}", need.len()) }));
            out.push(Part::Group { rows: need, ember: true });
        }
        if !work.is_empty() {
            let more = (work.len() > 5).then(|| (format!("All {}", work.len()), Do::Show(Filter::Working)));
            out.push(Part::Head { text: "Working".into(), more });
            out.push(group(work.into_iter().take(5).collect()));
        }
        if let Some(q) = &self.queue {
            out.push(Part::Head { text: "Build queue".into(), more: Some(("Open".into(), Do::Tab(Tab::Queue))) });
            let mut rows: Vec<Row> = q.jobs.iter().filter(|j| j.running).take(2).cloned().map(Row::Running).collect();
            if q.queued > 0 {
                let next = q.jobs.iter().find(|j| !j.running).map(|j| j.who.clone()).unwrap_or_default();
                rows.push(Row::Queued { n: q.queued, next });
            }
            out.push(if rows.is_empty() { calm("", "Nothing is running or waiting.") } else { group(rows) });
        }
        let mut tight: Vec<(&Plan, &Window)> = self.plans.iter().flatten().flat_map(|p| p.windows.iter().map(move |w| (p, w))).filter(|(_, w)| !w.over).collect();
        tight.sort_by_key(|(_, w)| w.left);
        if !tight.is_empty() {
            out.push(Part::Head { text: "Runs out first".into(), more: Some(("All usage".into(), Do::Tab(Tab::Usage))) });
            out.push(group(tight.into_iter().take(2).map(|(p, w)| Row::Left { title: format!("{} · {}", p.name, w.name), window: w.clone() }).collect()));
        }
        out
    }

    fn sessions_page(&self) -> Vec<Part> {
        let Some(sessions) = &self.sessions else { return vec![calm("", "Reading from your PC…")] };
        let words = self.search.trim().to_lowercase();
        let fits = |s: &&Session| {
            let shown = match self.filter {
                Filter::All => true,
                Filter::Working => s.works(),
                Filter::NeedsYou => s.needs_you,
            };
            shown && (words.is_empty() || format!("{} {} {}", s.title, s.project, data::provider_name(&s.provider)).to_lowercase().contains(&words))
        };
        let found: Vec<&Session> = sessions.iter().filter(fits).collect();
        if found.is_empty() {
            let text = match self.filter {
                _ if !words.is_empty() => format!("No session matches “{}”.", self.search.trim()),
                Filter::NeedsYou => "Nothing needs you.".into(),
                Filter::Working => "No agent is working right now.".into(),
                Filter::All => "No sessions to show. On the PC, Settings, Phones says which projects this phone sees.".into(),
            };
            return vec![calm("", &text)];
        }
        let day = |s: &Session| match now() - s.last {
            _ if s.needs_you || s.works() => "Open now",
            ..=86_399 => "Last 24 hours",
            86_400..=604_799 => "This week",
            _ => "Earlier",
        };
        let mut out: Vec<Part> = Vec::new();
        let mut last = "";
        for s in found.iter().take(self.rows) {
            if day(s) != last {
                last = day(s);
                out.push(head(last));
                out.push(group(Vec::new()));
            }
            if let Some(Part::Group { rows, .. }) = out.last_mut() {
                rows.push(Row::Session((*s).clone()));
            }
        }
        if found.len() > self.rows {
            out.push(Part::Press { text: format!("Show more ({} left)", found.len() - self.rows), act: Do::More, main: false });
        }
        out
    }

    fn queue_page(&self) -> Vec<Part> {
        let Some(q) = &self.queue else { return vec![calm("", "Reading from your PC…")] };
        let (run, wait): (Vec<_>, Vec<_>) = q.jobs.iter().cloned().partition(|j| j.running);
        let mut out = Vec::new();
        if run.is_empty() {
            out.push(calm("Nothing is running", if wait.is_empty() { "The queue is empty." } else { "The next job starts when there is room." }));
        } else {
            out.push(head(&if run.len() == 1 { "Running".into() } else { format!("Running · {}", run.len()) }));
            out.push(group(run.into_iter().map(Row::Running).collect()));
        }
        if !wait.is_empty() {
            out.push(head(&format!("Waiting · {}", q.queued.max(wait.len()))));
            let hidden = q.queued.saturating_sub(wait.len());
            out.push(group(wait.into_iter().map(Row::Waiting).collect()));
            if hidden > 0 {
                out.push(Part::Note(format!("{hidden} more waiting")));
            }
        }
        if let (Some(cores), Some(mb)) = (q.free_cores, q.free_ram_mb) {
            out.push(head("Room on the PC"));
            let fact = |name: &str, value: String| Row::Fact { name: name.into(), value };
            out.push(group(vec![fact("Processor", format!("{} free", many(cores as usize, "core", "cores"))), fact("Memory", format!("{:.1} GB free", mb as f32 / 1024.0))]));
        }
        out
    }

    fn usage_page(&self) -> Vec<Part> {
        let Some(plans) = &self.plans else { return vec![calm("", "Reading from your PC…")] };
        if plans.is_empty() {
            return vec![calm("No readings yet", "They appear once an agent on the PC reports what is left.")];
        }
        plans
            .iter()
            .flat_map(|p| {
                let rows = p.windows.iter().map(|w| Row::Left { title: w.name.clone(), window: w.clone() }).collect();
                [Part::Plan { provider: p.provider.clone(), name: p.name.clone() }, group(rows)]
            })
            .collect()
    }

    fn talk_page(&self) -> Vec<Part> {
        let t = &self.talk;
        if t.gone {
            return vec![calm("", "This conversation is no longer shown to this phone.")];
        }
        if !t.read {
            return vec![Part::Note("Reading…".into())];
        }
        let mut out = Vec::new();
        if t.page.older {
            out.push(Part::Note("What came before is on the PC.".into()));
        }
        let mut i = 0;
        while i < t.items.len() {
            match t.items[i].who {
                Who::You => out.push(Part::Mine(t.items[i].text.clone())),
                Who::Agent => out.extend(blocks(&t.items[i].text).into_iter().map(Part::Prose)),
                Who::Tool => {
                    let all: Vec<String> = t.items[i..].iter().take_while(|x| x.who == Who::Tool).map(|x| x.text.clone()).collect();
                    let first = i;
                    i += all.len() - 1;
                    out.push(Part::Steps { first, all, open: t.opened.contains(&first) });
                }
            }
            i += 1;
        }
        out.extend(t.page.note.clone().map(Part::Note));
        out.extend(t.page.questions.iter().cloned().map(Part::Asks));
        if let (Some(doing), true) = (&t.page.doing, t.page.questions.is_empty()) {
            out.push(Part::Doing(doing.clone()));
        } else if t.items.is_empty() && t.page.note.is_none() {
            out.push(Part::Note("Nothing has been said here yet.".into()));
        }
        out
    }

    fn pc_page(&self) -> Vec<Part> {
        let fact = |name: &str, value: &str| Row::Fact { name: name.into(), value: value.into() };
        vec![
            group(vec![fact("Name", self.pc.as_deref().unwrap_or("")), fact("Connection", if self.reached { "Encrypted, on your network" } else { "Out of reach" }), fact("This phone may", "Watch only")]),
            Part::Note("Which projects this phone sees is set on the PC, in Settings, Phones.".into()),
            Part::Press { text: "Connect to another PC".into(), act: Do::Pair, main: false },
            Part::Press { text: "Disconnect this phone".into(), act: Do::Disconnect, main: false },
        ]
    }

    fn pair_page(&mut self, ui: &mut Ui) {
        let f = fonts();
        if self.pc.is_some() {
            let row = ui.row(self.body, Style::new().w(ALL).h(Len::Px(60.0)).pad(4.0, 6.0, 8.0, 4.0).cross(Align::Center));
            self.back_button(ui, row);
        }
        let list = ui.list(self.body, Style::new().w(ALL).h(ALL).pad(24.0, if self.pc.is_some() { 8.0 } else { 56.0 }, 24.0, 24.0).gap(12.0));
        self.list = list;
        let icon = Image::new(216, 216, hearth_icon::raster(216));
        ui.custom(list, Rc::new(move |c: &mut dyn Canvas, r: Rect| c.draw_image(&icon, r)), Style::new().size(72.0, 72.0));
        ui.text(list, Label::new("Connect to your PC", f.semi, 27.0, INK), Style::new().w(ALL).pad(0.0, 12.0, 0.0, 0.0));
        let say = "On the PC, open Hearth, then Settings, Phones, and choose Add a Phone. Read its code with this phone's camera, copy the text it shows and paste it here.";
        ui.paragraph(list, Paragraph::new(say, f.sans, 16.0, BODY).leading(1.35), Style::new().w(ALL));
        let mut field = Field::new(&self.typed, f.sans, 16.0, INK).placeholder("HEARTH1/…", MUTED);
        field.focus_ring = false;
        let field = ui.field(list, field, Style::new().w(ALL).h(Len::Px(52.0)).pad(16.0, 0.0, 16.0, 0.0).radius(14.0).fill(ALT));
        ui.set_name(field, "The PC's code");
        self.field = Some(field);
        let (words, fill) = if self.pairing { ("Connecting…", HOVER) } else { ("Connect", ACCENT) };
        let b = ui.button(list, press(words, f.semi, 16.0, if self.pairing { BODY } else { ON_ACCENT }, if self.pairing { HOVER } else { ACCENT_PRESS }), Style::new().w(ALL).h(Len::Px(52.0)).radius(14.0).fill(fill));
        self.acts.push((b, Do::Pair));
        if !self.pair_note.is_empty() {
            ui.paragraph(list, Paragraph::new(&self.pair_note, f.sans, 15.0, AMBER).leading(1.3), Style::new().w(ALL));
        }
        ui.paragraph(list, Paragraph::new("The connection is encrypted and stays between this phone and your PC. For now this phone only watches: it can change nothing there.", f.sans, 14.0, MUTED).leading(1.35), Style::new().w(ALL).pad(0.0, 6.0, 0.0, 0.0));
    }
}

fn head(text: &str) -> Part {
    Part::Head { text: text.into(), more: None }
}
fn group(rows: Vec<Row>) -> Part {
    Part::Group { rows, ember: false }
}
fn calm(title: &str, text: &str) -> Part {
    Part::Calm { title: title.into(), text: text.into() }
}

/// The end of the list is on the screen, or nearly.
fn is_at_end(ui: &Ui, list: Id) -> bool {
    match &ui.nodes[list].kind {
        Kind::List { scroll, content, .. } => scroll + ui.nodes[list].rect.h >= content - 80.0,
        _ => true,
    }
}
