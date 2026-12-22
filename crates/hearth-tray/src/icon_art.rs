//! The tray's artwork: Hearth's emblem, rendered at build time by hearth-icon (see build.rs), with a small badge
//! dot for "working" or "needs you", and the status dots of menu rows. Pure: straight-alpha RGBA in, RGBA out.

use crate::menu_model::Dot;
use crate::tray_state::IconState;

/// Pre-rendered emblems, smallest first.
type Emblems = [(u32, &'static [u8]); 6];

/// Keep the sizes in step with build.rs's `TRAY_SIZES`.
macro_rules! emblems {
    ($name:literal) => {
        [
            (16, include_bytes!(concat!(env!("OUT_DIR"), "/", $name, "-16.rgba"))),
            (20, include_bytes!(concat!(env!("OUT_DIR"), "/", $name, "-20.rgba"))),
            (24, include_bytes!(concat!(env!("OUT_DIR"), "/", $name, "-24.rgba"))),
            (32, include_bytes!(concat!(env!("OUT_DIR"), "/", $name, "-32.rgba"))),
            (40, include_bytes!(concat!(env!("OUT_DIR"), "/", $name, "-40.rgba"))),
            (48, include_bytes!(concat!(env!("OUT_DIR"), "/", $name, "-48.rgba"))),
        ]
    };
}

/// Hearth's own icon, a dark tile: for a light taskbar, and the popup's header.
const NIGHT: Emblems = emblems!("night");
/// The same on a paper tile, which stands out on a dark taskbar.
const PAPER: Emblems = emblems!("paper");

/// Hot ember for "needs you": it must stand out from the emblem's own orange.
const NEEDS_YOU: [u8; 3] = [0xFF, 0x4D, 0x2E];
/// The desktop app's green for an answering session (hearth-desktop theme.rs, `green`).
const WORKING: [u8; 3] = [0x36, 0xD9, 0x8B];
/// The cool grey of a session open and waiting (hearth-desktop's steel text).
#[cfg_attr(not(test), allow(dead_code))]
const STEEL: [u8; 3] = [0x8A, 0x96, 0xA8];
/// A dark ring around the dot, so it reads on either emblem and on light or dark taskbars alike.
const RING: [u8; 3] = [0x0A, 0x0C, 0x10];

/// The emblem that stands out on a light or a dark taskbar, at the smallest pre-rendered size at least `wanted` pixels
/// wide (the largest if none is), so Windows only ever scales it down.
pub fn emblem(wanted: u32, light_taskbar: bool) -> (u32, &'static [u8]) {
    let emblems = if light_taskbar { NIGHT } else { PAPER };
    emblems.iter().find(|(size, _)| *size >= wanted).copied().unwrap_or(emblems[emblems.len() - 1])
}

/// The emblem nearest `wanted` pixels, over the opaque colour `bg` (`0xRRGGBB`): rows of blue, green, red, 0 from the
/// top, as GDI draws them one to one.
pub fn emblem_over(wanted: u32, bg: u32) -> (u32, Vec<u8>) {
    let (size, rgba) = NIGHT.iter().min_by_key(|(size, _)| size.abs_diff(wanted)).copied().unwrap_or(NIGHT[0]);
    let under = [bg & 0xFF, (bg >> 8) & 0xFF, (bg >> 16) & 0xFF];
    let mut out = Vec::with_capacity(rgba.len());
    for px in rgba.chunks_exact(4) {
        let a = u32::from(px[3]);
        for (over, under) in [px[2], px[1], px[0]].into_iter().zip(under) {
            out.push(((u32::from(over) * a + under * (255 - a) + 127) / 255) as u8);
        }
        out.push(0);
    }
    (size, out)
}

fn badge_color(state: IconState) -> Option<[u8; 3]> {
    match state {
        IconState::Normal => None,
        IconState::Working => Some(WORKING),
        IconState::NeedsYou => Some(NEEDS_YOU),
    }
}

/// `base` (`size` x `size` RGBA) with the state's badge in its bottom-right corner, anti-aliased (4x4 samples).
pub fn badged(base: &[u8], size: u32, state: IconState) -> Vec<u8> {
    let mut px = base.to_vec();
    let Some(color) = badge_color(state) else { return px };
    let s = size as f32;
    let dot = s * 0.22;
    let ring = (s * 0.07).max(1.0);
    let outer = dot + ring;
    let centre = s - outer - s * 0.02;
    let n = size as usize;
    // Only the badge's bounding square can change.
    let first = (centre - outer).floor().max(0.0) as usize;
    for y in first..n {
        for x in first..n {
            let (mut in_dot, mut in_ring) = (0u32, 0u32);
            for sy in 0..4 {
                for sx in 0..4 {
                    let dx = x as f32 + (sx as f32 + 0.5) / 4.0 - centre;
                    let dy = y as f32 + (sy as f32 + 0.5) / 4.0 - centre;
                    let d = (dx * dx + dy * dy).sqrt();
                    if d <= dot {
                        in_dot += 1;
                    } else if d <= outer {
                        in_ring += 1;
                    }
                }
            }
            let hits = in_dot + in_ring;
            if hits == 0 {
                continue;
            }
            let mut src = [0u8; 3];
            for (k, out) in src.iter_mut().enumerate() {
                let sum = u32::from(color[k]) * in_dot + u32::from(RING[k]) * in_ring;
                *out = (sum / hits) as u8;
            }
            let i = (y * n + x) * 4;
            over(&mut px[i..i + 4], src, hits as f32 / 16.0);
        }
    }
    px
}

#[cfg_attr(not(test), allow(dead_code))]
fn dot_color(dot: Dot) -> [u8; 3] {
    match dot {
        Dot::Ember => NEEDS_YOU,
        Dot::Green => WORKING,
        Dot::Steel => STEEL,
    }
}

/// A menu row's status dot: `size` x `size` RGBA, a filled circle centred on a clear square, anti-aliased (4x4
/// samples), a little smaller than the square so rows do not look crowded.
#[cfg_attr(not(test), allow(dead_code))]
pub fn dot(size: u32, dot: Dot) -> Vec<u8> {
    let color = dot_color(dot);
    let n = size as usize;
    let mut px = vec![0u8; n * n * 4];
    let centre = size as f32 / 2.0;
    let radius = size as f32 * 0.3;
    for y in 0..n {
        for x in 0..n {
            let mut hits = 0u32;
            for sy in 0..4 {
                for sx in 0..4 {
                    let dx = x as f32 + (sx as f32 + 0.5) / 4.0 - centre;
                    let dy = y as f32 + (sy as f32 + 0.5) / 4.0 - centre;
                    if dx * dx + dy * dy <= radius * radius {
                        hits += 1;
                    }
                }
            }
            if hits > 0 {
                let i = (y * n + x) * 4;
                px[i..i + 3].copy_from_slice(&color);
                px[i + 3] = ((hits * 255) / 16) as u8;
            }
        }
    }
    px
}

/// Paints `src` at coverage `alpha` over a straight-alpha pixel.
fn over(dst: &mut [u8], src: [u8; 3], alpha: f32) {
    let below = f32::from(dst[3]) / 255.0;
    let out_alpha = alpha + below * (1.0 - alpha);
    if out_alpha <= 0.0 {
        return;
    }
    for k in 0..3 {
        let c = (f32::from(src[k]) * alpha + f32::from(dst[k]) * below * (1.0 - alpha)) / out_alpha;
        dst[k] = c.round().clamp(0.0, 255.0) as u8;
    }
    dst[3] = (out_alpha * 255.0).round().clamp(0.0, 255.0) as u8;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(px: &[u8], size: u32, x: usize, y: usize) -> [u8; 4] {
        let i = (y * size as usize + x) * 4;
        [px[i], px[i + 1], px[i + 2], px[i + 3]]
    }

    #[test]
    fn the_popups_emblem_sits_on_the_headers_colour() {
        let (size, px) = emblem_over(20, 0x10_1114);
        assert_eq!((size, px.len()), (20, 20 * 20 * 4));
        assert_eq!(px[..4], [0x14, 0x11, 0x10, 0], "a clear corner shows the header");
        let ember = px.chunks_exact(4).any(|p| p[2] > 0xC0 && p[0] < 0x60);
        assert!(ember, "the orange side is there, red and blue not swapped");
        assert_eq!([25, 30, 60].map(|n| emblem_over(n, 0).0), [24, 32, 48], "the nearest size, never stretched");
    }

    #[test]
    fn every_emblem_has_its_size_and_the_nearest_larger_one_is_picked() {
        for (size, rgba) in NIGHT.into_iter().chain(PAPER) {
            assert_eq!(rgba.len(), (size * size * 4) as usize, "emblem {size}");
        }
        assert_ne!(emblem(16, true).1, emblem(16, false).1, "a light and a dark taskbar have their own");
        assert_eq!(emblem(16, false).0, 16);
        assert_eq!(emblem(17, false).0, 20);
        assert_eq!(emblem(24, false).0, 24);
        assert_eq!(emblem(256, false).0, 48);
        assert_eq!(emblem(0, false).0, 16);
    }

    #[test]
    fn the_normal_icon_is_the_emblem_untouched() {
        let (size, base) = emblem(32, false);
        assert_eq!(badged(base, size, IconState::Normal), base);
    }

    #[test]
    fn the_badge_sits_bottom_right_in_its_colour_with_a_dark_ring() {
        let size = 32;
        let clear = vec![0u8; (size * size * 4) as usize];
        let needs = badged(&clear, size, IconState::NeedsYou);
        let working = badged(&clear, size, IconState::Working);
        // The dot's centre, worked out as in `badged`: 32 - (7.04 + 2.24) - 0.64 = 22.08.
        assert_eq!(pixel(&needs, size, 22, 22), [NEEDS_YOU[0], NEEDS_YOU[1], NEEDS_YOU[2], 255]);
        assert_eq!(pixel(&working, size, 22, 22), [WORKING[0], WORKING[1], WORKING[2], 255]);
        // On the ring, straight below the centre: between 22.08 + 7.04 and 22.08 + 9.28.
        assert_eq!(pixel(&needs, size, 22, 30), [RING[0], RING[1], RING[2], 255]);
        // The rest of the icon is untouched.
        assert_eq!(pixel(&needs, size, 0, 0), [0, 0, 0, 0]);
        assert_eq!(pixel(&needs, size, 10, 10), [0, 0, 0, 0]);
    }

    #[test]
    fn a_dot_is_a_centred_circle_in_its_colour_on_clear() {
        let size = 16;
        for (d, color) in [(Dot::Ember, NEEDS_YOU), (Dot::Green, WORKING), (Dot::Steel, STEEL)] {
            let px = dot(size, d);
            assert_eq!(px.len(), (size * size * 4) as usize);
            assert_eq!(pixel(&px, size, 8, 8), [color[0], color[1], color[2], 255], "{d:?}");
            assert_eq!(pixel(&px, size, 0, 0), [0, 0, 0, 0]);
            assert_eq!(pixel(&px, size, 15, 8)[3], 0, "the edge stays clear");
        }
        assert_ne!(dot(size, Dot::Ember), dot(size, Dot::Steel));
    }

    #[test]
    fn the_badge_is_painted_over_the_emblem_not_beside_it() {
        let (size, base) = emblem(16, false);
        let needs = badged(base, size, IconState::NeedsYou);
        assert_eq!(needs.len(), base.len());
        assert_ne!(needs, base);
        assert_eq!(pixel(&needs, size, 2, 2), pixel(base, size, 2, 2));
    }
}
