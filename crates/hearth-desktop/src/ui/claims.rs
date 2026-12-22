#[allow(unused_imports)]
use super::jobs::{is_old_claim, lock_owner, plain_command};
use super::*;

/// Jobs the Claims page lists as they are; a longer queue scrolls.
pub(super) const JOBS_WITHOUT_SCROLL: usize = 6;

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
                        "{}: {} ({}) and {} ({})",
                        o.repo,
                        o.area_a,
                        super::ask_card::agent_name(o.provider_a),
                        o.area_b,
                        super::ask_card::agent_name(o.provider_b)
                    )
                })
                .collect();
            ui.set_text(ids.claims_overlap_text, &lines.join("\n"));
        }

        ui.clear(ids.claims_list);
        ids.prune_context_targets(ui);
        ids.claim_release_buttons.clear();

        let mut filtered_claims: Vec<_> = self
            .snapshot
            .claims
            .iter()
            .filter(|c| {
                self.selected_repo
                    .as_deref()
                    .is_none_or(|r| c.repo.eq_ignore_ascii_case(r))
            })
            .collect();

        filtered_claims.sort_by_key(|c| std::cmp::Reverse(c.created_at));
        let old = filtered_claims.iter().filter(|c| is_old_claim(c, now)).count();
        let count = match (filtered_claims.len(), old) {
            (n, 0) => format!("{n} active"),
            (n, old) if n == old => format!("{n}, over a day old"),
            (n, old) => format!("{} active · {old} over a day old", n - old),
        };
        ui.set_text(ids.claims_count, &count);

        if filtered_claims.is_empty() {
            ui.text(
                ids.claims_list,
                Label::new("No active area claims.", f.sans, TEXT_UI, p.muted),
                Style::new().pad(8.0, 10.0, 8.0, 10.0),
            );
        } else {
            let left = filtered_claims.len().saturating_sub(MAX_CLAIM_ROWS);
            for c in filtered_claims.into_iter().take(MAX_CLAIM_ROWS) {
                let is_overlapping = self
                    .snapshot
                    .overlaps
                    .iter()
                    .any(|o| o.claim_a == c.id || o.claim_b == c.id);
                // A claim from an earlier day is likely forgotten, so it stands back.
                let ink = if is_old_claim(c, now) { p.muted } else { p.ink };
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
                    Label::new(&c.repo, f.sans_semi, TEXT_UI, ink).ellipsis(Ellipsis::End),
                    Style::new().w(Len::Px(120.0)),
                );
                ui.text(
                    row,
                    Label::new(&c.area, f.sans_med, TEXT_UI, ink).ellipsis(Ellipsis::Middle),
                    Style::new().w(Len::Fill(1.2)),
                );
                // The provider's mark and name: its hue stays in the mark.
                let prov_wrap = ui.row(row, Style::new().w(Len::Px(92.0)).gap(5.0).cross(Align::Center));
                let prov = c.provider;
                ui.custom(
                    prov_wrap,
                    Rc::new(move |cv: &mut dyn Canvas, r: Rect| draw_provider_logo(cv, r, prov)),
                    Style::new().size(13.0, 13.0),
                );
                ui.text(
                    prov_wrap,
                    Label::new(super::ask_card::agent_name(c.provider), f.sans, TEXT_SECONDARY, p.body).ellipsis(Ellipsis::End),
                    Style::new().w(Len::Fill(1.0)),
                );
                ui.text(
                    row,
                    Label::new(&c.purpose, f.sans, TEXT_SECONDARY, p.body).ellipsis(Ellipsis::End),
                    Style::new().w(Len::Fill(1.4)),
                );
                let age = ui.text(
                    row,
                    Label::new(&format_ago(Some(c.created_at), now), f.tab, TEXT_SECONDARY, p.muted)
                        .align(Align::End),
                    Style::new().w(Len::Px(72.0)),
                );
                clocks::keep_ago(age, Some(c.created_at), now);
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
            if left > 0 {
                ui.text(
                    ids.claims_list,
                    Label::new(&format!("{left} older claims. Choose a project to see its own."), f.sans, TEXT_SECONDARY, p.muted),
                    Style::new().pad(8.0, 8.0, 8.0, 10.0),
                );
            }
        }

        let anvil_line = self.anvil_status.as_ref().map(|st| {
            format!(
                "Build queue: {}/{} cores · {:.1}/{:.1} GB · {} running · {} queued",
                st.summary.in_use.cores,
                st.summary.budget.cores,
                st.summary.in_use.ram_mb as f64 / 1024.0,
                st.summary.budget.ram_mb as f64 / 1024.0,
                st.summary.in_use.running,
                st.summary.queued,
            )
        });
        if let Some(lock) = &self.snapshot.build_lock {
            set_pill(ui, ids.lock_status_badge, Tone::Amber, "Locked", p);
            let what = plain_command(&lock.command);
            let extra = anvil_line.as_deref().map(|a| format!("  ·  {a}")).unwrap_or_default();
            let (who, taken) = (lock_owner(lock).to_string(), Some(lock.acquired_at));
            let line = move |now: DateTime<Utc>| format!("Held by {who}, taken {}  ·  {what}{extra}", format_ago(taken, now));
            ui.set_text(ids.lock_detail_text, &line(now));
            clocks::keep(ids.lock_detail_text, now, line);
            ui.set_color(ids.lock_detail_text, p.ink);
        } else {
            set_pill(ui, ids.lock_status_badge, Tone::Green, "Free", p);
            let detail = match anvil_line {
                Some(a) => format!("The build lock is free  ·  {a}"),
                None => "The build lock is free.".to_string(),
            };
            ui.set_text(ids.lock_detail_text, &detail);
            ui.set_color(ids.lock_detail_text, p.body);
        }

        let (short, long) = (ids.lock_jobs_list, ids.lock_jobs_scroll);
        ui.clear(short);
        ui.clear(long);
        ids.prune_context_targets(ui);
        ids.job_cards.retain(|c| c.2 != short && c.2 != long);
        let jobs = self.live_jobs();
        let list = if jobs.len() > JOBS_WITHOUT_SCROLL { long } else { short };
        ui.set_visible(short, list == short && !jobs.is_empty());
        ui.set_visible(long, list == long);
        let wide = unzoom(ui.nodes[list].rect.w);
        for view in &jobs {
            self.render_job(ui, ids, list, view, if wide > 200.0 { wide } else { 900.0 }, now);
        }
    }

}
