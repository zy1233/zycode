//! MCP Apps: tools that come with an interactive page (the MCP extension
//! `io.modelcontextprotocol/ui`, version 2026-01-26).
//!
//! A tool names its page in `_meta.ui.resourceUri`; the page is a resource of the same server
//! (`ui://...`, MIME type [`MIME_TYPE`]). The client says in `initialize` that it can show such
//! pages, reads the page with `resources/read`, and shows it in a sandbox. This module has the
//! parts that need no page server: what a tool says about its page, the calls whose page a user
//! can open ([`AppStore`]), and the page with its Content Security Policy ([`AppResource`]). The
//! page server is in `zycode-acp` (`mcp_apps.rs`).

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use serde_json::{Value, json};
use zycode_core::sync::LockExt as _;

use crate::connection::ServerConnection;

/// The name of the extension in `capabilities.extensions`.
pub const EXTENSION: &str = "io.modelcontextprotocol/ui";
/// The version of the extension that this client was written for.
pub const APPS_PROTOCOL_VERSION: &str = "2026-01-26";
/// The MIME type of the pages.
pub const MIME_TYPE: &str = "text/html;profile=mcp-app";
/// The largest page that is shown.
pub const MAX_PAGE_BYTES: usize = 2 * 1024 * 1024;
/// How long a server may take to give its page.
pub const PAGE_TIMEOUT: Duration = Duration::from_secs(20);
/// The largest `tools/call` result (as JSON) that is kept for a page.
pub const MAX_RESULT_BYTES: usize = 4 * 1024 * 1024;
/// How many calls of a session keep what their page needs; an older one can no longer open.
pub const MAX_CALLS: usize = 32;

/// `capabilities.extensions` of `initialize`.
pub fn client_extensions() -> Value {
    json!({ EXTENSION: {"mimeTypes": [MIME_TYPE]} })
}

/// What a tool says in `_meta.ui`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolUi {
    /// The page of the tool (`ui://...`).
    pub resource_uri: Option<String>,
    /// The model may call the tool.
    pub model: bool,
    /// A page of the same server may call the tool.
    pub app: bool,
}

impl Default for ToolUi {
    fn default() -> Self {
        Self {
            resource_uri: None,
            model: true,
            app: true,
        }
    }
}

impl ToolUi {
    /// Read `_meta` of a tool of `tools/list`. No `visibility`: both may call it (the default of
    /// the extension). `_meta["ui/resourceUri"]` is the older form of the page's name.
    pub fn from_meta(meta: Option<&Value>) -> Self {
        let ui = meta.and_then(|m| m.get("ui"));
        let uri = ui
            .and_then(|u| u.get("resourceUri"))
            .or_else(|| meta.and_then(|m| m.get("ui/resourceUri")))
            .and_then(Value::as_str)
            .filter(|uri| uri.starts_with("ui://"));
        let (model, app) = match ui
            .and_then(|u| u.get("visibility"))
            .and_then(Value::as_array)
        {
            None => (true, true),
            Some(who) => {
                let has = |name: &str| who.iter().any(|v| v.as_str() == Some(name));
                (has("model"), has("app"))
            }
        };
        Self {
            resource_uri: uri.map(str::to_string),
            model,
            app,
        }
    }
}

/// A finished call of a tool that has a page: what the page gets when it opens.
#[derive(Clone)]
pub struct AppCall {
    pub connection: Arc<ServerConnection>,
    /// The name of the tool on its server.
    pub tool: String,
    pub resource_uri: String,
    pub arguments: Value,
    /// The raw `tools/call` result.
    pub result: Value,
}

/// The calls of a session whose page can be opened, newest last. They are in memory only: a
/// session that is opened again shows the text of the results.
#[derive(Default)]
pub struct AppStore {
    calls: Mutex<VecDeque<(String, AppCall)>>,
}

impl AppStore {
    /// Keep a call. `false`: its result is too large for a page.
    pub fn put(&self, tool_call_id: &str, call: AppCall) -> bool {
        if call.result.to_string().len() > MAX_RESULT_BYTES {
            return false;
        }
        let mut calls = self.calls.lock_ignore_poison();
        calls.retain(|(id, _)| id != tool_call_id);
        calls.push_back((tool_call_id.to_string(), call));
        while calls.len() > MAX_CALLS {
            calls.pop_front();
        }
        true
    }

    pub fn get(&self, tool_call_id: &str) -> Option<AppCall> {
        let calls = self.calls.lock_ignore_poison();
        calls
            .iter()
            .find(|(id, _)| id == tool_call_id)
            .map(|(_, call)| call.clone())
    }
}

/// A page, from the answer of `resources/read`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppResource {
    pub html: String,
    pub csp: AppCsp,
    /// The page asks for a border around it (`None`: it does not say).
    pub prefers_border: Option<bool>,
}

impl AppResource {
    /// Read the first item of `contents`. An error is a sentence for the user.
    pub fn from_read(result: &Value) -> Result<Self, String> {
        let item = result
            .get("contents")
            .and_then(Value::as_array)
            .and_then(|items| items.first())
            .ok_or("The server gave no page.")?;
        let mime = item.get("mimeType").and_then(Value::as_str).unwrap_or("");
        if !is_app_mime(mime) {
            return Err(format!(
                "The page has the MIME type {mime:?}, not {MIME_TYPE}."
            ));
        }
        let html = if let Some(text) = item.get("text").and_then(Value::as_str) {
            text.to_string()
        } else if let Some(blob) = item.get("blob").and_then(Value::as_str) {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(blob)
                .map_err(|_| "The page is not valid base64.")?;
            String::from_utf8(bytes).map_err(|_| "The page is not UTF-8 text.")?
        } else {
            return Err("The server gave a page with no content.".into());
        };
        if html.len() > MAX_PAGE_BYTES {
            return Err(format!(
                "The page has {} bytes; the limit is {MAX_PAGE_BYTES}.",
                html.len()
            ));
        }
        let ui = item.pointer("/_meta/ui");
        Ok(Self {
            html,
            csp: AppCsp::from_meta(ui.and_then(|u| u.get("csp"))),
            prefers_border: ui
                .and_then(|u| u.get("prefersBorder"))
                .and_then(Value::as_bool),
        })
    }
}

/// `text/html;profile=mcp-app`, whatever the spaces, the case and other parameters are.
fn is_app_mime(mime: &str) -> bool {
    let mut parts = mime.split(';').map(|p| p.trim().to_ascii_lowercase());
    parts.next().as_deref() == Some("text/html")
        && parts.any(|p| p == "profile=mcp-app" || p == "profile=\"mcp-app\"")
}

/// The hosts that a page declares in `_meta.ui.csp`. A page that declares none loads nothing
/// from the network.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppCsp {
    pub connect: Vec<String>,
    pub resource: Vec<String>,
    pub frame: Vec<String>,
    pub base_uri: Vec<String>,
}

impl AppCsp {
    fn from_meta(csp: Option<&Value>) -> Self {
        let list = |key: &str, schemes: &[&str]| -> Vec<String> {
            csp.and_then(|c| c.get(key))
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter(|source| is_host_source(source, schemes))
                .map(str::to_string)
                .collect()
        };
        Self {
            connect: list("connectDomains", &["https", "http", "wss", "ws"]),
            resource: list("resourceDomains", &["https", "http"]),
            frame: list("frameDomains", &["https", "http"]),
            base_uri: list("baseUriDomains", &["https", "http"]),
        }
    }

    /// The `Content-Security-Policy` header of the page. `ancestor` is the origin of the page
    /// that frames it, the only one that may.
    pub fn header(&self, ancestor: &str) -> String {
        let with = |first: &str, more: &[String]| {
            let mut sources = vec![first.to_string()];
            sources.extend(more.iter().cloned());
            sources.join(" ")
        };
        let or_none = |sources: &[String]| {
            if sources.is_empty() {
                "'none'".to_string()
            } else {
                sources.join(" ")
            }
        };
        [
            "default-src 'none'".to_string(),
            format!(
                "script-src {}",
                with("'self' 'unsafe-inline'", &self.resource)
            ),
            format!(
                "style-src {}",
                with("'self' 'unsafe-inline'", &self.resource)
            ),
            format!("img-src {}", with("'self' data: blob:", &self.resource)),
            format!("font-src {}", with("'self' data:", &self.resource)),
            format!("media-src {}", with("'self' data: blob:", &self.resource)),
            format!("connect-src {}", or_none(&self.connect)),
            format!("frame-src {}", or_none(&self.frame)),
            format!(
                "base-uri {}",
                if self.base_uri.is_empty() {
                    "'self'".to_string()
                } else {
                    self.base_uri.join(" ")
                }
            ),
            "worker-src blob:".to_string(),
            "object-src 'none'".to_string(),
            "form-action 'none'".to_string(),
            "webrtc 'block'".to_string(),
            format!("frame-ancestors {ancestor}"),
        ]
        .join("; ")
    }
}

/// `scheme://host[:port][/path]` of a CSP, with `*.` at the start of the host allowed. The text
/// goes into a header, so any other character (a space, `;`, `,`, a quote) refuses the source; a
/// bare `*` or a scheme alone would allow every host, and is refused too.
fn is_host_source(source: &str, schemes: &[&str]) -> bool {
    let Some((scheme, rest)) = source.split_once("://") else {
        return false;
    };
    if !schemes.contains(&scheme) {
        return false;
    }
    let (authority, path) = match rest.split_once('/') {
        Some((authority, path)) => (authority, path),
        None => (rest, ""),
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    };
    let host = host.strip_prefix("*.").unwrap_or(host);
    let host_ok = !host.is_empty()
        && host.split('.').all(|label| {
            !label.is_empty()
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        });
    let port_ok = port.is_none_or(|p| {
        p == "*" || (!p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit()))
    });
    let path_ok = path
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"-._~/%@+".contains(&b));
    host_ok && port_ok && path_ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tool_says_who_may_call_it() {
        let read = |meta: Value| ToolUi::from_meta(Some(&meta));
        assert_eq!(ToolUi::from_meta(None), ToolUi::default());
        let both = read(json!({"ui": {"resourceUri": "ui://a/b"}}));
        assert_eq!(both.resource_uri.as_deref(), Some("ui://a/b"));
        assert!(both.model && both.app);
        let app = read(json!({"ui": {"visibility": ["app"]}}));
        assert!(!app.model && app.app);
        let model = read(json!({"ui": {"resourceUri": "ui://x", "visibility": ["model"]}}));
        assert!(model.model && !model.app);
        // The older form, and a page that is no `ui://` resource.
        let old = read(json!({"ui/resourceUri": "ui://old"}));
        assert_eq!(old.resource_uri.as_deref(), Some("ui://old"));
        assert_eq!(
            read(json!({"ui": {"resourceUri": "https://x"}})).resource_uri,
            None
        );
    }

    #[test]
    fn a_page_is_read_from_the_resource() {
        let read = |item: Value| AppResource::from_read(&json!({"contents": [item]}));
        let page = read(json!({
            "uri": "ui://a", "mimeType": "text/html; profile=mcp-app", "text": "<p>hi",
            "_meta": {"ui": {"prefersBorder": false, "csp": {"connectDomains": ["https://api.example.com"]}}},
        }))
        .unwrap();
        assert_eq!(page.html, "<p>hi");
        assert_eq!(page.prefers_border, Some(false));
        assert_eq!(page.csp.connect, ["https://api.example.com"]);
        let blob = read(json!({"mimeType": MIME_TYPE, "blob": "PHA+aGk="})).unwrap();
        assert_eq!(blob.html, "<p>hi");
        assert!(read(json!({"mimeType": "text/html", "text": "x"})).is_err());
        assert!(read(json!({"mimeType": MIME_TYPE})).is_err());
        assert!(
            read(json!({"mimeType": MIME_TYPE, "text": "x".repeat(MAX_PAGE_BYTES + 1)})).is_err()
        );
        assert!(AppResource::from_read(&json!({"contents": []})).is_err());
    }

    #[test]
    fn a_page_that_declares_nothing_loads_nothing() {
        let header = AppCsp::default().header("http://127.0.0.1:1");
        for part in [
            "default-src 'none'",
            "connect-src 'none'",
            "frame-src 'none'",
            "object-src 'none'",
            "form-action 'none'",
            "base-uri 'self'",
            "frame-ancestors http://127.0.0.1:1",
        ] {
            assert!(header.split("; ").any(|p| p == part), "{part}: {header}");
        }
        assert!(!header.contains("http://127.0.0.1:1 "));
    }

    #[test]
    fn a_source_cannot_add_a_directive_or_open_every_host() {
        let csp = AppCsp::from_meta(Some(&json!({
            "connectDomains": [
                "https://ok.example.com", "https://*.example.com:443", "wss://ws.example.com/a/b",
                "http://localhost:3000", "*", "https:", "https://*", "https://a.com; script-src *",
                "https://a.com https://b.com", "https://a.com,b", "javascript://x", "data:",
                "https://a.com/'x'", "https://", "https://a..com", "https://a.com:x", 7
            ],
            "resourceDomains": ["https://cdn.example.com", "wss://no.example.com"],
        })));
        assert_eq!(
            csp.connect,
            [
                "https://ok.example.com",
                "https://*.example.com:443",
                "wss://ws.example.com/a/b",
                "http://localhost:3000"
            ]
        );
        assert_eq!(csp.resource, ["https://cdn.example.com"]);
        let header = csp.header("http://127.0.0.1:1");
        assert!(
            header.contains("script-src 'self' 'unsafe-inline' https://cdn.example.com;"),
            "{header}"
        );
    }
}
