#[allow(unused_imports)]
use super::*;

impl RelayUiState {
    pub fn has_pending_history(&self) -> bool {
        self.history_pending_req.is_some()
    }

    pub fn has_pending_async(&self) -> bool {
        self.has_pending_thumbnails()
            || self.has_pending_history()
            || self.lightbox.borrow().loading
            || self.bg_tasks.pending
            || !self.runs.is_empty()
    }

    /// The strip's dots and clock run for a session at work in another app too: only drawing, for eyes that see it.
    pub fn strip_moves(&self) -> bool {
        self.view == ViewMode::Focus && self.working_elsewhere().is_some()
    }

    fn ensure_history_worker(&mut self) {
        if self.history_req_tx.is_some() {
            return;
        }
        let (req_tx, req_rx) = mpsc::channel::<HistoryRequest>();
        let (res_tx, res_rx) = mpsc::channel::<HistoryResponse>();
        thread::spawn(move || {
            while let Ok(req) = req_rx.recv() {
                let result = execute_history_request(&req);
                let resp = HistoryResponse {
                    req_id: req.req_id,
                    session_id: req.session_id,
                    mode: req.mode,
                    result,
                };
                if res_tx.send(resp).is_err() {
                    break;
                }
            }
        });
        self.history_req_tx = Some(req_tx);
        self.history_res_rx = Some(res_rx);
    }

    /// Whether the open conversation has new lines below what is shown. Someone who went back to an older page, or reads
    /// further up while new ones come (`near_end` is false), hears of them once: by the bar at the end.
    pub(super) fn tail_grew(&self, near_end: bool) -> bool {
        self.active_history.as_ref().is_some_and(|h| {
            // Only new lines are missing below, no page that was let go.
            let only_new = h.end_offset >= h.file_len;
            (!h.has_newer || (near_end && only_new)) && !h.loading && std::fs::metadata(&h.source_path).is_ok_and(|m| m.len() != h.file_len)
        })
    }

    /// Ensures the bounded history state matches the currently selected session.
    /// Immediately drops the previous session's history window on session switch so RAM stays O(1).
    /// Returns `true` when switching to a newly selected session.
    pub(super) fn ensure_history_loaded_or_queued(&mut self, near_end: bool) -> bool {
        let Some(sel) = self.selected_session() else {
            self.active_history = None;
            self.history_pending_req = None;
            return false;
        };
        let Some(source_path) = sel.source_path.clone() else {
            // Synthetic / non-file session: release any previous session's history buffer
            self.active_history = None;
            self.history_pending_req = None;
            return false;
        };
        let sel_id = sel.id.clone();
        let sel_prov = sel.provider;

        let grew = self.tail_grew(near_end);
        if let Some(hist) = self.active_history.as_mut() {
            if hist.session_id == sel_id && hist.source_path == source_path {
                // At the end the new lines are read. Further up they would take the place of what is being read.
                if grew && near_end {
                    self.dispatch_history_request(sel_id, source_path, sel_prov, HistoryLoadMode::Latest);
                } else if grew {
                    hist.has_newer = true;
                }
                return false;
            }
        }

        // Switching to a different session: deterministically drop the old window immediately.
        self.active_history = Some(SessionHistoryState {
            session_id: sel_id.clone(),
            source_path: source_path.clone(),
            provider: sel_prov,
            file_len: 0,
            messages: Vec::new(),
            start_offset: 0,
            end_offset: 0,
            has_older: false,
            has_newer: false,
            loading: true,
            error: None,
        });
        self.dispatch_history_request(sel_id, source_path, sel_prov, HistoryLoadMode::Latest);
        true
    }

    fn dispatch_history_request(
        &mut self,
        session_id: String,
        path: PathBuf,
        provider: Provider,
        mode: HistoryLoadMode,
    ) {
        self.history_req_seq = self.history_req_seq.wrapping_add(1);
        let req_id = self.history_req_seq;
        let req = HistoryRequest {
            req_id,
            session_id: session_id.clone(),
            path,
            provider,
            mode,
            include_tools: self.show_history_tools,
        };
        if let Some(hist) = self.active_history.as_mut() {
            if hist.session_id == session_id {
                hist.loading = true;
                hist.error = None;
            }
        }
        if self.thumb_sync_mode {
            let result = execute_history_request(&req);
            self.history_pending_req = None;
            self.apply_history_result(session_id, mode, result);
            return;
        }
        self.ensure_history_worker();
        self.history_pending_req = Some(req_id);
        if let Some(tx) = &self.history_req_tx {
            let _ = tx.send(req);
        }
    }

    /// Applies a loaded disk page into `active_history` while strictly enforcing
    /// `HISTORY_WINDOW_MAX` messages in memory via sliding-window eviction + `shrink_to`.
    fn apply_history_result(
        &mut self,
        session_id: String,
        mode: HistoryLoadMode,
        result: Result<HistoryPage, String>,
    ) {
        let Some(hist) = self.active_history.as_mut() else {
            return;
        };
        if hist.session_id != session_id {
            return;
        }
        hist.loading = false;
        match result {
            Err(err) => {
                hist.error = Some(err);
            }
            Ok(page) => {
                hist.error = None;
                hist.file_len = page.file_len;
                match mode {
                    HistoryLoadMode::Latest | HistoryLoadMode::Oldest => {
                        let mut msgs = page.messages;
                        let mut start_offset = page.start_offset;
                        let mut end_offset = page.end_offset;
                        let mut has_older = page.has_older;
                        let mut has_newer = page.has_newer;
                        if msgs.len() > HISTORY_WINDOW_MAX {
                            if mode == HistoryLoadMode::Latest {
                                let drop_n = msgs.len() - HISTORY_WINDOW_MAX;
                                msgs.drain(..drop_n);
                                start_offset = msgs.first().map(|m| m.byte_start).unwrap_or(0);
                                has_older = start_offset > 0;
                            } else {
                                msgs.truncate(HISTORY_WINDOW_MAX);
                                end_offset = msgs.last().map(|m| m.byte_end).unwrap_or(end_offset);
                                has_newer = end_offset < page.file_len;
                            }
                        }
                        msgs.shrink_to(HISTORY_WINDOW_MAX);
                        hist.messages = msgs;
                        hist.start_offset = start_offset;
                        hist.end_offset = end_offset;
                        hist.has_older = has_older;
                        hist.has_newer = has_newer;
                    }
                    HistoryLoadMode::Older(_) => {
                        let mut combined = page.messages;
                        combined.append(&mut hist.messages);
                        if combined.len() > HISTORY_WINDOW_MAX {
                            // Evict newest messages beyond the bounded sliding window
                            combined.truncate(HISTORY_WINDOW_MAX);
                            hist.end_offset =
                                combined.last().map(|m| m.byte_end).unwrap_or(hist.end_offset);
                        }
                        // Lines may have come since the page below was read.
                        hist.has_newer = hist.end_offset < hist.file_len;
                        combined.shrink_to(HISTORY_WINDOW_MAX);
                        hist.messages = combined;
                        hist.start_offset = page.start_offset;
                        hist.has_older = page.has_older;
                    }
                    HistoryLoadMode::Newer(_) => {
                        hist.messages.extend(page.messages);
                        if hist.messages.len() > HISTORY_WINDOW_MAX {
                            // Evict oldest messages beyond the bounded sliding window
                            let drop_n = hist.messages.len() - HISTORY_WINDOW_MAX;
                            hist.messages.drain(..drop_n);
                            hist.start_offset = hist
                                .messages
                                .first()
                                .map(|m| m.byte_start)
                                .unwrap_or(hist.start_offset);
                            hist.has_older = hist.start_offset > 0;
                        }
                        hist.messages.shrink_to(HISTORY_WINDOW_MAX);
                        hist.end_offset = page.end_offset;
                        hist.has_newer = page.has_newer;
                    }
                }
            }
        }
    }

    /// Drains any background history page responses and updates the Focus feed & scroll position.
    pub fn drain_history(&mut self, ui: &mut Ui, ids: &mut Ids) -> bool {
        let mut latest: Option<HistoryResponse> = None;
        if let Some(rx) = &self.history_res_rx {
            while let Ok(resp) = rx.try_recv() {
                if self.history_pending_req == Some(resp.req_id) {
                    self.history_pending_req = None;
                    latest = Some(resp);
                }
            }
        }
        let Some(resp) = latest else {
            return false;
        };
        let mode = resp.mode;
        // U3: preserve user scroll position if they scrolled up to read earlier messages!
        let prev_was_empty = self
            .active_history
            .as_ref()
            .is_none_or(|h| h.messages.is_empty());
        let prev_scroll = get_list_scroll(ui, ids.insp_messages_list);
        let was_near_bottom = is_list_near_bottom(ui, ids.insp_messages_list);
        self.apply_history_result(resp.session_id, mode, resp.result);
        if self.view == ViewMode::Focus {
            self.refresh_inspector(ui, ids);
            match mode {
                HistoryLoadMode::Latest => {
                    if prev_was_empty
                        || (was_near_bottom && self.subagents_expanded != Some(true))
                    {
                        set_list_scroll(ui, ids.insp_messages_list, 1e9_f32);
                    } else {
                        set_list_scroll(ui, ids.insp_messages_list, prev_scroll);
                    }
                }
                HistoryLoadMode::Newer(_) => {
                    set_list_scroll(ui, ids.insp_messages_list, 1e9_f32);
                }
                HistoryLoadMode::Older(_) | HistoryLoadMode::Oldest => {
                    set_list_scroll(ui, ids.insp_messages_list, 0.0);
                }
            }
            ui.damage_all();
        }
        true
    }

    /// Synchronously resolves any pending history load (used by `--screenshot` offscreen capture).
    pub fn preload_history_sync(&mut self, ui: &mut Ui, ids: &mut Ids) {
        if let Some(sel) = self.selected_session().cloned() {
            if let Some(path) = sel.source_path {
                self.history_pending_req = None;
                let res = read_history_before(
                    &path,
                    sel.provider,
                    None,
                    HISTORY_PAGE_SIZE,
                    self.show_history_tools,
                );
                self.active_history = Some(SessionHistoryState {
                    session_id: sel.id.clone(),
                    source_path: path,
                    provider: sel.provider,
                    file_len: 0,
                    messages: Vec::new(),
                    start_offset: 0,
                    end_offset: 0,
                    has_older: false,
                    has_newer: false,
                    loading: false,
                    error: None,
                });
                self.apply_history_result(sel.id, HistoryLoadMode::Latest, res);
                if self.view == ViewMode::Focus {
                    self.refresh_inspector(ui, ids);
                    set_list_scroll(ui, ids.insp_messages_list, 1e9_f32);
                }
            }
        }
    }

    pub fn load_older_history(&mut self, ui: &mut Ui, ids: &mut Ids) {
        let Some(hist) = self.active_history.as_ref() else {
            return;
        };
        if !hist.has_older || hist.loading {
            return;
        }
        let (sid, path, prov, before) = (
            hist.session_id.clone(),
            hist.source_path.clone(),
            hist.provider,
            hist.start_offset,
        );
        self.dispatch_history_request(sid, path, prov, HistoryLoadMode::Older(before));
        self.refresh_inspector(ui, ids);
        if self.thumb_sync_mode {
            set_list_scroll(ui, ids.insp_messages_list, 0.0);
        }
        ui.damage_all();
    }

    pub fn load_oldest_history(&mut self, ui: &mut Ui, ids: &mut Ids) {
        let Some(hist) = self.active_history.as_ref() else {
            return;
        };
        if hist.loading {
            return;
        }
        let (sid, path, prov) = (
            hist.session_id.clone(),
            hist.source_path.clone(),
            hist.provider,
        );
        self.dispatch_history_request(sid, path, prov, HistoryLoadMode::Oldest);
        self.refresh_inspector(ui, ids);
        if self.thumb_sync_mode {
            set_list_scroll(ui, ids.insp_messages_list, 0.0);
        }
        ui.damage_all();
    }

    pub fn load_newer_history(&mut self, ui: &mut Ui, ids: &mut Ids) {
        let Some(hist) = self.active_history.as_ref() else {
            return;
        };
        if !hist.has_newer || hist.loading {
            return;
        }
        let (sid, path, prov, after) = (
            hist.session_id.clone(),
            hist.source_path.clone(),
            hist.provider,
            hist.end_offset,
        );
        self.dispatch_history_request(sid, path, prov, HistoryLoadMode::Newer(after));
        self.refresh_inspector(ui, ids);
        if self.thumb_sync_mode {
            set_list_scroll(ui, ids.insp_messages_list, 1e9_f32);
        }
        ui.damage_all();
    }

    /// Goes to the end of the conversation: whoever sends a message wants to see it and its answer.
    pub fn show_newest(&mut self, ui: &mut Ui, ids: &mut Ids) {
        if self.active_history.as_ref().is_some_and(|h| h.has_newer) {
            self.load_latest_history(ui, ids);
        }
        set_list_scroll(ui, ids.insp_messages_list, 1e9_f32);
    }

    pub fn load_latest_history(&mut self, ui: &mut Ui, ids: &mut Ids) {
        let Some(hist) = self.active_history.as_ref() else {
            return;
        };
        if hist.loading {
            return;
        }
        let (sid, path, prov) = (
            hist.session_id.clone(),
            hist.source_path.clone(),
            hist.provider,
        );
        self.dispatch_history_request(sid, path, prov, HistoryLoadMode::Latest);
        self.refresh_inspector(ui, ids);
        if self.thumb_sync_mode {
            set_list_scroll(ui, ids.insp_messages_list, 1e9_f32);
        }
        ui.damage_all();
    }

    pub fn toggle_history_tools(&mut self, ui: &mut Ui, ids: &mut Ids) {
        self.show_history_tools = !self.show_history_tools;
        if let Some(hist) = self.active_history.as_ref() {
            let (sid, path, prov, mode) = (
                hist.session_id.clone(),
                hist.source_path.clone(),
                hist.provider,
                if hist.has_newer {
                    HistoryLoadMode::Newer(hist.start_offset)
                } else {
                    HistoryLoadMode::Latest
                },
            );
            // Reset window so filtered view starts clean without stale tool rows
            if let Some(h) = self.active_history.as_mut() {
                h.messages.clear();
                h.messages.shrink_to_fit();
            }
            self.dispatch_history_request(sid, path, prov, mode);
        }
        self.refresh_inspector(ui, ids);
        ui.damage_all();
    }

}

pub(super) fn execute_history_request(req: &HistoryRequest) -> Result<HistoryPage, String> {
    match req.mode {
        HistoryLoadMode::Latest => read_history_before(
            &req.path,
            req.provider,
            None,
            HISTORY_PAGE_SIZE,
            req.include_tools,
        ),
        HistoryLoadMode::Older(before) => read_history_before(
            &req.path,
            req.provider,
            Some(before),
            HISTORY_PAGE_SIZE,
            req.include_tools,
        ),
        HistoryLoadMode::Newer(after) => read_history_after(
            &req.path,
            req.provider,
            after,
            HISTORY_PAGE_SIZE,
            req.include_tools,
        ),
        HistoryLoadMode::Oldest => read_history_after(
            &req.path,
            req.provider,
            0,
            HISTORY_PAGE_SIZE,
            req.include_tools,
        ),
    }
}
