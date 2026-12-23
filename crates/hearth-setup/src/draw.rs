//! Puts a [`Page`] on the window, to the measures of the approved drawing
//! (`hearth-mockups/2026-12-21/start/installer.html`, its CSS pixels).

use crate::look::{self, bare_button, button, caption, fonts, line, Paint, Palette, LINE_TEXT, LINE_UI, TEXT_DISPLAY, TEXT_SECONDARY, TEXT_UI};
use crate::page::{Act, Mark, Page, Part, Tone};
use hyperpane::canvas::Color;
use hyperpane::platform::TitleBar;
use hyperpane::text::{text_scale, Font};
use hyperpane::widgets::{Align, Ellipsis, Icon, Id, Kind, Label, Len, Paragraph, Style, Ui};
use hyperpane::SystemColors;

const WIDTH: f32 = 560.0;
/// The window's edge.
const EDGE: f32 = 1.0;
/// The title bar with the line under it.
const BAR: f32 = 37.0;
const PAD: [f32; 4] = [26.0, 22.0, 26.0, 20.0];
const GAP: f32 = 12.0;

/// The window's width, more with Windows' bigger text: the same words need more room.
pub fn width() -> f32 {
    (WIDTH * (1.0 + 0.5 * (text_scale().max(1.0) - 1.0))).round()
}

pub struct View {
    pub bar: Bar,
    parts: Id,
    foot: Id,
    /// The controls of the page, in keyboard order.
    pub acts: Vec<(Id, Act)>,
    title: Id,
    /// The line a screen reader hears when only that changed: the step that runs, or the last sentence.
    speaks: Option<Id>,
}

/// The title bar's buttons. They stay the same ones while the pages change: the window knows them by id.
#[derive(Clone, Copy)]
pub struct Bar {
    min: Id,
    max: Id,
    close: Id,
    under: Id,
    window: Id,
    row: Id,
    rule: Id,
    name: Id,
}

impl Bar {
    pub fn title_bar(self) -> TitleBar {
        TitleBar { height: BAR + EDGE, min: self.min, max: self.max, close: self.close }
    }
}

impl View {
    pub fn act_of(&self, id: Id) -> Option<Act> {
        self.acts.iter().find(|(i, _)| *i == id).map(|(_, a)| *a)
    }

    fn id_of(&self, act: Act) -> Option<Id> {
        self.acts.iter().find(|(_, a)| *a == act).map(|(i, _)| *i)
    }

    /// The height this page needs: the drawing's, or more when its words do not fit in it.
    pub fn height(&self, ui: &mut Ui, page: &Page) -> f32 {
        // Laid out in a window that is far too high, both ends keep their natural height.
        let before = std::mem::replace(&mut ui.size, (width(), 4000.0));
        ui.layout();
        let needed = BAR + 2.0 * EDGE + PAD[1] + ui.nodes[self.parts].rect.h + GAP + ui.nodes[self.foot].rect.h + PAD[3];
        ui.size = before;
        needed.max(page.height).ceil()
    }
}

/// The window with its title bar and `page`.
pub fn build(ui: &mut Ui, page: &Page, contrast: Option<&SystemColors>) -> View {
    let p = look::palette(contrast);
    ui.set_language(Some("en"));
    let window = ui.column(ui.root, window_box(&p));
    let bar = title_bar(ui, window, &p);
    show(ui, bar, page, &p)
}

/// Draws the window again in other colours or at another text size. The title bar's buttons stay the ones the window
/// was made with: it would not hear a click on new ones.
pub fn repaint(ui: &mut Ui, view: &View, page: &Page, contrast: Option<&SystemColors>) -> View {
    let p = look::palette(contrast);
    ui.theme = look::theme(&p);
    let bar = view.bar;
    ui.nodes[bar.window].style = window_box(&p);
    ui.set_fill(bar.row, Some(p.bar));
    ui.set_fill(bar.rule, Some(p.line));
    ui.nodes[bar.name].kind = Kind::Text(name(&p));
    ui.nodes[bar.name].style = label_box(TEXT_UI);
    for (id, icon) in [(bar.min, Icon::Minimize), (bar.max, Icon::Maximize), (bar.close, Icon::Close)] {
        ui.nodes[id].kind = Kind::Button(caption(icon, &p));
    }
    change(ui, view, page, contrast)
}

/// Changes the page and leaves the title bar. The keyboard stays on the same control, or goes to the new page's main
/// one; a screen reader hears the new title, or what else changed.
pub fn change(ui: &mut Ui, view: &View, page: &Page, contrast: Option<&SystemColors>) -> View {
    let focused = ui.focused.and_then(|id| view.act_of(id));
    let ring = ui.focus_visible;
    let words = |ui: &Ui, id: Option<Id>| id.map(|i| ui.nodes[i].text().to_string());
    let before = (words(ui, Some(view.title)), words(ui, view.speaks));
    ui.clear(view.bar.under);
    let new = show(ui, view.bar, page, &look::palette(contrast));
    if let Some(act) = focused {
        ui.focus(new.id_of(act).or(page.main_act().and_then(|a| new.id_of(a))), ring);
    }
    if before.0 != words(ui, Some(new.title)) {
        ui.announce(new.title);
    } else if let Some(line) = new.speaks.filter(|_| before.1 != words(ui, new.speaks)) {
        ui.announce(line);
    }
    ui.damage_all();
    new
}

fn window_box(p: &Palette) -> Style {
    fill_box().fill(p.bg).border(EDGE, p.edge).pad_all(EDGE)
}

fn fill_box() -> Style {
    Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0))
}

fn wide() -> Style {
    Style::new().w(Len::Fill(1.0))
}

/// One line of text in a box of the drawing's line height.
fn label(ui: &mut Ui, parent: Id, text: &str, font: Font, size: f32, ink: Color) -> Id {
    ui.text(parent, Label::new(text, font, size, ink), label_box(size))
}

fn label_box(size: f32) -> Style {
    Style::new().h(Len::Px(line(size, LINE_UI).round()))
}

/// The words in the title bar.
fn name(p: &Palette) -> Label {
    Label::new("Hearth Setup", fonts().sans_semi, TEXT_UI, p.ink)
}

/// Text that wraps, `leading` its line height as a multiple of the size.
fn sentence(ui: &mut Ui, parent: Id, text: &str, size: f32, leading: f32, ink: Color) -> Id {
    let font = fonts().sans;
    // Hyperpane counts in the font's own line height; the drawing in the text's size.
    let leading = leading * size / font.line_height_exact(size);
    ui.paragraph(parent, Paragraph::new(text, font, size, ink).leading(leading), wide())
}

/// A picture of `size`, not read out: the words beside it say the same.
fn picture(ui: &mut Ui, parent: Id, paint: Paint, size: f32) -> Id {
    let id = ui.custom(parent, paint, Style::new().size(size, size));
    ui.set_name(id, "");
    id
}

/// A mark that stands before a line of text, as big as the text beside it.
fn mark(ui: &mut Ui, parent: Id, paint: Paint, size: f32) -> Id {
    picture(ui, parent, paint, scaled(size))
}

fn scaled(px: f32) -> f32 {
    (px * text_scale().max(1.0)).round()
}

fn title_bar(ui: &mut Ui, window: Id, p: &Palette) -> Bar {
    let row = ui.row(window, wide().h(Len::Px(BAR - 1.0)).fill(p.bar).pad(12.0, 0.0, 0.0, 0.0).gap(8.0).cross(Align::Center));
    let rule = ui.row(window, wide().h(Len::Px(1.0)).fill(p.line));
    picture(ui, row, look::emblem(), 18.0);
    let name = ui.text(row, name(p), label_box(TEXT_UI));
    ui.row(row, wide());
    let buttons = ui.row(row, Style::new());
    let size = Style::new().size(46.0, BAR - 1.0);
    let min = ui.button(buttons, caption(Icon::Minimize, p), size.clone());
    // Hyperpane wants one; an installer's window has one size, so it is never shown.
    let max = ui.button(buttons, caption(Icon::Maximize, p), Style::new().size(0.0, 0.0));
    ui.set_visible(max, false);
    let close = ui.button(buttons, caption(Icon::Close, p), size);
    let under = ui.column(window, fill_box());
    Bar { min, max, close, under, window, row, rule, name }
}

fn show(ui: &mut Ui, bar: Bar, page: &Page, p: &Palette) -> View {
    let content = ui.column(bar.under, fill_box().pad(PAD[0], PAD[1], PAD[2], PAD[3]));
    let parts = ui.column(content, wide().gap(GAP));
    let title = header(ui, parts, page, p);
    let mut view = View { bar, parts, foot: parts, acts: Vec::new(), title, speaks: None };
    if page.parts.iter().any(|x| matches!(x, Part::Tick { .. })) {
        ui.row(parts, Style::new().h(Len::Px(2.0)));
    }
    for part in &page.parts {
        match part {
            Part::Tick { act, on, title, command, says } => {
                let id = tick(ui, parts, *on, [title, command, says], p);
                view.acts.push((id, *act));
            }
            Part::Bar(done) => progress(ui, parts, *done, p),
            Part::Steps(steps) => view.speaks = view_steps(ui, parts, steps, p),
            Part::Agents(found) => agents(ui, parts, found, p),
            Part::Notice { tone, title, line } => view.speaks = Some(notice(ui, parts, *tone, title, line, p)),
            Part::Text(text) => view.speaks = Some(sentence(ui, parts, text, TEXT_UI, LINE_TEXT, p.body)),
        }
    }
    ui.column(content, fill_box());
    view.foot = footer(ui, content, page, p, &mut view.acts);
    view
}

fn header(ui: &mut Ui, parent: Id, page: &Page, p: &Palette) -> Id {
    let row = ui.row(parent, wide().gap(14.0).cross(Align::Center));
    picture(ui, row, look::emblem(), 44.0);
    let words = ui.column(row, wide().gap(3.0));
    let title = label(ui, words, &page.title, fonts().sans_semi, TEXT_DISPLAY, p.ink);
    sentence(ui, words, &page.says, TEXT_UI, LINE_TEXT, p.body);
    title
}

/// A box to tick with its words. The whole row is one button, so it is easy to hit and a screen reader hears the words
/// and whether it is ticked together.
fn tick(ui: &mut Ui, parent: Id, on: bool, [title, command, says]: [&str; 3], p: &Palette) -> Id {
    let f = fonts();
    let id = ui.button(parent, bare_button("", p), wide().pad(0.0, 7.0, 0.0, 7.0).radius(look::RADIUS_TICK));
    ui.set_name(id, &format!("{title}, {}. {says}", if on { "ticked" } else { "not ticked" }));
    // Its box shows where it is: an outline of the whole row in a contrast theme would look like a field.
    ui.set_outline(id, false);
    let row = ui.row(id, wide().gap(10.0));
    let holder = ui.column(row, Style::new().pad(0.0, scaled(1.0), 0.0, 0.0));
    let square = Style::new().size(scaled(16.0), scaled(16.0)).radius(look::RADIUS_TICK).main(Align::Center).cross(Align::Center);
    let square = if on { square.fill(p.accent) } else { square.border(1.5, p.muted) };
    let square = ui.column(holder, square);
    if on {
        mark(ui, square, look::box_tick(p.on_accent), 10.0);
    }
    let words = ui.column(row, wide().gap(2.0));
    let line = ui.row(words, Style::new());
    // The command is set in its own font, so the title is up to three texts on one line.
    let (before, after) = title.split_once(command).filter(|_| !command.is_empty()).unwrap_or((title, ""));
    for (text, font) in [(before, f.sans), (command, f.tab), (after, f.sans)] {
        if !text.is_empty() {
            label(ui, line, text, font, TEXT_UI, p.ink);
        }
    }
    sentence(ui, words, says, TEXT_SECONDARY, LINE_UI, p.muted);
    id
}

fn progress(ui: &mut Ui, parent: Id, done: f32, p: &Palette) {
    let holder = ui.column(parent, wide().pad(0.0, 8.0, 0.0, 2.0));
    let bar = ui.custom(holder, look::progress(done, p), wide().h(Len::Px(6.0)));
    ui.set_name(bar, &format!("{} percent done", (done * 100.0).round()));
}

/// The steps; returns the one that runs.
fn view_steps(ui: &mut Ui, parent: Id, steps: &[(&str, Mark)], p: &Palette) -> Option<Id> {
    let mut now = None;
    for (words, at) in steps {
        let row = ui.row(parent, wide().h(Len::Px(line(TEXT_UI, 2.0))).gap(10.0).cross(Align::Center));
        let (paint, ink) = match at {
            Mark::Done => (look::done_tick(p.green), p.body),
            Mark::Now => (look::dot(p.accent), p.ink),
            Mark::Later => (look::dot(p.faint), p.muted),
        };
        mark(ui, row, paint, 14.0);
        let id = label(ui, row, words, fonts().sans, TEXT_UI, ink);
        if *at == Mark::Now {
            now = Some(id);
        }
    }
    now
}

fn agents(ui: &mut Ui, parent: Id, found: &[(&str, String)], p: &Palette) {
    let holder = ui.column(parent, wide().pad(0.0, 6.0, 0.0, 0.0));
    let card = ui.column(holder, wide().fill(p.surface).border(1.0, p.line).radius(look::RADIUS_CARD).pad_all(6.0));
    for (name, sessions) in found {
        let row = ui.row(card, wide().h(Len::Px(line(TEXT_UI, 34.0 / TEXT_UI))).pad(10.0, 0.0, 10.0, 0.0).gap(10.0).cross(Align::Center));
        mark(ui, row, look::done_tick(p.green), 14.0);
        label(ui, row, name, fonts().sans, TEXT_UI, p.ink);
        ui.row(row, wide());
        label(ui, row, sessions, fonts().tab, TEXT_SECONDARY, p.muted);
    }
}

fn notice(ui: &mut Ui, parent: Id, tone: Tone, title: &str, line: &str, p: &Palette) -> Id {
    let (ink, ground) = match tone {
        Tone::Amber => (p.amber, p.amber_bg),
        Tone::Red => (p.red, p.red_bg),
    };
    // In a contrast theme the ground is the window's own colour, and only a full edge shows.
    let edge = if ground == p.bg { ink } else { ink.alpha(64) };
    let holder = ui.column(parent, wide().pad(0.0, 6.0, 0.0, 0.0));
    let card = ui.row(holder, wide().fill(ground).border(1.0, edge).radius(look::RADIUS_CARD).pad(16.0, 14.0, 16.0, 14.0).gap(10.0));
    let holder = ui.column(card, Style::new().pad(0.0, scaled(5.0), 0.0, 0.0));
    mark(ui, holder, look::dot(ink), 6.0);
    let words = ui.column(card, wide());
    let id = sentence(ui, words, title, TEXT_UI, LINE_UI, ink);
    if !line.is_empty() {
        sentence(ui, words, line, TEXT_SECONDARY, LINE_UI, p.body);
    }
    id
}

fn footer(ui: &mut Ui, parent: Id, page: &Page, p: &Palette, acts: &mut Vec<(Id, Act)>) -> Id {
    let row = ui.row(parent, wide().gap(8.0).cross(Align::Center));
    let note = ui.column(row, wide());
    let labels: Vec<(Act, &str, bool)> =
        page.buttons.iter().enumerate().map(|(i, (a, text))| (*a, *text, page.main && i + 1 == page.buttons.len())).collect();
    let buttons_wide: f32 = labels.iter().map(|(_, text, main)| button_width(text, *main, p) + 8.0).sum();
    let room = width() - 2.0 * EDGE - PAD[0] - PAD[2] - buttons_wide;
    for (i, text) in page.note.iter().enumerate() {
        let link = page.link.filter(|_| i + 1 == page.note.len());
        match link {
            Some((act, word)) => acts.push((path_with_link(ui, note, text, word, room, p), act)),
            None => drop(sentence(ui, note, text, TEXT_SECONDARY, LINE_UI, p.muted)),
        }
    }
    for (act, text, main) in labels {
        let (fill, edge) = if main { (p.accent, p.accent) } else { (p.surface, p.hairline_strong) };
        let style = Style::new().w(Len::Px(button_width(text, main, p))).h(Len::Px(look::CONTROL_H * text_scale().max(1.0)));
        let id = ui.button(row, button(text, main, p), style.fill(fill).border(1.0, edge).radius(look::RADIUS_CONTROL));
        acts.push((id, act));
    }
    row
}

fn button_width(text: &str, main: bool, p: &Palette) -> f32 {
    (button(text, main, p).label.run.width + 2.0 * (12.0 + 1.0)).ceil()
}

/// The install folder, shortened in its middle when it is long, and the link that changes it.
fn path_with_link(ui: &mut Ui, parent: Id, path: &str, word: &str, room: f32, p: &Palette) -> Id {
    let row = ui.row(parent, wide().gap(7.0));
    let path = Label::new(path, fonts().sans, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::Middle);
    let link = bare_button(word, p);
    let (link_w, h) = (link.label.run.width.ceil(), line(TEXT_SECONDARY, LINE_UI).round());
    let w = path.run.width.ceil().min(room - link_w - 7.0).max(0.0);
    ui.text(row, path, Style::new().w(Len::Px(w)).h(Len::Px(h)));
    let id = ui.button(row, link, Style::new().w(Len::Px(link_w)).h(Len::Px(h)).radius(2.0));
    ui.set_name(id, "Change the folder");
    id
}
