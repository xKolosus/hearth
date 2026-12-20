#[allow(unused_imports)]
use super::*;

impl RelayUiState {
    // -------------------------------------------------------------------------
    // Permissions Mode Chip & Quick Approval Bar
    // -------------------------------------------------------------------------
    pub fn active_composer_provider(&self) -> Provider {
        self.selected_session()
            .map(|s| s.provider)
            .unwrap_or(self.draft_provider)
    }

    pub fn sync_draft_provider_ui(&self, ui: &mut Ui, ids: &Ids) {
        let p = &self.palette;
        let btn_prov = if !self.draft_provider.is_subscription() {
            self.draft_provider
        } else {
            Provider::ALL
                .iter()
                .copied()
                .find(|pr| !pr.is_subscription() && self.config.provider(*pr).enabled)
                .unwrap_or(Provider::OpenCode)
        };
        let (ink, _, _) = provider_colors(btn_prov, p);
        let arrow = if self.provider_picker_open { "▴" } else { "▾" };
        ui.set_text(
            ids.btn_new_api_provider,
            &format!("+ {} {arrow}", btn_prov.short_tag()),
        );
        ui.set_color(ids.btn_new_api_provider, ink);
        if self.selected_session().is_none() {
            self.insp_provider_state.set(Some(self.draft_provider));
            let (target_repo, _) = self.active_repo_for_new_session();
            ui.set_text(
                ids.insp_target_label,
                &format!(
                    "Starting new session in {target_repo} ({})",
                    self.draft_provider.short_tag()
                ),
            );
            ui.mark_dirty(ids.insp_brand_icon);
            ui.mark_dirty(ids.insp_target_icon);
        }
    }

    pub fn refresh_provider_picker(&self, ui: &mut Ui, ids: &mut Ids) {
        let p = &self.palette;
        let f = fonts();
        ui.clear(ids.provider_picker_bar);
        ids.provider_picker_pills.clear();
        ui.set_visible(ids.provider_picker_bar, self.provider_picker_open);
        if !self.provider_picker_open {
            return;
        }
        let enabled: Vec<Provider> = Provider::ALL
            .iter()
            .copied()
            .filter(|pr| self.config.provider(*pr).enabled)
            .collect();
        let providers: &[Provider] = if enabled.is_empty() {
            Provider::ALL
        } else {
            &enabled
        };
        for &prov in providers {
            let active = self.draft_provider == prov;
            let (ink, soft, _) = provider_colors(prov, p);
            let pill = ui.row(
                ids.provider_picker_bar,
                Style::new()
                    .h(Len::Px(26.0))
                    .pad(8.0, 0.0, 8.0, 0.0)
                    .gap(5.0)
                    .cross(Align::Center)
                    .radius(RADII.control)
                    .fill(if active { soft } else { p.bg })
                    .border(
                        1.0,
                        if active { ink.alpha(180) } else { p.line },
                    )
                    .clickable(),
            );
            ui.set_name(pill, &format!("Select {} provider", prov.label()));
            ui.custom(
                pill,
                Rc::new(move |c: &mut dyn Canvas, r: Rect| {
                    draw_provider_logo(c, r, prov);
                }),
                Style::new().size(13.0, 13.0),
            );
            ui.text(
                pill,
                Label::new(
                    prov.short_tag(),
                    if active { f.sans_semi } else { f.sans_med },
                    TEXT_SECONDARY,
                    if active { ink } else { p.body },
                ),
                Style::new(),
            );
            ids.provider_picker_pills.push((pill, prov));
        }
    }

    pub fn sync_perm_mode_button(&self, ui: &mut Ui, ids: &Ids) {
        let p = &self.palette;
        let prov = self.active_composer_provider();
        let auto = self.config.provider(prov).skip_permissions_headless;
        if auto {
            ui.set_text(ids.btn_perm_mode, "Auto");
            ui.set_color(ids.btn_perm_mode, p.amber);
            ui.set_fill(ids.btn_perm_mode, Some(p.amber_bg));
            ui.set_border(ids.btn_perm_mode, None);
        } else {
            ui.set_text(ids.btn_perm_mode, "Ask");
            ui.set_color(ids.btn_perm_mode, p.muted);
            ui.set_fill(ids.btn_perm_mode, None);
            ui.set_border(ids.btn_perm_mode, None);
        }
    }

    pub fn refresh_permission_bar(&self, ui: &mut Ui, ids: &Ids) {
        let show = self.selected_session().is_some_and(|s| {
            matches!(s.status, SessionStatus::Waiting) && s.pending_questions.is_empty()
        });
        ui.set_visible(ids.permission_bar, show);
        if show {
            if let Some(sel) = self.selected_session() {
                ui.set_text(
                    ids.permission_label,
                    &format!(
                        "{} ({}) is waiting for approval to proceed.",
                        sel.provider.short(),
                        sel.repo
                    ),
                );
            }
        }
    }

    // -------------------------------------------------------------------------
    // Interactive Multi-Question Panel (`ask_question` / `AskUserQuestion`)
    // -------------------------------------------------------------------------
    pub fn refresh_question_panel(&mut self, ui: &mut Ui, ids: &mut Ids) {
        let p = self.palette;
        let f = fonts();
        ui.clear(ids.question_panel);
        ids.question_option_buttons.clear();
        ids.btn_question_submit = None;

        let Some(sel) = self.selected_session().cloned() else {
            ui.set_visible(ids.question_panel, false);
            return;
        };
        if sel.pending_questions.is_empty() {
            ui.set_visible(ids.question_panel, false);
            return;
        }
        if self.question_session_id.as_deref() != Some(sel.id.as_str()) {
            self.question_session_id = Some(sel.id.clone());
            self.question_selections.clear();
        }
        ui.set_visible(ids.question_panel, true);

        let hdr = ui.row(
            ids.question_panel,
            Style::new().w(Len::Fill(1.0)).gap(8.0).cross(Align::Center),
        );
        ui.text(
            hdr,
            Label::new(
                &format!(
                    "{} IS ASKING ({} QUESTION{})",
                    sel.provider.short().to_ascii_uppercase(),
                    sel.pending_questions.len(),
                    if sel.pending_questions.len() == 1 { "" } else { "S" }
                ),
                f.sans_semi,
                TEXT_HEADER,
                p.accent,
            ),
            Style::new().w(Len::Fill(1.0)),
        );
        let submit_btn = ui.button(
            hdr,
            btn("Send Answers ↵", f.sans_semi, TEXT_UI, p.on_accent, p.accent_hover),
            Style::new()
                .h(Len::Px(24.0))
                .pad(10.0, 0.0, 10.0, 0.0)
                .radius(RADII.control)
                .fill(p.accent),
        );
        ids.btn_question_submit = Some(submit_btn);

        for (q_idx, q) in sel.pending_questions.iter().enumerate() {
            let mode_tag = if q.is_multi_select { " (multi-select)" } else { "" };
            ui.text(
                ids.question_panel,
                Label::new(
                    &format!("{}. {}{mode_tag}", q_idx + 1, q.question),
                    f.sans_med,
                    TEXT_UI,
                    p.ink,
                ),
                Style::new().w(Len::Fill(1.0)),
            );
            let chosen = self.question_selections.get(&q_idx);
            let opts_col = ui.column(
                ids.question_panel,
                Style::new().w(Len::Fill(1.0)).gap(4.0),
            );
            for (o_idx, opt) in q.options.iter().enumerate() {
                let selected = chosen.is_some_and(|v| v.contains(&o_idx));
                let marker = if q.is_multi_select {
                    if selected { "[x]" } else { "[ ]" }
                } else if selected {
                    "(●)"
                } else {
                    "( )"
                };
                let b = ui.button(
                    opts_col,
                    Button {
                        label: Label::new(
                            &format!("{marker} {opt}"),
                            if selected { f.sans_semi } else { f.sans },
                            TEXT_UI,
                            if selected { p.ink } else { p.body },
                        )
                        .align(Align::Start),
                        icon: None,
                        hover_fill: p.surface_hover,
                        press_fill: p.selection,
                        hover_ink: Some(p.ink),
                        focusable: true,
                    },
                    Style::new()
                        .w(Len::Fill(1.0))
                        .h(Len::Px(26.0))
                        .pad(10.0, 0.0, 10.0, 0.0)
                        .radius(RADII.control)
                        .fill(if selected { p.ember_soft } else { p.bg })
                        .border(
                            1.0,
                            if selected { p.accent.alpha(175) } else { p.line },
                        ),
                );
                ids.question_option_buttons.push((b, q_idx, o_idx));
            }
        }
    }

    pub fn toggle_question_option(
        &mut self,
        ui: &mut Ui,
        ids: &mut Ids,
        q_idx: usize,
        o_idx: usize,
    ) {
        let is_multi = self
            .selected_session()
            .and_then(|s| s.pending_questions.get(q_idx))
            .is_some_and(|q| q.is_multi_select);
        let entry = self.question_selections.entry(q_idx).or_default();
        if is_multi {
            if let Some(pos) = entry.iter().position(|&x| x == o_idx) {
                entry.remove(pos);
            } else {
                entry.push(o_idx);
                entry.sort_unstable();
            }
        } else {
            entry.clear();
            entry.push(o_idx);
        }
        self.refresh_question_panel(ui, ids);
        ui.damage_all();
    }

    pub fn build_question_answer_prompt(&self, extra_note: &str) -> Option<String> {
        let sel = self.selected_session()?;
        if sel.pending_questions.is_empty() {
            return None;
        }
        let mut lines = Vec::new();
        for (q_idx, q) in sel.pending_questions.iter().enumerate() {
            let chosen = self
                .question_selections
                .get(&q_idx)
                .map(|idxs| {
                    idxs.iter()
                        .filter_map(|&i| q.options.get(i))
                        .cloned()
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            if !chosen.is_empty() {
                lines.push(format!("{}. {} -> {}", q_idx + 1, q.question, chosen.join(", ")));
            }
        }
        let extra = extra_note.trim();
        if lines.is_empty() && extra.is_empty() {
            return None;
        }
        if !extra.is_empty() {
            lines.push(format!("Additional note: {extra}"));
        }
        Some(lines.join("\n"))
    }

    // -------------------------------------------------------------------------
    // Prompt File & Image Attachments
    // -------------------------------------------------------------------------
    pub fn add_attachments(&mut self, ui: &mut Ui, ids: &mut Ids, paths: Vec<PathBuf>) {
        for p in paths {
            if !self.pending_attachments.contains(&p) {
                self.pending_attachments.push(p);
            }
        }
        self.refresh_attachments_row(ui, ids);
        ui.damage_all();
    }

    pub fn remove_attachment(&mut self, ui: &mut Ui, ids: &mut Ids, index: usize) {
        if index < self.pending_attachments.len() {
            self.pending_attachments.remove(index);
            self.refresh_attachments_row(ui, ids);
            ui.damage_all();
        }
    }

    pub fn clear_attachments(&mut self, ui: &mut Ui, ids: &mut Ids) {
        self.pending_attachments.clear();
        self.refresh_attachments_row(ui, ids);
    }

    pub fn refresh_attachments_row(&self, ui: &mut Ui, ids: &mut Ids) {
        let p = &self.palette;
        let f = fonts();
        ui.clear(ids.composer_attachments_row);
        ids.prune_context_targets(ui);
        ids.attachment_remove_buttons.clear();

        if self.pending_attachments.is_empty() {
            ui.set_visible(ids.composer_attachments_row, false);
            return;
        }
        ui.set_visible(ids.composer_attachments_row, true);
        for (idx, path) in self.pending_attachments.iter().enumerate() {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("file");
            let tag = if is_image_ext(path) { "IMG" } else { "FILE" };
            let chip = ui.button(
                ids.composer_attachments_row,
                btn(
                    &format!("{tag} {} ×", truncate_clean(name, 24)),
                    f.tab_med,
                    TEXT_SECONDARY,
                    p.ink,
                    p.red_bg,
                ),
                Style::new()
                    .h(Len::Px(22.0))
                    .pad(7.0, 0.0, 7.0, 0.0)
                    .radius(RADII.control)
                    .fill(p.bg)
                    .border(1.0, p.accent.alpha(120)),
            );
            ids.attachment_remove_buttons.push((chip, idx));
            ids.set_context_target(
                chip,
                ContextMenuTarget::AttachmentChip {
                    idx,
                    path: path.clone(),
                },
            );
        }
    }

    // -------------------------------------------------------------------------
    // First-Class Cross-Provider Message Queue (Edit / Send Now / Remove)
    // -------------------------------------------------------------------------
    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_message(
        &mut self,
        ui: &mut Ui,
        ids: &mut Ids,
        provider: Provider,
        session_id: Option<String>,
        repo: String,
        cwd: Option<PathBuf>,
        prompt: String,
        attachments: Vec<PathBuf>,
    ) -> i64 {
        self.queue_seq = self.queue_seq.wrapping_add(1);
        let qid = self.queue_seq;
        self.enqueue_with_id(
            ui,
            ids,
            qid,
            provider,
            session_id,
            repo,
            cwd,
            prompt,
            attachments,
            Utc::now(),
        );
        qid
    }

    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_with_id(
        &mut self,
        ui: &mut Ui,
        ids: &mut Ids,
        id: i64,
        provider: Provider,
        session_id: Option<String>,
        repo: String,
        cwd: Option<PathBuf>,
        prompt: String,
        attachments: Vec<PathBuf>,
        created_at: DateTime<Utc>,
    ) {
        if id > self.queue_seq {
            self.queue_seq = id;
        }
        self.message_queue.push_back(QueuedMessage {
            id,
            provider,
            session_id,
            repo,
            cwd,
            prompt,
            attachments,
            created_at,
        });
        self.refresh_queue_tray(ui, ids);
        ui.damage_all();
    }

    pub fn load_persisted_queue(
        &mut self,
        ui: &mut Ui,
        ids: &mut Ids,
        items: Vec<PersistedQueuedMessage>,
    ) {
        self.message_queue.clear();
        for item in items {
            if item.id > self.queue_seq {
                self.queue_seq = item.id;
            }
            self.message_queue.push_back(QueuedMessage {
                id: item.id,
                provider: item.provider,
                session_id: item.session_id,
                repo: item.repo,
                cwd: item.cwd,
                prompt: item.prompt,
                attachments: item.attachments,
                created_at: item.created_at,
            });
        }
        self.refresh_queue_tray(ui, ids);
    }

    pub fn remove_queued(&mut self, ui: &mut Ui, ids: &mut Ids, qid: i64) {
        self.message_queue.retain(|q| q.id != qid);
        self.refresh_queue_tray(ui, ids);
        ui.damage_all();
    }

    pub fn take_queued_by_id(&mut self, ui: &mut Ui, ids: &mut Ids, qid: i64) -> Option<QueuedMessage> {
        let pos = self.message_queue.iter().position(|q| q.id == qid)?;
        let item = self.message_queue.remove(pos);
        self.refresh_queue_tray(ui, ids);
        ui.damage_all();
        item
    }

    pub fn take_queued_for_edit(&mut self, ui: &mut Ui, ids: &mut Ids, qid: i64) -> bool {
        let Some(item) = self.take_queued_by_id(ui, ids, qid) else {
            return false;
        };
        ui.set_field_text(ids.composer, &item.prompt);
        self.pending_attachments = item.attachments;
        self.refresh_attachments_row(ui, ids);
        ui.focus(Some(ids.composer), true);
        ui.damage_all();
        true
    }

    pub fn refresh_queue_tray(&self, ui: &mut Ui, ids: &mut Ids) {
        let p = &self.palette;
        let f = fonts();
        ui.clear(ids.queue_tray);
        ids.queue_edit_buttons.clear();
        ids.queue_send_now_buttons.clear();
        ids.queue_remove_buttons.clear();

        // Queue scoping: only show queued messages that belong to the selected session so
        // follow-ups for session A never leak inside session B's composer.
        let selected_sid = self.selected_session_id.as_deref();
        let scoped: Vec<&QueuedMessage> = self
            .message_queue
            .iter()
            .filter(|q| match (q.session_id.as_deref(), selected_sid) {
                (Some(qid), Some(sid)) => qid == sid,
                (None, None) => true,
                _ => false,
            })
            .collect();
        let other_count = self.message_queue.len().saturating_sub(scoped.len());

        if scoped.is_empty() {
            ui.set_visible(ids.queue_tray, false);
            return;
        }
        ui.set_visible(ids.queue_tray, true);

        let other_note = if other_count > 0 {
            format!(" · +{other_count} in other sessions")
        } else {
            String::new()
        };
        ui.text(
            ids.queue_tray,
            Label::new(
                &format!(
                    "QUEUED FOR THIS SESSION ({}) · sends when this turn finishes{other_note}",
                    scoped.len()
                ),
                f.sans_semi,
                TEXT_SECONDARY,
                p.muted,
            ),
            Style::new().w(Len::Fill(1.0)),
        );

        for item in scoped {
            let row = ui.row(
                ids.queue_tray,
                Style::new()
                    .w(Len::Fill(1.0))
                    .pad(8.0, 5.0, 8.0, 5.0)
                    .gap(6.0)
                    .cross(Align::Center)
                    .radius(RADII.control)
                    .fill(p.bg)
                    .border(1.0, p.line),
            );
            let prov = item.provider;
            ui.custom(
                row,
                Rc::new(move |c: &mut dyn Canvas, r: Rect| {
                    draw_provider_logo(c, r, prov);
                }),
                Style::new().size(13.0, 13.0),
            );
            let att_tag = if item.attachments.is_empty() {
                String::new()
            } else {
                format!(" [+{} file{}]", item.attachments.len(), if item.attachments.len() == 1 { "" } else { "s" })
            };
            let summary = format!(
                "{}: {}{att_tag}",
                item.repo,
                truncate_clean(&item.prompt, 72)
            );
            ui.text(
                row,
                Label::new(&summary, f.sans, TEXT_SECONDARY, p.ink).ellipsis(Ellipsis::End),
                Style::new().w(Len::Fill(1.0)),
            );
            let b_edit = ui.button(
                row,
                btn("Edit", f.sans_med, TEXT_SECONDARY, p.body, p.surface_hover),
                Style::new()
                    .h(Len::Px(22.0))
                    .pad(7.0, 0.0, 7.0, 0.0)
                    .radius(RADII.control)
                    .fill(p.surface)
                    .border(1.0, p.line),
            );
            let b_now = ui.button(
                row,
                btn("Send Now", f.sans_semi, TEXT_SECONDARY, p.accent, p.surface_hover),
                Style::new()
                    .h(Len::Px(22.0))
                    .pad(7.0, 0.0, 7.0, 0.0)
                    .radius(RADII.control)
                    .fill(p.ember_soft)
                    .border(1.0, p.accent.alpha(120)),
            );
            let b_del = ui.button(
                row,
                btn("×", f.sans_semi, TEXT_UI, p.muted, p.red_bg),
                Style::new()
                    .size(22.0, 22.0)
                    .radius(RADII.control)
                    .fill(p.surface),
            );
            ids.queue_edit_buttons.push((b_edit, item.id));
            ids.queue_send_now_buttons.push((b_now, item.id));
            ids.queue_remove_buttons.push((b_del, item.id));
        }
    }

}

pub fn format_prompt_with_attachments(prompt: &str, attachments: &[PathBuf]) -> String {
    if attachments.is_empty() {
        return prompt.trim().to_string();
    }
    let mut out = String::from("[Attached files]\n");
    for p in attachments {
        out.push_str(&format!("- {}\n", p.display()));
    }
    out.push('\n');
    out.push_str(prompt.trim());
    out
}
