//! Hearth Desktop Design System — Calm Charcoal tokens (`Palette`, `Radii`, `Fonts`)
//! and semantic control builders (`btn`, `ghost_btn`, `caption_btn`).
//!
//! Tuned for long-session visual comfort (inspired by Claude Desktop, T3 Code, and Codex):
//! - Warm-neutral charcoal surfaces (`#141518` canvas, `#101114` rail, `#1B1C21` elevated)
//!   with soft off-white ink (`#E6E7EC`, ~12:1 contrast) to eliminate harsh OLED halation.
//! - Translucent white hairlines (`WHITE.alpha(16)` / `WHITE.alpha(28)`) instead of heavy
//!   opaque rectangular box outlines.
//! - Clear corner-radius hierarchy (`RADII`) from `14px` floating composer down to `6px` chips.

use hearth_core::{Provider, SessionStatus};
use hyperpane::canvas::{Canvas, Color, Rect};
use hyperpane::text::{register_font, Font};
use hyperpane::widgets::{Align, Button, Icon, Id, Label, Len, Overlay, Style, Ui};
use hyperpane::Theme;
use std::sync::OnceLock;

/// Corner-radius scale shared across every surface and control.
#[derive(Clone, Copy, Debug)]
pub struct Radii {
    /// Floating composer dock and modal surfaces.
    pub composer: f32,
    /// User message bubbles, cards, and code blocks.
    pub card: f32,
    /// Primary buttons, search inputs, segmented tracks, and sidebar rows.
    pub control: f32,
    /// Compact inline badges, file chips, and status tags.
    pub badge: f32,
}

pub const RADII: Radii = Radii {
    composer: 14.0,
    card: 10.0,
    control: 7.0,
    badge: 6.0,
};

// ── Type scale (logical px at 100% zoom; the UI zoom scales them with everything else) ──────────────────────

/// Transcript prose and the composer input, until the person sets another size: see [`prose`].
pub const TEXT_PROSE: f32 = 15.0;
/// The sizes Settings offers for a conversation's text.
pub const PROSE_SIZES: [f32; 4] = [14.0, TEXT_PROSE, 17.0, 19.0];
/// A document's first-level heading in the artifact preview (the only text above the prose size).
pub const TEXT_DISPLAY: f32 = 18.0;
/// View and card titles, markdown headings (semibold, so they read above prose of the same size).
pub const TEXT_TITLE: f32 = TEXT_PROSE;
/// UI text: sidebar rows, buttons, pickers, tabs, menu items, card titles.
pub const TEXT_UI: f32 = 13.0;
/// Secondary text: metadata, timestamps, Inspector values, badges, chart labels.
pub const TEXT_SECONDARY: f32 = 12.0;
/// Section headers (UPPERCASE, tracked) and the smallest text anywhere.
pub const TEXT_HEADER: f32 = 11.0;
/// Nothing is drawn smaller than this at 100% zoom (the type-scale tests hold every text to it).
#[cfg(test)]
pub const TEXT_MIN: f32 = TEXT_HEADER;
/// Every size of the scale, largest first.
#[cfg(test)]
pub const TEXT_SCALE: [f32; 4] = [TEXT_PROSE, TEXT_UI, TEXT_SECONDARY, TEXT_HEADER];

/// Line height of prose (transcript, previews), as a multiple of the text size.
pub const LINE_PROSE: f32 = 1.4;
/// Line height of single-line UI rows and dense wrapped UI copy, as a multiple of the text size.
pub const LINE_UI: f32 = 1.28;

/// [`hyperpane::widgets::Paragraph::leading`] (a multiple of the font's own line height) giving a line height of
/// `line` times the text size.
pub fn leading(font: Font, line: f32) -> f32 {
    let size = 100.0;
    let own = font.line_height(size) / (size * hyperpane::text::text_scale());
    if own > 0.0 {
        line / own
    } else {
        1.0
    }
}

// ── Heights (logical px at 100% zoom, on the 4 px grid where the text allows) ───────────────────────────────

/// Buttons, inputs, pickers and segmented tracks: room for 13 px text.
pub const CONTROL_H: f32 = 28.0;
/// Compact controls inside dense rows and the composer's toolbar.
pub const CONTROL_H_SM: f32 = 24.0;
/// Sidebar and list rows.
#[cfg(test)]
pub const ROW_H: f32 = 30.0;
/// Menu and picker rows.
pub const MENU_ROW_H: f32 = 30.0;

// ── Popovers (context menus and pickers share them) ──────────────────────────────────────────────────────────

/// Fill of context menus and picker lists.
pub const POPOVER_BG: Color = Color::hex(0x1B1C21);
/// Their 1 px edge: a touch stronger than `line` so the floating surface reads against the canvas.
pub const POPOVER_BORDER: Color = Color::hex(0x323741);

/// Laid over selected text in the conversation, see-through: the text stays under it.
pub const TEXT_SELECTION: Color = Color::hex(0x6F9CF0).alpha(84);

// ── UI zoom ────────────────────────────────────────────────────────────────────────────────────────────────────

/// Smallest, largest and step of the UI zoom (Ctrl+- / Ctrl+= / Ctrl+0).
pub const ZOOM_MIN: f32 = 0.8;
pub const ZOOM_MAX: f32 = 1.5;
pub const ZOOM_STEP: f32 = 0.1;

thread_local! {
    static ZOOM: std::cell::Cell<f32> = const { std::cell::Cell::new(1.0) };
    static PROSE: std::cell::Cell<f32> = const { std::cell::Cell::new(TEXT_PROSE) };
    static SHOWS_USED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The size of a conversation's text in force on this thread, at 100% zoom.
pub fn prose() -> f32 {
    PROSE.get()
}

pub fn set_prose(size: f32) {
    PROSE.set(clamp_prose(size));
}

/// `size` as the layout can show it; what is no number is the usual size.
pub fn clamp_prose(size: f32) -> f32 {
    if size.is_finite() { size.clamp(PROSE_SIZES[0], PROSE_SIZES[PROSE_SIZES.len() - 1]) } else { TEXT_PROSE }
}

/// Whether plans say how much is used instead of how much is left.
pub fn shows_used() -> bool {
    SHOWS_USED.get()
}

pub fn set_shows_used(on: bool) {
    SHOWS_USED.set(on);
}

/// The share of a plan to show, as a number and as a bar, for one that has `left` of it.
pub fn plan_share(left: f64) -> f64 {
    let left = left.clamp(0.0, 1.0);
    if shows_used() { 1.0 - left } else { left }
}

/// "27% left", or "73% used". Both numbers are rounded from what is left, so they always make 100 together.
pub fn plan_words(left: f64) -> String {
    let (n, word) = plan_percent(left);
    format!("{n}% {word}")
}

pub fn plan_percent(left: f64) -> (u32, &'static str) {
    let left = (left.clamp(0.0, 1.0) * 100.0).round() as u32;
    if shows_used() { (100 - left, "used") } else { (left, "left") }
}

/// The UI zoom in force on this thread (1.0 = 100%).
pub fn zoom() -> f32 {
    ZOOM.with(|z| z.get())
}

/// Sets the zoom the next layout pass applies (see `zoom.rs`).
pub fn set_zoom(z: f32) {
    ZOOM.with(|c| c.set(clamp_zoom(z)));
}

/// `z` kept in range and snapped to whole percent, so steps never drift (1.1 + 0.1 is 1.2, not 1.2000001).
pub fn clamp_zoom(z: f32) -> f32 {
    if !z.is_finite() {
        return 1.0;
    }
    (z.clamp(ZOOM_MIN, ZOOM_MAX) * 100.0).round() / 100.0
}

/// The smallest window the layout is designed for (also the window's minimum size), in 100% units.
pub const LAYOUT_MIN: (f32, f32) = (1020.0, 640.0);

/// The zoom in force for a `chosen` zoom in a window of `size` (logical px): above 100% it is capped, on the 10%
/// grid, so the window still holds the layout's minimum ([`LAYOUT_MIN`]) in 100% units. Zooming out is never
/// capped. The window's own minimum stays 1020×640 (Hyperpane cannot change it while running).
pub fn fit_zoom(chosen: f32, size: (f32, f32)) -> f32 {
    let chosen = clamp_zoom(chosen);
    if chosen <= 1.0 || size.0 <= 1.0 || size.1 <= 1.0 {
        return chosen;
    }
    let fit = (size.0 / LAYOUT_MIN.0).min(size.1 / LAYOUT_MIN.1);
    let grid = ((fit + 1e-4) / ZOOM_STEP).floor() * ZOOM_STEP;
    clamp_zoom(chosen.min(grid).max(1.0))
}

/// The zoom levels the Settings row offers: the same 10% grid the keys step on.
pub const ZOOM_LEVELS: [f32; 8] = [0.8, 0.9, 1.0, 1.1, 1.2, 1.3, 1.4, 1.5];

/// The Settings row's index for zoom `z` (the nearest level).
pub fn zoom_index(z: f32) -> usize {
    let z = clamp_zoom(z);
    ZOOM_LEVELS
        .iter()
        .enumerate()
        .min_by(|a, b| (a.1 - z).abs().total_cmp(&(b.1 - z).abs()))
        .map_or(2, |(i, _)| i)
}

/// One zoom step in (`+1`) or out (`-1`) from `z`, on the 10% grid; `0` resets to 100%.
pub fn zoom_step(z: f32, dir: i32) -> f32 {
    if dir == 0 {
        return 1.0;
    }
    let steps = ((clamp_zoom(z) - 1.0) / ZOOM_STEP).round() as i32 + dir.signum();
    clamp_zoom(1.0 + steps as f32 * ZOOM_STEP)
}

/// "110%".
pub fn zoom_label(z: f32) -> String {
    format!("{}%", (clamp_zoom(z) * 100.0).round() as i32)
}

/// A paragraph's height at `base_w` (100% units), in 100% units: what a builder gives a fixed-height paragraph so
/// the zoom pass scales it once.
pub fn para_height(p: &hyperpane::widgets::Paragraph, base_w: f32) -> f32 {
    p.height_at(base_w * zoom()) / zoom()
}

/// A width measured on screen (zoomed px) turned back into the 100% units the builders use, so the zoom pass
/// does not scale it twice.
pub fn unzoom(px: f32) -> f32 {
    px / zoom()
}

impl Palette {
    /// What pages that adapt are told.
    pub fn is_dark(&self) -> bool {
        self.bg.r as u32 + self.bg.g as u32 + (self.bg.b as u32) < 384
    }
}

#[derive(Clone, Copy)]
pub struct Fonts {
    pub sans: Font,
    pub sans_med: Font,
    pub sans_semi: Font,
    pub tab: Font,
    pub tab_med: Font,
    pub tab_bold: Font,
}

fn register_or_windows(embedded: &'static [u8], win_fallback: &str) -> Font {
    if let Some(f) = register_font(embedded) {
        return f;
    }
    if let Ok(bytes) = std::fs::read(win_fallback) {
        let leaked: &'static [u8] = Vec::leak(bytes);
        if let Some(f) = register_font(leaked) {
            return f;
        }
    }
    panic!("Hearth failed to register font ({win_fallback})");
}

pub fn fonts() -> Fonts {
    static F: OnceLock<Fonts> = OnceLock::new();
    *F.get_or_init(|| Fonts {
        sans: register_or_windows(
            include_bytes!("../../../assets/fonts/figtree/Figtree-Regular.ttf"),
            r"C:\Windows\Fonts\segoeui.ttf",
        ),
        sans_med: register_or_windows(
            include_bytes!("../../../assets/fonts/figtree/Figtree-Medium.ttf"),
            r"C:\Windows\Fonts\segoeui.ttf",
        ),
        sans_semi: register_or_windows(
            include_bytes!("../../../assets/fonts/figtree/Figtree-SemiBold.ttf"),
            r"C:\Windows\Fonts\segoeuib.ttf",
        ),
        tab: register_or_windows(
            include_bytes!("../../../assets/fonts/figtree-tab/FigtreeTab-Regular.ttf"),
            r"C:\Windows\Fonts\segoeui.ttf",
        ),
        tab_med: register_or_windows(
            include_bytes!("../../../assets/fonts/figtree-tab/FigtreeTab-Medium.ttf"),
            r"C:\Windows\Fonts\segoeuib.ttf",
        ),
        tab_bold: register_or_windows(
            include_bytes!("../../../assets/fonts/figtree-tab/FigtreeTab-Bold.ttf"),
            r"C:\Windows\Fonts\segoeuib.ttf",
        ),
    })
}

/// For code, everywhere: Consolas when Windows has it, so columns and drawn boxes line up; else the app's tabular font.
/// Read when code first shows.
pub fn code_font() -> Font {
    static FONT: OnceLock<Font> = OnceLock::new();
    *FONT.get_or_init(|| {
        std::fs::read(r"C:\Windows\Fonts\consola.ttf")
            .ok()
            .and_then(|bytes| register_font(Vec::leak(bytes)))
            .unwrap_or_else(|| fonts().tab)
    })
}

/// Hearth Calm Charcoal palette: low-glare warm dark surfaces, subtle alpha hairlines,
/// muted ember accent reserved for identity + primary actions, softened Antigravity blue,
/// and warm Claude terracotta.
#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Color,
    pub bar: Color,
    pub rail: Color,
    pub surface: Color,
    pub surface_alt: Color,
    pub surface_hover: Color,
    pub selection: Color,
    pub bubble_user: Color,
    pub code_bg: Color,
    pub line: Color,
    pub hairline_strong: Color,
    pub ink: Color,
    pub body: Color,
    pub muted: Color,
    pub on_accent: Color,
    // Hearth forged ember brand accents
    pub accent: Color,
    pub accent_hover: Color,
    pub ember_soft: Color,
    pub ember_bright: Color,
    // Provider accents: Antigravity blue, Claude terracotta, OpenCode & API Calm Charcoal hues
    pub google: Color,
    pub google_soft: Color,
    pub google_hover: Color,
    pub anthropic: Color,
    pub anthropic_soft: Color,
    pub anthropic_hover: Color,
    pub opencode: Color,
    pub opencode_soft: Color,
    pub opencode_hover: Color,
    pub openrouter: Color,
    pub openrouter_soft: Color,
    pub openrouter_hover: Color,
    pub mistral: Color,
    pub mistral_soft: Color,
    pub mistral_hover: Color,
    pub groq: Color,
    pub groq_soft: Color,
    pub groq_hover: Color,
    pub google_api: Color,
    pub google_api_soft: Color,
    pub google_api_hover: Color,
    pub vercel: Color,
    pub vercel_soft: Color,
    pub vercel_hover: Color,
    /// Every platform the person added.
    pub platform: Color,
    pub platform_soft: Color,
    pub platform_hover: Color,
    // Status accents (desaturated for calm legibility)
    pub green: Color,
    pub green_bg: Color,
    pub amber: Color,
    pub amber_bg: Color,
    pub red: Color,
    pub red_bg: Color,
    pub danger: Color,
    pub danger_hover: Color,
    pub idle_bg: Color,
}

pub const DARK: Palette = Palette {
    bg: Color::hex(0x141518),
    bar: Color::hex(0x101114),
    rail: Color::hex(0x101114),
    surface: Color::hex(0x1B1C21),
    surface_alt: Color::hex(0x22242B),
    surface_hover: Color::hex(0x292C34),
    selection: Color::hex(0x23262F),
    bubble_user: Color::hex(0x1E2027),
    code_bg: Color::hex(0x0F1014),
    line: Color::WHITE.alpha(16),
    hairline_strong: Color::WHITE.alpha(28),
    ink: Color::hex(0xE6E7EC),
    body: Color::hex(0xB4B8C5),
    muted: Color::hex(0x787E8F),
    on_accent: Color::hex(0x111215),
    accent: Color::hex(0xE27D3E),
    accent_hover: Color::hex(0xEE8E52),
    ember_soft: Color::hex(0x281D17),
    ember_bright: Color::hex(0xF0AE62),
    google: Color::hex(0x6BA8F2),
    google_soft: Color::hex(0x182334),
    google_hover: Color::hex(0x1F2E44),
    anthropic: Color::hex(0xD98262),
    anthropic_soft: Color::hex(0x281D18),
    anthropic_hover: Color::hex(0x35261F),
    opencode: Color::hex(0x38BDF8),
    opencode_soft: Color::hex(0x112430),
    opencode_hover: Color::hex(0x163142),
    openrouter: Color::hex(0xA78BFA),
    openrouter_soft: Color::hex(0x211A33),
    openrouter_hover: Color::hex(0x2D2345),
    mistral: Color::hex(0xFB923C),
    mistral_soft: Color::hex(0x2A1D12),
    mistral_hover: Color::hex(0x382618),
    groq: Color::hex(0xF87171),
    groq_soft: Color::hex(0x2B181A),
    groq_hover: Color::hex(0x3A2023),
    google_api: Color::hex(0x2DD4BF),
    google_api_soft: Color::hex(0x122626),
    google_api_hover: Color::hex(0x183434),
    vercel: Color::hex(0xD5D9E3),
    vercel_soft: Color::hex(0x24262D),
    vercel_hover: Color::hex(0x30333C),
    platform: Color::hex(0x9DB0E0),
    platform_soft: Color::hex(0x1C2130),
    platform_hover: Color::hex(0x272E42),
    green: Color::hex(0x4CC88E),
    green_bg: Color::hex(0x152720),
    amber: Color::hex(0xE5B45B),
    amber_bg: Color::hex(0x272015),
    red: Color::hex(0xE56F72),
    red_bg: Color::hex(0x2B191B),
    danger: Color::hex(0xC42B1C),
    danger_hover: Color::hex(0xD93B2B),
    idle_bg: Color::hex(0x1F2128),
};

pub fn theme_for(p: &Palette) -> Theme {
    let f = fonts();
    let mut th = Theme::dark(f.sans);
    th.font_numeric = f.tab;
    th.font_numeric_strong = f.tab_bold;
    th.accent = p.accent;
    th.ink = p.ink;
    th.muted = p.muted;
    th.grid = p.line;
    th.axis = p.muted;
    th
}

pub fn btn(text: &str, font: Font, size: f32, ink: Color, hover_fill: Color) -> Button {
    Button {
        label: Label::new(text, font, size, ink).align(Align::Center),
        icon: None,
        hover_fill,
        press_fill: hover_fill,
        hover_ink: None,
        focusable: true,
    }
}

/// Quiet borderless ghost action button (transparent idle, gentle surface hover, crisp ink on hover).
/// What a list keeps free at its right edge, so its scroll bar never covers a row.
pub const SCROLL_CLEARANCE: f32 = 14.0;

pub fn ghost_btn(text: &str, font: Font, size: f32, ink: Color, p: &Palette) -> Button {
    Button {
        label: Label::new(text, font, size, ink).align(Align::Center),
        icon: None,
        hover_fill: p.surface_hover,
        press_fill: p.selection,
        hover_ink: Some(p.ink),
        focusable: true,
    }
}

pub fn caption_btn(icon: Icon, font: Font, p: &Palette) -> Button {
    Button {
        label: Label::new("", font, TEXT_SECONDARY, p.body),
        icon: Some(icon),
        hover_fill: p.surface_hover,
        press_fill: p.selection,
        hover_ink: Some(p.ink),
        focusable: false,
    }
}

/// Returns `(accent_ink, soft_bg, hover_bg)` for a provider.
pub fn provider_colors(provider: Provider, p: &Palette) -> (Color, Color, Color) {
    match provider {
        Provider::Google => (p.google, p.google_soft, p.google_hover),
        Provider::Anthropic => (p.anthropic, p.anthropic_soft, p.anthropic_hover),
        Provider::OpenCode => (p.opencode, p.opencode_soft, p.opencode_hover),
        Provider::OpenRouter => (p.openrouter, p.openrouter_soft, p.openrouter_hover),
        Provider::Mistral => (p.mistral, p.mistral_soft, p.mistral_hover),
        Provider::Groq => (p.groq, p.groq_soft, p.groq_hover),
        Provider::GoogleApi => (p.google_api, p.google_api_soft, p.google_api_hover),
        Provider::Vercel => (p.vercel, p.vercel_soft, p.vercel_hover),
        Provider::Added(_) => (p.platform, p.platform_soft, p.platform_hover),
    }
}

// ── Pills, chips and gauges ──────────────────────────────────────────────────────────────────────────────────

/// Status pills: 20 px tall, `RADII.badge`, `TEXT_SECONDARY` Medium, sentence case ("Connected", "Running command").
pub const PILL_H: f32 = 20.0;
/// The titlebar's quiet chips (running, Anvil and lock, mail, plans).
pub const CHIP_H: f32 = 24.0;

/// What a pill says about its subject: each tone is a `*_BG` fill with its own ink. Provider hue is never a tone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Green,
    Amber,
    Red,
    Ember,
    Idle,
    Neutral,
}

impl Tone {
    /// `(ink, fill)`.
    pub fn colors(self, p: &Palette) -> (Color, Color) {
        match self {
            Tone::Green => (p.green, p.green_bg),
            Tone::Amber => (p.amber, p.amber_bg),
            Tone::Red => (p.red, p.red_bg),
            Tone::Ember => (p.ember_bright, p.ember_soft),
            Tone::Idle => (p.muted, p.idle_bg),
            Tone::Neutral => (p.body, p.surface_alt),
        }
    }

    /// The tone of a session status.
    pub fn of_status(status: &SessionStatus) -> Tone {
        match status {
            SessionStatus::Answering => Tone::Green,
            SessionStatus::ToolUse(_) => Tone::Amber,
            SessionStatus::Waiting => Tone::Ember,
            SessionStatus::Idle => Tone::Idle,
            SessionStatus::Error(_) => Tone::Red,
        }
    }
}

/// Adds a status pill to `parent` (see [`PILL_H`]). Text is sentence case; only section headers are uppercase.
pub fn pill(ui: &mut Ui, parent: Id, tone: Tone, text: &str, p: &Palette) -> Id {
    let (ink, fill) = tone.colors(p);
    ui.text(
        parent,
        Label::new(text, fonts().sans_med, TEXT_SECONDARY, ink),
        Style::new().h(Len::Px(PILL_H)).pad(7.0, 0.0, 7.0, 0.0).radius(RADII.badge).fill(fill),
    )
}

/// Restyles a pill built by [`pill`] in place.
pub fn set_pill(ui: &mut Ui, id: Id, tone: Tone, text: &str, p: &Palette) {
    let (ink, fill) = tone.colors(p);
    ui.set_text(id, text);
    ui.set_color(id, ink);
    ui.set_fill(id, Some(fill));
}

/// A quota gauge's colour, the same wherever one is drawn: `green` until half is used, `amber` until 85%, then `red`;
/// `muted` for an estimate.
pub fn quota_tone_color(fraction: f64, is_estimate: bool, p: &Palette) -> Color {
    if is_estimate {
        p.muted
    } else if fraction > 0.50 {
        p.green
    } else if fraction > 0.15 {
        p.amber
    } else {
        p.red
    }
}

/// A quota gauge's track: tinted red once nothing is left, as there is no bar to carry the colour then.
pub fn quota_track_color(fraction: f64, is_estimate: bool, p: &Palette) -> Color {
    if fraction <= 0.0 && !is_estimate { p.red_bg } else { p.surface_alt }
}

/// A gauge filling `r`: a `surface_alt` track and a bar of `fraction` of its width, both with the height's half as
/// radius (2 px at a 4 px gauge). A non-empty fraction is at least one radius wide, so 1% still shows.
pub fn draw_gauge(c: &mut dyn Canvas, r: Rect, fraction: f32, bar: Color, track: Color) {
    if r.is_empty() {
        return;
    }
    let radius = r.h * 0.5;
    c.fill_round_rect(r, radius, track);
    let f = fraction.clamp(0.0, 1.0);
    if f > 0.0 {
        let w = (r.w * f).max(r.h).min(r.w);
        c.fill_round_rect(Rect::new(r.x, r.y, w, r.h), radius, bar);
    }
}

/// Shared modal dialog configuration with a richer dark backdrop scrim so modals clearly separate
/// from Hearth's dark canvas without any blur/GPU overhead.
pub fn modal_overlay() -> Overlay {
    let mut overlay = Overlay::dialog();
    overlay.scrim = Some(Color { r: 4, g: 6, b: 10, a: 185 });
    overlay
}

#[cfg(test)]
mod zoom_tests {
    use super::*;

    #[test]
    fn the_zoom_steps_by_ten_percent_and_stays_between_80_and_150() {
        assert_eq!(zoom_step(1.0, 1), 1.1);
        assert_eq!(zoom_step(1.1, 1), 1.2);
        assert_eq!(zoom_step(1.0, -1), 0.9);
        assert_eq!(zoom_step(0.8, -1), 0.8, "never below 80%");
        assert_eq!(zoom_step(1.5, 1), 1.5, "never above 150%");
        assert_eq!(zoom_step(1.37, 0), 1.0, "Ctrl+0 resets");
        // Ten presses each way land on the ends, and back again on the same grid.
        let mut z = 1.0;
        for _ in 0..10 {
            z = zoom_step(z, 1);
        }
        assert_eq!(z, ZOOM_MAX);
        for _ in 0..20 {
            z = zoom_step(z, -1);
        }
        assert_eq!(z, ZOOM_MIN);
        assert_eq!(clamp_zoom(3.0), 1.5);
        assert_eq!(clamp_zoom(0.1), 0.8);
        assert_eq!(clamp_zoom(f32::NAN), 1.0, "a hand-edited config.json cannot break the window");
    }

    #[test]
    fn the_zoom_reads_as_a_whole_percent_and_maps_to_the_settings_row() {
        assert_eq!(zoom_label(1.0), "100%");
        assert_eq!(zoom_label(1.1), "110%");
        assert_eq!(zoom_label(0.8), "80%");
        assert_eq!(zoom_index(1.0), 2);
        assert_eq!(zoom_index(1.5), ZOOM_LEVELS.len() - 1);
        assert_eq!(zoom_index(1.14), 3, "the nearest level");
        assert!(ZOOM_LEVELS.iter().all(|&z| zoom_step(z, 0) == 1.0 && clamp_zoom(z) == z));
    }

    #[test]
    fn zoom_above_100_is_capped_so_the_window_still_holds_the_minimum_layout() {
        assert_eq!(fit_zoom(1.5, (1020.0, 640.0)), 1.0, "the smallest window cannot zoom in");
        assert_eq!(fit_zoom(1.5, (1420.0, 860.0)), 1.3, "860 / 640 is 1.34: 130%");
        assert_eq!(fit_zoom(1.2, (1420.0, 860.0)), 1.2, "the chosen zoom fits");
        assert_eq!(fit_zoom(1.5, (2560.0, 1400.0)), 1.5);
        assert_eq!(fit_zoom(0.8, (1020.0, 640.0)), 0.8, "zooming out is never capped");
        assert_eq!(fit_zoom(1.4, (0.0, 0.0)), 1.4, "before the window has a size");
        // In 100% units the window never drops below the layout's minimum.
        for w in [1020.0, 1100.0, 1300.0, 1531.0, 1900.0] {
            for h in [640.0, 700.0, 900.0, 961.0] {
                let z = fit_zoom(1.5, (w, h));
                assert!(w / z >= LAYOUT_MIN.0 - 0.01 && h / z >= LAYOUT_MIN.1 - 0.01, "{w}x{h} at {z}");
            }
        }
    }

    #[test]
    fn unzoom_turns_screen_pixels_back_into_100_percent_units() {
        set_zoom(1.2);
        assert!((unzoom(120.0) - 100.0).abs() < 1e-4);
        set_zoom(1.0);
        assert_eq!(unzoom(120.0), 120.0);
    }
}
