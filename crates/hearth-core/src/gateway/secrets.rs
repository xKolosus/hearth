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
    ("xoxa-", 8),
    ("xoxb-", 8),
    ("xoxp-", 8),
    ("xoxs-", 8),
    ("xapp-", 8),
    ("xoxe", 12),
    ("xoxr-", 8),
    ("shpat_", 8),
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
        b'-' => private_key(text, at),
        b':' => password_in_url(text, at),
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

fn bearer(text: &str, at: usize) -> Option<Span> {
    if !starts_word(text, at) || !starts_with_ignoring_case(text, at, "bearer") {
        return None;
    }
    let word = at + "bearer".len();
    let from = skip_blanks(text, word);
    let to = run(text, from, is_key_char);
    let secret = looks_random(&text[from..to]) || (to > from && is_cut(text, to));
    (from > word && secret).then_some(Span { from, to })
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
    let low = name.to_ascii_lowercase();
    if low.ends_with("authorization") {
        return Some(Name::Authorization);
    }
    if low == "cookie" || low == "set-cookie" {
        return Some(Name::Cookie);
    }
    let ends = |all: &[&str]| all.iter().any(|e| low.ends_with(e));
    let password = ends(&["password", "passwd", "passphrase", "pwd"]);
    let key = ends(&["_key", "-key", "apikey"]) || name == "KEY" || (name.ends_with("Key") && name.len() > 3);
    if !password && !key && !ends(&["token", "secret", "credentials"]) {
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
            let sep = run(text, before, |b| b"=:>".contains(&b));
            let from = skip_blanks(text, sep);
            (Link { equals, spaced: before > closed || from > sep, flag: false }, from)
        }
        Some(_) if before > closed && text[at..].starts_with("--") => (Link { equals: false, spaced: true, flag: true }, before),
        _ => return None,
    };
    value(text, from, name, &link)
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
        if text.as_bytes().get(pair) != Some(&b'=') {
            return None;
        }
        let to = text[from..].find(['\n', '"', '\'']).map_or(text.len(), |n| from + n);
        return Some(Span { from, to });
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
    fn hiding_twice_changes_nothing_and_every_text_of_an_answer_is_reached() {
        for text in ["A_KEY=abc x", "Authorization: Bearer abc12345", "password: 'x' y", "u://a:b@c"] {
            let once = hide(text);
            assert_eq!(hide(&once), once);
        }
        let v = hide_all(json!({"a": [{"b": fake("sk-")}], "n": 3, "t": true}));
        assert_eq!(v, json!({"a": [{"b": HIDDEN}], "n": 3, "t": true}));
    }
}
