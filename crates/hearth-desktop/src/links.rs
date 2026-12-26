//! Links in prompts and answers: which targets are links, and what opens them. The text comes from agents, so only web
//! addresses and local files count, and nothing is opened or fetched without a click.

use crate::format::{is_safe_local_path, parse_file_uri, percent_decode};
use hearth_core::copy_links::{look_up, Gone};
use hearth_core::HearthPaths;
use std::path::{Path, PathBuf};

/// No address is longer, in bytes.
pub const MAX_LEN: usize = 4096;

/// What a click on a link opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Web(String),
    /// A file, and the line it names.
    File(PathBuf, Option<u32>),
}

/// `raw` as a web address, if that is what it is.
pub fn web_address(raw: &str) -> Option<&str> {
    let host = ["https://", "http://"].iter().find_map(|s| raw.get(..s.len()).filter(|h| h.eq_ignore_ascii_case(s)).map(|_| &raw[s.len()..]))?;
    let clean = !raw.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, '"' | '<' | '>' | '\\' | '`'));
    let hosted = host.starts_with(|c: char| c.is_alphanumeric() || c == '[');
    (clean && hosted && raw.len() <= MAX_LEN).then_some(raw)
}

/// The web address `text` begins with, without the full stop or bracket of the sentence around it.
pub fn leading_address(text: &str) -> Option<&str> {
    let stop = |c: char| c.is_whitespace() || c.is_control() || matches!(c, '"' | '<' | '>' | '\\' | '`' | '|' | '“' | '”' | '’' | '…' | '。' | '，');
    let mut url = &text[..text.find(stop).unwrap_or(text.len())];
    // How many of each bracket close without having been opened.
    let mut extra = [('(', ')'), ('[', ']'), ('{', '}')].map(|(a, b)| (b, url.matches(b).count() as isize - url.matches(a).count() as isize));
    loop {
        let trim = match url.chars().last()? {
            '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '*' => true,
            last => extra.iter_mut().find(|(b, n)| *b == last && *n > 0).map(|(_, n)| *n -= 1).is_some(),
        };
        if !trim {
            return web_address(url);
        }
        url = &url[..url.len() - 1];
    }
}

/// Whether the target of a markdown link is one Hearth can open. "mailto:", "javascript:" and "#part" are not.
pub fn opens(target: &str) -> bool {
    web_address(target).is_some() || parse_file_uri(target).is_some() || local_path(target).is_some()
}

/// What `raw` opens; a relative path is looked for in `folder`, the session's own.
pub fn resolve(raw: &str, folder: Option<&Path>) -> Option<Target> {
    if let Some(url) = web_address(raw) {
        return Some(Target::Web(url.to_string()));
    }
    let (path, line) = match parse_file_uri(raw) {
        Some(found) => found,
        None => {
            let (path, line) = local_path(raw)?;
            (if is_safe_local_path(&path) { path } else { folder?.join(path) }, line)
        }
    };
    is_safe_local_path(&path).then_some(Target::File(path, line))
}

/// The file to open for `path`: itself, or the project's own when `path` is in a copy Hearth made and removed since.
pub fn file_meant(path: &Path, paths: &HearthPaths) -> Result<PathBuf, String> {
    // Asked first: only looking at a network path signs in to it.
    if !is_safe_local_path(path) {
        return Err("Refused to open non-local or UNC path.".into());
    }
    if path.exists() {
        return Ok(path.to_path_buf());
    }
    match look_up(paths, path) {
        Some(Gone::InProject(file)) if is_safe_local_path(&file) => Ok(file),
        Some(_) => Err("This file was in a temporary copy of the project, which has been removed.".into()),
        None => Err(format!("Not found: {}", path.display())),
    }
}

/// `raw` as a path written by hand, and the line it points at ("src/main.rs:42", "a.md#L3").
fn local_path(raw: &str) -> Option<(PathBuf, Option<u32>)> {
    let (raw, part) = raw.split_once('#').unwrap_or((raw, ""));
    let number = |s: &str| s.split('-').next().and_then(|n| n.parse::<u32>().ok());
    let mut line = part.strip_prefix(['L', 'l']).and_then(number);
    let raw = percent_decode(raw);
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit() || b == b'-');
    let mut path = raw.as_str();
    while let Some((before, at)) = path.rsplit_once(':').filter(|(_, at)| digits(at)) {
        // "file:42:7" is line 42, column 7.
        line = number(at);
        path = before;
    }
    let drive = is_safe_local_path(Path::new(path));
    let named = !path.is_empty() && !path.starts_with(['/', '\\']) && !path.contains(':');
    (drive || named).then(|| (PathBuf::from(path), line))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_ends_where_the_sentence_goes_on() {
        for (text, url) in [
            ("https://x.y/a?b=1&c=2#d, then", Some("https://x.y/a?b=1&c=2#d")),
            ("http://localhost:3000.", Some("http://localhost:3000")),
            ("https://en.wikipedia.org/wiki/Hearth_(film))", Some("https://en.wikipedia.org/wiki/Hearth_(film)")),
            ("HTTPS://X.Y/z!\"", Some("HTTPS://X.Y/z")),
            ("https://", None),
            ("https://...", None),
            ("https is safer", None),
            ("ñ", None),
        ] {
            assert_eq!(leading_address(text), url, "{text}");
        }
    }

    #[test]
    fn only_web_addresses_and_local_files_open() {
        let here = Path::new("D:/code/demo");
        let file = |p: &str, line| Some(Target::File(here.join(p), line));
        assert_eq!(resolve("src/main.rs:42", Some(here)), file("src/main.rs", Some(42)));
        assert_eq!(resolve("src/main.rs:42:7", Some(here)), file("src/main.rs", Some(42)));
        assert_eq!(resolve("src/main.rs:42-60", Some(here)), file("src/main.rs", Some(42)));
        assert_eq!(resolve("src/main.rs", Some(here)), file("src/main.rs", None));
        assert_eq!(resolve("docs/a%20b.md#L3", Some(here)), file("docs/a b.md", Some(3)));
        assert_eq!(resolve("src/main.rs", None), None);
        assert_eq!(resolve("D:/x/a.md:3", None), Some(Target::File("D:/x/a.md".into(), Some(3))));
        assert_eq!(resolve("file:///D:/x/a.md#L10", None), Some(Target::File("D:/x/a.md".into(), Some(10))));
        assert_eq!(resolve("https://x.y", None), Some(Target::Web("https://x.y".into())));
        for bad in ["javascript:alert(1)", "mailto:a@b.c", "#part", "//host/share/a", r"\\host\share", "file://host/a.png", "ms-settings:x", "", "https://a b", "/etc/passwd"] {
            assert_eq!((opens(bad), resolve(bad, Some(here))), (false, None), "{bad}");
        }
    }
}
