//! Agent Host Protocol (AHP) projection of `zycode-daemon` sessions.
//!
//! This crate has no I/O. It turns the daemon's session events
//! ([`zycode_protocol::EventEnvelope`]) into AHP state and actions, and checks the actions
//! that AHP clients dispatch. The daemon owns the sockets, the sequence numbers and the
//! fan-out (see `zycode-daemon`'s `ahp` module).
//!
//! The host keeps its AHP state with the official reducers of the `ahp` crate, so a
//! snapshot it sends is the state a client gets when it applies the same actions.
//!
//! Design: `docs/specs/2026-12-05-ahp-host-design.md`.

pub mod config;
pub mod context_card;
pub mod projection;
pub mod root;

use serde::de::DeserializeOwned;
use serde_json::Value;

pub use ahp;
pub use ahp_types;
pub use projection::{
    CHANGESET_SCHEME, CONTENT_SCHEME, ClientEffect, Emitted, SessionProjection, TERMINAL_SCHEME,
    changeset_session_id, terminal_session_id,
};
pub use root::{DEFAULT_MODEL_ID, agents_json, root_state};

/// The one AHP agent this host offers.
pub const AGENT_PROVIDER: &str = "zycode";
/// Display name of [`AGENT_PROVIDER`].
pub const AGENT_DISPLAY_NAME: &str = "zycode";

/// URI scheme of the session channels this host allocates.
pub const SESSION_SCHEME: &str = "ahp-session";
/// URI scheme of the chat channels this host allocates.
pub const CHAT_SCHEME: &str = "ahp-chat";

/// The session channel URI for a daemon session id.
pub fn session_uri(session_id: &str) -> String {
    format!("{SESSION_SCHEME}:/{session_id}")
}

/// The default chat channel URI for a daemon session id (one chat per session).
pub fn chat_uri(session_id: &str) -> String {
    format!("{CHAT_SCHEME}:/{session_id}")
}

/// The daemon session id that a client-chosen session URI names, if it is one we can use.
///
/// The client picks the session URI (`<scheme>:/<id>`). The id becomes the daemon's
/// session id and the agent's ACP session id, so only a plain id is accepted: ASCII
/// letters, digits, `-` and `_`, 1 to 128 characters.
pub fn session_id_from_uri(uri: &str) -> Option<String> {
    let (scheme, rest) = uri.split_once(":/")?;
    if scheme.is_empty() {
        return None;
    }
    let id = rest.trim_start_matches('/');
    let ok = !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    ok.then(|| id.to_owned())
}

/// A `file:` URI for an absolute local path.
pub fn file_uri(path: &str) -> String {
    let mut p = path.replace('\\', "/");
    if !p.starts_with('/') {
        // Windows drive path: `C:/x` becomes `/C:/x`.
        p.insert(0, '/');
    }
    let mut out = String::from("file://");
    for b in p.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' | b':' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// The local path of a `file:` URI, if it is one.
pub fn path_from_file_uri(uri: &str) -> Option<String> {
    let rest = uri.strip_prefix("file://")?;
    // Drop an authority (`file://localhost/x`); only local files are served.
    let rest = match rest.find('/') {
        Some(0) => rest,
        Some(i) if &rest[..i] == "localhost" => &rest[i..],
        _ => return None,
    };
    let mut s = percent_decode(rest)?;
    // `/C:/x` is the Windows path `C:/x`.
    let b = s.as_bytes();
    if b.len() >= 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':' {
        s.remove(0);
    }
    Some(s)
}

/// The local directory a client names as a working directory: a `file:` URI, or VS Code's
/// `vscode-agent-host:` wrapper of one (its `_ah` query holds base64url JSON with
/// `scheme` and `path`; without `_ah` the URI path is the file path).
pub fn working_directory_from_uri(uri: &str) -> Option<String> {
    let Some(rest) = uri.strip_prefix("vscode-agent-host:") else {
        return path_from_file_uri(uri);
    };
    let (before_hash, _) = rest.split_once('#').unwrap_or((rest, ""));
    let (path_part, query) = before_hash.split_once('?').unwrap_or((before_hash, ""));
    let encoded = query
        .split('&')
        .find_map(|kv| kv.strip_prefix("_ah="))
        .filter(|v| !v.is_empty());
    let Some(encoded) = encoded else {
        // `vscode-agent-host://authority/path`: keep the path.
        let path = path_part
            .strip_prefix("//")
            .map_or(path_part, |p| p.find('/').map_or("", |i| &p[i..]));
        return path_from_file_uri(&format!("file://{path}"));
    };
    let decoded = base64url_decode(&percent_decode(encoded)?)?;
    let meta: Value = serde_json::from_slice(&decoded).ok()?;
    let scheme = meta.get("scheme").and_then(Value::as_str).unwrap_or("file");
    let authority = meta.get("authority").and_then(Value::as_str).unwrap_or("");
    if scheme != "file" || !(authority.is_empty() || authority == "localhost") {
        return None;
    }
    let path = meta.get("path").and_then(Value::as_str)?;
    path_from_file_uri(&format!("file://{path}"))
}

fn percent_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn base64url_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.bytes().filter(|&c| c != b'=') {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            _ => return None,
        } as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// An ISO 8601 UTC timestamp for Unix milliseconds.
pub fn iso_from_ms(ms: u64) -> String {
    let secs = (ms / 1000) as i64;
    let millis = (ms % 1000) as u32;
    let days = secs.div_euclid(86_400);
    let sod = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{millis:03}Z",
        sod / 3600,
        (sod % 3600) / 60,
        sod % 60
    )
}

// Howard Hinnant's algorithm: days since 1970-01-01 to a civil date.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Build a typed AHP value from JSON. The JSON uses the wire names, which keeps the
/// construction short and checks it against the protocol types.
pub fn typed<T: DeserializeOwned>(value: Value) -> Result<T, serde_json::Error> {
    serde_json::from_value(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_ids_from_client_uris() {
        assert_eq!(
            session_id_from_uri("ahp-session:/0193a1b2-c3d4").as_deref(),
            Some("0193a1b2-c3d4")
        );
        assert_eq!(
            session_id_from_uri("copilot:/abc_DEF-1").as_deref(),
            Some("abc_DEF-1")
        );
        assert_eq!(session_id_from_uri("ahp-session:/../etc"), None);
        assert_eq!(session_id_from_uri("ahp-session:/a/b"), None);
        assert_eq!(session_id_from_uri("ahp-session:/"), None);
        assert_eq!(session_id_from_uri("no-scheme"), None);
    }

    #[test]
    fn file_uris_round_trip() {
        for p in ["/home/a b/c#d", "/tmp/x", "C:/Users/me/proj"] {
            let uri = file_uri(p);
            assert!(uri.starts_with("file:///"), "{uri}");
            assert_eq!(path_from_file_uri(&uri).as_deref(), Some(p));
        }
        assert_eq!(path_from_file_uri("file://server/share"), None);
        assert_eq!(path_from_file_uri("https://x/y"), None);
    }

    #[test]
    fn working_directories_from_vscode_uris() {
        assert_eq!(
            working_directory_from_uri("file:///home/me/proj").as_deref(),
            Some("/home/me/proj")
        );
        // {"scheme":"file","path":"/home/me/my proj"}
        let ah = "eyJzY2hlbWUiOiJmaWxlIiwicGF0aCI6Ii9ob21lL21lL215IHByb2oifQ";
        assert_eq!(
            working_directory_from_uri(&format!("vscode-agent-host://h/x?_ah={ah}")).as_deref(),
            Some("/home/me/my proj")
        );
        assert_eq!(
            working_directory_from_uri("vscode-agent-host://auth/home/me/p").as_deref(),
            Some("/home/me/p")
        );
        // {"scheme":"vscode-remote","path":"/x"}
        let remote = "eyJzY2hlbWUiOiJ2c2NvZGUtcmVtb3RlIiwicGF0aCI6Ii94In0";
        assert_eq!(
            working_directory_from_uri(&format!("vscode-agent-host://h/x?_ah={remote}")),
            None
        );
        assert_eq!(working_directory_from_uri("https://example.com/x"), None);
    }

    #[test]
    fn iso_timestamps() {
        assert_eq!(iso_from_ms(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso_from_ms(1_764_892_800_123), "2025-12-05T00:00:00.123Z");
        assert_eq!(iso_from_ms(951_782_400_000), "2000-02-29T00:00:00.000Z");
    }
}
