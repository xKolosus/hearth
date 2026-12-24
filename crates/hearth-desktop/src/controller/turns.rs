//! What Hearth's own turns change in a project, and bringing a worktree's work into its main branch. git runs on threads
//! of its own; its answers are taken in on the window's ticks.

use super::*;
use crate::diff_view::DiffTarget;
use crate::turn_log::{Turn, TurnTrees};
use crate::ui::{LandState, TurnButton};
use hearth_core::git::{land, landing_branch, plan_landing, snapshot, turn_files, Landing};

use chrono::{DateTime, Utc};
use std::path::PathBuf;
use std::time::Duration;

/// Reading the files before a turn takes a moment, while the agent starts. If it took longer than this, the agent may have
/// written some already, and a card that leaves those out would be wrong: there is none.
const BEFORE_MAX: Duration = Duration::from_secs(4);

struct Begun {
    at: DateTime<Utc>,
    checkout: PathBuf,
    store: PathBuf,
    tree: Receiver<Option<String>>,
    shared: bool,
}

pub(crate) enum TurnNews {
    Changed(Option<Box<Turn>>),
    Planned(String, Result<Landing, String>),
    Brought(String, Result<Landing, String>),
}

pub(crate) struct TurnWatch {
    begun: Vec<Begun>,
    /// Answers on their way.
    pub(crate) waiting: usize,
    tx: Sender<TurnNews>,
    rx: Receiver<TurnNews>,
}

impl Default for TurnWatch {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        TurnWatch { begun: Vec::new(), waiting: 0, tx, rx }
    }
}

impl TurnWatch {
    fn ask(&mut self, work: impl FnOnce() -> TurnNews + Send + 'static) {
        self.waiting += 1;
        let tx = self.tx.clone();
        thread::spawn(move || tx.send(work()));
    }
}

fn changed(begun: Begun, session: String) -> Option<Turn> {
    let before = begun.tree.recv().ok().flatten()?;
    let after = snapshot(&begun.checkout, &begun.store).ok().filter(|after| *after != before)?;
    let files = turn_files(&begun.checkout, &begun.store, &before, &after).ok().filter(|f| !f.is_empty())?;
    let into = landing_branch(&begun.checkout).ok().map(|(into, _)| into);
    let trees = TurnTrees { store: begun.store, before, after };
    Some(Turn::new(session, begun.checkout, trees, files, begun.shared, into))
}

impl HearthApp {
    /// A turn sent at `at` begins in `checkout`: remembers its files as they are now.
    pub(crate) fn turn_begins(&mut self, at: DateTime<Utc>, checkout: Option<PathBuf>) {
        let (Some(checkout), Some(store)) = (checkout, self.state.turns.store()) else { return };
        let mut shared = false;
        for other in self.turn_watch.begun.iter_mut().filter(|b| b.checkout == checkout) {
            (other.shared, shared) = (true, true);
        }
        let (tx, tree) = mpsc::channel();
        let (folder, to) = (checkout.clone(), store.clone());
        thread::spawn(move || {
            let began = Instant::now();
            tx.send(snapshot(&folder, &to).ok().filter(|_| began.elapsed() < BEFORE_MAX))
        });
        self.turn_watch.begun.push(Begun { at, checkout, store, tree, shared });
    }

    /// The turn sent at `at` ended: reads what it changed.
    pub(crate) fn turn_ended(&mut self, at: DateTime<Utc>, session: Option<&str>) {
        let Some(i) = self.turn_watch.begun.iter().position(|b| b.at == at) else { return };
        let begun = self.turn_watch.begun.remove(i);
        if let Some(session) = session.map(str::to_string) {
            self.turn_watch.ask(move || TurnNews::Changed(changed(begun, session).map(Box::new)));
        }
    }

    /// Takes in what git answered.
    pub(crate) fn drain_turns(&mut self, ui: &mut Ui) {
        while let Ok(news) = self.turn_watch.rx.try_recv() {
            self.turn_watch.waiting = self.turn_watch.waiting.saturating_sub(1);
            let session = match news {
                TurnNews::Changed(None) => continue,
                TurnNews::Changed(Some(turn)) => {
                    let session = turn.session.clone();
                    let kept = self.state.turns.keep(*turn);
                    self.say_if_failed(ui, kept);
                    session
                }
                TurnNews::Planned(session, plan) => {
                    // Not if it was put away meanwhile.
                    if !self.state.bringing.as_ref().is_some_and(|(s, state)| *s == session && matches!(state, LandState::Looking)) {
                        continue;
                    }
                    self.state.bringing = Some((session.clone(), plan.map_or_else(LandState::Failed, LandState::Planned)));
                    session
                }
                TurnNews::Brought(session, done) => {
                    if done.is_ok() {
                        let kept = self.state.turns.brought_in(&session);
                        self.say_if_failed(ui, kept);
                    }
                    self.state.bringing = Some((session.clone(), done.map_or_else(LandState::Failed, LandState::Done)));
                    session
                }
            };
            self.redraw_turns(ui, &session);
        }
    }

    fn say_if_failed(&mut self, ui: &mut Ui, kept: Result<(), String>) {
        if let Err(why) = kept {
            self.state.toast = Some(why);
            self.state.refresh_banner(ui, &self.ids);
        }
    }

    fn redraw_turns(&mut self, ui: &mut Ui, session: &str) {
        if self.state.view == ViewMode::Focus && self.state.selected_session_id.as_deref() == Some(session) {
            self.state.refresh_inspector(ui, &mut self.ids);
        }
    }

    pub(crate) fn handle_turn_click(&mut self, ui: &mut Ui, button: TurnButton) {
        let Some(sel) = self.state.selected_session().cloned() else { return };
        let Some(newest) = self.state.turns.of(&sel.id).last().cloned() else { return };
        let checkout = newest.checkout.clone();
        let now = self.state.bringing.take().filter(|(s, _)| *s == sel.id).map(|(_, state)| state);
        let works = self.state.runs.for_session(&sel.id).is_some() || sel.status.is_active();
        if works && matches!(button, TurnButton::Bring | TurnButton::Confirm | TurnButton::Solve) {
            self.state.toast = Some("Its agent works again. Bring the work in once it is done.".into());
            self.state.refresh_banner(ui, &self.ids);
            return self.redraw_turns(ui, &sel.id);
        }
        let next = match (button, now) {
            (TurnButton::See(at, file), now) => {
                let turn = self.state.turns.of(&sel.id).find(|t| t.ended_at == at).cloned();
                if let Some(turn) = turn {
                    self.diff_panel.open(ui, DiffTarget { session_id: sel.id.clone(), checkout: turn.checkout.clone() });
                    self.diff_panel.show_turn(turn.trees);
                    if let Some(file) = file.and_then(|i| turn.files.get(i)) {
                        self.diff_panel.show_file(&turn.checkout.join(&file.path));
                    }
                }
                now
            }
            (TurnButton::SeeClash, now) => {
                self.diff_panel.open(ui, DiffTarget { session_id: sel.id.clone(), checkout: checkout.clone() });
                if let Some(LandState::Planned(Landing { clashes, .. })) = &now {
                    if let Some(file) = clashes.first() {
                        self.diff_panel.show_file(&checkout.join(file));
                    }
                }
                now
            }
            (TurnButton::Bring, _) => {
                let (session, store) = (sel.id.clone(), newest.trees.store.clone());
                self.turn_watch.ask(move || TurnNews::Planned(session, plan_landing(&checkout, &store)));
                Some(LandState::Looking)
            }
            (TurnButton::Confirm, Some(LandState::Planned(plan))) if plan.is_ready() => {
                let (session, store, title) = (sel.id.clone(), newest.trees.store.clone(), sel.display_title());
                self.turn_watch.ask(move || TurnNews::Brought(session, land(&checkout, &store, &title)));
                Some(LandState::Bringing(plan))
            }
            (TurnButton::Solve, Some(LandState::Planned(plan))) => {
                self.send_to(ui, &sel, ask_to_solve(&plan));
                None
            }
            (TurnButton::Confirm | TurnButton::Solve | TurnButton::NotNow, _) => None,
        };
        self.state.bringing = next.map(|state| (sel.id.clone(), state));
        self.redraw_turns(ui, &sel.id);
    }
}

fn ask_to_solve(plan: &Landing) -> String {
    let (into, files) = (&plan.into, plan.clashes.join(", "));
    format!("Merge `{into}` into this branch and solve what clashes in {files}: keep what both sides meant. Then run the tests of what you touched. Do not change `{into}` itself.")
}
