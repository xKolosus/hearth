//! The composer's line for a Claude session open in another app: what a message sent from here does, and "Continue here",
//! which ends it there so that Hearth runs it. Two copies of one conversation must never run (`session_guard`), so it
//! has to end there first. For a new session the same line says what its worktree will be, or why there is none.

use super::*;
use hearth_core::model::LiveStatus;

#[derive(Debug, Clone, Copy)]
pub struct ElsewhereRow {
    row: Id,
    text: Id,
    pub go: Id,
    pub cancel: Id,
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
    ui.set_visible(row, false);
    ElsewhereRow { row, text, go, cancel }
}

impl RelayUiState {
    /// What the line says of a new session's worktree, and whether that is a refusal.
    fn worktree_note(&self) -> Option<(String, bool)> {
        if self.selected_session().is_some() {
            return None;
        }
        let made = || format!("It gets its own copy of {}, from its last commit, when you send.", self.active_repo_for_new_session().0);
        self.worktree_refused.clone().map(|why| (why, true)).or_else(|| self.in_own_worktree().then(|| (made(), false)))
    }

    /// Shows the line while the selected Claude session has a process that is not a run of Hearth's own.
    pub fn refresh_elsewhere(&self, ui: &mut Ui, ids: &Ids) {
        if let Some((note, refused)) = self.worktree_note() {
            let row = ids.elsewhere;
            ui.set_text(row.text, &note);
            ui.set_color(row.text, if refused { self.palette.amber } else { self.palette.body });
            ui.set_visible(row.row, true);
            ui.set_visible(row.go, false);
            ui.set_visible(row.cancel, false);
            return;
        }
        let gone = |s: &&SessionRecord| s.source_path.as_ref().is_some_and(|p| !p.exists());
        if self.selected_session().filter(gone).is_some() && self.shown_run().is_none() {
            let row = ids.elsewhere;
            ui.set_text(row.text, "This conversation is no longer on this PC. You can read what is here, but it cannot go on.");
            ui.set_color(row.text, self.palette.amber);
            ui.set_visible(row.row, true);
            ui.set_visible(row.go, false);
            ui.set_visible(row.cancel, false);
            return;
        }
        let sel = self.selected_session().filter(|s| s.provider == Provider::Anthropic && self.shown_run().is_none());
        let live = sel.and_then(|s| s.live.as_ref());
        let row = ids.elsewhere;
        ui.set_visible(row.row, live.is_some());
        let (Some(sel), Some(live)) = (sel, live) else { return };
        let asked = self.takeover_asked.as_deref() == Some(sel.id.as_str());
        let busy = live.status == LiveStatus::Busy;
        let text = match (asked, busy) {
            (true, _) => "This ends it in the other app, with anything it still runs in the background.",
            (false, true) => "Open in another app and working. A message from here is read at its next step.",
            (false, false) => "Open in another app. A message from here waits until it runs again.",
        };
        ui.set_text(row.text, text);
        ui.set_color(row.text, self.palette.muted);
        ui.set_text(row.go, if asked { "End it there" } else { "Continue here" });
        ui.set_visible(row.go, !busy);
        ui.set_visible(row.cancel, asked);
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
