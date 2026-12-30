//! The answer as it is written, at the end of the conversation, until the transcript holds it. Only this message is drawn
//! again as words come, never the ones above it. Claude sends a whole answer within a second or two, a few letters at a
//! time, and the runs are looked at five times a second: the words flow evenly between two looks, never in jumps.

use super::focus_feed::{is_list_near_bottom, set_list_scroll};
use super::message_render::{render_rich_blocks, FeedItem};
use super::*;
use std::time::{Duration, Instant};

/// The words that came with one look at the runs are all on screen after this long, about when the next ones come.
const FLOW: Duration = Duration::from_millis(240);

/// How long after the first words of an answer the next are drawn.
const FRAME: Duration = Duration::from_millis(60);

/// How much of a run's answer is on screen, in bytes of all its parts.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
struct Flow {
    /// When the run was sent, which tells it from another.
    run: Option<DateTime<Utc>>,
    shown: usize,
    /// How many there were at the last look, and how many of them were still to be shown then.
    came: usize,
    waiting: usize,
}

impl Flow {
    /// The run's words so far, all at once: whoever opens a session sees what was written, not a replay of it.
    fn of(self, run: DateTime<Utc>, came: usize) -> Flow {
        if self.run == Some(run) { self } else { Flow { run: Some(run), shown: came, came, waiting: 0 } }
    }

    fn step(&mut self, came: usize, since: Duration) {
        if came != self.came {
            (self.came, self.waiting) = (came, came.saturating_sub(self.shown));
        }
        let part = since.as_secs_f64() / FLOW.as_secs_f64();
        let more = (self.waiting as f64 * part).ceil() as usize;
        self.shown = self.shown.saturating_add(more).min(came);
    }
}

/// `parts` joined, up to the end of the word that byte `shown` is in.
fn told_up_to(parts: &[String], shown: usize) -> String {
    let (mut left, mut out) = (shown, String::new());
    for part in parts {
        if left == 0 {
            break;
        }
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        let end = match part.char_indices().find(|(i, c)| *i >= left && c.is_whitespace()) {
            Some((i, _)) if left < part.len() => i,
            _ => part.len(),
        };
        out.push_str(&part[..end]);
        left = left.saturating_sub(part.len());
    }
    out
}

/// Closes what the cut left open in the last line, so its marks never show: `**mou` is bold, not two stars.
fn closed(mut text: String) -> String {
    let fenced = text.lines().filter(|l| l.trim_start().starts_with("```")).count() % 2 == 1;
    let last = text.rsplit('\n').next().unwrap_or_default();
    let (bold, code) = (last.matches("**").count() % 2 == 1, last.matches('`').count() % 2 == 1);
    if fenced {
        return text;
    }
    if code {
        text.push('`');
    }
    if bold {
        match text.strip_suffix("**").map(str::len) {
            Some(len) => text.truncate(len),
            None => text.push_str("**"),
        }
    }
    text
}

#[derive(Default)]
pub struct LiveAnswer {
    node: Option<Id>,
    /// The run's parts before this one are in the transcript.
    from: usize,
    /// How many bytes of the answer are on screen.
    drawn: usize,
    width: f32,
    at: Option<Instant>,
    took: Duration,
    flow: Flow,
}

/// The first of `parts` that the transcript does not hold: how much of the answer it shows already.
pub(super) fn first_untold(items: &[FeedItem<'_>], sent_at: DateTime<Utc>, parts: &[String]) -> usize {
    let from = sent_at - chrono::Duration::seconds(2);
    let bare = |s: &str| s.split_whitespace().collect::<String>();
    let said: Vec<String> = items.iter().filter(|i| i.role == "assistant" && i.timestamp.is_none_or(|t| t >= from)).map(|i| bare(i.text)).collect();
    let told = |part: &String| {
        let part = bare(part);
        said.iter().any(|s| {
            let start = s.trim_end_matches('\u{2026}').trim_end_matches("...");
            s.contains(&part) || (start.len() > 60 && start.len() < s.len() && part.starts_with(start))
        })
    };
    parts.iter().rposition(told).map_or(0, |i| i + 1)
}

impl LiveAnswer {
    /// Where the answer stands, once some of it does.
    pub(super) fn node(&self) -> Option<Id> {
        self.node.filter(|_| self.drawn > 0)
    }

    /// The conversation is built again: its place goes with the rest.
    pub(super) fn leave(&mut self) {
        (self.node, self.drawn) = (None, 0);
    }
}

impl RelayUiState {
    /// How many parts of the answer being written are among `items` already.
    pub(super) fn live_parts_told(&self, items: &[FeedItem<'_>]) -> usize {
        self.shown_run().map_or(0, |r| first_untold(items, r.sent_at, &r.parts))
    }

    /// Gives the answer being written, from part `from` on, its place under the messages just drawn.
    pub(super) fn place_live_answer(&mut self, ui: &mut Ui, ids: &Ids, from: usize, width: f32) {
        let flow = self.live_answer.flow;
        self.live_answer = LiveAnswer::default();
        let Some(run) = self.shown_run() else { return };
        let flow = flow.of(run.sent_at, run.parts.iter().map(String::len).sum());
        let node = ui.column(ids.insp_messages_list, Style::new().w(Len::Fill(1.0)).pad(4.0, 6.0, 4.0, 10.0).gap(8.0));
        ui.set_name(node, "The answer so far");
        ui.set_visible(node, false);
        self.live_answer = LiveAnswer { node: Some(node), from, width, flow, ..LiveAnswer::default() };
        self.draw_live_answer(ui, ids);
    }

    /// Draws the words that came since. Rests eight times as long as the last drawing took, so a long answer stays cheap.
    pub fn draw_live_answer(&mut self, ui: &mut Ui, ids: &Ids) {
        let live = &self.live_answer;
        let (Some(node), Some(run)) = (live.node, self.shown_run()) else { return };
        if live.at.is_some_and(|at| at.elapsed() < live.took * 8) || (ui.selecting_text() && live.drawn > 0) {
            return;
        }
        let parts = run.parts.get(live.from..).unwrap_or_default();
        let bytes = parts.iter().map(String::len).sum::<usize>();
        let before = run.parts.iter().take(live.from).map(String::len).sum::<usize>();
        let mut flow = live.flow;
        flow.step(before + bytes, live.at.map_or(FRAME, |at| at.elapsed()));
        let text = told_up_to(parts, flow.shown.saturating_sub(before));
        if text.len() == live.drawn || text.trim().is_empty() {
            (self.live_answer.flow, self.live_answer.at) = (flow, Some(Instant::now()));
            return;
        }
        let began = Instant::now();
        let (p, f, prov) = (self.palette, fonts(), run.provider);
        let who = run.model.as_deref().map_or_else(|| provider_display_short(prov).to_string(), hearth_core::normalize_model_name);
        let width = live.width;
        let follow = is_list_near_bottom(ui, ids.insp_messages_list);
        if live.drawn > 0 {
            self.keep_feed_selection(ui);
        }
        ui.clear(node);
        // It answers now: what it thought before folds.
        self.feed_folds.settle(ui);
        let head = ui.row(node, Style::new().w(Len::Fill(1.0)).h(Len::Px(22.0)).cross(Align::Center).gap(8.0));
        ui.custom(head, Rc::new(move |c: &mut dyn Canvas, r: Rect| draw_provider_logo(c, r, prov)), Style::new().size(16.0, 16.0));
        ui.text(head, Label::new(&who, f.sans_semi, TEXT_UI, p.ink), Style::new().w(Len::Fill(1.0)));
        let (h, n) = render_rich_blocks(ui, node, &p, &f, &parse_rich_message(&closed(text.clone())).blocks, p.body, (width - 8.0).max(160.0));
        ui.nodes[node].style.h = Len::Px(16.0 + 22.0 + h + 8.0 * n as f32);
        ui.set_visible(node, true);
        ui.mark_dirty(node);
        if follow {
            set_list_scroll(ui, ids.insp_messages_list, 1e9_f32);
        }
        let live = &mut self.live_answer;
        (live.drawn, live.took, live.at, live.flow) = (text.len(), began.elapsed(), Some(Instant::now()), flow);
        self.restore_feed_selection(ui, ids);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hearth_core::{RunControl, RunEvent};

    #[test]
    fn words_that_come_at_once_flow_in_evenly() {
        let mut flow = Flow::default().of(Utc::now(), 0);
        let mut seen = Vec::new();
        for _ in 0..4 {
            flow.step(120, FRAME);
            seen.push(flow.shown);
        }
        assert_eq!(seen, [30, 60, 90, 120], "a look's words take as long as it is to the next look");
        // More come before the last are shown: nothing is lost, and it does not fall behind.
        flow.step(320, FRAME);
        flow.step(320, FLOW);
        assert_eq!(flow.shown, 320);
        let at = flow.run.unwrap();
        assert_eq!(flow.of(at, 900).shown, 320, "the messages above were drawn again: it goes on where it was");
        assert_eq!(flow.of(at + chrono::Duration::seconds(1), 900).shown, 900, "another run's words are not replayed");
    }

    #[test]
    fn an_answer_is_cut_after_a_whole_word_only() {
        let parts = ["Sí, está más alto.".to_string(), "It is done.".to_string()];
        for shown in 0..=parts[0].len() + parts[1].len() + 5 {
            let told = told_up_to(&parts, shown);
            let whole = parts.join("\n\n");
            assert!(whole.starts_with(&told));
            assert!(told.is_empty() || whole.len() == told.len() || whole[told.len()..].starts_with(char::is_whitespace), "{told:?}");
        }
        assert_eq!(told_up_to(&parts, parts[0].len() + parts[1].len()), parts.join("\n\n"));
    }

    #[test]
    fn marks_the_cut_left_open_are_closed() {
        let said = |s: &str| closed(s.to_string());
        assert_eq!(said("It is **very"), "It is **very**");
        assert_eq!(said("It is **"), "It is ");
        assert_eq!(said("Run `cargo"), "Run `cargo`");
        assert_eq!(said("**a** and `b`"), "**a** and `b`");
        assert_eq!(said("```rust\nlet a = 2 **"), "```rust\nlet a = 2 **", "code is left as it is");
    }

    /// `cargo test --release -- --ignored --nocapture what_a_long_answer_costs`: a frame of the longest answers.
    #[test]
    #[ignore = "a measurement"]
    fn what_a_long_answer_costs() {
        let (mut ui, mut ids, mut state) = tests_jobs::start();
        let id = state.selected_session_id.clone().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let mut run = crate::runs::ActiveRun::new(Provider::Anthropic, "orchard".into(), Some(id), RunControl::new());
        run.sent_at = Utc::now();
        state.runs.start(run, rx);
        state.refresh_inspector(&mut ui, &mut ids);
        ui.layout();
        for n in 1..=8 {
            tx.send(RunEvent::Delta("Some **words** of an answer, with `code` in it, and a list:\n\n- one\n- two\n\n".repeat(25))).unwrap();
            state.runs.drain();
            (state.live_answer.took, state.live_answer.at) = (Duration::ZERO, Some(Instant::now() - FLOW * 2));
            let t = Instant::now();
            state.draw_live_answer(&mut ui, &ids);
            let drawn = t.elapsed();
            ui.layout();
            println!("{} letters: drawn {:.1} ms, laid out {:.1} ms", n * 25 * 82, drawn.as_secs_f64() * 1e3, (t.elapsed() - drawn).as_secs_f64() * 1e3);
        }
    }

    #[test]
    fn text_selected_in_an_answer_stays_selected_while_more_arrives_and_once_it_is_done() {
        let (mut ui, mut ids, mut state) = tests_jobs::start();
        let id = state.selected_session_id.clone().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let mut run = crate::runs::ActiveRun::new(Provider::Anthropic, "orchard".into(), Some(id.clone()), RunControl::new());
        run.sent_at = Utc::now();
        state.runs.start(run, rx);
        state.refresh_inspector(&mut ui, &mut ids);
        let say = |state: &mut RelayUiState, ui: &mut Ui, ids: &Ids, text: &str| {
            tx.send(RunEvent::Delta(text.into())).unwrap();
            state.runs.drain();
            (state.live_answer.took, state.live_answer.at) = (Duration::ZERO, Some(Instant::now() - FLOW * 2));
            state.draw_live_answer(ui, ids);
            ui.layout();
        };
        say(&mut state, &mut ui, &ids, "First words.\n\nThen copy this");
        let list = ids.insp_messages_list;
        let text = ui.selectable_in(list).into_iter().find(|&n| ui.selectable_text(n) == "Then copy this").expect("it can be selected");
        let at = |byte| hyperpane::select::TextPos { node: text, byte };
        ui.select_text(list, at(5), at(9));
        assert_eq!(ui.selected_text().as_deref(), Some("copy"));
        say(&mut state, &mut ui, &ids, " line.\n\nAnd more.");
        assert!(ui.selectable_in(list).iter().any(|&n| ui.selectable_text(n) == "And more."), "the answer goes on");
        assert_eq!(ui.selected_text().as_deref(), Some("copy"));
        // The messages above are drawn again, as when a tool has run.
        state.refresh_inspector(&mut ui, &mut ids);
        assert_eq!(ui.selected_text().as_deref(), Some("copy"));
        // The transcript holds it now.
        let s = state.snapshot.all_sessions.iter_mut().find(|s| s.id == id).unwrap();
        s.recent_messages.push(hearth_core::MessagePreview {
            role: "assistant".into(),
            text: "First words.\n\nThen copy this line.\n\nAnd more.".into(),
            timestamp: Some(Utc::now()),
            tool_name: None,
        });
        state.refresh_inspector(&mut ui, &mut ids);
        assert!(state.live_answer.node().is_none(), "nothing is left to tell");
        assert_eq!(ui.selected_text().as_deref(), Some("copy"));
        ui.clear_text_selection();
        say(&mut state, &mut ui, &ids, " Last.");
        assert_eq!(ui.selected_text(), None, "it does not come back by itself");
    }

    #[test]
    fn the_answer_grows_in_the_conversation_and_gives_way_to_the_transcript() {
        let (mut ui, mut ids, mut state) = tests_jobs::start();
        let id = state.selected_session_id.clone().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let mut run = crate::runs::ActiveRun::new(Provider::Anthropic, "orchard".into(), Some(id.clone()), RunControl::new());
        run.prompt = "Make the game better".into();
        run.sent_at = Utc::now();
        state.runs.start(run, rx);
        state.refresh_inspector(&mut ui, &mut ids);
        let node = state.live_answer.node.unwrap();
        assert!(!ui.nodes[node].visible, "nothing is written yet");
        let messages = state.feed_builds;
        let say = |state: &mut RelayUiState, ui: &mut Ui, ev: RunEvent| {
            tx.send(ev).unwrap();
            state.runs.drain();
            // Long enough ago for all of it to be there.
            state.live_answer.took = Duration::ZERO;
            state.live_answer.at = Some(Instant::now() - FLOW * 2);
            state.draw_live_answer(ui, &ids);
        };
        say(&mut state, &mut ui, RunEvent::Delta("You are right: **mouse** to".into()));
        assert!(ui.nodes[node].visible);
        let short = ui.nodes[node].style.h;
        say(&mut state, &mut ui, RunEvent::Delta(" move.\n\n- a shop\n- a map".into()));
        assert_ne!(ui.nodes[node].style.h, short);
        assert_eq!(state.feed_builds, messages, "the messages above are not drawn again");
        tests_jobs::picture(&mut ui, "live-answer");

        say(&mut state, &mut ui, RunEvent::Tool("Write".into()));
        say(&mut state, &mut ui, RunEvent::Delta("It is done.".into()));
        let parts = state.shown_run().unwrap().parts.clone();
        let at = Some(Utc::now());
        let item = |text| FeedItem { role: "assistant", text, timestamp: at, tool_name: None, model: None, provider: None, note: None, mail_peer: None };
        assert_eq!(first_untold(&[], Utc::now(), &parts), 0);
        assert_eq!(first_untold(&[item("You are right: **mouse** to move.\n\n- a shop\n- a map")], Utc::now(), &parts), 1);
        assert_eq!(first_untold(&[item("Something else")], Utc::now(), &parts), 0);
    }
}
