use super::sidebar::format_branch_label;
#[allow(unused_imports)]
use super::*;

fn board_row_title(s: &SessionRecord) -> String {
    let title = s.display_title();
    let trimmed = title.trim();
    let untitled = trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("(untitled)")
        || trimmed.eq_ignore_ascii_case("untitled")
        || trimmed.eq_ignore_ascii_case("untitled session");
    if !untitled {
        return title;
    }
    let clean = |text: &str| -> Option<String> {
        let t = text.trim();
        if t.is_empty() {
            return None;
        }
        let line = hearth_core::harness_notice(t)
            .unwrap_or_else(|| truncate_clean(&crate::markdown::one_line(t), 120));
        (!line.is_empty()).then_some(line)
    };
    s.recent_messages
        .iter()
        .find_map(|m| clean(&m.text))
        .or_else(|| clean(&s.last_message))
        .unwrap_or_else(|| "New session".to_string())
}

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
            .filter(|s| s.provider == Provider::Google && self.matches_session_filters(s, true))
            .collect();
        let anthropic_sessions: Vec<&SessionRecord> = self
            .snapshot
            .all_sessions
            .iter()
            .filter(|s| s.provider == Provider::Anthropic && self.matches_session_filters(s, true))
            .collect();
        let other_sessions: Vec<&SessionRecord> = self
            .snapshot
            .all_sessions
            .iter()
            .filter(|s| !s.provider.is_subscription() && self.matches_session_filters(s, true))
            .collect();

        let g_active = google_sessions.iter().filter(|s| s.status.is_active()).count();
        let a_active = anthropic_sessions.iter().filter(|s| s.status.is_active()).count();
        let o_active = other_sessions.iter().filter(|s| s.status.is_active()).count();
        let folded = |mine: &dyn Fn(Provider) -> bool| {
            let agents = self.snapshot.all_sessions.iter().filter(|s| s.is_subagent && mine(s.provider));
            agents.filter(|s| self.matches_session_filters_inner(s, true, false, true) && !self.matches_session_filters(s, true)).count()
        };
        let g_hidden_subs = folded(&|p| p == Provider::Google);
        let a_hidden_subs = folded(&|p| p == Provider::Anthropic);
        let o_hidden_subs = folded(&|p| !p.is_subscription());
        // "38 · 1 running", then how many agents work under those.
        let lane_count = |total: usize, active: usize, hidden: usize| {
            let mut t = total.to_string();
            if active > 0 {
                t.push_str(&format!(" · {active} running"));
            }
            if hidden > 0 {
                t.push_str(&format!(" · +{hidden} agent{}", if hidden == 1 { "" } else { "s" }));
            }
            t
        };
        let g_hdr = lane_count(google_sessions.len(), g_active, g_hidden_subs);
        let a_hdr = lane_count(anthropic_sessions.len(), a_active, a_hidden_subs);
        let o_hdr = lane_count(other_sessions.len(), o_active, o_hidden_subs);
        ui.set_text(ids.col_google_count, &g_hdr);
        ui.set_text(ids.col_anthropic_count, &a_hdr);
        ui.set_text(ids.col_other_count, &o_hdr);

        self.sync_board_columns(ui, ids);

        let narrowed = self.filtering() || !self.search_query.trim().is_empty() || self.selected_repo.is_some();
        let build_col = |ui: &mut Ui,
                         list_id: Id,
                         sessions: &[&SessionRecord],
                         cards_out: &mut Vec<(Id, String)>,
                         context_targets: &mut HashMap<Id, ContextMenuTarget>| {
            if sessions.is_empty() {
                ui.text(
                    list_id,
                    Label::new(if narrowed { "No session fits the filters." } else { "No sessions yet." }, f.sans, TEXT_UI, p.muted),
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
                let title = board_row_title(s);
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
                        let said = truncate_clean(&crate::markdown::one_line(&s.last_message), 120);
                        match s.last_role.as_str() {
                            "user" => match hearth_core::harness_notice(&s.last_message) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use hearth_core::MessagePreview;

    fn msg(text: &str) -> MessagePreview {
        MessagePreview {
            role: "user".into(),
            text: text.into(),
            timestamp: None,
            tool_name: None,
        }
    }

    fn session(title: &str, recent: Vec<MessagePreview>, last: &str) -> SessionRecord {
        let mut s = tests_fixtures::make_session(
            "test-session",
            Provider::Google,
            "hearth",
            "Gemini 4 Neon",
            title,
            last,
            SessionStatus::Idle,
            60,
        );
        s.recent_messages = recent;
        s
    }

    #[test]
    fn board_row_title_keeps_real_and_custom_titles() {
        let real = session("Fix wind shader", vec![msg("First message")], "Last message");
        assert_eq!(board_row_title(&real), "Fix wind shader");

        let mut custom = session("(untitled)", vec![msg("First message")], "Last message");
        custom.custom_title = Some("Custom label".into());
        assert_eq!(board_row_title(&custom), "Custom label");
    }

    #[test]
    fn board_row_title_uses_first_message_for_untitled_variants() {
        for title in ["(untitled)", "untitled", "", "Untitled session"] {
            let s = session(
                title,
                vec![msg("   "), msg("## Check **build**\nplease"), msg("Second message")],
                "Last message",
            );
            assert_eq!(board_row_title(&s), "Check build please", "for title {title:?}");
        }

        let notice = session(
            "(untitled)",
            vec![msg("<task-notification><status>completed</status><summary>Quota report</summary></task-notification>")],
            "",
        );
        assert_eq!(board_row_title(&notice), "Task finished: Quota report · completed");
    }

    #[test]
    fn board_row_title_falls_back_to_last_message_then_new_session() {
        let from_last = session("(untitled)", Vec::new(), "Audit **search** ranking");
        assert_eq!(board_row_title(&from_last), "Audit search ranking");

        let blank_recent = session("Untitled session", vec![msg("  "), msg("###")], "Fallback message");
        assert_eq!(board_row_title(&blank_recent), "Fallback message");

        let empty = session("(untitled)", vec![msg("  ")], "  ");
        assert_eq!(board_row_title(&empty), "New session");

        let none = session("", Vec::new(), "");
        assert_eq!(board_row_title(&none), "New session");
    }

    fn collect_texts(ui: &Ui, id: Id, out: &mut Vec<String>) {
        if matches!(ui.nodes[id].kind, Kind::Text(_)) {
            out.push(ui.nodes[id].text().to_string());
        }
        for &child in &ui.nodes[id].children {
            collect_texts(ui, child, out);
        }
    }

    #[test]
    fn fleet_view_renders_fallback_titles_on_board_cards() {
        let mut snap = tests_fixtures::multi_repo_snapshot();
        for s in &mut snap.all_sessions {
            match s.id.as_str() {
                "agy-lore-0002" => {
                    s.title = "(untitled)".into();
                    s.recent_messages = vec![msg("First prompt in lore")];
                    s.last_message = "Later reply".into();
                }
                "claude-scratch-0004" => {
                    s.title = "Untitled session".into();
                    s.recent_messages.clear();
                    s.last_message.clear();
                }
                _ => {}
            }
        }

        let (mut ui, mut ids, mut state) = build(snap);
        state.switch_view(&mut ui, &mut ids, ViewMode::Fleet);
        assert_eq!(ids.session_cards.len(), 4);

        let card_texts = |session_id: &str| {
            let &(card, _) = ids
                .session_cards
                .iter()
                .find(|(_, id)| id == session_id)
                .expect("board card present");
            let mut out = Vec::new();
            collect_texts(&ui, card, &mut out);
            out
        };

        let real = card_texts("agy-parrots-0001");
        assert!(real.iter().any(|t| t == "Paint plaza foliage"), "{real:?}");

        let lore = card_texts("agy-lore-0002");
        assert!(lore.iter().any(|t| t == "First prompt in lore"), "{lore:?}");
        assert!(!lore.iter().any(|t| t.eq_ignore_ascii_case("(untitled)")), "{lore:?}");

        let scratch = card_texts("claude-scratch-0004");
        assert!(scratch.iter().any(|t| t == "New session"), "{scratch:?}");
        assert!(!scratch.iter().any(|t| t.eq_ignore_ascii_case("untitled session")), "{scratch:?}");
    }
}
