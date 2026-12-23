//! Rich message formatting: extracts clickable `file:///` links, inline image previews,
//! fenced code blocks, headings, and clean readable prose from agent responses.

use hearth_core::extract_png_paths;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedLink {
    pub label: String,
    pub path: PathBuf,
    pub line: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContentBlock {
    /// Its level (1 to 6) and text. This text, a paragraph's, a quote's and a cell's keep their inline marks.
    Heading(u8, String),
    Paragraph(String),
    Code { lang: String, code: String },
    List(Vec<crate::markdown::ListItem>),
    /// `rows[0]` is the header; every row has a cell per column.
    Table { align: Vec<crate::markdown::ColumnAlign>, rows: Vec<Vec<String>> },
    Quote(String),
    Rule,
}

#[derive(Debug, Clone, Default)]
pub struct ParsedMessage {
    pub blocks: Vec<ContentBlock>,
    pub links: Vec<ExtractedLink>,
    pub images: Vec<PathBuf>,
}

pub fn parse_rich_message(raw: &str) -> ParsedMessage {
    let mut out = ParsedMessage::default();

    // 1. Collect image paths referenced anywhere in the message (local safe paths only — S1).
    for p in extract_png_paths(raw) {
        // Out of an address, "%20" is a space: the same file as the link names, not another one.
        let address = format!("file:///{}", p.display());
        let p = if address.contains('%') && raw.contains(&address) { parse_file_uri(&address).map_or(p, |(file, _)| file) } else { p };
        if is_safe_local_path(&p) && !out.images.contains(&p) {
            out.images.push(p);
        }
    }

    // 2. Split off fenced code; the lines between, with their `[label](file:///...)` links turned into labels and
    // clickable chips, are read as markdown (`markdown::blocks`).
    let mut in_code = false;
    let mut code_lang = String::new();
    let mut code_buf: Vec<&str> = Vec::new();
    let mut lines: Vec<String> = Vec::new();
    for raw_line in raw.lines() {
        if let Some(rest) = raw_line.trim_start().strip_prefix("```") {
            if in_code {
                push_code(&mut out.blocks, std::mem::take(&mut code_lang), &mut code_buf);
            } else {
                out.blocks.extend(crate::markdown::blocks(&std::mem::take(&mut lines)));
                code_lang = rest.trim().to_string();
            }
            in_code = !in_code;
        } else if in_code {
            code_buf.push(raw_line);
        } else {
            lines.push(extract_links_and_clean(raw_line.trim_end(), &mut out.links, &mut out.images));
        }
    }
    // A fence still open is a reply still being written.
    push_code(&mut out.blocks, code_lang, &mut code_buf);
    out.blocks.extend(crate::markdown::blocks(&lines));

    if out.blocks.is_empty() && !raw.trim().is_empty() {
        out.blocks.push(ContentBlock::Paragraph(raw.trim().to_string()));
    }

    out
}

fn push_code(blocks: &mut Vec<ContentBlock>, lang: String, lines: &mut Vec<&str>) {
    let code = lines.join("\n").trim_end().to_string();
    lines.clear();
    if !code.trim().is_empty() {
        blocks.push(ContentBlock::Code { lang, code });
    }
}

/// Replaces markdown `[label](file:///...)` links and bare `file:///...` URIs with clean readable
/// labels, recording structured `ExtractedLink` entries (and adding image links to `images`).
fn extract_links_and_clean(
    line: &str,
    links: &mut Vec<ExtractedLink>,
    images: &mut Vec<PathBuf>,
) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;

    // 1. Parse `[label](url)` markdown links
    while let Some(open_br) = rest.find('[') {
        let before = &rest[..open_br];
        let after_br = &rest[open_br + 1..];
        if let Some(close_br) = after_br.find("](") {
            let label = &after_br[..close_br];
            let after_paren = &after_br[close_br + 2..];
            if let Some(close_paren) = after_paren.find(')') {
                let target = &after_paren[..close_paren];
                if let Some((path, line_no)) = parse_file_uri(target) {
                    // The "!" of a Markdown image is no text.
                    out.push_str(if is_image_path(&path) { before.strip_suffix('!').unwrap_or(before) } else { before });
                    let display_label = if label.trim().is_empty() {
                        path.file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("file")
                            .to_string()
                    } else {
                        label.trim().to_string()
                    };
                    out.push_str(&display_label);
                    record_link_or_image(display_label, path, line_no, links, images);
                    rest = &after_paren[close_paren + 1..];
                    continue;
                }
            }
        }
        // Not a file:// markdown link: advance past `[`
        out.push_str(&rest[..open_br + 1]);
        rest = &rest[open_br + 1..];
    }
    out.push_str(rest);

    // 2. Clean any remaining bare `file:///...` tokens
    let mut final_out = String::with_capacity(out.len());
    let mut rem = out.as_str();
    while let Some(pos) = rem.find("file://") {
        final_out.push_str(&rem[..pos]);
        let after = &rem[pos..];
        let end = after
            .find(|c: char| c.is_whitespace() || matches!(c, ')' | ']' | '"' | '\'' | ',' | ';'))
            .unwrap_or(after.len());
        let token = &after[..end];
        if let Some((path, line_no)) = parse_file_uri(token) {
            let label = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("file")
                .to_string();
            final_out.push_str(&label);
            record_link_or_image(label, path, line_no, links, images);
        } else {
            final_out.push_str(token);
        }
        rem = &after[end..];
    }
    final_out.push_str(rem);
    final_out
}

fn record_link_or_image(
    label: String,
    path: PathBuf,
    line: Option<u32>,
    links: &mut Vec<ExtractedLink>,
    images: &mut Vec<PathBuf>,
) {
    if is_image_path(&path) && !images.contains(&path) {
        images.push(path.clone());
    }
    if !links.iter().any(|l| l.path == path && l.line == line) {
        links.push(ExtractedLink { label, path, line });
    }
}

fn is_image_path(path: &PathBuf) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case("png")
                || ext.eq_ignore_ascii_case("jpg")
                || ext.eq_ignore_ascii_case("jpeg")
                || ext.eq_ignore_ascii_case("webp")
        })
}

/// Rejects UNC / network paths (`\\host\share`, `//host/share`, `\\?\...`) so transcript text
/// can never trigger automatic SMB authentication or NTLM credential leaks (S1).
pub fn is_safe_local_path(path: &std::path::Path) -> bool {
    let raw = path.to_string_lossy();
    if raw.is_empty() {
        return false;
    }
    if raw.starts_with("\\\\") || raw.starts_with("//") {
        return false;
    }
    #[cfg(windows)]
    {
        let b = raw.as_bytes();
        // On Windows require an explicit drive-letter path (`C:\...` or `C:/...`).
        b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')
    }
    #[cfg(not(windows))]
    {
        raw.starts_with('/')
    }
}

pub fn parse_file_uri(uri: &str) -> Option<(PathBuf, Option<u32>)> {
    let trimmed = uri.trim();
    let rest = trimmed.strip_prefix("file://")?;
    let (raw_path, fragment) = match rest.split_once('#') {
        Some((p, f)) => (p, Some(f)),
        None => (rest, None),
    };
    let line = fragment.and_then(|f| {
        let digits: String = f
            .trim_start_matches(['L', 'l'])
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        digits.parse::<u32>().ok()
    });
    let decoded = percent_decode(raw_path);
    // Reject UNC / remote host forms (`file:////host/share`, `file://host/share`, `file:///\\host\share`) (S1).
    if decoded.starts_with("//") || decoded.starts_with("\\\\") || decoded.contains("\\\\") {
        return None;
    }
    // `file://host/share` (non-empty authority that isn't `localhost` and doesn't start with `/`)
    let local_part = if let Some(after_slash) = decoded.strip_prefix('/') {
        after_slash
    } else if let Some(after_lh) = decoded
        .strip_prefix("localhost/")
        .or_else(|| decoded.strip_prefix("LOCALHOST/"))
    {
        after_lh
    } else {
        // Non-empty remote host in `file://<host>/...` — reject!
        return None;
    };
    let stripped = local_part.trim_start_matches('/');
    if stripped.starts_with("\\\\") || stripped.starts_with("//") || stripped.starts_with('?') {
        return None;
    }
    let normalized = if stripped.len() >= 2
        && stripped.as_bytes()[0].is_ascii_alphabetic()
        && stripped.as_bytes()[1] == b':'
    {
        if cfg!(windows) {
            stripped.replace('/', "\\")
        } else {
            stripped.to_string()
        }
    } else if cfg!(windows) {
        // On Windows, reject non-drive paths from file:// URIs to avoid relative/UNC ambiguity.
        return None;
    } else {
        format!("/{stripped}")
    };
    if normalized.is_empty() {
        return None;
    }
    let pb = PathBuf::from(normalized);
    if !is_safe_local_path(&pb) {
        return None;
    }
    Some((pb, line))
}

pub(crate) fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex_str, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Exports a session's metadata, notes, and recent messages as crisp Markdown.
pub fn format_session_markdown(session: &hearth_core::SessionRecord) -> String {
    let mut out = String::new();
    out.push_str(&format!("# {}\n\n", session.display_title()));
    out.push_str(&format!("- **Provider:** {}\n", session.provider.label()));
    if !session.model.trim().is_empty() {
        out.push_str(&format!("- **Model:** `{}`\n", session.model.trim()));
    }
    out.push_str(&format!("- **Repo:** `{}`\n", session.repo));
    if let Some(branch) = session.branch.as_deref().filter(|b| !b.trim().is_empty()) {
        out.push_str(&format!("- **Branch:** `{}`\n", branch.trim()));
    }
    out.push_str(&format!("- **Session ID:** `{}`\n", session.id));
    if !session.notes.trim().is_empty() {
        out.push_str("\n## Notes\n\n");
        out.push_str(session.notes.trim());
        out.push('\n');
    }
    if !session.recent_messages.is_empty() {
        out.push_str("\n## Transcript\n\n");
        for msg in &session.recent_messages {
            let role_label = match msg.role.to_ascii_lowercase().as_str() {
                "user" => "User".to_string(),
                "assistant" => "Assistant".to_string(),
                "tool" => match msg.tool_name.as_deref().filter(|t| !t.trim().is_empty()) {
                    Some(name) => format!("Tool (`{}`)", name.trim()),
                    None => "Tool".to_string(),
                },
                other => {
                    let mut chars = other.chars();
                    match chars.next() {
                        Some(c) => c.to_uppercase().chain(chars).collect(),
                        None => "Message".to_string(),
                    }
                }
            };
            out.push_str(&format!("### {role_label}\n\n"));
            let body = msg.text.trim();
            if !body.is_empty() {
                out.push_str(body);
                out.push_str("\n\n");
            }
        }
    }
    out.trim_end().to_string()
}

/// The one line a harness notice reads as, when a "user" message is wholly one (or several) of the blocks the
/// agent's harness injects into the transcript as user turns: `<task-notification>` (a background task ended) or
/// `<system-reminder>`. `None` for anything else, so a person's own prompt is never touched, even one that
/// quotes such a tag. A session's preview holds only the first letters of one: that still reads as a notice.
pub fn harness_notice(text: &str) -> Option<String> {
    const TAGS: [&str; 2] = ["task-notification", "system-reminder"];
    let t = text.trim();
    let tag = TAGS.iter().find(|tag| t.starts_with(&format!("<{tag}>")))?;
    // Every block must be a harness block, back to back with only whitespace between.
    let cut = t.ends_with('…') && !t.contains(&format!("</{tag}>"));
    let mut rest = if cut { "" } else { t };
    while !rest.is_empty() {
        let tag = TAGS.iter().find(|tag| rest.starts_with(&format!("<{tag}>")))?;
        let close = format!("</{tag}>");
        let end = rest.find(&close)? + close.len();
        rest = rest[end..].trim_start();
    }
    let inner = |name: &str| -> Option<String> {
        let (open, close) = (format!("<{name}>"), format!("</{name}>"));
        let a = t.find(&open)? + open.len();
        let b = a + t[a..].find(&close)?;
        let v = t[a..b].split_whitespace().collect::<Vec<_>>().join(" ");
        (!v.is_empty()).then_some(v)
    };
    let line = if *tag == "task-notification" {
        let what = inner("summary").or_else(|| inner("description")).or_else(|| inner("task-id").filter(|_| !cut)).unwrap_or_else(|| "background task".into());
        let what = what.strip_prefix("Agent ").map(str::to_string).unwrap_or(what);
        match inner("status") {
            Some(status) => format!("Task finished: {what} · {status}"),
            None => format!("Task finished: {what}"),
        }
    } else {
        let body = t.trim_start_matches("<system-reminder>");
        let body = body.split("</system-reminder>").next().unwrap_or("");
        let first = body.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("reminder");
        format!("System reminder: {first}")
    };
    Some(hearth_core::truncate_clean(&line, 160))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_markdown_image_of_a_local_file_is_shown_without_its_marks() {
        let said = parse_rich_message("Here he is: ![Manny](file:///C:/Users/me/AppData/Local/Temp/manny%20garcia.png)");
        assert_eq!(said.blocks, [ContentBlock::Paragraph("Here he is: Manny".into())]);
        assert_eq!(said.images.len(), 1);
        assert!(said.images[0].ends_with("manny garcia.png"), "{:?}", said.images);
    }

    #[test]
    fn parses_file_uris_headings_code_blocks_and_images_cleanly() {
        let raw = concat!(
            "### Summary\n\n",
            "Updated [ui.rs](file:///D:/code/hearth/crates/hearth-desktop/src/ui.rs#L42-L88) ",
            "and rendered [hearth-focus.png](file:///D:/code/hearth/out-v6/hearth-focus.png).\n\n",
            "```rust\n",
            "let x = 42;\n",
            "```\n\n",
            "Also see file:///D:/code/hearth/Cargo.toml directly."
        );
        let parsed = parse_rich_message(raw);
        assert_eq!(parsed.blocks.len(), 4);
        assert_eq!(parsed.blocks[0], ContentBlock::Heading(3, "Summary".into()));
        match &parsed.blocks[1] {
            ContentBlock::Paragraph(p) => {
                assert!(p.contains("Updated ui.rs and rendered hearth-focus.png."));
                assert!(!p.contains("file://"));
            }
            other => panic!("expected paragraph, got {other:?}"),
        }
        assert_eq!(
            parsed.blocks[2],
            ContentBlock::Code {
                lang: "rust".into(),
                code: "let x = 42;".into()
            }
        );
        assert_eq!(parsed.links.len(), 3);
        assert_eq!(parsed.links[0].label, "ui.rs");
        assert_eq!(parsed.links[0].line, Some(42));
        assert!(parsed
            .images
            .iter()
            .any(|p| p.to_string_lossy().ends_with("hearth-focus.png")));
    }

    #[test]
    fn rejects_unc_and_remote_host_file_uris() {
        assert_eq!(parse_file_uri("file:////attacker.example/share/leak.png"), None);
        assert_eq!(parse_file_uri("file://attacker.example/share/leak.png"), None);
        assert_eq!(parse_file_uri("file:///\\\\attacker\\share\\leak.png"), None);
        assert!(!is_safe_local_path(std::path::Path::new(r"\\attacker\share\leak.png")));
        assert!(!is_safe_local_path(std::path::Path::new("//attacker/share/leak.png")));
        assert!(!is_safe_local_path(std::path::Path::new(r"\\?\C:\Users\x.png")));
        assert!(parse_file_uri("file:///D:/code/hearth/README.md#L10").is_some());
    }

    #[test]
    fn formats_session_markdown_with_metadata_notes_and_messages() {
        use hearth_core::{MessagePreview, Provider, SessionRecord, SessionStatus, TokenUsage};
        let session = SessionRecord {
            id: "sess-1234-5678".into(),
            provider: Provider::Anthropic,
            model: "claude-opus-4-6".into(),
            title: "Raw title".into(),
            custom_title: Some("Refactor provider picker".into()),
            live: None,
            repo: "hearth".into(),
            cwd: None,
            branch: Some("hearth/picker".into()),
            status: SessionStatus::Idle,
            last_role: "assistant".into(),
            last_message: "Done".into(),
            recent_messages: vec![
                MessagePreview {
                    role: "user".into(),
                    text: "Build the picker".into(),
                    timestamp: None,
                    tool_name: None,
                },
                MessagePreview {
                    role: "tool".into(),
                    text: "Edited composer.rs".into(),
                    timestamp: None,
                    tool_name: Some("edit_file".into()),
                },
                MessagePreview {
                    role: "assistant".into(),
                    text: "Picker is ready.".into(),
                    timestamp: None,
                    tool_name: None,
                },
            ],
            started_at: None,
            updated_at: None,
            last_turn_secs: None,
            active_secs: 42.0,
            turn_count: 1,
            tokens: TokenUsage::default(),
            images: Vec::new(),
            source_path: None,
            is_subagent: false,
            pending_questions: Vec::new(),
            work: Default::default(),
            archived: false,
            pinned: false,
            notes: "Keep animations subtle.".into(),
            parent_session_id: None,
        };
        let md = format_session_markdown(&session);
        assert!(md.starts_with("# Refactor provider picker\n"));
        assert!(md.contains("- **Provider:** Anthropic (Claude)"));
        assert!(md.contains("- **Model:** `claude-opus-4-6`"));
        assert!(md.contains("- **Repo:** `hearth`"));
        assert!(md.contains("- **Branch:** `hearth/picker`"));
        assert!(md.contains("- **Session ID:** `sess-1234-5678`"));
        assert!(md.contains("## Notes\n\nKeep animations subtle."));
        assert!(md.contains("### User\n\nBuild the picker"));
        assert!(md.contains("### Tool (`edit_file`)\n\nEdited composer.rs"));
        assert!(md.contains("### Assistant\n\nPicker is ready."));
    }

    #[test]
    fn a_harness_notice_reads_as_one_line_and_a_real_prompt_is_left_alone() {
        let note = "<task-notification>\n<task-id>bq1x</task-id>\n<status>completed</status>\n<summary>Claude-plan quota report and pick rule</summary>\n<usage>total_tokens: 41230</usage>\n<output-file>C:\\Temp\\out.txt</output-file>\n</task-notification>";
        assert_eq!(harness_notice(note).as_deref(), Some("Task finished: Claude-plan quota report and pick rule · completed"));
        let reminder = "<system-reminder>\nThe task tools haven't been used recently.\nMore text.\n</system-reminder>";
        assert_eq!(harness_notice(reminder).as_deref(), Some("System reminder: The task tools haven't been used recently."));
        assert!(harness_notice(&format!("{note}\n\n{reminder}")).is_some(), "back-to-back blocks are one notice");
        assert_eq!(harness_notice("Fix the build please"), None);
        assert_eq!(harness_notice(&format!("Why did this arrive?\n{note}")), None, "a prompt quoting a notice is a prompt");
        assert_eq!(harness_notice(&format!("{note}\nand then do X")), None, "a notice followed by words is a prompt");
        assert_eq!(harness_notice("<task-notification><status>failed</status>"), None, "unclosed: not a notice");
        let preview = hearth_core::truncate_clean(note, 90);
        assert_eq!(harness_notice(&preview).as_deref(), Some("Task finished: background task · completed"), "{preview}");
    }
}
