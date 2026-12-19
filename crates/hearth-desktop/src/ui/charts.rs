#[allow(unused_imports)]
use super::*;

impl RelayUiState {
    pub fn refresh_charts_view(&self, ui: &mut Ui, ids: &Ids) {
        let now = Utc::now();
        {
            let mut d = self.chart_data.borrow_mut();
            d.now = now;
            d.quota = self.snapshot.quota.clone();

            let mut repos_sorted: Vec<_> = self
                .snapshot
                .repos
                .iter()
                .filter(|r| r.total_tokens() > 0)
                .collect();
            repos_sorted.sort_by(|a, b| b.total_tokens().cmp(&a.total_tokens()));
            repos_sorted.truncate(8);

            d.repo_labels = repos_sorted
                .iter()
                .map(|r| truncate_clean(&r.name, 10))
                .collect();
            d.repo_tokens = repos_sorted
                .iter()
                .map(|r| r.total_tokens() as f64)
                .collect();
            d.repo_value_labels = repos_sorted
                .iter()
                .map(|r| format_tokens(r.total_tokens()))
                .collect();
            d.repo_colors = repos_sorted
                .iter()
                .map(|r| {
                    let g = r.google_tokens.total();
                    let a = r.anthropic_tokens.total();
                    let o = r.other_tokens.total();
                    if o >= g && o >= a && o > 0 {
                        self.palette.opencode
                    } else if g >= a {
                        self.palette.google
                    } else {
                        self.palette.anthropic
                    }
                })
                .collect();

            let g_tot = self.snapshot.total_count(Provider::Google);
            let g_act = self.snapshot.active_count(Provider::Google);
            let a_tot = self.snapshot.total_count(Provider::Anthropic);
            let a_act = self.snapshot.active_count(Provider::Anthropic);
            let o_tot = self
                .snapshot
                .all_sessions
                .iter()
                .filter(|s| !s.provider.is_subscription())
                .count();
            let o_act = self
                .snapshot
                .all_sessions
                .iter()
                .filter(|s| !s.provider.is_subscription() && s.status.is_active())
                .count();
            d.provider_labels = vec![
                "Google".into(),
                "G Active".into(),
                "Claude".into(),
                "C Active".into(),
            ];
            d.provider_counts = vec![g_tot as f64, g_act as f64, a_tot as f64, a_act as f64];
            d.provider_value_labels = vec![
                g_tot.to_string(),
                g_act.to_string(),
                a_tot.to_string(),
                a_act.to_string(),
            ];
            d.provider_colors = vec![
                self.palette.google,
                self.palette.green,
                self.palette.anthropic,
                self.palette.green,
            ];
            if o_tot > 0 {
                d.provider_labels.push("API / OC".into());
                d.provider_labels.push("API Act".into());
                d.provider_counts.push(o_tot as f64);
                d.provider_counts.push(o_act as f64);
                d.provider_value_labels.push(o_tot.to_string());
                d.provider_value_labels.push(o_act.to_string());
                d.provider_colors.push(self.palette.opencode);
                d.provider_colors.push(self.palette.green);
            }
        }

        let g_t = self.snapshot.total_tokens(Provider::Google);
        let a_t = self.snapshot.total_tokens(Provider::Anthropic);
        let o_t = self
            .snapshot
            .repos
            .iter()
            .fold(TokenUsage::default(), |acc, r| TokenUsage {
                input: acc.input + r.other_tokens.input,
                output: acc.output + r.other_tokens.output,
                thinking: acc.thinking + r.other_tokens.thinking,
                cache_read: acc.cache_read + r.other_tokens.cache_read,
                cache_creation: acc.cache_creation + r.other_tokens.cache_creation,
            });
        let mut summary = format!(
            "Google: {} total (in {} · out {} · think {} · cache {})   |   Anthropic: {} total (in {} · out {} · cache {})",
            format_tokens(g_t.total()),
            format_tokens(g_t.input),
            format_tokens(g_t.output),
            format_tokens(g_t.thinking),
            format_tokens(g_t.cache_read + g_t.cache_creation),
            format_tokens(a_t.total()),
            format_tokens(a_t.input),
            format_tokens(a_t.output),
            format_tokens(a_t.cache_read + a_t.cache_creation),
        );
        if o_t.total() > 0 {
            summary.push_str(&format!(
                "   |   OpenCode/API: {} total (in {} · out {})",
                format_tokens(o_t.total()),
                format_tokens(o_t.input),
                format_tokens(o_t.output),
            ));
        }
        ui.set_text(ids.charts_token_summary, &summary);

        ui.mark_dirty(ids.chart_tokens_by_repo);
        ui.mark_dirty(ids.chart_sessions_by_provider);
        ui.mark_dirty(ids.quota_gauges_canvas);
    }

}

pub(super) fn snapshot_signature(snap: &WorkspaceSnapshot) -> u64 {
    let mut h = DefaultHasher::new();
    snap.all_sessions.len().hash(&mut h);
    snap.claims.len().hash(&mut h);
    snap.overlaps.len().hash(&mut h);
    snap.build_lock.as_ref().map(|l| (&l.repo, l.pid)).hash(&mut h);
    snap.quota.len().hash(&mut h);
    snap.gallery.len().hash(&mut h);
    for s in snap.all_sessions.iter().take(40) {
        s.id.hash(&mut h);
        s.repo.hash(&mut h);
        s.updated_at.map(|t| t.timestamp()).hash(&mut h);
        s.turn_count.hash(&mut h);
        s.status.badge().hash(&mut h);
        s.pending_questions.len().hash(&mut h);
        s.pinned.hash(&mut h);
        s.archived.hash(&mut h);
        s.notes.hash(&mut h);
    }
    h.finish()
}

pub(super) fn selected_session_signature(snap: &WorkspaceSnapshot, selected_id: Option<&str>) -> u64 {
    let mut h = DefaultHasher::new();
    selected_id.hash(&mut h);
    if let Some(sel) = selected_id.and_then(|id| snap.find_session(id)) {
        sel.updated_at.map(|t| t.timestamp()).hash(&mut h);
        sel.turn_count.hash(&mut h);
        sel.status.badge().hash(&mut h);
        sel.last_message.hash(&mut h);
        sel.images.len().hash(&mut h);
        sel.pending_questions.len().hash(&mut h);
        sel.pinned.hash(&mut h);
        sel.archived.hash(&mut h);
        sel.notes.hash(&mut h);
        if let Some(p) = &sel.source_path {
            std::fs::metadata(p).map(|m| m.len()).unwrap_or(0).hash(&mut h);
        }
    }
    h.finish()
}


#[allow(dead_code)]
pub fn format_quota_compact(buckets: &[QuotaBucket]) -> String {
    if buckets.is_empty() {
        return "Quota --".to_string();
    }
    let find = |needle: &str| {
        buckets.iter().find(|b| {
            b.window.eq_ignore_ascii_case(needle)
                || b.id.to_ascii_lowercase().contains(needle)
                || b.name.to_ascii_lowercase().contains(needle)
        })
    };
    let mut parts = Vec::new();
    if let Some(b5) = find("5h") {
        let pct = (b5.remaining_fraction.clamp(0.0, 1.0) * 100.0).round() as u32;
        parts.push(format!("5h {pct}%"));
    }
    if let Some(bw) = find("weekly") {
        let pct = (bw.remaining_fraction.clamp(0.0, 1.0) * 100.0).round() as u32;
        parts.push(format!("Wk {pct}%"));
    }
    if parts.is_empty() {
        if let Some(first) = buckets.first() {
            let pct = (first.remaining_fraction.clamp(0.0, 1.0) * 100.0).round() as u32;
            return format!("{} {pct}%", first.window);
        }
    }
    parts.join(" · ")
}

#[allow(dead_code)]
pub fn format_quota_summary(buckets: &[QuotaBucket], now: DateTime<Utc>) -> String {
    if buckets.is_empty() {
        return "Quota: click Quota to refresh".to_string();
    }
    let find = |needle: &str| {
        buckets.iter().find(|b| {
            b.window.eq_ignore_ascii_case(needle)
                || b.id.to_ascii_lowercase().contains(needle)
                || b.name.to_ascii_lowercase().contains(needle)
        })
    };
    let mut parts = Vec::new();
    if let Some(b5) = find("5h") {
        let pct = (b5.remaining_fraction.clamp(0.0, 1.0) * 100.0).round() as u32;
        let reset = format_until(b5.reset_time, now);
        parts.push(format!("5h {pct}% ({reset})"));
    }
    if let Some(bw) = find("weekly") {
        let pct = (bw.remaining_fraction.clamp(0.0, 1.0) * 100.0).round() as u32;
        parts.push(format!("Wk {pct}%"));
    }
    if parts.is_empty() {
        if let Some(first) = buckets.first() {
            let pct = (first.remaining_fraction.clamp(0.0, 1.0) * 100.0).round() as u32;
            return format!("{} {pct}%", first.window);
        }
    }
    parts.join(" · ")
}

/// Identifies noisy ephemeral / scratch folders that belong under the collapsible
/// "Show Scratch / Other" toggle in the repo sidebar.

pub(super) fn draw_mini_quota_bar(
    c: &mut dyn Canvas,
    r: Rect,
    buckets: &[QuotaBucket],
    provider: Provider,
    p: &Palette,
) {
    if r.is_empty() {
        return;
    }
    let prov_buckets: Vec<&QuotaBucket> = buckets
        .iter()
        .filter(|b| b.provider == provider)
        .collect();
    let find = |needle: &str| {
        prov_buckets.iter().copied().find(|b| {
            b.window.eq_ignore_ascii_case(needle)
                || b.id.to_ascii_lowercase().contains(needle)
                || b.name.to_ascii_lowercase().contains(needle)
        })
    };
    let frac_color = |frac: f32| {
        if frac >= 0.50 {
            p.green
        } else if frac >= 0.20 {
            p.amber
        } else {
            p.red
        }
    };

    let b5 = find("5h").map(|b| b.remaining_fraction.clamp(0.0, 1.0) as f32);
    let bw = find("weekly").map(|b| b.remaining_fraction.clamp(0.0, 1.0) as f32);

    match (b5, bw) {
        (Some(f5), Some(fw)) => {
            let gap = 4.0;
            let seg_w = ((r.w - gap) * 0.5).max(1.0);
            for (i, frac) in [f5, fw].into_iter().enumerate() {
                let x = r.x + i as f32 * (seg_w + gap);
                let track = Rect::new(x, r.y, seg_w, r.h);
                c.fill_rect(track, p.bg);
                let fill_w = (seg_w * frac).max(if frac > 0.0 { 2.0 } else { 0.0 });
                if fill_w > 0.0 {
                    c.fill_rect(Rect::new(x, r.y, fill_w, r.h), frac_color(frac));
                }
            }
        }
        (Some(f), None) | (None, Some(f)) => {
            c.fill_rect(r, p.bg);
            let fill_w = (r.w * f).max(if f > 0.0 { 2.0 } else { 0.0 });
            if fill_w > 0.0 {
                c.fill_rect(Rect::new(r.x, r.y, fill_w, r.h), frac_color(f));
            }
        }
        (None, None) => {
            if let Some(first) = prov_buckets.first() {
                let f = first.remaining_fraction.clamp(0.0, 1.0) as f32;
                c.fill_rect(r, p.bg);
                let fill_w = (r.w * f).max(if f > 0.0 { 2.0 } else { 0.0 });
                if fill_w > 0.0 {
                    c.fill_rect(Rect::new(r.x, r.y, fill_w, r.h), frac_color(f));
                }
            } else {
                c.fill_rect(r, p.bg);
            }
        }
    }
}

/// Crisp rectangular stacked token breakdown bar (`in` blue, `out` emerald, `think` violet, `cache` amber).
pub(super) fn draw_token_stacked_bar(c: &mut dyn Canvas, r: Rect, tok: &TokenUsage, p: &Palette) {
    if r.is_empty() {
        return;
    }
    c.fill_rect(r, p.bg);

    let cache = tok.cache_read + tok.cache_creation;
    let total = tok.input + tok.output + tok.thinking + cache;
    let inner = Rect::new(
        r.x + 1.0,
        r.y + 1.0,
        (r.w - 2.0).max(0.0),
        (r.h - 2.0).max(0.0),
    );
    if total > 0 && !inner.is_empty() {
        let active: Vec<(u64, Color)> = [
            (tok.input, p.google),
            (tok.output, p.green),
            (tok.thinking, Color::hex(0x9B8AFB)),
            (cache, p.amber),
        ]
        .into_iter()
        .filter(|(v, _)| *v > 0)
        .collect();

        let gap = 1.0_f32;
        let total_gaps = gap * active.len().saturating_sub(1) as f32;
        let avail = (inner.w - total_gaps).max(1.0);
        let mut x = inner.x;
        for (idx, (val, col)) in active.iter().enumerate() {
            let is_last = idx + 1 == active.len();
            let seg_w = if is_last {
                (inner.right() - x).max(0.0)
            } else {
                let raw = (avail * (*val as f32 / total as f32)).max(2.0);
                raw.min((inner.right() - x).max(0.0))
            };
            if seg_w > 0.0 {
                c.fill_rect(Rect::new(x, inner.y, seg_w, inner.h), *col);
                x += seg_w + gap;
            }
        }
    }

    // Crisp 1px rectangular steel frame (no rounded-vs-square clash)
    c.line(r.x, r.y + 0.5, r.right(), r.y + 0.5, p.line, 1.0);
    c.line(r.x, r.bottom() - 0.5, r.right(), r.bottom() - 0.5, p.line, 1.0);
    c.line(r.x + 0.5, r.y, r.x + 0.5, r.bottom(), p.line, 1.0);
    c.line(r.right() - 0.5, r.y, r.right() - 0.5, r.bottom(), p.line, 1.0);
}

/// Bar chart rendered through Hyperpane's `Canvas` with per-bar brand colors.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_colored_bar_chart(
    c: &mut dyn Canvas,
    r: Rect,
    labels: &[String],
    values: &[f64],
    value_labels: &[String],
    colors: &[Color],
    axis_label: fn(f64) -> String,
    th: &hyperpane::Theme,
) {
    let (left, bottom, top) = (46.0, 24.0, 20.0);
    let plot = Rect::new(r.x + left, r.y + top, r.w - left - 4.0, r.h - top - bottom);
    if plot.is_empty() || values.is_empty() {
        return;
    }
    let max = values.iter().copied().fold(f64::MIN, f64::max).max(1e-9);
    let step = chart::nice_step(max / 4.0);
    let ticks = (max / step).ceil().max(1.0) as usize;
    let span = step * ticks as f64;
    let y_of = |v: f64| plot.bottom() - (v / span) as f32 * plot.h;

    for t in 0..=ticks {
        let v = step * t as f64;
        let y = y_of(v).round() + 0.5;
        if t > 0 {
            c.line(plot.x, y, plot.right(), y, th.grid, 1.0);
        }
        let label = text::shape(th.font_numeric, 11.0, &axis_label(v));
        c.draw_text(&label, plot.x - 8.0 - label.width, y + 4.0, th.muted);
    }

    let slot = plot.w / values.len() as f32;
    let bw = (slot * 0.52).min(56.0);
    for (i, &v) in values.iter().enumerate() {
        let x = plot.x + slot * i as f32 + (slot - bw) / 2.0;
        let y = y_of(v.max(0.0));
        let bar_color = colors.get(i).copied().unwrap_or(th.accent);
        c.save();
        c.clip_rect(Rect::new(x - 1.0, r.y, bw + 2.0, plot.bottom() - r.y));
        c.fill_round_rect(Rect::new(x, y, bw, plot.bottom() - y + 6.0), 1.5, bar_color);
        c.restore();
        if let Some(l) = value_labels.get(i) {
            let value = text::shape(th.font_numeric_strong, 11.5, l);
            c.draw_text(&value, x + (bw - value.width) / 2.0, y - 6.0, th.ink);
        }
        if let Some(l) = labels.get(i) {
            let label = text::shape(th.font, 12.0, l);
            c.draw_text(&label, x + (bw - label.width) / 2.0, plot.bottom() + 17.0, th.muted);
        }
    }
    c.line(
        plot.x,
        plot.bottom().round() + 0.5,
        plot.right(),
        plot.bottom().round() + 0.5,
        th.axis,
        1.0,
    );
}

pub(super) fn draw_quota_gauges(
    c: &mut dyn Canvas,
    r: Rect,
    buckets: &[QuotaBucket],
    now: DateTime<Utc>,
    p: &Palette,
) {
    let f = fonts();
    if r.is_empty() {
        return;
    }
    if buckets.is_empty() {
        let run = text::shape(
            f.sans,
            13.0,
            "No cached Google quota yet — click Quota in the title bar to fetch live agy usage.",
        );
        c.draw_text(&run, r.x + 4.0, r.y + 26.0, p.muted);
        return;
    }

    let shown: Vec<&QuotaBucket> = buckets.iter().take(4).collect();
    let row_h = (r.h / shown.len() as f32).min(56.0).max(34.0);

    for (i, b) in shown.iter().enumerate() {
        let y = r.y + i as f32 * row_h;
        let frac = b.remaining_fraction.clamp(0.0, 1.0) as f32;
        let pct = (frac * 100.0).round() as u32;
        let reset = format_until(b.reset_time, now);

        let title = if b.name.is_empty() {
            format!("{} ({})", b.group, b.window)
        } else {
            format!("{} · {}", b.group, b.name)
        };
        let (label_ink, _, _) = provider_colors(b.provider, p);
        let label_run = text::shape(f.sans_med, 12.5, &title);
        c.draw_text(&label_run, r.x, y + 13.0, label_ink);

        let avail_right_w = (r.w - label_run.width - 18.0).max(70.0);
        let compact_right = match b.reset_time {
            Some(_) => format!("{pct}% · resets {reset}"),
            None => format!("{pct}% remaining"),
        };
        let full_right = match (&b.description, b.reset_time) {
            (Some(desc), Some(_)) if !desc.is_empty() => {
                format!("{pct}% · {desc} · resets {reset}")
            }
            (Some(desc), None) if !desc.is_empty() => format!("{pct}% · {desc}"),
            _ => compact_right.clone(),
        };
        let mut right_run = text::shape(f.tab_med, 11.5, &full_right);
        if right_run.width > avail_right_w {
            // Fall back to concise status first, then hard-truncate cleanly so it never collides with the left title.
            right_run = text::shape(f.tab_med, 11.5, &compact_right);
            if right_run.width > avail_right_w {
                let max_chars = ((avail_right_w / 6.5).floor() as usize).max(6);
                let clipped = truncate_clean(&compact_right, max_chars);
                right_run = text::shape(f.tab_med, 11.5, &clipped);
            }
        }
        let right_x = (r.right() - right_run.width).max(r.x + label_run.width + 12.0);
        c.draw_text(&right_run, right_x, y + 13.0, p.body);

        let bar_y = y + 20.0;
        let bar_h = 12.0;
        let track = Rect::new(r.x, bar_y, r.w, bar_h);
        c.fill_round_rect(track, 4.0, p.bg);
        let fill_color = if frac >= 0.50 {
            p.green
        } else if frac >= 0.20 {
            p.amber
        } else {
            p.red
        };
        let fill_w = ((r.w - 2.0) * frac).max(if frac > 0.0 { 6.0 } else { 0.0 });
        if fill_w > 0.0 {
            c.fill_round_rect(
                Rect::new(r.x + 1.0, bar_y + 1.0, fill_w, bar_h - 2.0),
                3.0,
                fill_color,
            );
        }
        c.stroke_round_rect(track, 4.0, p.line, 1.0);
    }
}
