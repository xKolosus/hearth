#[allow(unused_imports)]
use super::*;

impl RelayUiState {
    pub(super) fn refresh_repo_sidebar(&self, ui: &mut Ui, ids: &mut Ids) {
        let p = &self.palette;
        let f = fonts();
        let prev_scroll = get_list_scroll(ui, ids.repo_list);
        ui.clear(ids.repo_list);
        ids.repo_buttons.clear();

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

        let push_counts = |ui: &mut Ui, parent: Id, g_cnt: usize, a_cnt: usize| {
            let counts = ui.row(parent, Style::new().gap(6.0).cross(Align::Center));
            ui.text(
                counts,
                Label::new(
                    &g_cnt.to_string(),
                    f.tab_med,
                    10.5,
                    if g_cnt > 0 { p.google } else { p.muted.alpha(90) },
                )
                .align(Align::End),
                Style::new(),
            );
            ui.text(
                counts,
                Label::new(
                    &a_cnt.to_string(),
                    f.tab_med,
                    10.5,
                    if a_cnt > 0 { p.anthropic } else { p.muted.alpha(90) },
                )
                .align(Align::End),
                Style::new(),
            );
        };

        // "All Repos" row
        let all_selected = self.selected_repo.is_none();
        let all_row = ui.row(
            ids.repo_list,
            Style::new()
                .w(Len::Fill(1.0))
                .h(Len::Px(28.0))
                .radius(2.0)
                .cross(Align::Center)
                .clickable(),
        );
        if all_selected {
            ui.set_fill(all_row, Some(p.selection));
        }
        ui.column(
            all_row,
            Style::new()
                .w(Len::Px(2.0))
                .h(Len::Fill(1.0))
                .fill(if all_selected { p.accent } else { Color::TRANSPARENT }),
        );
        let all_inner = ui.row(
            all_row,
            Style::new()
                .w(Len::Fill(1.0))
                .h(Len::Fill(1.0))
                .pad(10.0, 0.0, 14.0, 0.0)
                .gap(6.0)
                .cross(Align::Center),
        );
        let visible_g_total = self
            .snapshot
            .all_sessions
            .iter()
            .filter(|s| s.provider == Provider::Google && (self.show_subagents || !s.is_subagent))
            .count();
        let visible_a_total = self
            .snapshot
            .all_sessions
            .iter()
            .filter(|s| s.provider == Provider::Anthropic && (self.show_subagents || !s.is_subagent))
            .count();
        let any_active = self
            .snapshot
            .all_sessions
            .iter()
            .any(|s| (self.show_subagents || !s.is_subagent) && s.status.is_active());
        ui.column(
            all_inner,
            Style::new()
                .size(6.0, 6.0)
                .radius(1.0)
                .fill(if any_active { p.green } else { p.muted.alpha(85) }),
        );
        ui.text(
            all_inner,
            Label::new(
                "All Repos",
                if all_selected { f.sans_semi } else { f.sans_med },
                12.0,
                if all_selected { p.ink } else { p.body },
            ),
            Style::new().w(Len::Fill(1.0)),
        );
        push_counts(ui, all_inner, visible_g_total, visible_a_total);
        ids.repo_buttons.push((all_row, None));

        let show_subs = self.show_subagents;
        let push_repo_row = |ui: &mut Ui,
                             repo_list: Id,
                             repo: &hearth_core::RepoGroup,
                             selected_repo: Option<&str>,
                             repo_buttons: &mut Vec<(Id, Option<String>)>| {
            let selected = selected_repo == Some(repo.name.as_str());
            let row = ui.row(
                repo_list,
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Px(28.0))
                    .radius(2.0)
                    .cross(Align::Center)
                    .clickable(),
            );
            if selected {
                ui.set_fill(row, Some(p.selection));
            }
            ui.column(
                row,
                Style::new()
                    .w(Len::Px(2.0))
                    .h(Len::Fill(1.0))
                    .fill(if selected { p.accent } else { Color::TRANSPARENT }),
            );
            let inner = ui.row(
                row,
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Fill(1.0))
                    .pad(10.0, 0.0, 14.0, 0.0)
                    .gap(6.0)
                    .cross(Align::Center),
            );
            let g_cnt = repo
                .google_sessions
                .iter()
                .filter(|s| show_subs || !s.is_subagent)
                .count();
            let a_cnt = repo
                .anthropic_sessions
                .iter()
                .filter(|s| show_subs || !s.is_subagent)
                .count();
            let active = repo
                .google_sessions
                .iter()
                .chain(repo.anthropic_sessions.iter())
                .any(|s| (show_subs || !s.is_subagent) && s.status.is_active());
            let dot_color = if active {
                p.green
            } else if !repo.claims.is_empty() {
                p.amber
            } else {
                p.muted.alpha(75)
            };
            ui.column(inner, Style::new().size(6.0, 6.0).radius(1.0).fill(dot_color));
            ui.text(
                inner,
                Label::new(
                    &repo.name,
                    if selected { f.sans_semi } else { f.sans_med },
                    12.0,
                    if selected { p.ink } else { p.body },
                ),
                Style::new().w(Len::Fill(1.0)),
            );
            push_counts(ui, inner, g_cnt, a_cnt);
            repo_buttons.push((row, Some(repo.name.clone())));
        };

        for repo in &primary {
            push_repo_row(
                ui,
                ids.repo_list,
                repo,
                self.selected_repo.as_deref(),
                &mut ids.repo_buttons,
            );
        }

        if other.is_empty() {
            ui.set_visible(ids.btn_toggle_other_repos, false);
        } else {
            ui.set_visible(ids.btn_toggle_other_repos, true);
            if self.show_other_repos {
                ui.text(
                    ids.repo_list,
                    Label::new("SCRATCH / OTHER", f.sans_semi, 9.5, p.muted),
                    Style::new().pad(10.0, 6.0, 14.0, 2.0),
                );
                for repo in &other {
                    push_repo_row(
                        ui,
                        ids.repo_list,
                        repo,
                        self.selected_repo.as_deref(),
                        &mut ids.repo_buttons,
                    );
                }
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
        set_list_scroll(ui, ids.repo_list, prev_scroll);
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

        // Skip full DOM rebuild if the visible thread order, titles, statuses, and counts
        // are unchanged — keeps scrolling butter-smooth across background 3s refreshes.
        let mut h = DefaultHasher::new();
        hidden_subs.hash(&mut h);
        self.show_archived.hash(&mut h);
        filtered.len().hash(&mut h);
        for s in filtered.iter().take(MAX_SIDEBAR_THREADS) {
            s.id.hash(&mut h);
            s.title.hash(&mut h);
            s.repo.hash(&mut h);
            s.status.badge().hash(&mut h);
            s.tokens.total().hash(&mut h);
            s.pinned.hash(&mut h);
            s.archived.hash(&mut h);
            (!s.notes.is_empty()).hash(&mut h);
            self.runs.for_session(&s.id).map(|run| run.badge()).hash(&mut h);
            self.pr_badges.for_session(s).map(|pr| pr.signature()).hash(&mut h);
        }
        let sig = h.finish();
        if sig == self.threads_sig && !ids.thread_rows.is_empty() {
            return;
        }

        let prev_scroll = get_list_scroll(ui, ids.sidebar_threads_list);
        ui.clear(ids.sidebar_threads_list);
        ids.thread_rows.clear();

        let count_txt = if hidden_subs > 0 {
            format!("{} (+{hidden_subs} sub)", filtered.len())
        } else {
            filtered.len().to_string()
        };
        ui.set_text(ids.sidebar_threads_count, &count_txt);

        if filtered.is_empty() {
            ui.text(
                ids.sidebar_threads_list,
                Label::new("No matching threads.", f.sans, 11.5, p.muted),
                Style::new().pad(10.0, 8.0, 14.0, 8.0),
            );
            self.threads_sig = sig;
            return;
        }

        for s in filtered.into_iter().take(MAX_SIDEBAR_THREADS) {
            let selected = self.selected_session_id.as_deref() == Some(s.id.as_str());
            let (prov_accent, _, _) = provider_colors(s.provider, p);
            let card = ui.column(
                ids.sidebar_threads_list,
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Px(49.0))
                    .fill(if selected {
                        p.selection
                    } else {
                        Color::TRANSPARENT
                    })
                    .clickable(),
            );
            let inner_row = ui.row(
                card,
                Style::new().w(Len::Fill(1.0)).h(Len::Px(48.0)),
            );
            let stripe = ui.column(
                inner_row,
                Style::new()
                    .w(Len::Px(2.0))
                    .h(Len::Fill(1.0))
                    .fill(if selected {
                        prov_accent
                    } else if s.status.is_active() {
                        p.green
                    } else {
                        Color::TRANSPARENT
                    }),
            );
            let content = ui.column(
                inner_row,
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Px(48.0))
                    .pad(10.0, 7.0, 14.0, 7.0)
                    .gap(3.0),
            );

            let top = ui.row(
                content,
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Px(17.0))
                    .cross(Align::Center)
                    .gap(6.0),
            );
            let prov = s.provider;
            ui.custom(
                top,
                Rc::new(move |c: &mut dyn Canvas, r: Rect| match prov {
                    Provider::Google => draw_antigravity_logo(c, r),
                    Provider::Anthropic => draw_claude_logo(c, r),
                }),
                Style::new().size(13.0, 13.0),
            );
            let dot_color = match s.status {
                SessionStatus::Answering => Some(p.green),
                SessionStatus::ToolUse(_) => Some(p.amber),
                SessionStatus::Waiting => Some(p.ember_bright),
                SessionStatus::Error(_) => Some(p.red),
                SessionStatus::Idle => None,
            };
            if let Some(dc) = dot_color {
                ui.column(top, Style::new().size(5.0, 5.0).radius(1.0).fill(dc));
            }
            ui.text(
                top,
                Label::new(
                    &s.title,
                    if selected { f.sans_semi } else { f.sans_med },
                    11.5,
                    if selected { p.ink } else { p.body },
                ),
                Style::new().w(Len::Fill(1.0)),
            );
            if let Some(run) = self.runs.for_session(&s.id) {
                ui.text(
                    top,
                    Label::new(run.badge(), f.tab_bold, 8.5, p.green),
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
            } else {
                match s.lifecycle(now) {
                    SessionLifecycle::Archived => {
                        ui.text(
                            top,
                            Label::new("ARCH", f.tab_med, 8.5, p.muted),
                            Style::new()
                                .pad(4.0, 1.0, 4.0, 1.0)
                                .radius(2.0)
                                .fill(p.idle_bg),
                        );
                    }
                    SessionLifecycle::Stale => {
                        ui.text(
                            top,
                            Label::new("STALE", f.tab_med, 8.5, p.amber),
                            Style::new()
                                .pad(4.0, 1.0, 4.0, 1.0)
                                .radius(2.0)
                                .fill(p.amber_bg),
                        );
                    }
                    _ => {}
                }
            }

            let ago = format_ago(s.updated_at, now);
            let note_tag = if s.notes.trim().is_empty() { "" } else { " · note" };
            let meta_line = if s.tokens.total() > 0 {
                format!(
                    "{} · {ago} · {}{note_tag}",
                    s.repo,
                    format_tokens(s.tokens.total())
                )
            } else {
                format!("{} · {ago}{note_tag}", s.repo)
            };
            ui.text(
                content,
                Label::new(&meta_line, f.tab, 10.0, p.muted),
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Px(14.0))
                    .pad(19.0, 0.0, 0.0, 0.0),
            );
            ui.column(
                card,
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Px(1.0))
                    .fill(p.line.alpha(85)),
            );

            ids.thread_rows.push((card, stripe, s.id.clone()));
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
