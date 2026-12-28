//! The two pages of Builds: the jobs, and who has claimed what with the build lock.

use super::*;

pub struct BuildsIds {
    bar: Id,
    pub jobs: Id,
    pub claims: Id,
}

pub(super) fn build(ui: &mut Ui, stage: Id, p: Palette, f: crate::theme::Fonts) -> BuildsIds {
    let bar = ui.row(stage, Style::new().w(Len::Fill(1.0)).pad(20.0, 10.0, 20.0, 0.0).gap(4.0).cross(Align::Center));
    ui.set_visible(bar, false);
    let page = |ui: &mut Ui, name: &str| {
        ui.button(
            bar,
            ghost_btn(name, f.sans_med, TEXT_UI, p.body, &p),
            Style::new().h(Len::Px(CONTROL_H)).pad(12.0, 0.0, 12.0, 0.0).radius(RADII.control),
        )
    };
    let jobs = page(ui, "Jobs");
    let claims = page(ui, "Claims and lock");
    BuildsIds { bar, jobs, claims }
}

impl RelayUiState {
    /// Which of the two shows, and whether the other has something to say.
    pub(super) fn sync_builds(&self, ui: &mut Ui, ids: &Ids) {
        let p = &self.palette;
        let on = [(ids.builds.jobs, self.view == ViewMode::Anvil), (ids.builds.claims, self.view == ViewMode::Claims)];
        ui.set_visible(ids.builds.bar, on.iter().any(|(_, on)| *on));
        let clash = !self.snapshot.overlaps.is_empty();
        let name = match (self.snapshot.claims.len(), clash) {
            (_, true) => "Claims and lock \u{b7} two cover the same files".to_string(),
            (0, _) => "Claims and lock".to_string(),
            (n, _) => format!("Claims and lock \u{b7} {n}"),
        };
        ui.set_text(ids.builds.claims, &name);
        ui.set_name(ids.builds.claims, &name);
        for (page, on) in on {
            ui.set_fill(page, on.then_some(p.surface_alt));
            let warns = clash && page == ids.builds.claims;
            ui.set_color(page, if warns { p.red } else if on { p.ink } else { p.muted });
        }
    }
}
