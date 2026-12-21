#[allow(unused_imports)]
use super::*;
use hearth_core::delegation::{lead_tree, DEFAULT_MAX_DEPTH};

/// How long a background-tasks scan stays fresh before the next inspector refresh asks for another.
const BG_TASKS_RESCAN: std::time::Duration = std::time::Duration::from_secs(3);

/// What became of a message sent from Hearth to a session open in another app.
fn sent_note(m: &hearth_core::mailbox::AgentMessage) -> String {
    match m.read_at {
        Some(at) => format!("sent from Hearth, read at {}", at.with_timezone(&chrono::Local).format("%H:%M")),
        None => "sent from Hearth, waits for its next turn".to_string(),
    }
}

impl RelayUiState {
    /// Keeps the messages the person sent from Hearth; the feed is drawn again when one was added or read.
    pub fn set_sent_mail(&mut self, mail: Vec<hearth_core::mailbox::AgentMessage>) {
        if mail != self.sent_mail {
            self.sent_mail = mail;
            self.selected_sig = 0;
        }
    }

    pub fn refresh_inspector(&mut self, ui: &mut Ui, ids: &mut Ids) {
        let p = self.palette;
        let f = fonts();
        let now = Utc::now();

        #[cfg(test)]
        {
            self.feed_builds += 1;
        }
        let session_switched = self.ensure_history_loaded_or_queued();
        if session_switched {
            self.subagents_expanded = None;
            self.subagents_show_all = false;
            self.bg_tasks_expanded = None;
        }
        let prev_scroll = get_list_scroll(ui, ids.insp_messages_list);
        let was_near_bottom = is_list_near_bottom(ui, ids.insp_messages_list);

        let actual_feed_w = unzoom(ui.nodes[ids.insp_messages_list].rect.w);
        let feed_list_w = if actual_feed_w > 60.0 {
            actual_feed_w
        } else {
            let aux_w = if self.show_aux_pane { 277.0 } else { 0.0 };
            let win_w = if ui.size.0 > 400.0 { unzoom(ui.size.0) } else { 1420.0 };
            (win_w - 265.0 - aux_w).max(320.0)
        };
        self.last_feed_w = feed_list_w;
        // Centered Claude/T3/Codex reading measure (~780px max on wide screens, 24px min on narrow)
        let measure_pad_x = ((feed_list_w - 780.0) * 0.5).clamp(24.0, 220.0);
        ui.nodes[ids.insp_messages_list].style.pad = [measure_pad_x, 18.0, measure_pad_x, 18.0];
        ui.nodes[ids.composer_wrap].style.pad = [measure_pad_x, 6.0, measure_pad_x, 16.0];
        ui.mark_dirty(ids.composer_wrap);
        let feed_inner_w = (feed_list_w - measure_pad_x * 2.0).max(200.0);

        ui.clear(ids.insp_messages_list);
        ids.prune_context_targets(ui);
        ids.btn_hist_older = None;
        ids.btn_hist_oldest = None;
        ids.btn_hist_newer = None;
        ids.btn_hist_latest = None;
        ids.btn_hist_toggle_tools = None;
        ids.message_link_buttons.clear();
        ids.message_copy_buttons.clear();
        ids.btn_feed_back_to_parent = None;
        ids.subagent_open_buttons.clear();
        ids.team_clicks.clear();
        ids.btn_toggle_subagents = None;
        ids.btn_subagents_show_all = None;
        ids.feed_thumb_canvases.clear();
        ids.image_preview_buttons.clear();

        let sel_opt = self.selected_session().cloned();
        if let Some(sel) = sel_opt {
            self.insp_provider_state.set(Some(sel.provider));
            ui.set_visible(
                ids.btn_back_to_parent,
                sel.parent_session_id.as_deref().is_some_and(|p| p != sel.id),
            );
            ui.mark_dirty(ids.insp_brand_icon);
            ui.mark_dirty(ids.insp_target_icon);

            ui.set_text(ids.insp_model, &sel.display_title());
            let (repo_label, repo_ink, repo_bg) = match sel.branch.as_deref() {
                Some(br) if br.starts_with("hearth/") => {
                    (format!("⎇ {br}"), p.ember_bright, p.ember_soft)
                }
                Some(br) if !br.is_empty() => {
                    (format!("{} · {br}", sel.repo), p.body, p.surface)
                }
                _ => (sel.repo.clone(), p.body, p.surface),
            };
            ui.set_text(ids.insp_repo_badge, &repo_label);
            ui.set_color(ids.insp_repo_badge, repo_ink);
            ui.set_fill(ids.insp_repo_badge, Some(repo_bg));

            let status_label = sel.status.human_label();
            if status_label.is_empty() {
                ui.set_visible(ids.insp_status_badge, false);
            } else {
                let (st_ink, st_bg) = calm_status_colors(&sel.status, &p);
                ui.set_visible(ids.insp_status_badge, true);
                ui.set_text(ids.insp_status_badge, &status_label);
                ui.set_color(ids.insp_status_badge, st_ink);
                ui.set_fill(ids.insp_status_badge, Some(st_bg));
            }
            crate::pr_badge::show_header(ui, &ids.pr_header, self.pr_badges.for_session(&sel), &p);

            let meta_line = format!(
                "{} · {} turns · {} active",
                truncate_clean(&crate::run_menus::model_display_name(&sel.model), 32),
                sel.turn_count,
                format_duration(sel.active_secs),
            );
            ui.set_text(ids.insp_meta, &meta_line);

            let target_line = match sel.branch.as_deref() {
                Some(br) if !br.is_empty() => {
                    format!("{} · {br} · {}", sel.repo, truncate_clean(&crate::run_menus::model_display_name(&sel.model), 32))
                }
                _ => format!("{} · {}", sel.repo, truncate_clean(&crate::run_menus::model_display_name(&sel.model), 32)),
            };
            ui.set_text(ids.insp_target_label, &target_line);
            ui.set_color(ids.insp_target_label, p.ink);
            self.refresh_elsewhere(ui, ids);

            let target = sel.provider.other();
            let handoff_name = match target {
                Provider::Google => "Gemini",
                Provider::Anthropic => "Claude",
                Provider::OpenCode => "OpenCode",
                Provider::OpenRouter => "OpenRouter",
                Provider::Mistral => "Mistral",
                Provider::Groq => "Groq",
                Provider::GoogleApi => "AI Studio",
            };
            ui.set_text(ids.btn_handoff, &format!("Hand off → {handoff_name}"));
            // A neutral button: the provider's hue stays in marks.
            ui.set_color(ids.btn_handoff, p.body);
            ui.set_fill(ids.btn_handoff, Some(p.surface_alt));
            ui.set_border(ids.btn_handoff, Some((1.0, p.line)));

            // Compact clickable breadcrumb back to parent session when viewing a subagent
            if let Some(pid) = sel.parent_session_id.as_deref().filter(|p| *p != sel.id) {
                if let Some(parent) = self.snapshot.find_session(pid) {
                    let parent_title = truncate_clean(&parent.display_title(), 64);
                    let label_text = format!("← Back to parent: {parent_title}");
                    let bc_row = ui.row(
                        ids.insp_messages_list,
                        Style::new()
                            .w(Len::Fill(1.0))
                            .h(Len::Px(32.0))
                            .pad(10.0, 0.0, 10.0, 0.0)
                            .gap(6.0)
                            .cross(Align::Center)
                            .radius(RADII.card)
                            .fill(p.surface)
                            .border(1.0, p.line)
                            .clickable(),
                    );
                    ui.set_name(bc_row, &label_text);
                    ui.text(
                        bc_row,
                        Label::new(&label_text, f.sans_med, TEXT_UI, p.accent).ellipsis(Ellipsis::End),
                        Style::new().w(Len::Fill(1.0)),
                    );
                    ids.btn_feed_back_to_parent = Some((bc_row, pid.to_string()));
                }
            }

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
                        .pad(12.0, 6.0, 12.0, 6.0)
                        .gap(6.0)
                        .cross(Align::Center)
                        .radius(RADII.card)
                        .fill(p.surface)
                        .border(1.0, p.line),
                );
                if hist.has_older && !hist.loading {
                    let b_older = ui.button(
                        top_bar,
                        ghost_btn(
                            &format!("↑ Load older ({HISTORY_PAGE_SIZE})"),
                            f.sans_med,
                            TEXT_UI,
                            p.ink,
                            &p,
                        ),
                        Style::new()
                            .h(Len::Px(24.0))
                            .pad(9.0, 0.0, 9.0, 0.0)
                            .radius(RADII.control)
                            .fill(p.surface_alt),
                    );
                    let b_oldest = ui.button(
                        top_bar,
                        ghost_btn("⤒ Start", f.sans_med, TEXT_UI, p.body, &p),
                        Style::new()
                            .h(Len::Px(24.0))
                            .pad(8.0, 0.0, 8.0, 0.0)
                            .radius(RADII.control),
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
                    Label::new(&status_str, f.tab, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End),
                    Style::new().w(Len::Fill(1.0)),
                );

                let tools_label = if self.show_history_tools {
                    "Tools: On"
                } else {
                    "Tools: Hidden"
                };
                let b_tools = ui.button(
                    top_bar,
                    ghost_btn(
                        tools_label,
                        f.tab_med,
                        TEXT_SECONDARY,
                        if self.show_history_tools { p.body } else { p.amber },
                        &p,
                    ),
                    Style::new()
                        .h(Len::Px(24.0))
                        .pad(9.0, 0.0, 9.0, 0.0)
                        .radius(RADII.control)
                        .fill(if self.show_history_tools { p.surface_alt } else { p.amber_bg }),
                );
                ids.btn_hist_toggle_tools = Some(b_tools);
            }

            // Build unified slice of messages to render (either paged disk window or quick recent fallback)
            let use_paged = hist_for_sel.is_some_and(|h| !h.messages.is_empty() || !h.loading);
            let prov = sel.provider;
            let model_short = truncate_clean(&crate::run_menus::model_display_name(&sel.model), 36);
            let mut needed_thumbs: Vec<PathBuf> = Vec::new();
            let thumbs_ref = Rc::clone(&self.thumbs_shared);

            let mut items: Vec<FeedItem<'_>> = if use_paged {
                self.active_history
                    .as_ref()
                    .unwrap()
                    .messages
                    .iter()
                    .map(|msg| FeedItem {
                        role: &msg.role,
                        text: &msg.text,
                        timestamp: msg.timestamp,
                        tool_name: msg.tool_name.as_deref(),
                        note: None,
                    })
                    .collect()
            } else {
                let start = sel.recent_messages.len().saturating_sub(18);
                sel.recent_messages[start..]
                    .iter()
                    .filter(|msg| self.show_history_tools || msg.role != "tool")
                    .map(|msg| FeedItem {
                        role: &msg.role,
                        text: &msg.text,
                        timestamp: msg.timestamp,
                        tool_name: msg.tool_name.as_deref(),
                        note: None,
                    })
                    .collect()
            };
            // A message sent from Hearth reaches an open session as added context, which its transcript does not hold as a
            // message: it takes its place here by time. On an older or newer page only what falls inside it is shown.
            let page = hist_for_sel.filter(|_| use_paged);
            let first = page.filter(|h| h.has_older).and_then(|_| items.iter().find_map(|i| i.timestamp));
            let last = page.filter(|h| h.has_newer).and_then(|_| items.iter().rev().find_map(|i| i.timestamp));
            let sent: Vec<(&hearth_core::mailbox::AgentMessage, String)> = self
                .sent_mail
                .iter()
                .filter(|m| m.to_session_id == sel.id)
                .filter(|m| first.is_none_or(|t| m.created_at >= t) && last.is_none_or(|t| m.created_at <= t))
                .map(|m| (m, sent_note(m)))
                .collect();
            for (m, note) in &sent {
                let at = items.iter().rposition(|i| i.timestamp.is_some_and(|t| t <= m.created_at)).map_or(0, |k| k + 1);
                items.insert(
                    at,
                    FeedItem { role: "user", text: &m.body, timestamp: Some(m.created_at), tool_name: None, note: Some(note) },
                );
            }
            let rendered_count = items.len();
            render_feed_items(
                ui,
                ids,
                &p,
                &f,
                now,
                prov,
                &model_short,
                &items,
                feed_inner_w,
                &thumbs_ref,
                &mut needed_thumbs,
            );
            for path in needed_thumbs {
                self.request_thumbnail(&path);
            }

            if rendered_count == 0 && self.shown_run().is_none() {
                ui.text(
                    ids.insp_messages_list,
                    Label::new("Transcript has no captured messages yet.", f.sans, TEXT_UI, p.muted),
                    Style::new()
                        .w(Len::Fill(1.0))
                        .h(Len::Px(32.0))
                        .pad(4.0, 8.0, 4.0, 8.0),
                );
            }

            let tree = lead_tree(
                &self.snapshot.all_sessions,
                &self.team.delegations,
                &sel.id,
                DEFAULT_MAX_DEPTH,
            );
            ids.btn_toggle_subagents = subagents::render_team(
                ui,
                ids,
                &p,
                &f,
                now,
                &subagents::TeamParams {
                    tree: &tree,
                    anvil: self.anvil_status.as_ref(),
                    quota: &self.snapshot.quota,
                    folded: &self.team.folded,
                    finished_open: &self.team.finished_open,
                    feed_w: feed_inner_w,
                    expanded_override: self.subagents_expanded,
                    show_all: self.subagents_show_all,
                    ledger: &self.snapshot.ledger_runs,
                },
            );

            // Bottom history bar (ONLY when paged back in history and newer messages live on disk)
            if let Some(hist) = self.active_history.as_ref().filter(|h| h.session_id == sel.id) {
                if hist.has_newer && !hist.loading {
                    let bot_bar = ui.row(
                        ids.insp_messages_list,
                        Style::new()
                            .w(Len::Fill(1.0))
                            .h(Len::Px(36.0))
                            .pad(12.0, 6.0, 12.0, 6.0)
                            .gap(6.0)
                            .cross(Align::Center)
                            .radius(RADII.card)
                            .fill(p.surface)
                            .border(1.0, p.line),
                    );
                    let b_newer = ui.button(
                        bot_bar,
                        ghost_btn(
                            &format!("↓ Load newer ({HISTORY_PAGE_SIZE})"),
                            f.sans_med,
                            TEXT_UI,
                            p.ink,
                            &p,
                        ),
                        Style::new()
                            .h(Len::Px(24.0))
                            .pad(9.0, 0.0, 9.0, 0.0)
                            .radius(RADII.control)
                            .fill(p.surface_alt),
                    );
                    let b_latest = ui.button(
                        bot_bar,
                        ghost_btn("⤓ Latest", f.sans_med, TEXT_UI, p.accent, &p),
                        Style::new()
                            .h(Len::Px(24.0))
                            .pad(9.0, 0.0, 9.0, 0.0)
                            .radius(RADII.control)
                            .fill(p.ember_soft),
                    );
                    let remaining_newer = hist.file_len.saturating_sub(hist.end_offset);
                    ui.text(
                        bot_bar,
                        Label::new(
                            &format!("{} newer on disk", fmt_bytes(remaining_newer)),
                            f.tab,
                            TEXT_SECONDARY,
                            p.muted,
                        )
                        .align(Align::End),
                        Style::new().w(Len::Fill(1.0)),
                    );
                    ids.btn_hist_newer = Some(b_newer);
                    ids.btn_hist_latest = Some(b_latest);
                }
            }

            if session_switched || was_near_bottom {
                set_list_scroll(ui, ids.insp_messages_list, 1e9_f32);
            } else {
                set_list_scroll(ui, ids.insp_messages_list, prev_scroll);
            }
        } else {
            self.insp_provider_state.set(Some(self.draft_provider));
            ui.set_visible(ids.btn_back_to_parent, false);
            ui.mark_dirty(ids.insp_brand_icon);
            ui.mark_dirty(ids.insp_target_icon);

            let (target_repo, _) = self.active_repo_for_new_session();
            ui.set_text(
                ids.insp_target_label,
                &format!(
                    "Starting new session in {target_repo} ({})",
                    self.draft_provider.short_tag()
                ),
            );
            ui.set_color(ids.insp_target_label, p.muted);
            self.refresh_elsewhere(ui, ids);
            ui.set_text(ids.insp_model, "No session selected");
            ui.set_text(ids.insp_repo_badge, &target_repo);
            ui.set_color(ids.insp_repo_badge, p.body);
            ui.set_fill(ids.insp_repo_badge, Some(p.surface));
            ui.set_visible(ids.insp_status_badge, false);
            crate::pr_badge::show_header(ui, &ids.pr_header, None, &p);
            ui.set_text(
                ids.insp_meta,
                "Start a new session or pick one from the sidebar",
            );
            ui.set_text(ids.btn_handoff, "Hand off →");
            ui.set_fill(ids.btn_handoff, None);
            ui.set_border(ids.btn_handoff, Some((1.0, p.line)));
            ui.set_color(ids.btn_handoff, p.muted);
            if self.shown_run().is_none() {
                ui.text(
                    ids.insp_messages_list,
                    Label::new("No messages to display.", f.sans, TEXT_UI, p.muted),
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
        self.sync_draft_provider_ui(ui, ids);
        self.refresh_bg_tasks(ui, ids);
    }

    pub fn toggle_subagents_expanded(&mut self, ui: &mut Ui, ids: &mut Ids) {
        let active = self.selected_team().map_or(0, |t| team_tree::attention_count(&t));
        let current = subagents::effective_subagents_expanded(active, self.subagents_expanded);
        let prev_scroll = get_list_scroll(ui, ids.insp_messages_list);
        self.subagents_expanded = Some(!current);
        self.selected_sig = 0;
        self.refresh_inspector(ui, ids);
        set_list_scroll(ui, ids.insp_messages_list, prev_scroll);
        ui.damage_all();
    }

    pub fn toggle_subagents_show_all(&mut self, ui: &mut Ui, ids: &mut Ids) {
        let prev_scroll = get_list_scroll(ui, ids.insp_messages_list);
        self.subagents_show_all = !self.subagents_show_all;
        self.selected_sig = 0;
        self.refresh_inspector(ui, ids);
        set_list_scroll(ui, ids.insp_messages_list, prev_scroll);
        ui.damage_all();
    }

    /// Shows the cached background tasks of the selected session and asks the worker for a fresh scan when the
    /// cache is stale. Never touches the disk itself: it runs on every inspector refresh.
    pub fn refresh_bg_tasks(&mut self, ui: &mut Ui, ids: &mut Ids) {
        if self.bg_tasks.session_id != self.selected_session_id {
            self.bg_tasks.session_id = self.selected_session_id.clone();
            self.bg_tasks.tasks.clear();
            self.bg_tasks.artifacts.clear();
            self.bg_tasks.indexed = hearth_core::SessionFiles::default();
            self.bg_tasks.scanned_at = None;
        }
        self.request_bg_tasks_scan();
        self.render_bg_tasks_list(ui, ids, Utc::now());
    }

    fn request_bg_tasks_scan(&mut self) {
        let fresh = self
            .bg_tasks
            .scanned_at
            .is_some_and(|t| t.elapsed() < BG_TASKS_RESCAN);
        if self.bg_tasks.pending || fresh {
            return;
        }
        let Some(paths) = self.tasks_paths.clone() else {
            return;
        };
        let Some(sel) = self.selected_session().cloned() else {
            return;
        };
        if self.bg_tasks.req_tx.is_none() {
            let (req_tx, req_rx) = mpsc::channel::<(hearth_core::HearthPaths, SessionRecord)>();
            let (res_tx, res_rx) = mpsc::channel();
            thread::spawn(move || {
                while let Ok((paths, session)) = req_rx.recv() {
                    let tasks = hearth_core::scan_session_background_tasks(&paths, &session, Utc::now());
                    let artifacts = hearth_core::scan_session_artifacts(&paths, &session);
                    // The index is only read here (read-only connection, never a pass). An error (a busy or older
                    // database) goes to the UI thread, which then keeps the rows it has.
                    let indexed = hearth_core::session_artifacts(&paths, &session.id, super::inspector::AUX_INDEX_LIMIT)
                        .map(|files| super::inspector::drop_scanned_duplicates(files, &artifacts));
                    if res_tx.send((session.id, tasks, artifacts, indexed)).is_err() {
                        break;
                    }
                }
            });
            self.bg_tasks.req_tx = Some(req_tx);
            self.bg_tasks.res_rx = Some(res_rx);
        }
        if let Some(tx) = &self.bg_tasks.req_tx {
            self.bg_tasks.pending = tx.send((paths, sel)).is_ok();
        }
    }

    /// Takes the worker's latest scan. Returns `true` when the selected session's tasks, artifacts or indexed
    /// artifacts changed.
    pub fn drain_bg_tasks(&mut self, ui: &mut Ui, ids: &mut Ids) -> bool {
        let Some((session_id, tasks, artifacts, indexed)) = self
            .bg_tasks
            .res_rx
            .as_ref()
            .and_then(|rx| rx.try_iter().last())
        else {
            return false;
        };
        self.bg_tasks.pending = false;
        if self.bg_tasks.session_id.as_deref() != Some(session_id.as_str()) {
            // The selection moved on while this scan ran: scan the session now selected.
            self.request_bg_tasks_scan();
            return false;
        }
        self.bg_tasks.scanned_at = Some(std::time::Instant::now());
        let tasks_changed = self.bg_tasks.tasks != tasks;
        // A failed index read keeps the rows already shown rather than emptying the list.
        let indexed = indexed.unwrap_or_else(|_| self.bg_tasks.indexed.clone());
        let artifacts_changed = self.bg_tasks.artifacts != artifacts || self.bg_tasks.indexed != indexed;
        if !tasks_changed && !artifacts_changed {
            return false;
        }
        self.bg_tasks.tasks = tasks;
        self.bg_tasks.artifacts = artifacts;
        self.bg_tasks.indexed = indexed;
        if self.view == ViewMode::Focus {
            if artifacts_changed {
                self.refresh_aux_pane(ui, ids);
            } else {
                self.render_bg_tasks_list(ui, ids, Utc::now());
            }
            ui.damage_all();
        }
        true
    }

    pub(super) fn matching_anvil_slots<'a>(
        sel: Option<&SessionRecord>,
        anvil: Option<&'a hearth_core::serve::StatusView>,
    ) -> Vec<&'a hearth_core::serve::SlotView> {
        let (Some(s), Some(st)) = (sel, anvil) else {
            return Vec::new();
        };
        let title = s.display_title();
        let live_name = s.live.as_ref().and_then(|l| l.name.as_deref());
        let repo_matchable = !s.repo.is_empty() && !s.repo.eq_ignore_ascii_case("general");
        st.slots
            .iter()
            .filter(|v| {
                if !v.slot.state.is_live() {
                    return false;
                }
                let h = v.slot.holder.as_str();
                let holder_match = !h.is_empty()
                    && (h.eq_ignore_ascii_case(&s.id)
                        || h.eq_ignore_ascii_case(&title)
                        || live_name.is_some_and(|n| h.eq_ignore_ascii_case(n))
                        || (h.len() >= 8 && s.id.starts_with(h)));
                let repo_match = repo_matchable
                    && !v.slot.repo.is_empty()
                    && v.slot.repo.eq_ignore_ascii_case(&s.repo);
                holder_match || repo_match
            })
            .collect()
    }

    fn set_tasks_section_bit(&self, open: bool) {
        let bits = self.team.aux_open.get();
        let bit = AuxSection::Tasks.bit();
        self.team
            .aux_open
            .set(if open { bits | bit } else { bits & !bit });
    }

    fn bg_tasks_expanded_now(&self) -> bool {
        let active = self.bg_tasks.tasks.iter().any(|t| t.is_active)
            || !Self::matching_anvil_slots(self.selected_session(), self.anvil_status.as_ref())
                .is_empty();
        self.bg_tasks_expanded.unwrap_or(active)
    }

    pub fn toggle_bg_tasks_expanded(&mut self, ui: &mut Ui, ids: &mut Ids) {
        let next = !self.bg_tasks_expanded_now();
        self.bg_tasks_expanded = Some(next);
        self.set_tasks_section_bit(next);
        self.render_bg_tasks_list(ui, ids, Utc::now());
        self.refresh_aux_pane(ui, ids);
        ui.damage_all();
    }

    pub(super) fn render_bg_tasks_list(&self, ui: &mut Ui, ids: &mut Ids, now: DateTime<Utc>) {
        let p = self.palette;
        let f = fonts();
        let tasks = &self.bg_tasks.tasks;
        let anvil_slots =
            Self::matching_anvil_slots(self.selected_session(), self.anvil_status.as_ref());
        ui.clear(ids.bg_tasks_list);
        ids.prune_context_targets(ui);
        ids.bg_task_open_buttons.clear();

        if tasks.is_empty() && anvil_slots.is_empty() {
            ui.set_visible(ids.bg_tasks_divider, false);
            ui.set_visible(ids.bg_tasks_section, false);
            ui.set_visible(ids.bg_tasks_list, false);
            ui.set_text(ids.bg_tasks_header_label, "idle");
            ui.set_color(ids.bg_tasks_header_label, p.muted);
            self.set_tasks_section_bit(false);
            if let Some(sec) = ids.aux_sections.iter().find(|s| s.kind == AuxSection::Tasks) {
                ui.mark_dirty(sec.chevron);
            }
            return;
        }

        ui.set_visible(ids.bg_tasks_divider, true);
        ui.set_visible(ids.bg_tasks_section, true);

        let total = tasks.len() + anvil_slots.len();
        let active_tasks = tasks.iter().filter(|t| t.is_active).count();
        let active_total = active_tasks + anvil_slots.len();
        let expanded = self.bg_tasks_expanded_now();
        self.set_tasks_section_bit(expanded);
        if let Some(sec) = ids.aux_sections.iter().find(|s| s.kind == AuxSection::Tasks) {
            ui.mark_dirty(sec.chevron);
        }
        let header_text = if active_total > 0 {
            format!("{active_total} active · {total} total")
        } else if total > 0 {
            format!("{total} recent")
        } else {
            "idle".to_string()
        };
        ui.set_text(ids.bg_tasks_header_label, &header_text);
        ui.set_color(
            ids.bg_tasks_header_label,
            if active_total > 0 { p.green } else { p.muted },
        );
        ui.set_visible(ids.bg_tasks_list, expanded);

        if !expanded {
            return;
        }

        for slot_view in anvil_slots.iter().take(4) {
            let slot = &slot_view.slot;
            let is_running = slot.state == hearth_core::anvil::SlotState::Running;
            let accent = if is_running { p.green } else { p.amber };
            let badge_bg = if is_running { p.green_bg } else { p.amber_bg };
            let card = ui.column(
                ids.bg_tasks_list,
                Style::new()
                    .w(Len::Fill(1.0))
                    .radius(RADII.control)
                    .fill(p.surface)
                    .border(1.0, accent.alpha(65))
                    .pad(8.0, 6.0, 8.0, 6.0)
                    .gap(3.0),
            );
            let top = ui.row(
                card,
                Style::new()
                    .w(Len::Fill(1.0))
                    .cross(Align::Center)
                    .gap(6.0),
            );
            ui.column(
                top,
                Style::new().size(5.0, 5.0).radius(2.5).fill(accent),
            );
            ui.text(
                top,
                Label::new("ANVIL", f.sans_semi, TEXT_HEADER, accent),
                Style::new()
                    .pad(4.0, 1.0, 4.0, 1.0)
                    .radius(RADII.badge)
                    .fill(badge_bg),
            );
            ui.text(
                top,
                Label::new(&format!("#{}", slot.id), f.tab_med, TEXT_SECONDARY, p.ink),
                Style::new().w(Len::Fill(1.0)),
            );
            let state_label = if is_running {
                let held = self
                    .anvil_status
                    .as_ref()
                    .and_then(|st| st.hold_of(slot.id))
                    .map(|h| h.held_secs)
                    .unwrap_or_else(|| slot.age_secs(now));
                format!("RUNNING · {}", format_duration(held.max(0) as f64))
            } else {
                match slot_view.position {
                    Some(pos) => format!("QUEUED #{pos}"),
                    None => "QUEUED".to_string(),
                }
            };
            ui.text(
                top,
                Label::new(&state_label, f.tab_med, TEXT_HEADER, accent),
                Style::new(),
            );
            let cmd = slot.command.trim();
            if !cmd.is_empty() {
                ui.text(
                    card,
                    Label::new(&truncate_clean(cmd, 56), f.tab, TEXT_HEADER, p.muted)
                        .ellipsis(Ellipsis::End),
                    Style::new().w(Len::Fill(1.0)),
                );
            }
            let is_foreign = self
                .selected_session()
                .is_none_or(|s| !slot.holder.eq_ignore_ascii_case(&s.id));
            ids.set_context_target(
                card,
                ContextMenuTarget::InspectorTask {
                    name: format!("Anvil slot #{}", slot.id),
                    path: None,
                    command: (!cmd.is_empty()).then(|| cmd.to_string()),
                    anvil_slot_id: Some(slot.id),
                    is_foreign_holder: is_foreign,
                    holder: slot.holder.clone(),
                },
            );
        }

        for task in tasks.iter().take(6) {
            let row_border = if task.is_active {
                p.green.alpha(55)
            } else {
                p.line
            };
            let card = ui.column(
                ids.bg_tasks_list,
                Style::new()
                    .w(Len::Fill(1.0))
                    .radius(RADII.control)
                    .fill(p.surface)
                    .border(1.0, row_border)
                    .pad(8.0, 6.0, 8.0, 6.0)
                    .gap(3.0),
            );
            let top = ui.row(
                card,
                Style::new()
                    .w(Len::Fill(1.0))
                    .cross(Align::Center)
                    .gap(6.0),
            );
            let dot_color = if task.is_active { p.green } else { p.muted.alpha(120) };
            ui.column(
                top,
                Style::new().size(5.0, 5.0).radius(2.5).fill(dot_color),
            );
            ui.text(
                top,
                Label::new(&truncate_clean(&task.label, 28), f.sans_med, TEXT_SECONDARY, p.ink)
                    .ellipsis(Ellipsis::End),
                Style::new().w(Len::Fill(1.0)),
            );
            if let Some(ref log_path) = task.log_path {
                let btn = ui.button(
                    top,
                    ghost_btn("Log", f.tab_med, TEXT_SECONDARY, p.body, &p),
                    Style::new()
                        .h(Len::Px(20.0))
                        .pad(6.0, 0.0, 6.0, 0.0)
                        .radius(RADII.badge)
                        .fill(p.surface_alt),
                );
                ui.set_name(btn, &format!("Open log for {}", task.label));
                ids.bg_task_open_buttons.push((btn, log_path.clone()));
            }

            let mut meta_parts = vec![fmt_bytes(task.size_bytes)];
            if let Some(ts) = task.updated_at {
                meta_parts.push(format_ago(Some(ts), now));
            } else if !task.status.is_empty() {
                meta_parts.push(task.status.clone());
            }
            ui.text(
                card,
                Label::new(&meta_parts.join(" · "), f.tab, TEXT_HEADER, p.muted)
                    .ellipsis(Ellipsis::End),
                Style::new().w(Len::Fill(1.0)),
            );

            let tail = task.last_line.trim();
            if !tail.is_empty() {
                ui.text(
                    card,
                    Label::new(&truncate_clean(tail, 56), f.tab, TEXT_HEADER, p.muted)
                        .ellipsis(Ellipsis::End),
                    Style::new().w(Len::Fill(1.0)),
                );
            }
            ids.set_context_target(
                card,
                ContextMenuTarget::InspectorTask {
                    name: task.label.clone(),
                    path: task.log_path.clone(),
                    command: None,
                    anvil_slot_id: None,
                    is_foreign_holder: false,
                    holder: String::new(),
                },
            );
        }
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

pub(super) fn calm_status_colors(status: &SessionStatus, p: &Palette) -> (Color, Color) {
    match status {
        SessionStatus::Answering => (p.green, p.green_bg),
        SessionStatus::ToolUse(_) => (p.body, p.surface_alt),
        SessionStatus::Waiting => (p.ember_bright, p.ember_soft),
        SessionStatus::Error(_) => (p.red, p.red_bg),
        SessionStatus::Idle => (p.muted, p.idle_bg),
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
