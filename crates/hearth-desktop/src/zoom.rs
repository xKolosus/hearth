//! The UI zoom (Ctrl+= / Ctrl+- / Ctrl+0, and the Settings row): one factor that scales text, spacing and
//! control heights together.
//!
//! Hyperpane has no app-level zoom yet, so it is done in two parts:
//! - **Text** follows Hyperpane's text scale (`hyperpane::text::set_text_scale`), set to the system's text size
//!   times the zoom: every label, field and paragraph (and canvas-drawn text) is reshaped at once.
//! - **Geometry** (fixed widths and heights, paddings, gaps, radii, borders, virtual-list rows) is scaled by
//!   [`ZoomPass::sync`], which walks the node tree after each batch of UI work. It remembers, per node, the
//!   100% value and what it wrote, so a node built later (or restyled) is scaled once and only once.
//!
//! At 100% the pass returns at once: no work, no allocation, nothing per frame while idle.

use crate::theme;
use hyperpane::widgets::{Kind, Len, Style, Ui};

/// A node's scalable geometry.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Geo {
    w: Len,
    h: Len,
    pad: [f32; 4],
    gap: f32,
    radius: f32,
    border: f32,
    /// A virtual list's row height (0 for any other node).
    row_h: f32,
}

impl Geo {
    fn of(ui: &Ui, id: usize) -> Geo {
        let n = &ui.nodes[id];
        let s: &Style = &n.style;
        let row_h = match &n.kind {
            Kind::List { virt: Some(v), .. } => v.row_h,
            _ => 0.0,
        };
        Geo { w: s.w, h: s.h, pad: s.pad, gap: s.gap, radius: s.radius, border: s.border.map_or(0.0, |b| b.0), row_h }
    }

    fn scaled(self, z: f32) -> Geo {
        let px = |v: f32| scale_px(v, z);
        let len = |l: Len| match l {
            Len::Px(v) => Len::Px(px(v)),
            other => other,
        };
        Geo {
            w: len(self.w),
            h: len(self.h),
            pad: self.pad.map(px),
            gap: px(self.gap),
            radius: px(self.radius),
            // Hairlines stay one pixel wide: they are lines, not spacing.
            border: if self.border <= 1.0 { self.border } else { px(self.border) },
            row_h: px(self.row_h),
        }
    }

    fn write(self, ui: &mut Ui, id: usize) {
        let n = &mut ui.nodes[id];
        n.style.w = self.w;
        n.style.h = self.h;
        n.style.pad = self.pad;
        n.style.gap = self.gap;
        n.style.radius = self.radius;
        if let Some(b) = n.style.border.as_mut() {
            b.0 = self.border;
        }
        if let Kind::List { virt: Some(v), .. } = &mut n.kind {
            v.row_h = self.row_h;
        }
        ui.mark_dirty(id);
    }
}

/// Quarter-pixel rounding keeps edges crisp without moving the 4 px grid by more than a hair.
fn round_px(v: f32) -> f32 {
    (v * 4.0).round() / 4.0
}

/// A thousandth of a pixel the pass adds to every value it scales. Builders write values on the quarter-pixel
/// grid, so a node whose slot Hyperpane reused for a new node (same id, new builder values) can never look like
/// one the pass already scaled, even when the new value equals the old scaled one. Invisible on screen.
const MARK: f32 = 1.0 / 1024.0;

/// `v` at zoom `z`, marked as written by the pass (100% and zero are written back exactly).
fn scale_px(v: f32, z: f32) -> f32 {
    if v == 0.0 || z == 1.0 {
        v
    } else {
        round_px(v * z) + MARK
    }
}

/// Applies [`theme::zoom`] to the node tree.
#[derive(Default)]
pub struct ZoomPass {
    /// The zoom the tree is at.
    applied: Option<f32>,
    /// Per node id: its 100% geometry and the geometry the pass wrote.
    table: Vec<Option<(Geo, Geo)>>,
}

impl ZoomPass {
    /// Brings every node to the current zoom. Cheap when nothing changed; free at 100%.
    pub fn sync(&mut self, ui: &mut Ui) {
        let z = theme::zoom();
        let at = self.applied.unwrap_or(1.0);
        if z == 1.0 && at == 1.0 {
            return;
        }
        let changed = (z - at).abs() > f32::EPSILON;
        if self.table.len() < ui.nodes.len() {
            self.table.resize(ui.nodes.len(), None);
        }
        for id in 0..ui.nodes.len() {
            let cur = Geo::of(ui, id);
            let base = match self.table[id] {
                Some((base, written)) if written == cur => base,
                _ => cur,
            };
            let new = base.scaled(z);
            if new != cur {
                new.write(ui, id);
            }
            self.table[id] = Some((base, new));
        }
        if changed {
            self.applied = Some(z);
            ui.damage_all();
        }
    }
}

/// The text scale Hyperpane should use: the system's text size times the zoom.
pub fn text_scale_for(system_text_scale: f32) -> f32 {
    system_text_scale.max(0.5) * theme::zoom()
}

/// Sets Hyperpane's text scale for the zoom and reshapes every text if it changed.
pub fn apply_text_scale(ui: &mut Ui, system_text_scale: f32) {
    let want = text_scale_for(system_text_scale);
    if (hyperpane::text::text_scale() - want).abs() > f32::EPSILON {
        hyperpane::text::set_text_scale(want);
        ui.text_scale_changed();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{set_zoom, theme_for, DARK};

    fn tree() -> (Ui, usize, usize) {
        let mut ui = Ui::new(theme_for(&DARK));
        let row = ui.row(ui.root, Style::new().h(Len::Px(28.0)).pad(12.0, 4.0, 12.0, 4.0).gap(8.0).radius(7.0).border(1.0, DARK.line));
        let fill = ui.column(row, Style::new().w(Len::Fill(1.0)));
        (ui, row, fill)
    }

    #[test]
    fn zoom_scales_fixed_geometry_once_and_back() {
        let (mut ui, row, fill) = tree();
        let mut pass = ZoomPass::default();
        set_zoom(1.2);
        pass.sync(&mut ui);
        let s = &ui.nodes[row].style;
        assert_eq!(s.h, Len::Px(33.5 + MARK));
        assert_eq!(s.pad, [14.5, 4.75, 14.5, 4.75].map(|v| v + MARK));
        assert_eq!(s.gap, 9.5 + MARK);
        assert_eq!(s.border.unwrap().0, 1.0, "hairlines stay one pixel");
        assert_eq!(ui.nodes[fill].style.w, Len::Fill(1.0), "shares are not sizes");
        // A second pass at the same zoom changes nothing.
        pass.sync(&mut ui);
        assert_eq!(ui.nodes[row].style.h, Len::Px(33.5 + MARK));
        // A node built after the zoom is scaled when the pass next runs, once.
        let late = ui.row(ui.root, Style::new().h(Len::Px(20.0)));
        pass.sync(&mut ui);
        pass.sync(&mut ui);
        assert_eq!(ui.nodes[late].style.h, Len::Px(24.0 + MARK));
        // Back to 100%: every node returns to what its builder asked for.
        set_zoom(1.0);
        pass.sync(&mut ui);
        assert_eq!(ui.nodes[row].style.h, Len::Px(28.0));
        assert_eq!(ui.nodes[row].style.pad, [12.0, 4.0, 12.0, 4.0]);
        assert_eq!(ui.nodes[late].style.h, Len::Px(20.0));
    }

    #[test]
    fn a_reused_slot_with_new_builder_values_is_scaled_even_if_they_equal_the_old_scaled_ones() {
        let (mut ui, row, _) = tree();
        let mut pass = ZoomPass::default();
        set_zoom(1.2);
        let child = ui.row(row, Style::new().h(Len::Px(20.0)));
        pass.sync(&mut ui);
        assert_eq!(ui.nodes[child].style.h, Len::Px(24.0 + MARK));
        // The list is rebuilt in one callback: the slot is freed and reused by a 24 px row.
        ui.clear(row);
        let reused = ui.row(row, Style::new().h(Len::Px(24.0)));
        assert_eq!(reused, child, "Hyperpane reuses the freed slot");
        pass.sync(&mut ui);
        assert_eq!(ui.nodes[reused].style.h, Len::Px(28.75 + MARK), "24 px at 120%, not left at 24");
        set_zoom(1.0);
    }

    #[test]
    fn at_100_percent_the_pass_does_nothing() {
        let (mut ui, row, _) = tree();
        set_zoom(1.0);
        let mut pass = ZoomPass::default();
        pass.sync(&mut ui);
        assert!(pass.table.is_empty(), "no table is even built at 100%");
        assert_eq!(ui.nodes[row].style.h, Len::Px(28.0));
    }

    #[test]
    fn text_scale_follows_system_times_zoom() {
        set_zoom(1.3);
        assert!((text_scale_for(1.25) - 1.625).abs() < 1e-5);
        set_zoom(1.0);
        assert_eq!(text_scale_for(1.0), 1.0);
    }
}
