#[allow(unused_imports)]
use super::*;

fn provider_mode_tag(provider: Provider) -> &'static str {
    match provider {
        Provider::Google | Provider::Anthropic => "SUB",
        Provider::OpenCode => "CLI",
        Provider::OpenRouter | Provider::Mistral | Provider::Groq | Provider::GoogleApi | Provider::Vercel | Provider::Added(_) => "API",
    }
}

fn display_mode_tag(tag: &str) -> &str {
    match tag {
        "SUB" => "Plan",
        other => other,
    }
}

fn other_plan_empty_text(vendor: Option<&str>) -> &str {
    vendor
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("No reading yet")
}

/// A provider's name where there is little room.
pub(crate) fn provider_display_short(provider: Provider) -> &'static str {
    match provider {
        Provider::Google => "Antigravity",
        Provider::Anthropic => "Claude",
        Provider::OpenCode => "OpenCode",
        Provider::OpenRouter => "OpenRouter",
        Provider::Mistral => "Mistral",
        Provider::Groq => "Groq",
        Provider::GoogleApi => "AI Studio",
        Provider::Vercel => "Vercel",
        Provider::Added(p) => p.name(),
    }
}

/// Whether a longer limit of the same plan is used up, so what this window has left can't be used.
pub(super) fn waits_for_weekly<B: std::borrow::Borrow<QuotaBucket>>(b: &QuotaBucket, all: &[B]) -> bool {
    b.window != "weekly" && all.iter().map(B::borrow).any(|w| w.window == "weekly" && (w.provider, &w.group) == (b.provider, &b.group) && w.remaining_fraction <= 0.0)
}

/// What a window has left in words: with its reset, and the same without the note on where the number is from.
fn quota_texts(b: &QuotaBucket, waits: bool, now: DateTime<Utc>) -> [String; 2] {
    if waits {
        return ["Waits for the weekly limit", "Waiting"].map(String::from);
    }
    if hearth_core::reset_passed(b, now) {
        // What was left before says nothing about now.
        return ["Reset since the last reading", "Reset since"].map(String::from);
    }
    let left = b.remaining_fraction.clamp(0.0, 1.0);
    let state = if left <= 0.0 { "Used up".to_string() } else { crate::theme::plan_words(left) };
    let reset = match b.reset_time {
        Some(at) => format!(" \u{b7} resets in {}", format_until(Some(at), now)),
        None => String::new(),
    };
    // agy's sentences only repeat the numbers, and so does "92% used, " before the source.
    let note = b.description.as_deref().filter(|_| b.provider != Provider::Google).map(|d| d.split_once("% used, ").map_or(d, |(_, rest)| rest));
    let full = note.filter(|n| !n.is_empty()).map_or_else(|| format!("{state}{reset}"), |note| format!("{state} \u{b7} {note}{reset}"));
    [full, format!("{state}{reset}")]
}

fn dominant_repo_color(google: u64, anthropic: u64, other: u64, p: &Palette) -> Color {
    match (other > 0 && other >= google && other >= anthropic, google >= anthropic) {
        (true, _) => p.opencode,
        (false, true) => p.google,
        (false, false) => p.anthropic,
    }
}

fn is_bucket_disabled(b: &QuotaBucket) -> bool {
    b.name.to_ascii_lowercase().contains("disabled")
        || b.description
            .as_deref()
            .is_some_and(|d| d.to_ascii_lowercase().contains("disabled"))
}

fn find_bucket<'a>(buckets: &'a [QuotaBucket], needle: &str) -> Option<&'a QuotaBucket> {
    buckets.iter().find(|b| {
        b.window.eq_ignore_ascii_case(needle)
            || b.id.to_ascii_lowercase().contains(needle)
            || b.name.to_ascii_lowercase().contains(needle)
    })
}

fn format_bucket_label(b: &QuotaBucket) -> String {
    let short_group = match b.group.as_str() {
        "Gemini Models" => "Gemini",
        "Claude Models" => "Claude",
        "Claude & GPT" => "Claude/GPT",
        other => other,
    };
    if b.name.is_empty() {
        return format!("{short_group} ({})", b.window);
    }
    let clean = b
        .name
        .trim_end_matches(" Limit Remaining")
        .trim_end_matches(" Remaining")
        .replace("Five Hour", "5h");
    if clean.to_ascii_lowercase().starts_with(&short_group.to_ascii_lowercase()) {
        clean
    } else {
        format!("{short_group} · {clean}")
    }
}

const QUOTA_STALE_SECS: i64 = 15 * 60;

pub(super) fn fmt_freshness_age(ts: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let secs = (now - ts).num_seconds().max(0);
    if secs < 60 {
        "just now".to_string()
    } else if secs < 3600 {
        format!("{}m ago", secs / 60)
    } else if secs < 86_400 {
        let h = secs / 3600;
        let m = (secs % 3600) / 60;
        if m == 0 {
            format!("{h}h ago")
        } else {
            format!("{h}h {m}m ago")
        }
    } else {
        format!("{}d ago", secs / 86_400)
    }
}

pub(super) fn format_quota_freshness(
    agy_mtime: Option<DateTime<Utc>>,
    claude_mtime: Option<DateTime<Utc>>,
    claude_is_estimated: bool,
    now: DateTime<Utc>,
) -> (String, bool) {
    let (agy_part, agy_stale) = match agy_mtime {
        Some(t) if (now - t).num_seconds() <= QUOTA_STALE_SECS => {
            (format!("Antigravity read {}", fmt_freshness_age(t, now)), false)
        }
        Some(t) => (format!("Antigravity read {}", fmt_freshness_age(t, now)), true),
        None => ("Antigravity not read yet".to_string(), true),
    };
    let (claude_part, claude_stale) = if claude_is_estimated {
        ("Claude estimated".to_string(), true)
    } else {
        match claude_mtime {
            Some(t) if (now - t).num_seconds() <= QUOTA_STALE_SECS => {
                (format!("Claude read {}", fmt_freshness_age(t, now)), false)
            }
            Some(t) => (format!("Claude read {}", fmt_freshness_age(t, now)), true),
            None => ("Claude live".to_string(), false),
        }
    };
    (format!("{agy_part}  ·  {claude_part}"), agy_stale || claude_stale)
}

pub(super) fn build_provider_rows(snapshot: &WorkspaceSnapshot) -> Vec<ProviderUsageRow> {
    Provider::all_and(snapshot.all_sessions.iter().map(|s| s.provider))
        .into_iter()
        .map(|provider| ProviderUsageRow {
            provider,
            sessions: snapshot.total_count(provider),
            active: snapshot.active_count(provider),
            tokens: snapshot.total_tokens(provider),
            mode_tag: provider_mode_tag(provider),
        })
        .collect()
}

/// What a provider's tokens were: "in 3.5M · out 489k · cache 44.4M".
fn token_split(t: &hearth_core::model::TokenUsage) -> String {
    let think = if t.thinking > 0 { format!(" · think {}", format_tokens(t.thinking)) } else { String::new() };
    format!("in {} · out {}{think} · cache {}", format_tokens(t.input), format_tokens(t.output), format_tokens(t.cache_read + t.cache_creation))
}

fn draw_pill_bar(c: &mut dyn Canvas, track: Rect, fill_w: f32, fill_color: Color, p: &Palette) {
    let z = crate::theme::zoom();
    if track.is_empty() {
        return;
    }
    let radius = track.h * 0.5;
    c.fill_round_rect(track, radius, p.bg);
    let clamped = fill_w.clamp(0.0, track.w);
    if clamped > 0.0 {
        let fill_r = Rect::new(track.x, track.y, clamped, track.h);
        let fill_rad = radius.min(clamped * 0.5);
        c.fill_round_rect(fill_r, fill_rad, fill_color);
        if clamped > 4.0 * z {
            c.save();
            c.clip_rect(Rect::new(fill_r.x, fill_r.y, fill_r.w, 2.5 * z));
            c.fill_round_rect(fill_r, fill_rad, Color::WHITE.alpha(35));
            c.restore();
        }
    }
    // Calm Charcoal hairline_strong (p.line is alpha 16; alpha(140) would be overly bright).
    c.stroke_round_rect(track, radius, p.hairline_strong, 1.0);
}

fn truncate_to_width(
    text_str: &str,
    font: hyperpane::text::Font,
    size: f32,
    max_w: f32,
) -> hyperpane::text::TextRun {
    let run = text::shape(font, size, text_str);
    if run.width <= max_w {
        return run;
    }
    let char_count = text_str.chars().count();
    let est = ((char_count as f32 * (max_w / run.width.max(1.0))).floor() as usize).max(3);
    for limit in (1..=est.min(char_count)).rev() {
        let r = text::shape(font, size, &truncate_clean(text_str, limit));
        if r.width <= max_w {
            return r;
        }
    }
    text::shape(font, size, "…")
}

impl RelayUiState {
    pub fn refresh_charts_view(&self, ui: &mut Ui, ids: &Ids) {
        let now = Utc::now();
        // One that is not set up and never answered has nothing to say here.
        let offered = self.offered_providers();
        let mut rows = build_provider_rows(&self.snapshot);
        rows.retain(|r| r.provider.is_subscription() || r.sessions > 0 || offered.contains(&r.provider));
        {
            let mut d = self.chart_data.borrow_mut();
            d.now = now;
            (d.quota, d.counting) = (self.quota_in_use(), self.counting_quota());

            let mut repos_sorted: Vec<_> = self.snapshot.repos.iter().filter(|r| r.total_tokens() > 0).collect();
            repos_sorted.sort_by(|a, b| b.total_tokens().cmp(&a.total_tokens()));
            repos_sorted.truncate(8);

            d.repo_labels = repos_sorted.iter().map(|r| truncate_clean(&r.name, 10)).collect();
            d.repo_tokens = repos_sorted.iter().map(|r| r.total_tokens() as f64).collect();
            d.repo_value_labels = repos_sorted.iter().map(|r| format_tokens(r.total_tokens())).collect();
            d.repo_colors = repos_sorted
                .iter()
                .map(|r| {
                    dominant_repo_color(
                        r.google_tokens.total(),
                        r.anthropic_tokens.total(),
                        r.other_tokens.total(),
                        &self.palette,
                    )
                })
                .collect();
            d.provider_rows = rows.clone();
        }

        let paths = self
            .tasks_paths
            .as_ref()
            .cloned()
            .unwrap_or_else(hearth_core::HearthPaths::discover);
        let file_mtime = |path: &Path| {
            std::fs::metadata(path)
                .and_then(|m| m.modified())
                .ok()
                .map(DateTime::<Utc>::from)
        };
        let agy_mtime = file_mtime(&paths.quota_cache_path());
        let claude_mtime = [hearth_core::claude::STATUSLINE_READING_FILE, hearth_core::claude::PLAN_READING_FILE]
            .into_iter()
            .filter_map(|name| file_mtime(&paths.hearth_state_dir.join(name)))
            .max();
        let claude_is_estimated = claude_mtime.is_none()
            || self.snapshot.quota.iter().any(|b| {
                b.provider == Provider::Anthropic
                    && (b.name.contains("Est.")
                        || b.description.as_deref().is_some_and(|d| d.contains("(est.)")))
            });
        let used = crate::theme::shows_used();
        ui.set_text(ids.quota_title, if used { "What is used with each provider" } else { "What is left with each provider" });
        let (freshness_text, freshness_stale) =
            format_quota_freshness(agy_mtime, claude_mtime, claude_is_estimated, now);
        ui.set_text(ids.quota_freshness_label, &freshness_text);
        ui.set_color(
            ids.quota_freshness_label,
            if freshness_stale { self.palette.amber } else { self.palette.muted },
        );
        ui.mark_dirty(ids.chart_tokens_by_repo);
        ui.mark_dirty(ids.chart_sessions_by_provider);
        ui.mark_dirty(ids.quota_gauges_canvas);

        let mut others = self.plans(now);
        others.retain(|pl| !matches!(pl.provider, Provider::Google | Provider::Anthropic));
        others.extend(self.quiet_plans());
        let mut d = self.chart_data.borrow_mut();
        if d.other_plans != others || d.other_plans_used != used {
            build_other_plans(ui, ids.other_plans, &others, &self.palette);
            (d.other_plans, d.other_plans_used) = (others, used);
        }
    }
}

/// One row for each provider besides the two subscriptions: its windows side by side, or why it has none.
fn build_other_plans(ui: &mut Ui, list: Id, plans: &[titlebar::PlanView], p: &Palette) {
    let f = fonts();
    ui.clear(list);
    ui.set_visible(list, !plans.is_empty());
    ui.column(list, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));
    ui.column(list, Style::new().w(Len::Fill(1.0)).h(Len::Px(6.0)));
    for plan in plans {
        let row = ui.row(list, Style::new().w(Len::Fill(1.0)).h(Len::Px(26.0)).gap(8.0).cross(Align::Center));
        ui.set_name(row, &plan.name);
        let prov = plan.provider;
        ui.custom(row, Rc::new(move |c: &mut dyn Canvas, r: Rect| crate::logos::draw_provider_logo(c, r, prov)), Style::new().size(14.0, 14.0));
        ui.text(row, Label::new(&plan.name, f.sans_semi, TEXT_SECONDARY, p.ink).ellipsis(Ellipsis::End), Style::new().w(Len::Px(92.0)));
        if plan.windows.is_empty() {
            let why = other_plan_empty_text(plan.vendor.as_deref());
            ui.text(row, Label::new(why, f.sans, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
        }
        for w in &plan.windows {
            let cell = ui.row(row, Style::new().w(Len::Fill(1.0)).gap(8.0).cross(Align::Center));
            ui.text(cell, Label::new(&w.label, f.sans, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End), Style::new().w(Len::Px(58.0)));
            let frac = if w.waits || w.over { 0.0 } else { crate::theme::plan_share(w.fraction) as f32 };
            let (bar, track) = (crate::theme::quota_tone_color(w.fraction, w.estimate, p), crate::theme::quota_track_color(w.fraction, w.estimate, p));
            ui.custom(cell, Rc::new(move |c: &mut dyn Canvas, r: Rect| crate::theme::draw_gauge(c, r, frac, bar, track)), Style::new().w(Len::Fill(1.0)).h(Len::Px(4.0)));
            let left = if w.over { "Reset since".to_string() } else if w.waits { "Waiting".to_string() } else { crate::theme::plan_words(w.fraction) };
            ui.text(cell, Label::new(&left, f.tab, TEXT_SECONDARY, p.body).align(Align::End), Style::new().w(Len::Px(68.0)));
        }
    }
}

pub(super) fn snapshot_signature(snap: &WorkspaceSnapshot) -> u64 {
    let mut h = DefaultHasher::new();
    snap.all_sessions.len().hash(&mut h);
    snap.claims.len().hash(&mut h);
    snap.overlaps.len().hash(&mut h);
    snap.build_lock.as_ref().map(|l| (&l.repo, l.pid)).hash(&mut h);
    for b in &snap.quota {
        // An estimate's end moves with the clock: no news.
        let ends = b.reset_time.filter(|_| !hearth_core::is_estimated_bucket(b)).map(|t| t.timestamp());
        (b.provider, &b.id, (b.remaining_fraction * 1000.0).round() as i64, ends).hash(&mut h);
    }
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
        sel.work.plan.hash(&mut h);
        sel.pinned.hash(&mut h);
        sel.archived.hash(&mut h);
        sel.notes.hash(&mut h);
        // Opened or closed in another app: the composer says so (`refresh_elsewhere`).
        sel.live.as_ref().map(|l| l.status == hearth_core::model::LiveStatus::Busy).hash(&mut h);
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
    let mut parts = Vec::new();
    if let Some(b5) = find_bucket(buckets, "5h") {
        let pct = (b5.remaining_fraction.clamp(0.0, 1.0) * 100.0).round() as u32;
        parts.push(format!("5h {pct}%"));
    }
    if let Some(bw) = find_bucket(buckets, "weekly") {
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

/// Crisp rectangular stacked token breakdown bar (`in` blue, `out` emerald, `think` violet, `cache` amber).
pub(super) fn draw_token_stacked_bar(c: &mut dyn Canvas, r: Rect, tok: &TokenUsage, p: &Palette) {
    if r.is_empty() {
        return;
    }
    c.fill_rect(r, p.bg);
    let cache = tok.cache_read + tok.cache_creation;
    let total = tok.input + tok.output + tok.thinking + cache;
    let inner = Rect::new(r.x + 1.0, r.y + 1.0, (r.w - 2.0).max(0.0), (r.h - 2.0).max(0.0));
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
        let avail = (inner.w - active.len().saturating_sub(1) as f32).max(1.0);
        let mut x = inner.x;
        for (idx, (val, col)) in active.iter().enumerate() {
            let seg_w = if idx + 1 == active.len() {
                (inner.right() - x).max(0.0)
            } else {
                (avail * (*val as f32 / total as f32)).max(2.0).min((inner.right() - x).max(0.0))
            };
            if seg_w > 0.0 {
                c.fill_rect(Rect::new(x, inner.y, seg_w, inner.h), *col);
                x += seg_w + 1.0;
            }
        }
    }
    c.line(r.x, r.y + 0.5, r.right(), r.y + 0.5, p.line, 1.0);
    c.line(r.x, r.bottom() - 0.5, r.right(), r.bottom() - 0.5, p.line, 1.0);
    c.line(r.x + 0.5, r.y, r.x + 0.5, r.bottom(), p.line, 1.0);
    c.line(r.right() - 0.5, r.y, r.right() - 0.5, r.bottom(), p.line, 1.0);
}

/// Modern vertical bar chart with rounded tops, subtle gridlines, and top sheen strips.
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
    let z = crate::theme::zoom();
    if values.is_empty() || r.w <= 0.0 || r.h <= 46.0 * z {
        return;
    }
    let max = values.iter().copied().fold(f64::MIN, f64::max).max(1e-9);
    let step = chart::nice_step(max / 4.0);
    let ticks = (max / step).ceil().max(1.0) as usize;
    let span = step * ticks as f64;
    let tick_runs: Vec<(f64, hyperpane::text::TextRun)> = (0..=ticks)
        .map(|t| {
            let v = step * t as f64;
            let n = v.max(0.0).round() as u64;
            let raw = axis_label(v);
            let txt = if n >= 1_000_000_000 && raw == format_tokens(n) {
                format_tokens(n)
            } else {
                raw
            };
            (v, text::shape(th.font_numeric, TEXT_HEADER, &txt))
        })
        .collect();
    let max_tick_w = tick_runs.iter().map(|(_, run)| run.width).fold(0.0_f32, f32::max);
    let pad_l = (max_tick_w + 14.0 * z).max(52.0 * z);
    let plot = Rect::new(r.x + pad_l, r.y + 22.0 * z, r.w - pad_l - 6.0 * z, r.h - 46.0 * z);
    if plot.is_empty() {
        return;
    }
    let y_of = |v: f64| plot.bottom() - (v / span) as f32 * plot.h;
    // Preserve Calm Charcoal subtle gridline alpha (th.grid is already alpha 16 in DARK).
    let grid_color = th.grid.alpha(th.grid.a.min(110).max(16));

    for (t, (v, label)) in tick_runs.into_iter().enumerate() {
        let y = y_of(v).round() + 0.5;
        if t > 0 {
            c.line(plot.x, y, plot.right(), y, grid_color, 1.0);
        }
        c.draw_text(&label, plot.x - 8.0 * z - label.width, y + 4.0 * z, th.muted);
    }

    let slot = plot.w / values.len() as f32;
    let bw = (slot * 0.54).min(54.0 * z).max(6.0 * z);
    let rad = (4.0 * z).min(bw * 0.5);
    for (i, &v) in values.iter().enumerate() {
        let x = plot.x + slot * i as f32 + (slot - bw) * 0.5;
        let y = y_of(v.max(0.0));
        let bar_h = (plot.bottom() - y).max(0.0);
        let bar_color = colors.get(i).copied().unwrap_or(th.accent);
        if bar_h > 0.5 {
            c.save();
            c.clip_rect(Rect::new(x - 1.0, r.y, bw + 2.0 * z, plot.bottom() - r.y));
            let bar_r = Rect::new(x, y, bw, bar_h + rad);
            c.fill_round_rect(bar_r, rad, bar_color);
            if bw > 4.0 * z && bar_h > 3.0 * z {
                c.clip_rect(Rect::new(x, y, bw, 2.5 * z));
                c.fill_round_rect(bar_r, rad, Color::WHITE.alpha(35));
            }
            c.restore();
        }
        if let Some(l) = value_labels.get(i) {
            let value = text::shape(th.font_numeric_strong, TEXT_HEADER, l);
            c.draw_text(&value, x + (bw - value.width) * 0.5, (y - 6.0 * z).max(r.y + 11.0 * z), th.ink);
        }
        if let Some(l) = labels.get(i) {
            let label = truncate_to_width(l, th.font, TEXT_SECONDARY, (slot - 4.0 * z).max(20.0 * z));
            c.draw_text(&label, x + (bw - label.width) * 0.5, plot.bottom() + 17.0 * z, th.muted);
        }
    }
    let axis_y = plot.bottom().round() + 0.5;
    c.line(plot.x, axis_y, plot.right(), axis_y, th.axis.alpha(120), 1.0);
}

/// Horizontal all-7-providers activity & token breakdown with official logos and mode pills.
pub(super) fn draw_provider_breakdown(c: &mut dyn Canvas, r: Rect, rows: &[ProviderUsageRow], p: &Palette) {
    let z = crate::theme::zoom();
    let f = fonts();
    if r.is_empty() {
        return;
    }
    if rows.is_empty() {
        c.draw_text(&text::shape(f.sans, TEXT_SECONDARY, "No provider usage yet."), r.x + 4.0 * z, r.y + 22.0 * z, p.muted);
        return;
    }
    let (mut primary, mut idle_api) = (Vec::new(), Vec::new());
    for row in rows {
        match row.provider.is_subscription() || row.sessions > 0 || row.tokens.total() > 0 {
            true => primary.push(row),
            false => idle_api.push(row),
        }
    }
    let footer_h = if !idle_api.is_empty() && r.h >= 62.0 * z { 26.0 * z } else { 0.0 };
    let body_h = (r.h - footer_h).max(0.0);
    let max_tok = primary.iter().map(|row| row.tokens.total()).max().unwrap_or(0).max(1);
    let row_h = (body_h / primary.len().max(1) as f32).min(52.0 * z).max(36.0 * z);

    for (i, row) in primary.iter().enumerate() {
        let y = r.y + i as f32 * row_h;
        if y + 32.0 * z > r.y + body_h + 2.0 * z {
            break;
        }
        let (prov_ink, prov_soft, _) = provider_colors(row.provider, p);
        crate::logos::draw_provider_logo(c, Rect::new(r.x, y + 3.0 * z, 14.0 * z, 14.0 * z), row.provider);

        let name_x = r.x + 20.0 * z;
        let name_run = text::shape(f.sans_med, TEXT_SECONDARY, provider_display_short(row.provider));
        c.draw_text(&name_run, name_x, y + 14.0 * z, p.ink);

        let tag_run = text::shape(f.tab_bold, TEXT_HEADER, display_mode_tag(row.mode_tag));
        let (pill_w, pill_x) = (tag_run.width + 8.0 * z, name_x + name_run.width + 6.0 * z);
        let tok_total = row.tokens.total();
        let tok_run = text::shape(f.tab_bold, TEXT_SECONDARY, &format_tokens(tok_total));
        let tok_x = r.right() - tok_run.width;
        if pill_x + pill_w + 8.0 * z < tok_x {
            c.fill_round_rect(Rect::new(pill_x, y + 3.5 * z, pill_w, 13.0 * z), 3.5 * z, prov_soft);
            c.draw_text(&tag_run, pill_x + 4.0 * z, y + 12.8 * z, prov_ink);
        }

        let (sess_x, sess_avail) = (pill_x + pill_w + 8.0 * z, tok_x - (pill_x + pill_w + 8.0 * z) - 10.0 * z);
        if sess_avail >= 42.0 * z {
            let dot_pad = if row.active > 0 { 9.0 * z } else { 0.0 };
            let noun = if row.sessions == 1 { "session" } else { "sessions" };
            let full_sess = match row.active > 0 {
                true => format!("{} {noun} · {} active", row.sessions, row.active),
                false => format!("{} {noun}", row.sessions),
            };
            let mut sess_run = text::shape(f.tab, TEXT_HEADER, &full_sess);
            if sess_run.width + dot_pad > sess_avail && row.active > 0 {
                sess_run = text::shape(f.tab, TEXT_HEADER, &format!("{} active", row.active));
            }
            if sess_run.width + dot_pad <= sess_avail {
                if row.active > 0 {
                    c.fill_round_rect(Rect::new(sess_x, y + 7.5 * z, 5.0 * z, 5.0 * z), 2.5 * z, p.green);
                }
                c.draw_text(&sess_run, sess_x + dot_pad, y + 13.5 * z, p.muted);
                let split = text::shape(f.tab, TEXT_HEADER, &token_split(&row.tokens));
                if tok_total > 0 && sess_run.width + dot_pad + 16.0 * z + split.width <= sess_avail {
                    c.draw_text(&split, tok_x - 12.0 * z - split.width, y + 13.5 * z, p.muted);
                }
            }
        }
        c.draw_text(&tok_run, tok_x.max(name_x + name_run.width + 6.0 * z), y + 14.0 * z, if tok_total > 0 { p.ink } else { p.muted });

        let track = Rect::new(r.x, y + 21.0 * z, r.w, 9.0 * z);
        let frac = if tok_total > 0 { (tok_total as f32 / max_tok as f32).clamp(0.0, 1.0) } else { 0.0 };
        let fill_w = match (tok_total > 0, row.sessions > 0) {
            (true, _) | (_, true) => (track.w * frac).max(6.0 * z),
            (false, false) => 0.0,
        };
        draw_pill_bar(c, track, fill_w, prov_ink, p);
    }

    if footer_h > 0.0 {
        let div_y = (r.bottom() - footer_h).round() + 0.5;
        c.line(r.x, div_y, r.right(), div_y, p.line, 1.0);
        let total_w: f32 = idle_api
            .iter()
            .map(|row| 14.0 * z + text::shape(f.sans, TEXT_HEADER, &format!("{} · ready", provider_display_short(row.provider))).width + 14.0 * z)
            .sum();
        let use_compact = total_w > r.w + 10.0 * z;
        let (mut x, fy) = (r.x, div_y + 16.5 * z);
        for row in idle_api {
            let label = match use_compact {
                true => provider_display_short(row.provider).to_string(),
                false => format!("{} · ready", provider_display_short(row.provider)),
            };
            let run = text::shape(f.sans, TEXT_HEADER, &label);
            let chip_w = 14.0 * z + run.width;
            if x + chip_w > r.right() + 2.0 * z {
                break;
            }
            crate::logos::draw_provider_logo(c, Rect::new(x, fy - 8.5 * z, 10.0 * z, 10.0 * z), row.provider);
            c.draw_text(&run, x + 14.0 * z, fy, p.muted);
            x += chip_w + 14.0 * z;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_quota_column(
    c: &mut dyn Canvas,
    col: Rect,
    provider: Provider,
    title: &str,
    counting: &[QuotaBucket],
    prov_buckets: &[&QuotaBucket],
    now: DateTime<Utc>,
    p: &Palette,
) {
    let z = crate::theme::zoom();
    let f = fonts();
    if col.is_empty() {
        return;
    }
    let (prov_ink, prov_soft, _) = provider_colors(provider, p);
    crate::logos::draw_provider_logo(c, Rect::new(col.x, col.y + 3.0 * z, 15.0 * z, 15.0 * z), provider);
    let title_run = text::shape(f.sans_semi, TEXT_SECONDARY, title);
    c.draw_text(&title_run, col.x + 21.0 * z, col.y + 14.5 * z, prov_ink);

    if !prov_buckets.is_empty() {
        let summary = summarize_provider_quota(counting, provider);
        let (pill_ink, pill_bg) = match (summary.is_blocked, summary.is_estimate, summary.remaining_fraction) {
            (true, _, _) => (p.red, p.red_bg),
            (false, true, _) => (p.amber, p.amber_bg),
            (false, false, Some(_)) => (prov_ink, prov_soft),
            (false, false, None) => (p.muted, p.idle_bg),
        };
        let pill_text = super::titlebar::plan_label(&summary);
        let pill_run = text::shape(f.tab_bold, TEXT_HEADER, pill_text.as_str());
        let (pill_w, pill_x) = (pill_run.width + 12.0 * z, col.right() - (pill_run.width + 12.0 * z));
        if pill_x > col.x + 21.0 * z + title_run.width + 8.0 * z {
            c.fill_round_rect(Rect::new(pill_x, col.y + 2.0 * z, pill_w, 17.0 * z), 8.5 * z, pill_bg);
            c.draw_text(&pill_run, pill_x + 6.0 * z, col.y + 14.0 * z, pill_ink);
        }
    }

    let (list_y, list_h) = (col.y + 28.0 * z, (col.bottom() - col.y - 28.0 * z).max(0.0));
    if prov_buckets.is_empty() {
        let run = text::shape(f.sans, TEXT_SECONDARY, "No reading yet");
        c.draw_text(&run, col.x + 2.0 * z, list_y + 18.0 * z, p.muted);
        return;
    }

    let live: Vec<&QuotaBucket> = prov_buckets.iter().copied().filter(|b| !hearth_core::reset_passed(b, now)).collect();
    let row_h = (list_h / prov_buckets.len() as f32).min(42.0 * z).max(22.0 * z);
    for (i, b) in prov_buckets.iter().enumerate() {
        let y = list_y + i as f32 * row_h;
        if y + 18.0 * z > col.bottom() + 2.0 * z {
            break;
        }
        let frac = crate::theme::plan_share(b.remaining_fraction) as f32;
        let over = hearth_core::reset_passed(b, now);
        let waits = !over && waits_for_weekly(b, &live);
        let label_run = truncate_to_width(&format_bucket_label(b), f.sans_med, TEXT_SECONDARY, (col.w * 0.56).max(80.0 * z));
        let text_y = if row_h >= 34.0 * z { y + 13.0 * z } else { y + 11.0 * z };
        c.draw_text(&label_run, col.x, text_y, p.ink);

        let avail_right_w = (col.w - label_run.width - 14.0 * z).max(48.0 * z);
        let [full_right, compact_right] = quota_texts(b, waits, now);
        let mut right_run = text::shape(f.tab_med, TEXT_SECONDARY, &full_right);
        if right_run.width > avail_right_w {
            right_run = truncate_to_width(&compact_right, f.tab_med, TEXT_SECONDARY, avail_right_w);
        }
        c.draw_text(&right_run, (col.right() - right_run.width).max(col.x + label_run.width + 10.0 * z), text_y, p.body);

        let (bar_y, bar_h) = if row_h >= 34.0 * z { (y + 19.0 * z, 10.0 * z) } else { (y + 15.0 * z, (row_h - 17.0 * z).clamp(7.0 * z, 10.0 * z)) };
        // The bar is what is left, or what is used if the person wants that. Used up keeps a red tip, so it does not look like a bar still to come. A window that
        // waits has no colour.
        let fill_w = if waits || over { 0.0 } else { (col.w * frac).max(6.0 * z) };
        let color = crate::theme::quota_tone_color(b.remaining_fraction, false, p);
        draw_pill_bar(c, Rect::new(col.x, bar_y, col.w, bar_h), fill_w, color, p);
    }
}

/// 2-column subscription quota dashboard showing ALL non-disabled Google & Claude buckets.
pub(super) fn draw_quota_gauges(
    c: &mut dyn Canvas,
    r: Rect,
    buckets: &[QuotaBucket],
    counting: &[QuotaBucket],
    now: DateTime<Utc>,
    p: &Palette,
) {
    let z = crate::theme::zoom();
    if r.is_empty() {
        return;
    }
    let google: Vec<&QuotaBucket> = buckets.iter().filter(|b| b.provider == Provider::Google && !is_bucket_disabled(b)).collect();
    let claude: Vec<&QuotaBucket> = buckets.iter().filter(|b| b.provider == Provider::Anthropic && !is_bucket_disabled(b)).collect();

    match (google.is_empty(), claude.is_empty()) {
        (true, true) => {
            let run = text::shape(fonts().sans, TEXT_SECONDARY, "No reading yet");
            c.draw_text(&run, r.x + 2.0 * z, r.y + 24.0 * z, p.muted);
        }
        (false, true) => {
            draw_quota_column(c, r, Provider::Google, "Google Antigravity", counting, &google, now, p);
        }
        (true, false) => {
            draw_quota_column(c, r, Provider::Anthropic, "Anthropic Claude", counting, &claude, now, p);
        }
        (false, false) if r.w >= 680.0 * z => {
            let col_w = ((r.w - 26.0 * z) * 0.5).max(1.0);
            let mid_x = (r.x + col_w + 13.0 * z).round() + 0.5;
            c.line(mid_x, r.y + 4.0 * z, mid_x, r.bottom() - 4.0 * z, p.line, 1.0);
            draw_quota_column(c, Rect::new(r.x, r.y, col_w, r.h), Provider::Google, "Google Antigravity", counting, &google, now, p);
            draw_quota_column(c, Rect::new(r.x + col_w + 26.0 * z, r.y, col_w, r.h), Provider::Anthropic, "Anthropic Claude", counting, &claude, now, p);
        }
        (false, false) => {
            let (gw, cw) = (google.len().max(1) as f32 + 0.8, claude.len().max(1) as f32 + 0.8);
            let avail_h = (r.h - 14.0 * z).max(2.0 * z);
            let top_h = avail_h * (gw / (gw + cw));
            let div_y = (r.y + top_h + 7.0 * z).round() + 0.5;
            c.line(r.x, div_y, r.right(), div_y, p.line, 1.0);
            draw_quota_column(c, Rect::new(r.x, r.y, r.w, top_h), Provider::Google, "Google Antigravity", counting, &google, now, p);
            draw_quota_column(c, Rect::new(r.x, r.y + top_h + 14.0 * z, r.w, (avail_h - top_h).max(1.0)), Provider::Anthropic, "Anthropic Claude", counting, &claude, now, p);
        }
    }
}

#[cfg(test)]
mod quota_tests {
    use super::*;
    use crate::theme::{quota_tone_color, DARK};

    #[test]
    fn a_quota_says_what_is_left_and_turns_amber_then_red() {
        let now = Utc::now();
        let bucket = |provider, window: &str, left, note: Option<&str>, hours| QuotaBucket {
            provider,
            group: "Plan".into(),
            id: window.into(),
            name: window.into(),
            window: window.into(),
            remaining_fraction: left,
            reset_time: Some(now + chrono::Duration::hours(hours)),
            description: note.map(str::to_string),
        };
        let weekly = bucket(Provider::Anthropic, "weekly", 0.08, Some("92% used, reported by hub"), 5);
        assert!(quota_texts(&weekly, false, now)[0].starts_with("8% left \u{b7} reported by hub \u{b7} resets in "));
        let old = bucket(Provider::Anthropic, "5h", 0.98, None, -1);
        assert_eq!(quota_texts(&old, false, now)[0], "Reset since the last reading");

        let spent = bucket(Provider::Google, "weekly", 0.0, Some("You have hit your weekly limit."), 5);
        let five = bucket(Provider::Google, "5h", 1.0, None, 5);
        assert!(quota_texts(&spent, false, now)[0].starts_with("Used up \u{b7} resets in "));
        assert!(waits_for_weekly(&five, std::slice::from_ref(&spent)), "100% that can't be used");
        assert!(!waits_for_weekly(&five, &[weekly]), "another plan's week");

        let p = DARK;
        for (left, color) in [(1.0, p.green), (0.51, p.green), (0.45, p.amber), (0.2, p.amber), (0.1, p.red), (0.0, p.red)] {
            assert_eq!(quota_tone_color(left, false, &p), color, "{left}");
        }
    }

    #[test]
    fn empty_plans_show_plain_no_reading_without_box_and_active_plan_uses_full_width() {
        assert_eq!(other_plan_empty_text(None), "No reading yet");
        assert_eq!(other_plan_empty_text(Some("")), "No reading yet");
        assert_eq!(other_plan_empty_text(Some("   ")), "No reading yet");
        assert_eq!(other_plan_empty_text(Some("No limit, $3.20 this month")), "No limit, $3.20 this month");

        assert_eq!(display_mode_tag("SUB"), "Plan");
        assert_eq!(display_mode_tag("CLI"), "CLI");
        assert_eq!(display_mode_tag("API"), "API");

        let now = Utc::now();
        let (p, bg) = (DARK, DARK.surface);
        let bucket = |provider, id: &str, window: &str, frac: f64| QuotaBucket {
            provider,
            group: "Plan".into(),
            id: id.into(),
            name: format!("{window} limit"),
            window: window.into(),
            remaining_fraction: frac,
            reset_time: Some(now + chrono::Duration::hours(2)),
            description: None,
        };
        let count_non_bg = |buckets: Vec<QuotaBucket>, x0: u32, y0: u32, x1: u32, y1: u32| -> usize {
            let mut th = theme_for(&p);
            th.bg = bg;
            let mut ui = Ui::new(th);
            ui.custom(
                ui.root,
                Rc::new(move |c, r| draw_quota_gauges(c, r, &buckets, &buckets, now, &p)),
                Style::new().size(900.0, 210.0),
            );
            let (_ms, pm) = hyperpane::skia::render_offscreen(&mut ui, 900, 210, 1.0);
            let (pw, data) = (pm.width(), pm.data());
            (y0..y1)
                .flat_map(|y| (x0..x1).map(move |x| ((y * pw + x) * 4) as usize))
                .filter(|&i| data[i] != bg.r || data[i + 1] != bg.g || data[i + 2] != bg.b)
                .count()
        };

        assert!(count_non_bg(vec![], 0, 0, 250, 50) > 0, "empty state renders message");
        assert_eq!(count_non_bg(vec![], 450, 0, 900, 210), 0, "no second column or empty pill");
        assert_eq!(count_non_bg(vec![], 0, 60, 900, 210), 0, "no empty bar area");

        for prov in [Provider::Google, Provider::Anthropic] {
            let one = vec![
                bucket(prov, "a", "5h", 0.8),
                bucket(prov, "b", "weekly", 0.6),
            ];
            assert!(count_non_bg(one.clone(), 0, 0, 440, 210) > 500, "{prov:?} left half");
            assert!(count_non_bg(one, 500, 0, 900, 210) > 100, "{prov:?} uses full width");
        }

        let empty_col_right = {
            let mut th = theme_for(&p);
            th.bg = bg;
            let mut ui = Ui::new(th);
            ui.custom(
                ui.root,
                Rc::new(move |c, r| {
                    draw_quota_column(c, r, Provider::Google, "Google Antigravity", &[], &[], now, &p)
                }),
                Style::new().size(900.0, 210.0),
            );
            let (_ms, pm) = hyperpane::skia::render_offscreen(&mut ui, 900, 210, 1.0);
            let (pw, data) = (pm.width(), pm.data());
            (0..210u32)
                .flat_map(|y| (450..900u32).map(move |x| ((y * pw + x) * 4) as usize))
                .filter(|&i| data[i] != bg.r || data[i + 1] != bg.g || data[i + 2] != bg.b)
                .count()
        };
        assert_eq!(empty_col_right, 0, "empty column draws no '--' pill");
    }
}
