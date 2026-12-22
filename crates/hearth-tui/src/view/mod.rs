mod overlays;
mod panels;
#[cfg(test)]
mod tests;

use crate::state::TuiState;
use hearth_core::{fmt_tokens, Provider};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

const EMBER: Color = Color::Rgb(235, 148, 71);
const ARCANE: Color = Color::Rgb(82, 162, 255);
const EMERALD: Color = Color::Rgb(56, 201, 134);
const CYAN: Color = Color::Rgb(58, 198, 214);
const GOLD: Color = Color::Rgb(232, 188, 78);
const RUBY: Color = Color::Rgb(240, 101, 101);
const MUTED: Color = Color::Rgb(128, 138, 155);
const BORDER: Color = Color::Rgb(46, 54, 70);
const INK: Color = Color::Rgb(240, 243, 248);

pub(super) fn provider_color(provider: Provider) -> Color {
    match provider {
        Provider::Anthropic => EMBER,
        Provider::Google => ARCANE,
        Provider::OpenCode => EMERALD,
        Provider::OpenRouter => Color::Rgb(168, 130, 255),
        Provider::Mistral => GOLD,
        Provider::Groq => CYAN,
        Provider::GoogleApi => Color::Rgb(110, 190, 255),
        Provider::Vercel => INK,
        Provider::Added(_) => Color::Rgb(157, 176, 224),
    }
}

pub fn draw(f: &mut Frame, st: &TuiState) {
    let root = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(10),
            Constraint::Length(1),
        ])
        .split(f.area());

    draw_header(f, root[0], st);

    if st.focus_mode {
        if st.show_dossier {
            let cols = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Percentage(30), Constraint::Percentage(70)])
                .split(root[1]);
            panels::draw_focus_switcher(f, cols[0], st);
            panels::draw_right(f, cols[1], st);
        } else {
            panels::draw_right(f, root[1], st);
        }
    } else if st.show_dossier {
        let col_constraints = if f.area().width < 116 {
            [
                Constraint::Percentage(22),
                Constraint::Percentage(46),
                Constraint::Percentage(32),
            ]
        } else {
            [
                Constraint::Length(28),
                Constraint::Min(44),
                Constraint::Length(44),
            ]
        };
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints(col_constraints)
            .split(root[1]);

        panels::draw_left_rail(f, cols[0], st);
        panels::draw_center(f, cols[1], st);
        panels::draw_right(f, cols[2], st);
    } else {
        let col_constraints = if f.area().width < 116 {
            [Constraint::Percentage(24), Constraint::Percentage(76)]
        } else {
            [Constraint::Length(28), Constraint::Min(44)]
        };
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints(col_constraints)
            .split(root[1]);

        panels::draw_left_rail(f, cols[0], st);
        panels::draw_center(f, cols[1], st);
    }

    let footer = Line::from(vec![
        Span::styled(" ", Style::default()),
        Span::styled(&st.status_line, Style::default().fg(MUTED)),
        Span::styled(
            format!(
                "   |   scan {:.1} ms   |   0 tok",
                st.snap.stats.scan_ms
            ),
            Style::default().fg(MUTED),
        ),
    ]);
    f.render_widget(Paragraph::new(footer), root[2]);

    if st.show_help {
        overlays::draw_help_overlay(f, f.area());
    }
}

fn draw_header(f: &mut Frame, area: Rect, st: &TuiState) {
    let lock_span = match &st.snap.build_lock {
        Some(l) => Span::styled(
            format!(" ANVIL HELD: {} ", l.repo),
            Style::default().fg(GOLD).add_modifier(Modifier::BOLD),
        ),
        None => Span::styled(" ANVIL FREE ", Style::default().fg(EMERALD)),
    };
    let mut spans = vec![
        Span::styled(" HEARTH ", Style::default().fg(EMBER).add_modifier(Modifier::BOLD)),
        Span::styled("All your coding agents  │  ", Style::default().fg(MUTED)),
        Span::styled(
            format!("● {} Active  ", st.snap.stats.active_sessions),
            Style::default().fg(EMERALD).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(
                "Anthropic {} ({})  ",
                st.snap.stats.anthropic_sessions,
                fmt_tokens(st.snap.stats.anthropic_tokens.effective_total())
            ),
            Style::default().fg(EMBER),
        ),
        Span::styled(
            format!(
                "Google {} ({})  │ ",
                st.snap.stats.google_sessions,
                fmt_tokens(st.snap.stats.google_tokens.effective_total())
            ),
            Style::default().fg(ARCANE),
        ),
        lock_span,
    ];
    if st.focus_mode {
        spans.push(Span::styled(" │ ", Style::default().fg(MUTED)));
        spans.push(Span::styled(
            " FOCUS ",
            Style::default().fg(CYAN).add_modifier(Modifier::BOLD),
        ));
    }
    let line = Line::from(spans);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(BORDER));
    f.render_widget(Paragraph::new(line).block(block), area);
}
