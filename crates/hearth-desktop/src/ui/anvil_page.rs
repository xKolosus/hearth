//! Anvil's page: what the machine lends out, the jobs that run, wait and ended today along the time, one line each,
//! and how it all works. A click on a line opens what else is known of the job. It is drawn from the status the service sends when the queue changes; the times on it move on by themselves.

use super::anvil_timeline::{core_squares, head as times, inks, piece, rule, Axis, Bar, Span};
use super::ask_card::agent_name;
use super::jobs::{is_live_job, is_lock_file, job_key, lock_name, short_command};
use super::team_icons::draw_chevron;
use super::*;
use chrono::Local;
use hearth_core::anvil::{expected_starts, Budget, FinishedCount, JobKind, Slot, SlotState};
use hearth_core::serve::{SlotView, StatusView};

/// How many waiting jobs a long queue shows at first, and how many more each time.
pub(super) const JOBS_STEP: usize = 20;
/// Ended jobs shown before "Show more".
const ENDED_FEW: usize = 6;
const HELP_W: f32 = 288.0;
/// Below this width the page and its help do not fit side by side.
const BOTH_FIT: f32 = 860.0;
/// Below this width the machine's figures stand under the page's head, not in it.
const HEAD_FITS: f32 = 960.0;
/// What the button that opens the help takes from the head while it shows.
const OPEN_HELP_W: f32 = 114.0;
/// The figures' widths: the memory of the jobs with both numbers ("10.5 of 13.5 GB"), and the disk.
const MEMORY_W: f32 = 168.0;
const DISK_W: f32 = 76.0;
/// A line's columns: its mark, its name, then the time line, how it goes, and the arrow that opens it.
const MARK_W: f32 = 30.0;
const NAME_W: [f32; 2] = [190.0, 300.0];
const STATE_W: f32 = 118.0;
const ARROW_W: f32 = 22.0;
/// How high the lines are.
const HEAD_H: f32 = 38.0;
const GROUP_H: f32 = 30.0;
const RUNNING_H: f32 = 60.0;
const WAITING_H: f32 = 52.0;
const ENDED_H: f32 = 44.0;
/// More cores than this are a bar, not squares.
const MOST_SQUARES: u32 = 8;
/// A column's gap, and a row's inset.
const GAP: f32 = 12.0;
const INSET: f32 = 14.0;

const STEPS: [(&str, &str); 4] = [
    ("An agent asks before heavy work", "Builds, tests and measurements join one queue, whichever assistant they come from."),
    ("Anvil checks the room", "A few jobs run at once, as far as the memory goes, and only one that uses the disk heavily."),
    ("It starts when it fits", "In order. While a big job has no room, smaller ones may go first, for ten minutes at most."),
    ("Your PC stays yours", "More jobs start only while enough memory stays free for you."),
];
const GOOD_TO_KNOW: [&str; 3] = [
    "A job takes its memory bit by bit. For its first three minutes, Anvil keeps all of its memory set aside.",
    "Anvil follows plain rules. It has no AI inside, so it uses no tokens.",
    "It only manages jobs that go through it. An agent that runs a build by itself doesn't wait.",
];

#[derive(Default)]
pub struct AnvilPageIds {
    pub view: Id,
    page: Id,
    title: Id,
    line: Id,
    /// The machine's figures, when the head has room for them.
    strip: Id,
    /// Everything under the page's head, scrolled as one.
    pub(super) body: Id,
    empty: Id,
    empty_title: Id,
    empty_line: Id,
    empty_steps: Id,
    help_edge: Id,
    pub(super) help: Id,
    pub btn_open_help: Id,
    pub btn_close_help: Id,
    pub btn_all_ended: Option<Id>,
    /// The buttons in open jobs.
    pub acts: Vec<(Id, JobAct)>,
    /// What the page shows now, so the same is not drawn twice.
    drawn: Option<String>,
}

/// What an open job offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobAct {
    OpenSession(String),
    CopyCommand(String),
}

/// The jobs that ended on `day`, as counted in hearth.db after job `last` ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EndedToday {
    pub day: chrono::NaiveDate,
    pub last: Option<u64>,
    pub count: FinishedCount,
}

pub(super) fn build_anvil(ui: &mut Ui, stage: Id, p: Palette, f: crate::theme::Fonts) -> AnvilPageIds {
    let fill = || Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0));
    let view = ui.row(stage, fill());
    ui.set_name(view, "Anvil");
    ui.set_visible(view, false);

    let page = ui.column(view, fill().pad(24.0, 18.0, 10.0, 0.0).gap(16.0));
    let clear = crate::theme::SCROLL_CLEARANCE;
    let head = ui.row(page, Style::new().w(Len::Fill(1.0)).pad(0.0, 0.0, clear, 0.0).gap(GAP).cross(Align::Center));
    ui.custom(head, Rc::new(crate::logos::draw_anvil_emblem), Style::new().size(40.0, 40.0));
    let words = ui.column(head, Style::new().w(Len::Fill(1.0)).gap(2.0));
    let title = Label::new("", f.sans_semi, crate::theme::TEXT_DISPLAY, p.ink).ellipsis(Ellipsis::End);
    let title = ui.text(words, title, Style::new().w(Len::Fill(1.0)));
    let line = Label::new("", f.sans, TEXT_UI, p.muted).ellipsis(Ellipsis::End);
    let line = ui.text(words, line, Style::new().w(Len::Fill(1.0)));
    let strip = ui.row(head, Style::new().gap(22.0).cross(Align::Center).pad(0.0, 0.0, 10.0, 0.0));
    let btn_open_help = ui.button(
        head,
        ghost_btn("How it works", f.sans_med, TEXT_UI, p.body, &p),
        Style::new().h(Len::Px(CONTROL_H)).pad(12.0, 0.0, 12.0, 0.0).radius(RADII.control).border(1.0, p.line),
    );
    let body = ui.list(page, fill().pad(0.0, 0.0, clear, 18.0).gap(16.0));
    ui.set_name(body, "Anvil's jobs");

    let empty = ui.column(view, fill().pad(24.0, 12.0, 24.0, 12.0).gap(10.0).main(Align::Center).cross(Align::Center));
    ui.set_visible(empty, false);
    ui.custom(empty, Rc::new(crate::logos::draw_anvil_emblem), Style::new().size(72.0, 72.0));
    let empty_title = ui.text(empty, Label::new("", f.sans_semi, crate::theme::TEXT_DISPLAY, p.ink), Style::new());
    let empty_line = ui.text(empty, Label::new("", f.sans, TEXT_UI, p.body), Style::new().pad(0.0, 0.0, 0.0, 8.0));
    let empty_steps = ui.column(
        empty,
        Style::new().w(Len::Px(440.0)).pad(16.0, 14.0, 16.0, 14.0).gap(12.0).radius(RADII.card).fill(p.surface).border(1.0, p.line),
    );
    steps(ui, empty_steps, 408.0, &p);

    let help_edge = ui.column(view, Style::new().w(Len::Px(1.0)).h(Len::Fill(1.0)).fill(p.line));
    let help = ui.column(view, Style::new().w(Len::Px(HELP_W)).h(Len::Fill(1.0)).fill(p.bar));
    ui.set_name(help, "How Anvil works");
    let help_head = ui.row(help, Style::new().w(Len::Fill(1.0)).h(Len::Px(44.0)).pad(16.0, 0.0, 8.0, 0.0).cross(Align::Center));
    ui.text(help_head, Label::new("How it works", f.sans_semi, TEXT_UI, p.ink), Style::new().w(Len::Fill(1.0)));
    let btn_close_help = ui.button(
        help_head,
        ghost_btn("×", f.sans_semi, TEXT_UI, p.body, &p),
        Style::new().size(CONTROL_H, CONTROL_H).radius(RADII.control),
    );
    ui.set_name(btn_close_help, "Close how it works");
    hairline(ui, help, &p);
    let text = ui.list(help, fill().pad(16.0, 14.0, 16.0, 14.0).gap(14.0));
    steps(ui, text, HELP_W - 32.0, &p);
    hairline(ui, text, &p);
    ui.text(text, Label::new("Good to know", f.sans_med, TEXT_SECONDARY, p.muted), Style::new());
    for words in GOOD_TO_KNOW {
        prose(ui, text, words, HELP_W - 32.0, &p);
    }

    AnvilPageIds {
        view,
        page,
        title,
        line,
        strip,
        body,
        empty,
        empty_title,
        empty_line,
        empty_steps,
        help_edge,
        help,
        btn_open_help,
        btn_close_help,
        btn_all_ended: None,
        acts: Vec::new(),
        drawn: None,
    }
}

/// A paragraph that takes the height it needs at `w`.
pub(super) fn prose(ui: &mut Ui, parent: Id, words: &str, w: f32, p: &Palette) {
    let f = fonts();
    let text = Paragraph::new(words, f.sans, TEXT_SECONDARY, p.body).leading(leading(f.sans, LINE_PROSE));
    let h = para_height(&text, w).ceil() + 1.0;
    ui.paragraph(parent, text, Style::new().w(Len::Fill(1.0)).h(Len::Px(h)));
}

fn steps(ui: &mut Ui, parent: Id, w: f32, p: &Palette) {
    for (i, (title, words)) in STEPS.iter().enumerate() {
        let row = ui.row(parent, Style::new().w(Len::Fill(1.0)).gap(GAP));
        number(ui, row, i + 1, true, p);
        let said = ui.column(row, Style::new().w(Len::Fill(1.0)).gap(3.0));
        ui.text(said, Label::new(title, fonts().sans_med, TEXT_UI, p.ink), Style::new());
        prose(ui, said, words, w - 20.0 - GAP, p);
    }
}

/// A place in line, or a step: `lit` for the one that matters.
fn number(ui: &mut Ui, parent: Id, n: usize, lit: bool, p: &Palette) {
    let (ink, fill) = if lit { (p.ember_bright, p.ember_soft) } else { (p.body, p.surface_alt) };
    let w = if n < 100 { 20.0 } else { 28.0 };
    let badge = ui.row(parent, Style::new().size(w, 20.0).radius(RADII.badge).fill(fill).main(Align::Center).cross(Align::Center));
    ui.text(badge, Label::new(&n.to_string(), fonts().tab, TEXT_SECONDARY, ink), Style::new());
}

/// A length in its largest useful units: "40s", "7m", "1h 02m".
fn short(secs: i64) -> String {
    match secs.max(0) {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m", s / 60),
        s => format!("{}h {:02}m", s / 3600, s % 3600 / 60),
    }
}

fn needs(slot: &Slot) -> String {
    let w = slot.weight;
    if w.exclusive {
        return "Whole PC".to_string();
    }
    format!("{} core{}, {} GB", w.cores, if w.cores == 1 { "" } else { "s" }, Budget::gb_text(w.ram_mb))
}

/// What a job is for as its agent named it, or what it is, then what it runs.
fn job_title(slot: &Slot) -> String {
    if let Some(name) = &slot.name {
        return name.clone();
    }
    let what = match slot.kind {
        JobKind::Build => "Build",
        JobKind::Test => "Tests",
        JobKind::Bench => "Measurement",
        JobKind::Scan => "Scan",
        JobKind::Other => "Job",
    };
    match short_command(&slot.command) {
        command if command.is_empty() => what.to_string(),
        command => format!("{what}: {command}"),
    }
}

/// How long a job has run, and how long ones like it take.
fn run_time(started: DateTime<Utc>, expected: Option<u32>, now: DateTime<Utc>) -> String {
    let run = (now - started).num_seconds();
    match expected.map(i64::from) {
        None => short(run),
        Some(usual) if run > usual => format!("{}, usually {}", short(run), short(usual)),
        // To the nearest minute, so a job of 95 seconds is not "1m of about 1m".
        Some(usual) => format!("{} of about {}", short(run), short(if usual < 60 { usual } else { usual + 30 })),
    }
}

/// How long a running job still takes, by how long ones like it did. Whole minutes: it is an estimate.
fn time_left(started: DateTime<Utc>, expected: Option<u32>, now: DateTime<Utc>) -> String {
    let run = (now - started).num_seconds();
    let Some(usual) = expected.map(i64::from) else { return format!("{} so far", short(run)) };
    match usual - run {
        left if left >= 3600 => format!("{} left", short(left)),
        left if left > 0 => format!("{} min left", (left + 59) / 60),
        over if over > -60 => "any minute".to_string(),
        over => format!("{} over", short(-over)),
    }
}

/// The page's title: what happens now.
fn headline(running: usize, waiting: usize, locked: bool) -> String {
    let jobs = |n: usize| format!("{n} job{}", if n == 1 { "" } else { "s" });
    match (running, waiting) {
        (0, 0) if locked => "The build lock is taken".to_string(),
        (0, 0) => "Nothing is running".to_string(),
        (0, w) => format!("{} waiting", jobs(w)),
        (r, 0) => format!("{} running", jobs(r)),
        (r, w) => format!("{} running, {w} waiting", jobs(r)),
    }
}

/// The line under the title: how many jobs may run at once and what another one needs or, when the PC has less memory for it
/// than the running jobs leave, how much that is. Not who has the rest: a job that just started may not use its own yet.
/// Short, because at 150% in the smallest window it has 395 px.
fn room_line(status: &StatusView, keep_ram_mb: u32) -> String {
    let (budget, used) = (status.summary.budget, status.summary.in_use);
    let jobs = budget.jobs();
    if jobs == 1 {
        return "One job at a time.".to_string();
    }
    let left = if used.exclusive { 0 } else { budget.ram_mb.saturating_sub(used.ram_mb) };
    if status.summary.free_ram_mb + 512 < left {
        let free = Budget::gb_text(status.summary.free_ram_mb);
        return format!("{free} GB is free for another job now. The rest is in use or set aside.");
    }
    let memory = Budget::gb_text(keep_ram_mb);
    format!("Up to {jobs} jobs at once, while {memory} GB of memory stays free for you.")
}

/// Why a job waits, when there is more to say than its number.
fn reason(view: &SlotView) -> Option<String> {
    if let Some(night) = &view.deferred {
        return Some(format!("Long and needs the whole PC, so it waits for the night, from {}", night.opens_at));
    }
    if let Some(why) = &view.waits_for {
        let mut letters = why.chars();
        return letters.next().map(|first| first.to_uppercase().chain(letters).collect());
    }
    view.slot.weight.exclusive.then(|| "Runs alone, so the jobs before it have to end first".to_string())
}

/// When a waiting job may start, in words.
fn start_time(at: Option<DateTime<Utc>>, opens_at: Option<&str>, now: DateTime<Utc>) -> String {
    if let Some(opens) = opens_at {
        return format!("from {opens}");
    }
    match at {
        None => "not known yet".to_string(),
        Some(at) if at - now <= chrono::Duration::seconds(60) => "starts soon".to_string(),
        Some(at) => {
            // The day only when the hour alone could be another one's: a night's hours are clear past midnight too.
            let soon = at - now < chrono::Duration::hours(12);
            at.with_timezone(&Local).format(if soon { "starts %H:%M" } else { "%a %H:%M" }).to_string()
        }
    }
}

/// How an ended job ended, when not well.
fn went_wrong(slot: &Slot) -> Option<String> {
    match (&slot.failed, slot.state) {
        (Some(why), _) => Some(why.trim().to_string()),
        (None, SlotState::TimedOut) => Some("stopped at its time limit".to_string()),
        (None, SlotState::Expired) if slot.started_at.is_none() => Some("its program closed while it waited".to_string()),
        (None, SlotState::Expired) => Some("its program closed before the job ended".to_string()),
        _ => None,
    }
}

fn local_day(at: DateTime<Utc>) -> chrono::NaiveDate {
    at.with_timezone(&Local).date_naive()
}

/// The jobs that ran and ended today, and those whose program closed while they waited, newest first, as far back as the
/// service sends them.
fn ended_today(status: &StatusView, now: DateTime<Utc>) -> Vec<&SlotView> {
    let today = local_day(now);
    let told = |s: &Slot| match s.state {
        SlotState::Expired => true,
        state => s.started_at.is_some() && state != SlotState::Cancelled,
    };
    let all = status.slots.iter().filter(|v| !v.slot.state.is_live() && told(&v.slot) && !is_lock_file(&v.slot));
    all.filter(|v| v.slot.ended_at.is_some_and(|end| local_day(end) == today)).collect()
}

fn hairline(ui: &mut Ui, parent: Id, p: &Palette) {
    ui.column(parent, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));
}

/// The machine: how many jobs run of those that may, by project, the memory and the disk.
fn machine(ui: &mut Ui, row: Id, status: &StatusView, inks: &[Color], p: &Palette) {
    let (budget, used) = (status.summary.budget, status.summary.in_use);
    // A job that runs alone has the whole machine, whatever its own figures say.
    let (jobs, ram) = (budget.jobs(), if used.exclusive { budget.ram_mb } else { used.ram_mb });
    let part = |used: u32, all: u32| used as f32 / all.max(1) as f32;
    let f = fonts();
    let said = ui.column(row, Style::new().gap(5.0));
    let (inks, off, rest) = (inks.to_vec(), p.surface_alt, p.muted);
    let taken = if used.exclusive { jobs } else { used.running };
    let draw = move |c: &mut dyn Canvas, r: Rect| {
        let z = crate::theme::zoom();
        for i in 0..jobs {
            let b = Rect::new(r.x + i as f32 * 23.0 * z, r.y, 19.0 * z, 19.0 * z);
            c.fill_round_rect(b, 5.0 * z, if i < taken { inks.get(i as usize).copied().unwrap_or(rest) } else { off });
        }
    };
    // A job that Anvil only follows can be one more than may start.
    let busy = if used.exclusive { "all of it, by one job".to_string() } else { format!("{} of {jobs} jobs", used.running) };
    let squares = ui.custom(said, Rc::new(draw), Style::new().size(jobs as f32 * 23.0, 19.0));
    ui.set_name(squares, &format!("In use: {busy}"));
    ui.text(said, Label::new(&busy, f.sans, TEXT_SECONDARY, p.muted), Style::new());
    let memory = format!("{} of {} GB", Budget::gb_text(ram), Budget::gb_text(budget.ram_mb));
    let gauge = meter(ui, row, MEMORY_W, ("Job memory", memory.as_str()), part(ram, budget.ram_mb), p);
    ui.set_name(gauge, &format!("Jobs have {memory} set aside"));
    let (word, full) = if used.disk_heavy > 0 || used.exclusive { ("busy", 1.0) } else { ("free", 0.0) };
    let gauge = meter(ui, row, DISK_W, ("Disk", word), full, p);
    ui.set_name(gauge, &format!("Disk: {word}"));
}

/// A name and its value over a bar, `w` wide. Returns the bar, for its name.
fn meter(ui: &mut Ui, row: Id, w: f32, (name, value): (&str, &str), part: f32, p: &Palette) -> Id {
    let f = fonts();
    let said = ui.column(row, Style::new().w(Len::Px(w)).gap(9.0));
    let top = ui.row(said, Style::new().w(Len::Fill(1.0)).gap(8.0).cross(Align::Center));
    ui.text(top, Label::new(name, f.sans, TEXT_SECONDARY, p.muted), Style::new().w(Len::Fill(1.0)));
    ui.text(top, Label::new(value, f.tab, TEXT_SECONDARY, p.ink), Style::new());
    let (bar, track) = (p.accent, p.surface_alt);
    ui.custom(
        said,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| super::team_icons::draw_gauge(c, r, part, bar, track)),
        Style::new().w(Len::Fill(1.0)).h(Len::Px(4.0)),
    )
}

fn more_button(ui: &mut Ui, card: Id, words: &str, p: &Palette) -> Id {
    hairline(ui, card, p);
    ui.button(
        card,
        ghost_btn(words, fonts().sans_med, TEXT_SECONDARY, p.body, p),
        Style::new().w(Len::Fill(1.0)).h(Len::Px(32.0)).radius(RADII.card),
    )
}

/// A tick, or a cross.
fn draw_outcome(c: &mut dyn Canvas, r: Rect, good: bool, ink: Color) {
    let s = r.w.min(r.h);
    let lines: &[[f32; 4]] =
        if good { &[[0.14, 0.54, 0.39, 0.79], [0.39, 0.79, 0.87, 0.25]] } else { &[[0.2, 0.2, 0.8, 0.8], [0.8, 0.2, 0.2, 0.8]] };
    for [x0, y0, x1, y1] in lines {
        c.line(r.x + x0 * s, r.y + y0 * s, r.x + x1 * s, r.y + y1 * s, ink, (s * 0.11).max(1.25));
    }
}

type Words = Box<dyn Fn(DateTime<Utc>) -> String>;
type Face = (hyperpane::text::Font, f32, Color);

/// What tells the lines of a running, a waiting and an ended job apart.
struct Look {
    title: String,
    h: f32,
    face: Face,
    span: Option<Span>,
    note: String,
    state: Words,
    state_face: Face,
}

/// The card with all the lines, and what they share.
struct Lines {
    card: Id,
    axis: Rc<Axis>,
    inks: HashMap<String, Color>,
    cores: u32,
    row_w: f32,
    name_w: f32,
    now: DateTime<Utc>,
    p: Palette,
}

impl Lines {
    fn ink(&self, slot: &Slot) -> Color {
        self.inks.get(&slot.repo.to_ascii_lowercase()).copied().unwrap_or(self.p.muted)
    }

    fn row(&self, ui: &mut Ui, h: f32) -> Id {
        ui.row(self.card, Style::new().w(Len::Fill(1.0)).h(Len::Px(h)).pad(INSET, 0.0, INSET, 0.0).cross(Align::Center))
    }

    /// The room before the time line, or after it.
    fn edge(&self, ui: &mut Ui, row: Id, before: bool) -> Id {
        let w = if before { MARK_W + self.name_w } else { STATE_W + ARROW_W };
        ui.row(row, Style::new().w(Len::Px(w)).gap(10.0).cross(Align::Center))
    }

    fn group(&self, ui: &mut Ui, name: &str, ink: Color, failed: Option<String>) {
        let row = self.row(ui, GROUP_H);
        let said = self.edge(ui, row, true);
        ui.text(said, Label::new(name, fonts().sans_med, TEXT_SECONDARY, ink), Style::new());
        if let Some(words) = failed {
            ui.text(said, Label::new(&words, fonts().sans_med, TEXT_SECONDARY, self.p.red), Style::new());
        }
        piece(ui, row, &self.axis, GROUP_H, None, self.now, self.p);
        self.edge(ui, row, false);
    }

    /// The line between two rows, when there is one before.
    fn rule(&self, ui: &mut Ui, between: bool) {
        if !between {
            return;
        }
        let row = self.row(ui, 1.0);
        let line = Style::new().h(Len::Px(1.0)).fill(self.p.line);
        ui.column(row, line.clone().w(Len::Px(MARK_W + self.name_w)));
        rule(ui, row, &self.axis, self.now, self.p);
        ui.column(row, line.w(Len::Px(STATE_W + ARROW_W)));
    }
}

impl RelayUiState {
    /// Draws the page again if what it shows has changed.
    pub fn refresh_anvil_view(&self, ui: &mut Ui, ids: &mut Ids) {
        let p = self.palette;
        let now = Utc::now();
        let status = self.anvil_status.as_ref();
        let live: Vec<&SlotView> = status.iter().flat_map(|s| &s.slots).filter(|v| v.slot.state.is_live()).collect();
        let ended = status.map(|s| ended_today(s, now)).unwrap_or_default();
        let empty = live.is_empty() && ended.is_empty();
        self.sync_anvil_panes(ui, ids, empty);
        if empty {
            let (title, line) = match status {
                Some(_) => ("Nothing is waiting", "When your agents build or test, their jobs line up here."),
                None => ("Waiting for Anvil", "It is part of Hearth's background service. This window starts it and keeps trying."),
            };
            ui.set_text(ids.anvil.empty_title, title);
            ui.set_text(ids.anvil.empty_line, line);
            ui.set_visible(ids.anvil.empty_steps, status.is_some());
        }
        let Some(status) = status else { return };

        let (running, waiting): (Vec<&SlotView>, Vec<&SlotView>) =
            live.into_iter().partition(|v| v.slot.state == SlotState::Running);
        let starts = expected_starts(status.summary.budget, status.slots.iter().map(|v| &v.slot), now);
        let count = match self.ended_today {
            Some(e) if e.day == local_day(now) && e.count.ended as usize >= ended.len() => e.count,
            _ => FinishedCount {
                ended: ended.len() as u32,
                failed: ended.iter().filter(|v| went_wrong(&v.slot).is_some()).count() as u32,
            },
        };
        let lock = running.iter().filter(|v| is_lock_file(&v.slot)).count();
        ui.set_text(ids.anvil.title, &headline(running.len() - lock, waiting.len(), lock > 0));
        let budget = status.summary.budget;
        let line = if running.is_empty() && waiting.is_empty() {
            "When your agents build or test, their jobs line up here.".to_string()
        } else {
            room_line(status, self.config.anvil_keep_ram_mb)
        };
        ui.set_text(ids.anvil.line, &line);

        let shown = &waiting[..waiting.len().min(self.jobs_shown)];
        let few = if self.all_ended { ended.len() } else { ended.len().min(ENDED_FEW) };
        let body = ids.anvil.body;
        let wide = unzoom(ui.nodes[body].rect.w);
        let row_w = if wide > 200.0 { wide - crate::theme::SCROLL_CLEARANCE } else { 900.0 };
        let ends = |v: &SlotView, from: DateTime<Utc>| from + chrono::Duration::seconds(v.slot.expected_secs.unwrap_or(0).into());
        let ran = running.iter().filter_map(|v| v.slot.started_at.map(|at| (*v, at)));
        let to_run = shown.iter().filter_map(|v| starts.get(&v.slot.id).map(|&at| (*v, at)));
        let axis = Rc::new(Axis::holding(now, ran.chain(to_run).flat_map(|(v, at)| [at, ends(v, at)])));

        let open = |v: &SlotView| self.open_jobs.contains(&v.slot.id);
        let jobs: Vec<_> = running
            .iter()
            .chain(shown)
            .map(|v| (job_key(v), open(v), self.job_starter(&v.slot), starts.get(&v.slot.id).map(|t| t.timestamp() / 60)))
            .collect();
        let over: Vec<_> = ended.iter().map(|v| (v.slot.id, open(v))).collect();
        let key = format!("{jobs:?} {over:?} {} {count:?} {:?} {row_w:.0} {} {:?}", waiting.len(), status.summary, self.all_ended, axis.span());
        if ids.anvil.drawn.as_ref() == Some(&key) {
            return;
        }
        ids.anvil.drawn = Some(key);
        ui.clear(body);
        ids.prune_context_targets(ui);
        ids.job_cards.retain(|c| c.2 != body);
        ids.btn_more_jobs = None;
        ids.anvil.btn_all_ended = None;

        ids.anvil.acts.clear();
        ui.clear(ids.anvil.strip);

        let repos = running.iter().chain(shown).chain(&ended[..few]).map(|v| v.slot.repo.as_str());
        let list = Lines {
            card: 0,
            axis,
            inks: inks(repos),
            cores: budget.cores,
            row_w,
            name_w: (row_w * 0.26).clamp(NAME_W[0], NAME_W[1]),
            now,
            p,
        };
        let taken: Vec<Color> = running
            .iter()
            .flat_map(|v| std::iter::repeat_n(list.ink(&v.slot), if v.slot.weight.exclusive { budget.jobs() as usize } else { 1 }))
            .collect();
        let button = if ui.nodes[ids.anvil.btn_open_help].visible { OPEN_HELP_W } else { 0.0 };
        let place = if row_w >= HEAD_FITS + button {
            ids.anvil.strip
        } else {
            ui.row(body, Style::new().w(Len::Fill(1.0)).gap(22.0).cross(Align::Center))
        };
        machine(ui, place, status, &taken, &p);

        let card = ui.column(body, Style::new().w(Len::Fill(1.0)).radius(RADII.card).fill(p.surface).border(1.0, p.line));
        let list = Lines { card, ..list };
        let row = list.row(ui, HEAD_H);
        list.edge(ui, row, true);
        times(ui, row, &list.axis, HEAD_H, now, p);
        list.edge(ui, row, false);

        if !running.is_empty() {
            list.group(ui, "Running now", p.accent, None);
            for (i, view) in running.iter().enumerate() {
                list.rule(ui, i > 0);
                self.running_job(ui, ids, &list, view);
            }
        }
        if !waiting.is_empty() {
            list.rule(ui, !running.is_empty());
            list.group(ui, "Waiting, in this order", p.muted, None);
            for (i, view) in shown.iter().enumerate() {
                list.rule(ui, i > 0);
                self.waiting_job(ui, ids, &list, view, starts.get(&view.slot.id).copied());
            }
            let left = waiting.len() - shown.len();
            if left > 0 {
                let words = format!("Show {} more, {left} not shown", left.min(JOBS_STEP));
                ids.btn_more_jobs = Some(more_button(ui, card, &words, &p));
            }
        }
        if !ended.is_empty() {
            list.rule(ui, !running.is_empty() || !waiting.is_empty());
            let failed = (count.failed > 0).then(|| format!("{} didn't end well", count.failed));
            list.group(ui, &format!("Finished today · {}", count.ended), p.muted, failed);
            for (i, view) in ended[..few].iter().enumerate() {
                list.rule(ui, i > 0);
                self.ended_job(ui, ids, &list, view);
            }
            if few < ended.len() {
                ids.anvil.btn_all_ended = Some(more_button(ui, card, &format!("Show {} more", ended.len() - few), &p));
            } else if count.ended as usize > ended.len() {
                hairline(ui, card, &p);
                let line = ui.row(card, Style::new().w(Len::Fill(1.0)).pad(INSET, 8.0, INSET, 8.0));
                let words = format!("These are the last {}.", ended.len());
                ui.text(line, Label::new(&words, fonts().sans, TEXT_SECONDARY, p.muted), Style::new());
            }
        }
    }

    /// Whether the queue and its help fit side by side.
    fn anvil_fits_both(ui: &Ui) -> bool {
        unzoom(ui.size.0) - 49.0 >= BOTH_FIT
    }

    fn sync_anvil_panes(&self, ui: &mut Ui, ids: &Ids, empty: bool) {
        let a = &ids.anvil;
        let both = Self::anvil_fits_both(ui);
        let help = !empty && if both { self.config.ui_anvil_help } else { self.anvil_help_over };
        ui.set_visible(a.empty, empty);
        ui.set_visible(a.page, !empty && (both || !help));
        ui.set_visible(a.help, help);
        ui.set_visible(a.help_edge, help && both);
        ui.set_visible(a.btn_open_help, !help);
    }

    /// Opens or closes "How it works". True when that is to be remembered: in a narrow window it only covers the page.
    pub fn show_anvil_help(&mut self, ui: &mut Ui, ids: &mut Ids, open: bool) -> bool {
        let both = Self::anvil_fits_both(ui);
        if both {
            self.config.ui_anvil_help = open;
        } else {
            self.anvil_help_over = open;
        }
        self.refresh_anvil_view(ui, ids);
        ui.damage_all();
        both
    }

    pub fn show_all_ended(&mut self, ui: &mut Ui, ids: &mut Ids) {
        self.all_ended = true;
        self.refresh_anvil_view(ui, ids);
        ui.damage_all();
    }

    /// The page's panes and command boxes follow the window's width.
    pub fn sync_anvil_width(&mut self, ui: &mut Ui, ids: &mut Ids) {
        let widths = [ui.size.0, ui.nodes[ids.anvil.body].rect.w];
        if self.view == ViewMode::Anvil && self.anvil_width != widths {
            self.anvil_width = widths;
            self.refresh_anvil_view(ui, ids);
        }
    }

    /// A job's line: its mark is made by the caller, then its name, its bar and how it goes. A click opens it.
    fn job_line(&self, ui: &mut Ui, ids: &mut Ids, list: &Lines, slot: &Slot, look: Look) -> (Id, Id) {
        let (p, f) = (list.p, fonts());
        let open = self.open_jobs.contains(&slot.id);
        let row = ui.row(
            list.card,
            Style::new().w(Len::Fill(1.0)).h(Len::Px(look.h)).pad(INSET, 0.0, INSET, 0.0).cross(Align::Center).clickable(),
        );
        let hint = if open { "hide the details" } else { "show the details" };
        ui.set_name(row, &format!("{}: {hint}", look.title));
        ids.job_cards.push((row, slot.id, ids.anvil.body));
        ids.set_context_target(row, self.job_target(slot, &look.title));

        let mark = ui.row(row, Style::new().w(Len::Px(MARK_W)).cross(Align::Center));
        let said = ui.column(row, Style::new().w(Len::Px(list.name_w)).pad(0.0, 0.0, GAP, 0.0).gap(3.0));
        let (face, size, ink) = look.face;
        ui.text(said, Label::new(&look.title, face, size, ink).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
        let from = ui.row(said, Style::new().w(Len::Fill(1.0)).gap(9.0).cross(Align::Center));
        let own = list.ink(slot);
        if !slot.repo.is_empty() {
            ui.text(from, Label::new(&truncate_clean(&slot.repo, 22), f.sans_med, TEXT_SECONDARY, own), Style::new());
        }
        let w = slot.weight;
        if w.exclusive {
            ui.text(from, Label::new("Whole PC", f.sans, TEXT_SECONDARY, p.muted), Style::new());
        } else {
            if list.cores <= MOST_SQUARES {
                core_squares(ui, from, w.cores, list.cores, own.alpha(210));
            } else {
                let cores = format!("{} core{}", w.cores, if w.cores == 1 { "" } else { "s" });
                ui.text(from, Label::new(&cores, f.tab, TEXT_SECONDARY, p.muted), Style::new());
            }
            ui.text(from, Label::new(&format!("{} GB", Budget::gb_text(w.ram_mb)), f.tab, TEXT_SECONDARY, p.muted), Style::new());
        }

        let bar = Bar { span: look.span, ink: own, note: look.note };
        piece(ui, row, &list.axis, look.h, Some(bar), list.now, p);
        let (face, size, ink) = look.state_face;
        let words = (look.state)(list.now);
        let state = Label::new(&words, face, size, ink).align(Align::End).ellipsis(Ellipsis::End);
        let state = ui.text(row, state, Style::new().w(Len::Px(STATE_W)));
        clocks::keep(state, list.now, look.state);
        let arrow = ui.row(row, Style::new().w(Len::Px(ARROW_W)).main(Align::End).cross(Align::Center));
        let draw = move |c: &mut dyn Canvas, r: Rect| draw_chevron(c, r, open, p.muted);
        ui.custom(arrow, Rc::new(draw), Style::new().size(12.0, 12.0));
        (row, mark)
    }

    fn running_job(&self, ui: &mut Ui, ids: &mut Ids, list: &Lines, view: &SlotView) {
        let (p, f) = (list.p, fonts());
        let slot = &view.slot;
        let (from, expected) = (slot.started_at.unwrap_or(slot.created_at), slot.expected_secs);
        if let Some(who) = lock_name(slot) {
            // No job: it keeps others from building, and says who to ask.
            let look = Look {
                title: format!("{who} holds the build lock"),
                h: WAITING_H,
                face: (f.sans_med, TEXT_UI, p.body),
                span: None,
                note: "Other builds wait until it is given back".into(),
                state: Box::new(move |now| format!("for {}", short((now - from).num_seconds()))),
                state_face: (f.sans_semi, TEXT_UI, p.amber),
            };
            let (_, mark) = self.job_line(ui, ids, list, slot, look);
            let ink = p.amber;
            ui.custom(mark, Rc::new(move |c: &mut dyn Canvas, r: Rect| super::nav_icons::draw_nav_icon(c, r, super::nav_icons::NavIcon::Claims, ink)), Style::new().size(18.0, 18.0));
            let time = move |now: DateTime<Utc>| short((now - from).num_seconds());
            self.details(ui, ids, list, slot, ("Held for", Box::new(time)), None);
            return;
        }
        let look = Look {
            title: job_title(slot),
            h: RUNNING_H,
            face: (f.sans_med, crate::theme::TEXT_PROSE, p.ink),
            span: Some(Span::Running { from, end: expected.map(|secs| from + chrono::Duration::seconds(secs.into())) }),
            note: String::new(),
            state: Box::new(move |now| time_left(from, expected, now)),
            state_face: (f.sans_semi, crate::theme::TEXT_PROSE, p.ink),
        };
        let (_, mark) = self.job_line(ui, ids, list, slot, look);
        let ink = list.ink(slot);
        let draw = move |c: &mut dyn Canvas, r: Rect| {
            c.fill_round_rect(r, r.w / 2.0, ink.alpha(50));
            let s = r.w * 0.44;
            c.fill_round_rect(Rect::new(r.x + (r.w - s) / 2.0, r.y + (r.h - s) / 2.0, s, s), s / 2.0, ink);
        };
        ui.custom(mark, Rc::new(draw), Style::new().size(18.0, 18.0));
        let time = move |now| run_time(from, expected, now);
        self.details(ui, ids, list, slot, ("Running", Box::new(time)), None);
    }

    fn waiting_job(&self, ui: &mut Ui, ids: &mut Ids, list: &Lines, view: &SlotView, at: Option<DateTime<Utc>>) {
        let (p, f) = (list.p, fonts());
        let slot = &view.slot;
        let opens = view.deferred.as_ref().map(|d| d.opens_at.clone());
        let usual = slot.expected_secs.map(i64::from);
        let why = reason(view);
        let look = Look {
            title: job_title(slot),
            h: WAITING_H,
            face: (f.sans_med, TEXT_UI, p.ink),
            span: at.map(|from| Span::Waiting { from, end: usual.map(|secs| from + chrono::Duration::seconds(secs)) }),
            note: why.clone().unwrap_or_default(),
            state: Box::new(move |now| start_time(at, opens.as_deref(), now)),
            state_face: (f.sans_semi, TEXT_UI, if at.is_some() { p.ember_bright } else { p.muted }),
        };
        let (_, mark) = self.job_line(ui, ids, list, slot, look);
        number(ui, mark, view.position.unwrap_or(0), true, &p);
        let since = slot.created_at;
        let time = move |now: DateTime<Utc>| {
            let waited = short((now - since).num_seconds());
            usual.map_or_else(|| waited.clone(), |secs| format!("{waited}, then takes about {}", short(if secs < 60 { secs } else { secs + 30 })))
        };
        self.details(ui, ids, list, slot, ("Waited", Box::new(time)), why.map(|why| ("Because", why, p.ember_bright)));
    }

    fn ended_job(&self, ui: &mut Ui, ids: &mut Ids, list: &Lines, view: &SlotView) {
        let (p, f) = (list.p, fonts());
        let slot = &view.slot;
        let wrong = went_wrong(slot);
        let good = wrong.is_none();
        let ink = if good { p.green } else { p.red };
        let times = slot.started_at.zip(slot.ended_at);
        let clock = |at: DateTime<Utc>| at.with_timezone(&Local).format("%H:%M").to_string();
        // Its program closed before its turn came: nothing was run that could fail.
        let never = slot.started_at.is_none();
        let words = slot.ended_at.map_or_else(String::new, |to| match times {
            _ if never => format!("closed · {}", clock(to)),
            Some((from, _)) if good => format!("{} · {}", short((to - from).num_seconds()), clock(to)),
            _ => format!("failed · {}", clock(to)),
        });
        let look = Look {
            title: job_title(slot),
            h: ENDED_H,
            face: (f.sans, TEXT_UI, p.body),
            span: times.map(|(from, to)| Span::Ended { from, to, good }),
            note: wrong.clone().filter(|_| never).unwrap_or_default(),
            state: Box::new(move |_| words.clone()),
            state_face: (f.tab, TEXT_UI, if good { p.muted } else { p.red }),
        };
        let (_, mark) = self.job_line(ui, ids, list, slot, look);
        let draw = move |c: &mut dyn Canvas, r: Rect| draw_outcome(c, r, good, ink);
        let mark = ui.custom(mark, Rc::new(draw), Style::new().size(14.0, 14.0));
        ui.set_name(mark, if good { "Ended well" } else { "Did not end well" });
        let from = slot.started_at.unwrap_or(slot.created_at);
        let time = slot.ended_at.map_or_else(String::new, |to| {
            format!("{}, from {} to {}", short((to - from).num_seconds()), clock(from), clock(to))
        });
        let result = match wrong {
            None => "ended well".to_string(),
            Some(why) if never => why,
            Some(why) => format!("failed: {why}"),
        };
        let name = if never { "Waited" } else { "Ran" };
        self.details(ui, ids, list, slot, (name, Box::new(move |_| time.clone())), Some(("Result", result, ink)));
    }

    /// What an open job says under its line: who asked, what it takes, its times, why, and the whole command.
    fn details(&self, ui: &mut Ui, ids: &mut Ids, list: &Lines, slot: &Slot, time: (&str, Words), why: Option<(&str, String, Color)>) {
        if !self.open_jobs.contains(&slot.id) {
            return;
        }
        let (p, f) = (list.p, fonts());
        let left = INSET + MARK_W;
        let all = ui.column(list.card, Style::new().w(Len::Fill(1.0)).pad(left, 2.0, INSET, 14.0).gap(6.0));
        let fact = |ui: &mut Ui, name: &str, value: &str, ink: Color, mark: Option<Provider>| {
            let row = ui.row(all, Style::new().w(Len::Fill(1.0)).gap(6.0).cross(Align::Center));
            ui.text(row, Label::new(name, f.sans, TEXT_SECONDARY, p.muted), Style::new().w(Len::Px(84.0)));
            if let Some(prov) = mark {
                let draw = move |c: &mut dyn Canvas, r: Rect| draw_provider_logo(c, r, prov);
                ui.custom(row, Rc::new(draw), Style::new().size(13.0, 13.0));
            }
            let value = Label::new(value, f.sans_med, TEXT_SECONDARY, ink).ellipsis(Ellipsis::End);
            ui.text(row, value, Style::new().w(Len::Fill(1.0)))
        };
        if let Some(name) = slot.name.as_ref().filter(|n| n.chars().count() > 30) {
            fact(ui, "Job", name, p.ink, None);
        }
        let who = self.job_starter(slot);
        // A job often does not say which assistant asked; its session does.
        let assistant = slot.provider.or_else(|| self.job_session(slot).map(|s| s.provider));
        let who = assistant.map_or_else(|| who.clone(), |prov| format!("{who}, in {}", agent_name(prov)));
        fact(ui, "Started by", &who, p.body, assistant);
        let disk = slot.weight.disk == hearth_core::anvil::DiskLoad::Heavy && !slot.weight.exclusive;
        fact(ui, "Needs", &format!("{}{}", needs(slot), if disk { " and the disk" } else { "" }), p.body, None);
        let (name, words) = time;
        let clock = fact(ui, name, &words(list.now), p.body, None);
        clocks::keep(clock, list.now, words);
        if let Some((name, words, ink)) = why {
            fact(ui, name, &words, ink, None);
        }
        let command = slot.command.trim();
        super::jobs::command_box(ui, all, command, list.row_w - left - INSET, &p);

        let mut offers = Vec::new();
        if let Some(session) = self.job_session(slot) {
            offers.push(("Open the session", JobAct::OpenSession(session.id.clone())));
        }
        if !command.is_empty() {
            offers.push(("Copy the command", JobAct::CopyCommand(command.to_string())));
        }
        if offers.is_empty() {
            return;
        }
        let row = ui.row(all, Style::new().pad(0.0, 4.0, 0.0, 0.0).gap(8.0));
        for (words, act) in offers {
            let style = Style::new().h(Len::Px(CONTROL_H)).pad(12.0, 0.0, 12.0, 0.0).radius(RADII.control).border(1.0, p.line);
            let button = ui.button(row, ghost_btn(words, f.sans_med, TEXT_SECONDARY, p.body, &p), style);
            ids.anvil.acts.push((button, act));
        }
    }

    /// The jobs that run or wait, without the entry serve keeps for the lock file.
    pub(super) fn live_jobs(&self) -> Vec<&SlotView> {
        let all = self.anvil_status.iter().flat_map(|s| &s.slots);
        all.filter(|v| is_live_job(&v.slot)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn times_are_short() {
        assert_eq!([-3, 40, 7 * 60 + 59, 3720].map(short), ["0s", "40s", "7m", "1h 02m"]);
        let now = Local.with_ymd_and_hms(2026, 12, 22, 20, 20, 0).unwrap().with_timezone(&Utc);
        let later = |m: i64| now + chrono::Duration::minutes(m);
        assert_eq!(start_time(Some(later(11)), None, now), "starts 20:31");
        assert_eq!(start_time(Some(later(1)), None, now), "starts soon");
        assert_eq!(start_time(Some(later(-5)), None, now), "starts soon", "it should have started");
        assert_eq!(start_time(Some(later(6 * 60)), None, now), "starts 02:20", "past midnight");
        assert_eq!(start_time(Some(later(14 * 60)), None, now), "Wed 10:20");
        assert_eq!(start_time(None, None, now), "not known yet");
        assert_eq!(start_time(None, Some("22:00"), now), "from 22:00");
        assert_eq!(run_time(now, Some(540), later(7)), "7m of about 9m");
        assert_eq!(run_time(now, Some(540), later(12)), "12m, usually 9m");
        assert_eq!(run_time(now, Some(95), later(1)), "1m of about 2m");
        assert_eq!(run_time(now, None, later(12)), "12m");
        let left = |usual: Option<u32>, m: i64| time_left(now, usual, later(m));
        assert_eq!([left(Some(540), 2), left(Some(5400), 2), left(None, 2)], ["7 min left", "1h 28m left", "2m so far"]);
        assert_eq!([left(Some(540), 9), left(Some(540), 12)], ["any minute", "3m over"]);
        assert_eq!([headline(1, 0, false), headline(2, 3, true)], ["1 job running", "2 jobs running, 3 waiting"]);
        assert_eq!([headline(0, 0, true), headline(0, 1, false)], ["The build lock is taken", "1 job waiting"]);
    }

    #[test]
    fn the_line_says_what_another_job_needs_and_blames_no_other_program() {
        let (_ui, _ids, mut state) = super::super::tests_jobs::start();
        let status = state.anvil_status.as_mut().unwrap();
        let usual = "Up to 3 jobs at once, while 2 GB of memory stays free for you.";
        assert_eq!(room_line(status, 2 * 1024), usual);
        assert_eq!(room_line(status, 2560), usual.replace("2 GB", "2.5 GB"));
        // Six of twelve are the running job's. It started a moment ago, so the PC has less to give than the other six.
        status.summary.free_ram_mb = 1536;
        let low = "1.5 GB is free for another job now. The rest is in use or set aside.";
        assert_eq!(room_line(status, 2 * 1024), low);
        status.summary.free_ram_mb = 6144 - 512;
        assert_eq!(room_line(status, 2 * 1024), usual, "half a gigabyte is no news");
        status.summary.budget.cores = 1;
        assert_eq!(room_line(status, 2 * 1024), "One job at a time.");
    }

    #[test]
    fn a_job_whose_program_closed_while_it_waited_is_still_listed_with_why() {
        let (mut ui, mut ids, mut state) = super::super::tests_jobs::start();
        let gone = |id, state| {
            let mut v = super::super::tests_jobs::job(id, "s2", state, None);
            v.slot.name = Some(format!("Job {id}"));
            v.slot.ended_at = Some(Utc::now());
            v
        };
        let slots = &mut state.anvil_status.as_mut().unwrap().slots;
        slots.extend([gone(6, SlotState::Expired), gone(5, SlotState::Cancelled)]);
        state.switch_view(&mut ui, &mut ids, ViewMode::Anvil);
        state.toggle_job(&mut ui, &mut ids, 6);
        fn texts(ui: &Ui, id: Id) -> String {
            let node = &ui.nodes[id];
            let below = node.children.iter().map(|&c| texts(ui, c));
            std::iter::once(node.text().to_string()).chain(below).filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" | ")
        }
        let said = texts(&ui, ids.anvil.body);
        for want in ["Finished today · 1 | 1 didn't end well", "Job 6 | ", "closed · ", "Waited | 1m, from ", "Result | its program closed while it waited"] {
            assert!(said.contains(want), "{want} is missing: {said}");
        }
        assert!(!said.contains("Job 5"), "one that was withdrawn is not: {said}");
    }
}
