#[allow(unused_imports)]
use super::*;

impl RelayUiState {
    pub fn refresh_inspector(&mut self, ui: &mut Ui, ids: &mut Ids) {
        let p = self.palette;
        let f = fonts();
        let now = Utc::now();

        let session_switched = self.ensure_history_loaded_or_queued();

        let actual_feed_w = ui.nodes[ids.insp_messages_list].rect.w;
        let feed_list_w = if actual_feed_w > 60.0 {
            actual_feed_w
        } else {
            let aux_w = if self.show_aux_pane { 277.0 } else { 0.0 };
            let win_w = if ui.size.0 > 400.0 { ui.size.0 } else { 1420.0 };
            (win_w - 265.0 - aux_w).max(320.0)
        };
        self.last_feed_w = feed_list_w;
        let feed_inner_w = (feed_list_w - 40.0).max(200.0);

        ui.clear(ids.insp_messages_list);
        ids.btn_hist_older = None;
        ids.btn_hist_oldest = None;
        ids.btn_hist_newer = None;
        ids.btn_hist_latest = None;
        ids.btn_hist_toggle_tools = None;
        ids.message_link_buttons.clear();
        ids.message_copy_buttons.clear();
        ids.feed_thumb_canvases.clear();
        ids.image_preview_buttons.clear();

        let sel_opt = self.selected_session().cloned();
        if let Some(sel) = sel_opt {
            let (prov_accent, _, _) = provider_colors(sel.provider, &p);
            let (st_ink, st_bg) = status_colors(&sel.status, &p);

            self.insp_provider_state.set(Some(sel.provider));
            ui.mark_dirty(ids.insp_brand_icon);
            ui.mark_dirty(ids.insp_target_icon);

            ui.set_text(ids.insp_model, &sel.model);
            let repo_branch = match &sel.branch {
                Some(br) if !br.is_empty() => format!("{} ({br})", sel.repo),
                _ => sel.repo.clone(),
            };
            ui.set_text(ids.insp_repo_badge, &repo_branch);
            ui.set_text(ids.insp_status_badge, &sel.status.badge());
            ui.set_color(ids.insp_status_badge, st_ink);
            ui.set_fill(ids.insp_status_badge, Some(st_bg));
            crate::pr_badge::show_header(ui, &ids.pr_header, self.pr_badges.for_session(&sel), &p);

            let turn_str = sel
                .last_turn_secs
                .map(format_duration)
                .unwrap_or_else(|| "-".to_string());
            let meta_line = format!(
                "{}  ·  id:{}  ·  turns:{}  ·  last:{}  ·  active:{}",
                truncate_clean(&sel.title, 64),
                sel.short_id(),
                sel.turn_count,
                turn_str,
                format_duration(sel.active_secs),
            );
            ui.set_text(ids.insp_meta, &meta_line);

            ui.set_text(
                ids.insp_target_label,
                &format!(
                    "Replying to: {} · {} ({})",
                    sel.repo,
                    truncate_clean(&sel.model, 32),
                    sel.short_id()
                ),
            );
            ui.set_color(ids.insp_target_label, p.ink);

            let (handoff_label, handoff_accent) = match sel.provider.other() {
                Provider::Google => ("Handoff → Gemini · Ctrl+H", p.google),
                Provider::Anthropic => ("Handoff → Claude · Ctrl+H", p.anthropic),
            };
            ui.set_text(ids.btn_handoff, handoff_label);
            ui.set_color(ids.btn_handoff, handoff_accent);
            ui.set_border(ids.btn_handoff, Some((1.0, handoff_accent.alpha(135))));

            // Determine whether we have an active paged history window for this session
            let hist_for_sel = self
                .active_history
                .as_ref()
                .filter(|h| h.session_id == sel.id);

            // Top history navigation & memory-window bar (whenever backed by a transcript file)
            if let Some(hist) = hist_for_sel {
                let top_bar = ui.row(
                    ids.insp_messages_list,
                    Style::new()
                        .w(Len::Fill(1.0))
                        .h(Len::Px(36.0))
                        .pad(10.0, 6.0, 10.0, 6.0)
                        .gap(6.0)
                        .cross(Align::Center)
                        .radius(2.0)
                        .fill(p.surface)
                        .border(1.0, p.line),
                );
                if hist.has_older && !hist.loading {
                    let b_older = ui.button(
                        top_bar,
                        btn(
                            &format!("↑ Load older ({HISTORY_PAGE_SIZE})"),
                            f.sans_med,
                            11.0,
                            p.ink,
                            p.surface_hover,
                        ),
                        Style::new()
                            .h(Len::Px(24.0))
                            .pad(9.0, 0.0, 9.0, 0.0)
                            .radius(2.0)
                            .fill(p.surface_alt)
                            .border(1.0, p.line),
                    );
                    let b_oldest = ui.button(
                        top_bar,
                        btn("⤒ Start", f.sans_med, 11.0, p.body, p.surface_hover),
                        Style::new()
                            .h(Len::Px(24.0))
                            .pad(8.0, 0.0, 8.0, 0.0)
                            .radius(2.0)
                            .fill(p.bg)
                            .border(1.0, p.line),
                    );
                    ids.btn_hist_older = Some(b_older);
                    ids.btn_hist_oldest = Some(b_oldest);
                }

                let status_str = if hist.loading {
                    "Loading history chunk from disk…".to_string()
                } else if let Some(err) = &hist.error {
                    format!("History read error: {}", truncate_clean(err, 64))
                } else if hist.has_older {
                    format!(
                        "{} msgs in window · {} earlier on disk",
                        hist.messages.len(),
                        fmt_bytes(hist.start_offset)
                    )
                } else {
                    format!("Beginning of session · {} msgs", hist.messages.len())
                };
                ui.text(
                    top_bar,
                    Label::new(&status_str, f.tab, 10.5, p.muted).ellipsis(Ellipsis::End),
                    Style::new().w(Len::Fill(1.0)),
                );

                let tools_label = if self.show_history_tools {
                    "Tools: On"
                } else {
                    "Tools: Hidden"
                };
                let b_tools = ui.button(
                    top_bar,
                    btn(
                        tools_label,
                        f.tab_med,
                        10.5,
                        if self.show_history_tools { p.body } else { p.amber },
                        p.surface_hover,
                    ),
                    Style::new()
                        .h(Len::Px(24.0))
                        .pad(8.0, 0.0, 8.0, 0.0)
                        .radius(2.0)
                        .fill(if self.show_history_tools { p.bg } else { p.amber_bg })
                        .border(1.0, p.line),
                );
                ids.btn_hist_toggle_tools = Some(b_tools);
            }

            // Build unified slice of messages to render (either paged disk window or quick recent fallback)
            let use_paged = hist_for_sel.is_some_and(|h| !h.messages.is_empty() || !h.loading);
            let prov = sel.provider;
            let model_short = truncate_clean(&sel.model, 36);
            let mut needed_thumbs: Vec<PathBuf> = Vec::new();
            let thumbs_ref = Rc::clone(&self.thumbs_shared);

            let rendered_count = if use_paged {
                let msgs = &self.active_history.as_ref().unwrap().messages;
                for msg in msgs {
                    render_inspector_message(
                        ui,
                        ids,
                        &p,
                        &f,
                        now,
                        prov,
                        prov_accent,
                        &model_short,
                        &msg.role,
                        &msg.text,
                        msg.timestamp,
                        msg.tool_name.as_deref(),
                        feed_inner_w,
                        &thumbs_ref,
                        &mut needed_thumbs,
                    );
                }
                msgs.len()
            } else {
                let start = sel.recent_messages.len().saturating_sub(18);
                let mut count = 0usize;
                for msg in &sel.recent_messages[start..] {
                    if !self.show_history_tools && msg.role == "tool" {
                        continue;
                    }
                    render_inspector_message(
                        ui,
                        ids,
                        &p,
                        &f,
                        now,
                        prov,
                        prov_accent,
                        &model_short,
                        &msg.role,
                        &msg.text,
                        msg.timestamp,
                        msg.tool_name.as_deref(),
                        feed_inner_w,
                        &thumbs_ref,
                        &mut needed_thumbs,
                    );
                    count += 1;
                }
                count
            };
            for path in needed_thumbs {
                self.request_thumbnail(&path);
            }

            if rendered_count == 0 && self.shown_run().is_none() {
                ui.text(
                    ids.insp_messages_list,
                    Label::new("Transcript has no captured messages yet.", f.sans, 12.5, p.muted),
                    Style::new()
                        .w(Len::Fill(1.0))
                        .h(Len::Px(32.0))
                        .pad(4.0, 8.0, 4.0, 8.0),
                );
            }

            // Bottom history bar (ONLY when paged back in history and newer messages live on disk)
            if let Some(hist) = self.active_history.as_ref().filter(|h| h.session_id == sel.id) {
                if hist.has_newer && !hist.loading {
                    let bot_bar = ui.row(
                        ids.insp_messages_list,
                        Style::new()
                            .w(Len::Fill(1.0))
                            .h(Len::Px(36.0))
                            .pad(10.0, 6.0, 10.0, 6.0)
                            .gap(6.0)
                            .cross(Align::Center)
                            .radius(2.0)
                            .fill(p.surface)
                            .border(1.0, p.line),
                    );
                    let b_newer = ui.button(
                        bot_bar,
                        btn(
                            &format!("↓ Load newer ({HISTORY_PAGE_SIZE})"),
                            f.sans_med,
                            11.0,
                            p.ink,
                            p.surface_hover,
                        ),
                        Style::new()
                            .h(Len::Px(24.0))
                            .pad(9.0, 0.0, 9.0, 0.0)
                            .radius(2.0)
                            .fill(p.surface_alt)
                            .border(1.0, p.line),
                    );
                    let b_latest = ui.button(
                        bot_bar,
                        btn("⤓ Latest", f.sans_med, 11.0, p.accent, p.surface_hover),
                        Style::new()
                            .h(Len::Px(24.0))
                            .pad(8.0, 0.0, 8.0, 0.0)
                            .radius(2.0)
                            .fill(p.ember_soft)
                            .border(1.0, p.accent.alpha(135)),
                    );
                    let remaining_newer = hist.file_len.saturating_sub(hist.end_offset);
                    ui.text(
                        bot_bar,
                        Label::new(
                            &format!("{} newer on disk", fmt_bytes(remaining_newer)),
                            f.tab,
                            10.5,
                            p.muted,
                        )
                        .align(Align::End),
                        Style::new().w(Len::Fill(1.0)),
                    );
                    ids.btn_hist_newer = Some(b_newer);
                    ids.btn_hist_latest = Some(b_latest);
                }
            }

            if session_switched {
                set_list_scroll(ui, ids.insp_messages_list, 1e9_f32);
            }
        } else {
            self.insp_provider_state.set(None);
            ui.mark_dirty(ids.insp_brand_icon);
            ui.mark_dirty(ids.insp_target_icon);

            let (target_repo, _) = self.active_repo_for_new_session();
            ui.set_text(
                ids.insp_target_label,
                &format!("Starting new session in {target_repo}"),
            );
            ui.set_color(ids.insp_target_label, p.muted);
            ui.set_text(ids.insp_model, "No session selected");
            ui.set_text(ids.insp_repo_badge, &target_repo);
            ui.set_text(ids.insp_status_badge, "IDLE");
            ui.set_color(ids.insp_status_badge, p.muted);
            ui.set_fill(ids.insp_status_badge, Some(p.idle_bg));
            crate::pr_badge::show_header(ui, &ids.pr_header, None, &p);
            ui.set_text(
                ids.insp_meta,
                "Pick a thread on the left, open Fleet (Ctrl+2), or start a new session below.",
            );
            ui.set_text(ids.btn_handoff, "Handoff → Other · Ctrl+H");
            ui.set_border(ids.btn_handoff, Some((1.0, p.line)));
            ui.set_color(ids.btn_handoff, p.muted);
            if self.shown_run().is_none() {
                ui.text(
                    ids.insp_messages_list,
                    Label::new("No messages to display.", f.sans, 12.5, p.muted),
                    Style::new().pad(4.0, 8.0, 4.0, 8.0),
                );
            }
        }

        // Keep persistent live ember strip, queue tray (scoped to selected session!), permission bar & perm chip synced
        self.refresh_live_strip(ui, ids);
        self.refresh_queue_tray(ui, ids);
        self.refresh_permission_bar(ui, ids);
        self.refresh_question_panel(ui, ids);
        self.sync_perm_mode_button(ui, ids);
    }


    // -------------------------------------------------------------------------
    // Modern Hearth Live Ember Pulse (updates in-place — ZERO message list rebuild!)
    // -------------------------------------------------------------------------
    pub fn refresh_live_strip(&self, ui: &mut Ui, ids: &Ids) {
        if let Some(run) = self.shown_run() {
            ui.set_visible(ids.live_run_strip, true);
            ui.set_text(ids.live_run_label, &run.strip_text());
            if run.is_stopping() {
                ui.set_text(ids.btn_stop_run, "Stopping…");
            } else {
                ui.set_text(ids.btn_stop_run, &crate::stop_key::stop_button_label());
            }

            let trimmed = run.stream_text.trim();
            if trimmed.is_empty() {
                ui.set_visible(ids.live_run_preview, false);
            } else {
                let tail_line = trimmed
                    .lines()
                    .rev()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or(trimmed);
                ui.set_text(ids.live_run_preview, &truncate_clean(tail_line, 128));
                ui.set_visible(ids.live_run_preview, true);
            }
            ui.mark_dirty(ids.live_run_dots);
        } else {
            ui.set_visible(ids.live_run_strip, false);
            ui.set_visible(ids.live_run_preview, false);
        }
    }

    pub fn tick_live_animation(&self, ui: &mut Ui, ids: &Ids) {
        if self.shown_run().is_some() && self.view == ViewMode::Focus && !self.lightbox_open {
            let next = (self.live_anim_phase.get() + 0.34) % (std::f32::consts::TAU * 4.0);
            self.live_anim_phase.set(next);
            ui.mark_dirty(ids.live_run_dots);
            self.refresh_live_strip(ui, ids);
        }
    }

}

pub(super) fn get_list_scroll(ui: &Ui, list_id: Id) -> f32 {
    match ui.nodes[list_id].kind {
        Kind::List { scroll, .. } => scroll,
        _ => 0.0,
    }
}

pub(super) fn is_list_near_bottom(ui: &Ui, list_id: Id) -> bool {
    let view_h = ui.nodes[list_id].rect.h;
    match ui.nodes[list_id].kind {
        Kind::List { scroll, content, .. } => {
            if content <= view_h + 1.0 {
                true
            } else {
                let max_scroll = (content - view_h).max(0.0);
                scroll + 48.0 >= max_scroll
            }
        }
        _ => true,
    }
}

pub(super) fn set_list_scroll(ui: &mut Ui, list_id: Id, to: f32) {
    if let Kind::List { scroll, .. } = &mut ui.nodes[list_id].kind {
        *scroll = to.max(0.0);
    }
    ui.mark_dirty(list_id);
}
