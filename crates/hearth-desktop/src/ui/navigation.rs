#[allow(unused_imports)]
use super::focus_feed::{feed_measure, set_feed_margins};
use super::*;

/// Resolves a git worktree path back to its main repository folder so starting a new session from a worktree
/// never turns a worktree slug (like `env2-a6ec60`) into a standalone project. Keeps `dir` as given when it is
/// already the main folder (preserving Windows 8.3 short paths in tests).
fn main_project_folder(dir: &Path) -> PathBuf {
    let Some(main) = hearth_core::repo::main_folder(dir) else {
        return dir.to_path_buf();
    };
    let canon = hearth_core::path_key::canonical_path(dir);
    if hearth_core::path_key::path_parts(&main) == hearth_core::path_key::path_parts(&canon) {
        return dir.to_path_buf();
    }
    main
}

/// The project name of a session that has none.
const NO_PROJECT: &str = "general";

/// Adds those of `more` that are not in `sessions`.
fn add_missing(sessions: &mut Vec<SessionRecord>, mut more: Vec<SessionRecord>) {
    let here: HashSet<&str> = sessions.iter().map(|s| s.id.as_str()).collect();
    more.retain(|s| !here.contains(s.id.as_str()));
    sessions.append(&mut more);
}

impl RelayUiState {
    pub fn selected_session(&self) -> Option<&SessionRecord> {
        let id = self.selected_session_id.as_deref()?;
        self.snapshot.find_session(id)
    }

    /// The run the Focus view shows, and Stop ends, for the selected session.
    pub fn shown_run(&self) -> Option<&ActiveRun> {
        self.runs.shown_for(self.selected_session_id.as_deref())
    }

    /// The run whose message the transcript of `session` may not hold yet; with none, the one that is starting a session.
    pub(super) fn landing(&self, session: Option<&str>) -> Option<&ActiveRun> {
        let run = match session {
            Some(id) => self.runs.for_session(id).or(self.landed.get(id)),
            None => self.shown_run().or(self.selected_session_id.as_ref().and_then(|id| self.landed.get(id))),
        };
        run.filter(|r| !r.prompt.trim().is_empty())
    }

    /// What a new session's place is called while there is none: a new PC has no project yet.
    /// Pure remote chat APIs (OpenRouter, Mistral, Groq, etc.) need no local folder.
    pub fn needs_folder(&self) -> bool {
        self.draft_provider.uses_folder() && self.active_repo_for_new_session() == (NO_PROJECT.to_string(), None)
    }

    /// "Starting new session in orchard with Claude".
    pub fn new_session_line(&self) -> String {
        // Its first message is on its way: nothing is left to choose.
        if let Some(run) = self.shown_run().filter(|r| r.kind == crate::runs::RunKind::NewSession) {
            return format!("{} · starting with {}", run.repo, provider_display_short(run.provider));
        }
        let who = provider_display_short(self.draft_provider);
        if !self.draft_provider.uses_folder() && self.active_repo_for_new_session().1.is_none() {
            return format!("New chat with {who}");
        }
        match self.needs_folder() {
            true => format!("New session with {who}: choose its folder"),
            false => {
                let of = if self.in_own_worktree() { "a worktree of " } else { "" };
                format!("Starting new session in {of}{} with {who}", self.active_repo_for_new_session().0)
            }
        }
    }

    /// Whether the open conversation's folder has git: without it there are no changes to show and no worktree to make.
    /// A session that names no folder is taken to have it.
    pub fn in_git(&self) -> bool {
        if self.selected_session().is_none() && !self.draft_provider.uses_folder() {
            return false;
        }
        let dir = match self.selected_session() {
            Some(s) => s.cwd.clone(),
            None => Some(self.active_repo_for_new_session().1.unwrap_or_default()),
        };
        dir.is_none_or(|d| d.ancestors().any(|up| !up.as_os_str().is_empty() && up.join(".git").exists()))
    }

    /// Whether the session being written gets a worktree. A folder without git has none to give.
    pub fn in_own_worktree(&self) -> bool {
        self.own_worktree && self.selected_session().is_none() && self.in_git()
    }

    pub fn active_repo_for_new_session(&self) -> (String, Option<PathBuf>) {
        if self.selected_session().is_none() && !self.draft_provider.uses_folder() {
            if let Some(repo_name) = &self.selected_repo {
                let path = self
                    .snapshot
                    .repos
                    .iter()
                    .find(|r| r.name == *repo_name)
                    .and_then(|r| r.path.clone());
                return (repo_name.clone(), path);
            }
            return (NO_PROJECT.to_string(), None);
        }
        if let Some(dir) = self.draft_folder.as_ref().filter(|_| self.selected_session().is_none()) {
            let dir = main_project_folder(dir);
            let name = dir.file_name().map_or_else(|| dir.to_string_lossy(), |n| n.to_string_lossy());
            return (name.into_owned(), Some(dir));
        }
        if let Some(repo_name) = &self.selected_repo {
            let path = self
                .snapshot
                .repos
                .iter()
                .find(|r| r.name == *repo_name)
                .and_then(|r| r.path.clone());
            return (repo_name.clone(), path);
        }
        if let Some(sel) = self.selected_session() {
            let dir = sel.cwd.as_deref().map(main_project_folder);
            let name = dir
                .as_deref()
                .and_then(|d| d.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| sel.repo.clone());
            return (name, dir);
        }
        if let Some(first) = self.snapshot.repos.iter().find(|r| !self.is_hidden_project(&r.name)) {
            return (first.name.clone(), first.path.clone());
        }
        (NO_PROJECT.to_string(), None)
    }

    pub(super) fn matches_session_filters_inner(
        &self,
        s: &SessionRecord,
        include_provider: bool,
        include_subagent_gate: bool,
        include_repo: bool,
    ) -> bool {
        if (include_subagent_gate && s.is_subagent && !self.stands_alone(s)) || self.is_hidden_project(&s.repo) {
            return false;
        }
        let query = self.search_query.trim().to_ascii_lowercase();
        // A search looks through the archive too.
        let anywhere = self.show == SessionShow::Recent && !query.is_empty();
        if !anywhere && !self.fits_show(s, self.show, Utc::now()) && !self.stays_listed(s) {
            return false;
        }
        if include_provider && !self.shows_provider(s.provider) {
            return false;
        }
        let repo_ok = !include_repo
            || self
                .selected_repo
                .as_deref()
                .is_none_or(|r| s.repo.eq_ignore_ascii_case(r));
        if !repo_ok {
            return false;
        }
        if !query.is_empty() {
            let hay_match = s.repo.to_ascii_lowercase().contains(&query)
                || s.title.to_ascii_lowercase().contains(&query)
                || s.model.to_ascii_lowercase().contains(&query)
                || s.last_message.to_ascii_lowercase().contains(&query)
                || s.id.to_ascii_lowercase().contains(&query)
                || s.notes.to_ascii_lowercase().contains(&query)
                || s.branch
                    .as_deref()
                    .is_some_and(|b| b.to_ascii_lowercase().contains(&query));
            if !hay_match {
                return false;
            }
        }
        true
    }

    /// Whether a subagent is listed though its session is not open: it is the one being read, the search names it, or it
    /// does what the filter asks for and its session does not.
    pub(super) fn stands_alone(&self, s: &SessionRecord) -> bool {
        if self.selected_session_id.as_deref() == Some(s.id.as_str()) {
            return true;
        }
        let query = self.search_query.trim().to_ascii_lowercase();
        if !query.is_empty() {
            return s.title.to_ascii_lowercase().contains(&query) || s.id.to_ascii_lowercase().contains(&query);
        }
        self.alone_for(s, self.show, Utc::now())
    }

    pub(super) fn matches_session_filters(&self, s: &SessionRecord, include_provider: bool) -> bool {
        self.matches_session_filters_inner(s, include_provider, true, true)
    }

    pub fn filtered_sessions(&self) -> Vec<&SessionRecord> {
        self.snapshot
            .all_sessions
            .iter()
            .filter(|s| self.matches_session_filters(s, true))
            .collect()
    }

    /// An empty page for a new session. What an earlier page began goes on by itself and does not come back here.
    pub fn open_new_page(&mut self) {
        self.composing_new_session = true;
        self.selected_session_id = None;
        self.pending_switch = None;
        self.close_other_talk();
        self.runs.page = None;
        self.own_worktree = false;
        self.worktree_refused = None;
        self.failures.remove(&None);
    }

    /// A session that runs from this window works, however long its transcript is quiet, and waits when it asks. Then
    /// puts the sessions in order.
    pub fn sync_running(&mut self) {
        self.list_begun();
        for s in &mut self.snapshot.all_sessions {
            let Some(run) = self.runs.for_session(&s.id) else { continue };
            let asked = matches!(s.status, SessionStatus::Waiting) && s.pending_questions.is_empty();
            if !run.asks.is_empty() {
                s.status = SessionStatus::Waiting;
            } else if asked || !s.status.is_active() {
                s.status = if run.status.is_active() { run.status.clone() } else { SessionStatus::Answering };
            }
        }
        self.order_sessions();
    }

    /// Whether the person looks for something that may be older than the list.
    pub fn looks_further(&self, ids: &Ids) -> bool {
        !self.search_query.trim().is_empty() || self.show == SessionShow::Archived || ids.filters.open.is_some()
    }

    /// Adds the conversations that the list left out.
    pub fn add_older(&mut self, ui: &mut Ui, ids: &mut Ids, found: Vec<SessionRecord>) {
        // All of them, also those still here from an earlier search: the next list may leave them out.
        self.older = Some(found.iter().map(|s| s.id.clone()).collect());
        add_missing(&mut self.snapshot.all_sessions, found);
        self.order_sessions();
        // Its numbers count them.
        if self.close_filters(ui, ids) {
            self.open_filters(ui, ids);
        }
        self.filters_changed(ui, ids);
    }

    /// A new turn begins in `session`: its line goes before the others.
    pub fn goes_on(&mut self, session: &str) {
        self.places.remove(session);
        self.finished_unseen.remove(session);
    }

    pub fn apply_snapshot(&mut self, ui: &mut Ui, ids: &mut Ids, mut snapshot: WorkspaceSnapshot) {
        // The open conversation stays until the person opens another, also when the new list leaves it out.
        // So do the older ones while a search or the archive shows them.
        let open = self.selected_session().map(|s| s.id.clone());
        let mut kept = std::mem::take(&mut self.snapshot.all_sessions);
        kept.retain(|s| open.as_ref() == Some(&s.id) || self.older.as_ref().is_some_and(|o| o.contains(&s.id)));
        add_missing(&mut snapshot.all_sessions, kept);
        self.ended_here.retain(|id, at| snapshot.settle(id, *at));
        self.snapshot = snapshot;
        self.sync_running();
        let new_sig = snapshot_signature(&self.snapshot);
        // The session a new run began is listed now: it is open, and no draft any more.
        if self.composing_new_session && self.selected_session().is_some() {
            self.composing_new_session = false;
        }
        // Nothing was open yet, and nothing is being written.
        if !self.composing_new_session && self.selected_session_id.is_none() && ui.field_text(ids.composer).trim().is_empty() {
            self.selected_session_id = self
                .snapshot
                .all_sessions
                .iter()
                .find(|s| !s.is_subagent && !self.is_hidden_project(&s.repo))
                .or_else(|| self.snapshot.all_sessions.first())
                .map(|s| s.id.clone());
        }
        let new_sel_sig =
            selected_session_signature(&self.snapshot, self.selected_session_id.as_deref());

        let near_end = is_list_near_bottom(ui, ids.insp_messages_list);
        let tail_grew = self.view == ViewMode::Focus && self.tail_grew(near_end);

        self.sync_sidebar_visibility(ui, ids);

        // Fast path: if workspace data didn't change since the last poll, update ONLY
        // the lightweight footer timestamp and KPIs — zero widget rebuilds, zero scroll jank!
        if !tail_grew
            && self.snapshot_sig != 0
            && new_sig == self.snapshot_sig
            && new_sel_sig == self.selected_sig
        {
            self.refresh_banner(ui, ids);
            self.refresh_kpis(ui, ids);
            return;
        }
        let sel_changed = tail_grew || new_sel_sig != self.selected_sig;
        self.snapshot_sig = new_sig;
        self.selected_sig = new_sel_sig;

        self.refresh_banner(ui, ids);
        self.refresh_kpis(ui, ids);
        self.refresh_topbar_breadcrumb(ui, ids);
        self.refresh_running_chip(ui, ids);
        self.refresh_repo_sidebar(ui, ids);
        self.refresh_sidebar_threads(ui, ids);

        match self.view {
            ViewMode::Focus => {
                // Its new lines are being read: the conversation is drawn once, with them in it (`drain_history`).
                if tail_grew && !self.ensure_history_loaded_or_queued(near_end) && self.has_pending_history() {
                    self.refresh_permission_bar(ui, ids);
                    self.refresh_question_panel(ui, ids);
                    self.refresh_aux_pane(ui, ids);
                } else if sel_changed {
                    self.refresh_inspector(ui, ids);
                    self.refresh_aux_pane(ui, ids);
                } else {
                    self.refresh_permission_bar(ui, ids);
                    self.refresh_question_panel(ui, ids);
                }
            }
            ViewMode::Anvil => self.refresh_anvil_view(ui, ids),
            ViewMode::Claims => self.refresh_claims_view(ui, ids),
            ViewMode::Gallery => self.refresh_gallery_view(ui, ids),
            ViewMode::Charts => self.refresh_charts_view(ui, ids),
            ViewMode::Chat => self.refresh_chat(ui, ids),
            ViewMode::Settings => self.refresh_settings_diagnostics(ui, ids),
        }
    }

    pub fn switch_view(&mut self, ui: &mut Ui, ids: &mut Ids, view: ViewMode) {
        self.pickers.close(ui);
        self.close_titlebar_popover(ui, ids);
        self.close_filters(ui, ids);
        if self.page_covers() {
            self.uncover(ui, ids);
        }
        if self.artifact_preview.in_tab() && view != self.view {
            // Its engine ends with the view and starts again on coming back.
            self.artifact_preview.web_shown = false;
            self.sync_web_note(ui, ids);
        }
        if self.lightbox_open {
            self.close_lightbox(ui, ids);
        }
        self.view = view;
        self.jobs_shown = super::anvil_page::JOBS_STEP;
        self.all_ended = false;
        self.anvil_help_over = false;
        self.sync_nav(ui, ids);
        self.sync_aux_pane_visibility(ui, ids);
        self.sync_sidebar_visibility(ui, ids);
        self.refresh_running_chip(ui, ids);

        let is_focus = view == ViewMode::Focus;
        ui.set_visible(ids.sidebar_threads_divider, false);
        ui.set_visible(ids.sidebar_threads_section, true);
        ui.set_visible(ids.view_focus, is_focus);
        ui.set_visible(ids.anvil.view, view == ViewMode::Anvil);
        ui.set_visible(ids.view_claims, view == ViewMode::Claims);
        ui.set_visible(ids.view_gallery, view == ViewMode::Gallery);
        ui.set_visible(ids.view_charts, view == ViewMode::Charts);
        ui.set_visible(ids.chat.view, view == ViewMode::Chat);
        ui.set_visible(ids.view_settings, view == ViewMode::Settings);

        self.refresh_sidebar_threads(ui, ids);
        match view {
            ViewMode::Focus => {
                self.refresh_inspector(ui, ids);
                self.refresh_aux_pane(ui, ids);
            }
            ViewMode::Anvil => self.refresh_anvil_view(ui, ids),
            ViewMode::Claims => self.refresh_claims_view(ui, ids),
            ViewMode::Gallery => self.refresh_gallery_view(ui, ids),
            ViewMode::Charts => self.refresh_charts_view(ui, ids),
            ViewMode::Chat => self.refresh_chat(ui, ids),
            ViewMode::Settings => {
                self.refresh_settings_diagnostics(ui, ids);
                self.refresh_platforms(ui, ids);
            }
        }
        ui.damage_all();
    }

    pub fn toggle_aux_pane(&mut self, ui: &mut Ui, ids: &Ids) {
        self.show_aux_pane = !self.show_aux_pane;
        self.sync_aux_pane_visibility(ui, ids);
        ui.damage_all();
    }

    /// Re-wraps pre-sized conversation paragraphs ONCE whenever the Focus feed's width changes
    /// (e.g. window resize or toggling the right Auxiliary Inspector). Zero work during scrolling. True when the
    /// feed changed.
    pub fn sync_feed_width_if_resized(&mut self, ui: &mut Ui, ids: &mut Ids) -> bool {
        if self.view == ViewMode::Chat {
            return self.sync_chat_width(ui, ids);
        }
        if self.view != ViewMode::Focus || self.lightbox_open {
            return false;
        }
        let w = unzoom(ui.nodes[ids.insp_messages_list].rect.w);
        // What a drag left unwrapped is wrapped once it ends.
        let unfinished = !self.wrap_seen_only && self.feed_unwrapped.contains(&true);
        if w <= 60.0 || (!unfinished && (w - self.last_feed_w).abs() <= 0.5) {
            return false;
        }
        let (pad, inner) = feed_measure(w);
        if !unfinished && self.last_feed_w > 60.0 && feed_measure(self.last_feed_w).1 == inner {
            // The text column is as wide as before (its widest): only the room beside it changed.
            self.last_feed_w = w;
            set_feed_margins(ui, ids, pad);
        } else {
            let prev_scroll = get_list_scroll(ui, ids.insp_messages_list);
            self.refresh_inspector(ui, ids);
            set_list_scroll(ui, ids.insp_messages_list, prev_scroll);
        }
        ui.damage_all();
        true
    }

    /// The Inspector tells about a session of this PC, so beside another PC's conversation it stays away.
    pub(super) fn aux_shows(&self) -> bool {
        self.show_aux_pane && self.other_talk().is_none()
    }

    pub(super) fn sync_aux_pane_visibility(&self, ui: &mut Ui, ids: &Ids) {
        let p = &self.palette;
        let in_focus = self.view == ViewMode::Focus;
        ui.set_visible(ids.btn_toggle_aux, in_focus && self.other_talk().is_none());
        ui.set_visible(ids.aux_divider, self.aux_shows());
        ui.set_visible(ids.aux_pane, self.aux_shows());
        ui.set_border(ids.btn_toggle_aux, None);
        // The icon button holds one row with the ink icon and the muted one: the open pane shows the ink one on a
        // `selection` fill.
        ui.set_fill(ids.btn_toggle_aux, self.show_aux_pane.then_some(p.selection));
        if let Some(&row) = ui.nodes[ids.btn_toggle_aux].children.first() {
            if let [on, off] = ui.nodes[row].children[..] {
                ui.set_visible(on, self.show_aux_pane);
                ui.set_visible(off, !self.show_aux_pane);
            }
        }
    }

    pub fn toggle_sidebar_drawer(&mut self, ui: &mut Ui, ids: &mut Ids) {
        if self.view != ViewMode::Focus {
            return;
        }
        self.close_filters(ui, ids);
        self.sidebar_hidden_manual = !self.sidebar_hidden_manual;
        self.sync_sidebar_visibility(ui, ids);
        ui.damage_all();
    }

    pub fn sync_sidebar_visibility(&self, ui: &mut Ui, ids: &Ids) {
        let p = &self.palette;
        let in_session_view = self.view == ViewMode::Focus;
        let show_sidebar = in_session_view && !self.sidebar_hidden_manual;
        ui.set_visible(ids.side, show_sidebar);
        ui.set_visible(ids.side_edge, show_sidebar);
        // With the drawer closed, its "New session" is out of reach.
        ui.set_visible(ids.btn_header_new, self.sidebar_hidden_manual && self.selected_session().is_some());
        ui.set_visible(ids.btn_toggle_sidebar, in_session_view);
        ui.set_fill(ids.btn_toggle_sidebar, show_sidebar.then_some(p.surface_alt));
        if ui.nodes[ids.btn_toggle_sidebar].children.len() == 2 {
            let active_icon = ui.nodes[ids.btn_toggle_sidebar].children[0];
            let muted_icon = ui.nodes[ids.btn_toggle_sidebar].children[1];
            ui.set_visible(active_icon, show_sidebar);
            ui.set_visible(muted_icon, !show_sidebar);
        }
    }

    /// Whether the person hid this project from the lists.
    pub fn is_hidden_project(&self, name: &str) -> bool {
        !self.hidden_projects.is_empty() && self.hidden_projects.contains(&name.to_lowercase())
    }

    /// Hides these projects (lowercase names) from every list and shows all others.
    pub fn set_hidden_projects(&mut self, ui: &mut Ui, ids: &mut Ids, hidden: HashSet<String>) {
        self.hidden_projects = hidden;
        if self.selected_repo.as_deref().is_some_and(|r| self.is_hidden_project(r)) {
            self.selected_repo = None;
        }
        self.threads_sig = 0;
        self.refresh_repo_sidebar(ui, ids);
        self.refresh_sidebar_threads(ui, ids);
        match self.view {
            ViewMode::Gallery => self.refresh_gallery_view(ui, ids),
            _ => {}
        }
        self.refresh_topbar_breadcrumb(ui, ids);
        self.refresh_banner(ui, ids);
        ui.damage_all();
    }

    #[cfg(test)]
    pub fn set_sidebar_grouping(&mut self, ui: &mut Ui, ids: &mut Ids, grouping: SidebarGrouping) {
        self.sidebar_grouping = grouping;
        self.filters_changed(ui, ids);
    }

    pub fn toggle_repo_collapsed(&mut self, ui: &mut Ui, ids: &mut Ids, repo: &str) {
        if self.repo_is_expanded_now(repo) {
            self.expanded_repos.remove(repo);
            self.collapsed_repos.insert(repo.to_string());
        } else {
            self.collapsed_repos.remove(repo);
            self.expanded_repos.insert(repo.to_string());
        }
        self.threads_sig = 0;
        self.refresh_sidebar_threads(ui, ids);
        ui.damage_all();
    }

    #[allow(dead_code)]
    pub fn toggle_repo_expanded(&mut self, ui: &mut Ui, ids: &mut Ids, repo: &str) {
        self.toggle_repo_collapsed(ui, ids, repo);
    }

    pub fn set_repo_filter(&mut self, ui: &mut Ui, ids: &mut Ids, repo: Option<String>) {
        self.selected_repo = repo.clone();
        self.sync_filters(ui, ids);
        self.draft_folder = None;
        self.gallery_shown = MAX_GALLERY_ITEMS;
        if let Some(r) = &repo {
            self.collapsed_repos.remove(r);
            self.expanded_repos.insert(r.clone());
        }
        self.threads_sig = 0;
        self.refresh_repo_sidebar(ui, ids);
        self.refresh_sidebar_threads(ui, ids);
        if let Some(r) = &repo {
            if ui.field_text(ids.claim_repo_field).trim().is_empty() {
                ui.set_field_text(ids.claim_repo_field, r);
            }
            if ui.field_text(ids.lock_repo_field).trim().is_empty() {
                ui.set_field_text(ids.lock_repo_field, r);
            }
        }
        match self.view {
            ViewMode::Focus => {
                self.refresh_inspector(ui, ids);
                self.refresh_aux_pane(ui, ids);
            }
            ViewMode::Gallery => self.refresh_gallery_view(ui, ids),
            ViewMode::Anvil => self.refresh_anvil_view(ui, ids),
            ViewMode::Claims => self.refresh_claims_view(ui, ids),
            ViewMode::Charts => self.refresh_charts_view(ui, ids),
            ViewMode::Chat => self.refresh_chat(ui, ids),
            ViewMode::Settings => {}
        }
        ui.damage_all();
    }

    pub fn select_session(&mut self, ui: &mut Ui, ids: &mut Ids, session_id: String) {
        // Selecting a session reopens its repo group if the user had collapsed it, or the row would stay hidden.
        if let Some(repo) = self.snapshot.find_session(&session_id).map(|s| s.repo.clone()) {
            if self.collapsed_repos.remove(&repo) {
                self.threads_sig = 0;
            }
        }
        self.unfold_agents_of(&session_id);
        if self.view != ViewMode::Focus {
            self.open_session_in_focus(ui, ids, session_id);
            return;
        }
        let prev_id = self.selected_session_id.clone();
        if prev_id.as_deref() != Some(session_id.as_str()) {
            self.pending_switch = None;
        }
        self.leave_new_session_draft(ui, ids);
        self.selected_session_id = Some(session_id.clone());
        // Fast path: if the target row is already rendered in the sidebar, mutate ONLY
        // the previous and newly selected rows in-place without rebuilding the list.
        let in_current_rows = ids.thread_rows.iter().any(|(_, _, sid)| sid == &session_id);
        if in_current_rows {
            let p = &self.palette;
            for (card_id, stripe_id, sid) in &ids.thread_rows {
                let is_new = sid == &session_id;
                let is_prev = prev_id.as_deref() == Some(sid.as_str());
                if !is_new && !is_prev {
                    continue;
                }
                if is_new {
                    ui.set_fill(*card_id, Some(p.selection));
                    ui.set_fill(*stripe_id, Some(p.accent));
                } else {
                    ui.set_fill(*card_id, Some(Color::TRANSPARENT));
                    ui.set_fill(*stripe_id, Some(Color::TRANSPARENT));
                }
            }
        } else {
            self.threads_sig = 0;
            self.refresh_sidebar_threads(ui, ids);
        }
        self.refresh_topbar_breadcrumb(ui, ids);
        self.refresh_running_chip(ui, ids);
        self.refresh_inspector(ui, ids);
        self.refresh_aux_pane(ui, ids);
        ui.damage_all();
    }

    /// Selects a session (e.g. from the tray), clears excluding filters,
    /// expands its repo group, reveals it in the sidebar, and switches seamlessly into Focus view.
    pub fn open_session_in_focus(&mut self, ui: &mut Ui, ids: &mut Ids, session_id: String) {
        if let Some(target) = self
            .snapshot
            .all_sessions
            .iter()
            .find(|s| s.id == session_id)
            .cloned()
        {
            self.collapsed_repos.remove(&target.repo);
            self.expanded_repos.insert(target.repo.clone());

            let mut repo_sidebar_dirty = false;
            if self.is_other(&target.repo) && !self.show_other_repos {
                self.show_other_repos = true;
                repo_sidebar_dirty = true;
            }
            if self
                .selected_repo
                .as_deref()
                .is_some_and(|r| !target.repo.eq_ignore_ascii_case(r))
            {
                self.selected_repo = None;
                repo_sidebar_dirty = true;
            }
            self.unfold_agents_of(&target.id);
            self.let_through(&target);
            self.sync_filters(ui, ids);
            if repo_sidebar_dirty {
                self.refresh_repo_sidebar(ui, ids);
            }
            self.threads_sig = 0;
        }
        self.leave_new_session_draft(ui, ids);
        self.selected_session_id = Some(session_id.clone());
        self.switch_view(ui, ids, ViewMode::Focus);
        self.reveal_sidebar_session(ui, ids, &session_id);
    }

    /// The status line says "Ready for a new … session" only while that draft is open.
    fn leave_new_session_draft(&mut self, ui: &mut Ui, ids: &Ids) {
        if std::mem::take(&mut self.composing_new_session) {
            self.toast = None;
            self.refresh_banner(ui, ids);
        }
    }

    fn reveal_sidebar_session(&self, ui: &mut Ui, ids: &Ids, session_id: &str) {
        let Some((card_id, _, _)) = ids.thread_rows.iter().find(|(_, _, sid)| sid == session_id)
        else {
            return;
        };
        if ui.nodes[ids.sidebar_threads_list].rect.h <= 1.0 {
            return;
        }
        ui.layout();
        let list_rect = ui.nodes[ids.sidebar_threads_list].rect;
        let row_rect = ui.nodes[*card_id].rect;
        let cur_scroll = get_list_scroll(ui, ids.sidebar_threads_list);
        let row_top = (row_rect.y - list_rect.y) + cur_scroll;
        let row_bot = row_top + row_rect.h;
        if row_top < cur_scroll {
            set_list_scroll(ui, ids.sidebar_threads_list, row_top);
        } else if row_bot > cur_scroll + list_rect.h {
            set_list_scroll(
                ui,
                ids.sidebar_threads_list,
                (row_bot - list_rect.h + 8.0).max(0.0),
            );
        }
    }

    /// The sessions as the list shows them, from the top.
    fn lines_in_order(&self, ids: &Ids) -> Vec<String> {
        if ids.thread_rows.is_empty() {
            return self.filtered_sessions().into_iter().map(|s| s.id.clone()).collect();
        }
        ids.thread_rows.iter().map(|r| r.2.clone()).collect()
    }

    /// Cycles to the next visible filtered session (`Alt+Down`).
    pub fn select_next_session(&mut self, ui: &mut Ui, ids: &mut Ids) -> Option<String> {
        if self.step_other(ui, ids, false) {
            return None;
        }
        let visible = self.lines_in_order(ids);
        if visible.is_empty() {
            return None;
        }
        let next_idx = match self
            .selected_session_id
            .as_deref()
            .and_then(|cur| visible.iter().position(|id| id == cur))
        {
            Some(i) => (i + 1) % visible.len(),
            None => 0,
        };
        let target = visible[next_idx].clone();
        self.select_session(ui, ids, target.clone());
        Some(target)
    }

    /// Cycles to the previous visible filtered session (`Alt+Up`).
    pub fn select_prev_session(&mut self, ui: &mut Ui, ids: &mut Ids) -> Option<String> {
        if self.step_other(ui, ids, true) {
            return None;
        }
        let visible = self.lines_in_order(ids);
        if visible.is_empty() {
            return None;
        }
        let prev_idx = match self
            .selected_session_id
            .as_deref()
            .and_then(|cur| visible.iter().position(|id| id == cur))
        {
            Some(i) => (i + visible.len() - 1) % visible.len(),
            None => visible.len() - 1,
        };
        let target = visible[prev_idx].clone();
        self.select_session(ui, ids, target.clone());
        Some(target)
    }

    pub fn set_search_query(&mut self, ui: &mut Ui, ids: &mut Ids, query: String) {
        self.search_query = query;
        // Another search starts with its first page again.
        self.expanded_repos.remove(super::sidebar::MORE_KEY);
        if ui.field_text(ids.search_input) != self.search_query {
            ui.set_field_text(ids.search_input, &self.search_query);
        }
        ui.set_visible(ids.btn_search_clear, !self.search_query.trim().is_empty());
        self.refresh_sidebar_threads(ui, ids);
        ui.damage_all();
    }

    /// Immediately reflects user pin / archive / notes changes in memory and refreshes the UI
    /// without waiting for the next background disk scan.
    pub fn update_session_prefs_local(
        &mut self,
        ui: &mut Ui,
        ids: &mut Ids,
        session_id: &str,
        pinned: Option<bool>,
        archived: Option<bool>,
        notes: Option<String>,
    ) {
        let apply_to = |s: &mut SessionRecord| {
            if let Some(p) = pinned {
                s.pinned = p;
            }
            if let Some(a) = archived {
                s.archived = a;
            }
            if let Some(n) = &notes {
                s.notes = n.clone();
            }
        };
        for s in &mut self.snapshot.all_sessions {
            if s.id == session_id {
                apply_to(s);
            }
        }
        for repo in &mut self.snapshot.repos {
            for s in &mut repo.google_sessions {
                if s.id == session_id {
                    apply_to(s);
                }
            }
            for s in &mut repo.anthropic_sessions {
                if s.id == session_id {
                    apply_to(s);
                }
            }
            for s in &mut repo.other_sessions {
                if s.id == session_id {
                    apply_to(s);
                }
            }
        }
        self.order_sessions();
        if notes.is_some() {
            self.notes_loaded_session_id = Some(session_id.to_string());
        }
        self.snapshot_sig = snapshot_signature(&self.snapshot);
        self.selected_sig =
            selected_session_signature(&self.snapshot, self.selected_session_id.as_deref());
        self.threads_sig = 0;
        self.refresh_sidebar_threads(ui, ids);
        match self.view {
            ViewMode::Focus => {
                self.refresh_aux_pane(ui, ids);
            }
            _ => {}
        }
        self.refresh_banner(ui, ids);
        ui.damage_all();
    }

    pub fn toggle_show_other_repos(&mut self, ui: &mut Ui, ids: &mut Ids) {
        self.show_other_repos = !self.show_other_repos;
        self.threads_sig = 0;
        self.refresh_repo_sidebar(ui, ids);
        self.refresh_sidebar_threads(ui, ids);
        ui.damage_all();
    }

    /// Opens the next session that needs the person, in the list's order. When none does: the most urgent (Error > Waiting > ToolUse > Answering, then newest),
    /// clearing filters if needed and opening Focus view so the user can inspect it immediately.
    /// Falls back to switching to Claims view if only claim overlaps require attention.
    pub fn jump_to_most_urgent(&mut self, ui: &mut Ui, ids: &mut Ids) -> Option<String> {
        let next = self.next_asking().and_then(|id| self.snapshot.find_session(&id).cloned());
        let urgency = |st: &SessionStatus| -> u8 {
            match st {
                SessionStatus::Error(_) => 4,
                SessionStatus::Waiting => 3,
                SessionStatus::ToolUse(_) => 2,
                SessionStatus::Answering => 1,
                SessionStatus::Idle => 0,
            }
        };
        let pick_best = |include_subagents: bool| {
            self.snapshot
                .all_sessions
                .iter()
                .filter(|s| urgency(&s.status) > 0 && (include_subagents || !s.is_subagent))
                .max_by(|a, b| {
                    urgency(&a.status)
                        .cmp(&urgency(&b.status))
                        .then_with(|| a.updated_at.cmp(&b.updated_at))
                })
                .cloned()
        };
        let best = next.or_else(|| pick_best(false)).or_else(|| pick_best(true));

        if let Some(target) = best {
            let sid = target.id.clone();
            self.unfold_agents_of(&target.id);
            if self
                .selected_repo
                .as_deref()
                .is_some_and(|r| !target.repo.eq_ignore_ascii_case(r))
            {
                self.selected_repo = None;
                self.refresh_repo_sidebar(ui, ids);
            }
            if !self.search_query.is_empty() {
                self.search_query.clear();
                ui.set_field_text(ids.search_input, "");
                ui.set_visible(ids.btn_search_clear, false);
            }
            self.let_through(&target);
            self.sync_filters(ui, ids);
            self.composing_new_session = false;
            self.selected_session_id = Some(sid.clone());
            self.switch_view(ui, ids, ViewMode::Focus);
            return Some(sid);
        }

        if !self.snapshot.overlaps.is_empty() {
            self.switch_view(ui, ids, ViewMode::Claims);
        }
        None
    }
}
