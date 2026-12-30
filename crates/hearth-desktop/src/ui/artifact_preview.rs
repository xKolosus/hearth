//! Standalone Calm Charcoal in-app Artifact Preview modal widget.
//!
//! Safely previews local text, Markdown, JSON, code, and HTML artifact files (capped at 128 KB,
//! rejecting sensitive/excluded and UNC/remote paths). Ready to mount as a sibling of
//! `workspace_body` alongside the image lightbox in `ui/mod.rs`.

use crate::theme::{leading, para_height, unzoom, LINE_PROSE, LINE_UI, TEXT_DISPLAY, TEXT_PROSE, TEXT_TITLE, TEXT_UI, TEXT_SECONDARY, TEXT_HEADER};
use crate::format::is_safe_local_path;
use super::set_list_scroll;
use crate::theme::{btn, code_font, ghost_btn, Fonts, Palette, RADII};
use hearth_core::{bundle_html_str, fmt_bytes, is_excluded_artifact_path, ArtifactKind};
use hyperpane::canvas::Color;
use hyperpane::widgets::{Align, Ellipsis, Id, Kind, Label, Len, Paragraph, Style, Ui};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// Maximum bytes read from disk for an in-app preview (128 KB).
pub const MAX_PREVIEW_BYTES: usize = 128 * 1024;
/// Maximum lines of raw HTML source shown below the sandbox-status summary.
const MAX_HTML_SNIPPET_LINES: usize = 160;
/// Conservative inner wrap width used to precompute exact paragraph heights cleanly.
const PREVIEW_WRAP_WIDTH: f32 = 860.0;
/// Lines of a document drawn at once; "Show more" adds the next ones. A run of code is one block, however long.
const PAGE_LINES: usize = 600;

/// `true` for an image the lightbox decodes (the shared list in `media.rs`: PNG and JPEG): those open there, not in
/// this text preview, which would show their bytes. Other images (WebP, GIF, SVG) have no in-app preview.
pub fn is_lightbox_image(path: &Path) -> bool {
    super::media::is_decodable_image(path)
}

/// `true` when this modal shows the file as something readable: Markdown, HTML, data, code, `txt` and `rst`.
/// PDFs, SVGs, diagram sources and unknown types are left to Reveal / Copy Path.
pub fn is_text_previewable(path: &Path) -> bool {
    match ArtifactKind::from_path(path) {
        Some(ArtifactKind::Markdown | ArtifactKind::Html | ArtifactKind::Data | ArtifactKind::Code) => true,
        Some(ArtifactKind::Document) => path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("txt") || e.eq_ignore_ascii_case("rst")),
        Some(ArtifactKind::Image) | None => false,
    }
}

/// A task's log that can open in Hearth. What matters in a log is its end, so the preview reads it from there.
pub fn is_previewable_log(path: &Path) -> bool {
    is_log(path) && is_safe_local_path(path) && !is_excluded_artifact_path(path)
}

fn is_log(path: &Path) -> bool {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or_default();
    ext.eq_ignore_ascii_case("log") || ext.eq_ignore_ascii_case("output")
}

fn is_svg(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("svg"))
}

/// `true` when a click can open the file in Hearth: the text preview, or the lightbox for a PNG or JPEG.
pub fn previewable_in_app(path: &Path) -> bool {
    is_text_previewable(path) || is_lightbox_image(path)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewLine {
    Heading { level: u8, text: String },
    Bullet(String),
    Code(String),
    Prose(String),
    Blank,
}

#[derive(Debug, Clone, Default)]
pub struct ArtifactPreviewState {
    pub open: bool,
    pub path: Option<PathBuf>,
    pub title: String,
    pub kind_badge: &'static str,
    pub content_lines: Vec<PreviewLine>,
    pub truncated: bool,
    pub is_html: bool,
    pub size_bytes: u64,
    pub error: Option<String>,
    /// The 1-based line a link named; only a file shown row per line (see [`Self::focus_row`]) honours it.
    pub line: Option<u32>,
    /// How many of `content_lines` are on screen.
    pub shown: usize,
    /// An HTML file's source instead of the page.
    pub show_source: bool,
    /// Why the page cannot be shown.
    pub web_failed: Option<String>,
    /// The part of Windows that shows pages, when that is what lacks.
    pub engine: Engine,
    /// The button that gets it.
    pub(crate) btn_engine: Option<Id>,
    /// The width the lines on screen were broken for.
    wrapped_at: f32,
    /// The page is on screen, so nothing says it is opening.
    pub web_shown: bool,
    /// What the engine kept from the page.
    pub web_note: String,
    /// The link the person clicked in the page: shown, and opened only when asked.
    pub web_link: Option<String>,
    pub place: PreviewPlace,
}

/// What is known of the part of Windows that shows pages.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub enum Engine {
    #[default]
    Unasked,
    Missing,
    /// There, but older than the pages need.
    Old,
    Getting,
    NotGot(String),
}

impl Engine {
    /// What to say about it, and the button that helps. `None` when it is not the reason there is no page.
    pub(crate) fn words(&self) -> Option<(String, Option<&'static str>)> {
        const USES: &str = "To show pages, Hearth uses WebView2, a free part of Windows.";
        const GET: &str = "Get it from Microsoft";
        Some(match self {
            Engine::Unasked => return None,
            Engine::Missing => (format!("{USES} This PC does not have it, or it does not start."), Some(GET)),
            Engine::Old => (format!("{USES} The one on this PC is too old. Windows updates it by itself in time."), Some(GET)),
            Engine::Getting => ("Getting WebView2 from Microsoft. The page opens here when it is ready.".into(), None),
            Engine::NotGot(why) => (format!("WebView2 was not installed: {why}."), Some("Try again")),
        })
    }
}

/// Where an open preview is.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum PreviewPlace {
    /// Over the whole workspace.
    #[default]
    Centre,
    /// In the Inspector's Pages tab, beside the conversation.
    Tab,
    /// Over the workspace, and closing it goes back to the tab.
    FromTab,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewAction {
    Close,
    ShowMore,
    ToggleSource,
    CopyContent,
    CopyPath,
    OpenExternal,
    RevealInExplorer,
    AttachToComposer,
}

#[derive(Debug, Clone, Copy)]
pub struct ArtifactPreviewIds {
    pub overlay: Id,
    pub(crate) card: Id,
    pub title: Id,
    pub badge: Id,
    pub meta: Id,
    pub body_scroll: Id,
    /// Holds the live page's place; `page` is the part the page covers.
    pub page_box: Id,
    pub page: Id,
    pub page_wait: Id,
    pub btn_source: Id,
    pub btn_copy: Id,
    pub btn_copy_path: Id,
    pub btn_open_ext: Id,
    pub btn_reveal: Id,
    pub btn_attach: Id,
    pub btn_more: Id,
    pub btn_close: Id,
}

impl ArtifactPreviewState {
    /// Open over the workspace, which takes no keys or clicks then.
    pub fn covers(&self) -> bool {
        self.open && self.place != PreviewPlace::Tab
    }

    pub fn in_tab(&self) -> bool {
        self.open && self.place == PreviewPlace::Tab
    }

    pub(super) fn meta_text(&self) -> String {
        let size = fmt_bytes(self.size_bytes);
        if self.error.is_some() {
            "Blocked".to_string()
        } else if !self.web_note.is_empty() {
            format!("{size} · {}", self.web_note)
        } else if self.truncated {
            format!("{size} · truncated at 128 KB")
        } else {
            size
        }
    }

    /// Whether the live page is what the body shows.
    pub fn shows_page(&self) -> bool {
        self.open && self.is_html && self.error.is_none() && !self.show_source && self.web_failed.is_none()
    }

    /// Safely opens and parses a local artifact for preview (up to 128 KB).
    /// Sensitive/excluded and UNC/remote paths are refused without reading their contents.
    pub fn open_path(&mut self, path: &Path) {
        self.open = true;
        self.path = Some(path.to_path_buf());
        self.title = path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| path.display().to_string());
        let kind = ArtifactKind::from_path(path);
        self.kind_badge = kind.map(|k| k.badge()).unwrap_or("FILE");
        self.is_html = matches!(kind, Some(ArtifactKind::Html));
        self.content_lines.clear();
        self.shown = 0;
        self.truncated = false;
        self.size_bytes = 0;
        self.error = None;
        self.line = None;
        self.show_source = false;
        self.web_failed = None;
        self.web_shown = false;
        self.web_note.clear();
        self.web_link = None;
        self.place = PreviewPlace::Centre;

        if !is_safe_local_path(path) || is_excluded_artifact_path(path) {
            self.error = Some("Refused to preview sensitive, hidden, or remote path.".to_string());
            return;
        }
        if matches!(kind, Some(ArtifactKind::Image)) && !is_text_previewable(path) && !is_svg(path) {
            self.error = Some("No in-app preview for this image format.".to_string());
            return;
        }

        let meta = match fs::metadata(path) {
            Ok(m) => m,
            Err(e) => {
                self.error = Some(format!("Unable to access file: {e}"));
                return;
            }
        };
        if !meta.is_file() {
            self.error = Some("Selected path is not a regular file.".to_string());
            return;
        }
        self.size_bytes = meta.len();

        let mut file = match File::open(path) {
            Ok(f) => f,
            Err(e) => {
                self.error = Some(format!("Unable to open file: {e}"));
                return;
            }
        };
        let skipped = if is_log(path) { self.size_bytes.saturating_sub(MAX_PREVIEW_BYTES as u64) } else { 0 };
        if skipped > 0 {
            if let Err(e) = file.seek(SeekFrom::Start(skipped)) {
                self.error = Some(format!("Unable to read file: {e}"));
                return;
            }
            self.truncated = true;
        }
        let mut buf = Vec::new();
        if let Err(e) = file
            .by_ref()
            .take((MAX_PREVIEW_BYTES as u64) + 1)
            .read_to_end(&mut buf)
        {
            self.error = Some(format!("Unable to read file: {e}"));
            return;
        }
        if buf.len() > MAX_PREVIEW_BYTES {
            self.truncated = true;
            buf.truncate(MAX_PREVIEW_BYTES);
        }

        let text = match std::str::from_utf8(&buf) {
            Ok(s) => s.to_string(),
            Err(e) if self.truncated && e.error_len().is_none() => {
                String::from_utf8_lossy(&buf[..e.valid_up_to()]).into_owned()
            }
            Err(_) => String::from_utf8_lossy(&buf).into_owned(),
        };

        if self.is_html {
            let base_dir = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."));
            self.content_lines = build_html_preview_lines(&text, base_dir);
        } else if matches!(kind, Some(ArtifactKind::Markdown)) {
            self.content_lines = parse_markdown_lines(&text);
        } else {
            self.content_lines = text
                .lines()
                .map(|line| PreviewLine::Code(line.to_string()))
                .collect();
        }
    }

    /// Where the page that starts at `from` ends: after [`PAGE_LINES`] lines, and never inside a run of code.
    fn page_end(&self, from: usize) -> usize {
        let mut left = PAGE_LINES;
        for (i, line) in self.content_lines.iter().enumerate().skip(from) {
            if !matches!(line, PreviewLine::Code(_)) {
                if left == 0 {
                    return i;
                }
                left -= 1;
            }
        }
        self.content_lines.len()
    }

    /// The code row to bring into view for `line`, and whether to mark it. Only when every row is a source line:
    /// not Markdown, HTML, or a log whose start was skipped. A line past the end gives the last row, unmarked.
    pub fn focus_row(&self) -> Option<(usize, bool)> {
        let line = self.line.filter(|&n| n >= 1)? as usize;
        let is_md = self.path.as_deref().and_then(ArtifactKind::from_path) == Some(ArtifactKind::Markdown);
        let skipped_log = self.truncated && self.path.as_deref().is_some_and(is_log);
        let rows = self.content_lines.len();
        let all_code = self.content_lines.iter().all(|l| matches!(l, PreviewLine::Code(_)));
        if rows == 0 || self.error.is_some() || self.is_html || is_md || skipped_log || !all_code {
            return None;
        }
        Some(if line <= rows { (line - 1, true) } else { (rows - 1, false) })
    }

    /// Closes the modal without destroying the previously loaded path metadata.
    pub fn close(&mut self) {
        self.open = false;
    }

    /// Flattens the parsed preview content into plain text for clipboard copy actions.
    pub fn plain_text(&self) -> String {
        let mut out = String::new();
        for line in &self.content_lines {
            match line {
                PreviewLine::Heading { level, text } => {
                    for _ in 0..(*level).clamp(1, 3) {
                        out.push('#');
                    }
                    out.push(' ');
                    out.push_str(text);
                }
                PreviewLine::Bullet(text) => {
                    out.push_str("- ");
                    out.push_str(text);
                }
                PreviewLine::Code(text) | PreviewLine::Prose(text) => {
                    out.push_str(text);
                }
                PreviewLine::Blank => {}
            }
            out.push('\n');
        }
        out.trim_end().to_string()
    }
}

/// Parses lightweight Markdown into structured `PreviewLine` entries.
pub fn parse_markdown_lines(input: &str) -> Vec<PreviewLine> {
    let mut out = Vec::new();
    let mut in_code = false;

    for raw in input.lines() {
        let line = raw.trim_end_matches('\r');
        let trimmed_start = line.trim_start();
        if trimmed_start.starts_with("```") {
            in_code = !in_code;
            out.push(PreviewLine::Blank);
            continue;
        }
        if in_code {
            out.push(PreviewLine::Code(line.to_string()));
            continue;
        }
        if trimmed_start.is_empty() {
            out.push(PreviewLine::Blank);
            continue;
        }
        if let Some((level, heading)) = parse_heading(trimmed_start) {
            out.push(PreviewLine::Heading {
                level,
                text: heading.to_string(),
            });
            continue;
        }
        if let Some(bullet) = parse_bullet(trimmed_start) {
            out.push(PreviewLine::Bullet(bullet.to_string()));
            continue;
        }
        out.push(PreviewLine::Prose(line.to_string()));
    }

    out
}

fn parse_heading(s: &str) -> Option<(u8, &str)> {
    let hashes = s.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) {
        if let Some(rest) = s[hashes..].strip_prefix(' ') {
            let text = rest.trim();
            if !text.is_empty() {
                return Some((hashes.min(3) as u8, text));
            }
        }
    }
    None
}

fn parse_bullet(s: &str) -> Option<&str> {
    if let Some(rest) = s
        .strip_prefix("- ")
        .or_else(|| s.strip_prefix("* "))
        .or_else(|| s.strip_prefix("+ "))
    {
        return Some(rest.trim());
    }
    let digits = s.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits > 0 && digits <= 3 {
        if let Some(rest) = s[digits..].strip_prefix(". ") {
            return Some(rest.trim());
        }
    }
    None
}

fn build_html_preview_lines(html: &str, base_dir: &Path) -> Vec<PreviewLine> {
    let report = bundle_html_str(html, base_dir);
    let mut lines = Vec::new();
    lines.push(PreviewLine::Heading {
        level: 2,
        text: "HTML Sandbox Status".to_string(),
    });
    if report.warnings.is_empty() {
        lines.push(PreviewLine::Bullet(
            "Self-contained & sandbox-safe (zero external network fetches detected).".to_string(),
        ));
    } else {
        lines.push(PreviewLine::Bullet(format!(
            "{} warning(s) detected — review before embedding in strict sandboxes.",
            report.warnings.len()
        )));
    }
    lines.push(PreviewLine::Bullet(format!(
        "Local stylesheets resolved: {} · Local scripts resolved: {}",
        report.inlined_stylesheets, report.inlined_scripts
    )));
    for warning in report.warnings.iter().take(6) {
        lines.push(PreviewLine::Bullet(format!("Warning: {warning}")));
    }
    if report.warnings.len() > 6 {
        lines.push(PreviewLine::Bullet(format!(
            "+{} more warning(s)",
            report.warnings.len() - 6
        )));
    }
    lines.push(PreviewLine::Blank);
    lines.push(PreviewLine::Heading {
        level: 3,
        text: "Source Snippet".to_string(),
    });
    let mut count = 0usize;
    for raw in html.lines().take(MAX_HTML_SNIPPET_LINES) {
        lines.push(PreviewLine::Code(raw.to_string()));
        count += 1;
    }
    let total_lines = html.lines().count();
    if total_lines > count {
        lines.push(PreviewLine::Prose(format!(
            "… {} additional source line(s) omitted from snippet.",
            total_lines - count
        )));
    }
    lines
}

/// Builds the hidden Calm Charcoal Artifact Preview modal overlay as a child of `root`.
pub fn build_artifact_preview_modal(
    ui: &mut Ui,
    root: Id,
    p: &Palette,
    f: &Fonts,
) -> ArtifactPreviewIds {
    let overlay = ui.column(
        root,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Fill(1.0))
            .pad(32.0, 22.0, 32.0, 22.0)
            .main(Align::Center)
            .cross(Align::Center)
            .fill(Color::hex(0x090A0D)),
    );
    ui.set_name(overlay, "Artifact preview modal");

    let card = ui.column(
        overlay,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Fill(1.0))
            .radius(RADII.composer)
            .fill(p.surface)
            .border(1.0, p.hairline_strong),
    );

    // Header bar
    let header = ui.row(
        card,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(46.0))
            .pad(16.0, 0.0, 14.0, 0.0)
            .gap(10.0)
            .cross(Align::Center)
            .fill(p.bar),
    );
    let badge = ui.text(
        header,
        Label::new("FILE", f.sans_semi, TEXT_HEADER, p.body),
        Style::new()
            .pad(7.0, 2.5, 7.0, 2.5)
            .radius(RADII.badge)
            .fill(p.surface_alt),
    );
    let title = ui.text(
        header,
        Label::new("Artifact Preview", f.sans_semi, TEXT_TITLE, p.ink).ellipsis(Ellipsis::Middle),
        Style::new().w(Len::Fill(1.0)),
    );
    let meta = ui.text(
        header,
        Label::new("", f.tab, TEXT_SECONDARY, p.muted).align(Align::End),
        Style::new(),
    );
    let btn_close = ui.button(
        header,
        btn("Close · Esc", f.sans_med, TEXT_UI, p.ink, p.surface_hover),
        Style::new()
            .h(Len::Px(28.0))
            .pad(11.0, 0.0, 11.0, 0.0)
            .radius(RADII.control)
            .fill(p.surface_alt)
            .border(1.0, p.line),
    );
    ui.set_name(btn_close, "Close artifact preview");

    ui.column(card, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));

    // Scrollable body
    let body_scroll = ui.list(
        card,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Fill(1.0))
            .pad(22.0, 18.0, 22.0, 18.0)
            .gap(6.0)
            .fill(p.bg),
    );
    ui.set_name(body_scroll, "Artifact preview body");

    let page_box = ui.column(card, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).pad(1.0, 0.0, 1.0, 0.0).fill(p.bg));
    let page = ui.column(
        page_box,
        Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).main(Align::Center).cross(Align::Center),
    );
    ui.set_name(page, "Artifact page");
    let page_wait = ui.text(page, Label::new("", f.sans, TEXT_UI, p.muted), Style::new());
    ui.set_visible(page_box, false);
    ui.column(card, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));

    // Footer action bar
    let footer = ui.row(
        card,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(46.0))
            .pad(14.0, 0.0, 14.0, 0.0)
            .gap(8.0)
            .cross(Align::Center)
            .fill(p.bar),
    );
    let btn_source = ui.button(
        footer,
        ghost_btn("Show source", f.sans_med, TEXT_UI, p.body, p),
        Style::new()
            .h(Len::Px(28.0))
            .pad(10.0, 0.0, 10.0, 0.0)
            .radius(RADII.control)
            .fill(p.surface)
            .border(1.0, p.line),
    );
    let btn_copy = ui.button(
        footer,
        ghost_btn("Copy Content", f.sans_med, TEXT_UI, p.body, p),
        Style::new()
            .h(Len::Px(28.0))
            .pad(10.0, 0.0, 10.0, 0.0)
            .radius(RADII.control)
            .fill(p.surface)
            .border(1.0, p.line),
    );
    let btn_copy_path = ui.button(
        footer,
        ghost_btn("Copy Path", f.sans_med, TEXT_UI, p.body, p),
        Style::new()
            .h(Len::Px(28.0))
            .pad(10.0, 0.0, 10.0, 0.0)
            .radius(RADII.control)
            .fill(p.surface)
            .border(1.0, p.line),
    );
    let btn_reveal = ui.button(
        footer,
        ghost_btn("Reveal", f.sans_med, TEXT_UI, p.body, p),
        Style::new()
            .h(Len::Px(28.0))
            .pad(10.0, 0.0, 10.0, 0.0)
            .radius(RADII.control)
            .fill(p.surface)
            .border(1.0, p.line),
    );
    let btn_attach = ui.button(
        footer,
        ghost_btn("Attach to Composer", f.sans_med, TEXT_UI, p.body, p),
        Style::new()
            .h(Len::Px(28.0))
            .pad(10.0, 0.0, 10.0, 0.0)
            .radius(RADII.control)
            .fill(p.surface)
            .border(1.0, p.line),
    );
    let btn_more = ui.button(
        footer,
        ghost_btn("Show more", f.sans_med, TEXT_UI, p.ember_bright, p),
        Style::new()
            .h(Len::Px(28.0))
            .pad(10.0, 0.0, 10.0, 0.0)
            .radius(RADII.control)
            .fill(p.surface)
            .border(1.0, p.line),
    );
    ui.row(footer, Style::new().w(Len::Fill(1.0)));
    let btn_open_ext = ui.button(
        footer,
        btn("Open External", f.sans_semi, TEXT_UI, p.on_accent, p.accent_hover),
        Style::new()
            .h(Len::Px(28.0))
            .pad(12.0, 0.0, 12.0, 0.0)
            .radius(RADII.control)
            .fill(p.accent),
    );

    ui.set_visible(overlay, false);

    ArtifactPreviewIds {
        overlay,
        card,
        title,
        badge,
        meta,
        body_scroll,
        page_box,
        page,
        page_wait,
        btn_source,
        btn_copy,
        btn_copy_path,
        btn_open_ext,
        btn_reveal,
        btn_attach,
        btn_more,
        btn_close,
    }
}

/// Synchronizes the Artifact Preview modal's visibility, header metadata, CTA state, and body.
pub fn refresh_artifact_preview_modal(
    ui: &mut Ui,
    ids: &ArtifactPreviewIds,
    state: &mut ArtifactPreviewState,
    p: &Palette,
    f: &Fonts,
) {
    ui.set_visible(ids.overlay, state.covers());
    if !state.open {
        return;
    }
    ui.set_visible(ids.btn_more, false);

    let (badge_ink, badge_bg) = badge_colors(state.kind_badge, p);
    ui.set_text(ids.badge, state.kind_badge);
    ui.set_color(ids.badge, badge_ink);
    ui.set_fill(ids.badge, Some(badge_bg));
    ui.set_text(
        ids.title,
        if state.title.is_empty() {
            "Artifact Preview"
        } else {
            &state.title
        },
    );

    ui.set_text(ids.meta, &state.meta_text());
    let page = state.shows_page();
    ui.set_visible(ids.page_box, page);
    ui.set_visible(ids.body_scroll, !page);
    ui.set_visible(ids.btn_source, state.is_html && state.error.is_none());
    ui.set_text(ids.btn_source, if state.show_source { "Show page" } else { "Show source" });
    // Nothing under a page that is on screen: a menu over it hides the page for a moment.
    ui.set_text(ids.page_wait, if state.web_shown { "" } else { "Opening the page…" });

    if state.is_html {
        ui.set_text(ids.btn_open_ext, "Open in Browser");
        ui.set_color(ids.btn_open_ext, p.on_accent);
        ui.set_fill(ids.btn_open_ext, Some(p.accent));
        ui.set_border(ids.btn_open_ext, None);
    } else {
        ui.set_text(ids.btn_open_ext, "Open External");
        ui.set_color(ids.btn_open_ext, p.on_accent);
        ui.set_fill(ids.btn_open_ext, Some(p.accent));
        ui.set_border(ids.btn_open_ext, None);
    }

    ui.clear(ids.body_scroll);
    state.btn_engine = None;
    set_list_scroll(ui, ids.body_scroll, 0.0);
    if page {
        return;
    }
    // It may only now have got its place, and lines are broken for the width it has there.
    ui.layout();
    let wrap_w = body_wrap_width(ui, ids);
    state.wrapped_at = wrap_w;

    if let Some(err) = &state.error {
        let para = Paragraph::new(err, f.sans_med, TEXT_UI, p.red).leading(leading(f.sans_med, LINE_UI));
        let ph = (para_height(&para, (wrap_w - 28.0).max(60.0)).ceil() + 4.0).max(20.0);
        let card = ui.column(
            ids.body_scroll,
            Style::new()
                .w(Len::Fill(1.0))
                .h(Len::Px(ph + 24.0))
                .pad(14.0, 12.0, 14.0, 12.0)
                .radius(RADII.card)
                .fill(p.red_bg)
                .border(1.0, p.red.alpha(110)),
        );
        ui.paragraph(card, para, Style::new().w(Len::Fill(1.0)).h(Len::Px(ph)));
        return;
    }

    if state.is_html {
        let (msg, button) = match &state.web_failed {
            Some(why) => state.engine.words().unwrap_or_else(|| (format!("This page cannot be shown here: {why}. Your browser can show it."), None)),
            None => ("The page's source. Show page brings the live page back.".to_string(), None),
        };
        let msg = msg.as_str();
        let para = Paragraph::new(msg, f.sans_med, TEXT_UI, p.ember_bright).leading(leading(f.sans_med, LINE_UI));
        let ph = (para_height(&para, (wrap_w - 28.0).max(60.0)).ceil() + 4.0).max(20.0);
        let banner = ui.column(
            ids.body_scroll,
            Style::new()
                .w(Len::Fill(1.0))
                .h(Len::Px(ph + 22.0 + if button.is_some() { 40.0 } else { 0.0 }))
                .pad(14.0, 11.0, 14.0, 11.0)
                .gap(10.0)
                .radius(RADII.card)
                .fill(p.ember_soft)
                .border(1.0, p.accent.alpha(110)),
        );
        ui.paragraph(banner, para, Style::new().w(Len::Fill(1.0)).h(Len::Px(ph)));
        state.btn_engine = button.map(|text| {
            let style = Style::new().h(Len::Px(30.0)).pad(12.0, 0.0, 12.0, 0.0).radius(RADII.control).fill(p.accent);
            ui.button(banner, btn(text, f.sans_med, TEXT_UI, p.on_accent, p.accent), style)
        });
        if state.web_failed.is_some() && !state.show_source {
            return;
        }
    }

    // What was on screen stays so when the colours change; a new document starts with its first page.
    let to = if state.shown == 0 { state.page_end(0) } else { state.shown };
    state.shown = 0;
    add_lines(ui, ids, state, to, p, f);
}

/// Breaks the lines again when the preview has another width than they were broken for, and keeps the place in them.
pub fn rewrap_preview(ui: &mut Ui, ids: &ArtifactPreviewIds, state: &mut ArtifactPreviewState, p: &Palette, f: &Fonts) {
    let settled = state.open && !state.shows_page() && ui.nodes[ids.body_scroll].rect.w > 0.0 && ui.dragging().is_none();
    if !settled || (body_wrap_width(ui, ids) - state.wrapped_at).abs() < 1.0 {
        return;
    }
    let Kind::List { scroll, .. } = ui.nodes[ids.body_scroll].kind else { return };
    refresh_artifact_preview_modal(ui, ids, state, p, f);
    set_list_scroll(ui, ids.body_scroll, scroll);
}

fn body_wrap_width(ui: &Ui, ids: &ArtifactPreviewIds) -> f32 {
    let list_w = unzoom(ui.nodes[ids.body_scroll].rect.w);
    if list_w > 120.0 { (list_w - 56.0).max(90.0) } else { PREVIEW_WRAP_WIDTH }
}

/// Adds the document's next page under what is on screen, which stays as it is.
pub fn show_more_lines(ui: &mut Ui, ids: &ArtifactPreviewIds, state: &mut ArtifactPreviewState, p: &Palette, f: &Fonts) {
    let to = state.page_end(state.shown);
    if state.open && to > state.shown {
        add_lines(ui, ids, state, to, p, f);
    }
}

/// Draws the lines from `shown` up to `to`, then says what is left.
fn add_lines(ui: &mut Ui, ids: &ArtifactPreviewIds, state: &mut ArtifactPreviewState, to: usize, p: &Palette, f: &Fonts) {
    let wrap_w = body_wrap_width(ui, ids);
    let from = state.shown;
    state.shown = to;
    let left = state.content_lines.len() - to;
    ui.set_visible(ids.btn_more, left > 0);
    if left > 0 {
        ui.set_text(ids.btn_more, &format!("Show more ({left} lines left)"));
    }
    let mut code_batch: Vec<&str> = Vec::new();
    for line in &state.content_lines[from..to] {
        if let PreviewLine::Code(c) = line {
            code_batch.push(c.as_str());
            continue;
        }
        flush_code_batch(ui, ids.body_scroll, &mut code_batch, state.path.as_deref(), wrap_w, p, f, None);
        match line {
            PreviewLine::Heading { level, text } => {
                let (size, h) = match level {
                    1 => (TEXT_DISPLAY, 30.0),
                    2 => (TEXT_TITLE, 26.0),
                    _ => (TEXT_PROSE, 24.0),
                };
                ui.text(
                    ids.body_scroll,
                    Label::new(text, f.sans_semi, size, p.ink).ellipsis(Ellipsis::End),
                    Style::new()
                        .w(Len::Fill(1.0))
                        .h(Len::Px(h))
                        .pad(0.0, 4.0, 0.0, 0.0),
                );
            }
            PreviewLine::Bullet(text) => {
                let para = Paragraph::new(text, f.sans, TEXT_PROSE, p.body).leading(leading(f.sans, LINE_PROSE));
                let ph = (para_height(&para, (wrap_w - 20.0).max(60.0)).ceil() + 4.0).max(19.0);
                let row = ui.row(
                    ids.body_scroll,
                    Style::new()
                        .w(Len::Fill(1.0))
                        .h(Len::Px(ph))
                        .pad(4.0, 0.0, 0.0, 0.0)
                        .gap(8.0)
                        .cross(Align::Start),
                );
                let dot_wrap = ui.column(
                    row,
                    Style::new()
                        .w(Len::Px(5.0))
                        .h(Len::Px(14.0))
                        .pad(0.0, 7.0, 0.0, 0.0),
                );
                ui.column(
                    dot_wrap,
                    Style::new().size(5.0, 5.0).radius(2.5).fill(p.accent),
                );
                ui.paragraph(row, para, Style::new().w(Len::Fill(1.0)).h(Len::Px(ph)));
            }
            PreviewLine::Prose(text) => {
                let para = Paragraph::new(text, f.sans, TEXT_PROSE, p.body).leading(leading(f.sans, LINE_PROSE));
                let ph = (para_height(&para, wrap_w).ceil() + 4.0).max(20.0);
                ui.paragraph(
                    ids.body_scroll,
                    para,
                    Style::new().w(Len::Fill(1.0)).h(Len::Px(ph)),
                );
            }
            PreviewLine::Blank => {
                ui.column(ids.body_scroll, Style::new().w(Len::Fill(1.0)).h(Len::Px(6.0)));
            }
            PreviewLine::Code(_) => unreachable!(),
        }
    }
    if let Some((row_top, content_h)) =
        flush_code_batch(ui, ids.body_scroll, &mut code_batch, state.path.as_deref(), wrap_w, p, f, state.focus_row())
    {
        scroll_row_into_view(ui, ids.body_scroll, row_top, content_h);
    }

    if state.truncated && left == 0 {
        let notice = if state.path.as_deref().is_some_and(is_log) {
            "These are the last 128 KB. Open External shows the whole log."
        } else {
            "Preview truncated at 128 KB — click Open External to inspect the full file."
        };
        let para = Paragraph::new(notice, f.tab, TEXT_SECONDARY, p.amber).leading(leading(f.tab, LINE_UI));
        let ph = (para_height(&para, (wrap_w - 24.0).max(60.0)).ceil() + 4.0).max(18.0);
        let card = ui.column(
            ids.body_scroll,
            Style::new()
                .w(Len::Fill(1.0))
                .h(Len::Px(ph + 18.0))
                .pad(12.0, 9.0, 12.0, 9.0)
                .radius(RADII.control)
                .fill(p.amber_bg)
                .border(1.0, p.amber.alpha(95)),
        );
        ui.paragraph(card, para, Style::new().w(Len::Fill(1.0)).h(Len::Px(ph)));
    }
}

/// Where a row sits when scrolled to: about a third down the view, never past the end of the content, and at the
/// top of the view when its height is not known yet (before the first layout). All in logical pixels.
fn row_scroll(row_top: f32, view_h: f32, content_h: f32) -> f32 {
    if view_h <= 0.0 {
        return row_top.max(0.0);
    }
    (row_top - view_h / 3.0).min(content_h - view_h).max(0.0)
}

/// Scrolls the preview body so the row `row_top` (logical px from the top of the content) shows per [`row_scroll`].
fn scroll_row_into_view(ui: &mut Ui, list: Id, row_top: f32, content_h: f32) {
    let rect_h = ui.nodes[list].rect.h;
    let view_h = unzoom(rect_h);
    let scale = if view_h > 0.0 { rect_h / view_h } else { 1.0 };
    set_list_scroll(ui, list, row_scroll(row_top, view_h, content_h) * scale);
}

/// Code rows as one card, syntax-highlighted with tree-sitter when `path` is a code/data file.
/// With `focus` = (row, mark), the card is cut into the rows before, the row and the rows
/// after, so the row can get its own full-width `surface_alt` background when `mark` is set. Returns the row's
/// distance from the top of the content and the content's height, in logical pixels.
fn flush_code_batch(
    ui: &mut Ui,
    parent: Id,
    batch: &mut Vec<&str>,
    path: Option<&Path>,
    wrap_w: f32,
    p: &Palette,
    f: &Fonts,
    focus: Option<(usize, bool)>,
) -> Option<(f32, f32)> {
    if batch.is_empty() {
        return None;
    }
    if let Some((row, mark)) = focus.filter(|&(row, _)| row < batch.len()) {
        let rows = std::mem::take(batch);
        return Some(code_card_at(ui, parent, &rows, path, row, mark, wrap_w, p, f));
    }
    let joined = batch.join("\n");
    batch.clear();
    let text_w = (wrap_w - 26.0).max(60.0);
    if let Some(spans) = path.and_then(|file| crate::syntax::highlight_preview(file, &joined)) {
        let block = super::rich_text::HighlightedCode::prepare(&spans, TEXT_SECONDARY, p, f, text_w, 4.0, 18.0);
        let ph = block.height();
        let card = ui.column(
            parent,
            Style::new()
                .w(Len::Fill(1.0))
                .h(Len::Px(ph + 20.0))
                .pad(13.0, 10.0, 13.0, 10.0)
                .radius(RADII.card)
                .fill(p.code_bg)
                .border(1.0, p.line),
        );
        block.mount(ui, card);
        return None;
    }
    let para = Paragraph::new(&joined, code_font(), TEXT_SECONDARY, p.ink).leading(leading(code_font(), LINE_PROSE));
    let ph = (para_height(&para, text_w).ceil() + 4.0).max(18.0);
    let card = ui.column(
        parent,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(ph + 20.0))
            .pad(13.0, 10.0, 13.0, 10.0)
            .radius(RADII.card)
            .fill(p.code_bg)
            .border(1.0, p.line),
    );
    ui.paragraph(card, para, Style::new().w(Len::Fill(1.0)).h(Len::Px(ph)));
    None
}

/// Splits whole-file syntax spans at 0-based `row` into `[before, row, after]`, dropping the boundary newlines so
/// multi-line comments and strings keep accurate colors across the highlighted focus band.
fn split_spans_at_row(spans: Vec<crate::syntax::HighlightSpan>, row: usize) -> [Vec<crate::syntax::HighlightSpan>; 3] {
    let mut out: [Vec<crate::syntax::HighlightSpan>; 3] = Default::default();
    let mut line_idx = 0usize;
    let bucket = |line: usize| if line < row { 0 } else if line == row { 1 } else { 2 };
    for span in spans {
        let mut parts = span.text.split('\n').peekable();
        while let Some(part) = parts.next() {
            if !part.is_empty() {
                out[bucket(line_idx)].push(crate::syntax::HighlightSpan { text: part.to_string(), kind: span.kind });
            }
            if parts.peek().is_some() {
                let b_now = bucket(line_idx);
                let b_next = bucket(line_idx + 1);
                if b_now == b_next {
                    out[b_now].push(crate::syntax::HighlightSpan { text: "\n".into(), kind: span.kind });
                }
                line_idx += 1;
            }
        }
    }
    out
}

/// The code card cut at `row`; see [`flush_code_batch`]. Returns the row's top and the content's height.
fn code_card_at(
    ui: &mut Ui,
    parent: Id,
    rows: &[&str],
    path: Option<&Path>,
    row: usize,
    mark: bool,
    wrap_w: f32,
    p: &Palette,
    f: &Fonts,
) -> (f32, f32) {
    const PAD_Y: f32 = 10.0;
    const BORDER: f32 = 1.0;
    let segs = [&rows[..row], &rows[row..=row], &rows[row + 1..]];
    let text_w = (wrap_w - 26.0).max(60.0);
    let full = rows.join("\n");
    if let Some(spans) = path.and_then(|file| crate::syntax::highlight_preview(file, &full)) {
        let seg_spans = split_spans_at_row(spans, row);
        let prepared: Vec<Option<super::rich_text::HighlightedCode>> = segs
            .iter()
            .zip(seg_spans.iter())
            .map(|(s, sp)| {
                if s.is_empty() {
                    None
                } else {
                    Some(super::rich_text::HighlightedCode::prepare(sp, TEXT_SECONDARY, p, f, text_w, 0.0, 18.0))
                }
            })
            .collect();
        let heights: Vec<f32> = prepared.iter().map(|b| b.as_ref().map_or(0.0, |b| b.height())).collect();
        let total: f32 = heights.iter().sum();
        let card = ui.column(
            parent,
            Style::new()
                .w(Len::Fill(1.0))
                .h(Len::Px(total + PAD_Y * 2.0 + 4.0))
                .pad(0.0, PAD_Y, 0.0, PAD_Y)
                .radius(RADII.card)
                .fill(p.code_bg)
                .border(BORDER, p.line),
        );
        for (i, block) in prepared.into_iter().enumerate() {
            let Some(block) = block else { continue };
            let mut style = Style::new().w(Len::Fill(1.0)).h(Len::Px(block.height())).pad(13.0, 0.0, 13.0, 0.0);
            if i == 1 && mark {
                style = style.fill(p.surface_alt);
            }
            let band = ui.column(card, style);
            block.mount(ui, band);
        }
        return (BORDER + PAD_Y + heights[0], total + PAD_Y * 2.0 + BORDER * 2.0 + 4.0);
    }
    let heights: Vec<f32> = segs
        .iter()
        .map(|s| {
            let para = Paragraph::new(&s.join("\n"), code_font(), TEXT_SECONDARY, p.ink).leading(leading(code_font(), LINE_PROSE));
            if s.is_empty() { 0.0 } else { para_height(&para, text_w).ceil().max(18.0) }
        })
        .collect();
    let total: f32 = heights.iter().sum();
    let card = ui.column(
        parent,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(total + PAD_Y * 2.0 + 4.0))
            .pad(0.0, PAD_Y, 0.0, PAD_Y)
            .radius(RADII.card)
            .fill(p.code_bg)
            .border(BORDER, p.line),
    );
    for (i, (seg, h)) in segs.iter().zip(&heights).enumerate() {
        if seg.is_empty() {
            continue;
        }
        let mut style = Style::new().w(Len::Fill(1.0)).h(Len::Px(*h)).pad(13.0, 0.0, 13.0, 0.0);
        if i == 1 && mark {
            style = style.fill(p.surface_alt);
        }
        let band = ui.column(card, style);
        let para = Paragraph::new(&seg.join("\n"), code_font(), TEXT_SECONDARY, p.ink).leading(leading(code_font(), LINE_PROSE));
        ui.paragraph(band, para, Style::new().w(Len::Fill(1.0)).h(Len::Px(*h)));
    }
    (BORDER + PAD_Y + heights[0], total + PAD_Y * 2.0 + BORDER * 2.0 + 4.0)
}

fn badge_colors(badge: &str, p: &Palette) -> (Color, Color) {
    match badge {
        "MD" => (p.google, p.google_soft),
        "HTML" => (p.accent, p.ember_soft),
        "JSON" => (p.amber, p.amber_bg),
        "CODE" => (p.opencode, p.opencode_soft),
        _ => (p.body, p.surface_alt),
    }
}

/// Maps a clicked widget `Id` inside the Artifact Preview modal to a `PreviewAction`.
pub fn handle_artifact_preview_click(
    ids: &ArtifactPreviewIds,
    clicked: Id,
) -> Option<PreviewAction> {
    if clicked == ids.btn_close {
        Some(PreviewAction::Close)
    } else if clicked == ids.btn_more {
        Some(PreviewAction::ShowMore)
    } else if clicked == ids.btn_source {
        Some(PreviewAction::ToggleSource)
    } else if clicked == ids.btn_copy {
        Some(PreviewAction::CopyContent)
    } else if clicked == ids.btn_copy_path {
        Some(PreviewAction::CopyPath)
    } else if clicked == ids.btn_open_ext {
        Some(PreviewAction::OpenExternal)
    } else if clicked == ids.btn_reveal {
        Some(PreviewAction::RevealInExplorer)
    } else if clicked == ids.btn_attach {
        Some(PreviewAction::AttachToComposer)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{fonts, theme_for, DARK};
    use hyperpane::skia::render_offscreen;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "hearth_artifact_preview_{tag}_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("mkdir temp test dir");
        dir
    }

    #[test]
    fn parses_markdown_headings_bullets_code_and_prose() {
        let md = concat!(
            "# Title\n",
            "## Section\n",
            "### Sub\n",
            "- First item\n",
            "* Second item\n",
            "1. Numbered item\n",
            "\n",
            "```rust\n",
            "fn main() {}\n",
            "```\n",
            "Plain prose line."
        );
        let lines = parse_markdown_lines(md);
        assert_eq!(lines[0], PreviewLine::Heading { level: 1, text: "Title".into() });
        assert_eq!(lines[1], PreviewLine::Heading { level: 2, text: "Section".into() });
        assert_eq!(lines[2], PreviewLine::Heading { level: 3, text: "Sub".into() });
        assert_eq!(lines[3], PreviewLine::Bullet("First item".into()));
        assert_eq!(lines[4], PreviewLine::Bullet("Second item".into()));
        assert_eq!(lines[5], PreviewLine::Bullet("Numbered item".into()));
        assert!(lines.contains(&PreviewLine::Code("fn main() {}".into())));
        assert!(lines.contains(&PreviewLine::Prose("Plain prose line.".into())));
    }

    #[test]
    fn open_path_truncates_large_files_at_128kb() {
        let dir = temp_dir("truncate");
        let file = dir.join("big.md");
        let big = format!("# Big\n{}", "a".repeat(MAX_PREVIEW_BYTES + 2048));
        fs::write(&file, big).expect("write large file");

        let mut state = ArtifactPreviewState::default();
        state.open_path(&file);
        assert!(state.open);
        assert!(state.error.is_none());
        assert!(state.truncated);
        assert!(state.size_bytes > MAX_PREVIEW_BYTES as u64);
        assert_eq!(state.kind_badge, "MD");
        assert!(!state.is_html);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_long_log_shows_its_end() {
        let dir = temp_dir("log");
        let file = dir.join("run.log");
        fs::write(&file, format!("first line\n{}\nlast line\n", "x".repeat(MAX_PREVIEW_BYTES))).expect("write log");
        assert!(is_previewable_log(&file) && !is_previewable_log(&dir.join("run.md")));
        let mut state = ArtifactPreviewState::default();
        state.open_path(&file);
        assert!(state.truncated && state.error.is_none());
        assert_eq!(state.content_lines.last(), Some(&PreviewLine::Code("last line".into())));
        assert_ne!(state.content_lines.first(), Some(&PreviewLine::Code("first line".into())));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn open_path_refuses_secret_env_and_unc_paths() {
        let dir = temp_dir("secrets");
        let env_file = dir.join(".env");
        let secret_file = dir.join("api_token.json");
        fs::write(&env_file, "SECRET=123").expect("write .env");
        fs::write(&secret_file, "{\"token\":\"xyz\"}").expect("write token file");

        let mut state = ArtifactPreviewState::default();
        for bad in [
            env_file.as_path(),
            secret_file.as_path(),
            Path::new(r"\\attacker\share\report.md"),
        ] {
            state.open_path(bad);
            assert!(state.open);
            assert!(state.error.is_some(), "expected refusal for {}", bad.display());
            assert!(state.content_lines.is_empty());
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn open_path_html_shows_sandbox_summary_and_renders_offscreen() {
        let dir = temp_dir("html_render");
        fs::write(dir.join("base.css"), "body { color: #E6E7EC; }").expect("write css");
        let html_file = dir.join("mockup.html");
        fs::write(
            &html_file,
            concat!(
                "<!DOCTYPE html><html><head>",
                "<link rel=\"stylesheet\" href=\"base.css\">",
                "<script src=\"https://cdn.example.com/lib.js\"></script>",
                "</head><body><h1>Mockup</h1></body></html>"
            ),
        )
        .expect("write html");

        let mut state = ArtifactPreviewState::default();
        state.open_path(&html_file);
        assert!(state.open);
        assert!(state.is_html);
        assert_eq!(state.kind_badge, "HTML");
        assert!(state.error.is_none());
        let text = state.plain_text();
        assert!(text.contains("HTML Sandbox Status"));
        assert!(text.contains("Local stylesheets resolved: 1"));
        assert!(text.contains("Warning: External script: https://cdn.example.com/lib.js"));
        assert!(text.contains("Source Snippet"));

        let p = DARK;
        let f = fonts();
        let mut ui = Ui::new(theme_for(&p));
        ui.size = (1280.0, 820.0);
        let root = ui.root;
        let ids = build_artifact_preview_modal(&mut ui, root, &p, &f);
        assert!(!ui.nodes[ids.overlay].visible);
        assert_eq!(handle_artifact_preview_click(&ids, ids.btn_close), Some(PreviewAction::Close));
        assert_eq!(handle_artifact_preview_click(&ids, ids.btn_copy), Some(PreviewAction::CopyContent));
        assert_eq!(handle_artifact_preview_click(&ids, ids.btn_copy_path), Some(PreviewAction::CopyPath));
        assert_eq!(handle_artifact_preview_click(&ids, ids.btn_open_ext), Some(PreviewAction::OpenExternal));
        assert_eq!(handle_artifact_preview_click(&ids, ids.btn_reveal), Some(PreviewAction::RevealInExplorer));
        assert_eq!(handle_artifact_preview_click(&ids, ids.btn_attach), Some(PreviewAction::AttachToComposer));
        assert_eq!(handle_artifact_preview_click(&ids, ids.overlay), None);

        refresh_artifact_preview_modal(&mut ui, &ids, &mut state, &p, &f);
        assert!(ui.nodes[ids.overlay].visible);
        assert_eq!(ui.nodes[ids.btn_open_ext].text(), "Open in Browser");
        // The live page first; its source on asking, or when the page cannot be shown.
        assert_eq!(handle_artifact_preview_click(&ids, ids.btn_source), Some(PreviewAction::ToggleSource));
        assert!(state.shows_page() && ui.nodes[ids.page_box].visible && !ui.nodes[ids.body_scroll].visible);
        assert_eq!(ui.nodes[ids.btn_source].text(), "Show source");
        state.web_failed = Some("no engine".into());
        refresh_artifact_preview_modal(&mut ui, &ids, &mut state, &p, &f);
        assert!(!state.shows_page() && ui.nodes[ids.body_scroll].visible && state.btn_engine.is_none());
        assert_eq!(ui.nodes[ids.body_scroll].children.len(), 1, "why, and no source that nobody asked for");
        state.engine = Engine::Missing;
        refresh_artifact_preview_modal(&mut ui, &ids, &mut state, &p, &f);
        assert_eq!(ui.nodes[state.btn_engine.unwrap()].text(), "Get it from Microsoft");
        state.engine = Engine::Old;
        refresh_artifact_preview_modal(&mut ui, &ids, &mut state, &p, &f);
        assert_eq!(ui.nodes[state.btn_engine.unwrap()].text(), "Get it from Microsoft", "a new one mends an old one");
        state.engine = Engine::Getting;
        refresh_artifact_preview_modal(&mut ui, &ids, &mut state, &p, &f);
        assert!(state.btn_engine.is_none(), "one download is enough");
        state.web_failed = None;
        state.show_source = true;
        refresh_artifact_preview_modal(&mut ui, &ids, &mut state, &p, &f);
        assert!(!ui.nodes[ids.page_box].visible && ui.nodes[ids.body_scroll].visible);
        assert_eq!(ui.nodes[ids.btn_source].text(), "Show page");

        let (_ms, pm) = render_offscreen(&mut ui, 1280, 820, 1.0);
        assert_eq!((pm.width(), pm.height()), (1280, 820));
        assert!(pm.data().iter().any(|&b| b != 0));
        if let Ok(out) = std::env::var("HEARTH_PREVIEW_PNG") {
            let _ = crate::platform_os::write_png(
                std::path::Path::new(&out),
                pm.width(),
                pm.height(),
                pm.data(),
            );
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_link_with_a_line_marks_that_row_and_only_in_a_code_file() {
        let dir = temp_dir("line");
        let code = dir.join("a.rs");
        fs::write(&code, (1..=50).map(|n| format!("let x{n} = {n};")).collect::<Vec<_>>().join("\n")).unwrap();
        let notes = dir.join("a.md");
        fs::write(&notes, "# Title\n\ntext\n").unwrap();
        let mut st = ArtifactPreviewState::default();
        st.open_path(&code);
        assert_eq!(st.focus_row(), None, "no line, no row");
        st.line = Some(20);
        assert_eq!(st.focus_row(), Some((19, true)));
        st.line = Some(900);
        assert_eq!(st.focus_row(), Some((49, false)), "past the end: the last row, unmarked");
        st.open_path(&code);
        assert_eq!(st.focus_row(), None, "a new open forgets the line");
        st.open_path(&notes);
        st.line = Some(2);
        assert_eq!(st.focus_row(), None, "Markdown has no rows to count");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_row_scrolls_to_a_third_down_the_view_and_never_past_the_end() {
        assert_eq!(row_scroll(1000.0, 300.0, 5000.0), 900.0);
        assert_eq!(row_scroll(50.0, 300.0, 5000.0), 0.0);
        assert_eq!(row_scroll(4950.0, 300.0, 5000.0), 4700.0);
        assert_eq!(row_scroll(1000.0, 0.0, 5000.0), 1000.0, "the view's height is not known yet");
    }

    #[test]
    fn rust_file_preview_uses_tree_sitter_highlighting_with_and_without_line_focus() {
        let dir = temp_dir("syntax_rust");
        let file = dir.join("sample.rs");
        let src = "/* multi\nline comment */\npub fn hello(name: &str) -> String {\n    format!(\"hi {name}\")\n}\n";
        fs::write(&file, src).unwrap();

        let spans = crate::syntax::highlight_preview(&file, src).expect("rust preview highlighted");
        assert!(spans.iter().any(|s| s.kind == crate::syntax::TokenKind::Keyword && s.text == "pub"));
        assert!(spans.iter().any(|s| s.kind == crate::syntax::TokenKind::Comment));
        assert!(spans.iter().any(|s| s.kind == crate::syntax::TokenKind::String));
        assert!(crate::syntax::highlight_preview(Path::new("notes.txt"), "let x = 1;").is_none());
        assert!(crate::syntax::highlight_preview(Path::new("page.html"), "<div>hi</div>").is_none());

        // Splitting across row 1 preserves comment highlighting on the second line of a multi-line block comment.
        let split = split_spans_at_row(spans, 1);
        assert_eq!(split[0].iter().map(|s| s.text.as_str()).collect::<String>(), "/* multi");
        assert_eq!(split[1].iter().map(|s| s.text.as_str()).collect::<String>(), "line comment */");
        assert!(split[1].iter().all(|s| s.kind == crate::syntax::TokenKind::Comment));
        assert!(split[2].iter().map(|s| s.text.as_str()).collect::<String>().starts_with("pub fn hello"));

        // Mount both whole-file preview and focused-line preview via `refresh_artifact_preview_modal`.
        let (p, f) = (DARK, fonts());
        let mut ui = Ui::new(theme_for(&p));
        ui.size = (1280.0, 820.0);
        let root = ui.root;
        let ids = build_artifact_preview_modal(&mut ui, root, &p, &f);
        let mut st = ArtifactPreviewState::default();
        st.open_path(&file);
        refresh_artifact_preview_modal(&mut ui, &ids, &mut st, &p, &f);
        let card = ui.nodes[ids.body_scroll].children[0];
        let body = ui.nodes[card].children[0];
        assert!(matches!(ui.nodes[body].kind, Kind::Paint(_)), "syntax-highlighted rich text node");

        st.line = Some(3);
        refresh_artifact_preview_modal(&mut ui, &ids, &mut st, &p, &f);
        let card = ui.nodes[ids.body_scroll].children[0];
        assert_eq!(ui.nodes[card].children.len(), 3, "before, focused row, after");
        for &band in &ui.nodes[card].children {
            let child = ui.nodes[band].children[0];
            assert!(matches!(ui.nodes[child].kind, Kind::Paint(_)));
        }

        let _ = fs::remove_dir_all(&dir);
    }
}
