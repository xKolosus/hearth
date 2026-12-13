use crate::state::{Tab, TuiState};
use chrono::Utc;
use hearth_core::{
    fmt_bytes, fmt_duration, fmt_relative, fmt_tokens, fmt_turn_secs, Provider, SessionStatus,
};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Cell, Clear, Gauge, Paragraph, Row, Table, Tabs, Wrap};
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
            draw_focus_switcher(f, cols[0], st);
            draw_right(f, cols[1], st);
        } else {
            draw_right(f, root[1], st);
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

        draw_left_rail(f, cols[0], st);
        draw_center(f, cols[1], st);
        draw_right(f, cols[2], st);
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

        draw_left_rail(f, cols[0], st);
        draw_center(f, cols[1], st);
    }

    let footer = Line::from(vec![
        Span::styled(" ", Style::default()),
        Span::styled(&st.status_line, Style::default().fg(MUTED)),
        Span::styled(
            format!(
                "   |   PQC ML-KEM-768+X25519   |   scan {:.1} ms   |   0 tok",
                st.snap.stats.scan_ms
            ),
            Style::default().fg(MUTED),
        ),
    ]);
    f.render_widget(Paragraph::new(footer), root[2]);

    if st.show_help {
        draw_help_overlay(f, f.area());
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
        Span::styled("Dual-Provider Party Deck  │  ", Style::default().fg(MUTED)),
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

fn draw_left_rail(f: &mut Frame, area: Rect, st: &TuiState) {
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
    f.render_widget(Paragraph::new(lines).block(repo_block), parts[0]);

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

fn draw_center(f: &mut Frame, area: Rect, st: &TuiState) {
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
                    .title(" Loot Gallery (Nano Banana) ")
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
                    let pcol = if c.provider == Provider::Anthropic { EMBER } else { ARCANE };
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
                    .title(" Active Territory Claims ")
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
                    let pcol = if s.provider == Provider::Anthropic { EMBER } else { ARCANE };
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
            f.render_widget(tbl, parts[1]);
        }
    }
}

fn sessions_header(st: &TuiState, count: usize) -> (String, Color) {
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

fn draw_focus_switcher(f: &mut Frame, area: Rect, st: &TuiState) {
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
            let pcol = if s.provider == Provider::Anthropic { EMBER } else { ARCANE };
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
    f.render_widget(Paragraph::new(lines).block(block), area);
}

fn draw_help_overlay(f: &mut Frame, area: Rect) {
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

fn draw_right(f: &mut Frame, area: Rect, st: &TuiState) {
    let parts = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(10), Constraint::Length(8)])
        .split(area);

    let dossier_text = if let Some(s) = st.selected_session() {
        let pcol = if s.provider == Provider::Anthropic { EMBER } else { ARCANE };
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

    let target_name = match st.target {
        1 => "Anthropic · Claude",
        2 => "Google · Neon",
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
        parts[1],
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;
    use hearth_core::{
        ActiveBuildLock, ActiveClaim, Artifact, QuotaEntry, QuotaInfo, RepoSummary, Session,
        Snapshot, SnapshotStats, TokenUsage,
    };
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;
    use std::path::PathBuf;

    fn render_to_string(st: &TuiState, width: u16, height: u16) -> String {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).expect("create test terminal");
        terminal.draw(|f| draw(f, st)).expect("draw tui frame");
        let buf = terminal.backend().buffer();
        let mut out = String::new();
        for y in 0..height {
            for x in 0..width {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    fn rich_dual_provider_snapshot() -> Snapshot {
        let now = Utc::now();
        let gallery = vec![
            Artifact {
                name: "p1_tree.png".into(),
                path: PathBuf::from(r"D:\code\parrots\assets\p1_tree.png"),
                repo_name: "parrots".into(),
                session_id: "agy-active-01".into(),
                size_bytes: 128_000,
            },
            Artifact {
                name: "panot_tile.png".into(),
                path: PathBuf::from(r"D:\code\parrots\assets\panot_tile.png"),
                repo_name: "parrots".into(),
                session_id: "agy-active-01".into(),
                size_bytes: 2_097_152,
            },
        ];

        let sessions = vec![
            Session {
                id: "agy-active-01".into(),
                provider: Provider::Google,
                model: "Gemini 4 Neon".into(),
                title: "Generate Moncada cypress lookdev".into(),
                repo_name: "parrots".into(),
                repo_root: Some(PathBuf::from(r"D:\code\parrots")),
                cwd: Some(PathBuf::from(r"D:\code\parrots")),
                branch: Some("master".into()),
                status: SessionStatus::Answering,
                last_role: "assistant".into(),
                last_message: "Streaming lime plaster normal map pass.".into(),
                updated_at: now - Duration::seconds(4),
                last_turn_secs: Some(7.5),
                active_secs: 240.0,
                turn_count: 8,
                tokens: TokenUsage {
                    input: 14_000,
                    output: 3_200,
                    thinking: 1_800,
                    cache_read: 22_000,
                    cache_creation: 0,
                },
                artifacts: gallery.clone(),
            },
            Session {
                id: "claude-edit-02".into(),
                provider: Provider::Anthropic,
                model: "Claude Opus 5.5".into(),
                title: "Wire foliage wind sway shader".into(),
                repo_name: "parrots".into(),
                repo_root: Some(PathBuf::from(r"D:\code\parrots")),
                cwd: Some(PathBuf::from(r"D:\code\parrots")),
                branch: Some("master".into()),
                status: SessionStatus::ToolUse("Edit".into()),
                last_role: "tool".into(),
                last_message: "Editing crates/world/src/foliage.rs".into(),
                updated_at: now - Duration::seconds(9),
                last_turn_secs: Some(12.3),
                active_secs: 510.0,
                turn_count: 15,
                tokens: TokenUsage {
                    input: 28_000,
                    output: 6_400,
                    thinking: 0,
                    cache_read: 85_000,
                    cache_creation: 2_600,
                },
                artifacts: Vec::new(),
            },
            Session {
                id: "claude-wait-03".into(),
                provider: Provider::Anthropic,
                model: "Claude Sonnet 4".into(),
                title: "Check search p95 reranker".into(),
                repo_name: "lore".into(),
                repo_root: Some(PathBuf::from(r"D:\code\lore")),
                cwd: Some(PathBuf::from(r"D:\code\lore")),
                branch: Some("main".into()),
                status: SessionStatus::Waiting,
                last_role: "user".into(),
                last_message: "Waiting for tool approval.".into(),
                updated_at: now - Duration::minutes(1),
                last_turn_secs: None,
                active_secs: 90.0,
                turn_count: 3,
                tokens: TokenUsage {
                    input: 4_000,
                    output: 900,
                    thinking: 0,
                    cache_read: 1_100,
                    cache_creation: 0,
                },
                artifacts: Vec::new(),
            },
            Session {
                id: "agy-err-04".into(),
                provider: Provider::Google,
                model: "Gemini 4 Flash".into(),
                title: "Run nightly eval check".into(),
                repo_name: "lore".into(),
                repo_root: Some(PathBuf::from(r"D:\code\lore")),
                cwd: Some(PathBuf::from(r"D:\code\lore")),
                branch: Some("main".into()),
                status: SessionStatus::Error("timeout".into()),
                last_role: "system".into(),
                last_message: "Request timed out.".into(),
                updated_at: now - Duration::minutes(6),
                last_turn_secs: Some(30.0),
                active_secs: 45.0,
                turn_count: 2,
                tokens: TokenUsage {
                    input: 1_500,
                    output: 200,
                    thinking: 0,
                    cache_read: 0,
                    cache_creation: 0,
                },
                artifacts: Vec::new(),
            },
        ];

        let repos = vec![
            RepoSummary {
                name: "parrots".into(),
                anthropic_count: 1,
                google_count: 1,
                active_anthropic: 1,
                active_google: 1,
                anthropic_tokens: 122_000,
                google_tokens: 41_000,
                active_secs: 750.0,
            },
            RepoSummary {
                name: "lore".into(),
                anthropic_count: 1,
                google_count: 1,
                active_anthropic: 1,
                active_google: 0,
                anthropic_tokens: 6_000,
                google_tokens: 1_700,
                active_secs: 135.0,
            },
        ];

        let claims = vec![
            ActiveClaim {
                repo: "parrots".into(),
                area: "crates/world/foliage".into(),
                provider: Provider::Anthropic,
                purpose: "Wind sway shader pass".into(),
                claimed_at: now - Duration::minutes(10),
            },
            ActiveClaim {
                repo: "parrots".into(),
                area: "crates/world/foliage/trees.rs".into(),
                provider: Provider::Google,
                purpose: "Overlap warning: tree LOD cards".into(),
                claimed_at: now - Duration::minutes(3),
            },
        ];

        let build_lock = Some(ActiveBuildLock {
            repo: "parrots".into(),
            provider: Provider::Anthropic,
            command: "cargo test -p world".into(),
            pid: 4242,
            acquired_at: now - Duration::seconds(20),
        });

        let google_quota = QuotaInfo {
            buckets: vec![
                QuotaEntry {
                    id: "gemini-5h".into(),
                    name: "Five Hour Limit".into(),
                    group: "Gemini Models".into(),
                    window: "5h".into(),
                    remaining_fraction: 0.66,
                    reset_time: Some(now + Duration::minutes(50)),
                },
                QuotaEntry {
                    id: "gemini-weekly".into(),
                    name: "Weekly Limit".into(),
                    group: "Gemini Models".into(),
                    window: "weekly".into(),
                    remaining_fraction: 0.93,
                    reset_time: Some(now + Duration::days(5)),
                },
            ],
            error: None,
        };

        Snapshot {
            stats: SnapshotStats {
                total_sessions: 4,
                anthropic_sessions: 2,
                google_sessions: 2,
                active_sessions: 3,
                anthropic_tokens: TokenUsage {
                    input: 32_000,
                    output: 7_300,
                    thinking: 0,
                    cache_read: 86_100,
                    cache_creation: 2_600,
                },
                google_tokens: TokenUsage {
                    input: 15_500,
                    output: 3_400,
                    thinking: 1_800,
                    cache_read: 22_000,
                    cache_creation: 0,
                },
                total_images: gallery.len(),
                scan_ms: 3.4,
            },
            sessions,
            repos,
            gallery,
            claims,
            build_lock,
            google_quota,
        }
    }

    #[test]
    fn renders_wide_layout_160x45_with_dual_provider_fixture() {
        let st = TuiState::new(rich_dual_provider_snapshot());
        let screen = render_to_string(&st, 160, 45);

        // Header: branding, dual-provider stats, and held Anvil lock
        assert!(screen.contains("HEARTH"));
        assert!(screen.contains("Dual-Provider Party Deck"));
        assert!(screen.contains("3 Active"));
        assert!(screen.contains("Anthropic 2"));
        assert!(screen.contains("Google 2"));
        assert!(screen.contains("ANVIL HELD: parrots"));

        // Left rail: repos + Google Mana quota gauges
        assert!(screen.contains("Repos [/]"));
        assert!(screen.contains("All Camps (4)"));
        assert!(screen.contains("parrots"));
        assert!(screen.contains("Google Mana"));
        assert!(screen.contains("5h: 66%"));
        assert!(screen.contains("Wk: 93%"));

        // Center: tabs + dual-provider rows with status badges
        assert!(screen.contains("1:Camp"));
        assert!(screen.contains("2:Anthropic"));
        assert!(screen.contains("3:Google"));
        assert!(screen.contains("4:Loot"));
        assert!(screen.contains("5:Claims"));
        assert!(screen.contains("Sessions (4) [j/k]"));
        assert!(screen.contains("AGY"));
        assert!(screen.contains("CLAUDE"));
        assert!(screen.contains("ANSWERING"));
        assert!(screen.contains("TOOL:Edit"));
        assert!(screen.contains("WAITING"));
        assert!(screen.contains("ERROR"));

        // Right pane: Dossier + Composer
        assert!(screen.contains("Dossier"));
        assert!(screen.contains("Gemini 4 Neon"));
        assert!(screen.contains("Latest message:"));
        assert!(screen.contains("Streaming lime plaster normal map pass."));
        assert!(screen.contains("Composer [Reply Selected] [i/t/h]"));

        // Footer
        assert!(screen.contains("PQC ML-KEM-768+X25519"));
        assert!(screen.contains("3.4 ms"));
        assert!(screen.contains("0 tok"));
    }

    #[test]
    fn renders_compact_layout_80x24_without_panicking() {
        let st = TuiState::new(rich_dual_provider_snapshot());
        let screen = render_to_string(&st, 80, 24);

        assert!(screen.contains("HEARTH"));
        assert!(screen.contains("Repos"));
        assert!(screen.contains("Dossier"));
        assert!(screen.contains("Composer"));

        // Also verify extreme small terminal size renders without panicking
        let tiny = render_to_string(&st, 40, 12);
        assert!(!tiny.is_empty());
    }

    #[test]
    fn renders_claims_tab_and_loot_gallery_tab() {
        let mut st = TuiState::new(rich_dual_provider_snapshot());

        st.tab = Tab::Claims;
        let claims_screen = render_to_string(&st, 160, 45);
        assert!(claims_screen.contains("Active Territory Claims"));
        assert!(claims_screen.contains("crates/world/foliage"));
        assert!(claims_screen.contains("Overlap warning"));
        assert!(claims_screen.contains("CLAUDE"));
        assert!(claims_screen.contains("AGY"));

        st.tab = Tab::Loot;
        let loot_screen = render_to_string(&st, 160, 45);
        assert!(loot_screen.contains("Loot Gallery (Nano Banana)"));
        assert!(loot_screen.contains("p1_tree.png"));
        assert!(loot_screen.contains("panot_tile.png"));
        assert!(loot_screen.contains("125 KB"));
        assert!(loot_screen.contains("2.0 MB"));
    }

    #[test]
    fn renders_provider_filtered_tabs_and_empty_states() {
        let mut st = TuiState::new(rich_dual_provider_snapshot());

        st.tab = Tab::Anthropic;
        let anth_screen = render_to_string(&st, 160, 45);
        assert!(anth_screen.contains("Sessions (2) [j/k]"));
        assert!(anth_screen.contains("TOOL:Edit"));
        assert!(!anth_screen.contains("ANSWERING"));

        st.tab = Tab::Google;
        let goog_screen = render_to_string(&st, 160, 45);
        assert!(goog_screen.contains("Sessions (2) [j/k]"));
        assert!(goog_screen.contains("ANSWERING"));
        assert!(!goog_screen.contains("TOOL:Edit"));

        // Empty snapshot renders free lock, quota prompt, zero sessions, and empty dossier
        let empty = TuiState::new(Snapshot {
            sessions: Vec::new(),
            repos: Vec::new(),
            gallery: Vec::new(),
            claims: Vec::new(),
            build_lock: None,
            google_quota: QuotaInfo::default(),
            stats: SnapshotStats::default(),
        });
        let empty_screen = render_to_string(&empty, 160, 45);
        assert!(empty_screen.contains("ANVIL FREE"));
        assert!(empty_screen.contains("Press [r] to poll"));
        assert!(empty_screen.contains("agy usage --json"));
        assert!(empty_screen.contains("Sessions (0) [j/k]"));
        assert!(empty_screen.contains("No session selected"));
    }

    #[test]
    fn renders_active_composer_all_targets_and_draft_text() {
        let mut st = TuiState::new(rich_dual_provider_snapshot());
        st.composing = true;

        let expected_titles = [
            (0, "Composer [Reply Selected] [i/t/h]"),
            (1, "Composer [Anthropic · Claude] [i/t/h]"),
            (2, "Composer [Google · Neon] [i/t/h]"),
            (3, "Composer [Google · Nano Banana] [i/t/h]"),
        ];
        for (target, title) in expected_titles {
            st.target = target;
            let screen = render_to_string(&st, 160, 45);
            assert!(
                screen.contains(title),
                "expected composer title `{title}` for target {target}"
            );
            assert!(screen.contains("Type prompt, Enter to send"));
        }

        // Non-empty draft text replaces placeholder in composer box
        st.composer = "Audit foliage wind shader".into();
        let screen = render_to_string(&st, 160, 45);
        assert!(screen.contains("Audit foliage wind shader"));
        assert!(!screen.contains("Type prompt, Enter to send"));
    }

    #[test]
    fn renders_focus_mode_wide_compact_and_full_width_without_panicking() {
        let mut st = TuiState::new(rich_dual_provider_snapshot());
        st.focus_mode = true;

        // 160x45 Focus Mode with 30/70 switcher + Focus Dossier
        let wide = render_to_string(&st, 160, 45);
        assert!(wide.contains("FOCUS"));
        assert!(!wide.contains("Repos [/]"));
        assert!(wide.contains("Focus Dossier [f/b]"));
        assert!(wide.contains("Generate Moncada cypress lookdev"));
        assert!(wide.contains("p1_tree.png"));
        assert!(wide.contains("Composer [Reply Selected]"));

        // 80x24 compact Focus Mode
        let compact = render_to_string(&st, 80, 24);
        assert!(compact.contains("HEARTH"));
        assert!(!compact.contains("Repos [/]"));
        assert!(compact.contains("Focus Dossier"));
        assert!(compact.contains("Composer"));

        // Full-width 100% chat Focus Mode (`b` hides compact sidebar)
        st.show_dossier = false;
        let full = render_to_string(&st, 160, 45);
        assert!(full.contains("Focus Dossier [f/b]"));
        assert!(full.contains("Streaming lime plaster normal map pass."));
        assert!(!full.contains("Sessions (4)"));

        // Board mode with collapsed dossier (`b`) hides Dossier while keeping Repos + Sessions
        st.focus_mode = false;
        st.show_dossier = false;
        let board_no_dossier = render_to_string(&st, 160, 45);
        assert!(board_no_dossier.contains("Repos [/]"));
        assert!(board_no_dossier.contains("Sessions (4) [j/k]"));
        assert!(!board_no_dossier.contains("Latest message:"));
    }

    #[test]
    fn renders_help_overlay_and_active_search_and_active_only_banners() {
        let mut st = TuiState::new(rich_dual_provider_snapshot());

        // Live search + active-only pill in Sessions header
        st.search_query = "parrots".into();
        st.active_only = true;
        let filtered = render_to_string(&st, 160, 45);
        assert!(filtered.contains("filter: \"parrots\" [Esc clear]"));
        assert!(filtered.contains("[ACTIVE ONLY]"));
        assert!(filtered.contains("Sessions (2)"));

        // Active typing search cursor
        st.search_active = true;
        let typing = render_to_string(&st, 160, 45);
        assert!(typing.contains("filter: \"parrots_\" [Enter keep · Esc clear]"));

        // Help / Command Palette modal renders cleanly across wide, compact, and tiny terminals
        st.search_active = false;
        st.show_help = true;
        let help_wide = render_to_string(&st, 160, 45);
        assert!(help_wide.contains("Hearth Help & Command Palette"));
        assert!(help_wide.contains("/handoff"));
        assert!(help_wide.contains("/new <g|c> <p>"));
        assert!(help_wide.contains("/claim"));
        assert!(help_wide.contains("/unlock"));

        let help_compact = render_to_string(&st, 80, 24);
        assert!(help_compact.contains("Hearth Help & Command Palette"));

        let help_tiny = render_to_string(&st, 40, 12);
        assert!(!help_tiny.is_empty());
    }
}
