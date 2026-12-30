//! The composer's line for a Claude session open in another app: what a message sent from here does, and "Continue here",
//! which ends it there so that Hearth runs it. Two copies of one conversation must never run (`session_guard`), so it
//! has to end there first. For a new session the same line says what its worktree will be, or why there is none.
//! For a long conversation left alone for a while it says how much the next message reads again, and offers a new session.

use super::*;
use hearth_core::model::LiveStatus;

/// A conversation this long is worth a word before it is read again from the start.
const LONG_TOKENS: u64 = 150_000;
/// After this long the provider no longer keeps it ready, and reading it counts in full.
const COLD_MINUTES: i64 = 60;

/// How many tokens the next message reads again, when the conversation is long and was left alone for an hour.
pub fn long_and_cold(s: &SessionRecord, now: DateTime<Utc>) -> Option<u64> {
    let ctx = s.work.context?;
    let cold = now - ctx.at >= chrono::Duration::minutes(COLD_MINUTES);
    (cold && ctx.tokens >= LONG_TOKENS).then_some(ctx.tokens)
}

#[derive(Debug, Clone, Copy)]
pub struct ElsewhereRow {
    row: Id,
    text: Id,
    pub go: Id,
    pub cancel: Id,
    /// "New session", in place of a long conversation that would be read again ([`RelayUiState::wants_new_session`]).
    pub fresh: Id,
}

pub(super) fn build(ui: &mut Ui, card: Id, p: &Palette) -> ElsewhereRow {
    let f = fonts();
    let row = ui.row(card, Style::new().w(Len::Fill(1.0)).h(Len::Px(CONTROL_H_SM)).pad(8.0, 0.0, 0.0, 0.0).gap(6.0).cross(Align::Center));
    let text = ui.text(
        row,
        Label::new("", f.sans, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End),
        Style::new().w(Len::Fill(1.0)),
    );
    let button = |ui: &mut Ui, label: &str, ink| {
        let style = Style::new().h(Len::Px(CONTROL_H_SM)).pad(8.0, 0.0, 8.0, 0.0).radius(RADII.control);
        ui.button(row, ghost_btn(label, f.sans_med, TEXT_SECONDARY, ink, p), style)
    };
    let cancel = button(ui, "Cancel", p.muted);
    let go = button(ui, "Continue here", p.ember_bright);
    let fresh = button(ui, "New session", p.ember_bright);
    ui.set_visible(row, false);
    ui.set_visible(fresh, false);
    ElsewhereRow { row, text, go, cancel, fresh }
}

impl ElsewhereRow {
    /// Shows the line with these words and only the buttons named.
    fn say(&self, ui: &mut Ui, words: &str, ink: Color, buttons: &[Id]) {
        ui.set_text(self.text, words);
        ui.set_color(self.text, ink);
        ui.set_visible(self.row, true);
        for button in [self.go, self.cancel, self.fresh] {
            ui.set_visible(button, buttons.contains(&button));
        }
    }

    fn hide(&self, ui: &mut Ui) {
        ui.set_visible(self.row, false);
        ui.set_visible(self.fresh, false);
    }
}

impl RelayUiState {
    /// Takes what was sent for a new session out of the message box, or out of what waits for the new-session page.
    /// Words that changed since stay. True when that page is open and nothing new is written on it.
    pub(crate) fn sent_from_new_page(&mut self, ui: &mut Ui, ids: &mut Ids, sent: &super::composer::Draft) -> bool {
        let is_it = |text: &str, files: &[PathBuf]| text.trim() == sent.text && files == sent.files;
        if self.selected_session_id.is_some() {
            if self.drafts.get(&None).is_some_and(|d| is_it(&d.text, &d.files)) {
                self.drafts.remove(&None);
            }
            return false;
        }
        if !is_it(ui.field_text(ids.composer), &self.pending_attachments) {
            return false;
        }
        ui.set_field_text(ids.composer, "");
        self.clear_attachments(ui, ids);
        self.view == ViewMode::Focus && self.other_talk().is_none()
    }

    /// What the line says of a new session's worktree, and whether that is a refusal.
    fn worktree_note(&self) -> Option<(String, bool)> {
        if self.selected_session().is_some() {
            return None;
        }
        if self.worktree_making {
            return Some(("Making its own copy. Your message goes as soon as it is there.".into(), false));
        }
        let made = || format!("It gets its own copy of {}, from its last commit, when you send.", self.active_repo_for_new_session().0);
        self.worktree_refused.clone().map(|why| (why, true)).or_else(|| self.in_own_worktree().then(|| (made(), false)))
    }

    /// What the next message of the selected session reads again, while nothing runs in it.
    fn cold_context(&self, now: DateTime<Utc>) -> Option<u64> {
        let resting = |s: &&SessionRecord| s.live.is_none() && self.shown_run().is_none() && !self.is_working(s);
        self.selected_session().filter(resting).and_then(|s| long_and_cold(s, now))
    }

    /// Names the external app (`"T3 Code"` or `"the Antigravity app"`) that owns the selected Google session when
    /// Hearth can read it but `agy` CLI cannot resume it.
    fn external_agy_host(&self) -> Option<&'static str> {
        if self.shown_run().is_some() {
            return None;
        }
        let sel = self.selected_session().filter(|s| s.provider == Provider::Google)?;
        hearth_core::paths::agy_external_host_of_path(sel.source_path.as_deref()?)
    }

    /// Shows the line while the selected Claude session has a process that is not a run of Hearth's own. What a long
    /// conversation costs to read again comes last: every other word says that a message goes elsewhere, or nowhere.
    pub fn refresh_elsewhere(&self, ui: &mut Ui, ids: &Ids) {
        self.show_elsewhere(ui, ids, Utc::now());
    }

    fn show_elsewhere(&self, ui: &mut Ui, ids: &Ids, now: DateTime<Utc>) {
        let row = ids.elsewhere;
        if let Some((note, refused)) = self.worktree_note() {
            row.say(ui, &note, if refused { self.palette.amber } else { self.palette.body }, &[]);
            return;
        }
        let gone = |s: &&SessionRecord| s.source_path.as_ref().is_some_and(|p| !p.exists());
        if self.selected_session().filter(gone).is_some() && self.shown_run().is_none() {
            let words = "This conversation is no longer on this PC. You can read what is here, but it cannot go on.";
            row.say(ui, words, self.palette.amber, &[]);
            return;
        }
        if let Some(host) = self.external_agy_host() {
            let words = format!("Started in {host}. Reply there, or use Hand off or New session.");
            row.say(ui, &words, self.palette.muted, &[row.fresh]);
            return;
        }
        let sel = self.selected_session().filter(|s| s.provider == Provider::Anthropic && self.shown_run().is_none());
        let live = sel.and_then(|s| s.live.as_ref());
        let (Some(sel), Some(live)) = (sel, live) else {
            match self.cold_context(now) {
                Some(tokens) => {
                    let words = format!("Your next message reads {}K tokens again.", tokens / 1000);
                    row.say(ui, &words, self.palette.body, &[row.fresh]);
                }
                None => row.hide(ui),
            }
            return;
        };
        let asked = self.takeover_asked.as_deref() == Some(sel.id.as_str());
        let busy = live.status == LiveStatus::Busy;
        let text = match (asked, busy) {
            (true, _) => "This ends it in the other app, with anything it still runs in the background.",
            (false, true) => "Open in another app and working. A message from here is read at its next step.",
            (false, false) => "Open in another app. A message from here waits until it runs again.",
        };
        ui.set_text(row.go, if asked { "End it there" } else { "Continue here" });
        let buttons: Vec<Id> = [(row.go, !busy), (row.cancel, asked)].into_iter().filter(|b| b.1).map(|b| b.0).collect();
        row.say(ui, text, self.palette.muted, &buttons);
    }

    /// An hour passes without anything new, so the clock brings the line about a long conversation, and takes it away.
    pub(super) fn tick_elsewhere(&self, ui: &mut Ui, ids: &Ids, now: DateTime<Utc>) {
        if self.external_agy_host().is_some() {
            return;
        }
        let row = ids.elsewhere;
        let (shown, says) = (ui.nodes[row.row].visible, ui.nodes[row.fresh].visible);
        let due = self.cold_context(now).is_some();
        // Another word that stands there goes first.
        if due != says && (says || !shown) {
            self.show_elsewhere(ui, ids, now);
        }
    }

    /// Whether `clicked` is the line's "New session": the caller opens one, as its own command does.
    pub fn wants_new_session(&self, ids: &Ids, clicked: Id) -> bool {
        clicked == ids.elsewhere.fresh
    }

    /// Takes the line's clicks. Returns the session to end elsewhere once the person said yes.
    pub fn handle_elsewhere(&mut self, ui: &mut Ui, ids: &Ids, clicked: Id) -> Option<String> {
        let row = ids.elsewhere;
        if clicked != row.go && clicked != row.cancel {
            return None;
        }
        let sid = self.selected_session()?.id.clone();
        let yes = clicked == row.go && self.takeover_asked.as_ref() == Some(&sid);
        self.takeover_asked = (clicked == row.go && !yes).then(|| sid.clone());
        self.refresh_elsewhere(ui, ids);
        yes.then_some(sid)
    }

    /// The session ended elsewhere: the next snapshot says so too, but the composer need not wait for it.
    pub fn ended_elsewhere(&mut self, ui: &mut Ui, ids: &Ids, sid: &str) {
        for s in self.snapshot.all_sessions.iter_mut().filter(|s| s.id == sid) {
            s.live = None;
        }
        self.refresh_elsewhere(ui, ids);
    }
}

#[cfg(test)]
mod tests {
    use super::super::build;
    use super::super::tests_fixtures::{make_session, multi_repo_snapshot};
    use super::*;
    use chrono::Duration;
    use hearth_core::model::LiveState;
    use hearth_core::work::Context;

    /// A session whose last call read `tokens`, `minutes` before `now`.
    fn left_alone(tokens: u64, minutes: i64, now: DateTime<Utc>) -> SessionRecord {
        let mut s = make_session("cold", Provider::Anthropic, "hearth", "Claude Opus", "A long one", "done", SessionStatus::Idle, 5);
        s.work.context = Some(Context { tokens, at: now - Duration::minutes(minutes) });
        s
    }

    fn open(s: SessionRecord) -> (Ui, Ids, RelayUiState) {
        let mut snap = multi_repo_snapshot();
        snap.all_sessions.insert(0, s);
        let (mut ui, mut ids, mut state) = build(snap);
        ui.size = (1020.0, 640.0);
        state.open_session_in_focus(&mut ui, &mut ids, "cold".into());
        ui.layout();
        (ui, ids, state)
    }

    /// What the line says, when it shows, and whether it offers a new session.
    fn says(ui: &Ui, ids: &Ids) -> Option<(String, bool)> {
        let row = ids.elsewhere;
        ui.nodes[row.row].visible.then(|| (ui.nodes[row.text].text().to_string(), ui.nodes[row.fresh].visible))
    }

    #[test]
    fn a_conversation_is_long_from_150_thousand_tokens_and_cold_after_an_hour() {
        let now = Utc::now();
        let of = |tokens, minutes| long_and_cold(&left_alone(tokens, minutes, now), now);
        assert_eq!((of(150_000, 60), of(417_148, 600)), (Some(150_000), Some(417_148)));
        assert_eq!((of(150_000, 59), of(149_000, 60), of(149_999, 60)), (None, None, None));
        let mut unknown = left_alone(0, 0, now);
        unknown.work.context = None;
        assert_eq!(long_and_cold(&unknown, now), None);
    }

    #[test]
    fn a_long_cold_conversation_offers_a_new_session_and_fits_the_smallest_window() {
        let (mut ui, ids, mut state) = open(left_alone(417_148, 61, Utc::now()));
        let words = "Your next message reads 417K tokens again.";
        assert_eq!(says(&ui, &ids), Some((words.to_string(), true)));
        let row = ids.elsewhere;
        assert!(!ui.nodes[row.go].visible && !ui.nodes[row.cancel].visible);
        assert_eq!(ui.nodes[row.fresh].text(), "New session");
        let (line, text, button) = (ui.nodes[row.row].rect, ui.nodes[row.text].rect, ui.nodes[row.fresh].rect);
        assert!(button.right() <= line.right() + 0.5 && line.right() <= 1020.0 && line.bottom() <= 640.0, "{line:?} {button:?}");
        let needs = hyperpane::text::shape(fonts().sans, TEXT_SECONDARY, words).width;
        assert!(needs <= text.w + 0.5 && text.right() <= button.x, "{needs} in {text:?}");

        assert!(state.wants_new_session(&ids, row.fresh));
        assert!(!state.wants_new_session(&ids, row.go) && !state.wants_new_session(&ids, row.cancel));
        assert_eq!(state.handle_elsewhere(&mut ui, &ids, row.fresh), None, "nothing is ended for it");
    }

    #[test]
    fn every_other_word_goes_first_and_none_is_said_while_a_run_is_on() {
        let (mut ui, ids, mut state) = open(left_alone(200_000, 90, Utc::now()));
        assert!(says(&ui, &ids).unwrap().1);
        let change = |state: &mut RelayUiState, f: &dyn Fn(&mut SessionRecord)| {
            f(state.snapshot.all_sessions.iter_mut().find(|s| s.id == "cold").unwrap());
        };
        // Open in another app.
        change(&mut state, &|s| s.live = Some(LiveState { status: LiveStatus::Idle, since: None, name: None, asks: false }));
        state.refresh_elsewhere(&mut ui, &ids);
        let (words, offers) = says(&ui, &ids).unwrap();
        assert!(words.starts_with("Open in another app.") && !offers && ui.nodes[ids.elsewhere.go].visible, "{words}");
        state.tick_elsewhere(&mut ui, &ids, Utc::now());
        assert_eq!(says(&ui, &ids), Some((words, false)), "the clock does not change it");
        // No longer on this PC.
        change(&mut state, &|s| {
            s.live = None;
            s.source_path = Some(std::env::temp_dir().join("hearth-no-such-cold-one.jsonl"));
        });
        state.refresh_elsewhere(&mut ui, &ids);
        let (words, offers) = says(&ui, &ids).unwrap();
        assert!(words.starts_with("This conversation is no longer on this PC.") && !offers, "{words}");
        // Hearth runs it: it is being read already.
        change(&mut state, &|s| s.source_path = None);
        let (_tx, rx) = std::sync::mpsc::channel();
        state.runs.start(ActiveRun::new(Provider::Anthropic, "hearth".into(), Some("cold".into()), hearth_core::RunControl::new()), rx);
        state.refresh_elsewhere(&mut ui, &ids);
        assert_eq!(says(&ui, &ids), None);
    }

    #[test]
    fn the_clock_alone_brings_the_line_and_a_new_answer_takes_it_away() {
        let now = Utc::now();
        let (mut ui, ids, mut state) = open(left_alone(200_000, 50, now));
        assert_eq!(says(&ui, &ids), None);
        state.tick_elsewhere(&mut ui, &ids, now + Duration::minutes(9));
        assert_eq!(says(&ui, &ids), None);
        state.tick_elsewhere(&mut ui, &ids, now + Duration::minutes(10));
        assert_eq!(says(&ui, &ids), Some(("Your next message reads 200K tokens again.".to_string(), true)));
        let answered = now + Duration::minutes(11);
        let s = state.snapshot.all_sessions.iter_mut().find(|s| s.id == "cold").unwrap();
        s.work.context = Some(Context { tokens: 201_000, at: answered });
        state.tick_elsewhere(&mut ui, &ids, answered);
        assert_eq!(says(&ui, &ids), None);
    }

    #[test]
    fn external_antigravity_hosts_say_where_to_reply_upfront() {
        let dir = std::env::temp_dir().join(format!("hearth-elsewhere-ext-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let t3_file = dir.join(".t3").join("userdata").join("providers").join("antigravity").join("abc").join("antigravity-acp").join("brain").join("cold").join("transcript.jsonl");
        let app_file = dir.join(".gemini").join("antigravity").join("brain").join("cold").join("transcript.jsonl");
        let cli_file = dir.join(".gemini").join("antigravity-cli").join("brain").join("cold").join("transcript.jsonl");
        for f in [&t3_file, &app_file, &cli_file] {
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, "").unwrap();
        }

        let mut s = make_session("cold", Provider::Google, "hearth", "Gemini Neon", "T3 talk", "done", SessionStatus::Idle, 5);
        s.source_path = Some(t3_file);
        let (mut ui, ids, mut state) = open(s);
        let expected_t3 = "Started in T3 Code. Reply there, or use Hand off or New session.";
        assert_eq!(says(&ui, &ids), Some((expected_t3.to_string(), true)));
        state.tick_elsewhere(&mut ui, &ids, Utc::now());
        assert_eq!(says(&ui, &ids), Some((expected_t3.to_string(), true)), "clock keeps the T3 notice");

        state.snapshot.all_sessions.iter_mut().find(|s| s.id == "cold").unwrap().source_path = Some(app_file);
        state.refresh_elsewhere(&mut ui, &ids);
        assert_eq!(
            says(&ui, &ids),
            Some(("Started in the Antigravity app. Reply there, or use Hand off or New session.".to_string(), true))
        );

        state.snapshot.all_sessions.iter_mut().find(|s| s.id == "cold").unwrap().source_path = Some(cli_file);
        state.refresh_elsewhere(&mut ui, &ids);
        assert_eq!(says(&ui, &ids), None, "agy CLI sessions can be resumed directly in Hearth");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
