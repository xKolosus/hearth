//! Pure vector navigation icons for Hearth Desktop's 48px Left Icon Rail (Option A).
//! Drawn directly through Hyperpane's `Canvas` with pixel-balanced strokes so every
//! icon stays razor-crisp from 100% (`18×18`) through 200% HiDPI (`36×36`).

use super::ViewMode;
use hyperpane::canvas::{Canvas, Color, Path, Rect};

/// Standard cubic Bézier approximation factor for a quarter-circle arc.
const CIRCLE_KAPPA: f32 = 0.552_284_75;

/// Vector navigation icons for the left rail and sidebar toggle controls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavIcon {
    Workspace,
    Board,
    Gallery,
    Anvil,
    Claims,
    Usage,
    Chat,
    #[cfg_attr(not(test), allow(dead_code))]
    ToggleDrawer,
    Settings,
}

impl NavIcon {
    #[cfg(test)]
    pub const ALL: [NavIcon; 9] = [
        NavIcon::Workspace,
        NavIcon::Board,
        NavIcon::Gallery,
        NavIcon::Anvil,
        NavIcon::Claims,
        NavIcon::Usage,
        NavIcon::Chat,
        NavIcon::ToggleDrawer,
        NavIcon::Settings,
    ];
}

/// Maps every [`ViewMode`] to its corresponding rail [`NavIcon`].
#[cfg_attr(not(test), allow(dead_code))]
pub fn icon_for_view(view: ViewMode) -> NavIcon {
    match view {
        ViewMode::Focus => NavIcon::Workspace,
        ViewMode::Fleet => NavIcon::Board,
        ViewMode::Gallery => NavIcon::Gallery,
        ViewMode::Anvil => NavIcon::Anvil,
        ViewMode::Claims => NavIcon::Claims,
        ViewMode::Charts => NavIcon::Usage,
        ViewMode::Chat => NavIcon::Chat,
        ViewMode::Settings => NavIcon::Settings,
    }
}

fn centered_square(r: Rect, pad_frac: f32) -> Rect {
    let size = r.w.min(r.h);
    let pad = size * pad_frac;
    let side = (size - pad * 2.0).max(1.0);
    Rect::new(
        r.x + (r.w - size) * 0.5 + pad,
        r.y + (r.h - size) * 0.5 + pad,
        side,
        side,
    )
}

fn circle_path(cx: f32, cy: f32, radius: f32) -> Path {
    let k = radius * CIRCLE_KAPPA;
    let mut p = Path::new();
    p.move_to(cx + radius, cy);
    p.cubic_to(cx + radius, cy + k, cx + k, cy + radius, cx, cy + radius);
    p.cubic_to(cx - k, cy + radius, cx - radius, cy + k, cx - radius, cy);
    p.cubic_to(cx - radius, cy - k, cx - k, cy - radius, cx, cy - radius);
    p.cubic_to(cx + k, cy - radius, cx + radius, cy - k, cx + radius, cy);
    p.close();
    p
}

/// Draws `icon` centered inside a padded square sub-rect of `r` using `ink`.
pub fn draw_nav_icon(c: &mut dyn Canvas, r: Rect, icon: NavIcon, ink: Color) {
    let sq = centered_square(r, 0.125);
    let s = sq.w;
    let sw = (s * 0.088).max(1.25);
    let px = |nx: f32| sq.x + nx * s;
    let py = |ny: f32| sq.y + ny * s;

    match icon {
        NavIcon::Workspace => {
            // Crisp rounded chat bubble with bottom-left speech tail.
            let top = 0.06;
            let bottom = 0.74;
            let rad = 0.14;
            let k = rad * CIRCLE_KAPPA;
            let mut p = Path::new();
            p.move_to(px(rad), py(top));
            p.line_to(px(1.0 - rad), py(top));
            p.cubic_to(
                px(1.0 - rad + k),
                py(top),
                px(1.0),
                py(top + rad - k),
                px(1.0),
                py(top + rad),
            );
            p.line_to(px(1.0), py(bottom - rad));
            p.cubic_to(
                px(1.0),
                py(bottom - rad + k),
                px(1.0 - rad + k),
                py(bottom),
                px(1.0 - rad),
                py(bottom),
            );
            p.line_to(px(0.28), py(bottom));
            p.line_to(px(0.0), py(0.94));
            p.line_to(px(0.0), py(top + rad));
            p.cubic_to(
                px(0.0),
                py(top + rad - k),
                px(rad - k),
                py(top),
                px(rad),
                py(top),
            );
            p.close();
            c.stroke_path(&p, ink, sw);
        }
        NavIcon::Board => {
            // Two staggered vertical Kanban lanes.
            let rad = s * 0.11;
            let left = Rect::new(px(0.04), py(0.06), s * 0.41, s * 0.88);
            let right = Rect::new(px(0.55), py(0.06), s * 0.41, s * 0.58);
            c.stroke_round_rect(left, rad, ink, sw);
            c.stroke_round_rect(right, rad, ink, sw);
        }
        NavIcon::Gallery => {
            // Framed image with filled sun dot and anchored mountain peak.
            c.stroke_round_rect(sq, s * 0.14, ink, sw);
            let sun = circle_path(px(0.31), py(0.31), s * 0.095);
            c.fill_path(&sun, ink);
            let half = sw * 0.5;
            let mut ridge = Path::new();
            ridge.move_to(px(1.0) - half, py(0.68));
            ridge.line_to(px(0.68), py(0.44));
            ridge.line_to(px(0.18), py(1.0) - half);
            c.stroke_path(&ridge, ink, sw);
        }
        NavIcon::Anvil => {
            // The logo's anvil from the side: a pointed horn, a flat face, a waist and a foot.
            let mut p = Path::new();
            p.move_to(px(0.0), py(0.20));
            p.line_to(px(1.0), py(0.20));
            p.line_to(px(1.0), py(0.42));
            p.cubic_to(px(0.80), py(0.43), px(0.68), py(0.50), px(0.68), py(0.62));
            p.line_to(px(0.86), py(0.86));
            p.line_to(px(0.26), py(0.86));
            p.line_to(px(0.44), py(0.62));
            p.cubic_to(px(0.42), py(0.46), px(0.14), py(0.46), px(0.0), py(0.20));
            p.close();
            c.stroke_path(&p, ink, sw);
        }
        NavIcon::Claims => {
            // Rounded padlock body with circular shackle arch tucked into the top border.
            let body = Rect::new(px(0.11), py(0.44), s * 0.78, s * 0.54);
            c.stroke_round_rect(body, s * 0.14, ink, sw);
            let sr = 0.22;
            let sk = sr * CIRCLE_KAPPA;
            let cy = 0.27;
            let top_anchor = py(0.44) + sw * 0.5;
            let mut shackle = Path::new();
            shackle.move_to(px(0.50 - sr), top_anchor);
            shackle.line_to(px(0.50 - sr), py(cy));
            shackle.cubic_to(
                px(0.50 - sr),
                py(cy - sk),
                px(0.50 - sk),
                py(cy - sr),
                px(0.50),
                py(cy - sr),
            );
            shackle.cubic_to(
                px(0.50 + sk),
                py(cy - sr),
                px(0.50 + sr),
                py(cy - sk),
                px(0.50 + sr),
                py(cy),
            );
            shackle.line_to(px(0.50 + sr), top_anchor);
            c.stroke_path(&shackle, ink, sw);
        }
        NavIcon::Usage => {
            // Three ascending crisp rounded quota bars.
            let rad = s * 0.06;
            c.fill_round_rect(Rect::new(px(0.08), py(0.54), s * 0.20, s * 0.36), rad, ink);
            c.fill_round_rect(Rect::new(px(0.40), py(0.32), s * 0.20, s * 0.58), rad, ink);
            c.fill_round_rect(Rect::new(px(0.72), py(0.10), s * 0.20, s * 0.80), rad, ink);
        }
        NavIcon::Chat => {
            // Two speech bubbles, the front one over the other's corner, its tail at the right.
            c.stroke_round_rect(Rect::new(px(0.30), py(0.36), s * 0.70, s * 0.48), s * 0.13, ink, sw);
            let mut tail = Path::new();
            tail.move_to(px(0.66), py(0.84));
            tail.line_to(px(0.85), py(1.0));
            tail.line_to(px(0.85), py(0.84));
            c.stroke_path(&tail, ink, sw);
            let k = 0.12 * (1.0 - CIRCLE_KAPPA);
            let mut back = Path::new();
            back.move_to(px(0.16), py(0.62));
            back.line_to(px(0.12), py(0.62));
            back.cubic_to(px(k), py(0.62), px(0.0), py(0.62 - k), px(0.0), py(0.50));
            back.line_to(px(0.0), py(0.14));
            back.cubic_to(px(0.0), py(0.02 + k), px(k), py(0.02), px(0.12), py(0.02));
            back.line_to(px(0.60), py(0.02));
            back.cubic_to(px(0.72 - k), py(0.02), px(0.72), py(0.02 + k), px(0.72), py(0.14));
            back.line_to(px(0.72), py(0.22));
            c.stroke_path(&back, ink, sw);
        }
        NavIcon::ToggleDrawer => {
            // Sidebar rectangle with vertical left pane divider.
            let frame = Rect::new(px(0.0), py(0.06), s, s * 0.88);
            c.stroke_round_rect(frame, s * 0.14, ink, sw);
            let div_x = px(0.33);
            let half = sw * 0.5;
            c.line(div_x, frame.y + half, div_x, frame.bottom() - half, ink, sw);
        }
        NavIcon::Settings => {
            // Three crisp horizontal slider tracks with hollow ring knobs.
            let lx = px(0.03);
            let rx = px(0.97);
            let kr = s * 0.105;
            for (ny, nx) in [(0.16_f32, 0.30_f32), (0.50, 0.70), (0.84, 0.42)] {
                let cy = py(ny);
                let cx = px(nx);
                if cx - kr > lx {
                    c.line(lx, cy, cx - kr, cy, ink, sw);
                }
                if cx + kr < rx {
                    c.line(cx + kr, cy, rx, cy, ink, sw);
                }
                let knob = circle_path(cx, cy, kr);
                c.stroke_path(&knob, ink, sw);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{theme_for, DARK};
    use hyperpane::skia::render_offscreen;
    use hyperpane::widgets::{Style, Ui};
    use std::rc::Rc;

    #[test]
    fn every_nav_icon_renders_distinct_non_background_pixels_at_1x_and_2x() {
        let bg = Color::hex(0x050608);
        let ink = Color::hex(0xD8DCE4);
        let p = DARK;

        for (dim, min_px) in [(18u32, 20usize), (36u32, 80usize)] {
            let mut rendered: Vec<(NavIcon, Vec<u8>)> = Vec::new();
            for icon in NavIcon::ALL {
                let mut th = theme_for(&p);
                th.bg = bg;
                let mut ui = Ui::new(th);
                ui.custom(
                    ui.root,
                    Rc::new(move |c, r| draw_nav_icon(c, r, icon, ink)),
                    Style::new().size(dim as f32, dim as f32),
                );
                let (_ms, pm) = render_offscreen(&mut ui, dim, dim, 1.0);
                let non_bg = pm
                    .data()
                    .chunks_exact(4)
                    .filter(|px| px[0] != bg.r || px[1] != bg.g || px[2] != bg.b)
                    .count();
                assert!(
                    non_bg >= min_px,
                    "{icon:?} expected >= {min_px} non-background pixels at {dim}x{dim}, got {non_bg}"
                );
                rendered.push((icon, pm.data().to_vec()));
            }

            for i in 0..rendered.len() {
                for j in (i + 1)..rendered.len() {
                    assert_ne!(
                        rendered[i].1, rendered[j].1,
                        "{:?} and {:?} rendered identically at {dim}x{dim}",
                        rendered[i].0, rendered[j].0
                    );
                }
            }
        }
    }

    #[test]
    fn icon_for_view_maps_every_view_mode_uniquely() {
        let views = [
            ViewMode::Focus,
            ViewMode::Fleet,
            ViewMode::Gallery,
            ViewMode::Anvil,
            ViewMode::Claims,
            ViewMode::Charts,
            ViewMode::Chat,
            ViewMode::Settings,
        ];
        let mut mapped = Vec::with_capacity(views.len());
        for view in views {
            let icon = icon_for_view(view);
            assert_ne!(icon, NavIcon::ToggleDrawer);
            assert!(
                !mapped.contains(&icon),
                "ViewMode::{view:?} collided on {icon:?}"
            );
            mapped.push(icon);
        }
    }
}
