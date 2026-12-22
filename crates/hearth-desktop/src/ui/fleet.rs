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
        // "38 · 1 running", "+2 sub" when subagents are hidden.
        let lane_count = |total: usize, active: usize, hidden: usize| {
            let mut t = total.to_string();
            if active > 0 {
                t.push_str(&format!(" · {active} running"));
            }
            if hidden > 0 {
                t.push_str(&format!(" · +{hidden} sub"));
            }
            t
        };
        let g_hdr = lane_count(google_sessions.len(), g_active, g_hidden_subs);
        let a_hdr = lane_count(anthropic_sessions.len(), a_active, a_hidden_subs);
        let o_hdr = lane_count(other_sessions.len(), o_active, o_hidden_subs);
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
                let st_tone = Tone::of_status(&s.status);

                let row_fill = if selected {
                    p.selection
                } else if s.status.is_active() {
                    p.surface
                } else {
                    Color::TRANSPARENT
                };

                // A 2 px status stripe on running cards only; provider hue stays in the mark.
                let stripe_color = if s.status.is_active() { st_tone.colors(p).0 } else { Color::TRANSPARENT };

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
                let title = s.display_title();
                ui.text(
                    r1,
                    Label::new(&title, f.sans_semi, TEXT_UI, p.ink).ellipsis(Ellipsis::End),
                    Style::new().w(Len::Fill(1.0)),
                );
                if s.pinned {
                    pill(ui, r1, Tone::Neutral, "Pinned", p);
                }
                match s.lifecycle(now) {
                    SessionLifecycle::Archived => {
                        pill(ui, r1, Tone::Idle, "Archived", p);
                    }
                    SessionLifecycle::Stale => {
                        pill(ui, r1, Tone::Amber, "Stale", p);
                    }
                    _ => {}
                }
                // Hide status badge completely when Idle; show calm human verb when active/error.
                if !matches!(s.status, SessionStatus::Idle) {
                    let st_label = s.status.human_label();
                    if !st_label.is_empty() {
                        pill(ui, r1, st_tone, &st_label, p);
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
                    .map(|d| format!("{} · ", format_duration(d)))
                    .unwrap_or_default();
                let (tokens, updated) = (format_tokens(s.tokens.total()), s.updated_at);
                let images = if s.images.is_empty() { String::new() } else { format!(" · {} img", s.images.len()) };
                let meta = move |now: DateTime<Utc>| format!("{turn_str}{tokens} tok{images} · {}", format_ago(updated, now));
                let right_meta = ui.text(
                    r2,
                    Label::new(&meta(now), f.tab, TEXT_SECONDARY, p.muted).align(Align::End),
                    Style::new(),
                );
                clocks::keep(right_meta, now, meta);

                // Line 3: Latest message preview ONLY for active or selected rows
                if has_preview {
                    let preview = if let Some(doing) = s.work.doing.as_ref().filter(|_| self.is_working(s)) {
                        doing.clone()
                    } else if s.last_message.is_empty() {
                        "(no messages yet)".to_string()
                    } else {
                        let said = truncate_clean(&s.last_message, 120);
                        match s.last_role.as_str() {
                            "user" => match crate::format::harness_notice(&s.last_message) {
                                Some(notice) => notice,
                                None => format!("You: {said}"),
                            },
                            // "Tool: Read" says it already.
                            _ => said,
                        }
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
            if let Some(left) = sessions.len().checked_sub(MAX_SESSION_CARDS_PER_COL).filter(|&n| n > 0) {
                ui.text(
                    list_id,
                    Label::new(&format!("{left} more. Search or choose a project to see them."), f.sans, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End),
                    Style::new().w(Len::Fill(1.0)).pad(14.0, 12.0, 14.0, 12.0),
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
