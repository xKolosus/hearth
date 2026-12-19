//! Full-featured SVG path `d` parser and canvas path builder.
//!
//! Supports `M/m`, `L/l`, `H/h`, `V/v`, `C/c`, `S/s`, `Q/q`, `T/t`, `A/a`, and `Z/z`,
//! including compact SVG tokenization (adjacent signs/decimals, concatenated `A/a` flags,
//! and scientific notation). Quadratic Beziers are promoted exactly to cubic Beziers,
//! and elliptical arcs are converted via W3C SVG F.6.5/F.6.6 center parameterization.

use hyperpane::canvas::{Path, Rect};
use std::f64::consts::{FRAC_PI_2, TAU};

/// Normalized absolute SVG path segment using cubic Beziers for all curves.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SvgSeg {
    Move(f32, f32),
    Line(f32, f32),
    Cubic(f32, f32, f32, f32, f32, f32),
    Close,
}

/// Scales and centers cached SVG segments from `viewbox` (`x, y, w, h`) into `dest`.
pub fn build_path_from_segs(segs: &[SvgSeg], viewbox: (f32, f32, f32, f32), dest: Rect) -> Path {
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

/// Parses an SVG `d` attribute into absolute line/cubic segments.
/// Intended to be invoked once per logo into a `OnceLock<Vec<SvgSeg>>`.
pub fn parse_svg_segments(d: &str) -> Vec<SvgSeg> {
    let mut out = Vec::new();
    let mut cur_x = 0.0f32;
    let mut cur_y = 0.0f32;
    let mut start_x = 0.0f32;
    let mut start_y = 0.0f32;
    let mut last_cubic_cp: Option<(f32, f32)> = None;
    let mut last_quad_cp: Option<(f32, f32)> = None;

    let bytes = d.as_bytes();
    let mut i = 0usize;
    let mut cmd: u8 = 0;

    while i < bytes.len() {
        skip_ws_comma(bytes, &mut i);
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
                let (Some(x), Some(y)) = (next_num(d, bytes, &mut i), next_num(d, bytes, &mut i))
                else {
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
                last_cubic_cp = None;
                last_quad_cp = None;
            }
            b'L' | b'l' => {
                let (Some(x), Some(y)) = (next_num(d, bytes, &mut i), next_num(d, bytes, &mut i))
                else {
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
                last_cubic_cp = None;
                last_quad_cp = None;
            }
            b'H' | b'h' => {
                let Some(x) = next_num(d, bytes, &mut i) else {
                    break;
                };
                if cmd == b'h' {
                    cur_x += x;
                } else {
                    cur_x = x;
                }
                out.push(SvgSeg::Line(cur_x, cur_y));
                last_cubic_cp = None;
                last_quad_cp = None;
            }
            b'V' | b'v' => {
                let Some(y) = next_num(d, bytes, &mut i) else {
                    break;
                };
                if cmd == b'v' {
                    cur_y += y;
                } else {
                    cur_y = y;
                }
                out.push(SvgSeg::Line(cur_x, cur_y));
                last_cubic_cp = None;
                last_quad_cp = None;
            }
            b'C' | b'c' => {
                let (Some(x1), Some(y1), Some(x2), Some(y2), Some(x), Some(y)) = (
                    next_num(d, bytes, &mut i),
                    next_num(d, bytes, &mut i),
                    next_num(d, bytes, &mut i),
                    next_num(d, bytes, &mut i),
                    next_num(d, bytes, &mut i),
                    next_num(d, bytes, &mut i),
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
                last_cubic_cp = Some((ax2, ay2));
                last_quad_cp = None;
                cur_x = ax;
                cur_y = ay;
            }
            b'S' | b's' => {
                let (Some(x2), Some(y2), Some(x), Some(y)) = (
                    next_num(d, bytes, &mut i),
                    next_num(d, bytes, &mut i),
                    next_num(d, bytes, &mut i),
                    next_num(d, bytes, &mut i),
                ) else {
                    break;
                };
                let (ax1, ay1) = match last_cubic_cp {
                    Some((px, py)) => (2.0 * cur_x - px, 2.0 * cur_y - py),
                    None => (cur_x, cur_y),
                };
                let (ax2, ay2, ax, ay) = if cmd == b's' {
                    (cur_x + x2, cur_y + y2, cur_x + x, cur_y + y)
                } else {
                    (x2, y2, x, y)
                };
                out.push(SvgSeg::Cubic(ax1, ay1, ax2, ay2, ax, ay));
                last_cubic_cp = Some((ax2, ay2));
                last_quad_cp = None;
                cur_x = ax;
                cur_y = ay;
            }
            b'Q' | b'q' => {
                let (Some(qx), Some(qy), Some(x), Some(y)) = (
                    next_num(d, bytes, &mut i),
                    next_num(d, bytes, &mut i),
                    next_num(d, bytes, &mut i),
                    next_num(d, bytes, &mut i),
                ) else {
                    break;
                };
                let (aqx, aqy, ax, ay) = if cmd == b'q' {
                    (cur_x + qx, cur_y + qy, cur_x + x, cur_y + y)
                } else {
                    (qx, qy, x, y)
                };
                out.push(quad_to_cubic(cur_x, cur_y, aqx, aqy, ax, ay));
                last_quad_cp = Some((aqx, aqy));
                last_cubic_cp = None;
                cur_x = ax;
                cur_y = ay;
            }
            b'T' | b't' => {
                let (Some(x), Some(y)) = (next_num(d, bytes, &mut i), next_num(d, bytes, &mut i))
                else {
                    break;
                };
                let (aqx, aqy) = match last_quad_cp {
                    Some((px, py)) => (2.0 * cur_x - px, 2.0 * cur_y - py),
                    None => (cur_x, cur_y),
                };
                let (ax, ay) = if cmd == b't' {
                    (cur_x + x, cur_y + y)
                } else {
                    (x, y)
                };
                out.push(quad_to_cubic(cur_x, cur_y, aqx, aqy, ax, ay));
                last_quad_cp = Some((aqx, aqy));
                last_cubic_cp = None;
                cur_x = ax;
                cur_y = ay;
            }
            b'A' | b'a' => {
                let (
                    Some(rx),
                    Some(ry),
                    Some(rot_deg),
                    Some(large_arc),
                    Some(sweep),
                    Some(x),
                    Some(y),
                ) = (
                    next_num(d, bytes, &mut i),
                    next_num(d, bytes, &mut i),
                    next_num(d, bytes, &mut i),
                    next_flag(bytes, &mut i),
                    next_flag(bytes, &mut i),
                    next_num(d, bytes, &mut i),
                    next_num(d, bytes, &mut i),
                )
                else {
                    break;
                };
                let (ax, ay) = if cmd == b'a' {
                    (cur_x + x, cur_y + y)
                } else {
                    (x, y)
                };
                arc_to_cubics(
                    &mut out, cur_x, cur_y, rx, ry, rot_deg, large_arc, sweep, ax, ay,
                );
                last_cubic_cp = None;
                last_quad_cp = None;
                cur_x = ax;
                cur_y = ay;
            }
            b'Z' | b'z' => {
                out.push(SvgSeg::Close);
                cur_x = start_x;
                cur_y = start_y;
                cmd = 0;
                last_cubic_cp = None;
                last_quad_cp = None;
            }
            _ => {
                i += 1;
            }
        }
    }

    out
}

fn skip_ws_comma(bytes: &[u8], idx: &mut usize) {
    while *idx < bytes.len() && (bytes[*idx].is_ascii_whitespace() || bytes[*idx] == b',') {
        *idx += 1;
    }
}

fn next_flag(bytes: &[u8], idx: &mut usize) -> Option<bool> {
    skip_ws_comma(bytes, idx);
    if *idx >= bytes.len() {
        return None;
    }
    match bytes[*idx] {
        b'0' => {
            *idx += 1;
            Some(false)
        }
        b'1' => {
            *idx += 1;
            Some(true)
        }
        _ => None,
    }
}

fn next_num(d: &str, bytes: &[u8], idx: &mut usize) -> Option<f32> {
    skip_ws_comma(bytes, idx);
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
    if *idx < bytes.len() && (bytes[*idx] == b'e' || bytes[*idx] == b'E') {
        let mut exp_i = *idx + 1;
        if exp_i < bytes.len() && (bytes[exp_i] == b'+' || bytes[exp_i] == b'-') {
            exp_i += 1;
        }
        if exp_i < bytes.len() && bytes[exp_i].is_ascii_digit() {
            while exp_i < bytes.len() && bytes[exp_i].is_ascii_digit() {
                exp_i += 1;
            }
            *idx = exp_i;
        }
    }
    d[start..*idx].parse::<f32>().ok()
}

/// Promotes a quadratic Bezier `(p0, q, p1)` exactly into a cubic Bezier segment.
fn quad_to_cubic(x0: f32, y0: f32, qx: f32, qy: f32, x1: f32, y1: f32) -> SvgSeg {
    const TWO_THIRDS: f32 = 2.0 / 3.0;
    let c1x = x0 + TWO_THIRDS * (qx - x0);
    let c1y = y0 + TWO_THIRDS * (qy - y0);
    let c2x = x1 + TWO_THIRDS * (qx - x1);
    let c2y = y1 + TWO_THIRDS * (qy - y1);
    SvgSeg::Cubic(c1x, c1y, c2x, c2y, x1, y1)
}

/// Converts an SVG elliptical arc to cubic Beziers using W3C SVG F.6.5/F.6.6 center parameterization.
#[allow(clippy::too_many_arguments)]
fn arc_to_cubics(
    out: &mut Vec<SvgSeg>,
    x1_f: f32,
    y1_f: f32,
    rx_f: f32,
    ry_f: f32,
    phi_deg_f: f32,
    large_arc: bool,
    sweep: bool,
    x2_f: f32,
    y2_f: f32,
) {
    let (x1, y1, x2, y2) = (x1_f as f64, y1_f as f64, x2_f as f64, y2_f as f64);
    if (x1 - x2).abs() < 1e-6 && (y1 - y2).abs() < 1e-6 {
        return;
    }
    let mut rx = (rx_f as f64).abs();
    let mut ry = (ry_f as f64).abs();
    if rx < 1e-6 || ry < 1e-6 {
        out.push(SvgSeg::Line(x2_f, y2_f));
        return;
    }

    let (sin_phi, cos_phi) = (phi_deg_f as f64).to_radians().sin_cos();

    // F.6.5.1: Compute (x1', y1')
    let dx2 = (x1 - x2) * 0.5;
    let dy2 = (y1 - y2) * 0.5;
    let x1p = cos_phi * dx2 + sin_phi * dy2;
    let y1p = -sin_phi * dx2 + cos_phi * dy2;

    // F.6.6.3: Ensure radii are large enough
    let x1p2 = x1p * x1p;
    let y1p2 = y1p * y1p;
    let mut rx2 = rx * rx;
    let mut ry2 = ry * ry;
    let lambda = x1p2 / rx2 + y1p2 / ry2;
    if lambda > 1.0 {
        let s = lambda.sqrt();
        rx *= s;
        ry *= s;
        rx2 = rx * rx;
        ry2 = ry * ry;
    }

    // F.6.5.2: Compute (cx', cy')
    let num = (rx2 * ry2 - rx2 * y1p2 - ry2 * x1p2).max(0.0);
    let den = rx2 * y1p2 + ry2 * x1p2;
    let mut coef = if den.abs() < 1e-12 {
        0.0
    } else {
        (num / den).sqrt()
    };
    if large_arc == sweep {
        coef = -coef;
    }
    let cxp = coef * (rx * y1p / ry);
    let cyp = coef * (-ry * x1p / rx);

    // F.6.5.3: Compute (cx, cy) from (cx', cy')
    let cx = cos_phi * cxp - sin_phi * cyp + (x1 + x2) * 0.5;
    let cy = sin_phi * cxp + cos_phi * cyp + (y1 + y2) * 0.5;

    // F.6.5.5 & F.6.5.6: Compute start angle and sweep angle
    let ux = (x1p - cxp) / rx;
    let uy = (y1p - cyp) / ry;
    let vx = (-x1p - cxp) / rx;
    let vy = (-y1p - cyp) / ry;
    let theta1 = vec_angle(1.0, 0.0, ux, uy);
    let mut dtheta = vec_angle(ux, uy, vx, vy);
    if !sweep && dtheta > 0.0 {
        dtheta -= TAU;
    } else if sweep && dtheta < 0.0 {
        dtheta += TAU;
    }

    let n_segs = (dtheta.abs() / FRAC_PI_2).ceil().max(1.0) as usize;
    let map = |px: f64, py: f64| -> (f32, f32) {
        let sx = rx * px;
        let sy = ry * py;
        (
            (cos_phi * sx - sin_phi * sy + cx) as f32,
            (sin_phi * sx + cos_phi * sy + cy) as f32,
        )
    };

    for k in 0..n_segs {
        let a0 = theta1 + dtheta * (k as f64 / n_segs as f64);
        let a1 = theta1 + dtheta * ((k + 1) as f64 / n_segs as f64);
        let alpha = (4.0 / 3.0) * ((a1 - a0) * 0.25).tan();
        let (s0, c0) = a0.sin_cos();
        let (s1, c1) = a1.sin_cos();
        let (x1c, y1c) = map(c0 - alpha * s0, s0 + alpha * c0);
        let (x2c, y2c) = map(c1 + alpha * s1, s1 - alpha * c1);
        let (xe, ye) = if k + 1 == n_segs {
            (x2_f, y2_f)
        } else {
            map(c1, s1)
        };
        out.push(SvgSeg::Cubic(x1c, y1c, x2c, y2c, xe, ye));
    }
}

fn vec_angle(ux: f64, uy: f64, vx: f64, vy: f64) -> f64 {
    let dot = ux * vx + uy * vy;
    let cross = ux * vy - uy * vx;
    cross.atan2(dot)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::logos::{
        AISTUDIO_FRAME_SVG_D, AISTUDIO_SPARK_SVG_D, ANTIGRAVITY_SVG_D, CLAUDE_SVG_D, GROQ_SVG_D,
        OPENROUTER_SVG_D,
    };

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

    #[test]
    fn handles_compact_arc_flags_and_smooth_curves() {
        let arc_segs = parse_svg_segments("M10 10 a5 5 0 110 10 a5 5 0 110-10z");
        let cubics = arc_segs
            .iter()
            .filter(|s| matches!(s, SvgSeg::Cubic(..)))
            .count();
        assert!(cubics >= 4, "expected >=4 arc cubics, got {cubics}");
        for seg in arc_segs {
            if let SvgSeg::Cubic(x1, y1, x2, y2, x, y) = seg {
                assert!(x1.is_finite() && y1.is_finite() && x2.is_finite() && y2.is_finite());
                assert!(x.is_finite() && y.is_finite());
            }
        }

        let smooth_q = parse_svg_segments("M0 0 Q10 20 20 0 T40 0");
        assert_eq!(smooth_q.len(), 3);
        assert!(matches!(smooth_q[1], SvgSeg::Cubic(..)));
        assert!(matches!(smooth_q[2], SvgSeg::Cubic(_, _, _, _, 40.0, 0.0)));
    }
}
