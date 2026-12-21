use super::{ARCANE, BORDER, CYAN, EMBER, GOLD, INK, MUTED};
use crate::state::TuiState;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use ratatui::Frame;

pub(super) fn sessions_header(st: &TuiState, count: usize) -> (String, Color) {
    if !st.search_active && st.search_query.is_empty() && !st.active_only {
        return (format!(" Sessions ({count}) [j/k] "), BORDER);
    }
    let mut title = format!(" Sessions ({count})");
    if st.search_active {
        title.push_str(&format!(
            " · filter: \"{}_\" [Enter keep · Esc clear]",
            st.search_query
        ));
    } else if !st.search_query.is_empty() {
        title.push_str(&format!(" · filter: \"{}\" [Esc clear]", st.search_query));
    }
    if st.active_only {
        title.push_str(" [ACTIVE ONLY]");
    }
    title.push(' ');
    let col = if st.search_active { CYAN } else { GOLD };
    (title, col)
}

pub(super) fn draw_help_overlay(f: &mut Frame, area: Rect) {
    let popup_w = area.width.saturating_sub(4).clamp(20, 86).min(area.width);
    let popup_h = area.height.saturating_sub(2).clamp(8, 26).min(area.height);
    let x = area.x + area.width.saturating_sub(popup_w) / 2;
    let y = area.y + area.height.saturating_sub(popup_h) / 2;
    let popup = Rect::new(x, y, popup_w, popup_h);

    let key = Style::default().fg(CYAN).add_modifier(Modifier::BOLD);
    let sec = Style::default().fg(EMBER).add_modifier(Modifier::BOLD);
    let txt = Style::default().fg(INK);
    let dim = Style::default().fg(MUTED);

    let lines = vec![
        Line::from(Span::styled("Navigation & Triage", sec)),
        Line::from(vec![
            Span::styled("  j / k / ↑ / ↓   ", key),
            Span::styled("Move session selection", txt),
        ]),
        Line::from(vec![
            Span::styled("  [ / ] / ← / →   ", key),
            Span::styled("Switch repository filter", txt),
        ]),
        Line::from(vec![
            Span::styled("  1–5             ", key),
            Span::styled("Switch tabs (Camp, Anthropic, Google, Loot, Claims)", txt),
        ]),
        Line::from(vec![
            Span::styled("  !               ", key),
            Span::styled("Jump to highest-urgency session (Error > Waiting > Tool > Answering)", txt),
        ]),
        Line::from(""),
        Line::from(Span::styled("View & Live Filtering", sec)),
        Line::from(vec![
            Span::styled("  f               ", key),
            Span::styled("Toggle Focus Mode (hide Repos rail for wide chat/dossier)", txt),
        ]),
        Line::from(vec![
            Span::styled("  b               ", key),
            Span::styled("Toggle Dossier (Board) or compact sidebar (Focus)", txt),
        ]),
        Line::from(vec![
            Span::styled("  /               ", key),
            Span::styled("Live typeahead search (repo, model, title, message, id)", txt),
        ]),
        Line::from(vec![
            Span::styled("  a               ", key),
            Span::styled("Toggle Active / Attention-Only filter", txt),
        ]),
        Line::from(vec![
            Span::styled("  r               ", key),
            Span::styled("Refresh sessions & live Google quota", txt),
        ]),
        Line::from(""),
        Line::from(Span::styled("Composer & Slash Commands", sec)),
        Line::from(vec![
            Span::styled("  i / t / h       ", key),
            Span::styled("Compose prompt · Cycle target · Cross-provider handoff", txt),
        ]),
        Line::from(vec![
            Span::styled("  /handoff [msg]  ", key),
            Span::styled("Relay selected session to the other provider", txt),
        ]),
        Line::from(vec![
            Span::styled("  /new <g|c> <p>  ", key),
            Span::styled("Start fresh Google or Claude session in current repo", txt),
        ]),
        Line::from(vec![
            Span::styled("  /claim <a> <m>  ", key),
            Span::styled("Claim area in current repo for target provider", txt),
        ]),
        Line::from(vec![
            Span::styled("  /unlock /usage  ", key),
            Span::styled("Release Anvil build lock · Refresh live quota", txt),
        ]),
        Line::from(vec![
            Span::styled("  /help  ?  ^P    ", key),
            Span::styled("Toggle this Command Palette · ", txt),
            Span::styled("q / Ctrl+C Quit", dim),
        ]),
    ];

    f.render_widget(Clear, popup);
    let block = Block::default()
        .title(" Hearth Help & Command Palette [Esc / ? close] ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(ARCANE));
    f.render_widget(
        Paragraph::new(lines).wrap(Wrap { trim: false }).block(block),
        popup,
    );
}

pub(super) fn draw_composer(f: &mut Frame, area: Rect, st: &TuiState) {
    let target_name = match st.target {
        1 => "Anthropic · Claude",
        2 => "Google · Antigravity",
        3 => "Google · Nano Banana",
        _ => "Reply Selected",
    };
    let border_col = if st.composing { ARCANE } else { BORDER };
    let cblock = Block::default()
        .title(format!(" Composer [{target_name}] [i/t/h] "))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(border_col));
    let prompt_display = if st.composer.is_empty() {
        if st.composing {
            "Type prompt, Enter to send, Esc to cancel… (/handoff /new /claim /usage /help)"
                .to_string()
        } else {
            "Press [i] to write (/help for slash cmds), [h] to handoff".to_string()
        }
    } else {
        st.composer.clone()
    };
    let pstyle = if st.composer.is_empty() {
        Style::default().fg(MUTED)
    } else {
        Style::default().fg(INK)
    };
    f.render_widget(
        Paragraph::new(prompt_display)
            .style(pstyle)
            .wrap(Wrap { trim: false })
            .block(cblock),
        area,
    );
}
