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

    /// The 100% geometry now: each field the pass last wrote keeps its base; a field that differs was set since
    /// (a builder restyled it in place, or Hyperpane reused the node) and is a fresh 100% value. Field by field, so
    /// restyling one never rescales the others.
    fn merge(base: Geo, written: Geo, cur: Geo) -> Geo {
        let pick = |b: f32, w: f32, c: f32| if w == c { b } else { c };
        let pick_len = |b: Len, w: Len, c: Len| if w == c { b } else { c };
        Geo {
            w: pick_len(base.w, written.w, cur.w),
            h: pick_len(base.h, written.h, cur.h),
            pad: [0, 1, 2, 3].map(|i| pick(base.pad[i], written.pad[i], cur.pad[i])),
            gap: pick(base.gap, written.gap, cur.gap),
            radius: pick(base.radius, written.radius, cur.radius),
            border: pick(base.border, written.border, cur.border),
            row_h: pick(base.row_h, written.row_h, cur.row_h),
        }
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
    /// Per node id: its 100% geometry and the geometry the pass wrote, field by field.
    table: Vec<Option<(Geo, Geo)>>,
    /// Scratch: which nodes lie in an overlay that sizes itself from shaped text (reused, never shrunk).
    skip: Vec<bool>,
    /// Scratch: the pooled rows of virtual lists, with their list.
    pooled: Vec<(usize, usize)>,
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
        let n = ui.nodes.len();
        if self.table.len() < n {
            self.table.resize(n, None);
        }
        self.mark_text_sized_overlays(ui);
        for id in 0..n {
            if self.skip[id] {
                self.table[id] = None;
                continue;
            }
            // A pooled row is as tall as its list says, set below: Hyperpane makes it at the list's height, which is
            // already zoomed by then.
            let own_h = ui.nodes[id].parent.is_none_or(|p| !is_virtual(ui, p));
            let cur = Geo::of(ui, id);
            let base = match self.table[id] {
                Some((base, written)) => Geo::merge(base, written, cur),
                None => cur,
            };
            let new = Geo { h: if own_h { base.scaled(z).h } else { cur.h }, ..base.scaled(z) };
            if new != cur {
                new.write(ui, id);
            }
            self.table[id] = Some((base, new));
        }
        self.size_pooled_rows(ui);
        if changed {
            self.applied = Some(z);
            ui.damage_all();
        }
    }

    /// Gives every pooled row of a virtual list the height the list counts with.
    fn size_pooled_rows(&mut self, ui: &mut Ui) {
        self.pooled.clear();
        for (id, n) in ui.nodes.iter().enumerate() {
            if is_virtual(ui, id) {
                self.pooled.extend(n.children.iter().map(|&row| (row, id)));
            }
        }
        for &(row, list) in &self.pooled {
            let h = Len::Px(Geo::of(ui, list).row_h);
            if ui.nodes[row].style.h != h {
                ui.nodes[row].style.h = h;
                ui.mark_dirty(row);
            }
            if let Some((_, written)) = &mut self.table[row] {
                written.h = h;
            }
        }
    }

    /// Hyperpane's context menus and submenus measure their width from text already shaped at the zoom, so
    /// scaling them again would double it: they are left alone and drawn from a pre-zoomed style instead
    /// (`ui::context_menus::calm_charcoal_style`). They are told apart by the root Hyperpane builds for them.
    fn mark_text_sized_overlays(&mut self, ui: &Ui) {
        let n = ui.nodes.len();
        self.skip.clear();
        self.skip.resize(n, false);
        for root in 0..n {
            // A freed slot keeps its old style but loses its name: only a live, named menu root counts.
            let live_menu = ui.nodes[root].parent.is_none() && ui.name(root).is_some() && is_menu_root(&ui.nodes[root].style);
            if root != ui.root && live_menu {
                let mut stack = vec![root];
                while let Some(id) = stack.pop() {
                    self.skip[id] = true;
                    stack.extend_from_slice(&ui.nodes[id].children);
                }
            }
        }
    }
}

fn is_virtual(ui: &Ui, id: usize) -> bool {
    matches!(&ui.nodes[id].kind, Kind::List { virt: Some(_), .. })
}

/// The root of a Hyperpane context menu (or submenu) drawn in Hearth's menu colours: `ui.open_context_menu` gives
/// it a 2 px gap, which no Hearth overlay uses.
fn is_menu_root(s: &Style) -> bool {
    s.fill == Some(theme::POPOVER_BG) && s.border.map(|b| b.1) == Some(theme::POPOVER_BORDER) && s.gap == 2.0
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
    fn restyling_one_field_in_place_never_rescales_the_others() {
        let (mut ui, row, _) = tree();
        let mut pass = ZoomPass::default();
        set_zoom(1.2);
        pass.sync(&mut ui);
        // What refresh_inspector does on every resize: rewrite the padding, leave the rest.
        for _ in 0..10 {
            ui.nodes[row].style.pad = [12.0, 4.0, 12.0, 4.0];
            pass.sync(&mut ui);
            let s = &ui.nodes[row].style;
            assert_eq!(s.h, Len::Px(33.5 + MARK), "the height does not compound");
            assert_eq!(s.gap, 9.5 + MARK);
            assert_eq!(s.pad, [14.5, 4.75, 14.5, 4.75].map(|v| v + MARK));
        }
        // A border toggled on and off (set_border) leaves the size alone too.
        ui.nodes[row].style.border = None;
        pass.sync(&mut ui);
        assert_eq!(ui.nodes[row].style.h, Len::Px(33.5 + MARK));
        set_zoom(1.0);
        pass.sync(&mut ui);
        let s = &ui.nodes[row].style;
        assert_eq!((s.h, s.pad, s.gap, s.radius), (Len::Px(28.0), [12.0, 4.0, 12.0, 4.0], 8.0, 7.0), "100% is exact");
    }

    #[test]
    fn the_pooled_rows_of_a_virtual_list_are_scaled_once() {
        use std::rc::Rc;
        let mut ui = Ui::new(theme_for(&DARK));
        ui.size = (400.0, 900.0);
        let mut pass = ZoomPass::default();
        set_zoom(1.2);
        let make = Rc::new(|ui: &mut Ui, row| {
            ui.row(row, Style::new().w(Len::Fill(1.0)).h(Len::Px(20.0)));
        });
        let list = ui.virtual_list(ui.root, 50, 30.0, make, Rc::new(|_, _, _| {}), Style::new().w(Len::Fill(1.0)).h(Len::Px(300.0)));
        // Hyperpane makes the rows while it lays out, after the pass has scaled the list.
        for _ in 0..3 {
            pass.sync(&mut ui);
            ui.layout();
        }
        let shown: Vec<_> = ui.virtual_rows(list).into_iter().filter(|r| r.1.is_some()).collect();
        assert!(shown.len() > 9);
        for w in shown.windows(2) {
            let (a, b) = (ui.nodes[w[0].0].rect, ui.nodes[w[1].0].rect);
            assert!((a.h - 36.0).abs() < 0.1 && (b.y - a.bottom()).abs() < 0.1, "{a:?} then {b:?}");
        }
        assert_eq!(ui.nodes[ui.nodes[shown[0].0].children[0]].style.h, Len::Px(24.0 + MARK));
        set_zoom(1.0);
        pass.sync(&mut ui);
        ui.layout();
        assert_eq!(ui.nodes[shown[0].0].rect.h, 30.0);
        assert_eq!(ui.nodes[ui.nodes[shown[0].0].children[0]].style.h, Len::Px(20.0));
    }

    #[test]
    fn context_menus_fit_their_longest_label_at_80_and_150_percent() {
        use hyperpane::menu::{MenuEntry, MenuItem};
        let f = crate::theme::fonts();
        let long = "Copy the session's working directory path";
        for z in [0.8_f32, 1.5] {
            set_zoom(z);
            hyperpane::text::set_text_scale(z);
            let mut ui = Ui::new(theme_for(&DARK));
            ui.size = (1600.0, 1000.0);
            let mut pass = ZoomPass::default();
            // An ordinary node, to show the pass did run.
            let plain = ui.row(ui.root, Style::new().h(Len::Px(20.0)));
            let entries = vec![MenuEntry::Item(MenuItem::new("open", "Open")), MenuEntry::Item(MenuItem::new("copy", long))];
            let style = crate::ui::calm_charcoal_style(&DARK, &f);
            let menu = ui.open_context_menu(100.0, 100.0, &entries, style).root;
            let before = ui.nodes[menu].style.w;
            pass.sync(&mut ui);
            ui.layout();
            assert_ne!(ui.nodes[plain].style.h, Len::Px(20.0), "{z}: the pass ran");
            assert_eq!(ui.nodes[menu].style.w, before, "{z}: a menu's width is never scaled a second time");
            let label_w = hyperpane::text::shape(f.sans, crate::theme::TEXT_UI, long).width;
            let w = ui.nodes[menu].rect.w;
            assert!(w >= label_w + 2.0 * style.padding + 20.0, "{z}: {w} holds the {label_w} px label");
            assert!(w <= label_w + 2.0 * style.padding + 20.0 + 2.0, "{z}: {w} is not padded twice");
            assert!((style.row_height - 30.0 * z).abs() < 0.01, "{z}: rows follow the zoom");
        }
        set_zoom(1.0);
        hyperpane::text::set_text_scale(1.0);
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
