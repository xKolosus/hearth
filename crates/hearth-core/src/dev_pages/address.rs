//! Which addresses a page of this feature may have: a plain `http://` one on this PC, and nothing that only looks like
//! one. It compares text and works nothing out: whatever a browser would have to rewrite first is refused.

use super::protocol::{ErrorCode, Fail};
use crate::gateway::is_unsafe_char;

/// Longer than any address a dev server gives out.
pub const MAX_URL: usize = 8192;
const HOSTS: [&str; 3] = ["localhost", "127.0.0.1", "[::1]"];
const HTTP: &str = "http://";

/// The address of a page on this PC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalUrl {
    text: String,
    host: &'static str,
    port: u16,
}

impl LocalUrl {
    /// `blocked_ports` are Hearth's own doors: a page there could be made to knock on them.
    pub fn parse(raw: &str, blocked_ports: &[u16]) -> Result<LocalUrl, Fail> {
        if raw.len() > MAX_URL {
            return Err(Fail::new(ErrorCode::BadRequest, format!("The address is longer than {MAX_URL} bytes.")));
        }
        if raw.chars().any(|c| c.is_whitespace() || is_unsafe_char(c)) {
            return Err(Fail::new(ErrorCode::BadRequest, "The address has a space or an invisible character in it. Write a space as %20."));
        }
        let Some(rest) = raw.strip_prefix(HTTP) else {
            return Err(not_local("Only http:// addresses of this PC open here, such as http://localhost:3000."));
        };
        let (authority, tail) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
        if authority.contains('@') {
            return Err(not_local("The address may hold no user name or password (the part before @)."));
        }
        let (host, port) = split_port(authority);
        let Some(host) = HOSTS.into_iter().find(|h| *h == host) else {
            return Err(match host {
                "0.0.0.0" | "[::]" => not_local("0.0.0.0 is where a server listens, not an address to open: use localhost."),
                _ => not_local("Only pages of this PC open here: write localhost, 127.0.0.1 or [::1] exactly so."),
            });
        };
        let port = match port {
            None => 80,
            Some(p) => port_number(p).ok_or_else(|| Fail::new(ErrorCode::BadRequest, "The port is a number from 1 to 65535."))?,
        };
        if blocked_ports.contains(&port) {
            return Err(Fail::new(ErrorCode::Refused, format!("Port {port} is Hearth's own, so no page opens there.")));
        }
        let slash = if tail.starts_with('/') { "" } else { "/" };
        Ok(LocalUrl { text: format!("{HTTP}{authority}{slash}{tail}"), host, port })
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Scheme, host and port, without what comes after.
    pub fn origin(&self) -> String {
        match self.port {
            80 => format!("{HTTP}{}", self.host),
            port => format!("{HTTP}{}:{port}", self.host),
        }
    }

    pub fn host(&self) -> &str {
        self.host
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Whether a frame inside a page may show `url`: a page of this PC, or one that the page makes itself.
    pub fn is_frame_allowed(url: &str, blocked_ports: &[u16]) -> bool {
        let made_by_the_page =
            ["about:", "data:", "blob:"].iter().any(|s| url.get(..s.len()).is_some_and(|start| start.eq_ignore_ascii_case(s)));
        made_by_the_page || LocalUrl::parse(url, blocked_ports).is_ok()
    }
}

fn not_local(say: &str) -> Fail {
    Fail::new(ErrorCode::NotLocal, say)
}

/// The host, and what follows its colon. The colons inside `[::1]` are the host's own.
fn split_port(authority: &str) -> (&str, Option<&str>) {
    let host_end = if authority.starts_with('[') { authority.find(']').map_or(authority.len(), |n| n + 1) } else { 0 };
    match authority[host_end..].find(':') {
        Some(n) => (&authority[..host_end + n], Some(&authority[host_end + n + 1..])),
        None => (authority, None),
    }
}

/// Digits only: `parse` alone would take `+80`, and a zero in front can mean another base elsewhere.
fn port_number(text: &str) -> Option<u16> {
    let plain = text.bytes().all(|b| b.is_ascii_digit()) && !text.starts_with('0');
    text.parse().ok().filter(|_| plain)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(raw: &str) -> ErrorCode {
        LocalUrl::parse(raw, &[7480]).expect_err(raw).code
    }

    #[test]
    fn pages_of_this_pc_open() {
        for (raw, text, origin, host, port) in [
            ("http://localhost", "http://localhost/", "http://localhost", "localhost", 80),
            ("http://localhost:3000", "http://localhost:3000/", "http://localhost:3000", "localhost", 3000),
            ("http://127.0.0.1:1/a/b", "http://127.0.0.1:1/a/b", "http://127.0.0.1:1", "127.0.0.1", 1),
            ("http://[::1]:65535?x=1", "http://[::1]:65535/?x=1", "http://[::1]:65535", "[::1]", 65535),
            ("http://[::1]", "http://[::1]/", "http://[::1]", "[::1]", 80),
            ("http://localhost:5173#top", "http://localhost:5173/#top", "http://localhost:5173", "localhost", 5173),
            ("http://localhost:80/x", "http://localhost:80/x", "http://localhost", "localhost", 80),
            // An @ or another address after the host is part of the path, not of who answers.
            ("http://localhost:5173/@vite/client?next=https://example.com", "http://localhost:5173/@vite/client?next=https://example.com", "http://localhost:5173", "localhost", 5173),
        ] {
            let url = LocalUrl::parse(raw, &[7480]).expect(raw);
            assert_eq!((url.as_str(), url.origin().as_str(), url.host(), url.port()), (text, origin, host, port), "{raw}");
        }
    }

    #[test]
    fn other_kinds_of_address_do_not() {
        for raw in [
            "https://localhost:3000",
            "file:///C:/secret.txt",
            "data:text/html,hi",
            "javascript:alert(1)",
            "edge://settings",
            "edge:settings",
            "view-source:http://localhost",
            "devtools://devtools/bundled/inspector.html",
            "ws://localhost:3000",
            "HTTP://localhost",
            "http:/localhost",
            "http:localhost",
            "//localhost",
            "localhost:3000",
            "",
        ] {
            assert_eq!(code(raw), ErrorCode::NotLocal, "{raw}");
        }
    }

    #[test]
    fn hosts_that_only_look_like_this_pc_do_not() {
        for raw in [
            "http://localhost@example.com",
            "http://user:pass@localhost:3000",
            "http://@localhost",
            "http://localhost.",
            "http://localhost.:3000/",
            "http://app.localhost:3000",
            "http://LOCALHOST",
            "http://127.1",
            "http://127.0.0.1.",
            "http://127.0.0.2",
            "http://0177.0.0.1",
            "http://0x7f.0.0.1",
            "http://0x7f000001",
            "http://2130706433",
            "http://[::ffff:127.0.0.1]",
            "http://[0:0:0:0:0:0:0:1]",
            "http://[::1",
            "http://[::1]evil.com",
            "http://::1",
            "http://192.168.1.20:3000",
            "http://10.0.0.1",
            "http://example.com",
            "http://localhost.example.com",
            "http://localhost\\.example.com",
            "http://localhost\\@example.com",
            "http://localhost%2eexample.com",
            "http://",
            "http:///path",
            "http://:3000",
        ] {
            assert_eq!(code(raw), ErrorCode::NotLocal, "{raw}");
        }
    }

    #[test]
    fn a_servers_listening_address_is_answered_with_the_one_to_open() {
        for raw in ["http://0.0.0.0:3000", "http://[::]:3000"] {
            let fail = LocalUrl::parse(raw, &[]).unwrap_err();
            assert_eq!(fail.code, ErrorCode::NotLocal);
            assert!(fail.say.contains("use localhost"), "{}", fail.say);
        }
    }

    #[test]
    fn a_port_is_a_plain_number_and_not_one_of_hearths() {
        for raw in ["http://localhost:", "http://localhost:0", "http://localhost:65536", "http://localhost:+80", "http://localhost:080", "http://localhost:80a", "http://localhost:80:80", "http://[::1]:x"] {
            assert_eq!(code(raw), ErrorCode::BadRequest, "{raw}");
        }
        for raw in ["http://localhost:7480", "http://127.0.0.1:7480/x", "http://[::1]:7480"] {
            assert_eq!(code(raw), ErrorCode::Refused, "{raw}");
        }
        assert_eq!(LocalUrl::parse("http://localhost/", &[80]).unwrap_err().code, ErrorCode::Refused, "80 is meant when none is written");
    }

    #[test]
    fn control_characters_spaces_and_endless_addresses_do_not() {
        for raw in ["http://localhost:3000/\n", "http://local\thost", " http://localhost", "http://localhost/a b", "http://localhost/\u{202e}x", "http://localhost/\0"] {
            assert_eq!(code(raw), ErrorCode::BadRequest, "{raw:?}");
        }
        let fits = format!("http://localhost/{}", "a".repeat(MAX_URL - 17));
        assert_eq!(fits.len(), MAX_URL);
        assert!(LocalUrl::parse(&fits, &[]).is_ok());
        assert_eq!(code(&format!("{fits}a")), ErrorCode::BadRequest);
    }

    #[test]
    fn a_frame_may_also_show_what_the_page_makes_itself() {
        for url in ["http://localhost:3000/a", "about:blank", "about:srcdoc", "data:text/html,x", "blob:http://localhost:3000/1", "DATA:,x"] {
            assert!(LocalUrl::is_frame_allowed(url, &[7480]), "{url}");
        }
        for url in ["https://example.com", "http://localhost:7480/", "file:///c:/x", "javascript:1", "", "é"] {
            assert!(!LocalUrl::is_frame_allowed(url, &[7480]), "{url}");
        }
    }
}
