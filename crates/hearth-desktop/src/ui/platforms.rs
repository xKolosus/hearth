//! Settings: the platforms the person added, and the form that adds one. The key's field shows dots, and its text goes
//! to the key file only.

#[allow(unused_imports)]
use super::*;
use hearth_core::key_store::key_status;

pub struct PlatformForm {
    pub list: Id,
    pub name: Id,
    pub url: Id,
    pub key: Id,
    pub add: Id,
    /// The remove button of each platform listed.
    pub remove: Vec<(Id, Provider)>,
}

pub(super) fn build_platform_form(ui: &mut Ui, body: Id, p: Palette, f: crate::theme::Fonts) -> PlatformForm {
    let control_h = Len::Px(crate::theme::CONTROL_H);
    ui.column(body, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));
    let head = ui.column(body, Style::new().w(Len::Fill(1.0)).gap(3.0));
    ui.text(head, Label::new("Other platforms", f.sans_med, TEXT_UI, p.ink), Style::new());
    ui.paragraph(
        head,
        Paragraph::new(
            "Any service with an OpenAI-compatible address works. A server on this PC needs no key.",
            f.sans,
            TEXT_SECONDARY,
            p.muted,
        )
        .leading(leading(f.sans, LINE_UI)),
        Style::new().w(Len::Fill(1.0)),
    );
    let list = ui.column(body, Style::new().w(Len::Fill(1.0)).gap(10.0));
    ui.set_visible(list, false);

    let row = ui.row(body, Style::new().w(Len::Fill(1.0)).gap(10.0).cross(Align::End));
    let mut field = |title: &str, hint: &str, w: Len, secret: bool| {
        let col = ui.column(row, Style::new().w(w).gap(4.0));
        ui.text(col, Label::new(title, f.sans_med, TEXT_SECONDARY, p.muted), Style::new());
        let field = Field::new("", f.tab, TEXT_UI, p.ink).placeholder(hint, p.muted);
        let id = ui.field(
            col,
            if secret { field.password() } else { field },
            Style::new().w(Len::Fill(1.0)).h(control_h).pad(8.0, 0.0, 8.0, 0.0).radius(RADII.control).fill(p.bg).border(1.0, p.line),
        );
        ui.set_name(id, &format!("Platform {}", title.to_lowercase()));
        id
    };
    let name = field("Name", "NaN", Len::Px(150.0), false);
    let url = field("Address", "https://api.nan.builders/v1", Len::Fill(1.0), false);
    let key = field("Key", "Paste its key", Len::Px(170.0), true);
    let add = ui.button(
        row,
        btn("Add", f.sans_semi, TEXT_UI, p.on_accent, p.accent_hover),
        Style::new().h(control_h).pad(16.0, 0.0, 16.0, 0.0).radius(RADII.control).fill(p.accent),
    );
    ui.set_name(add, "Add platform");
    PlatformForm { list, name, url, key, add, remove: Vec::new() }
}

impl RelayUiState {
    /// Lists the added platforms, each with whether its key is there. The key itself is never read here.
    pub fn refresh_platforms(&self, ui: &mut Ui, ids: &mut Ids) {
        let p = &self.palette;
        let f = fonts();
        let form = &mut ids.platforms;
        ui.clear(form.list);
        form.remove.clear();
        ui.set_visible(form.list, !self.config.platforms.is_empty());
        let keys = self.config.effective_keys_dir();
        for platform in &self.config.platforms {
            let Some(prov) = platform.provider() else { continue };
            let row = ui.row(
                form.list,
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Px(34.0))
                    .pad(8.0, 0.0, 8.0, 0.0)
                    .gap(10.0)
                    .cross(Align::Center)
                    .radius(RADII.control)
                    .fill(p.bg)
                    .border(1.0, p.line),
            );
            let name = ui.row(row, Style::new().w(Len::Px(176.0)).gap(7.0).cross(Align::Center));
            ui.custom(name, Rc::new(move |c: &mut dyn Canvas, r: Rect| draw_provider_logo(c, r, prov)), Style::new().size(13.0, 13.0));
            ui.text(name, Label::new(&platform.name, f.sans_med, TEXT_UI, p.ink).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
            ui.text(row, Label::new(&platform.url, f.tab, TEXT_SECONDARY, p.body).ellipsis(Ellipsis::Middle), Style::new().w(Len::Fill(1.0)));
            let key = key_status(prov, keys.as_deref());
            // With the button and its gap, as wide as the column of key files above.
            ui.text(row, Label::new(&key.env_file, f.tab, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::Middle), Style::new().w(Len::Px(118.0)));
            let state = ui.row(row, Style::new().w(Len::Px(96.0)).main(Align::End).cross(Align::Center));
            let here = matches!(prov, Provider::Added(id) if id.is_local());
            match (key.found, here) {
                (true, _) => pill(ui, state, Tone::Green, "Key found", p),
                (false, true) => pill(ui, state, Tone::Idle, "No key", p),
                (false, false) => pill(ui, state, Tone::Amber, "Missing", p),
            };
            let remove = ui.button(row, btn("\u{d7}", f.sans, TEXT_UI, p.muted, p.surface_alt), Style::new().size(22.0, 22.0).radius(RADII.badge));
            ui.set_name(remove, &format!("Remove {}", platform.name));
            form.remove.push((remove, prov));
        }
    }
}
