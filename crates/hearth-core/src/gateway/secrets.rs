//! Hides keys, tokens and passwords in every text the gateway sends. It works on shapes, not on knowledge: it would
//! rather hide a harmless word than show a key. It must run before a text is cut, so that no half of a key is shown;
//! where the text was already cut ("…"), the start of a key is enough to hide it.

use serde_json::Value;

pub const HIDDEN: &str = "[hidden]";

/// How a key starts, and how many characters must follow before it is taken for one.
const KEY_STARTS: &[(&str, usize)] = &[
    ("sk-", 8),
    ("sk_live_", 8),
    ("sk_test_", 8),
    ("rk_live_", 8),
    ("ghp_", 8),
    ("gho_", 8),
    ("ghu_", 8),
    ("ghs_", 8),
    ("ghr_", 8),
    ("github_pat_", 8),
    ("glpat-", 8),
    ("glrt-", 8),
    ("gldt-", 8),
    ("xoxa-", 8),
    ("xoxb-", 8),
    ("xoxp-", 8),
    ("xoxs-", 8),
    ("xapp-", 8),
    ("xoxe", 12),
    ("xoxr-", 8),
    ("shpat_", 8),
    ("shpss_", 8),
    ("shpca_", 8),
    ("whsec_", 8),
    ("dop_v1_", 8),
    ("lin_api_", 8),
    ("figd_", 8),
    ("dckr_pat_", 8),
    ("AGE-SECRET-KEY-", 8),
    ("nvapi-", 12),
    ("tvly-", 12),
    ("sbp_", 20),
    ("xai-", 20),
    ("pplx-", 20),
    ("r8_", 20),
    ("ya29.", 20),
    ("hvs.", 12),
    ("hvb.", 12),
    ("1//0", 20),
    ("SG.", 20),
    ("AQ.", 20),
    ("AKIA", 8),
    ("ASIA", 12),
    ("AIza", 20),
    ("gsk_", 8),
    ("vck_", 8),
    ("hf_", 20),
    ("npm_", 30),
    ("pypi-", 20),
    ("eyJ", 20),
];
/// A key glued to the text before it (`idsk-…`) must be this long, and hold a digit.
const GLUED_MIN: usize = 20;
/// Starts too short to be believed in the middle of a word (`MSG.`, `FAQ.`).
const NEVER_GLUED: &[&str] = &["SG.", "AQ.", "r8_", "1//0"];
/// How far a scan looks before it decides, so that a hostile text costs no more than its length.
const LOOK: usize = 200;
const SCHEMES: &[&str] = &["bearer", "basic", "token", "digest", "apikey"];

/// The part of a text to hide: `from..to`. What stands before `from` stays.
struct Span {
    from: usize,
    to: usize,
}

pub fn hide(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while let Some(c) = text[at..].chars().next() {
        match find_at(text, at) {
            Some(s) => {
                out.push_str(&text[at..s.from]);
                out.push_str(HIDDEN);
                at = s.to;
            }
            None => {
                out.push(c);
                at += c.len_utf8();
            }
        }
    }
    out
}

/// [`hide`] on every text inside `v`.
pub fn hide_all(v: Value) -> Value {
    match v {
        Value::String(s) => Value::String(hide(&s)),
        Value::Array(a) => Value::Array(a.into_iter().map(hide_all).collect()),
        Value::Object(o) => Value::Object(o.into_iter().map(|(k, v)| (k, hide_all(v))).collect()),
        other => other,
    }
}

fn find_at(text: &str, at: usize) -> Option<Span> {
    let c = text.as_bytes()[at];
    let found = match c {
        b'-' => private_key(text, at).or_else(|| curl_user(text, at)),
        b':' => password_in_url(text, at),
        b'c' => crates_key(text, at),
        b'H' => pairing_code(text, at),
        b's' | b'S' | b'E' => assigned(text, at),
        _ => None,
    };
    found
        .or_else(|| key_by_start(text, at))
        .or_else(|| bearer(text, at))
        .or_else(|| named(text, at))
        .filter(|s| s.to > s.from)
}

fn is_name_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

fn is_key_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"_-.+/=~".contains(&b)
}

/// The end of the run of bytes from `at` for which `f` holds. Only ASCII is ever accepted, so it is a char boundary.
fn run(text: &str, at: usize, f: impl Fn(u8) -> bool) -> usize {
    text.as_bytes()[at..].iter().position(|b| !b.is_ascii() || !f(*b)).map_or(text.len(), |n| at + n)
}

/// [`run`], but at most [`LOOK`] bytes of it.
fn first_of(text: &str, at: usize, f: impl Fn(u8) -> bool) -> usize {
    let near = &text.as_bytes()[at..text.len().min(at + LOOK)];
    near.iter().position(|b| !b.is_ascii() || !f(*b)).map_or(at + near.len(), |n| at + n)
}

fn skip_blanks(text: &str, at: usize) -> usize {
    run(text, at, |b| b == b' ' || b == b'\t')
}

/// Someone cut the text here.
fn is_cut(text: &str, end: usize) -> bool {
    text[end..].starts_with('…')
}

/// No letter or digit before `at`. An escaped line break (`\n` as two characters) and `%20` are no letters.
fn starts_word(text: &str, at: usize) -> bool {
    match &text.as_bytes()[..at] {
        [] => true,
        [.., b'\\', b'n' | b'r' | b't'] => true,
        [.., b'%', a, b] if a.is_ascii_hexdigit() && b.is_ascii_hexdigit() => true,
        [.., last] => !last.is_ascii_alphanumeric(),
    }
}

fn has_digit(s: &str) -> bool {
    s.bytes().any(|b| b.is_ascii_digit())
}

fn looks_random(s: &str) -> bool {
    (s.len() >= 8 && has_digit(s)) || s.len() >= 20
}

fn starts_with_ignoring_case(text: &str, at: usize, word: &str) -> bool {
    text.as_bytes().get(at..at + word.len()).is_some_and(|b| b.eq_ignore_ascii_case(word.as_bytes()))
}

const BEGIN: &str = "-----BEGIN ";
const END: &str = "-----END ";
const DASHES: &str = "-----";

fn private_key(text: &str, at: usize) -> Option<Span> {
    let header = text[at..].strip_prefix(BEGIN)?;
    let near = run(header, 0, |b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b' ');
    let kind = header.get(..near.min(LOOK)).filter(|_| header[near..].starts_with(DASHES))?;
    if !kind.contains("PRIVATE KEY") {
        return None;
    }
    Some(Span { from: at, to: key_block_end(text, at) })
}

/// Where the key ends whose first line begins at `begin`: after its last line, or with the text when that is missing.
fn key_block_end(text: &str, begin: usize) -> usize {
    let after = |from: usize, what: &str| text[from..].find(what).map(|n| from + n + what.len());
    after(begin, END).and_then(|last_line| after(last_line, DASHES)).unwrap_or(text.len())
}

fn key_by_start(text: &str, at: usize) -> Option<Span> {
    let first = text.as_bytes()[at];
    let (start, min) = KEY_STARTS.iter().find(|(s, _)| s.as_bytes()[0] == first && text[at..].starts_with(s))?;
    let after = at + start.len();
    let near = first_of(text, after, is_key_char);
    let len = near - after;
    let is_key = if starts_word(text, at) {
        len >= *min || (len > 0 && is_cut(text, near))
    } else {
        len >= GLUED_MIN && has_digit(&text[after..near]) && !NEVER_GLUED.contains(start)
    };
    is_key.then(|| Span { from: at, to: run(text, after, is_key_char) })
}

fn crates_key(text: &str, at: usize) -> Option<Span> {
    if !starts_word(text, at) || !text[at..].starts_with("cio") {
        return None;
    }
    let after = at + 3;
    let to = first_of(text, after, |b| b.is_ascii_alphanumeric());
    let len = to - after;
    let is_key = len >= 32 || (len > 0 && is_cut(text, to) && has_digit(&text[after..to]));
    is_key.then(|| Span { from: at, to: run(text, after, |b| b.is_ascii_alphanumeric()) })
}

/// `HEARTH1/<52-char fingerprint>/<code>/...`
fn pairing_code(text: &str, at: usize) -> Option<Span> {
    if !starts_word(text, at) || !text[at..].starts_with("HEARTH1/") {
        return None;
    }
    let fp = at + "HEARTH1/".len();
    let fp_end = first_of(text, fp, |b| b.is_ascii_alphanumeric());
    let fp_len = fp_end - fp;
    if fp_len != 52 && !(fp_len > 0 && is_cut(text, fp_end)) {
        return None;
    }
    let to = run(text, fp_end, |b| b.is_ascii_alphanumeric() || b"/+.:".contains(&b));
    if fp_len == 52 && (text.as_bytes().get(fp_end) != Some(&b'/') || to <= fp_end + 1) {
        return None;
    }
    Some(Span { from: at, to })
}

/// `curl -u user:pass` and `curl --user user:pass`, checking only back to the last command separator.
fn curl_user(text: &str, at: usize) -> Option<Span> {
    if at > 0 && is_name_char(text.as_bytes()[at - 1]) {
        return None;
    }
    let flag = if text[at..].starts_with("--user") {
        6
    } else if text[at..].starts_with("-u") {
        2
    } else {
        return None;
    };
    let val = skip_blanks(text, at + flag);
    if val == at + flag || !has_curl_before(text, at) {
        return None;
    }
    let b = text.as_bytes();
    let opening = run(text, val, |c| c == b'\\');
    let quote = b.get(opening).copied().filter(|c| b"\"'".contains(c));
    let start = quote.map_or(opening, |_| opening + 1);
    let end = match quote {
        Some(q) => closing_quote(text, start, q, opening - val),
        None => text[start..].find(|c: char| c.is_whitespace() || "\"'`;)|&<>…".contains(c)).map_or(text.len(), |n| start + n),
    };
    let colon = start + text[start..end].find(':')?;
    let from = colon + 1;
    (from < end).then_some(Span { from, to: end })
}

fn has_curl_before(text: &str, at: usize) -> bool {
    let bytes = text.as_bytes();
    let start = at.saturating_sub(LOOK);
    let before = &bytes[start..at];
    let seg = before.iter().rposition(|&b| matches!(b, b'\n' | b';' | b'|' | b'&')).map_or(before, |n| &before[n + 1..]);
    seg.windows(4).enumerate().any(|(i, w)| {
        w.eq_ignore_ascii_case(b"curl")
            && (i == 0 || !is_name_char(seg[i - 1]))
            && (i + 4 == seg.len() || !is_name_char(seg[i + 4]))
    })
}

/// `setx API_KEY x` (including `setx /M API_KEY x`) and Dockerfile `ENV API_KEY x`.
fn assigned(text: &str, at: usize) -> Option<Span> {
    if at > 0 && is_name_char(text.as_bytes()[at - 1]) {
        return None;
    }
    let cmd = if starts_with_ignoring_case(text, at, "setx") {
        4
    } else if text[at..].starts_with("ENV") {
        3
    } else {
        return None;
    };
    let mut name_at = skip_blanks(text, at + cmd);
    if name_at == at + cmd {
        return None;
    }
    if cmd == 4 && starts_with_ignoring_case(text, name_at, "/m") {
        let after = skip_blanks(text, name_at + 2);
        if after > name_at + 2 {
            name_at = after;
        }
    }
    let name_end = run(text, name_at, is_name_char);
    let name = secret_name(&text[name_at..name_end])?;
    let val = skip_blanks(text, name_end);
    if val == name_end {
        return None;
    }
    value(text, val, name, &Link { equals: false, spaced: true, flag: true })
}

fn bearer(text: &str, at: usize) -> Option<Span> {
    if !matches!(text.as_bytes()[at], b'b' | b'B') || !starts_word(text, at) {
        return None;
    }
    if starts_with_ignoring_case(text, at, "bearer") {
        let word = at + "bearer".len();
        let from = skip_blanks(text, word);
        let to = run(text, from, is_key_char);
        let secret = looks_random(&text[from..to]) || (to > from && is_cut(text, to));
        return (from > word && secret).then_some(Span { from, to });
    }
    if starts_with_ignoring_case(text, at, "basic") {
        let word = at + "basic".len();
        let from = skip_blanks(text, word);
        let to = run(text, from, |b| b.is_ascii_alphanumeric() || b"+/=".contains(&b));
        let secret = to - from >= 16 || (to > from && is_cut(text, to) && has_digit(&text[from..to]));
        return (from > word && secret).then_some(Span { from, to });
    }
    None
}

/// `scheme://user:password@host`, or a long word alone before the `@`. Where the text was cut before the `@`, whatever
/// follows `user:` is taken for a password, though it can be a port.
fn password_in_url(text: &str, at: usize) -> Option<Span> {
    let user = at + text[at..].strip_prefix("://").map(|_| 3)?;
    let ends = |c: char| c.is_whitespace() || c.is_control() || "/?#\"'`<>…".contains(c);
    let end = text[user..].find(ends).map_or(text.len(), |n| user + n);
    let Some(host) = text[user..end].rfind('@').map(|n| user + n) else {
        let colon = user + text[user..end].find(':').filter(|_| is_cut(text, end))?;
        return Some(Span { from: colon + 1, to: end });
    };
    match text[user..host].find(':') {
        Some(n) => Some(Span { from: user + n + 1, to: host }),
        None if host - user >= 16 => Some(Span { from: user, to: host }),
        None => None,
    }
}

/// How sure a name makes it that a value follows which nobody should see.
#[derive(Clone, Copy, PartialEq)]
enum Name {
    /// `GROQ_API_KEY`: a variable of the environment.
    Shouted,
    Password,
    Other,
    /// `Authorization`, whose value is a scheme and a key.
    Authorization,
    Cookie,
}

fn secret_name(raw: &str) -> Option<Name> {
    let name = raw.trim_start_matches('-');
    let ends = |all: &[&str]| all.iter().any(|e| name.len() >= e.len() && name.as_bytes()[name.len() - e.len()..].eq_ignore_ascii_case(e.as_bytes()));
    if ends(&["authorization"]) {
        return Some(Name::Authorization);
    }
    if name.eq_ignore_ascii_case("cookie") || name.eq_ignore_ascii_case("set-cookie") {
        return Some(Name::Cookie);
    }
    let has_sep = name.contains(['_', '-']);
    let has_part = |all: &[&str]| name.split(['_', '-']).any(|p| all.iter().any(|w| p.eq_ignore_ascii_case(w)));
    let password = has_part(&["password", "passwd", "passphrase", "pwd", "pass"]) || ends(&["password", "passwd", "passphrase", "pwd"]);
    let key = has_part(&["apikey"])
        || (has_sep && has_part(&["key"]))
        || ends(&["apikey"])
        || name == "KEY"
        || (name.ends_with("Key") && name.len() > 3);
    if !password && !key && !has_part(&["token", "secret", "credentials"]) && !ends(&["token", "secret", "credentials"]) {
        return None;
    }
    let shouted = name.bytes().any(|b| b.is_ascii_uppercase()) && !name.bytes().any(|b| b.is_ascii_lowercase());
    Some(match (shouted, password) {
        (true, _) => Name::Shouted,
        (_, true) => Name::Password,
        _ => Name::Other,
    })
}

/// What stands between a name and its value.
struct Link {
    equals: bool,
    spaced: bool,
    flag: bool,
}

/// `NAME=value`, `"name": "value"`, `--name value`.
fn named(text: &str, at: usize) -> Option<Span> {
    if (at > 0 && is_name_char(text.as_bytes()[at - 1])) || !is_name_char(text.as_bytes()[at]) {
        return None;
    }
    let name_end = run(text, at, is_name_char);
    let name = secret_name(&text[at..name_end])?;
    let closed = run(text, name_end, |b| b"\\\"'`]".contains(&b));
    let before = skip_blanks(text, closed);
    let (link, from) = match text.as_bytes().get(before) {
        Some(b'=' | b':') => {
            let equals = text.as_bytes()[before] == b'=';
            if !equals && text.as_bytes().get(before + 1) != Some(&b'=') {
                let after_colon = skip_blanks(text, before + 1);
                if let Some(s) = yaml_value(text, at, after_colon) {
                    return Some(s);
                }
                if let Some(after) = after_type(text, after_colon, name) {
                    return value(text, after, name, &Link { equals: true, spaced: true, flag: false });
                }
            }
            let sep = run(text, before, |b| b"=:>".contains(&b));
            let from = skip_blanks(text, sep);
            (Link { equals, spaced: before > closed || from > sep, flag: false }, from)
        }
        Some(_) if before > closed && text[at..].starts_with('-') => (Link { equals: false, spaced: true, flag: true }, before),
        _ => return None,
    };
    value(text, from, name, &link)
}

fn line_indent(text: &str, at: usize) -> usize {
    let line_start = text.as_bytes()[..at].iter().rposition(|&b| b == b'\n').map_or(0, |n| n + 1);
    run(text, line_start, |b| b == b' ' || b == b'\t') - line_start
}

/// YAML value on the next, more indented line (`password:\n  x` or `api_key: |\n  x`).
fn yaml_value(text: &str, at: usize, from: usize) -> Option<Span> {
    let b = text.as_bytes();
    let mut p = from;
    if matches!(b.get(p), Some(b'|' | b'>')) {
        p = run(text, p + 1, |c| matches!(c, b'-' | b'+' | b'1'..=b'9'));
        p = skip_blanks(text, p);
    }
    if b.get(p) == Some(&b'\r') {
        p += 1;
    }
    if b.get(p) != Some(&b'\n') {
        return None;
    }
    let indent = line_indent(text, at);
    let mut line = p + 1;
    let mut start = None;
    let mut end = 0;
    while line < b.len() {
        let after_indent = run(text, line, |c| c == b' ' || c == b'\t');
        let next_nl = b[after_indent..].iter().position(|&c| c == b'\n').map_or(b.len(), |n| after_indent + n);
        let content_end = if next_nl > after_indent && b[next_nl - 1] == b'\r' { next_nl - 1 } else { next_nl };
        if after_indent < content_end {
            if after_indent - line <= indent {
                break;
            }
            if start.is_none() {
                start = Some(after_indent);
            }
            end = content_end;
        }
        line = if next_nl < b.len() { next_nl + 1 } else { b.len() };
    }
    let from = start?;
    let to = if text[from..].starts_with(BEGIN) { key_block_end(text, from) } else { end };
    Some(Span { from, to })
}

/// Past a type annotation (`: &str =`, `: str =`, `: dict[str, str] =`) to the value after `=`.
fn after_type(text: &str, from: usize, name: Name) -> Option<usize> {
    if matches!(name, Name::Authorization | Name::Cookie) {
        return None;
    }
    let b = text.as_bytes();
    let mut end = from;
    let mut depth = 0usize;
    for &c in &b[from..b.len().min(from + LOOK)] {
        match c {
            b'[' | b'<' => depth += 1,
            b']' | b'>' if depth > 0 => depth -= 1,
            b',' if depth > 0 => {}
            c if c.is_ascii_alphanumeric() || b" \t_&'.|".contains(&c) => {}
            _ => break,
        }
        end += 1;
    }
    if end == from || b.get(end) != Some(&b'=') || b.get(end + 1) == Some(&b'=') {
        return None;
    }
    let after = skip_blanks(text, end + 1);
    let quoted = matches!(b.get(after), Some(b'"' | b'\'' | b'`'));
    let spaced = matches!(b[end - 1], b' ' | b'\t') || matches!(b.get(end + 1), Some(b' ' | b'\t'));
    (after < b.len() && (quoted || spaced)).then_some(after)
}

/// The value after a secret name. One that holds the first line of a key is hidden to that key's last line.
fn value(text: &str, from: usize, name: Name, link: &Link) -> Option<Span> {
    let opening = run(text, from, |b| b == b'\\');
    let quote = text.as_bytes().get(opening).copied().filter(|b| b"\"'`".contains(b));
    let start = quote.map_or(opening, |_| opening + 1);
    if text[start..].trim_start().starts_with(BEGIN) {
        return Some(Span { from: start, to: key_block_end(text, start) });
    }
    let found = match quote {
        Some(q) => Span { from: start, to: closing_quote(text, start, q, opening - from) },
        None => bare_value(text, start, name, link)?,
    };
    let key = text[found.from..found.to].find(BEGIN).map(|n| key_block_end(text, found.from + n));
    Some(Span { to: key.map_or(found.to, |end| end.max(found.to)), ..found })
}

/// Where a quoted value ends: before its closing quote and the backslashes that belong to that, or with the line.
/// `depth` is how many backslashes stood before the opening quote. A quote that is part of the value has more: in
/// `"a\"b"` one, and where the whole is quoted once more (`\"a\\\"b\"`) three.
fn closing_quote(text: &str, from: usize, quote: u8, depth: usize) -> usize {
    let mut slashes = 0;
    for (n, b) in text.as_bytes()[from..].iter().enumerate() {
        match b {
            b'\\' => slashes += 1,
            b'\n' => return from + n,
            b if *b == quote && (slashes < depth || slashes % (2 * depth + 2) == depth) => return from + n - slashes.min(depth),
            _ => slashes = 0,
        }
    }
    text.len()
}

/// A value without quotes, when its name and its look say that it is a secret.
fn bare_value(text: &str, from: usize, name: Name, link: &Link) -> Option<Span> {
    if name == Name::Cookie {
        let pair = first_of(text, from, |b| !b"\n\"'=".contains(&b));
        if text.as_bytes().get(pair) == Some(&b'=') {
            let to = text[from..].find(['\n', '"', '\'']).map_or(text.len(), |n| from + n);
            return Some(Span { from, to });
        }
        if link.equals && !link.spaced {
            return Some(Span { from, to: value_end(text, from, name) });
        }
        return None;
    }
    let to = value_end(text, from, name);
    let v = &text[from..to];
    let scheme = SCHEMES.iter().any(|s| starts_with_ignoring_case(v, 0, s));
    let hide = match name {
        Name::Authorization => scheme || looks_random(v) || is_cut(text, to),
        Name::Shouted => true,
        _ if link.flag => !v.starts_with('-'),
        _ if link.equals && !link.spaced => true,
        Name::Password => v.len() >= 6 || has_digit(v) || is_cut(text, to),
        Name::Other => looks_random(v) || is_cut(text, to),
        // Handled above.
        Name::Cookie => false,
    };
    hide.then_some(Span { from, to })
}

/// Where a value without quotes ends. A scheme (`Bearer x`) takes the word after it along.
fn value_end(text: &str, from: usize, name: Name) -> usize {
    let stops: &[char] = if name == Name::Shouted { &['"', '\'', '`', '…'] } else { &['"', '\'', '`', '…', ';', '&', ')', '}', '<', '>', '|'] };
    let word = |at: usize| text[at..].find(|c: char| c.is_whitespace() || stops.contains(&c)).map_or(text.len(), |n| at + n);
    let first = word(from);
    if SCHEMES.iter().any(|s| text[from..first].eq_ignore_ascii_case(s)) {
        let next = skip_blanks(text, first);
        return word(next);
    }
    first
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Made-up keys, put together here so that no scanner takes this file for a leak.
    fn fake(start: &str) -> String {
        format!("{start}{}", "Ab3dEf6hIj9kLm2nOp5qRs8t")
    }

    #[test]
    fn every_known_key_shape_is_hidden_wherever_it_stands() {
        let more = ["sk-ant-api03-", "sk-or-v1-", "xoxe.xoxp-", "xoxe-"];
        for start in KEY_STARTS.iter().map(|(s, _)| *s).chain(more) {
            // `npm_` keys are longer than the others.
            let key = format!("{}{}", fake(start), "tU3vWx");
            for text in [key.clone(), format!("use {key} now"), format!("(\"{key}\")"), format!("a\\n{key}\\nb"), format!("x%20{key}")] {
                let seen = hide(&text);
                assert!(!seen.contains("Ab3d") && seen.contains(HIDDEN), "{text} -> {seen}");
            }
        }
        let aws = format!("AKIA{}", "IOSFODNN7EXAMPLE");
        assert_eq!(hide(&format!("id {aws}.")), "id [hidden]");
        assert_eq!(hide(&format!("curl -H 'X: Bearer {}' u", fake(""))), "curl -H 'X: Bearer [hidden]' u");
    }

    #[test]
    fn a_private_key_is_hidden_whole_even_without_its_end() {
        let block = |k: &str| format!("before\n-----BEGIN {k}-----\nMIIabc\ndef==\n-----END {k}-----\nafter");
        for kind in ["PRIVATE KEY", "RSA PRIVATE KEY", "OPENSSH PRIVATE KEY"] {
            assert_eq!(hide(&block(kind)), "before\n[hidden]\nafter");
        }
        assert_eq!(hide("-----BEGIN PRIVATE KEY-----\nMIIabc\nde"), HIDDEN);
        assert_eq!(hide(&block("PUBLIC KEY")), block("PUBLIC KEY"), "a public one may be seen");
    }

    #[test]
    fn a_key_that_is_the_value_of_a_name_is_hidden_to_its_last_line() {
        for kind in ["PRIVATE KEY", "OPENSSH PRIVATE KEY", "CERTIFICATE"] {
            for (line, breaks) in [("real line breaks", "\n"), ("written out", "\\n"), ("written out twice", "\\\\n")] {
                let key = ["-----BEGIN ", kind, "-----", breaks, "MIIabc", breaks, "def==", breaks, "-----END ", kind, "-----"].concat();
                for (text, seen) in [
                    (format!("TLS_KEY={key} next"), "TLS_KEY=[hidden] next"),
                    (format!("TLS_KEY=\"{key}\" next"), "TLS_KEY=\"[hidden]\" next"),
                    (format!("password: '{key}'"), "password: '[hidden]'"),
                    (format!("{{\"api_key\": \"{key}{breaks}\", \"n\": 1}}"), "{\"api_key\": \"[hidden]"),
                    (format!("client_secret: {key}"), "client_secret: [hidden]"),
                ] {
                    let got = hide(&text);
                    assert!(got.starts_with(seen) && !got.contains("MII") && !got.contains("def="), "{line}: {text} -> {got}");
                }
                let open = hide(&format!("TLS_KEY=\"{}", &key[..key.len() - 30]));
                assert!(!open.contains("MII") && !open.contains("def"), "{line}, without its end: {open}");
                let later = hide(&format!("TLS_KEY=\"{breaks}  {key}\""));
                assert!(!later.contains("MII") && !later.contains("def"), "{line}, after a line break: {later}");
            }
        }
    }

    #[test]
    fn an_escaped_quote_does_not_end_a_quoted_value() {
        for (text, seen) in [
            (r#"{"password": "ab\"cd", "n": 1}"#, r#"{"password": "[hidden]", "n": 1}"#),
            (r#"{"password": "ab\\", "n": 1}"#, r#"{"password": "[hidden]", "n": 1}"#),
            (r#"{"password": "ab\\\"cd", "n": 1}"#, r#"{"password": "[hidden]", "n": 1}"#),
            (r#"{\"password\":\"ab\\\"cd\",\"n\":1}"#, r#"{\"password\":\"[hidden]\",\"n\":1}"#),
            (r#"{"run": "A_KEY=\"abc", "n": 1}"#, r#"{"run": "A_KEY=\"[hidden]", "n": 1}"#),
            (r#"A_KEY="ab\"cd"#, r#"A_KEY="[hidden]"#),
        ] {
            assert_eq!(hide(text), seen, "{text}");
        }
    }

    #[test]
    fn the_value_of_a_secret_name_is_hidden_and_the_name_stays() {
        for (text, seen) in [
            ("GROQ_API_KEY=abc", "GROQ_API_KEY=[hidden]"),
            ("export MY_TOKEN=a;b&c next", "export MY_TOKEN=[hidden] next"),
            ("PASSWORD=hunter2\nUSER=me", "PASSWORD=[hidden]\nUSER=me"),
            ("$env:X_KEY = 'a b c'; run", "$env:X_KEY = '[hidden]'; run"),
            ("DB_PASSWORD=\"pa ss", "DB_PASSWORD=\"[hidden]"),
            (r#"{"apiKey": "zzz", "n": 1}"#, r#"{"apiKey": "[hidden]", "n": 1}"#),
            (r#"{\"client_secret\":\"zzz\"}"#, r#"{\"client_secret\":\"[hidden]\"}"#),
            ("password: hunter2", "password: [hidden]"),
            ("get /x?access_token=q1&n=2", "get /x?access_token=[hidden]&n=2"),
            ("tool --api-key q1 --n 2", "tool --api-key [hidden] --n 2"),
            ("X_TOKEN=Bearer q1w2", "X_TOKEN=[hidden]"),
            ("Authorization: Basic dXNlcjpw", "Authorization: [hidden]"),
            ("-H 'Cookie: a=1; b=2' x", "-H 'Cookie: [hidden]' x"),
            ("postgres://me:pw@host/db", "postgres://me:[hidden]@host/db"),
            ("postgres://me:pwñ1@host/db", "postgres://me:[hidden]@host/db"),
        ] {
            assert_eq!(hide(text), seen, "{text}");
        }
    }

    #[test]
    fn plain_writing_and_code_stay_as_they_are() {
        for text in [
            "The token is read from the file, and the key: it works.",
            "let token = next_token();",
            "max_tokens=4096, tokens: 12",
            "a task-force for the disk-encryption work",
            "Bearer authentication, bearer tokens",
            "https://github.com/a/b?x=1 and me@example.com",
            "monkey = banana; keyboard: us",
            "MSG.handler_for_version_2_of_it.run, FAQ.html-and-more-than-20-letters",
            "xai-grok-4, pplx-embed, r8_unorm, SG.1, AQ.2, sbp_x, 1//0.5, ya29",
            "a figd and a tvly-dev, nvapi-x",
            "-----BEGIN CERTIFICATE-----",
            "año 2026 → “listo” …",
            "",
        ] {
            assert_eq!(hide(text), text);
        }
    }

    #[test]
    fn the_start_of_a_key_that_was_already_cut_is_hidden_too() {
        assert_eq!(hide("Bash · curl -H x sk-ant-a…"), "Bash · curl -H x [hidden]…");
        assert_eq!(hide("Running curl Bearer ab…"), "Running curl Bearer [hidden]…");
        assert_eq!(hide("X_KEY=a…"), "X_KEY=[hidden]…");
        assert_eq!(hide("psql postgres://me:hunt…"), "psql postgres://me:[hidden]…");
        assert_eq!(hide("psql postgres://me:huñt…"), "psql postgres://me:[hidden]…");
        assert_eq!(hide("password: hunt…"), "password: [hidden]…");
        assert_eq!(hide("Authorization: ab…"), "Authorization: [hidden]…");
        for text in ["see https://example.com/a…", "see https://exam…", "at http://localhost:8080/a…", "password: it is …"] {
            assert_eq!(hide(text), text);
        }
    }

    #[test]
    fn a_hostile_text_takes_no_longer_than_any_other() {
        let starts = [
            "-----BEGIN ", "-----BEGIN PRIVATE KEY", "bearer ", "bearer", "token=", "token ", "--token ", "://a@", "://a:", "ask-", "cookie: ",
            "authorization:", "password: ", "\"key\": ", "%20", "…", "token=\"\\", "password=\"", "a_key=\"-----BEGIN", "://a:é",
            "password: -----END ", "://…", "a_key=\\\\\\",
        ];
        for start in starts {
            let text = start.repeat(40_000 / start.len() + 1);
            // The quickest of three: other work may run beside this test.
            let quickest = (0..3).map(|_| {
                let t = std::time::Instant::now();
                hide(&text);
                t.elapsed()
            });
            let took = quickest.min().unwrap();
            assert!(took < std::time::Duration::from_millis(200), "{start}: {took:?}");
        }
    }

    #[test]
    fn newly_added_secret_shapes_are_hidden() {
        let cio = ["cio", "Ab3dEf6h", "Ij9kLm2n", "Op5qRs8t", "Uv1wXy4z"].concat();
        let basic = format!("Basic {}{}", "YWJjZGVm", "Z2hpamts");
        let basic_pad = format!("Basic {}{}==", "AbCdEfGh", "IjKlMn");
        let fp = ["MFRGGZDF", "MZTWQ2LK", "NNWG23TP", "MFRGGZDF", "MZTWQ2LK", "NNWG23TP", "MFRG"].concat();
        let code = ["0F3A", "55AA", "00FF", "11EE", "22DD"].concat();
        let offer = format!("HEARTH1/{fp}/{code}/7480/192.168.1.20");
        let cases = [
            ("cmd -Password fake123".to_string(), "cmd -Password [hidden]".to_string()),
            ("cmd -Token x".to_string(), "cmd -Token [hidden]".to_string()),
            ("cmd -ApiKey x".to_string(), "cmd -ApiKey [hidden]".to_string()),
            ("cmd -Secret x".to_string(), "cmd -Secret [hidden]".to_string()),
            ("curl -u alice:fake_pw https://x".to_string(), "curl -u alice:[hidden] https://x".to_string()),
            ("curl -s -u \"alice:fake pw\" https://x".to_string(), "curl -s -u \"alice:[hidden]\" https://x".to_string()),
            ("curl --user alice:fake_pw".to_string(), "curl --user alice:[hidden]".to_string()),
            ("setx API_KEY fakeval".to_string(), "setx API_KEY [hidden]".to_string()),
            ("setx /M API_KEY fakeval".to_string(), "setx /M API_KEY [hidden]".to_string()),
            ("ENV API_KEY fakeval".to_string(), "ENV API_KEY [hidden]".to_string()),
            ("ENV api_key x".to_string(), "ENV api_key [hidden]".to_string()),
            ("password:\n  x".to_string(), "password:\n  [hidden]".to_string()),
            ("api_key: |\n  x".to_string(), "api_key: |\n  [hidden]".to_string()),
            ("api_key: |-\n  ab\n  cd\nother: 1".to_string(), "api_key: |-\n  [hidden]\nother: 1".to_string()),
            ("  password:\r\n    x\r\n  user: me".to_string(), "  password:\r\n    [hidden]\r\n  user: me".to_string()),
            ("API_KEY_PROD=x".to_string(), "API_KEY_PROD=[hidden]".to_string()),
            ("api_key_prod=x".to_string(), "api_key_prod=[hidden]".to_string()),
            ("DB_PASS=x".to_string(), "DB_PASS=[hidden]".to_string()),
            ("db_pass=x".to_string(), "db_pass=[hidden]".to_string()),
            ("AUTH_TOKEN_V2=x".to_string(), "AUTH_TOKEN_V2=[hidden]".to_string()),
            ("auth_token_v2=x".to_string(), "auth_token_v2=[hidden]".to_string()),
            (r#"const API_KEY: &str = "x";"#.to_string(), r#"const API_KEY: &str = "[hidden]";"#.to_string()),
            (r#"const API_KEY: &'static str = "x";"#.to_string(), r#"const API_KEY: &'static str = "[hidden]";"#.to_string()),
            (r#"token: str = "x""#.to_string(), r#"token: str = "[hidden]""#.to_string()),
            (r#"api_key: Optional[str] = "x""#.to_string(), r#"api_key: Optional[str] = "[hidden]""#.to_string()),
            (r#"password: str | None = "x""#.to_string(), r#"password: str | None = "[hidden]""#.to_string()),
            (format!("Header {basic} end"), "Header Basic [hidden] end".to_string()),
            (basic_pad, "Basic [hidden]".to_string()),
            ("COOKIE=x".to_string(), "COOKIE=[hidden]".to_string()),
            ("COOKIE=abc123 next".to_string(), "COOKIE=[hidden] next".to_string()),
            (format!("scan {offer} now"), "scan [hidden] now".to_string()),
            (format!("scan HEARTH1/{}…", &fp[..10]), "scan [hidden]…".to_string()),
            (format!("scan HEARTH1/{fp}/{}…", &code[..4]), "scan [hidden]…".to_string()),
            (format!("cargo login {cio}"), "cargo login [hidden]".to_string()),
            (format!("t {}", fake("hvs.")), "t [hidden]".to_string()),
            (format!("t {}", fake("hvb.")), "t [hidden]".to_string()),
            (format!("t {}", fake("glrt-")), "t [hidden]".to_string()),
            (format!("t {}", fake("gldt-")), "t [hidden]".to_string()),
            (format!("t {}", fake("shpss_")), "t [hidden]".to_string()),
            (format!("t {}", fake("shpca_")), "t [hidden]".to_string()),
        ];
        for (text, seen) in cases {
            let got = hide(&text);
            assert_eq!(got, seen, "{text}");
            assert_eq!(hide(&got), got, "idempotent: {text}");
        }
    }

    #[test]
    fn ordinary_names_and_new_forms_without_secrets_stay() {
        for text in [
            "keyboard = us; tokenizer: bpe; passage: ok; monkey = banana",
            "bypass: true; compass: north; passthrough = on",
            "Basic authentication; Basic auth123",
            "docker run -u 1000:1000 app",
            "echo curl && docker run -u 1000:1000 app",
            "curl -u alice",
            "curl -u alice:",
            "ENV NODE_ENV production",
            "The env token is fine.",
            "setx PATH C:\\bin",
            "cmd -Password -Verbose",
            "password:\nuser: me",
            "  password:\n  user: me",
            "password:\n\nuser: me",
            "cookie: plain text",
            "let cookie = req.cookie();",
            "token: str = next_token()",
            "token: Option<String> = None",
            "HEARTH1/short/0F3A/7480/192.168.1.20",
            "cioAb3dEf6hIj9kLm",
            "ciotokens_and_some_long_identifier_name_here",
            "cioccolato…",
            "hvs.config_path",
            "let pass = true;",
            "key: value",
        ] {
            assert_eq!(hide(text), text, "{text}");
        }
    }

    #[test]
    fn hiding_twice_changes_nothing_and_every_text_of_an_answer_is_reached() {
        for text in ["A_KEY=abc x", "Authorization: Bearer abc12345", "password: 'x' y", "u://a:b@c"] {
            let once = hide(text);
            assert_eq!(hide(&once), once);
        }
        let v = hide_all(json!({"a": [{"b": fake("sk-")}], "n": 3, "t": true}));
        assert_eq!(v, json!({"a": [{"b": HIDDEN}], "n": 3, "t": true}));
    }
}
