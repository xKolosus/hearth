//! Inline cross-provider subagent orchestration cards for parent conversations.
//! Shows same-provider (Google→Google, Anthropic→Anthropic) and cross-provider
//! (Google↔Anthropic) child sessions directly inside the parent feed.

use super::{
    draw_provider_logo, format_ago, format_tokens, ghost_btn, provider_colors, truncate_clean,
    Align, Canvas, Color, DateTime, Ellipsis, Id, Ids, Label, Len, Palette, Rc, Rect,
    SessionRecord, SessionStatus, Style, Ui, Utc, RADII,
};
#[cfg(test)]
use super::Provider;

const MAX_INLINE_SUBAGENTS: usize = 8;
const CONTAINER_PAD_Y: f32 = 10.0;
const CONTAINER_GAP: f32 = 6.0;
const CONTAINER_COLLAPSED_H: f32 = 32.0;
const HEADER_HEIGHT: f32 = 20.0;
const ROW_HEIGHT: f32 = 46.0;
const FOOTER_HEIGHT: f32 = 28.0;

/// Returns whether the inline subagents panel should render expanded.
/// Auto-collapses when `active == 0` and no explicit override has been set.
pub(super) fn effective_subagents_expanded(active: usize, expanded_override: Option<bool>) -> bool {
    expanded_override.unwrap_or(active > 0)
}

/// Returns `(shown, hidden)` subagent counts for the inline orchestration panel.
pub(super) fn shown_subagents_count(total: usize, show_all: bool) -> (usize, usize) {
    if show_all || total <= MAX_INLINE_SUBAGENTS {
        (total, 0)
    } else {
        (MAX_INLINE_SUBAGENTS, total - MAX_INLINE_SUBAGENTS)
    }
}

/// Strips internal handback tool noise from subagent preview text so rows stay concise.
pub(super) fn clean_subagent_preview(last_message: &str) -> String {
    let trimmed = last_message.trim();
    if trimmed == "Tool: SubagentHandback" || trimmed.starts_with("Tool: SubagentHandback") {
        String::new()
    } else {
        truncate_clean(trimmed, 68)
    }
}

/// Returns all child subagent sessions belonging to `parent_id`, regardless of provider.
/// Active sessions appear first, ordered newest `updated_at` first.
pub(super) fn child_subagents<'a>(
    all_sessions: &'a [SessionRecord],
    parent_id: &str,
) -> Vec<&'a SessionRecord> {
    let mut children: Vec<&'a SessionRecord> = all_sessions
        .iter()
        .filter(|s| s.id != parent_id && s.parent_session_id.as_deref() == Some(parent_id))
        .collect();
    children.sort_by(|a, b| {
        b.status
            .is_active()
            .cmp(&a.status.is_active())
            .then_with(|| b.updated_at.cmp(&a.updated_at))
    });
    children
}

fn status_dot_color(status: &SessionStatus, p: &Palette) -> Color {
    match status {
        SessionStatus::Answering => p.green,
        SessionStatus::ToolUse(_) => p.amber,
        SessionStatus::Waiting => p.ember_bright,
        SessionStatus::Error(_) => p.red,
        SessionStatus::Idle => p.muted.alpha(110),
    }
}

fn row_tint(status: &SessionStatus, p: &Palette) -> (Color, Color) {
    match status {
        SessionStatus::Answering => (p.green_bg, p.green.alpha(55)),
        SessionStatus::ToolUse(_) => (p.amber_bg, p.amber.alpha(55)),
        SessionStatus::Waiting => (p.ember_soft, p.ember_bright.alpha(75)),
        SessionStatus::Error(_) => (p.red_bg, p.red.alpha(65)),
        SessionStatus::Idle => (p.bg, p.line),
    }
}

/// Renders a sleek rounded orchestration container listing up to 8 child subagents
/// (or all when `show_all` is true) inside `ids.insp_messages_list`. Auto-collapses to a
/// compact 32px clickable header when no subagents are active (unless overridden).
/// Returns the clickable toggle header ID.
pub(super) fn render_subagent_cards(
    ui: &mut Ui,
    ids: &mut Ids,
    p: &Palette,
    f: &crate::theme::Fonts,
    now: DateTime<Utc>,
    children: &[&SessionRecord],
    expanded_override: Option<bool>,
    show_all: bool,
) -> Option<Id> {
    if children.is_empty() {
        return None;
    }

    let total = children.len();
    let active = children.iter().filter(|c| c.status.is_active()).count();
    let expanded = effective_subagents_expanded(active, expanded_override);
    let (shown, hidden) = shown_subagents_count(total, show_all);
    let has_footer = total > MAX_INLINE_SUBAGENTS;
    let (badge_text, badge_ink, badge_bg) = if active > 0 {
        (
            format!("{active} running · {total} total"),
            p.green,
            p.green_bg,
        )
    } else {
        (format!("{total} completed"), p.muted, p.idle_bg)
    };

    if !expanded {
        let container = ui.column(
            ids.insp_messages_list,
            Style::new()
                .w(Len::Fill(1.0))
                .h(Len::Px(CONTAINER_COLLAPSED_H))
                .radius(RADII.card)
                .fill(p.surface)
                .border(1.0, p.line),
        );
        ui.set_name(container, "Subagents orchestration panel");

        let hdr_row = ui.row(
            container,
            Style::new()
                .w(Len::Fill(1.0))
                .h(Len::Px(CONTAINER_COLLAPSED_H))
                .pad(12.0, 0.0, 12.0, 0.0)
                .cross(Align::Center)
                .gap(6.0)
                .clickable(),
        );
        ui.set_name(hdr_row, "Expand subagents panel");
        ui.text(
            hdr_row,
            Label::new("▸ SUBAGENTS", f.sans_semi, 10.0, p.muted),
            Style::new().w(Len::Fill(1.0)),
        );
        ui.text(
            hdr_row,
            Label::new(&badge_text, f.tab_med, 9.5, badge_ink),
            Style::new()
                .pad(6.0, 1.5, 6.0, 1.5)
                .radius(RADII.badge)
                .fill(badge_bg),
        );
        return Some(hdr_row);
    }

    let footer_h = if has_footer {
        FOOTER_HEIGHT + CONTAINER_GAP
    } else {
        0.0
    };
    let container_h = CONTAINER_PAD_Y * 2.0
        + HEADER_HEIGHT
        + (shown as f32) * (ROW_HEIGHT + CONTAINER_GAP)
        + footer_h;

    let container = ui.column(
        ids.insp_messages_list,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(container_h))
            .radius(RADII.card)
            .fill(p.surface)
            .border(1.0, p.line)
            .pad(12.0, CONTAINER_PAD_Y, 12.0, CONTAINER_PAD_Y)
            .gap(CONTAINER_GAP),
    );
    ui.set_name(container, "Subagents orchestration panel");

    let hdr_row = ui.row(
        container,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(HEADER_HEIGHT))
            .cross(Align::Center)
            .gap(6.0)
            .clickable(),
    );
    ui.set_name(hdr_row, "Collapse subagents panel");
    ui.text(
        hdr_row,
        Label::new("▾ SUBAGENTS", f.sans_semi, 10.0, p.muted),
        Style::new().w(Len::Fill(1.0)),
    );
    ui.text(
        hdr_row,
        Label::new(&badge_text, f.tab_med, 9.5, badge_ink),
        Style::new()
            .pad(6.0, 1.5, 6.0, 1.5)
            .radius(RADII.badge)
            .fill(badge_bg),
    );

    for child in children.iter().take(shown) {
        let (row_fill, row_border) = row_tint(&child.status, p);
        let row = ui.row(
            container,
            Style::new()
                .w(Len::Fill(1.0))
                .h(Len::Px(ROW_HEIGHT))
                .radius(RADII.control)
                .fill(row_fill)
                .border(1.0, row_border)
                .pad(10.0, 6.0, 8.0, 6.0)
                .gap(8.0)
                .cross(Align::Center),
        );

        let prov = child.provider;
        let icon = ui.custom(
            row,
            Rc::new(move |c: &mut dyn Canvas, r: Rect| {
                draw_provider_logo(c, r, prov);
            }),
            Style::new().size(15.0, 15.0),
        );
        ui.set_name(icon, &format!("{} subagent icon", prov.short()));

        ui.column(
            row,
            Style::new()
                .size(5.0, 5.0)
                .radius(2.5)
                .fill(status_dot_color(&child.status, p)),
        );

        let mid = ui.column(row, Style::new().w(Len::Fill(1.0)).gap(2.0));
        let title_row = ui.row(
            mid,
            Style::new()
                .w(Len::Fill(1.0))
                .h(Len::Px(16.0))
                .cross(Align::Center)
                .gap(6.0),
        );
        let (prov_ink, prov_soft, _) = provider_colors(prov, p);
        ui.text(
            title_row,
            Label::new(prov.short_tag(), f.tab_bold, 8.5, prov_ink),
            Style::new()
                .pad(4.0, 1.0, 4.0, 1.0)
                .radius(RADII.badge)
                .fill(prov_soft),
        );
        let raw_title = child.display_title();
        let display_title = raw_title
            .strip_prefix("[sub] ")
            .or_else(|| raw_title.strip_prefix("[sub]"))
            .unwrap_or(&raw_title)
            .trim()
            .to_string();
        ui.text(
            title_row,
            Label::new(&display_title, f.sans_semi, 12.0, p.ink).ellipsis(Ellipsis::End),
            Style::new().w(Len::Fill(1.0)),
        );
        ui.text(
            title_row,
            Label::new(&truncate_clean(&child.model, 22), f.sans, 10.5, p.muted),
            Style::new(),
        );

        let status_verb = {
            let lbl = child.status.human_label();
            if lbl.is_empty() {
                "Completed".to_string()
            } else {
                lbl
            }
        };
        let mut meta_parts = vec![status_verb];
        let preview = clean_subagent_preview(&child.last_message);
        if !preview.is_empty() {
            meta_parts.push(preview);
        }
        meta_parts.push(format!("{} tok", format_tokens(child.tokens.total())));
        meta_parts.push(format_ago(child.updated_at, now));
        let meta_line = meta_parts.join(" · ");

        ui.text(
            mid,
            Label::new(&meta_line, f.tab, 10.5, p.muted).ellipsis(Ellipsis::End),
            Style::new().w(Len::Fill(1.0)).h(Len::Px(14.0)),
        );

        let btn = ui.button(
            row,
            ghost_btn("Inspect →", f.sans_med, 10.5, p.body, p),
            Style::new()
                .h(Len::Px(24.0))
                .pad(8.0, 0.0, 8.0, 0.0)
                .radius(RADII.badge)
                .fill(p.surface_alt),
        );
        ui.set_name(btn, &format!("Inspect subagent {display_title}"));
        ids.subagent_open_buttons.push((btn, child.id.clone()));
    }

    if has_footer {
        let footer_label = if show_all {
            "Show fewer".to_string()
        } else {
            let noun = if hidden == 1 { "subagent" } else { "subagents" };
            format!("+{hidden} older {noun} · Show all")
        };
        let footer_btn = ui.button(
            container,
            ghost_btn(&footer_label, f.sans_med, 10.5, p.body, p),
            Style::new()
                .w(Len::Fill(1.0))
                .h(Len::Px(FOOTER_HEIGHT))
                .radius(RADII.control)
                .fill(p.bg)
                .border(1.0, p.line),
        );
        ui.set_name(footer_btn, &footer_label);
        ids.btn_subagents_show_all = Some(footer_btn);
    }

    Some(hdr_row)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::tests_fixtures::make_session;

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
    fn child_subagents_includes_cross_provider_and_sorts_active_then_newest() {
        let mut parent = make_session(
            "parent-1",
            Provider::Google,
            "hearth",
            "Gemini 4 Neon",
            "Parent task",
            "Dispatching helpers",
            SessionStatus::Answering,
            10,
        );
        parent.parent_session_id = None;

        let mut same_prov_idle_new = make_session(
            "child-g-idle-new",
            Provider::Google,
            "hearth",
            "Gemini 4 Neon",
            "Same provider idle new",
            "Done",
            SessionStatus::Idle,
            5,
        );
        same_prov_idle_new.is_subagent = true;
        same_prov_idle_new.parent_session_id = Some("parent-1".into());

        let mut cross_prov_active_old = make_session(
            "child-a-active-old",
            Provider::Anthropic,
            "hearth",
            "claude-sonnet-4-6",
            "Cross provider active old",
            "Editing code",
            SessionStatus::ToolUse("Edit".into()),
            60,
        );
        cross_prov_active_old.is_subagent = true;
        cross_prov_active_old.parent_session_id = Some("parent-1".into());

        let mut same_prov_active_new = make_session(
            "child-g-active-new",
            Provider::Google,
            "hearth",
            "Gemini 4 Neon",
            "Same provider active new",
            "Writing reply",
            SessionStatus::Answering,
            15,
        );
        same_prov_active_new.is_subagent = true;
        same_prov_active_new.parent_session_id = Some("parent-1".into());

        let mut cross_prov_idle_old = make_session(
            "child-a-idle-old",
            Provider::Anthropic,
            "hearth",
            "claude-opus-4-6",
            "Cross provider idle old",
            "Finished",
            SessionStatus::Idle,
            120,
        );
        cross_prov_idle_old.is_subagent = true;
        cross_prov_idle_old.parent_session_id = Some("parent-1".into());

        let mut unrelated_root = make_session(
            "other-root",
            Provider::Anthropic,
            "hearth",
            "claude-opus-4-6",
            "Unrelated root",
            "Idle",
            SessionStatus::Idle,
            1,
        );
        unrelated_root.parent_session_id = None;

        let mut other_child = make_session(
            "other-child",
            Provider::Google,
            "hearth",
            "Gemini 3 Pro",
            "Child of different parent",
            "Running",
            SessionStatus::Answering,
            1,
        );
        other_child.is_subagent = true;
        other_child.parent_session_id = Some("parent-2".into());

        let all = vec![
            parent,
            same_prov_idle_new,
            cross_prov_active_old,
            same_prov_active_new,
            cross_prov_idle_old,
            unrelated_root,
            other_child,
        ];

        let children = child_subagents(&all, "parent-1");
        let ids: Vec<&str> = children.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "child-g-active-new",
                "child-a-active-old",
                "child-g-idle-new",
                "child-a-idle-old",
            ]
        );
        assert!(child_subagents(&all, "no-such-parent").is_empty());
    }

    #[test]
    fn clean_subagent_preview_strips_handback_noise() {
        assert_eq!(clean_subagent_preview("Tool: SubagentHandback"), "");
        assert_eq!(clean_subagent_preview("  Tool: SubagentHandback  "), "");
        assert_eq!(clean_subagent_preview("Tool: SubagentHandback\nextra"), "");
        assert_eq!(
            clean_subagent_preview("Tool: SubagentHandback: completed"),
            ""
        );
        assert_eq!(
            clean_subagent_preview("Found 3 matching files"),
            "Found 3 matching files"
        );
    }

    #[test]
    fn shown_subagents_count_respects_show_all_and_cap() {
        assert_eq!(shown_subagents_count(0, false), (0, 0));
        assert_eq!(shown_subagents_count(5, false), (5, 0));
        assert_eq!(shown_subagents_count(8, false), (8, 0));
        assert_eq!(shown_subagents_count(12, false), (8, 4));
        assert_eq!(shown_subagents_count(12, true), (12, 0));
        assert_eq!(shown_subagents_count(20, false), (8, 12));
        assert_eq!(shown_subagents_count(20, true), (20, 0));
    }
}
