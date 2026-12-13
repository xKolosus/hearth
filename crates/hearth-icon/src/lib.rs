//! Forged Hearth `H`-Gate emblem rasterizer (4x4 supersampled) and zero-dependency Windows
//! `.res` writer. Links Icon Group ID 1 (loaded automatically by Hyperpane's Win32 window for
//! Taskbar, Alt+Tab, and Explorer) plus `VS_VERSION_INFO` metadata into `hearth-desktop.exe`,
//! `hearth.exe`, and `hearth-mcp.exe` without requiring `rc.exe` or the Windows SDK.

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

// Normalized 0..100 Forged H-Gate geometry (crisp even at 16x16 taskbar size).
const OUTER_TILE: [(f32, f32); 8] = [
    (16.0, 4.0),
    (84.0, 4.0),
    (96.0, 16.0),
    (96.0, 84.0),
    (84.0, 96.0),
    (16.0, 96.0),
    (4.0, 84.0),
    (4.0, 16.0),
];

const INNER_TILE: [(f32, f32); 8] = [
    (18.5, 8.5),
    (81.5, 8.5),
    (91.5, 18.5),
    (91.5, 81.5),
    (81.5, 91.5),
    (18.5, 91.5),
    (8.5, 81.5),
    (8.5, 18.5),
];

// Heavy architectural steel H pillars with subtle flared forged serifs
const LEFT_PILLAR: [(f32, f32); 8] = [
    (21.0, 20.0),
    (41.0, 20.0),
    (38.0, 25.0),
    (38.0, 75.0),
    (41.0, 80.0),
    (21.0, 80.0),
    (24.0, 75.0),
    (24.0, 25.0),
];

const RIGHT_PILLAR: [(f32, f32); 8] = [
    (59.0, 20.0),
    (79.0, 20.0),
    (76.0, 25.0),
    (76.0, 75.0),
    (79.0, 80.0),
    (59.0, 80.0),
    (62.0, 75.0),
    (62.0, 25.0),
];

// Forged steel housing around the molten crossbar
const CROSSBAR_HOUSING: [(f32, f32); 4] = [
    (35.0, 42.5),
    (65.0, 42.5),
    (65.0, 57.5),
    (35.0, 57.5),
];

// Molten ember hearth slit across the center of the H
const EMBER_SLIT: [(f32, f32); 4] = [
    (34.0, 46.0),
    (66.0, 46.0),
    (66.0, 54.0),
    (34.0, 54.0),
];

fn inside(poly: &[(f32, f32)], x: f32, y: f32) -> bool {
    let mut odd = false;
    let mut j = poly.len() - 1;
    for i in 0..poly.len() {
        let ((xi, yi), (xj, yj)) = (poly[i], poly[j]);
        if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi {
            odd = !odd;
        }
        j = i;
    }
    odd
}

fn lerp_rgb(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    [
        (a[0] as f32 + (b[0] as f32 - a[0] as f32) * t).round() as u8,
        (a[1] as f32 + (b[1] as f32 - a[1] as f32) * t).round() as u8,
        (a[2] as f32 + (b[2] as f32 - a[2] as f32) * t).round() as u8,
    ]
}

fn blend_rgb(base: [u8; 3], glow: [u8; 3], alpha: f32) -> [u8; 3] {
    lerp_rgb(base, glow, alpha.clamp(0.0, 1.0))
}

fn sample_emblem(x: f32, y: f32) -> Option<[u8; 3]> {
    if !inside(&OUTER_TILE, x, y) {
        return None;
    }
    if !inside(&INNER_TILE, x, y) {
        // Brushed titanium-steel rim catching top-left light
        let t = ((x + y) / 200.0).clamp(0.0, 1.0);
        return Some(lerp_rgb([0x5B, 0x64, 0x74], [0x26, 0x2B, 0x35], t));
    }

    // Hot molten ember crossbar slit
    if inside(&EMBER_SLIT, x, y) {
        let dy = ((y - 50.0).abs() / 4.0).clamp(0.0, 1.0);
        let dx = ((x - 50.0).abs() / 16.0).clamp(0.0, 1.0);
        let heat = (1.0 - dy * 0.72) * (1.0 - dx * 0.28);
        return Some(if heat > 0.65 {
            lerp_rgb([0xFF, 0x99, 0x3A], [0xFF, 0xE7, 0xB8], (heat - 0.65) / 0.35)
        } else {
            lerp_rgb([0xC8, 0x4E, 0x18], [0xFF, 0x99, 0x3A], heat / 0.65)
        });
    }

    // Forged steel pillars + crossbar housing with bevel shading + subtle warm reflection near center
    let in_left = inside(&LEFT_PILLAR, x, y);
    let in_right = inside(&RIGHT_PILLAR, x, y);
    if in_left || in_right {
        // Bevel facet across each pillar width
        let local_x = if in_left {
            ((x - 21.0) / 20.0).clamp(0.0, 1.0)
        } else {
            ((x - 59.0) / 20.0).clamp(0.0, 1.0)
        };
        let vertical = ((y - 20.0) / 60.0).clamp(0.0, 1.0);
        let mut steel = if local_x < 0.45 {
            lerp_rgb([0x96, 0xA0, 0xB2], [0x67, 0x70, 0x82], vertical)
        } else {
            lerp_rgb([0x5A, 0x63, 0x74], [0x36, 0x3C, 0x48], vertical)
        };
        // Warm molten bounce on the inner edges facing the ember crossbar
        let dist_inner = if in_left { (38.0 - x).max(0.0) } else { (x - 62.0).max(0.0) };
        let dist_y = (y - 50.0).abs();
        if dist_inner < 8.0 && dist_y < 18.0 {
            let bounce = (1.0 - dist_inner / 8.0) * (1.0 - dist_y / 18.0) * 0.55;
            steel = blend_rgb(steel, [0xFF, 0x86, 0x30], bounce);
        }
        return Some(steel);
    }

    if inside(&CROSSBAR_HOUSING, x, y) {
        let dy = ((y - 50.0).abs() / 7.5).clamp(0.0, 1.0);
        let base = lerp_rgb([0x55, 0x39, 0x2B], [0x38, 0x3E, 0x4B], dy);
        return Some(base);
    }

    // Deep obsidian background with soft warm radial glow behind the ember crossbar
    let t = (y / 100.0).clamp(0.0, 1.0);
    let mut bg = lerp_rgb([0x14, 0x17, 0x1E], [0x0A, 0x0C, 0x10], t);
    let dx = (x - 50.0) / 26.0;
    let dy = (y - 50.0) / 22.0;
    let d2 = dx * dx + dy * dy;
    if d2 < 1.0 {
        let glow = (1.0 - d2) * (1.0 - d2) * 0.42;
        bg = blend_rgb(bg, [0xE8, 0x6F, 0x24], glow);
    }
    Some(bg)
}

/// Render the Forged H-Gate emblem as `size x size` straight-alpha RGBA pixels (4x4 supersampled).
pub fn raster(size: u32) -> Vec<u8> {
    let n = size as usize;
    let mut px = vec![0u8; n * n * 4];
    let s = 100.0 / size as f32;
    for py in 0..n {
        for pxi in 0..n {
            let (mut r, mut g, mut b, mut hits) = (0u32, 0u32, 0u32, 0u32);
            for sy in 0..4 {
                for sx in 0..4 {
                    let x = (pxi as f32 + (sx as f32 + 0.5) / 4.0) * s;
                    let y = (py as f32 + (sy as f32 + 0.5) / 4.0) * s;
                    if let Some(c) = sample_emblem(x, y) {
                        r += c[0] as u32;
                        g += c[1] as u32;
                        b += c[2] as u32;
                        hits += 1;
                    }
                }
            }
            if hits > 0 {
                let i = (py * n + pxi) * 4;
                px[i..i + 4].copy_from_slice(&[
                    (r / hits) as u8,
                    (g / hits) as u8,
                    (b / hits) as u8,
                    (hits * 255 / 16) as u8,
                ]);
            }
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

    #[test]
    fn h_gate_emblem_has_transparent_corners_steel_pillars_and_hot_ember_bar() {
        let px = raster(100);
        let at = |x: usize, y: usize| &px[(y * 100 + x) * 4..(y * 100 + x) * 4 + 4];
        assert_eq!(at(0, 0)[3], 0, "outer chamfer corner must be transparent");
        // Center of molten ember crossbar is hot warm white-gold (R > G > B)
        let bar = at(50, 50);
        assert!(bar[0] > 230 && bar[1] > 170 && bar[0] > bar[2] && bar[3] == 255);
        // Left steel pillar is cool metallic grey
        let pillar = at(28, 35);
        assert!(pillar[3] == 255 && pillar[0] > 80 && (pillar[2] as i32 - pillar[0] as i32).abs() < 35);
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
                description: "Hearth — Dual-Provider Command Deck",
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
