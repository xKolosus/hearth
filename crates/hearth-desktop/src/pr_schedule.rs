//! When to ask GitHub about a checkout's pull request, and what was last heard, as plain data. Asking costs a `gh`
//! process and a network round trip, so the rules are strict and tested here without a thread or `gh`: only
//! checkouts the window shows are wanted, each is asked at most once a minute, and a `gh` that cannot answer (not
//! installed, not logged in, offline) stops every question for ten minutes.

use hearth_core::git::BranchPr;
use hearth_core::SessionRecord;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How often a checkout on a `hearth/` branch is asked about again.
pub const RECHECK: Duration = Duration::from_secs(60);
/// How often a checkout found on another branch is looked at again: a checkout rarely changes branch.
pub const RECHECK_OTHER_BRANCH: Duration = Duration::from_secs(600);
/// How long nothing is asked after `gh` could not answer.
pub const GH_BACKOFF: Duration = Duration::from_secs(600);

/// What one look at a checkout found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Checked {
    /// Not on a `hearth/` branch (or not a git checkout at all): GitHub was not asked.
    OtherBranch,
    NoPr,
    Pr(BranchPr),
    /// `gh` itself could not answer; its message, kept for debugging only (it is never shown).
    GhUnavailable(String),
}

/// What is known of a checkout.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Known {
    OtherBranch,
    NoPr,
    Pr(BranchPr),
}

struct Entry {
    known: Option<Known>,
    asked_at: Instant,
}

impl Entry {
    fn recheck(&self) -> Duration {
        match self.known {
            Some(Known::OtherBranch) => RECHECK_OTHER_BRANCH,
            _ => RECHECK,
        }
    }
}

#[derive(Default)]
pub struct PrSchedule {
    entries: HashMap<PathBuf, Entry>,
    backoff_until: Option<Instant>,
}

impl PrSchedule {
    /// The checkouts among `wanted` to ask about now, each once.
    pub fn due(&self, wanted: &[PathBuf], now: Instant) -> Vec<PathBuf> {
        if self.backing_off(now) {
            return Vec::new();
        }
        let mut due: Vec<PathBuf> = Vec::new();
        for checkout in wanted {
            let is_due = match self.entries.get(checkout) {
                None => true,
                Some(entry) => now.saturating_duration_since(entry.asked_at) >= entry.recheck(),
            };
            if is_due && !due.contains(checkout) {
                due.push(checkout.clone());
            }
        }
        due
    }

    /// The checkouts were just asked about. Counted from the asking, not the answer, so a slow `gh` never makes
    /// two questions closer than a minute apart.
    pub fn asked(&mut self, checkouts: &[PathBuf], now: Instant) {
        for checkout in checkouts {
            self.entries
                .entry(checkout.clone())
                .and_modify(|entry| entry.asked_at = now)
                .or_insert(Entry { known: None, asked_at: now });
        }
    }

    /// Takes in an answer. True when the pull request shown for the checkout changed.
    pub fn answered(&mut self, checkout: &Path, checked: Checked, now: Instant) -> bool {
        let known = match checked {
            Checked::GhUnavailable(_) => {
                // Silently: no toast, and what was already shown stays (it was true minutes ago).
                self.backoff_until = Some(now + GH_BACKOFF);
                return false;
            }
            Checked::OtherBranch => Known::OtherBranch,
            Checked::NoPr => Known::NoPr,
            Checked::Pr(pr) => Known::Pr(pr),
        };
        let entry = self.entries.entry(checkout.to_path_buf()).or_insert(Entry { known: None, asked_at: now });
        let before = shown(&entry.known).cloned();
        entry.known = Some(known);
        before.as_ref() != shown(&entry.known)
    }

    pub fn backing_off(&self, now: Instant) -> bool {
        self.backoff_until.is_some_and(|until| now < until)
    }

    /// Every checkout's pull request, for the badges.
    pub fn prs(&self) -> impl Iterator<Item = (&PathBuf, &BranchPr)> {
        self.entries.iter().filter_map(|(checkout, entry)| shown(&entry.known).map(|pr| (checkout, pr)))
    }
}

fn shown(known: &Option<Known>) -> Option<&BranchPr> {
    match known {
        Some(Known::Pr(pr)) => Some(pr),
        _ => None,
    }
}

/// The checkouts to watch for `sessions` (the selected one and the sidebar's visible rows): each session's
/// folder, once. A session whose transcript names a branch that is not `own` (Hearth's) is skipped without running
/// anything; one that names none (agy's never do) is looked at, and the worker asks git which branch it is on.
pub fn checkouts_to_watch<'a>(sessions: impl IntoIterator<Item = &'a SessionRecord>, own: impl Fn(&str) -> bool) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for session in sessions {
        let may_be_hearth = session.branch.as_deref().is_none_or(|b| b.is_empty() || own(b));
        if let Some(cwd) = session.cwd.as_ref().filter(|_| may_be_hearth) {
            if !out.contains(cwd) {
                out.push(cwd.clone());
            }
        }
    }
    out
}

/// A session in `cwd` whose transcript names `branch`, updated just now (the sidebar hides old ones).
#[cfg(test)]
pub(crate) fn test_session(id: &str, cwd: Option<&str>, branch: Option<&str>) -> SessionRecord {
    use hearth_core::{Provider, SessionStatus, TokenUsage};
    SessionRecord {
        id: id.into(),
        provider: Provider::Anthropic,
        model: "claude".into(),
        title: format!("Session {id}"),
        custom_title: None,
        live: None,
        repo: "hearth".into(),
        cwd: cwd.map(PathBuf::from),
        branch: branch.map(str::to_string),
        status: SessionStatus::Idle,
        last_role: String::new(),
        last_message: String::new(),
        recent_messages: Vec::new(),
        started_at: None,
        updated_at: Some(chrono::Utc::now()),
        last_turn_secs: None,
        active_secs: 0.0,
        turn_count: 0,
        tokens: TokenUsage::default(),
        images: Vec::new(),
        source_path: None,
        is_subagent: false,
        pending_questions: Vec::new(),
        work: Default::default(),
        archived: false,
        pinned: false,
        notes: String::new(),
        parent_session_id: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hearth_core::git::{ChecksState, PrState};

    fn pr(number: u64, checks: ChecksState) -> BranchPr {
        BranchPr { number, title: "t".into(), url: "u".into(), state: PrState::Open, checks }
    }

    fn path(p: &str) -> PathBuf {
        PathBuf::from(p)
    }

    #[test]
    fn a_checkout_is_asked_at_most_once_a_minute() {
        let mut s = PrSchedule::default();
        let t0 = Instant::now();
        let wanted = [path("w/a"), path("w/b"), path("w/a")];
        assert_eq!(s.due(&wanted, t0), [path("w/a"), path("w/b")], "each once");
        s.asked(&[path("w/a"), path("w/b")], t0);
        assert!(s.due(&wanted, t0 + Duration::from_secs(59)).is_empty());
        // Asked but not answered yet still counts: no second gh while the first is out.
        assert_eq!(s.due(&wanted, t0 + RECHECK).len(), 2);
    }

    #[test]
    fn a_checkout_on_another_branch_is_looked_at_rarely() {
        let mut s = PrSchedule::default();
        let t0 = Instant::now();
        s.asked(&[path("main")], t0);
        assert!(!s.answered(Path::new("main"), Checked::OtherBranch, t0));
        assert!(s.due(&[path("main")], t0 + RECHECK).is_empty());
        assert_eq!(s.due(&[path("main")], t0 + RECHECK_OTHER_BRANCH), [path("main")]);
    }

    #[test]
    fn gh_that_cannot_answer_stops_every_question_for_ten_minutes() {
        let mut s = PrSchedule::default();
        let t0 = Instant::now();
        s.asked(&[path("w/a")], t0);
        assert!(s.answered(Path::new("w/a"), Checked::Pr(pr(7, ChecksState::Passing)), t0));
        let later = t0 + RECHECK;
        s.asked(&[path("w/a")], later);
        assert!(!s.answered(Path::new("w/a"), Checked::GhUnavailable("gh: not logged in".into()), later));
        assert!(s.backing_off(later));
        assert!(s.due(&[path("w/a"), path("w/new")], later + Duration::from_secs(599)).is_empty());
        assert_eq!(s.prs().count(), 1, "what was shown stays, and no error is shown");
        assert_eq!(s.due(&[path("w/new")], later + GH_BACKOFF), [path("w/new")]);
    }

    #[test]
    fn only_a_changed_pull_request_counts_as_a_change() {
        let mut s = PrSchedule::default();
        let t0 = Instant::now();
        let a = Path::new("w/a");
        assert!(!s.answered(a, Checked::NoPr, t0), "nothing shown before or after");
        assert!(s.answered(a, Checked::Pr(pr(7, ChecksState::Pending)), t0));
        assert!(!s.answered(a, Checked::Pr(pr(7, ChecksState::Pending)), t0), "the same again");
        assert!(s.answered(a, Checked::Pr(pr(7, ChecksState::Failing)), t0), "its checks changed");
        assert_eq!(s.prs().next().map(|(c, p)| (c.clone(), p.number)), Some((path("w/a"), 7)));
        assert!(s.answered(a, Checked::NoPr, t0), "the badge goes");
        assert_eq!(s.prs().count(), 0);
    }

    #[test]
    fn only_sessions_that_may_be_on_hearth_branches_are_watched() {
        let sessions = [
            test_session("1", Some("wt/fix"), Some("hearth/fix")),
            test_session("2", Some("repo"), Some("main")),
            test_session("3", Some("agy"), None),
            test_session("4", None, Some("hearth/x")),
            test_session("5", Some("wt/fix"), Some("hearth/fix")),
            test_session("6", Some("wt/team"), Some("team/fix")),
        ];
        let own = |b: &str| hearth_core::HearthConfig::default().is_own_branch(b);
        assert_eq!(checkouts_to_watch(&sessions, own), [path("wt/fix"), path("agy")]);
        // New branches start with something else now, and the ones made before still count.
        let cfg = hearth_core::HearthConfig { branch_prefix: "team/".into(), ..Default::default() };
        assert_eq!(checkouts_to_watch(&sessions, |b| cfg.is_own_branch(b)), [path("wt/fix"), path("agy"), path("wt/team")]);
    }
}
