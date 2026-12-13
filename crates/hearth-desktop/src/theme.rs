use hearth_core::{Provider, SessionStatus};
use hyperpane::canvas::Color;
use hyperpane::text::{register_font, Font};
use hyperpane::widgets::{Align, Button, Icon, Label};
use hyperpane::Theme;
use std::sync::OnceLock;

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

/// Hearth calm obsidian monochrome palette: deep warm-obsidian surfaces, quiet 1px
/// hairlines, forged ember accent reserved for identity + focus + primary Send/Save,
/// official Claude terracotta (`#D97757`), and official Antigravity blue (`#4DA3FF`).
#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Color,
    pub bar: Color,
    pub rail: Color,
    pub surface: Color,
    pub surface_alt: Color,
    pub surface_hover: Color,
    pub selection: Color,
    pub line: Color,
    pub ink: Color,
    pub body: Color,
    pub muted: Color,
    pub on_accent: Color,
    // Hearth forged ember brand accents
    pub accent: Color,
    pub accent_hover: Color,
    pub ember_soft: Color,
    pub ember_bright: Color,
    // Provider accents: Antigravity blue vs Claude terracotta
    pub google: Color,
    pub google_soft: Color,
    pub google_hover: Color,
    pub anthropic: Color,
    pub anthropic_soft: Color,
    pub anthropic_hover: Color,
    // Status accents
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
    bg: Color::hex(0x0B0C0F),
    bar: Color::hex(0x090A0D),
    rail: Color::hex(0x0E1015),
    surface: Color::hex(0x12151C),
    surface_alt: Color::hex(0x171B24),
    surface_hover: Color::hex(0x1F2532),
    selection: Color::hex(0x1A202C),
    line: Color::hex(0x1F2532),
    ink: Color::hex(0xF0F3F8),
    body: Color::hex(0xC6CEDD),
    muted: Color::hex(0x7D879B),
    on_accent: Color::hex(0x0A0C10),
    accent: Color::hex(0xE87A30),
    accent_hover: Color::hex(0xF59247),
    ember_soft: Color::hex(0x261A12),
    ember_bright: Color::hex(0xF6B05B),
    google: Color::hex(0x4DA3FF),
    google_soft: Color::hex(0x111E31),
    google_hover: Color::hex(0x182B47),
    anthropic: Color::hex(0xD97757),
    anthropic_soft: Color::hex(0x261A15),
    anthropic_hover: Color::hex(0x36241D),
    green: Color::hex(0x36D98B),
    green_bg: Color::hex(0x0E241B),
    amber: Color::hex(0xF0B44C),
    amber_bg: Color::hex(0x261E11),
    red: Color::hex(0xF26868),
    red_bg: Color::hex(0x2B1518),
    danger: Color::hex(0xC42B1C),
    danger_hover: Color::hex(0xD93B2B),
    idle_bg: Color::hex(0x171B24),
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

pub fn caption_btn(icon: Icon, font: Font, p: &Palette) -> Button {
    Button {
        label: Label::new("", font, 12.0, p.body),
        icon: Some(icon),
        hover_fill: p.surface_hover,
        press_fill: p.line,
        hover_ink: Some(p.ink),
        focusable: false,
    }
}

/// Returns `(accent_ink, soft_bg, hover_bg)` for a provider.
pub fn provider_colors(provider: Provider, p: &Palette) -> (Color, Color, Color) {
    match provider {
        Provider::Google => (p.google, p.google_soft, p.google_hover),
        Provider::Anthropic => (p.anthropic, p.anthropic_soft, p.anthropic_hover),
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
