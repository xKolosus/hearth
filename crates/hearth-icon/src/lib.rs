//! Hearth's and Anvil's marks as pixels, and a zero-dependency Windows `.res` writer. Links Icon Group ID 1 (loaded
//! automatically by Hyperpane's Win32 window for Taskbar, Alt+Tab, and Explorer) plus `VS_VERSION_INFO` metadata into
//! Hearth's programs without requiring `rc.exe` or the Windows SDK. The shapes come from `docs/brand/make.py`.

use std::io::Write;
use std::path::Path;

/// Icon sizes Windows requests across Explorer zoom levels, Taskbar, Alt+Tab, and DPI scales.
pub const ICON_SIZES: [u32; 8] = [16, 20, 24, 32, 40, 48, 64, 256];

/// Version metadata embedded into the executable's `VS_VERSION_INFO` resource.
pub struct Version<'a> {
    pub description: &'a str,
    pub product: &'a str,
    pub original_filename: &'a str,
    pub version: &'a str,
}

mod marks;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Hearth,
    Anvil,
}

/// The tile behind the mark: `Night` is Hearth's own icon, `Paper` stands out on a dark taskbar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Night,
    Paper,
}

/// One flat colour on a drawing 100 units wide: a fill, or a round-jointed line `stroke` units thick.
struct Shape {
    color: u32,
    stroke: f32,
    closed: bool,
    points: &'static [(f32, f32)],
}

/// Below this many pixels the logs and the engraved lines would only blur, so a plainer drawing is used.
const SMALL_BELOW: u32 = 64;
/// No shape's colour has a top byte, so this marks what stays clear.
const CLEAR: u32 = u32::MAX;

fn shapes(mark: Mark, look: Look, small: bool) -> &'static [Shape] {
    match (mark, look, small) {
        (Mark::Hearth, Look::Night, false) => marks::HEARTH_NIGHT,
        (Mark::Hearth, Look::Night, true) => marks::HEARTH_NIGHT_SMALL,
        (Mark::Hearth, Look::Paper, false) => marks::HEARTH_PAPER,
        (Mark::Hearth, Look::Paper, true) => marks::HEARTH_PAPER_SMALL,
        (Mark::Anvil, Look::Night, false) => marks::ANVIL_NIGHT,
        (Mark::Anvil, Look::Night, true) => marks::ANVIL_NIGHT_SMALL,
        (Mark::Anvil, Look::Paper, false) => marks::ANVIL_PAPER,
        (Mark::Anvil, Look::Paper, true) => marks::ANVIL_PAPER_SMALL,
    }
}

/// A square of samples, `per_unit` of them to one unit of the drawing.
struct Samples {
    side: usize,
    per_unit: f32,
    colors: Vec<u32>,
}

impl Samples {
    /// The samples whose centres lie from `from` up to `to`.
    fn span(&self, from: f32, to: f32) -> std::ops::Range<usize> {
        let at = |v: f32| ((v * self.per_unit - 0.5).ceil().max(0.0) as usize).min(self.side);
        at(from)..at(to).max(at(from))
    }

    fn centre(&self, i: usize) -> f32 {
        (i as f32 + 0.5) / self.per_unit
    }

    fn paint(&mut self, shape: &Shape) {
        let points = shape.points;
        let edges = points.iter().zip(points.iter().cycle().skip(1)).take(points.len() - usize::from(!shape.closed));
        if shape.stroke > 0.0 {
            edges.for_each(|(a, b)| self.line(*a, *b, shape.stroke / 2.0, shape.color));
            return;
        }
        let (top, bottom) = points.iter().fold((f32::MAX, f32::MIN), |(t, b), p| (t.min(p.1), b.max(p.1)));
        let mut crossings = Vec::new();
        for row in self.span(top, bottom) {
            let y = self.centre(row);
            crossings.clear();
            crossings.extend(
                edges.clone().filter(|(a, b)| (a.1 > y) != (b.1 > y)).map(|(a, b)| a.0 + (b.0 - a.0) * (y - a.1) / (b.1 - a.1)),
            );
            crossings.sort_by(f32::total_cmp);
            for pair in crossings.chunks_exact(2) {
                let span = self.span(pair[0], pair[1]);
                self.colors[row * self.side..][span].fill(shape.color);
            }
        }
    }

    /// A line with round ends, `half` units to each side.
    fn line(&mut self, a: (f32, f32), b: (f32, f32), half: f32, color: u32) {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let length = dx * dx + dy * dy;
        for row in self.span(a.1.min(b.1) - half, a.1.max(b.1) + half) {
            let y = self.centre(row) - a.1;
            for col in self.span(a.0.min(b.0) - half, a.0.max(b.0) + half) {
                let x = self.centre(col) - a.0;
                let along = if length > 0.0 { ((x * dx + y * dy) / length).clamp(0.0, 1.0) } else { 0.0 };
                let (ox, oy) = (x - dx * along, y - dy * along);
                if ox * ox + oy * oy <= half * half {
                    self.colors[row * self.side + col] = color;
                }
            }
        }
    }
}

/// Hearth's icon, `size` x `size` straight-alpha RGBA pixels.
pub fn raster(size: u32) -> Vec<u8> {
    raster_mark(Mark::Hearth, Look::Night, size)
}

/// A mark, `size` x `size` straight-alpha RGBA pixels.
pub fn raster_mark(mark: Mark, look: Look, size: u32) -> Vec<u8> {
    // The engraved lines are thinner than a pixel up to here, so they need more samples to come out even.
    let per_pixel = if size <= 96 { 8 } else { 4 };
    let n = size as usize;
    let side = n * per_pixel;
    let mut samples = Samples { side, per_unit: side as f32 / 100.0, colors: vec![CLEAR; side * side] };
    for shape in shapes(mark, look, size < SMALL_BELOW) {
        samples.paint(shape);
    }
    let mut px = Vec::with_capacity(n * n * 4);
    for y in 0..n {
        for x in 0..n {
            let (mut sum, mut hits) = ([0u32; 3], 0u32);
            for row in 0..per_pixel {
                let from = (y * per_pixel + row) * side + x * per_pixel;
                for color in samples.colors[from..from + per_pixel].iter().filter(|c| **c != CLEAR) {
                    for (k, total) in sum.iter_mut().enumerate() {
                        *total += (color >> (16 - 8 * k)) & 0xFF;
                    }
                    hits += 1;
                }
            }
            px.extend(sum.map(|total| (total / hits.max(1)) as u8));
            px.push((hits * 255 / (per_pixel * per_pixel) as u32) as u8);
        }
    }
    px
}

pub fn png_bytes(size: u32, rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, size, size);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().expect("png header");
        w.write_image_data(rgba).expect("png data");
    }
    out
}

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_VERSION: u16 = 16;
const LANG_EN_US: u16 = 0x0409;

fn pad4(v: &mut Vec<u8>) {
    while v.len() % 4 != 0 {
        v.push(0);
    }
}

fn wide(s: &str) -> Vec<u8> {
    s.encode_utf16()
        .chain(std::iter::once(0))
        .flat_map(|c| c.to_le_bytes())
        .collect()
}

fn entry(out: &mut Vec<u8>, kind: u16, name: u16, lang: u16, data: &[u8]) {
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(32u32.to_le_bytes());
    out.extend([0xFF, 0xFF]);
    out.extend(kind.to_le_bytes());
    out.extend([0xFF, 0xFF]);
    out.extend(name.to_le_bytes());
    out.extend(0u32.to_le_bytes());
    out.extend(0x1030u16.to_le_bytes());
    out.extend(lang.to_le_bytes());
    out.extend(0u32.to_le_bytes());
    out.extend(0u32.to_le_bytes());
    out.extend(data);
    pad4(out);
}

fn block(key: &str, text: bool, value: &[u8], value_len: u16, children: &[Vec<u8>]) -> Vec<u8> {
    let mut b = vec![0, 0];
    b.extend(value_len.to_le_bytes());
    b.extend(u16::from(text).to_le_bytes());
    b.extend(wide(key));
    pad4(&mut b);
    b.extend(value);
    for c in children {
        pad4(&mut b);
        b.extend(c);
    }
    let len = b.len() as u16;
    b[0..2].copy_from_slice(&len.to_le_bytes());
    b
}

fn version_info(v: &Version) -> Vec<u8> {
    let mut nums = v
        .version
        .split('.')
        .map(|p| p.parse::<u16>().unwrap_or(0))
        .chain(std::iter::repeat(0));
    let (a, b, c, d) = (
        nums.next().unwrap(),
        nums.next().unwrap(),
        nums.next().unwrap(),
        nums.next().unwrap(),
    );
    let ms = ((a as u32) << 16) | b as u32;
    let ls = ((c as u32) << 16) | d as u32;
    let mut fixed = Vec::new();
    for x in [
        0xFEEF04BDu32,
        0x0001_0000,
        ms,
        ls,
        ms,
        ls,
        0x3F,
        0,
        0x0004_0004,
        1,
        0,
        0,
        0,
    ] {
        fixed.extend(x.to_le_bytes());
    }
    let dotted = format!("{a}.{b}.{c}.{d}");
    let strings: Vec<Vec<u8>> = [
        ("CompanyName", v.product),
        ("FileDescription", v.description),
        ("FileVersion", dotted.as_str()),
        ("InternalName", v.original_filename.trim_end_matches(".exe")),
        ("OriginalFilename", v.original_filename),
        ("ProductName", v.product),
        ("ProductVersion", v.version),
    ]
    .iter()
    .map(|(k, s)| block(k, true, &wide(s), (s.encode_utf16().count() + 1) as u16, &[]))
    .collect();
    let table = block(&format!("{LANG_EN_US:04X}04B0"), true, &[], 0, &strings);
    let sfi = block("StringFileInfo", true, &[], 0, &[table]);
    let mut tr = LANG_EN_US.to_le_bytes().to_vec();
    tr.extend(1200u16.to_le_bytes());
    let var = block("Translation", false, &tr, 4, &[]);
    let vfi = block("VarFileInfo", true, &[], 0, &[var]);
    block("VS_VERSION_INFO", false, &fixed, fixed.len() as u16, &[sfi, vfi])
}

/// Write a standalone multi-size Windows `.ico` file (8 PNG-in-ICO frames).
pub fn write_ico(path: &Path) -> std::io::Result<()> {
    let pngs: Vec<(u32, Vec<u8>)> = ICON_SIZES
        .iter()
        .map(|&s| (s, png_bytes(s, &raster(s))))
        .collect();
    let mut out = Vec::new();
    out.extend(0u16.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend((pngs.len() as u16).to_le_bytes());
    let mut offset = (6 + 16 * pngs.len()) as u32;
    for (size, data) in &pngs {
        let dim = if *size >= 256 { 0 } else { *size as u8 };
        out.extend([dim, dim, 0, 0]);
        out.extend(1u16.to_le_bytes());
        out.extend(32u16.to_le_bytes());
        out.extend((data.len() as u32).to_le_bytes());
        out.extend(offset.to_le_bytes());
        offset += data.len() as u32;
    }
    for (_, data) in &pngs {
        out.extend(data);
    }
    std::fs::File::create(path)?.write_all(&out)
}

/// Write a compiled Windows `.res` file containing Icon Group ID 1 (8 PNG-encoded sizes)
/// and `VS_VERSION_INFO` metadata. Pass to MSVC `link.exe` via `cargo:rustc-link-arg-bins=<path>`.
pub fn write_res(path: &Path, v: &Version) -> std::io::Result<()> {
    let mut out = Vec::new();
    out.extend(0u32.to_le_bytes());
    out.extend(32u32.to_le_bytes());
    out.extend([0xFF, 0xFF, 0, 0, 0xFF, 0xFF, 0, 0]);
    out.extend([0u8; 16]);
    let mut group = Vec::new();
    group.extend(0u16.to_le_bytes());
    group.extend(1u16.to_le_bytes());
    group.extend((ICON_SIZES.len() as u16).to_le_bytes());
    for (i, &size) in ICON_SIZES.iter().enumerate() {
        let png = png_bytes(size, &raster(size));
        let id = i as u16 + 1;
        entry(&mut out, RT_ICON, id, 0, &png);
        let dim = if size >= 256 { 0 } else { size as u8 };
        group.extend([dim, dim, 0, 0]);
        group.extend(1u16.to_le_bytes());
        group.extend(32u16.to_le_bytes());
        group.extend((png.len() as u32).to_le_bytes());
        group.extend(id.to_le_bytes());
    }
    entry(&mut out, RT_GROUP_ICON, 1, 0, &group);
    entry(&mut out, RT_VERSION, 1, LANG_EN_US, &version_info(v));
    std::fs::File::create(path)?.write_all(&out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(px: &[u8], size: usize, x: usize, y: usize) -> [u8; 4] {
        px[(y * size + x) * 4..][..4].try_into().unwrap()
    }

    #[test]
    fn a_mark_has_clear_corners_its_tile_and_a_yellow_fire() {
        for (look, tile, letter) in [
            (Look::Night, [0x21, 0x1C, 0x19, 255], [0xF3, 0xEA, 0xDA, 255]),
            (Look::Paper, [0xF3, 0xEA, 0xDA, 255], [0xD9, 0x48, 0x1C, 255]),
        ] {
            for size in [20, 100] {
                let px = raster_mark(Mark::Hearth, look, size as u32);
                assert_eq!(px.len(), size * size * 4);
                assert_eq!(at(&px, size, 0, 0)[3], 0, "the tile's corners are round");
                assert_eq!(at(&px, size, size * 9 / 10, size / 5), tile, "{look:?} {size}");
                assert_eq!(at(&px, size, size * 28 / 100, size / 2), letter, "{look:?} {size}");
                assert!(px.chunks_exact(4).any(|p| p == [0xF6, 0xB7, 0x33, 255]), "{look:?} {size} has its fire");
            }
        }
    }

    #[test]
    fn every_mark_differs_from_the_others_at_every_size() {
        for size in ICON_SIZES {
            let all = [Mark::Hearth, Mark::Anvil].map(|m| [Look::Night, Look::Paper].map(|l| raster_mark(m, l, size)));
            let all = all.as_flattened();
            for (i, one) in all.iter().enumerate() {
                assert!(!all[..i].contains(one), "{size} px, {i}");
            }
        }
        assert_eq!(raster(48), raster_mark(Mark::Hearth, Look::Night, 48));
    }

    #[test]
    fn res_and_ico_contain_all_icon_sizes_and_version_info() {
        let dir = std::env::temp_dir().join(format!("hearth-icon-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let res_path = dir.join("hearth.res");
        let ico_path = dir.join("hearth.ico");
        write_res(
            &res_path,
            &Version {
                description: "Hearth",
                product: "Hearth",
                original_filename: "hearth-desktop.exe",
                version: "0.1.0",
            },
        )
        .unwrap();
        write_ico(&ico_path).unwrap();
        let bytes = std::fs::read(&res_path).unwrap();
        let ico = std::fs::read(&ico_path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);

        assert_eq!(u16::from_le_bytes([ico[0], ico[1]]), 0);
        assert_eq!(u16::from_le_bytes([ico[2], ico[3]]), 1);
        assert_eq!(u16::from_le_bytes([ico[4], ico[5]]), ICON_SIZES.len() as u16);

        let mut kinds = Vec::new();
        let mut at = 0;
        while at < bytes.len() {
            let size = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
            let header = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().unwrap()) as usize;
            kinds.push(u16::from_le_bytes(bytes[at + 10..at + 12].try_into().unwrap()));
            at += header + size;
            at = (at + 3) & !3;
        }
        assert_eq!(at, bytes.len());
        assert_eq!(
            kinds.iter().filter(|k| **k == RT_ICON).count(),
            ICON_SIZES.len()
        );
        assert!(kinds.contains(&RT_GROUP_ICON));
        assert_eq!(kinds.last(), Some(&RT_VERSION));
    }
}
