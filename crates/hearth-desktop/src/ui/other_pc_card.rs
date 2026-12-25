//! Settings, Phones: the other PCs this one watches, and the field for the code of a new one.

#[allow(unused_imports)]
use super::*;
use super::other_pcs::{OtherPc, PcState};

pub struct OtherPcCard {
    pub field: Id,
    pub connect: Id,
    /// How the last try went.
    said: Id,
    list: Id,
    /// The remove button of each PC.
    pub remove: Vec<(Id, String)>,
    shown: Vec<(String, PcState)>,
}

const WHAT: &str = "See what the agents of another PC do. It only shows them: nothing there is changed. On that PC, open Settings, Phones, Add a Phone, and copy the code to here.";

pub(super) fn build_other_pc_card(ui: &mut Ui, parent: Id, p: Palette, f: crate::theme::Fonts) -> OtherPcCard {
    let wide = || Style::new().w(Len::Fill(1.0));
    let body = ui.column(parent, wide().pad(16.0, 14.0, 16.0, 14.0).gap(12.0));
    let line = |ui: &mut Ui, text: &str| ui.paragraph(body, Paragraph::new(text, f.sans, TEXT_UI, p.body).leading(leading(f.sans, LINE_UI)), wide());
    line(ui, WHAT);
    let list = ui.column(body, wide().gap(6.0));
    ui.set_visible(list, false);
    let row = ui.row(body, wide().gap(6.0).cross(Align::Center));
    let field = ui.field(
        row,
        Field::new("", f.sans, TEXT_UI, p.ink).placeholder("HEARTH1/\u{2026}", p.muted),
        wide().h(Len::Px(CONTROL_H)).pad(9.0, 0.0, 9.0, 0.0).radius(RADII.control).fill(p.bg).border(1.0, p.line),
    );
    ui.set_name(field, "The code of the other PC");
    let connect = ui.button(row, btn(CONNECT, f.sans_semi, TEXT_UI, p.on_accent, p.accent_hover), Style::new().h(Len::Px(CONTROL_H)).pad(12.0, 0.0, 12.0, 0.0).radius(RADII.control).fill(p.accent));
    let said = line(ui, "");
    ui.set_visible(said, false);
    OtherPcCard { field, connect, said, list, remove: Vec::new(), shown: Vec::new() }
}

const CONNECT: &str = "Connect";

impl OtherPcCard {
    pub fn show_busy(&self, ui: &mut Ui, busy: bool) {
        ui.set_text(self.connect, if busy { "Connecting\u{2026}" } else { CONNECT });
    }

    pub fn say(&self, ui: &mut Ui, said: Result<&str, &str>, p: &Palette) {
        let (Ok(text) | Err(text)) = said;
        ui.set_text(self.said, text);
        ui.set_color(self.said, if said.is_ok() { p.body } else { p.amber });
        ui.set_visible(self.said, !text.is_empty());
    }

    pub fn show(&mut self, ui: &mut Ui, pcs: &[OtherPc], p: &Palette) {
        let now: Vec<(String, PcState)> = pcs.iter().map(|pc| (pc.name.clone(), pc.state)).collect();
        if now == self.shown {
            return;
        }
        self.shown = now;
        let f = fonts();
        ui.clear(self.list);
        self.remove.clear();
        ui.set_visible(self.list, !pcs.is_empty());
        for pc in pcs {
            let row = ui.row(
                self.list,
                Style::new().w(Len::Fill(1.0)).h(Len::Px(34.0)).pad(10.0, 0.0, 5.0, 0.0).gap(10.0).cross(Align::Center).radius(RADII.control).fill(p.bg).border(1.0, p.line),
            );
            ui.text(row, Label::new(&pc.name, f.sans_med, TEXT_UI, p.ink).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
            let (words, ink) = match pc.state {
                PcState::Connecting => ("Connecting\u{2026}", p.muted),
                PcState::Reached => ("Connected", p.green),
                PcState::Lost => ("Does not answer", p.amber),
                PcState::Again => ("Connect it again with a new code", p.amber),
            };
            ui.text(row, Label::new(words, f.sans, TEXT_SECONDARY, ink), Style::new());
            let remove = ui.button(row, ghost_btn("Remove", f.sans_med, TEXT_SECONDARY, p.body, p), Style::new().h(Len::Px(24.0)).pad(8.0, 0.0, 8.0, 0.0).radius(RADII.badge));
            ui.set_name(remove, &format!("Remove {}", pc.name));
            self.remove.push((remove, pc.name.clone()));
        }
    }
}
