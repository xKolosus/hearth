//! The screens: Now, Sessions, Queue, Usage, one conversation and what it changed, projects and one project's changes, files
//! and copies, the PC, and connecting to it. No system in here: the tests drive and draw them as they are.

use crate::data::{self, DiffSummary, FileView, Item, LandingPlan, Line, ModelCatalog, Page, Plan, ProjectDir, ProjectInfo, Queue, Session, Want, WantKind, Who, Window};
use crate::link::{PostError, Said, Why};
use crate::marks::{self, Sign};
use crate::offer::{self, Offer};
use crate::parts::{dot, fonts, ink::*, press, sign, theme, Do, Filter, Pages, Part, Row, Segment, Side, Tab, Tone, ALL, SIDE, TOUCH};
use crate::prose::blocks;
use crate::words::{ago, many, now};
use hyperpane::canvas::{Canvas, Color, Image, Rect};
use hyperpane::platform::Insets;
use hyperpane::text::shape;
use hyperpane::widgets::{Align, Field, Id, Kind, Label, Len, Paragraph, Style, Ui, UiEvent};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Rows of Sessions at first, and with every "Show more".
const ROWS: usize = 40;
/// The most of a conversation that is kept on the phone.
const MOST_ITEMS: usize = 300;
/// And of its text, in bytes: all of it is measured whenever the page is laid out.
const MOST_TEXT: usize = 400_000;
/// The most sessions Now lists under "Needs you".
const MOST_NEEDS: usize = 20;
/// A request this new was not read yet: what is tapped or sent then was meant for what was there before.
const UNREAD: Duration = Duration::from_millis(700);
/// The height of the row to write in at most.
const MOST_WRITER: f32 = 150.0;
/// Seconds without the PC until the app says so.
const SOON: i64 = 4;

/// What the screens ask of the connection.
#[derive(Debug, PartialEq)]
pub enum Ask {
    Pair(Offer),
    /// This conversation of this PC is on the screen, or none.
    Talk(String, Option<String>),
    /// Has this PC do something.
    Act { pc: String, path: &'static str, mark: String, body: Value },
    /// Looks for this PC again, now.
    TryAgain(String),
    /// Forgets this PC.
    Disconnect(String),
    /// Reads this PC's sessions.
    Sessions(String),
    /// Reads this PC's projects.
    Projects(String),
    /// Reads what a session changed, and the lines of one file when named.
    Diff { pc: String, id: String, file: Option<String> },
    /// Reads what a project's main folder changed, and the lines of one file when named.
    ProjectDiff { pc: String, project: String, file: Option<String> },
    /// Reads one folder of a project; `path` is empty for its main folder.
    ProjectFiles { pc: String, project: String, path: String },
    /// Reads one file of a project.
    ProjectFile { pc: String, project: String, path: String },
    /// Has the PC remove a merged, clean copy of a project.
    CleanWorktree { pc: String, project: String, branch: String, mark: String },
    /// Reads the models this PC can start a new session with.
    Models(String),
    /// Starts a new session on this PC.
    NewSession { pc: String, mark: String, body: Value },
    /// Plans bringing a worktree branch into the project's main branch.
    PlanLand { pc: String, project: String, branch: String },
    /// Brings a worktree branch into the project's main branch.
    LandWorktree { pc: String, project: String, branch: String, expected_head: String, expected_base_head: String, mark: String },
}

#[derive(Clone, Debug, PartialEq)]
enum View {
    Tab(Tab),
    Talk,
    /// What the open conversation changed, and one file of it.
    Changes,
    Diff,
    Projects,
    /// One project, and one file of it.
    Project,
    Reader,
    /// Starting a new session on a PC.
    NewSession,
    /// Safe 2-step plan before bringing a worktree branch into its base branch.
    LandPlan,
    Pc,
    Pair,
}

impl View {
    /// It is about the open conversation.
    fn of_talk(&self) -> bool {
        matches!(self, View::Talk | View::Changes | View::Diff)
    }

    /// It is about the open project.
    fn of_project(&self) -> bool {
        matches!(self, View::Project | View::Reader | View::LandPlan)
    }
}

/// Something that is read only when the person asks for it. What was read stays while it is read again.
struct Fetched<T> {
    got: Option<T>,
    /// Why the last read brought nothing.
    failed: Option<String>,
    loading: bool,
}

impl<T> Default for Fetched<T> {
    fn default() -> Self {
        Fetched { got: None, failed: None, loading: false }
    }
}

impl<T> Fetched<T> {
    /// False while it is being read already.
    fn begin(&mut self) -> bool {
        if self.loading {
            return false;
        }
        (self.loading, self.failed) = (true, None);
        true
    }

    fn take(&mut self, got: Result<T, String>) {
        self.loading = false;
        match got {
            Ok(v) => (self.got, self.failed) = (Some(v), None),
            Err(why) => self.failed = Some(why),
        }
    }

    /// The line that says it is being read, or why it was not.
    fn word(&self) -> Option<Part> {
        match &self.failed {
            _ if self.loading => Some(Part::Note("Reading…".into())),
            Some(why) => Some(Part::Note(why.clone())),
            None => None,
        }
    }
}

/// What this phone knows of one PC.
#[derive(Default)]
struct Seen {
    key: String,
    name: String,
    reached: bool,
    /// Since when it is not. A moment without it, as when the phone changes networks, is not worth a word.
    lost: i64,
    why: Why,
    /// It is being looked for because the person asked.
    looking: bool,
    /// When it was last heard.
    heard: i64,
    /// The last answers as they came, kept for the next start.
    raw: [Value; 3],
    sessions: Option<Vec<Session>>,
    queue: Option<Queue>,
    plans: Option<Vec<Plan>>,
    projects: Fetched<Vec<ProjectInfo>>,
    models: Fetched<ModelCatalog>,
    /// As the PC last said; none before it did.
    may_act: Option<bool>,
}

impl Seen {
    fn new(key: String, name: String) -> Seen {
        Seen { key, name, reached: true, heard: now(), ..Seen::default() }
    }

    /// It answers, or has only just stopped.
    fn is_there(&self) -> bool {
        self.reached || now() - self.lost < SOON
    }

    fn take(&mut self, which: usize, v: Value, at: i64) {
        match which {
            0 => self.sessions = Some(data::sessions(&v).into_iter().map(|s| Session { pc: self.key.clone(), ..s }).collect()),
            1 => self.queue = Some(data::queue(&v, at)),
            _ => self.plans = Some(data::plans(&v)),
        }
        self.raw[which] = v;
    }

    fn need(&self) -> usize {
        self.sessions.iter().flatten().filter(|s| s.needs_you).count()
    }
}

#[derive(Default)]
struct Talk {
    /// The PC it is on.
    pc: String,
    id: String,
    page: Page,
    items: Vec<Item>,
    /// The thoughts and the runs of steps that are folded out, by the number of their (first) item.
    opened: HashSet<usize>,
    read: bool,
    gone: bool,
    /// What is on its way to the PC: its mark, and the written words it takes along.
    sending: Option<(String, Option<String>)>,
    /// What became of the last one: a word about it, or why it was not done.
    said: Option<Result<String, String>>,
    /// The options chosen so far, for each question, and for which request.
    picked: (String, Vec<Vec<usize>>),
    /// When the request on the screen came.
    want_since: Option<Instant>,
    /// A request came: its card is to be read from its top.
    new_want: bool,
    changes: Fetched<DiffSummary>,
    /// The file whose lines are shown.
    file: String,
    patch: Fetched<DiffSummary>,
}

/// The project on the screen.
#[derive(Default)]
struct Project {
    /// The PC it is on, and its name there.
    pc: String,
    name: String,
    segment: Segment,
    changes: Fetched<DiffSummary>,
    /// The folder shown under Files; empty for the main one.
    path: String,
    folder: Fetched<ProjectDir>,
    /// The file that is read.
    file: String,
    /// It was opened from Changes: its changed lines can be shown too.
    changed: bool,
    side: Side,
    patch: Fetched<DiffSummary>,
    view: Fetched<FileView>,
    /// What became of the last clean-up.
    cleaned: Option<Result<String, String>>,
}

/// A clean-up on its way to a PC.
struct Cleaning {
    pc: String,
    project: String,
    branch: String,
    mark: String,
}

struct NewSessionState {
    pc: String,
    project: String,
    provider: String,
    model: Option<String>,
    effort: Option<String>,
    show_older: bool,
    worktree: bool,
    prompt: String,
    /// Idempotent mark kept across retries until the request parameters change.
    mark: Option<String>,
    sending: Option<String>,
    error: Option<String>,
    from: View,
}

impl Default for NewSessionState {
    fn default() -> Self {
        NewSessionState {
            pc: String::new(),
            project: String::new(),
            provider: String::new(),
            model: None,
            effort: None,
            show_older: false,
            worktree: true,
            prompt: String::new(),
            mark: None,
            sending: None,
            error: None,
            from: View::Tab(Tab::Sessions),
        }
    }
}

#[derive(Default)]
struct LandState {
    pc: String,
    project: String,
    branch: String,
    plan: Fetched<LandingPlan>,
    /// When the current ready plan first appeared on screen (`UNREAD` guard).
    since: Option<Instant>,
    /// In-flight landing mark.
    landing: Option<String>,
    /// Idempotent mark kept across retries for `(project, branch, head, base_head, mark)`.
    mark: Option<(String, String, String, String, String)>,
    error: Option<String>,
}

/// Words that were written and not sent, and the mark they were last sent with.
#[derive(Default)]
struct Draft {
    text: String,
    mark: Option<String>,
}

pub struct App {
    view: View,
    tab: Tab,
    /// The PCs this phone is connected to, and the one that is shown.
    pcs: Vec<Seen>,
    at: usize,
    /// Stands for the shown one while there is none.
    none: Seen,
    filter: Filter,
    search: String,
    rows: usize,
    talk: Talk,
    /// The page the open conversation was opened from, when Back goes there and not to a tab.
    talk_from: Option<View>,
    project: Project,
    cleaning: Option<Cleaning>,
    new_session: NewSessionState,
    land: LandState,
    /// Pages with another number answer an earlier request.
    pub talk_number: u64,
    /// By the PC and the conversation.
    drafts: HashMap<(String, String), Draft>,
    pairing: bool,
    pair_note: String,
    typed: String,
    asks: Vec<Ask>,
    notice: Option<String>,
    marks: u32,
    insets: Insets,

    body: Id,
    list: Id,
    pages: Pages,
    /// Taps outside the list.
    acts: Vec<(Id, Do)>,
    nav: Option<Id>,
    nav_shows: Option<(Tab, usize)>,
    /// The line that says the PC is out of reach: all of it, its words and its button.
    stale: Option<[Id; 3]>,
    dot: Option<Id>,
    add_new: Option<Id>,
    field: Option<Id>,
    /// The composer row at the bottom, and its optional Stop button.
    writer: Option<(Id, Option<Id>)>,
    /// The `Start session` button and label inside the new-session composer.
    new_start: Option<(Id, Id)>,
}

impl App {
    /// `pcs`: the key and the name of each PC the phone knows.
    pub fn new(pcs: Vec<(String, String)>) -> (Ui, App) {
        let mut ui = Ui::new(theme());
        let body = ui.column(ui.root, Style::new().w(ALL).h(ALL).fill(BG));
        let view = if !pcs.is_empty() { View::Tab(Tab::Now) } else { View::Pair };
        let mut app = App {
            view,
            tab: Tab::Now,
            pcs: pcs.into_iter().map(|(key, name)| Seen::new(key, name)).collect(),
            at: 0,
            none: Seen::default(),
            filter: Filter::All,
            search: String::new(),
            rows: ROWS,
            talk: Talk::default(),
            talk_from: None,
            project: Project::default(),
            cleaning: None,
            new_session: NewSessionState::default(),
            land: LandState::default(),
            talk_number: 0,
            drafts: HashMap::new(),
            pairing: false,
            pair_note: String::new(),
            typed: String::new(),
            asks: Vec::new(),
            notice: None,
            marks: 0,
            insets: Insets::default(),
            body,
            list: body,
            pages: Pages::default(),
            acts: Vec::new(),
            nav: None,
            nav_shows: None,
            stale: None,
            dot: None,
            add_new: None,
            field: None,
            writer: None,
            new_start: None,
        };
        app.build(&mut ui);
        (ui, app)
    }

    pub fn asks(&mut self) -> Vec<Ask> {
        std::mem::take(&mut self.asks)
    }

    fn seen(&self) -> &Seen {
        self.pcs.get(self.at).unwrap_or(&self.none)
    }

    /// The PC that the open page is about: a conversation can be on another one.
    fn shown(&self) -> &Seen {
        let of_talk = || self.pcs.iter().find(|p| p.key == self.talk.pc);
        if self.view.of_talk() {
            of_talk().unwrap_or(&self.none)
        } else if self.view.of_project() {
            self.pcs.iter().find(|p| p.key == self.project.pc).unwrap_or(&self.none)
        } else if self.view == View::NewSession {
            self.pcs.iter().find(|p| p.key == self.new_session.pc).unwrap_or(&self.none)
        } else {
            self.seen()
        }
    }

    /// What is on the screen, for the next start: it then shows at once, before a PC answers.
    pub fn saved(&self) -> Option<String> {
        let of = |p: &Seen| {
            let [sessions, queue, usage] = &p.raw;
            (p.key.clone(), json!({"at": p.heard, "sessions": sessions, "queue": queue, "usage": usage}))
        };
        let all: serde_json::Map<String, Value> = self.pcs.iter().map(of).collect();
        (!all.is_empty()).then(|| json!({"shown": self.seen().key, "pcs": all}).to_string())
    }

    pub fn restore(&mut self, ui: &mut Ui, saved: &str) {
        let Ok(v) = serde_json::from_str::<Value>(saved) else { return };
        for p in &mut self.pcs {
            let of = &v["pcs"][&p.key];
            let Some(at) = of["at"].as_i64() else { continue };
            for (which, key) in ["sessions", "queue", "usage"].into_iter().enumerate() {
                if of[key].is_object() {
                    p.take(which, of[key].clone(), at);
                }
            }
            p.heard = at;
        }
        self.at = self.pcs.iter().position(|p| v["shown"] == p.key.as_str()).unwrap_or(0);
        self.build(ui);
    }

    /// Puts what the connection to one PC told on the screen.
    pub fn hear(&mut self, ui: &mut Ui, key: &str, all: Vec<Said>) {
        if all.is_empty() {
            return;
        }
        // Most answers say that nothing changed: those draw nothing again.
        let (mut rebuild, mut news) = (false, false);
        for said in all {
            match said {
                Said::Paired(name) => {
                    self.pcs.retain(|p| p.key != key);
                    self.pcs.push(Seen::new(key.to_string(), name));
                    self.at = self.pcs.len() - 1;
                    (self.pairing, self.talk) = (false, Talk::default());
                    self.typed.clear();
                    (self.view, self.tab) = (View::Tab(Tab::Now), Tab::Now);
                    rebuild = true;
                    continue;
                }
                Said::NotPaired(why) => {
                    (self.pairing, self.pair_note) = (false, why);
                    rebuild |= self.view == View::Pair;
                    continue;
                }
                Said::PutOut => {
                    rebuild |= self.leave_pc(key, true);
                    news |= self.view == View::Projects;
                    continue;
                }
                Said::Projects(got) => {
                    if let Some(p) = self.pcs.iter_mut().find(|p| p.key == key) {
                        p.projects.take(got.map(|v| data::projects(&v)));
                        if self.new_session.pc == key {
                            self.seed_new_session();
                        }
                        news |= matches!(self.view, View::Projects | View::Project | View::NewSession);
                    }
                    continue;
                }
                Said::Models(got) => {
                    if let Some(p) = self.pcs.iter_mut().find(|p| p.key == key) {
                        p.models.take(got.map(|v| data::model_catalog(&v)));
                        if self.new_session.pc == key {
                            self.seed_new_session();
                        }
                        news |= self.view == View::NewSession;
                    }
                    continue;
                }
                Said::StartedSession(mark, done) => {
                    news |= self.started_session(ui, &mark, done);
                    continue;
                }
                Said::LandingPlan { project, branch, got } => {
                    if self.land.pc == key && self.land.project == project && self.land.branch == branch {
                        let prev = self.land.plan.got.as_ref().map(|p| (p.head.clone(), p.base_head.clone()));
                        self.land.plan.take(got.map(|v| data::landing_plan(&v)));
                        let next = self.land.plan.got.as_ref().map(|p| (p.head.clone(), p.base_head.clone()));
                        if self.land.plan.failed.is_none() && self.land.plan.got.as_ref().is_some_and(|p| p.ready) {
                            if prev != next || self.land.since.is_none() {
                                self.land.since = Some(Instant::now());
                            }
                        } else {
                            self.land.since = None;
                        }
                        news |= self.view == View::LandPlan;
                    }
                    continue;
                }
                Said::LandedWorktree(mark, done) => {
                    news |= self.landed_worktree(ui, &mark, done);
                    continue;
                }
                Said::ProjectDiff { project, file, got } => {
                    if self.is_open(key, &project) {
                        let got = got.map(|v| data::diff(&v));
                        match file {
                            None => self.project.changes.take(got),
                            Some(f) if f == self.project.file => self.project.patch.take(got),
                            Some(_) => continue,
                        }
                        news |= self.view.of_project();
                    }
                    continue;
                }
                Said::ProjectFiles { project, path, got } => {
                    // Another folder may be on the screen by now.
                    if self.is_open(key, &project) && path == self.project.path {
                        self.project.folder.take(got.map(|v| data::project_dir(&v)));
                        news |= self.view.of_project();
                    }
                    continue;
                }
                Said::ProjectFile { project, path, got } => {
                    if self.is_open(key, &project) && path == self.project.file {
                        self.project.view.take(got.map(|v| data::file_view(&v)));
                        news |= self.view.of_project();
                    }
                    continue;
                }
                Said::CleanedWorktree(mark, done) => {
                    self.cleaned(&mark, done);
                    news |= matches!(self.view, View::Projects | View::Project);
                    continue;
                }
                Said::Diff { id, file, got } => {
                    if key == self.talk.pc && id == self.talk.id {
                        let got = got.map(|v| data::diff(&v));
                        match file {
                            None => self.talk.changes.take(got),
                            // Another file may be on the screen by now.
                            Some(f) if f == self.talk.file => self.talk.patch.take(got),
                            Some(_) => continue,
                        }
                        news |= matches!(self.view, View::Changes | View::Diff);
                    }
                    continue;
                }
                Said::Page(n, v) => {
                    if n == self.talk_number && key == self.talk.pc {
                        let page = data::page(&v);
                        if let Some(p) = self.pcs.iter_mut().find(|p| p.key == key) {
                            p.may_act = Some(page.may_act);
                        }
                        news |= self.take_page(page);
                    }
                    continue;
                }
                Said::Acted(mark, done) => {
                    self.acted(ui, &mark, done);
                    news = true;
                    continue;
                }
                Said::NoPage(n) => {
                    self.talk.gone |= n == self.talk_number && key == self.talk.pc;
                    news = true;
                    continue;
                }
                _ => {}
            }
            let Some(p) = self.pcs.iter_mut().find(|p| p.key == key) else { continue };
            news |= match said {
                Said::Reached(may_act) => !p.reached || may_act.is_some() && may_act != p.may_act,
                Said::Lost(why) => p.reached || p.looking || why != p.why,
                _ => true,
            };
            match said {
                Said::Sessions(v) => p.take(0, v, now()),
                Said::Queue(v) if v["error"].is_null() => p.take(1, v, now()),
                Said::Usage(v) => p.take(2, v, now()),
                Said::Reached(may_act) => {
                    (p.reached, p.looking, p.heard) = (true, false, now());
                    p.may_act = may_act.or(p.may_act);
                }
                Said::Lost(why) => {
                    if p.reached {
                        p.lost = now();
                    }
                    (p.reached, p.looking, p.why) = (false, false, why);
                }
                _ => {}
            }
        }
        if rebuild {
            self.build(ui);
        } else if news {
            self.refresh(ui);
        }
    }

    /// False when it holds nothing that was not there.
    fn take_page(&mut self, page: Page) -> bool {
        let t = &mut self.talk;
        let as_before = |p: &Page| Page { items: Vec::new(), older: t.page.older, next: None, more: false, ..p.clone() } == Page { next: None, more: false, ..t.page.clone() };
        let news = !t.read || page.fresh || !page.items.is_empty() || !as_before(&page);
        if page.fresh || !t.read {
            t.items.clear();
            t.opened.clear();
        }
        let older = if page.fresh || !t.read { page.older } else { t.page.older };
        t.items.extend(page.items.iter().cloned());
        if let Some(new) = page.want.as_ref().filter(|w| t.page.want.as_ref().is_none_or(|old| old.id != w.id)) {
            t.want_since = Some(Instant::now());
            t.new_want = !new.detail.is_empty() || matches!(new.kind, WantKind::Questions(_));
        }
        t.page = Page { items: Vec::new(), older, ..page };
        let mut bytes = 0;
        let fits = t.items.iter().rev().take(MOST_ITEMS).take_while(|i| {
            bytes += i.text.len();
            bytes <= MOST_TEXT
        });
        let kept = fits.count().max(1);
        if t.items.len() > kept {
            // Some more than needed: each time, the whole page is drawn again.
            let gone = t.items.len() - (kept - kept / 6);
            t.items.drain(..gone);
            // What is open is known by its number, and stays open.
            t.opened = t.opened.iter().filter_map(|i| i.checked_sub(gone)).collect();
            t.page.older = true;
        }
        t.read = true;
        news
    }

    /// The PC is gone from this phone. True when the open page was about it.
    fn leave_pc(&mut self, key: &str, put_out: bool) -> bool {
        let Some(i) = self.pcs.iter().position(|p| p.key == key) else { return false };
        let was_open = self.shown().key == key || self.at == i;
        let name = self.pcs.remove(i).name;
        if i < self.at || self.at == self.pcs.len() {
            self.at = self.at.saturating_sub(1);
        }
        if self.talk.pc == key {
            self.talk = Talk::default();
        }
        if self.project.pc == key {
            self.project = Project::default();
        }
        if self.new_session.pc == key {
            self.new_session = NewSessionState::default();
        }
        if self.land.pc == key {
            self.land = LandState::default();
        }
        self.cleaning.take_if(|c| c.pc == key);
        if self.pcs.is_empty() || put_out && was_open {
            self.notice = None;
            self.view = View::Pair;
            self.pair_note = if put_out { format!("{name} no longer knows this phone. Have it show a new code and connect again.") } else { String::new() };
        } else if was_open {
            self.view = View::Pc;
        }
        was_open
    }

    /// A notification was tapped: that conversation, if this phone knows the PC and has heard of the session. False when
    /// not, and then nothing changes.
    pub fn open(&mut self, ui: &mut Ui, pc_key: &str, session_id: &str) -> bool {
        let Some(at) = self.pcs.iter().position(|p| p.key == pc_key) else { return false };
        if !self.pcs[at].sessions.iter().flatten().any(|s| s.id == session_id) {
            return false;
        }
        self.at = at;
        if self.view == View::Talk && self.talk.pc == pc_key && self.talk.id == session_id {
            return true;
        }
        ui.focus(None, false);
        (self.search, self.rows, self.tab) = (String::new(), ROWS, Tab::Now);
        // The conversation that was open is no longer asked for.
        self.go(ui, View::Tab(Tab::Now));
        self.act(ui, Do::Open(pc_key.to_string(), session_id.to_string()));
        true
    }

    /// A `hearth://` link opened the app (camera scan or another app). Android cannot tell them apart, so the address is
    /// shown and the person still taps Connect.
    pub fn scanned(&mut self, ui: &mut Ui, text: &str) {
        if self.pairing {
            return;
        }
        self.offered(ui, text);
    }

    /// A code that came from outside: another app shared it. The person still says Connect.
    pub fn offered(&mut self, ui: &mut Ui, text: &str) {
        self.typed = text.trim().to_string();
        self.pair_note = match offer::read(&self.typed) {
            Err(why) => why,
            Ok(o) if o.addresses.iter().any(|a| a.ip().is_loopback()) => {
                "Another app handed over this code, and it leads to this phone itself. That is right only while a cable connects it to your PC. Otherwise do not connect.".into()
            }
            Ok(o) => {
                let to: Vec<String> = o.addresses.iter().map(|a| a.ip().to_string()).collect();
                format!("Another app handed over this code. It leads to {}. Connect only if you have just read it from your own PC.", to.join(" or "))
            }
        };
        self.go(ui, View::Pair);
    }

    /// Each second: the times on the screen.
    pub fn tick(&mut self, ui: &mut Ui) {
        self.pages.tick(ui);
        self.show_link(ui);
    }

    /// The colour goes on under the phone's own bars; what is tapped stays clear of them and of its keyboard.
    pub fn keep_clear(&mut self, ui: &mut Ui, i: Insets) {
        let moved = i.keyboard != self.insets.keyboard;
        let follows = moved && self.view == View::Talk && is_at_end(ui, self.list);
        // Sent away with Back, it would come up again at a touch anywhere while a field has the focus.
        if moved && i.keyboard == 0.0 {
            ui.focus(None, false);
        }
        self.insets = i;
        let low = i.bottom.max(i.keyboard);
        let writes = self.writer.is_some_and(|w| ui.nodes[w.0].visible);
        let under = if writes || self.nav.is_some() && i.keyboard == 0.0 { 0.0 } else { low };
        ui.set_pad(self.body, [i.left, i.top, i.right, under]);
        if let Some((row, ..)) = self.writer {
            let right = if self.view == View::NewSession { 12.0 } else { 8.0 };
            ui.set_pad(row, [12.0, 8.0, right, 8.0 + low]);
        }
        if let Some(nav) = self.nav {
            ui.set_visible(nav, i.keyboard == 0.0);
            ui.set_pad(nav, [0.0, 0.0, 0.0, i.bottom]);
        }
        if follows {
            self.show_end(ui);
            self.show_top_of_want(ui);
        }
    }

    /// A page back; false on the app's first one.
    pub fn back(&mut self, ui: &mut Ui) -> bool {
        match self.view {
            View::Diff => self.go(ui, View::Changes),
            View::Changes => self.go(ui, View::Talk),
            View::Talk => {
                let to = self.talk_from.take().unwrap_or(View::Tab(self.tab));
                self.go(ui, to);
            }
            View::Reader => self.go(ui, View::Project),
            View::LandPlan => self.go(ui, View::Project),
            View::NewSession => {
                let to = self.new_session.from.clone();
                self.go(ui, to);
            }
            // Up one folder first.
            View::Project if self.project.segment == Segment::Files && !self.project.path.is_empty() => {
                let up = self.project.path.rsplit_once('/').map_or_else(String::new, |p| p.0.to_string());
                self.folder(ui, up);
            }
            View::Project => self.go(ui, View::Projects),
            View::Projects | View::Pc => self.go(ui, View::Tab(self.tab)),
            View::Pair if !self.pcs.is_empty() => self.go(ui, View::Tab(self.tab)),
            View::Tab(Tab::Now) | View::Pair => return false,
            View::Tab(_) => {
                self.tab = Tab::Now;
                self.go(ui, View::Tab(Tab::Now));
            }
        }
        true
    }

    fn go(&mut self, ui: &mut Ui, view: View) {
        if self.view.of_talk() && !view.of_talk() {
            self.asks.push(Ask::Talk(std::mem::take(&mut self.talk.pc), None));
            self.talk = Talk::default();
        }
        // A request that came while another page was up has not been seen yet.
        if view == View::Talk && self.view != View::Talk && self.talk.page.want.is_some() {
            (self.talk.want_since, self.talk.new_want) = (Some(Instant::now()), true);
        }
        if view == View::LandPlan && self.view != View::LandPlan && self.land.plan.got.as_ref().is_some_and(|p| p.ready) {
            self.land.since = Some(Instant::now());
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
                } else if self.view == View::Talk {
                    // Other words are another message.
                    *self.draft() = Draft { text, mark: None };
                    self.fit_writer(ui);
                } else if self.view == View::NewSession {
                    if self.new_session.prompt != text {
                        self.new_session.prompt = text;
                        self.new_session.mark = None;
                    }
                    self.fit_writer(ui);
                } else {
                    (self.search, self.rows) = (text, ROWS);
                    self.refresh(ui);
                }
            }
            UiEvent::Submit(id) if Some(id) == self.field && self.view == View::Pair => self.act(ui, Do::Pair),
            UiEvent::Submit(id) if Some(id) == self.field && self.view == View::Talk => self.act(ui, Do::Send),
            _ => {}
        }
    }

    fn act(&mut self, ui: &mut Ui, act: Do) {
        // The answer is what one wants to see next, so the keyboard goes.
        if matches!(act, Do::Send | Do::Stop | Do::Allow(_) | Do::Deny(_) | Do::Changes | Do::Projects | Do::Project(..) | Do::NewSession | Do::StartSession | Do::PlanLand(_) | Do::ConfirmLand(..)) {
            ui.focus(None, false);
        }
        match act {
            Do::Tab(tab) => {
                if tab != self.tab {
                    self.notice = None;
                }
                if tab == Tab::Sessions && self.tab != tab {
                    (self.search, self.rows) = (String::new(), ROWS);
                }
                self.tab = tab;
                self.go(ui, View::Tab(tab));
            }
            Do::Use(key) => {
                self.at = self.pcs.iter().position(|p| p.key == key).unwrap_or(self.at);
                (self.search, self.rows, self.tab) = (String::new(), ROWS, Tab::Now);
                self.go(ui, View::Tab(Tab::Now));
            }
            Do::Open(pc, id) => {
                self.notice = None;
                self.asks.push(Ask::Talk(pc.clone(), Some(id.clone())));
                self.talk = Talk { pc, id, ..Talk::default() };
                self.talk_from = Some(self.view.clone()).filter(|v| matches!(v, View::Projects | View::Project));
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
            Do::Projects => {
                self.notice = None;
                for p in &mut self.pcs {
                    if p.projects.begin() {
                        self.asks.push(Ask::Projects(p.key.clone()));
                    }
                }
                self.show_page(ui, View::Projects);
            }
            Do::Changes => {
                if self.talk.changes.begin() {
                    self.asks.push(Ask::Diff { pc: self.talk.pc.clone(), id: self.talk.id.clone(), file: None });
                }
                self.show_page(ui, View::Changes);
            }
            Do::Project(pc, name) => {
                self.notice = None;
                self.project = Project { pc, name, ..Project::default() };
                self.load_segment();
                self.go(ui, View::Project);
            }
            Do::Segment(segment) => {
                if self.project.segment == segment {
                    return;
                }
                self.project.segment = segment;
                // What was read before is shown as it was.
                let unread = match segment {
                    Segment::Changes => self.project.changes.got.is_none(),
                    Segment::Files => self.project.folder.got.is_none(),
                    Segment::Worktrees => false,
                };
                if unread {
                    self.load_segment();
                }
                self.build(ui);
            }
            Do::Folder(path) => self.folder(ui, path),
            Do::ReadFile(file) => self.read_file(ui, file, Side::File),
            // Plan files are summary rows without a standalone diff page.
            Do::Diff(_) if self.view == View::LandPlan => {}
            // A file of the project's own changes, not of a conversation's.
            Do::Diff(file) if self.view == View::Project => self.read_file(ui, file, Side::Diff),
            Do::Side(side) => {
                if self.project.side == side {
                    return;
                }
                self.project.side = side;
                let unread = match side {
                    Side::Diff => self.project.patch.got.is_none(),
                    Side::File => self.project.view.got.is_none(),
                };
                if unread {
                    self.load_side();
                }
                self.build(ui);
            }
            Do::Refresh => {
                match self.view {
                    View::Reader => self.load_side(),
                    View::NewSession => {
                        let pc = self.new_session.pc.clone();
                        if let Some(p) = self.pcs.iter_mut().find(|p| p.key == pc) {
                            if p.projects.begin() {
                                self.asks.push(Ask::Projects(pc.clone()));
                            }
                            if p.models.begin() {
                                self.asks.push(Ask::Models(pc));
                            }
                        }
                    }
                    View::LandPlan => self.refresh_land(ui),
                    _ => self.load_segment(),
                }
                self.refresh(ui);
            }
            Do::Clean(branch) => self.clean(ui, branch),
            Do::NewSession => self.open_new_session(ui),
            Do::PickProject(name) => {
                if self.new_session.project != name {
                    self.new_session.project = name;
                    self.new_session.mark = None;
                    self.new_session.error = None;
                }
                self.refresh(ui);
            }
            Do::PickModel(provider, model) => {
                if self.new_session.provider != provider || self.new_session.model != model {
                    self.new_session.provider = provider;
                    self.new_session.model = model;
                    self.new_session.effort = None;
                    self.new_session.mark = None;
                    self.new_session.error = None;
                }
                self.refresh(ui);
            }
            Do::ToggleOlderModels => {
                self.new_session.show_older = !self.new_session.show_older;
                self.refresh(ui);
            }
            Do::PickEffort(effort) => {
                self.new_session.effort = if self.new_session.effort.as_deref() == Some(effort.as_str()) { None } else { Some(effort) };
                self.new_session.mark = None;
                self.new_session.error = None;
                self.refresh(ui);
            }
            Do::ToggleWorktree => {
                self.new_session.worktree = !self.new_session.worktree;
                self.new_session.mark = None;
                self.new_session.error = None;
                self.refresh(ui);
            }
            Do::StartSession => self.start_session(ui),
            Do::PlanLand(branch) => self.open_land_plan(ui, branch),
            Do::RefreshLand => self.refresh_land(ui),
            Do::ConfirmLand(head, base_head) => self.confirm_land(ui, head, base_head),
            Do::Diff(file) => {
                if self.talk.file != file {
                    (self.talk.file, self.talk.patch) = (file.clone(), Fetched::default());
                }
                if self.talk.patch.begin() {
                    self.asks.push(Ask::Diff { pc: self.talk.pc.clone(), id: self.talk.id.clone(), file: Some(file) });
                }
                self.show_page(ui, View::Diff);
            }
            Do::Steps(first) => {
                if !self.talk.opened.remove(&first) {
                    self.talk.opened.insert(first);
                }
                // Not `refresh`: at the end of the page that would go on to the new end, past what was opened to be read.
                let parts = self.talk_page();
                self.pages.show(ui, self.list, parts);
            }
            Do::Send => self.send(ui),
            Do::Stop => self.tell(ui, "/stop", json!({}), false),
            Do::Allow(id) | Do::Deny(id) if !self.may_answer(&id) => {}
            Do::Allow(_) => match self.talk.page.want.as_ref().map(|w| &w.kind) {
                Some(WantKind::Questions(_)) => self.send(ui),
                Some(_) => self.reply(ui, json!({"reply": "allow"}), false),
                None => {}
            },
            // What is written says what to do instead.
            Do::Deny(_) => {
                let text = self.draft().text.trim().to_string();
                self.reply(ui, json!({"reply": "deny", "text": text}), true);
            }
            Do::Pick(q, o) => {
                let Some(Want { id, kind: WantKind::Questions(all), .. }) = &self.talk.page.want else { return };
                let Some(choice) = all.get(q) else { return };
                if self.talk.picked.0 != *id {
                    self.talk.picked = (id.clone(), vec![Vec::new(); all.len()]);
                }
                let chosen = &mut self.talk.picked.1;
                chosen.resize(all.len().max(chosen.len()), Vec::new());
                let Some(picked) = chosen.get_mut(q) else { return };
                match picked.iter().position(|p| *p == o) {
                    Some(at) => drop(picked.remove(at)),
                    None => {
                        if !choice.multi {
                            picked.clear();
                        }
                        picked.push(o);
                        picked.sort();
                    }
                }
                self.refresh(ui);
            }
            Do::TryAgain => {
                let key = self.shown().key.clone();
                if let Some(p) = self.pcs.iter_mut().find(|p| p.key == key && !p.looking) {
                    p.looking = true;
                    self.asks.push(Ask::TryAgain(key));
                    self.show_link(ui);
                }
            }
            Do::Disconnect => {
                let key = self.seen().key.clone();
                self.leave_pc(&key, false);
                self.asks.push(Ask::Disconnect(key));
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

    /// Goes to the page, or only draws it again when it is up.
    fn show_page(&mut self, ui: &mut Ui, view: View) {
        if self.view == view {
            self.refresh(ui);
        } else {
            self.go(ui, view);
        }
    }

    // ---- One project.

    fn is_open(&self, pc: &str, project: &str) -> bool {
        self.project.pc == pc && self.project.name == project
    }

    /// Asks for what the shown segment holds, unless it is on its way.
    fn load_segment(&mut self) {
        let (pc, project) = (self.project.pc.clone(), self.project.name.clone());
        match self.project.segment {
            Segment::Changes => {
                if self.project.changes.begin() {
                    self.asks.push(Ask::ProjectDiff { pc, project, file: None });
                }
            }
            Segment::Files => {
                if self.project.folder.begin() {
                    self.asks.push(Ask::ProjectFiles { pc, project, path: self.project.path.clone() });
                }
            }
            Segment::Worktrees => {
                if let Some(p) = self.pcs.iter_mut().find(|p| p.key == pc) {
                    if p.projects.begin() {
                        self.asks.push(Ask::Projects(pc));
                    }
                }
            }
        }
    }

    /// The same for the open file: its changed lines, or all of it.
    fn load_side(&mut self) {
        let (pc, project, path) = (self.project.pc.clone(), self.project.name.clone(), self.project.file.clone());
        match self.project.side {
            Side::Diff => {
                if self.project.patch.begin() {
                    self.asks.push(Ask::ProjectDiff { pc, project, file: Some(path) });
                }
            }
            Side::File => {
                if self.project.view.begin() {
                    self.asks.push(Ask::ProjectFile { pc, project, path });
                }
            }
        }
    }

    fn folder(&mut self, ui: &mut Ui, path: String) {
        (self.project.path, self.project.folder) = (path, Fetched::default());
        self.load_segment();
        self.build(ui);
    }

    fn read_file(&mut self, ui: &mut Ui, file: String, side: Side) {
        let p = &mut self.project;
        (p.file, p.side, p.changed) = (file, side, side == Side::Diff);
        (p.patch, p.view) = (Fetched::default(), Fetched::default());
        self.load_side();
        self.go(ui, View::Reader);
    }

    fn store_note(&mut self, pc: &str, project: &str, note: String) {
        if self.is_open(pc, project) && self.project.segment == Segment::Worktrees {
            self.project.cleaned = Some(Ok(note));
        } else {
            self.notice = Some(note);
        }
    }

    /// One clean-up at a time, and only where the PC lets this phone act.
    fn clean(&mut self, ui: &mut Ui, branch: String) {
        let may = self.shown().may_act == Some(true);
        if !may || self.cleaning.is_some() {
            return;
        }
        self.marks += 1;
        let mark = format!("{:x}-{}", crate::words::moment(), self.marks);
        let (pc, project) = (self.project.pc.clone(), self.project.name.clone());
        self.notice = None;
        self.project.cleaned = None;
        self.asks.push(Ask::CleanWorktree { pc: pc.clone(), project: project.clone(), branch: branch.clone(), mark: mark.clone() });
        self.cleaning = Some(Cleaning { pc, project, branch, mark });
        self.refresh(ui);
    }

    fn cleaned(&mut self, mark: &str, done: Result<Option<String>, String>) {
        let Some(c) = self.cleaning.take_if(|c| c.mark == mark) else { return };
        if done.is_ok() {
            // Asked even while an earlier read is on its way: that one may still name the copy.
            if let Some(p) = self.pcs.iter_mut().find(|p| p.key == c.pc) {
                p.projects.begin();
                self.asks.push(Ask::Projects(c.pc.clone()));
            }
        }
        if self.is_open(&c.pc, &c.project) {
            self.project.cleaned = Some(done.map(|note| note.unwrap_or_else(|| "Cleaned.".into())));
        }
    }

    // ---- New session & safe branch landing.

    fn open_new_session(&mut self, ui: &mut Ui) {
        if self.shown().may_act != Some(true) {
            return;
        }
        self.notice = None;
        let (pc, project, from) = if self.view == View::Project {
            (self.project.pc.clone(), self.project.name.clone(), View::Project)
        } else {
            let p = self.seen();
            let first = p.projects.got.as_ref().and_then(|all| all.first()).map(|i| i.name.clone()).unwrap_or_default();
            (p.key.clone(), first, View::Tab(Tab::Sessions))
        };
        self.new_session = NewSessionState { pc: pc.clone(), project, from, ..NewSessionState::default() };
        if let Some(p) = self.pcs.iter_mut().find(|p| p.key == pc) {
            if p.projects.got.is_none() && p.projects.begin() {
                self.asks.push(Ask::Projects(pc.clone()));
            }
            if p.models.got.is_none() && p.models.begin() {
                self.asks.push(Ask::Models(pc));
            }
        }
        self.seed_new_session();
        self.go(ui, View::NewSession);
    }

    fn seed_new_session(&mut self) {
        if self.new_session.mark.is_some() {
            return;
        }
        let Some(p) = self.pcs.iter().find(|p| p.key == self.new_session.pc) else { return };
        if self.new_session.project.is_empty() {
            if let Some(first) = p.projects.got.as_ref().and_then(|all| all.first()) {
                self.new_session.project = first.name.clone();
            }
        }
        let Some(catalog) = &p.models.got else { return };
        let valid = !self.new_session.provider.is_empty() && catalog.providers.iter().any(|pm| pm.startable && pm.provider == self.new_session.provider);
        if !valid {
            if let Some(first) = catalog.providers.iter().find(|pm| pm.startable) {
                let model = first.models.iter().find(|m| !m.older).or_else(|| first.models.first()).map(|m| m.id.clone());
                self.new_session.provider = first.provider.clone();
                self.new_session.model = model;
                self.new_session.effort = None;
            }
        }
    }

    fn start_session(&mut self, ui: &mut Ui) {
        if self.new_session.sending.is_some() {
            return;
        }
        if self.shown().may_act != Some(true) {
            self.new_session.error = Some("This phone may only watch. Start new sessions on the PC.".into());
            self.refresh(ui);
            return;
        }
        self.notice = None;
        let ns = &self.new_session;
        let prompt = ns.prompt.trim().to_string();
        if ns.project.is_empty() {
            self.new_session.error = Some("Choose a project first.".into());
            self.refresh(ui);
            return;
        }
        if ns.provider.is_empty() {
            self.new_session.error = Some("Choose a model first.".into());
            self.refresh(ui);
            return;
        }
        if prompt.is_empty() {
            self.new_session.error = Some("Write what the agent should do.".into());
            self.refresh(ui);
            return;
        }
        self.marks += 1;
        let fresh = format!("{:x}-{}", crate::words::moment(), self.marks);
        let mark = self.new_session.mark.get_or_insert(fresh).clone();
        let ns = &self.new_session;
        let mut body = json!({
            "id": ns.project,
            "provider": ns.provider,
            "worktree": ns.worktree,
            "prompt": prompt,
        });
        if let Some(model) = &ns.model {
            body["model"] = json!(model);
        }
        if let Some(effort) = &ns.effort {
            body["effort"] = json!(effort);
        }
        let pc = ns.pc.clone();
        self.new_session.sending = Some(mark.clone());
        self.new_session.error = None;
        self.asks.push(Ask::NewSession { pc, mark, body });
        self.refresh(ui);
    }

    fn started_session(&mut self, ui: &mut Ui, mark: &str, done: Result<Value, PostError>) -> bool {
        if self.new_session.sending.as_deref() != Some(mark) {
            return false;
        }
        self.new_session.sending = None;
        let v = match done {
            Ok(v) => v,
            Err(PostError { why, keep_mark }) => {
                if !keep_mark {
                    self.new_session.mark = None;
                }
                self.new_session.error = Some(why);
                return self.view == View::NewSession;
            }
        };
        let Some(started) = data::started_session(&v) else {
            self.new_session.mark = None;
            self.new_session.error = Some("The PC did not say whether it started the session.".into());
            return self.view == View::NewSession;
        };
        let pc = self.new_session.pc.clone();
        let project = self.new_session.project.clone();
        let from = self.new_session.from.clone();
        if let Some(p) = self.pcs.iter_mut().find(|p| p.key == pc) {
            p.projects.begin();
            self.asks.push(Ask::Projects(pc.clone()));
        }
        self.new_session = NewSessionState::default();
        let default_note = || "Started session.".to_string();
        match started.session_id {
            Some(session_id) if self.view == View::NewSession => {
                ui.focus(None, false);
                self.asks.push(Ask::Talk(pc.clone(), Some(session_id.clone())));
                self.talk = Talk { pc, id: session_id, said: started.note.map(Ok), ..Talk::default() };
                self.talk_from = Some(from);
                self.go(ui, View::Talk);
                false
            }
            Some(_) => {
                self.asks.push(Ask::Sessions(pc.clone()));
                self.store_note(&pc, &project, started.note.unwrap_or_else(default_note));
                matches!(self.view, View::Tab(Tab::Now | Tab::Sessions) | View::Project)
            }
            None => {
                self.asks.push(Ask::Sessions(pc.clone()));
                self.store_note(&pc, &project, started.note.unwrap_or_else(default_note));
                if self.view == View::NewSession {
                    ui.focus(None, false);
                    self.go(ui, from);
                    false
                } else {
                    matches!(self.view, View::Tab(Tab::Now | Tab::Sessions) | View::Project)
                }
            }
        }
    }

    fn open_land_plan(&mut self, ui: &mut Ui, branch: String) {
        if self.shown().may_act != Some(true) {
            return;
        }
        self.notice = None;
        let (pc, project) = (self.project.pc.clone(), self.project.name.clone());
        self.land = LandState { pc: pc.clone(), project: project.clone(), branch: branch.clone(), ..LandState::default() };
        self.land.plan.begin();
        self.asks.push(Ask::PlanLand { pc, project, branch });
        self.go(ui, View::LandPlan);
    }

    fn refresh_land(&mut self, ui: &mut Ui) {
        if self.shown().may_act != Some(true) {
            self.land.plan.loading = false;
            self.land.since = None;
            self.land.error = Some("This phone may only watch. Bring this branch in on the PC.".into());
            self.refresh(ui);
            return;
        }
        if self.land.plan.begin() {
            self.land.since = None;
            self.land.error = None;
            self.asks.push(Ask::PlanLand { pc: self.land.pc.clone(), project: self.land.project.clone(), branch: self.land.branch.clone() });
        }
        self.refresh(ui);
    }

    fn may_land(&self, head: &str, base_head: &str) -> bool {
        let Some(plan) = &self.land.plan.got else { return false };
        self.shown().may_act == Some(true)
            && !self.land.plan.loading
            && self.land.landing.is_none()
            && plan.ready
            && plan.head == head
            && plan.base_head == base_head
            && self.land.since.is_some_and(|t| t.elapsed() > UNREAD)
    }

    fn confirm_land(&mut self, ui: &mut Ui, head: String, base_head: String) {
        if !self.may_land(&head, &base_head) {
            return;
        }
        self.notice = None;
        let (pc, project, branch) = (self.land.pc.clone(), self.land.project.clone(), self.land.branch.clone());
        let mark = match &self.land.mark {
            Some((p, b, h, bh, m)) if *p == project && *b == branch && *h == head && *bh == base_head => m.clone(),
            _ => {
                self.marks += 1;
                let m = format!("{:x}-{}", crate::words::moment(), self.marks);
                self.land.mark = Some((project.clone(), branch.clone(), head.clone(), base_head.clone(), m.clone()));
                m
            }
        };
        self.land.landing = Some(mark.clone());
        self.land.error = None;
        self.asks.push(Ask::LandWorktree { pc, project, branch, expected_head: head, expected_base_head: base_head, mark });
        self.refresh(ui);
    }

    fn landed_worktree(&mut self, ui: &mut Ui, mark: &str, done: Result<Value, PostError>) -> bool {
        if self.land.landing.as_deref() != Some(mark) {
            return false;
        }
        self.land.landing = None;
        match done {
            Ok(v) => {
                let landed = data::landed_worktree(&v);
                if !landed.done {
                    self.land.mark = None;
                    self.land.error = Some(landed.note.unwrap_or_else(|| "The PC did not say whether it brought the branch in.".into()));
                    return self.view == View::LandPlan;
                }
                let (pc, project, branch) = (self.land.pc.clone(), self.land.project.clone(), self.land.branch.clone());
                let into = landed.into.unwrap_or_else(|| self.land_base());
                let note = landed.note.unwrap_or_else(|| format!("Brought {branch} into {into}."));
                if let Some(p) = self.pcs.iter_mut().find(|p| p.key == pc) {
                    p.projects.begin();
                    self.asks.push(Ask::Projects(pc.clone()));
                }
                self.land = LandState::default();
                if self.view == View::LandPlan {
                    if self.is_open(&pc, &project) {
                        self.project.segment = Segment::Worktrees;
                        self.project.cleaned = Some(Ok(note));
                        self.go(ui, View::Project);
                    } else {
                        self.notice = Some(note);
                        self.go(ui, View::Projects);
                    }
                    false
                } else {
                    self.store_note(&pc, &project, note);
                    matches!(self.view, View::Tab(Tab::Now | Tab::Sessions) | View::Project)
                }
            }
            Err(PostError { why, keep_mark }) => {
                if !keep_mark {
                    self.land.mark = None;
                }
                self.land.error = Some(why);
                self.view == View::LandPlan
            }
        }
    }

    fn land_base(&self) -> String {
        if let Some(into) = self.land.plan.got.as_ref().map(|p| p.into.as_str()).filter(|s| !s.is_empty()) {
            return into.to_string();
        }
        if let Some(branch) = self
            .pcs
            .iter()
            .find(|p| p.key == self.land.pc)
            .and_then(|p| p.projects.got.as_ref())
            .and_then(|all| all.iter().find(|i| i.name == self.land.project))
            .and_then(|i| i.default_branch.as_deref())
            .filter(|s| !s.is_empty())
        {
            return branch.to_string();
        }
        "main".to_string()
    }

    // ---- What the person sends.

    fn draft(&mut self) -> &mut Draft {
        self.drafts.entry((self.talk.pc.clone(), self.talk.id.clone())).or_default()
    }

    /// The request on the screen is the one the button was drawn for, and it did not just appear under the finger.
    fn may_answer(&self, id: &str) -> bool {
        self.talk.page.want.as_ref().is_some_and(|w| w.id == id) && self.talk.want_since.is_none_or(|t| t.elapsed() > UNREAD)
    }

    /// The written words: an answer while a question waits, a message otherwise.
    fn send(&mut self, ui: &mut Ui) {
        let text = self.draft().text.trim().to_string();
        let Some(Want { id, kind: WantKind::Questions(all), .. }) = self.talk.page.want.clone() else {
            if !text.is_empty() {
                self.tell(ui, "/say", json!({"text": text}), true);
            }
            return;
        };
        // Written before the question was there, the words are no answer to it.
        if !self.may_answer(&id) {
            return;
        }
        let none = Vec::new();
        let chosen = |q: usize| if self.talk.picked.0 == id { self.talk.picked.1.get(q).unwrap_or(&none) } else { &none };
        let answers: Vec<String> = all
            .iter()
            .enumerate()
            .map(|(q, c)| match chosen(q).as_slice() {
                [] => text.clone(),
                some => some.iter().filter_map(|&o| Some(c.options.get(o)?.0.as_str())).collect::<Vec<_>>().join(", "),
            })
            .collect();
        if answers.iter().any(String::is_empty) {
            self.talk.said = Some(Err("Choose an answer for each question, or write one below.".into()));
            self.refresh(ui);
            return;
        }
        let with_words = (0..all.len()).any(|q| chosen(q).is_empty());
        self.reply(ui, json!({"reply": "answers", "answers": answers}), with_words);
    }

    fn reply(&mut self, ui: &mut Ui, mut body: Value, with_words: bool) {
        let Some(want) = &self.talk.page.want else { return };
        body["ask"] = json!(want.id);
        self.tell(ui, "/answer", body, with_words);
    }

    /// One thing at a time. The same words after an answer that never came go with the same mark.
    fn tell(&mut self, ui: &mut Ui, path: &'static str, mut body: Value, with_words: bool) {
        if self.talk.sending.is_some() || !self.talk.page.may_act {
            return;
        }
        body["id"] = json!(self.talk.id);
        self.marks += 1;
        let new = format!("{:x}-{}", crate::words::moment(), self.marks);
        let mark = if path == "/say" { self.draft().mark.get_or_insert(new).clone() } else { new };
        let words = with_words.then(|| self.draft().text.clone());
        (self.talk.sending, self.talk.said) = (Some((mark.clone(), words)), None);
        self.asks.push(Ask::Act { pc: self.talk.pc.clone(), path, mark, body });
        self.refresh(ui);
    }

    fn acted(&mut self, ui: &mut Ui, mark: &str, done: Result<Option<String>, String>) {
        let sending = self.talk.sending.take_if(|s| s.0 == mark);
        if let (Ok(_), Some((_, Some(sent)))) = (&done, &sending) {
            // What was written after them meanwhile is the next message.
            if let Some(rest) = self.draft().text.strip_prefix(sent.as_str()).map(|r| r.trim_start().to_string()) {
                if let Some(field) = self.field.filter(|_| self.view == View::Talk) {
                    ui.set_field_text(field, &rest);
                }
                self.draft().text = rest;
                self.fit_writer(ui);
            }
        }
        // Its page may be closed by now: the words that went are no longer waiting to be sent.
        if done.is_ok() {
            self.drafts.retain(|_, d| d.mark.as_deref() != Some(mark));
        }
        if sending.is_none() {
            return;
        }
        if done.is_ok() {
            if self.talk.page.want.is_some() {
                self.talk.page.want = None;
            }
        }
        self.talk.said = match done {
            Ok(note) => note.map(Ok),
            Err(why) => Some(Err(why)),
        };
    }

    /// The row to write in, under a conversation.
    fn writer(&mut self, ui: &mut Ui) {
        let f = fonts();
        let row = ui.row(self.body, Style::new().w(ALL).fill(BAR).pad(12.0, 8.0, 8.0, 8.0).gap(4.0).cross(Align::End));
        let text = self.draft().text.clone();
        let mut field = Field::new(&text, f.sans, 16.0, INK).placeholder("Message", MUTED).multiline();
        field.focus_ring = false;
        let field = ui.field(row, field, Style::new().w(ALL).pad(16.0, 13.0, 16.0, 13.0).radius(20.0).fill(SURFACE));
        ui.set_name(field, "Message");
        self.field = Some(field);
        let round = |ui: &mut Ui, what: Sign, ink: Color, name: &str| {
            let b = ui.row(row, Style::new().size(TOUCH, TOUCH).radius(24.0).cross(Align::Center).main(Align::Center).clickable());
            sign(ui, b, what, ink, 24.0);
            ui.set_name(b, name);
            b
        };
        let stop = round(ui, Sign::Stop, RED, "Stop");
        let send = round(ui, Sign::Send, ACCENT, "Send");
        self.acts.extend([(stop, Do::Stop), (send, Do::Send)]);
        self.writer = Some((row, Some(stop)));
        self.show_writer(ui);
        self.fit_writer(ui);
    }

    /// The prompt field and `Start session` button under the new-session form.
    fn new_session_writer(&mut self, ui: &mut Ui) {
        let f = fonts();
        let row = ui.column(self.body, Style::new().w(ALL).fill(BAR).pad(12.0, 8.0, 12.0, 8.0).gap(8.0));
        let mut field = Field::new(&self.new_session.prompt, f.sans, 16.0, INK).placeholder("What should the agent do?", MUTED).multiline();
        field.focus_ring = false;
        let field = ui.field(row, field, Style::new().w(ALL).pad(16.0, 13.0, 16.0, 13.0).radius(16.0).fill(SURFACE));
        ui.set_name(field, "Prompt");
        self.field = Some(field);
        let btn = ui.row(row, Style::new().w(ALL).h(Len::Px(52.0)).radius(14.0).fill(ACCENT).cross(Align::Center).main(Align::Center).clickable());
        let label = ui.text(btn, Label::new("Start session", f.semi, 16.0, ON_ACCENT).align(Align::Center), Style::new());
        ui.set_name(btn, "Start session");
        self.acts.push((btn, Do::StartSession));
        self.writer = Some((row, None));
        self.new_start = Some((btn, label));
        self.show_writer(ui);
        self.fit_writer(ui);
    }

    /// It grows with its words up to a few lines, then scrolls.
    fn fit_writer(&self, ui: &mut Ui) {
        let Some(field) = self.field.filter(|_| matches!(self.view, View::Talk | View::NewSession)) else { return };
        ui.nodes[field].style.h = Len::Auto;
        ui.layout();
        if ui.nodes[field].rect.h > MOST_WRITER {
            ui.nodes[field].style.h = Len::Px(MOST_WRITER);
            ui.layout();
        }
    }

    fn show_writer(&mut self, ui: &mut Ui) {
        let Some((row, stop)) = self.writer else { return };
        if self.view == View::NewSession {
            if let Some((btn, label)) = self.new_start {
                let sending = self.new_session.sending.is_some();
                let words = if sending { "Starting…" } else { "Start session" };
                if ui.nodes[label].text() != words {
                    ui.set_text(label, words);
                }
                ui.set_fill(btn, Some(if sending { HOVER } else { ACCENT }));
            }
            if !ui.nodes[row].visible {
                ui.set_visible(row, true);
                self.keep_clear(ui, self.insets);
            }
            return;
        }
        if let Some(stop) = stop {
            ui.set_visible(stop, self.talk.page.runs_here);
        }
        let writes = self.talk.read && !self.talk.gone && self.talk.page.may_act;
        if ui.nodes[row].visible != writes {
            ui.set_visible(row, writes);
            self.keep_clear(ui, self.insets);
        }
    }

    // ---- The frame around a page.

    fn build(&mut self, ui: &mut Ui) {
        ui.clear(self.body);
        self.pages.forget();
        self.acts.clear();
        (self.nav, self.nav_shows, self.stale, self.dot, self.add_new, self.field, self.writer, self.new_start) = (None, None, None, None, None, None, None, None);
        if self.view == View::Pair {
            self.pair_page(ui);
        } else {
            self.header(ui);
            let stale = ui.column(self.body, Style::new().w(ALL).pad(SIDE, 9.0, SIDE, 9.0).gap(8.0).fill(AMBER_BG));
            let words = ui.paragraph(stale, Paragraph::new("", fonts().sans, 14.0, AMBER).leading(1.3), Style::new().w(ALL));
            let again = ui.button(stale, press("Try again", fonts().semi, 15.0, INK, HOVER), Style::new().h(Len::Px(TOUCH)).pad(18.0, 0.0, 18.0, 0.0).radius(14.0).fill(SURFACE));
            self.acts.push((again, Do::TryAgain));
            self.stale = Some([stale, words, again]);
            if self.view == View::Tab(Tab::Sessions) {
                self.finder(ui);
            }
            if self.view == View::Project {
                let of = |words, segment| (words, Do::Segment(segment), self.project.segment == segment);
                let all = [of("Changes", Segment::Changes), of("Files", Segment::Files), of("Worktrees", Segment::Worktrees)];
                self.strip(ui, all);
            }
            if self.view == View::Reader && self.project.changed {
                let of = |words, side| (words, Do::Side(side), self.project.side == side);
                let all = [of("Diff", Side::Diff), of("File", Side::File)];
                self.strip(ui, all);
            }
            self.list = ui.list(self.body, Style::new().w(ALL).h(ALL).pad(SIDE, 6.0, SIDE, 0.0));
            if self.view == View::Talk {
                self.writer(ui);
            } else if self.view == View::NewSession {
                self.new_session_writer(ui);
            }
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
            View::Pc => if self.pcs.len() > 1 { "Your PCs" } else { "Your PC" },
            View::Projects => "Projects",
            View::Changes => "Changes",
            View::NewSession => "New session",
            View::Talk | View::Diff | View::Project | View::Reader | View::LandPlan | View::Pair => "",
        };
        if matches!(self.view, View::Tab(_)) {
            ui.text(row, Label::new(title, f.semi, 27.0, INK), Style::new().w(ALL));
            if self.view == View::Tab(Tab::Sessions) {
                let add = ui.button(row, press("+ New", f.medium, 14.0, ON_ACCENT, ACCENT_PRESS), Style::new().h(Len::Px(40.0)).pad(12.0, 0.0, 12.0, 0.0).radius(12.0).fill(ACCENT));
                self.acts.push((add, Do::NewSession));
                self.add_new = Some(add);
            }
            let link = ui.row(row, Style::new().h(Len::Px(TOUCH)).pad(10.0, 0.0, 10.0, 0.0).gap(8.0).radius(12.0).cross(Align::Center).clickable());
            self.dot = Some(dot(ui, link, GREEN));
            let name = self.seen().name.clone();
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
        let known = self.shown().sessions.iter().flatten().find(|s| s.id == self.talk.id).cloned().unwrap_or_default();
        let (big, small, button) = match self.view {
            View::Projects => (title.to_string(), String::new(), ("Refresh", Do::Projects)),
            View::Changes => (title.to_string(), known.title, ("Refresh", Do::Changes)),
            View::Project => {
                let on = if self.pcs.len() > 1 { self.shown().name.clone() } else { String::new() };
                (self.project.name.clone(), on, ("Refresh", Do::Refresh))
            }
            View::NewSession => {
                let on = if self.pcs.len() > 1 { self.shown().name.clone() } else { String::new() };
                (title.to_string(), on, ("Refresh", Do::Refresh))
            }
            View::LandPlan => ("Bring in".to_string(), self.land.branch.clone(), ("Refresh", Do::RefreshLand)),
            View::Reader => {
                let file = &self.project.file;
                (file.rsplit('/').next().unwrap_or(file).to_string(), file.clone(), ("Refresh", Do::Refresh))
            }
            View::Diff => {
                let file = &self.talk.file;
                (file.rsplit('/').next().unwrap_or(file).to_string(), file.clone(), ("Refresh", Do::Diff(file.clone())))
            }
            _ => {
                let of = [known.project.as_str(), data::provider_name(&known.provider)].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" · ");
                (known.title, of, ("Changes", Do::Changes))
            }
        };
        let text = ui.column(row, Style::new().w(ALL));
        ui.text(text, Label::new(&big, f.medium, 17.0, INK), Style::new().w(ALL));
        if !small.is_empty() {
            ui.text(text, Label::new(&small, f.sans, 13.5, MUTED), Style::new().w(ALL));
        }
        if self.view == View::Project {
            let add = ui.button(row, press("+ New", f.medium, 14.0, ON_ACCENT, ACCENT_PRESS), Style::new().h(Len::Px(TOUCH)).pad(12.0, 0.0, 12.0, 0.0).radius(12.0).fill(ACCENT));
            self.acts.push((add, Do::NewSession));
            self.add_new = Some(add);
        }
        let b = ui.button(row, press(button.0, f.medium, 14.0, BODY, HOVER), Style::new().h(Len::Px(TOUCH)).pad(12.0, 0.0, 12.0, 0.0).radius(12.0).fill(SURFACE));
        self.acts.push((b, button.1));
    }

    /// Choices side by side under the header, the chosen one marked.
    fn strip<const N: usize>(&mut self, ui: &mut Ui, all: [(&str, Do, bool); N]) {
        let row = ui.row(self.body, Style::new().w(ALL).pad(SIDE, 4.0, SIDE, 8.0).gap(8.0));
        for (words, act, on) in all {
            let style = Style::new().w(ALL).h(Len::Px(40.0)).radius(12.0).fill(if on { HOVER } else { SURFACE });
            let chip = ui.button(row, press(words, fonts().medium, 15.0, if on { INK } else { MUTED }, HOVER), style);
            self.acts.push((chip, act));
        }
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
        // Not a filter: it opens a page of its own, so it stands apart.
        ui.column(chips, Style::new().w(ALL));
        let style = Style::new().h(Len::Px(40.0)).pad(12.0, 0.0, 12.0, 0.0).radius(12.0).fill(SURFACE);
        let projects = ui.button(chips, press("Projects", f.medium, 15.0, BODY, HOVER), style);
        self.acts.push((projects, Do::Projects));
    }

    fn show_nav(&mut self, ui: &mut Ui) {
        let Some(nav) = self.nav else { return };
        let need = self.pcs.iter().map(Seen::need).sum();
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

    /// Whether the PC answers. Out of reach, it says how old what is on the screen is, and what to do.
    fn show_link(&mut self, ui: &mut Ui) {
        let p = self.shown();
        let there = p.is_there();
        let words = if there {
            String::new()
        } else if p.looking {
            format!("Looking for {}…", p.name)
        } else {
            let old = now() - p.heard;
            let since = match p.sessions {
                None => format!("{} is out of reach.", p.name),
                Some(_) if old < 60 => "Out of reach. This is from a moment ago.".into(),
                Some(_) => format!("Out of reach. This is from {} ago.", ago(old)),
            };
            let todo = match p.why {
                Why::Silent => "The PC does not answer. Wake it, and see in its Hearth, under Settings, Phones, that the connection is on.",
                Why::Elsewhere => "This phone is not on the PC's network. Connect both to the same Wi-Fi or Tailscale. If they are, wake the PC.",
                Why::OtherCertificate => "The PC has a new certificate, and this phone only trusts the old one. Disconnect the PC here, then connect it with a new code.",
            };
            format!("{since} {todo}")
        };
        if let Some([stale, text, again]) = self.stale {
            ui.set_visible(stale, !words.is_empty());
            ui.set_visible(again, !p.looking);
            if ui.nodes[text].text() != words {
                ui.set_text(text, &words);
            }
        }
        if let Some(dot) = self.dot {
            ui.set_fill(dot, Some(if there { GREEN } else { AMBER }));
        }
    }

    // ---- What is on each page.

    fn show_new(&self, ui: &mut Ui) {
        if let Some(add) = self.add_new {
            let may = self.shown().may_act == Some(true);
            if ui.nodes[add].visible != may {
                ui.set_visible(add, may);
            }
        }
    }

    /// Shows the data as it is now, in the page that is open.
    fn refresh(&mut self, ui: &mut Ui) {
        if self.view == View::Pair {
            return;
        }
        self.show_link(ui);
        self.show_new(ui);
        self.show_nav(ui);
        self.show_writer(ui);
        let parts = match self.view {
            View::Tab(Tab::Now) => self.now_page(),
            View::Tab(Tab::Sessions) => self.sessions_page(),
            View::Tab(Tab::Queue) => self.queue_page(),
            View::Tab(Tab::Usage) => self.usage_page(),
            View::Talk => self.talk_page(),
            View::Changes => self.changes_page(),
            View::Diff => self.diff_page(),
            View::Projects => self.projects_page(),
            View::Project => self.project_page(),
            View::Reader => match self.project.side {
                Side::Diff => patch_parts(&self.project.patch),
                Side::File => file_parts(&self.project.view),
            },
            View::NewSession => self.new_session_page(),
            View::LandPlan => self.land_plan_page(),
            View::Pc => self.pc_page(),
            View::Pair => return,
        };
        let follows = self.view == View::Talk && is_at_end(ui, self.list);
        self.pages.show(ui, self.list, parts);
        // Someone reading further up is left where they are.
        if follows {
            self.show_end(ui);
            if self.talk.new_want {
                self.show_top_of_want(ui);
            }
        }
        // Kept for when the conversation is up again.
        if self.view == View::Talk {
            self.talk.new_want = false;
        }
    }

    fn show_end(&self, ui: &mut Ui) {
        ui.layout();
        if let Some(&last) = ui.nodes[self.list].children.last() {
            ui.scroll_into_view(last);
        }
    }

    /// A card higher than the screen would show its buttons first, and not what they allow.
    fn show_top_of_want(&self, ui: &mut Ui) {
        let Some(card) = self.pages.wanting() else { return };
        ui.layout();
        let (list, card) = (ui.nodes[self.list].rect, ui.nodes[card].rect);
        if card.y < list.y {
            if let Kind::List { scroll, .. } = &mut ui.nodes[self.list].kind {
                *scroll = (*scroll - (list.y - card.y)).max(0.0);
            }
            ui.layout();
        }
    }

    fn now_page(&self) -> Vec<Part> {
        let here = self.seen();
        if here.sessions.is_none() {
            return vec![calm("", "Reading from your PC…")];
        }
        // What waits for the person is here from every PC, the shown one's first.
        let others = self.pcs.iter().filter(|p| p.key != here.key);
        let all: Vec<(&Seen, &Session)> = std::iter::once(here).chain(others).flat_map(|p| p.sessions.iter().flatten().map(move |s| (p, s))).collect();
        // One that is out of reach may have stopped working long ago.
        let at_work = |p: &Seen, s: &Session| s.works() && (p.key == here.key || p.is_there());
        let mixed = of_several_projects(all.iter().filter(|(p, s)| s.needs_you || at_work(p, s)).map(|(_, s)| *s));
        let named = |p: &Seen, s: &Session| Row::Session(Session { on: (p.key != here.key).then(|| p.name.clone()), mixed, ..s.clone() });
        let need: Vec<Row> = all.iter().filter(|(_, s)| s.needs_you).map(|(p, s)| named(p, s)).collect();
        let work: Vec<Row> = all.iter().filter(|(p, s)| at_work(p, s)).map(|(p, s)| named(p, s)).collect();
        let mut out: Vec<Part> = self.notice.clone().map(Part::Note).into_iter().collect();
        if need.is_empty() {
            let text = if work.is_empty() { "No agent is working right now.".to_string() } else { format!("{} working.", many(work.len(), "agent is", "agents are")) };
            out.push(calm("Nothing needs you", &text));
        } else {
            let more = (need.len() > MOST_NEEDS).then(|| ("All".into(), Do::Show(Filter::NeedsYou)));
            out.push(Part::Head { text: if need.len() == 1 { "Needs you".into() } else { format!("Needs you · {}", need.len()) }, more });
            out.push(Part::Group { rows: need.into_iter().take(MOST_NEEDS).collect(), ember: true });
        }
        if !work.is_empty() {
            let more = (work.len() > 5).then(|| (format!("All {}", work.len()), Do::Show(Filter::Working)));
            out.push(Part::Head { text: "Working".into(), more });
            out.push(group(work.into_iter().take(5).collect()));
        }
        if let Some(q) = &here.queue {
            out.push(Part::Head { text: "Build queue".into(), more: Some(("Open".into(), Do::Tab(Tab::Queue))) });
            let mut rows: Vec<Row> = q.jobs.iter().filter(|j| j.running).take(2).cloned().map(Row::Running).collect();
            if q.queued > 0 {
                let next = q.jobs.iter().find(|j| !j.running).map(|j| j.who.clone()).unwrap_or_default();
                rows.push(Row::Queued { n: q.queued, next });
            }
            out.push(if rows.is_empty() { calm("", "Nothing is running or waiting.") } else { group(rows) });
        }
        let mut tight: Vec<(&Plan, &Window)> = here.plans.iter().flatten().flat_map(|p| p.windows.iter().map(move |w| (p, w))).filter(|(_, w)| !w.over).collect();
        tight.sort_by_key(|(_, w)| w.left);
        if !tight.is_empty() {
            out.push(Part::Head { text: "Runs out first".into(), more: Some(("All usage".into(), Do::Tab(Tab::Usage))) });
            out.push(group(tight.into_iter().take(2).map(|(p, w)| Row::Left { title: format!("{} · {}", p.name, w.name), window: w.clone() }).collect()));
        }
        out
    }

    fn sessions_page(&self) -> Vec<Part> {
        let mut out: Vec<Part> = self.notice.clone().map(Part::Note).into_iter().collect();
        let Some(sessions) = &self.seen().sessions else {
            out.push(calm("", "Reading from your PC…"));
            return out;
        };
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
            out.push(calm("", &text));
            return out;
        }
        let day = |s: &Session| match now() - s.last {
            _ if s.needs_you || s.works() => "Open now",
            ..=86_399 => "Last 24 hours",
            86_400..=604_799 => "This week",
            _ => "Earlier",
        };
        let mixed = of_several_projects(found.iter().copied());
        let mut last = "";
        for s in found.iter().take(self.rows) {
            if day(s) != last {
                last = day(s);
                out.push(head(last));
                out.push(group(Vec::new()));
            }
            if let Some(Part::Group { rows, .. }) = out.last_mut() {
                rows.push(Row::Session(Session { mixed, ..(*s).clone() }));
            }
        }
        if found.len() > self.rows {
            out.push(Part::Press { text: format!("Show more ({} left)", found.len() - self.rows), act: Do::More, main: false });
        }
        out
    }

    fn queue_page(&self) -> Vec<Part> {
        let Some(q) = &self.seen().queue else { return vec![calm("", "Reading from your PC…")] };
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
        let fact = |name: &str, value: String| Row::Fact { name: name.into(), value };
        if !q.ended.is_empty() {
            out.push(head("Ended lately"));
            out.push(group(q.ended.iter().map(|(job, how)| fact(job, how.to_string())).collect()));
        }
        if let (Some(cores), Some(mb)) = (q.free_cores, q.free_ram_mb) {
            out.push(head("Room on the PC"));
            out.push(group(vec![fact("Processor", format!("{} free", many(cores as usize, "core", "cores"))), fact("Memory", format!("{:.1} GB free", mb as f32 / 1024.0))]));
        }
        out
    }

    fn usage_page(&self) -> Vec<Part> {
        let Some(plans) = &self.seen().plans else { return vec![calm("", "Reading from your PC…")] };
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
                Who::Thought => out.push(Part::Thought { at: i, text: t.items[i].text.clone(), open: t.opened.contains(&i) }),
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
        let may_act = t.page.may_act;
        out.extend(t.page.questions.iter().map(|q| Part::Asks { question: q.clone(), may_act }));
        if let Some(want) = &t.page.want {
            let picked = if t.picked.0 == want.id { t.picked.1.clone() } else { Vec::new() };
            out.push(Part::Want { want: want.clone(), picked, may_act, sending: t.sending.is_some() });
        }
        if let (Some(doing), true) = (&t.page.doing, t.page.questions.is_empty() && t.page.want.is_none()) {
            out.push(Part::Doing(doing.clone()));
        } else if t.items.is_empty() && t.page.note.is_none() {
            out.push(Part::Note("Nothing has been said here yet.".into()));
        }
        out.extend(match &t.said {
            _ if t.sending.is_some() && t.page.want.is_none() => Some(Part::Note("Sending…".into())),
            Some(Ok(note)) => Some(Part::Note(note.clone())),
            Some(Err(why)) => Some(Part::Failed(why.clone())),
            None => None,
        });
        out
    }

    fn projects_page(&self) -> Vec<Part> {
        let mut out = Vec::new();
        for p in &self.pcs {
            if self.pcs.len() > 1 {
                out.push(head(&p.name));
            }
            out.extend(p.projects.word());
            let Some(projects) = &p.projects.got else { continue };
            if projects.is_empty() {
                out.push(calm("", "No projects to show. On the PC, Settings, Phones says which projects this phone sees."));
            }
            let known: HashSet<&str> = p.sessions.iter().flatten().map(|s| s.id.as_str()).collect();
            for project in projects {
                let act = Do::Project(p.key.clone(), project.name.clone());
                out.push(Part::Title { text: project.name.clone(), act: act.clone() });
                let tree = |w: &data::WorktreeInfo| {
                    let open = w.session_id.as_ref().filter(|id| known.contains(id.as_str())).map(|id| (p.key.clone(), id.clone()));
                    Row::Tree { tree: w.clone(), open, clean: None, land: false }
                };
                let main = Row::Main { branch: project.default_branch.clone(), dirty: project.main_dirty, open: Some(act) };
                out.push(group(std::iter::once(main).chain(project.worktrees.iter().map(tree)).collect()));
            }
        }
        out
    }

    fn project_page(&self) -> Vec<Part> {
        let project = &self.project;
        let mut out = match project.segment {
            Segment::Changes => changes_parts(&project.changes),
            Segment::Files => self.files_parts(),
            Segment::Worktrees => self.worktrees_parts(),
        };
        if let Some(note) = &self.notice {
            if project.segment != Segment::Worktrees || project.cleaned.is_none() {
                out.insert(0, Part::Note(note.clone()));
            }
        }
        out
    }

    fn files_parts(&self) -> Vec<Part> {
        let project = &self.project;
        let crumbs: Vec<&str> = std::iter::once(project.name.as_str()).chain(project.path.split('/').filter(|p| !p.is_empty())).collect();
        let mut out = vec![Part::Note(crumbs.join(" / "))];
        out.extend(project.folder.word());
        let Some(dir) = &project.folder.got else { return out };
        if dir.entries.is_empty() {
            out.push(calm("", "Nothing to show in this folder."));
        } else {
            out.push(group(dir.entries.iter().cloned().map(Row::Entry).collect()));
        }
        out
    }

    fn worktrees_parts(&self) -> Vec<Part> {
        let project = &self.project;
        let Some(p) = self.pcs.iter().find(|p| p.key == project.pc) else { return Vec::new() };
        let mut out: Vec<Part> = match &project.cleaned {
            Some(Ok(note)) => vec![Part::Note(note.clone())],
            Some(Err(why)) => vec![Part::Failed(why.clone())],
            None => Vec::new(),
        };
        out.extend(p.projects.word());
        let Some(all) = &p.projects.got else { return out };
        let Some(info) = all.iter().find(|i| i.name == project.name) else {
            out.push(calm("", "This project is no longer shown to this phone."));
            return out;
        };
        if info.worktrees.is_empty() {
            out.push(calm("", "There are no worktrees beside the main folder."));
            return out;
        }
        let known: HashSet<&str> = p.sessions.iter().flatten().map(|s| s.id.as_str()).collect();
        let active: HashSet<&str> = p.sessions.iter().flatten().filter(|s| s.works() || s.needs_you).map(|s| s.id.as_str()).collect();
        let row = |w: &data::WorktreeInfo| {
            let open = w.session_id.as_ref().filter(|id| known.contains(id.as_str())).map(|id| (p.key.clone(), id.clone()));
            let may_clean = p.may_act == Some(true) && w.own && w.dirty == Some(0) && w.merged && !w.branch.is_empty();
            let session_active = w.session_id.as_deref().is_some_and(|id| active.contains(id));
            let may_land = p.may_act == Some(true) && w.own && w.dirty == Some(0) && !w.merged && w.ahead.unwrap_or(0) > 0 && !w.branch.is_empty() && !session_active;
            let busy = || self.cleaning.as_ref().is_some_and(|c| c.pc == p.key && c.project == info.name && c.branch == w.branch);
            Row::Tree { tree: w.clone(), open, clean: may_clean.then(busy), land: may_land }
        };
        out.push(group(info.worktrees.iter().map(row).collect()));
        out
    }

    fn new_session_page(&self) -> Vec<Part> {
        let ns = &self.new_session;
        let Some(p) = self.pcs.iter().find(|p| p.key == ns.pc) else { return Vec::new() };
        let mut out = Vec::new();
        if let Some(err) = &ns.error {
            out.push(Part::Failed(err.clone()));
        }
        out.push(head("Project"));
        out.extend(p.projects.word());
        let mut listed = false;
        if let Some(projects) = &p.projects.got {
            if projects.is_empty() && ns.project.is_empty() {
                out.push(calm("", "No projects to show. On the PC, Settings, Phones says which projects this phone sees."));
            }
            for info in projects {
                listed |= info.name == ns.project;
                out.push(Part::Option { title: info.name.clone(), detail: String::new(), on: info.name == ns.project, act: Do::PickProject(info.name.clone()) });
            }
        }
        if !ns.project.is_empty() && !listed {
            out.push(Part::Option { title: ns.project.clone(), detail: String::new(), on: true, act: Do::PickProject(ns.project.clone()) });
        }

        out.push(head("Model"));
        out.extend(p.models.word());
        let mut selected_efforts: Vec<String> = Vec::new();
        if let Some(catalog) = &p.models.got {
            let startable: Vec<_> = catalog.providers.iter().filter(|pm| pm.startable).collect();
            if startable.is_empty() {
                out.push(calm("", "No models are ready to start a session on this PC."));
            }
            let several = startable.len() > 1;
            let is_selected = |provider: &str, id: &str| ns.provider == provider && ns.model.as_deref() == Some(id);
            let mut older_count = 0usize;
            for pm in &startable {
                if pm.stale {
                    out.push(Part::Note(format!("{} list may be out of date.", pm.label)));
                }
                if pm.models.is_empty() {
                    let on = ns.provider == pm.provider && ns.model.is_none();
                    if on {
                        selected_efforts = pm.efforts.clone();
                    }
                    out.push(Part::Option { title: pm.label.clone(), detail: "Default model".into(), on, act: Do::PickModel(pm.provider.clone(), None) });
                    continue;
                }
                for m in pm.models.iter().filter(|m| !m.older || is_selected(&pm.provider, &m.id)) {
                    let on = is_selected(&pm.provider, &m.id);
                    if on {
                        selected_efforts = m.efforts.clone();
                    }
                    let detail = match (several, m.older) {
                        (true, true) => format!("{} · older", pm.label),
                        (true, false) => pm.label.clone(),
                        (false, true) => "Older".into(),
                        (false, false) => String::new(),
                    };
                    out.push(Part::Option { title: m.label.clone(), detail, on, act: Do::PickModel(pm.provider.clone(), Some(m.id.clone())) });
                }
                older_count += pm.models.iter().filter(|m| m.older && !is_selected(&pm.provider, &m.id)).count();
            }
            if older_count > 0 || ns.show_older {
                let words = if ns.show_older { "Hide older models".into() } else { format!("Show older models ({older_count})") };
                out.push(Part::Press { text: words, act: Do::ToggleOlderModels, main: false });
                if ns.show_older {
                    for pm in &startable {
                        for m in pm.models.iter().filter(|m| m.older && !is_selected(&pm.provider, &m.id)) {
                            let detail = if several { format!("{} · older", pm.label) } else { "Older".into() };
                            out.push(Part::Option { title: m.label.clone(), detail, on: false, act: Do::PickModel(pm.provider.clone(), Some(m.id.clone())) });
                        }
                    }
                }
            }
        }
        if !selected_efforts.is_empty() {
            out.push(head("Effort"));
            let items = selected_efforts.into_iter().map(|e| {
                let on = ns.effort.as_deref() == Some(e.as_str());
                (e.clone(), Do::PickEffort(e), on)
            }).collect();
            out.push(Part::Chips { items });
        }
        out.push(Part::Toggle { title: "New worktree".into(), on: ns.worktree, act: Do::ToggleWorktree });
        out
    }

    fn land_plan_page(&self) -> Vec<Part> {
        let mut out: Vec<Part> = self.land.plan.word().into_iter().collect();
        if let Some(err) = &self.land.error {
            out.push(Part::Failed(err.clone()));
        }
        let Some(plan) = &self.land.plan.got else { return out };
        let into = if plan.into.is_empty() { "main" } else { plan.into.as_str() };
        out.push(Part::Note(format!("{} -> {into}", self.land.branch)));
        let fact = |name: &str, value: String| Row::Fact { name: name.into(), value };
        let mut summary = vec![
            fact("Commits", many(plan.commits as usize, "commit", "commits")),
            fact(&format!("Newer on {into}"), many(plan.newer as usize, "commit", "commits")),
            fact("Files", many(plan.total_files as usize, "file", "files")),
        ];
        if plan.uncommitted > 0 {
            summary.push(fact("Uncommitted", plan.uncommitted.to_string()));
        }
        out.push(group(summary));
        if !plan.clashes.is_empty() {
            out.push(Part::Alert { tone: Tone::Red, title: "Clashes".into(), lines: plan.clashes.clone() });
        }
        if let Some(blocked) = &plan.blocked {
            out.push(Part::Alert { tone: Tone::Amber, title: "Blocked".into(), lines: vec![blocked.clone()] });
        } else if plan.uncommitted > 0 {
            out.push(Part::Alert { tone: Tone::Amber, title: "Uncommitted changes".into(), lines: vec!["Commit or clean uncommitted changes before bringing this branch in.".into()] });
        }
        if !plan.files.is_empty() {
            out.push(head(&format!("{} changed", many(plan.total_files as usize, "file", "files"))));
            out.push(group(plan.files.iter().cloned().map(Row::File).collect()));
            let more = plan.total_files.saturating_sub(plan.files.len() as u64);
            if more > 0 {
                out.push(Part::Note(format!("{more} more on the PC.")));
            }
        }
        if self.land.landing.is_some() {
            out.push(Part::Note("Bringing in…".into()));
        } else if plan.ready && self.shown().may_act == Some(true) {
            out.push(Part::Press { text: format!("Bring into {into}"), act: Do::ConfirmLand(plan.head.clone(), plan.base_head.clone()), main: true });
        } else if plan.ready {
            out.push(Part::Note("This phone may only watch. Bring this branch in on the PC.".into()));
        }
        out
    }

    fn changes_page(&self) -> Vec<Part> {
        changes_parts(&self.talk.changes)
    }

    fn diff_page(&self) -> Vec<Part> {
        patch_parts(&self.talk.patch)
    }

    fn pc_page(&self) -> Vec<Part> {
        let here = self.seen();
        let fact = |name: &str, value: &str| Row::Fact { name: name.into(), value: value.into() };
        let mut out = Vec::new();
        if self.pcs.len() > 1 {
            let row = |p: &Seen| {
                let value = match p.need() {
                    _ if !p.is_there() => "Out of reach".to_string(),
                    0 if p.key == here.key => "Shown now".into(),
                    0 => String::new(),
                    1 => "1 needs you".into(),
                    n => format!("{n} need you"),
                };
                Row::Pc { key: p.key.clone(), name: p.name.clone(), value, there: p.is_there(), shown: p.key == here.key }
            };
            out.extend([group(self.pcs.iter().map(row).collect()), head(&here.name)]);
        }
        let mut facts = vec![fact("Connection", if here.is_there() { "Encrypted, on your network" } else { "Out of reach" })];
        facts.extend(here.may_act.map(|may| fact("This phone may", if may { "Watch, answer and send" } else { "Watch only" })));
        if self.pcs.len() == 1 {
            facts.insert(0, fact("Name", &here.name));
        }
        out.extend([
            group(facts),
            Part::Note("Which projects this phone sees is set on the PC, in Settings, Phones.".into()),
            Part::Press { text: "Connect another PC".into(), act: Do::Pair, main: false },
            Part::Press { text: format!("Disconnect {}", here.name), act: Do::Disconnect, main: false },
        ]);
        out
    }

    fn pair_page(&mut self, ui: &mut Ui) {
        let f = fonts();
        if !self.pcs.is_empty() {
            let row = ui.row(self.body, Style::new().w(ALL).h(Len::Px(60.0)).pad(4.0, 6.0, 8.0, 4.0).cross(Align::Center));
            self.back_button(ui, row);
        }
        let list = ui.list(self.body, Style::new().w(ALL).h(ALL).pad(24.0, if !self.pcs.is_empty() { 8.0 } else { 56.0 }, 24.0, 24.0).gap(12.0));
        self.list = list;
        let icon = Image::new(216, 216, hearth_icon::raster(216));
        ui.custom(list, Rc::new(move |c: &mut dyn Canvas, r: Rect| c.draw_image(&icon, r)), Style::new().size(72.0, 72.0));
        ui.text(list, Label::new("Connect to your PC", f.semi, 27.0, INK), Style::new().w(ALL).pad(0.0, 12.0, 0.0, 0.0));
        let say = "On the PC, open Hearth, then Settings, Phones, and choose Add a Phone. Point this phone's camera at the code and tap the link: Hearth connects by itself. If the camera shows only text, copy it and paste it here.";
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
        ui.paragraph(list, Paragraph::new("The connection is encrypted and stays between this phone and your PC. At first this phone only watches. Whether it may also answer and send is set on the PC.", f.sans, 14.0, MUTED).leading(1.35), Style::new().w(ALL).pad(0.0, 6.0, 0.0, 0.0));
    }
}

/// What changed in a folder: of a conversation, or of a project.
fn changes_parts(changes: &Fetched<DiffSummary>) -> Vec<Part> {
    let mut out: Vec<Part> = changes.word().into_iter().collect();
    let Some(d) = &changes.got else { return out };
    // On the main branch itself there is nothing to set it against.
    let against = d.base.as_ref().filter(|b| d.branch.as_ref() != Some(*b)).map(|b| format!("vs {b}"));
    let branch = [d.branch.clone(), against].into_iter().flatten().collect::<Vec<_>>().join(" ");
    if !branch.is_empty() {
        out.push(Part::Note(branch));
    }
    out.extend(d.note.clone().map(Part::Note));
    if d.total_files > 0 {
        out.push(head(&format!("{} changed", many(d.total_files as usize, "file", "files"))));
    } else if d.note.is_none() {
        out.push(calm("", "Nothing has changed."));
    }
    if !d.files.is_empty() {
        out.push(group(d.files.iter().cloned().map(Row::File).collect()));
    }
    let more = d.total_files.saturating_sub(d.files.len() as u64);
    if more > 0 {
        out.push(Part::Note(format!("{more} more on the PC.")));
    }
    out
}

/// The changed lines of one file.
fn patch_parts(patch: &Fetched<DiffSummary>) -> Vec<Part> {
    let mut out: Vec<Part> = patch.word().into_iter().collect();
    let Some(d) = &patch.got else { return out };
    out.extend(d.note.clone().map(Part::Note));
    let (blocks, cut) = data::patch_blocks(d.patch.as_deref().unwrap_or_default());
    if blocks.is_empty() && d.note.is_none() {
        out.push(Part::Note("There are no lines to show for this file.".into()));
    }
    out.extend(blocks.into_iter().map(|(kind, text)| Part::Diff { kind, text }));
    if d.truncated || cut {
        out.push(Part::Note("Only the start of this change is shown. See the rest on the PC.".into()));
    }
    out
}

/// One file, to read.
fn file_parts(view: &Fetched<FileView>) -> Vec<Part> {
    let mut out: Vec<Part> = view.word().into_iter().collect();
    let Some(f) = &view.got else { return out };
    let instead = |why: &str| calm("", f.note.as_deref().unwrap_or(why));
    if f.sensitive {
        out.push(instead("This file may hold keys or passwords, so it is not shown on the phone."));
        return out;
    }
    let Some(text) = f.text.as_ref().filter(|_| !f.binary) else {
        out.push(instead(if f.binary { "This is not a text file, so it can not be shown." } else { "This file could not be read." }));
        return out;
    };
    let (blocks, cut) = data::file_blocks(text);
    if blocks.is_empty() {
        out.push(Part::Note("This file is empty.".into()));
    }
    out.extend(blocks.into_iter().map(|text| Part::Diff { kind: Line::Same, text }));
    if f.truncated || cut {
        out.push(Part::Note("Only the start of this file is shown. See the rest on the PC.".into()));
    } else {
        out.extend(f.note.clone().map(Part::Note));
    }
    out
}

/// Then each row shows which one it is of.
fn of_several_projects<'a>(sessions: impl Iterator<Item = &'a Session>) -> bool {
    let mut names = sessions.map(|s| s.project.as_str()).filter(|name| !name.is_empty());
    let first = names.next();
    names.any(|name| Some(name) != first)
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

/// The end of the list is on the screen. Even a little above it someone is reading, or has just begun to scroll up: news
/// must not pull the page from under the finger.
fn is_at_end(ui: &Ui, list: Id) -> bool {
    match &ui.nodes[list].kind {
        Kind::List { scroll, content, .. } => scroll + ui.nodes[list].rect.h >= content - 4.0,
        _ => true,
    }
}
