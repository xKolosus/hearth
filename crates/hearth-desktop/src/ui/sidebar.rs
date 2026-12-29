use super::ids::SidebarGrouping;
use super::row_state::{is_within, RowState};
use super::sections::Section;
#[allow(unused_imports)]
use super::*;

pub(super) fn format_branch_label(branch: Option<&str>) -> Option<String> {
    let br = branch?.trim();
    if br.is_empty() {
        None
    } else if br.starts_with("hearth/") {
        Some(format!("⎇ {br}"))
    } else {
        Some(br.to_string())
    }
}

/// The branch a line names: none for the one every project starts from, which would say nothing.
fn branch_note(branch: Option<&str>) -> Option<String> {
    let branch = branch?.trim();
    match branch.strip_prefix("hearth/") {
        Some(own) => Some(format!("\u{2387} worktree · {own}")),
        None if matches!(branch, "main" | "master" | "HEAD") => None,
        None => format_branch_label(Some(branch)),
    }
}

/// A line of the list with only a title, and one with a second line under it.
const ROW_H: f32 = 30.0;
const TALL_ROW_H: f32 = 44.0;

pub(super) fn compact_ago(ts: Option<DateTime<Utc>>, now: DateTime<Utc>) -> String {
    // Seconds here would count up and start over with each thing the session writes.
    if ts.is_some_and(|t| (now - t).num_seconds() < 60) {
        return "now".to_string();
    }
    let ago = format_ago(ts, now);
    ago.strip_suffix(" ago").unwrap_or(&ago).to_string()
}

fn is_session_live(s: &SessionRecord, runs: &Runs) -> bool {
    s.status.is_active() || runs.for_session(&s.id).is_some()
}

fn is_subagent_session(s: &SessionRecord) -> bool {
    s.is_subagent
}

fn list_parent<'a>(s: &'a SessionRecord, started: &'a HashMap<String, String>) -> Option<&'a str> {
    if is_subagent_session(s) {
        s.parent_session_id.as_deref()
    } else {
        started.get(&s.id).map(String::as_str)
    }
}

/// A session's line in the list, and the agents that work for it.
struct ListRow<'a> {
    s: &'a SessionRecord,
    /// How many sessions it sits under.
    depth: usize,
    agents: usize,
    /// One of its agents works now.
    working: bool,
    open: bool,
}

/// The sessions in `sessions` that another one of them started, under it, the newest first.
pub(super) fn agents_by_session<'a>(sessions: &[&'a SessionRecord], started: &'a HashMap<String, String>) -> HashMap<&'a str, Vec<&'a SessionRecord>> {
    let present: HashSet<&str> = sessions.iter().map(|s| s.id.as_str()).collect();
    let mut found: HashMap<&'a str, Vec<&'a SessionRecord>> = HashMap::new();
    for s in sessions {
        if let Some(by) = list_parent(s, started).filter(|by| *by != s.id && present.contains(by)) {
            found.entry(by).or_default().push(*s);
        }
    }
    for agents in found.values_mut() {
        // The working ones first and in the order they are in, so that they stay put.
        agents.sort_by_key(|s| (!s.status.is_active(), std::cmp::Reverse(s.updated_at.filter(|_| !s.status.is_active()))));
    }
    found
}

impl RelayUiState {
    pub(super) fn refresh_repo_sidebar(&self, ui: &mut Ui, ids: &mut Ids) {
        let p = &self.palette;
        // Partition real project repos from noisy ephemeral/scratch folders
        let (mut primary, mut other): (Vec<_>, Vec<_>) = self
            .snapshot
            .repos
            .iter()
            .filter(|r| !self.is_hidden_project(&r.name))
            .partition(|r| !self.is_other(&r.name));
        if primary.is_empty() {
            std::mem::swap(&mut primary, &mut other);
        }

        let repo_count_label = if other.is_empty() {
            format!("{}", primary.len())
        } else {
            format!("{} (+{})", primary.len(), other.len())
        };
        ui.set_text(ids.sidebar_repos_count, &repo_count_label);

        if other.is_empty() || self.other_pc().is_some() {
            ui.set_visible(ids.btn_toggle_other_repos, false);
        } else {
            ui.set_visible(ids.btn_toggle_other_repos, true);
            if self.show_other_repos {
                ui.set_text(
                    ids.btn_toggle_other_repos,
                    &format!("Hide Scratch / Other ({})", other.len()),
                );
                ui.set_color(ids.btn_toggle_other_repos, p.body);
                ui.set_fill(ids.btn_toggle_other_repos, Some(p.surface));
            } else {
                ui.set_text(
                    ids.btn_toggle_other_repos,
                    &format!("Show Scratch / Other ({})", other.len()),
                );
                ui.set_color(ids.btn_toggle_other_repos, p.muted);
                ui.set_fill(ids.btn_toggle_other_repos, None);
            }
        }
    }

    /// Whether a group is not a project: a known scratch name, a folder under the system's temp or app data, one that is
    /// gone or is no git repository, or one outside the person's code folders. What the person kept is always one.
    pub(crate) fn is_other(&self, name: &str) -> bool {
        if self.config.kept_projects.iter().any(|k| k.eq_ignore_ascii_case(name)) {
            return false;
        }
        is_other_repo(name) || self.folder_of(name).is_some_and(|path| self.is_no_project(path) || self.is_outside_code(path))
    }

    fn folder_of(&self, repo: &str) -> Option<&Path> {
        self.snapshot.repos.iter().find(|r| r.name == repo)?.path.as_deref()
    }

    /// Looked up on disk once for each folder.
    fn is_no_project(&self, path: &Path) -> bool {
        *self.other_paths.borrow_mut().entry(path.to_path_buf()).or_insert_with(|| is_other_path(path))
    }

    /// Whether `path` is in none of the code folders. Never while no project is in one: they may be set wrong, and that
    /// would hide them all. Only folders the person explicitly configured count (never guessed roots).
    fn is_outside_code(&self, path: &Path) -> bool {
        use hearth_core::repo::normalize_path_key;
        let mut roots: Vec<String> = self
            .config
            .code_roots
            .iter()
            .map(|root| normalize_path_key(Path::new(root.trim())))
            .filter(|root| !root.is_empty())
            .collect();
        roots.dedup();
        let within = |path: &Path| {
            let path = normalize_path_key(path);
            roots.iter().any(|root| path.strip_prefix(root.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with('/')))
        };
        let holds_one = || self.snapshot.repos.iter().any(|r| !is_other_repo(&r.name) && r.path.as_deref().is_some_and(|p| within(p) && !self.is_no_project(p)));
        !roots.is_empty() && !within(path) && holds_one()
    }

    fn add_project_icon(&self, ui: &mut Ui, at: Id, repo: &str, size: f32) {
        self.project_icons.add(ui, at, repo, self.folder_of(repo), self.config.project_icon(repo), size);
    }

    /// The sessions the list is made of, with the subagents that have a place in it: under their session, or on their
    /// own (`stands_alone`). By project the chosen one does not limit it, so the others stay one click away.
    fn listed_sessions(&self) -> Vec<&SessionRecord> {
        let by_time = self.sidebar_grouping == SidebarGrouping::Inbox;
        let found: Vec<&SessionRecord> =
            self.snapshot.all_sessions.iter().filter(|s| self.matches_session_filters_inner(s, true, false, by_time)).collect();
        let by_id: HashMap<&str, &SessionRecord> = found.iter().map(|s| (s.id.as_str(), *s)).collect();
        let has_place = |s: &SessionRecord| {
            let mut at = s;
            for _ in 0..8 {
                if !at.is_subagent || self.stands_alone(at) {
                    return true;
                }
                match at.parent_session_id.as_deref().and_then(|id| by_id.get(id)) {
                    Some(up) if by_time || up.repo == s.repo => at = up,
                    _ => return false,
                }
            }
            false
        };
        found.iter().copied().filter(|s| has_place(s)).collect()
    }

    /// `sessions` as lines: the agents of each folded behind its number of them until that is clicked.
    fn list_rows<'a>(&'a self, sessions: &[&'a SessionRecord]) -> Vec<ListRow<'a>> {
        let agents = agents_by_session(sessions, &self.team.started);
        let under: HashSet<&str> = agents.values().flatten().map(|s| s.id.as_str()).collect();
        let searching = !self.search_query.trim().is_empty();
        // Never behind a number: what the search found, and what has something to say to the person.
        let must = |s: &SessionRecord| if s.is_subagent { searching && self.stands_alone(s) } else { searching || s.pinned || self.waits_for_person(s) };
        let mut rows = Vec::with_capacity(sessions.len());
        let mut seen: HashSet<&str> = HashSet::with_capacity(sessions.len());
        let first = sessions.iter().filter(|s| !under.contains(s.id.as_str()));
        // Two sessions that name each other as their starter have no first one: neither may get lost.
        let round = sessions.iter().filter(|s| under.contains(s.id.as_str()));
        for root in first.chain(round) {
            let mut todo = vec![(*root, 0usize, true)];
            while let Some((s, depth, shown)) = todo.pop() {
                if !seen.insert(s.id.as_str()) {
                    continue;
                }
                let mine = agents.get(s.id.as_str()).map_or(&[][..], Vec::as_slice);
                let open = !mine.is_empty() && self.expanded_repos.contains(&agents_key(&s.id));
                if shown {
                    rows.push(ListRow { s, depth, agents: mine.len(), working: mine.iter().any(|a| is_session_live(a, &self.runs)), open });
                }
                todo.extend(mine.iter().rev().map(|a| (*a, depth + 1, shown && (open || must(a)))));
            }
        }
        rows
    }

    /// Opens the agents of every session above this one, so that its line shows.
    pub(super) fn unfold_agents_of(&mut self, session_id: &str) {
        let mut at = session_id.to_string();
        for _ in 0..8 {
            let up = self.snapshot.find_session(&at).and_then(|s| list_parent(s, &self.team.started)).map(str::to_string);
            let Some(up) = up.filter(|up| *up != at) else { return };
            if self.expanded_repos.insert(agents_key(&up)) {
                self.threads_sig = 0;
            }
            at = up;
        }
    }

    fn collect_repo_groups<'a>(
        &'a self,
        sessions: &[&'a SessionRecord],
        include_empty_repos: bool,
    ) -> (Vec<String>, Vec<String>, HashMap<String, Vec<&'a SessionRecord>>) {
        let mut primary_order: Vec<String> = Vec::new();
        let mut other_order: Vec<String> = Vec::new();
        let mut groups: HashMap<String, Vec<&'a SessionRecord>> = HashMap::new();
        for s in sessions {
            if !groups.contains_key(&s.repo) {
                if self.is_other(&s.repo) {
                    other_order.push(s.repo.clone());
                } else {
                    primary_order.push(s.repo.clone());
                }
            }
            groups.entry(s.repo.clone()).or_default().push(*s);
        }
        if include_empty_repos {
            for r in &self.snapshot.repos {
                if !groups.contains_key(&r.name) && !self.is_hidden_project(&r.name) {
                    if self.is_other(&r.name) {
                        other_order.push(r.name.clone());
                    } else {
                        primary_order.push(r.name.clone());
                    }
                    groups.entry(r.name.clone()).or_default();
                }
            }
        }
        // With no project at all, folding the rest away would leave an empty list over someone's only sessions.
        if primary_order.is_empty() {
            std::mem::swap(&mut primary_order, &mut other_order);
        }
        (primary_order, other_order, groups)
    }

    pub(super) fn repo_is_expanded_now(&self, repo_name: &str) -> bool {
        // A fold line is open only because a click opened it.
        if repo_name.contains(FOLD) {
            return self.expanded_repos.contains(repo_name);
        }
        let query = self.search_query.trim().to_ascii_lowercase();
        if !query.is_empty() {
            return true;
        }
        if self.collapsed_repos.contains(repo_name) {
            return false;
        }
        if self.expanded_repos.contains(repo_name)
            || self.selected_repo.as_deref() == Some(repo_name)
            || self
                .selected_session_id
                .as_deref()
                .filter(|id| !self.sections.contains_key(*id))
                .and_then(|id| self.snapshot.find_session(id))
                .is_some_and(|s| s.repo == repo_name)
            || self.is_other(repo_name)
        {
            return true;
        }
        let sidebar_sessions = self.listed_sessions();
        let (primary_order, _, groups) = self.collect_repo_groups(&sidebar_sessions, !self.filtering());
        groups
            .get(repo_name)
            .is_some_and(|ss| ss.iter().any(|s| !self.sections.contains_key(&s.id) && self.keeps_open(s)))
            || primary_order.iter().take(4).any(|n| n == repo_name)
    }

    /// Sessions of hidden projects that wait for an answer, the newest first.
    pub fn hidden_asking(&self) -> Vec<&SessionRecord> {
        if self.hidden_projects.is_empty() {
            return Vec::new();
        }
        let now = Utc::now();
        let asks = |s: &SessionRecord| {
            let live = self.runs.for_session(&s.id).is_some_and(|run| !run.asks.is_empty());
            live || (!s.pending_questions.is_empty() && !s.is_archived_or_old(now))
        };
        let mut found: Vec<&SessionRecord> =
            self.snapshot.all_sessions.iter().filter(|s| self.is_hidden_project(&s.repo) && asks(s)).collect();
        found.sort_by_key(|s| std::cmp::Reverse(s.updated_at));
        found
    }

    /// The two lines about hidden projects: a question from one above the list, how many there are under it.
    fn sync_hidden_lines(&self, ui: &mut Ui, ids: &Ids) {
        let asking = self.hidden_asking();
        ui.set_visible(ids.hidden_ask, !asking.is_empty());
        if let Some(first) = asking.first() {
            let title = match asking.len() {
                1 => "A hidden project needs your answer".to_string(),
                n => format!("{n} hidden sessions need your answer"),
            };
            let question = first.pending_questions.first().map(|q| truncate_clean(&q.question, 120)).unwrap_or_else(|| first.display_title());
            let text = format!("{}: {question}", first.repo);
            ui.set_text(ids.hidden_ask_title, &title);
            ui.set_text(ids.hidden_ask_text, &text);
            ui.set_name(ids.hidden_ask, &format!("{title}. {text}"));
        }
        let hidden = self.hidden_projects.len();
        ui.set_visible(ids.btn_hidden_projects, hidden > 0);
        if hidden > 0 {
            let label = format!("{} hidden", crate::project_picker::plural(hidden, "project"));
            ui.set_text(ids.hidden_projects_text, &label);
            ui.set_name(ids.btn_hidden_projects, &format!("{label}, choose"));
        }
    }

    pub fn refresh_sidebar_threads(&mut self, ui: &mut Ui, ids: &mut Ids) {
        self.sync_hidden_lines(ui, ids);
        if self.other_pc().is_some() {
            return self.refresh_other_list(ui, ids);
        }
        self.jobs_of = self.jobs_by_session();
        let p = &self.palette;
        let f = fonts();
        let now = Utc::now();
        let query = self.search_query.trim().to_ascii_lowercase();

        let sidebar_sessions = self.listed_sessions();
        // Finished runs of one turn, folded unless the person looks for something or has one open.
        let folds = query.is_empty() && self.show == SessionShow::Recent;
        // Who looks for something finds it in its project.
        let lifted = if folds { self.lift(&sidebar_sessions, &ids.thread_rows, now) } else { Default::default() };

        // Include grouping, filter, repo selection, scratch toggle, and sorted expanded/collapsed
        // repos so toggling groups or expanding/collapsing always repaints cleanly.
        let mut h = DefaultHasher::new();
        (match self.sidebar_grouping {
            SidebarGrouping::ByRepo => 0u8,
            SidebarGrouping::Inbox => 1u8,
        })
        .hash(&mut h);
        self.show.hash(&mut h);
        self.only.hash(&mut h);
        self.selected_repo.hash(&mut h);
        self.selected_session_id
            .as_deref()
            .and_then(|id| self.snapshot.find_session(id))
            .map(|s| s.repo.as_str())
            .hash(&mut h);
        self.show_other_repos.hash(&mut h);
        self.search_query.hash(&mut h);
        (&self.config.kept_projects, &self.config.code_roots, &self.config.project_icons).hash(&mut h);
        let mut expanded_sorted: Vec<&str> =
            self.expanded_repos.iter().map(|s| s.as_str()).collect();
        expanded_sorted.sort_unstable();
        expanded_sorted.hash(&mut h);
        let mut collapsed_sorted: Vec<&str> =
            self.collapsed_repos.iter().map(|s| s.as_str()).collect();
        collapsed_sorted.sort_unstable();
        collapsed_sorted.hash(&mut h);
        sidebar_sessions.len().hash(&mut h);
        for s in &sidebar_sessions {
            s.id.hash(&mut h);
            s.title.hash(&mut h);
            s.repo.hash(&mut h);
            s.branch.hash(&mut h);
            s.is_subagent.hash(&mut h);
            s.parent_session_id.hash(&mut h);
            s.pinned.hash(&mut h);
            s.archived.hash(&mut h);
            (!s.notes.is_empty()).hash(&mut h);
            s.custom_title.hash(&mut h);
            s.live.as_ref().and_then(|l| l.name.as_deref()).hash(&mut h);
            let state = self.row_state(s);
            // A session at work that no other one started says only that it works: its news come every other second and
            // change nothing here. Every other line names its last step or when that was.
            if !matches!(state, Some(RowState::Works(_))) || list_parent(s, &self.team.started).is_some() {
                s.status.badge().hash(&mut h);
                s.updated_at.hash(&mut h);
            }
            state.hash(&mut h);
            self.pr_badges.for_session(s).map(|pr| pr.signature()).hash(&mut h);
            lifted.at.get(s.id.as_str()).hash(&mut h);
            (folds && self.is_done_with(s, now)).hash(&mut h);
        }
        for tree in Section::ALL.iter().flat_map(|s| lifted.of(*s)) {
            tree[0].id.hash(&mut h);
        }
        let (sections, asking) = (lifted.at.iter().map(|(id, at)| (id.to_string(), *at)).collect(), lifted.asking.clone());
        let sig = h.finish().max(1);
        if sig == self.threads_sig && (!ids.thread_rows.is_empty() || !ids.repo_buttons.is_empty()) {
            self.asking = asking;
            return;
        }

        // A line pressed now must still be there when it is let go.
        if is_within(ui, ui.pressed, ids.sidebar_threads_list) {
            self.list_waits = true;
            return;
        }

        let nothing = if query.is_empty() { self.show.nothing() } else { SessionShow::Recent.nothing() };
        let prev_scroll = get_list_scroll(ui, ids.sidebar_threads_list);
        self.project_icons.forget_places();
        ui.clear(ids.sidebar_threads_list);
        ids.prune_context_targets(ui);
        ids.thread_rows.clear();
        ids.other_rows.clear();
        ids.repo_chevron_buttons.clear();
        ids.repo_buttons.clear();
        ids.repo_new_buttons.clear();
        ids.repo_worktrees_buttons.clear();

        let render_thread_row = |ui: &mut Ui,
                                 list_id: Id,
                                 thread_rows: &mut Vec<(Id, Id, String)>,
                                 context_targets: &mut HashMap<Id, ContextMenuTarget>,
                                 folds_at: &mut Vec<(Id, String)>,
                                 row: &ListRow,
                                 indent_left: f32,
                                 show_repo_prefix: bool| {
            let s = row.s;
            let selected = self.selected_session_id.as_deref() == Some(s.id.as_str());
            let run = self.runs.for_session(&s.id);
            let live = s.status.is_active() || run.is_some();
            // An agent under its session says it in its second line.
            let says = self.row_state(s).filter(|_| row.depth == 0 || run.is_some());
            let is_sub = is_subagent_session(s);
            let nested = row.depth > 0;
            let effective_indent = indent_left + 18.0 * row.depth.min(3) as f32;
            // A second line only where there is more to say than when it last did something.
            let flat = show_repo_prefix && !nested;
            let branch = branch_note(s.branch.as_deref()).filter(|_| !nested);
            let verb = Some(s.status.human_label()).filter(|v| live && run.is_none() && nested && !v.is_empty());
            let tall = flat || row.agents > 0 || branch.is_some() || verb.is_some();
            let row_h = if tall { TALL_ROW_H } else { ROW_H };
            let card = ui.column(
                list_id,
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Px(row_h))
                    .radius(RADII.control)
                    .fill(if selected {
                        p.selection
                    } else {
                        Color::TRANSPARENT
                    })
                    .clickable(),
            );
            let inner_row = ui.row(
                card,
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Px(row_h))
                    .pad(effective_indent, 0.0, 0.0, 0.0)
                    .cross(Align::Center),
            );
            let stripe = ui.column(
                inner_row,
                Style::new()
                    .w(Len::Px(3.0))
                    .h(Len::Px(16.0))
                    .radius(1.5)
                    .fill(if selected {
                        p.accent
                    } else {
                        Color::TRANSPARENT
                    }),
            );
            // 20 px: a pill's height (5 + 20 + 5 = 30, and 3 + 20 + 2 + 16 + 3 = 44).
            let edge = if tall { 3.0 } else { 5.0 };
            let content = ui.column(
                inner_row,
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Px(row_h))
                    .pad(7.0, edge, 5.0, edge)
                    .gap(2.0),
            );

            let top = ui.row(
                content,
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Px(crate::theme::PILL_H))
                    .cross(Align::Center)
                    .gap(6.0),
            );
            let prov = s.provider;
            ui.custom(
                top,
                Rc::new(move |c: &mut dyn Canvas, r: Rect| {
                    draw_provider_logo(c, r, prov);
                }),
                Style::new().size(13.0, 13.0),
            );
            if is_sub && !nested {
                pill(ui, top, Tone::Neutral, "Agent", p);
            }
            let title = if is_sub {
                super::subagents::row_title(s)
            } else {
                s.display_title()
            };
            ui.text(
                top,
                Label::new(
                    &title,
                    if selected { f.sans_semi } else if nested { f.sans } else { f.sans_med },
                    TEXT_UI,
                    if selected || says.is_some() { p.ink } else { p.body },
                )
                .ellipsis(Ellipsis::End),
                Style::new().w(Len::Fill(1.0)),
            );
            if let Some(pr) = self.pr_badges.for_session(s) {
                crate::pr_badge::add_chip(ui, top, pr, p);
            }
            if s.pinned {
                pill(ui, top, Tone::Neutral, "Pinned", p);
            } else if s.lifecycle(now) == SessionLifecycle::Archived {
                pill(ui, top, Tone::Idle, "Archived", p);
            }

            let (repo, updated) = (flat.then(|| s.repo.clone()), s.updated_at);
            let failed = Some("Error".to_string()).filter(|_| nested && matches!(s.status, SessionStatus::Error(_)));
            // How long it works stands at the end of the line. So does any other state, in the place of the time.
            let timed = if tall { !matches!(says, Some(RowState::Works(_))) } else { says.is_none() };
            let meta = move |now: DateTime<Utc>| {
                let ago = timed.then(|| compact_ago(updated, now));
                [repo.clone(), branch.clone(), verb.clone().or_else(|| failed.clone()), ago].into_iter().flatten().collect::<Vec<_>>().join(" · ")
            };
            let words = Label::new(&meta(now), f.tab, TEXT_SECONDARY, if live { p.body } else { p.muted });
            if tall {
                let line = ui.row(content, Style::new().w(Len::Fill(1.0)).h(Len::Px(16.0)).cross(Align::Center));
                // The words begin under the title.
                if flat {
                    self.add_project_icon(ui, line, &s.repo, 14.0);
                }
                let label = ui.text(line, words.ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)).pad(if flat { 5.0 } else { 19.0 }, 0.0, 0.0, 0.0));
                clocks::keep(label, now, meta);
                if row.agents > 0 {
                    let what = if row.agents == 1 { "1 agent".to_string() } else { format!("{} agents", row.agents) };
                    let text = format!("{} {what}", if row.open { "\u{25be}" } else { "\u{25b8}" });
                    let ink = if row.working { p.green } else if row.open { p.body } else { p.muted };
                    let fold = ui.button(line, ghost_btn(&text, f.tab, TEXT_SECONDARY, ink, p), Style::new().h(Len::Px(18.0)).pad(5.0, 0.0, 5.0, 0.0).radius(4.0));
                    ui.set_name(fold, &format!("{} {what} of {title}", if row.open { "Hide" } else { "Show" }));
                    folds_at.push((fold, agents_key(&s.id)));
                }
            } else if timed {
                let label = ui.text(top, words, Style::new());
                clocks::keep(label, now, meta);
            }
            if let Some(state) = says {
                self.add_row_state(ui, inner_row, state, now);
            }

            thread_rows.push((card, stripe, s.id.clone()));
            context_targets.insert(
                card,
                ContextMenuTarget::SessionRow {
                    session_id: s.id.clone(),
                },
            );
        };

        // A search and the list by time stop here; the project tree has a line per project instead.
        let more_open = self.expanded_repos.contains(MORE_KEY);
        let one_list = !folds || self.sidebar_grouping == SidebarGrouping::Inbox;
        let limit = if one_list && !more_open { MAX_SIDEBAR_THREADS } else { usize::MAX };
        let mut rendered = 0usize;
        let mut left_out = 0usize;
        for section in Section::ALL {
            let trees = lifted.of(section);
            if trees.is_empty() {
                continue;
            }
            let list = ids.sidebar_threads_list;
            section_line(ui, list, section, trees.len(), p);
            let (few, key) = section.fold();
            let open = self.expanded_repos.contains(key);
            let selected = trees.iter().rposition(|t| t.iter().any(|s| self.selected_session_id.as_deref() == Some(s.id.as_str())));
            let first = few.max(selected.map_or(0, |i| i + 1));
            // A line in place of one would save nothing.
            let first = if open || first + 1 >= trees.len() { trees.len() } else { first };
            for tree in &trees[..first] {
                for row in &self.list_rows(tree) {
                    render_thread_row(ui, list, &mut ids.thread_rows, &mut ids.context_targets, &mut ids.repo_chevron_buttons, row, 2.0, true);
                    rendered += 1;
                }
            }
            if trees.len() > few + 1 {
                let label = if open { format!("all {}", trees.len()) } else { format!("{} more", trees.len() - first) };
                if open || first < trees.len() {
                    let row = fold_row(ui, list, &label, open, p);
                    ids.repo_chevron_buttons.push((row, key.to_string()));
                }
            }
        }
        match self.sidebar_grouping {
            SidebarGrouping::ByRepo => {
                // 1. The projects. With one chosen, its line leads back to all of them.
                let all_selected = self.selected_repo.is_none();
                let all_row = ui.row(
                    ids.sidebar_threads_list,
                    Style::new()
                        .w(Len::Fill(1.0))
                        .h(Len::Px(28.0))
                        .pad(8.0, 0.0, 10.0, 0.0)
                        .gap(6.0)
                        .cross(Align::Center)
                        .radius(RADII.control)
                        .clickable(),
                );
                ui.set_name(all_row, "All projects");
                ui.text(all_row, Label::new("Projects", f.sans_semi, TEXT_SECONDARY, p.muted), Style::new().w(Len::Fill(1.0)));
                if !all_selected {
                    ui.text(all_row, Label::new("Show all", f.sans_med, TEXT_SECONDARY, p.accent), Style::new());
                }
                ids.repo_buttons.push((all_row, None));

                if sidebar_sessions.is_empty() && !self.show_other_repos {
                    ui.text(
                        ids.sidebar_threads_list,
                        Label::new(nothing, f.sans, TEXT_SECONDARY, p.muted),
                        Style::new().pad(10.0, 10.0, 10.0, 10.0),
                    );
                    set_list_scroll(ui, ids.sidebar_threads_list, prev_scroll);
                    self.threads_sig = sig;
                    (self.sections, self.asking) = (sections, asking);
                    return;
                }

                // 2. Group visible sessions by repo (primary vs scratch/other) WITHOUT hiding
                //    other repos when one repo is selected, so users can jump between workspaces
                //    in one click.
                let searching = !query.is_empty();
                let (primary_order, other_order, groups) =
                    self.collect_repo_groups(&sidebar_sessions, !searching && !self.filtering());

                let selected_session_repo = self
                    .selected_session_id
                    .as_deref()
                    .filter(|id| !lifted.at.contains_key(id))
                    .and_then(|id| self.snapshot.find_session(id))
                    .map(|s| s.repo.as_str());

                let list_id = ids.sidebar_threads_list;
                let mut render_repo_group = |ui: &mut Ui, repo_name: &str, default_open: bool| {
                    let Some(all) = groups.get(repo_name) else {
                        return;
                    };
                    if rendered >= limit && !all.is_empty() {
                        left_out += all.len();
                        return;
                    }
                    let below: Vec<&SessionRecord> = all.iter().copied().filter(|s| !lifted.at.contains_key(s.id.as_str())).collect();
                    let (runs, sessions) = if folds { self.fold_runs(below, now) } else { (Default::default(), below) };
                    let rows = self.list_rows(&sessions);
                    let own = rows.iter().filter(|r| r.depth == 0).count();
                    let selected = self.selected_repo.as_deref() == Some(repo_name);
                    // Nor does one fold by itself with an answer in it that was not read.
                    let any_active = sessions.iter().any(|s| self.keeps_open(s));
                    let contains_selected = selected_session_repo == Some(repo_name);
                    let expanded = if searching {
                        true
                    } else if self.collapsed_repos.contains(repo_name) {
                        false
                    } else {
                        default_open
                            || self.expanded_repos.contains(repo_name)
                            || selected
                            || any_active
                            || contains_selected
                    };

                    let hdr_row = ui.row(
                        list_id,
                        Style::new()
                            .w(Len::Fill(1.0))
                            .h(Len::Px(30.0))
                            .pad(2.0, 0.0, 4.0, 0.0)
                            .gap(2.0)
                            .cross(Align::Center)
                            .radius(RADII.control)
                            .fill(if selected {
                                p.selection
                            } else {
                                Color::TRANSPARENT
                            }),
                    );
                    let chevron_btn = ui.button(
                        hdr_row,
                        ghost_btn(if expanded { "▾" } else { "▸" }, f.sans, TEXT_UI, p.muted, p),
                        Style::new().size(18.0, 22.0).radius(4.0),
                    );
                    ui.set_name(
                        chevron_btn,
                        &format!(
                            "{} {repo_name}",
                            if expanded { "Collapse" } else { "Expand" }
                        ),
                    );
                    let repo_select_btn = ui.row(
                        hdr_row,
                        Style::new()
                            .w(Len::Fill(1.0))
                            .h(Len::Px(26.0))
                            .pad(2.0, 0.0, 4.0, 0.0)
                            .gap(6.0)
                            .cross(Align::Center)
                            .radius(4.0)
                            .clickable(),
                    );
                    self.add_project_icon(ui, repo_select_btn, repo_name, 16.0);
                    ui.text(
                        repo_select_btn,
                        Label::new(
                            repo_name,
                            if selected { f.sans_semi } else { f.sans_med },
                            TEXT_UI,
                            if selected { p.ink } else { p.body },
                        )
                        .ellipsis(Ellipsis::End),
                        Style::new().w(Len::Fill(1.0)),
                    );
                    let said = self.add_project_states(ui, repo_select_btn, &sessions);
                    let count = if own == 1 { "1 session".to_string() } else { format!("{own} sessions") };
                    ui.set_name(repo_select_btn, &[vec![repo_name.to_string(), count], said].concat().join(", "));
                    let repo_path = self.folder_of(repo_name).map(Path::to_path_buf);
                    if let Some(dir) = repo_path.clone() {
                        let wt_btn = ui.button(
                            hdr_row,
                            ghost_btn("\u{2387}", f.sans, TEXT_SECONDARY, p.muted, p),
                            Style::new().size(20.0, 22.0).radius(5.0),
                        );
                        ui.set_name(wt_btn, &format!("Project & Worktrees for {repo_name}"));
                        ids.repo_worktrees_buttons
                            .push((wt_btn, repo_name.to_string(), dir));
                    }
                    let plus_btn = ui.button(
                        hdr_row,
                        ghost_btn("+", f.sans_med, TEXT_UI, p.muted, p),
                        Style::new().size(22.0, 22.0).radius(5.0),
                    );
                    ui.set_name(plus_btn, &format!("New session in {repo_name}"));
                    ids.repo_chevron_buttons
                        .push((chevron_btn, repo_name.to_string()));
                    ids.repo_buttons
                        .push((repo_select_btn, Some(repo_name.to_string())));
                    ids.repo_new_buttons.push((plus_btn, repo_name.to_string()));
                    ids.set_context_target(
                        hdr_row,
                        ContextMenuTarget::RepoHeader {
                            repo: repo_name.to_string(),
                            path: repo_path,
                        },
                    );

                    if expanded {
                        // The newest, down to the last one that runs or is open: those never hide behind a line.
                        let key = more_key(repo_name);
                        let must = |r: &ListRow| is_session_live(r.s, &self.runs) || r.working || self.selected_session_id.as_deref() == Some(r.s.id.as_str());
                        let share = if rendered < MANY_ROWS { PROJECT_ROWS } else { FEW_ROWS };
                        let first = share.max(rows.iter().rposition(must).map_or(0, |i| i + 1));
                        // A line in place of one or two rows would save nothing.
                        // Nor is a session cut off from its agents.
                        let first = (first..rows.len()).find(|&i| rows[i].depth == 0).unwrap_or(rows.len());
                        let first = if folds && first + 2 < rows.len() { first } else { rows.len() };
                        let (newest, older) = rows.split_at(first);
                        for row in newest {
                            if rendered >= limit {
                                left_out += 1;
                                continue;
                            }
                            render_thread_row(ui, list_id, &mut ids.thread_rows, &mut ids.context_targets, &mut ids.repo_chevron_buttons, row, 14.0, false);
                            rendered += 1;
                        }
                        if !older.is_empty() {
                            let open = self.expanded_repos.contains(&key);
                            let row = fold_row(ui, list_id, &format!("{} older sessions", older.iter().filter(|r| r.depth == 0).count()), open, p);
                            ids.repo_chevron_buttons.push((row, key));
                            for row in older.iter().filter(|_| open) {
                                render_thread_row(ui, list_id, &mut ids.thread_rows, &mut ids.context_targets, &mut ids.repo_chevron_buttons, row, 14.0, false);
                                rendered += 1;
                            }
                        }
                        if !runs.sessions.is_empty() {
                            let key = one_off_key(repo_name);
                            let open = self.expanded_repos.contains(&key);
                            let row = fold_row(ui, list_id, &runs.label(), open, p);
                            ids.repo_chevron_buttons.push((row, key));
                            for row in self.list_rows(&runs.sessions).iter().filter(|_| open) {
                                render_thread_row(ui, list_id, &mut ids.thread_rows, &mut ids.context_targets, &mut ids.repo_chevron_buttons, row, 14.0, false);
                                rendered += 1;
                            }
                        }
                    }
                };

                // A project with nothing to show folds with the others like it, unless it is the one chosen.
                let (quiet, busy): (Vec<&String>, Vec<&String>) = primary_order
                    .iter()
                    .partition(|n| groups.get(*n).is_none_or(|ss| ss.is_empty()) && self.selected_repo.as_deref() != Some(n.as_str()));
                for (idx, repo_name) in busy.iter().enumerate() {
                    render_repo_group(ui, repo_name, idx < 4);
                }
                let quiet_open = self.expanded_repos.contains(QUIET_KEY);
                let mut quiet_row = None;
                for repo_name in quiet.iter().filter(|_| quiet_open) {
                    render_repo_group(ui, repo_name, false);
                }
                if !quiet.is_empty() {
                    let label = if quiet.len() == 1 { "1 project without recent sessions".to_string() } else { format!("{} projects without recent sessions", quiet.len()) };
                    let row = fold_row(ui, list_id, &label, quiet_open, p);
                    // Level with the projects: further in, it would be one of the last project's lines.
                    ui.nodes[row].style.pad[0] = 6.0;
                    quiet_row = Some(row);
                }

                if self.show_other_repos && !other_order.is_empty() {
                    ui.text(
                        list_id,
                        Label::new("SCRATCH / OTHER", f.sans_semi, TEXT_HEADER, p.muted),
                        Style::new().pad(8.0, 8.0, 8.0, 2.0),
                    );
                    for repo_name in &other_order {
                        render_repo_group(ui, repo_name, true);
                    }
                }
                ids.repo_chevron_buttons.extend(quiet_row.map(|row| (row, QUIET_KEY.to_string())));
            }
            SidebarGrouping::Inbox => {
                if sidebar_sessions.is_empty() {
                    ui.text(
                        ids.sidebar_threads_list,
                        Label::new(nothing, f.sans, TEXT_SECONDARY, p.muted),
                        Style::new().pad(10.0, 10.0, 10.0, 10.0),
                    );
                    set_list_scroll(ui, ids.sidebar_threads_list, prev_scroll);
                    self.threads_sig = sig;
                    (self.sections, self.asking) = (sections, asking);
                    return;
                }

                // Each session with its open agents right after it.
                let mut trees: Vec<Vec<ListRow>> = Vec::new();
                let rest: Vec<&SessionRecord> = sidebar_sessions.iter().copied().filter(|s| !lifted.at.contains_key(s.id.as_str())).collect();
                for row in self.list_rows(&rest) {
                    match trees.last_mut() {
                        Some(tree) if row.depth > 0 => tree.push(row),
                        _ => trees.push(vec![row]),
                    }
                }
                let (mut active, mut recent, mut earlier) = (Vec::new(), Vec::new(), Vec::new());
                let works = |t: &[ListRow]| t[0].working || is_session_live(t[0].s, &self.runs);
                trees.sort_by_key(|t| (!works(t), std::cmp::Reverse(t[0].s.updated_at.filter(|_| !works(t)))));
                for tree in trees {
                    let s = tree[0].s;
                    if tree[0].working || is_session_live(s, &self.runs) {
                        active.push(tree);
                    } else if s.pinned || s.updated_at.is_some_and(|t| (now - t).num_hours() < 48) {
                        recent.push(tree);
                    } else {
                        earlier.push(tree);
                    }
                }
                recent.sort_by_key(|t| !t[0].s.pinned);

                let sections = [
                    ("Working", p.green, active),
                    ("Recent", p.muted, recent),
                    ("Earlier", p.muted, earlier),
                ];
                for (label, hdr_color, items) in sections {
                    if items.is_empty() || rendered >= limit {
                        left_out += items.len();
                        continue;
                    }
                    ui.text(
                        ids.sidebar_threads_list,
                        Label::new(label, f.sans_semi, TEXT_SECONDARY, hdr_color),
                        Style::new().pad(8.0, 8.0, 8.0, 3.0),
                    );
                    for row in items.iter().flatten() {
                        if rendered >= limit {
                            left_out += 1;
                            continue;
                        }
                        render_thread_row(
                            ui,
                            ids.sidebar_threads_list,
                            &mut ids.thread_rows,
                            &mut ids.context_targets,
                            &mut ids.repo_chevron_buttons,
                            row,
                            2.0,
                            true,
                        );
                        rendered += 1;
                    }
                }
            }
        }

        if left_out > 0 || (one_list && more_open && rendered > MAX_SIDEBAR_THREADS) {
            let label = if more_open { format!("all {rendered} sessions") } else { format!("{left_out} more") };
            let row = fold_row(ui, ids.sidebar_threads_list, &label, more_open, p);
            ids.repo_chevron_buttons.push((row, MORE_KEY.to_string()));
        }

        set_list_scroll(ui, ids.sidebar_threads_list, prev_scroll);
        self.threads_sig = sig;
        (self.sections, self.asking) = (sections, asking);
    }
}

/// The name of a part of the list, how many stand in it, and for what waits the key that opens the next.
fn section_line(ui: &mut Ui, list: Id, section: Section, n: usize, p: &Palette) {
    let f = fonts();
    let row = ui.row(list, Style::new().w(Len::Fill(1.0)).h(Len::Px(28.0)).pad(8.0, 4.0, 10.0, 0.0).gap(6.0).cross(Align::Center));
    let ink = if section == Section::NeedsYou { p.amber } else { p.green };
    ui.text(row, Label::new(section.title(), f.sans_semi, TEXT_SECONDARY, ink), Style::new());
    ui.text(row, Label::new(&n.to_string(), f.tab, TEXT_SECONDARY, p.muted), Style::new().w(Len::Fill(1.0)));
    if section == Section::NeedsYou {
        let key = hearth_core::keymap::key_for(hearth_core::keymap::Command::Triage, hearth_core::keymap::Scope::Desktop);
        ui.text(row, Label::new(&key.map(crate::stop_key::key_hint).unwrap_or_default(), f.sans, TEXT_SECONDARY, p.muted), Style::new());
    }
}

/// The fold rows open and close like a project does; no project's name can hold this character.
const FOLD: char = '\u{1f}';
pub(super) const FOLD_NEEDS: &str = "\u{1f}needs";
pub(super) const FOLD_WORKING: &str = "\u{1f}working";
const QUIET_KEY: &str = "\u{1f}quiet";
/// The rest of a list that is not grouped by project.
pub(super) const MORE_KEY: &str = "\u{1f}more";

pub(super) fn one_off_key(repo: &str) -> String {
    format!("{repo}{FOLD}one-off")
}

/// The agents of one session.
pub(super) fn agents_key(session_id: &str) -> String {
    format!("{session_id}{FOLD}agents")
}

pub(super) fn more_key(repo: &str) -> String {
    format!("{repo}{FOLD}older")
}

/// A muted line that stands for rows not shown, and opens them.
pub(super) fn fold_row(ui: &mut Ui, list: Id, label: &str, open: bool, p: &crate::theme::Palette) -> Id {
    let text = format!("{} {label}", if open { "\u{25be}" } else { "\u{25b8}" });
    let mut line = ghost_btn(&text, fonts().sans, TEXT_SECONDARY, p.muted, p);
    line.label = line.label.align(Align::Start);
    let row = ui.button(
        list,
        line,
        Style::new().w(Len::Fill(1.0)).h(Len::Px(28.0)).pad(26.0, 0.0, 8.0, 0.0).radius(RADII.control),
    );
    ui.set_name(row, &format!("{} {label}", if open { "Hide" } else { "Show" }));
    row
}

fn is_other_path(path: &Path) -> bool {
    // The two projects that the tests' sessions are in are on no disk.
    if cfg!(test) && (path == Path::new(r"D:\code\parrots") || path == Path::new(r"D:\code\lore")) {
        return false;
    }
    let parts: Vec<_> = path.components().map(|c| c.as_os_str()).collect();
    // A copy Hearth made of a project that is known stands under that project. One that is here has lost its own.
    let lost_copy = parts.windows(2).any(|two| two[0].eq_ignore_ascii_case(".hearth") && two[1].eq_ignore_ascii_case("worktrees"));
    let scratch = parts.iter().any(|part| part.eq_ignore_ascii_case("AppData")) || path.starts_with(std::env::temp_dir());
    // Only check `.git` when the folder is on disk, so an unplugged drive or removed worktree does not demote the project.
    lost_copy || scratch || (path.is_dir() && !path.join(".git").exists())
}

pub fn is_other_repo(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    lower.is_empty()
        || lower == "(unassigned)"
        || lower == "unassigned"
        || lower == "downloads"
        || lower == "ask"
        || lower == "desktop"
        || lower == "documents"
        || lower == "scratch"
        || lower.starts_with("scratch-")
        || lower.starts_with("scratch_")
        || lower.starts_with("local_")
        || lower.starts_with("arm-c-")
        || lower.starts_with("tmp-")
        || lower.starts_with("temp-")
        || lower.starts_with("tmp_")
        || lower == "tmp"
}
