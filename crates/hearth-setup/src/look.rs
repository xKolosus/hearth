//! Hearth's look, as much of it as the installer draws. The colours, sizes and fonts are copied from
//! `hearth-desktop/src/theme.rs` (`DARK`, `RADII`, `TEXT_*`, `CONTROL_H`, `fonts()`): the desktop is a program, not a
//! library, so they cannot be used from there. In a Windows contrast theme the system's own colours take over.

use hyperpane::canvas::{crisp_rect, Canvas, Color, Image, Path, Rect};
use hyperpane::text::{register_font, Font};
use hyperpane::widgets::{Align, Button, Icon, Label};
use hyperpane::{SystemColors, Theme};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::OnceLock;

pub const TEXT_DISPLAY: f32 = 18.0;
pub const TEXT_UI: f32 = 13.0;
pub const TEXT_SECONDARY: f32 = 12.0;
/// Line heights as multiples of the text size: labels, and sentences.
pub const LINE_UI: f32 = 1.28;
pub const LINE_TEXT: f32 = 1.45;
pub const CONTROL_H: f32 = 28.0;
pub const RADIUS_CARD: f32 = 10.0;
pub const RADIUS_CONTROL: f32 = 7.0;
pub const RADIUS_TICK: f32 = 4.0;

#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub bg: Color,
    pub bar: Color,
    pub surface: Color,
    pub surface_alt: Color,
    pub surface_hover: Color,
    pub selection: Color,
    pub line: Color,
    pub hairline_strong: Color,
    /// The window's own edge.
    pub edge: Color,
    pub ink: Color,
    pub body: Color,
    pub muted: Color,
    /// A step that has not started.
    pub faint: Color,
    /// Text on a control under the mouse.
    pub hover_ink: Color,
    pub accent: Color,
    pub accent_hover: Color,
    pub on_accent: Color,
    pub green: Color,
    pub amber: Color,
    pub amber_bg: Color,
    pub red: Color,
    pub red_bg: Color,
    pub danger: Color,
    pub danger_hover: Color,
}

const DARK: Palette = Palette {
    bg: Color::hex(0x141518),
    bar: Color::hex(0x101114),
    surface: Color::hex(0x1B1C21),
    surface_alt: Color::hex(0x22242B),
    surface_hover: Color::hex(0x292C34),
    selection: Color::hex(0x23262F),
    line: Color::WHITE.alpha(16),
    hairline_strong: Color::WHITE.alpha(28),
    edge: Color::hex(0x2B2E36),
    ink: Color::hex(0xE6E7EC),
    body: Color::hex(0xB4B8C5),
    muted: Color::hex(0x787E8F),
    faint: Color::hex(0x3A3E49),
    hover_ink: Color::hex(0xE6E7EC),
    accent: Color::hex(0xE27D3E),
    accent_hover: Color::hex(0xEE8E52),
    on_accent: Color::hex(0x111215),
    green: Color::hex(0x4CC88E),
    amber: Color::hex(0xE5B45B),
    amber_bg: Color::hex(0x272015),
    red: Color::hex(0xE56F72),
    red_bg: Color::hex(0x2B191B),
    danger: Color::hex(0xC42B1C),
    danger_hover: Color::hex(0xD93B2B),
};

/// Hearth's colours, or the contrast theme's when one is on.
pub fn palette(contrast: Option<&SystemColors>) -> Palette {
    let Some(c) = contrast else { return DARK };
    let (ground, text) = (c.window, c.window_text);
    Palette {
        bg: ground,
        bar: ground,
        surface: ground,
        surface_alt: ground,
        surface_hover: c.highlight,
        selection: c.highlight,
        line: text,
        hairline_strong: text,
        edge: text,
        ink: text,
        body: text,
        muted: text,
        faint: text,
        hover_ink: c.highlight_text,
        accent: c.highlight,
        accent_hover: c.highlight,
        on_accent: c.highlight_text,
        green: text,
        amber: text,
        amber_bg: ground,
        red: text,
        red_bg: ground,
        danger: c.highlight,
        danger_hover: c.highlight,
    }
}

pub fn theme(p: &Palette) -> Theme {
    let f = fonts();
    Theme { bg: p.bg, ink: p.ink, muted: p.muted, accent: p.accent, font_numeric: f.tab, ..Theme::dark(f.sans) }
}

#[derive(Clone, Copy)]
pub struct Fonts {
    pub sans: Font,
    pub sans_med: Font,
    pub sans_semi: Font,
    /// Figures of one width, and the terminal command in a sentence.
    pub tab: Font,
}

pub fn fonts() -> Fonts {
    static FONTS: OnceLock<Fonts> = OnceLock::new();
    let font = |bytes: &'static [u8]| register_font(bytes).expect("a font built into the program");
    *FONTS.get_or_init(|| Fonts {
        sans: font(include_bytes!("../../../../hyperpane/assets/fonts/figtree/Figtree-Regular.ttf")),
        sans_med: font(include_bytes!("../../../../hyperpane/assets/fonts/figtree/Figtree-Medium.ttf")),
        sans_semi: font(include_bytes!("../../../../hyperpane/assets/fonts/figtree/Figtree-SemiBold.ttf")),
        tab: font(include_bytes!("../../../../hyperpane/assets/fonts/figtree-tab/FigtreeTab-Regular.ttf")),
    })
}

/// A line of text's height, growing with the person's text size.
pub fn line(size: f32, line: f32) -> f32 {
    size * line * hyperpane::text::text_scale().max(1.0)
}

pub fn button(text: &str, primary: bool, p: &Palette) -> Button {
    let f = fonts();
    let (font, ink) = if primary { (f.sans_semi, p.on_accent) } else { (f.sans_med, p.ink) };
    Button {
        label: Label::new(text, font, TEXT_UI, ink).align(Align::Center),
        icon: None,
        hover_fill: if primary { p.accent_hover } else { p.surface_hover },
        press_fill: if primary { p.accent } else { p.selection },
        hover_ink: Some(if primary { p.on_accent } else { p.hover_ink }),
        focusable: true,
    }
}

/// A button that looks like the text it stands in, or holds content of its own.
pub fn bare_button(text: &str, p: &Palette) -> Button {
    let clear = p.bg.alpha(0);
    let label = Label::new(text, fonts().sans, TEXT_SECONDARY, p.body);
    Button { label, icon: None, hover_fill: clear, press_fill: clear, hover_ink: Some(p.ink), focusable: true }
}

/// Minimize and close, in the title bar.
pub fn caption(icon: Icon, p: &Palette) -> Button {
    let close = matches!(icon, Icon::Close);
    Button {
        label: Label::new("", fonts().sans, TEXT_SECONDARY, p.body),
        icon: Some(icon),
        hover_fill: if close { p.danger } else { p.surface_hover },
        press_fill: if close { p.danger_hover } else { p.selection },
        hover_ink: Some(if close && p.hover_ink == p.ink { Color::WHITE } else { p.hover_ink }),
        focusable: false,
    }
}

pub type Paint = Rc<dyn Fn(&mut dyn Canvas, Rect)>;

/// Hearth's emblem, rastered once for the size it has on this screen.
pub fn emblem() -> Paint {
    let made: RefCell<Option<(u32, Image)>> = RefCell::new(None);
    Rc::new(move |c, r| {
        let scale = c.pixel_grid().map_or(1.0, |t| t.sx);
        let size = ((r.w * scale).round() as u32).clamp(16, 256);
        // On whole pixels: between two of them, the thin line round the tile is lost on one side.
        let side = size as f32 / scale;
        let r = crisp_rect(c, Rect::new(r.x, r.y, side, side));
        let mut made = made.borrow_mut();
        if made.as_ref().is_none_or(|(s, _)| *s != size) {
            *made = Some((size, Image::new(size, size, hearth_icon::raster(size))));
        }
        if let Some((_, image)) = &*made {
            c.draw_image(image, r);
        }
    })
}

/// A tick through `points`, in units of a `of` × `of` drawing.
fn tick(points: [(f32, f32); 3], of: f32, color: Color) -> Paint {
    Rc::new(move |c, r| {
        let at = |(x, y): (f32, f32)| (r.x + x / of * r.w, r.y + y / of * r.h);
        let [a, b, d] = points.map(at);
        let mut path = Path::new();
        path.move_to(a.0, a.1).line_to(b.0, b.1).line_to(d.0, d.1);
        c.stroke_path(&path, color, 1.8 * r.w / of);
    })
}

/// The mark in a ticked box.
pub fn box_tick(color: Color) -> Paint {
    tick([(2.0, 5.3), (4.0, 7.3), (8.0, 2.7)], 10.0, color)
}

/// The mark before something done or found.
pub fn done_tick(color: Color) -> Paint {
    tick([(3.0, 7.4), (5.8, 10.2), (11.0, 4.4)], 14.0, color)
}

/// A dot in the middle of its box, 6 px and more with bigger text.
pub fn dot(color: Color) -> Paint {
    Rc::new(move |c, r| {
        let d = (6.0 * hyperpane::text::text_scale().max(1.0)).min(r.w);
        c.fill_round_rect(Rect::new(r.x + (r.w - d) / 2.0, r.y + (r.h - d) / 2.0, d, d), d / 2.0, color);
    })
}

/// A progress bar filled up to `done` (0 to 1).
pub fn progress(done: f32, p: &Palette) -> Paint {
    let (track, bar, edge) = (p.surface_alt, p.accent, p.edge);
    let outlined = p.surface_alt == p.bg;
    Rc::new(move |c, r| {
        let radius = r.h / 2.0;
        c.fill_round_rect(r, radius, track);
        c.save();
        c.clip_rect(Rect::new(r.x, r.y, r.w * done.clamp(0.0, 1.0), r.h));
        c.fill_round_rect(r, radius, bar);
        c.restore();
        // In a contrast theme the track is the window's colour: its outline shows how far there is to go.
        if outlined {
            c.stroke_round_rect(r, radius, edge, 1.0);
        }
    })
}
