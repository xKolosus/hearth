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
        let is_new = self.selected_session().is_none();
        // Once its first message is sent there is nothing left to choose.
        let open = is_new && self.shown_run().is_none();
        ui.set_visible(ids.btn_folder, open);
        ui.set_visible(ids.btn_own_worktree, open && self.in_git());
        // There is nothing yet that a first message could wait for.
        ui.set_visible(ids.btn_queue, !is_new);
        if is_new {
            let (p, on) = (&self.palette, self.own_worktree);
            ui.set_color(ids.btn_own_worktree, if on { p.ember_bright } else { p.body });
            ui.set_fill(ids.btn_own_worktree, Some(if on { p.ember_soft } else { p.surface }));
            ui.set_border(ids.btn_own_worktree, Some((1.0, if on { p.accent } else { p.line })));
            ui.set_name(ids.btn_own_worktree, if on { "Worktree of its own: on" } else { "Worktree of its own: off" });
        }
        self.refresh_elsewhere(ui, ids);
        ui.set_visible(ids.btn_header_new, !is_new && self.sidebar_hidden_manual);
        // One message to two assistants begins two sessions; a hand-off goes on from one.
        let both = [Provider::Google, Provider::Anthropic].iter().all(|p| self.set_up.as_ref().is_none_or(|s| s.contains(p)));
        ui.set_visible(ids.btn_race_both, open && both);
        ui.set_visible(ids.btn_handoff, !is_new);
        ui.set_visible(ids.composer_quick_row, !is_new || (open && both));
        if is_new {
            self.insp_provider_state.set(Some(self.draft_provider));
            ui.set_text(ids.insp_target_label, &self.new_session_line());
            ui.mark_dirty(ids.insp_brand_icon);
            ui.mark_dirty(ids.insp_target_icon);
        }
    }

    /// Takes the providers this PC can use: only they are offered.
    pub fn show_set_up(&mut self, ui: &mut Ui, ids: &Ids, set_up: Vec<Provider>) {
        let (google, claude) = (set_up.contains(&Provider::Google), set_up.contains(&Provider::Anthropic));
        // The marks in the sidebar's foot: green for one that is installed.
        for (pip, there) in [(ids.aside_agy_pip, google), (ids.aside_claude_pip, claude)] {
            ui.set_fill(pip, Some(if there { self.palette.green } else { self.palette.muted }));
        }
        self.set_up = Some(set_up);
        self.sync_draft_provider_ui(ui, ids);
    }

    /// The providers a new session may be given to.
    pub fn offered_providers(&self) -> Vec<Provider> {
        let usable = |p: &Provider| self.config.provider(*p).enabled && self.set_up.as_ref().is_none_or(|s| s.contains(p));
        self.config.providers().into_iter().filter(usable).collect()
    }

    pub fn sync_perm_mode_button(&self, ui: &mut Ui, ids: &Ids) {
        let p = &self.palette;
        let prov = self.active_composer_provider();
        let auto = self.config.provider(prov).skip_permissions_headless;
        if auto {
            ui.set_text(ids.btn_perm_mode, "Never ask");
            ui.set_name(ids.btn_perm_mode, "Never ask, in every session of this assistant");
            ui.set_color(ids.btn_perm_mode, p.amber);
            ui.set_fill(ids.btn_perm_mode, Some(p.amber_bg));
            ui.set_border(ids.btn_perm_mode, None);
        } else {
            let (text, name) = match prov {
                Provider::Google => ("Its own rules", "Antigravity cannot ask you in Hearth: its own settings decide, in every session"),
                _ => ("Ask me", "Ask me first, in every session of this assistant"),
            };
            ui.set_text(ids.btn_perm_mode, text);
            ui.set_name(ids.btn_perm_mode, name);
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

    /// Each session keeps its own unsent words and files. Without this they would stay in the box when another session
    /// opens, and Enter would send them there. Runs after every event, so it follows the open session however it changed.
    pub fn keep_drafts(&mut self, ui: &mut Ui, ids: &mut Ids) {
        // Only the conversation itself shows its answer, not the Board or another page.
        let read = self.selected_session_id.as_ref().filter(|_| self.view == ViewMode::Focus);
        if read.is_some_and(|id| self.finished_unseen.remove(id)) {
            self.threads_sig = 0;
            self.refresh_sidebar_threads(ui, ids);
        }
        if self.box_of.as_ref() == Some(&self.selected_session_id) {
            return;
        }
        let now = self.selected_session_id.clone();
        if now.as_ref().is_some_and(|id| self.failed_unseen.remove(id)) {
            self.threads_sig = 0;
            self.refresh_sidebar_threads(ui, ids);
        }
        let before = self.box_of.replace(now.clone());
        let left = Draft { text: ui.field_text(ids.composer).to_string(), files: std::mem::take(&mut self.pending_attachments) };
        let mut here = self.drafts.remove(&now).unwrap_or_default();
        if before.is_none() {
            // The window has just opened: what is kept from the last time comes back into the box.
            here = here.before(&left);
        }
        if left != here {
            ui.set_field_text(ids.composer, &here.text);
        }
        self.pending_attachments = here.files;
        self.refresh_attachments_row(ui, ids);
        if let Some(before) = before.filter(|_| !left.is_empty()) {
            self.drafts.insert(before, left);
        }
    }

    /// Puts words back into the message box, before what is written there.
    pub fn put_back(&mut self, ui: &mut Ui, ids: &Ids, text: &str) {
        let both = in_front(text, ui.field_text(ids.composer));
        ui.set_field_text(ids.composer, &both);
    }

    /// The new session that `run` began has its name: it is in the list, and open, before its transcript is found.
    pub fn session_begins(&mut self, id: &str, run: &ActiveRun) {
        self.begun.push(SessionRecord {
            id: id.to_string(),
            provider: run.provider,
            model: run.model.clone().unwrap_or_default(),
            title: truncate_clean(&run.prompt, 80),
            repo: run.repo.clone(),
            cwd: run.cwd.clone(),
            branch: None,
            status: SessionStatus::Answering,
            last_role: String::new(),
            last_message: String::new(),
            recent_messages: Vec::new(),
            started_at: Some(run.sent_at),
            updated_at: Some(run.sent_at),
            last_turn_secs: None,
            active_secs: 0.0,
            turn_count: 1,
            tokens: TokenUsage::default(),
            images: Vec::new(),
            source_path: None,
            is_subagent: false,
            pending_questions: Vec::new(),
            archived: false,
            pinned: false,
            notes: String::new(),
            parent_session_id: None,
            custom_title: None,
            live: None,
            work: Default::default(),
        });
        self.list_begun();
        if self.selected_session().is_some() {
            self.composing_new_session = false;
        }
    }

    /// Keeps the sessions that just began in the list while it is read without them: a look that started earlier.
    pub(super) fn list_begun(&mut self) {
        let (now, runs) = (Utc::now(), &self.runs);
        self.begun.retain(|s| runs.is_running(&s.id) || s.updated_at.is_some_and(|t| now - t < chrono::Duration::seconds(60)));
        for s in &self.begun {
            if !self.snapshot.all_sessions.iter().any(|known| known.id == s.id) {
                self.snapshot.all_sessions.push(s.clone());
            }
        }
    }

    /// The first turn of a session that began here is over. `came_to_nothing`: its message is back in the box of its page,
    /// so with no transcript either there is no session, and the page is a new one again.
    pub fn begun_ended(&mut self, id: &str, came_to_nothing: bool) {
        let Some(at) = self.begun.iter().position(|s| s.id == id) else { return };
        if !came_to_nothing {
            (self.begun[at].status, self.begun[at].updated_at) = (SessionStatus::Idle, Some(Utc::now()));
            return;
        }
        self.begun.remove(at);
        // Only the line that stands in has nobody's words.
        self.snapshot.all_sessions.retain(|s| s.id != id || !s.last_role.is_empty());
        if self.selected_session_id.as_deref() == Some(id) && self.selected_session().is_none() {
            self.composing_new_session = true;
        }
    }

    /// The new-session page became session `id`: what is in the box was written for it.
    pub fn page_became(&mut self, id: &str) {
        self.selected_session_id = Some(id.to_string());
        self.box_of = Some(self.selected_session_id.clone());
    }

    /// Gives an unsent message back to a session that is not open, before what waits there.
    pub fn give_back(&mut self, session: &str, text: &str) {
        let there = self.drafts.entry(Some(session.to_string())).or_default();
        there.text = in_front(text, &there.text);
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
        let written = Draft { text: ui.field_text(ids.composer).to_string(), files: std::mem::take(&mut self.pending_attachments) };
        let both = Draft { text: item.prompt, files: item.attachments }.before(&written);
        ui.set_field_text(ids.composer, &both.text);
        self.pending_attachments = both.files;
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

        if scoped.is_empty() || self.other_talk().is_some() {
            ui.set_visible(ids.queue_tray, false);
            return;
        }
        ui.set_visible(ids.queue_tray, true);

        let other_note = if other_count > 0 {
            format!(" · +{other_count} in other sessions")
        } else {
            String::new()
        };
        let when = match self.failures.get(&self.selected_session_id) {
            _ if self.shown_run().is_some() => "sends when this turn finishes".to_string(),
            Some((_, why)) => format!("not sent: {}", truncate_clean(why, 160)),
            None => "not sent yet, Send Now sends it".to_string(),
        };
        ui.text(
            ids.queue_tray,
            Label::new(
                &format!("QUEUED FOR THIS SESSION ({}) · {when}{other_note}", scoped.len()),
                f.sans_semi,
                TEXT_SECONDARY,
                p.muted,
            )
            .ellipsis(Ellipsis::End),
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

/// A message that was written and not sent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Draft {
    pub text: String,
    pub files: Vec<PathBuf>,
}

impl Draft {
    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && self.files.is_empty()
    }

    /// This one and then `later`, in one message.
    fn before(mut self, later: &Draft) -> Draft {
        self.text = in_front(&self.text, &later.text);
        for file in &later.files {
            if !self.files.contains(file) {
                self.files.push(file.clone());
            }
        }
        self
    }
}

/// `text` and then what is `written` already, a line apart.
pub fn in_front(text: &str, written: &str) -> String {
    match (text.trim().is_empty(), written.trim().is_empty()) {
        (true, _) => written.to_string(),
        (_, true) => text.to_string(),
        _ => format!("{}\n\n{written}", text.trim_end()),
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
