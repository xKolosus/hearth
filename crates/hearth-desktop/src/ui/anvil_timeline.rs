//! The time line on Anvil's page: one axis that every row draws its own piece of, so that the pieces stand under each
//! other as one picture. Now moves along it by itself; nothing is built again for that.

use super::*;
use chrono::{Duration, Local};
use std::cell::Cell;

/// How far the axis looks back and ahead, in minutes: the shortest that holds what is shown. Past the last, a bar
/// goes off the edge and the row's words say the time.
const BACK: [i64; 3] = [20, 40, 90];
const AHEAD: [i64; 4] = [15, 30, 60, 120];
/// The minutes between two marks.
const STEPS: [i64; 6] = [5, 10, 15, 30, 60, 120];
/// Now moves on in steps of about two pixels.
const MOVES_SECS: i64 = 5;
/// The bar of a waiting job when nobody knows how long it takes.
const UNKNOWN_W: f32 = 48.0;

/// One colour for each project. Green, amber and red stay out: they say how a job went.
const INKS: [Color; 7] = [
    Color::hex(0xA99BF0),
    Color::hex(0x6BA8F2),
    Color::hex(0xE8894C),
    Color::hex(0x4FC3C7),
    Color::hex(0xE58BB6),
    Color::hex(0xB9C06A),
    Color::hex(0x9FB1C9),
];

pub(super) struct Axis {
    /// Shared by all rows, so that their pieces agree.
    now: Cell<DateTime<Utc>>,
    back: i64,
    ahead: i64,
}

fn step_of(now: DateTime<Utc>) -> i64 {
    now.timestamp().div_euclid(MOVES_SECS)
}

fn on_step(now: DateTime<Utc>) -> DateTime<Utc> {
    DateTime::from_timestamp(step_of(now) * MOVES_SECS, 0).unwrap_or(now)
}

impl Axis {
    /// An axis that holds `times`, as far as it goes.
    pub(super) fn holding(now: DateTime<Utc>, times: impl IntoIterator<Item = DateTime<Utc>>) -> Axis {
        let (mut first, mut last) = (0, 0);
        for at in times {
            let minutes = (at - now).num_minutes();
            first = first.max(-minutes);
            last = last.max(minutes + 1);
        }
        let holds = |all: &[i64], want: i64| all.iter().copied().find(|&m| m >= want).unwrap_or(all[all.len() - 1]);
        Axis { now: Cell::new(on_step(now)), back: holds(&BACK, first), ahead: holds(&AHEAD, last) }
    }

    pub(super) fn span(&self) -> (i64, i64) {
        (self.back, self.ahead)
    }

    /// Where `at` stands in a piece `r` of the axis.
    fn x(&self, r: Rect, at: DateTime<Utc>) -> f32 {
        let secs = (at - self.now.get()).num_milliseconds() as f32 / 1000.0;
        r.x + r.w * (secs / 60.0 + self.back as f32) / (self.back + self.ahead) as f32
    }

    /// The marks in a piece `r`, at round times on the clock, `apart` pixels from each other or more.
    fn marks(&self, r: Rect, apart: f32) -> Vec<(f32, DateTime<Utc>)> {
        let minute = r.w / (self.back + self.ahead) as f32;
        let step = STEPS.into_iter().find(|&s| s as f32 * minute >= apart).unwrap_or(STEPS[STEPS.len() - 1]);
        let first = self.now.get() - Duration::minutes(self.back);
        let offset = i64::from(first.with_timezone(&Local).offset().local_minus_utc());
        let every = step * 60;
        let mut at = (first.timestamp() + offset).div_euclid(every) * every + every - offset;
        let mut all = Vec::new();
        while let Some(time) = DateTime::from_timestamp(at, 0) {
            let x = self.x(r, time);
            if x >= r.right() {
                break;
            }
            all.push((x, time));
            at += every;
        }
        all
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Span {
    /// It runs since `from`; `end` is when ones like it end.
    Running { from: DateTime<Utc>, end: Option<DateTime<Utc>> },
    Waiting { from: DateTime<Utc>, end: Option<DateTime<Utc>> },
    Ended { from: DateTime<Utc>, to: DateTime<Utc>, good: bool },
}

/// What a row draws on the axis.
pub(super) struct Bar {
    pub span: Option<Span>,
    pub ink: Color,
    /// Why it waits, beside its bar.
    pub note: String,
}

/// The colour of each of `repos`: always the same for a project, and another one for each while there are enough.
pub(super) fn inks<'a>(repos: impl IntoIterator<Item = &'a str>) -> HashMap<String, Color> {
    let names: std::collections::BTreeSet<String> = repos.into_iter().map(str::to_ascii_lowercase).collect();
    let mut taken = [false; INKS.len()];
    let mut all = HashMap::new();
    for name in names {
        let hash = name.bytes().fold(5381_usize, |h, b| h.wrapping_mul(33) ^ usize::from(b));
        let own = hash % INKS.len();
        let free = (0..INKS.len()).map(|i| (own + i) % INKS.len()).find(|&i| !taken[i]);
        let i = free.unwrap_or(own);
        taken[i] = true;
        all.insert(name, INKS[i]);
    }
    all
}

/// `ink` laid thinly over `under`, as one solid colour.
fn dimmed(under: Color, ink: Color) -> Color {
    let mix = |a: u8, b: u8| (f32::from(a) * 0.74 + f32::from(b) * 0.26).round() as u8;
    Color { r: mix(under.r, ink.r), g: mix(under.g, ink.g), b: mix(under.b, ink.b), a: 255 }
}

/// A piece of the axis `h` high, with a job's bar when it has one.
pub(super) fn piece(ui: &mut Ui, row: Id, axis: &Rc<Axis>, h: f32, bar: Option<Bar>, now: DateTime<Utc>, p: Palette) -> Id {
    let name = bar.as_ref().map(|b| b.note.clone()).unwrap_or_default();
    let on = axis.clone();
    let draw = move |c: &mut dyn Canvas, r: Rect| {
        ground(c, r, &on, &p);
        if let Some(bar) = &bar {
            draw_bar(c, r, &on, bar, &p);
        }
        let z = crate::theme::zoom();
        c.fill_rect(Rect::new(on.x(r, on.now.get()) - z, r.y, 2.0 * z, r.h), p.accent);
        if let Some(bar) = &bar {
            draw_note(c, r, &on, bar, &p);
        }
    };
    let id = ui.custom(row, Rc::new(draw), Style::new().w(Len::Fill(1.0)).h(Len::Px(h)));
    if !name.is_empty() {
        ui.set_name(id, &name);
    }
    moves(id, axis, now);
    id
}

/// The line between two rows, with the axis going through it.
pub(super) fn rule(ui: &mut Ui, row: Id, axis: &Rc<Axis>, now: DateTime<Utc>, p: Palette) {
    let on = axis.clone();
    let draw = move |c: &mut dyn Canvas, r: Rect| {
        ground(c, r, &on, &p);
        c.fill_rect(r, p.line);
        let z = crate::theme::zoom();
        c.fill_rect(Rect::new(on.x(r, on.now.get()) - z, r.y, 2.0 * z, r.h), p.accent);
    };
    let id = ui.custom(row, Rc::new(draw), Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)));
    moves(id, axis, now);
}

/// The times over the axis, and the one it is now.
pub(super) fn head(ui: &mut Ui, row: Id, axis: &Rc<Axis>, h: f32, now: DateTime<Utc>, p: Palette) {
    let on = axis.clone();
    let draw = move |c: &mut dyn Canvas, r: Rect| {
        let (z, f) = (crate::theme::zoom(), fonts());
        // `shape` takes the zoom in by itself.
        let size = TEXT_SECONDARY;
        let clock = |at: DateTime<Utc>| at.with_timezone(&Local).format("%H:%M").to_string();
        let base = r.y + r.h / 2.0 + size * z * 0.36;
        let said = text::shape(f.sans_semi, size, &format!("Now {}", clock(on.now.get())));
        let (at, wide) = (on.x(r, on.now.get()), said.width + 14.0 * z);
        for (x, time) in on.marks(r, 72.0 * z) {
            let label = text::shape(f.tab, size, &clock(time));
            let half = label.width / 2.0;
            if (x - at).abs() > wide / 2.0 + half + 6.0 * z && x - half >= r.x && x + half <= r.right() {
                c.draw_text(&label, x - half, base, p.muted);
            }
        }
        c.fill_round_rect(Rect::new(at - wide / 2.0, r.y + r.h / 2.0 - 9.5 * z, wide, 19.0 * z), RADII.badge * z, p.accent);
        c.draw_text(&said, at - said.width / 2.0, base, p.bar);
    };
    let id = ui.custom(row, Rc::new(draw), Style::new().w(Len::Fill(1.0)).h(Len::Px(h)));
    moves(id, axis, now);
}

fn moves(id: Id, axis: &Rc<Axis>, now: DateTime<Utc>) {
    let axis = axis.clone();
    clocks::repaint(id, now, move |now| {
        axis.now.set(on_step(now));
        step_of(now).to_string()
    });
}

/// What is to come, a little lit, and the marks.
fn ground(c: &mut dyn Canvas, r: Rect, axis: &Axis, p: &Palette) {
    let (z, now) = (crate::theme::zoom(), axis.x(r, axis.now.get()));
    c.fill_rect(Rect::new(now, r.y, r.right() - now, r.h), p.accent.alpha(9));
    for (x, _) in axis.marks(r, 72.0 * z) {
        c.fill_rect(Rect::new(x, r.y, z, r.h), Color::WHITE.alpha(10));
    }
}

/// From where to where `span` is drawn in `r`. A job that ended is as long as it was; a running one reaches now.
fn reach(r: Rect, axis: &Axis, span: Span) -> (f32, f32) {
    let z = crate::theme::zoom();
    let now = axis.now.get();
    let (from, to) = match span {
        Span::Running { from, end } => (axis.x(r, from.min(now)), axis.x(r, end.unwrap_or(now).max(now))),
        Span::Waiting { from, end } => {
            // It cannot start in the past.
            let late = (now - from).max(Duration::zero());
            let x = axis.x(r, from + late);
            (x, end.map_or(x + UNKNOWN_W * z, |end| axis.x(r, end + late)))
        }
        Span::Ended { from, to, .. } => (axis.x(r, from), axis.x(r, to)),
    };
    (from, to.max(from + 4.0 * z))
}

/// What ran is solid, what is still to come is dim, and what waits is only an outline.
fn draw_bar(c: &mut dyn Canvas, r: Rect, axis: &Axis, bar: &Bar, p: &Palette) {
    let Some(span) = bar.span else { return };
    let z = crate::theme::zoom();
    let (x, to) = reach(r, axis, span);
    let h = match span {
        Span::Running { .. } => 30.0,
        Span::Waiting { .. } => 26.0,
        Span::Ended { .. } => 14.0,
    } * z;
    let (b, round) = (Rect::new(x, r.y + (r.h - h) / 2.0, to - x, h), RADII.badge * z);
    c.save();
    c.clip_rect(r);
    match span {
        Span::Running { end, .. } => {
            let now = axis.now.get();
            let ink = if end.is_some_and(|end| end < now) { p.amber } else { bar.ink };
            c.fill_round_rect(b, round, dimmed(p.surface, ink));
            c.save();
            c.clip_rect(Rect::new(r.x, b.y, (axis.x(r, now) - r.x).max(0.0), b.h));
            c.fill_round_rect(b, round, ink);
            c.restore();
            c.stroke_round_rect(b, round, ink, z);
        }
        Span::Waiting { .. } => {
            c.fill_round_rect(b, round, bar.ink.alpha(16));
            dashed(c, b, bar.ink.alpha(190), z);
        }
        Span::Ended { good, .. } => {
            c.fill_round_rect(b, round, dimmed(p.surface, bar.ink));
            if !good {
                c.stroke_round_rect(b, round, p.red.alpha(150), z);
            }
        }
    }
    c.restore();
}

/// Why it waits, before now, where a waiting job has nothing to draw; after its bar when only that has the room.
fn draw_note(c: &mut dyn Canvas, r: Rect, axis: &Axis, bar: &Bar, p: &Palette) {
    if bar.note.is_empty() {
        return;
    }
    let z = crate::theme::zoom();
    let (gap, now) = (10.0 * z, axis.x(r, axis.now.get()));
    let to = bar.span.map_or(now, |span| reach(r, axis, span).1);
    let (before, after) = (now - r.x - gap, r.right() - to - gap);
    let (font, size) = (fonts().sans, TEXT_SECONDARY);
    let whole = text::shape(font, size, &bar.note);
    let base = r.y + r.h / 2.0 + size * z * 0.36;
    let room = before.max(after);
    let said = if whole.width <= room { whole } else { cut(font, size, &bar.note, room) };
    let x = if said.width <= before { now - gap - said.width } else { to + gap };
    c.draw_text(&said, x, base, p.muted);
}

fn cut(font: hyperpane::text::Font, size: f32, words: &str, room: f32) -> text::TextRun {
    let mut left: String = words.to_string();
    while left.pop().is_some() {
        let run = text::shape(font, size, &format!("{}…", left.trim_end()));
        // A few letters say nothing.
        if left.len() < 8 {
            break;
        }
        if run.width <= room {
            return run;
        }
    }
    text::shape(font, size, "")
}

fn dashed(c: &mut dyn Canvas, r: Rect, ink: Color, z: f32) {
    let (on, step, corner, half) = (5.0 * z, 9.0 * z, 6.0 * z, 0.5 * z);
    let mut x = r.x + corner + z;
    while x < r.right() - corner - z {
        let end = (x + on).min(r.right() - corner);
        c.line(x, r.y + half, end, r.y + half, ink, z);
        c.line(x, r.bottom() - half, end, r.bottom() - half, ink, z);
        x += step;
    }
    let mut y = r.y + corner + z;
    while y < r.bottom() - corner - z {
        let end = (y + on).min(r.bottom() - corner);
        c.line(r.x + half, y, r.x + half, end, ink, z);
        c.line(r.right() - half, y, r.right() - half, end, ink, z);
        y += step;
    }
    for (x, y, a, b) in [(r.x, r.y, 1.0, 1.0), (r.right(), r.y, -1.0, 1.0), (r.x, r.bottom(), 1.0, -1.0), (r.right(), r.bottom(), -1.0, -1.0)] {
        let mut path = hyperpane::canvas::Path::new();
        path.move_to(x + a * half, y + b * corner).quad_to(x + a * half, y + b * half, x + a * corner, y + b * half);
        c.stroke_path(&path, ink, z);
    }
}

/// How many of the machine's cores a job takes, as squares.
pub(super) fn core_squares(ui: &mut Ui, row: Id, taken: u32, all: u32, ink: Color) {
    let draw = move |c: &mut dyn Canvas, r: Rect| {
        let s = r.h;
        for i in 0..all {
            let x = r.x + i as f32 * s * 1.35;
            c.fill_round_rect(Rect::new(x, r.y, s, s), s * 0.28, if i < taken { ink } else { Color::WHITE.alpha(22) });
        }
    };
    let id = ui.custom(row, Rc::new(draw), Style::new().size(7.0 * 1.35 * all as f32, 7.0));
    ui.set_name(id, &format!("{taken} of {all} cores"));
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn at(minutes: i64) -> DateTime<Utc> {
        Local.with_ymd_and_hms(2026, 12, 24, 15, 46, 0).unwrap().with_timezone(&Utc) + Duration::minutes(minutes)
    }

    const R: Rect = Rect { x: 100.0, y: 0.0, w: 700.0, h: 40.0 };

    #[test]
    fn the_axis_is_as_long_as_what_it_shows_and_no_longer_than_it_can_be_read() {
        assert_eq!(Axis::holding(at(0), []).span(), (20, 15));
        assert_eq!(Axis::holding(at(0), [at(-3), at(12)]).span(), (20, 15));
        assert_eq!(Axis::holding(at(0), [at(-30), at(25)]).span(), (40, 30));
        assert_eq!(Axis::holding(at(0), [at(-900), at(900)]).span(), (90, 120));
    }

    #[test]
    fn times_stand_in_order_with_round_marks_that_do_not_crowd() {
        let axis = Axis::holding(at(0), []);
        assert_eq!((axis.x(R, at(-20)), axis.x(R, at(0)), axis.x(R, at(15))), (100.0, 500.0, 800.0));
        let said = |apart: f32| -> Vec<String> {
            axis.marks(R, apart).iter().map(|m| m.1.with_timezone(&Local).format("%H:%M").to_string()).collect()
        };
        assert_eq!(said(72.0), ["15:30", "15:35", "15:40", "15:45", "15:50", "15:55", "16:00"]);
        assert_eq!(said(150.0), ["15:30", "15:40", "15:50", "16:00"]);
    }

    /// How wide the badge with the time is, against the zoom.
    #[test]
    fn the_time_grows_with_the_zoom_once() {
        let badge = |z: f32| {
            crate::theme::set_zoom(z);
            text::set_text_scale(z);
            let axis = Rc::new(Axis::holding(at(0), []));
            let p = crate::theme::DARK;
            let mut ui = Ui::new(crate::theme::theme_for(&p));
            let row = ui.row(0, Style::new().size(700.0 * z, 40.0 * z));
            head(&mut ui, row, &axis, 40.0 * z, at(0), p);
            let (_, map) = hyperpane::skia::render_offscreen(&mut ui, (700.0 * z) as u32, (40.0 * z) as u32, 1.0);
            let y = (12.5 * z) as usize * map.width() as usize * 4;
            let line = &map.data()[y..y + map.width() as usize * 4];
            let lit = line.chunks(4).filter(|c| (c[0], c[1], c[2]) == (p.accent.r, p.accent.g, p.accent.b)).count();
            crate::theme::set_zoom(1.0);
            text::set_text_scale(1.0);
            lit as f32
        };
        let (one, more) = (badge(1.0), badge(1.5));
        assert!(one > 40.0 && (more / one - 1.5).abs() < 0.08, "{one} became {more}");
    }

    #[test]
    fn a_bar_reaches_now_while_it_runs_and_never_starts_in_the_past_while_it_waits() {
        let axis = Axis::holding(at(0), []);
        let now = 500.0;
        assert_eq!(reach(R, &axis, Span::Running { from: at(-5), end: Some(at(5)) }), (400.0, 600.0));
        assert_eq!(reach(R, &axis, Span::Running { from: at(-5), end: Some(at(-1)) }), (400.0, now), "longer than usual");
        assert_eq!(reach(R, &axis, Span::Running { from: at(-5), end: None }), (400.0, now));
        assert_eq!(reach(R, &axis, Span::Waiting { from: at(-2), end: Some(at(3)) }), (now, 600.0));
        assert_eq!(reach(R, &axis, Span::Waiting { from: at(5), end: None }), (600.0, 600.0 + UNKNOWN_W));
        assert_eq!(reach(R, &axis, Span::Ended { from: at(-5), to: at(-5), good: true }), (400.0, 404.0), "still seen");
    }

    #[test]
    fn every_project_has_its_own_colour_while_there_are_enough() {
        let some = inks(["Hearth", "lore", "hearth", "parrots"]);
        assert_eq!(some.len(), 3);
        let colours: std::collections::HashSet<_> = some.values().map(|c| (c.r, c.g, c.b)).collect();
        assert_eq!(colours.len(), 3);
        assert_eq!(inks((0..20).map(|_| "x").chain(["y"])).len(), 2);
        let names: Vec<String> = (0..20).map(|i| format!("project-{i}")).collect();
        assert_eq!(inks(names.iter().map(String::as_str)).len(), 20);
    }
}
