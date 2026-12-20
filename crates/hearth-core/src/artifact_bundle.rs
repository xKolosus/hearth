//! Zero-dependency, sandbox-safe self-contained HTML artifact bundler.
//!
//! Resolves local relative `<link rel="stylesheet" href="...">` and `<script src="..."></script>`
//! references strictly inside `base_dir` and inlines them so interactive HTML artifacts render
//! reliably inside strict CSP / `srcdoc` sandboxes and local browsers.

use crate::artifact_scan::is_excluded_artifact_path;
use std::fs;
use std::path::{Component, Path};

/// Maximum size of any single inlined CSS or JS asset (2 MB).
const MAX_ASSET_BYTES: u64 = 2 * 1024 * 1024;
/// Maximum total size of the input HTML file and bundled output (8 MB).
const MAX_OUTPUT_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleReport {
    pub html: String,
    pub inlined_stylesheets: usize,
    pub inlined_scripts: usize,
    pub stripped_external_urls: usize,
    pub warnings: Vec<String>,
}

/// Reads `html_path` safely from disk and bundles local relative stylesheets and scripts into a
/// single self-contained HTML document.
pub fn bundle_html_artifact(html_path: &Path) -> Result<BundleReport, String> {
    if is_excluded_artifact_path(html_path) {
        return Err(format!(
            "Refused to bundle excluded or unsafe path: {}",
            html_path.display()
        ));
    }
    let meta = fs::metadata(html_path)
        .map_err(|e| format!("Failed to stat {}: {e}", html_path.display()))?;
    if !meta.is_file() {
        return Err(format!("Not a regular file: {}", html_path.display()));
    }
    if meta.len() > MAX_OUTPUT_BYTES as u64 {
        return Err(format!(
            "HTML artifact exceeds {} MB limit: {}",
            MAX_OUTPUT_BYTES / (1024 * 1024),
            html_path.display()
        ));
    }
    let html = fs::read_to_string(html_path)
        .map_err(|e| format!("Failed to read UTF-8 HTML {}: {e}", html_path.display()))?;
    let base_dir = html_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    Ok(bundle_html_str(&html, base_dir))
}

/// Bundles local relative stylesheets and scripts in `html` using `base_dir` as the security
/// boundary. External `http://`, `https://`, and `//` URLs are preserved with warnings.
pub fn bundle_html_str(html: &str, base_dir: &Path) -> BundleReport {
    bundle_html_str_strict(html, base_dir, false)
}

/// Same as [`bundle_html_str`], and when `strip_remote` is `true`, replaces remote external
/// `<link rel="stylesheet">` and `<script src="...">` tags with safe HTML comments so the output
/// has zero external network fetches.
pub fn bundle_html_str_strict(html: &str, base_dir: &Path, strip_remote: bool) -> BundleReport {
    let mut out = String::with_capacity(html.len());
    let mut report = BundleReport {
        html: String::new(),
        inlined_stylesheets: 0,
        inlined_scripts: 0,
        stripped_external_urls: 0,
        warnings: Vec::new(),
    };

    let bytes = html.as_bytes();
    let canon_base = fs::canonicalize(base_dir).ok();
    let mut pos = 0usize;

    while pos < bytes.len() {
        let Some(rel_lt) = bytes[pos..].iter().position(|&b| b == b'<') else {
            out.push_str(&html[pos..]);
            break;
        };
        let lt = pos + rel_lt;
        out.push_str(&html[pos..lt]);

        // 1. Skip HTML comments verbatim (`<!-- ... -->`).
        if bytes[lt..].starts_with(b"<!--") {
            let end = find_subslice(bytes, b"-->", lt + 4)
                .map(|i| i + 3)
                .unwrap_or(bytes.len());
            out.push_str(&html[lt..end]);
            pos = end;
            continue;
        }

        // 2. Skip existing `<style>...</style>` blocks verbatim (ensures idempotency).
        if starts_with_tag(bytes, lt, b"style") {
            if let Some(open_end) = find_tag_end(bytes, lt) {
                let end = find_closing_tag(bytes, b"style", open_end)
                    .map(|(_, close_end)| close_end)
                    .unwrap_or(bytes.len());
                out.push_str(&html[lt..end]);
                pos = end;
                continue;
            }
        }

        // 3. Handle `<link ...>` stylesheets.
        if starts_with_tag(bytes, lt, b"link") {
            if let Some(open_end) = find_tag_end(bytes, lt) {
                let tag_raw = &html[lt..open_end];
                let attrs = parse_attrs(&html[lt + 5..open_end.saturating_sub(1)]);
                if rel_contains_stylesheet(&attrs) {
                    if let Some(href) = get_attr(&attrs, "href") {
                        match classify_ref(href) {
                            RefKind::Ignore => {
                                out.push_str(tag_raw);
                            }
                            RefKind::Remote(url) => {
                                if strip_remote {
                                    out.push_str(&format!(
                                        "<!-- stripped external stylesheet: {} -->",
                                        sanitize_html_comment(&url)
                                    ));
                                    report.stripped_external_urls += 1;
                                } else {
                                    out.push_str(tag_raw);
                                }
                                report.warnings.push(format!("External stylesheet: {url}"));
                            }
                            RefKind::Unsafe(reason) => {
                                out.push_str(tag_raw);
                                report.warnings.push(format!(
                                    "Skipped unsafe stylesheet '{href}': {reason}"
                                ));
                            }
                            RefKind::LocalRelative(rel_path) => {
                                match read_safe_asset(
                                    base_dir,
                                    canon_base.as_deref(),
                                    &rel_path,
                                ) {
                                    Ok(css) => {
                                        let label = sanitize_comment_label(&rel_path);
                                        let escaped = escape_closing_tag(&css, "style");
                                        let block = format!(
                                            "<style>/* inlined: {label} */\n{escaped}\n</style>"
                                        );
                                        if out.len().saturating_add(block.len()) <= MAX_OUTPUT_BYTES
                                        {
                                            out.push_str(&block);
                                            report.inlined_stylesheets += 1;
                                        } else {
                                            out.push_str(tag_raw);
                                            report.warnings.push(format!(
                                                "Output limit ({} MB) prevented inlining stylesheet '{rel_path}'",
                                                MAX_OUTPUT_BYTES / (1024 * 1024)
                                            ));
                                        }
                                    }
                                    Err(reason) => {
                                        out.push_str(tag_raw);
                                        report.warnings.push(format!(
                                            "Skipped stylesheet '{rel_path}': {reason}"
                                        ));
                                    }
                                }
                            }
                        }
                        pos = open_end;
                        continue;
                    }
                }
                out.push_str(tag_raw);
                pos = open_end;
                continue;
            }
        }

        // 4. Handle `<script ...>...</script>`.
        if starts_with_tag(bytes, lt, b"script") {
            if let Some(open_end) = find_tag_end(bytes, lt) {
                let close = find_closing_tag(bytes, b"script", open_end);
                let end = close.map(|(_, e)| e).unwrap_or(bytes.len());
                let raw_block = &html[lt..end];
                let attrs = parse_attrs(&html[lt + 7..open_end.saturating_sub(1)]);

                if let Some(src) = get_attr(&attrs, "src") {
                    let body_empty = close
                        .map(|(cs, _)| html[open_end..cs].trim().is_empty())
                        .unwrap_or(false);
                    match classify_ref(src) {
                        RefKind::Ignore => {
                            out.push_str(raw_block);
                        }
                        RefKind::Remote(url) => {
                            if strip_remote {
                                out.push_str(&format!(
                                    "<!-- stripped external script: {} -->",
                                    sanitize_html_comment(&url)
                                ));
                                report.stripped_external_urls += 1;
                            } else {
                                out.push_str(raw_block);
                            }
                            report.warnings.push(format!("External script: {url}"));
                        }
                        RefKind::Unsafe(reason) => {
                            out.push_str(raw_block);
                            report
                                .warnings
                                .push(format!("Skipped unsafe script '{src}': {reason}"));
                        }
                        RefKind::LocalRelative(rel_path) => {
                            if !body_empty {
                                out.push_str(raw_block);
                                report.warnings.push(format!(
                                    "Skipped script '{rel_path}': tag has inline body or missing </script>"
                                ));
                            } else {
                                match read_safe_asset(
                                    base_dir,
                                    canon_base.as_deref(),
                                    &rel_path,
                                ) {
                                    Ok(js) => {
                                        let label = sanitize_comment_label(&rel_path);
                                        let escaped = escape_closing_tag(&js, "script");
                                        let block = format!(
                                            "<script>/* inlined: {label} */\n{escaped}\n</script>"
                                        );
                                        if out.len().saturating_add(block.len()) <= MAX_OUTPUT_BYTES
                                        {
                                            out.push_str(&block);
                                            report.inlined_scripts += 1;
                                        } else {
                                            out.push_str(raw_block);
                                            report.warnings.push(format!(
                                                "Output limit ({} MB) prevented inlining script '{rel_path}'",
                                                MAX_OUTPUT_BYTES / (1024 * 1024)
                                            ));
                                        }
                                    }
                                    Err(reason) => {
                                        out.push_str(raw_block);
                                        report.warnings.push(format!(
                                            "Skipped script '{rel_path}': {reason}"
                                        ));
                                    }
                                }
                            }
                        }
                    }
                    pos = end;
                    continue;
                }

                // Inline script without `src`: copy verbatim (ensures idempotency).
                out.push_str(raw_block);
                pos = end;
                continue;
            }
        }

        out.push('<');
        pos = lt + 1;
    }

    report.html = out;
    report
}

enum RefKind {
    Ignore,
    Remote(String),
    Unsafe(String),
    LocalRelative(String),
}

fn classify_ref(raw: &str) -> RefKind {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return RefKind::Ignore;
    }
    let lower = trimmed.to_ascii_lowercase();
    for scheme in ["data:", "blob:", "javascript:", "about:", "mailto:"] {
        if lower.starts_with(scheme) {
            return RefKind::Ignore;
        }
    }
    if lower.starts_with("http://") || lower.starts_with("https://") || trimmed.starts_with("//") {
        return RefKind::Remote(trimmed.to_string());
    }
    if lower.starts_with("file:") || trimmed.starts_with(r"\\") {
        return RefKind::Unsafe("absolute or remote URI scheme rejected".to_string());
    }
    // Strip optional `?query` and `#fragment` for local relative file lookup.
    let without_frag = trimmed.split('#').next().unwrap_or(trimmed);
    let clean = without_frag.split('?').next().unwrap_or(without_frag).trim();
    if clean.is_empty() {
        return RefKind::Ignore;
    }
    // Reject leading slash or Windows drive prefix (`C:\...`, `C:/...`).
    if clean.starts_with('/') || clean.starts_with('\\') {
        return RefKind::Unsafe("absolute path rejected".to_string());
    }
    let b = clean.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        return RefKind::Unsafe("drive-letter absolute path rejected".to_string());
    }

    let normalized = clean.replace('\\', "/");
    let rel = Path::new(&normalized);
    for comp in rel.components() {
        match comp {
            Component::ParentDir => {
                return RefKind::Unsafe("path traversal ('..') rejected".to_string());
            }
            Component::RootDir | Component::Prefix(_) => {
                return RefKind::Unsafe("absolute path component rejected".to_string());
            }
            Component::CurDir | Component::Normal(_) => {}
        }
    }
    if is_excluded_artifact_path(rel) {
        return RefKind::Unsafe("sensitive or excluded asset path rejected".to_string());
    }
    RefKind::LocalRelative(normalized)
}

fn read_safe_asset(
    base_dir: &Path,
    canon_base: Option<&Path>,
    rel_path: &str,
) -> Result<String, String> {
    let joined = base_dir.join(rel_path);
    if is_excluded_artifact_path(&joined) {
        return Err("sensitive or excluded asset path rejected".to_string());
    }
    let canon_target = fs::canonicalize(&joined).map_err(|_| "file not found".to_string())?;
    let base = canon_base
        .ok_or_else(|| "base directory could not be resolved".to_string())?;
    if !canon_target.starts_with(base) {
        return Err("path escapes base directory".to_string());
    }
    if is_excluded_artifact_path(&canon_target) {
        return Err("resolved path is excluded".to_string());
    }
    let meta = fs::metadata(&canon_target).map_err(|e| format!("stat failed: {e}"))?;
    if !meta.is_file() {
        return Err("not a regular file".to_string());
    }
    if meta.len() > MAX_ASSET_BYTES {
        return Err(format!(
            "asset exceeds {} MB limit",
            MAX_ASSET_BYTES / (1024 * 1024)
        ));
    }
    fs::read_to_string(&canon_target).map_err(|e| format!("invalid UTF-8 asset: {e}"))
}

fn starts_with_tag(bytes: &[u8], pos: usize, tag_lower: &[u8]) -> bool {
    let need = 1 + tag_lower.len() + 1;
    if bytes.len().saturating_sub(pos) < need || bytes[pos] != b'<' {
        return false;
    }
    for (i, &expected) in tag_lower.iter().enumerate() {
        if bytes[pos + 1 + i].to_ascii_lowercase() != expected {
            return false;
        }
    }
    let after = bytes[pos + 1 + tag_lower.len()];
    after.is_ascii_whitespace() || after == b'/' || after == b'>'
}

fn find_tag_end(bytes: &[u8], from: usize) -> Option<usize> {
    let mut i = from + 1;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None => {
                if b == b'"' || b == b'\'' {
                    quote = Some(b);
                } else if b == b'>' {
                    return Some(i + 1);
                }
            }
        }
        i += 1;
    }
    None
}

fn find_closing_tag(bytes: &[u8], tag_lower: &[u8], from: usize) -> Option<(usize, usize)> {
    let mut i = from;
    while i < bytes.len() {
        let rel = bytes[i..].iter().position(|&b| b == b'<')?;
        let start = i + rel;
        if start + 2 + tag_lower.len() <= bytes.len() && bytes[start + 1] == b'/' {
            let mut matched = true;
            for (k, &expected) in tag_lower.iter().enumerate() {
                if bytes[start + 2 + k].to_ascii_lowercase() != expected {
                    matched = false;
                    break;
                }
            }
            if matched {
                let mut j = start + 2 + tag_lower.len();
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b'>' {
                    return Some((start, j + 1));
                }
            }
        }
        i = start + 1;
    }
    None
}

fn find_subslice(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || haystack.len() < from + needle.len() {
        return None;
    }
    haystack[from..]
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|rel| from + rel)
}

fn parse_attrs(raw: &str) -> Vec<(String, String)> {
    let bytes = raw.as_bytes();
    let mut attrs = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let name_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'/'
        {
            i += 1;
        }
        let name = raw[name_start..i].to_ascii_lowercase();
        if name.is_empty() {
            i += 1;
            continue;
        }
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let q = bytes[i];
                i += 1;
                let val_start = i;
                while i < bytes.len() && bytes[i] != q {
                    i += 1;
                }
                let val = raw[val_start..i].to_string();
                if i < bytes.len() {
                    i += 1;
                }
                attrs.push((name, val));
            } else {
                let val_start = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'/' {
                    i += 1;
                }
                attrs.push((name, raw[val_start..i].to_string()));
            }
        } else {
            attrs.push((name, String::new()));
        }
    }
    attrs
}

fn get_attr<'a>(attrs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

fn rel_contains_stylesheet(attrs: &[(String, String)]) -> bool {
    get_attr(attrs, "rel").is_some_and(|rel| {
        rel.split_ascii_whitespace()
            .any(|tok| tok.eq_ignore_ascii_case("stylesheet"))
    })
}

fn escape_closing_tag(content: &str, tag_lower: &str) -> String {
    let bytes = content.as_bytes();
    let needle_len = 2 + tag_lower.len();
    let mut out = String::with_capacity(content.len());
    let mut pos = 0usize;
    while pos + needle_len <= bytes.len() {
        if bytes[pos] == b'<'
            && bytes[pos + 1] == b'/'
            && tag_lower
                .bytes()
                .enumerate()
                .all(|(k, expected)| bytes[pos + 2 + k].to_ascii_lowercase() == expected)
        {
            out.push_str(r"<\/");
            out.push_str(&content[pos + 2..pos + needle_len]);
            pos += needle_len;
        } else {
            let ch = content[pos..].chars().next().unwrap();
            out.push(ch);
            pos += ch.len_utf8();
        }
    }
    out.push_str(&content[pos..]);
    out
}

fn sanitize_comment_label(s: &str) -> String {
    s.replace("*/", "* /").replace(['\r', '\n'], " ")
}

fn sanitize_html_comment(s: &str) -> String {
    s.replace("--", "- -").replace(['>', '\r', '\n'], " ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn inlines_local_css_and_js_cleanly() {
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path();
        fs::write(dir.join("base.css"), "body { background: #141518; color: #E6E7EC; }").unwrap();
        fs::create_dir_all(dir.join("js")).unwrap();
        fs::write(dir.join("js").join("app.js"), "console.log('ready');").unwrap();

        let html = concat!(
            "<!DOCTYPE html><html><head>",
            "<link rel=\"stylesheet\" href=\"base.css\">",
            "</head><body><h1>Hi</h1>",
            "<script src=\"js/app.js\"></script>",
            "</body></html>"
        );
        let html_path = dir.join("index.html");
        fs::write(&html_path, html).unwrap();

        let report = bundle_html_artifact(&html_path).expect("bundle succeeds");
        assert_eq!(report.inlined_stylesheets, 1);
        assert_eq!(report.inlined_scripts, 1);
        assert_eq!(report.stripped_external_urls, 0);
        assert!(report.warnings.is_empty(), "unexpected warnings: {:?}", report.warnings);
        assert!(report.html.contains("<style>/* inlined: base.css */\nbody { background: #141518; color: #E6E7EC; }\n</style>"));
        assert!(report.html.contains("<script>/* inlined: js/app.js */\nconsole.log('ready');\n</script>"));
    }

    #[test]
    fn rejects_path_traversal_and_sensitive_references() {
        let tmp = TempDir::new().unwrap();
        let parent = tmp.path();
        let site = parent.join("site");
        fs::create_dir_all(site.join("keys")).unwrap();
        fs::write(parent.join("secrets.txt"), "TOP_SECRET").unwrap();
        fs::write(site.join(".env"), "API_KEY=nope").unwrap();
        fs::write(site.join("keys").join("private.js"), "secret()").unwrap();

        let html = concat!(
            "<link rel=\"stylesheet\" href=\"../secrets.txt\">",
            "<link rel=\"stylesheet\" href=\".env\">",
            "<script src=\"keys/private.js\"></script>"
        );
        let report = bundle_html_str(html, &site);
        assert_eq!(report.inlined_stylesheets, 0);
        assert_eq!(report.inlined_scripts, 0);
        assert_eq!(report.warnings.len(), 3);
        assert!(!report.html.contains("TOP_SECRET"));
        assert!(!report.html.contains("API_KEY=nope"));
        assert!(!report.html.contains("secret()"));
    }

    #[test]
    fn warns_on_remote_cdn_urls_and_strips_in_strict_mode() {
        let tmp = TempDir::new().unwrap();
        let html = concat!(
            "<link rel=\"stylesheet\" href=\"https://cdn.example.com/app.css\">",
            "<script src=\"https://cdn.example.com/lib.js\"></script>"
        );

        let soft = bundle_html_str(html, tmp.path());
        assert_eq!(soft.stripped_external_urls, 0);
        assert_eq!(soft.warnings.len(), 2);
        assert!(soft.html.contains("https://cdn.example.com/app.css"));
        assert!(soft.html.contains("https://cdn.example.com/lib.js"));

        let strict = bundle_html_str_strict(html, tmp.path(), true);
        assert_eq!(strict.stripped_external_urls, 2);
        assert_eq!(strict.warnings.len(), 2);
        assert!(strict.html.contains("<!-- stripped external stylesheet:"));
        assert!(strict.html.contains("<!-- stripped external script:"));
        assert!(!strict.html.contains("<script src="));
        assert!(!strict.html.contains("<link rel=\"stylesheet\""));
    }

    #[test]
    fn bundling_is_round_trip_idempotent_and_escapes_closing_tags() {
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path();
        fs::write(dir.join("base.css"), "h1 { color: #E27D3E; }").unwrap();
        fs::write(
            dir.join("app.js"),
            "const tpl = \"<link rel='stylesheet' href='base.css'></script>\";",
        )
        .unwrap();

        let html = "<link rel=\"stylesheet\" href=\"base.css\"><script src=\"app.js\"></script>";
        let first = bundle_html_str(html, dir);
        assert_eq!(first.inlined_stylesheets, 1);
        assert_eq!(first.inlined_scripts, 1);
        assert!(first.html.contains(r"<\/script>"));

        let second = bundle_html_str(&first.html, dir);
        assert_eq!(second.inlined_stylesheets, 0);
        assert_eq!(second.inlined_scripts, 0);
        assert_eq!(second.stripped_external_urls, 0);
        assert!(second.warnings.is_empty());
        assert_eq!(second.html, first.html);
    }
}
