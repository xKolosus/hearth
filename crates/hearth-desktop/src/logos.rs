//! Crisp native vector brand logos drawn directly through Hyperpane's `Canvas`.
//! Uses the exact official vector paths for Claude (Anthropic) and Google Antigravity,
//! plus Hearth's Forged `H`-Gate emblem — sharp at every DPI (100%–200%+).

use crate::theme::Palette;
use hearth_core::Provider;
use hyperpane::canvas::{Canvas, Color, Fill, Path, Rect};
use std::f32::consts::PI;
use std::sync::OnceLock;

/// Official Claude AI starburst SVG path (`viewBox="0 0 24 24"`, `#D97757`).
const CLAUDE_SVG_D: &str = "m4.7144 15.9555 4.7174-2.6471.079-.2307-.079-.1275h-.2307l-.7893-.0486-2.6956-.0729-2.3375-.0971-2.2646-.1214-.5707-.1215-.5343-.7042.0546-.3522.4797-.3218.686.0608 1.5179.1032 2.2767.1578 1.6514.0972 2.4468.255h.3886l.0546-.1579-.1336-.0971-.1032-.0972L6.973 9.8356l-2.55-1.6879-1.3356-.9714-.7225-.4918-.3643-.4614-.1578-1.0078.6557-.7225.8803.0607.2246.0607.8925.686 1.9064 1.4754 2.4893 1.8336.3643.3035.1457-.1032.0182-.0728-.164-.2733-1.3539-2.4467-1.445-2.4893-.6435-1.032-.17-.6194c-.0607-.255-.1032-.4674-.1032-.7285L6.287.1335 6.6997 0l.9957.1336.419.3642.6192 1.4147 1.0018 2.2282 1.5543 3.0296.4553.8985.2429.8318.091.255h.1579v-.1457l.1275-1.706.2368-2.0947.2307-2.6957.0789-.7589.3764-.9107.7468-.4918.5828.2793.4797.686-.0668.4433-.2853 1.8517-.5586 2.9021-.3643 1.9429h.2125l.2429-.2429.9835-1.3053 1.6514-2.0643.7286-.8196.85-.9046.5464-.4311h1.0321l.759 1.1293-.34 1.1657-1.0625 1.3478-.8804 1.1414-1.2628 1.7-.7893 1.36.0729.1093.1882-.0183 2.8535-.607 1.5421-.2794 1.8396-.3157.8318.3886.091.3946-.3278.8075-1.967.4857-2.3072.4614-3.4364.8136-.0425.0304.0486.0607 1.5482.1457.6618.0364h1.621l3.0175.2247.7892.522.4736.6376-.079.4857-1.2142.6193-1.6393-.3886-3.825-.9107-1.3113-.3279h-.1822v.1093l1.0929 1.0686 2.0035 1.8092 2.5075 2.3314.1275.5768-.3218.4554-.34-.0486-2.2039-1.6575-.85-.7468-1.9246-1.621h-.1275v.17l.4432.6496 2.3436 3.5214.1214 1.0807-.17.3521-.6071.2125-.6679-.1214-1.3721-1.9246L14.38 17.959l-1.1414-1.9428-.1397.079-.674 7.2552-.3156.3703-.7286.2793-.6071-.4614-.3218-.7468.3218-1.4753.3886-1.9246.3157-1.53.2853-1.9004.17-.6314-.0121-.0425-.1397.0182-1.4328 1.9672-2.1796 2.9446-1.7243 1.8456-.4128.164-.7164-.3704.0667-.6618.4008-.5889 2.386-3.0357 1.4389-1.882.929-1.0868-.0062-.1579h-.0546l-6.3385 4.1164-1.1293.1457-.4857-.4554.0608-.7467.2307-.2429 1.9064-1.3114Z";

/// Official Google Antigravity logomark SVG path (from `antigravity.google/favicon.svg`,
/// inner bounds x: 13..98, y: 18..96).
const ANTIGRAVITY_SVG_D: &str = "M89.6992 93.695C94.3659 97.195 101.366 94.8617 94.9492 88.445C75.6992 69.7783 79.7825 18.445 55.8659 18.445C31.9492 18.445 36.0325 69.7783 16.7825 88.445C9.78251 95.445 17.3658 97.195 22.0325 93.695C40.1159 81.445 38.9492 59.8617 55.8659 59.8617C72.7825 59.8617 71.6159 81.445 89.6992 93.695Z";

/// Hearth Forged `H`-Gate emblem (matches `crates/hearth-icon/src/lib.rs`):
/// crisp chamfered dark obsidian tile with brushed-steel rim, two heavy beveled
/// titanium-steel architectural `H` pillars, and a glowing molten ember crossbar slit.
pub fn draw_hearth_emblem(c: &mut dyn Canvas, r: Rect, _p: &Palette) {
    let s = r.w.min(r.h);
    let ox = r.x + (r.w - s) * 0.5;
    let oy = r.y + (r.h - s) * 0.5;
    let px = |nx: f32| ox + nx * 0.01 * s;
    let py = |ny: f32| oy + ny * 0.01 * s;
    let poly = |pts: &[(f32, f32)]| {
        let mut path = Path::new();
        for (i, &(nx, ny)) in pts.iter().enumerate() {
            if i == 0 {
                path.move_to(px(nx), py(ny));
            } else {
                path.line_to(px(nx), py(ny));
            }
        }
        path.close();
        path
    };

    // 1. Chamfered dark obsidian tile (#13161D -> #0A0C10) with thin brushed-steel rim (#3F4858)
    let tile = poly(&[
        (16.0, 4.0),
        (84.0, 4.0),
        (96.0, 16.0),
        (96.0, 84.0),
        (84.0, 96.0),
        (16.0, 96.0),
        (4.0, 84.0),
        (4.0, 16.0),
    ]);
    c.fill_path_with(
        &tile,
        &Fill::Linear {
            from: (px(50.0), py(4.0)),
            to: (px(50.0), py(96.0)),
            stops: vec![
                (0.0, Color::hex(0x13161D)),
                (1.0, Color::hex(0x0A0C10)),
            ],
        },
    );
    c.stroke_path(&tile, Color::hex(0x3F4858), (s * 0.048).max(1.0));

    // 2. Soft warm radial-feel ember glow behind the center crossbar (#E86F24)
    c.fill_round_rect(
        Rect::new(px(26.0), py(32.0), px(74.0) - px(26.0), py(68.0) - py(32.0)),
        (s * 0.14).max(2.0),
        Color::hex(0xE86F24).alpha(26),
    );
    c.fill_round_rect(
        Rect::new(px(32.0), py(39.0), px(68.0) - px(32.0), py(61.0) - py(39.0)),
        (s * 0.08).max(1.5),
        Color::hex(0xE86F24).alpha(50),
    );

    // 3. Forged dark steel crossbar housing bridging the pillars
    c.fill_rect(
        Rect::new(px(35.0), py(42.5), px(65.0) - px(35.0), py(57.5) - py(42.5)),
        Color::hex(0x3A3D48),
    );

    // 4. Heavy beveled titanium-steel architectural `H` pillars with crisp forged serifs
    // Left pillar — light left facet (#96A0B2 -> #677082) + shaded right facet (#5A6374 -> #363C48)
    let left_light = poly(&[
        (21.0, 20.0),
        (31.0, 20.0),
        (31.0, 80.0),
        (21.0, 80.0),
        (24.0, 75.0),
        (24.0, 25.0),
    ]);
    c.fill_path_with(
        &left_light,
        &Fill::Linear {
            from: (px(26.0), py(20.0)),
            to: (px(26.0), py(80.0)),
            stops: vec![
                (0.0, Color::hex(0x96A0B2)),
                (1.0, Color::hex(0x677082)),
            ],
        },
    );
    let left_shade = poly(&[
        (31.0, 20.0),
        (41.0, 20.0),
        (38.0, 25.0),
        (38.0, 75.0),
        (41.0, 80.0),
        (31.0, 80.0),
    ]);
    c.fill_path_with(
        &left_shade,
        &Fill::Linear {
            from: (px(36.0), py(20.0)),
            to: (px(36.0), py(80.0)),
            stops: vec![
                (0.0, Color::hex(0x5A6374)),
                (1.0, Color::hex(0x363C48)),
            ],
        },
    );

    // Right pillar — light left facet (#96A0B2 -> #677082) + shaded right facet (#5A6374 -> #363C48)
    let right_light = poly(&[
        (59.0, 20.0),
        (69.0, 20.0),
        (69.0, 80.0),
        (59.0, 80.0),
        (62.0, 75.0),
        (62.0, 25.0),
    ]);
    c.fill_path_with(
        &right_light,
        &Fill::Linear {
            from: (px(64.0), py(20.0)),
            to: (px(64.0), py(80.0)),
            stops: vec![
                (0.0, Color::hex(0x96A0B2)),
                (1.0, Color::hex(0x677082)),
            ],
        },
    );
    let right_shade = poly(&[
        (69.0, 20.0),
        (79.0, 20.0),
        (76.0, 25.0),
        (76.0, 75.0),
        (79.0, 80.0),
        (69.0, 80.0),
    ]);
    c.fill_path_with(
        &right_shade,
        &Fill::Linear {
            from: (px(74.0), py(20.0)),
            to: (px(74.0), py(80.0)),
            stops: vec![
                (0.0, Color::hex(0x5A6374)),
                (1.0, Color::hex(0x363C48)),
            ],
        },
    );

    // Warm molten bounce on inner pillar faces beside the ember crossbar
    c.fill_rect(
        Rect::new(px(34.5), py(38.0), px(38.0) - px(34.5), py(62.0) - py(38.0)),
        Color::hex(0xFF8630).alpha(58),
    );
    c.fill_rect(
        Rect::new(px(62.0), py(38.0), px(65.5) - px(62.0), py(62.0) - py(38.0)),
        Color::hex(0xFF8630).alpha(58),
    );

    // 5. Molten ember crossbar slit (#C84E18 -> #FF993A -> #FFE7B8 hot white-gold center)
    let slit = poly(&[
        (34.0, 45.8),
        (66.0, 45.8),
        (66.0, 54.2),
        (34.0, 54.2),
    ]);
    c.fill_path_with(
        &slit,
        &Fill::Linear {
            from: (px(34.0), py(50.0)),
            to: (px(66.0), py(50.0)),
            stops: vec![
                (0.00, Color::hex(0xC84E18)),
                (0.24, Color::hex(0xFF993A)),
                (0.50, Color::hex(0xFFE7B8)),
                (0.76, Color::hex(0xFF993A)),
                (1.00, Color::hex(0xC84E18)),
            ],
        },
    );
    // Crisp white-gold inner filament for instant readability at 16-24px
    c.fill_rect(
        Rect::new(
            px(39.0),
            py(48.3),
            px(61.0) - px(39.0),
            (py(51.7) - py(48.3)).max(1.0),
        ),
        Color::hex(0xFFE7B8).alpha(215),
    );
}

/// Official Google Antigravity ascending arch logomark (exact cubic-bezier path from
/// `antigravity.google/favicon.svg`, cached once for zero-parse-overhead painting) with its
/// authentic 4-color Google spectral sweep.
pub fn draw_antigravity_logo(c: &mut dyn Canvas, r: Rect) {
    let size = r.w.min(r.h);
    let pad = size * 0.03;
    let target = Rect::new(
        r.x + (r.w - size) * 0.5 + pad,
        r.y + (r.h - size) * 0.5 + pad,
        (size - pad * 2.0).max(1.0),
        (size - pad * 2.0).max(1.0),
    );
    static SEGS: OnceLock<Vec<SvgSeg>> = OnceLock::new();
    let segs = SEGS.get_or_init(|| parse_svg_segments(ANTIGRAVITY_SVG_D));
    let path = build_path_from_segs(segs, (11.0, 12.0, 89.0, 89.0), target);

    c.fill_path_with(
        &path,
        &Fill::Linear {
            from: (target.x + target.w * 0.14, target.y + target.h * 0.88),
            to: (target.x + target.w * 0.86, target.y + target.h * 0.24),
            stops: vec![
                (0.00, Color::hex(0xEA4335)),
                (0.24, Color::hex(0xFBBC04)),
                (0.46, Color::hex(0x34A853)),
                (0.72, Color::hex(0x4285F4)),
                (1.00, Color::hex(0x3186FF)),
            ],
        },
    );
}

/// Official Claude AI starburst logo (exact `viewBox="0 0 24 24"` SVG path in `#D97757`,
/// pre-parsed once into cached vector segments so scrolling dozens of rows stays silky smooth).
pub fn draw_claude_logo(c: &mut dyn Canvas, r: Rect) {
    let size = r.w.min(r.h);
    let pad = size * 0.04;
    let target = Rect::new(
        r.x + (r.w - size) * 0.5 + pad,
        r.y + (r.h - size) * 0.5 + pad,
        (size - pad * 2.0).max(1.0),
        (size - pad * 2.0).max(1.0),
    );
    static SEGS: OnceLock<Vec<SvgSeg>> = OnceLock::new();
    let segs = SEGS.get_or_init(|| parse_svg_segments(CLAUDE_SVG_D));
    let path = build_path_from_segs(segs, (0.0, 0.0, 24.0, 24.0), target);
    c.fill_path(&path, Color::hex(0xD97757));
}

/// Sleek 3-dot Hearth Ember pulse animation for active/waiting agent responses
/// (replaces the heavy orange bordered box with a calm molten-titanium breathing rhythm).
pub fn draw_hearth_pulse_dots(c: &mut dyn Canvas, r: Rect, phase: f32, p: &Palette) {
    let cy = r.y + r.h * 0.5;
    let spacing = 9.0;
    let cx0 = r.x + r.w * 0.5 - spacing;
    for i in 0..3 {
        let wave = ((phase - i as f32 * 0.85).sin() * 0.5 + 0.5).powf(1.4);
        let rad = 2.0 + wave * 1.45;
        let cx = cx0 + i as f32 * spacing;
        let col = if wave > 0.72 {
            Color::hex(0xFFD08A)
        } else if wave > 0.35 {
            p.accent
        } else {
            Color::hex(0x4A5364)
        };
        let alpha = (110.0 + wave * 145.0).round().clamp(0.0, 255.0) as u8;
        if wave > 0.45 {
            let glow = rad + 2.2;
            c.fill_round_rect(
                Rect::new(cx - glow, cy - glow, glow * 2.0, glow * 2.0),
                glow,
                p.accent.alpha((wave * 70.0) as u8),
            );
        }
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

/// Unified crisp vector logo dispatcher for all 7 Hearth providers.
pub fn draw_provider_logo(c: &mut dyn Canvas, r: Rect, provider: Provider) {
    match provider {
        Provider::Google => draw_antigravity_logo(c, r),
        Provider::Anthropic => draw_claude_logo(c, r),
        Provider::OpenCode => draw_opencode_logo(c, r),
        Provider::OpenRouter => draw_openrouter_logo(c, r),
        Provider::Mistral => draw_mistral_logo(c, r),
        Provider::Groq => draw_groq_logo(c, r),
        Provider::GoogleApi => draw_google_api_logo(c, r),
    }
}

/// Alias for compact provider icon slots (`draw_provider_badge`).
#[allow(dead_code)]
pub fn draw_provider_badge(c: &mut dyn Canvas, r: Rect, provider: Provider) {
    draw_provider_logo(c, r, provider);
}

/// OpenCode vector mark: crisp slate-cyan terminal prompt (`>_`) in a subtle rounded tile.
pub fn draw_opencode_logo(c: &mut dyn Canvas, r: Rect) {
    let s = r.w.min(r.h);
    let ox = r.x + (r.w - s) * 0.5;
    let oy = r.y + (r.h - s) * 0.5;
    let bg_rect = Rect::new(ox + s * 0.06, oy + s * 0.12, s * 0.88, s * 0.76);
    c.fill_round_rect(bg_rect, (s * 0.18).max(2.0), Color::hex(0x112430));
    c.stroke_round_rect(
        bg_rect,
        (s * 0.18).max(2.0),
        Color::hex(0x38BDF8).alpha(165),
        (s * 0.06).max(1.0),
    );
    let mut chevron = Path::new();
    chevron.move_to(ox + s * 0.24, oy + s * 0.34);
    chevron.line_to(ox + s * 0.46, oy + s * 0.50);
    chevron.line_to(ox + s * 0.24, oy + s * 0.66);
    c.stroke_path(&chevron, Color::hex(0x38BDF8), (s * 0.10).max(1.4));
    let mut under = Path::new();
    under.move_to(ox + s * 0.52, oy + s * 0.66);
    under.line_to(ox + s * 0.76, oy + s * 0.66);
    c.stroke_path(&under, Color::hex(0xBAE6FD), (s * 0.10).max(1.4));
}

/// OpenRouter vector mark: calm soft violet split-routing graph (1 input node -> 2 routed nodes).
pub fn draw_openrouter_logo(c: &mut dyn Canvas, r: Rect) {
    let s = r.w.min(r.h);
    let ox = r.x + (r.w - s) * 0.5;
    let oy = r.y + (r.h - s) * 0.5;
    let violet = Color::hex(0xA78BFA);
    let bright = Color::hex(0xDDD6FE);
    let stroke_w = (s * 0.095).max(1.2);
    let mut top = Path::new();
    top.move_to(ox + s * 0.22, oy + s * 0.50);
    top.cubic_to(
        ox + s * 0.44,
        oy + s * 0.50,
        ox + s * 0.48,
        oy + s * 0.26,
        ox + s * 0.76,
        oy + s * 0.26,
    );
    c.stroke_path(&top, violet, stroke_w);
    let mut bot = Path::new();
    bot.move_to(ox + s * 0.22, oy + s * 0.50);
    bot.cubic_to(
        ox + s * 0.44,
        oy + s * 0.50,
        ox + s * 0.48,
        oy + s * 0.74,
        ox + s * 0.76,
        oy + s * 0.74,
    );
    c.stroke_path(&bot, violet.alpha(200), stroke_w);
    let dot = |c: &mut dyn Canvas, nx: f32, ny: f32, rad: f32, col: Color| {
        let rr = (s * rad).max(1.5);
        c.fill_round_rect(
            Rect::new(ox + s * nx - rr, oy + s * ny - rr, rr * 2.0, rr * 2.0),
            rr,
            col,
        );
    };
    dot(c, 0.20, 0.50, 0.12, bright);
    dot(c, 0.78, 0.26, 0.11, violet);
    dot(c, 0.78, 0.74, 0.11, violet);
}

/// Mistral vector mark: stepped geometric warm-amber M bars.
pub fn draw_mistral_logo(c: &mut dyn Canvas, r: Rect) {
    let s = r.w.min(r.h);
    let ox = r.x + (r.w - s) * 0.5;
    let oy = r.y + (r.h - s) * 0.5;
    let unit = s * 0.16;
    let x0 = ox + (s - unit * 5.0) * 0.5;
    let y0 = oy + (s - unit * 4.5) * 0.5;
    let h_bar = unit * 0.78;
    let gap_y = unit * 0.90;
    let bars: &[(f32, f32, f32, Color)] = &[
        (0.0, 0.0, 1.0, Color::hex(0xFCD34D)),
        (4.0, 0.0, 1.0, Color::hex(0xFCD34D)),
        (0.0, 1.0, 2.0, Color::hex(0xFBBF24)),
        (3.0, 1.0, 2.0, Color::hex(0xFBBF24)),
        (0.0, 2.0, 5.0, Color::hex(0xFB923C)),
        (0.0, 3.0, 1.0, Color::hex(0xF97316)),
        (2.0, 3.0, 1.0, Color::hex(0xF97316)),
        (4.0, 3.0, 1.0, Color::hex(0xF97316)),
        (0.0, 4.0, 1.0, Color::hex(0xEA580C)),
        (4.0, 4.0, 1.0, Color::hex(0xEA580C)),
    ];
    for &(gx, gy, gw, col) in bars {
        c.fill_round_rect(
            Rect::new(x0 + gx * unit, y0 + gy * gap_y, gw * unit, h_bar.max(1.0)),
            (unit * 0.12).max(0.5),
            col,
        );
    }
}

/// Groq vector mark: calm coral-rose kinetic bolt mark inside a soft rounded emblem.
pub fn draw_groq_logo(c: &mut dyn Canvas, r: Rect) {
    let s = r.w.min(r.h);
    let ox = r.x + (r.w - s) * 0.5;
    let oy = r.y + (r.h - s) * 0.5;
    let mut bolt = Path::new();
    let pts = [
        (0.56, 0.08),
        (0.18, 0.54),
        (0.47, 0.54),
        (0.42, 0.92),
        (0.82, 0.44),
        (0.52, 0.44),
    ];
    for (i, &(nx, ny)) in pts.iter().enumerate() {
        if i == 0 {
            bolt.move_to(ox + s * nx, oy + s * ny);
        } else {
            bolt.line_to(ox + s * nx, oy + s * ny);
        }
    }
    bolt.close();
    c.fill_path_with(
        &bolt,
        &Fill::Linear {
            from: (ox + s * 0.50, oy + s * 0.08),
            to: (ox + s * 0.50, oy + s * 0.92),
            stops: vec![
                (0.0, Color::hex(0xFCA5A5)),
                (0.55, Color::hex(0xF87171)),
                (1.0, Color::hex(0xEF4444)),
            ],
        },
    );
}

/// Google AI Studio vector mark: calm sky-teal 4-point spark star + accent twinkle.
pub fn draw_google_api_logo(c: &mut dyn Canvas, r: Rect) {
    let s = r.w.min(r.h);
    let ox = r.x + (r.w - s) * 0.5;
    let oy = r.y + (r.h - s) * 0.5;
    let draw_star = |c: &mut dyn Canvas, cx: f32, cy: f32, rad: f32, col: Fill| {
        let k = rad * 0.18;
        let mut star = Path::new();
        star.move_to(cx, cy - rad);
        star.cubic_to(cx + k, cy - k, cx + k, cy - k, cx + rad, cy);
        star.cubic_to(cx + k, cy + k, cx + k, cy + k, cx, cy + rad);
        star.cubic_to(cx - k, cy + k, cx - k, cy + k, cx - rad, cy);
        star.cubic_to(cx - k, cy - k, cx - k, cy - k, cx, cy - rad);
        star.close();
        c.fill_path_with(&star, &col);
    };
    draw_star(
        c,
        ox + s * 0.46,
        oy + s * 0.52,
        s * 0.39,
        Fill::Linear {
            from: (ox + s * 0.15, oy + s * 0.85),
            to: (ox + s * 0.82, oy + s * 0.16),
            stops: vec![
                (0.0, Color::hex(0x0D9488)),
                (0.5, Color::hex(0x2DD4BF)),
                (1.0, Color::hex(0x99F6E4)),
            ],
        },
    );
    draw_star(
        c,
        ox + s * 0.79,
        oy + s * 0.22,
        s * 0.14,
        Fill::Solid(Color::hex(0xCCFBF1)),
    );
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

#[derive(Clone, Copy)]
enum SvgSeg {
    Move(f32, f32),
    Line(f32, f32),
    Cubic(f32, f32, f32, f32, f32, f32),
    Close,
}

fn build_path_from_segs(segs: &[SvgSeg], viewbox: (f32, f32, f32, f32), dest: Rect) -> Path {
    let (vx, vy, vw, vh) = viewbox;
    let scale = (dest.w / vw).min(dest.h / vh);
    let ox = dest.x + (dest.w - vw * scale) * 0.5 - vx * scale;
    let oy = dest.y + (dest.h - vh * scale) * 0.5 - vy * scale;
    let mut path = Path::new();
    for seg in segs {
        match *seg {
            SvgSeg::Move(x, y) => path.move_to(ox + x * scale, oy + y * scale),
            SvgSeg::Line(x, y) => path.line_to(ox + x * scale, oy + y * scale),
            SvgSeg::Cubic(x1, y1, x2, y2, x, y) => path.cubic_to(
                ox + x1 * scale,
                oy + y1 * scale,
                ox + x2 * scale,
                oy + y2 * scale,
                ox + x * scale,
                oy + y * scale,
            ),
            SvgSeg::Close => path.close(),
        };
    }
    path
}

/// Minimal, exact SVG `d` path parser (`M/m`, `L/l`, `H/h`, `V/v`, `C/c`, `Z/z`),
/// invoked once per logo into `OnceLock<Vec<SvgSeg>>`.
fn parse_svg_segments(d: &str) -> Vec<SvgSeg> {
    let mut out = Vec::new();
    let mut cur_x = 0.0f32;
    let mut cur_y = 0.0f32;
    let mut start_x = 0.0f32;
    let mut start_y = 0.0f32;

    let bytes = d.as_bytes();
    let mut i = 0usize;
    let mut cmd: u8 = 0;

    let skip_ws = |idx: &mut usize| {
        while *idx < bytes.len()
            && (bytes[*idx].is_ascii_whitespace() || bytes[*idx] == b',')
        {
            *idx += 1;
        }
    };

    let next_num = |idx: &mut usize| -> Option<f32> {
        skip_ws(idx);
        if *idx >= bytes.len() {
            return None;
        }
        let b = bytes[*idx];
        if !(b.is_ascii_digit() || b == b'-' || b == b'+' || b == b'.') {
            return None;
        }
        let start = *idx;
        if b == b'-' || b == b'+' {
            *idx += 1;
        }
        let mut has_dot = false;
        while *idx < bytes.len() {
            let c = bytes[*idx];
            if c.is_ascii_digit() {
                *idx += 1;
            } else if c == b'.' && !has_dot {
                has_dot = true;
                *idx += 1;
            } else {
                break;
            }
        }
        d[start..*idx].parse::<f32>().ok()
    };

    while i < bytes.len() {
        skip_ws(&mut i);
        if i >= bytes.len() {
            break;
        }
        let c = bytes[i];
        if c.is_ascii_alphabetic() {
            cmd = c;
            i += 1;
        }
        match cmd {
            b'M' | b'm' => {
                let (Some(x), Some(y)) = (next_num(&mut i), next_num(&mut i)) else {
                    break;
                };
                if cmd == b'm' {
                    cur_x += x;
                    cur_y += y;
                } else {
                    cur_x = x;
                    cur_y = y;
                }
                start_x = cur_x;
                start_y = cur_y;
                out.push(SvgSeg::Move(cur_x, cur_y));
                cmd = if cmd == b'm' { b'l' } else { b'L' };
            }
            b'L' | b'l' => {
                let (Some(x), Some(y)) = (next_num(&mut i), next_num(&mut i)) else {
                    break;
                };
                if cmd == b'l' {
                    cur_x += x;
                    cur_y += y;
                } else {
                    cur_x = x;
                    cur_y = y;
                }
                out.push(SvgSeg::Line(cur_x, cur_y));
            }
            b'H' | b'h' => {
                let Some(x) = next_num(&mut i) else { break };
                if cmd == b'h' {
                    cur_x += x;
                } else {
                    cur_x = x;
                }
                out.push(SvgSeg::Line(cur_x, cur_y));
            }
            b'V' | b'v' => {
                let Some(y) = next_num(&mut i) else { break };
                if cmd == b'v' {
                    cur_y += y;
                } else {
                    cur_y = y;
                }
                out.push(SvgSeg::Line(cur_x, cur_y));
            }
            b'C' | b'c' => {
                let (Some(x1), Some(y1), Some(x2), Some(y2), Some(x), Some(y)) = (
                    next_num(&mut i),
                    next_num(&mut i),
                    next_num(&mut i),
                    next_num(&mut i),
                    next_num(&mut i),
                    next_num(&mut i),
                ) else {
                    break;
                };
                let (ax1, ay1, ax2, ay2, ax, ay) = if cmd == b'c' {
                    (
                        cur_x + x1,
                        cur_y + y1,
                        cur_x + x2,
                        cur_y + y2,
                        cur_x + x,
                        cur_y + y,
                    )
                } else {
                    (x1, y1, x2, y2, x, y)
                };
                out.push(SvgSeg::Cubic(ax1, ay1, ax2, ay2, ax, ay));
                cur_x = ax;
                cur_y = ay;
            }
            b'Z' | b'z' => {
                out.push(SvgSeg::Close);
                cur_x = start_x;
                cur_y = start_y;
                cmd = 0;
            }
            _ => {
                i += 1;
            }
        }
    }
    let _ = PI;
    out
}
