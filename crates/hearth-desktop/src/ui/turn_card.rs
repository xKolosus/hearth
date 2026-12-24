//! The card under an answer that changed files, and what comes of "Bring into main" below it: what would happen, then
//! that it did, or what stands in the way.

use super::ask_card::answer_button;
use super::*;
use crate::project_picker::plural;
use crate::turn_log::Turn;
use hearth_core::git::Landing;

/// How many files a card names.
const NAMED: usize = 8;
const FILE_H: f32 = 26.0;
const HEAD_H: f32 = 40.0;
const FOLDED_H: f32 = 30.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnButton {
    /// Shows what the answer that ended then changed, on its nth file.
    See(DateTime<Utc>, Option<usize>),
    /// Asks what bringing the work in would do.
    Bring,
    Confirm,
    NotNow,
    /// The agent brings the main branch in and solves what clashes.
    Solve,
    /// Shows all the session changed, on the first file that clashes.
    SeeClash,
}

/// How far bringing a session's work in is.
#[derive(Debug, Clone)]
pub enum LandState {
    Looking,
    Planned(Landing),
    Bringing(Landing),
    Done(Landing),
    Failed(String),
}

/// The cards of the shown conversation.
#[derive(Default)]
pub(super) struct TurnCards<'a> {
    pub turns: Vec<&'a Turn>,
    pub landing: Option<&'a LandState>,
    /// An agent works in the session: its work is not whole yet.
    pub busy: bool,
    pub title: &'a str,
}

fn counts(ui: &mut Ui, row: Id, added: Option<u32>, removed: Option<u32>, p: &Palette) {
    let f = fonts();
    let (Some(added), Some(removed)) = (added, removed) else {
        ui.text(row, Label::new("binary", f.sans, TEXT_SECONDARY, p.muted), Style::new());
        return;
    };
    ui.text(row, Label::new(&format!("+{added}"), f.tab, TEXT_SECONDARY, p.green), Style::new());
    ui.text(row, Label::new(&format!("\u{2212}{removed}"), f.tab, TEXT_SECONDARY, p.red), Style::new());
}

/// Draws one answer's card into the feed, as one block.
pub(super) fn render_turn(ui: &mut Ui, ids: &mut Ids, p: &Palette, cards: &TurnCards<'_>, turn: &Turn, width: f32) {
    let f = fonts();
    let newest = cards.turns.last().is_some_and(|t| t.ended_at == turn.ended_at);
    let (n, added, removed) = turn.total;
    let head = format!("{} changed", plural(n, "file"));
    let see = TurnButton::See(turn.ended_at, None);
    if !newest {
        let row = ui.row(
            ids.insp_messages_list,
            Style::new().w(Len::Fill(1.0)).h(Len::Px(FOLDED_H)).pad(14.0, 0.0, 14.0, 0.0).gap(10.0).cross(Align::Center).radius(RADII.control).border(1.0, p.line).clickable(),
        );
        ui.set_name(row, &format!("{head}, +{added} \u{2212}{removed}. See changes"));
        ui.text(row, Label::new(&head, f.sans, TEXT_SECONDARY, p.muted), Style::new());
        counts(ui, row, Some(added), Some(removed), p);
        ids.turn_buttons.push((row, see));
        return;
    }

    let whole = ui.column(ids.insp_messages_list, Style::new().w(Len::Fill(1.0)).gap(10.0));
    let named = turn.files.len().min(NAMED);
    let more = n - named;
    let rows = named + usize::from(more > 0) + usize::from(turn.shared);
    let card_h = HEAD_H + 1.0 + 12.0 + rows as f32 * FILE_H;
    let card = ui.column(whole, Style::new().w(Len::Fill(1.0)).h(Len::Px(card_h)).radius(RADII.card).fill(p.surface).border(1.0, p.line));
    ui.set_name(card, &format!("{head}, +{added} \u{2212}{removed}"));
    let top = ui.row(card, Style::new().w(Len::Fill(1.0)).h(Len::Px(HEAD_H)).pad(14.0, 0.0, 8.0, 0.0).gap(8.0).cross(Align::Center));
    let said = ui.row(top, Style::new().w(Len::Fill(1.0)).gap(10.0).cross(Align::Center));
    ui.text(said, Label::new(&head, f.sans_semi, TEXT_UI, p.ink), Style::new());
    counts(ui, said, Some(added), Some(removed), p);
    ids.turn_buttons.push((answer_button(ui, top, "See changes", false, p), see));
    if let Some(into) = &turn.into {
        if turn.brought_in {
            ui.text(top, Label::new(&format!("In {into}"), f.sans_med, TEXT_UI, p.green), Style::new().pad(6.0, 0.0, 6.0, 0.0));
        } else if !cards.busy && cards.landing.is_none() {
            ids.turn_buttons.push((answer_button(ui, top, &format!("Bring into {into}"), false, p), TurnButton::Bring));
        }
    }
    ui.column(card, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));
    let list = ui.column(card, Style::new().w(Len::Fill(1.0)).pad(6.0, 6.0, 6.0, 6.0));
    let line = || Style::new().w(Len::Fill(1.0)).h(Len::Px(FILE_H)).pad(8.0, 0.0, 8.0, 0.0).cross(Align::Center);
    // About as many letters as fit beside the counts.
    let fits = ((width - 130.0) / 7.0).max(16.0) as usize;
    for (i, file) in turn.files.iter().take(NAMED).enumerate() {
        let path = file.path.to_string_lossy().replace('\\', "/");
        let row = ui.row(list, line().gap(10.0).radius(RADII.control).clickable());
        ui.set_name(row, &path);
        let (folder, name) = path.rsplit_once('/').map_or((String::new(), path.as_str()), |(a, b)| (format!("{a}/"), b));
        let room = fits.saturating_sub(name.chars().count());
        let len = folder.chars().count();
        let folder = match len <= room {
            true => folder,
            false => format!("\u{2026}{}", folder.chars().skip(len - room.saturating_sub(1).min(len)).collect::<String>()),
        };
        let both = ui.row(row, Style::new().w(Len::Fill(1.0)).cross(Align::Center));
        if !folder.is_empty() {
            ui.text(both, Label::new(&folder, f.sans, TEXT_SECONDARY, p.muted), Style::new());
        }
        ui.text(both, Label::new(name, f.sans, TEXT_SECONDARY, p.body).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
        counts(ui, row, file.added, file.removed, p);
        ids.turn_buttons.push((row, TurnButton::See(turn.ended_at, Some(i))));
    }
    let mut note = |text: String| {
        let row = ui.row(list, line());
        ui.text(row, Label::new(&text, f.sans, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
    };
    if more > 0 {
        note(format!("and {} more", plural(more, "file")));
    }
    if turn.shared {
        note("Another session worked in this folder too: some of it may be its work.".into());
    }
    let mut tall = card_h;
    if let Some(landing) = cards.landing.filter(|_| turn.into.is_some()) {
        tall += 10.0 + render_landing(ui, ids, whole, p, landing, turn.into.as_deref().unwrap_or("main"), cards.title, width);
    }
    ui.nodes[whole].style.h = Len::Px(tall);
}

#[derive(Clone, Copy)]
enum Mark {
    Good,
    Bad,
}

/// The card under the changed files; its height.
#[allow(clippy::too_many_arguments)]
fn render_landing(ui: &mut Ui, ids: &mut Ids, parent: Id, p: &Palette, landing: &LandState, into: &str, title: &str, width: f32) -> f32 {
    use Mark::*;
    let f = fonts();
    let as_it_was = (Good, format!("{into} is exactly as it was"));
    let see = ("See changes".to_string(), TurnButton::SeeClash);
    let not_now = ("Not now".to_string(), TurnButton::NotNow);
    let close = ("Close".to_string(), TurnButton::NotNow);
    let bring = |b| (format!("Bring into {into}"), b);
    // The first button is the main one, if it does something.
    let (head, lines, buttons, main): (String, Vec<(Mark, String)>, Vec<(String, TurnButton)>, bool) = match landing {
        LandState::Looking => (format!("Looking at what {into} has\u{2026}"), vec![], vec![], false),
        LandState::Bringing(_) => (format!("Bringing it into {into}\u{2026}"), vec![], vec![], false),
        LandState::Failed(why) => ("Not brought in".into(), vec![(Bad, why.clone())], vec![close], false),
        LandState::Done(plan) => {
            let lines = vec![(Good, format!("{} on this PC. Nothing was sent to a server.", if plan.files.len() == 1 { "Its file is there now,".into() } else { format!("Its {} files are there now,", plan.files.len()) }))];
            (format!("Brought into {into}"), lines, vec![close], false)
        }
        LandState::Planned(plan) if plan.files.is_empty() => ("Nothing to bring in".into(), vec![(Good, format!("{into} has all of this work already"))], vec![close], false),
        LandState::Planned(plan) if !plan.clashes.is_empty() => {
            let n = plan.clashes.len();
            let mut lines: Vec<(Mark, String)> = plan.clashes.iter().take(4).map(|c| (Bad, format!("{c} was changed here and in {into}, in the same place"))).collect();
            if n > 4 {
                lines.push((Bad, format!("and {} more", plural(n - 4, "file"))));
            }
            lines.push(as_it_was);
            let head = if n == 1 { "Not brought in: one file clashes".into() } else { format!("Not brought in: {n} files clash") };
            (head, lines, vec![("Let the agent solve it".into(), TurnButton::Solve), see, not_now], true)
        }
        LandState::Planned(plan) if plan.blocked.is_some() => {
            let why = plan.blocked.clone().unwrap_or_default();
            ("Not brought in yet".into(), vec![(Bad, why), as_it_was], vec![("Look again".into(), TurnButton::Bring), not_now], false)
        }
        LandState::Planned(plan) => {
            let sum = |of: fn(&hearth_core::git::FileChange) -> Option<u32>| plan.files.iter().filter_map(of).sum::<u32>();
            let commits = if plan.commits > 0 { format!(", in {}", plural(plan.commits, "commit")) } else { String::new() };
            let mut lines = vec![(Good, format!("{}, +{} \u{2212}{}{commits}", plural(plan.files.len(), "file"), sum(|f| f.added), sum(|f| f.removed)))];
            if plan.uncommitted > 0 {
                let it = if plan.uncommitted == 1 { "is" } else { "are" };
                lines.push((Good, format!("{} not committed yet {it} committed first", plural(plan.uncommitted, "file"))));
            }
            lines.push((Good, if plan.newer == 0 { format!("{into} has nothing newer") } else { format!("{into} has {}, and nothing clashes", plural(plan.newer, "newer commit")) }));
            lines.push((Good, format!("Your own unsaved work in {into} is not touched")));
            let title = hearth_core::model::truncate_clean(title, 60);
            (format!("Bring \u{201c}{title}\u{201d} into {into}?"), lines, vec![bring(TurnButton::Confirm), see, not_now], true)
        }
    };
    let card = ui.column(parent, Style::new().w(Len::Fill(1.0)).pad(16.0, 13.0, 16.0, 14.0).gap(7.0).radius(RADII.card).fill(p.surface).border(1.0, p.line));
    ui.set_name(card, &head);
    let mut tall = 13.0 + 14.0 + 20.0;
    ui.text(card, Label::new(&head, f.sans_semi, TEXT_UI, p.ink).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)).h(Len::Px(20.0)));
    let text_w = (width - 32.0 - 22.0 - 14.0).max(120.0);
    for (mark, text) in &lines {
        let para = Paragraph::new(text, f.sans, TEXT_SECONDARY, p.body).leading(leading(f.sans, LINE_UI));
        let h = (para_height(&para, text_w).ceil() + 2.0).max(18.0);
        let row = ui.row(card, Style::new().w(Len::Fill(1.0)).h(Len::Px(h)).gap(10.0));
        let (mark, ink) = match mark {
            Good => (Good, p.green),
            Bad => (Bad, p.amber),
        };
        let draw = move |c: &mut dyn Canvas, r: Rect| {
            let at = |x: f32, y: f32| (r.x + r.w * x, r.y + r.h * y);
            match mark {
                Good => {
                    let ((x0, y0), (x1, y1), (x2, y2)) = (at(0.14, 0.62), at(0.4, 0.84), at(0.86, 0.3));
                    c.line(x0, y0, x1, y1, ink, r.w * 0.13);
                    c.line(x1, y1, x2, y2, ink, r.w * 0.13);
                }
                Bad => {
                    let (x, y) = at(0.25, 0.4);
                    c.fill_round_rect(Rect { x, y, w: r.w * 0.5, h: r.w * 0.5 }, r.w * 0.25, ink);
                }
            }
        };
        ui.custom(row, Rc::new(draw), Style::new().size(12.0, 14.0));
        ui.paragraph(row, para, Style::new().w(Len::Fill(1.0)).h(Len::Px(h)));
        tall += 7.0 + h;
    }
    if !buttons.is_empty() {
        let row = ui.row(card, Style::new().w(Len::Fill(1.0)).h(Len::Px(32.0)).gap(8.0).cross(Align::End));
        for (i, (text, button)) in buttons.iter().enumerate() {
            ids.turn_buttons.push((answer_button(ui, row, text, main && i == 0, p), *button));
        }
        tall += 7.0 + 32.0;
    }
    ui.nodes[card].style.h = Len::Px(tall);
    tall
}
