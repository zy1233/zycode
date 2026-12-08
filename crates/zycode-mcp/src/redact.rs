//! Keeping tokens out of what the user and the model read (`redact.py`, design §6.1).
//!
//! The `env`, `headers`, `url` and `args` of a server that the client passes often hold tokens.
//! They do not go into a log line, a notice, the `/mcp` output or an error text. An error text is
//! cleaned (`redact`) before anyone sees it.

use crate::server::ClientMcpServer;

pub const MASK: &str = "***";

/// A value with fewer characters is not masked: it would hide ordinary words, and it is no
/// token.
const MIN_SECRET_CHARS: usize = 4;

/// A segment of a URL path with at least this many characters can be a token
/// (`/mcp/<token>`).
const TOKEN_SEGMENT_CHARS: usize = 16;

/// The strings of `server` that must not appear in a text, longest first.
///
/// That is the URL (and the parts of it that carry a secret), every header value (and the
/// token behind a scheme such as `Bearer`), and every value of `env`.
pub fn secrets_of(server: &ClientMcpServer) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let mut add = |value: &str| {
        if value.chars().count() >= MIN_SECRET_CHARS && !found.iter().any(|f| f == value) {
            found.push(value.to_string());
        }
    };
    for (_, value) in &server.env {
        add(value);
    }
    for (_, value) in &server.headers {
        add(value);
        let words: Vec<&str> = zycode_safety::pytext::split(value).collect();
        if words.len() > 1 {
            add(words[words.len() - 1]); // "Bearer <token>": the token alone may be printed too
        }
    }
    if !server.url.is_empty() {
        add(&server.url);
        if let Some(parts) = split_url(&server.url) {
            if let Some(password) = parts.password.filter(|p| !p.is_empty()) {
                add(&password);
                add(&unquote(&password, false));
            }
            for value in query_values(&parts.query) {
                add(&value);
            }
            for segment in parts.path.split('/') {
                if segment.chars().count() >= TOKEN_SEGMENT_CHARS {
                    add(segment);
                }
            }
        }
        // The form that the HTTP client writes in its own errors.
        if let Ok(parsed) = url::Url::parse(&server.url) {
            add(parsed.as_str());
        }
    }
    sort_longest_first(&mut found);
    found
}

fn sort_longest_first(items: &mut [String]) {
    items.sort_by(|a, b| b.chars().count().cmp(&a.chars().count()).then(a.cmp(b)));
}

/// `text` with every string of `secrets` replaced by `***`, the longest first.
pub fn redact(text: &str, secrets: &[String]) -> String {
    let mut ordered: Vec<String> = secrets.to_vec();
    ordered.sort();
    ordered.dedup();
    sort_longest_first(&mut ordered);
    let mut text = text.to_string();
    for secret in ordered.iter().filter(|s| !s.is_empty()) {
        text = text.replace(secret.as_str(), MASK);
    }
    text
}

/// `text` on one line: runs of white space (and control characters) become one space.
pub fn one_line(text: &str) -> String {
    let mut out = String::new();
    let mut gap = false;
    for c in text.chars() {
        if c.is_whitespace() || (c as u32) < 0x20 || c == '\u{7f}' {
            gap = true;
        } else {
            if gap && !out.is_empty() {
                out.push(' ');
            }
            gap = false;
            out.push(c);
        }
    }
    out
}

/// The parts of a URL as `urllib.parse.urlsplit` finds them (the parts this module needs).
pub struct UrlParts {
    pub netloc: String,
    pub path: String,
    pub query: String,
    pub password: Option<String>,
}

impl UrlParts {
    /// `urlsplit(url).hostname`: lowercase, no brackets, no port; `None` when empty.
    pub fn hostname(&self) -> Option<String> {
        let hostinfo = self
            .netloc
            .rsplit_once('@')
            .map(|(_, h)| h)
            .unwrap_or(&self.netloc);
        let host = if let Some(rest) = hostinfo.strip_prefix('[') {
            rest.split(']').next().unwrap_or("")
        } else {
            hostinfo.split(':').next().unwrap_or("")
        };
        let host = host.split('%').next().unwrap_or("");
        (!host.is_empty()).then(|| host.to_lowercase())
    }
}

/// `urllib.parse.urlsplit`; `None` where it raises `ValueError` (a bracket of an IPv6 address
/// that is not closed).
pub fn split_url(url: &str) -> Option<UrlParts> {
    let url: String = url
        .trim_start_matches(|c: char| (c as u32) <= 0x20)
        .chars()
        .filter(|c| !matches!(c, '\t' | '\r' | '\n'))
        .collect();
    let mut rest = url.as_str();
    if let Some(colon) = rest.find(':') {
        let scheme = &rest[..colon];
        let valid = scheme
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
        if valid {
            rest = &rest[colon + 1..];
        }
    }
    let mut netloc = String::new();
    if let Some(after) = rest.strip_prefix("//") {
        let end = after.find(['/', '?', '#']).unwrap_or(after.len());
        netloc = after[..end].to_string();
        rest = &after[end..];
        if netloc.contains('[') != netloc.contains(']') {
            return None;
        }
    }
    let rest = rest.split('#').next().unwrap_or("");
    let (path, query) = match rest.split_once('?') {
        Some((p, q)) => (p, q),
        None => (rest, ""),
    };
    let password = netloc
        .rsplit_once('@')
        .and_then(|(userinfo, _)| userinfo.split_once(':').map(|(_, p)| p.to_string()));
    Some(UrlParts {
        netloc,
        path: path.to_string(),
        query: query.to_string(),
        password,
    })
}

/// The values of `parse_qsl(query)` (blank values left out), decoded.
fn query_values(query: &str) -> Vec<String> {
    query
        .split('&')
        .filter_map(|pair| {
            let (_, value) = pair.split_once('=')?;
            (!value.is_empty()).then(|| unquote(value, true))
        })
        .collect()
}

/// `urllib.parse.unquote` (and `unquote_plus` with `plus`): `%XX` runs decoded as UTF-8, with
/// U+FFFD for bytes that are not.
fn unquote(text: &str, plus: bool) -> String {
    let text = if plus {
        text.replace('+', " ")
    } else {
        text.to_string()
    };
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && bytes[i + 1].is_ascii_hexdigit()
            && bytes[i + 2].is_ascii_hexdigit()
        {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("00");
            out.push(u8::from_str_radix(hex, 16).unwrap_or(0));
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::Transport;

    #[test]
    fn values_of_env_and_headers_are_secrets_and_short_ones_are_not() {
        let mut server = ClientMcpServer::stdio("s", "x", &[]);
        server.env = vec![("A".into(), "abcd-1234".into()), ("B".into(), "xy".into())];
        server.headers = vec![("H".into(), "key-value-1".into())];
        let found = secrets_of(&server);
        assert!(found.contains(&"abcd-1234".to_string()));
        assert!(found.contains(&"key-value-1".to_string()));
        assert!(!found.contains(&"xy".to_string()));
    }

    #[test]
    fn the_url_and_its_secret_parts() {
        let mut server = ClientMcpServer::remote(
            "s",
            Transport::Http,
            "https://user:pa%24%24word@h.example/mcp/0123456789abcdef0123?token=tok-123&x=",
        );
        server.headers = vec![("Authorization".into(), "Bearer sk-live-123456".into())];
        let found = secrets_of(&server);
        for s in [
            "pa%24%24word",
            "pa$$word",
            "tok-123",
            "0123456789abcdef0123",
            "Bearer sk-live-123456",
            "sk-live-123456",
        ] {
            assert!(found.contains(&s.to_string()), "{s}: {found:?}");
        }
        assert!(!found.contains(&"mcp".to_string()));
        assert_eq!(
            found[0].chars().count(),
            found.iter().map(|f| f.chars().count()).max().unwrap()
        );
    }

    #[test]
    fn redact_and_one_line() {
        assert_eq!(
            redact("a SECRET b SECRET", &["SECRET".into()]),
            "a *** b ***"
        );
        assert_eq!(redact("plain", &[]), "plain");
        assert_eq!(redact("plain", &["".into()]), "plain");
        assert_eq!(
            redact(
                "header: Bearer abcdefgh",
                &["abcdefgh".into(), "Bearer abcdefgh".into()]
            ),
            "header: ***"
        );
        assert_eq!(one_line("a\n\n b\t\x07c "), "a b c");
    }

    #[test]
    fn hostname_and_bad_urls() {
        assert_eq!(
            split_url("http://u:p@MCP.example.com:8080/x")
                .unwrap()
                .hostname()
                .as_deref(),
            Some("mcp.example.com")
        );
        assert_eq!(
            split_url("http://[::1]:3/").unwrap().hostname().as_deref(),
            Some("::1")
        );
        assert!(split_url("http://[bad").is_none());
        assert_eq!(unquote("a%2", false), "a%2");
        assert_eq!(unquote("%e2%82%ac+", true), "€ ");
        assert_eq!(unquote("%ff", false), "\u{fffd}");
    }
}
