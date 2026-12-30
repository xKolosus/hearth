//! Per-provider `/` slash-command autocomplete popup above the composer.
//!
//! Triggers whenever the user types `/` at the start of the composer or after whitespace anywhere in the middle
//! (ignoring URLs/paths containing a second `/`), filters built-in provider commands plus read-only discovered
//! project/user skills and commands, and completes with `Tab`, `Enter`, or a click.

use crate::theme::{fonts, Palette, POPOVER_BG, POPOVER_BORDER, RADII, TEXT_SECONDARY, TEXT_UI};
use hearth_core::Provider;
use hyperpane::widgets::{Align, Ellipsis, Id, Key, Label, Len, Overlay, Style, Ui, UiEvent};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const POP_W: f32 = 340.0;
const ROW_H: f32 = 28.0;
const MAX_VISIBLE_ROWS: usize = 8;
const CACHE_TTL: Duration = Duration::from_secs(30);
const MAX_DISCOVERED_PER_DIR: usize = 40;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlashCmd {
    /// Leading slash included, e.g. `"/compact"`.
    pub name: String,
    pub detail: String,
    pub section: &'static str,
}

/// Returns `(byte_start_of_slash, query_after_slash)` when the composer's trailing token is an active `/` command.
/// Works at the start of the input (`"/pl"`) or in the middle after whitespace (`"please run /rev"`).
/// Ignores URLs or multi-segment paths containing a second `/` (`"https://a/b"`, `"/usr/bin"`).
pub fn active_slash_token(text: &str) -> Option<(usize, &str)> {
    let start = text
        .rfind(char::is_whitespace)
        .map(|idx| idx + text[idx..].chars().next().map_or(1, char::len_utf8))
        .unwrap_or(0);
    let token = &text[start..];
    let query = token.strip_prefix('/')?;
    if query.contains('/') || query.contains('\\') {
        return None;
    }
    Some((start, query))
}

/// Replaces the active `/...` token starting at `token_start` with `cmd` followed by a trailing space.
pub fn apply_completion(text: &str, token_start: usize, cmd: &str) -> String {
    let prefix = text.get(..token_start).unwrap_or("");
    format!("{prefix}{cmd} ")
}

/// Built-in commands for `provider` plus read-only discovered project & user commands/skills.
pub fn commands_for(provider: Provider, project_dir: Option<&Path>, home: Option<&Path>) -> Vec<SlashCmd> {
    let mut out = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut push_unique = |cmd: SlashCmd| {
        if seen.insert(cmd.name.to_ascii_lowercase()) {
            out.push(cmd);
        }
    };

    // 1. Project-local commands & skills first (highest priority, read-only).
    if let Some(proj) = project_dir {
        match provider {
            Provider::Anthropic => {
                for c in scan_md_commands(&proj.join(".claude").join("commands"), "Project") {
                    push_unique(c);
                }
                for c in scan_skill_dirs(&proj.join(".claude").join("skills"), "Project") {
                    push_unique(c);
                }
            }
            Provider::Google => {
                for c in scan_md_commands(&proj.join(".agent").join("workflows"), "Project") {
                    push_unique(c);
                }
                for c in scan_skill_dirs(&proj.join(".agents").join("skills"), "Project") {
                    push_unique(c);
                }
                for c in scan_skill_dirs(&proj.join("skills"), "Project") {
                    push_unique(c);
                }
            }
            Provider::OpenCode => {
                for c in scan_md_commands(&proj.join(".opencode").join("commands"), "Project") {
                    push_unique(c);
                }
                for c in scan_skill_dirs(&proj.join(".opencode").join("skills"), "Project") {
                    push_unique(c);
                }
            }
            _ => {}
        }
    }

    // 2. User-level commands & skills (read-only).
    if let Some(home) = home {
        match provider {
            Provider::Anthropic => {
                for c in scan_md_commands(&home.join(".claude").join("commands"), "Skills") {
                    push_unique(c);
                }
                for c in scan_skill_dirs(&home.join(".claude").join("skills"), "Skills") {
                    push_unique(c);
                }
            }
            Provider::Google => {
                for c in scan_skill_dirs(&home.join(".gemini").join("antigravity").join("skills"), "Skills") {
                    push_unique(c);
                }
            }
            Provider::OpenCode => {
                for c in scan_md_commands(&home.join(".config").join("opencode").join("commands"), "Skills") {
                    push_unique(c);
                }
            }
            _ => {}
        }
    }

    // 3. Built-in commands for the active provider.
    for (name, detail) in builtin_commands(provider) {
        push_unique(SlashCmd {
            name: name.to_string(),
            detail: detail.to_string(),
            section: "Built-in",
        });
    }
    out
}

fn builtin_commands(provider: Provider) -> &'static [(&'static str, &'static str)] {
    match provider {
        Provider::Anthropic => &[
            ("/compact", "Summarize conversation to free context"),
            ("/clear", "Clear conversation history"),
            ("/plan", "Plan changes before editing"),
            ("/review", "Review current changes"),
            ("/cost", "Show session token usage and cost"),
            ("/model", "Switch or inspect the active model"),
            ("/init", "Initialize CLAUDE.md for this project"),
            ("/memory", "View or edit project memory"),
            ("/doctor", "Check Claude Code installation"),
            ("/status", "Show session status"),
            ("/help", "List available Claude commands"),
        ],
        Provider::Google => &[
            ("/plan", "Step-by-step planning before editing"),
            ("/goal", "Run thoroughly until the goal is achieved"),
            ("/compact", "Summarize conversation to free context"),
            ("/boost", "Deep thinking and rigorous verification"),
            ("/grill-me", "Interactive interview to resolve design decisions"),
            ("/teamwork", "Coordinate multiple agents on a large task"),
            ("/learn", "Save a lesson or rule for future tasks"),
            ("/browser", "Browse or interact with web applications"),
            ("/schedule", "Run a recurring schedule or timer"),
        ],
        Provider::OpenCode => &[
            ("/compact", "Summarize conversation to free context"),
            ("/clear", "Start a fresh conversation"),
            ("/models", "List or switch available models"),
            ("/undo", "Undo the last change"),
            ("/redo", "Redo the last undone change"),
            ("/init", "Initialize project instructions"),
            ("/share", "Share the current session"),
            ("/help", "Show OpenCode commands"),
        ],
        _ => &[
            ("/plan", "Ask for a step-by-step plan first"),
            ("/new", "Start a fresh chat"),
            ("/clear", "Clear the current draft"),
            ("/model", "Pick another model or provider"),
        ],
    }
}

fn scan_md_commands(dir: &Path, section: &'static str) -> Vec<SlashCmd> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten().take(MAX_DISCOVERED_PER_DIR) {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("md") || !path.is_file() {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()).map(str::trim) else {
            continue;
        };
        if stem.is_empty() || stem.contains(char::is_whitespace) {
            continue;
        }
        let detail = read_description(&path).unwrap_or_else(|| "Custom command".to_string());
        out.push(SlashCmd { name: format!("/{stem}"), detail, section });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn scan_skill_dirs(dir: &Path, section: &'static str) -> Vec<SlashCmd> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten().take(MAX_DISCOVERED_PER_DIR) {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let skill_md = path.join("SKILL.md");
        if !skill_md.is_file() {
            continue;
        }
        let Some(folder) = path.file_name().and_then(|s| s.to_str()).map(str::trim) else {
            continue;
        };
        if folder.is_empty() || folder.contains(char::is_whitespace) {
            continue;
        }
        let detail = read_description(&skill_md).unwrap_or_else(|| "Skill".to_string());
        out.push(SlashCmd { name: format!("/{folder}"), detail, section });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Reads at most 1 KB from a skill/command markdown file to extract a short plain description.
fn read_description(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).ok()?;
    let mut buf = vec![0u8; 1024];
    let n = f.read(&mut buf).ok()?;
    let text = std::str::from_utf8(&buf[..n]).ok()?;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("description:") {
            let clean = rest.trim().trim_matches('"').trim_matches('\'').trim();
            if !clean.is_empty() {
                return Some(hearth_core::truncate_clean(clean, 64));
            }
        }
    }
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed == "---" || trimmed.starts_with("name:") {
            continue;
        }
        let clean = trimmed.trim_start_matches(['#', ' ']).trim();
        if !clean.is_empty() {
            return Some(hearth_core::truncate_clean(clean, 64));
        }
    }
    None
}

/// Filters `all` by `query` (case-insensitive), ranking prefix matches on the command name first, then substring
/// matches on the command name, then description matches once the query is at least 3 characters long.
pub fn filter_commands<'a>(all: &'a [SlashCmd], query: &str) -> Vec<&'a SlashCmd> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return all.iter().collect();
    }
    let mut prefix = Vec::new();
    let mut name_sub = Vec::new();
    let mut detail_sub = Vec::new();
    for cmd in all {
        let bare = cmd.name.trim_start_matches('/').to_ascii_lowercase();
        if bare.starts_with(&q) {
            prefix.push(cmd);
        } else if bare.contains(&q) {
            name_sub.push(cmd);
        } else if q.len() >= 3 && cmd.detail.to_ascii_lowercase().contains(&q) {
            detail_sub.push(cmd);
        }
    }
    prefix.extend(name_sub);
    prefix.extend(detail_sub);
    prefix
}

struct OpenState {
    overlay: Id,
    rows: Vec<(Id, SlashCmd)>,
    selected: usize,
    token_start: usize,
}

#[derive(Default)]
pub struct SlashPopup {
    open: Option<OpenState>,
    dismissed_text: Option<String>,
    cache: Option<(Provider, Option<PathBuf>, Instant, Vec<SlashCmd>)>,
}

impl SlashPopup {
    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    pub fn close(&mut self, ui: &mut Ui) {
        if let Some(st) = self.open.take() {
            ui.remove_overlay(st.overlay);
        }
    }

    /// Synchronizes the `/` popup with the composer's current text, active provider, and project folder.
    pub fn sync(
        &mut self,
        ui: &mut Ui,
        composer: Id,
        provider: Provider,
        project_dir: Option<&Path>,
        p: &Palette,
    ) {
        let text = ui.field_text(composer).to_string();
        if self.dismissed_text.as_deref() == Some(text.as_str()) {
            return;
        }
        self.dismissed_text = None;

        let Some((token_start, query)) = active_slash_token(&text) else {
            self.close(ui);
            return;
        };

        let all = self.cached_commands(provider, project_dir);
        let matches: Vec<SlashCmd> = filter_commands(&all, query).into_iter().cloned().collect();
        if matches.is_empty() {
            self.close(ui);
            return;
        }

        let prev_selected = self
            .open
            .as_ref()
            .and_then(|st| st.rows.get(st.selected).map(|(_, c)| c.name.clone()));
        let selected = prev_selected
            .as_deref()
            .and_then(|name| matches.iter().position(|c| c.name == name))
            .unwrap_or(0);

        self.rebuild(ui, composer, token_start, matches, selected, p);
    }

    /// Handles keyboard navigation (`Up`, `Down`, `Tab`, `Enter`, `Escape`) while the popup is open.
    /// Returns `true` when the key was consumed by the popup.
    pub fn key(&mut self, ui: &mut Ui, composer: Id, key: Key, p: &Palette) -> bool {
        let Some(st) = self.open.as_mut() else {
            return false;
        };
        if st.rows.is_empty() {
            return false;
        }
        match key {
            Key::Escape => {
                self.dismissed_text = Some(ui.field_text(composer).to_string());
                self.close(ui);
                ui.focus(Some(composer), false);
                true
            }
            Key::Down => {
                st.selected = (st.selected + 1) % st.rows.len();
                self.paint_selection(ui, p);
                true
            }
            Key::Up => {
                st.selected = if st.selected == 0 { st.rows.len() - 1 } else { st.selected - 1 };
                self.paint_selection(ui, p);
                true
            }
            Key::Tab | Key::Enter => {
                let chosen = st.rows[st.selected].1.name.clone();
                let start = st.token_start;
                self.finish_completion(ui, composer, start, &chosen);
                true
            }
            _ => false,
        }
    }

    /// Handles clicks on popup rows or clicking outside the popup. Returns `true` when consumed.
    pub fn handle_event(&mut self, ui: &mut Ui, composer: Id, ev: &UiEvent) -> bool {
        let Some(st) = &self.open else {
            return false;
        };
        match ev {
            UiEvent::Closed(id) if *id == st.overlay => {
                self.dismissed_text = Some(ui.field_text(composer).to_string());
                self.close(ui);
                true
            }
            UiEvent::Clicked(id) => {
                let found = st.rows.iter().find(|(row_id, _)| row_id == id).map(|(_, cmd)| (st.token_start, cmd.name.clone()));
                if let Some((start, chosen)) = found {
                    self.finish_completion(ui, composer, start, &chosen);
                    return true;
                }
                false
            }
            _ => false,
        }
    }

    fn finish_completion(&mut self, ui: &mut Ui, composer: Id, token_start: usize, cmd: &str) {
        let cur = ui.field_text(composer).to_string();
        let updated = apply_completion(&cur, token_start, cmd);
        self.close(ui);
        ui.set_field_text(composer, &updated);
        ui.focus(Some(composer), false);
    }

    fn cached_commands(&mut self, provider: Provider, project_dir: Option<&Path>) -> Vec<SlashCmd> {
        let dir_buf = project_dir.map(Path::to_path_buf);
        if let Some((p, ref d, at, ref list)) = self.cache {
            if p == provider && *d == dir_buf && at.elapsed() < CACHE_TTL {
                return list.clone();
            }
        }
        let home = if cfg!(test) {
            None
        } else {
            std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
        };
        let list = commands_for(provider, project_dir, home.as_deref());
        self.cache = Some((provider, dir_buf, Instant::now(), list.clone()));
        list
    }

    fn rebuild(&mut self, ui: &mut Ui, composer: Id, token_start: usize, items: Vec<SlashCmd>, selected: usize, p: &Palette) {
        self.close(ui);
        let f = fonts();
        let visible = items.len().min(MAX_VISIBLE_ROWS);
        let list_h = visible as f32 * (ROW_H + 1.0);
        let scrolls = items.len() > MAX_VISIBLE_ROWS;
        let overlay = ui.overlay(
            Overlay::popup(composer),
            Style::new()
                .w(Len::Px(POP_W))
                .pad_all(4.0)
                .radius(RADII.card)
                .fill(POPOVER_BG)
                .border(1.0, POPOVER_BORDER),
        );
        ui.set_name(overlay, "Slash commands");
        let list = ui.list(
            overlay,
            Style::new()
                .w(Len::Fill(1.0))
                .h(Len::Px(list_h))
                .gap(1.0)
                .pad(0.0, 0.0, if scrolls { crate::theme::SCROLL_CLEARANCE } else { 0.0 }, 0.0),
        );
        let mut rows = Vec::with_capacity(items.len());
        for (i, cmd) in items.into_iter().enumerate() {
            let row = ui.row(
                list,
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Px(ROW_H))
                    .pad(8.0, 0.0, 8.0, 0.0)
                    .gap(8.0)
                    .cross(Align::Center)
                    .radius(RADII.control)
                    .fill(if i == selected { p.selection } else { hyperpane::Color::TRANSPARENT })
                    .clickable(),
            );
            ui.set_name(row, &format!("{} — {}", cmd.name, cmd.detail));
            ui.text(row, Label::new(&cmd.name, f.sans_semi, TEXT_UI, p.accent), Style::new());
            ui.text(
                row,
                Label::new(&cmd.detail, f.sans, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End),
                Style::new().w(Len::Fill(1.0)),
            );
            rows.push((row, cmd));
        }
        ui.open(overlay);
        ui.focus(Some(composer), false);
        self.open = Some(OpenState { overlay, rows, selected, token_start });
    }

    fn paint_selection(&self, ui: &mut Ui, p: &Palette) {
        let Some(st) = &self.open else { return };
        for (i, (row_id, _)) in st.rows.iter().enumerate() {
            ui.set_fill(*row_id, Some(if i == st.selected { p.selection } else { hyperpane::Color::TRANSPARENT }));
        }
    }

    #[cfg(test)]
    pub fn visible_names(&self) -> Vec<String> {
        self.open
            .as_ref()
            .map(|st| st.rows.iter().map(|(_, c)| c.name.clone()).collect())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_slash_token_triggers_at_start_and_middle_and_ignores_urls() {
        assert_eq!(active_slash_token("/"), Some((0, "")));
        assert_eq!(active_slash_token("/comp"), Some((0, "comp")));
        assert_eq!(active_slash_token("please run /rev"), Some((11, "rev")));
        assert_eq!(active_slash_token("line one\n/pl"), Some((9, "pl")));
        assert_eq!(active_slash_token("/plan fix auth"), None);
        assert_eq!(active_slash_token("https://example.com/foo"), None);
        assert_eq!(active_slash_token("/usr/bin"), None);
        assert_eq!(active_slash_token("plain text"), None);
    }

    #[test]
    fn apply_completion_replaces_only_trailing_slash_token() {
        assert_eq!(apply_completion("/co", 0, "/compact"), "/compact ");
        assert_eq!(apply_completion("please run /rev", 11, "/review"), "please run /review ");
    }

    #[test]
    fn commands_for_provider_discovers_project_skills_and_differs_by_provider() {
        let root = std::env::temp_dir().join(format!("hearth-slash-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let claude_cmd = root.join(".claude").join("commands");
        let agy_skill = root.join("skills").join("ship-it");
        std::fs::create_dir_all(&claude_cmd).unwrap();
        std::fs::create_dir_all(&agy_skill).unwrap();
        std::fs::write(claude_cmd.join("deploy.md"), "---\ndescription: Deploy the app\n---\nBody").unwrap();
        std::fs::write(agy_skill.join("SKILL.md"), "---\nname: ship-it\ndescription: Ship a release\n---\n").unwrap();

        let claude = commands_for(Provider::Anthropic, Some(&root), None);
        assert!(claude.iter().any(|c| c.name == "/deploy" && c.detail == "Deploy the app"));
        assert!(claude.iter().any(|c| c.name == "/compact"));
        assert!(!claude.iter().any(|c| c.name == "/boost"));

        let agy = commands_for(Provider::Google, Some(&root), None);
        assert!(agy.iter().any(|c| c.name == "/ship-it" && c.detail == "Ship a release"));
        assert!(agy.iter().any(|c| c.name == "/boost"));
        assert!(!agy.iter().any(|c| c.name == "/doctor"));

        let api = commands_for(Provider::OpenRouter, Some(&root), None);
        assert!(api.iter().any(|c| c.name == "/plan"));
        assert!(!api.iter().any(|c| c.name == "/doctor"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn slash_popup_opens_filters_and_completes_via_keyboard() {
        let p = crate::theme::DARK;
        let mut ui = Ui::new(crate::theme::theme_for(&p));
        let root = ui.column(0, Style::new().size(800.0, 600.0));
        let f = fonts();
        let composer = ui.field(root, hyperpane::widgets::Field::new("", f.sans, TEXT_UI, p.ink), Style::new().size(400.0, 32.0));
        ui.layout();

        let mut pop = SlashPopup::default();
        ui.set_field_text(composer, "please run /re");
        pop.sync(&mut ui, composer, Provider::Anthropic, None, &p);
        assert!(pop.is_open());
        assert_eq!(pop.visible_names(), vec!["/review"]);

        assert!(pop.key(&mut ui, composer, Key::Tab, &p));
        assert!(!pop.is_open());
        assert_eq!(ui.field_text(composer), "please run /review ");
    }
}
