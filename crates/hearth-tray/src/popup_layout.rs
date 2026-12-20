//! Pure cross-platform layout, palette, and interaction logic for Hearth's Calm Charcoal tray popup window.
//! Contains zero Win32 calls so every geometry, tagging, quota-bar, and keyboard-navigation rule is unit-tested.

use crate::menu_model::{Dot, MenuAction, MenuEntry};

/// Calm Charcoal palette constants (`0xRRGGBB`), matched 1:1 with `hearth-desktop/src/theme.rs`.
/// Use `to_colorref` when passing to Win32 GDI.
pub mod palette {
    pub const BG_CARD: u32 = 0x14_1518;
    pub const BG_HEADER: u32 = 0x10_1114;
    pub const BORDER_FRAME: u32 = 0x29_2C34;
    pub const SEPARATOR: u32 = 0x22_242B;
    pub const HOVER_ROW: u32 = 0x23_262F;
    pub const DANGER_HOVER: u32 = 0x2B_191B;
    pub const DANGER_TEXT: u32 = 0xE5_6F72;
    pub const TEXT_PRIMARY: u32 = 0xE6_E7EC;
    pub const TEXT_SECONDARY: u32 = 0xB4_B8C5;
    pub const TEXT_HEADING: u32 = 0x78_7E8F;
    pub const ACCENT_EMBER: u32 = 0xE2_7D3E;
    pub const BADGE_BG: u32 = 0x28_1D17;
    pub const DOT_GREEN: u32 = 0x4C_C88E;
    pub const DOT_EMBER: u32 = 0xE5_B45B;
    pub const DOT_STEEL: u32 = 0x78_7E8F;
    pub const QUOTA_TRACK: u32 = 0x1B_1C21;
    pub const QUOTA_GREEN: u32 = 0x4C_C88E;
    pub const QUOTA_AMBER: u32 = 0xE5_B45B;
    pub const QUOTA_RED: u32 = 0xE5_6F72;

    /// Converts `0xRRGGBB` to Win32 `COLORREF` (`0x00BBGGRR`).
    pub const fn to_colorref(rgb: u32) -> u32 {
        let r = (rgb >> 16) & 0xFF;
        let g = (rgb >> 8) & 0xFF;
        let b = rgb & 0xFF;
        (b << 16) | (g << 8) | r
    }
}

/// Logical pixel metrics (at 96 DPI / 100% scale).
pub const POPUP_WIDTH_LOGICAL: i32 = 360;
pub const MIN_POPUP_WIDTH_LOGICAL: i32 = 220;
pub const HEADER_HEIGHT_LOGICAL: i32 = 34;
pub const HEADING_HEIGHT_LOGICAL: i32 = 24;
pub const ITEM_HEIGHT_LOGICAL: i32 = 30;
pub const NOTE_HEIGHT_LOGICAL: i32 = 22;
pub const SEPARATOR_HEIGHT_LOGICAL: i32 = 9;
pub const BOTTOM_PAD_LOGICAL: i32 = 8;
pub const ROW_MARGIN_X_LOGICAL: i32 = 10;
pub const ITEM_RADIUS_LOGICAL: i32 = 6;
pub const QUOTA_BAR_WIDTH_LOGICAL: i32 = 48;
pub const QUOTA_BAR_HEIGHT_LOGICAL: i32 = 5;
const SCREEN_MARGIN: i32 = 6;
const ANCHOR_GAP: i32 = 6;

/// Scales a logical pixel value (96 DPI baseline) to physical pixels at `dpi`.
pub fn scale_px(logical: i32, dpi: u32) -> i32 {
    let d = dpi.max(72) as i64;
    let scaled = (logical as i64 * d + 48) / 96;
    if logical > 0 { scaled.max(1) as i32 } else { scaled as i32 }
}

/// A parsed leading provider tag such as `[CLAUDE] ` or `[AGY] ` with its Calm Charcoal pill colors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderTag {
    pub label: String,
    pub fg: u32,
    pub bg: u32,
}

impl ProviderTag {
    pub fn colors_for(label: &str) -> (u32, u32) {
        match label {
            "CLAUDE" => (0xD9_8262, 0x28_1D18),
            "AGY" => (0x6B_A8F2, 0x18_2334),
            "OC" => (0x38_BDF8, 0x11_2430),
            "OR" => (0xA7_8BFA, 0x21_1A33),
            "GROQ" => (0xF8_7171, 0x2B_181A),
            "MISTRAL" => (0xFB_923C, 0x2A_1D12),
            "AI STUDIO" => (0x2D_D4BF, 0x12_2626),
            _ => (0x38_BDF8, 0x11_2430),
        }
    }
}

/// Splits a leading uppercase `[TAG] ` prefix from a menu row label.
/// Returns `(None, label)` when there is no leading provider tag.
pub fn split_provider_tag(label: &str) -> (Option<ProviderTag>, &str) {
    let Some(rest) = label.strip_prefix('[') else {
        return (None, label);
    };
    let Some(end) = rest.find(']') else {
        return (None, label);
    };
    let tag_text = &rest[..end];
    let after = &rest[end + 1..];
    let Some(stripped) = after.strip_prefix(' ') else {
        return (None, label);
    };
    let looks_like_tag = !tag_text.is_empty()
        && tag_text.len() <= 12
        && tag_text.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b' ');
    if !looks_like_tag {
        return (None, label);
    }
    let (fg, bg) = ProviderTag::colors_for(tag_text);
    (Some(ProviderTag { label: tag_text.to_string(), fg, bg }), stripped)
}

/// RGB color for a session status dot.
pub const fn dot_rgb(dot: Dot) -> u32 {
    match dot {
        Dot::Green => palette::DOT_GREEN,
        Dot::Ember => palette::DOT_EMBER,
        Dot::Steel => palette::DOT_STEEL,
    }
}

/// RGB fill color for a quota mini-bar based on remaining percentage.
pub const fn quota_bar_rgb(pct: u8) -> u32 {
    if pct > 40 {
        palette::QUOTA_GREEN
    } else if pct > 15 {
        palette::QUOTA_AMBER
    } else {
        palette::QUOTA_RED
    }
}

/// Extracts a percentage (`0..=100`) from a quota note line such as `"CLAUDE quota: 5h 40% (2h) · Wk 70%"`.
///
/// Mirrors Desktop's `summarize_provider_quota` semantics: when both a `5h` and `Wk` bucket are present
/// (case-insensitive, allowing leading `~` estimates), returns the weekly percentage if it is critically
/// exhausted (`<= 1%`), otherwise returns the primary `5h` percentage. When only one percentage exists
/// on the line, returns it directly (clamped to `0..=100`).
pub fn parse_quota_percent(text: &str) -> Option<u8> {
    if !text.contains('%') {
        return None;
    }
    let lower = text.to_ascii_lowercase();
    if lower.contains("quota:") {
        let mut five_h: Option<u8> = None;
        let mut weekly: Option<u8> = None;
        let tokens: Vec<&str> = lower.split_whitespace().collect();
        for (i, raw) in tokens.iter().enumerate() {
            let tok = raw.trim_start_matches('~').trim_end_matches(':');
            if tok == "5h" && five_h.is_none() {
                if let Some(next) = tokens.get(i + 1) {
                    five_h = parse_leading_percent(next);
                }
            } else if (tok == "wk" || tok == "weekly") && weekly.is_none() {
                if let Some(next) = tokens.get(i + 1) {
                    weekly = parse_leading_percent(next);
                }
            }
        }
        return match (five_h, weekly) {
            (Some(h5), Some(wk)) => Some(if wk <= 1 { wk } else { h5 }),
            (Some(h5), None) => Some(h5),
            (None, Some(wk)) => Some(wk),
            (None, None) => first_percent(text),
        };
    }
    first_percent(text)
}

fn parse_leading_percent(token: &str) -> Option<u8> {
    let pct_pos = token.find('%')?;
    let digits = &token[..pct_pos];
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u32>().ok().map(|v| v.min(100) as u8)
}

fn first_percent(text: &str) -> Option<u8> {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let mut start = i;
            while start > 0 && bytes[start - 1].is_ascii_digit() {
                start -= 1;
            }
            if start < i {
                if let Ok(val) = text[start..i].parse::<u32>() {
                    return Some(val.min(100) as u8);
                }
            }
        }
        i += 1;
    }
    None
}

/// Unescapes Win32 mnemonic doubling (`&&` -> `&`) applied by `menu_model`.
fn unescape_ampersands(text: &str) -> String {
    if text.contains("&&") {
        text.replace("&&", "&")
    } else {
        text.to_string()
    }
}

/// Derives the compact right-aligned header status badge text and RGB color.
fn header_status(entries: &[MenuEntry]) -> (String, u32) {
    let is_offline = entries.iter().any(|e| matches!(e.action(), Some(MenuAction::StartServe)));
    if is_offline {
        return ("OFFLINE".to_string(), palette::DOT_EMBER);
    }
    if let Some(n) = heading_count(entries, "Needs you") {
        return (format!("{n} needs you"), palette::DOT_EMBER);
    }
    if let Some(n) = heading_count(entries, "Running") {
        return (format!("{n} active"), palette::DOT_GREEN);
    }
    for entry in entries {
        if let MenuEntry::Note(text) = entry {
            if let Some(after) = text.strip_prefix("Anvil: ") {
                if let Some(badge) = extract_running_badge(after) {
                    return (format!("Anvil · {badge}"), palette::DOT_GREEN);
                }
            }
        }
    }
    ("ONLINE".to_string(), palette::DOT_GREEN)
}

fn heading_count(entries: &[MenuEntry], prefix: &str) -> Option<u32> {
    for entry in entries {
        if let MenuEntry::Heading(text) = entry {
            if let Some(rest) = text.strip_prefix(prefix) {
                let inner = rest.trim().strip_prefix('(')?.strip_suffix(')')?;
                if let Ok(n) = inner.trim().parse::<u32>() {
                    if n > 0 {
                        return Some(n);
                    }
                }
            }
        }
    }
    None
}

fn extract_running_badge(anvil_body: &str) -> Option<String> {
    for part in anvil_body.split(['·', ',']) {
        let trimmed = part.trim();
        if let Some(num_str) = trimmed.strip_suffix(" running") {
            if let Ok(n) = num_str.trim().parse::<u32>() {
                if n > 0 {
                    return Some(format!("{n} running"));
                }
            }
        }
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    Heading,
    Item,
    Note,
    Separator,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PopupRow {
    pub y: i32,
    pub height: i32,
    pub kind: RowKind,
    pub clickable: bool,
    pub action: Option<MenuAction>,
    pub dot: Option<Dot>,
    pub tag: Option<ProviderTag>,
    pub text: String,
    pub quota_pct: Option<u8>,
}

/// The monitor work area in screen coordinates (taskbar excluded).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PopupLayout {
    pub dpi: u32,
    pub width: i32,
    pub height: i32,
    pub header_height: i32,
    pub status_text: String,
    pub status_color: u32,
    pub rows: Vec<PopupRow>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum SectionPriority {
    Idle = 0,
    Running = 1,
    NeedsYou = 2,
}

enum LayoutChunk {
    Section {
        priority: SectionPriority,
        heading: MenuEntry,
        items: Vec<MenuEntry>,
        overflow: usize,
    },
    Other(MenuEntry),
}

fn section_priority(label: &str) -> Option<SectionPriority> {
    let lower = label.to_ascii_lowercase();
    if lower.starts_with("idle") {
        Some(SectionPriority::Idle)
    } else if lower.starts_with("running") {
        Some(SectionPriority::Running)
    } else if lower.starts_with("needs you") {
        Some(SectionPriority::NeedsYou)
    } else {
        None
    }
}

fn parse_more_count(label: &str) -> Option<usize> {
    let rest = label.strip_prefix('+')?;
    let num = rest.strip_suffix(" more in Hearth")?;
    num.parse::<usize>().ok()
}

fn overflow_entry(count: usize) -> MenuEntry {
    MenuEntry::Item {
        label: format!("+{count} more in Hearth"),
        action: MenuAction::OpenHearth,
        dot: None,
    }
}

fn entries_height(entries: &[MenuEntry], dpi: u32) -> i32 {
    let header_h = scale_px(HEADER_HEIGHT_LOGICAL, dpi);
    let heading_h = scale_px(HEADING_HEIGHT_LOGICAL, dpi);
    let item_h = scale_px(ITEM_HEIGHT_LOGICAL, dpi);
    let note_h = scale_px(NOTE_HEIGHT_LOGICAL, dpi);
    let sep_h = scale_px(SEPARATOR_HEIGHT_LOGICAL, dpi);
    let bottom_pad = scale_px(BOTTOM_PAD_LOGICAL, dpi);
    let body_h: i32 = entries
        .iter()
        .map(|e| match e {
            MenuEntry::Heading(_) => heading_h,
            MenuEntry::Item { .. } => item_h,
            MenuEntry::Note(_) => note_h,
            MenuEntry::Separator => sep_h,
        })
        .sum();
    header_h + body_h + bottom_pad
}

fn parse_chunks(entries: &[MenuEntry]) -> Vec<LayoutChunk> {
    let mut chunks = Vec::new();
    let mut i = 0;
    while i < entries.len() {
        if let MenuEntry::Heading(ref label) = entries[i] {
            if let Some(priority) = section_priority(label) {
                let heading = entries[i].clone();
                let mut items = Vec::new();
                let mut overflow = 0usize;
                i += 1;
                while i < entries.len() {
                    match &entries[i] {
                        MenuEntry::Item { action: MenuAction::OpenSession(_), .. } => {
                            items.push(entries[i].clone());
                            i += 1;
                        }
                        MenuEntry::Item { label, action: MenuAction::OpenHearth, dot: None } => {
                            if let Some(n) = parse_more_count(label) {
                                overflow += n;
                                i += 1;
                            } else {
                                break;
                            }
                        }
                        _ => break,
                    }
                }
                chunks.push(LayoutChunk::Section { priority, heading, items, overflow });
                continue;
            }
        }
        chunks.push(LayoutChunk::Other(entries[i].clone()));
        i += 1;
    }
    chunks
}

fn materialize_chunks(chunks: &[LayoutChunk]) -> Vec<MenuEntry> {
    let mut collapsed_overflow = 0usize;
    let mut last_nonempty_section: Option<usize> = None;
    let mut last_any_section: Option<usize> = None;
    for (idx, chunk) in chunks.iter().enumerate() {
        if let LayoutChunk::Section { items, overflow, .. } = chunk {
            last_any_section = Some(idx);
            if items.is_empty() {
                collapsed_overflow += *overflow;
            } else {
                last_nonempty_section = Some(idx);
            }
        }
    }

    let mut out = Vec::new();
    for (idx, chunk) in chunks.iter().enumerate() {
        match chunk {
            LayoutChunk::Other(entry) => out.push(entry.clone()),
            LayoutChunk::Section { heading, items, overflow, .. } => {
                if items.is_empty() {
                    if last_nonempty_section.is_none()
                        && last_any_section == Some(idx)
                        && collapsed_overflow > 0
                    {
                        out.push(overflow_entry(collapsed_overflow));
                    }
                    continue;
                }
                out.push(heading.clone());
                out.extend(items.iter().cloned());
                let extra = if last_nonempty_section == Some(idx) { collapsed_overflow } else { 0 };
                let total_overflow = *overflow + extra;
                if total_overflow > 0 {
                    out.push(overflow_entry(total_overflow));
                }
            }
        }
    }
    out
}

fn clamp_entries_to_height(entries: &[MenuEntry], dpi: u32, max_height: i32) -> Vec<MenuEntry> {
    let mut chunks = parse_chunks(entries);
    loop {
        let candidate = materialize_chunks(&chunks);
        if entries_height(&candidate, dpi) <= max_height {
            return candidate;
        }
        // Trim lowest-priority section first (`Idle`, then `Running`, then `NeedsYou`),
        // keeping at least 1 row in `NeedsYou` if present.
        let victim = chunks
            .iter()
            .enumerate()
            .filter_map(|(idx, c)| match c {
                LayoutChunk::Section { priority, items, .. } => {
                    let min_keep = if *priority == SectionPriority::NeedsYou { 1 } else { 0 };
                    (items.len() > min_keep).then_some((*priority, idx))
                }
                LayoutChunk::Other(_) => None,
            })
            .min_by_key(|&(priority, idx)| (priority, std::cmp::Reverse(idx)))
            .map(|(_, idx)| idx);

        let Some(idx) = victim else {
            return candidate;
        };
        if let LayoutChunk::Section { items, overflow, .. } = &mut chunks[idx] {
            if items.pop().is_some() {
                *overflow += 1;
            }
        }
    }
}

impl PopupLayout {
    /// Computes the full DPI-scaled layout for `entries` at the default 360px logical width.
    pub fn build(entries: &[MenuEntry], dpi: u32) -> PopupLayout {
        Self::build_clamped_in_work_area(entries, dpi, i32::MAX, i32::MAX)
    }

    /// Computes the full DPI-scaled layout, clamping width smoothly to `max_width` if a monitor is narrow.
    pub fn build_clamped(entries: &[MenuEntry], dpi: u32, max_width: i32) -> PopupLayout {
        Self::build_clamped_in_work_area(entries, dpi, max_width, i32::MAX)
    }

    /// Computes the DPI-scaled layout clamped to `(max_width, max_height)` (in physical pixels at `dpi`).
    ///
    /// When height exceeds `max_height`, excess session rows are trimmed lowest-priority first
    /// (`IDLE`, then `RUNNING`, then `NEEDS YOU`, keeping at least 1 row in `NEEDS YOU` if present)
    /// and folded into a `"+N more in Hearth"` overflow row (`MenuAction::OpenHearth`). Header,
    /// quota/Anvil notes, and bottom actions are never dropped.
    pub fn build_clamped_in_work_area(
        entries: &[MenuEntry],
        dpi: u32,
        max_width: i32,
        max_height: i32,
    ) -> PopupLayout {
        let desired_w = scale_px(POPUP_WIDTH_LOGICAL, dpi);
        let min_w = scale_px(MIN_POPUP_WIDTH_LOGICAL, dpi).min(max_width.max(1));
        let width = desired_w.min(max_width).max(min_w);

        let header_height = scale_px(HEADER_HEIGHT_LOGICAL, dpi);
        let heading_h = scale_px(HEADING_HEIGHT_LOGICAL, dpi);
        let item_h = scale_px(ITEM_HEIGHT_LOGICAL, dpi);
        let note_h = scale_px(NOTE_HEIGHT_LOGICAL, dpi);
        let sep_h = scale_px(SEPARATOR_HEIGHT_LOGICAL, dpi);
        let bottom_pad = scale_px(BOTTOM_PAD_LOGICAL, dpi);

        // Derive the header badge from the full untrimmed entries so counts stay accurate.
        let (status_text, status_color) = header_status(entries);

        let clamped_owned;
        let effective_entries = if max_height < i32::MAX && entries_height(entries, dpi) > max_height {
            clamped_owned = clamp_entries_to_height(entries, dpi, max_height);
            clamped_owned.as_slice()
        } else {
            entries
        };

        let mut rows = Vec::with_capacity(effective_entries.len());
        let mut y = header_height;
        for entry in effective_entries {
            match entry {
                MenuEntry::Heading(label) => {
                    rows.push(PopupRow {
                        y,
                        height: heading_h,
                        kind: RowKind::Heading,
                        clickable: false,
                        action: None,
                        dot: None,
                        tag: None,
                        text: unescape_ampersands(label).to_uppercase(),
                        quota_pct: None,
                    });
                    y += heading_h;
                }
                MenuEntry::Item { label, action, dot } => {
                    let (tag, body) = split_provider_tag(label);
                    rows.push(PopupRow {
                        y,
                        height: item_h,
                        kind: RowKind::Item,
                        clickable: true,
                        action: Some(action.clone()),
                        dot: *dot,
                        tag,
                        text: unescape_ampersands(body),
                        quota_pct: None,
                    });
                    y += item_h;
                }
                MenuEntry::Note(label) => {
                    let text = unescape_ampersands(label);
                    let quota_pct = parse_quota_percent(&text);
                    rows.push(PopupRow {
                        y,
                        height: note_h,
                        kind: RowKind::Note,
                        clickable: false,
                        action: None,
                        dot: None,
                        tag: None,
                        text,
                        quota_pct,
                    });
                    y += note_h;
                }
                MenuEntry::Separator => {
                    rows.push(PopupRow {
                        y,
                        height: sep_h,
                        kind: RowKind::Separator,
                        clickable: false,
                        action: None,
                        dot: None,
                        tag: None,
                        text: String::new(),
                        quota_pct: None,
                    });
                    y += sep_h;
                }
            }
        }

        let height = y + bottom_pad;
        PopupLayout {
            dpi,
            width,
            height,
            header_height,
            status_text,
            status_color,
            rows,
        }
    }

    /// Returns the index of the clickable row under client coordinates `(x, y)`, if any.
    pub fn hit_test(&self, x: i32, y: i32) -> Option<usize> {
        if x < 0 || x >= self.width || y < self.header_height || y >= self.height {
            return None;
        }
        self.rows.iter().position(|r| r.clickable && y >= r.y && y < r.y + r.height)
    }

    /// Moves keyboard selection across clickable rows only, skipping headings, notes, and separators.
    /// Wraps around at either end; returns `None` if there are no clickable rows.
    pub fn step_selection(&self, current: Option<usize>, delta: i32) -> Option<usize> {
        let clickable: Vec<usize> = self
            .rows
            .iter()
            .enumerate()
            .filter_map(|(i, r)| r.clickable.then_some(i))
            .collect();
        if clickable.is_empty() {
            return None;
        }
        let len = clickable.len() as isize;
        let next_pos = match current.and_then(|c| clickable.iter().position(|&i| i == c)) {
            None => {
                if delta < 0 {
                    len - 1
                } else {
                    0
                }
            }
            Some(pos) => {
                let raw = pos as isize + delta as isize;
                ((raw % len) + len) % len
            }
        };
        Some(clickable[next_pos as usize])
    }
}

/// Anchors a popup of `(width, height)` cleanly beside `(anchor_x, anchor_y)` inside `work`.
/// Bottom-right aligns above the anchor for a standard bottom taskbar, flips below for a top taskbar,
/// and clamps on all four edges so the popup never clips off-screen.
pub fn place_popup(anchor_x: i32, anchor_y: i32, width: i32, height: i32, work: WorkRect) -> (i32, i32) {
    let work_w = (work.right - work.left).max(0);
    let work_h = (work.bottom - work.top).max(0);
    let margin_x = if work_w >= width + SCREEN_MARGIN * 2 { SCREEN_MARGIN } else { 0 };
    let margin_y = if work_h >= height + SCREEN_MARGIN * 2 { SCREEN_MARGIN } else { 0 };

    let min_x = work.left + margin_x;
    let max_x = (work.right - width - margin_x).max(min_x);
    let x = (anchor_x - width).clamp(min_x, max_x);

    let min_y = work.top + margin_y;
    let max_y = (work.bottom - height - margin_y).max(min_y);
    let raw_y = if anchor_y >= work.top + height + ANCHOR_GAP {
        anchor_y.min(work.bottom) - height - ANCHOR_GAP
    } else {
        anchor_y.max(work.top) + ANCHOR_GAP
    };
    let y = raw_y.clamp(min_y, max_y);
    (x, y)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu_model::{MenuAction, MenuEntry};

    fn sample_entries() -> Vec<MenuEntry> {
        vec![
            MenuEntry::Heading("Needs you (1)".into()),
            MenuEntry::Item {
                label: "[CLAUDE] hearth · fix popup (permission)".into(),
                action: MenuAction::OpenSession("s1".into()),
                dot: Some(Dot::Ember),
            },
            MenuEntry::Heading("Running (1)".into()),
            MenuEntry::Item {
                label: "[AGY] hearth · build tray".into(),
                action: MenuAction::OpenSession("s2".into()),
                dot: Some(Dot::Green),
            },
            MenuEntry::Separator,
            MenuEntry::Note("CLAUDE quota: 5h 40% (2h) · Wk 70%".into()),
            MenuEntry::Note("Anvil: 1 running".into()),
            MenuEntry::Separator,
            MenuEntry::Item {
                label: "Open Hearth".into(),
                action: MenuAction::OpenHearth,
                dot: None,
            },
            MenuEntry::Item {
                label: "Quit tray".into(),
                action: MenuAction::Quit,
                dot: None,
            },
        ]
    }

    #[test]
    fn split_provider_tag_parses_known_tags_and_plain_labels() {
        let (tag, body) = split_provider_tag("[CLAUDE] hearth · title");
        assert_eq!(tag, Some(ProviderTag { label: "CLAUDE".into(), fg: 0xD9_8262, bg: 0x28_1D18 }));
        assert_eq!(body, "hearth · title");

        let (tag, body) = split_provider_tag("[AGY] hearth · run");
        assert_eq!(tag, Some(ProviderTag { label: "AGY".into(), fg: 0x6B_A8F2, bg: 0x18_2334 }));
        assert_eq!(body, "hearth · run");

        let (tag, body) = split_provider_tag("[OC] repo · task");
        assert_eq!(tag, Some(ProviderTag { label: "OC".into(), fg: 0x38_BDF8, bg: 0x11_2430 }));
        assert_eq!(body, "repo · task");

        let (tag, body) = split_provider_tag("[OR] repo · task");
        assert_eq!(tag, Some(ProviderTag { label: "OR".into(), fg: 0xA7_8BFA, bg: 0x21_1A33 }));
        assert_eq!(body, "repo · task");

        let (tag, body) = split_provider_tag("[GROQ] hearth · fast");
        assert_eq!(tag, Some(ProviderTag { label: "GROQ".into(), fg: 0xF8_7171, bg: 0x2B_181A }));
        assert_eq!(body, "hearth · fast");

        let (tag, body) = split_provider_tag("[MISTRAL] hearth · chat");
        assert_eq!(tag, Some(ProviderTag { label: "MISTRAL".into(), fg: 0xFB_923C, bg: 0x2A_1D12 }));
        assert_eq!(body, "hearth · chat");

        let (tag, body) = split_provider_tag("[AI STUDIO] hearth · gen");
        assert_eq!(tag, Some(ProviderTag { label: "AI STUDIO".into(), fg: 0x2D_D4BF, bg: 0x12_2626 }));
        assert_eq!(body, "hearth · gen");

        let (tag, body) = split_provider_tag("[OTHER] hearth · custom");
        assert_eq!(tag, Some(ProviderTag { label: "OTHER".into(), fg: 0x38_BDF8, bg: 0x11_2430 }));
        assert_eq!(body, "hearth · custom");

        assert_eq!(split_provider_tag("Open Hearth"), (None, "Open Hearth"));
        assert_eq!(split_provider_tag("[lowercase] text"), (None, "[lowercase] text"));
        assert_eq!(split_provider_tag("[CLAUDE]nospace"), (None, "[CLAUDE]nospace"));
        assert_eq!(split_provider_tag("[UNCLOSED text"), (None, "[UNCLOSED text"));
    }

    #[test]
    fn parse_quota_percent_handles_single_and_multi_buckets() {
        assert_eq!(parse_quota_percent("AGY quota: Wk 25%"), Some(25));
        assert_eq!(parse_quota_percent("CLAUDE quota: 5h 40% (2h) · Wk 70%"), Some(40));
        // Desktop parity: 5h is primary unless weekly is critically exhausted (<= 1%).
        assert_eq!(parse_quota_percent("CLAUDE quota: 5h 85% (2h) · Wk 12%"), Some(85));
        assert_eq!(parse_quota_percent("AGY quota: 5h 95% (now) · Wk 29%"), Some(95));
        assert_eq!(quota_bar_rgb(parse_quota_percent("AGY quota: 5h 95% (now) · Wk 29%").unwrap()), palette::QUOTA_GREEN);
        assert_eq!(parse_quota_percent("AGY quota: 5h 95% (now) · Wk 0%"), Some(0));
        assert_eq!(quota_bar_rgb(parse_quota_percent("AGY quota: 5h 95% (now) · Wk 0%").unwrap()), palette::QUOTA_RED);
        assert_eq!(parse_quota_percent("AGY quota: 5h 95% (now) · Wk 1%"), Some(1));
        assert_eq!(quota_bar_rgb(parse_quota_percent("AGY quota: 5h 95% (now) · Wk 1%").unwrap()), palette::QUOTA_RED);
        assert_eq!(parse_quota_percent("CLAUDE quota: ~5h 5% (13m) · ~wk 48%"), Some(5));
        assert_eq!(quota_bar_rgb(parse_quota_percent("CLAUDE quota: ~5h 5% (13m) · ~wk 48%").unwrap()), palette::QUOTA_RED);
        assert_eq!(parse_quota_percent("Anvil: idle"), None);
        assert_eq!(parse_quota_percent("2 unread mail"), None);
        assert_eq!(parse_quota_percent("Usage: 140%"), Some(100));
    }

    #[test]
    fn build_clamped_in_work_area_trims_sessions_lowest_priority_first_and_preserves_actions() {
        let mut entries = Vec::new();
        entries.push(MenuEntry::Heading("Needs you (8)".into()));
        for i in 0..8 {
            entries.push(MenuEntry::Item {
                label: format!("[CLAUDE] hearth · needs {i}"),
                action: MenuAction::OpenSession(format!("n{i}")),
                dot: Some(Dot::Ember),
            });
        }
        entries.push(MenuEntry::Heading("Running (8)".into()));
        for i in 0..8 {
            entries.push(MenuEntry::Item {
                label: format!("[AGY] hearth · running {i}"),
                action: MenuAction::OpenSession(format!("r{i}")),
                dot: Some(Dot::Green),
            });
        }
        entries.push(MenuEntry::Heading("Idle (6)".into()));
        for i in 0..6 {
            entries.push(MenuEntry::Item {
                label: format!("[AGY] hearth · idle {i}"),
                action: MenuAction::OpenSession(format!("i{i}")),
                dot: Some(Dot::Steel),
            });
        }
        entries.push(MenuEntry::Separator);
        entries.push(MenuEntry::Note("AGY quota: 5h 95% (now) · Wk 29%".into()));
        entries.push(MenuEntry::Note("Anvil: 2 running".into()));
        entries.push(MenuEntry::Separator);
        entries.push(MenuEntry::Item {
            label: "Open Hearth".into(),
            action: MenuAction::OpenHearth,
            dot: None,
        });
        entries.push(MenuEntry::Item {
            label: "New Session...".into(),
            action: MenuAction::NewSession,
            dot: None,
        });
        entries.push(MenuEntry::Item {
            label: "Start with Windows".into(),
            action: MenuAction::ToggleStartup,
            dot: None,
        });
        entries.push(MenuEntry::Item {
            label: "Quit tray".into(),
            action: MenuAction::Quit,
            dot: None,
        });

        let max_h = 420;
        let layout = PopupLayout::build_clamped_in_work_area(&entries, 96, 360, max_h);
        assert!(layout.height <= max_h, "height {} exceeded max {}", layout.height, max_h);
        assert_eq!(layout.status_text, "8 needs you");

        // All bottom actions and status notes are preserved.
        let texts: Vec<&str> = layout.rows.iter().map(|r| r.text.as_str()).collect();
        assert!(texts.contains(&"Open Hearth"));
        assert!(texts.contains(&"New Session..."));
        assert!(texts.contains(&"Start with Windows"));
        assert!(texts.contains(&"Quit tray"));
        assert!(texts.contains(&"AGY quota: 5h 95% (now) · Wk 29%"));
        assert!(texts.contains(&"Anvil: 2 running"));

        // Needs-you rows remain present (lowest-priority Idle/Running trimmed first).
        let visible_sessions = layout
            .rows
            .iter()
            .filter(|r| matches!(r.action, Some(MenuAction::OpenSession(_))))
            .count();
        let needs_visible = layout
            .rows
            .iter()
            .filter(|r| r.dot == Some(Dot::Ember))
            .count();
        let running_visible = layout
            .rows
            .iter()
            .filter(|r| r.dot == Some(Dot::Green))
            .count();
        let idle_visible = layout
            .rows
            .iter()
            .filter(|r| r.dot == Some(Dot::Steel))
            .count();
        assert!(needs_visible >= 1, "at least one NEEDS YOU row must remain");
        assert_eq!(idle_visible, 0, "IDLE should be trimmed first");
        assert_eq!(running_visible, 0, "RUNNING should be trimmed before NEEDS YOU");

        let more_total: usize = layout
            .rows
            .iter()
            .filter(|r| r.action == Some(MenuAction::OpenHearth))
            .filter_map(|r| parse_more_count(&r.text))
            .sum();
        assert!(more_total > 0, "trimmed sessions must fold into +N more in Hearth");
        assert_eq!(visible_sessions + more_total, 22, "visible + overflow must equal all 22 sessions");
    }

    #[test]
    fn build_clamped_in_work_area_folds_existing_overflow_counts() {
        let entries = vec![
            MenuEntry::Heading("Needs you (2)".into()),
            MenuEntry::Item {
                label: "hearth · n0".into(),
                action: MenuAction::OpenSession("n0".into()),
                dot: Some(Dot::Ember),
            },
            MenuEntry::Item {
                label: "hearth · n1".into(),
                action: MenuAction::OpenSession("n1".into()),
                dot: Some(Dot::Ember),
            },
            MenuEntry::Heading("Idle (7)".into()),
            MenuEntry::Item {
                label: "hearth · i0".into(),
                action: MenuAction::OpenSession("i0".into()),
                dot: Some(Dot::Steel),
            },
            MenuEntry::Item {
                label: "hearth · i1".into(),
                action: MenuAction::OpenSession("i1".into()),
                dot: Some(Dot::Steel),
            },
            MenuEntry::Item {
                label: "+5 more in Hearth".into(),
                action: MenuAction::OpenHearth,
                dot: None,
            },
            MenuEntry::Separator,
            MenuEntry::Note("Anvil: idle".into()),
            MenuEntry::Separator,
            MenuEntry::Item { label: "Open Hearth".into(), action: MenuAction::OpenHearth, dot: None },
            MenuEntry::Item { label: "Quit tray".into(), action: MenuAction::Quit, dot: None },
        ];
        // Full height: 34 + 24 + 60 + 24 + 90 + 9 + 22 + 9 + 60 + 8 = 340.
        // Force trimming inside Idle while preserving both Needs you rows and both actions.
        let layout = PopupLayout::build_clamped_in_work_area(&entries, 96, 360, 290);
        assert!(layout.height <= 290, "height {} exceeded 290", layout.height);
        let visible_sessions = layout
            .rows
            .iter()
            .filter(|r| matches!(r.action, Some(MenuAction::OpenSession(_))))
            .count();
        let more_total: usize = layout
            .rows
            .iter()
            .filter(|r| r.action == Some(MenuAction::OpenHearth))
            .filter_map(|r| parse_more_count(&r.text))
            .sum();
        assert_eq!(visible_sessions + more_total, 9);
        assert!(layout.rows.iter().any(|r| r.text == "Open Hearth"));
        assert!(layout.rows.iter().any(|r| r.text == "Quit tray"));
    }

    #[test]
    fn build_clamped_in_work_area_scales_with_hi_dpi_and_preserves_unclamped_layout() {
        let entries = sample_entries();
        let full_144 = PopupLayout::build(&entries, 144);
        // When max_height is generous, layout is completely unchanged.
        let same = PopupLayout::build_clamped_in_work_area(&entries, 144, 1920, 2000);
        assert_eq!(same, full_144);
    }

    #[test]
    fn place_popup_keeps_popup_inside_work_area_for_all_taskbar_positions() {
        // Bottom-right taskbar (1920x1080 with 40px taskbar).
        let bottom = WorkRect { left: 0, top: 0, right: 1920, bottom: 1040 };
        let (x, y) = place_popup(1800, 1060, 360, 300, bottom);
        assert_eq!((x, y), (1440, 734));
        assert!(x >= bottom.left && x + 360 <= bottom.right);
        assert!(y >= bottom.top && y + 300 <= bottom.bottom);

        // Top taskbar (1920x1080 with 40px taskbar at top).
        let top = WorkRect { left: 0, top: 40, right: 1920, bottom: 1080 };
        let (x, y) = place_popup(1750, 20, 360, 300, top);
        assert_eq!((x, y), (1390, 46));
        assert!(x >= top.left && x + 360 <= top.right);
        assert!(y >= top.top && y + 300 <= top.bottom);

        // Left-edge click clamps to left margin.
        let (x, y) = place_popup(20, 1060, 360, 300, bottom);
        assert_eq!((x, y), (6, 734));

        // Right-edge click clamps to right margin.
        let (x, y) = place_popup(2100, 1060, 360, 300, bottom);
        assert_eq!((x, y), (1554, 734));

        // Very tall popup on a short monitor clamps top to work.top.
        let tiny = WorkRect { left: 0, top: 0, right: 300, bottom: 200 };
        let (x, y) = place_popup(150, 190, 280, 500, tiny);
        assert!(x >= tiny.left && y == tiny.top);
    }

    #[test]
    fn layout_builds_scaled_geometry_status_and_unescapes_ampersands() {
        let mut entries = sample_entries();
        entries.push(MenuEntry::Item {
            label: "R&&D tools".into(),
            action: MenuAction::NewSession,
            dot: None,
        });
        let layout = PopupLayout::build(&entries, 96);
        assert_eq!(layout.width, 360);
        assert_eq!(layout.header_height, 34);
        assert_eq!(layout.status_text, "1 needs you");
        assert_eq!(layout.status_color, palette::DOT_EMBER);
        assert_eq!(layout.rows[0].text, "NEEDS YOU (1)");
        assert_eq!(layout.rows[1].tag.as_ref().map(|t| t.label.as_str()), Some("CLAUDE"));
        assert_eq!(layout.rows[1].text, "hearth · fix popup (permission)");
        assert_eq!(layout.rows[5].quota_pct, Some(40));
        assert_eq!(layout.rows.last().unwrap().text, "R&D tools");

        let expected_h = 34 + 24 + 30 + 24 + 30 + 9 + 22 + 22 + 9 + 30 + 30 + 30 + 8;
        assert_eq!(layout.height, expected_h);

        let hi_dpi = PopupLayout::build(&entries, 144);
        assert_eq!(hi_dpi.width, 540);
        assert_eq!(hi_dpi.header_height, 51);

        let offline = PopupLayout::build(&[
            MenuEntry::Note("hearth serve is not running".into()),
            MenuEntry::Item { label: "Start Hearth daemon".into(), action: MenuAction::StartServe, dot: None },
        ], 96);
        assert_eq!(offline.status_text, "OFFLINE");
        assert_eq!(offline.status_color, palette::DOT_EMBER);
    }

    #[test]
    fn hit_test_ignores_non_clickable_rows_and_hits_items() {
        let layout = PopupLayout::build(&sample_entries(), 96);
        // Header strip.
        assert_eq!(layout.hit_test(50, 10), None);
        // Outside X bounds.
        assert_eq!(layout.hit_test(-1, layout.rows[1].y + 5), None);
        assert_eq!(layout.hit_test(layout.width, layout.rows[1].y + 5), None);
        // Non-clickable rows: heading, separator, note.
        for idx in [0, 2, 4, 5, 6, 7] {
            let r = &layout.rows[idx];
            assert_eq!(layout.hit_test(40, r.y + r.height / 2), None, "row {idx} should not hit");
        }
        // Clickable items.
        for idx in [1, 3, 8, 9] {
            let r = &layout.rows[idx];
            assert_eq!(layout.hit_test(40, r.y + r.height / 2), Some(idx), "row {idx} should hit");
        }
    }

    #[test]
    fn step_selection_cycles_only_through_clickable_items() {
        let layout = PopupLayout::build(&sample_entries(), 96);
        // Clickable indices are: [1, 3, 8, 9]
        assert_eq!(layout.step_selection(None, 1), Some(1));
        assert_eq!(layout.step_selection(Some(1), 1), Some(3));
        assert_eq!(layout.step_selection(Some(3), 1), Some(8));
        assert_eq!(layout.step_selection(Some(8), 1), Some(9));
        assert_eq!(layout.step_selection(Some(9), 1), Some(1));
        assert_eq!(layout.step_selection(None, -1), Some(9));
        assert_eq!(layout.step_selection(Some(1), -1), Some(9));
        assert_eq!(layout.step_selection(Some(9), -1), Some(8));

        let empty = PopupLayout::build(&[MenuEntry::Note("No session is open".into())], 96);
        assert_eq!(empty.step_selection(None, 1), None);
    }

    #[test]
    fn to_colorref_swaps_red_and_blue_channels() {
        assert_eq!(palette::to_colorref(0x0F_1217), 0x0017_120F);
        assert_eq!(palette::to_colorref(0xE0_7A5F), 0x005F_7AE0);
        assert_eq!(palette::to_colorref(0x22_C55E), 0x005E_C522);
    }
}
