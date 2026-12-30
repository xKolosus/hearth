use chrono::{DateTime, Duration, Utc};
use hearth_core::{areas_overlap, ActiveClaim, Provider, Session, SessionStatus, Snapshot};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Board,
    Anthropic,
    Google,
    Loot,
    Claims,
}

impl Tab {
    pub const ALL: [Tab; 5] = [Tab::Board, Tab::Anthropic, Tab::Google, Tab::Loot, Tab::Claims];
    pub fn idx(self) -> usize {
        Self::ALL.iter().position(|t| *t == self).unwrap_or(0)
    }
}

/// Urgency score for triage ordering: Error > Waiting > ToolUse > Answering > Idle.
pub fn session_urgency(status: &SessionStatus) -> u8 {
    match status {
        SessionStatus::Error(_) => 4,
        SessionStatus::Waiting => 3,
        SessionStatus::ToolUse(_) => 2,
        SessionStatus::Answering => 1,
        SessionStatus::Idle => 0,
    }
}

/// An error older than this is history: nobody is going to act on it.
const ERROR_SHOWN_HOURS: i64 = 24;

/// Whether an error is too old to be shown as something to do.
fn is_old_error(s: &Session, now: DateTime<Utc>) -> bool {
    matches!(s.status, SessionStatus::Error(_)) && now - s.updated_at > Duration::hours(ERROR_SHOWN_HOURS)
}

/// Whether a session is stuck until a person looks: it waits for an answer, or failed in the last day. One that works
/// needs nobody.
pub fn waits_for_person(s: &Session, now: DateTime<Utc>) -> bool {
    matches!(s.status, SessionStatus::Waiting | SessionStatus::Error(_)) && !is_old_error(s, now)
}

/// True for any session needing human or agent attention (not Idle).
pub fn needs_attention(status: &SessionStatus) -> bool {
    session_urgency(status) > 0
}

/// Detect overlapping territory claims on the same repository.
pub fn active_claim_overlaps(claims: &[ActiveClaim]) -> Vec<(&ActiveClaim, &ActiveClaim)> {
    let mut overlaps = Vec::new();
    for i in 0..claims.len() {
        for j in (i + 1)..claims.len() {
            let a = &claims[i];
            let b = &claims[j];
            if a.repo.eq_ignore_ascii_case(&b.repo) && areas_overlap(&a.area, &b.area) {
                overlaps.push((a, b));
            }
        }
    }
    overlaps
}

/// Pure TUI view-model separated from terminal rendering and OS event I/O.
pub struct TuiState {
    pub snap: Snapshot,
    pub tab: Tab,
    pub repo_idx: usize, // 0 = All
    pub session_idx: usize,
    pub composing: bool,
    pub composer: String,
    pub target: usize, // 0=Reply, 1=Claude, 2=Antigravity, 3=Nano Banana
    pub status_line: String,
    pub busy: bool,
    /// Focus mode hides the left Repos rail to give Dossier + Composer generous reading width.
    pub focus_mode: bool,
    /// In Board mode, shows/hides the Dossier pane; in Focus mode, shows/hides the compact session switcher.
    pub show_dossier: bool,
    /// True while actively typing into the `/` live search filter.
    pub search_active: bool,
    /// Live search query filtering visible sessions across repo, model, title, last_message, and id.
    pub search_query: String,
    /// When true, only sessions needing attention (Answering, ToolUse, Waiting, Error) are shown.
    pub active_only: bool,
    /// When true, renders the centered Help / Keybind Palette modal overlay.
    pub show_help: bool,
    /// `h` was pressed once: the next `h` hands the session off, any other key cancels.
    pub handoff_armed: bool,
}

impl TuiState {
    pub fn new(snap: Snapshot) -> Self {
        Self {
            snap,
            tab: Tab::Board,
            repo_idx: 0,
            session_idx: 0,
            composing: false,
            composer: String::new(),
            target: 0,
            status_line: "Ready · [i] compose · [/] search · [!] triage · [f] focus · [?] help · [q] quit".into(),
            busy: false,
            focus_mode: false,
            show_dossier: true,
            search_active: false,
            search_query: String::new(),
            handoff_armed: false,
            active_only: false,
            show_help: false,
        }
    }

    pub fn selected_repo(&self) -> Option<&str> {
        if self.repo_idx == 0 {
            None
        } else {
            self.snap.repos.get(self.repo_idx - 1).map(|r| r.name.as_str())
        }
    }

    pub fn active_repo_name(&self) -> String {
        if let Some(r) = self.selected_repo() {
            r.to_string()
        } else if let Some(s) = self.selected_session() {
            s.repo_name.clone()
        } else {
            "general".to_string()
        }
    }

    pub fn target_provider(&self) -> Provider {
        match self.target {
            1 => Provider::Anthropic,
            2 | 3 => Provider::Google,
            _ => self
                .selected_session()
                .map(|s| s.provider)
                .unwrap_or(Provider::Google),
        }
    }

    pub fn visible_sessions(&self) -> Vec<&Session> {
        let repo = self.selected_repo();
        let needle = self.search_query.trim().to_lowercase();
        self.snap
            .sessions
            .iter()
            .filter(|s| {
                if let Some(r) = repo {
                    if s.repo_name != r {
                        return false;
                    }
                }
                match self.tab {
                    Tab::Anthropic if s.provider != Provider::Anthropic => return false,
                    Tab::Google if s.provider != Provider::Google => return false,
                    _ => {}
                }
                if self.active_only && !needs_attention(&s.status) {
                    return false;
                }
                if !needle.is_empty() {
                    let matched = s.repo_name.to_lowercase().contains(&needle)
                        || s.model.to_lowercase().contains(&needle)
                        || s.title.to_lowercase().contains(&needle)
                        || s.last_message.to_lowercase().contains(&needle)
                        || s.id.to_lowercase().contains(&needle);
                    if !matched {
                        return false;
                    }
                }
                true
            })
            .collect()
    }

    pub fn selected_session(&self) -> Option<&Session> {
        let vis = self.visible_sessions();
        vis.get(self.session_idx).copied().or_else(|| vis.first().copied())
    }

    pub fn clamp_selection(&mut self) {
        let vis_len = self.visible_sessions().len();
        if vis_len == 0 {
            self.session_idx = 0;
        } else if self.session_idx >= vis_len {
            self.session_idx = vis_len - 1;
        }
    }

    /// Jump directly to the highest-urgency session (Error > Waiting > ToolUse > Answering),
    /// clearing blocking filters if needed. An error of days ago is passed over. Falls back to Claims tab if only claim overlaps exist.
    pub fn jump_to_urgent(&mut self) -> bool {
        let now = Utc::now();
        let best = self
            .snap
            .sessions
            .iter()
            .filter(|s| needs_attention(&s.status) && !is_old_error(s, now))
            .max_by(|a, b| {
                session_urgency(&a.status)
                    .cmp(&session_urgency(&b.status))
                    .then_with(|| a.updated_at.cmp(&b.updated_at))
            });

        if let Some(target) = best {
            let target_id = target.id.clone();
            let target_provider = target.provider;
            let target_repo = target.repo_name.clone();
            let badge = target.status.badge();
            let prov_tag = target.provider.short_tag();
            let short_id = target.short_id().to_string();

            if matches!(self.tab, Tab::Loot | Tab::Claims)
                || (self.tab == Tab::Anthropic && target_provider != Provider::Anthropic)
                || (self.tab == Tab::Google && target_provider != Provider::Google)
            {
                self.tab = Tab::Board;
            }
            if self.selected_repo().is_some_and(|r| r != target_repo) {
                self.repo_idx = 0;
            }
            if !self.search_query.is_empty()
                && !self.visible_sessions().iter().any(|s| s.id == target_id)
            {
                self.search_query.clear();
                self.search_active = false;
            }
            if let Some(pos) = self.visible_sessions().iter().position(|s| s.id == target_id) {
                self.session_idx = pos;
            } else {
                self.session_idx = 0;
            }
            self.status_line =
                format!("Triage -> {prov_tag} [{badge}] {target_repo} ({short_id})");
            return true;
        }

        let overlap_count = active_claim_overlaps(&self.snap.claims).len();
        if overlap_count > 0 {
            self.tab = Tab::Claims;
            self.status_line = format!(
                "Triage -> {overlap_count} claim overlap(s) detected — review Claims tab"
            );
            return true;
        }

        self.status_line = "Triage: all sessions idle & no claim overlaps".into();
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hearth_core::{HearthEngine, QuotaInfo, SnapshotStats};

    fn empty_snapshot() -> Snapshot {
        Snapshot {
            sessions: Vec::new(),
            repos: Vec::new(),
            gallery: Vec::new(),
            claims: Vec::new(),
            build_lock: None,
            google_quota: QuotaInfo::default(),
            stats: SnapshotStats::default(),
        }
    }

    #[test]
    fn tab_indices_match_all_order() {
        assert_eq!(Tab::ALL.len(), 5);
        for (expected, tab) in Tab::ALL.iter().enumerate() {
            assert_eq!(tab.idx(), expected);
        }
        assert_eq!(Tab::Board.idx(), 0);
        assert_eq!(Tab::Anthropic.idx(), 1);
        assert_eq!(Tab::Google.idx(), 2);
        assert_eq!(Tab::Loot.idx(), 3);
        assert_eq!(Tab::Claims.idx(), 4);
    }

    #[test]
    fn new_state_initializes_defaults_cleanly() {
        let st = TuiState::new(HearthEngine::demo_snapshot(Vec::new()));
        assert_eq!(st.tab, Tab::Board);
        assert_eq!(st.repo_idx, 0);
        assert_eq!(st.session_idx, 0);
        assert!(!st.composing);
        assert!(st.composer.is_empty());
        assert_eq!(st.target, 0);
        assert!(!st.busy);
        assert!(st.status_line.contains("Ready"));
        assert_eq!(st.selected_repo(), None);
    }

    #[test]
    fn filter_by_repo_and_provider_tabs() {
        let mut st = TuiState::new(HearthEngine::demo_snapshot(Vec::new()));

        // All repos + Board shows all 4 sessions (2 Anthropic, 2 Google)
        assert_eq!(st.visible_sessions().len(), 4);

        st.tab = Tab::Anthropic;
        let anth = st.visible_sessions();
        assert_eq!(anth.len(), 2);
        assert!(anth.iter().all(|s| s.provider == Provider::Anthropic));

        st.tab = Tab::Google;
        let goog = st.visible_sessions();
        assert_eq!(goog.len(), 2);
        assert!(goog.iter().all(|s| s.provider == Provider::Google));

        // Non-provider tabs (Loot, Claims) still return all sessions for the selected repo
        st.tab = Tab::Claims;
        assert_eq!(st.visible_sessions().len(), 4);

        // Select repo index 1 ("harbour": 1 Anthropic + 1 Google)
        st.repo_idx = 1;
        assert_eq!(st.selected_repo(), Some("harbour"));
        st.tab = Tab::Board;
        assert_eq!(st.visible_sessions().len(), 2);

        st.tab = Tab::Anthropic;
        assert_eq!(st.visible_sessions().len(), 1);
        assert_eq!(st.visible_sessions()[0].repo_name, "harbour");
        assert_eq!(st.visible_sessions()[0].provider, Provider::Anthropic);

        st.tab = Tab::Google;
        assert_eq!(st.visible_sessions().len(), 1);
        assert_eq!(st.visible_sessions()[0].provider, Provider::Google);

        // Select repo index 3 ("meadow": 0 Anthropic + 1 Google)
        st.repo_idx = 3;
        assert_eq!(st.selected_repo(), Some("meadow"));
        st.tab = Tab::Anthropic;
        assert!(st.visible_sessions().is_empty());
        st.tab = Tab::Google;
        assert_eq!(st.visible_sessions().len(), 1);

        // Select repo index 4 ("orchard": 0 sessions) and out-of-range repo_idx
        st.repo_idx = 4;
        assert_eq!(st.selected_repo(), Some("orchard"));
        st.tab = Tab::Board;
        assert!(st.visible_sessions().is_empty());

        st.repo_idx = 99;
        assert_eq!(st.selected_repo(), None);
    }

    #[test]
    fn selected_session_handles_empty_in_bounds_and_out_of_bounds() {
        let empty = TuiState::new(empty_snapshot());
        assert!(empty.selected_session().is_none());

        let mut st = TuiState::new(HearthEngine::demo_snapshot(Vec::new()));
        st.session_idx = 1;
        assert_eq!(
            st.selected_session().map(|s| s.id.as_str()),
            Some("b5bd2028-harbour-agy")
        );

        // Out-of-bounds index falls back to first visible session
        st.session_idx = 99;
        assert_eq!(
            st.selected_session().map(|s| s.id.as_str()),
            Some("e9d04e41-harbour-claude")
        );
    }

    #[test]
    fn clamp_selection_clamps_to_last_and_resets_when_empty() {
        let mut st = TuiState::new(HearthEngine::demo_snapshot(Vec::new()));
        st.session_idx = 10;
        st.clamp_selection();
        assert_eq!(st.session_idx, 3);

        // Shrink snapshot to 2 sessions
        st.snap.sessions.truncate(2);
        st.clamp_selection();
        assert_eq!(st.session_idx, 1);

        // Empty snapshot resets index to 0
        st.snap.sessions.clear();
        st.clamp_selection();
        assert_eq!(st.session_idx, 0);
    }

    #[test]
    fn search_query_and_active_only_filter_visible_sessions() {
        let mut st = TuiState::new(HearthEngine::demo_snapshot(Vec::new()));
        // Make one session explicitly Idle and another Error to cover all states
        st.snap.sessions[2].status = SessionStatus::Idle;
        st.snap.sessions[3].status = SessionStatus::Error("timeout".into());

        // Search matches repo, model, title, last_message, and id (case-insensitive)
        st.search_query = "HARBOUR".into();
        assert_eq!(st.visible_sessions().len(), 2);

        st.search_query = "b5bd2028".into(); // id match
        assert_eq!(st.visible_sessions().len(), 1);
        assert_eq!(st.visible_sessions()[0].id, "b5bd2028-harbour-agy");

        st.search_query = "cobblestone".into(); // last_message match
        assert_eq!(st.visible_sessions().len(), 1);
        assert_eq!(st.visible_sessions()[0].id, "b5bd2028-harbour-agy");

        st.search_query.clear();
        st.active_only = true;
        // Idle session excluded; Error/Waiting/ToolUse/Answering kept
        assert!(st
            .visible_sessions()
            .iter()
            .all(|s| needs_attention(&s.status)));
        assert!(!st
            .visible_sessions()
            .iter()
            .any(|s| matches!(s.status, SessionStatus::Idle)));
    }

    #[test]
    fn only_a_waiting_or_newly_failed_session_waits_for_a_person() {
        let now = Utc::now();
        let mut s = HearthEngine::demo_snapshot(Vec::new()).sessions[0].clone();
        let mut waits = |status: SessionStatus, days: i64| {
            s.status = status;
            s.updated_at = now - Duration::days(days);
            waits_for_person(&s, now)
        };
        assert!(waits(SessionStatus::Waiting, 0) && waits(SessionStatus::Waiting, 3));
        assert!(waits(SessionStatus::Error("no".into()), 0) && !waits(SessionStatus::Error("no".into()), 3));
        assert!(!waits(SessionStatus::ToolUse("Edit".into()), 0) && !waits(SessionStatus::Answering, 0) && !waits(SessionStatus::Idle, 0));
    }

    #[test]
    fn jump_to_urgent_ranks_priority_clears_filters_and_falls_back_to_claims() {
        let mut st = TuiState::new(HearthEngine::demo_snapshot(Vec::new()));
        st.snap.sessions[0].status = SessionStatus::Answering;
        st.snap.sessions[1].status = SessionStatus::ToolUse("Edit".into());
        st.snap.sessions[2].status = SessionStatus::Waiting;
        st.snap.sessions[3].status = SessionStatus::Error("build failed".into());

        // Block visibility with repo filter, wrong provider tab, and non-matching search
        st.tab = Tab::Anthropic;
        st.repo_idx = 1;
        st.search_query = "no-match-xyz".into();

        // Should jump to Error (highest urgency), clearing blocking filters
        assert!(st.jump_to_urgent());
        assert_eq!(st.tab, Tab::Board);
        assert_eq!(st.repo_idx, 0);
        assert!(st.search_query.is_empty());
        assert_eq!(
            st.selected_session().map(|s| s.id.as_str()),
            Some(st.snap.sessions[3].id.as_str())
        );
        assert!(st.status_line.contains("ERROR"));

        // An error of days ago is history: the one that waits comes first.
        let failed_at = st.snap.sessions[3].updated_at;
        st.snap.sessions[3].updated_at = Utc::now() - Duration::days(3);
        assert!(st.jump_to_urgent());
        assert!(st.status_line.contains("WAITING"), "{}", st.status_line);
        st.snap.sessions[3].updated_at = failed_at;

        // Without Error, Waiting beats ToolUse and Answering
        st.snap.sessions[3].status = SessionStatus::Idle;
        assert!(st.jump_to_urgent());
        assert_eq!(
            st.selected_session().map(|s| s.id.as_str()),
            Some(st.snap.sessions[2].id.as_str())
        );
        assert!(st.status_line.contains("WAITING"));

        // When all sessions are Idle but overlapping claims exist, switch to Claims tab
        for s in &mut st.snap.sessions {
            s.status = SessionStatus::Idle;
        }
        let now = chrono::Utc::now();
        st.snap.claims = vec![
            ActiveClaim {
                repo: "harbour".into(),
                area: "crates/world".into(),
                provider: Provider::Anthropic,
                purpose: "wind".into(),
                claimed_at: now,
            },
            ActiveClaim {
                repo: "harbour".into(),
                area: "crates/world/trees.rs".into(),
                provider: Provider::Google,
                purpose: "trees".into(),
                claimed_at: now,
            },
        ];
        st.tab = Tab::Board;
        assert!(st.jump_to_urgent());
        assert_eq!(st.tab, Tab::Claims);
        assert!(st.status_line.contains("claim overlap"));

        // When all idle and no overlaps, returns false cleanly
        st.snap.claims.clear();
        assert!(!st.jump_to_urgent());
        assert!(st.status_line.contains("all sessions idle"));
    }
}
