#[allow(unused_imports)]
use super::*;

impl RelayUiState {
    pub fn sync_all(&mut self, ui: &mut Ui, ids: &mut Ids) {
        self.refresh_banner(ui, ids);
        self.refresh_kpis(ui, ids);
        self.sync_nav(ui, ids);
        self.refresh_topbar_breadcrumb(ui, ids);
        self.sync_aux_pane_visibility(ui, ids);
        self.sync_sidebar_visibility(ui, ids);
        self.sync_filters(ui, ids);
        self.refresh_running_chip(ui, ids);
        self.refresh_repo_sidebar(ui, ids);
        self.refresh_charts_view(ui, ids);
        self.refresh_settings_diagnostics(ui, ids);
        self.refresh_live_strip(ui, ids);
        self.refresh_queue_tray(ui, ids);
        self.refresh_attachments_row(ui, ids);
        self.sync_perm_mode_button(ui, ids);
        self.snapshot_sig = snapshot_signature(&self.snapshot);
        self.selected_sig =
            selected_session_signature(&self.snapshot, self.selected_session_id.as_deref());

        let is_focus = self.view == ViewMode::Focus;
        ui.set_visible(ids.sidebar_threads_divider, false);
        ui.set_visible(ids.sidebar_threads_section, true);
        ui.set_visible(ids.view_focus, is_focus);
        ui.set_visible(ids.view_fleet, self.view == ViewMode::Fleet);
        ui.set_visible(ids.anvil.view, self.view == ViewMode::Anvil);
        ui.set_visible(ids.view_claims, self.view == ViewMode::Claims);
        ui.set_visible(ids.view_gallery, self.view == ViewMode::Gallery);
        ui.set_visible(ids.view_charts, self.view == ViewMode::Charts);
        ui.set_visible(ids.chat.view, self.view == ViewMode::Chat);
        ui.set_visible(ids.view_settings, self.view == ViewMode::Settings);

        self.refresh_sidebar_threads(ui, ids);
        match self.view {
            ViewMode::Focus => {
                self.refresh_inspector(ui, ids);
                self.refresh_aux_pane(ui, ids);
            }
            ViewMode::Fleet => self.refresh_fleet_view(ui, ids),
            ViewMode::Anvil => self.refresh_anvil_view(ui, ids),
            ViewMode::Claims => self.refresh_claims_view(ui, ids),
            ViewMode::Gallery => self.refresh_gallery_view(ui, ids),
            ViewMode::Chat => self.refresh_chat(ui, ids),
            ViewMode::Charts | ViewMode::Settings => {}
        }
    }

    pub fn refresh_banner(&self, ui: &mut Ui, ids: &Ids) {
        let p = &self.palette;
        // A notice has the whole line: the keys beside it can wait.
        let line = ui.nodes[ids.status_banner].parent.map(|row| ui.nodes[row].children.clone()).unwrap_or_default();
        line.into_iter().filter(|&n| n != ids.status_banner).for_each(|keys| ui.set_visible(keys, self.toast.is_none()));
        if let Some(link) = ui.hovered_link().map(str::to_string) {
            // Where it really leads, as a browser shows it: its words may say another address.
            ui.set_text(ids.status_banner, &link);
            ui.set_color(ids.status_banner, p.ink);
        } else if let Some(msg) = &self.toast {
            // Before what runs: a notice goes after a while (`HearthApp::expire_notice`), a run can last for hours.
            ui.set_text(ids.status_banner, msg);
            ui.set_color(ids.status_banner, p.amber);
        } else if let Some(line) = self.runs.banner_text(self.selected_session_id.as_deref()) {
            ui.set_text(ids.status_banner, &line);
            ui.set_color(ids.status_banner, p.green);
        } else {
            // Nothing is read again while nothing changes, so this counts from the last change, in whole minutes.
            let now = Utc::now();
            let recent = (now - self.snapshot.generated_at).num_seconds() < 60;
            let ago = if recent { "just now".to_string() } else { format_ago(Some(self.snapshot.generated_at), now) };
            ui.set_text(
                ids.status_banner,
                &format!(
                    "{} · {} · last change {}",
                    crate::project_picker::plural(self.snapshot.all_sessions.iter().filter(|s| !self.is_hidden_project(&s.repo)).count(), "session"),
                    crate::project_picker::plural(self.snapshot.repos.iter().filter(|r| !self.is_hidden_project(&r.name)).count(), "project"),
                    ago
                ),
            );
            ui.set_color(ids.status_banner, p.muted);
        }
    }

    /// What the taskbar and Alt+Tab show: what is open first, as they cut a long title short.
    pub fn window_title(&self) -> String {
        let what = match self.view {
            ViewMode::Focus => match self.selected_session() {
                Some(sel) => format!("{} · {}", truncate_clean(&sel.display_title(), 60), sel.repo),
                None => return "Hearth".to_string(),
            },
            ViewMode::Fleet => "Board".to_string(),
            ViewMode::Charts => "Usage".to_string(),
            ViewMode::Settings => "Settings".to_string(),
            ViewMode::Anvil => "Anvil".to_string(),
            ViewMode::Claims => "Claims".to_string(),
            ViewMode::Gallery => "Gallery".to_string(),
            ViewMode::Chat => "Agent chat".to_string(),
        };
        format!("{what} - Hearth")
    }

    pub fn refresh_topbar_breadcrumb(&self, ui: &mut Ui, ids: &Ids) {
        let p = &self.palette;
        let (label, color) = match self.view {
            ViewMode::Focus => {
                if let Some(sel) = self.selected_session() {
                    (format!("{} / {}", sel.repo, sel.display_title()), p.body)
                } else if let Some(title) = self.other_title() {
                    (title, p.body)
                } else {
                    (if self.composing_new_session { "New session" } else { "Workspace" }.to_string(), p.muted)
                }
            }
            ViewMode::Fleet => {
                let mut providers = HashSet::new();
                for s in &self.snapshot.all_sessions {
                    if self.matches_session_filters(s, false) {
                        providers.insert(s.provider);
                    }
                }
                let n = providers.len();
                if n == 0 {
                    ("Board".to_string(), p.body)
                } else {
                    (
                        format!("Board · {n} provider{}", if n == 1 { "" } else { "s" }),
                        p.body,
                    )
                }
            }
            ViewMode::Charts => ("Usage & Quotas".to_string(), p.body),
            ViewMode::Settings => ("Settings".to_string(), p.body),
            ViewMode::Anvil => ("Anvil".to_string(), p.body),
            ViewMode::Claims => ("Claims & Build Lock".to_string(), p.body),
            ViewMode::Gallery => ("Gallery".to_string(), p.body),
            ViewMode::Chat => ("Agent chat".to_string(), p.body),
        };
        ui.set_text(ids.topbar_breadcrumb, &label);
        ui.set_color(ids.topbar_breadcrumb, color);
    }

    pub(super) fn sync_nav(&self, ui: &mut Ui, ids: &Ids) {
        let p = &self.palette;
        let items = [
            (ids.nav_focus, ids.nav_ind_focus, ViewMode::Focus),
            (ids.nav_fleet, ids.nav_ind_fleet, ViewMode::Fleet),
            (ids.nav_gallery, ids.nav_ind_gallery, ViewMode::Gallery),
            (ids.nav_anvil, ids.nav_ind_anvil, ViewMode::Anvil),
            (ids.nav_claims, ids.nav_ind_claims, ViewMode::Claims),
            (ids.nav_charts, ids.nav_ind_charts, ViewMode::Charts),
            (ids.nav_chat, ids.nav_ind_chat, ViewMode::Chat),
            (ids.nav_settings, ids.nav_ind_settings, ViewMode::Settings),
        ];
        for (btn_id, ind_id, mode) in items {
            let active = self.view == mode;
            ui.set_fill(btn_id, active.then_some(p.surface_alt));
            ui.set_border(btn_id, None);
            ui.set_fill(ind_id, Some(if active { p.accent } else { Color::TRANSPARENT }));
            if ui.nodes[btn_id].children.len() == 2 {
                let active_icon = ui.nodes[btn_id].children[0];
                let muted_icon = ui.nodes[btn_id].children[1];
                ui.set_visible(active_icon, active);
                ui.set_visible(muted_icon, !active);
            }
        }

        let in_settings = self.view == ViewMode::Settings;
        ui.set_border(ids.btn_aside_settings, None);
        if in_settings {
            ui.set_fill(ids.btn_aside_settings, Some(p.selection));
            ui.set_color(ids.btn_aside_settings, p.ink);
        } else {
            ui.set_fill(ids.btn_aside_settings, None);
            ui.set_color(ids.btn_aside_settings, p.muted);
        }
        self.refresh_topbar_breadcrumb(ui, ids);
    }

    /// The Board has a column for each subscription and one for the rest.
    pub(super) fn sync_board_columns(&self, ui: &mut Ui, ids: &Ids) {
        // One with nothing in it would only take half the width, unless it was asked for or both are empty.
        let has = |p: Provider| self.snapshot.all_sessions.iter().any(|s| s.provider == p && self.matches_session_filters(s, true));
        let (has_g, has_a) = (has(Provider::Google), has(Provider::Anthropic));
        let shows = |p: Provider, own: bool, other: bool| self.shows_provider(p) && (own || !other || self.only.contains(&p));
        let show_g = shows(Provider::Google, has_g, has_a);
        let show_a = shows(Provider::Anthropic, has_a, has_g);
        let other = |s: &&SessionRecord| !s.provider.is_subscription() && self.matches_session_filters(s, true);
        let show_o = self.only.iter().any(|p| !p.is_subscription()) || self.snapshot.all_sessions.iter().any(|s| other(&s));
        ui.set_visible(ids.col_google, show_g);
        ui.set_visible(ids.col_anthropic, show_a);
        ui.set_visible(ids.col_divider, show_g && show_a);
        ui.set_visible(ids.col_other, show_o);
        ui.set_visible(ids.col_divider_other, show_o && (show_g || show_a));
    }

    /// The titlebar's chips: running, Anvil and lock, mail and plans.
    pub fn refresh_kpis(&self, ui: &mut Ui, ids: &Ids) {
        // The Usage view's gauges draw from the shared chart state: keep its quota in step.
        {
            let mut d = self.chart_data.borrow_mut();
            (d.quota, d.counting) = (self.quota_in_use(), self.counting_quota());
            d.now = Utc::now();
        }
        ui.mark_dirty(ids.quota_gauges_canvas);
        self.refresh_titlebar_chips(ui, ids);
        self.refresh_running_chip(ui, ids);
    }
}
