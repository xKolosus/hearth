//! The Team block of the lead's conversation: the lead's subagents and the sessions it handed work to, on any
//! provider, as a tree. The rows come from `hearth_core::delegation::lead_tree`; `team_tree` decides what is shown.

use crate::theme::{TEXT_UI, TEXT_SECONDARY};
use super::team_icons::{draw_chevron, draw_gauge, draw_handed_off, draw_status_icon};
use super::team_inspector::team_quota;
use super::team_tree::{
    active_descendant_count, active_team_items, compact_ago, finished_label, guides, tokens_cell, FinishedItem, Item,
    RowItem, RowStatus, Seg, TeamCtx,
};
use super::{
    draw_provider_logo, format_tokens, ghost_btn, text, truncate_clean, Align, Canvas, Color, DateTime, Ellipsis, Id,
    Ids, Label, Len, Palette, QuotaBucket, Rc, Rect, SessionRecord, Style, TeamClick, Ui, Utc, RADII,
};
use hearth_core::delegation::{LeadTree, Via};
use hearth_core::serve::StatusView;
use std::collections::HashSet;

/// Rows shown before the footer offers the rest.
const MAX_INLINE_ROWS: usize = 12;
const HEADER_H: f32 = 36.0;
const ROW_H: f32 = 44.0;
const SMALL_ROW_H: f32 = 32.0;
const FOOTER_H: f32 = 28.0;
const INDENT_PER_DEPTH: f32 = 24.0;
const INDENT_BASE: f32 = 10.0;
/// Room for "Antigravity · Claude Opus 5.5" at the secondary size; longer routes end in "…".
const MODEL_W: f32 = 176.0;
const TOKENS_W: f32 = 46.0;
const AGO_W: f32 = 52.0;
const RIGHT_GAP: f32 = 16.0;
const STATUS_W: f32 = 26.0;
/// What the title's width estimate leaves unused, for a scrollbar or rounding.
const BODY_SLACK: f32 = 16.0;
const LOGO_W: f32 = 28.0;

/// Returns whether the Team block should render expanded: open when something is working, unless overridden.
pub(super) fn effective_subagents_expanded(active: usize, expanded_override: Option<bool>) -> bool {
    expanded_override.unwrap_or(active > 0)
}

/// Returns `(shown, hidden)` row counts for the block.
pub(super) fn shown_subagents_count(total: usize, show_all: bool) -> (usize, usize) {
    if show_all || total <= MAX_INLINE_ROWS {
        (total, 0)
    } else {
        (MAX_INLINE_ROWS, total - MAX_INLINE_ROWS)
    }
}

/// Strips internal handback tool noise from subagent preview text so rows stay concise.
pub(super) fn clean_subagent_preview(last_message: &str) -> String {
    let trimmed = last_message.trim();
    if trimmed == "Tool: SubagentHandback" || trimmed.starts_with("Tool: SubagentHandback") {
        String::new()
    } else {
        truncate_clean(&crate::markdown::one_line(trimmed), 68)
    }
}

/// What the Team block needs besides the tree.
pub(super) struct TeamParams<'a> {
    pub tree: &'a LeadTree<'a>,
    pub anvil: Option<&'a StatusView>,
    pub quota: &'a [QuotaBucket],
    pub folded: &'a HashSet<String>,
    pub finished_open: &'a HashSet<String>,
    pub feed_w: f32,
    pub expanded_override: Option<bool>,
    pub show_all: bool,
    /// Hearth's run ledger: names the model of a run whose transcript does not (yet).
    pub ledger: &'a [hearth_core::LedgerRun],
}

/// A row's route: the provider and the model it runs, "Antigravity · Claude Opus 5.5"; just the provider when no
/// model is known.
pub(super) fn route_label(s: &SessionRecord, ledger: &[hearth_core::LedgerRun]) -> String {
    let provider = super::provider_display_name(s.provider);
    let is_model = |m: &str| {
        let m = m.trim();
        !m.is_empty()
            && !m.eq_ignore_ascii_case("unknown")
            && !m.eq_ignore_ascii_case("antigravity")
            && !m.eq_ignore_ascii_case(provider)
    };
    let model = if is_model(&s.model) {
        Some(hearth_core::normalize_model_name(&s.model))
    } else {
        ledger
            .iter()
            .filter(|r| r.session_id == s.id && is_model(&r.model))
            .max_by_key(|r| r.timestamp)
            .map(|r| hearth_core::normalize_model_name(&r.model))
    };
    match model {
        // Claude running Claude says it once; Antigravity running Claude keeps both.
        Some(m) if m.to_lowercase().starts_with(&provider.to_lowercase()) => m,
        Some(m) => format!("{provider} · {m}"),
        None => provider.to_string(),
    }
}

/// Draws the Team block into `ids.insp_messages_list`. Returns the clickable header (folds the whole block), or
/// `None` when the lead has no live or attention-needed agents under it.
pub(super) fn render_team(
    ui: &mut Ui,
    ids: &mut Ids,
    p: &Palette,
    f: &crate::theme::Fonts,
    now: DateTime<Utc>,
    t: &TeamParams<'_>,
) -> Option<Id> {
    let ctx = TeamCtx { now, anvil: t.anvil, folded: t.folded, finished_open: t.finished_open };
    let mut items = active_team_items(t.tree, &ctx);
    if items.is_empty() {
        return None;
    }
    let live_count = active_descendant_count(t.tree, t.anvil);
    let needs = t.tree.rows.iter().skip(1).filter(|r| !r.session.pending_questions.is_empty()).count();
    let expanded = effective_subagents_expanded(live_count, t.expanded_override);
    let card = ui.column(
        ids.insp_messages_list,
        Style::new().w(Len::Fill(1.0)).radius(RADII.card).fill(p.surface).border(1.0, p.line).pad(6.0, 6.0, 6.0, 6.0),
    );
    ui.set_name(card, "Team panel");
    let header = render_header(ui, card, p, f, t, expanded, live_count, needs);
    if !expanded {
        return Some(header);
    }

    let (shown, hidden) = shown_subagents_count(items.len(), t.show_all);
    items.truncate(shown);
    let lines = guides(&items);
    let card_w = (t.feed_w - 14.0).max(300.0);
    for (item, segs) in items.iter().zip(&lines) {
        match item {
            Item::Row(r) => render_row(ui, ids, card, p, f, now, card_w, r, segs, &route_label(r.session, t.ledger)),
            Item::Finished(fin) => render_finished(ui, ids, card, p, f, now, card_w, fin, segs),
            Item::Deeper(n) => render_deeper(ui, card, p, f, *n, segs),
        }
    }
    if hidden > 0 || t.show_all && shown > MAX_INLINE_ROWS {
        let label = if t.show_all {
            "Show fewer".to_string()
        } else {
            format!("+{hidden} more · Show all")
        };
        let btn = ui.button(
            card,
            ghost_btn(&label, f.sans_med, TEXT_SECONDARY, p.body, p),
            Style::new().w(Len::Fill(1.0)).h(Len::Px(FOOTER_H)).radius(RADII.control).fill(p.bg).border(1.0, p.line),
        );
        ui.set_name(btn, &label);
        ids.btn_subagents_show_all = Some(btn);
    }
    Some(header)
}

#[allow(clippy::too_many_arguments)]
fn render_header(
    ui: &mut Ui,
    card: Id,
    p: &Palette,
    f: &crate::theme::Fonts,
    t: &TeamParams<'_>,
    expanded: bool,
    live_count: usize,
    needs: usize,
) -> Id {
    let hdr = ui.row(card, Style::new().w(Len::Fill(1.0)).h(Len::Px(HEADER_H)).pad(10.0, 0.0, 10.0, 0.0).cross(Align::Center).gap(10.0).clickable());
    ui.set_name(hdr, if expanded { "Collapse team" } else { "Expand team" });
    let ink = p.muted;
    ui.custom(hdr, Rc::new(move |c: &mut dyn Canvas, r: Rect| draw_chevron(c, r, expanded, ink)), Style::new().size(14.0, 14.0));
    ui.text(hdr, Label::new("Team", f.sans_semi, TEXT_UI, p.ink), Style::new());
    let sub = if needs > 0 {
        format!("{live_count} active · {needs} needs you")
    } else {
        format!("{live_count} active")
    };
    ui.text(hdr, Label::new(&sub, f.sans, TEXT_SECONDARY, p.muted), Style::new());
    ui.column(hdr, Style::new().w(Len::Fill(1.0)));
    let stats = ui.row(hdr, Style::new().cross(Align::Center).gap(14.0));
    for tot in &t.tree.totals {
        let stat = ui.row(stats, Style::new().cross(Align::Center).gap(6.0));
        let prov = tot.provider;
        ui.custom(stat, Rc::new(move |c: &mut dyn Canvas, r: Rect| draw_provider_logo(c, r, prov)), Style::new().size(15.0, 15.0));
        ui.text(stat, Label::new(&tot.agents.to_string(), f.tab_bold, TEXT_SECONDARY, p.ink), Style::new());
        ui.text(stat, Label::new(&format_tokens(tot.tokens), f.tab, TEXT_SECONDARY, p.muted), Style::new());
        match team_quota(t.quota, prov) {
            Some(q) => {
                let (frac, fill, track) = (q.fraction, q.ink(p), p.surface_alt);
                let g = ui.custom(stat, Rc::new(move |c: &mut dyn Canvas, r: Rect| draw_gauge(c, r, frac, fill, track)), Style::new().size(34.0, 4.0));
                ui.set_name(g, &format!("{} quota {}", prov.short_tag(), q.label));
            }
            None => {
                ui.text(stat, Label::new(super::team_inspector::no_number(prov), f.sans, TEXT_SECONDARY, p.muted), Style::new());
            }
        }
    }
    hdr
}

fn guide_canvas(ui: &mut Ui, row: Id, p: &Palette, segs: &[Seg], h: f32) {
    let width = INDENT_PER_DEPTH * segs.len() as f32 + INDENT_BASE;
    let (segs, ink) = (segs.to_vec(), p.hairline_strong);
    ui.custom(
        row,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| draw_guides(c, r, &segs, ink)),
        Style::new().size(width, h),
    );
}

/// The vertical and elbow lines of one row; level `k` (1-based) sits `24 * (k - 1) + 20` px from the left.
fn draw_guides(c: &mut dyn Canvas, r: Rect, segs: &[Seg], ink: Color) {
    let mid = (r.y + r.h * 0.5).floor();
    for (i, seg) in segs.iter().enumerate() {
        let x = (r.x + INDENT_PER_DEPTH * i as f32 + 20.0).floor();
        match seg {
            Seg::Empty => {}
            Seg::Through => c.fill_rect(Rect::new(x, r.y, 1.0, r.h), ink),
            Seg::Tee | Seg::Corner => {
                let bottom = if *seg == Seg::Tee { r.y + r.h } else { mid + 1.0 };
                c.fill_rect(Rect::new(x, r.y, 1.0, bottom - r.y), ink);
                c.fill_rect(Rect::new(x, mid, 12.0, 1.0), ink);
            }
        }
    }
}

fn fixed_text(ui: &mut Ui, parent: Id, label: Label, w: f32) {
    ui.text(parent, label.align(Align::End).ellipsis(Ellipsis::End), Style::new().w(Len::Px(w)));
}

fn right_metrics(card_w: f32) -> (f32, f32, f32, f32, f32) {
    if card_w < 460.0 {
        // A narrow feed (1020 px with the Inspector open): the model keeps room for "Claude Opus 5.5".
        let right_w = (card_w * 0.46).clamp(150.0, 230.0);
        let gap = 6.0;
        let tokens_w = 44.0;
        let ago_w = 34.0;
        let model_w = (right_w - gap * 3.0 - tokens_w - ago_w).max(30.0);
        (right_w, gap, model_w, tokens_w, ago_w)
    } else {
        (RIGHT_GAP * 3.0 + MODEL_W + TOKENS_W + AGO_W, RIGHT_GAP, MODEL_W, TOKENS_W, AGO_W)
    }
}

fn right_cells(ui: &mut Ui, row: Id, p: &Palette, f: &crate::theme::Fonts, card_w: f32, model: &str, tokens: &str, ago: &str) {
    let (_, gap, model_w, tokens_w, ago_w) = right_metrics(card_w);
    let right = ui.row(row, Style::new().cross(Align::Center).gap(gap).pad(gap, 0.0, 0.0, 0.0));
    fixed_text(ui, right, Label::new(model, f.sans, TEXT_SECONDARY, p.muted), model_w);
    fixed_text(ui, right, Label::new(tokens, f.tab, TEXT_SECONDARY, p.muted), tokens_w);
    fixed_text(ui, right, Label::new(ago, f.sans, TEXT_SECONDARY, p.muted.alpha(160)), ago_w);
}

#[allow(clippy::too_many_arguments)]
fn render_row(
    ui: &mut Ui,
    ids: &mut Ids,
    card: Id,
    p: &Palette,
    f: &crate::theme::Fonts,
    now: DateTime<Utc>,
    card_w: f32,
    r: &RowItem<'_>,
    segs: &[Seg],
    route: &str,
) {
    let s = r.session;
    let title = row_title(s);
    let row = ui.row(card, Style::new().w(Len::Fill(1.0)).h(Len::Px(ROW_H)).pad(0.0, 0.0, 10.0, 0.0).radius(8.0).cross(Align::Center).clickable());
    ui.set_name(row, &format!("Team row {title}"));
    ids.subagent_open_buttons.push((row, s.id.clone()));
    ids.set_context_target(
        row,
        super::ContextMenuTarget::TeamRow {
            session_id: s.id.clone(),
            parent_id: s.parent_session_id.clone(),
            has_children: r.kids > 0,
            is_folded: r.folded,
            is_running: matches!(r.status, RowStatus::Running),
            last_output: s.last_message.clone(),
        },
    );
    guide_canvas(ui, row, p, segs, ROW_H);

    let status = r.status;
    let pal = *p;
    let icon = ui.custom(row, Rc::new(move |c: &mut dyn Canvas, rc: Rect| draw_status_icon(c, Rect::new(rc.x, rc.y, 18.0 * crate::theme::zoom(), rc.h), status, &pal)), Style::new().size(STATUS_W, 18.0));
    ui.set_name(icon, &format!("Status {status:?}"));
    let prov = s.provider;
    let logo = ui.custom(row, Rc::new(move |c: &mut dyn Canvas, rc: Rect| draw_provider_logo(c, Rect::new(rc.x, rc.y, 18.0 * crate::theme::zoom(), rc.h), prov)), Style::new().size(LOGO_W, 18.0));
    ui.set_name(logo, &format!("{} agent logo", prov.short_tag()));

    let (right_w, _, _, _, _) = right_metrics(card_w);
    // The body takes what the fixed cells leave, so the row ends at the card's edge whatever the feed's real
    // width (its scrollbar, the zoom); the estimate only sizes the title inside it, with room to spare.
    let indent = INDENT_PER_DEPTH * segs.len() as f32 + INDENT_BASE;
    let body_w = (card_w - indent - STATUS_W - LOGO_W - right_w - 10.0 - BODY_SLACK).max(40.0);
    let body = ui.column(row, Style::new().w(Len::Fill(1.0)).gap(1.0));
    render_title_line(ui, ids, body, p, f, r, &title, body_w);
    let ink = if r.status == RowStatus::Needs { p.red } else { p.muted };
    ui.text(body, Label::new(&r.activity, f.sans, TEXT_SECONDARY, ink).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));

    right_cells(ui, row, p, f, card_w, route, &tokens_cell(s.tokens.total()), &compact_ago(s.updated_at, now));
}

#[allow(clippy::too_many_arguments)]
fn render_title_line(ui: &mut Ui, ids: &mut Ids, body: Id, p: &Palette, f: &crate::theme::Fonts, r: &RowItem<'_>, title: &str, body_w: f32) {
    let line = ui.row(body, Style::new().w(Len::Fill(1.0)).h(Len::Px(20.0)).cross(Align::Center).gap(6.0));
    let extras = if r.via == Via::Delegated { 19.0 } else { 0.0 } + if r.kids > 0 { 44.0 } else { 0.0 };
    let natural = crate::theme::unzoom(text::shape(f.sans_semi, TEXT_UI, title).width) + 2.0;
    let ink = if r.status == RowStatus::Done { p.body } else { p.ink };
    ui.text(line, Label::new(title, f.sans_semi, TEXT_UI, ink).ellipsis(Ellipsis::End), Style::new().w(Len::Px(natural.min((body_w - extras).max(40.0)))));
    if r.via == Via::Delegated {
        let dim = p.muted.alpha(170);
        let g = ui.custom(line, Rc::new(move |c: &mut dyn Canvas, rc: Rect| draw_handed_off(c, rc, dim)), Style::new().size(13.0, 13.0));
        ui.set_name(g, "Handed off from another session");
    }
    if r.kids > 0 {
        let (folded, muted) = (r.folded, p.muted);
        let chip = ui.row(line, Style::new().h(Len::Px(18.0)).pad(4.0, 0.0, 7.0, 0.0).radius(8.0).fill(p.surface_alt).cross(Align::Center).gap(2.0).clickable());
        ui.custom(chip, Rc::new(move |c: &mut dyn Canvas, rc: Rect| draw_chevron(c, rc, !folded, muted)), Style::new().size(9.0, 9.0));
        ui.text(chip, Label::new(&r.kids.to_string(), f.sans_med, TEXT_SECONDARY, p.muted), Style::new());
        ui.set_name(chip, &format!("{} {} under {title}", if folded { "Unfold" } else { "Fold" }, r.kids));
        ids.team_clicks.push((chip, TeamClick::Fold(r.session.id.clone())));
    }
}

pub(super) fn row_title(s: &SessionRecord) -> String {
    if let Some(title) = s.custom_title.as_deref() {
        let cleaned = collapse_one_line(title);
        if !cleaned.is_empty() {
            return cleaned;
        }
    }
    if let Some(name) = s.live.as_ref().and_then(|l| l.name.as_deref()) {
        let cleaned = collapse_one_line(name);
        if !cleaned.is_empty() {
            return cleaned;
        }
    }
    let cleaned = strip_sub_and_noise(&s.title);
    let first_line = cleaned.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or("");
    let sentence = collapse_one_line(first_sentence(first_line));
    hearth_core::clean_session_title(&sentence)
}

fn collapse_one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn strip_sub_and_noise(raw: &str) -> &str {
    let is_xml_tag = |inner: &str| {
        !inner.is_empty()
            && inner
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ':' | '/'))
    };
    const SLASH_PREFIXES: &[&str] = &["/plan ", "/goal ", "/boost ", "/grill-me ", "/teamwork "];
    let mut s = raw.trim();
    loop {
        if s.starts_with("<task-notification>") {
            return "";
        }
        if let Some(rest) = s.strip_prefix("[sub] ").or_else(|| s.strip_prefix("[sub]")) {
            s = rest.trim_start();
            continue;
        }
        if let Some(rest) = s.strip_prefix('<') {
            if let Some(end) = rest.find('>') {
                if is_xml_tag(&rest[..end]) {
                    s = rest[end + 1..].trim_start();
                    continue;
                }
            }
        }
        if let Some(prefix) = SLASH_PREFIXES
            .iter()
            .copied()
            .find(|&p| s.get(..p.len()).is_some_and(|head| head.eq_ignore_ascii_case(p)))
        {
            s = s[prefix.len()..].trim_start();
            continue;
        }
        break;
    }
    while let Some(head) = s.strip_suffix('>') {
        if let Some(start) = head.rfind('<') {
            if head[start + 1..].starts_with('/') && is_xml_tag(&head[start + 1..]) {
                s = head[..start].trim_end();
                continue;
            }
        }
        break;
    }
    s
}

fn first_sentence(text: &str) -> &str {
    let mut chars = text.char_indices().peekable();
    while let Some((idx, ch)) = chars.next() {
        if matches!(ch, '.' | '!' | '?') {
            match chars.peek() {
                None => return &text[..=idx],
                Some(&(_, next)) if next.is_whitespace() => return &text[..=idx],
                _ => {}
            }
        }
    }
    text
}

#[allow(clippy::too_many_arguments)]
fn render_finished(ui: &mut Ui, ids: &mut Ids, card: Id, p: &Palette, f: &crate::theme::Fonts, now: DateTime<Utc>, card_w: f32, fin: &FinishedItem, segs: &[Seg]) {
    let row = ui.row(card, Style::new().w(Len::Fill(1.0)).h(Len::Px(ROW_H)).pad(0.0, 0.0, 10.0, 0.0).radius(8.0).cross(Align::Center).clickable());
    let label = finished_label(fin);
    ui.set_name(row, &format!("Team fold {label}"));
    ids.team_clicks.push((row, TeamClick::Finished(fin.parent.clone())));
    guide_canvas(ui, row, p, segs, ROW_H);
    let (open, ink) = (fin.open, p.muted);
    ui.custom(row, Rc::new(move |c: &mut dyn Canvas, rc: Rect| draw_chevron(c, Rect::new(rc.x, rc.y, 18.0 * crate::theme::zoom(), rc.h), open, ink)), Style::new().size(STATUS_W + LOGO_W, 18.0));
    ui.text(row, Label::new(&label, f.sans, TEXT_UI, p.muted).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
    right_cells(ui, row, p, f, card_w, "", &tokens_cell(fin.tokens), &compact_ago(fin.newest, now));
}

fn render_deeper(ui: &mut Ui, card: Id, p: &Palette, f: &crate::theme::Fonts, n: usize, segs: &[Seg]) {
    let row = ui.row(card, Style::new().w(Len::Fill(1.0)).h(Len::Px(SMALL_ROW_H)).cross(Align::Center));
    ui.set_name(row, &format!("{n} deeper"));
    guide_canvas(ui, row, p, segs, SMALL_ROW_H);
    ui.text(row, Label::new(&format!("+{n} deeper · open a child to see its team"), f.sans, TEXT_SECONDARY, p.muted), Style::new().pad(STATUS_W + LOGO_W - 8.0, 0.0, 0.0, 0.0));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effective_subagents_expanded_auto_collapses_when_idle() {
        assert!(!effective_subagents_expanded(0, None));
        assert!(effective_subagents_expanded(1, None));
        assert!(effective_subagents_expanded(3, None));
        assert!(effective_subagents_expanded(0, Some(true)));
        assert!(!effective_subagents_expanded(0, Some(false)));
        assert!(effective_subagents_expanded(2, Some(true)));
        assert!(!effective_subagents_expanded(2, Some(false)));
    }

    #[test]
    fn clean_subagent_preview_strips_handback_noise() {
        assert_eq!(clean_subagent_preview("Tool: SubagentHandback"), "");
        assert_eq!(clean_subagent_preview("  Tool: SubagentHandback  "), "");
        assert_eq!(clean_subagent_preview("Tool: SubagentHandback\nextra"), "");
        assert_eq!(clean_subagent_preview("Tool: SubagentHandback: completed"), "");
        assert_eq!(clean_subagent_preview("Found 3 matching files"), "Found 3 matching files");
    }

    #[test]
    fn shown_subagents_count_respects_show_all_and_cap() {
        assert_eq!(shown_subagents_count(0, false), (0, 0));
        assert_eq!(shown_subagents_count(5, false), (5, 0));
        assert_eq!(shown_subagents_count(12, false), (12, 0));
        assert_eq!(shown_subagents_count(15, false), (12, 3));
        assert_eq!(shown_subagents_count(15, true), (15, 0));
        assert_eq!(shown_subagents_count(30, false), (12, 18));
    }

    fn helper_session(title: &str) -> SessionRecord {
        let mut s = crate::ui::tests_fixtures::make_session(
            "sub-1",
            hearth_core::Provider::Anthropic,
            "hearth",
            "Helium",
            title,
            "working",
            hearth_core::SessionStatus::Idle,
            5,
        );
        s.is_subagent = true;
        s
    }

    #[test]
    fn row_title_prefers_custom_title_then_live_name() {
        let mut s = helper_session("Long prompt. Second sentence.");
        s.custom_title = Some("  Short\n  helper  ".into());
        s.live = Some(hearth_core::LiveState {
            status: hearth_core::LiveStatus::Busy,
            since: None,
            name: Some("Live name".into()),
            asks: false,
        });
        assert_eq!(row_title(&s), "Short helper");

        s.custom_title = Some("   ".into());
        s.live = Some(hearth_core::LiveState {
            status: hearth_core::LiveStatus::Busy,
            since: None,
            name: Some("  Live\n  worker  ".into()),
            asks: false,
        });
        assert_eq!(row_title(&s), "Live worker");

        s.live = Some(hearth_core::LiveState {
            status: hearth_core::LiveStatus::Busy,
            since: None,
            name: Some("   ".into()),
            asks: false,
        });
        assert_eq!(row_title(&s), "Long prompt.");
    }

    #[test]
    fn row_title_strips_sub_prefix_xml_and_slash_noise() {
        assert_eq!(row_title(&helper_session("[sub] Fix alignment. Ignore later.")), "Fix alignment.");
        assert_eq!(row_title(&helper_session("[sub]Fix alignment")), "Fix alignment");
        assert_eq!(row_title(&helper_session("<tag>[sub] /plan Inspect chat.rs.\nDetails</tag>")), "Inspect chat.rs.");
        assert_eq!(row_title(&helper_session("[sub] <task-notification>ignored</task-notification>")), "Untitled session");
        assert_eq!(row_title(&helper_session("[sub]   ")), "Untitled session");
    }

    #[test]
    fn row_title_takes_first_non_empty_line_and_first_sentence() {
        assert_eq!(row_title(&helper_session("\n\n  First line. Second sentence.\nThird line.")), "First line.");
        assert_eq!(row_title(&helper_session("First line\nSecond line. Third.")), "First line");
        assert_eq!(row_title(&helper_session("Line one\r\nLine two")), "Line one");
        assert_eq!(row_title(&helper_session("Check this! Then stop.")), "Check this!");
        assert_eq!(row_title(&helper_session("Is it ready? Report back.")), "Is it ready?");
        assert_eq!(row_title(&helper_session("Single line without punctuation")), "Single line without punctuation");
    }

    #[test]
    fn row_title_keeps_dotted_filenames_intact() {
        assert_eq!(row_title(&helper_session("[sub] Fix layout in chat.rs. Add tests in tests_team.rs.")), "Fix layout in chat.rs.");
        assert_eq!(row_title(&helper_session("Update v1.2.3 parser in crates/foo/bar.rs")), "Update v1.2.3 parser in crates/foo/bar.rs");
        assert_eq!(row_title(&helper_session("Inspect mod.rs! Then verify.")), "Inspect mod.rs!");
    }
}
