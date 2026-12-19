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

    pub fn refresh_sidebar_threads(&mut self, ui: &mut Ui, ids: &mut Ids) {
        let p = &self.palette;
        let f = fonts();
        let now = Utc::now();

        let filtered = self.filtered_sessions();
        let hidden_subs = if self.show_subagents {
            0
        } else {
            self.snapshot
                .all_sessions
                .iter()
                .filter(|s| s.is_subagent && self.matches_session_filters_inner(s, true, false))
                .count()
        };

        // Include grouping, filter, repo selection, scratch toggle, and sorted expanded repos
        // so toggling groups or expanding/collapsing always repaints cleanly.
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
        hidden_subs.hash(&mut h);
        self.show_archived.hash(&mut h);
        filtered.len().hash(&mut h);
        for s in filtered.iter().take(MAX_SIDEBAR_THREADS) {
            s.id.hash(&mut h);
            s.title.hash(&mut h);
            s.repo.hash(&mut h);
            s.branch.hash(&mut h);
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
        ids.thread_rows.clear();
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
                                 s: &SessionRecord,
                                 indent_left: f32,
                                 show_repo_prefix: bool| {
            let selected = self.selected_session_id.as_deref() == Some(s.id.as_str());
            let run = self.runs.for_session(&s.id);
            let live = s.status.is_active() || run.is_some();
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
                    .pad(indent_left, 0.0, 0.0, 0.0)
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
                    Label::new(prov.short_tag(), f.tab_bold, 8.0, prov_ink),
                    Style::new()
                        .pad(4.0, 1.0, 4.0, 1.0)
                        .radius(2.0)
                        .fill(prov_soft),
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
            let title = s.display_title();
            ui.text(
                top,
                Label::new(
                    &title,
                    if selected { f.sans_semi } else { f.sans_med },
                    12.0,
                    if selected { p.ink } else { p.body },
                )
                .ellipsis(Ellipsis::End),
                Style::new().w(Len::Fill(1.0)),
            );
            if let Some(active_run) = run {
                ui.text(
                    top,
                    Label::new(active_run.badge(), f.tab_bold, 8.5, p.green),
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
                    Label::new("PIN", f.tab_bold, 8.5, p.accent),
                    Style::new()
                        .pad(4.0, 1.0, 4.0, 1.0)
                        .radius(2.0)
                        .fill(p.ember_soft),
                );
            } else if s.lifecycle(now) == SessionLifecycle::Archived {
                ui.text(
                    top,
                    Label::new("ARCH", f.tab_med, 8.5, p.muted),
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
                Label::new(&meta_line, f.tab, 10.0, meta_color).ellipsis(Ellipsis::End),
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Px(14.0))
                    .pad(19.0, 0.0, 0.0, 0.0),
            );

            thread_rows.push((card, stripe, s.id.clone()));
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
                        11.5,
                        if all_selected { p.ink } else { p.body },
                    ),
                    Style::new().w(Len::Fill(1.0)),
                );
                ui.text(
                    all_row,
                    Label::new(&filtered.len().to_string(), f.tab, 10.5, p.muted)
                        .align(Align::End),
                    Style::new(),
                );
                ids.repo_buttons.push((all_row, None));

                if filtered.is_empty() && !self.show_other_repos {
                    ui.text(
                        ids.sidebar_threads_list,
                        Label::new("No matching sessions.", f.sans, 11.5, p.muted),
                        Style::new().pad(10.0, 10.0, 10.0, 10.0),
                    );
                    set_list_scroll(ui, ids.sidebar_threads_list, prev_scroll);
                    self.threads_sig = sig;
                    return;
                }

                // 2. Group visible filtered sessions by repo (primary vs scratch/other),
                //    also preserving discovered repos with 0 sessions so users can click `+` to start one.
                let mut primary_order: Vec<String> = Vec::new();
                let mut other_order: Vec<String> = Vec::new();
                let mut groups: HashMap<String, Vec<&SessionRecord>> = HashMap::new();
                for s in &filtered {
                    if !groups.contains_key(&s.repo) {
                        if is_other_repo(&s.repo) {
                            other_order.push(s.repo.clone());
                        } else {
                            primary_order.push(s.repo.clone());
                        }
                    }
                    groups.entry(s.repo.clone()).or_default().push(*s);
                }
                let searching = !self.search_query.trim().is_empty();
                if self.selected_repo.is_none() && !searching && !self.active_only {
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
                    let any_live = groups
                        .get(name)
                        .is_some_and(|ss| ss.iter().any(|s| is_session_live(s, &self.runs)));
                    !any_live
                });

                let selected_session_repo = self
                    .selected_session_id
                    .as_deref()
                    .and_then(|id| self.snapshot.find_session(id))
                    .map(|s| s.repo.as_str());

                let mut render_repo_group = |ui: &mut Ui, repo_name: &str, default_open: bool| {
                    let Some(sessions) = groups.get(repo_name) else {
                        return;
                    };
                    let selected = self.selected_repo.as_deref() == Some(repo_name);
                    let any_active = sessions.iter().any(|s| is_session_live(s, &self.runs));
                    let contains_selected = selected_session_repo == Some(repo_name);
                    let expanded = default_open
                        || self.expanded_repos.contains(repo_name)
                        || selected
                        || any_active
                        || searching
                        || contains_selected;

                    let hdr_row = ui.row(
                        ids.sidebar_threads_list,
                        Style::new()
                            .w(Len::Fill(1.0))
                            .h(Len::Px(30.0))
                            .pad(6.0, 0.0, 4.0, 0.0)
                            .gap(6.0)
                            .cross(Align::Center)
                            .radius(RADII.control)
                            .fill(if selected {
                                p.surface_alt
                            } else {
                                Color::TRANSPARENT
                            })
                            .clickable(),
                    );
                    ui.text(
                        hdr_row,
                        Label::new(
                            if expanded { "▾" } else { "▸" },
                            f.sans,
                            11.0,
                            p.muted,
                        ),
                        Style::new().w(Len::Px(11.0)),
                    );
                    if any_active {
                        ui.column(
                            hdr_row,
                            Style::new()
                                .size(5.0, 5.0)
                                .radius(2.5)
                                .fill(p.green),
                        );
                    }
                    ui.text(
                        hdr_row,
                        Label::new(
                            repo_name,
                            f.sans_semi,
                            12.0,
                            if selected { p.ink } else { p.body },
                        )
                        .ellipsis(Ellipsis::End),
                        Style::new().w(Len::Fill(1.0)),
                    );
                    ui.text(
                        hdr_row,
                        Label::new(&sessions.len().to_string(), f.tab, 10.5, p.muted)
                            .align(Align::End),
                        Style::new(),
                    );
                    let plus_btn = ui.button(
                        hdr_row,
                        ghost_btn("+", f.sans_med, 13.0, p.muted, &p),
                        Style::new().size(22.0, 22.0).radius(5.0),
                    );
                    ui.set_name(plus_btn, &format!("New session in {repo_name}"));
                    ids.repo_buttons.push((hdr_row, Some(repo_name.to_string())));
                    ids.repo_new_buttons.push((plus_btn, repo_name.to_string()));

                    if expanded {
                        for s in sessions {
                            if rendered >= MAX_SIDEBAR_THREADS {
                                break;
                            }
                            render_thread_row(
                                ui,
                                ids.sidebar_threads_list,
                                &mut ids.thread_rows,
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
                        ids.sidebar_threads_list,
                        Label::new("SCRATCH / OTHER", f.sans_semi, 9.5, p.muted),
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
                        Label::new("No matching sessions.", f.sans, 11.5, p.muted),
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
                        Label::new(label, f.sans_semi, 9.5, hdr_color),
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
        || lower.starts_with("tmp-")
        || lower.starts_with("tmp_")
        || lower == "tmp"
}
