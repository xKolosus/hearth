use super::ids::SidebarGrouping;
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

fn compact_ago(ts: Option<DateTime<Utc>>, now: DateTime<Utc>) -> String {
    let ago = format_ago(ts, now);
    ago.strip_suffix(" ago").unwrap_or(&ago).to_string()
}

fn is_session_live(s: &SessionRecord, runs: &Runs) -> bool {
    s.status.is_active() || runs.for_session(&s.id).is_some()
}

fn is_subagent_session(s: &SessionRecord) -> bool {
    s.is_subagent
}

fn strip_sub_prefix(title: &str) -> &str {
    title
        .strip_prefix("[sub] ")
        .or_else(|| title.strip_prefix("[sub]"))
        .map(str::trim)
        .unwrap_or(title)
}

/// Orders sessions within a repo group so subagents with a visible parent in the same repo
/// appear directly beneath their parent (newest `updated_at` first among siblings).
/// Orphan subagents remain in their normal order.
fn order_repo_sessions_with_subagents<'a>(
    sessions: &[&'a SessionRecord],
) -> Vec<&'a SessionRecord> {
    let present_ids: HashSet<&str> = sessions.iter().map(|s| s.id.as_str()).collect();
    let mut children_by_parent: HashMap<&str, Vec<&'a SessionRecord>> = HashMap::new();
    let mut attached_ids: HashSet<&str> = HashSet::new();

    for s in sessions {
        if is_subagent_session(s) {
            if let Some(pid) = s.parent_session_id.as_deref() {
                if pid != s.id && present_ids.contains(pid) {
                    children_by_parent.entry(pid).or_default().push(*s);
                    attached_ids.insert(s.id.as_str());
                }
            }
        }
    }
    for children in children_by_parent.values_mut() {
        children.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    }

    fn push_with_children<'a>(
        s: &'a SessionRecord,
        children_by_parent: &HashMap<&str, Vec<&'a SessionRecord>>,
        visited: &mut HashSet<&'a str>,
        out: &mut Vec<&'a SessionRecord>,
    ) {
        if !visited.insert(s.id.as_str()) {
            return;
        }
        out.push(s);
        if let Some(children) = children_by_parent.get(s.id.as_str()) {
            for child in children {
                push_with_children(*child, children_by_parent, visited, out);
            }
        }
    }

    let mut ordered: Vec<&'a SessionRecord> = Vec::with_capacity(sessions.len());
    let mut visited: HashSet<&'a str> = HashSet::with_capacity(sessions.len());
    for s in sessions {
        if !attached_ids.contains(s.id.as_str()) {
            push_with_children(s, &children_by_parent, &mut visited, &mut ordered);
        }
    }
    for s in sessions {
        if !visited.contains(s.id.as_str()) {
            push_with_children(s, &children_by_parent, &mut visited, &mut ordered);
        }
    }
    ordered
}

impl RelayUiState {
    pub(super) fn refresh_repo_sidebar(&self, ui: &mut Ui, ids: &mut Ids) {
        let p = &self.palette;
        // Partition real project repos from noisy ephemeral/scratch folders
        let (primary, other): (Vec<_>, Vec<_>) = self
            .snapshot
            .repos
            .iter()
            .partition(|r| !is_other_repo(&r.name));

        let repo_count_label = if other.is_empty() {
            format!("{}", primary.len())
        } else {
            format!("{} (+{})", primary.len(), other.len())
        };
        ui.set_text(ids.sidebar_repos_count, &repo_count_label);

        if other.is_empty() {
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

    /// Sessions the by-repo tree lists: every filter but the repo filter, so other repos stay one click away.
    fn repo_tree_sessions(&self) -> Vec<&SessionRecord> {
        self.snapshot
            .all_sessions
            .iter()
            .filter(|s| self.matches_session_filters_inner(s, true, true, false))
            .collect()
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
                if is_other_repo(&s.repo) {
                    other_order.push(s.repo.clone());
                } else {
                    primary_order.push(s.repo.clone());
                }
            }
            groups.entry(s.repo.clone()).or_default().push(*s);
        }
        if include_empty_repos {
            for r in &self.snapshot.repos {
                if !groups.contains_key(&r.name) {
                    if is_other_repo(&r.name) {
                        other_order.push(r.name.clone());
                    } else {
                        primary_order.push(r.name.clone());
                    }
                    groups.entry(r.name.clone()).or_default();
                }
            }
        }
        // Float repos with live/active sessions cleanly to the top without duplicating any row.
        primary_order.sort_by_key(|name| {
            !groups
                .get(name)
                .is_some_and(|ss| ss.iter().any(|s| is_session_live(s, &self.runs)))
        });
        (primary_order, other_order, groups)
    }

    pub(super) fn repo_is_expanded_now(&self, repo_name: &str) -> bool {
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
                .and_then(|id| self.snapshot.find_session(id))
                .is_some_and(|s| s.repo == repo_name)
            || is_other_repo(repo_name)
        {
            return true;
        }
        let sidebar_sessions = self.repo_tree_sessions();
        let (primary_order, _, groups) =
            self.collect_repo_groups(&sidebar_sessions, !self.active_only);
        groups
            .get(repo_name)
            .is_some_and(|ss| ss.iter().any(|s| is_session_live(s, &self.runs)))
            || primary_order.iter().take(4).any(|n| n == repo_name)
    }

    pub fn refresh_sidebar_threads(&mut self, ui: &mut Ui, ids: &mut Ids) {
        let p = &self.palette;
        let f = fonts();
        let now = Utc::now();
        let query = self.search_query.trim().to_ascii_lowercase();

        let filtered = self.filtered_sessions();
        let sidebar_sessions: Vec<&SessionRecord> = match self.sidebar_grouping {
            SidebarGrouping::ByRepo => self.repo_tree_sessions(),
            SidebarGrouping::Inbox => filtered.clone(),
        };
        let hidden_subs = if self.show_subagents {
            0
        } else {
            self.snapshot
                .all_sessions
                .iter()
                .filter(|s| s.is_subagent && self.matches_session_filters_inner(s, true, false, true))
                .count()
        };

        // Include grouping, filter, repo selection, scratch toggle, and sorted expanded/collapsed
        // repos so toggling groups or expanding/collapsing always repaints cleanly.
        let mut h = DefaultHasher::new();
        (match self.sidebar_grouping {
            SidebarGrouping::ByRepo => 0u8,
            SidebarGrouping::Inbox => 1u8,
        })
        .hash(&mut h);
        (match self.provider_filter {
            ProviderFilter::Both => 0u8,
            ProviderFilter::Google => 1u8,
            ProviderFilter::Anthropic => 2u8,
            ProviderFilter::Other => 3u8,
        })
        .hash(&mut h);
        self.selected_repo.hash(&mut h);
        self.selected_session_id
            .as_deref()
            .and_then(|id| self.snapshot.find_session(id))
            .map(|s| s.repo.as_str())
            .hash(&mut h);
        self.show_other_repos.hash(&mut h);
        self.active_only.hash(&mut h);
        self.search_query.hash(&mut h);
        let mut expanded_sorted: Vec<&str> =
            self.expanded_repos.iter().map(|s| s.as_str()).collect();
        expanded_sorted.sort_unstable();
        expanded_sorted.hash(&mut h);
        let mut collapsed_sorted: Vec<&str> =
            self.collapsed_repos.iter().map(|s| s.as_str()).collect();
        collapsed_sorted.sort_unstable();
        collapsed_sorted.hash(&mut h);
        self.show_subagents.hash(&mut h);
        hidden_subs.hash(&mut h);
        self.show_archived.hash(&mut h);
        filtered.len().hash(&mut h);
        sidebar_sessions.len().hash(&mut h);
        for s in sidebar_sessions.iter().take(MAX_SIDEBAR_THREADS) {
            s.id.hash(&mut h);
            s.title.hash(&mut h);
            s.repo.hash(&mut h);
            s.branch.hash(&mut h);
            s.is_subagent.hash(&mut h);
            s.parent_session_id.hash(&mut h);
            s.status.badge().hash(&mut h);
            s.tokens.total().hash(&mut h);
            s.pinned.hash(&mut h);
            s.archived.hash(&mut h);
            (!s.notes.is_empty()).hash(&mut h);
            self.runs.for_session(&s.id).map(|run| run.badge()).hash(&mut h);
            self.pr_badges.for_session(s).map(|pr| pr.signature()).hash(&mut h);
        }
        let sig = h.finish().max(1);
        if sig == self.threads_sig && (!ids.thread_rows.is_empty() || !ids.repo_buttons.is_empty()) {
            return;
        }

        let prev_scroll = get_list_scroll(ui, ids.sidebar_threads_list);
        ui.clear(ids.sidebar_threads_list);
        ids.prune_context_targets(ui);
        ids.thread_rows.clear();
        ids.repo_chevron_buttons.clear();
        ids.repo_buttons.clear();
        ids.repo_new_buttons.clear();

        let count_txt = if hidden_subs > 0 {
            format!("{} (+{hidden_subs} sub)", filtered.len())
        } else {
            filtered.len().to_string()
        };
        ui.set_text(ids.sidebar_threads_count, &count_txt);

        let render_thread_row = |ui: &mut Ui,
                                 list_id: Id,
                                 thread_rows: &mut Vec<(Id, Id, String)>,
                                 context_targets: &mut HashMap<Id, ContextMenuTarget>,
                                 s: &SessionRecord,
                                 indent_left: f32,
                                 show_repo_prefix: bool| {
            let selected = self.selected_session_id.as_deref() == Some(s.id.as_str());
            let run = self.runs.for_session(&s.id);
            let live = s.status.is_active() || run.is_some();
            let is_sub = is_subagent_session(s);
            let effective_indent = if is_sub { indent_left + 14.0 } else { indent_left };
            let (prov_accent, _, _) = provider_colors(s.provider, p);
            let card = ui.column(
                list_id,
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Px(46.0))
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
                    .h(Len::Px(46.0))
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
                        prov_accent
                    } else if live {
                        p.green
                    } else {
                        Color::TRANSPARENT
                    }),
            );
            let content = ui.column(
                inner_row,
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Px(46.0))
                    .pad(7.0, 6.0, 8.0, 6.0)
                    .gap(2.0),
            );

            let top = ui.row(
                content,
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Px(18.0))
                    .cross(Align::Center)
                    .gap(6.0),
            );
            let prov = s.provider;
            if is_sub {
                ui.text(top, Label::new("↳", f.sans, TEXT_SECONDARY, p.muted), Style::new());
            }
            ui.custom(
                top,
                Rc::new(move |c: &mut dyn Canvas, r: Rect| {
                    draw_provider_logo(c, r, prov);
                }),
                Style::new().size(13.0, 13.0),
            );
            if !prov.is_subscription() {
                let (prov_ink, prov_soft, _) = provider_colors(prov, p);
                ui.text(
                    top,
                    Label::new(prov.short_tag(), f.tab_bold, TEXT_HEADER, prov_ink),
                    Style::new()
                        .pad(4.0, 1.0, 4.0, 1.0)
                        .radius(2.0)
                        .fill(prov_soft),
                );
            }
            if is_sub {
                ui.text(
                    top,
                    Label::new("SUB", f.tab_bold, TEXT_HEADER, p.muted),
                    Style::new()
                        .pad(3.5, 1.0, 3.5, 1.0)
                        .radius(RADII.badge)
                        .fill(p.surface_alt),
                );
            }
            let dot_color = if run.is_some() {
                Some(p.green)
            } else {
                match s.status {
                    SessionStatus::Answering => Some(p.green),
                    SessionStatus::ToolUse(_) => Some(p.amber),
                    SessionStatus::Waiting => Some(p.ember_bright),
                    SessionStatus::Error(_) => Some(p.red),
                    SessionStatus::Idle => None,
                }
            };
            if let Some(dc) = dot_color {
                ui.column(top, Style::new().size(5.0, 5.0).radius(2.5).fill(dc));
            }
            let raw_title = s.display_title();
            let title = if is_sub {
                strip_sub_prefix(&raw_title).to_string()
            } else {
                raw_title
            };
            ui.text(
                top,
                Label::new(
                    &title,
                    if selected { f.sans_semi } else { f.sans_med },
                    TEXT_UI,
                    if selected { p.ink } else { p.body },
                )
                .ellipsis(Ellipsis::End),
                Style::new().w(Len::Fill(1.0)),
            );
            if let Some(active_run) = run {
                ui.text(
                    top,
                    Label::new(active_run.badge(), f.tab_bold, TEXT_HEADER, p.green),
                    Style::new()
                        .pad(4.0, 1.0, 4.0, 1.0)
                        .radius(2.0)
                        .fill(p.green_bg),
                );
            }
            if let Some(pr) = self.pr_badges.for_session(s) {
                crate::pr_badge::add_chip(ui, top, pr, p);
            }
            if s.pinned {
                ui.text(
                    top,
                    Label::new("PIN", f.tab_bold, TEXT_HEADER, p.accent),
                    Style::new()
                        .pad(4.0, 1.0, 4.0, 1.0)
                        .radius(2.0)
                        .fill(p.ember_soft),
                );
            } else if s.lifecycle(now) == SessionLifecycle::Archived {
                ui.text(
                    top,
                    Label::new("ARCH", f.tab_med, TEXT_HEADER, p.muted),
                    Style::new()
                        .pad(4.0, 1.0, 4.0, 1.0)
                        .radius(2.0)
                        .fill(p.idle_bg),
                );
            }

            let mut meta_parts: Vec<String> = Vec::new();
            if show_repo_prefix {
                meta_parts.push(s.repo.clone());
            }
            if let Some(br) = format_branch_label(s.branch.as_deref()) {
                meta_parts.push(br);
            }
            meta_parts.push(compact_ago(s.updated_at, now));
            if live {
                let verb = s.status.human_label();
                if !verb.is_empty() {
                    meta_parts.push(verb);
                }
            }
            let meta_line = meta_parts.join(" · ");
            let meta_color = if live { p.body } else { p.muted };
            ui.text(
                content,
                Label::new(&meta_line, f.tab, TEXT_SECONDARY, meta_color).ellipsis(Ellipsis::End),
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Px(16.0))
                    .pad(19.0, 0.0, 0.0, 0.0),
            );

            thread_rows.push((card, stripe, s.id.clone()));
            context_targets.insert(
                card,
                ContextMenuTarget::SessionRow {
                    session_id: s.id.clone(),
                },
            );
        };

        let mut rendered = 0usize;
        match self.sidebar_grouping {
            SidebarGrouping::ByRepo => {
                // 1. Subtle "All Workspaces" pill row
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
                        .fill(if all_selected {
                            p.selection
                        } else {
                            Color::TRANSPARENT
                        })
                        .clickable(),
                );
                ui.text(
                    all_row,
                    Label::new(
                        "All Workspaces",
                        if all_selected { f.sans_semi } else { f.sans_med },
                        TEXT_UI,
                        if all_selected { p.ink } else { p.body },
                    ),
                    Style::new().w(Len::Fill(1.0)),
                );
                ui.text(
                    all_row,
                    Label::new(&sidebar_sessions.len().to_string(), f.tab, TEXT_SECONDARY, p.muted)
                        .align(Align::End),
                    Style::new(),
                );
                ids.repo_buttons.push((all_row, None));

                if sidebar_sessions.is_empty() && !self.show_other_repos {
                    ui.text(
                        ids.sidebar_threads_list,
                        Label::new("No matching sessions.", f.sans, TEXT_SECONDARY, p.muted),
                        Style::new().pad(10.0, 10.0, 10.0, 10.0),
                    );
                    set_list_scroll(ui, ids.sidebar_threads_list, prev_scroll);
                    self.threads_sig = sig;
                    return;
                }

                // 2. Group visible sessions by repo (primary vs scratch/other) WITHOUT hiding
                //    other repos when one repo is selected, so users can jump between workspaces
                //    in one click from Board, Gallery, Claims, Usage, and Workspace.
                let searching = !query.is_empty();
                let (primary_order, other_order, groups) =
                    self.collect_repo_groups(&sidebar_sessions, !searching && !self.active_only);

                let selected_session_repo = self
                    .selected_session_id
                    .as_deref()
                    .and_then(|id| self.snapshot.find_session(id))
                    .map(|s| s.repo.as_str());

                let list_id = ids.sidebar_threads_list;
                let mut render_repo_group = |ui: &mut Ui, repo_name: &str, default_open: bool| {
                    let Some(sessions) = groups.get(repo_name) else {
                        return;
                    };
                    let selected = self.selected_repo.as_deref() == Some(repo_name);
                    let any_active = sessions.iter().any(|s| is_session_live(s, &self.runs));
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
                    if any_active {
                        ui.column(
                            repo_select_btn,
                            Style::new().size(5.0, 5.0).radius(2.5).fill(p.green),
                        );
                    }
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
                    ui.text(
                        repo_select_btn,
                        Label::new(&sessions.len().to_string(), f.tab, TEXT_SECONDARY, p.muted)
                            .align(Align::End),
                        Style::new(),
                    );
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
                    let repo_path = self
                        .snapshot
                        .repos
                        .iter()
                        .find(|r| r.name == repo_name)
                        .and_then(|r| r.path.clone());
                    ids.set_context_target(
                        hdr_row,
                        ContextMenuTarget::RepoHeader {
                            repo: repo_name.to_string(),
                            path: repo_path,
                        },
                    );

                    if expanded {
                        let ordered_sessions = if self.show_subagents {
                            order_repo_sessions_with_subagents(sessions)
                        } else {
                            sessions.clone()
                        };
                        for s in ordered_sessions {
                            if rendered >= MAX_SIDEBAR_THREADS {
                                break;
                            }
                            render_thread_row(
                                ui,
                                list_id,
                                &mut ids.thread_rows,
                                &mut ids.context_targets,
                                s,
                                14.0,
                                false,
                            );
                            rendered += 1;
                        }
                    }
                };

                for (idx, repo_name) in primary_order.iter().enumerate() {
                    render_repo_group(ui, repo_name, idx < 4);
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
            }
            SidebarGrouping::Inbox => {
                if filtered.is_empty() {
                    ui.text(
                        ids.sidebar_threads_list,
                        Label::new("No matching sessions.", f.sans, TEXT_SECONDARY, p.muted),
                        Style::new().pad(10.0, 10.0, 10.0, 10.0),
                    );
                    set_list_scroll(ui, ids.sidebar_threads_list, prev_scroll);
                    self.threads_sig = sig;
                    return;
                }

                let mut active: Vec<&SessionRecord> = Vec::new();
                let mut recent: Vec<&SessionRecord> = Vec::new();
                let mut earlier: Vec<&SessionRecord> = Vec::new();
                for s in &filtered {
                    if is_session_live(s, &self.runs) {
                        active.push(*s);
                    } else if s.pinned
                        || s.updated_at.is_some_and(|t| (now - t).num_hours() < 48)
                    {
                        recent.push(*s);
                    } else {
                        earlier.push(*s);
                    }
                }
                active.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
                recent.sort_by(|a, b| b.pinned.cmp(&a.pinned).then_with(|| b.updated_at.cmp(&a.updated_at)));
                earlier.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));

                let sections = [
                    ("ACTIVE", p.green, active),
                    ("RECENT", p.muted, recent),
                    ("EARLIER", p.muted, earlier),
                ];
                for (label, hdr_color, items) in sections {
                    if items.is_empty() || rendered >= MAX_SIDEBAR_THREADS {
                        continue;
                    }
                    ui.text(
                        ids.sidebar_threads_list,
                        Label::new(label, f.sans_semi, TEXT_HEADER, hdr_color),
                        Style::new().pad(8.0, 6.0, 8.0, 2.0),
                    );
                    for s in items {
                        if rendered >= MAX_SIDEBAR_THREADS {
                            break;
                        }
                        render_thread_row(
                            ui,
                            ids.sidebar_threads_list,
                            &mut ids.thread_rows,
                            &mut ids.context_targets,
                            s,
                            2.0,
                            true,
                        );
                        rendered += 1;
                    }
                }
            }
        }

        set_list_scroll(ui, ids.sidebar_threads_list, prev_scroll);
        self.threads_sig = sig;
    }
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
