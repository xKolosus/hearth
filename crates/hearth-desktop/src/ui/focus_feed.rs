#[allow(unused_imports)]
use super::*;
use super::message_render::{MailPeer, ROLE_AGENT_MAIL_IN, ROLE_AGENT_MAIL_OUT, ROLE_CHANGES, ROLE_STOPPED, ROLE_SWITCH};
use super::turn_card::TurnCards;
use hearth_core::openai_compat::ROLE_ERROR;

/// What was said last in a session, where the files it names are looked for.
fn said(s: &SessionRecord) -> Vec<String> {
    s.recent_messages.iter().map(|m| m.text.clone()).chain([s.last_message.clone()]).collect()
}
use hearth_core::delegation::{lead_tree, DEFAULT_MAX_DEPTH};
use hyperpane::select::TextPos;

/// How long a background-tasks scan stays fresh before the next inspector refresh asks for another.
const BG_TASKS_RESCAN: std::time::Duration = std::time::Duration::from_secs(3);

/// A place in the feed's text that outlives its nodes: the message, which of its texts, and the byte in it.
pub(crate) struct FeedText {
    /// `None`: the answer being written, which is not among the messages yet.
    item: Option<usize>,
    nth: usize,
    byte: usize,
    text: String,
}

/// What became of a message sent from Hearth to a session open in another app.
fn sent_note(m: &hearth_core::mailbox::AgentMessage) -> String {
    match m.read_at {
        Some(at) => format!("sent from Hearth, read at {}", at.with_timezone(&chrono::Local).format("%H:%M")),
        None => "sent from Hearth, waits for its next turn".to_string(),
    }
}

/// Concise timestamp and delivery note for an inline cross-agent mail card.
fn agent_mail_note(m: &hearth_core::mailbox::AgentMessage) -> String {
    let at = m.created_at.with_timezone(&chrono::Local).format("%H:%M");
    match m.read_at {
        Some(read) => format!("#{} · {at} · read at {}", m.id, read.with_timezone(&chrono::Local).format("%H:%M")),
        None => format!("#{} · {at} · unread", m.id),
    }
}

/// Resolves the peer label and optional clickable session id for a cross-agent message.
fn agent_mail_peer(
    peer_id: Option<&str>,
    fallback_repo: Option<&str>,
    for_person: bool,
    sessions: &[SessionRecord],
) -> (String, Option<String>) {
    if for_person {
        return ("You".to_string(), None);
    }
    if let Some(pid) = peer_id.filter(|s| !s.is_empty()) {
        if let Some(s) = sessions.iter().find(|s| s.id == pid) {
            let title = s.display_title();
            let combined = if !s.repo.is_empty() && !title.eq_ignore_ascii_case(&s.repo) {
                format!("{} · {title}", s.repo)
            } else {
                title
            };
            return (truncate_clean(&combined, 44), Some(s.id.clone()));
        }
        let short: String = pid.chars().take(8).collect();
        let label = match fallback_repo.filter(|r| !r.is_empty()) {
            Some(r) => truncate_clean(&format!("{r} ({short})"), 44),
            None => format!("Agent {short}"),
        };
        return (label, None);
    }
    let label = fallback_repo
        .filter(|r| !r.is_empty())
        .map(|r| truncate_clean(&format!("{r} agent"), 44))
        .unwrap_or_else(|| "Another agent".to_string());
    (label, None)
}

/// Adds a message just sent, and the answer that came with its run's end, where the transcript has neither yet.
/// `cut`: there are older items than these.
fn add_landing<'a>(items: &mut Vec<FeedItem<'a>>, prompt: &'a str, sent_at: DateTime<Utc>, answer: &'a [String], cut: bool) {
    // The transcript's times are the agent's own clock reading, a moment to either side.
    let from = sent_at - chrono::Duration::seconds(2);
    let has = |items: &[FeedItem], role: &str| {
        items.iter().any(|i| (i.role == role) && i.note.is_none() && i.timestamp.map_or(i.text.trim() == prompt.trim(), |t| t >= from))
    };
    let item = |role, text| FeedItem { role, text, timestamp: Some(sent_at), tool_name: None, model: None, provider: None, note: None, mail_peer: None };
    if !has(items, "user") {
        add_in_time(items, item("user", prompt), cut);
    }
    // As many answers as it wrote parts: the transcript says them all, if in other words.
    let said = items.iter().filter(|i| i.role == "assistant" && i.timestamp.is_some_and(|t| t >= from)).count();
    let missing = if said < answer.len() { super::live_answer::first_untold(items, sent_at, answer) } else { answer.len() };
    items.extend(answer[missing..].iter().filter(|a| !a.trim().is_empty()).map(|a| item("assistant", a)));
}

/// Adds a message of the person where it was said. With `cut`, one from before the first item is on an older page: a long
/// turn pushed it out of this one, and at the end it would look newly said.
fn add_in_time<'a>(items: &mut Vec<FeedItem<'a>>, item: FeedItem<'a>, cut: bool) {
    let later = items.iter().position(|i| i.timestamp > item.timestamp);
    if cut && later.is_some_and(|at| items[..at].iter().all(|i| i.timestamp.is_none())) {
        return;
    }
    items.insert(later.unwrap_or(items.len()), item);
}

/// Adds what was sent into the turn while it ran, until the transcript says it. `cut`: there are older items than these.
fn add_said<'a>(items: &mut Vec<FeedItem<'a>>, said: &'a [crate::runs::Said], cut: bool) {
    let bare = |s: &str| s.split_whitespace().collect::<String>();
    for s in said {
        let from = s.at - chrono::Duration::seconds(2);
        let told = items.iter().any(|i| i.role == "user" && i.timestamp.is_some_and(|t| t >= from) && bare(i.text) == bare(&s.text));
        if !told {
            let note = (!s.heard).then_some("goes in at its next step");
            let item = FeedItem { role: "user", text: &s.text, timestamp: Some(s.at), tool_name: None, model: None, provider: None, note, mail_peer: None };
            // One that still waits is the newest of all.
            if s.heard { add_in_time(items, item, cut) } else { items.push(item) }
        }
    }
}

/// Where a stopped turn ends among `items`: before the next message of the person. `None` on a page of older or newer
/// messages, where its question is not.
fn end_of_stopped(items: &[FeedItem<'_>], s: &crate::stopped::StoppedAnswer) -> Option<usize> {
    let asked = |from: DateTime<Utc>| items.iter().position(|i| i.role == "user" && i.timestamp.is_some_and(|t| t >= from && t <= s.ended_at));
    let question = asked(s.sent_at).or_else(|| asked(s.sent_at - chrono::Duration::seconds(2)))?;
    let next = |i: &FeedItem| i.role == "user" && i.timestamp.is_none_or(|t| t > s.ended_at);
    Some(items[question + 1..].iter().position(next).map_or(items.len(), |k| question + 1 + k))
}

/// Says "Stopped" where each stopped answer ends.
fn mark_stopped<'a>(items: &mut Vec<FeedItem<'a>>, stopped: impl Iterator<Item = &'a crate::stopped::StoppedAnswer>) {
    for s in stopped {
        if let Some(at) = end_of_stopped(items, s) {
            items.insert(at, FeedItem { role: ROLE_STOPPED, text: "", timestamp: Some(s.sent_at), tool_name: None, model: None, provider: None, note: None, mail_peer: None });
        }
    }
}

/// Puts the written part of the answers someone stopped where they were written: before the next message.
fn add_stopped<'a>(items: &mut Vec<FeedItem<'a>>, stopped: impl Iterator<Item = &'a crate::stopped::StoppedAnswer>) {
    for s in stopped {
        let missing = super::live_answer::first_untold(items, s.sent_at, &s.parts);
        let Some(at) = end_of_stopped(items, s) else { continue };
        let part = |text| FeedItem { role: "assistant", text, timestamp: Some(s.sent_at), tool_name: None, model: None, provider: None, note: None, mail_peer: None };
        items.splice(at..at, s.parts[missing..].iter().filter(|p| !p.trim().is_empty()).map(|p| part(p)));
    }
}

/// A question stopped before a word of its answer and sent again is said once.
fn drop_repeats(items: &mut Vec<FeedItem<'_>>) {
    let again = |i: usize, items: &[FeedItem]| {
        let (a, b) = (&items[i], &items[i + 1]);
        (a.role, b.role) == ("user", "user") && a.note.is_none() && b.note.is_none() && a.text.trim() == b.text.trim()
    };
    for i in (0..items.len().saturating_sub(1)).rev() {
        if again(i, items) {
            items.remove(i);
        }
    }
}

/// The header shows its worktree button from this width on.
const WORKTREE_BUTTON_FROM: f32 = 560.0;

impl RelayUiState {
    /// Keeps the messages the person sent from Hearth; the feed is drawn again when one was added or read.
    pub fn set_sent_mail(&mut self, mail: Vec<hearth_core::mailbox::AgentMessage>) {
        if mail != self.sent_mail {
            self.sent_mail = mail;
            self.selected_sig = 0;
        }
    }

    /// Keeps recent cross-agent mail so incoming and outgoing agent messages render inline inside each conversation.
    pub fn set_agent_mail(&mut self, mail: Vec<hearth_core::mailbox::AgentMessage>) {
        if mail != self.agent_mail {
            let changed_for_selected = match self.selected_session_id.as_deref() {
                Some(sid) => {
                    let is_ours = |m: &&hearth_core::mailbox::AgentMessage| {
                        m.to_session_id == sid || m.from_session_id.as_deref() == Some(sid)
                    };
                    !self.agent_mail.iter().filter(is_ours).eq(mail.iter().filter(is_ours))
                }
                None => false,
            };
            self.agent_mail = mail;
            if changed_for_selected {
                self.selected_sig = 0;
            }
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
        let session_switched = self.ensure_history_loaded_or_queued(is_list_near_bottom(ui, ids.insp_messages_list));
        if session_switched {
            self.subagents_expanded = None;
            self.subagents_show_all = false;
            self.plan_open = None;
            self.bg_tasks_expanded = None;
        }
        let prev_scroll = get_list_scroll(ui, ids.insp_messages_list);
        let was_near_bottom = is_list_near_bottom(ui, ids.insp_messages_list);

        let actual_feed_w = unzoom(ui.nodes[ids.insp_messages_list].rect.w);
        let feed_list_w = if actual_feed_w > 60.0 {
            actual_feed_w
        } else {
            // Never laid out yet: what the panels will leave it, or all of it is wrapped twice.
            let aux_w = if self.aux_shows() { self.config.ui_inspector_w + 1.0 } else { 0.0 };
            let side_w = if self.sidebar_hidden_manual { 0.0 } else { self.config.ui_sidebar_w + 1.0 };
            let win_w = if ui.size.0 > 400.0 { unzoom(ui.size.0) } else { 1420.0 };
            (win_w - crate::controller::panels::RAIL - side_w - aux_w).max(320.0)
        };
        self.last_feed_w = feed_list_w;
        // Ctrl+Shift+N and the project's menu do the same: a narrow header leaves its room to the title.
        let open = self.selected_session().is_some();
        let git = open && self.in_git();
        // A new session has its own button for it, where it is written.
        ui.set_visible(ids.btn_new_worktree, git && feed_list_w >= WORKTREE_BUTTON_FROM);
        ui.set_visible(ids.btn_show_diff, git);
        let (margin, feed_inner_w) = feed_measure(feed_list_w);
        set_feed_margins(ui, ids, margin);

        let away = if self.wrap_seen_only { self.items_out_of_view(ui, ids) } else { Vec::new() };
        self.keep_feed_selection(ui);
        self.live_answer.leave();
        self.feed_items.clear();
        self.feed_unwrapped.clear();
        ui.clear(ids.insp_messages_list);
        ids.prune_context_targets(ui);
        ids.btn_hist_older = None;
        ids.btn_hist_oldest = None;
        ids.btn_hist_newer = None;
        ids.btn_hist_latest = None;
        ids.btn_hist_toggle_tools = None;
        let shown = self.other_talk().map(|(pc, id)| format!("{pc}/{id}"));
        self.feed_folds.begin(shown.or_else(|| self.selected_session_id.clone()));
        ids.message_link_buttons.clear();
        ids.login_buttons.clear();
        ids.message_copy_buttons.clear();
        ids.mail_session_buttons.clear();
        ids.btn_feed_back_to_parent = None;
        ids.subagent_open_buttons.clear();
        ids.team_clicks.clear();
        ids.btn_toggle_subagents = None;
        ids.btn_toggle_plan = None;
        ids.btn_subagents_show_all = None;
        ids.feed_thumb_canvases.clear();
        ids.image_preview_buttons.clear();

        self.sync_other_note(ui, ids);
        if self.other_talk().is_some() {
            let mut folds = std::mem::take(&mut self.feed_folds);
            self.feed_items = self.render_other_talk(ui, ids, feed_inner_w, &mut folds);
            self.feed_folds = folds;
            self.restore_feed_selection(ui, ids);
            set_list_scroll(ui, ids.insp_messages_list, if was_near_bottom { 1e9_f32 } else { prev_scroll });
            // Of this PC's sessions none is open, so all of these go.
            self.refresh_live_strip(ui, ids);
            self.refresh_queue_tray(ui, ids);
            self.refresh_permission_bar(ui, ids);
            self.refresh_question_panel(ui, ids);
            return;
        }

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
                Some(br) if self.config.is_own_branch(br) => {
                    (format!("⎇ {br}"), p.ember_bright, p.ember_soft)
                }
                Some(br) if !br.is_empty() => {
                    (format!("{} · {br}", sel.repo), p.body, p.surface)
                }
                _ => (sel.repo.clone(), p.body, p.surface),
            };
            // The status and the turns stand after it: about half of the line, 7 px a letter, is the branch's.
            ui.set_text(ids.insp_repo_badge, &truncate_clean(&repo_label, (feed_list_w / 14.0) as usize));
            ui.set_color(ids.insp_repo_badge, repo_ink);
            ui.set_fill(ids.insp_repo_badge, Some(repo_bg));

            self.refresh_state_word(ui, ids);
            crate::pr_badge::show_header(ui, &ids.pr_header, self.pr_badges.for_session(&sel), &p);

            let meta_line = format!(
                "{} · {} · {} active",
                truncate_clean(&crate::run_menus::model_display_name(&sel.model), 32),
                crate::project_picker::plural(sel.turn_count as usize, "turn"),
                super::row_state::roughly(super::inspector::session_times(&sel, &self.snapshot.ledger_runs).1),
            );
            ui.set_text(ids.insp_meta, &meta_line);

            let (target_line, target_ink) = if let Some(next) = self.pending_switch_provider() {
                let who = provider_display_short(next);
                let line = if !sel.provider.uses_folder() && !next.uses_folder() {
                    format!("Switching to {who} in this chat")
                } else if next.uses_folder() && sel.cwd.is_none() && self.draft_folder.is_none() {
                    format!("Switching to {who} \u{b7} choose a folder on Send")
                } else {
                    format!("Continuing this chat with {who}")
                };
                (line, p.accent)
            } else {
                let line = match sel.branch.as_deref() {
                    Some(br) if !br.is_empty() => format!("{} · {br}", sel.repo),
                    _ => sel.repo.clone(),
                };
                (line, p.ink)
            };
            ui.set_text(ids.insp_target_label, &target_line);
            ui.set_color(ids.insp_target_label, target_ink);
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
                Provider::Vercel => "Vercel",
                Provider::Added(p) => p.name(),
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

            // Ancestor sessions continued into this one (cross-provider switches) are stitched above on the
            // first/only page so the conversation reads continuously in one view.
            let ancestor_ids = if hist_for_sel.is_none_or(|h| !h.has_older) {
                crate::controller::provider_switch::ancestors_of(&self.thread_links, &sel.id)
            } else {
                Vec::new()
            };
            let ancestors: Vec<&SessionRecord> = ancestor_ids
                .iter()
                .filter_map(|id| self.snapshot.find_session(id))
                .collect();
            let switch_labels: Vec<String> = (0..ancestors.len())
                .map(|idx| {
                    let next_prov = ancestors.get(idx + 1).map_or(sel.provider, |s| s.provider);
                    format!("Switched to {}", provider_display_short(next_prov))
                })
                .collect();
            let mut items: Vec<FeedItem<'_>> = Vec::new();
            for (idx, anc) in ancestors.iter().enumerate() {
                let start = anc.recent_messages.len().saturating_sub(18);
                for msg in &anc.recent_messages[start..] {
                    if !self.show_history_tools && msg.role == "tool" {
                        continue;
                    }
                    items.push(FeedItem {
                        role: &msg.role,
                        text: &msg.text,
                        timestamp: msg.timestamp,
                        tool_name: msg.tool_name.as_deref(),
                        model: (!anc.model.is_empty()).then_some(anc.model.as_str()),
                        provider: Some(anc.provider),
                        note: None,
                        mail_peer: None,
                    });
                }
                items.push(FeedItem {
                    role: ROLE_SWITCH,
                    text: &switch_labels[idx],
                    timestamp: anc.updated_at,
                    tool_name: None,
                    model: None,
                    provider: None,
                    note: None,
                    mail_peer: None,
                });
            }

            let mut inline_switch_labels: Vec<String> = Vec::new();
            let mut inline_switch_at: Vec<(usize, usize)> = Vec::new();
            let current_start = items.len();
            if use_paged {
                let mut prev_turn_prov: Option<Provider> = None;
                for msg in &self.active_history.as_ref().unwrap().messages {
                    if let Some(mp) = msg.provider {
                        if let Some(prev) = prev_turn_prov {
                            if prev != mp && msg.role == "user" {
                                let label_idx = inline_switch_labels.len();
                                inline_switch_labels.push(format!("Switched to {}", provider_display_short(mp)));
                                inline_switch_at.push((items.len(), label_idx));
                            }
                        }
                        prev_turn_prov = Some(mp);
                    }
                    items.push(FeedItem {
                        role: &msg.role,
                        text: &msg.text,
                        timestamp: msg.timestamp,
                        tool_name: msg.tool_name.as_deref(),
                        model: msg.model.as_deref(),
                        provider: msg.provider,
                        note: None,
                        mail_peer: None,
                    });
                }
            } else {
                let start = sel.recent_messages.len().saturating_sub(18);
                for msg in &sel.recent_messages[start..] {
                    if !self.show_history_tools && msg.role == "tool" {
                        continue;
                    }
                    items.push(FeedItem {
                        role: &msg.role,
                        text: &msg.text,
                        timestamp: msg.timestamp,
                        tool_name: msg.tool_name.as_deref(),
                        model: None,
                        provider: None,
                        note: None,
                        mail_peer: None,
                    });
                }
            }
            for &(pos, label_idx) in inline_switch_at.iter().rev() {
                items.insert(
                    pos,
                    FeedItem {
                        role: ROLE_SWITCH,
                        text: &inline_switch_labels[label_idx],
                        timestamp: items.get(pos).and_then(|i| i.timestamp),
                        tool_name: None,
                        model: None,
                        provider: None,
                        note: None,
                        mail_peer: None,
                    },
                );
            }
            let _ = current_start;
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
                    FeedItem { role: "user", text: &m.body, timestamp: Some(m.created_at), tool_name: None, model: None, provider: None, note: Some(note), mail_peer: None },
                );
            }
            // Cross-agent mail sent to or from this session appears inline chronologically (T3-style) with a clickable
            // link to the peer session instead of forcing a trip to the Agent chat tab.
            let cross_mail: Vec<(&hearth_core::mailbox::AgentMessage, bool, String, Option<String>, String)> = self
                .agent_mail
                .iter()
                .filter(|m| {
                    let incoming = m.to_session_id == sel.id;
                    let outgoing = m.from_session_id.as_deref() == Some(sel.id.as_str());
                    incoming || outgoing
                })
                .filter(|m| first.is_none_or(|t| m.created_at >= t) && last.is_none_or(|t| m.created_at <= t))
                .map(|m| {
                    let incoming = m.to_session_id == sel.id;
                    let is_self = incoming && m.from_session_id.as_deref() == Some(sel.id.as_str());
                    let (peer_label, peer_sid) = if is_self {
                        ("Self note".to_string(), None)
                    } else if incoming {
                        agent_mail_peer(m.from_session_id.as_deref(), m.repo.as_deref(), false, &self.snapshot.all_sessions)
                    } else {
                        agent_mail_peer(Some(m.to_session_id.as_str()), m.repo.as_deref(), m.is_for_person(), &self.snapshot.all_sessions)
                    };
                    (m, incoming, peer_label, peer_sid, agent_mail_note(m))
                })
                .collect();
            for (m, incoming, peer_label, peer_sid, note) in &cross_mail {
                let at = items.iter().rposition(|i| i.timestamp.is_some_and(|t| t <= m.created_at)).map_or(0, |k| k + 1);
                let role = if *incoming { ROLE_AGENT_MAIL_IN } else { ROLE_AGENT_MAIL_OUT };
                items.insert(
                    at,
                    FeedItem {
                        role,
                        text: &m.body,
                        timestamp: Some(m.created_at),
                        tool_name: None,
                        model: None,
                        provider: None,
                        note: Some(note),
                        mail_peer: Some(MailPeer { label: peer_label, session_id: peer_sid.as_deref() }),
                    },
                );
            }
            // What was just sent shows at once, and its answer as soon as it is there; the transcript takes over.
            add_stopped(&mut items, self.stopped.of(&sel.id));
            let landing = self.landing(Some(&sel.id)).filter(|_| page.is_none_or(|h| !h.has_newer));
            let landing = landing.map(|r| {
                let ended = self.shown_run().is_none();
                (r.prompt.clone(), r.sent_at, if ended { r.parts.clone() } else { Vec::new() }, r.said.iter().filter(|s| s.heard || !ended).cloned().collect::<Vec<_>>())
            });
            if let Some((prompt, sent_at, answer, said)) = &landing {
                let cut = page.map_or(sel.recent_messages.len() > 18, |h| h.has_older);
                add_landing(&mut items, prompt, *sent_at, answer, cut);
                add_said(&mut items, said, cut);
            }
            drop_repeats(&mut items);
            mark_stopped(&mut items, self.stopped.of(&sel.id));
            let rendered_count = items.len();
            let live_from = self.live_parts_told(&items);
            let at_end = page.is_none_or(|h| !h.has_newer);
            // Its own transcript says it by now.
            let told = items.last().is_some_and(|i| i.role == ROLE_ERROR);
            let title = sel.display_title();
            let cards = TurnCards {
                turns: self.turns.of(&sel.id).collect(),
                landing: self.bringing.as_ref().filter(|(s, _)| *s == sel.id).map(|(_, state)| state),
                busy: self.runs.for_session(&sel.id).is_some() || sel.status.is_active(),
                title: &title,
            };
            for turn in cards.turns.iter().filter(|t| last.is_none_or(|l| t.ended_at <= l)) {
                // Under its answer. On a page of newer messages neither is there.
                if let Some(at) = items.iter().rposition(|i| i.timestamp.is_some_and(|t| t <= turn.ended_at)) {
                    items.insert(at + 1, FeedItem { role: ROLE_CHANGES, text: "", timestamp: Some(turn.ended_at), tool_name: None, model: None, provider: None, note: None, mail_peer: None });
                }
            }
            let answers = self.shown_run().is_some_and(|r| r.parts.iter().skip(live_from).any(|part| !part.trim().is_empty()));
            self.feed_folds.thinks = at_end && !answers && self.is_working(&sel);
            self.feed_items = render_feed_items(
                ui,
                ids,
                &p,
                &f,
                prov,
                &model_short,
                &items,
                feed_inner_w,
                &thumbs_ref,
                &mut needed_thumbs,
                &away,
                &cards,
                &mut self.feed_folds,
            );
            self.feed_unwrapped = if away.len() == self.feed_items.len() { away.iter().map(Option::is_some).collect() } else { Vec::new() };
            self.restore_feed_selection(ui, ids);
            for path in needed_thumbs {
                self.request_thumbnail(&path);
            }

            if at_end {
                self.place_live_answer(ui, ids, live_from, feed_inner_w);
            } else {
                self.live_answer = Default::default();
            }
            if !told {
                self.render_failure(ui, ids, feed_inner_w);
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

            self.render_plan(ui, ids, &sel);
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
                    quota: &self.counting_quota(),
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
            ui.set_text(ids.insp_target_label, &self.new_session_line());
            ui.set_color(ids.insp_target_label, p.muted);
            self.refresh_elsewhere(ui, ids);
            let (title, hint, empty) = if self.composing_new_session {
                ("New session", "Choose who answers and the model below", "Your first message starts the session.")
            } else {
                ("No session selected", "Start a new session or pick one from the sidebar", "No messages to display.")
            };
            ui.set_text(ids.insp_model, title);
            let repo_badge = if self.needs_folder() {
                "No folder yet"
            } else if !self.draft_provider.uses_folder() && target_repo == "general" {
                "General chat"
            } else {
                &target_repo
            };
            ui.set_text(ids.insp_repo_badge, repo_badge);
            ui.set_color(ids.insp_repo_badge, p.body);
            ui.set_fill(ids.insp_repo_badge, Some(p.surface));
            ui.set_visible(ids.insp_status_badge, false);
            crate::pr_badge::show_header(ui, &ids.pr_header, None, &p);
            ui.set_text(ids.insp_meta, hint);
            ui.set_text(ids.btn_handoff, "Hand off →");
            ui.set_fill(ids.btn_handoff, Some(p.surface_alt));
            ui.set_border(ids.btn_handoff, Some((1.0, p.line)));
            ui.set_color(ids.btn_handoff, p.muted);
            let landing = self.landing(None).map(|r| (r.provider, r.prompt.clone(), r.sent_at, r.parts.clone(), r.kind));
            if let Some((prov, prompt, sent_at, answer, _)) = landing.filter(|l| l.4 == crate::runs::RunKind::NewSession) {
                self.insp_provider_state.set(Some(prov));
                ui.set_text(ids.insp_model, &truncate_clean(&prompt, 80));
                let who = provider_display_short(prov);
                let meta = if self.failures.contains_key(&self.selected_session_id) && self.shown_run().is_none() { format!("{who} did not answer") } else { format!("Starting with {who}") };
                ui.set_text(ids.insp_meta, &meta);
                let mut items = Vec::new();
                add_landing(&mut items, &prompt, sent_at, if self.shown_run().is_none() { &answer } else { &[] }, false);
                let thumbs = Rc::clone(&self.thumbs_shared);
                let mut needed = Vec::new();
                self.feed_items = render_feed_items(ui, ids, &p, &f, prov, provider_display_short(prov), &items, feed_inner_w, &thumbs, &mut needed, &[], &TurnCards::default(), &mut self.feed_folds);
                self.place_live_answer(ui, ids, 0, feed_inner_w);
                for path in needed {
                    self.request_thumbnail(&path);
                }
            } else if self.shown_run().is_none() {
                ui.text(
                    ids.insp_messages_list,
                    Label::new(empty, f.sans, TEXT_UI, p.muted),
                    Style::new().pad(4.0, 8.0, 4.0, 8.0),
                );
            }
            self.render_failure(ui, ids, feed_inner_w);
        }

        // Keep persistent live ember strip, queue tray (scoped to selected session!), permission bar & perm chip synced
        self.refresh_live_strip(ui, ids);
        self.refresh_queue_tray(ui, ids);
        self.refresh_permission_bar(ui, ids);
        self.refresh_question_panel(ui, ids);
        self.sync_draft_provider_ui(ui, ids);
        self.refresh_bg_tasks(ui, ids);
    }

    /// Why the last message got no answer, where the answer would be.
    fn render_failure(&self, ui: &mut Ui, ids: &mut Ids, width: f32) {
        let shown = self.failures.get(&self.selected_session_id).filter(|_| self.shown_run().is_none());
        let Some((who, why)) = shown else { return };
        let landed = self.selected_session_id.as_ref().and_then(|id| self.landed.get(id));
        let began = landed.is_some_and(|r| !r.stream_text.trim().is_empty());
        super::message_render::render_error(ui, ids, &self.palette, &fonts(), *who, None, why, began, width);
    }

    /// The height (in 100% units) of each message well outside the view, `None` for those in it or near it.
    fn items_out_of_view(&self, ui: &Ui, ids: &Ids) -> Vec<Option<f32>> {
        let view = ui.nodes[ids.insp_messages_list].rect;
        let near = view.h / 2.0;
        let item = |&id: &Id| {
            let r = ui.nodes[id].rect;
            (r.h > 0.0 && (r.bottom() < view.y - near || r.y > view.bottom() + near)).then(|| unzoom(r.h))
        };
        self.feed_items.iter().map(item).collect()
    }

    /// Remembers the text selected in the feed by message, as the feed is about to be built again: a line arrives in a
    /// running answer, or the ages on the messages change.
    pub(super) fn keep_feed_selection(&mut self, ui: &Ui) {
        let switched = self.feed_session != self.selected_session_id;
        self.feed_session.clone_from(&self.selected_session_id);
        let live = self.live_answer.node().map(|id| (None, id));
        let place = |p: TextPos| {
            live.into_iter().chain(self.feed_items.iter().enumerate().map(|(i, &id)| (Some(i), id))).find_map(|(item, id)| {
                let nth = ui.selectable_in(id).iter().position(|&n| n == p.node)?;
                Some(FeedText { item, nth, byte: p.byte, text: ui.selectable_text(p.node).to_string() })
            })
        };
        let now = ui.text_selection().and_then(|(a, b)| Some((place(a)?, place(b)?)));
        // One in a message that a drag of a panel left unwrapped waits until the message is back.
        let waits = !switched && self.feed_unwrapped.contains(&true);
        self.feed_selection = now.filter(|_| !switched).or_else(|| self.feed_selection.take().filter(|_| waits));
    }

    /// Selects the same text again, unless it is gone or no longer says the same.
    pub(super) fn restore_feed_selection(&mut self, ui: &mut Ui, ids: &Ids) {
        let Some((a, b)) = &self.feed_selection else { return };
        let live = self.live_answer.node();
        let find = |t: &FeedText| {
            let same = |&n: &Id| ui.selectable_text(n).starts_with(&t.text);
            let at = |id: Id| ui.selectable_in(id).get(t.nth).copied().filter(same);
            let node = match t.item {
                Some(item) => self.feed_items.get(item).and_then(|&id| at(id)).or_else(|| self.feed_items.iter().find_map(|&id| at(id))),
                // It grows in its place, until it is one of the last messages.
                None => live.and_then(at).or_else(|| {
                    let mut last = live.into_iter().chain(self.feed_items.iter().rev().copied());
                    last.find_map(|id| ui.selectable_in(id).into_iter().find(same))
                }),
            }?;
            Some(TextPos { node, byte: t.byte })
        };
        if let (Some(a), Some(b)) = (find(a), find(b)) {
            ui.select_text(ids.insp_messages_list, a, b);
        }
    }

    #[cfg(test)]
    pub(crate) fn feed_unwrapped_count(&self) -> usize {
        self.feed_unwrapped.iter().filter(|&&left| left).count()
    }

    /// Whether a message left unwrapped by a drag can be seen.
    pub(crate) fn feed_needs_wrap(&self, ui: &Ui, ids: &Ids) -> bool {
        let view = ui.nodes[ids.insp_messages_list].rect;
        self.feed_items.iter().zip(&self.feed_unwrapped).any(|(&id, &left)| {
            let r = ui.nodes[id].rect;
            left && r.bottom() > view.y && r.y < view.bottom()
        })
    }

    /// The message at the top of the view, and how far into it the view begins.
    pub(crate) fn feed_place(&self, ui: &Ui, ids: &Ids) -> FeedPlace {
        let list = ids.insp_messages_list;
        if is_list_near_bottom(ui, list) {
            return FeedPlace::Bottom;
        }
        let top = ui.nodes[list].rect.y;
        let first = self.feed_items.iter().enumerate().find(|(_, &id)| ui.nodes[id].rect.bottom() > top);
        let Some((item, &id)) = first else { return FeedPlace::Scrolled(get_list_scroll(ui, list)) };
        let r = ui.nodes[id].rect;
        FeedPlace::At { item, share: (top - r.y) / r.h.max(1.0) }
    }

    /// Scrolls the feed back to `place` once it has been laid out at its new width.
    pub(crate) fn restore_feed_place(&self, ui: &mut Ui, ids: &Ids, place: FeedPlace) {
        let list = ids.insp_messages_list;
        let to = match place {
            FeedPlace::Bottom => 1e9,
            FeedPlace::Scrolled(to) => to,
            FeedPlace::At { item, share } => {
                let Some(&id) = self.feed_items.get(item) else { return };
                let r = ui.nodes[id].rect;
                (get_list_scroll(ui, list) + r.y + share * r.h - ui.nodes[list].rect.y).round()
            }
        };
        set_list_scroll(ui, list, to);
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
                    let artifacts = hearth_core::scan_session_artifacts_with_messages(&paths, &session, &said(&session));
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
        st.slots.iter().filter(|v| super::jobs::is_live_job(&v.slot) && super::jobs::is_job_of(s, &v.slot)).collect()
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
        let list = ids.bg_tasks_list;
        ids.job_cards.retain(|c| c.2 != list);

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

        let wide = unzoom(ui.nodes[list].rect.w);
        for view in anvil_slots.iter().take(4) {
            self.render_job(ui, ids, list, view, if wide > 200.0 { wide } else { 250.0 }, now);
        }
        if let more @ 1.. = anvil_slots.len().saturating_sub(4) {
            let said = format!("{more} more of its jobs wait: see Claims");
            ui.text(list, Label::new(&said, f.sans, TEXT_SECONDARY, p.muted), Style::new().pad(8.0, 2.0, 8.0, 2.0));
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
                    .gap(3.0)
                    .clickable(),
            );
            let open_log = if task.log_path.is_some() { ": open its log" } else { "" };
            ui.set_name(card, &format!("{}{open_log}", task.label));
            if let Some(log) = &task.log_path {
                ids.bg_task_open_buttons.push((card, log.clone()));
            }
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
                Label::new(&truncate_clean(&task.label, 90), f.sans_med, TEXT_SECONDARY, p.ink)
                    .ellipsis(Ellipsis::End),
                Style::new().w(Len::Fill(1.0)),
            );
            if task.log_path.is_some() {
                ui.text(top, Label::new("Open log", f.sans, TEXT_SECONDARY, p.muted), Style::new());
            }

            let (size, updated, status) = (fmt_bytes(task.size_bytes), task.updated_at, task.status.clone());
            let meta = move |now: DateTime<Utc>| match updated {
                Some(_) => format!("{size} · {}", format_ago(updated, now)),
                None if status.is_empty() => size.clone(),
                None => format!("{size} · {status}"),
            };
            let meta_label = ui.text(
                card,
                Label::new(&meta(now), f.tab, TEXT_HEADER, p.muted)
                    .ellipsis(Ellipsis::End),
                Style::new().w(Len::Fill(1.0)),
            );
            clocks::keep(meta_label, now, meta);

            let tail = task.last_line.trim();
            if !tail.is_empty() {
                ui.text(
                    card,
                    Label::new(&truncate_clean(tail, 120), f.tab, TEXT_HEADER, p.muted)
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
                },
            );
        }
    }

}

/// Where the reader is in the conversation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum FeedPlace {
    /// At the end, following it.
    Bottom,
    /// In this message, this share of its height down.
    At { item: usize, share: f32 },
    Scrolled(f32),
}

/// The margins beside the conversation and its text's width, in a feed `w` wide: a centred reading measure of about
/// 780 px, with 24 px kept at each side of a narrow one.
pub(super) fn feed_measure(w: f32) -> (f32, f32) {
    let margin = ((w - 780.0) * 0.5).clamp(24.0, 220.0);
    (margin, (w - margin * 2.0).max(200.0))
}

pub(super) fn set_feed_margins(ui: &mut Ui, ids: &Ids, margin: f32) {
    ui.nodes[ids.insp_messages_list].style.pad = [margin, 18.0, margin, 18.0];
    ui.nodes[ids.composer_wrap].style.pad = [margin, 6.0, margin, 16.0];
    ui.mark_dirty(ids.insp_messages_list);
    ui.mark_dirty(ids.composer_wrap);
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

pub(crate) fn is_list_near_bottom(ui: &Ui, list_id: Id) -> bool {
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

/// Scrolls a laid out list down until `item` is seen whole, or from its top when it is taller than the view.
pub(super) fn show_whole(ui: &mut Ui, list: Id, item: Id) {
    let (all, r, pad) = (ui.nodes[list].rect, ui.nodes[item].rect, ui.nodes[list].style.pad);
    // A list shows its rows inside its padding only; that is in the design's pixels.
    let scale = crate::theme::zoom();
    let view = Rect::new(all.x, all.y + pad[1] * scale, all.w, (all.h - (pad[1] + pad[3]) * scale).max(0.0));
    let hidden = r.bottom() - view.bottom();
    if hidden <= 0.0 {
        return;
    }
    let last = ui.nodes[list].children.last() == Some(&item);
    let to = if last && r.h <= view.h { 1e9 } else { get_list_scroll(ui, list) + hidden.min(r.y - view.y).max(0.0) };
    set_list_scroll(ui, list, to);
}

pub(super) fn set_list_scroll(ui: &mut Ui, list_id: Id, to: f32) {
    if let Kind::List { scroll, .. } = &mut ui.nodes[list_id].kind {
        *scroll = to.max(0.0);
    }
    ui.mark_dirty(list_id);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stopped::StoppedAnswer;

    /// A long turn pushed its own question out of the page, and it showed again under the newest step.
    #[test]
    fn a_question_on_an_older_page_is_not_said_again_at_the_end() {
        let t = |s: i64| DateTime::<Utc>::from_timestamp(1_800_000_000 + s, 0).unwrap();
        let step = |s| FeedItem { role: "tool", text: "ran a command", timestamp: Some(t(s)), tool_name: None, model: None, provider: None, note: None, mail_peer: None };
        let told = |items: &[FeedItem]| items.iter().map(|i| i.role.to_string()).collect::<Vec<_>>();
        let said = [crate::runs::Said { id: "a".into(), text: "and this".into(), at: t(60), heard: true }];
        let mut long = vec![step(600), step(900)];
        add_landing(&mut long, "make a tool", t(0), &[], true);
        add_said(&mut long, &said, true);
        assert_eq!(told(&long), ["tool", "tool"], "both are further up");
        // All of the conversation is here and the transcript has not told it yet: it stands where it was said.
        let mut whole = vec![step(5), step(90)];
        add_landing(&mut whole, "make a tool", t(0), &[], false);
        add_said(&mut whole, &said, false);
        assert_eq!(told(&whole), ["user", "tool", "user", "tool"]);
        let mut fresh = vec![step(-20)];
        add_landing(&mut fresh, "go on", t(0), &[], true);
        assert_eq!(told(&fresh), ["tool", "user"]);
    }

    #[test]
    fn a_stopped_answer_stays_before_the_next_question_and_a_question_asked_again_shows_once() {
        let t = |s: i64| DateTime::<Utc>::from_timestamp(1_800_000_000 + s, 0).unwrap();
        let item = |role, text, s| FeedItem { role, text, timestamp: Some(t(s)), tool_name: None, model: None, provider: None, note: None, mail_peer: None };
        let told = |items: &[FeedItem]| items.iter().map(|i| format!("{}: {}", i.role, i.text)).collect::<Vec<_>>();
        let half = StoppedAnswer { session: "s".into(), sent_at: t(10), ended_at: t(14), parts: vec!["Once upon".into()] };
        let mut items = vec![
            item("user", "Hi", 0),
            item("assistant", "Hello", 1),
            item("user", "A story", 10),
            item("user", "A story", 50),
            item("user", "A story", 60),
            item("assistant", "A plum", 61),
        ];
        add_stopped(&mut items, std::iter::once(&half));
        drop_repeats(&mut items);
        let whole = ["user: Hi", "assistant: Hello", "user: A story", "assistant: Once upon", "user: A story", "assistant: A plum"];
        assert_eq!(told(&items), whole);
        // Drawn again, or the transcript holds it after all.
        add_stopped(&mut items, std::iter::once(&half));
        assert_eq!(told(&items), whole);
        // It says that it was stopped, also when no word had come, however long the assistant took to begin.
        mark_stopped(&mut items, std::iter::once(&half));
        assert_eq!(told(&items)[3..5], ["assistant: Once upon", "stopped: "]);
        let mute = StoppedAnswer { parts: Vec::new(), ..half.clone() };
        let mut alone = vec![item("user", "Hi", 0), item("user", "A story", 13)];
        add_stopped(&mut alone, std::iter::once(&mute));
        mark_stopped(&mut alone, std::iter::once(&mute));
        assert_eq!(told(&alone), ["user: Hi", "user: A story", "stopped: "]);
        // A page of older messages, without its question.
        let mut older = vec![item("user", "Hi", 0), item("assistant", "Hello", 1)];
        add_stopped(&mut older, std::iter::once(&half));
        assert_eq!(older.len(), 2);
    }
}
