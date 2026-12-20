//! A session's pull request as the desktop shows it: "#123 open" with a dot for its checks, in the session header
//! and as a small chip on its sidebar row. The badges are plain data ([`PrBadges`]) kept on the UI state, so the
//! sidebar's change check sees them the way it sees the RUN badge; [`PrWatch`](crate::pr_watch::PrWatch) fills
//! them in.

use crate::theme::{TEXT_SECONDARY, TEXT_HEADER};
use crate::theme::{fonts, Palette};
use hearth_core::git::{BranchPr, ChecksState, PrState};
use hearth_core::SessionRecord;
use hyperpane::canvas::Color;
use hyperpane::widgets::{Align, Id, Label, Style, Ui};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// One pull request, as its badge needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrBadge {
    pub number: u64,
    pub title: String,
    pub state: PrState,
    pub checks: ChecksState,
}

impl PrBadge {
    pub fn of(pr: &BranchPr) -> PrBadge {
        PrBadge { number: pr.number, title: pr.title.clone(), state: pr.state, checks: pr.checks }
    }

    /// The header's text: "#123 open".
    pub fn text(&self) -> String {
        format!("#{} {}", self.number, state_word(self.state))
    }

    /// The sidebar chip's text: "#123" (its colour says the state).
    pub fn chip_text(&self) -> String {
        format!("#{}", self.number)
    }

    /// What a screen reader says: "Pull request #123, open, checks failing: Fix the paste".
    pub fn describe(&self) -> String {
        let checks = checks_word(self.checks).map(|w| format!(", checks {w}")).unwrap_or_default();
        format!("Pull request #{}, {}{checks}: {}", self.number, state_word(self.state), self.title)
    }

    /// What the sidebar's change check hashes (the core's enums are not `Hash`).
    pub fn signature(&self) -> (u64, &'static str, Option<&'static str>) {
        (self.number, state_word(self.state), checks_word(self.checks))
    }
}

pub fn state_word(state: PrState) -> &'static str {
    match state {
        PrState::Open => "open",
        PrState::Draft => "draft",
        PrState::Merged => "merged",
        PrState::Closed => "closed",
    }
}

/// `None` when the pull request has no checks: then no dot is drawn.
pub fn checks_word(checks: ChecksState) -> Option<&'static str> {
    match checks {
        ChecksState::None => None,
        ChecksState::Pending => Some("pending"),
        ChecksState::Passing => Some("passing"),
        ChecksState::Failing => Some("failing"),
    }
}

/// A state's ink and pill fill, from the theme's tokens: open green, draft quiet, merged blue, closed red.
pub fn state_colors(state: PrState, p: &Palette) -> (Color, Color) {
    match state {
        PrState::Open => (p.green, p.green_bg),
        PrState::Draft => (p.muted, p.idle_bg),
        PrState::Merged => (p.google, p.google_soft),
        PrState::Closed => (p.red, p.red_bg),
    }
}

/// The checks dot: failing red, pending amber, passing green, none hidden.
pub fn checks_color(checks: ChecksState, p: &Palette) -> Option<Color> {
    match checks {
        ChecksState::None => None,
        ChecksState::Pending => Some(p.amber),
        ChecksState::Passing => Some(p.green),
        ChecksState::Failing => Some(p.red),
    }
}

/// Every known pull request, by checkout.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrBadges(HashMap<PathBuf, PrBadge>);

impl PrBadges {
    pub fn from_prs<'a>(prs: impl IntoIterator<Item = (&'a PathBuf, &'a BranchPr)>) -> PrBadges {
        PrBadges(prs.into_iter().map(|(checkout, pr)| (checkout.clone(), PrBadge::of(pr))).collect())
    }

    pub fn for_checkout(&self, checkout: &Path) -> Option<&PrBadge> {
        self.0.get(checkout)
    }

    /// The badge of a session: its folder's pull request.
    pub fn for_session(&self, session: &SessionRecord) -> Option<&PrBadge> {
        self.for_checkout(session.cwd.as_deref()?)
    }
}

/// The header's badge: made once, hidden while the selected session has no pull request.
#[derive(Debug, Clone, Copy)]
pub struct PrHeader {
    pub pill: Id,
    pub dot: Id,
    pub text: Id,
}

pub fn build_header(ui: &mut Ui, parent: Id, p: &Palette) -> PrHeader {
    let f = fonts();
    let pill = ui.row(
        parent,
        Style::new().pad(7.0, 2.0, 7.0, 2.0).gap(5.0).radius(2.0).cross(Align::Center).fill(p.idle_bg),
    );
    let dot = ui.column(pill, Style::new().size(6.0, 6.0).radius(3.0).fill(p.muted));
    let text = ui.text(pill, Label::new("", f.tab_med, TEXT_SECONDARY, p.muted), Style::new());
    ui.set_visible(pill, false);
    PrHeader { pill, dot, text }
}

/// Shows `badge` in the header, or hides it.
pub fn show_header(ui: &mut Ui, header: &PrHeader, badge: Option<&PrBadge>, p: &Palette) {
    let Some(badge) = badge else {
        ui.set_visible(header.pill, false);
        return;
    };
    let (ink, fill) = state_colors(badge.state, p);
    ui.set_text(header.text, &badge.text());
    ui.set_color(header.text, ink);
    ui.set_fill(header.pill, Some(fill));
    match checks_color(badge.checks, p) {
        Some(dot) => {
            ui.set_fill(header.dot, Some(dot));
            ui.set_visible(header.dot, true);
        }
        None => ui.set_visible(header.dot, false),
    }
    ui.set_name(header.pill, &badge.describe());
    ui.set_visible(header.pill, true);
}

/// Adds the sidebar row's chip: "#123" in its state's colours, after its checks dot.
pub fn add_chip(ui: &mut Ui, parent: Id, badge: &PrBadge, p: &Palette) -> Id {
    let f = fonts();
    let (ink, fill) = state_colors(badge.state, p);
    let chip =
        ui.row(parent, Style::new().pad(4.0, 1.0, 4.0, 1.0).gap(3.0).radius(2.0).cross(Align::Center).fill(fill));
    if let Some(dot) = checks_color(badge.checks, p) {
        ui.column(chip, Style::new().size(5.0, 5.0).radius(2.5).fill(dot));
    }
    ui.text(chip, Label::new(&badge.chip_text(), f.tab_bold, TEXT_HEADER, ink), Style::new());
    ui.set_name(chip, &badge.describe());
    chip
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{theme_for, DARK};
    use hyperpane::widgets::Kind;

    fn badge(state: PrState, checks: ChecksState) -> PrBadge {
        PrBadge { number: 123, title: "Fix the paste".into(), state, checks }
    }

    #[test]
    fn a_badge_reads_as_its_number_and_state() {
        let b = badge(PrState::Draft, ChecksState::Failing);
        assert_eq!(b.text(), "#123 draft");
        assert_eq!(b.chip_text(), "#123");
        assert_eq!(b.describe(), "Pull request #123, draft, checks failing: Fix the paste");
        assert_eq!(badge(PrState::Merged, ChecksState::None).describe(), "Pull request #123, merged: Fix the paste");
        assert_ne!(b.signature(), badge(PrState::Draft, ChecksState::Passing).signature());
    }

    #[test]
    fn colours_come_from_the_themes_tokens() {
        assert_eq!(state_colors(PrState::Open, &DARK), (DARK.green, DARK.green_bg));
        assert_eq!(state_colors(PrState::Closed, &DARK), (DARK.red, DARK.red_bg));
        assert_eq!(checks_color(ChecksState::Failing, &DARK), Some(DARK.red));
        assert_eq!(checks_color(ChecksState::Pending, &DARK), Some(DARK.amber));
        assert_eq!(checks_color(ChecksState::Passing, &DARK), Some(DARK.green));
        assert_eq!(checks_color(ChecksState::None, &DARK), None, "no checks, no dot");
    }

    #[test]
    fn a_session_finds_its_badge_by_its_folder() {
        let pr = BranchPr {
            number: 9,
            title: "t".into(),
            url: "u".into(),
            state: PrState::Open,
            checks: ChecksState::Pending,
        };
        let checkout = PathBuf::from("wt/fix");
        let badges = PrBadges::from_prs([(&checkout, &pr)]);
        assert_eq!(badges.for_checkout(Path::new("wt/fix")).map(|b| b.number), Some(9));
        assert!(badges.for_checkout(Path::new("elsewhere")).is_none());
    }

    #[test]
    fn the_header_shows_and_hides_the_badge() {
        let mut ui = Ui::new(theme_for(&DARK));
        let parent = ui.row(ui.root, Style::new());
        let header = build_header(&mut ui, parent, &DARK);
        assert!(!ui.nodes[header.pill].visible, "hidden until there is a pull request");

        show_header(&mut ui, &header, Some(&badge(PrState::Open, ChecksState::Failing)), &DARK);
        assert!(ui.nodes[header.pill].visible && ui.nodes[header.dot].visible);
        assert_eq!(ui.nodes[header.text].text(), "#123 open");
        assert_eq!(ui.nodes[header.dot].style.fill, Some(DARK.red));
        assert_eq!(ui.nodes[header.pill].style.fill, Some(DARK.green_bg));
        assert!(matches!(&ui.nodes[header.text].kind, Kind::Text(l) if l.color == DARK.green));

        show_header(&mut ui, &header, Some(&badge(PrState::Merged, ChecksState::None)), &DARK);
        assert!(!ui.nodes[header.dot].visible, "no checks, no dot");
        show_header(&mut ui, &header, None, &DARK);
        assert!(!ui.nodes[header.pill].visible);
    }

    /// Every text under `id`, depth first.
    fn texts_under(ui: &Ui, id: Id) -> Vec<String> {
        let mut out = vec![ui.nodes[id].text().to_string()];
        for &child in &ui.nodes[id].children {
            out.extend(texts_under(ui, child));
        }
        out
    }

    #[test]
    fn the_sidebar_row_and_the_header_show_the_sessions_pull_request() {
        use crate::pr_schedule::test_session;
        use crate::ui::{build, empty_snapshot, ViewMode};
        let mut snap = empty_snapshot();
        snap.all_sessions.push(test_session("s-1", Some("wt/fix"), Some("hearth/fix")));
        let (mut ui, mut ids, mut state) = build(snap);
        state.selected_session_id = Some("s-1".into());
        state.switch_view(&mut ui, &mut ids, ViewMode::Focus);
        assert_eq!(ids.thread_rows.len(), 1);
        assert!(!ui.nodes[ids.pr_header.pill].visible, "no pull request known yet");

        let pr = BranchPr {
            number: 42,
            title: "Fix".into(),
            url: "u".into(),
            state: PrState::Open,
            checks: ChecksState::Failing,
        };
        state.pr_badges = PrBadges::from_prs([(&PathBuf::from("wt/fix"), &pr)]);
        // The sidebar's change check sees the new badge and rebuilds the row with its chip.
        state.refresh_sidebar_threads(&mut ui, &mut ids);
        let card = ids.thread_rows[0].0;
        assert!(texts_under(&ui, card).iter().any(|t| t == "#42"));
        state.refresh_inspector(&mut ui, &mut ids);
        assert!(ui.nodes[ids.pr_header.pill].visible);
        assert_eq!(ui.nodes[ids.pr_header.text].text(), "#42 open");
        assert_eq!(ui.nodes[ids.pr_header.dot].style.fill, Some(DARK.red));
    }

    #[test]
    fn the_sidebar_chip_has_a_dot_only_with_checks() {
        let mut ui = Ui::new(theme_for(&DARK));
        let row = ui.row(ui.root, Style::new());
        let chip = add_chip(&mut ui, row, &badge(PrState::Open, ChecksState::Pending), &DARK);
        assert_eq!(ui.nodes[chip].children.len(), 2);
        assert_eq!(ui.nodes[ui.nodes[chip].children[1]].text(), "#123");
        let bare = add_chip(&mut ui, row, &badge(PrState::Closed, ChecksState::None), &DARK);
        assert_eq!(ui.nodes[bare].children.len(), 1);
        assert_eq!(ui.nodes[bare].style.fill, Some(DARK.red_bg));
    }
}
