//! The three parts of the sessions list: what needs the person, what works, and the rest in its projects. A session is
//! only ever in one of them, with the agents that work for it.

use super::row_state::RowState;
use super::sidebar::{agents_by_session, FOLD_NEEDS, FOLD_WORKING};
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Section {
    NeedsYou,
    Working,
}

impl Section {
    pub(super) const ALL: [Section; 2] = [Section::NeedsYou, Section::Working];

    pub(super) fn title(self) -> &'static str {
        match self {
            Section::NeedsYou => "Needs you",
            Section::Working => "Working",
        }
    }

    /// How many sessions it shows before a line that opens the rest, and that line's key.
    pub(super) fn fold(self) -> (usize, &'static str) {
        match self {
            Section::NeedsYou => (10, FOLD_NEEDS),
            Section::Working => (5, FOLD_WORKING),
        }
    }
}

/// After this long an answer nobody opened, or a question in a closed session, goes back to its project. It keeps its
/// mark there.
const WAITS_AT_MOST: chrono::Duration = chrono::Duration::days(2);

/// The sessions that stand above the projects, each with its agents behind it.
#[derive(Default)]
pub(super) struct Lifted<'a> {
    needs: Vec<Vec<&'a SessionRecord>>,
    works: Vec<Vec<&'a SessionRecord>>,
    /// Every one of them, agents too.
    pub(super) at: HashMap<&'a str, Section>,
    /// What waits for the person, in order, also while the list is held.
    pub(super) asking: Vec<String>,
}

impl<'a> Lifted<'a> {
    pub(super) fn of(&self, section: Section) -> &[Vec<&'a SessionRecord>] {
        match section {
            Section::NeedsYou => &self.needs,
            Section::Working => &self.works,
        }
    }
}

impl RelayUiState {
    /// The sessions with a job in the build queue, and whether it runs already.
    pub(super) fn jobs_by_session(&self) -> HashMap<String, bool> {
        let mut found = HashMap::new();
        for view in self.anvil_status.iter().flat_map(|st| &st.slots).filter(|v| super::jobs::is_live_job(&v.slot)) {
            if let Some(s) = self.job_session(&view.slot) {
                *found.entry(s.id.clone()).or_insert(false) |= view.slot.state == hearth_core::anvil::SlotState::Running;
            }
        }
        found
    }

    fn section_now(&self, tree: &[&SessionRecord], now: DateTime<Utc>) -> Option<Section> {
        let root = tree[0];
        let recent = |s: &SessionRecord| s.live.is_some() || self.runs.for_session(&s.id).is_some() || s.updated_at.is_some_and(|t| now - t < WAITS_AT_MOST);
        let asks = |s: &&SessionRecord| !s.is_subagent && self.row_state(s) == Some(RowState::Asks) && recent(s);
        let state = self.row_state(root);
        if tree.iter().any(|s| asks(s)) || (state == Some(RowState::Failed) && self.failed_unseen.contains(&root.id)) {
            return Some(Section::NeedsYou);
        }
        let agent_works = tree[1..].iter().any(|s| s.status.is_active() || self.runs.for_session(&s.id).is_some());
        match state {
            Some(RowState::Works(_) | RowState::Stopping | RowState::Job { .. }) => Some(Section::Working),
            _ if agent_works => Some(Section::Working),
            Some(RowState::New | RowState::Asked) if recent(root) => Some(Section::NeedsYou),
            _ => None,
        }
    }

    /// Takes what needs the person and what works out of `sessions`. While the pointer is on the list each stays where
    /// it was. `before`: the lines as they stand now.
    pub(super) fn lift<'a>(&'a self, sessions: &[&'a SessionRecord], before: &[(Id, Id, String)], now: DateTime<Utc>) -> Lifted<'a> {
        let agents = agents_by_session(sessions, &self.team.started);
        let under: HashSet<&str> = agents.values().flatten().map(|s| s.id.as_str()).collect();
        let mut found = Lifted::default();
        let mut waits: Vec<(u8, Option<DateTime<Utc>>, String)> = Vec::new();
        for root in sessions.iter().filter(|s| !under.contains(s.id.as_str())) {
            let mut tree = vec![*root];
            let mut seen: HashSet<&str> = HashSet::from([root.id.as_str()]);
            let mut i = 0;
            while i < tree.len() {
                let of = agents.get(tree[i].id.as_str()).map_or(&[][..], Vec::as_slice);
                tree.extend(of.iter().copied().filter(|a| seen.insert(a.id.as_str())));
                i += 1;
            }
            let section = self.section_now(&tree, now);
            if section == Some(Section::NeedsYou) {
                let who = tree.iter().find(|s| !s.is_subagent && self.row_state(s) == Some(RowState::Asks)).unwrap_or(root);
                waits.push((self.urgency(who), who.updated_at, who.id.clone()));
            }
            let held = self.list_held.as_ref().is_some_and(|ranks| ranks.contains_key(&root.id));
            let section = if held { self.sections.get(&root.id).copied() } else { section };
            let Some(section) = section else { continue };
            found.at.extend(tree.iter().map(|s| (s.id.as_str(), section)));
            match section {
                Section::NeedsYou => found.needs.push(tree),
                Section::Working => found.works.push(tree),
            }
        }
        waits.sort();
        found.asking = waits.into_iter().map(|w| w.2).collect();
        // What blocks an agent first, then what has waited longest.
        let line: HashMap<&str, usize> = before.iter().enumerate().map(|(i, r)| (r.2.as_str(), i)).collect();
        let rank: HashMap<&str, usize> = found.asking.iter().enumerate().map(|(i, id)| (id.as_str(), i)).collect();
        let place = |tree: &Vec<&SessionRecord>| {
            let was = self.list_held.as_ref().and_then(|_| line.get(tree[0].id.as_str()).copied()).unwrap_or(usize::MAX);
            (was, tree.iter().filter_map(|s| rank.get(s.id.as_str()).copied()).min().unwrap_or(usize::MAX))
        };
        let mut needs = std::mem::take(&mut found.needs);
        needs.sort_by_cached_key(place);
        found.needs = needs;
        found
    }

    fn urgency(&self, s: &SessionRecord) -> u8 {
        match self.row_state(s) {
            Some(RowState::Asks) => 0,
            Some(RowState::Failed) => 1,
            _ => 2,
        }
    }

    /// The next session that waits for the person and that the key has not opened in this round.
    pub(super) fn next_asking(&mut self) -> Option<String> {
        let asking = &self.asking;
        self.asked_round.retain(|id| asking.contains(id));
        let open = self.selected_session_id.as_deref();
        let next = |round: &[String]| asking.iter().find(|id| Some(id.as_str()) != open && !round.contains(id)).cloned();
        let found = next(&self.asked_round).or_else(|| {
            self.asked_round.clear();
            next(&[])
        });
        self.asked_round.extend(found.clone());
        found
    }
}

/// Whether an answer ends with a question to the person.
pub(crate) fn ends_asking(answer: &str) -> bool {
    let last = answer.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default();
    last.trim_end_matches(['*', '_', '`', '"', '\'', ')', '\u{201d}', '\u{bb}', ' ']).ends_with('?')
}
