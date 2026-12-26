//! What a session asks its person, as a card above the composer: leave to use a tool, a plan to approve, or questions.
//! One of Hearth's own Claude runs waits for the click and goes on in the same turn (`hearth_core::Ask`). A question
//! read from the transcript of a session that runs elsewhere, or that has stopped, is answered with a message.

use super::focus_feed::feed_measure;
use super::message_render::render_rich_blocks;
use super::titlebar::text_w;
use super::*;
use hearth_core::{Ask, AskKind, AskQuestion, AskReply};

const OPTION_H: f32 = 30.0;
/// The tallest a command or a plan stands before it scrolls: the conversation must stay in view.
const DETAIL_MAX_H: f32 = 220.0;
const QUESTIONS_MAX_H: f32 = 300.0;

/// How tall the scrolling part of a card may be: in a low window less, so that the message box below stays whole.
fn tallest(ui: &Ui, most: f32) -> f32 {
    (unzoom(ui.size.1) - 490.0).clamp(96.0, most)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AskButton {
    Allow,
    AllowForTurn,
    Deny,
}

/// The agent as people call it.
pub(super) fn agent_name(provider: Provider) -> &'static str {
    match provider {
        Provider::Anthropic => "Claude",
        Provider::Google => "Antigravity",
        other => other.label(),
    }
}

pub(crate) fn answer_button(ui: &mut Ui, row: Id, text: &str, main: bool, p: &Palette) -> Id {
    let f = fonts();
    let label = if main {
        btn(text, f.sans_semi, TEXT_UI, p.on_accent, p.accent_hover)
    } else {
        btn(text, f.sans_med, TEXT_UI, p.ink, p.surface_hover)
    };
    let style = Style::new().h(Len::Px(28.0)).pad(12.0, 0.0, 12.0, 0.0).radius(RADII.control);
    ui.button(row, label, if main { style.fill(p.accent) } else { style.border(1.0, p.line) })
}

/// A round mark for one choice, a square one for several.
/// A tick box, on or off.
pub fn draw_tick_box(c: &mut dyn Canvas, r: Rect, on: bool, p: &Palette) {
    let radius = r.w * 0.25;
    if !on {
        c.stroke_round_rect(r, radius, p.muted, 1.5);
        return;
    }
    c.fill_round_rect(r, radius, p.accent);
    let at = |x: f32, y: f32| (r.x + r.w * x, r.y + r.h * y);
    let ((x0, y0), (x1, y1), (x2, y2)) = (at(0.27, 0.53), at(0.44, 0.69), at(0.74, 0.34));
    let w = r.w * 0.12;
    c.line(x0, y0, x1, y1, p.on_accent, w);
    c.line(x1, y1, x2, y2, p.on_accent, w);
}

fn draw_choice(c: &mut dyn Canvas, r: Rect, multi: bool, on: bool, p: &Palette) {
    if multi {
        return draw_tick_box(c, r, on, p);
    }
    let radius = r.w * 0.5;
    if on {
        c.fill_round_rect(r, radius, p.accent);
        let i = r.w * 0.32;
        let dot = Rect { x: r.x + i, y: r.y + i, w: r.w - 2.0 * i, h: r.h - 2.0 * i };
        c.fill_round_rect(dot, dot.w * 0.5, p.on_accent);
    } else {
        c.stroke_round_rect(r, radius, p.muted, 1.5);
    }
}

/// How tall `text` is in `w`, whole.
fn height_of(text: &Paragraph, w: f32) -> f32 {
    para_height(text, w).ceil() + 2.0
}

/// Writes `text` on as many lines as it takes in `w`.
fn whole(ui: &mut Ui, parent: Id, text: Paragraph, w: f32) {
    let h = height_of(&text, w);
    ui.paragraph(parent, text, Style::new().w(Len::Fill(1.0)).h(Len::Px(h)));
}

impl RelayUiState {
    /// What the shown run waits for, oldest first.
    pub fn live_ask(&self) -> Option<&Ask> {
        self.shown_run().filter(|r| !r.is_stopping()).and_then(|r| r.asks.first())
    }

    /// Whether the selected session waits in another app, which alone can take the answer.
    pub(super) fn asked_elsewhere(&self) -> bool {
        self.shown_run().is_none() && self.selected_session().is_some_and(|s| s.live.is_some())
    }

    /// The questions on the card: the shown run's, else those the selected session's transcript ends on.
    pub fn open_questions(&self) -> Vec<AskQuestion> {
        if self.shown_run().is_some() {
            return match self.live_ask().map(|a| &a.kind) {
                Some(AskKind::Questions(q)) => q.clone(),
                _ => Vec::new(),
            };
        }
        let read = self.selected_session().map(|s| s.pending_questions.as_slice()).unwrap_or_default();
        read.iter()
            .map(|q| AskQuestion {
                question: q.question.clone(),
                options: q.options.iter().map(|o| (o.clone(), String::new())).collect(),
                multi: q.is_multi_select,
            })
            .collect()
    }

    pub fn refresh_question_panel(&mut self, ui: &mut Ui, ids: &mut Ids) {
        let scrolled = ids.question_scroll.take().map(|l| get_list_scroll(ui, l));
        ui.clear(ids.question_panel);
        ids.question_option_buttons.clear();
        ids.btn_question_submit = None;
        ids.ask_buttons.clear();

        let ask = self.live_ask().cloned();
        let questions = self.open_questions();
        let key = ask.as_ref().map(|a| a.id.clone()).or_else(|| self.selected_session_id.clone());
        if self.question_session_id != key {
            self.question_session_id = key;
            self.question_selections.clear();
        }
        // A choice redraws the card; it must not jump back to the first question.
        let scrolled = scrolled.filter(|_| !self.question_selections.is_empty());
        let show = !questions.is_empty() || ask.is_some();
        ui.set_visible(ids.question_panel, show);
        if !show {
            return;
        }
        let (who, more) = match self.shown_run() {
            Some(run) => (agent_name(run.provider), run.asks.len().saturating_sub(1)),
            None => (self.selected_session().map_or("The agent", |s| agent_name(s.provider)), 0),
        };
        let (p, f) = (self.palette, fonts());
        let head = match &ask {
            Some(a) if questions.is_empty() => format!("{who} wants to {}", a.wants),
            _ if questions.len() == 1 => format!("{who} has a question"),
            _ => format!("{who} has {} questions", questions.len()),
        };
        let hdr = ui.row(ids.question_panel, Style::new().w(Len::Fill(1.0)).gap(8.0).cross(Align::Center));
        let more = (more > 0).then(|| format!("{more} more after this"));
        let more_w = more.as_deref().map_or(0.0, |m| text_w(f.sans, TEXT_SECONDARY, m) + 8.0);
        let room = self.card_width(ui, ids) - more_w;
        whole(ui, hdr, Paragraph::new(&head, f.sans_semi, TEXT_UI, p.ink), room);
        if let Some(more) = more {
            ui.text(hdr, Label::new(&more, f.sans, TEXT_SECONDARY, p.muted), Style::new());
        }
        if questions.is_empty() {
            if let Some(ask) = &ask {
                self.render_request(ui, ids, ask);
            }
        } else {
            self.render_questions(ui, ids, &questions);
            if let (Some(list), Some(y)) = (ids.question_scroll, scrolled) {
                set_list_scroll(ui, list, y);
            }
        }
    }

    /// Room inside the card, which is as wide as the conversation's text, a little under what there is: a height worked
    /// out too tall costs a line, one too short hides it.
    fn card_width(&self, ui: &Ui, ids: &Ids) -> f32 {
        let wide = unzoom(ui.nodes[ids.insp_messages_list].rect.w);
        (feed_measure(if wide > 60.0 { wide } else { 760.0 }).1 - 28.0 - 4.0).max(160.0)
    }

    /// The same inside a box on the card, or a list that scrolls.
    fn card_text_width(&self, ui: &Ui, ids: &Ids) -> f32 {
        self.card_width(ui, ids) - 24.0 - 14.0
    }

    /// The card's buttons with a hint beside them, or above them when it is too long for that.
    fn last_row(&self, ui: &mut Ui, ids: &Ids, buttons: &[(&str, bool)], hint: &str) -> Vec<Id> {
        let (p, f) = (self.palette, fonts());
        let room = self.card_width(ui, ids);
        let taken: f32 = buttons.iter().map(|(text, _)| text_w(f.sans_semi, TEXT_UI, text) + 24.0 + 8.0).sum();
        let beside = taken + text_w(f.sans, TEXT_SECONDARY, hint) <= room;
        let says = || Paragraph::new(hint, f.sans, TEXT_SECONDARY, p.muted).leading(leading(f.sans, LINE_UI));
        if !beside {
            whole(ui, ids.question_panel, says(), room);
        }
        if buttons.is_empty() && !beside {
            return Vec::new();
        }
        let row = ui.row(ids.question_panel, Style::new().w(Len::Fill(1.0)).gap(8.0).cross(Align::Center));
        let made = buttons.iter().map(|&(text, main)| answer_button(ui, row, text, main, &p)).collect();
        if beside {
            whole(ui, row, says(), room - taken);
        }
        made
    }

    fn render_request(&self, ui: &mut Ui, ids: &mut Ids, ask: &Ask) {
        let (p, f) = (self.palette, fonts());
        let plan = ask.kind == AskKind::Plan;
        let text_w = self.card_text_width(ui, ids);
        if !ask.detail.is_empty() {
            // The height is worked out first, so the box is as tall as its text up to the limit, then scrolls.
            let frame = ui.list(
                ids.question_panel,
                Style::new().w(Len::Fill(1.0)).h(Len::Px(tallest(ui, DETAIL_MAX_H))).pad(12.0, 8.0, 12.0, 8.0).gap(6.0).radius(RADII.control).fill(p.code_bg).border(1.0, p.line),
            );
            ui.set_name(frame, if plan { "Plan to approve" } else { "What it wants to do" });
            let tall = if plan {
                let parsed = parse_rich_message(&ask.detail);
                let (h, n) = render_rich_blocks(ui, frame, &p, &f, &parsed.blocks, p.body, text_w);
                h + 6.0 * n.saturating_sub(1) as f32
            } else {
                let text = Paragraph::new(&ask.detail, f.tab, TEXT_SECONDARY, p.ink).leading(leading(f.tab, LINE_PROSE));
                let h = para_height(&text, text_w).ceil() + 4.0;
                ui.paragraph(frame, text, Style::new().w(Len::Fill(1.0)).h(Len::Px(h)));
                h
            };
            ui.nodes[frame].style.h = Len::Px((tall + 18.0).min(tallest(ui, DETAIL_MAX_H)));
        }
        let mut buttons = vec![(if plan { "Approve" } else { "Allow" }, AskButton::Allow)];
        if ask.turn_scope.is_some() {
            buttons.push(("Allow for this turn", AskButton::AllowForTurn));
        }
        buttons.push((if plan { "Not yet" } else { "Deny" }, AskButton::Deny));
        let hint = match &ask.turn_scope {
            _ if ask.is_cut() => "It is too long to show whole: the end is missing here".to_string(),
            Some(scope) => format!("This turn: {scope}"),
            None if plan => "To change it, write what you want below, then Not yet".to_string(),
            None => "To say what to do instead, write it below, then Deny".to_string(),
        };
        let words: Vec<_> = buttons.iter().map(|(text, b)| (*text, *b == AskButton::Allow)).collect();
        let made = self.last_row(ui, ids, &words, &hint);
        ids.ask_buttons = made.into_iter().zip(buttons.iter().map(|b| b.1)).collect();
    }

    fn render_questions(&self, ui: &mut Ui, ids: &mut Ids, questions: &[AskQuestion]) {
        let (p, f) = (self.palette, fonts());
        let room = self.card_text_width(ui, ids);
        let texts: Vec<String> = questions.iter().map(|q| if q.multi { format!("{} (choose any)", q.question) } else { q.question.clone() }).collect();
        let heads: Vec<f32> = texts.iter().map(|t| para_height(&Paragraph::new(t, f.sans_med, TEXT_UI, p.ink), room).ceil() + 2.0).collect();
        // Less the row's margins, the mark before the words, and what a list that scrolls keeps free.
        let option_w = self.card_width(ui, ids) - 20.0 - 24.0 - 14.0;
        let one_line = |label: &str, about: &str| {
            let about_w = if about.is_empty() { 0.0 } else { 10.0 + text_w(f.sans, TEXT_SECONDARY, about) };
            // In the heavier letters of a choice that is picked, so that picking it moves nothing.
            text_w(f.sans_semi, TEXT_UI, label) + about_w <= option_w
        };
        let label_of = |label: &str, on: bool| Paragraph::new(label, if on { f.sans_semi } else { f.sans_med }, TEXT_UI, p.ink).leading(leading(f.sans, LINE_UI));
        let about_of = |about: &str| Paragraph::new(about, f.sans, TEXT_SECONDARY, p.muted).leading(leading(f.sans, LINE_UI));
        let option_h = |label: &str, about: &str| {
            if one_line(label, about) {
                return OPTION_H;
            }
            let about_h = if about.is_empty() { 0.0 } else { 2.0 + height_of(&about_of(about), option_w) };
            12.0 + height_of(&label_of(label, true), option_w) + about_h
        };
        let options: f32 = questions.iter().flat_map(|q| &q.options).map(|(label, about)| option_h(label, about) + 4.0).sum();
        let tall = heads.iter().sum::<f32>() + options + questions.len() as f32 * 12.0;
        let parent = if tall > tallest(ui, QUESTIONS_MAX_H) {
            let list = ui.list(ids.question_panel, Style::new().w(Len::Fill(1.0)).h(Len::Px(tallest(ui, QUESTIONS_MAX_H))).pad(0.0, 0.0, 14.0, 0.0).gap(8.0));
            ui.set_name(list, "Questions");
            ids.question_scroll = Some(list);
            list
        } else {
            ids.question_panel
        };
        for (q_idx, q) in questions.iter().enumerate() {
            ui.paragraph(parent, Paragraph::new(&texts[q_idx], f.sans_med, TEXT_UI, p.ink), Style::new().w(Len::Fill(1.0)).h(Len::Px(heads[q_idx])));
            let chosen = self.question_selections.get(&q_idx);
            let col = ui.column(parent, Style::new().w(Len::Fill(1.0)).gap(4.0));
            for (o_idx, (label, about)) in q.options.iter().enumerate() {
                let on = chosen.is_some_and(|v| v.contains(&o_idx));
                let row = ui.row(
                    col,
                    Style::new()
                        .w(Len::Fill(1.0))
                        .h(Len::Px(option_h(label, about)))
                        .pad(10.0, 0.0, 10.0, 0.0)
                        .gap(10.0)
                        .cross(Align::Center)
                        .radius(RADII.control)
                        .fill(if on { p.ember_soft } else { p.bg })
                        .border(1.0, if on { p.accent.alpha(175) } else { p.line })
                        .clickable(),
                );
                ui.set_name(row, label);
                let multi = q.multi;
                ui.custom(row, Rc::new(move |c: &mut dyn Canvas, r: Rect| draw_choice(c, r, multi, on, &p)), Style::new().size(14.0, 14.0));
                if one_line(label, about) {
                    ui.text(row, Label::new(label, if on { f.sans_semi } else { f.sans_med }, TEXT_UI, p.ink), Style::new());
                    ui.text(row, Label::new(about, f.sans, TEXT_SECONDARY, p.muted), Style::new().w(Len::Fill(1.0)));
                } else {
                    let words = ui.column(row, Style::new().w(Len::Fill(1.0)).gap(2.0));
                    whole(ui, words, label_of(label, on), option_w);
                    if !about.is_empty() {
                        whole(ui, words, about_of(about), option_w);
                    }
                }
                ids.question_option_buttons.push((row, q_idx, o_idx));
            }
        }
        if self.asked_elsewhere() {
            self.last_row(ui, ids, &[], "Answer it in the app this session is open in: it waits there, and Hearth cannot reach it.");
        } else {
            let text = if questions.len() == 1 { "Send answer" } else { "Send answers" };
            ids.btn_question_submit = self.last_row(ui, ids, &[(text, true)], "Or write your own answer below").pop();
        }
    }

    pub fn toggle_question_option(&mut self, ui: &mut Ui, ids: &mut Ids, q_idx: usize, o_idx: usize) {
        let multi = self.open_questions().get(q_idx).is_some_and(|q| q.multi);
        let entry = self.question_selections.entry(q_idx).or_default();
        match entry.iter().position(|&x| x == o_idx) {
            Some(pos) if multi => {
                entry.remove(pos);
            }
            _ => {
                if !multi {
                    entry.clear();
                }
                entry.push(o_idx);
                entry.sort_unstable();
            }
        }
        self.refresh_question_panel(ui, ids);
        ui.damage_all();
    }

    fn chosen(&self, q_idx: usize, q: &AskQuestion) -> String {
        let picked = self.question_selections.get(&q_idx).into_iter().flatten();
        picked.filter_map(|&i| q.options.get(i)).map(|(label, _)| label.as_str()).collect::<Vec<_>>().join(", ")
    }

    /// The answer to each of the shown run's questions: what was picked, and what was written for those with no pick
    /// (or added to the last one). `None` while a question has neither.
    pub fn live_answers(&self, written: &str) -> Option<Vec<String>> {
        let questions = self.open_questions();
        let written = written.trim();
        let mut answers: Vec<String> = questions.iter().enumerate().map(|(i, q)| self.chosen(i, q)).collect();
        if !written.is_empty() {
            if answers.iter().all(|a| !a.is_empty()) {
                if let Some(last) = answers.last_mut() {
                    last.push_str(&format!(". They added: {written}"));
                }
            }
            answers.iter_mut().filter(|a| a.is_empty()).for_each(|a| *a = written.to_string());
        }
        (!answers.is_empty() && answers.iter().all(|a| !a.is_empty())).then_some(answers)
    }

    /// The message that answers a question read from a transcript.
    pub fn build_question_answer_prompt(&self, extra_note: &str) -> Option<String> {
        let mut lines: Vec<String> = Vec::new();
        for (i, q) in self.open_questions().iter().enumerate() {
            let chosen = self.chosen(i, q);
            if !chosen.is_empty() {
                lines.push(format!("{}. {} -> {chosen}", i + 1, q.question));
            }
        }
        let extra = extra_note.trim();
        if !extra.is_empty() {
            lines.push(format!("Additional note: {extra}"));
        }
        (!lines.is_empty()).then(|| lines.join("\n"))
    }

    /// Answers what the shown run waits for; false when it waits for nothing or is gone.
    pub fn answer_live_ask(&mut self, ui: &mut Ui, ids: &mut Ids, reply: &AskReply) -> bool {
        let Some(ask) = self.live_ask().cloned() else { return false };
        let sent = self.runs.answer(&ask, reply);
        self.question_selections.clear();
        self.refresh_question_panel(ui, ids);
        self.refresh_live_strip(ui, ids);
        ui.damage_all();
        sent
    }
}
