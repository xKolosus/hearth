//! The dialog that shows the code a phone scans. It asks for nothing: the code comes, the phone scans it, and the dialog
//! says which phone is connected.

use crate::project_picker::{plain_button, plural, primary_button};
use crate::theme::{fonts, leading, Palette, LINE_UI, RADII, TEXT_DISPLAY, TEXT_UI};
use hearth_core::gateway::{CODE_TTL_SECS, LINK};
use hyperpane::canvas::{Canvas, Color, Path, Rect};
use hyperpane::widgets::{Align, Id, Len, Paragraph, Style, Ui, UiEvent};
use qrcodegen::{QrCode, QrCodeEcc, QrSegment};
use std::rc::Rc;
use std::time::{Duration, Instant};

const WIDTH: f32 = 400.0;
const PAD: f32 = 22.0;
/// Six pixels for each square of the usual code.
const SIDE: f32 = 270.0;
/// The light squares a reader needs around a code.
const MARGIN: usize = 4;
/// Dark on light, whatever the theme: many readers do not know the other way round.
const LIGHT: Color = Color::hex(0xFFFFFF);
const DARK: Color = Color::hex(0x1A1613);

/// The squares of a code.
pub struct Squares {
    size: usize,
    dark: Vec<bool>,
}

impl Squares {
    /// The PC's code as a link that opens the app. Apart from the link's start, its capital letters and digits take little
    /// room: the squares stay large.
    pub fn of(text: &str) -> Option<Squares> {
        let code = if QrSegment::is_alphanumeric(text) {
            QrCode::encode_segments(&[QrSegment::make_bytes(LINK.as_bytes()), QrSegment::make_alphanumeric(text)], QrCodeEcc::Medium)
        } else {
            QrCode::encode_text(&format!("{LINK}{text}"), QrCodeEcc::Medium)
        };
        let code = code.ok()?;
        let size = code.size();
        let dark = (0..size).flat_map(|y| (0..size).map(move |x| (x, y))).map(|(x, y)| code.get_module(x, y)).collect();
        Some(Squares { size: size as usize, dark })
    }

    /// Squares of whole device pixels, in the middle of `r`: a reader wants them all alike.
    pub fn draw(&self, c: &mut dyn Canvas, r: Rect) {
        c.fill_round_rect(r, RADII.control * crate::theme::zoom(), LIGHT);
        let all = (self.size + 2 * MARGIN) as f32;
        let (sx, tx, ty) = c.pixel_grid().map_or((1.0, 0.0, 0.0), |t| (t.sx, t.tx, t.ty));
        let cell = (r.w.min(r.h) * sx / all).floor().max(1.0) / sx;
        let across = cell * self.size as f32;
        let x0 = (((r.x + (r.w - across) / 2.0) * sx + tx).round() - tx) / sx;
        let y0 = (((r.y + (r.h - across) / 2.0) * sx + ty).round() - ty) / sx;
        let mut path = Path::new();
        for (y, row) in self.dark.chunks(self.size).enumerate() {
            let mut x = 0;
            while x < self.size {
                let run = row[x..].iter().take_while(|d| **d).count();
                if run > 0 {
                    path.els.extend(Path::rect(Rect::new(x0 + x as f32 * cell, y0 + y as f32 * cell, run as f32 * cell, cell)).els);
                }
                x += run + 1;
            }
        }
        c.fill_path(&path, DARK);
    }
}

enum State {
    /// The connection is being turned on.
    Opening,
    Code { squares: Rc<Squares>, text: String, until: Instant },
    Over,
    Failed(String),
    /// This phone is connected.
    Paired(String),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Said {
    /// Not the dialog's event.
    Ignored,
    /// Another code.
    Again,
    /// This text goes to the clipboard, for another PC that watches this one.
    Copy(String),
    Closed,
}

struct Parts {
    root: Id,
    body: Id,
    left: Option<Id>,
    main: Option<Id>,
    close: Option<Id>,
    copy: Option<Id>,
}

pub struct CodeBox {
    palette: Palette,
    parts: Option<Parts>,
    state: State,
    /// How many projects the phone will show.
    projects: usize,
}

impl CodeBox {
    pub fn new(palette: Palette) -> CodeBox {
        CodeBox { palette, parts: None, state: State::Opening, projects: 0 }
    }

    pub fn is_open(&self, ui: &Ui) -> bool {
        self.parts.as_ref().is_some_and(|w| ui.is_open(w.root))
    }

    /// Whether a phone could still answer to it.
    pub fn waits(&self, ui: &Ui) -> bool {
        self.is_open(ui) && matches!(self.state, State::Code { .. } | State::Over)
    }

    pub fn open(&mut self, ui: &mut Ui, projects: usize) {
        self.projects = projects;
        if !self.is_open(ui) {
            let p = self.palette;
            let root = ui.overlay(crate::theme::modal_overlay(), Style::new().w(Len::Px(WIDTH)).pad_all(PAD).fill(p.surface).border(1.0, p.line).radius(RADII.card));
            ui.set_name(root, "Add a phone");
            let body = ui.column(root, Style::new().w(Len::Fill(1.0)).gap(16.0));
            self.parts = Some(Parts { root, body, left: None, main: None, close: None, copy: None });
            ui.open(root);
        }
        self.set(ui, State::Opening);
    }

    pub fn close(&mut self, ui: &mut Ui) {
        if let Some(w) = self.parts.take() {
            ui.remove_overlay(w.root);
        }
    }

    /// The code for the phone, or why there is none.
    pub fn offer(&mut self, ui: &mut Ui, said: Result<String, String>) {
        let state = match said.and_then(|text| Squares::of(&text).map(|s| (s, text)).ok_or_else(|| "The code could not be drawn.".to_string())) {
            Ok((squares, text)) => State::Code { squares: Rc::new(squares), text, until: Instant::now() + Duration::from_secs(CODE_TTL_SECS as u64) },
            Err(why) => State::Failed(why),
        };
        self.set(ui, state);
    }

    pub fn paired(&mut self, ui: &mut Ui, device: &str) {
        self.set(ui, State::Paired(device.to_string()));
    }

    /// Counts the minutes down.
    pub fn tick(&mut self, ui: &mut Ui) {
        let State::Code { until, .. } = &self.state else { return };
        if !self.is_open(ui) {
            return;
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return self.set(ui, State::Over);
        }
        if let Some(id) = self.parts.as_ref().and_then(|w| w.left) {
            let words = time_left(left);
            if ui.nodes[id].text() != words {
                ui.set_text(id, &words);
            }
        }
    }

    pub fn handle(&mut self, ui: &mut Ui, ev: UiEvent) -> Said {
        let Some(w) = &self.parts else { return Said::Ignored };
        match ev {
            UiEvent::Closed(id) if id == w.root => {}
            UiEvent::Clicked(id) if Some(id) == w.close => {}
            UiEvent::Clicked(id) if Some(id) == w.copy => {
                return if let State::Code { text, .. } = &self.state { Said::Copy(text.clone()) } else { Said::Ignored };
            }
            UiEvent::Clicked(id) if Some(id) == w.main => {
                if !matches!(self.state, State::Paired(_)) {
                    return Said::Again;
                }
            }
            _ => return Said::Ignored,
        }
        self.close(ui);
        Said::Closed
    }

    fn set(&mut self, ui: &mut Ui, state: State) {
        self.state = state;
        let Some(body) = self.parts.as_ref().map(|w| w.body) else { return };
        let (p, f) = (self.palette, fonts());
        ui.clear(body);
        let shown = plural(self.projects, "project");
        let (title, text) = match &self.state {
            State::Opening => ("Add a phone".to_string(), "Hearth is getting a code ready.".to_string()),
            State::Code { .. } => (
                "Scan this with your phone's camera".into(),
                "Hearth opens on the phone and connects. Both must be on the same network. If Windows asks about Hearth, allow it on private networks. If the camera shows only text, copy it and paste it in the app.".into(),
            ),
            State::Over => ("This code has run out".into(), "A code works for ten minutes. Get a new one.".into()),
            State::Failed(why) => ("No phone can be added yet".into(), why.clone()),
            State::Paired(device) => (
                format!("{device} is connected"),
                format!("It shows {shown}. You can change that, or remove the phone, in Settings, Phones."),
            ),
        };
        let line = |ui: &mut Ui, parent, text: &str, font, size, ink| {
            ui.paragraph(parent, Paragraph::new(text, font, size, ink).leading(leading(font, LINE_UI)), Style::new().w(Len::Fill(1.0)))
        };
        let head = ui.column(body, Style::new().w(Len::Fill(1.0)).gap(5.0));
        line(ui, head, &title, f.sans_semi, TEXT_DISPLAY, p.ink);
        line(ui, head, &text, f.sans, TEXT_UI, p.body);
        // The place of the code is there from the start: the dialog does not jump when it comes.
        if let State::Opening | State::Code { .. } = &self.state {
            let place = ui.row(body, Style::new().w(Len::Fill(1.0)).main(Align::Center));
            let square = Style::new().size(SIDE, SIDE);
            match &self.state {
                State::Code { squares, .. } => {
                    let squares = squares.clone();
                    let id = ui.custom(place, Rc::new(move |c: &mut dyn Canvas, r: Rect| squares.draw(c, r)), square);
                    ui.set_name(id, "The code for the phone's camera");
                }
                _ => drop(ui.column(place, square.radius(RADII.control).fill(p.bg).border(1.0, p.line))),
            }
        }
        let foot = ui.row(body, Style::new().w(Len::Fill(1.0)).gap(8.0).cross(Align::Center));
        let words = if let State::Code { until, .. } = &self.state { time_left(until.saturating_duration_since(Instant::now())) } else { String::new() };
        let left = line(ui, foot, &words, f.sans, TEXT_UI, p.muted);
        let copy = matches!(self.state, State::Code { .. }).then(|| plain_button(ui, foot, "Copy Code", &p));
        let (close, main) = match &self.state {
            State::Opening | State::Code { .. } => (Some(plain_button(ui, foot, "Cancel", &p)), None),
            State::Over => (Some(plain_button(ui, foot, "Close", &p)), Some(primary_button(ui, foot, "New Code", &p))),
            State::Failed(_) => (Some(plain_button(ui, foot, "Close", &p)), Some(primary_button(ui, foot, "Try Again", &p))),
            State::Paired(_) => (None, Some(primary_button(ui, foot, "Done", &p))),
        };
        if let Some(w) = self.parts.as_mut() {
            (w.left, w.close, w.main, w.copy) = (Some(left), close, main, copy);
        }
        let keys = ui.focus_visible;
        ui.focus(main.or(close), keys);
        ui.damage_all();
    }

    #[cfg(test)]
    pub fn run_out(&mut self) {
        if let State::Code { until, .. } = &mut self.state {
            *until = Instant::now();
        }
    }

    #[cfg(test)]
    pub fn buttons(&self) -> (Option<Id>, Option<Id>) {
        self.parts.as_ref().map_or((None, None), |w| (w.close, w.main))
    }

    #[cfg(test)]
    pub fn state(&self) -> String {
        match &self.state {
            State::Opening => "opening".into(),
            State::Code { .. } => "code".into(),
            State::Over => "over".into(),
            State::Failed(why) => format!("failed: {why}"),
            State::Paired(device) => format!("paired: {device}"),
        }
    }
}

fn time_left(left: Duration) -> String {
    let minutes = left.as_secs().div_ceil(60).max(1);
    format!("Works once, for {} more.", plural(minutes as usize, "minute"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{theme_for, DARK as THEME};

    const OFFER: &str = "HEARTH1/ABCDEFGHIJKLMNOPQRSTUVWXYZ234567ABCDEFGHIJKLMNOPQRST/0F3A5C7E9B1D2F4A6C8E/7480/192.168.1.20";

    /// The dialog's picture is measured, not only the squares it was made from: each one is found again, all alike, with
    /// the light edge a camera needs, at every zoom and screen scale.
    #[test]
    fn the_code_on_screen_has_every_square_in_its_place() {
        let squares = Squares::of(OFFER).unwrap();
        assert_eq!(squares.size, 37);
        for (zoom, scale) in [(1.0, 1.0), (1.0, 1.25), (1.3, 1.0), (0.8, 1.5), (1.1, 2.0)] {
            let side = SIDE * zoom;
            let mut ui = Ui::new(theme_for(&THEME));
            ui.size = (side + 40.0, side + 40.0);
            let root = ui.root;
            let again = Squares::of(OFFER).unwrap();
            let host = ui.column(root, Style::new().pad_all(20.3));
            let id = ui.custom(host, Rc::new(move |c: &mut dyn Canvas, r: Rect| again.draw(c, r)), Style::new().size(side, side));
            ui.layout();
            let r = ui.nodes[id].rect;
            let all = ((side + 42.0) * scale).ceil() as u32;
            let (_, map) = hyperpane::skia::render_offscreen(&mut ui, all, all, scale);
            let (w, h) = (map.width() as usize, map.height() as usize);
            let dark = |x: usize, y: usize| map.data()[(y * w + x) * 4] < 90;
            let inside = |v: usize, from: f32| v as f32 > (from + 3.0) * scale && (v as f32) < (from + side - 3.0) * scale;
            let points: Vec<(usize, usize)> = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).filter(|&(x, y)| inside(x, r.x) && inside(y, r.y) && dark(x, y)).collect();
            let (x0, x1) = (points.iter().map(|q| q.0).min().unwrap(), points.iter().map(|q| q.0).max().unwrap() + 1);
            let (y0, y1) = (points.iter().map(|q| q.1).min().unwrap(), points.iter().map(|q| q.1).max().unwrap() + 1);
            assert_eq!((x1 - x0, (x1 - x0) % squares.size), (y1 - y0, 0), "whole pixels at {zoom} and {scale}");
            let cell = (x1 - x0) / squares.size;
            assert!(cell >= 4, "{cell} pixels a square at {zoom} and {scale}");
            for (i, want) in squares.dark.iter().enumerate() {
                let (cx, cy) = (x0 + (i % squares.size) * cell, y0 + (i / squares.size) * cell);
                for (x, y) in [(cx, cy), (cx + cell - 1, cy + cell - 1), (cx + cell / 2, cy + cell / 2)] {
                    assert_eq!(dark(x, y), *want, "square {i} at {zoom} and {scale}");
                }
            }
            let edge = (x0 as f32 - r.x * scale).min(y0 as f32 - r.y * scale);
            assert!(edge >= (MARGIN * cell) as f32 - 1.0, "a light edge of {edge} at {zoom} and {scale}");
        }
    }

    #[test]
    fn the_dialog_goes_from_code_to_phone_and_every_text_fits() {
        let mut ui = Ui::new(theme_for(&THEME));
        ui.size = (900.0, 640.0);
        let mut code = CodeBox::new(THEME);
        assert_eq!(code.handle(&mut ui, UiEvent::Clicked(3)), Said::Ignored);
        code.open(&mut ui, 1);
        ui.layout();
        let tall = |ui: &Ui, code: &CodeBox| ui.nodes[code.parts.as_ref().unwrap().root].rect;
        assert!(tall(&ui, &code).bottom() <= 640.0);
        code.offer(&mut ui, Ok(OFFER.into()));
        ui.layout();
        assert!(code.waits(&ui) && tall(&ui, &code).bottom() <= 640.0 && tall(&ui, &code).y >= 0.0);
        assert_eq!(code.handle(&mut ui, UiEvent::Clicked(9_999)), Said::Ignored);
        let copy = code.parts.as_ref().unwrap().copy.unwrap();
        assert_eq!(code.handle(&mut ui, UiEvent::Clicked(copy)), Said::Copy(OFFER.into()));
        assert!(code.waits(&ui), "it stays open for the other PC");
        code.run_out();
        code.tick(&mut ui);
        assert_eq!(code.state(), "over");
        let again = code.buttons().1.unwrap();
        assert_eq!(code.handle(&mut ui, UiEvent::Clicked(again)), Said::Again);
        code.offer(&mut ui, Err("Another program on this PC uses port 7480.".into()));
        assert!(!code.waits(&ui) && code.state().starts_with("failed: Another"));
        code.offer(&mut ui, Ok("x".repeat(9_000)));
        assert_eq!(code.state(), "failed: The code could not be drawn.");
        code.paired(&mut ui, "pixel-8");
        ui.layout();
        let done = code.buttons().1.unwrap();
        assert_eq!((code.handle(&mut ui, UiEvent::Clicked(done)), code.is_open(&ui)), (Said::Closed, false));
    }

    #[test]
    fn the_time_left_is_told_in_minutes() {
        let said = |s| time_left(Duration::from_secs(s));
        assert_eq!((said(600).as_str(), said(61).as_str(), said(1).as_str()), ("Works once, for 10 minutes more.", "Works once, for 2 minutes more.", "Works once, for 1 minute more."));
    }
}
