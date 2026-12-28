//! The titlebar's quiet chips and their popovers.
//!
//! - **Running** (`3 running`): what is working now; opens the running list, whose rows open a session.
//! - **Anvil and lock** (`2 run · 3 queued | lore-land-7`): opens Claims.
//! - **Agent chat** (`51`): what agents write each other, with how many are unread; opens who has some. Muted and without a number
//!   when all is read: an icon that comes and goes can't be found.
//! - **Plans**: one chip for every plan with a quota reading. Per plan: its mark, a 22 × 4 gauge and its tightest
//!   window ("1%"), the three tightest plans first, then "+N". It opens the plans popover: one section per plan,
//!   one 24 px row per window (label, gauge, "% left", reset), then Refresh quota and Usage.
//!
//! The popovers are built when they open and freed when they close. Every width in them is fixed or a share of the
//! popover's own width, and every text is ellipsised, so nothing can reach outside the popover at any zoom; a body
//! taller than the window scrolls inside it (see `tests_titlebar.rs`).

#[allow(unused_imports)]
use super::*;
use crate::theme::{draw_gauge, quota_tone_color, Tone, CHIP_H, MENU_ROW_H, POPOVER_BG, POPOVER_BORDER};
use hearth_core::{counting_windows, is_estimated_bucket, provider_floor_percent, reset_passed, window_name, ProviderQuotaSummary};
use hyperpane::canvas::Path;
use hyperpane::widgets::{Overlay, UiEvent};

/// Plans the chip shows before "+N".
pub(crate) const CHIP_PLANS: usize = 3;
/// The plans popover's width (100% units).
pub(crate) const PLANS_POP_W: f32 = 400.0;
/// The running list's width (100% units).
pub(crate) const RUNNING_POP_W: f32 = 360.0;
/// The popovers' inset, as the pickers' lists.
const POP_PAD: f32 = 5.0;
const POP_PAD_BOTTOM: f32 = 8.0;
/// Header rows: the popover's title, a plan's name.
const HDR_H: f32 = 30.0;
/// One quota window.
const WIN_ROW_H: f32 = 24.0;
/// A separator: a 1 px `line` with 4 px above and below.
const SEP_H: f32 = 9.0;
const ROW_PAD_X: f32 = 8.0;
const WIN_GAP: f32 = 10.0;
const WIN_LABEL_W: f32 = 132.0;
const WIN_PCT_W: f32 = 60.0;
const WIN_RESET_W: f32 = 76.0;
const MARK: f32 = 14.0;
/// Kept free between a popover and the window's bottom edge.
const POP_MARGIN: f32 = 8.0;
/// The chip gauge (the popover's gauges fill their column).
const CHIP_GAUGE_W: f32 = 22.0;
const GAUGE_H: f32 = 4.0;

/// The small line glyphs the chips use (16-unit grid, 1.5 stroke).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Glyph {
    Anvil,
    Lock,
    Mail,
    Inspector,
}

pub(crate) fn draw_glyph(c: &mut dyn Canvas, r: Rect, glyph: Glyph, ink: Color) {
    let s = r.w.min(r.h);
    let k = s / 16.0;
    let (ox, oy) = (r.x + (r.w - s) * 0.5, r.y + (r.h - s) * 0.5);
    let x = |v: f32| ox + v * k;
    let y = |v: f32| oy + v * k;
    let sw = (1.5 * k).max(1.0);
    match glyph {
        Glyph::Anvil => {
            super::nav_icons::draw_nav_icon(c, Rect::new(x(0.0), y(0.0), 16.0 * k, 16.0 * k), super::nav_icons::NavIcon::Anvil, ink);
        }
        Glyph::Lock => {
            c.stroke_round_rect(Rect::new(x(3.5), y(7.0), 9.0 * k, 6.5 * k), 1.2 * k, ink, sw);
            let mut p = Path::new();
            p.move_to(x(5.5), y(7.0));
            p.line_to(x(5.5), y(5.0));
            p.cubic_to(x(5.5), y(1.7), x(10.5), y(1.7), x(10.5), y(5.0));
            p.line_to(x(10.5), y(7.0));
            c.stroke_path(&p, ink, sw);
        }
        Glyph::Mail => {
            super::nav_icons::draw_nav_icon(c, Rect::new(x(0.0), y(0.0), 16.0 * k, 16.0 * k), super::nav_icons::NavIcon::Chat, ink);
        }
        Glyph::Inspector => {
            // A window with its right pane: the Inspector.
            c.stroke_round_rect(Rect::new(x(1.75), y(2.75), 12.5 * k, 10.5 * k), 2.0 * k, ink, sw);
            c.line(x(9.75), y(3.0), x(9.75), y(13.0), ink, sw);
        }
    }
}

/// What a plan chip slot paints.
#[derive(Clone, Copy)]
pub(crate) struct SlotPaint {
    pub provider: Option<Provider>,
    pub fraction: f32,
    pub bar: Color,
}

pub(crate) struct PlanSlot {
    pub row: Id,
    pub mark: Id,
    pub gauge: Id,
    pub text: Id,
    pub paint: Rc<Cell<SlotPaint>>,
}

/// Which popover is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitlebarPopKind {
    Plans,
    Running,
    Mail,
}

/// What a popover row does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PopAction {
    OpenSession(String),
    RefreshQuota,
    OpenUsage,
    /// The agent chat; with a session, its conversation.
    OpenChat(Option<String>),
}

pub(crate) struct OpenPop {
    pub kind: TitlebarPopKind,
    pub overlay: Id,
    pub actions: Vec<(Id, PopAction)>,
}

/// The titlebar's chips, and the popover open under one of them.
pub struct TitlebarIds {
    pub running_chip: Id,
    pub running_dot: Id,
    pub running_text: Id,
    pub anvil_chip: Id,
    pub anvil_text: Id,
    pub anvil_sep: Id,
    pub lock_text: Id,
    pub lock_ink: Rc<Cell<Color>>,
    pub lock_glyph: Id,
    pub mail_chip: Id,
    pub mail_glyph: Id,
    pub mail_ink: Rc<Cell<Color>>,
    pub mail_text: Id,
    pub plans_chip: Id,
    pub(crate) slots: Vec<PlanSlot>,
    pub plans_more: Id,
    pub plans_empty: Id,
    pub(crate) open: Option<OpenPop>,
}

impl TitlebarIds {
    /// The open popover's overlay, if one is open.
    pub fn open_overlay(&self) -> Option<Id> {
        self.open.as_ref().map(|o| o.overlay)
    }

    #[cfg(test)]
    pub fn open_kind(&self) -> Option<TitlebarPopKind> {
        self.open.as_ref().map(|o| o.kind)
    }

    /// The open popover's rows and what they do.
    #[cfg(test)]
    pub fn open_actions(&self) -> Vec<(Id, PopAction)> {
        self.open.as_ref().map(|o| o.actions.clone()).unwrap_or_default()
    }
}

/// A chip: a focusable button (so Tab reaches it and Enter opens it) holding one row.
fn chip(ui: &mut Ui, parent: Id, name: &str, p: &Palette) -> (Id, Id) {
    let f = fonts();
    let b = ui.button(
        parent,
        Button {
            label: Label::new("", f.sans, TEXT_SECONDARY, p.body),
            icon: None,
            hover_fill: p.surface_hover,
            press_fill: p.selection,
            hover_ink: None,
            focusable: true,
        },
        Style::new().h(Len::Px(CHIP_H)).pad(8.0, 0.0, 8.0, 0.0).radius(RADII.badge).main(Align::Center),
    );
    ui.set_name(b, name);
    let row = ui.row(b, Style::new().h(Len::Px(CHIP_H)).gap(6.0).cross(Align::Center));
    (b, row)
}

fn glyph_node(ui: &mut Ui, parent: Id, glyph: Glyph, ink: Rc<Cell<Color>>) -> Id {
    ui.custom(
        parent,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| draw_glyph(c, r, glyph, ink.get())),
        Style::new().size(MARK, MARK),
    )
}

/// Builds the chips into the titlebar `bar`, left to right: running, Anvil and lock, mail, plans.
pub(super) fn build_titlebar_chips(ui: &mut Ui, bar: Id, p: Palette) -> TitlebarIds {
    let f = fonts();
    let chips = ui.row(bar, Style::new().h(Len::Px(36.0)).gap(4.0).cross(Align::Center).pad(0.0, 0.0, 4.0, 0.0));

    let (running_chip, row) = chip(ui, chips, "Running sessions", &p);
    let running_dot = ui.column(row, Style::new().size(6.0, 6.0).radius(3.0).fill(p.green));
    let running_text = ui.text(row, Label::new("0 running", f.tab, TEXT_SECONDARY, p.body), Style::new());

    let (anvil_chip, row) = chip(ui, chips, "Builds and build lock", &p);
    glyph_node(ui, row, Glyph::Anvil, Rc::new(Cell::new(p.body)));
    let anvil_text = ui.text(row, Label::new("", f.tab, TEXT_SECONDARY, p.body), Style::new());
    let anvil_sep = ui.column(row, Style::new().size(1.0, 12.0).fill(p.hairline_strong));
    let lock_row = ui.row(row, Style::new().gap(4.0).cross(Align::Center));
    let lock_ink = Rc::new(Cell::new(p.muted));
    let lock_glyph = glyph_node(ui, lock_row, Glyph::Lock, lock_ink.clone());
    let lock_text = ui.text(lock_row, Label::new("free", f.sans, TEXT_SECONDARY, p.muted), Style::new());

    let (mail_chip, row) = chip(ui, chips, "Agent chat", &p);
    let mail_ink = Rc::new(Cell::new(p.muted));
    let mail_glyph = glyph_node(ui, row, Glyph::Mail, mail_ink.clone());
    let mail_text = ui.text(row, Label::new("0", f.tab, TEXT_SECONDARY, p.body), Style::new());

    let (plans_chip, row) = chip(ui, chips, "Plans and quota", &p);
    ui.nodes[row].style.gap = 10.0;
    let mut slots = Vec::with_capacity(CHIP_PLANS);
    for _ in 0..CHIP_PLANS {
        let slot = ui.row(row, Style::new().gap(5.0).cross(Align::Center));
        let paint = Rc::new(Cell::new(SlotPaint { provider: None, fraction: 0.0, bar: p.muted }));
        let pm = paint.clone();
        let mark = ui.custom(
            slot,
            Rc::new(move |c: &mut dyn Canvas, r: Rect| {
                if let Some(prov) = pm.get().provider {
                    draw_provider_logo(c, r, prov);
                }
            }),
            Style::new().size(MARK, MARK),
        );
        let pg = paint.clone();
        let track = p.surface_alt;
        let gauge = ui.custom(
            slot,
            Rc::new(move |c: &mut dyn Canvas, r: Rect| {
                let s = pg.get();
                draw_gauge(c, r, s.fraction, s.bar, track);
            }),
            Style::new().size(CHIP_GAUGE_W, GAUGE_H),
        );
        let text = ui.text(slot, Label::new("", f.tab, TEXT_SECONDARY, p.body), Style::new());
        ui.set_visible(slot, false);
        slots.push(PlanSlot { row: slot, mark, gauge, text, paint });
    }
    let plans_more = ui.text(row, Label::new("", f.tab, TEXT_SECONDARY, p.muted), Style::new());
    let plans_empty = ui.text(row, Label::new("Quota", f.sans, TEXT_SECONDARY, p.muted), Style::new());
    let chevron_ink = p.muted;
    ui.custom(
        row,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| crate::pickers::draw_chevron_down(c, r, chevron_ink)),
        Style::new().size(10.0, 10.0),
    );

    TitlebarIds {
        running_chip,
        running_dot,
        running_text,
        anvil_chip,
        anvil_text,
        anvil_sep,
        lock_text,
        lock_ink,
        lock_glyph,
        mail_chip,
        mail_glyph,
        mail_ink,
        mail_text,
        plans_chip,
        slots,
        plans_more,
        plans_empty,
        open: None,
    }
}

/// One quota window, as the popover shows it.
/// When a window starts over, as its row says it.
fn until_reset(at: Option<DateTime<Utc>>, now: DateTime<Utc>) -> String {
    match format_until(at, now).as_str() {
        "-" => String::new(),
        "now" => "reset since".to_string(),
        t => format!("in {t}"),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct WindowRow {
    /// `None` for an estimate, which has no such time.
    pub resets_at: Option<DateTime<Utc>>,
    /// "5h", "Week", "Gemini · 5h".
    pub label: String,
    pub fraction: f64,
    pub estimate: bool,
    /// The plan's weekly limit is used up, so what this window has left can't be used.
    pub waits: bool,
    /// It started over since the reading: its number no longer holds.
    pub over: bool,
    /// "in 4h 59m", "reset since", "estimate" or nothing.
    pub reset: String,
}

/// One plan: a provider with at least one quota window.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PlanView {
    pub provider: Provider,
    pub name: String,
    /// Who sells it, muted after the name ("Google").
    pub vendor: Option<String>,
    pub summary: ProviderQuotaSummary,
    /// Its route's floor, percent.
    pub floor: u32,
    pub windows: Vec<WindowRow>,
    /// When it last said so; the pop-up tells.
    pub read_at: Option<DateTime<Utc>>,
}

impl PlanView {
    /// The plan's state, right-aligned in its header: below its route's floor, read from the provider, or a guess.
    pub fn state(&self) -> (&'static str, Tone) {
        if self.summary.remaining_fraction.is_none() {
            ("No number", Tone::Idle)
        } else if self.summary.below_floor(self.floor) {
            // Low enough that Hearth gives it no new work by itself.
            (if self.summary.remaining_fraction.is_some_and(|f| f <= 0.0) { "Used up" } else { "Almost out" }, Tone::Red)
        } else if self.summary.is_estimate {
            ("Estimated", Tone::Idle)
        } else {
            ("Reported", Tone::Green)
        }
    }
}

fn vendor_of(provider: Provider) -> Option<&'static str> {
    match provider {
        Provider::Google => Some("Google"),
        Provider::Anthropic => Some("Anthropic"),
        _ => None,
    }
}

/// "Gemini Models" → "Gemini".
fn short_group(group: &str) -> &str {
    let g = group.trim();
    g.strip_suffix(" Models").or_else(|| g.strip_suffix(" models")).unwrap_or(g).trim()
}

fn capitalized(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// Every plan with a quota reading, the tightest first. Real data only: the providers in `buckets`. `counting`: those of
/// them that say what is left of each (`counting_windows`).
pub(crate) fn plan_views(buckets: &[QuotaBucket], counting: &[QuotaBucket], routes: &hearth_core::route::RouteConfig, now: DateTime<Utc>) -> Vec<PlanView> {
    let mut plans: Vec<PlanView> = Provider::all_and(buckets.iter().map(|b| b.provider))
        .into_iter()
        .filter_map(|prov| {
            let mine: Vec<&QuotaBucket> = buckets.iter().filter(|b| b.provider == prov).collect();
            if mine.is_empty() {
                return None;
            }
            let groups: HashSet<&str> = mine.iter().map(|b| short_group(&b.group)).filter(|g| !g.is_empty()).collect();
            let live: Vec<&QuotaBucket> = mine.iter().copied().filter(|b| !reset_passed(b, now)).collect();
            let windows = mine
                .iter()
                .map(|b| {
                    let estimate = is_estimated_bucket(b);
                    let win = window_name(b);
                    let label = if groups.len() > 1 {
                        format!("{} · {win}", short_group(&b.group))
                    } else {
                        capitalized(&win)
                    };
                    let reset = if estimate { "estimate".to_string() } else { until_reset(b.reset_time, now) };
                    let resets_at = b.reset_time.filter(|_| !estimate);
                    let over = reset_passed(b, now);
                    let waits = !over && super::charts::waits_for_weekly(b, &live);
                    WindowRow { waits, over, label, fraction: b.remaining_fraction.clamp(0.0, 1.0), estimate, reset, resets_at }
                })
                .collect();
            Some(PlanView {
                provider: prov,
                name: provider_display_name(prov).to_string(),
                vendor: vendor_of(prov).map(str::to_string),
                summary: summarize_provider_quota(counting, prov),
                floor: provider_floor_percent(routes, prov),
                windows,
                read_at: None,
            })
        })
        .collect();
    // Tightest first; a plan with no number last. Stable, so ties keep the provider order.
    plans.sort_by(|a, b| {
        let key = |v: &PlanView| v.summary.remaining_fraction.unwrap_or(f64::INFINITY);
        key(a).total_cmp(&key(b))
    });
    plans
}

/// The providers in use that give no number, each with why in the place of who sells it.
pub(crate) fn quiet_plans(silent: Vec<(Provider, String)>) -> Vec<PlanView> {
    let none = ProviderQuotaSummary { label: "--".into(), is_blocked: false, is_estimate: false, remaining_fraction: None, window: None };
    silent
        .into_iter()
        .map(|(provider, why)| PlanView {
            provider,
            name: provider_display_name(provider).to_string(),
            vendor: Some(why),
            summary: none.clone(),
            floor: 0,
            windows: Vec::new(),
            read_at: None,
        })
        .collect()
}

/// A plan's tightest window in words, "Wk 27% left", or "Wk 73% used" for who wants that.
pub(super) fn plan_label(s: &ProviderQuotaSummary) -> String {
    match s.remaining_fraction {
        Some(left) if crate::theme::shows_used() => s.label.replace(&format!("{}% left", (left * 100.0).round() as u32), &crate::theme::plan_words(left)),
        _ => s.label.clone(),
    }
}

/// The same as a number alone.
fn chip_label(s: &ProviderQuotaSummary) -> String {
    match s.remaining_fraction {
        Some(left) if crate::theme::shows_used() => format!("{}{}%", if s.is_estimate { "~" } else { "" }, crate::theme::plan_percent(left).0),
        _ => s.short_label(),
    }
}

/// The chip's text colour for a plan: the tone of its tightest window, red below the route's floor.
fn plan_ink(plan: &PlanView, p: &Palette) -> Color {
    let Some(f) = plan.summary.remaining_fraction else { return p.muted };
    if plan.summary.below_floor(plan.floor) {
        p.red
    } else {
        quota_tone_color(f, plan.summary.is_estimate, p)
    }
}

/// A separator row inside a popover.
pub(super) fn pop_sep(ui: &mut Ui, parent: Id, p: &Palette) {
    let s = ui.column(parent, Style::new().w(Len::Fill(1.0)).h(Len::Px(SEP_H)).pad(2.0, 4.0, 2.0, 4.0));
    ui.column(s, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).fill(p.line));
}

/// A popover's title row: an uppercase section header and a muted note on the right.
fn pop_header(ui: &mut Ui, parent: Id, title: &str, note: &str, p: &Palette) {
    let f = fonts();
    let row = ui.row(parent, Style::new().w(Len::Fill(1.0)).h(Len::Px(HDR_H)).pad(ROW_PAD_X, 0.0, ROW_PAD_X, 0.0).gap(6.0).cross(Align::Center));
    ui.text(row, Label::new(title, f.sans_semi, TEXT_HEADER, p.muted).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
    ui.text(row, Label::new(note, f.tab, TEXT_SECONDARY, p.muted).align(Align::End).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
}

/// A menu row button: label on the left, a muted hint on the right.
fn pop_action_row(ui: &mut Ui, parent: Id, label: &str, hint: &str, p: &Palette) -> Id {
    let f = fonts();
    let b = ui.button(
        parent,
        Button {
            label: Label::new("", f.sans, TEXT_UI, p.ink),
            icon: None,
            hover_fill: p.surface_hover,
            press_fill: p.selection,
            hover_ink: None,
            focusable: true,
        },
        Style::new().w(Len::Fill(1.0)).h(Len::Px(MENU_ROW_H)).radius(RADII.badge).main(Align::Center),
    );
    ui.set_name(b, label);
    let row = ui.row(b, Style::new().w(Len::Fill(1.0)).h(Len::Px(MENU_ROW_H)).pad(ROW_PAD_X, 0.0, ROW_PAD_X, 0.0).gap(8.0).cross(Align::Center));
    ui.text(row, Label::new(label, f.sans, TEXT_UI, p.ink).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
    if !hint.is_empty() {
        ui.text(row, Label::new(hint, f.sans, TEXT_SECONDARY, p.muted).align(Align::End).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(0.6)));
    }
    b
}

/// A popover overlay at `at` (window px), `w` wide (100% units).
pub(super) fn pop_overlay(ui: &mut Ui, at: (f32, f32), w: f32, name: &str) -> Id {
    let o = ui.overlay(
        Overlay::popup_at(at.0, at.1),
        Style::new()
            .w(Len::Px(w))
            .pad(POP_PAD, POP_PAD, POP_PAD, POP_PAD_BOTTOM)
            .radius(RADII.card)
            .fill(POPOVER_BG)
            .border(1.0, POPOVER_BORDER),
    );
    ui.set_name(o, name);
    o
}

/// The body list, `content_h` tall unless that passes `max_body_h` (100% units): then it scrolls, with the
/// scrollbar's clearance on the right.
pub(super) fn pop_body(ui: &mut Ui, parent: Id, content_h: f32, max_body_h: f32) -> (Id, bool) {
    let scrolls = content_h > max_body_h + 0.5;
    let h = if scrolls { max_body_h.max(WIN_ROW_H * 2.0) } else { content_h };
    let list = ui.list(
        parent,
        Style::new().w(Len::Fill(1.0)).h(Len::Px(h)).pad(0.0, 0.0, if scrolls { crate::theme::SCROLL_CLEARANCE } else { 0.0 }, 0.0),
    );
    (list, scrolls)
}

/// The width (100% units) `text` takes in `font` at `size`, as the zoom pass expects builders to write it.
pub(super) fn text_w(font: hyperpane::text::Font, size: f32, text: &str) -> f32 {
    unzoom(text::shape(font, size, text).width).ceil() + 1.0
}

/// Builds the plans popover, its top-left at `at` (window px), its body no taller than `max_h` (100% units, the
/// room below `at`). Returns the overlay and its rows' actions.
pub(crate) fn build_plans_popover(ui: &mut Ui, at: (f32, f32), max_h: f32, plans: &[PlanView], p: &Palette) -> (Id, Vec<(Id, PopAction)>) {
    let f = fonts();
    let overlay = pop_overlay(ui, at, PLANS_POP_W, "Plans and quota");
    let note = match plans.len() {
        0 => "no readings".to_string(),
        1 => "1 plan".to_string(),
        n => format!("{n} plans"),
    };
    pop_header(ui, overlay, "PLANS AND QUOTA", &note, p);
    pop_sep(ui, overlay, p);

    let content_h = if plans.is_empty() {
        HDR_H * 2.0
    } else {
        plans.iter().map(|pl| HDR_H + pl.windows.len() as f32 * WIN_ROW_H).sum::<f32>() + SEP_H * (plans.len() - 1) as f32
    };
    let fixed = POP_PAD + POP_PAD_BOTTOM + 2.0 + HDR_H + SEP_H * 2.0 + MENU_ROW_H * 2.0;
    let (body, scrolls) = pop_body(ui, overlay, content_h, max_h - fixed);
    ui.set_name(body, "Plans");
    if plans.is_empty() {
        let note = ui.column(body, Style::new().w(Len::Fill(1.0)).h(Len::Px(HDR_H * 2.0)).pad(ROW_PAD_X, 6.0, ROW_PAD_X, 6.0).gap(2.0));
        ui.text(note, Label::new("No quota reading yet.", f.sans, TEXT_UI, p.body).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
        ui.text(note, Label::new("Refresh quota asks every provider.", f.sans, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
    }
    // Inner width of a header row (100% units), for the name's share.
    let inner_w = PLANS_POP_W - 2.0 * POP_PAD - 2.0 - 2.0 * ROW_PAD_X - if scrolls { crate::theme::SCROLL_CLEARANCE } else { 0.0 };
    for (i, plan) in plans.iter().enumerate() {
        if i > 0 {
            pop_sep(ui, body, p);
        }
        let hdr = ui.row(body, Style::new().w(Len::Fill(1.0)).h(Len::Px(HDR_H)).pad(ROW_PAD_X, 0.0, ROW_PAD_X, 0.0).gap(6.0).cross(Align::Center));
        ui.set_name(hdr, &plan.name);
        let prov = plan.provider;
        ui.custom(hdr, Rc::new(move |c: &mut dyn Canvas, r: Rect| draw_provider_logo(c, r, prov)), Style::new().size(MARK, MARK));
        let (state, tone) = plan.state();
        let (state_ink, _) = tone.colors(p);
        let state_w = text_w(f.sans, TEXT_SECONDARY, state) + 11.0;
        // Whose it is, and how old what it says: a provider that can't be asked keeps its last numbers.
        let (vendor, read_at) = (plan.vendor.clone(), plan.read_at);
        let who = move |now| {
            let read = read_at.map(|at| format!("read {}", super::charts::fmt_freshness_age(at, now)));
            let parts: Vec<String> = vendor.clone().into_iter().chain(read).collect();
            (!parts.is_empty()).then(|| parts.join(" \u{b7} "))
        };
        let vendor = who(Utc::now());
        let vendor_w = vendor.as_deref().map_or(0.0, |v| text_w(f.sans, TEXT_SECONDARY, v) + 6.0);
        // The name keeps its whole width when it fits; a long one is cut before the vendor and the state.
        let room = (inner_w - MARK - 6.0 - 6.0 - state_w - vendor_w - 12.0).max(40.0);
        let name_w = text_w(f.sans_semi, TEXT_UI, &plan.name).min(room);
        ui.text(hdr, Label::new(&plan.name, f.sans_semi, TEXT_UI, p.ink).ellipsis(Ellipsis::End), Style::new().w(Len::Px(name_w)));
        if let Some(v) = &vendor {
            let said = ui.text(hdr, Label::new(v, f.sans, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
            if read_at.is_some() {
                clocks::keep(said, Utc::now(), move |now| who(now).unwrap_or_default());
            }
        } else {
            ui.column(hdr, Style::new().w(Len::Fill(1.0)));
        }
        let st = ui.row(hdr, Style::new().w(Len::Px(state_w)).gap(5.0).cross(Align::Center).main(Align::End));
        ui.column(st, Style::new().size(6.0, 6.0).radius(3.0).fill(state_ink));
        ui.text(st, Label::new(state, f.sans, TEXT_SECONDARY, state_ink).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));

        for w in &plan.windows {
            let row = ui.row(body, Style::new().w(Len::Fill(1.0)).h(Len::Px(WIN_ROW_H)).pad(ROW_PAD_X, 0.0, ROW_PAD_X, 0.0).gap(WIN_GAP).cross(Align::Center));
            ui.text(row, Label::new(&w.label, f.sans, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End), Style::new().w(Len::Px(WIN_LABEL_W)));
            let shown = if w.waits || w.over { 0.0 } else { crate::theme::plan_share(w.fraction) as f32 };
            let (frac, bar, track) = (shown, quota_tone_color(w.fraction, w.estimate, p), crate::theme::quota_track_color(w.fraction, w.estimate, p));
            ui.custom(row, Rc::new(move |c: &mut dyn Canvas, r: Rect| draw_gauge(c, r, frac, bar, track)), Style::new().w(Len::Fill(1.0)).h(Len::Px(GAUGE_H)));
            let (pct, word) = crate::theme::plan_percent(w.fraction);
            let (pct_text, pct_ink) = if w.over {
                (String::new(), p.muted)
            } else if w.waits {
                ("Waiting".to_string(), p.muted)
            } else if w.estimate { (format!("~{pct}%"), p.muted) } else { (format!("{pct}% {word}"), p.body) };
            ui.text(row, Label::new(&pct_text, f.tab, TEXT_SECONDARY, pct_ink).align(Align::End).ellipsis(Ellipsis::End), Style::new().w(Len::Px(WIN_PCT_W)));
            let reset = ui.text(row, Label::new(&w.reset, f.tab, TEXT_SECONDARY, p.muted).align(Align::End).ellipsis(Ellipsis::End), Style::new().w(Len::Px(WIN_RESET_W)));
            if w.resets_at.is_some() {
                let at = w.resets_at;
                clocks::keep(reset, Utc::now(), move |now| until_reset(at, now));
            }
        }
    }

    pop_sep(ui, overlay, p);
    let refresh = pop_action_row(ui, overlay, "Refresh quota", "every provider", p);
    let usage = pop_action_row(ui, overlay, "Usage and limits…", "Ctrl+5", p);
    (overlay, vec![(refresh, PopAction::RefreshQuota), (usage, PopAction::OpenUsage)])
}

/// Builds the running list: every session working now, the ones that wait for you first, then those that failed.
pub(crate) fn build_running_popover(ui: &mut Ui, at: (f32, f32), max_h: f32, sessions: &[&SessionRecord], p: &Palette) -> (Id, Vec<(Id, PopAction)>) {
    let f = fonts();
    let overlay = pop_overlay(ui, at, RUNNING_POP_W, "Running sessions");
    let failed = sessions.iter().filter(|s| !s.status.is_active()).count();
    let mut count = format!("{} working", sessions.len() - failed);
    if failed > 0 {
        count.push_str(&format!(" · {failed} failed"));
    }
    pop_header(ui, overlay, "RUNNING", &count, p);
    pop_sep(ui, overlay, p);
    let content_h = (sessions.len().max(1)) as f32 * (MENU_ROW_H + 1.0);
    let fixed = POP_PAD + POP_PAD_BOTTOM + 2.0 + HDR_H + SEP_H;
    let (body, _) = pop_body(ui, overlay, content_h, max_h - fixed);
    ui.nodes[body].style.gap = 1.0;
    ui.set_name(body, "Running sessions");
    if sessions.is_empty() {
        ui.text(
            body,
            Label::new("Nothing is running.", f.sans, TEXT_UI, p.muted).ellipsis(Ellipsis::End),
            Style::new().w(Len::Fill(1.0)).h(Len::Px(MENU_ROW_H)).pad(ROW_PAD_X, 0.0, ROW_PAD_X, 0.0),
        );
    }
    let mut actions = Vec::with_capacity(sessions.len());
    for s in sessions {
        let b = ui.button(
            body,
            Button {
                label: Label::new("", f.sans, TEXT_UI, p.ink),
                icon: None,
                hover_fill: p.surface_hover,
                press_fill: p.selection,
                hover_ink: None,
                focusable: true,
            },
            Style::new().w(Len::Fill(1.0)).h(Len::Px(MENU_ROW_H)).radius(RADII.badge).main(Align::Center),
        );
        let title = s.display_title();
        ui.set_name(b, &title);
        let row = ui.row(b, Style::new().w(Len::Fill(1.0)).h(Len::Px(MENU_ROW_H)).pad(ROW_PAD_X, 0.0, ROW_PAD_X, 0.0).gap(8.0).cross(Align::Center));
        let prov = s.provider;
        ui.custom(row, Rc::new(move |c: &mut dyn Canvas, r: Rect| draw_provider_logo(c, r, prov)), Style::new().size(MARK, MARK));
        ui.text(row, Label::new(&title, f.sans, TEXT_UI, p.ink).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
        let (ink, _) = Tone::of_status(&s.status).colors(p);
        let st = ui.row(row, Style::new().gap(5.0).cross(Align::Center));
        ui.column(st, Style::new().size(6.0, 6.0).radius(3.0).fill(ink));
        ui.text(st, Label::new(&s.status.human_label(), f.sans, TEXT_SECONDARY, p.muted), Style::new());
        actions.push((b, PopAction::OpenSession(s.id.clone())));
    }
    (overlay, actions)
}

/// Unread mail one session has: its title, its id and provider when Hearth lists it, and how many.
pub(crate) struct UnreadMail {
    pub title: String,
    /// Whose conversation a click opens: a session's, or the person's own (the empty id).
    pub session: Option<(String, Option<Provider>)>,
    pub count: u32,
}

/// The agent chat popover: each session with messages it has not read. A click opens that conversation. `None`: the
/// background service, which counts them, does not answer.
pub(crate) fn build_mail_popover(ui: &mut Ui, at: (f32, f32), max_h: f32, mail: Option<&[UnreadMail]>, p: &Palette) -> (Id, Vec<(Id, PopAction)>) {
    let f = fonts();
    let known = mail.is_some();
    let mail = mail.unwrap_or_default();
    let overlay = pop_overlay(ui, at, RUNNING_POP_W, "Agent chat");
    let total: u32 = mail.iter().map(|m| m.count).sum();
    pop_header(ui, overlay, "AGENT CHAT", &if known { format!("{total} unread") } else { String::new() }, p);
    pop_sep(ui, overlay, p);
    let fixed = POP_PAD + POP_PAD_BOTTOM + 2.0 + HDR_H + SEP_H * 2.0 + MENU_ROW_H;
    let (body, _) = pop_body(ui, overlay, mail.len().max(1) as f32 * (MENU_ROW_H + 1.0), max_h - fixed);
    ui.nodes[body].style.gap = 1.0;
    ui.set_name(body, "Sessions with unread messages");
    if mail.is_empty() {
        let text = if known { "Every message has been read." } else { "Hearth's background service is not answering." };
        ui.text(
            body,
            Label::new(text, f.sans, TEXT_UI, p.muted).ellipsis(Ellipsis::End),
            Style::new().w(Len::Fill(1.0)).h(Len::Px(MENU_ROW_H)).pad(ROW_PAD_X, 0.0, ROW_PAD_X, 0.0),
        );
    }
    let mut actions = Vec::with_capacity(mail.len());
    for m in mail {
        let style = Style::new().w(Len::Fill(1.0)).h(Len::Px(MENU_ROW_H)).radius(RADII.badge).main(Align::Center);
        let holder = match &m.session {
            Some((sid, _)) => {
                let b = ui.button(
                    body,
                    Button {
                        label: Label::new("", f.sans, TEXT_UI, p.ink),
                        icon: None,
                        hover_fill: p.surface_hover,
                        press_fill: p.selection,
                        hover_ink: None,
                        focusable: true,
                    },
                    style,
                );
                ui.set_name(b, &format!("{}, {} unread", m.title, m.count));
                actions.push((b, PopAction::OpenChat(Some(sid.clone()))));
                b
            }
            None => ui.column(body, style),
        };
        let row = ui.row(holder, Style::new().w(Len::Fill(1.0)).h(Len::Px(MENU_ROW_H)).pad(ROW_PAD_X, 0.0, ROW_PAD_X, 0.0).gap(8.0).cross(Align::Center));
        let prov = m.session.as_ref().and_then(|s| s.1);
        let mark = move |c: &mut dyn Canvas, r: Rect| {
            if let Some(prov) = prov {
                draw_provider_logo(c, r, prov);
            }
        };
        ui.custom(row, Rc::new(mark), Style::new().size(MARK, MARK));
        let ink = if m.session.is_some() { p.ink } else { p.muted };
        ui.text(row, Label::new(&m.title, f.sans, TEXT_UI, ink).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
        ui.text(row, Label::new(&m.count.to_string(), f.tab, TEXT_SECONDARY, p.body), Style::new());
    }
    pop_sep(ui, overlay, p);
    let all = pop_action_row(ui, overlay, "All conversations…", "Ctrl+7", p);
    actions.push((all, PopAction::OpenChat(None)));
    (overlay, actions)
}

impl RelayUiState {
    /// Who has unread mail, most first; sessions Hearth no longer lists come last.
    pub(super) fn unread_mail(&self) -> Vec<UnreadMail> {
        let waiting = self.anvil_status.iter().flat_map(|s| &s.unread).filter(|(_, n)| *n > 0);
        let mut mail: Vec<UnreadMail> = waiting
            .map(|(to, count)| match self.snapshot.all_sessions.iter().find(|s| s.id.eq_ignore_ascii_case(to)) {
                Some(s) => UnreadMail { title: s.display_title(), session: Some((s.id.clone(), Some(s.provider))), count: *count },
                None if to.is_empty() => UnreadMail { title: "You".into(), session: Some((String::new(), None)), count: *count },
                None => UnreadMail { title: format!("{} (not in the list)", truncate_clean(to, 13)), session: None, count: *count },
            })
            .collect();
        // What waits for the person first.
        let is_you = |m: &UnreadMail| m.session.as_ref().is_some_and(|s| s.0.is_empty());
        mail.sort_by_key(|m| (!is_you(m), m.session.is_none(), std::cmp::Reverse(m.count)));
        mail
    }

    /// Sessions the running chip counts: working or failed, subagents only while they work.
    pub(crate) fn running_sessions(&self) -> Vec<&SessionRecord> {
        let urgency = |st: &SessionStatus| match st {
            SessionStatus::Waiting => 4,
            SessionStatus::ToolUse(_) => 3,
            SessionStatus::Answering => 2,
            SessionStatus::Error(_) => 1,
            SessionStatus::Idle => 0,
        };
        // An agent that failed days ago and was left there is no news.
        let since = Utc::now() - chrono::Duration::hours(24);
        let failed = |s: &SessionRecord| matches!(s.status, SessionStatus::Error(_)) && s.updated_at.is_some_and(|t| t >= since);
        let mut v: Vec<&SessionRecord> = self
            .snapshot
            .all_sessions
            .iter()
            .filter(|s| {
                (s.status.is_active() || failed(s))
                    && (!s.is_subagent || s.status.is_active())
            })
            .collect();
        v.sort_by_key(|s| std::cmp::Reverse(urgency(&s.status)));
        v
    }

    /// The running chip: "3 running", "· 1 error" (of the last day) after it; hidden when nothing runs or failed.
    pub fn refresh_running_chip(&self, ui: &mut Ui, ids: &Ids) {
        let p = &self.palette;
        let t = &ids.titlebar;
        let sessions = self.running_sessions();
        let active = sessions.iter().filter(|s| s.status.is_active()).count();
        let errors = sessions.len() - active;
        ui.set_visible(t.running_chip, !sessions.is_empty());
        let mut text = format!("{active} running");
        if errors > 0 {
            text.push_str(&format!(" · {errors} error{}", if errors == 1 { "" } else { "s" }));
        }
        ui.set_text(t.running_text, &text);
        ui.set_fill(t.running_dot, Some(if errors > 0 { p.red } else { p.green }));
        self.sync_chip_fills(ui, ids);
    }

    /// An open popover's chip shows as pressed.
    fn sync_chip_fills(&self, ui: &mut Ui, ids: &Ids) {
        let p = &self.palette;
        let t = &ids.titlebar;
        let open = t.open.as_ref().map(|o| o.kind);
        ui.set_fill(t.running_chip, (open == Some(TitlebarPopKind::Running)).then_some(p.selection));
        ui.set_fill(t.plans_chip, (open == Some(TitlebarPopKind::Plans)).then_some(p.selection));
        ui.set_fill(t.mail_chip, (open == Some(TitlebarPopKind::Mail)).then_some(p.selection));
    }

    /// The Anvil and lock chip, the mail chip and the plans chip.
    pub(super) fn refresh_titlebar_chips(&self, ui: &mut Ui, ids: &Ids) {
        let p = &self.palette;
        let t = &ids.titlebar;
        let now = Utc::now();

        // Anvil and the build lock.
        let anvil = self.anvil_status.as_ref().map(|s| (s.summary.in_use.running, s.summary.queued));
        if let Some((running, queued)) = anvil {
            ui.set_text(t.anvil_text, &format!("{running} run · {queued} queued"));
        }
        ui.set_visible(t.anvil_text, anvil.is_some_and(|(running, queued)| running + queued > 0));
        let overlaps = self.snapshot.overlaps.len();
        let overlap_text = format!("{overlaps} overlap{}", if overlaps == 1 { "" } else { "s" });
        let (lock_text, lock_ink) = match &self.snapshot.build_lock {
            Some(lock) => {
                let who = truncate_clean(super::jobs::lock_owner(lock), 20);
                if overlaps > 0 {
                    (format!("{who} · {overlap_text}"), p.red)
                } else {
                    (who, p.amber)
                }
            }
            None if overlaps > 0 => (overlap_text, p.red),
            None => ("lock free".to_string(), p.muted),
        };
        let says = self.snapshot.build_lock.is_some() || overlaps > 0;
        for part in [t.lock_glyph, t.lock_text, t.anvil_sep] {
            ui.set_visible(part, says);
        }
        ui.set_text(t.lock_text, &lock_text);
        ui.set_color(t.lock_text, lock_ink);
        t.lock_ink.set(lock_ink);
        ui.mark_dirty(t.lock_glyph);

        // Unread agent mail.
        let unread: u32 = self.anvil_status.as_ref().map(|s| s.unread.iter().map(|(_, n)| *n).sum()).unwrap_or(0);
        ui.set_visible(t.mail_text, unread > 0);
        ui.set_text(t.mail_text, &unread.to_string());
        t.mail_ink.set(if unread > 0 { p.body } else { p.muted });
        ui.mark_dirty(t.mail_glyph);

        // Plans: the three tightest, then "+N".
        let plans = self.plans(now);
        for (i, slot) in t.slots.iter().enumerate() {
            let Some(plan) = plans.get(i) else {
                ui.set_visible(slot.row, false);
                continue;
            };
            ui.set_visible(slot.row, true);
            let frac = plan.summary.remaining_fraction.unwrap_or(0.0);
            let ink = plan_ink(plan, p);
            slot.paint.set(SlotPaint { provider: Some(plan.provider), fraction: if plan.summary.remaining_fraction.is_some() { crate::theme::plan_share(frac) as f32 } else { 0.0 }, bar: ink });
            ui.set_text(slot.text, &chip_label(&plan.summary));
            ui.set_color(slot.text, ink);
            ui.set_name(slot.row, &format!("{} {}", plan.name, plan_label(&plan.summary)));
            ui.mark_dirty(slot.mark);
            ui.mark_dirty(slot.gauge);
        }
        let more = plans.len().saturating_sub(CHIP_PLANS);
        ui.set_visible(t.plans_more, more > 0);
        ui.set_text(t.plans_more, &format!("+{more}"));
        ui.set_visible(t.plans_empty, plans.is_empty());
        self.sync_chip_fills(ui, ids);
    }

    /// Opens `kind`'s popover under its chip, or closes it when it is the one open.
    pub fn toggle_titlebar_popover(&mut self, ui: &mut Ui, ids: &mut Ids, kind: TitlebarPopKind) {
        let was = ids.titlebar.open.as_ref().map(|o| o.kind);
        self.close_titlebar_popover(ui, ids);
        if was == Some(kind) {
            return;
        }
        let chip = match kind {
            TitlebarPopKind::Plans => ids.titlebar.plans_chip,
            TitlebarPopKind::Running => ids.titlebar.running_chip,
            TitlebarPopKind::Mail => ids.titlebar.mail_chip,
        };
        let z = crate::theme::zoom();
        let cr = ui.nodes[chip].rect;
        let w = match kind {
            TitlebarPopKind::Plans => PLANS_POP_W,
            TitlebarPopKind::Running | TitlebarPopKind::Mail => RUNNING_POP_W,
        };
        // Right-aligned to its chip, 4 px below it, and never past the window's left edge.
        let top = cr.bottom() + 4.0 * z;
        let left = (cr.right() - w * z).max(4.0 * z);
        let max_h = ((ui.size.1 - top) / z - POP_MARGIN).max(HDR_H * 4.0);
        let p = self.palette;
        let (overlay, actions) = match kind {
            TitlebarPopKind::Plans => {
                let now = Utc::now();
                let mut plans = self.plans(now);
                for plan in plans.iter_mut().filter(|plan| !plan.summary.is_estimate) {
                    let paths = self.tasks_paths.as_ref();
                    plan.read_at = paths.and_then(|paths| hearth_core::provider_limits::read_at(paths, plan.provider, now));
                }
                plans.extend(self.quiet_plans());
                build_plans_popover(ui, (left, top), max_h, &plans, &p)
            }
            TitlebarPopKind::Running => {
                let sessions = self.running_sessions();
                build_running_popover(ui, (left, top), max_h, &sessions, &p)
            }
            TitlebarPopKind::Mail => {
                let mail = self.unread_mail();
                build_mail_popover(ui, (left, top), max_h, self.anvil_status.is_some().then_some(mail.as_slice()), &p)
            }
        };
        ui.open(overlay);
        if let Some((first, _)) = actions.first() {
            ui.focus(Some(*first), false);
        }
        ids.titlebar.open = Some(OpenPop { kind, overlay, actions });
        self.sync_chip_fills(ui, ids);
    }

    /// Closes the open popover, if any, and frees its nodes.
    pub fn close_titlebar_popover(&mut self, ui: &mut Ui, ids: &mut Ids) {
        if let Some(open) = ids.titlebar.open.take() {
            ui.remove_overlay(open.overlay);
            self.sync_chip_fills(ui, ids);
        }
    }

    /// The readings of the providers in use: one that was turned off shows nothing.
    pub(super) fn quota_in_use(&self) -> Vec<QuotaBucket> {
        self.snapshot.quota.iter().filter(|b| self.config.provider(b.provider).enabled).cloned().collect()
    }

    /// Those that say what is left of each plan, by the model picked beside the composer or else the one new sessions
    /// start with. Every number of a plan comes from these, so all of them agree.
    pub(crate) fn counting_quota(&self) -> Vec<QuotaBucket> {
        let usual = |p: Provider| Some(self.config.provider(p).default_model.clone()).filter(|m| !m.trim().is_empty());
        counting_windows(&self.quota_in_use(), |p| self.chosen_models.get(&p).cloned().or_else(|| usual(p)), Utc::now())
    }

    pub(super) fn plans(&self, now: DateTime<Utc>) -> Vec<PlanView> {
        plan_views(&self.quota_in_use(), &self.counting_quota(), &self.config.routes, now)
    }

    /// Every provider in use that has no number; none until the app knows its folders.
    pub(super) fn quiet_plans(&self) -> Vec<PlanView> {
        let silent = |paths| hearth_core::provider_limits::silent(paths, &self.config, Utc::now());
        let mut quiet = self.tasks_paths.as_ref().map(silent).unwrap_or_default();
        let read = |p: Provider| self.snapshot.quota.iter().any(|b| b.provider == p);
        let used = |p: Provider| self.config.provider(p).enabled;
        quiet.splice(0..0, self.quota_trouble.iter().filter(|(p, _)| used(*p) && !read(*p)).cloned());
        quiet_plans(quiet)
    }

    /// Rebuilds the plans popover with fresh readings, when it is open.
    pub fn refresh_open_plans_popover(&mut self, ui: &mut Ui, ids: &mut Ids) {
        if ids.titlebar.open.as_ref().is_some_and(|o| o.kind == TitlebarPopKind::Plans) {
            self.close_titlebar_popover(ui, ids);
            self.toggle_titlebar_popover(ui, ids, TitlebarPopKind::Plans);
        }
    }

    /// Takes the titlebar's events: a chip opens its popover or view, a popover row does its action, a closed
    /// popover is freed. Returns what is left for the app to do.
    pub fn handle_titlebar_event(&mut self, ui: &mut Ui, ids: &mut Ids, ev: &UiEvent) -> TitlebarOutcome {
        match *ev {
            UiEvent::Closed(id) if ids.titlebar.open_overlay() == Some(id) => {
                self.close_titlebar_popover(ui, ids);
                TitlebarOutcome::Consumed
            }
            UiEvent::Clicked(id) => {
                let action = ids.titlebar.open.as_ref().and_then(|o| o.actions.iter().find(|(b, _)| *b == id)).map(|(_, a)| a.clone());
                if let Some(action) = action {
                    // Refresh keeps the plans open: the new readings replace them when they land.
                    if action != PopAction::RefreshQuota {
                        self.close_titlebar_popover(ui, ids);
                    }
                    return match action {
                        PopAction::OpenSession(sid) => {
                            self.open_session_in_focus(ui, ids, sid);
                            TitlebarOutcome::Consumed
                        }
                        PopAction::OpenChat(about) => {
                            self.show_chat(ui, ids, about.as_deref());
                            TitlebarOutcome::Consumed
                        }
                        PopAction::OpenUsage => {
                            self.switch_view(ui, ids, ViewMode::Charts);
                            TitlebarOutcome::Consumed
                        }
                        PopAction::RefreshQuota => TitlebarOutcome::RefreshQuota,
                    };
                }
                let t = &ids.titlebar;
                if id == t.plans_chip {
                    self.toggle_titlebar_popover(ui, ids, TitlebarPopKind::Plans);
                } else if id == t.running_chip {
                    self.toggle_titlebar_popover(ui, ids, TitlebarPopKind::Running);
                } else if id == t.mail_chip {
                    self.toggle_titlebar_popover(ui, ids, TitlebarPopKind::Mail);
                } else if id == t.anvil_chip {
                    self.close_titlebar_popover(ui, ids);
                    // Red for claims that overlap: they are what the click is about then.
                    let to = if self.snapshot.overlaps.is_empty() { ViewMode::Anvil } else { ViewMode::Claims };
                    self.switch_view(ui, ids, to);
                } else {
                    return TitlebarOutcome::Ignored;
                }
                TitlebarOutcome::Consumed
            }
            _ => TitlebarOutcome::Ignored,
        }
    }
}

/// What [`RelayUiState::handle_titlebar_event`] left for the app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitlebarOutcome {
    Ignored,
    Consumed,
    /// "Refresh quota" was picked: the app runs the quota probe.
    RefreshQuota,
}
