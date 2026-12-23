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
        self.sync_provider_filter(ui, ids);
        self.sync_grouping_buttons(ui, ids);
        self.sync_active_only_button(ui, ids);
        self.sync_subagents_button(ui, ids);
        self.sync_archived_button(ui, ids);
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
        if let Some(link) = ui.hovered_link().map(str::to_string) {
            // Where it really leads, as a browser shows it: its words may say another address.
            ui.set_text(ids.status_banner, &link);
            ui.set_color(ids.status_banner, p.ink);
        } else if let Some(line) = self.runs.banner_text(self.selected_session_id.as_deref()) {
            ui.set_text(ids.status_banner, &line);
            ui.set_color(ids.status_banner, p.green);
        } else if let Some(msg) = &self.toast {
            ui.set_text(ids.status_banner, msg);
            ui.set_color(ids.status_banner, p.amber);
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

    pub(super) fn sync_grouping_buttons(&self, ui: &mut Ui, ids: &Ids) {
        let p = &self.palette;
        let by_repo = self.sidebar_grouping == super::ids::SidebarGrouping::ByRepo;
        let apply = |ui: &mut Ui, id: Id, on: bool| {
            ui.set_fill(id, on.then_some(p.surface_alt));
            ui.set_color(id, if on { p.ink } else { p.muted });
            ui.set_border(id, None);
        };
        apply(ui, ids.btn_group_repo, by_repo);
        apply(ui, ids.btn_group_inbox, !by_repo);
    }

    pub(super) fn sync_provider_filter(&self, ui: &mut Ui, ids: &Ids) {
        let p = &self.palette;
        // Provider hue lives only in marks: a picked filter is the neutral segmented-track selection.
        let apply = |ui: &mut Ui, id: Id, on: bool| {
            ui.set_fill(id, on.then_some(p.surface_alt));
            ui.set_color(id, if on { p.ink } else { p.muted });
            ui.set_border(id, None);
        };
        apply(ui, ids.filter_both, self.provider_filter == ProviderFilter::Both);
        apply(ui, ids.filter_google, self.provider_filter == ProviderFilter::Google);
        apply(ui, ids.filter_anthropic, self.provider_filter == ProviderFilter::Anthropic);
        apply(ui, ids.filter_other, self.provider_filter == ProviderFilter::Other);

        let has_other = self
            .snapshot
            .all_sessions
            .iter()
            .any(|s| !s.provider.is_subscription() && self.matches_session_filters(s, false));
        let show_g = matches!(self.provider_filter, ProviderFilter::Both | ProviderFilter::Google);
        let show_a = matches!(self.provider_filter, ProviderFilter::Both | ProviderFilter::Anthropic);
        let show_o = self.provider_filter == ProviderFilter::Other
            || (self.provider_filter == ProviderFilter::Both && has_other);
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
            d.quota = self.snapshot.quota.clone();
            d.now = Utc::now();
        }
        self.refresh_titlebar_chips(ui, ids);
        self.refresh_running_chip(ui, ids);
    }
}
