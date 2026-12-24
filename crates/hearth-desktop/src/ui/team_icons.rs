//! Small vector icons of the Team block and the inspector sections: status marks, the "handed off" glyph,
//! chevrons and quota gauges. All are drawn with paths on a 24-unit grid, scaled to the rectangle they get.

use super::team_tree::RowStatus;
use super::{Canvas, Color, Palette, Rect};
use hyperpane::canvas::Path;

const KAPPA: f32 = 0.552_284_8;

/// A scaled view of the 24-unit icon grid inside `r`.
pub(super) struct Grid {
    x: f32,
    y: f32,
    s: f32,
}

impl Grid {
    pub(super) fn new(r: Rect) -> Grid {
        let side = r.w.min(r.h);
        Grid { x: r.x + (r.w - side) * 0.5, y: r.y + (r.h - side) * 0.5, s: side / 24.0 }
    }
    fn px(&self, v: f32) -> f32 {
        self.x + v * self.s
    }
    fn py(&self, v: f32) -> f32 {
        self.y + v * self.s
    }
    pub(super) fn width(&self, w: f32) -> f32 {
        (w * self.s).max(1.0)
    }
    pub(super) fn circle(&self, cx: f32, cy: f32, r: f32) -> Path {
        let (cx, cy, r) = (self.px(cx), self.py(cy), r * self.s);
        let k = r * KAPPA;
        let mut p = Path::new();
        p.move_to(cx + r, cy);
        p.cubic_to(cx + r, cy + k, cx + k, cy + r, cx, cy + r);
        p.cubic_to(cx - k, cy + r, cx - r, cy + k, cx - r, cy);
        p.cubic_to(cx - r, cy - k, cx - k, cy - r, cx, cy - r);
        p.cubic_to(cx + k, cy - r, cx + r, cy - k, cx + r, cy);
        p.close();
        p
    }
    /// An arc clockwise from `a0` to `a1` degrees (0 = 3 o'clock), at most 90 degrees per curve.
    pub(super) fn arc(&self, cx: f32, cy: f32, r: f32, a0: f32, a1: f32) -> Path {
        let (cx, cy, r) = (self.px(cx), self.py(cy), r * self.s);
        let pt = |a: f32| (cx + r * a.to_radians().cos(), cy + r * a.to_radians().sin());
        let mut p = Path::new();
        let (sx, sy) = pt(a0);
        p.move_to(sx, sy);
        let steps = ((a1 - a0) / 90.0).ceil().max(1.0) as usize;
        let step = (a1 - a0) / steps as f32;
        for i in 0..steps {
            let (s, e) = (a0 + step * i as f32, a0 + step * (i + 1) as f32);
            let k = 4.0 / 3.0 * ((e - s).to_radians() / 4.0).tan() * r;
            let (x0, y0) = pt(s);
            let (x1, y1) = pt(e);
            let (t0, t1) = (s.to_radians(), e.to_radians());
            p.cubic_to(x0 - k * t0.sin(), y0 + k * t0.cos(), x1 + k * t1.sin(), y1 - k * t1.cos(), x1, y1);
        }
        p
    }
    pub(super) fn polyline(&self, pts: &[(f32, f32)]) -> Path {
        let mut p = Path::new();
        for (i, &(x, y)) in pts.iter().enumerate() {
            if i == 0 {
                p.move_to(self.px(x), self.py(y));
            } else {
                p.line_to(self.px(x), self.py(y));
            }
        }
        p
    }
}

/// The status mark of a Team row: 18px in the feed, 15px in the inspector.
pub(super) fn draw_status_icon(c: &mut dyn Canvas, r: Rect, status: RowStatus, p: &Palette) {
    let g = Grid::new(r);
    match status {
        RowStatus::Running => {
            c.stroke_path(&g.circle(12.0, 12.0, 8.0), p.green.alpha(70), g.width(2.6));
            c.stroke_path(&g.arc(12.0, 12.0, 8.0, -90.0, 0.0), p.green, g.width(2.6));
            c.fill_path(&g.circle(12.0, 12.0, 2.6), p.green);
        }
        RowStatus::Waiting => {
            c.stroke_path(&g.circle(12.0, 12.0, 8.5), p.amber, g.width(2.0));
            c.stroke_path(&g.polyline(&[(12.0, 7.5), (12.0, 12.0), (15.0, 14.0)]), p.amber, g.width(2.0));
        }
        RowStatus::Queued => {
            // A dashed ring: nine dashes of 3 units with 3 units between them.
            for i in 0..9 {
                let a = i as f32 * 40.0;
                c.stroke_path(&g.arc(12.0, 12.0, 8.5, a, a + 20.0), p.muted.alpha(170), g.width(1.8));
            }
        }
        RowStatus::Done => {
            c.fill_path(&g.circle(12.0, 12.0, 8.5), p.surface_alt);
            c.stroke_path(&g.circle(12.0, 12.0, 8.5), p.hairline_strong, g.width(1.6));
            c.stroke_path(&g.polyline(&[(8.0, 12.3), (10.8, 15.0), (16.0, 9.5)]), p.muted, g.width(2.0));
        }
        RowStatus::Needs => {
            c.fill_path(&g.circle(12.0, 12.0, 9.0), p.red);
            c.stroke_path(&g.polyline(&[(12.0, 7.0), (12.0, 13.0)]), p.bg, g.width(2.4));
            c.fill_path(&g.circle(12.0, 16.6, 1.4), p.bg);
        }
    }
}

/// A box with an arrow leaving it: the row was handed off from another session.
pub(super) fn draw_handed_off(c: &mut dyn Canvas, r: Rect, ink: Color) {
    let g = Grid::new(r);
    let w = g.width(2.0);
    c.stroke_path(&g.polyline(&[(14.0, 4.0), (20.0, 4.0), (20.0, 10.0)]), ink, w);
    c.stroke_path(&g.polyline(&[(20.0, 4.0), (11.0, 13.0)]), ink, w);
    let mut b = Path::new();
    b.move_to(g.px(18.0), g.py(14.0));
    b.line_to(g.px(18.0), g.py(19.0));
    b.quad_to(g.px(18.0), g.py(20.0), g.px(17.0), g.py(20.0));
    b.line_to(g.px(5.0), g.py(20.0));
    b.quad_to(g.px(4.0), g.py(20.0), g.px(4.0), g.py(19.0));
    b.line_to(g.px(4.0), g.py(7.0));
    b.quad_to(g.px(4.0), g.py(6.0), g.px(5.0), g.py(6.0));
    b.line_to(g.px(10.0), g.py(6.0));
    c.stroke_path(&b, ink, w);
}

/// A chevron pointing down (open) or right (folded).
pub(super) fn draw_chevron(c: &mut dyn Canvas, r: Rect, open: bool, ink: Color) {
    let g = Grid::new(r);
    let pts: [(f32, f32); 3] = if open { [(6.0, 9.0), (12.0, 15.0), (18.0, 9.0)] } else { [(9.0, 6.0), (15.0, 12.0), (9.0, 18.0)] };
    c.stroke_path(&g.polyline(&pts), ink, g.width(2.2));
}

/// A thin quota gauge: a track and a filled share of it.
pub(super) fn draw_gauge(c: &mut dyn Canvas, r: Rect, fraction: f32, fill: Color, track: Color) {
    let h = r.h.min(4.0 * crate::theme::zoom());
    let bar = Rect::new(r.x, r.y + (r.h - h) * 0.5, r.w, h);
    c.fill_round_rect(bar, h * 0.5, track);
    let w = (bar.w * fraction.clamp(0.0, 1.0)).max(if fraction > 0.0 { h } else { 0.0 });
    if w > 0.0 {
        c.fill_round_rect(Rect::new(bar.x, bar.y, w.min(bar.w), h), h * 0.5, fill);
    }
}
