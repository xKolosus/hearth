//! Anvil's page: what the machine lends out, the jobs that run, wait and ended today, and how it all works. It is
//! drawn from the status the service sends when the queue changes; the times on it move on by themselves.

use super::jobs::{is_live_job, is_lock_file, job_key, lock_name, plain_command, progress};
use super::*;
use chrono::Local;
use hearth_core::anvil::{expected_starts, FinishedCount, JobKind, Slot, SlotState, RESERVE_CORES, RESERVE_RAM_MB};
use hearth_core::serve::{SlotView, StatusView};

/// How many waiting jobs a long queue shows at first, and how many more each time.
pub(super) const JOBS_STEP: usize = 20;
/// Ended jobs shown before "Show more".
const ENDED_FEW: usize = 6;
const HELP_W: f32 = 288.0;
/// Below this width the page and its help do not fit side by side.
const BOTH_FIT: f32 = 860.0;
/// The columns of a waiting job.
const NEEDS_W: f32 = 118.0;
const WAITED_W: f32 = 72.0;
const STARTS_W: f32 = 92.0;
/// A column's gap, and a row's inset.
const GAP: f32 = 12.0;
const INSET: f32 = 14.0;

const STEPS: [(&str, &str); 4] = [
    ("An agent asks before heavy work", "Builds, tests and measurements join one queue, whichever assistant they come from."),
    ("Anvil checks the room", "It knows what each job needed the last times: processor, memory and disk."),
    ("It starts when it fits", "In order. While a big job has no room, smaller ones may go first, for ten minutes at most."),
    ("Your PC stays yours", "Part of it is always kept free, so you can keep working."),
];
const GOOD_TO_KNOW: [&str; 2] = [
    "Anvil follows plain rules. It has no AI inside, so it uses no tokens.",
    "It only manages jobs that go through it. An agent that runs a build by itself doesn't wait.",
];

#[derive(Default)]
pub struct AnvilPageIds {
    pub view: Id,
    page: Id,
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
    /// What the page shows now, so the same is not drawn twice.
    drawn: Option<String>,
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
    ui.text(words, Label::new("Anvil", f.sans_semi, TEXT_TITLE, p.ink), Style::new());
    let line = "Many agents, one PC. Anvil decides who builds next, so your computer stays usable.";
    ui.text(words, Label::new(line, f.sans, TEXT_UI, p.muted).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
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
    let title = ui.row(help, Style::new().w(Len::Fill(1.0)).h(Len::Px(44.0)).pad(16.0, 0.0, 8.0, 0.0).cross(Align::Center));
    ui.text(title, Label::new("How it works", f.sans_semi, TEXT_UI, p.ink), Style::new().w(Len::Fill(1.0)));
    let btn_close_help = ui.button(
        title,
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

fn gb(mb: u32) -> String {
    let said = format!("{:.1}", f64::from(mb) / 1024.0);
    said.strip_suffix(".0").map_or(said.clone(), str::to_string)
}

fn needs(slot: &Slot) -> String {
    let w = slot.weight;
    if w.exclusive {
        return "Whole PC".to_string();
    }
    format!("{} core{}, {} GB", w.cores, if w.cores == 1 { "" } else { "s" }, gb(w.ram_mb))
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
    match plain_command(&slot.command) {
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
        return opens.to_string();
    }
    match at {
        None => "Not known".to_string(),
        Some(at) if at - now <= chrono::Duration::seconds(60) => "Soon".to_string(),
        Some(at) => {
            let (at, now) = (at.with_timezone(&Local), now.with_timezone(&Local));
            at.format(if at.date_naive() == now.date_naive() { "%H:%M" } else { "%a %H:%M" }).to_string()
        }
    }
}

/// How an ended job ended, when not well.
fn went_wrong(slot: &Slot) -> Option<String> {
    match (&slot.failed, slot.state) {
        (Some(why), _) => Some(why.trim().to_string()),
        (None, SlotState::TimedOut) => Some("stopped at its time limit".to_string()),
        (None, SlotState::Expired) => Some("its program closed before the job ended".to_string()),
        _ => None,
    }
}

fn local_day(at: DateTime<Utc>) -> chrono::NaiveDate {
    at.with_timezone(&Local).date_naive()
}

/// The jobs that ran and ended today, newest first, as far back as the service sends them.
fn ended_today(status: &StatusView, now: DateTime<Utc>) -> Vec<&SlotView> {
    let today = local_day(now);
    let ran = |s: &Slot| s.started_at.is_some() && s.state != SlotState::Cancelled && !is_lock_file(s);
    let all = status.slots.iter().filter(|v| !v.slot.state.is_live() && ran(&v.slot));
    all.filter(|v| v.slot.ended_at.is_some_and(|end| local_day(end) == today)).collect()
}

fn hairline(ui: &mut Ui, parent: Id, p: &Palette) {
    ui.column(parent, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));
}

/// A section: its name, with room for columns at the right, and its card under it.
fn section(ui: &mut Ui, body: Id, name: &str, p: &Palette) -> (Id, Id) {
    let part = ui.column(body, Style::new().w(Len::Fill(1.0)).gap(6.0));
    let head = ui.row(part, Style::new().w(Len::Fill(1.0)).pad(1.0, 0.0, INSET, 0.0).gap(GAP));
    ui.text(head, Label::new(name, fonts().sans_med, TEXT_SECONDARY, p.muted), Style::new().w(Len::Fill(1.0)));
    let card = ui.column(part, Style::new().w(Len::Fill(1.0)).radius(RADII.card).fill(p.surface).border(1.0, p.line));
    (head, card)
}

fn meter(ui: &mut Ui, row: Id, name: &str, value: &str, part: f32, note: &str, p: &Palette) {
    let f = fonts();
    let card = ui.column(
        row,
        Style::new().w(Len::Fill(1.0)).pad(INSET, 10.0, INSET, 10.0).gap(8.0).radius(RADII.card).fill(p.surface).border(1.0, p.line),
    );
    let top = ui.row(card, Style::new().w(Len::Fill(1.0)).gap(8.0).cross(Align::Center));
    ui.text(top, Label::new(name, f.sans, TEXT_SECONDARY, p.muted), Style::new().w(Len::Fill(1.0)));
    ui.text(top, Label::new(value, f.tab, TEXT_UI, p.ink), Style::new());
    let (bar, track) = (p.accent, p.surface_alt);
    ui.custom(
        card,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| super::team_icons::draw_gauge(c, r, part, bar, track)),
        Style::new().w(Len::Fill(1.0)).h(Len::Px(4.0)),
    );
    ui.text(card, Label::new(note, f.sans, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
}

fn meters(ui: &mut Ui, body: Id, status: &StatusView, p: &Palette) {
    let (budget, used) = (status.summary.budget, status.summary.in_use);
    // A job that runs alone has the whole machine, whatever its own figures say.
    let (cores, ram) = if used.exclusive { (budget.cores, budget.ram_mb) } else { (used.cores, used.ram_mb) };
    let row = ui.row(body, Style::new().w(Len::Fill(1.0)).gap(GAP));
    let part = |used: u32, all: u32| used as f32 / all.max(1) as f32;
    let kept = format!("{RESERVE_CORES} more are always kept free for you");
    meter(ui, row, "Processor", &format!("{cores} of {} cores", budget.cores), part(cores, budget.cores), &kept, p);
    // Other programs may have taken some of what jobs could use, and then a job waits though the bar has room.
    let left = budget.ram_mb.saturating_sub(ram);
    let note = if status.summary.free_ram_mb + 512 < left {
        format!("Other programs use some: {} GB free for jobs now", gb(status.summary.free_ram_mb))
    } else {
        format!("{} GB more are kept free for you", gb(RESERVE_RAM_MB))
    };
    meter(ui, row, "Memory", &format!("{} of {} GB", gb(ram), gb(budget.ram_mb)), part(ram, budget.ram_mb), &note, p);
    let (word, full) = if used.disk_heavy > 0 || used.exclusive { ("Busy", 1.0) } else { ("Free", 0.0) };
    meter(ui, row, "Disk", word, full, "One heavy disk job at a time", p);
}

fn more_button(ui: &mut Ui, card: Id, words: &str, p: &Palette) -> Id {
    hairline(ui, card, p);
    ui.button(
        card,
        ghost_btn(words, fonts().sans_med, TEXT_SECONDARY, p.body, p),
        Style::new().w(Len::Fill(1.0)).h(Len::Px(32.0)).radius(RADII.card),
    )
}

/// A job's name in one line of a column that also says where it comes from.
fn job_heading(ui: &mut Ui, top: Id, title: &str, p: &Palette) -> Id {
    let said = ui.column(top, Style::new().w(Len::Fill(1.0)).gap(3.0));
    let label = Label::new(title, fonts().sans_med, TEXT_UI, p.ink).ellipsis(Ellipsis::End);
    ui.text(said, label, Style::new().w(Len::Fill(1.0)));
    said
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
                None => ("Anvil isn't answering", "It is part of Hearth's background service, which isn't running now."),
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
        let shown = &waiting[..waiting.len().min(self.jobs_shown)];
        let body = ids.anvil.body;
        let wide = unzoom(ui.nodes[body].rect.w);
        let row_w = if wide > 200.0 { wide - crate::theme::SCROLL_CLEARANCE } else { 900.0 };

        let open = |v: &SlotView| self.open_jobs.contains(&v.slot.id);
        let jobs: Vec<_> = running
            .iter()
            .chain(shown)
            .map(|v| (job_key(v), open(v), self.job_starter(&v.slot), starts.get(&v.slot.id).map(|t| t.timestamp() / 60)))
            .collect();
        let over: Vec<_> = ended.iter().map(|v| (v.slot.id, open(v))).collect();
        let key = format!("{jobs:?} {over:?} {} {count:?} {:?} {row_w:.0} {}", waiting.len(), status.summary, self.all_ended);
        if ids.anvil.drawn.as_ref() == Some(&key) {
            return;
        }
        ids.anvil.drawn = Some(key);
        ui.clear(body);
        ids.prune_context_targets(ui);
        ids.job_cards.retain(|c| c.2 != body);
        ids.btn_more_jobs = None;
        ids.anvil.btn_all_ended = None;

        meters(ui, body, status, &p);
        if running.is_empty() && waiting.is_empty() {
            let (_, card) = section(ui, body, "Running and waiting", &p);
            let line = ui.row(card, Style::new().w(Len::Fill(1.0)).pad(INSET, 12.0, INSET, 12.0));
            let words = "Nothing now. When your agents build or test, their jobs line up here.";
            ui.text(line, Label::new(words, fonts().sans, TEXT_UI, p.body).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
        }
        if !running.is_empty() {
            let (_, card) = section(ui, body, "Running now", &p);
            for (i, view) in running.iter().enumerate() {
                if i > 0 {
                    hairline(ui, card, &p);
                }
                self.running_job(ui, ids, card, view, row_w, now);
            }
        }
        if !waiting.is_empty() {
            let (head, card) = section(ui, body, &format!("Waiting · {}", waiting.len()), &p);
            let columns = [("Needs", NEEDS_W, Align::Start), ("Waited", WAITED_W, Align::End), ("Starts around", STARTS_W, Align::End)];
            for (name, w, align) in columns {
                ui.text(head, Label::new(name, fonts().sans_med, TEXT_SECONDARY, p.muted).align(align), Style::new().w(Len::Px(w)));
            }
            for (i, view) in shown.iter().enumerate() {
                if i > 0 {
                    hairline(ui, card, &p);
                }
                self.waiting_job(ui, ids, card, view, starts.get(&view.slot.id).copied(), row_w, now);
            }
            let left = waiting.len() - shown.len();
            if left > 0 {
                let words = format!("Show {} more, {left} not shown", left.min(JOBS_STEP));
                ids.btn_more_jobs = Some(more_button(ui, card, &words, &p));
            }
        }
        if !ended.is_empty() {
            let (head, card) = section(ui, body, &format!("Finished today · {}", count.ended), &p);
            if count.failed > 0 {
                let words = format!("{} didn't end well", count.failed);
                ui.text(head, Label::new(&words, fonts().sans_med, TEXT_SECONDARY, p.red), Style::new());
            }
            let few = if self.all_ended { ended.len() } else { ended.len().min(ENDED_FEW) };
            for (i, view) in ended[..few].iter().enumerate() {
                if i > 0 {
                    hairline(ui, card, &p);
                }
                self.ended_job(ui, ids, card, &view.slot, row_w);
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

    /// A job's row: a click opens it to show the whole command.
    fn job_row(&self, ui: &mut Ui, ids: &mut Ids, card: Id, slot: &Slot, title: &str) -> Id {
        let row = ui.column(
            card,
            Style::new().w(Len::Fill(1.0)).pad(INSET, 9.0, INSET, 9.0).gap(8.0).radius(RADII.card).clickable(),
        );
        let hint = if self.open_jobs.contains(&slot.id) { "hide the command" } else { "show the command" };
        ui.set_name(row, &format!("{title}: {hint}"));
        ids.job_cards.push((row, slot.id, ids.anvil.body));
        ids.set_context_target(row, self.job_target(slot, title));
        row
    }

    /// The provider's mark, then the project and who asked.
    fn job_origin(&self, ui: &mut Ui, parent: Id, slot: &Slot, more: Option<&str>) {
        let p = self.palette;
        let row = ui.row(parent, Style::new().w(Len::Fill(1.0)).gap(6.0).cross(Align::Center));
        if let Some(prov) = slot.provider {
            let mark = Rc::new(move |c: &mut dyn Canvas, r: Rect| draw_provider_logo(c, r, prov));
            ui.custom(row, mark, Style::new().size(13.0, 13.0));
        }
        let who = self.job_starter(slot);
        let parts = [slot.repo.as_str(), who.as_str(), more.unwrap_or_default()];
        let words = parts.into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
        let label = Label::new(&words, fonts().sans, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End);
        ui.text(row, label, Style::new().w(Len::Fill(1.0)));
    }

    fn running_job(&self, ui: &mut Ui, ids: &mut Ids, card: Id, view: &SlotView, row_w: f32, now: DateTime<Utc>) {
        let p = self.palette;
        let slot = &view.slot;
        let title = lock_name(slot).map_or_else(|| job_title(slot), |who| format!("{who} holds the build lock"));
        let row = self.job_row(ui, ids, card, slot, &title);
        let top = ui.row(row, Style::new().w(Len::Fill(1.0)).gap(GAP).cross(Align::Center));
        let said = job_heading(ui, top, &title, &p);
        self.job_origin(ui, said, slot, Some(&needs(slot)));
        let (started, expected) = (slot.started_at.unwrap_or(slot.created_at), slot.expected_secs);
        let words = move |now| run_time(started, expected, now);
        let clock = ui.text(top, Label::new(&words(now), fonts().tab, TEXT_UI, p.ink), Style::new());
        clocks::keep(clock, now, words);
        if let Some(expected) = expected {
            let (bar, late, track) = (p.green, p.amber, p.surface_alt);
            let gauge = ui.custom(
                row,
                Rc::new(move |c: &mut dyn Canvas, r: Rect| {
                    let part = progress(started, expected, Utc::now()).0;
                    super::team_icons::draw_gauge(c, r, part.min(1.0), if part > 1.0 { late } else { bar }, track);
                }),
                Style::new().w(Len::Fill(1.0)).h(Len::Px(4.0)),
            );
            // A step of a 600th is about a pixel: nothing is painted for less.
            clocks::repaint(gauge, now, move |now| ((progress(started, expected, now).0.min(1.01) * 600.0) as u32).to_string());
        }
        self.open_command(ui, row, slot, row_w);
    }

    #[allow(clippy::too_many_arguments)]
    fn waiting_job(
        &self,
        ui: &mut Ui,
        ids: &mut Ids,
        card: Id,
        view: &SlotView,
        at: Option<DateTime<Utc>>,
        row_w: f32,
        now: DateTime<Utc>,
    ) {
        let (p, f) = (self.palette, fonts());
        let slot = &view.slot;
        let title = job_title(slot);
        let row = self.job_row(ui, ids, card, slot, &title);
        let top = ui.row(row, Style::new().w(Len::Fill(1.0)).gap(GAP).cross(Align::Center));
        let first = view.position == Some(1);
        number(ui, top, view.position.unwrap_or(0), first, &p);
        let said = job_heading(ui, top, &title, &p);
        self.job_origin(ui, said, slot, None);
        if let Some(why) = reason(view) {
            let ink = if first { p.amber } else { p.body };
            ui.text(said, Label::new(&why, f.sans, TEXT_SECONDARY, ink).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
        }
        ui.text(top, Label::new(&needs(slot), f.tab, TEXT_SECONDARY, p.body).ellipsis(Ellipsis::End), Style::new().w(Len::Px(NEEDS_W)));
        let since = slot.created_at;
        let waited = move |now: DateTime<Utc>| short((now - since).num_seconds());
        let label = Label::new(&waited(now), f.tab, TEXT_SECONDARY, p.muted).align(Align::End);
        let clock = ui.text(top, label, Style::new().w(Len::Px(WAITED_W)));
        clocks::keep(clock, now, waited);
        let opens = view.deferred.as_ref().map(|d| d.opens_at.clone());
        let starts = move |now| start_time(at, opens.as_deref(), now);
        let label = Label::new(&starts(now), f.tab, TEXT_UI, p.ink).align(Align::End);
        let clock = ui.text(top, label, Style::new().w(Len::Px(STARTS_W)));
        clocks::keep(clock, now, starts);
        self.open_command(ui, row, slot, row_w);
    }

    fn ended_job(&self, ui: &mut Ui, ids: &mut Ids, card: Id, slot: &Slot, row_w: f32) {
        let p = self.palette;
        let title = job_title(slot);
        let row = self.job_row(ui, ids, card, slot, &title);
        let top = ui.row(row, Style::new().w(Len::Fill(1.0)).gap(GAP).cross(Align::Center));
        let wrong = went_wrong(slot);
        let good = wrong.is_none();
        let ink = if good { p.green } else { p.red };
        let mark = ui.custom(top, Rc::new(move |c: &mut dyn Canvas, r: Rect| draw_outcome(c, r, good, ink)), Style::new().size(14.0, 14.0));
        ui.set_name(mark, if good { "Ended well" } else { "Did not end well" });
        let said = job_heading(ui, top, &title, &p);
        self.job_origin(ui, said, slot, wrong.as_deref());
        if let (Some(started), Some(end)) = (slot.started_at, slot.ended_at) {
            let words = format!("{} · {}", short((end - started).num_seconds()), end.with_timezone(&Local).format("%H:%M"));
            ui.text(top, Label::new(&words, fonts().tab, TEXT_SECONDARY, p.muted), Style::new());
        }
        self.open_command(ui, row, slot, row_w);
    }

    fn open_command(&self, ui: &mut Ui, row: Id, slot: &Slot, row_w: f32) {
        if self.open_jobs.contains(&slot.id) {
            super::jobs::command_box(ui, row, slot.command.trim(), row_w - 2.0 * INSET, &self.palette);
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
    fn times_and_sizes_are_short() {
        assert_eq!([-3, 40, 7 * 60 + 59, 3720].map(short), ["0s", "40s", "7m", "1h 02m"]);
        assert_eq!([13 * 1024, 2253].map(gb), ["13", "2.2"]);
        let now = Local.with_ymd_and_hms(2026, 12, 22, 20, 20, 0).unwrap().with_timezone(&Utc);
        let later = |m: i64| now + chrono::Duration::minutes(m);
        assert_eq!(start_time(Some(later(11)), None, now), "20:31");
        assert_eq!(start_time(Some(later(1)), None, now), "Soon");
        assert_eq!(start_time(Some(later(-5)), None, now), "Soon", "it should have started");
        assert_eq!(start_time(Some(later(6 * 60)), None, now), "Wed 02:20");
        assert_eq!(start_time(None, None, now), "Not known");
        assert_eq!(start_time(None, Some("22:00"), now), "22:00");
        assert_eq!(run_time(now, Some(540), later(7)), "7m of about 9m");
        assert_eq!(run_time(now, Some(540), later(12)), "12m, usually 9m");
        assert_eq!(run_time(now, Some(95), later(1)), "1m of about 2m");
        assert_eq!(run_time(now, None, later(12)), "12m");
    }
}
