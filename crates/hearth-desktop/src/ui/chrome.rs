#[allow(unused_imports)]
use super::*;

impl RelayUiState {
    pub fn refresh_triage_strip(&self, ui: &mut Ui, ids: &Ids) {
        let p = &self.palette;
        let in_triage_view = matches!(self.view, ViewMode::Focus | ViewMode::Fleet);
        let visible_urgent: Vec<&SessionRecord> = self
            .snapshot
            .all_sessions
            .iter()
            .filter(|s| {
                if s.is_subagent && !s.status.is_active() {
                    return false;
                }
                (self.show_subagents || !s.is_subagent)
                    && (s.status.is_active() || matches!(s.status, SessionStatus::Error(_)))
            })
            .collect();
        let active_n = visible_urgent
            .iter()
            .filter(|s| s.status.is_active())
            .count();
        let error_n = visible_urgent
            .iter()
            .filter(|s| matches!(s.status, SessionStatus::Error(_)))
            .count();
        let overlap_n = self.snapshot.overlaps.len();

        // In Focus view, avoid redundant triage chrome when the only active/urgent session
        // is the one already open on screen (and there are no claim overlaps).
        let already_viewing_only_urgent = self.view == ViewMode::Focus
            && overlap_n == 0
            && visible_urgent.len() == 1
            && self.selected_session_id.as_deref() == Some(visible_urgent[0].id.as_str());

        let show = in_triage_view
            && !already_viewing_only_urgent
            && (active_n > 0 || error_n > 0 || overlap_n > 0);
        ui.set_visible(ids.triage_strip, show);
        ui.set_visible(ids.triage_divider, show);
        if !show {
            return;
        }

        let severe = error_n > 0 || overlap_n > 0;
        ui.set_fill(
            ids.triage_strip,
            Some(if severe { p.red_bg } else { p.surface }),
        );
        ui.set_fill(
            ids.triage_dot,
            Some(if severe { p.red } else { p.green }),
        );

        let mut parts = Vec::new();
        if active_n > 0 {
            parts.push(format!("{active_n} active"));
        }
        if error_n > 0 {
            parts.push(format!("{error_n} error{}", if error_n == 1 { "" } else { "s" }));
        }
        if overlap_n > 0 {
            parts.push(format!(
                "{overlap_n} claim overlap{}",
                if overlap_n == 1 { "" } else { "s" }
            ));
        }
        ui.set_text(
            ids.triage_text,
            &format!("{} · Jump to session", parts.join(" · ")),
        );
        ui.set_text(
            ids.btn_jump_active,
            if active_n > 0 || error_n > 0 {
                "Jump to Active"
            } else {
                "View Overlaps"
            },
        );
    }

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
        self.refresh_triage_strip(ui, ids);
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
        ui.set_visible(ids.view_claims, self.view == ViewMode::Claims);
        ui.set_visible(ids.view_gallery, self.view == ViewMode::Gallery);
        ui.set_visible(ids.view_charts, self.view == ViewMode::Charts);
        ui.set_visible(ids.view_settings, self.view == ViewMode::Settings);

        self.refresh_sidebar_threads(ui, ids);
        match self.view {
            ViewMode::Focus => {
                self.refresh_inspector(ui, ids);
                self.refresh_aux_pane(ui, ids);
            }
            ViewMode::Fleet => self.refresh_fleet_view(ui, ids),
            ViewMode::Claims => self.refresh_claims_view(ui, ids),
            ViewMode::Gallery => self.refresh_gallery_view(ui, ids),
            ViewMode::Charts | ViewMode::Settings => {}
        }
    }

    pub fn refresh_banner(&self, ui: &mut Ui, ids: &Ids) {
        let p = &self.palette;
        if let Some(line) = self.runs.banner_text(self.selected_session_id.as_deref()) {
            ui.set_text(ids.status_banner, &line);
            ui.set_color(ids.status_banner, p.green);
        } else if let Some(msg) = &self.toast {
            ui.set_text(ids.status_banner, msg);
            ui.set_color(ids.status_banner, p.amber);
        } else {
            let ago = format_ago(Some(self.snapshot.generated_at), Utc::now());
            ui.set_text(
                ids.status_banner,
                &format!(
                    "{} sessions · {} repos · synced {}",
                    self.snapshot.all_sessions.len(),
                    self.snapshot.repos.len(),
                    ago
                ),
            );
            ui.set_color(ids.status_banner, p.muted);
        }
    }

    pub fn refresh_topbar_breadcrumb(&self, ui: &mut Ui, ids: &Ids) {
        let p = &self.palette;
        let (label, color) = match self.view {
            ViewMode::Focus => {
                if let Some(sel) = self.selected_session() {
                    (format!("{} / {}", sel.repo, sel.display_title()), p.body)
                } else {
                    ("Workspace".to_string(), p.muted)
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
            ViewMode::Claims => ("Claims & Build Lock".to_string(), p.body),
            ViewMode::Gallery => ("Gallery".to_string(), p.body),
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
            (ids.nav_claims, ids.nav_ind_claims, ViewMode::Claims),
            (ids.nav_charts, ids.nav_ind_charts, ViewMode::Charts),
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
        let apply = |ui: &mut Ui, id: Id, on: bool, accent: Color, soft: Color| {
            ui.set_fill(id, on.then_some(soft));
            ui.set_color(id, if on { accent } else { p.muted });
            ui.set_border(id, None);
        };
        apply(
            ui,
            ids.filter_both,
            self.provider_filter == ProviderFilter::Both,
            p.ink,
            p.surface_alt,
        );
        apply(
            ui,
            ids.filter_google,
            self.provider_filter == ProviderFilter::Google,
            p.google,
            p.google_soft,
        );
        apply(
            ui,
            ids.filter_anthropic,
            self.provider_filter == ProviderFilter::Anthropic,
            p.anthropic,
            p.anthropic_soft,
        );
        apply(
            ui,
            ids.filter_other,
            self.provider_filter == ProviderFilter::Other,
            p.opencode,
            p.opencode_soft,
        );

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

    pub fn refresh_kpis(&self, ui: &mut Ui, ids: &Ids) {
        let p = &self.palette;
        let now = Utc::now();

        // Sync quota into shared canvas state so both provider mini bars stay live
        {
            let mut d = self.chart_data.borrow_mut();
            d.quota = self.snapshot.quota.clone();
            d.now = now;
        }
        ui.mark_dirty(ids.kpi_google_quota_bar);
        ui.mark_dirty(ids.kpi_anthropic_quota_bar);

        // 1. Antigravity inline telemetry (via pure domain quota_policy)
        let g_active = self.snapshot.active_count(Provider::Google);
        let g_total = self.snapshot.total_count(Provider::Google);
        let g_quota = summarize_provider_quota(&self.snapshot.quota, Provider::Google);
        ui.set_text(
            ids.kpi_google_text,
            &format!("{g_active}/{g_total} · {}", g_quota.label),
        );
        ui.set_color(
            ids.kpi_google_text,
            if g_quota.is_blocked {
                p.red
            } else if g_active > 0 {
                p.green
            } else {
                p.body
            },
        );

        // 2. Claude inline telemetry (via pure domain quota_policy — never claims live 100% on local estimates)
        let a_active = self.snapshot.active_count(Provider::Anthropic);
        let a_total = self.snapshot.total_count(Provider::Anthropic);
        let a_quota = summarize_provider_quota(&self.snapshot.quota, Provider::Anthropic);
        let a_label = match (a_active > 0, a_quota.label.as_str()) {
            (true, "--") => format!("{a_active}/{a_total} live"),
            (false, "--") => format!("{a_active}/{a_total}"),
            (true, q) => format!("{a_active}/{a_total} live · {q}"),
            (false, q) => format!("{a_active}/{a_total} · {q}"),
        };
        ui.set_text(ids.kpi_anthropic_text, &a_label);
        ui.set_color(
            ids.kpi_anthropic_text,
            if a_quota.is_blocked {
                p.red
            } else if a_active > 0 {
                p.green
            } else if a_quota.is_estimate {
                p.muted
            } else {
                p.body
            },
        );

        // 3. Quiet Lock, Anvil & Claims inline status (flat, no heavy borders)
        let claims_n = self.snapshot.claims.len();
        let overlaps_n = self.snapshot.overlaps.len();
        let anvil_running = self
            .anvil_status
            .as_ref()
            .map(|s| s.summary.in_use.running)
            .unwrap_or(0);
        let anvil_queued = self
            .anvil_status
            .as_ref()
            .map(|s| s.summary.queued)
            .unwrap_or(0);
        let unread_mail: u32 = self
            .anvil_status
            .as_ref()
            .map(|s| s.unread.iter().map(|(_, n)| *n).sum())
            .unwrap_or(0);
        ui.set_border(ids.pill_coord, None);

        if let Some(lock) = &self.snapshot.build_lock {
            let mut txt = if overlaps_n > 0 {
                format!("LOCKED · {overlaps_n} OVERLAP")
            } else if anvil_queued > 0 {
                format!("LOCKED: {} (+{anvil_queued}q)", truncate_clean(&lock.repo, 10))
            } else {
                format!("LOCKED: {}", truncate_clean(&lock.repo, 12))
            };
            if unread_mail > 0 {
                txt.push_str(&format!(" · {unread_mail} mail"));
            }
            ui.set_text(ids.kpi_coord_text, &txt);
            ui.set_color(ids.kpi_coord_text, p.red);
            ui.set_fill(ids.pill_coord_dot, Some(p.red));
            ui.set_fill(ids.pill_coord, Some(p.red_bg));
        } else if overlaps_n > 0 {
            ui.set_text(ids.kpi_coord_text, &format!("OVERLAP ({overlaps_n})"));
            ui.set_color(ids.kpi_coord_text, p.red);
            ui.set_fill(ids.pill_coord_dot, Some(p.red));
            ui.set_fill(ids.pill_coord, Some(p.red_bg));
        } else if anvil_running > 0 || anvil_queued > 0 {
            ui.set_text(
                ids.kpi_coord_text,
                &format!("ANVIL: {anvil_running} run · {anvil_queued} q"),
            );
            ui.set_color(ids.kpi_coord_text, p.amber);
            ui.set_fill(ids.pill_coord_dot, Some(p.amber));
            ui.set_fill(ids.pill_coord, Some(p.amber_bg));
        } else if claims_n > 0 || unread_mail > 0 {
            let mail_part = if unread_mail > 0 {
                format!(" · {unread_mail} mail")
            } else {
                String::new()
            };
            ui.set_text(
                ids.kpi_coord_text,
                &format!("LOCK: FREE · {claims_n}{mail_part}"),
            );
            ui.set_color(ids.kpi_coord_text, p.amber);
            ui.set_fill(ids.pill_coord_dot, Some(p.amber));
            ui.set_fill(ids.pill_coord, None);
        } else {
            ui.set_text(ids.kpi_coord_text, "LOCK: FREE");
            ui.set_color(ids.kpi_coord_text, p.muted);
            ui.set_fill(ids.pill_coord_dot, Some(p.green));
            ui.set_fill(ids.pill_coord, None);
        }
    }

}
