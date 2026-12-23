#[allow(unused_imports)]
use super::*;

/// Providers side by side in the new-session strip.
const PICKER_COLUMNS: usize = 4;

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
        let arrow = if self.provider_picker_open { "▴" } else { "▾" };
        ui.set_text(ids.btn_new_api_provider, &format!("+ Other {arrow}"));
        ui.set_color(ids.btn_new_api_provider, p.body);
        ui.set_visible(ids.btn_folder, self.selected_session().is_none());
        if self.selected_session().is_none() {
            self.insp_provider_state.set(Some(self.draft_provider));
            ui.set_text(ids.insp_target_label, &self.new_session_line());
            ui.mark_dirty(ids.insp_brand_icon);
            ui.mark_dirty(ids.insp_target_icon);
        }
    }

    /// Takes the providers this PC can use: the buttons of the others go.
    pub fn show_set_up(&mut self, ui: &mut Ui, ids: &Ids, set_up: Vec<Provider>) {
        let (google, claude) = (set_up.contains(&Provider::Google), set_up.contains(&Provider::Anthropic));
        for (button, shown) in [
            (ids.btn_new_google, google),
            (ids.btn_header_new_google, google),
            (ids.btn_new_anthropic, claude),
            (ids.btn_header_new_anthropic, claude),
            (ids.btn_race_both, google && claude),
        ] {
            ui.set_visible(button, shown);
        }
        // The marks in the sidebar's foot: green for one that is installed.
        for (pip, there) in [(ids.aside_agy_pip, google), (ids.aside_claude_pip, claude)] {
            ui.set_fill(pip, Some(if there { self.palette.green } else { self.palette.muted }));
        }
        self.set_up = Some(set_up);
    }

    pub fn refresh_provider_picker(&self, ui: &mut Ui, ids: &mut Ids) {
        let p = &self.palette;
        let f = fonts();
        ui.clear(ids.provider_picker_bar);
        ids.provider_picker_pills.clear();
        ids.provider_picker_more = None;
        ui.set_visible(ids.provider_picker_bar, self.provider_picker_open);
        if !self.provider_picker_open {
            return;
        }
        let enabled: Vec<Provider> = self
            .config
            .providers()
            .into_iter()
            .filter(|pr| self.config.provider(*pr).enabled && self.set_up.as_ref().is_none_or(|s| s.contains(pr)))
            .collect();
        let providers = &enabled[..];
        let cells = providers.len() + 1;
        // Every provider in one row is wider than the message box between two open side panels.
        let columns = cells.min(PICKER_COLUMNS);
        let mut row = ids.provider_picker_bar;
        for (i, &prov) in providers.iter().enumerate() {
            if i % columns == 0 {
                row = ui.row(ids.provider_picker_bar, Style::new().w(Len::Fill(1.0)).gap(5.0));
            }
            let active = self.draft_provider == prov;
            let pill = ui.row(
                row,
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Px(26.0))
                    .pad(8.0, 0.0, 8.0, 0.0)
                    .gap(5.0)
                    .cross(Align::Center)
                    .radius(RADII.control)
                    // The picked provider is the neutral selection; its hue stays in the mark.
                    .fill(if active { p.selection } else { p.bg })
                    .border(1.0, if active { p.hairline_strong } else { p.line })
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
                    provider_display_short(prov),
                    if active { f.sans_semi } else { f.sans_med },
                    TEXT_SECONDARY,
                    if active { p.ink } else { p.body },
                )
                .ellipsis(Ellipsis::End),
                Style::new().w(Len::Fill(1.0)),
            );
            ids.provider_picker_pills.push((pill, prov));
        }
        if providers.len() % columns == 0 {
            row = ui.row(ids.provider_picker_bar, Style::new().w(Len::Fill(1.0)).gap(5.0));
        }
        let more = ui.button(
            row,
            ghost_btn("Set up more\u{2026}", f.sans_med, TEXT_SECONDARY, p.body, p),
            Style::new().w(Len::Fill(1.0)).h(Len::Px(26.0)).radius(RADII.control),
        );
        ids.provider_picker_more = Some(more);
        for _ in 0..(columns - cells % columns) % columns {
            ui.column(row, Style::new().w(Len::Fill(1.0)));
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
        }) && self.shown_run().is_none();
        ui.set_visible(ids.permission_bar, show);
        let elsewhere = self.asked_elsewhere();
        if show {
            if let Some(sel) = self.selected_session() {
                ui.set_text(
                    ids.permission_label,
                    &format!(
                        "{} ({}) is waiting for approval{}.",
                        super::ask_card::agent_name(sel.provider),
                        sel.repo,
                        if elsewhere { " in the app it is open in" } else { "" }
                    ),
                );
                ui.set_visible(ids.btn_perm_approve, !elsewhere);
                ui.set_visible(ids.btn_perm_deny, !elsewhere);
            }
        }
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

    pub fn refresh_attachments_row(&mut self, ui: &mut Ui, ids: &mut Ids) {
        let p = self.palette;
        let p = &p;
        let f = fonts();
        ui.clear(ids.composer_attachments_row);
        ids.prune_context_targets(ui);
        ids.attachment_remove_buttons.clear();
        ids.composer_thumb_canvases.clear();
        for path in self.pending_attachments.clone().iter().filter(|a| is_image_ext(a)) {
            self.request_thumbnail(path);
        }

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
            let look = Style::new().radius(RADII.control).fill(p.bg).border(1.0, p.accent.alpha(120));
            let chip = if is_image_ext(path) {
                let chip = ui.row(
                    ids.composer_attachments_row,
                    look.h(Len::Px(36.0)).pad(4.0, 0.0, 8.0, 0.0).gap(7.0).cross(Align::Center).clickable(),
                );
                let (thumbs, key, back) = (Rc::clone(&self.thumbs_shared), path.clone(), p.surface_alt);
                let thumb = ui.custom(
                    chip,
                    Rc::new(move |c: &mut dyn Canvas, r: Rect| {
                        c.fill_round_rect(r, RADII.badge, back);
                        if let Some(Some(img)) = thumbs.borrow().get(&key) {
                            let s = (r.w / img.width.max(1) as f32).min(r.h / img.height.max(1) as f32);
                            let (w, h) = (img.width as f32 * s, img.height as f32 * s);
                            c.draw_image(img, Rect::new(r.x + (r.w - w) / 2.0, r.y + (r.h - h) / 2.0, w, h));
                        }
                    }),
                    Style::new().size(40.0, 28.0),
                );
                ids.composer_thumb_canvases.push((thumb, path.clone()));
                let label = format!("{} ×", truncate_clean(name, 24));
                ui.text(chip, Label::new(&label, f.tab_med, TEXT_SECONDARY, p.ink), Style::new());
                ui.set_name(chip, &format!("Remove {name}"));
                chip
            } else {
                let text = format!("FILE {} ×", truncate_clean(name, 24));
                let label = btn(&text, f.tab_med, TEXT_SECONDARY, p.ink, p.red_bg);
                ui.button(ids.composer_attachments_row, label, look.h(Len::Px(22.0)).pad(7.0, 0.0, 7.0, 0.0))
            };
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
