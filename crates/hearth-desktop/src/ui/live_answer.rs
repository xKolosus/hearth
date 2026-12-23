//! The answer as it is written, at the end of the conversation, until the transcript holds it. Only this message is drawn
//! again as words come, never the ones above it.

use super::focus_feed::{is_list_near_bottom, set_list_scroll};
use super::message_render::{render_rich_blocks, FeedItem};
use super::*;
use std::time::{Duration, Instant};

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

impl RelayUiState {
    /// How many parts of the answer being written are among `items` already.
    pub(super) fn live_parts_told(&self, items: &[FeedItem<'_>]) -> usize {
        self.shown_run().map_or(0, |r| first_untold(items, r.sent_at, &r.parts))
    }

    /// Gives the answer being written, from part `from` on, its place under the messages just drawn.
    pub(super) fn place_live_answer(&mut self, ui: &mut Ui, ids: &Ids, from: usize, width: f32) {
        self.live_answer = LiveAnswer::default();
        if self.shown_run().is_none() {
            return;
        }
        let node = ui.column(ids.insp_messages_list, Style::new().w(Len::Fill(1.0)).pad(4.0, 6.0, 4.0, 10.0).gap(8.0));
        ui.set_name(node, "The answer so far");
        ui.set_visible(node, false);
        self.live_answer = LiveAnswer { node: Some(node), from, width, ..LiveAnswer::default() };
        self.draw_live_answer(ui, ids);
    }

    /// Draws the words that came since. Rests eight times as long as the last drawing took, so a long answer stays cheap.
    pub fn draw_live_answer(&mut self, ui: &mut Ui, ids: &Ids) {
        let live = &self.live_answer;
        let (Some(node), Some(run)) = (live.node, self.shown_run()) else { return };
        let parts = run.parts.get(live.from..).unwrap_or_default();
        let bytes = parts.iter().map(String::len).sum::<usize>();
        if bytes == live.drawn || live.at.is_some_and(|at| at.elapsed() < live.took * 8) || ui.selecting_text() {
            return;
        }
        let text = parts.join("\n\n");
        if text.trim().is_empty() {
            return;
        }
        let began = Instant::now();
        let (p, f, prov) = (self.palette, fonts(), run.provider);
        let who = run.model.as_deref().map_or_else(|| provider_display_short(prov).to_string(), hearth_core::normalize_model_name);
        let width = live.width;
        let follow = is_list_near_bottom(ui, ids.insp_messages_list);
        ui.clear(node);
        let head = ui.row(node, Style::new().w(Len::Fill(1.0)).h(Len::Px(22.0)).cross(Align::Center).gap(8.0));
        ui.custom(head, Rc::new(move |c: &mut dyn Canvas, r: Rect| draw_provider_logo(c, r, prov)), Style::new().size(16.0, 16.0));
        ui.text(head, Label::new(&who, f.sans_semi, TEXT_UI, p.ink), Style::new().w(Len::Fill(1.0)));
        let (h, n) = render_rich_blocks(ui, node, &p, &f, &parse_rich_message(&text).blocks, p.body, (width - 8.0).max(160.0));
        ui.nodes[node].style.h = Len::Px(16.0 + 22.0 + h + 8.0 * n as f32);
        ui.set_visible(node, true);
        ui.mark_dirty(node);
        if follow {
            set_list_scroll(ui, ids.insp_messages_list, 1e9_f32);
        }
        (self.live_answer.drawn, self.live_answer.took, self.live_answer.at) = (bytes, began.elapsed(), Some(Instant::now()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hearth_core::{RunControl, RunEvent};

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
            state.live_answer.took = Duration::ZERO;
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
        let item = |text| FeedItem { role: "assistant", text, timestamp: at, tool_name: None, note: None };
        assert_eq!(first_untold(&[], Utc::now(), &parts), 0);
        assert_eq!(first_untold(&[item("You are right: **mouse** to move.\n\n- a shop\n- a map")], Utc::now(), &parts), 1);
        assert_eq!(first_untold(&[item("Something else")], Utc::now(), &parts), 0);
    }
}
