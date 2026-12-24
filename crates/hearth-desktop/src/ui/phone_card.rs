//! Settings, Phone: whether a phone can reach this PC, the phones that may, and what to change about it.

#[allow(unused_imports)]
use super::*;
use chrono::DateTime;
use hearth_core::gateway::{Closed, GatewayStatus, TokenRec};
use hearth_core::model::format_ago;

/// What the gateway and its store said last.
#[derive(Debug, Clone, PartialEq)]
pub struct PhoneLook {
    pub status: GatewayStatus,
    pub phones: Vec<TokenRec>,
}

pub struct PhoneCard {
    pill: Id,
    words: Id,
    then: Id,
    list: Id,
    pub add: Id,
    pub projects: Id,
    pub switch: Id,
    pub renew: Id,
    /// The remove button of each phone.
    pub remove: Vec<(Id, String)>,
    /// When each phone was last here. The rows are built again only for other phones, so the keyboard keeps its place.
    last: Vec<Id>,
}

pub(super) fn build_phone_card(ui: &mut Ui, parent: Id, p: Palette, f: crate::theme::Fonts) -> PhoneCard {
    let wide = || Style::new().w(Len::Fill(1.0));
    let card = ui.column(parent, wide().radius(RADII.control).fill(p.surface).border(1.0, p.line));
    let body = ui.column(card, wide().pad(16.0, 12.0, 16.0, 14.0).gap(10.0));
    let head = ui.row(body, wide().gap(8.0).cross(Align::Center));
    ui.text(head, Label::new("PHONE", f.sans_semi, TEXT_HEADER, p.muted), wide());
    let pill = pill(ui, head, Tone::Idle, "Checking\u{2026}", &p);
    let told = ui.column(body, wide().gap(3.0));
    let line = |ui: &mut Ui, ink| ui.paragraph(told, Paragraph::new("", f.sans, TEXT_UI, ink).leading(leading(f.sans, LINE_UI)), wide());
    let words = line(ui, p.body);
    let then = line(ui, p.muted);
    let list = ui.column(body, wide().gap(6.0));
    let row = ui.row(body, wide().gap(6.0).cross(Align::Center));
    let small = || Style::new().h(Len::Px(28.0)).pad(11.0, 0.0, 11.0, 0.0).radius(RADII.control);
    let add = ui.button(row, btn("Add a Phone\u{2026}", f.sans_semi, TEXT_UI, p.on_accent, p.accent_hover), small().fill(p.accent));
    let mut plain = |text: &str| ui.button(row, btn(text, f.sans_med, TEXT_UI, p.body, p.surface_hover), small().fill(p.surface_alt).border(1.0, p.line));
    let projects = plain("Projects on Phones\u{2026}");
    let switch = plain("Turn Off");
    let renew = plain(RENEW);
    for id in [then, list, projects, switch, renew] {
        ui.set_visible(id, false);
    }
    PhoneCard { pill, words, then, list, add, projects, switch, renew, remove: Vec::new(), last: Vec::new() }
}

const RENEW: &str = "New Certificate\u{2026}";

impl PhoneCard {
    /// `details`: Settings shows them. `sure`: "New Certificate" was pressed once and waits for the second press.
    pub fn show(&mut self, ui: &mut Ui, look: &PhoneLook, details: bool, sure: bool, p: &Palette) {
        let (status, any) = (&look.status, !look.phones.is_empty());
        let (tone, short) = match status {
            GatewayStatus::Off => (Tone::Idle, "Off"),
            GatewayStatus::Changing => (Tone::Amber, "Changing"),
            GatewayStatus::On { .. } if status.is_on_a_network() => (Tone::Green, "On"),
            GatewayStatus::On { .. } => (Tone::Idle, "This PC only"),
            GatewayStatus::Closed(_) => (Tone::Amber, "Not reachable"),
        };
        set_pill(ui, self.pill, tone, short, p);
        let off = matches!(status, GatewayStatus::Off);
        ui.set_text(self.words, &match status {
            GatewayStatus::Off if any => "No phone can reach this PC while this is off. Your phones stay paired.".to_string(),
            GatewayStatus::Off => "Follow your sessions from your phone, at home. Nothing goes through the internet.".to_string(),
            // The pill says the rest.
            GatewayStatus::Closed(why) => why.to_string(),
            other => other.words(),
        });
        let then = match status {
            // The button is right below.
            GatewayStatus::Closed(why) if is_certificate(why) => Some("Have a new one made. Every phone is then added again."),
            other => other.what_to_do(),
        };
        ui.set_text(self.then, then.unwrap_or_default());
        ui.set_visible(self.then, then.is_some());
        ui.set_visible(self.projects, any || !off);
        ui.set_visible(self.switch, any || !off);
        ui.set_text(self.switch, if off { "Turn On" } else { "Turn Off" });
        let renew = (details && !off) || matches!(status, GatewayStatus::Closed(why) if is_certificate(why));
        ui.set_visible(self.renew, renew || sure);
        ui.set_text(self.renew, if sure { "Remove All Phones and Renew" } else { RENEW });
        self.show_phones(ui, &look.phones, p);
    }

    fn show_phones(&mut self, ui: &mut Ui, phones: &[TokenRec], p: &Palette) {
        let now = Utc::now();
        // The store writes it down once a minute.
        let last = |t: &TokenRec| match now.timestamp() - t.last_used {
            ..=120 => "Here now".to_string(),
            _ => format!("Last here {}", format_ago(DateTime::from_timestamp(t.last_used, 0), now)),
        };
        if phones.iter().map(|t| &t.device).eq(self.remove.iter().map(|(_, device)| device)) {
            for (id, t) in self.last.iter().zip(phones) {
                ui.set_text(*id, &last(t));
            }
            return;
        }
        let f = fonts();
        ui.clear(self.list);
        self.remove.clear();
        self.last.clear();
        ui.set_visible(self.list, !phones.is_empty());
        for t in phones {
            let device = &t.device;
            let row = ui.row(
                self.list,
                Style::new().w(Len::Fill(1.0)).h(Len::Px(34.0)).pad(10.0, 0.0, 5.0, 0.0).gap(10.0).cross(Align::Center).radius(RADII.control).fill(p.bg).border(1.0, p.line),
            );
            ui.text(row, Label::new(device, f.sans_med, TEXT_UI, p.ink).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
            self.last.push(ui.text(row, Label::new(&last(t), f.sans, TEXT_SECONDARY, p.muted), Style::new()));
            let remove = ui.button(row, ghost_btn("Remove", f.sans_med, TEXT_SECONDARY, p.body, p), Style::new().h(Len::Px(24.0)).pad(8.0, 0.0, 8.0, 0.0).radius(RADII.badge));
            ui.set_name(remove, &format!("Remove {device}"));
            self.remove.push((remove, device.clone()));
        }
    }

    #[cfg(test)]
    pub fn said(&self, ui: &Ui) -> (String, String) {
        (ui.nodes[self.pill].text().to_string(), ui.nodes[self.words].text().to_string())
    }
}

fn is_certificate(why: &Closed) -> bool {
    matches!(why, Closed::CertificateGone | Closed::CertificateDamaged(_) | Closed::CertificateNotKnown)
}
