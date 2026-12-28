//! The lead tree: a session with everything it runs, on any provider.
//!
//! A child hangs under its parent in one of two ways. Its own agent made it a subagent (`parent_session_id`, set by
//! the Claude and agy scanners), or a lead handed it work (a delegation link in hearth.db, such as a
//! `hearth msg --needs`). A native parent always wins over a delegation, so a subagent never moves to another lead.

use crate::model::{LiveStatus, Provider, SessionRecord};
use std::collections::{HashMap, HashSet};

/// How deep the tree is shown before the rest folds into a count.
pub const DEFAULT_MAX_DEPTH: usize = 3;

/// How a row came to hang under its parent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Via {
    /// The lead itself, at depth 0.
    Root,
    /// A subagent its own agent started.
    Native,
    /// A session on any provider that a lead handed work to.
    Delegated,
}

#[derive(Debug, Clone)]
pub struct TreeRow<'a> {
    pub session: &'a SessionRecord,
    pub depth: usize,
    /// The last child of its parent, for drawing `└` instead of `├`.
    pub is_last: bool,
    pub via: Via,
}

/// One provider's share of a team, for the cost cards above it. The lead is not one of its own agents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderTotal {
    pub provider: Provider,
    pub agents: usize,
    pub tokens: u64,
    pub running: usize,
}

#[derive(Debug, Clone, Default)]
pub struct LeadTree<'a> {
    /// The lead first, then each child under its parent: running ones first, then newest.
    pub rows: Vec<TreeRow<'a>>,
    /// Sessions in the tree below the depth cap: counted in `totals`, not listed in `rows`.
    pub hidden_deeper: usize,
    /// Per provider present, in `Provider::ALL` order, over everyone under the lead, hidden rows included.
    pub totals: Vec<ProviderTotal>,
}

impl LeadTree<'_> {
    /// Everyone under the lead, listed or not.
    pub fn descendants(&self) -> usize {
        self.rows.len().saturating_sub(1) + self.hidden_deeper
    }
}

/// Whether a session is working now: in a turn by its transcript, or busy by its agent's live registry.
pub fn is_running(s: &SessionRecord) -> bool {
    s.status.is_active() || s.live.as_ref().is_some_and(|l| l.status == LiveStatus::Busy)
}

/// The session `s` hangs under: its native parent, else the lead that delegated to it.
pub fn parent_of<'a>(s: &'a SessionRecord, delegated: &'a HashMap<String, String>) -> Option<(&'a str, Via)> {
    match s.parent_session_id.as_deref().filter(|p| *p != s.id) {
        Some(p) => Some((p, Via::Native)),
        None => delegated.get(&s.id).map(String::as_str).filter(|p| *p != s.id).map(|p| (p, Via::Delegated)),
    }
}

/// The tree under `root`, shown `max_depth` levels deep. `delegated` maps a child's id to the lead that handed it
/// work (the newest open link). Empty when `root` is not among `sessions`. A cycle in the links cannot loop: each
/// session appears once.
pub fn lead_tree<'a>(
    sessions: &'a [SessionRecord],
    delegated: &HashMap<String, String>,
    root: &str,
    max_depth: usize,
) -> LeadTree<'a> {
    let Some(lead) = sessions.iter().find(|s| s.id == root) else {
        return LeadTree::default();
    };
    let by_id: HashMap<&str, &'a SessionRecord> = sessions.iter().map(|s| (s.id.as_str(), s)).collect();
    let mut children: HashMap<&'a str, Vec<(&'a SessionRecord, Via)>> = HashMap::new();
    for s in sessions {
        if let Some((parent, via)) = parent_of(s, delegated) {
            if let Some(p) = by_id.get(parent) {
                children.entry(p.id.as_str()).or_default().push((s, via));
            }
        }
    }
    for list in children.values_mut() {
        list.sort_by(|(a, _), (b, _)| {
            is_running(b)
                .cmp(&is_running(a))
                .then_with(|| b.updated_at.cmp(&a.updated_at))
                .then_with(|| a.id.cmp(&b.id))
        });
    }

    let mut walk = Walk { children: &children, max_depth, seen: HashSet::from([lead.id.as_str()]), in_tree: Vec::new(), tree: LeadTree::default() };
    walk.tree.rows.push(TreeRow { session: lead, depth: 0, is_last: true, via: Via::Root });
    walk.under(lead.id.as_str(), 1);

    let Walk { in_tree, mut tree, .. } = walk;
    for p in Provider::all_and(in_tree.iter().map(|s| s.provider)) {
        let mine: Vec<&SessionRecord> = in_tree.iter().copied().filter(|s| s.provider == p).collect();
        if !mine.is_empty() {
            tree.totals.push(ProviderTotal {
                provider: p,
                agents: mine.len(),
                tokens: mine.iter().map(|s| s.tokens.total()).sum(),
                running: mine.iter().filter(|s| is_running(s)).count(),
            });
        }
    }
    tree
}

struct Walk<'a, 'c> {
    children: &'c HashMap<&'a str, Vec<(&'a SessionRecord, Via)>>,
    max_depth: usize,
    seen: HashSet<&'a str>,
    in_tree: Vec<&'a SessionRecord>,
    tree: LeadTree<'a>,
}

impl<'a> Walk<'a, '_> {
    fn under(&mut self, parent: &str, depth: usize) {
        let Some(list) = self.children.get(parent) else { return };
        let fresh: Vec<(&'a SessionRecord, Via)> =
            list.iter().copied().filter(|(s, _)| !self.seen.contains(s.id.as_str())).collect();
        let count = fresh.len();
        for (i, (s, via)) in fresh.into_iter().enumerate() {
            // A deeper branch may have reached it first through a cycle.
            if !self.seen.insert(s.id.as_str()) {
                continue;
            }
            self.in_tree.push(s);
            if depth > self.max_depth {
                self.tree.hidden_deeper += 1;
            } else {
                self.tree.rows.push(TreeRow { session: s, depth, is_last: i + 1 == count, via });
            }
            self.under(s.id.as_str(), depth + 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{LiveState, SessionStatus, TokenUsage};
    use chrono::{Duration, TimeZone, Utc};

    fn rec(id: &str, provider: Provider, hours_ago: i64, tokens: u64) -> SessionRecord {
        SessionRecord {
            id: id.into(),
            provider,
            model: String::new(),
            title: id.into(),
            repo: "hearth".into(),
            cwd: None,
            branch: None,
            status: SessionStatus::Idle,
            last_role: "assistant".into(),
            last_message: String::new(),
            recent_messages: Vec::new(),
            started_at: None,
            updated_at: Some(Utc.with_ymd_and_hms(2026, 12, 19, 21, 0, 0).unwrap() - Duration::hours(hours_ago)),
            last_turn_secs: None,
            active_secs: 0.0,
            turn_count: 1,
            tokens: TokenUsage { input: tokens, ..TokenUsage::default() },
            images: Vec::new(),
            source_path: None,
            is_subagent: false,
            pending_questions: Vec::new(),
            work: Default::default(),
            archived: false,
            pinned: false,
            notes: String::new(),
            parent_session_id: None,
            custom_title: None,
            live: None,
        }
    }

    fn child_of(mut r: SessionRecord, parent: &str) -> SessionRecord {
        r.parent_session_id = Some(parent.into());
        r.is_subagent = true;
        r
    }

    fn links(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs.iter().map(|(c, p)| (c.to_string(), p.to_string())).collect()
    }

    fn shape(tree: &LeadTree) -> Vec<(String, usize, Via)> {
        tree.rows.iter().map(|r| (r.session.id.clone(), r.depth, r.via)).collect()
    }

    /// Today's real shape: a Claude lead with Claude subagents, an agy session it handed work to with that session's
    /// own Helium subagents, a local probe, and an unrelated session.
    fn todays_tree() -> (Vec<SessionRecord>, HashMap<String, String>) {
        let mut sonnet = child_of(rec("sonnet", Provider::Anthropic, 0, 800), "lead");
        sonnet.status = SessionStatus::ToolUse("Bash".into());
        let sessions = vec![
            rec("lead", Provider::Anthropic, 0, 40_000),
            sonnet,
            child_of(rec("fable", Provider::Anthropic, 7, 1_200), "lead"),
            rec("neon", Provider::Google, 1, 234_000),
            child_of(rec("helium-usage", Provider::Google, 3, 3_900), "neon"),
            child_of(rec("helium-probe", Provider::Google, 2, 1_700), "neon"),
            rec("probe", Provider::OpenCode, 5, 27),
            rec("stranger", Provider::Google, 0, 9_999),
        ];
        (sessions, links(&[("neon", "lead"), ("probe", "lead")]))
    }

    #[test]
    fn a_lead_shows_its_subagents_and_the_sessions_it_delegated_to_with_their_own_children() {
        let (sessions, delegated) = todays_tree();
        let tree = lead_tree(&sessions, &delegated, "lead", DEFAULT_MAX_DEPTH);
        assert_eq!(
            shape(&tree),
            vec![
                ("lead".into(), 0, Via::Root),
                ("sonnet".into(), 1, Via::Native),
                ("neon".into(), 1, Via::Delegated),
                ("helium-probe".into(), 2, Via::Native),
                ("helium-usage".into(), 2, Via::Native),
                ("probe".into(), 1, Via::Delegated),
                ("fable".into(), 1, Via::Native),
            ],
            "running first, then newest; children right under their parent; the stranger is not in it"
        );
        let lasts: Vec<&str> = tree.rows.iter().filter(|r| r.is_last).map(|r| r.session.id.as_str()).collect();
        assert_eq!(lasts, vec!["lead", "helium-usage", "fable"]);
        assert_eq!(tree.descendants(), 6);
    }

    #[test]
    fn totals_add_up_per_provider_over_everyone_under_the_lead() {
        let (sessions, delegated) = todays_tree();
        let tree = lead_tree(&sessions, &delegated, "lead", DEFAULT_MAX_DEPTH);
        assert_eq!(
            tree.totals,
            vec![
                ProviderTotal { provider: Provider::Google, agents: 3, tokens: 239_600, running: 0 },
                ProviderTotal { provider: Provider::Anthropic, agents: 2, tokens: 2_000, running: 1 },
                ProviderTotal { provider: Provider::OpenCode, agents: 1, tokens: 27, running: 0 },
            ]
        );
    }

    #[test]
    fn a_native_parent_beats_a_delegation_so_a_subagent_never_moves_to_another_lead() {
        let (sessions, mut delegated) = todays_tree();
        delegated.insert("helium-usage".into(), "lead".into());
        let tree = lead_tree(&sessions, &delegated, "lead", DEFAULT_MAX_DEPTH);
        let helium = tree.rows.iter().find(|r| r.session.id == "helium-usage").unwrap();
        assert_eq!((helium.depth, helium.via), (2, Via::Native), "still under neon");
    }

    #[test]
    fn rows_past_the_depth_cap_are_counted_not_listed() {
        let (sessions, delegated) = todays_tree();
        let tree = lead_tree(&sessions, &delegated, "lead", 1);
        assert!(tree.rows.iter().all(|r| r.depth <= 1));
        assert_eq!(tree.hidden_deeper, 2, "neon's two Helium children");
        assert_eq!(tree.descendants(), 6);
        assert_eq!(tree.totals.iter().map(|t| t.agents).sum::<usize>(), tree.descendants(), "hidden rows still count in the totals");
    }

    #[test]
    fn a_cycle_in_the_links_lists_each_session_once() {
        let sessions =
            vec![rec("a", Provider::Anthropic, 0, 1), rec("b", Provider::Google, 0, 1), rec("c", Provider::Google, 0, 1)];
        let delegated = links(&[("b", "a"), ("c", "b"), ("a", "c")]);
        let tree = lead_tree(&sessions, &delegated, "a", DEFAULT_MAX_DEPTH);
        assert_eq!(
            shape(&tree),
            vec![("a".into(), 0, Via::Root), ("b".into(), 1, Via::Delegated), ("c".into(), 2, Via::Delegated)]
        );
    }

    #[test]
    fn a_link_to_itself_or_to_an_unknown_parent_is_ignored_and_an_unknown_root_is_empty() {
        let sessions = vec![rec("a", Provider::Anthropic, 0, 1), rec("b", Provider::Google, 0, 1)];
        let delegated = links(&[("a", "a"), ("b", "gone")]);
        assert_eq!(lead_tree(&sessions, &delegated, "a", 3).rows.len(), 1);
        assert!(lead_tree(&sessions, &delegated, "nope", 3).rows.is_empty());
    }

    #[test]
    fn a_session_busy_by_its_live_registry_counts_as_running() {
        let mut s = rec("x", Provider::Anthropic, 0, 1);
        assert!(!is_running(&s));
        s.live = Some(LiveState { status: LiveStatus::Idle, since: None, name: None, asks: false });
        assert!(!is_running(&s));
        s.live = Some(LiveState { status: LiveStatus::Busy, since: None, name: None, asks: false });
        assert!(is_running(&s));
    }
}
