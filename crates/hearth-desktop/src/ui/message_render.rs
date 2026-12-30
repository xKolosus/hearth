//! Conversation message & tool-activity renderer — Claude Desktop / T3 Code / Codex
//! reading rhythm:
//! - User prompts sit in soft elevated rounded bubbles (`p.bubble_user`, `RADII.card`).
//! - Assistant replies sit directly on the calm charcoal canvas (`13.5px`, `1.50×` leading)
//!   with no harsh vertical accent bars.
//! - A thought and a run of tool calls are one quiet line each, which opens on a click (`feed_folds`).

#[allow(unused_imports)]
use super::*;
use super::feed_folds::{line_text, thought_name, FeedFolds, FOLD_H};
use super::turn_card::{render_turn, TurnCards};
use hearth_core::openai_compat::ROLE_ERROR;

/// The place of the card with what an answer changed; its time says which.
pub(super) const ROLE_CHANGES: &str = "changes";
/// Where the person stopped an answer.
pub(super) const ROLE_STOPPED: &str = "stopped";
/// A cross-agent message received by this session, shown inline at its timestamp.
pub(super) const ROLE_AGENT_MAIL_IN: &str = "agent_mail_in";
/// A cross-agent message sent by this session, shown inline at its timestamp.
pub(super) const ROLE_AGENT_MAIL_OUT: &str = "agent_mail_out";
/// Quiet inline divider shown where a conversation switched from one provider to another.
pub(super) const ROLE_SWITCH: &str = "switch";

/// Peer session metadata attached to an inline cross-agent mail item.
#[derive(Clone, Copy)]
pub(super) struct MailPeer<'a> {
    pub label: &'a str,
    pub session_id: Option<&'a str>,
}

pub(super) struct FeedItem<'a> {
    pub role: &'a str,
    pub text: &'a str,
    pub timestamp: Option<DateTime<Utc>>,
    pub tool_name: Option<&'a str>,
    /// The model that produced (or was asked for) this specific message, when the transcript recorded one.
    pub model: Option<&'a str>,
    /// The provider that produced (or was asked for) this specific message, when known per turn.
    pub provider: Option<Provider>,
    /// Said beside "You" or a peer agent: delivery / read state.
    pub note: Option<&'a str>,
    pub mail_peer: Option<MailPeer<'a>>,
}

/// What a run of tool calls says on its one line: how many, and which
/// (e.g. `"3 tools · read_file, run_command ×2"`, `"1 tool · read_file main.rs"`).
pub(super) fn summarize_tool_group(items: &[FeedItem<'_>]) -> String {
    let count = crate::project_picker::plural(items.len(), "tool");
    if let [item] = items {
        let name = tool_label(item);
        let detail = clean_tool_detail(item.text, item.tool_name);
        return format!("{count} \u{b7} {}", truncate_clean(&format!("{name} {detail}"), 110));
    }
    let mut order: Vec<&str> = Vec::new();
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for item in items {
        let name = tool_label(item);
        if !counts.contains_key(name) {
            order.push(name);
        }
        *counts.entry(name).or_insert(0) += 1;
    }
    let mut parts: Vec<String> = order
        .iter()
        .take(6)
        .map(|name| {
            let n = counts[name];
            if n > 1 {
                format!("{name} ×{n}")
            } else {
                name.to_string()
            }
        })
        .collect();
    if order.len() > 6 {
        parts.push(format!("+{} more", order.len() - 6));
    }
    format!("{count} \u{b7} {}", parts.join(", "))
}

fn tool_label<'a>(item: &FeedItem<'a>) -> &'a str {
    item.tool_name.filter(|t| !t.is_empty()).unwrap_or("tool")
}

/// The last `limit` calls of a run, a line each, in the order they were made.
pub(super) fn tool_group_lines(group: &[FeedItem<'_>], limit: usize) -> Vec<String> {
    let line = |item: &FeedItem<'_>| {
        let detail = clean_tool_detail(item.text, item.tool_name);
        if detail.is_empty() { tool_label(item).to_string() } else { format!("{} \u{b7} {}", tool_label(item), truncate_clean(detail, 240)) }
    };
    group[group.len().saturating_sub(limit)..].iter().map(line).collect()
}

fn clean_tool_detail<'a>(text: &'a str, tool_name: Option<&str>) -> &'a str {
    let raw_t = text.trim();
    let stripped = raw_t
        .strip_prefix("Tool:")
        .or_else(|| raw_t.strip_prefix("tool:"))
        .map(str::trim)
        .unwrap_or(raw_t);
    let Some(tn) = tool_name.filter(|t| !t.is_empty()) else {
        return stripped;
    };
    if stripped.eq_ignore_ascii_case(tn) {
        return "";
    }
    if stripped
        .get(..tn.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(tn))
    {
        let rest = stripped[tn.len()..].trim_start();
        if let Some(after_sep) = rest.strip_prefix('·').or_else(|| rest.strip_prefix(':')) {
            return after_sep.trim();
        }
    }
    stripped
}

/// Renders an ordered list of feed items, collapsing consecutive `role == "tool"` runs
/// into one line that opens. Returns the node of each. An item with a height in `away` (out of view
/// while a panel is dragged) gets an empty node that tall in its place.
#[allow(clippy::too_many_arguments)]
pub(super) fn render_feed_items(
    ui: &mut Ui,
    ids: &mut Ids,
    p: &Palette,
    f: &crate::theme::Fonts,
    prov: Provider,
    model_short: &str,
    items: &[FeedItem<'_>],
    feed_inner_w: f32,
    thumbs_ref: &Rc<RefCell<HashMap<PathBuf, Option<Rc<Image>>>>>,
    needed_thumbs: &mut Vec<PathBuf>,
    away: &[Option<f32>],
    cards: &TurnCards<'_>,
    folds: &mut FeedFolds,
) -> Vec<Id> {
    ids.turn_buttons.clear();
    let list = ids.insp_messages_list;
    // Heights of another set of messages (one arrived during the drag) say nothing about these.
    let groups = (0..items.len()).filter(|&k| items[k].role != "tool" || k == 0 || items[k - 1].role != "tool").count();
    let away = if away.len() == groups { away } else { &[] };
    let mut nodes = Vec::new();
    let mut i = 0;
    while i < items.len() {
        if let Some(&Some(h)) = away.get(nodes.len()) {
            nodes.push(ui.column(list, Style::new().w(Len::Fill(1.0)).h(Len::Px(h))));
            i += if items[i].role == "tool" { items[i..].iter().take_while(|m| m.role == "tool").count() } else { 1 };
            continue;
        }
        match items[i].role {
            "tool" => {
                let start = i;
                while i < items.len() && items[i].role == "tool" {
                    i += 1;
                }
                let card = render_tool_group_pill(ui, ids.insp_messages_list, p, f, &items[start..i], folds);
                let last_tool = &items[i - 1];
                let joined_text = items[start..i]
                    .iter()
                    .map(|m| m.text)
                    .collect::<Vec<_>>()
                    .join("\n");
                let cmd = super::context_menus_actions::extract_tool_command(
                    last_tool.text,
                    last_tool.tool_name,
                );
                let parsed_tool = parse_rich_message(&joined_text);
                let target_path = parsed_tool.links.first().map(|l| l.path.clone());
                ids.set_context_target(
                    card,
                    ContextMenuTarget::FeedMessage {
                        message_idx: start,
                        text: joined_text.clone(),
                        markdown: joined_text,
                        code: super::context_menus_actions::extract_first_code_block(last_tool.text),
                        command: cmd,
                        target_path,
                    },
                );
            }
            ROLE_CHANGES => {
                if let Some(turn) = cards.turns.iter().find(|t| Some(t.ended_at) == items[i].timestamp) {
                    render_turn(ui, ids, p, cards, turn, feed_inner_w);
                }
                i += 1;
            }
            ROLE_SWITCH => {
                let row = ui.row(
                    list,
                    Style::new()
                        .w(Len::Fill(1.0))
                        .h(Len::Px(26.0))
                        .pad(6.0, 2.0, 6.0, 2.0)
                        .gap(10.0)
                        .cross(Align::Center),
                );
                ui.column(row, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));
                ui.text(row, Label::new(items[i].text, f.sans_med, TEXT_SECONDARY, p.muted), Style::new());
                ui.column(row, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));
                i += 1;
            }
            ROLE_STOPPED => {
                let line = Label::new("Stopped", f.sans_med, TEXT_SECONDARY, p.muted);
                ui.text(list, line, Style::new().w(Len::Fill(1.0)).h(Len::Px(20.0)).pad(4.0, 0.0, 4.0, 0.0));
                i += 1;
            }
            ROLE_ERROR => {
                let began = i > 0 && items[i - 1].role == "assistant";
                let err_model = items[i]
                    .model
                    .or_else(|| (i > 0 && items[i - 1].role == "user").then(|| items[i - 1].model).flatten());
                let err_prov = items[i]
                    .provider
                    .or_else(|| (i > 0 && items[i - 1].role == "user").then(|| items[i - 1].provider).flatten())
                    .unwrap_or(prov);
                render_error(ui, ids, p, f, err_prov, err_model, items[i].text, began, feed_inner_w);
                i += 1;
            }
            "thinking" => {
                let now = folds.thinks && i + 1 == items.len();
                render_thought(ui, ids, p, f, i, &items[i], feed_inner_w, folds, now);
                i += 1;
            }
            _ => {
                render_single_message(
                    ui,
                    ids,
                    p,
                    f,
                    prov,
                    model_short,
                    i,
                    &items[i],
                    feed_inner_w,
                    thumbs_ref,
                    needed_thumbs,
                );
                i += 1;
            }
        }
        nodes.extend(ui.nodes[list].children.last().copied());
    }
    nodes
}

/// Why a message got no answer, or only a part of one, where the answer would be.
#[allow(clippy::too_many_arguments)]
pub(super) fn render_error(ui: &mut Ui, ids: &Ids, p: &Palette, f: &crate::theme::Fonts, who: Provider, model: Option<&str>, why: &str, began: bool, width: f32) {
    let verb = if began { "stopped before the end" } else { "did not answer" };
    let title = match model.map(str::trim).filter(|m| !m.is_empty()) {
        Some(m) => format!("{} \u{b7} {} {verb}", provider_display_short(who), truncate_clean(&crate::run_menus::model_display_name(m), 36)),
        None => format!("{} {verb}", provider_display_short(who)),
    };
    let card = ui.column(ids.insp_messages_list, Style::new().w(Len::Fill(1.0)).pad(14.0, 11.0, 14.0, 11.0).gap(4.0).radius(RADII.card).fill(p.red_bg));
    ui.set_name(card, &format!("{title}. {why}"));
    ui.text(card, Label::new(&title, f.sans_semi, TEXT_UI, p.red).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)).h(Len::Px(20.0)));
    let (h, n) = render_rich_blocks(ui, card, p, f, &parse_rich_message(why).blocks, p.body, (width - 38.0).max(160.0));
    ui.nodes[card].style.h = Len::Px(42.0 + h + 4.0 * n as f32);
}

/// The colour of thinking, also in the charts.
const THOUGHT_INK: Color = Color::hex(0x9B8AFB);
/// More of a thought than anyone reads; without an end, one of megabytes would hold the window up.
const THOUGHT_MOST: usize = 32 * 1024;
/// From this width on a folded thought says how it begins, in a narrower one how long it is.
const THOUGHT_WORDS_FROM: f32 = 420.0;
/// How many lines of a thought show while it is thought.
const LIVE_LINES: usize = 4;
/// The calls an opened run of tools lists; the ones before them are a line.
const TOOL_LINES: usize = 40;
const TOOL_LINE_H: f32 = 18.0;
/// Between a fold's line and what it opened.
const FOLD_GAP: f32 = 4.0;

/// The line that opens and folds a block: a dot, and a button as wide as the feed. Returns the button.
fn fold_line(ui: &mut Ui, card: Id, p: &Palette, f: &crate::theme::Fonts, dot: Color, text: &str, name: &str) -> Id {
    let row = ui.row(card, Style::new().w(Len::Fill(1.0)).h(Len::Px(FOLD_H)).pad(6.0, 0.0, 0.0, 0.0).gap(4.0).cross(Align::Center));
    ui.column(row, Style::new().size(5.0, 5.0).radius(2.5).fill(dot));
    let mut button = ghost_btn(text, f.sans_med, TEXT_SECONDARY, p.muted, p);
    button.label = button.label.align(Align::Start).ellipsis(Ellipsis::End);
    let id = ui.button(row, button, Style::new().w(Len::Fill(1.0)).h(Len::Px(FOLD_H)).pad(6.0, 0.0, 8.0, 0.0).radius(RADII.control));
    ui.set_name(id, name);
    id
}

/// A run of tool calls: one line, and the calls under it once it is opened.
pub(super) fn render_tool_group_pill(
    ui: &mut Ui,
    parent: Id,
    p: &Palette,
    f: &crate::theme::Fonts,
    group: &[FeedItem<'_>],
    folds: &mut FeedFolds,
) -> Id {
    let summary = summarize_tool_group(group);
    let keys: Vec<u64> = group.iter().map(|item| folds.next_key(item)).collect();
    let open = folds.chosen(&keys) == Some(true);
    let card = ui.column(parent, Style::new().w(Len::Fill(1.0)).h(Len::Px(FOLD_H)).gap(FOLD_GAP));
    let name = format!("{} {summary}", if open { "Fold" } else { "Show" });
    let line = fold_line(ui, card, p, f, p.amber.alpha(180), &line_text(open, &summary, ""), &name);
    folds.add(line, keys, !open);
    if !open {
        return card;
    }
    let mut lines = tool_group_lines(group, TOOL_LINES);
    if let before @ 1.. = group.len() - lines.len() {
        lines.insert(0, format!("+{before} more before these"));
    }
    let box_h = 14.0 + TOOL_LINE_H * lines.len() as f32;
    let calls = ui.column(
        card,
        Style::new().w(Len::Fill(1.0)).h(Len::Px(box_h)).pad(12.0, 7.0, 12.0, 7.0).radius(RADII.control).fill(p.code_bg).border(1.0, p.line),
    );
    for line in &lines {
        ui.text(calls, Label::new(line, f.tab, TEXT_SECONDARY, p.body.alpha(210)).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)).h(Len::Px(TOOL_LINE_H)));
    }
    ui.nodes[card].style.h = Len::Px(FOLD_H + FOLD_GAP + box_h);
    card
}

fn thought_paragraph(text: &str, p: &Palette, f: &crate::theme::Fonts) -> Paragraph {
    Paragraph::new(text, f.sans, TEXT_UI, p.muted).leading(leading(f.sans, LINE_PROSE))
}

/// What a folded thought says beside its name: how it begins, or how long it is where there is no room for words.
pub(super) fn thought_hint(text: &str, width: f32) -> String {
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    if width < THOUGHT_WORDS_FROM {
        return crate::project_picker::plural(lines.count(), "line");
    }
    let first = truncate_clean(lines.next().unwrap_or_default().trim_start_matches(['#', ' ']), 200);
    truncate_clean(&crate::markdown::plain(&crate::markdown::inline(&first).spans), 55)
}

/// `text` up to the byte `most`, cut between two letters.
fn head_of(text: &str, most: usize) -> &str {
    if text.len() <= most {
        return text;
    }
    let end = (0..=most).rev().find(|&i| text.is_char_boundary(i)).unwrap_or(0);
    &text[..end]
}

/// The end of a thought that fills no more than [`LIVE_LINES`] lines at `width`, and whether something is before it.
fn last_lines(text: &str, p: &Palette, f: &crate::theme::Fonts, width: f32) -> (String, bool) {
    const AT_MOST: usize = 700;
    const STEP: usize = 40;
    let height = |t: &str| para_height(&thought_paragraph(t, p, f), width);
    let most = height(&["x"; LIVE_LINES].join("\n")) + 0.5;
    let mut from = text.char_indices().rev().nth(AT_MOST - 1).map_or(0, |(i, _)| i);
    loop {
        let rest = text[from..].trim_start();
        from = text.len() - rest.len();
        let shown = if from == 0 { rest.to_string() } else { format!("\u{2026} {rest}") };
        if height(&shown) <= most {
            return (shown, from > 0);
        }
        // On to a word further down, or to any letter where there are no spaces. Of a few short lines, to the next one.
        let mut further = rest.char_indices().skip(STEP);
        from += match (further.next(), rest.find('\n')) {
            (Some((any, _)), _) => further.take(STEP).find(|(_, c)| c.is_whitespace()).map_or(any, |(i, _)| i),
            (None, Some(line)) => line,
            (None, None) => return (shown, from > 0),
        };
    }
}

/// What the agent thought: one line until it is opened, then all of it. `now`: it is the thought the agent has at this
/// moment, and its last lines show.
#[allow(clippy::too_many_arguments)]
fn render_thought(
    ui: &mut Ui,
    ids: &mut Ids,
    p: &Palette,
    f: &crate::theme::Fonts,
    message_idx: usize,
    item: &FeedItem<'_>,
    feed_inner_w: f32,
    folds: &mut FeedFolds,
    now: bool,
) {
    let text = item.text.trim();
    let hint = thought_hint(text, feed_inner_w);
    let key = folds.next_key(item);
    // The stripe and its gap (20), and slack for the scroll bar and for rounding at every zoom.
    let para_w = (feed_inner_w - 38.0).max(160.0);
    let chosen = folds.chosen(&[key]);
    let (shown, opens, note) = match chosen {
        Some(true) => {
            let head = head_of(text, THOUGHT_MOST);
            let note = (head.len() < text.len())
                .then(|| format!("The first {} of {}. Copy Message in the right-click menu has all of it.", fmt_bytes(head.len() as u64), fmt_bytes(text.len() as u64)));
            (Some(head.to_string()), false, note)
        }
        None if now => {
            let (last, cut) = last_lines(text, p, f, para_w);
            (Some(last), cut, None)
        }
        _ => (None, true, None),
    };
    let card = ui.column(ids.insp_messages_list, Style::new().w(Len::Fill(1.0)).h(Len::Px(FOLD_H)).gap(FOLD_GAP));
    let what = if now { "Thinking" } else { "Thought" };
    let line = fold_line(ui, card, p, f, THOUGHT_INK, &line_text(shown.is_some(), what, &hint), &thought_name(opens, &hint));
    folds.add(line, vec![key], opens);
    let mut body = None;
    if let Some(shown) = shown {
        let para = thought_paragraph(&shown, p, f);
        let para_h = (para_height(&para, para_w).ceil() + 6.0).max(20.0);
        let note_h = if note.is_some() { 20.0 } else { 0.0 };
        let row = ui.row(card, Style::new().w(Len::Fill(1.0)).h(Len::Px(para_h + note_h)).pad(8.0, 0.0, 0.0, 0.0).gap(12.0));
        ui.column(row, Style::new().w(Len::Px(2.0)).h(Len::Fill(1.0)).radius(1.0).fill(THOUGHT_INK.alpha(110)));
        let words = ui.column(row, Style::new().w(Len::Fill(1.0)).h(Len::Px(para_h + note_h)));
        // As wide as it was measured, so it wraps just as it was measured.
        let said = ui.paragraph(words, para, Style::new().w(Len::Px(para_w)).h(Len::Px(para_h)));
        ui.set_selectable(said);
        if let Some(note) = note {
            ui.text(words, Label::new(&note, f.sans_med, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)).h(Len::Px(note_h)));
        }
        ui.nodes[card].style.h = Len::Px(FOLD_H + FOLD_GAP + para_h + note_h + 4.0);
        body = Some(row);
    }
    if now {
        folds.add_live(card, line, body, key, hint);
    }
    ids.set_context_target(
        card,
        ContextMenuTarget::FeedMessage {
            message_idx,
            text: item.text.to_string(),
            markdown: item.text.to_string(),
            code: super::context_menus_actions::extract_first_code_block(item.text),
            command: None,
            target_path: None,
        },
    );
}

#[allow(clippy::too_many_arguments)]
fn render_single_message(
    ui: &mut Ui,
    ids: &mut Ids,
    p: &Palette,
    f: &crate::theme::Fonts,
    prov: Provider,
    model_short: &str,
    message_idx: usize,
    item: &FeedItem<'_>,
    feed_inner_w: f32,
    thumbs_ref: &Rc<RefCell<HashMap<PathBuf, Option<Rc<Image>>>>>,
    needed_thumbs: &mut Vec<PathBuf>,
) {
    let parent = ids.insp_messages_list;
    match item.role {
        ROLE_AGENT_MAIL_IN | ROLE_AGENT_MAIL_OUT => {
            let incoming = item.role == ROLE_AGENT_MAIL_IN;
            let parsed = parse_rich_message(item.text);
            let para_w = (feed_inner_w - 46.0).max(160.0);
            let border_color = if incoming { p.accent.alpha(110) } else { p.line };
            let dot_color = if incoming { p.accent } else { p.muted };
            let card = ui.column(
                parent,
                Style::new()
                    .w(Len::Fill(1.0))
                    .pad(16.0, 12.0, 16.0, 12.0)
                    .gap(6.0)
                    .radius(12.0)
                    .fill(p.surface_alt)
                    .border(1.0, border_color),
            );
            let peer_label = item.mail_peer.map(|m| m.label).unwrap_or("Another agent");
            let prefix = if incoming { "From" } else { "Sent to" };
            ui.set_name(card, &format!("{prefix} {peer_label}"));
            let mhead = ui.row(
                card,
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Px(20.0))
                    .cross(Align::Center)
                    .gap(6.0),
            );
            ui.column(mhead, Style::new().size(6.0, 6.0).radius(3.0).fill(dot_color));
            ui.text(mhead, Label::new(prefix, f.sans_med, TEXT_SECONDARY, p.muted), Style::new());
            if let Some(peer_id) = item.mail_peer.and_then(|m| m.session_id) {
                let mut peer_btn = ghost_btn(peer_label, f.sans_semi, TEXT_UI, p.accent, p);
                peer_btn.label = peer_btn.label.align(Align::Start).ellipsis(Ellipsis::End);
                let bid = ui.button(
                    mhead,
                    peer_btn,
                    Style::new().w(Len::Fill(1.0)).h(Len::Px(20.0)).pad(4.0, 0.0, 4.0, 0.0).radius(RADII.badge),
                );
                ui.set_name(bid, &format!("Open session {peer_label}"));
                ids.mail_session_buttons.push((bid, peer_id.to_string()));
            } else {
                ui.text(
                    mhead,
                    Label::new(peer_label, f.sans_semi, TEXT_UI, p.ink).ellipsis(Ellipsis::End),
                    Style::new().w(Len::Fill(1.0)),
                );
            }
            ui.text(
                mhead,
                Label::new(item.note.unwrap_or_default(), f.tab, TEXT_SECONDARY, p.muted),
                Style::new(),
            );
            let b_copy = ui.button(
                mhead,
                ghost_btn("Copy", f.sans_med, TEXT_SECONDARY, p.muted, p),
                Style::new().h(Len::Px(20.0)).pad(6.0, 0.0, 6.0, 0.0).radius(RADII.badge),
            );
            ids.message_copy_buttons.push((b_copy, item.text.to_string()));
            let (blocks_h, blocks_n) =
                render_rich_blocks(ui, card, p, f, &parsed.blocks, p.body, para_w);
            let (extras_h, extras_n) = render_message_links_and_images(
                ui,
                card,
                ids,
                p,
                f,
                &parsed.links,
                &parsed.images,
                thumbs_ref,
                needed_thumbs,
            );
            let child_n = 1 + blocks_n + extras_n;
            let card_h =
                24.0 + 20.0 + blocks_h + extras_h + 6.0 * child_n.saturating_sub(1) as f32 + 4.0;
            ui.nodes[card].style.h = Len::Px(card_h);
            ids.set_context_target(
                card,
                ContextMenuTarget::FeedMessage {
                    message_idx,
                    text: item.text.to_string(),
                    markdown: item.text.to_string(),
                    code: super::context_menus_actions::extract_first_code_block(item.text),
                    command: None,
                    target_path: parsed.links.first().map(|l| l.path.clone()),
                },
            );
        }
        "user" if hearth_core::harness_notice(item.text).is_some() => {
            // The harness's own notices (a background task ended, a reminder) come as user turns: one quiet line
            // in the tool cards' style, the whole text kept for Copy and the context menu.
            let line = hearth_core::harness_notice(item.text).unwrap_or_default();
            let card = ui.row(
                parent,
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Px(28.0))
                    .pad(11.0, 0.0, 6.0, 0.0)
                    .gap(8.0)
                    .cross(Align::Center)
                    .radius(RADII.control)
                    .fill(p.surface.alpha(165)),
            );
            ui.set_name(card, "Harness notice");
            ui.column(card, Style::new().size(5.0, 5.0).radius(2.5).fill(p.muted.alpha(180)));
            ui.text(card, Label::new(&line, f.tab, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
            let b_copy = ui.button(
                card,
                ghost_btn("Copy", f.sans_med, TEXT_SECONDARY, p.muted, p),
                Style::new().h(Len::Px(20.0)).pad(6.0, 0.0, 6.0, 0.0).radius(RADII.badge),
            );
            ids.message_copy_buttons.push((b_copy, item.text.to_string()));
            ids.set_context_target(
                card,
                ContextMenuTarget::FeedMessage {
                    message_idx,
                    text: item.text.to_string(),
                    markdown: item.text.to_string(),
                    code: None,
                    command: None,
                    target_path: None,
                },
            );
        }
        "user" => {
            let parsed = parse_rich_message(item.text);
            // Soft elevated rounded user bubble (Claude Desktop / T3 Code style)
            // Account for card horizontal padding (32px) + borders/scrollbar rounding slack.
            let para_w = (feed_inner_w - 46.0).max(160.0);
            let bubble = ui.column(
                parent,
                Style::new()
                    .w(Len::Fill(1.0))
                    .pad(16.0, 12.0, 16.0, 12.0)
                    .gap(6.0)
                    .radius(12.0)
                    .fill(p.bubble_user)
                    .border(1.0, p.line),
            );
            let mhead = ui.row(
                bubble,
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Px(20.0))
                    .cross(Align::Center)
                    .gap(6.0),
            );
            ui.text(
                mhead,
                Label::new("You", f.sans_semi, TEXT_UI, p.ink),
                Style::new(),
            );
            ui.text(
                mhead,
                Label::new(item.note.unwrap_or_default(), f.sans, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End),
                Style::new().w(Len::Fill(1.0)),
            );
            let b_copy = ui.button(
                mhead,
                ghost_btn("Copy", f.sans_med, TEXT_SECONDARY, p.muted, p),
                Style::new()
                    .h(Len::Px(20.0))
                    .pad(6.0, 0.0, 6.0, 0.0)
                    .radius(RADII.badge),
            );
            ids.message_copy_buttons.push((b_copy, item.text.to_string()));
            // The prompt's words in the replies' ink: the bubble already sets it apart, and brighter ink on the
            // raised fill read as a different (smaller, harder) face beside the replies.
            let (blocks_h, blocks_n) =
                render_rich_blocks(ui, bubble, p, f, &parsed.blocks, p.body, para_w);
            let (extras_h, extras_n) = render_message_links_and_images(
                ui,
                bubble,
                ids,
                p,
                f,
                &parsed.links,
                &parsed.images,
                thumbs_ref,
                needed_thumbs,
            );
            let child_n = 1 + blocks_n + extras_n;
            let bubble_h =
                24.0 + 18.0 + blocks_h + extras_h + 6.0 * child_n.saturating_sub(1) as f32 + 4.0;
            ui.nodes[bubble].style.h = Len::Px(bubble_h);
            ids.set_context_target(
                bubble,
                ContextMenuTarget::FeedMessage {
                    message_idx,
                    text: item.text.to_string(),
                    markdown: item.text.to_string(),
                    code: super::context_menus_actions::extract_first_code_block(item.text),
                    command: None,
                    target_path: parsed.links.first().map(|l| l.path.clone()),
                },
            );
        }
        _ => {
            let parsed = parse_rich_message(item.text);
            // Clean borderless assistant reply directly on the calm charcoal canvas
            let para_w = (feed_inner_w - 8.0).max(160.0);
            let block = ui.column(
                parent,
                Style::new()
                    .w(Len::Fill(1.0))
                    .pad(4.0, 6.0, 4.0, 10.0)
                    .gap(8.0),
            );
            let mhead = ui.row(
                block,
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Px(22.0))
                    .cross(Align::Center)
                    .gap(8.0),
            );
            let msg_prov = item.provider.unwrap_or(prov);
            ui.custom(
                mhead,
                Rc::new(move |c: &mut dyn Canvas, r: Rect| {
                    draw_provider_logo(c, r, msg_prov);
                }),
                Style::new().size(16.0, 16.0),
            );
            let item_model = item
                .model
                .map(str::trim)
                .filter(|m| !m.is_empty())
                .map(|m| truncate_clean(&crate::run_menus::model_display_name(m), 36));
            let heading = item_model.as_deref().unwrap_or(model_short);
            ui.text(
                mhead,
                Label::new(heading, f.sans_semi, TEXT_UI, p.ink),
                Style::new().w(Len::Fill(1.0)),
            );
            let b_copy = ui.button(
                mhead,
                ghost_btn("Copy", f.sans_med, TEXT_SECONDARY, p.muted, p),
                Style::new()
                    .h(Len::Px(20.0))
                    .pad(6.0, 0.0, 6.0, 0.0)
                    .radius(RADII.badge),
            );
            ids.message_copy_buttons.push((b_copy, item.text.to_string()));
            let (blocks_h, blocks_n, extras_h, extras_n) = if prov == Provider::Anthropic
                && hearth_core::claude::is_login_error(item.text)
            {
                let (h, n) = render_login_notice(ui, block, ids, p, f, para_w);
                (h, n, 0.0, 0)
            } else {
                let (blocks_h, blocks_n) =
                    render_rich_blocks(ui, block, p, f, &parsed.blocks, p.body, para_w);
                let (extras_h, extras_n) = render_message_links_and_images(
                    ui,
                    block,
                    ids,
                    p,
                    f,
                    &parsed.links,
                    &parsed.images,
                    thumbs_ref,
                    needed_thumbs,
                );
                (blocks_h, blocks_n, extras_h, extras_n)
            };
            let child_n = 1 + blocks_n + extras_n;
            // Padding 6 + 10, the 22 px head row, the blocks and the 8 px gaps between children.
            let block_h =
                16.0 + 22.0 + blocks_h + extras_h + 8.0 * child_n.saturating_sub(1) as f32;
            ui.nodes[block].style.h = Len::Px(block_h);
            ids.set_context_target(
                block,
                ContextMenuTarget::FeedMessage {
                    message_idx,
                    text: item.text.to_string(),
                    markdown: item.text.to_string(),
                    code: super::context_menus_actions::extract_first_code_block(item.text),
                    command: None,
                    target_path: parsed.links.first().map(|l| l.path.clone()),
                },
            );
        }
    }
}

const LOGIN_NOTICE: &str = "Claude Code's login on this PC has expired. Sign in again, then send your message once more.";

/// Draws Claude Code's expired-login reply as a notice and a "Sign in" button, so it does not read as the model's
/// answer. Returns the exact height and child count the caller sums, like [`render_rich_blocks`].
fn render_login_notice(
    ui: &mut Ui,
    parent: Id,
    ids: &mut Ids,
    p: &Palette,
    f: &crate::theme::Fonts,
    para_w: f32,
) -> (f32, usize) {
    let para = Paragraph::new(LOGIN_NOTICE, f.sans, TEXT_UI, p.amber).leading(leading(f.sans, LINE_PROSE));
    let ph = (para_height(&para, para_w).ceil() + 4.0).max(18.0);
    let text = ui.paragraph(parent, para, Style::new().w(Len::Fill(1.0)).h(Len::Px(ph)));
    ui.set_selectable(text);
    // A row so the button keeps its own width, as the file chips do.
    let row = ui.row(parent, Style::new().w(Len::Fill(1.0)).h(Len::Px(24.0)).gap(6.0).cross(Align::Center));
    let button = ui.button(
        row,
        ghost_btn("Sign in", f.tab_med, TEXT_SECONDARY, p.google, p),
        Style::new().h(Len::Px(24.0)).pad(9.0, 0.0, 9.0, 0.0).radius(RADII.badge).fill(p.surface),
    );
    ids.login_buttons.push(button);
    (ph + 24.0, 2)
}

pub(super) fn is_image_ext(path: &Path) -> bool {
    super::media::is_decodable_image(path)
}

/// Renders structured message blocks with pre-computed exact pixel heights (warming each
/// `Paragraph`'s wrap cache once and giving every node `Len::Px(h)` so scrolling skips
/// Hyperpane's uncached `measure()` pass completely).
pub(super) fn render_rich_blocks(
    ui: &mut Ui,
    parent: Id,
    p: &Palette,
    f: &crate::theme::Fonts,
    blocks: &[ContentBlock],
    body_ink: Color,
    para_w: f32,
) -> (f32, usize) {
    let mut total_h = 0.0f32;
    let mut count = 0usize;
    for blk in blocks {
        match blk {
            ContentBlock::Heading(level, t) => {
                total_h += rich_text::heading(ui, parent, *level, t, p, f, para_w);
                count += 1;
            }
            ContentBlock::Paragraph(t) => {
                total_h += rich_text::paragraph(ui, parent, t, p, f, body_ink, para_w);
                count += 1;
            }
            ContentBlock::List(items) => {
                total_h += rich_text::list(ui, parent, items, p, f, body_ink, para_w);
                count += 1;
            }
            ContentBlock::Table { align, rows } => {
                total_h += rich_text::table(ui, parent, align, rows, p, f, para_w);
                count += 1;
            }
            ContentBlock::Quote(t) => {
                total_h += rich_text::quote(ui, parent, t, p, f, para_w);
                count += 1;
            }
            ContentBlock::Rule => {
                total_h += rich_text::rule(ui, parent, p);
                count += 1;
            }
            ContentBlock::Code { lang, code } => {
                let code_w = (para_w - 38.0).max(120.0);
                let lang_h = if lang.is_empty() { 0.0 } else { 15.0 + 4.0 };
                let code_para = Paragraph::new(code, code_font(), rich_text::code_block_size(), p.ink).leading(leading(code_font(), LINE_PROSE));
                let card = ui.column(
                    parent,
                    Style::new()
                        .w(Len::Fill(1.0))
                        .pad(12.0, 10.0, 12.0, 10.0)
                        .gap(4.0)
                        .radius(RADII.card)
                        .fill(p.code_bg)
                        .border(1.0, p.line),
                );
                if !lang.is_empty() {
                    ui.text(
                        card,
                        Label::new(&lang.to_ascii_uppercase(), f.tab_med, TEXT_HEADER, p.muted),
                        Style::new().w(Len::Fill(1.0)).h(Len::Px(15.0)),
                    );
                }
                let code_h = rich_text::code(ui, card, lang, code, p, f, code_w).unwrap_or_else(|| {
                    let h = (para_height(&code_para, code_w).ceil() + 4.0).max(18.0);
                    let text = ui.paragraph(card, code_para, Style::new().w(Len::Fill(1.0)).h(Len::Px(h)));
                    ui.set_selectable(text);
                    h
                });
                let card_h = 20.0 + lang_h + code_h + 4.0;
                ui.nodes[card].style.h = Len::Px(card_h);
                total_h += card_h;
                count += 1;
            }
        }
    }
    (total_h, count)
}

/// The file shortcuts and the pictures one message shows under its text.
const MAX_MESSAGE_LINKS: usize = 16;
const MAX_MESSAGE_IMAGES: usize = 12;

#[allow(clippy::too_many_arguments)]
fn render_message_links_and_images(
    ui: &mut Ui,
    parent: Id,
    ids: &mut Ids,
    p: &Palette,
    f: &crate::theme::Fonts,
    file_links: &[ExtractedLink],
    images: &[PathBuf],
    thumbs_ref: &Rc<RefCell<HashMap<PathBuf, Option<Rc<Image>>>>>,
    needed_thumbs: &mut Vec<PathBuf>,
) -> (f32, usize) {
    let mut total_h = 0.0f32;
    let mut count = 0usize;
    // The text names every file and picture; the shortcuts under it stay few.
    let (all_links, all_images) = (file_links.len(), images.len());
    let file_links = &file_links[..all_links.min(MAX_MESSAGE_LINKS)];
    let images = &images[..all_images.min(MAX_MESSAGE_IMAGES)];
    if !file_links.is_empty() {
        for chunk in file_links.chunks(4) {
            let row = ui.row(
                parent,
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Px(24.0))
                    .gap(6.0)
                    .cross(Align::Center),
            );
            for link in chunk {
                let chip = ui.button(
                    row,
                    ghost_btn(
                        &format!("↗ {}", truncate_clean(&link.label, 28)),
                        f.tab_med,
                        TEXT_SECONDARY,
                        p.google,
                        p,
                    ),
                    Style::new()
                        .h(Len::Px(24.0))
                        .pad(9.0, 0.0, 9.0, 0.0)
                        .radius(RADII.badge)
                        .fill(p.surface),
                );
                ids.message_link_buttons.push((chip, link.path.clone()));
                ids.set_context_target(chip, ContextMenuTarget::InspectorArtifact { path: link.path.clone(), line: link.line });
            }
            total_h += 24.0;
            count += 1;
        }
    }

    if !images.is_empty() {
        let related: Vec<PathBuf> = images.to_vec();
        for img_p in images {
            if !needed_thumbs.contains(img_p) {
                needed_thumbs.push(img_p.clone());
            }
        }
        for (chunk_idx, chunk) in images.chunks(3).enumerate() {
            let row = ui.row(
                parent,
                Style::new().w(Len::Fill(1.0)).h(Len::Px(106.0)).gap(10.0),
            );
            for (sub_idx, path) in chunk.iter().enumerate() {
                let idx = chunk_idx * 3 + sub_idx;
                let t_ref = Rc::clone(thumbs_ref);
                let p_key = path.clone();
                let pal = *p;
                let fonts_copy = *f;
                let fname = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("image")
                    .to_string();
                let tile = ui.column(
                    row,
                    Style::new()
                        .w(Len::Px(140.0))
                        .h(Len::Px(106.0))
                        .gap(4.0)
                        .clickable(),
                );
                let canvas = ui.custom(
                    tile,
                    Rc::new(move |c: &mut dyn Canvas, r: Rect| {
                        c.fill_round_rect(r, RADII.card, pal.code_bg);
                        let entry = t_ref.borrow().get(&p_key).cloned();
                        match entry {
                            Some(Some(img)) => {
                                let pad = 4.0;
                                let aw = (r.w - pad * 2.0).max(1.0);
                                let ah = (r.h - pad * 2.0).max(1.0);
                                let s = (aw / img.width.max(1) as f32)
                                    .min(ah / img.height.max(1) as f32);
                                let (w, h) = (img.width as f32 * s, img.height as f32 * s);
                                c.draw_image(
                                    &img,
                                    Rect::new(r.x + (r.w - w) / 2.0, r.y + (r.h - h) / 2.0, w, h),
                                );
                            }
                            Some(None) => {
                                let run = text::shape(fonts_copy.sans, TEXT_HEADER, "No preview");
                                c.draw_text(
                                    &run,
                                    r.x + (r.w - run.width) / 2.0,
                                    r.y + r.h / 2.0 + 3.0 * crate::theme::zoom(),
                                    pal.muted,
                                );
                            }
                            None => {
                                let run = text::shape(fonts_copy.sans, TEXT_HEADER, "Loading…");
                                c.draw_text(
                                    &run,
                                    r.x + (r.w - run.width) / 2.0,
                                    r.y + r.h / 2.0 + 3.0 * crate::theme::zoom(),
                                    pal.muted.alpha(165),
                                );
                            }
                        }
                        c.stroke_round_rect(r, RADII.card, pal.line, 1.0);
                    }),
                    Style::new().w(Len::Fill(1.0)).h(Len::Px(86.0)),
                );
                ids.feed_thumb_canvases.push((canvas, path.clone()));
                ids.image_preview_buttons
                    .push((tile, related.clone(), idx));
                ui.text(
                    tile,
                    Label::new(&truncate_clean(&fname, 20), f.tab, TEXT_SECONDARY, p.muted),
                    Style::new().w(Len::Fill(1.0)).h(Len::Px(16.0)),
                );
            }
            total_h += 106.0;
            count += 1;
        }
    }
    let left = [(all_links - file_links.len(), "file"), (all_images - images.len(), "image")];
    let left: Vec<String> = left.iter().filter(|(n, _)| *n > 0).map(|(n, what)| format!("{n} more {what}{}", if *n == 1 { "" } else { "s" })).collect();
    if !left.is_empty() {
        ui.text(
            parent,
            Label::new(&left.join(" · "), f.sans, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End),
            Style::new().w(Len::Fill(1.0)).h(Len::Px(18.0)),
        );
        total_h += 18.0;
        count += 1;
    }
    (total_h, count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_group_summary_collapses_duplicate_and_distinct_tools() {
        let items = vec![
            FeedItem { role: "tool", text: "Tool: read_file", timestamp: None, tool_name: Some("read_file"), model: None, provider: None, note: None, mail_peer: None },
            FeedItem { role: "tool", text: "cargo test", timestamp: None, tool_name: Some("run_command"), model: None, provider: None, note: None, mail_peer: None },
            FeedItem { role: "tool", text: "cargo build", timestamp: None, tool_name: Some("run_command"), model: None, provider: None, note: None, mail_peer: None },
        ];
        assert_eq!(
            summarize_tool_group(&items),
            "3 tools · read_file, run_command ×2"
        );
    }

    #[test]
    fn single_tool_summary_strips_redundant_tool_prefix() {
        let items = vec![FeedItem {
            role: "tool",
            text: "Tool: run_command",
            timestamp: None,
            tool_name: Some("run_command"), model: None, provider: None, note: None, mail_peer: None,
        }];
        assert_eq!(summarize_tool_group(&items), "1 tool · run_command");
        let named = FeedItem { role: "tool", text: "read_file · main.rs", timestamp: None, tool_name: Some("read_file"), model: None, provider: None, note: None, mail_peer: None };
        assert_eq!(summarize_tool_group(&[named]), "1 tool · read_file main.rs");
    }

    #[test]
    fn tool_group_summary_overflows_after_six_distinct_names() {
        let names = ["t1", "t2", "t3", "t4", "t5", "t6", "t7", "t8"];
        let items: Vec<FeedItem<'_>> = names
            .iter()
            .map(|n| FeedItem { role: "tool", text: n, timestamp: None, tool_name: Some(n), model: None, provider: None, note: None, mail_peer: None })
            .collect();
        assert_eq!(
            summarize_tool_group(&items),
            "8 tools · t1, t2, t3, t4, t5, t6, +2 more"
        );
    }

    #[test]
    fn an_opened_group_lists_every_call_and_the_last_of_very_many() {
        let call = |text, name| FeedItem { role: "tool", text, timestamp: None, tool_name: Some(name), model: None, provider: None, note: None, mail_peer: None };
        let items = [call("read_file · a.rs", "read_file"), call("Tool: grep", "grep"), call("run_command · Check git status", "run_command")];
        assert_eq!(tool_group_lines(&items, 40), ["read_file · a.rs", "grep", "run_command · Check git status"]);
        assert_eq!(tool_group_lines(&items, 2), ["grep", "run_command · Check git status"]);
        assert_eq!(tool_group_lines(&items[..1], 40), ["read_file · a.rs"], "one call says all of itself too");
        assert_eq!(clean_tool_detail("read_file · charts.rs", Some("read_file")), "charts.rs");
    }

    #[test]
    fn a_folded_thought_says_how_it_begins_or_how_long_it_is() {
        let thought = "\n**Checking the `borders`**\n\nThey are two pixels wide.\nThey should be one.";
        assert_eq!(thought_hint(thought, 780.0), "Checking the borders");
        assert_eq!(thought_hint(thought, 300.0), "3 lines");
        assert_eq!(thought_hint("One", 300.0), "1 line");
        assert_eq!(thought_hint(&"word ".repeat(50), 780.0).chars().count(), 56, "55 letters and the mark of the cut");
    }

    #[test]
    fn a_thought_in_the_making_shows_its_last_lines_only() {
        let (p, f) = (crate::theme::DARK, fonts());
        assert_eq!(last_lines("Short.", &p, &f, 700.0), ("Short.".to_string(), false));
        let four = para_height(&thought_paragraph("x\nx\nx\nx", &p, &f), 700.0) + 0.5;
        let words: String = (0..900).map(|i| format!("word{i} ")).collect();
        for (text, end) in [(words.trim(), "word899"), (&*"é".repeat(3_000), "é"), ("a\nb\nc\nd\ne\nf", "f")] {
            for width in [160.0, 700.0] {
                let (shown, cut) = last_lines(text, &p, &f, width);
                assert!(shown.ends_with(end) && para_height(&thought_paragraph(&shown, &p, &f), width) <= four, "{width}: {shown}");
                assert_eq!(cut, shown.starts_with('\u{2026}'));
            }
        }
    }

    #[test]
    fn a_text_is_cut_between_two_letters() {
        assert_eq!(head_of("ééé", 3), "é");
        assert_eq!(head_of("ééé", 6), "ééé");
    }
}
