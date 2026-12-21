use super::sidebar::format_branch_label;
#[allow(unused_imports)]
use super::*;

impl RelayUiState {
    pub fn refresh_fleet_view(&self, ui: &mut Ui, ids: &mut Ids) {
        let p = &self.palette;
        let f = fonts();
        let now = Utc::now();

        let prev_g = get_list_scroll(ui, ids.list_google);
        let prev_a = get_list_scroll(ui, ids.list_anthropic);
        let prev_o = get_list_scroll(ui, ids.list_other);
        ui.clear(ids.list_google);
        ui.clear(ids.list_anthropic);
        ui.clear(ids.list_other);
        ids.prune_context_targets(ui);
        ids.session_cards.clear();

        let google_sessions: Vec<&SessionRecord> = self
            .snapshot
            .all_sessions
            .iter()
            .filter(|s| s.provider == Provider::Google && self.matches_session_filters(s, false))
            .collect();
        let anthropic_sessions: Vec<&SessionRecord> = self
            .snapshot
            .all_sessions
            .iter()
            .filter(|s| s.provider == Provider::Anthropic && self.matches_session_filters(s, false))
            .collect();
        let other_sessions: Vec<&SessionRecord> = self
            .snapshot
            .all_sessions
            .iter()
            .filter(|s| !s.provider.is_subscription() && self.matches_session_filters(s, false))
            .collect();

        let g_active = google_sessions.iter().filter(|s| s.status.is_active()).count();
        let a_active = anthropic_sessions.iter().filter(|s| s.status.is_active()).count();
        let o_active = other_sessions.iter().filter(|s| s.status.is_active()).count();
        let g_hidden_subs = if self.show_subagents {
            0
        } else {
            self.snapshot
                .all_sessions
                .iter()
                .filter(|s| {
                    s.provider == Provider::Google
                        && s.is_subagent
                        && self.matches_session_filters_inner(s, false, false, true)
                })
                .count()
        };
        let a_hidden_subs = if self.show_subagents {
            0
        } else {
            self.snapshot
                .all_sessions
                .iter()
                .filter(|s| {
                    s.provider == Provider::Anthropic
                        && s.is_subagent
                        && self.matches_session_filters_inner(s, false, false, true)
                })
                .count()
        };
        let o_hidden_subs = if self.show_subagents {
            0
        } else {
            self.snapshot
                .all_sessions
                .iter()
                .filter(|s| {
                    !s.provider.is_subscription()
                        && s.is_subagent
                        && self.matches_session_filters_inner(s, false, false, true)
                })
                .count()
        };
        let g_hdr = if g_hidden_subs > 0 {
            format!("{g_active} active / {} (+{g_hidden_subs} sub)", google_sessions.len())
        } else {
            format!("{g_active} active / {} total", google_sessions.len())
        };
        let a_hdr = if a_hidden_subs > 0 {
            format!("{a_active} active / {} (+{a_hidden_subs} sub)", anthropic_sessions.len())
        } else {
            format!("{a_active} active / {} total", anthropic_sessions.len())
        };
        let o_hdr = if o_hidden_subs > 0 {
            format!("{o_active} active / {} (+{o_hidden_subs} sub)", other_sessions.len())
        } else {
            format!("{o_active} active / {} total", other_sessions.len())
        };
        ui.set_text(ids.col_google_count, &g_hdr);
        ui.set_text(ids.col_anthropic_count, &a_hdr);
        ui.set_text(ids.col_other_count, &o_hdr);

        let show_g = matches!(self.provider_filter, ProviderFilter::Both | ProviderFilter::Google);
        let show_a = matches!(self.provider_filter, ProviderFilter::Both | ProviderFilter::Anthropic);
        let show_o = self.provider_filter == ProviderFilter::Other
            || (self.provider_filter == ProviderFilter::Both && !other_sessions.is_empty());
        ui.set_visible(ids.col_google, show_g);
        ui.set_visible(ids.col_anthropic, show_a);
        ui.set_visible(ids.col_divider, show_g && show_a);
        ui.set_visible(ids.col_other, show_o);
        ui.set_visible(ids.col_divider_other, show_o && (show_g || show_a));

        let build_col = |ui: &mut Ui,
                         list_id: Id,
                         sessions: &[&SessionRecord],
                         cards_out: &mut Vec<(Id, String)>,
                         context_targets: &mut HashMap<Id, ContextMenuTarget>| {
            if sessions.is_empty() {
                ui.text(
                    list_id,
                    Label::new("No sessions for current filter.", f.sans, TEXT_UI, p.muted),
                    Style::new().pad(14.0, 12.0, 14.0, 12.0),
                );
                return;
            }
            for s in sessions.iter().take(MAX_SESSION_CARDS_PER_COL) {
                let selected = self.selected_session_id.as_deref() == Some(s.id.as_str());
                let (prov_accent, _, _) = provider_colors(s.provider, p);
                let (st_ink, st_bg) = status_colors(&s.status, p);

                let row_fill = if selected {
                    p.selection
                } else if s.status.is_active() {
                    p.surface
                } else {
                    Color::TRANSPARENT
                };

                let stripe_color = if selected {
                    prov_accent
                } else if s.status.is_active() {
                    match s.status {
                        SessionStatus::Answering | SessionStatus::ToolUse(_) => p.green,
                        _ => prov_accent,
                    }
                } else {
                    Color::TRANSPARENT
                };

                // Calm full-width borderless hairline row (2 lines idle, 3 lines when active/selected)
                // Explicit pixel heights skip Hyperpane's `measure()` during scrolling -> O(1) layout!
                let has_preview = s.status.is_active() || selected;
                let card_h = if has_preview { 92.0 } else { 69.0 };
                let card = ui.column(
                    list_id,
                    Style::new()
                        .w(Len::Fill(1.0))
                        .h(Len::Px(card_h))
                        .fill(row_fill)
                        .clickable(),
                );
                let inner = ui.row(
                    card,
                    Style::new().w(Len::Fill(1.0)).h(Len::Px(card_h - 1.0)),
                );
                ui.column(
                    inner,
                    Style::new()
                        .w(Len::Px(2.0))
                        .h(Len::Fill(1.0))
                        .fill(stripe_color),
                );
                let content = ui.column(
                    inner,
                    Style::new()
                        .w(Len::Fill(1.0))
                        .h(Len::Px(card_h - 1.0))
                        .pad(14.0, 12.0, 14.0, 12.0)
                        .gap(5.0),
                );

                // Line 1: Official brand logo + Bold Title + Compact status badge
                let r1 = ui.row(
                    content,
                    Style::new()
                        .w(Len::Fill(1.0))
                        .h(Len::Px(20.0))
                        .cross(Align::Center)
                        .gap(8.0),
                );
                let prov = s.provider;
                ui.custom(
                    r1,
                    Rc::new(move |c: &mut dyn Canvas, r: Rect| {
                        draw_provider_logo(c, r, prov);
                    }),
                    Style::new().size(14.0, 14.0),
                );
                if !prov.is_subscription() {
                    let (_, prov_soft, _) = provider_colors(prov, p);
                    ui.text(
                        r1,
                        Label::new(prov.short_tag(), f.tab_bold, TEXT_HEADER, prov_accent),
                        Style::new()
                            .pad(5.0, 1.5, 5.0, 1.5)
                            .radius(RADII.badge)
                            .fill(prov_soft),
                    );
                }
                let title = s.display_title();
                ui.text(
                    r1,
                    Label::new(&title, f.sans_semi, TEXT_UI, p.ink).ellipsis(Ellipsis::End),
                    Style::new().w(Len::Fill(1.0)),
                );
                if s.pinned {
                    ui.text(
                        r1,
                        Label::new("PIN", f.tab_bold, TEXT_HEADER, p.accent),
                        Style::new()
                            .pad(5.0, 2.0, 5.0, 2.0)
                            .radius(RADII.control)
                            .fill(p.ember_soft),
                    );
                }
                match s.lifecycle(now) {
                    SessionLifecycle::Archived => {
                        ui.text(
                            r1,
                            Label::new("ARCHIVED", f.tab_med, TEXT_HEADER, p.muted),
                            Style::new()
                                .pad(5.0, 2.0, 5.0, 2.0)
                                .radius(RADII.control)
                                .fill(p.idle_bg),
                        );
                    }
                    SessionLifecycle::Stale => {
                        ui.text(
                            r1,
                            Label::new("STALE", f.tab_med, TEXT_HEADER, p.amber),
                            Style::new()
                                .pad(5.0, 2.0, 5.0, 2.0)
                                .radius(RADII.control)
                                .fill(p.amber_bg),
                        );
                    }
                    _ => {}
                }
                // Hide status badge completely when Idle; show calm human verb when active/error.
                if !matches!(s.status, SessionStatus::Idle) {
                    let st_label = s.status.human_label();
                    if !st_label.is_empty() {
                        ui.text(
                            r1,
                            Label::new(&st_label, f.sans_med, TEXT_SECONDARY, st_ink),
                            Style::new()
                                .pad(7.0, 2.0, 7.0, 2.0)
                                .radius(RADII.badge)
                                .fill(st_bg),
                        );
                    }
                }

                // Line 2: repo · branch · Model  <--->  turn · tokens · ago
                let r2 = ui.row(
                    content,
                    Style::new()
                        .w(Len::Fill(1.0))
                        .h(Len::Px(18.0))
                        .pad(22.0, 0.0, 0.0, 0.0)
                        .cross(Align::Center)
                        .gap(10.0),
                );
                let repo_branch = match format_branch_label(s.branch.as_deref()) {
                    Some(br) => format!("{} · {br}", s.repo),
                    None => s.repo.clone(),
                };
                let left_meta = format!("{repo_branch} · {}", truncate_clean(&crate::run_menus::model_display_name(&s.model), 28));
                ui.text(
                    r2,
                    Label::new(&left_meta, f.sans, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End),
                    Style::new().w(Len::Fill(1.0)),
                );
                // The Inspector's rule: Hearth's own run of the last turn counts when the transcript saw less.
                let turn_str = super::inspector::session_times(s, &self.snapshot.ledger_runs)
                    .0
                    .map(format_duration)
                    .unwrap_or_else(|| "-".to_string());
                let ago_str = format_ago(s.updated_at, now);
                let right_meta = if s.images.is_empty() {
                    format!("{turn_str} · {} tok · {ago_str}", format_tokens(s.tokens.total()))
                } else {
                    format!(
                        "{turn_str} · {} tok · {} img · {ago_str}",
                        format_tokens(s.tokens.total()),
                        s.images.len()
                    )
                };
                ui.text(
                    r2,
                    Label::new(&right_meta, f.tab, TEXT_SECONDARY, p.muted).align(Align::End),
                    Style::new(),
                );

                // Line 3: Latest message preview ONLY for active or selected rows
                if has_preview {
                    let preview = if s.last_message.is_empty() {
                        "(no messages yet)".to_string()
                    } else {
                        format!("{}: {}", s.last_role, truncate_clean(&s.last_message, 120))
                    };
                    ui.text(
                        content,
                        Label::new(&preview, f.sans, TEXT_SECONDARY, p.body).ellipsis(Ellipsis::End),
                        Style::new()
                            .w(Len::Fill(1.0))
                            .h(Len::Px(18.0))
                            .pad(22.0, 0.0, 0.0, 0.0),
                    );
                }

                // Crisp 1px bottom hairline separator
                ui.column(
                    card,
                    Style::new()
                        .w(Len::Fill(1.0))
                        .h(Len::Px(1.0))
                        .fill(p.line),
                );

                cards_out.push((card, s.id.clone()));
                context_targets.insert(
                    card,
                    ContextMenuTarget::BoardCard {
                        session_id: s.id.clone(),
                    },
                );
            }
        };

        build_col(ui, ids.list_google, &google_sessions, &mut ids.session_cards, &mut ids.context_targets);
        build_col(ui, ids.list_anthropic, &anthropic_sessions, &mut ids.session_cards, &mut ids.context_targets);
        build_col(ui, ids.list_other, &other_sessions, &mut ids.session_cards, &mut ids.context_targets);
        set_list_scroll(ui, ids.list_google, prev_g);
        set_list_scroll(ui, ids.list_anthropic, prev_a);
        set_list_scroll(ui, ids.list_other, prev_o);
    }

}
