use super::overlays::{draw_composer, sessions_header};
use super::{provider_color, ARCANE, BORDER, CYAN, EMBER, EMERALD, GOLD, INK, MUTED, RUBY};
use crate::state::{Tab, TuiState};
use chrono::Utc;
use hearth_core::{
    fmt_bytes, fmt_duration, fmt_relative, fmt_tokens, fmt_turn_secs, SessionStatus,
};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Cell, Gauge, Paragraph, Row, Table, TableState, Tabs, Wrap};
use ratatui::Frame;

pub(super) fn draw_left_rail(f: &mut Frame, area: Rect, st: &TuiState) {
    let parts = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(8), Constraint::Length(8)])
        .split(area);

    let mut lines = Vec::new();
    let all_style = if st.repo_idx == 0 {
        Style::default().fg(INK).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(MUTED)
    };
    lines.push(Line::from(Span::styled(
        format!(
            "{} All Camps ({})",
            if st.repo_idx == 0 { "▸" } else { " " },
            st.snap.sessions.len()
        ),
        all_style,
    )));
    for (i, rg) in st.snap.repos.iter().enumerate() {
        let sel = st.repo_idx == i + 1;
        lines.push(Line::from(vec![
            Span::styled(if sel { "▸ " } else { "  " }, Style::default().fg(ARCANE)),
            Span::styled(
                "●",
                Style::default().fg(if rg.active_anthropic > 0 { EMBER } else { BORDER }),
            ),
            Span::styled(
                "● ",
                Style::default().fg(if rg.active_google > 0 { ARCANE } else { BORDER }),
            ),
            Span::styled(
                rg.name.clone(),
                if sel {
                    Style::default().fg(INK).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(INK)
                },
            ),
            Span::styled(
                format!(" {}/{}", rg.anthropic_count, rg.google_count),
                Style::default().fg(MUTED),
            ),
        ]));
    }
    let repo_block = Block::default()
        .title(" Repos [/] ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(BORDER));
    let top = scroll_to(st.repo_idx, 1, parts[0].height);
    f.render_widget(Paragraph::new(lines).block(repo_block).scroll((top, 0)), parts[0]);

    let qblock = Block::default()
        .title(" Google Mana ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(BORDER));
    let inner = qblock.inner(parts[1]);
    f.render_widget(qblock, parts[1]);
    if let Some(b5) = st.snap.google_quota.buckets.iter().find(|b| b.id == "gemini-5h") {
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(2), Constraint::Length(2), Constraint::Min(1)])
            .split(inner);
        let pct5 = (b5.remaining_fraction * 100.0).round() as u16;
        f.render_widget(
            Gauge::default()
                .gauge_style(Style::default().fg(ARCANE))
                .percent(pct5.min(100))
                .label(format!("5h: {pct5}%")),
            rows[0],
        );
        if let Some(bw) = st.snap.google_quota.buckets.iter().find(|b| b.id == "gemini-weekly") {
            let pctw = (bw.remaining_fraction * 100.0).round() as u16;
            f.render_widget(
                Gauge::default()
                    .gauge_style(Style::default().fg(EMERALD))
                    .percent(pctw.min(100))
                    .label(format!("Wk: {pctw}%")),
                rows[1],
            );
        }
    } else {
        f.render_widget(
            Paragraph::new("Press [r] to poll\nagy usage --json").style(Style::default().fg(MUTED)),
            inner,
        );
    }
}

pub(super) fn draw_center(f: &mut Frame, area: Rect, st: &TuiState) {
    let parts = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Min(6)])
        .split(area);

    let titles = vec!["1:Camp", "2:Anthropic", "3:Google", "4:Loot", "5:Claims"];
    let tabs = Tabs::new(titles)
        .select(st.tab.idx())
        .highlight_style(Style::default().fg(ARCANE).add_modifier(Modifier::BOLD))
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(BORDER)),
        );
    f.render_widget(tabs, parts[0]);

    let now = Utc::now();
    match st.tab {
        Tab::Loot => {
            let rows: Vec<Row> = st
                .snap
                .gallery
                .iter()
                .map(|a| {
                    Row::new(vec![
                        Cell::from(a.name.clone()).style(Style::default().fg(INK)),
                        Cell::from(a.repo_name.clone()).style(Style::default().fg(ARCANE)),
                        Cell::from(fmt_bytes(a.size_bytes)).style(Style::default().fg(MUTED)),
                        Cell::from(a.path.display().to_string()).style(Style::default().fg(MUTED)),
                    ])
                })
                .collect();
            let tbl = Table::new(
                rows,
                [
                    Constraint::Length(24),
                    Constraint::Length(14),
                    Constraint::Length(10),
                    Constraint::Min(20),
                ],
            )
            .header(
                Row::new(["Asset", "Repo", "Size", "Path"])
                    .style(Style::default().fg(MUTED).add_modifier(Modifier::BOLD)),
            )
            .block(
                Block::default()
                    .title(count_title("Loot Gallery (Nano Banana)", st.snap.gallery.len(), parts[1].height))
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(BORDER)),
            );
            f.render_widget(tbl, parts[1]);
        }
        Tab::Claims => {
            let rows: Vec<Row> = st
                .snap
                .claims
                .iter()
                .map(|c| {
                    let pcol = provider_color(c.provider);
                    Row::new(vec![
                        Cell::from(c.provider.short_tag()).style(Style::default().fg(pcol)),
                        Cell::from(c.repo.clone()).style(Style::default().fg(INK)),
                        Cell::from(c.area.clone()).style(Style::default().fg(CYAN)),
                        Cell::from(c.purpose.clone()).style(Style::default().fg(MUTED)),
                    ])
                })
                .collect();
            let tbl = Table::new(
                rows,
                [
                    Constraint::Length(8),
                    Constraint::Length(16),
                    Constraint::Length(24),
                    Constraint::Min(18),
                ],
            )
            .header(
                Row::new(["Prov", "Repo", "Area", "Purpose"])
                    .style(Style::default().fg(MUTED).add_modifier(Modifier::BOLD)),
            )
            .block(
                Block::default()
                    .title(count_title("Active Territory Claims", st.snap.claims.len(), parts[1].height))
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(BORDER)),
            );
            f.render_widget(tbl, parts[1]);
        }
        _ => {
            let vis = st.visible_sessions();
            let rows: Vec<Row> = vis
                .iter()
                .enumerate()
                .map(|(i, s)| {
                    let pcol = provider_color(s.provider);
                    let scol = match s.status {
                        SessionStatus::Answering => EMERALD,
                        SessionStatus::ToolUse(_) => CYAN,
                        SessionStatus::Waiting => GOLD,
                        SessionStatus::Error(_) => RUBY,
                        SessionStatus::Idle => MUTED,
                    };
                    let base = if i == st.session_idx {
                        Style::default().bg(Color::Rgb(30, 38, 54))
                    } else {
                        Style::default()
                    };
                    Row::new(vec![
                        Cell::from(s.provider.short_tag())
                            .style(Style::default().fg(pcol).add_modifier(Modifier::BOLD)),
                        Cell::from(s.status.badge()).style(Style::default().fg(scol)),
                        Cell::from(s.repo_name.clone()).style(Style::default().fg(INK)),
                        Cell::from(s.model.clone()).style(Style::default().fg(MUTED)),
                        Cell::from(s.title.clone()).style(Style::default().fg(INK)),
                        Cell::from(fmt_tokens(s.tokens.effective_total()))
                            .style(Style::default().fg(INK)),
                        Cell::from(fmt_relative(s.updated_at, now))
                            .style(Style::default().fg(MUTED)),
                    ])
                    .style(base)
                })
                .collect();

            let (title, border_col) = sessions_header(st, vis.len());
            let tbl = Table::new(
                rows,
                [
                    Constraint::Length(7),
                    Constraint::Length(10),
                    Constraint::Length(14),
                    Constraint::Length(18),
                    Constraint::Min(18),
                    Constraint::Length(7),
                    Constraint::Length(9),
                ],
            )
            .header(
                Row::new(["Prov", "State", "Repo", "Model", "Session", "Tok", "When"])
                    .style(Style::default().fg(MUTED).add_modifier(Modifier::BOLD)),
            )
            .block(
                Block::default()
                    .title(title)
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(border_col)),
            );
            // Scrolled so the chosen session shows.
            let mut at = TableState::default().with_selected(Some(st.session_idx).filter(|&i| i < vis.len()));
            f.render_stateful_widget(tbl, parts[1], &mut at);
        }
    }
}

pub(super) fn draw_focus_switcher(f: &mut Frame, area: Rect, st: &TuiState) {
    let vis = st.visible_sessions();
    let (title, border_col) = sessions_header(st, vis.len());
    let mut lines = Vec::new();
    if vis.is_empty() {
        lines.push(Line::from(Span::styled(
            "No matching sessions",
            Style::default().fg(MUTED),
        )));
    } else {
        for (i, s) in vis.iter().enumerate() {
            let pcol = provider_color(s.provider);
            let scol = match s.status {
                SessionStatus::Answering => EMERALD,
                SessionStatus::ToolUse(_) => CYAN,
                SessionStatus::Waiting => GOLD,
                SessionStatus::Error(_) => RUBY,
                SessionStatus::Idle => MUTED,
            };
            let selected = i == st.session_idx;
            let row_bg = if selected {
                Style::default().bg(Color::Rgb(30, 38, 54))
            } else {
                Style::default()
            };
            lines.push(
                Line::from(vec![
                    Span::styled(if selected { "▸ " } else { "  " }, Style::default().fg(CYAN)),
                    Span::styled(
                        format!("{} ", s.provider.short_tag()),
                        Style::default().fg(pcol).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(s.status.badge(), Style::default().fg(scol)),
                    Span::styled(format!(" · {}", s.repo_name), Style::default().fg(MUTED)),
                ])
                .style(row_bg),
            );
            lines.push(
                Line::from(vec![
                    Span::styled("  ", Style::default()),
                    Span::styled(
                        s.title.clone(),
                        if selected {
                            Style::default().fg(INK).add_modifier(Modifier::BOLD)
                        } else {
                            Style::default().fg(INK)
                        },
                    ),
                ])
                .style(row_bg),
            );
        }
    }
    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(Style::default().fg(border_col));
    let top = scroll_to(st.session_idx, 2, area.height);
    f.render_widget(Paragraph::new(lines).block(block).scroll((top, 0)), area);
}

/// The first line to draw so that row `at`, `lines` tall, shows in a framed box `height` tall.
fn scroll_to(at: usize, lines: usize, height: u16) -> u16 {
    let view = usize::from(height.saturating_sub(2));
    ((at + 1) * lines).saturating_sub(view).try_into().unwrap_or(u16::MAX)
}

/// A table's title; it says so when the box (its frame and header take three lines) cannot hold every row.
fn count_title(name: &str, rows: usize, height: u16) -> String {
    let view = usize::from(height.saturating_sub(3));
    if rows > view {
        format!(" {name} · first {view} of {rows} ")
    } else {
        format!(" {name} ")
    }
}

pub(super) fn draw_right(f: &mut Frame, area: Rect, st: &TuiState) {
    let parts = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(10), Constraint::Length(8)])
        .split(area);

    let dossier_text = if let Some(s) = st.selected_session() {
        let pcol = provider_color(s.provider);
        let mut lines = vec![
            Line::from(vec![
                Span::styled(
                    format!("{} ", s.provider.short_tag()),
                    Style::default().fg(pcol).add_modifier(Modifier::BOLD),
                ),
                Span::styled(&s.model, Style::default().fg(INK).add_modifier(Modifier::BOLD)),
            ]),
            Line::from(Span::styled(
                format!(
                    "repo: {}  branch: {}  id: {}",
                    s.repo_name,
                    s.branch.as_deref().unwrap_or("—"),
                    s.short_id()
                ),
                Style::default().fg(MUTED),
            )),
            Line::from(Span::styled(
                format!(
                    "tok: {} (in {} / out {} / cache {})",
                    fmt_tokens(s.tokens.effective_total()),
                    fmt_tokens(s.tokens.input),
                    fmt_tokens(s.tokens.output),
                    fmt_tokens(s.tokens.cache_read)
                ),
                Style::default().fg(INK),
            )),
            Line::from(Span::styled(
                format!(
                    "turn: {}  active: {}  turns: {}",
                    fmt_turn_secs(s.last_turn_secs),
                    fmt_duration(s.active_secs),
                    s.turn_count
                ),
                Style::default().fg(EMERALD),
            )),
            Line::from(""),
        ];
        if st.focus_mode {
            lines.push(Line::from(vec![
                Span::styled("Session: ", Style::default().fg(MUTED).add_modifier(Modifier::BOLD)),
                Span::styled(s.title.clone(), Style::default().fg(INK).add_modifier(Modifier::BOLD)),
            ]));
            lines.push(Line::from(""));
        }
        lines.push(Line::from(Span::styled(
            "Latest message:",
            Style::default().fg(MUTED).add_modifier(Modifier::BOLD),
        )));
        lines.push(Line::from(Span::styled(s.last_message.clone(), Style::default().fg(INK))));
        if st.focus_mode && !s.artifacts.is_empty() {
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                format!("Artifacts ({}):", s.artifacts.len()),
                Style::default().fg(MUTED).add_modifier(Modifier::BOLD),
            )));
            for a in &s.artifacts {
                lines.push(Line::from(Span::styled(
                    format!("  • {} ({})", a.name, fmt_bytes(a.size_bytes)),
                    Style::default().fg(CYAN),
                )));
            }
        }
        lines
    } else {
        vec![Line::from(Span::styled("No session selected", Style::default().fg(MUTED)))]
    };

    let dblock = Block::default()
        .title(if st.focus_mode {
            " Focus Dossier [f/b] "
        } else {
            " Dossier "
        })
        .borders(Borders::ALL)
        .border_style(Style::default().fg(if st.focus_mode { CYAN } else { BORDER }));
    f.render_widget(
        Paragraph::new(dossier_text).wrap(Wrap { trim: true }).block(dblock),
        parts[0],
    );

    draw_composer(f, parts[1], st);
}
