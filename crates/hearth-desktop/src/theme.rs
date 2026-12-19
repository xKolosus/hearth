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
use hyperpane::canvas::Color;
use hyperpane::text::{register_font, Font};
use hyperpane::widgets::{Align, Button, Icon, Label};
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
            include_bytes!("../../../../hyperpane/assets/fonts/figtree/Figtree-Regular.ttf"),
            r"C:\Windows\Fonts\segoeui.ttf",
        ),
        sans_med: register_or_windows(
            include_bytes!("../../../../hyperpane/assets/fonts/figtree/Figtree-Medium.ttf"),
            r"C:\Windows\Fonts\segoeui.ttf",
        ),
        sans_semi: register_or_windows(
            include_bytes!("../../../../hyperpane/assets/fonts/figtree/Figtree-SemiBold.ttf"),
            r"C:\Windows\Fonts\segoeuib.ttf",
        ),
        tab: register_or_windows(
            include_bytes!("../../../../hyperpane/assets/fonts/figtree-tab/FigtreeTab-Regular.ttf"),
            r"C:\Windows\Fonts\segoeui.ttf",
        ),
        tab_med: register_or_windows(
            include_bytes!("../../../../hyperpane/assets/fonts/figtree-tab/FigtreeTab-Medium.ttf"),
            r"C:\Windows\Fonts\segoeuib.ttf",
        ),
        tab_bold: register_or_windows(
            include_bytes!("../../../../hyperpane/assets/fonts/figtree-tab/FigtreeTab-Bold.ttf"),
            r"C:\Windows\Fonts\segoeuib.ttf",
        ),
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
        label: Label::new("", font, 12.0, p.body),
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
    }
}

/// Returns `(ink, pill_bg)` for a session status badge.
pub fn status_colors(status: &SessionStatus, p: &Palette) -> (Color, Color) {
    match status {
        SessionStatus::Answering => (p.green, p.green_bg),
        SessionStatus::ToolUse(_) => (p.amber, p.amber_bg),
        SessionStatus::Waiting => (p.ember_bright, p.ember_soft),
        SessionStatus::Idle => (p.muted, p.idle_bg),
        SessionStatus::Error(_) => (p.red, p.red_bg),
    }
}
