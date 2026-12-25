//! The small icons of Settings' sections and its "back to the usual" arrow, on the same 24-unit grid as the Team's.

use super::nav_icons::{draw_nav_icon, NavIcon};
use super::settings_table::Page;
use super::team_icons::Grid;
use super::{Canvas, Color, Rect};

pub(super) fn draw_page_icon(c: &mut dyn Canvas, r: Rect, page: Page, ink: Color) {
    let rail = match page {
        Page::General => Some(NavIcon::Settings),
        Page::Assistants => Some(NavIcon::Workspace),
        Page::Builds => Some(NavIcon::Anvil),
        _ => None,
    };
    if let Some(icon) = rail {
        return draw_nav_icon(c, r, icon, ink);
    }
    let g = Grid::new(r);
    let w = g.width(1.9);
    let mut lines = |pts: &[(f32, f32)]| c.stroke_path(&g.polyline(pts), ink, w);
    match page {
        Page::Notifications => {
            lines(&[(4.5, 17.5), (6.5, 15.0), (6.5, 10.0), (8.0, 6.5), (12.0, 4.5), (16.0, 6.5), (17.5, 10.0), (17.5, 15.0), (19.5, 17.5), (4.5, 17.5)]);
            lines(&[(10.0, 20.5), (14.0, 20.5)]);
        }
        Page::Keys => {
            lines(&[(11.2, 12.8), (20.0, 4.0)]);
            lines(&[(16.0, 8.0), (19.0, 11.0)]);
            c.stroke_path(&g.circle(8.0, 16.0, 4.3), ink, w);
        }
        Page::Roles => {
            for y in [6.0, 12.0, 18.0] {
                lines(&[(9.0, y), (20.0, y)]);
                lines(&[(4.0, y), (5.2, y)]);
            }
        }
        Page::Limits => {
            c.stroke_path(&g.arc(12.0, 14.5, 8.5, 180.0, 360.0), ink, w);
            c.stroke_path(&g.polyline(&[(12.0, 14.5), (15.8, 9.8)]), ink, w);
        }
        Page::Projects => lines(&[(3.5, 19.0), (3.5, 5.5), (9.0, 5.5), (11.5, 8.5), (20.5, 8.5), (20.5, 19.0), (3.5, 19.0), (3.5, 17.0)]),
        Page::Browser => {
            lines(&[(3.5, 5.0), (20.5, 5.0), (20.5, 19.0), (3.5, 19.0), (3.5, 5.0), (5.0, 5.0)]);
            lines(&[(7.5, 9.0), (10.5, 12.0), (7.5, 15.0)]);
            lines(&[(12.5, 15.0), (16.5, 15.0)]);
        }
        Page::Phones => {
            lines(&[(7.0, 3.5), (17.0, 3.5), (17.0, 20.5), (7.0, 20.5), (7.0, 3.5), (8.5, 3.5)]);
            lines(&[(11.0, 17.5), (13.0, 17.5)]);
        }
        Page::Tools => {
            lines(&[(8.2, 10.8), (15.8, 7.0)]);
            lines(&[(8.2, 13.2), (15.8, 17.0)]);
            for (x, y) in [(6.0, 12.0), (18.0, 6.0), (18.0, 18.0)] {
                c.stroke_path(&g.circle(x, y, 2.6), ink, w);
            }
        }
        Page::About => {
            lines(&[(12.0, 11.0), (12.0, 16.5)]);
            c.stroke_path(&g.circle(12.0, 12.0, 8.7), ink, w);
            c.fill_path(&g.circle(12.0, 7.7, 1.2), ink);
        }
        Page::General | Page::Assistants | Page::Builds => {}
    }
}

/// An arrow up or down: earlier or later on a list.
pub(super) fn draw_step(c: &mut dyn Canvas, r: Rect, up: bool, ink: Color) {
    let g = Grid::new(r);
    let y = |y: f32| if up { y } else { 24.0 - y };
    c.stroke_path(&g.polyline(&[(12.0, y(19.0)), (12.0, y(5.5))]), ink, g.width(2.0));
    c.stroke_path(&g.polyline(&[(6.5, y(11.0)), (12.0, y(5.5)), (17.5, y(11.0))]), ink, g.width(2.0));
}

/// An arrow going round to the left: back to what the setting was.
pub(super) fn draw_back(c: &mut dyn Canvas, r: Rect, ink: Color) {
    let g = Grid::new(r);
    let w = g.width(2.0);
    c.stroke_path(&g.arc(12.0, 12.5, 7.0, -150.0, 130.0), ink, w);
    c.stroke_path(&g.polyline(&[(5.6, 4.4), (5.6, 9.2), (10.4, 9.2)]), ink, w);
}
