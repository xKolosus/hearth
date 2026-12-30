#![cfg_attr(not(test), windows_subsystem = "windows")]

mod close_guard;
mod command_dispatch;
mod controller;
mod crash_note;
mod diff_jobs;
mod diff_key;
mod diff_panel;
mod diff_view;
mod drafts;
mod files_tab;
mod folder_box;
mod format;
mod links;
mod logos;
mod markdown;
mod model_lists;
mod open_with;
mod palette;
mod palette_key;
mod palette_view;
mod patch_lines;
mod picker;
mod paste;
mod pickers;
mod platform_os;
mod pr_badge;
mod pr_jobs;
mod pr_schedule;
mod pr_watch;
mod phone_code;
mod project_picker;
mod project_icons;
mod run_choices;
mod run_menus;
mod run_picker;
mod runs;
#[cfg(test)]
mod section_times;
mod serve_follow;
mod setup_page;
mod slash_popup;
mod stop_key;
mod stopped;
mod svg_icon;
mod syntax;
mod theme;
mod turn_log;
mod ui;
mod dev_pages;
mod site_view;
mod phone_screen;
mod phone_view;
mod web_preview;
mod window_place;
mod worktree_jobs;
mod worktrees_panel;
mod zoom;

use crate::command_dispatch::{confirm_prompt, Typed};
use crate::controller::{HearthApp, TICK_MS, TIMER_REMOTE, TIMER_THUMBS, TIMER_TICK};
use crate::diff_key::ACTION_SHOW_DIFF;
use crate::palette::Outcome;
use crate::pickers::PickerOutcome;
use crate::palette_key::ACTION_PALETTE;
use crate::platform_os::{
    copy_to_clipboard, open_file_in_explorer, quick_initial_diagnostics,
    render_screenshots, spawn_hearth_tray_silently,
};
use crate::stop_key::ACTION_STOP_RUN;
use crate::ui::{
    build_with_config, empty_snapshot, ViewMode,
    ACTION_FOCUS_SEARCH, ACTION_HANDOFF, ACTION_NEW_SESSION, ACTION_NEW_WORKTREE, ACTION_REFRESH, ACTION_TOGGLE_AUX,
    ACTION_VIEW_ANVIL, ACTION_VIEW_CHARTS, ACTION_VIEW_CHAT, ACTION_VIEW_FOCUS, ACTION_NEXT_ASKS,
    ACTION_VIEW_GALLERY, ACTION_VIEW_SETTINGS,
};
use hearth_core::desktop_request::{self, DesktopRequest};
use hearth_core::desktop_window;
use hearth_core::keymap;
use hearth_core::{
    HearthConfig, HearthDb, HearthPaths, Ledger, Provider,
};
use hyperpane::platform::{self, App, Ctx, FrameStats, Options, SystemSettings, TitleBar};
use hyperpane::widgets::{Key, Mods, Ui, UiEvent};
use std::sync::mpsc;

impl HearthApp {
    /// Marks the window as Hearth's, with how many agents would end with it.
    fn mark_window(&mut self, ctx: &Ctx) {
        let own = self.state.runs.ending_with_window();
        close_guard::set_running(self.state.runs.len(), self.state.runs.waiting_asks(), own);
        if self.marked_runs != Some(own) {
            desktop_window::set_mark(ctx.hwnd(), own);
            self.marked_runs = Some(own);
        }
    }

    /// Carries out user actions queued by the Pages tab's local-page strip.
    fn drain_dev_pages_acts(&mut self, ui: &mut Ui) {
        for act in std::mem::take(&mut self.state.dev_pages.acts) {
            let err = match act {
                crate::ui::DevPageAct::Open(url) => match self.dev_pages.human_open(
                    &url,
                    hearth_core::dev_pages::Preset::Desktop,
                    self.state.selected_repo.as_deref(),
                ) {
                    Ok(id) => {
                        self.dev_pages.tick(ui, &mut self.state, &mut self.ids);
                        self.state.select_dev_page(ui, &mut self.ids, &id);
                        None
                    }
                    Err(f) => Some(f.say),
                },
                crate::ui::DevPageAct::Select(id) => self.dev_pages.human_select(Some(&id)).err().map(|f| f.say),
                crate::ui::DevPageAct::Close(id) => self.dev_pages.human_close(&id).err().map(|f| f.say),
                crate::ui::DevPageAct::Pin(id, pinned) => self.dev_pages.human_pin(&id, pinned).err().map(|f| f.say),
                crate::ui::DevPageAct::Viewport(id, vp) => self.dev_pages.human_viewport(&id, vp).err().map(|f| f.say),
                crate::ui::DevPageAct::Reload(id) => self.dev_pages.human_reload(&id).err().map(|f| f.say),
                crate::ui::DevPageAct::OpenInBrowser(url) => platform_os::open_in_browser(&url).err(),
            };
            if let Some(msg) = err {
                self.state.toast = Some(msg);
                self.state.refresh_banner(ui, &self.ids);
            }
        }
    }

    /// Carries out what the tray asked for (`hearth_core::desktop_request`): a session to show, or the composer.
    fn take_desktop_request(&mut self, ui: &mut Ui) {
        let state_dir = &self.base_paths.hearth_state_dir;
        let Some(req) = desktop_request::take(state_dir, chrono::Utc::now()) else {
            return;
        };
        if self.state.page_covers() {
            self.state.uncover(ui, &self.ids);
        }
        if self.state.lightbox_open {
            self.state.close_lightbox(ui, &self.ids);
        }
        self.context_menus.close(ui);
        self.close_all_pickers(ui);
        if self.palette.is_open(ui) {
            self.palette.close(ui);
        }
        self.diff_panel.close(ui);
        self.worktrees_panel.close(ui);
        self.leave_setup(ui);
        self.leave_projects(ui);
        self.leave_phone(ui);
        match req {
            DesktopRequest::OpenSession(sid) => self.state.open_session_in_focus(ui, &mut self.ids, sid),
            DesktopRequest::Compose => {
                self.state.open_new_page();
                self.state.switch_view(ui, &mut self.ids, ViewMode::Focus);
                ui.focus(Some(self.ids.composer), false);
            }
        }
    }
}

impl HearthApp {
    fn on_key(&mut self, ui: &mut Ui, key: Key, mods: Mods, ctx: &Ctx) -> bool {
        // While a panel's edge is held, Esc puts the panel back, and a focused edge moves with the arrow keys.
        let on_edge = ui.focused.is_some_and(|f| matches!(ui.nodes[f].kind, hyperpane::widgets::Kind::Splitter(_)));
        if ui.dragging().is_some() || (on_edge && mods.ctrl == mods.alt && matches!(key, Key::Left | Key::Right | Key::Enter)) {
            return false;
        }
        // Typed text never comes here, so any key here cancels a half-done press-twice key.
        self.typed_keys.cancel();
        if self.setup.is_open(ui) || self.phone.code.is_open(ui) {
            // Its field, Esc, Tab and Space are Hyperpane's; no key reaches the window behind.
            return false;
        }
        if self.projects.is_open(ui) {
            // Esc, Tab and Space are Hyperpane's; no other key reaches the window behind.
            let outcome = self.projects.key(ui, key, mods);
            return self.finish_projects(ui, outcome);
        }
        match self.palette.key(ui, key, mods) {
            Outcome::Run(command) => {
                if self.state.page_covers() {
                    self.state.uncover(ui, &self.ids);
                }
                if self.state.lightbox_open {
                    self.state.close_lightbox(ui, &self.ids);
                }
                self.run_command(ui, command);
                self.sync_thumb_timer(ctx);
                return true;
            }
            Outcome::Handled => return true,
            // Esc and the field's own keys are Hyperpane's while the palette is open.
            Outcome::Ignored if self.palette.is_open(ui) => return false,
            Outcome::Ignored => {}
        }
        if mods == Mods::CTRL && matches!(key, Key::V | Key::C | Key::X) && !paste::wait_until_free() {
            self.state.toast = Some("Another program is using the clipboard. Try again.".into());
            self.state.refresh_banner(ui, &self.ids);
        }
        if key == Key::V && mods == Mods::CTRL && ui.focused == Some(self.ids.composer) && self.paste_into_composer(ui) {
            self.sync_thumb_timer(ctx);
            return true;
        }
        if mods == Mods::NONE && self.slash_popup.is_open() && self.slash_popup.key(ui, self.ids.composer, key, &self.state.palette) {
            return true;
        }
        if mods == Mods::NONE && (self.state.pickers.key(ui, key) || self.diff_panel.picker_key(ui, key)) {
            return true;
        }
        if mods == Mods::NONE && self.files_tab.key(ui, key) {
            self.sync_thumb_timer(ctx);
            return true;
        }
        if self.state.site_in_view() && ui.top_overlay().is_none() {
            if mods == Mods::CTRL && key == Key::Letter('L') {
                crate::ui::focus_address(ui, &self.ids);
                return true;
            }
            // In a text field these keys are the field's.
            let act = site_view::browser_key(key, mods.ctrl, mods.alt).filter(|_| !mods.shift && ui.focused_field().is_none());
            if let Some(act) = act {
                self.state.site_act(ui, &self.ids, act);
                return true;
            }
        }
        if self.state.page_covers() && key == Key::Escape {
            self.state.uncover(ui, &self.ids);
            self.fit_panels(ui);
            self.sync_thumb_timer(ctx);
            return true;
        }
        if self.phone_key(ui, key, mods) {
            return true;
        }
        if self.state.view == ViewMode::Focus && !self.state.lightbox_open && !self.state.page_covers() {
            let on_tab = ui.focused.is_some_and(|f| self.ids.inspector_tabs().contains(&f));
            if on_tab && mods == Mods::NONE && matches!(key, Key::Left | Key::Right) {
                self.state.step_tabs(ui, &mut self.ids, key == Key::Right);
                return true;
            }
            if mods.ctrl && mods.shift && !mods.alt && key == Key::Letter('P') {
                self.state.show_pages_tab(ui, &self.ids, true);
                ui.focus(Some(self.ids.pages.tab_pages), true);
                return true;
            }
            // The way out of a page for the keyboard: Esc goes to the message box.
            if key == Key::Escape && self.state.page_beside() && ui.focused.is_none() && ui.top_overlay().is_none() {
                ui.focus(Some(self.ids.composer), true);
                return true;
            }
        }
        if self.state.lightbox_open {
            match key {
                Key::Escape => {
                    self.state.close_lightbox(ui, &self.ids);
                    self.sync_thumb_timer(ctx);
                    return true;
                }
                Key::Left => {
                    self.state.step_lightbox(ui, &self.ids, -1);
                    self.sync_thumb_timer(ctx);
                    return true;
                }
                Key::Right => {
                    self.state.step_lightbox(ui, &self.ids, 1);
                    self.sync_thumb_timer(ctx);
                    return true;
                }
                _ => {}
            }
        }
        if ui.focused == Some(self.ids.search_input) && key == Key::Escape {
            if !ui.field_text(self.ids.search_input).is_empty() {
                ui.set_field_text(self.ids.search_input, "");
                self.state.set_search_query(ui, &mut self.ids, String::new());
            }
            ui.focus(None, false);
            return true;
        }
        // Enter, or Ctrl+Enter as Settings has it, sends from the composer; the others insert a newline.
        if ui.focused == Some(self.ids.composer)
            && key == Key::Enter
            && !mods.shift
            && !mods.alt
            && (mods.ctrl || !self.config.ctrl_enter_sends)
        {
            self.handle_send_selected(ui);
            self.sync_thumb_timer(ctx);
            return true;
        }
        if ui.focused == Some(self.ids.chat.field) && key == Key::Enter && !mods.shift && !mods.alt && (mods.ctrl || !self.config.ctrl_enter_sends) {
            self.state.send_chat(ui, &mut self.ids);
            return true;
        }
        if mods.ctrl && mods.shift && !mods.alt && key == Key::Letter('B') {
            self.state.toggle_sidebar_drawer(ui, &mut self.ids);
            return true;
        }
        if mods.alt && !mods.ctrl && !mods.shift {
            match key {
                Key::Up => {
                    self.run_command(ui, keymap::Command::PrevSession);
                    self.sync_thumb_timer(ctx);
                    return true;
                }
                Key::Down => {
                    self.run_command(ui, keymap::Command::NextSession);
                    self.sync_thumb_timer(ctx);
                    return true;
                }
                _ => {}
            }
        }
        false
    }

    fn on_text(&mut self, ui: &mut Ui, text: &str, ctx: &Ctx) {
        if self.setup.is_open(ui) || self.phone.code.is_open(ui) || self.projects.typed(ui, text) != project_picker::Outcome::Ignored {
            return;
        }
        // Text the palette's search missed (its list had the keyboard) still goes to the search.
        if self.palette.typed(ui, text) != Outcome::Ignored {
            return;
        }
        // Type-ahead in an open picker list.
        if self.state.pickers.typed(ui, text) || self.diff_panel.picker_typed(ui, text) {
            return;
        }
        // Hyperpane sends typed text here only when no field has the keyboard, so the keymap's plain keys ("d",
        // "j", "/") never eat a letter typed in the composer. Not over a dialog or the lightbox.
        if ui.top_overlay().is_some() || self.state.lightbox_open || self.state.page_covers() {
            return;
        }
        if self.phone_text(ui, text) {
            return;
        }
        match self.typed_keys.press(text) {
            Typed::Run(command) => self.run_command(ui, command),
            Typed::Confirm(command) => {
                self.state.toast = Some(confirm_prompt(command));
                self.state.refresh_banner(ui, &self.ids);
            }
            Typed::Nothing => return,
        }
        self.sync_thumb_timer(ctx);
    }

    fn on_presented(&mut self, ui: &mut Ui, _frame: &FrameStats, ctx: &Ctx) {
        if !self.timers_started {
            self.timers_started = true;
            close_guard::install(ctx.hwnd());
            self.draft_file.save_at_close();
            // Before anything can be sent: a session that is still being answered must be known as busy.
            self.take_up_held_runs(ui);
            self.dev_pages.start(ctx, &self.base_paths, self.state.palette.is_dark());
            ctx.set_timer(TIMER_TICK, TICK_MS);
            // A tray click that came while this window was still starting.
            self.take_desktop_request(ui);
            // Handoffs read the cached Lore status, so probe it once off the UI thread.
            self.spawn_lore_probe();
            // P1: defer startup quota CLI probe until the first frame is already painted on screen.
            if self.startup_quota_pending {
                self.startup_quota_pending = false;
                self.spawn_quota_refresh(ui);
            }
        }
        // A resize may let a capped zoom grow back, or need it capped (cheap compare otherwise).
        self.apply_zoom(ui);
        self.follow_changes(ui);
        self.fit_panels(ui);
        self.worktrees_panel.fit_to_window(ui);
        self.follow_feed_size(ui);
        self.state.sync_anvil_width(ui, &mut self.ids);
        self.look_further(ui);
        // After every frame, so the picker follows the selection whichever way it changed.
        let rebuilt = self.sync_run_picker(ui);
        self.fit_run_picker(ui, rebuilt);
        self.mark_window(ctx);
        let title = self.state.window_title();
        if title != self.window_title {
            crate::platform_os::set_window_title(ctx.hwnd(), &title);
            self.window_title = title;
        }
        self.sync_thumb_timer(ctx);
    }

    fn on_timer(&mut self, ui: &mut Ui, id: usize, ctx: &Ctx) {
        if id == TIMER_THUMBS {
            self.fast_tick_counter = self.fast_tick_counter.wrapping_add(1);
            self.drain_picker(ui);
            self.drain_project_icons(ui);
            self.look_further(ui);
            self.drain_pasted(ui);
            self.state.drain_thumbnails(ui, &self.ids);
            self.state.drain_history(ui, &mut self.ids);
            self.state.drain_bg_tasks(ui, &mut self.ids);
            self.state.drain_lightbox(ui, &self.ids);
            self.diff_panel.poll(ui);
            self.files_tab.poll(ui);
            self.poll_worktrees(ui);
            self.drain_worktree_clean(ui);
            self.drain_making(ui);
            self.drain_turns(ui);
            self.state.tick_live_dots(ui, &self.ids);
            if self.fast_tick_counter.is_multiple_of(7) {
                self.drain_runs(ui);
                self.state.tick_live_animation(ui, &self.ids);
            } else if self.state.view == ViewMode::Focus && self.fast_tick_counter.is_multiple_of(2) {
                self.state.draw_live_answer(ui, &self.ids);
            }
            self.sync_thumb_timer(ctx);
            return;
        }
        if id == TIMER_REMOTE {
            self.take_desktop_request(ui);
            return;
        }
        if id == web_preview::TIMER_WEB {
            self.web_events(ui, ctx);
            return;
        }
        if id == phone_view::TIMER_PHONE {
            self.phone_tick(ui, ctx);
            return;
        }
        if id == site_view::TIMER_SITE {
            self.site_events(ui, ctx);
            return;
        }
        if id == dev_pages::TIMER_DEV {
            self.dev_pages.tick(ui, &mut self.state, &mut self.ids);
            self.drain_dev_pages_acts(ui);
            return;
        }
        if id != TIMER_TICK {
            return;
        }
        self.dev_pages.tick(ui, &mut self.state, &mut self.ids);
        self.drain_dev_pages_acts(ui);
        let runs = &self.state.runs;
        self.dev_pages.sweep(&self.state.snapshot.all_sessions, |owner| runs.is_running(owner));
        if let Some(trouble) = self.dev_pages.take_trouble() {
            self.state.toast = Some(trouble);
            self.state.refresh_banner(ui, &self.ids);
        }
        self.drain_background(ui);
        self.drain_setup(ui);
        self.tick_phone(ui);
        self.take_up_new_runs(ui);
        self.tick_other_pcs(ui);
        self.drain_page_engine(ui);
        self.reload_changed_page(ui);
        self.watch_setup(ui);
        self.watch_updates(ui);
        self.state.tick_clocks(ui, &self.ids);
        self.remember_open();
        self.remember_unread();
        self.draft_file.save_soon();
        self.mark_window(ctx);
        close_guard::tick(ctx.hwnd());
        let behind = !picker::is_in_front(ctx.hwnd() as isize);
        if std::mem::replace(&mut self.state.chat.behind, behind) && !behind && self.state.view == ViewMode::Chat {
            self.state.refresh_chat(ui, &mut self.ids);
        }
        if close_guard::take_refused() {
            self.state.toast = Some("Hearth stays open: an agent waits for your answer. Quit Hearth in the tray stops it.".into());
            self.state.refresh_banner(ui, &self.ids);
        }
        self.diff_panel.poll(ui);
        self.files_tab.poll(ui);
        if picker::is_on_screen(ctx.hwnd() as isize) {
            self.follow_changes(ui);
        }
        self.poll_worktrees(ui);
        self.drain_worktree_clean(ui);
        self.drain_making(ui);
        self.drain_turns(ui);
        self.expire_notice(ui);
        // Idle-friendly PR checks: poll whenever a batch is busy, otherwise tick once every 15 s.
        if self.pr_watch.is_busy() || self.tick_counter.is_multiple_of(15) {
            self.watch_prs(ui);
        }
        let listed = self.model_lists.poll();
        self.tell_platform_check(ui);
        if listed.contains(&Provider::Google) {
            let mut snap = self.state.snapshot.clone();
            if self.model_lists.name_sessions(&mut snap.all_sessions) {
                self.state.apply_snapshot(ui, &mut self.ids, snap);
            }
        }
        self.show_arrived_models(ui, &listed);
        self.sync_thumb_timer(ctx);
        self.tick_counter = self.tick_counter.wrapping_add(1);
        // Phase B (0% idle CPU): when hearth serve is connected, serve pushes snapshot updates
        // on file changes. Only fall back to local polling if serve is unreachable.
        if !self.serve_connected
            && self.fallback_poll_ticks > 0
            && self.tick_counter.is_multiple_of(self.fallback_poll_ticks)
        {
            self.spawn_snapshot_refresh();
        }
    }

    fn on_event(&mut self, ui: &mut Ui, ev: UiEvent, ctx: &Ctx) {
        match self.palette.handle(ui, ev) {
            Outcome::Run(command) => {
                self.run_command(ui, command);
                self.sync_thumb_timer(ctx);
                return;
            }
            Outcome::Handled => return,
            Outcome::Ignored => {}
        }
        if self.on_setup_event(ui, ev) || self.on_projects_event(ui, ev) || self.on_phone_event(ui, ev) || self.on_other_event(ui, ev) {
            return;
        }
        if self.on_folder_event(ui, ev) {
            self.sync_thumb_timer(ctx);
            return;
        }
        if self.diff_panel.handle(ui, ev) {
            self.follow_drag(ui, ctx);
            if let Some(action) = self.diff_panel.take_action() {
                self.handle_diff_action(ui, action);
            }
            self.sync_thumb_timer(ctx);
            return;
        }
        if self.files_tab.handle(ui, ev) {
            if let Some(action) = self.files_tab.take_action() {
                self.handle_files_action(ui, action);
            }
            self.sync_thumb_timer(ctx);
            return;
        }
        if self.worktrees_panel.handle(ui, ev) {
            self.follow_drag(ui, ctx);
            if let Some(action) = self.worktrees_panel.take_action() {
                self.handle_worktrees_action(ui, action);
            }
            self.sync_thumb_timer(ctx);
            return;
        }
        if self.on_panel_event(ui, ev) {
            self.follow_drag(ui, ctx);
            return;
        }
        if let UiEvent::LinkHovered = ev {
            self.state.refresh_banner(ui, &self.ids);
            return;
        }
        if let UiEvent::LinkClicked = ev {
            if let Some(link) = ui.hovered_link().map(str::to_string) {
                self.open_link(ui, &link);
                self.sync_thumb_timer(ctx);
            }
            return;
        }
        if let UiEvent::Selection(_) = ev {
            self.state.feed_selection = None;
            self.follow_drag(ui, ctx);
            return;
        }
        match self.state.pickers.handle(ui, &ev) {
            PickerOutcome::Changed(trigger) if trigger == self.ids.gallery_repo_choice => {
                let i = self.state.pickers.selected(trigger);
                let repo = i.checked_sub(1).and_then(|i| self.ids.gallery_repos.get(i).cloned());
                self.state.set_repo_filter(ui, &mut self.ids, repo);
                self.sync_thumb_timer(ctx);
                return;
            }
            PickerOutcome::Changed(trigger) => {
                if self.on_setting_picked(ui, trigger) || self.on_role_picked(ui, trigger, None) {
                    return;
                }
                if let Some(choice) = self.run_picker.picked(&self.state.pickers, trigger) {
                    self.run_picker.paint(ui);
                    self.on_run_choice_edited(ui, choice);
                }
                self.sync_thumb_timer(ctx);
                return;
            }
            PickerOutcome::Owner(trigger, i) if self.look_at_role(ui, trigger, i) => return,
            PickerOutcome::Owner(_, i) => return self.look_at_provider(ui, i),
            PickerOutcome::ChangedOwner(trigger, _, item) if self.on_role_picked(ui, trigger, Some(item)) => {
                self.sync_thumb_timer(ctx);
                return;
            }
            PickerOutcome::ChangedOwner(_, _, item) => {
                self.pick_provider(ui, item);
                self.sync_thumb_timer(ctx);
                return;
            }
            PickerOutcome::More(_) => return self.open_setup(ui),
            // A list that closed: what arrived meanwhile is shown now.
            PickerOutcome::Consumed => return self.show_roles(ui),
            PickerOutcome::Ignored => {}
        }
        if self.slash_popup.handle_event(ui, self.ids.composer, &ev) {
            return;
        }
        if self.on_settings_event(ui, &ev) {
            self.sync_thumb_timer(ctx);
            return;
        }
        if self.handle_context_menu_event(ui, &ev) {
            self.sync_thumb_timer(ctx);
            return;
        }
        if self.state.handle_filter_event(ui, &mut self.ids, &ev) {
            self.sync_thumb_timer(ctx);
            return;
        }
        // The titlebar's chips and their popovers.
        if let UiEvent::Clicked(id) = ev {
            if let Some(sid) = self.state.handle_elsewhere(ui, &self.ids, id) {
                self.continue_here(ui, &sid);
            } else if self.state.wants_new_session(&self.ids, id) {
                self.draft_session(ui);
                self.sync_thumb_timer(ctx);
                return;
            }
        }
        match self.state.handle_titlebar_event(ui, &mut self.ids, &ev) {
            crate::ui::TitlebarOutcome::Ignored => {}
            crate::ui::TitlebarOutcome::Consumed => {
                self.sync_thumb_timer(ctx);
                return;
            }
            crate::ui::TitlebarOutcome::RefreshQuota => {
                self.spawn_quota_refresh(ui);
                return;
            }
        }
        match ev {
            UiEvent::Action(ACTION_REFRESH) => {
                self.state.toast = None;
                self.spawn_snapshot_refresh();
                self.state.refresh_banner(ui, &self.ids);
            }
            UiEvent::Action(ACTION_VIEW_FOCUS) => {
                self.state.switch_view(ui, &mut self.ids, ViewMode::Focus);
            }
            UiEvent::Action(ACTION_VIEW_GALLERY) => {
                self.state.switch_view(ui, &mut self.ids, ViewMode::Gallery);
            }
            UiEvent::Action(ACTION_VIEW_CHARTS) => {
                self.state.switch_view(ui, &mut self.ids, ViewMode::Charts);
            }
            UiEvent::Action(ACTION_VIEW_CHAT) => self.state.switch_view(ui, &mut self.ids, ViewMode::Chat),
            UiEvent::Action(ACTION_VIEW_ANVIL) => self.state.switch_view(ui, &mut self.ids, ViewMode::Anvil),
            UiEvent::Action(ACTION_VIEW_SETTINGS) => self.open_settings(ui),
            // The shortcuts that are keymap commands run as the palette and the typed keys run them.
            UiEvent::Action(ACTION_TOGGLE_AUX) => self.run_command(ui, keymap::Command::ToggleDossier),
            UiEvent::Action(ACTION_FOCUS_SEARCH) => self.run_command(ui, keymap::Command::Search),
            UiEvent::Action(ACTION_HANDOFF) => self.run_command(ui, keymap::Command::Handoff),
            UiEvent::Action(ACTION_STOP_RUN) => self.run_command(ui, keymap::Command::StopRun),
            UiEvent::Action(ACTION_SHOW_DIFF) => self.run_command(ui, keymap::Command::ShowDiff),
            UiEvent::Action(ACTION_NEW_SESSION) => self.run_command(ui, keymap::Command::NewSession),
            UiEvent::Action(ACTION_NEW_WORKTREE) => self.run_command(ui, keymap::Command::NewWorktree),
            UiEvent::Action(ACTION_NEXT_ASKS) => self.run_command(ui, keymap::Command::Triage),
            UiEvent::Action(ACTION_PALETTE) => self.run_command(ui, keymap::Command::Palette),
            UiEvent::Changed(id) if id == self.ids.composer => {
                let provider = self.state.active_composer_provider();
                let dir = self.state.selected_session().and_then(|s| s.cwd.clone()).or_else(|| self.state.active_repo_for_new_session().1);
                self.slash_popup.sync(ui, self.ids.composer, provider, dir.as_deref(), &self.state.palette);
            }
            UiEvent::Changed(id) if id == self.ids.search_input => {
                let query = ui.field_text(self.ids.search_input).to_string();
                self.state.set_search_query(ui, &mut self.ids, query);
            }
            UiEvent::Submit(id) if id == self.ids.composer => {
                self.slash_popup.close(ui);
                self.handle_send_selected(ui);
            }
            UiEvent::Submit(id) if id == self.ids.pages.site.field => {
                self.state.submit_site(ui, &self.ids);
                self.drain_dev_pages_acts(ui);
                self.fit_panels(ui);
            }
            UiEvent::Clicked(id) => {
                if self.state.handle_chat_click(ui, &mut self.ids, id) {
                    return;
                }
                if id == self.ids.phone_tab.screen {
                    self.phone_clicked(ui);
                    return;
                }
                if id == self.ids.pages.tab_changes {
                    if self.state.page_fits_beside(ui, &self.ids) {
                        self.state.show_changes_tab(ui, &self.ids);
                        self.follow_changes(ui);
                        self.fit_panels(ui);
                    } else {
                        self.open_diff_panel(ui);
                    }
                    return;
                }
                if self.state.handle_phone_tab_click(ui, &mut self.ids, id)
                    || self.state.handle_dev_pages_click(ui, &mut self.ids, id)
                    || self.state.handle_pages_click(ui, &self.ids, id)
                {
                    self.drain_dev_pages_acts(ui);
                    self.fit_panels(ui);
                    return;
                }
                if id == self.ids.pages.site.btn_browser {
                    if let Err(e) = platform_os::open_in_browser(&self.state.site.address) {
                        self.state.toast = Some(e);
                        self.state.refresh_banner(ui, &self.ids);
                    }
                    return;
                }
                if self.state.artifact_preview.btn_engine == Some(id) || id == self.ids.pages.site.btn_engine {
                    self.get_page_engine(ui);
                    return;
                }
                let id = if id == self.ids.pages.btn_browser { self.ids.artifact_preview.btn_open_ext } else { id };
                if let Some(action) =
                    crate::ui::handle_artifact_preview_click(&self.ids.artifact_preview, id)
                {
                    match action {
                        crate::ui::PreviewAction::Close => {
                            self.state.close_artifact_preview(ui, &self.ids);
                        }
                        crate::ui::PreviewAction::ShowMore => self.state.show_more_of_preview(ui, &self.ids),
                        crate::ui::PreviewAction::ToggleSource => {
                            self.state.artifact_preview.show_source ^= true;
                            self.state.artifact_preview.web_note.clear();
                            self.state.artifact_preview.web_shown = false;
                            self.state.refresh_preview(ui, &self.ids);
                        }
                        crate::ui::PreviewAction::CopyContent => {
                            let text = self.state.artifact_preview.plain_text();
                            match copy_to_clipboard(&text) {
                                Ok(()) => {
                                    self.state.toast =
                                        Some("Copied artifact content to clipboard.".into());
                                }
                                Err(e) => {
                                    self.state.toast = Some(format!("Copy failed: {e}"));
                                }
                            }
                            self.state.refresh_banner(ui, &self.ids);
                        }
                        crate::ui::PreviewAction::CopyPath => {
                            if let Some(p) = self.state.artifact_preview.path.clone() {
                                let s = p.display().to_string();
                                match copy_to_clipboard(&s) {
                                    Ok(()) => {
                                        self.state.toast = Some(format!("Copied path: {s}"));
                                    }
                                    Err(e) => {
                                        self.state.toast = Some(format!("Copy failed: {e}"));
                                    }
                                }
                                self.state.refresh_banner(ui, &self.ids);
                            }
                        }
                        action @ (crate::ui::PreviewAction::OpenExternal
                        | crate::ui::PreviewAction::RevealInExplorer) => {
                            if let Some(p) = self.state.artifact_preview.path.clone() {
                                let reveal = action == crate::ui::PreviewAction::RevealInExplorer;
                                let opened = match open_with::app_for(&p, &self.config.code_editor).filter(|_| !reveal) {
                                    Some(app) => app.open(&p, None),
                                    None => open_file_in_explorer(&p),
                                };
                                if let Err(e) = opened {
                                    self.state.toast = Some(e);
                                    self.state.refresh_banner(ui, &self.ids);
                                }
                            }
                        }
                        crate::ui::PreviewAction::AttachToComposer => {
                            if let Some(p) = self.state.artifact_preview.path.clone() {
                                self.state.close_artifact_preview(ui, &self.ids);
                                self.state.add_attachments(ui, &mut self.ids, vec![p]);
                                self.state.toast = Some("Attached artifact to composer.".into());
                                self.state.refresh_banner(ui, &self.ids);
                            }
                        }
                    }
                    self.sync_thumb_timer(ctx);
                    return;
                }
                if id == self.ids.nav_focus {
                    self.state.switch_view(ui, &mut self.ids, ViewMode::Focus);
                } else if id == self.ids.nav_gallery || id == self.ids.btn_aux_view_gallery {
                    self.state.switch_view(ui, &mut self.ids, ViewMode::Gallery);
                } else if id == self.ids.nav_anvil || id == self.ids.builds.jobs {
                    self.state.switch_view(ui, &mut self.ids, ViewMode::Anvil);
                } else if id == self.ids.anvil.btn_open_help || id == self.ids.anvil.btn_close_help {
                    self.show_anvil_help(ui, id == self.ids.anvil.btn_open_help);
                } else if self.ids.anvil.btn_all_ended == Some(id) {
                    self.state.show_all_ended(ui, &mut self.ids);
                } else if id == self.ids.builds.claims || id == self.ids.btn_aux_open_claims {
                    self.state.switch_view(ui, &mut self.ids, ViewMode::Claims);
                } else if id == self.ids.nav_charts {
                    self.state.switch_view(ui, &mut self.ids, ViewMode::Charts);
                } else if id == self.ids.nav_chat {
                    self.state.switch_view(ui, &mut self.ids, ViewMode::Chat);
                } else if id == self.ids.nav_settings
                    || id == self.ids.btn_aside_settings
                    || id == self.ids.aside_sub_strip
                {
                    self.open_settings(ui);
                } else if id == self.ids.btn_hidden_projects {
                    self.open_projects(ui);
                } else if id == self.ids.hidden_ask {
                    let asking = self.state.hidden_asking().first().map(|s| s.id.clone());
                    if let Some(sid) = asking {
                        self.state.open_session_in_focus(ui, &mut self.ids, sid);
                    }
                } else if id == self.ids.platforms.add {
                    self.add_platform(ui);
                } else if let Some(&(_, provider)) = self.ids.platforms.remove.iter().find(|(b, _)| *b == id) {
                    self.remove_platform(ui, provider);
                } else if id == self.ids.btn_toggle_sidebar {
                    self.state.toggle_sidebar_drawer(ui, &mut self.ids);
                } else if id == self.ids.btn_toggle_aux {
                    self.state.toggle_aux_pane(ui, &self.ids);
                } else if self.state.handle_feed_fold_click(ui, &mut self.ids, id) {
                } else if self.ids.btn_toggle_plan == Some(id) {
                    self.state.toggle_plan(ui, &mut self.ids);
                } else if self.ids.btn_toggle_subagents == Some(id) {
                    self.state.toggle_subagents_expanded(ui, &mut self.ids);
                } else if self.ids.btn_gallery_more == Some(id) {
                    self.state.show_more_gallery(ui, &mut self.ids);
                } else if self.ids.btn_more_jobs == Some(id) {
                    self.state.show_more_jobs(ui, &mut self.ids);
                } else if self.ids.btn_subagents_show_all == Some(id) {
                    self.state.toggle_subagents_show_all(ui, &mut self.ids);
                } else if id == self.ids.btn_toggle_bg_tasks {
                    self.state.toggle_bg_tasks_expanded(ui, &mut self.ids);
                } else if self.state.handle_team_click(ui, &mut self.ids, id) {
                } else if let Some((_, parent_id)) = self
                    .ids
                    .btn_feed_back_to_parent
                    .as_ref()
                    .filter(|(bid, _)| *bid == id)
                    .cloned()
                {
                    self.state.select_session(ui, &mut self.ids, parent_id);
                } else if id == self.ids.btn_search_clear {
                    ui.set_field_text(self.ids.search_input, "");
                    self.state.set_search_query(ui, &mut self.ids, String::new());
                } else if id == self.ids.btn_copy_session_id {
                    self.handle_copy_session_id(ui);
                } else if id == self.ids.btn_copy_markdown {
                    self.handle_copy_markdown(ui);
                } else if id == self.ids.btn_pin_session {
                    self.handle_toggle_pin_session(ui);
                } else if id == self.ids.btn_archive_session {
                    self.handle_toggle_archive_session(ui);
                } else if id == self.ids.btn_save_title {
                    self.handle_save_session_title(ui);
                } else if id == self.ids.btn_save_notes {
                    self.handle_save_session_notes(ui);
                } else if id == self.ids.btn_toggle_other_repos {
                    self.state.toggle_show_other_repos(ui, &mut self.ids);
                } else if id == self.ids.btn_send {
                    self.handle_send_selected(ui);
                } else if id == self.ids.btn_stop_run {
                    self.handle_stop_run(ui);
                } else if id == self.ids.btn_queue {
                    self.handle_queue_explicit(ui);
                } else if id == self.ids.btn_folder {
                    self.choose_folder(ui, false);
                } else if id == self.ids.btn_attach {
                    self.spawn_file_picker(ui);
                } else if id == self.ids.btn_perm_approve {
                    self.handle_permission_reply(ui, true);
                } else if id == self.ids.btn_perm_deny {
                    self.handle_permission_reply(ui, false);
                } else if id == self.ids.btn_lightbox_prev {
                    self.state.step_lightbox(ui, &self.ids, -1);
                } else if id == self.ids.btn_lightbox_next {
                    self.state.step_lightbox(ui, &self.ids, 1);
                } else if id == self.ids.btn_lightbox_close {
                    self.state.close_lightbox(ui, &self.ids);
                } else if id == self.ids.btn_lightbox_open {
                    if let Some(p) = self.state.current_lightbox_path() {
                        if let Err(e) = open_file_in_explorer(&p) {
                            self.state.toast = Some(e);
                            self.state.refresh_banner(ui, &self.ids);
                        }
                    }
                } else if let Some((_, button)) = self.ids.ask_buttons.iter().find(|(bid, _)| *bid == id).copied() {
                    self.handle_ask_click(ui, button);
                } else if let Some((_, button)) = self.ids.turn_buttons.iter().find(|(bid, _)| *bid == id).copied() {
                    self.handle_turn_click(ui, button);
                } else if self.ids.btn_question_submit == Some(id) {
                    self.handle_submit_questions(ui);
                } else if id == self.ids.btn_handoff {
                    self.handle_handoff(ui);
                } else if id == self.ids.btn_race_both {
                    self.handle_race_both(ui);
                } else if id == self.ids.btn_header_new || id == self.ids.btn_new_session {
                    self.draft_session(ui);
                } else if id == self.ids.btn_show_diff {
                    self.open_diff_panel(ui);
                } else if id == self.ids.btn_new_worktree || id == self.ids.btn_own_worktree {
                    self.handle_new_worktree(ui);
                } else if id == self.ids.btn_clean_worktree {
                    self.handle_clean_worktree(ui);
                } else if id == self.ids.btn_back_to_parent {
                    self.handle_back_to_parent(ui);
                } else if id == self.ids.btn_open_terminal {
                    self.handle_open_terminal(ui);
                } else if self.ids.btn_hist_older == Some(id) {
                    self.state.load_older_history(ui, &mut self.ids);
                } else if self.ids.btn_hist_oldest == Some(id) {
                    self.state.load_oldest_history(ui, &mut self.ids);
                } else if self.ids.btn_hist_newer == Some(id) {
                    self.state.load_newer_history(ui, &mut self.ids);
                } else if self.ids.btn_hist_latest == Some(id) {
                    self.state.load_latest_history(ui, &mut self.ids);
                } else if self.ids.btn_hist_toggle_tools == Some(id) {
                    self.state.toggle_history_tools(ui, &mut self.ids);
                } else if id == self.ids.btn_add_claim {
                    self.handle_add_claim(ui);
                } else if id == self.ids.btn_acquire_lock {
                    self.handle_acquire_lock(ui);
                } else if id == self.ids.btn_release_lock {
                    self.handle_release_lock(ui);
                } else if let Some((_, repo_name)) =
                    self.ids.repo_chevron_buttons.iter().find(|(bid, _)| *bid == id).cloned()
                {
                    self.state.toggle_repo_collapsed(ui, &mut self.ids, &repo_name);
                } else if let Some((_, repo_name, repo_root)) =
                    self.ids.repo_worktrees_buttons.iter().find(|(bid, _, _)| *bid == id).cloned()
                {
                    self.handle_open_worktrees(ui, repo_name, repo_root);
                } else if let Some((_, repo_name)) =
                    self.ids.repo_new_buttons.iter().find(|(bid, _)| *bid == id).cloned()
                {
                    self.handle_quick_new_in_repo(ui, repo_name);
                } else if let Some((_, repo_opt)) =
                    self.ids.repo_buttons.iter().find(|(bid, _)| *bid == id).cloned()
                {
                    self.state.set_repo_filter(ui, &mut self.ids, repo_opt);
                } else if let Some((_, _, sid)) =
                    self.ids.thread_rows.iter().find(|(tid, _, _)| *tid == id).cloned()
                {
                    self.state.select_session(ui, &mut self.ids, sid);
                } else if let Some((_, child_id)) = self
                    .ids
                    .subagent_open_buttons
                    .iter()
                    .find(|(bid, _)| *bid == id)
                    .cloned()
                {
                    self.state.select_session(ui, &mut self.ids, child_id);
                } else if let Some((_, cid)) = self
                    .ids
                    .claim_release_buttons
                    .iter()
                    .find(|(bid, _)| *bid == id)
                    .cloned()
                {
                    self.handle_release_claim(ui, &cid);
                } else if self.state.handle_aux_artifact_click(ui, &self.ids, id) {
                    // An Inspector ARTIFACTS thumbnail or file row: opened in-app.
                } else if let Some((_, act)) = self.ids.anvil.acts.iter().find(|(button, _)| *button == id).cloned() {
                    match act {
                        crate::ui::JobAct::OpenSession(session) => {
                            self.state.open_session_in_focus(ui, &mut self.ids, session);
                        }
                        crate::ui::JobAct::CopyCommand(command) => {
                            self.state.toast = Some(match copy_to_clipboard(&command) {
                                Ok(()) => "Copied the command.".into(),
                                Err(e) => format!("Copy failed: {e}"),
                            });
                            self.state.refresh_banner(ui, &self.ids);
                        }
                    }
                } else if let Some((_, job, _)) = self.ids.job_cards.iter().find(|c| c.0 == id).copied() {
                    self.state.toggle_job(ui, &mut self.ids, job);
                } else if let Some((_, log)) = self
                    .ids
                    .bg_task_open_buttons
                    .iter()
                    .find(|(bid, log)| *bid == id && ui::is_previewable_log(log))
                    .cloned()
                {
                    self.state.open_artifact_preview(ui, &self.ids, &log);
                } else if let Some((_, path)) = self
                    .ids
                    .bg_task_open_buttons
                    .iter()
                    .chain(self.ids.gallery_open_buttons.iter())
                    .find(|(bid, _)| *bid == id)
                    .cloned()
                {
                    if let Err(e) = open_file_in_explorer(&path) {
                        self.state.toast = Some(e);
                        self.state.refresh_banner(ui, &self.ids);
                    }
                } else if let Some((_, text)) = self
                    .ids
                    .message_copy_buttons
                    .iter()
                    .find(|(bid, _)| *bid == id)
                    .cloned()
                {
                    match copy_to_clipboard(&text) {
                        Ok(()) => {
                            ui.set_text(id, "Copied ✓");
                            self.state.toast = Some("Copied message to clipboard.".into());
                        }
                        Err(e) => {
                            self.state.toast = Some(format!("Copy failed: {e}"));
                        }
                    }
                    self.state.refresh_banner(ui, &self.ids);
                } else if let Some((_, sid)) = self
                    .ids
                    .mail_session_buttons
                    .iter()
                    .find(|(bid, _)| *bid == id)
                    .cloned()
                {
                    self.state.select_session(ui, &mut self.ids, sid);
                } else if let Some((_, path)) = self
                    .ids
                    .message_link_buttons
                    .iter()
                    .find(|(bid, _)| *bid == id)
                    .cloned()
                {
                    if let Err(e) = self.open_file(ui, &path, None) {
                        self.state.toast = Some(e);
                        self.state.refresh_banner(ui, &self.ids);
                    }
                } else if self.ids.login_buttons.contains(&id) {
                    if let Err(e) = self.open_claude_login() {
                        self.state.toast = Some(e);
                        self.state.refresh_banner(ui, &self.ids);
                    }
                } else if let Some((_, imgs, idx)) = self
                    .ids
                    .image_preview_buttons
                    .iter()
                    .find(|(bid, _, _)| *bid == id)
                    .cloned()
                {
                    self.state.open_lightbox(ui, &self.ids, imgs, idx);
                } else if let Some((_, idx)) = self
                    .ids
                    .attachment_remove_buttons
                    .iter()
                    .find(|(bid, _)| *bid == id)
                    .cloned()
                {
                    self.state.remove_attachment(ui, &mut self.ids, idx);
                } else if let Some((_, qid)) = self
                    .ids
                    .queue_edit_buttons
                    .iter()
                    .find(|(bid, _)| *bid == id)
                    .cloned()
                {
                    if self.state.take_queued_for_edit(ui, &mut self.ids, qid) {
                        self.delete_persisted_queue_id(qid);
                    }
                } else if let Some((_, qid)) = self
                    .ids
                    .queue_send_now_buttons
                    .iter()
                    .find(|(bid, _)| *bid == id)
                    .cloned()
                {
                    self.handle_queue_send_now(ui, qid);
                } else if let Some((_, qid)) = self
                    .ids
                    .queue_remove_buttons
                    .iter()
                    .find(|(bid, _)| *bid == id)
                    .cloned()
                {
                    self.state.remove_queued(ui, &mut self.ids, qid);
                    self.delete_persisted_queue_id(qid);
                } else if let Some((_, q_idx, o_idx)) = self
                    .ids
                    .question_option_buttons
                    .iter()
                    .find(|(bid, _, _)| *bid == id)
                    .cloned()
                {
                    self.state
                        .toggle_question_option(ui, &mut self.ids, q_idx, o_idx);
                }
            }
            _ => {}
        }
        self.sync_thumb_timer(ctx);
    }
}

impl HearthApp {
    /// The end of every callback: a picker list under a newer overlay (Ctrl+K's palette, a context menu, a dialog,
    /// the other panel's list) is closed, the message box holds the open session's words, then the zoom pass brings
    /// whatever the callback built to the zoom.
    fn settle(&mut self, ui: &mut Ui) {
        self.save_typed_setting(ui);
        self.state.keep_drafts(ui, &mut self.ids);
        self.note_drafts(ui);
        self.state.hold_list(ui, &mut self.ids);
        self.close_covered_pickers(ui);
        self.state.rewrap_preview(ui, &self.ids);
        self.do_phone_acts();
        self.zoom_pass.sync(ui);
    }

    /// Runs the frame clock while a panel's edge or a selection of text is held.
    fn follow_drag(&mut self, ui: &Ui, ctx: &Ctx) {
        let held = ui.dragging().is_some() || ui.selecting_text();
        if held != self.following_drag {
            self.following_drag = held;
            ctx.animate(held);
        }
    }
}

/// Every callback ends with [`HearthApp::settle`]: covered picker lists closed, then the zoom pass.
impl App for HearthApp {
    fn key(&mut self, ui: &mut Ui, key: Key, mods: Mods, ctx: &Ctx) -> bool {
        let handled = self.zoom_key(ui, key, mods) || self.on_key(ui, key, mods, ctx);
        self.settle(ui);
        handled
    }

    fn text(&mut self, ui: &mut Ui, text: &str, ctx: &Ctx) {
        self.on_text(ui, text, ctx);
        self.settle(ui);
    }

    fn presented(&mut self, ui: &mut Ui, frame: &FrameStats, ctx: &Ctx) {
        self.on_presented(ui, frame, ctx);
        self.settle(ui);
    }

    /// Once per display frame, only while a panel's edge or a selection of text is held.
    fn frame(&mut self, ui: &mut Ui, _t: f64, dt: f64, ctx: &Ctx) {
        // At most a tenth of a second at once: after a pause the text would jump.
        ui.scroll_selection(dt.min(0.1) as f32);
        self.step_panels(ui);
        self.diff_panel.step_drag(ui);
        self.worktrees_panel.step_drag(ui);
        self.follow_drag(ui, ctx);
        self.settle(ui);
    }

    fn timer(&mut self, ui: &mut Ui, id: usize, ctx: &Ctx) {
        self.on_timer(ui, id, ctx);
        self.settle(ui);
    }

    fn event(&mut self, ui: &mut Ui, ev: UiEvent, ctx: &Ctx) {
        self.on_event(ui, ev, ctx);
        self.settle(ui);
    }

    /// The page in the artifact preview follows its place in the window.
    fn placed(&mut self, ui: &Ui, ctx: &Ctx) {
        let data = self.base_paths.hearth_state_dir.join("web");
        self.web.placed(ui, &self.state, self.ids.artifact_preview.page, &data, ctx);
        self.site.placed(ui, &mut self.state, self.ids.pages.site.page, &data, ctx);
        self.dev_pages.placed(ui, &mut self.state, self.ids.pages.dev_pages.slot, ctx);
        self.phone_view.placed(ui, &self.state, self.ids.phone_tab.screen, ctx);
    }

    /// The window reset the text scale to the system's text size: put the zoom back on top of it.
    fn system_changed(&mut self, ui: &mut Ui, settings: &SystemSettings, ctx: &Ctx) {
        // Told before the window is shown, so it never jumps.
        if let Some(place) = self.opens_at.take() {
            window_place::put(ctx.hwnd(), place);
        }
        self.system_text_scale = settings.text_scale;
        zoom::apply_text_scale(ui, self.system_text_scale);
        self.zoom_pass.sync(ui);
    }
}

fn main() {
    hearth_core::key_vault::open();
    let base_paths = HearthPaths::discover();
    crash_note::watch(&base_paths);
    let (config, config_parse_error) = match HearthConfig::load_strict(&base_paths) {
        Ok(cfg) => (cfg, None),
        Err(err) => (HearthConfig::default(), Some(err)),
    };
    let paths = config.apply_to_paths(&base_paths);
    let args: Vec<String> = std::env::args().collect();
    if let Some(pos) = args.iter().position(|a| a == "--screenshot") {
        let dir = args
            .get(pos + 1)
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from("out"));
        // `--scale 2` draws the same window with twice the pixels.
        let scale = args.iter().position(|a| a == "--scale").and_then(|i| args.get(i + 1)?.parse().ok());
        if let Err(e) = render_screenshots(&dir, &paths, &config, scale.unwrap_or(1.0_f32).clamp(1.0, 4.0)) {
            eprintln!("screenshot error: {e}");
            std::process::exit(1);
        }
        return;
    }
    spawn_hearth_tray_silently(&base_paths.hearth_state_dir);

    let session = args.iter().position(|a| a == "--session").and_then(|i| args.get(i + 1)).filter(|s| !s.is_empty());
    let request = match session {
        Some(sid) => Some(DesktopRequest::OpenSession(sid.clone())),
        None => args.iter().any(|a| a == "--compose").then_some(DesktopRequest::Compose),
    };
    // One window: a second start brings the open one forward. The lock lasts as long as this process.
    let _one_window = match desktop_window::start(&base_paths.hearth_state_dir, request.as_ref()) {
        desktop_window::Start::Open(lock) => lock,
        desktop_window::Start::HandedOver => return,
    };

    // Instant cold startup (< 20 ms, P1): open hearth.db ONCE and read the last indexed snapshot
    // + persisted queue straight out of SQLite WAL without spawning a redundant full disk scan.
    let db = HearthDb::open(&paths).ok();
    let persisted_queue = db
        .as_ref()
        .map(HearthDb::list_queued_messages)
        .unwrap_or_default();
    let initial = db
        .as_ref()
        .and_then(|conn| conn.load_fast_snapshot(&paths).ok().flatten())
        .unwrap_or_else(|| {
            let ledger = Ledger::new(paths.clone());
            let mut empty = empty_snapshot();
            empty.quota = ledger.read_cached_quota();
            empty.claims = ledger.list_claims();
            empty.overlaps = hearth_core::detect_overlaps(&empty.claims);
            empty.build_lock =
                hearth_core::serve::effective_build_lock(&paths, ledger.read_build_lock());
            empty
        });

    // Ask the providers at startup only when a reading is missing or older than 10 minutes: `hearth serve` asks them
    // that often.
    let fresh = |file: std::path::PathBuf| {
        let age = std::fs::metadata(file).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
        age.is_some_and(|age| age < std::time::Duration::from_secs(10 * 60))
    };
    let agy_fresh = !config.google.enabled
        || (initial.quota.iter().any(|b| b.provider == Provider::Google) && fresh(paths.quota_cache_path()));
    let claude_fresh = !config.anthropic.enabled || fresh(paths.hearth_state_dir.join(hearth_core::claude::STATUSLINE_READING_FILE));
    let startup_quota_pending = config.auto_refresh_quota_on_startup && !(agy_fresh && claude_fresh);

    let initial_diag = quick_initial_diagnostics(&config, &paths);
    // The saved zoom, before anything is built; the window applies it with the system's text size.
    let opening = window_place::opening(&base_paths);
    // The saved zoom, capped to fit the window (see `theme::fit_zoom`).
    crate::theme::set_zoom(crate::theme::fit_zoom(config.ui_zoom, opening.size));
    let (mut ui, mut ids, mut state) =
        build_with_config(initial, config.clone(), initial_diag, false);
    if config_parse_error.is_some() {
        state.set_config_parse_error(&mut ui, &ids, config_parse_error);
    }
    controller::open_again::load_unread(&base_paths, &mut state);
    if !args.iter().any(|a| a == "--session" || a == "--compose") {
        controller::open_again::open_last(&base_paths, &mut ui, &mut ids, &mut state);
    }
    if let Some(pos) = args.iter().position(|a| a == "--session") {
        if let Some(sid) = args.get(pos + 1).filter(|s| !s.is_empty()) {
            state.open_session_in_focus(&mut ui, &mut ids, sid.clone());
        }
    }
    if args.iter().any(|a| a == "--compose") {
        state.composing_new_session = true;
        state.selected_session_id = None;
        state.switch_view(&mut ui, &mut ids, ViewMode::Focus);
        ui.focus(Some(ids.composer), false);
    }
    if !persisted_queue.is_empty() {
        state.load_persisted_queue(&mut ui, &mut ids, persisted_queue);
    }
    ui.hand_cursor = true;
    ui.set_text_selection_color(theme::TEXT_SELECTION);
    let bar = TitleBar {
        height: ids.bar.height,
        min: ids.bar.min,
        max: ids.bar.max,
        close: ids.bar.close,
    };

    // Phase B: subscribe to `hearth serve`'s shared scan & Anvil status (0% idle CPU).
    let (serve_tx, serve_rx) = mpsc::channel();
    serve_follow::spawn(paths.clone(), serve_tx);

    let (snapshot_tx, snapshot_rx) = mpsc::channel();
    let (quota_tx, quota_rx) = mpsc::channel();
    // Defer diagnostics CLI probes until Settings is actually opened — zero extra CLI spawns at launch.
    let (diag_tx, diag_rx) = mpsc::channel();
    let (mcp_tx, mcp_rx) = mpsc::channel();

    // No settings file: nobody has used this Hearth yet.
    let first_start = !HearthConfig::config_path(&base_paths).exists() && request.is_none();
    let mut app = HearthApp::new(
        base_paths,
        paths,
        config,
        db,
        ids,
        state,
        serve_rx,
        snapshot_tx,
        snapshot_rx,
        quota_tx,
        quota_rx,
        startup_quota_pending,
        diag_tx,
        diag_rx,
        mcp_tx,
        mcp_rx,
    );
    app.opens_at = Some(opening.place);
    app.start_with_the_last_used(&mut ui);
    if let Some(note) = crash_note::untold(&app.base_paths.hearth_state_dir) {
        app.state.toast = Some(format!("Hearth stopped last time because of a fault of its own. What happened is in {}", note.display()));
        app.state.refresh_banner(&mut ui, &app.ids);
    }
    if first_start {
        app.open_first_setup(&mut ui);
    }
    let opts = Options {
        title: "Hearth".into(),
        width: opening.size.0,
        height: opening.size.1,
        min_width: 1020.0,
        min_height: 640.0,
        maximized: opening.place.maximized,
    };
    let code = platform::run(opts, ui, bar, Box::new(app));
    hearth_core::sign_in::stop_waiting();
    phone_screen::end_all();
    std::process::exit(code);
}
