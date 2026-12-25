//! Crisp native vector brand logos drawn directly through Hyperpane's `Canvas`.
//! Uses the exact official vector paths for every provider (Google Antigravity,
//! Claude, OpenCode, OpenRouter, Mistral AI, Groq, Google AI Studio, and Vercel),
//! plus Hearth's own emblem — sharp at every DPI (100%–200%+).

#[path = "svg_path.rs"]
mod svg_path;

use hearth_icon::{raster_mark, Look, Mark};
use self::svg_path::{build_path_from_segs, parse_svg_segments, SvgSeg};
use crate::theme::Palette;
use hearth_core::Provider;
use hyperpane::anim::mix;
use hyperpane::canvas::{crisp_rect, Canvas, Color, Fill, Image, Path, Rect};
use std::cell::RefCell;
use std::sync::OnceLock;

/// Official Claude AI starburst SVG path (`viewBox="0 0 24 24"`, `#D97757`).
pub(crate) const CLAUDE_SVG_D: &str = "m4.7144 15.9555 4.7174-2.6471.079-.2307-.079-.1275h-.2307l-.7893-.0486-2.6956-.0729-2.3375-.0971-2.2646-.1214-.5707-.1215-.5343-.7042.0546-.3522.4797-.3218.686.0608 1.5179.1032 2.2767.1578 1.6514.0972 2.4468.255h.3886l.0546-.1579-.1336-.0971-.1032-.0972L6.973 9.8356l-2.55-1.6879-1.3356-.9714-.7225-.4918-.3643-.4614-.1578-1.0078.6557-.7225.8803.0607.2246.0607.8925.686 1.9064 1.4754 2.4893 1.8336.3643.3035.1457-.1032.0182-.0728-.164-.2733-1.3539-2.4467-1.445-2.4893-.6435-1.032-.17-.6194c-.0607-.255-.1032-.4674-.1032-.7285L6.287.1335 6.6997 0l.9957.1336.419.3642.6192 1.4147 1.0018 2.2282 1.5543 3.0296.4553.8985.2429.8318.091.255h.1579v-.1457l.1275-1.706.2368-2.0947.2307-2.6957.0789-.7589.3764-.9107.7468-.4918.5828.2793.4797.686-.0668.4433-.2853 1.8517-.5586 2.9021-.3643 1.9429h.2125l.2429-.2429.9835-1.3053 1.6514-2.0643.7286-.8196.85-.9046.5464-.4311h1.0321l.759 1.1293-.34 1.1657-1.0625 1.3478-.8804 1.1414-1.2628 1.7-.7893 1.36.0729.1093.1882-.0183 2.8535-.607 1.5421-.2794 1.8396-.3157.8318.3886.091.3946-.3278.8075-1.967.4857-2.3072.4614-3.4364.8136-.0425.0304.0486.0607 1.5482.1457.6618.0364h1.621l3.0175.2247.7892.522.4736.6376-.079.4857-1.2142.6193-1.6393-.3886-3.825-.9107-1.3113-.3279h-.1822v.1093l1.0929 1.0686 2.0035 1.8092 2.5075 2.3314.1275.5768-.3218.4554-.34-.0486-2.2039-1.6575-.85-.7468-1.9246-1.621h-.1275v.17l.4432.6496 2.3436 3.5214.1214 1.0807-.17.3521-.6071.2125-.6679-.1214-1.3721-1.9246L14.38 17.959l-1.1414-1.9428-.1397.079-.674 7.2552-.3156.3703-.7286.2793-.6071-.4614-.3218-.7468.3218-1.4753.3886-1.9246.3157-1.53.2853-1.9004.17-.6314-.0121-.0425-.1397.0182-1.4328 1.9672-2.1796 2.9446-1.7243 1.8456-.4128.164-.7164-.3704.0667-.6618.4008-.5889 2.386-3.0357 1.4389-1.882.929-1.0868-.0062-.1579h-.0546l-6.3385 4.1164-1.1293.1457-.4857-.4554.0608-.7467.2307-.2429 1.9064-1.3114Z";

/// Official Google Antigravity logomark SVG path (`antigravity.google/favicon.svg`).
pub(crate) const ANTIGRAVITY_SVG_D: &str = "M89.6992 93.695C94.3659 97.195 101.366 94.8617 94.9492 88.445C75.6992 69.7783 79.7825 18.445 55.8659 18.445C31.9492 18.445 36.0325 69.7783 16.7825 88.445C9.78251 95.445 17.3658 97.195 22.0325 93.695C40.1159 81.445 38.9492 59.8617 55.8659 59.8617C72.7825 59.8617 71.6159 81.445 89.6992 93.695Z";

/// Official OpenRouter split-arrow SVG path (Simple Icons, `viewBox="0 0 24 24"`).
pub(crate) const OPENROUTER_SVG_D: &str = "M16.778 1.844v1.919q-.569-.026-1.138-.032-.708-.008-1.415.037c-1.93.126-4.023.728-6.149 2.237-2.911 2.066-2.731 1.95-4.14 2.75-.396.223-1.342.574-2.185.798-.841.225-1.753.333-1.751.333v4.229s.768.108 1.61.333c.842.224 1.789.575 2.185.799 1.41.798 1.228.683 4.14 2.75 2.126 1.509 4.22 2.11 6.148 2.236.88.058 1.716.041 2.555.005v1.918l7.222-4.168-7.222-4.17v2.176c-.86.038-1.611.065-2.278.021-1.364-.09-2.417-.357-3.979-1.465-2.244-1.593-2.866-2.027-3.68-2.508.889-.518 1.449-.906 3.822-2.59 1.56-1.109 2.614-1.377 3.978-1.466.667-.044 1.418-.017 2.278.02v2.176L24 6.014Z";

/// Vercel's triangle (Simple Icons, `viewBox="0 0 24 24"`).
pub(crate) const VERCEL_SVG_D: &str = "M12 1.608L24 22.392H0Z";

/// Official Groq geometric `g`-hook SVG path (`groq.svg`, `viewBox="0 0 24 24"`).
pub(crate) const GROQ_SVG_D: &str = "M12.036 2c-3.853-.035-7 3-7.036 6.781-.035 3.782 3.055 6.872 6.908 6.907h2.42v-2.566h-2.292c-2.407.028-4.38-1.866-4.408-4.23-.029-2.362 1.901-4.298 4.308-4.326h.1c2.407 0 4.358 1.915 4.365 4.278v6.305c0 2.342-1.944 4.25-4.323 4.279a4.375 4.375 0 01-3.033-1.252l-1.851 1.818A7 7 0 0012.029 22h.092c3.803-.056 6.858-3.083 6.879-6.816v-6.5C18.907 4.963 15.817 2 12.036 2z";

/// Official Google AI Studio outer rounded frame SVG path (`aistudio.svg`, `viewBox="0 0 24 24"`).
pub(crate) const AISTUDIO_FRAME_SVG_D: &str = "M9.921 4.196H6.328A2.705 2.705 0 003.623 6.9v11.362a2.705 2.705 0 002.705 2.705h11.363a2.705 2.705 0 002.705-2.705v-4.756l1.623-1.113v5.87a4.329 4.329 0 01-4.328 4.328H6.328A4.329 4.329 0 012 18.263V6.901a4.328 4.328 0 014.328-4.329h4.545l-.952 1.624z";

/// Official Google AI Studio Gemini 4-point spark SVG path (`aistudio.svg`, `viewBox="0 0 24 24"`).
pub(crate) const AISTUDIO_SPARK_SVG_D: &str = "M17.82 0c.145 0 .268.104.299.246a7 7 0 001.9 3.484 7 7 0 003.485 1.901c.142.031.246.154.246.3a.308.308 0 01-.246.298A7 7 0 0020.02 8.13a7 7 0 00-1.912 3.535.297.297 0 01-.288.238.297.297 0 01-.288-.238A7 7 0 0015.62 8.13a7 7 0 00-3.535-1.912.297.297 0 01-.238-.288c0-.14.1-.26.238-.288A7 7 0 0015.62 3.73 7.001 7.001 0 0017.521.246.308.308 0 0117.82 0z";

fn centered_square(r: Rect, pad_frac: f32) -> Rect {
    let size = r.w.min(r.h);
    let pad = size * pad_frac;
    let side = (size - pad * 2.0).max(1.0);
    Rect::new(r.x + (r.w - size) * 0.5 + pad, r.y + (r.h - size) * 0.5 + pad, side, side)
}

/// Hearth's emblem, the same picture as its icon.
pub fn draw_hearth_emblem(c: &mut dyn Canvas, r: Rect) {
    draw_mark(c, r, Mark::Hearth);
}

pub fn draw_anvil_emblem(c: &mut dyn Canvas, r: Rect) {
    draw_mark(c, r, Mark::Anvil);
}

/// A mark on its black tile, made once for each size it has on this screen.
fn draw_mark(c: &mut dyn Canvas, r: Rect, mark: Mark) {
    thread_local! {
        static MADE: RefCell<Vec<((Mark, u32), Image)>> = const { RefCell::new(Vec::new()) };
    }
    let r = centered_square(r, 0.0);
    let scale = c.pixel_grid().map_or(1.0, |t| t.sx);
    let size = ((r.w * scale).round() as u32).clamp(8, 256);
    // On whole pixels: between two of them, the thin line round the tile is lost on one side.
    let side = size as f32 / scale;
    let r = if size as f32 >= r.w * scale - 1.0 { crisp_rect(c, Rect::new(r.x, r.y, side, side)) } else { r };
    MADE.with_borrow_mut(|made| {
        let at = made.iter().position(|(key, _)| *key == (mark, size)).unwrap_or_else(|| {
            made.push(((mark, size), Image::new(size, size, raster_mark(mark, Look::Night, size))));
            made.len() - 1
        });
        c.draw_image(&made[at].1, r);
    });
}

/// Official Google Antigravity ascending arch logomark (`antigravity.google/favicon.svg`)
/// in the colours of the app's own icon.
pub fn draw_antigravity_logo(c: &mut dyn Canvas, r: Rect) {
    let target = centered_square(r, 0.03);
    static SEGS: OnceLock<Vec<SvgSeg>> = OnceLock::new();
    let segs = SEGS.get_or_init(|| parse_svg_segments(ANTIGRAVITY_SVG_D));
    let path = build_path_from_segs(segs, (11.0, 12.0, 89.0, 89.0), target);

    // Warm from left to right, then blue over it from the middle down, as Antigravity's own icon has it.
    let warm = [(0.25, 0x4FBF86), (0.33, 0x9CCB52), (0.39, 0xD3B430), (0.49, 0xE98A34), (0.59, 0xF5613A), (0.68, 0xF2464A), (0.76, 0xD9507A)];
    let blue = [(0.02, 0), (0.17, 51), (0.23, 92), (0.30, 135), (0.37, 184), (0.44, 219), (0.54, 255)];
    let at = |x: f32, y: f32| (target.x + target.w * x, target.y + target.h * y);
    let warm = warm.map(|(t, ink)| (t, Color::hex(ink))).to_vec();
    let blue = blue.map(|(t, alpha)| (t, Color::hex(0x3D90FB).alpha(alpha))).to_vec();
    c.fill_path_with(&path, &Fill::Linear { from: at(0.039, 0.5), to: at(0.966, 0.5), stops: warm });
    c.fill_path_with(&path, &Fill::Linear { from: at(0.5, 0.072), to: at(0.5, 0.934), stops: blue });
}

/// Official Claude AI starburst logo (`viewBox="0 0 24 24"`, `#D97757`).
pub fn draw_claude_logo(c: &mut dyn Canvas, r: Rect) {
    let target = centered_square(r, 0.04);
    static SEGS: OnceLock<Vec<SvgSeg>> = OnceLock::new();
    let segs = SEGS.get_or_init(|| parse_svg_segments(CLAUDE_SVG_D));
    let path = build_path_from_segs(segs, (0.0, 0.0, 24.0, 24.0), target);
    c.fill_path(&path, Color::hex(0xD97757));
}

/// Official OpenCode favicon (`opencode.ai/favicon.svg`, `viewBox="0 0 512 512"`):
/// dark rounded tile with subtle border, inner gray counter block, and crisp 4-bar white `O`-frame.
pub fn draw_opencode_logo(c: &mut dyn Canvas, r: Rect) {
    let s = r.w.min(r.h);
    let ox = r.x + (r.w - s) * 0.5;
    let oy = r.y + (r.h - s) * 0.5;
    let tile = Rect::new(ox + 0.5, oy + 0.5, (s - 1.0).max(1.0), (s - 1.0).max(1.0));
    let rad = (s * 0.18).max(2.0);
    c.fill_round_rect(tile, rad, Color::hex(0x131010));
    c.stroke_round_rect(tile, rad, Color::hex(0x2C2828), 1.0);

    let sc = s / 512.0;
    let rect = |x: f32, y: f32, w: f32, h: f32| Rect::new(ox + x * sc, oy + y * sc, w * sc, h * sc);

    // Lower inner gray counter block (#5A5858)
    c.fill_rect(rect(192.0, 224.0, 128.0, 128.0), Color::hex(0x5A5858));

    // White outer O-frame as 4 crisp non-overlapping bars (zero winding-rule ambiguity)
    let white = Color::hex(0xFFFFFF);
    c.fill_rect(rect(128.0, 96.0, 256.0, 64.0), white);
    c.fill_rect(rect(128.0, 352.0, 256.0, 64.0), white);
    c.fill_rect(rect(128.0, 160.0, 64.0, 192.0), white);
    c.fill_rect(rect(320.0, 160.0, 64.0, 192.0), white);
}

/// Official OpenRouter split-arrow mark (Simple Icons, `viewBox="0 0 24 24"`)
/// rendered with a purple-violet linear gradient for crisp contrast on dark surfaces.
pub fn draw_openrouter_logo(c: &mut dyn Canvas, r: Rect) {
    let target = centered_square(r, 0.04);
    static SEGS: OnceLock<Vec<SvgSeg>> = OnceLock::new();
    let segs = SEGS.get_or_init(|| parse_svg_segments(OPENROUTER_SVG_D));
    let path = build_path_from_segs(segs, (0.0, 0.0, 24.0, 24.0), target);
    c.fill_path_with(
        &path,
        &Fill::Linear {
            from: (target.x, target.y),
            to: (target.x + target.w, target.y + target.h),
            stops: vec![
                (0.00, Color::hex(0xC4B5FD)),
                (0.50, Color::hex(0x8B5CF6)),
                (1.00, Color::hex(0x6D28D9)),
            ],
        },
    );
}

/// Official Mistral AI 5-band warm rainbow pixel mosaic (`mistral-color.svg`, `viewBox="0 0 24 24"`).
pub fn draw_mistral_logo(c: &mut dyn Canvas, r: Rect) {
    let target = centered_square(r, 0.04);
    let sc = target.w / 24.0;
    let bands: &[(f32, f32, f32, f32, u32)] = &[
        // Row 0 (#FFD800)
        (3.428, 3.4, 3.429, 3.428, 0xFFD800),
        (17.142, 3.4, 3.43, 3.428, 0xFFD800),
        // Row 1 (#FFAF00)
        (3.428, 6.828, 6.857, 3.429, 0xFFAF00),
        (13.714, 6.828, 6.857, 3.429, 0xFFAF00),
        // Row 2 (#FF8205)
        (3.428, 10.258, 17.144, 3.428, 0xFF8205),
        // Row 3 (#FA500F)
        (3.428, 13.686, 3.429, 3.428, 0xFA500F),
        (10.286, 13.686, 3.429, 3.428, 0xFA500F),
        (17.142, 13.686, 3.43, 3.428, 0xFA500F),
        // Row 4 (#E10500)
        (0.0, 17.114, 10.286, 3.429, 0xE10500),
        (13.714, 17.114, 10.286, 3.429, 0xE10500),
    ];
    for &(x, y, w, h, hex) in bands {
        c.fill_rect(
            Rect::new(
                target.x + x * sc,
                target.y + y * sc,
                (w * sc).max(0.5),
                (h * sc + 0.25).max(0.5),
            ),
            Color::hex(hex),
        );
    }
}

/// Official Groq geometric `g`-hook mark (`groq.svg`, `viewBox="0 0 24 24"`, `#F55036`).
pub fn draw_groq_logo(c: &mut dyn Canvas, r: Rect) {
    let target = centered_square(r, 0.04);
    static SEGS: OnceLock<Vec<SvgSeg>> = OnceLock::new();
    let segs = SEGS.get_or_init(|| parse_svg_segments(GROQ_SVG_D));
    let path = build_path_from_segs(segs, (0.0, 0.0, 24.0, 24.0), target);
    c.fill_path(&path, Color::hex(0xF55036));
}

/// Vercel's triangle, white on the dark theme as Vercel draws it.
pub fn draw_vercel_logo(c: &mut dyn Canvas, r: Rect) {
    let target = centered_square(r, 0.06);
    static SEGS: OnceLock<Vec<SvgSeg>> = OnceLock::new();
    let segs = SEGS.get_or_init(|| parse_svg_segments(VERCEL_SVG_D));
    let path = build_path_from_segs(segs, (0.0, 0.0, 24.0, 24.0), target);
    c.fill_path(&path, Color::hex(0xF4F5F7));
}

/// An added platform has no logo Hearth knows: its first letter, on a tile.
fn draw_initial(c: &mut dyn Canvas, r: Rect, name: &str) {
    let tile = centered_square(r, 0.04);
    c.fill_round_rect(tile, tile.w * 0.26, Color::hex(0x2C3347));
    let first: String = name.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().collect()).unwrap_or_default();
    // Shaping scales by the zoom, which the tile has already.
    let run = hyperpane::text::shape(crate::theme::fonts().sans_semi, tile.h * 0.68 / crate::theme::zoom(), &first);
    c.draw_text(&run, tile.x + (tile.w - run.width) / 2.0, tile.y + tile.h * 0.74, Color::hex(0xB9C6EA));
}

/// Official Google AI Studio mark (`aistudio.svg`, `viewBox="0 0 24 24"`):
/// blue rounded code frame plus the Gemini 4-point concave spark in the top-right corner.
pub fn draw_google_api_logo(c: &mut dyn Canvas, r: Rect) {
    let target = centered_square(r, 0.03);
    static FRAME_SEGS: OnceLock<Vec<SvgSeg>> = OnceLock::new();
    static SPARK_SEGS: OnceLock<Vec<SvgSeg>> = OnceLock::new();
    let frame_segs = FRAME_SEGS.get_or_init(|| parse_svg_segments(AISTUDIO_FRAME_SVG_D));
    let spark_segs = SPARK_SEGS.get_or_init(|| parse_svg_segments(AISTUDIO_SPARK_SVG_D));
    let frame_path = build_path_from_segs(frame_segs, (0.0, 0.0, 24.0, 24.0), target);
    let spark_path = build_path_from_segs(spark_segs, (0.0, 0.0, 24.0, 24.0), target);

    c.fill_path_with(
        &frame_path,
        &Fill::Linear {
            from: (target.x + target.w * 0.1, target.y + target.h * 0.9),
            to: (target.x + target.w * 0.85, target.y + target.h * 0.15),
            stops: vec![
                (0.0, Color::hex(0x4285F4)),
                (1.0, Color::hex(0x60A5FA)),
            ],
        },
    );
    c.fill_path_with(
        &spark_path,
        &Fill::Linear {
            from: (target.x + target.w * 0.50, target.y + target.h * 0.48),
            to: (target.x + target.w * 0.98, target.y + target.h * 0.02),
            stops: vec![
                (0.00, Color::hex(0x3186FF)),
                (0.50, Color::hex(0x38BDF8)),
                (1.00, Color::hex(0x34A853)),
            ],
        },
    );
}

/// Sleek 3-dot Hearth Ember pulse animation for active/waiting agent responses.
pub fn draw_hearth_pulse_dots(c: &mut dyn Canvas, r: Rect, phase: f32, p: &Palette) {
    let cy = r.y + r.h * 0.5;
    let spacing = 9.0;
    let cx0 = r.x + r.w * 0.5 - spacing;
    for i in 0..3 {
        let wave = ((phase - i as f32 * 0.85).sin() * 0.5 + 0.5).powf(1.4);
        let rad = 2.0 + wave * 1.45;
        let cx = cx0 + i as f32 * spacing;
        // Slate, ember, then hot, each running into the next.
        let col = if wave < 0.5 {
            mix(Color::hex(0x4A5364), p.accent, wave * 2.0)
        } else {
            mix(p.accent, Color::hex(0xFFD08A), wave * 2.0 - 1.0)
        };
        let alpha = (110.0 + wave * 145.0).round().clamp(0.0, 255.0) as u8;
        c.fill_round_rect(
            Rect::new(cx - rad, cy - rad, rad * 2.0, rad * 2.0),
            rad,
            col.alpha(alpha),
        );
    }
}

/// Alias to the official Google Antigravity logo for all Google/Antigravity UI slots.
#[cfg(test)]
pub fn draw_gemini_spark(c: &mut dyn Canvas, r: Rect) {
    draw_antigravity_logo(c, r);
}

/// Alias to the official Claude starburst logo for all Claude/Anthropic UI slots.
#[cfg(test)]
pub fn draw_claude_burst(c: &mut dyn Canvas, r: Rect) {
    draw_claude_logo(c, r);
}

/// Unified crisp vector logo dispatcher for every Hearth provider.
pub fn draw_provider_logo(c: &mut dyn Canvas, r: Rect, provider: Provider) {
    match provider {
        Provider::Google => draw_antigravity_logo(c, r),
        Provider::Anthropic => draw_claude_logo(c, r),
        Provider::OpenCode => draw_opencode_logo(c, r),
        Provider::OpenRouter => draw_openrouter_logo(c, r),
        Provider::Mistral => draw_mistral_logo(c, r),
        Provider::Groq => draw_groq_logo(c, r),
        Provider::GoogleApi => draw_google_api_logo(c, r),
        Provider::Vercel => draw_vercel_logo(c, r),
        Provider::Added(p) => draw_initial(c, r, p.name()),
    }
}

/// Alias for compact provider icon slots (`draw_provider_badge`).
#[allow(dead_code)]
pub fn draw_provider_badge(c: &mut dyn Canvas, r: Rect, provider: Provider) {
    draw_provider_logo(c, r, provider);
}

/// Official-style 4-color Google "G" mark (kept for compatibility & logo gallery tests).
#[allow(dead_code)]
pub fn draw_google_g(c: &mut dyn Canvas, r: Rect) {
    let size = r.w.min(r.h);
    let cx = r.x + r.w * 0.5;
    let cy = r.y + r.h * 0.5;
    let r_out = size * 0.46;
    let r_in = size * 0.27;

    fill_arc_ring(c, cx, cy, r_in, r_out, -148.0, -40.0, Color::hex(0xEA4335));
    fill_arc_ring(c, cx, cy, r_in, r_out, 146.0, 214.0, Color::hex(0xFBBC05));
    fill_arc_ring(c, cx, cy, r_in, r_out, 42.0, 148.0, Color::hex(0x34A853));
    fill_arc_ring(c, cx, cy, r_in, r_out, -6.0, 44.0, Color::hex(0x4285F4));

    let bar_h = r_out - r_in;
    let bar = Rect::new(cx, cy - bar_h * 0.48, r_out * 0.98, bar_h * 0.96);
    c.fill_round_rect(bar, bar_h * 0.12, Color::hex(0x4285F4));
}

/// Anthropic mark alias routed to the official Claude starburst for consistent visual identity.
#[allow(dead_code)]
pub fn draw_anthropic_mark(c: &mut dyn Canvas, r: Rect) {
    draw_claude_logo(c, r);
}

#[allow(dead_code)]
fn fill_arc_ring(
    c: &mut dyn Canvas,
    cx: f32,
    cy: f32,
    r_in: f32,
    r_out: f32,
    deg_start: f32,
    deg_end: f32,
    color: Color,
) {
    let steps = 16usize;
    let a0 = deg_start.to_radians();
    let a1 = deg_end.to_radians();
    let mut path = Path::new();
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let a = a0 + (a1 - a0) * t;
        let (sa, ca) = a.sin_cos();
        let px = cx + ca * r_out;
        let py = cy + sa * r_out;
        if i == 0 {
            path.move_to(px, py);
        } else {
            path.line_to(px, py);
        }
    }
    for i in (0..=steps).rev() {
        let t = i as f32 / steps as f32;
        let a = a0 + (a1 - a0) * t;
        let (sa, ca) = a.sin_cos();
        path.line_to(cx + ca * r_in, cy + sa * r_in);
    }
    path.close();
    c.fill_path(&path, color);
}

#[cfg(test)]
mod path_tests {
    use super::*;

    fn assert_segs_in_bounds(name: &str, d: &str, min_x: f32, min_y: f32, max_x: f32, max_y: f32) {
        let segs = parse_svg_segments(d);
        assert!(
            segs.len() >= 4,
            "{name}: expected >=4 parsed segments, got {}",
            segs.len()
        );
        let mut saw_close = false;
        let check = |x: f32, y: f32| {
            assert!(
                x.is_finite() && y.is_finite(),
                "{name}: non-finite coord ({x}, {y})"
            );
            assert!(
                x >= min_x && x <= max_x && y >= min_y && y <= max_y,
                "{name}: coord ({x}, {y}) outside [{min_x}..{max_x}, {min_y}..{max_y}]"
            );
        };
        for seg in &segs {
            match *seg {
                SvgSeg::Move(x, y) | SvgSeg::Line(x, y) => check(x, y),
                SvgSeg::Cubic(x1, y1, x2, y2, x, y) => {
                    check(x1, y1);
                    check(x2, y2);
                    check(x, y);
                }
                SvgSeg::Close => saw_close = true,
            }
        }
        assert!(saw_close, "{name}: expected closing Z/z segment");
    }

    #[test]
    fn parses_all_official_brand_svg_paths_in_viewbox() {
        assert_segs_in_bounds("claude", CLAUDE_SVG_D, -0.5, -0.5, 24.5, 24.5);
        assert_segs_in_bounds("antigravity", ANTIGRAVITY_SVG_D, 9.0, 10.0, 102.0, 99.0);
        assert_segs_in_bounds("openrouter", OPENROUTER_SVG_D, -0.5, -0.5, 24.5, 24.5);
        assert_segs_in_bounds("groq", GROQ_SVG_D, -0.5, -0.5, 24.5, 24.5);
        assert_segs_in_bounds("aistudio_frame", AISTUDIO_FRAME_SVG_D, -0.5, -0.5, 24.5, 24.5);
        assert_segs_in_bounds("aistudio_spark", AISTUDIO_SPARK_SVG_D, -0.5, -0.5, 24.5, 24.5);
    }
}
