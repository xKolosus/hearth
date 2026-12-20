#[allow(unused_imports)]
use super::*;

impl RelayUiState {
    pub fn refresh_claims_view(&self, ui: &mut Ui, ids: &mut Ids) {
        let p = &self.palette;
        let f = fonts();
        let now = Utc::now();

        if self.snapshot.overlaps.is_empty() {
            ui.set_visible(ids.claims_overlap_banner, false);
        } else {
            ui.set_visible(ids.claims_overlap_banner, true);
            let lines: Vec<String> = self
                .snapshot
                .overlaps
                .iter()
                .map(|o| {
                    format!(
                        "• [{}] {} ({} {}) overlaps {} ({} {})",
                        o.repo,
                        o.area_a,
                        o.provider_a.short(),
                        o.claim_a,
                        o.area_b,
                        o.provider_b.short(),
                        o.claim_b
                    )
                })
                .collect();
            ui.set_text(ids.claims_overlap_text, &lines.join("\n"));
        }

        ui.clear(ids.claims_list);
        ids.prune_context_targets(ui);
        ids.claim_release_buttons.clear();

        let filtered_claims: Vec<_> = self
            .snapshot
            .claims
            .iter()
            .filter(|c| {
                self.selected_repo
                    .as_deref()
                    .is_none_or(|r| c.repo.eq_ignore_ascii_case(r))
            })
            .collect();

        ui.set_text(
            ids.claims_count,
            &format!("{} active", filtered_claims.len()),
        );

        if filtered_claims.is_empty() {
            ui.text(
                ids.claims_list,
                Label::new("No active area claims.", f.sans, TEXT_UI, p.muted),
                Style::new().pad(8.0, 10.0, 8.0, 10.0),
            );
        } else {
            for c in filtered_claims {
                let is_overlapping = self
                    .snapshot
                    .overlaps
                    .iter()
                    .any(|o| o.claim_a == c.id || o.claim_b == c.id);
                let (prov_ink, prov_bg, _) = provider_colors(c.provider, p);
                let row = ui.row(
                    ids.claims_list,
                    Style::new()
                        .w(Len::Fill(1.0))
                        .h(Len::Px(36.0))
                        .pad(6.0, 0.0, 6.0, 0.0)
                        .gap(10.0)
                        .radius(RADII.control)
                        .cross(Align::Center)
                        .fill(if is_overlapping { p.red_bg } else { p.bg })
                        .border(1.0, if is_overlapping { p.red } else { p.line }),
                );
                ui.text(
                    row,
                    Label::new(&c.id, f.tab, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End),
                    Style::new().w(Len::Px(96.0)),
                );
                ui.text(
                    row,
                    Label::new(&c.repo, f.sans_semi, TEXT_UI, p.ink).ellipsis(Ellipsis::End),
                    Style::new().w(Len::Px(120.0)),
                );
                ui.text(
                    row,
                    Label::new(&c.area, f.sans_med, TEXT_UI, p.ink).ellipsis(Ellipsis::Middle),
                    Style::new().w(Len::Fill(1.2)),
                );
                let prov_wrap = ui.row(row, Style::new().w(Len::Px(92.0)).cross(Align::Center));
                ui.text(
                    prov_wrap,
                    Label::new(c.provider.short(), f.sans_semi, TEXT_SECONDARY, prov_ink),
                    Style::new()
                        .pad(6.0, 2.0, 6.0, 2.0)
                        .radius(RADII.control)
                        .fill(prov_bg),
                );
                ui.text(
                    row,
                    Label::new(&c.purpose, f.sans, TEXT_SECONDARY, p.body).ellipsis(Ellipsis::End),
                    Style::new().w(Len::Fill(1.4)),
                );
                ui.text(
                    row,
                    Label::new(&format_ago(Some(c.created_at), now), f.tab, TEXT_SECONDARY, p.muted)
                        .align(Align::End),
                    Style::new().w(Len::Px(72.0)),
                );
                let rel = ui.button(
                    row,
                    btn("Release", f.sans_med, TEXT_UI, p.red, p.surface_hover),
                    Style::new()
                        .w(Len::Px(76.0))
                        .h(Len::Px(26.0))
                        .radius(RADII.control)
                        .fill(p.surface_alt)
                        .border(1.0, p.red.alpha(110)),
                );
                ids.claim_release_buttons.push((rel, c.id.clone()));
                ids.set_context_target(
                    row,
                    ContextMenuTarget::ClaimRow {
                        claim_id: c.id.clone(),
                        area: c.area.clone(),
                        repo: c.repo.clone(),
                    },
                );
            }
        }

        let anvil_line = self.anvil_status.as_ref().map(|st| {
            format!(
                "Anvil: {}/{} cores · {:.1}/{:.1} GB · {} running · {} queued",
                st.summary.in_use.cores,
                st.summary.budget.cores,
                st.summary.in_use.ram_mb as f64 / 1024.0,
                st.summary.budget.ram_mb as f64 / 1024.0,
                st.summary.in_use.running,
                st.summary.queued,
            )
        });
        if let Some(lock) = &self.snapshot.build_lock {
            ui.set_text(ids.lock_status_badge, "LOCKED");
            ui.set_color(ids.lock_status_badge, p.red);
            ui.set_fill(ids.lock_status_badge, Some(p.red_bg));
            let prov = lock.provider.map(|pr| pr.short()).unwrap_or("MACHINE");
            let age = format_ago(Some(lock.acquired_at), now);
            let extra = anvil_line
                .as_deref()
                .map(|a| format!("  ·  {a}"))
                .unwrap_or_default();
            ui.set_text(
                ids.lock_detail_text,
                &format!(
                    "Holder: {} ({})  ·  Repo: {}  ·  Command: {}  ·  Acquired {}{extra}",
                    lock.holder, prov, lock.repo, lock.command, age
                ),
            );
            ui.set_color(ids.lock_detail_text, p.ink);
        } else {
            ui.set_text(ids.lock_status_badge, "FREE");
            ui.set_color(ids.lock_status_badge, p.green);
            ui.set_fill(ids.lock_status_badge, Some(p.green_bg));
            let detail = match anvil_line {
                Some(a) => format!("Machine build lock FREE  ·  {a}"),
                None => "No build lock held — safe to run cargo / maven / builds (prefer `hearth run`).".to_string(),
            };
            ui.set_text(ids.lock_detail_text, &detail);
            ui.set_color(ids.lock_detail_text, p.body);
        }
    }

}
