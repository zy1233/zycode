//! `fetch_url` (`pi_web_access/fetch_url.py`): fetch and read the contents of a URL.
//!
//! The URL is chosen by the model, which may have read it on a page somebody else wrote. So the
//! tool must not become a way to make this machine send requests for a stranger:
//!
//! * It reaches only the public internet. A URL that names a loopback, private, link-local,
//!   carrier-grade-NAT, multicast or reserved address is refused, however the address is
//!   spelled, and so is a name that resolves to one, or a redirect that leads to one. Names that
//!   are local by convention are refused without a lookup.
//! * Without a proxy, the address that was checked is the one connected to: the name is
//!   resolved once, and the request goes to that address with the name in `Host` and in the TLS
//!   server name.
//! * Through a proxy (`HTTP(S)_PROXY`, `ALL_PROXY`), the proxy resolves names itself, so only
//!   what can be judged without a lookup is refused: literal addresses and local names.
//! * What is read is bounded: at most 5 MiB of body, 5 redirects and 30 seconds for everything.
//!   HTML is turned into text by a scanner that is linear in its input, off the async threads.
//!
//! As in `pi-python`, redirects are followed by hand, and the tool does not react to the turn's
//! abort signal: the time limit is what stops it.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use url::Url;
use zycode_core::tool::UpdateSink;
use zycode_core::{AgentTool, ToolAnnotations, ToolResult};
use zycode_safety::pydantic::{DefaultValue, Field, Kind, Model};
use zycode_tools::truncate::{
    DEFAULT_MAX_BYTES, DEFAULT_MAX_LINES, TruncatedBy, format_size, truncate_head,
};

use crate::address::{CheckedHost, check_host, is_public};
use crate::body::read_capped;
use crate::net::{Net, NetError, Reply, Route, SystemNet, host_text};

pub const NAME: &str = "fetch_url";
pub const PROMPT_SNIPPET: &str = "Fetch and read the contents of a URL";
pub const PROMPT_GUIDELINES: [&str; 1] =
    ["Use fetch_url to read the full content of a web page when you have a specific URL."];
/// The second guideline, only in a session that has `web_search`.
pub const WITH_SEARCH_GUIDELINE: &str =
    "Combine with web_search: search first, then fetch relevant URLs for details.";

/// The bounds of one call (`MAX_BODY_BYTES`, `MAX_REDIRECTS`, `TOTAL_TIMEOUT_S`).
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub max_body_bytes: usize,
    pub max_redirects: usize,
    pub total: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_body_bytes: 5 * 1024 * 1024,
            max_redirects: 5,
            total: Duration::from_secs(30),
        }
    }
}

/// Why a call ended without content.
#[derive(Debug)]
enum Stop {
    /// The URL is not one this tool fetches; the text says why (it reaches the model).
    Refused(String),
    Timeout,
    /// The fetch could not be completed; the text says why (it reaches the model).
    Failed(String),
}

impl From<NetError> for Stop {
    fn from(error: NetError) -> Self {
        match error {
            NetError::Connect { timeout: true, .. } | NetError::Timeout(_) => Stop::Timeout,
            NetError::Connect { message, .. } | NetError::Failed(message) => Stop::Failed(message),
        }
    }
}

fn refused(why: &str) -> Stop {
    Stop::Refused(why.to_string())
}

/// httpx refuses a URL with an ASCII control character in it (the URL standard drops tabs and
/// newlines and reads on). Its words for that, as Python writes them.
fn control_error(text: &str) -> Option<String> {
    let (index, c) = text
        .chars()
        .enumerate()
        .find(|(_, c)| c.is_ascii_control())?;
    let shown = match c {
        '\t' => "\\t".to_string(),
        '\n' => "\\n".to_string(),
        '\r' => "\\r".to_string(),
        c => format!("\\x{:02x}", c as u32),
    };
    Some(format!(
        "Invalid non-printable ASCII character in URL, '{shown}' at position {index}."
    ))
}

/// The scheme as `urlsplit` and httpx read it (a letter, then letters, digits, `+`, `-` and
/// `.`, before the first `:`), and what follows the `:`.
fn split_scheme(text: &str) -> (Option<&str>, &str) {
    if let Some(colon) = text.find(':') {
        let scheme = &text[..colon];
        let mut chars = scheme.chars();
        if chars.next().is_some_and(|c| c.is_ascii_alphabetic())
            && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        {
            return (Some(scheme), &text[colon + 1..]);
        }
    }
    (None, text)
}

fn is_web(scheme: &str) -> bool {
    scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
}

/// The authority after `//`, cut where httpx cuts it (at `/`, `?` or `#`); `None` without `//`.
fn authority_of(rest: &str) -> Option<&str> {
    let after = rest.strip_prefix("//")?;
    Some(&after[..after.find(['/', '?', '#']).unwrap_or(after.len())])
}

/// Characters that httpx keeps as they are in a host; it percent-encodes the other ASCII ones.
const HOST_SAFE: &[u8] = b"-._~!$&'()*+,;=\"`{}|";

/// The authority as httpx reads it, where the URL standard reads it differently. For httpx the
/// user information runs to the last `@`, a host can be empty, and `%` (written, or from what
/// it encodes) and `\` stay in the host; the URL standard decodes the one and ends the host at
/// the other. So without this, `http://%31%32%37.0.0.1/` and `http://a.example\@b.example/`
/// would be refused for other reasons than in `pi-python`, or not at all.
fn check_authority(authority: Option<&str>) -> Result<&str, Stop> {
    let no_host = || refused("the URL has no host");
    let authority = authority.ok_or_else(no_host)?;
    let (userinfo, host_port) = match authority.rfind('@') {
        Some(i) => (&authority[..i], &authority[i + 1..]),
        None => ("", authority),
    };
    let bracketed = host_port.starts_with('[');
    let host = if bracketed {
        host_port
    } else {
        &host_port[..host_port.find(':').unwrap_or(host_port.len())]
    };
    if host.is_empty() {
        return Err(no_host());
    }
    if !userinfo.is_empty() {
        return Err(refused("URLs with credentials in them are not fetched"));
    }
    let invalid = |b: u8| {
        b == b'%'
            || (!bracketed && b.is_ascii() && !b.is_ascii_alphanumeric() && !HOST_SAFE.contains(&b))
    };
    if host.bytes().any(invalid) || host.contains('\\') {
        return Err(refused("the host name is not valid"));
    }
    Ok(host)
}

/// The host of `authority` as httpx reads it, when httpx cannot read it: four runs of digits
/// that are not an IPv4 address it accepts (`0177.0.0.1`: no leading zeros, as in
/// `ipaddress`). The URL standard reads such a host as an address.
fn ipv4_style_error(authority: Option<&str>) -> Option<String> {
    static IPV4_STYLE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"^[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+$").unwrap()
    });
    let authority = authority?;
    let host_port = &authority[authority.rfind('@').map_or(0, |i| i + 1)..];
    if host_port.starts_with('[') {
        return None;
    }
    let host = &host_port[..host_port.find(':').unwrap_or(host_port.len())];
    let strict = |part: &str| {
        (1..=3).contains(&part.len())
            && part.bytes().all(|b| b.is_ascii_digit())
            && (part == "0" || !part.starts_with('0'))
            && part.parse::<u16>().is_ok_and(|n| n <= 255)
    };
    let parts: Vec<&str> = host.split('.').collect();
    (IPV4_STYLE.is_match(host) && !(parts.len() == 4 && parts.iter().all(|p| strict(p))))
        .then(|| format!("Invalid IPv4 address: '{host}'"))
}

/// httpx encodes an international name with IDNA 2008, which has no mapping: a name of
/// full-width digits (`１２７.０.０.１`) is not valid. The URL standard maps it, to an address.
fn idna_error(raw_host: &str, url: &Url) -> Option<String> {
    (!raw_host.is_ascii() && matches!(url.host(), Some(url::Host::Ipv4(_) | url::Host::Ipv6(_))))
        .then(|| format!("Invalid IDNA hostname: '{raw_host}'"))
}

/// What is left of the URL standard's own reading once the authority passed: a `\` or a space
/// stays in the path, as for httpx, and does not start a new host.
fn as_httpx_reads(text: &str) -> String {
    text.replace('\\', "%5C").replace(' ', "%20")
}

fn check_url(url: &Url) -> Result<(), Stop> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err(refused("only http and https URLs are fetched"));
    }
    if url.host_str().is_none_or(str::is_empty) {
        return Err(refused("the URL has no host"));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(refused("URLs with credentials in them are not fetched"));
    }
    Ok(())
}

/// `_parse(text)`: the URL the model gave.
fn parse_url(text: &str) -> Result<Url, Stop> {
    if control_error(text).is_some() {
        return Err(refused("not a valid URL"));
    }
    let (scheme, rest) = split_scheme(text);
    if !scheme.is_some_and(is_web) {
        return Err(refused("only http and https URLs are fetched"));
    }
    let authority = authority_of(rest);
    if ipv4_style_error(authority).is_some() {
        return Err(refused("not a valid URL"));
    }
    let host = check_authority(authority)?;
    let url = Url::parse(&as_httpx_reads(text)).map_err(|_| refused("not a valid URL"))?;
    if idna_error(host, &url).is_some() {
        return Err(refused("not a valid URL"));
    }
    check_url(&url)?;
    Ok(url)
}

/// `_parse(location, base=url)`: where a redirect leads, read against the name (not the
/// address that was connected to).
///
/// httpx reads the location first, on its own: one it cannot read is a failure ("Invalid URL
/// in location header"), not a refusal, and so is one with a scheme, no host and a path that
/// does not start with `/` (`http:x`). Then, as in `urljoin`, a location with another scheme
/// stands on its own; one with a host replaces the host; and the rest are relative (`///x`
/// included), resolved as `urljoin` resolves them.
fn parse_location(text: &str, base: &Url) -> Result<Url, Stop> {
    let unreadable = |why: String| Stop::Failed(format!("Invalid URL in location header: {why}."));
    if let Some(why) = control_error(text) {
        return Err(unreadable(why));
    }
    let (scheme, rest) = split_scheme(text);
    let authority = authority_of(rest);
    if let Some(why) = ipv4_style_error(authority) {
        return Err(unreadable(why));
    }
    if scheme.is_some() && authority.is_none() {
        let path = &rest[..rest.find(['?', '#']).unwrap_or(rest.len())];
        if !path.is_empty() && !path.starts_with('/') {
            // httpx gives such a location the host of the request, which this path cannot
            // follow; it says so outside its "Invalid URL" wrapping.
            return Err(Stop::Failed(
                "For absolute URLs, path must be empty or begin with '/'".into(),
            ));
        }
    }
    let other_scheme = scheme.is_some_and(|s| !s.eq_ignore_ascii_case(base.scheme()));
    if other_scheme && !scheme.is_some_and(is_web) {
        return Err(refused("only http and https URLs are fetched"));
    }
    let url = match authority {
        // `urljoin` keeps the base's host when the location names none, or an empty one.
        None if !other_scheme => urljoin_relative(base, &as_httpx_reads(rest)),
        Some("") if !other_scheme => urljoin_relative(base, &as_httpx_reads(&rest[2..])),
        _ => {
            let host = check_authority(authority)?;
            let url = base
                .join(&as_httpx_reads(text))
                .map_err(|e| unreadable(e.to_string()))?;
            if let Some(why) = idna_error(host, &url) {
                return Err(unreadable(why));
            }
            Ok(url)
        }
    }
    .map_err(|e| unreadable(e.to_string()))?;
    check_url(&url)?;
    Ok(url)
}

/// `urljoin` for a reference that keeps the scheme and host of `base`: Python's own path
/// resolution, which drops the empty segments of a relative path (`a//b` is `a/b`), and keeps
/// the base's query when the reference has neither path nor query.
fn urljoin_relative(base: &Url, reference: &str) -> Result<Url, url::ParseError> {
    let (rest, fragment) = match reference.split_once('#') {
        Some((rest, fragment)) => (rest, Some(fragment)),
        None => (reference, None),
    };
    let (path, query) = match rest.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (rest, None),
    };
    let mut url = base.clone();
    url.set_fragment(fragment.filter(|f| !f.is_empty()));
    let query = query.filter(|q| !q.is_empty());
    if path.is_empty() {
        if query.is_some() {
            url.set_query(query);
        }
        return Ok(url);
    }
    let segments: Vec<&str> = if path.starts_with('/') {
        path.split('/').collect()
    } else {
        let mut base_parts: Vec<&str> = base.path().split('/').collect();
        if base_parts.last() != Some(&"") {
            base_parts.pop();
        }
        let all: Vec<&str> = base_parts.into_iter().chain(path.split('/')).collect();
        let last = all.len() - 1;
        all.iter()
            .enumerate()
            .filter(|&(i, s)| i == 0 || i == last || !s.is_empty())
            .map(|(_, s)| *s)
            .collect()
    };
    let mut resolved: Vec<&str> = Vec::new();
    for segment in &segments {
        match *segment {
            ".." => {
                resolved.pop();
            }
            "." => {}
            other => resolved.push(other),
        }
    }
    if matches!(segments.last(), Some(&".") | Some(&"..")) {
        resolved.push("");
    }
    let joined = resolved.join("/");
    url.set_path(if joined.is_empty() { "/" } else { &joined });
    url.set_query(query);
    Ok(url)
}

/// httpx `Response.has_redirect_location`.
fn redirect_location(reply: &Reply) -> Option<&str> {
    matches!(reply.status, 301 | 302 | 303 | 307 | 308)
        .then_some(reply.location.as_deref())
        .flatten()
}

/// The `charset` parameter of a `Content-Type` value, lowercase, without quotes.
pub fn charset_of(content_type: &str) -> Option<String> {
    content_type.split(';').skip(1).find_map(|param| {
        let (key, value) = param.split_once('=')?;
        key.trim().eq_ignore_ascii_case("charset").then(|| {
            value
                .trim()
                .trim_matches('"')
                .trim_matches('\'')
                .to_ascii_lowercase()
        })
    })
}

/// `_decode`: the declared charset, else UTF-8, with a replacement character for what does not
/// decode. A charset that the Encoding Standard does not know is read as UTF-8.
pub fn decode(body: &[u8], charset: Option<&str>) -> String {
    if let Some(encoding) = charset
        .filter(|c| !c.is_empty())
        .and_then(|c| encoding_rs::Encoding::for_label(c.as_bytes()))
    {
        return encoding.decode_without_bom_handling(body).0.into_owned();
    }
    String::from_utf8_lossy(body).into_owned()
}

/// `_limit_output`: what to show of `text` (at most `max_lines` lines and 50KB), and a note on
/// the rest.
pub fn limit_output(text: &str, max_lines: usize) -> (String, Option<String>) {
    let result = truncate_head(text, max_lines, DEFAULT_MAX_BYTES);
    if !result.truncated {
        return (text.to_string(), None);
    }
    if result.first_line_exceeds_limit {
        // One line fills the whole budget (minified JSON, say). Unlike a file there is nothing
        // to point the model at, so show the beginning of it rather than nothing.
        let first_line = text.split('\n').next().unwrap_or("");
        let mut end = DEFAULT_MAX_BYTES.min(text.len());
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        return (
            text[..end].to_string(),
            Some(format!(
                "[The first line is {}; showing its first {}.]",
                format_size(first_line.len()),
                format_size(DEFAULT_MAX_BYTES)
            )),
        );
    }
    let why = if result.truncated_by == Some(TruncatedBy::Lines) {
        format!("Content truncated at {max_lines} lines.")
    } else {
        format!("Content truncated at {}.", format_size(DEFAULT_MAX_BYTES))
    };
    (
        result.content,
        Some(format!(
            "[Showing {} of {} lines. {why}]",
            result.output_lines, result.total_lines
        )),
    )
}

/// `FetchUrlParams` of `pi_web_access/fetch_url.py`.
static PARAMS: Model = Model {
    name: "FetchUrlParams",
    fields: &[
        Field::required("url", Kind::Str),
        Field::with_default("extract_text", Kind::Bool, DefaultValue::Bool(true)),
        Field::optional("max_length", Kind::Int),
    ],
};

/// The arguments of a call.
struct Params {
    url: String,
    extract_text: bool,
    max_lines: usize,
}

/// The arguments are those of `FetchUrlParams`: `validate_arguments` has checked them.
fn params(args: &Value) -> Result<Params, String> {
    let url = args
        .get("url")
        .and_then(Value::as_str)
        .ok_or("url: field required")?
        .to_string();
    let extract_text = args
        .get("extract_text")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    // `max_length or DEFAULT_MAX_LINES`: 0 and nothing mean the default. A count below 0 has
    // no sensible reading; it also means the default (plan §6).
    let max_length = args.get("max_length").and_then(Value::as_i64);
    let max_lines = match max_length {
        Some(n) if n > 0 => n as usize,
        _ => DEFAULT_MAX_LINES,
    };
    Ok(Params {
        url,
        extract_text,
        max_lines,
    })
}

/// The `fetch_url` tool.
pub struct FetchUrlTool {
    net: Arc<dyn Net>,
    limits: Limits,
}

impl FetchUrlTool {
    pub fn new() -> Self {
        Self::with_net(Arc::new(SystemNet::new()), Limits::default())
    }

    pub fn with_net(net: Arc<dyn Net>, limits: Limits) -> Self {
        Self { net, limits }
    }

    /// `_routes`: through the proxy; to the literal address; or to each address of the name,
    /// IPv4 first, once all of them are public.
    async fn routes(&self, url: &Url) -> Result<Vec<Route>, Stop> {
        let host = url.host().ok_or_else(|| refused("the URL has no host"))?;
        let checked = check_host(host).map_err(refused)?;
        if let Some(proxy) = self.net.proxy_for(url.scheme(), &host_text(url)) {
            return Ok(vec![Route {
                proxy: Some(proxy),
                address: None,
                named: false,
            }]);
        }
        let name = match checked {
            CheckedHost::Literal(address) => {
                return Ok(vec![Route {
                    proxy: None,
                    address: Some(address),
                    named: false,
                }]);
            }
            CheckedHost::Name(name) => name,
        };
        let port = url.port_or_known_default().unwrap_or(80);
        let mut addresses: Vec<IpAddr> =
            self.net.resolve(&name, port).await.map_err(Stop::Failed)?;
        if addresses.is_empty() {
            return Err(refused("the name has no address"));
        }
        if !addresses.iter().all(|a| is_public(*a)) {
            // One private address among public ones is enough: a client that is offered the
            // list will use whichever it likes. What the name resolved to stays unsaid.
            return Err(refused(
                "the name resolves to an address that is not on the public internet",
            ));
        }
        addresses.sort_by_key(IpAddr::is_ipv6);
        Ok(addresses
            .into_iter()
            .map(|address| Route {
                proxy: None,
                address: Some(address),
                named: true,
            })
            .collect())
    }

    /// `_get`: the first route that connects answers; a failure after connecting is final.
    async fn get(&self, url: &Url) -> Result<Reply, Stop> {
        let routes = self.routes(url).await?;
        let (last, others) = routes.split_last().expect("at least one route");
        for route in others {
            match self.net.send(url, route).await {
                Ok(reply) => return Ok(reply),
                Err(NetError::Connect { .. }) => continue,
                Err(error) => return Err(error.into()),
            }
        }
        Ok(self.net.send(url, last).await?)
    }

    /// `_fetch`: follow redirects by hand; each hop is checked in full before it is made.
    async fn fetch(&self, text: &str) -> Result<(Reply, Url), Stop> {
        let mut url = parse_url(text)?;
        for _ in 0..=self.limits.max_redirects {
            let reply = self.get(&url).await?;
            let Some(location) = redirect_location(&reply).map(str::to_string) else {
                return Ok((reply, url));
            };
            url = parse_location(&location, &url)?;
        }
        Err(Stop::Failed(format!(
            "too many redirects (more than {})",
            self.limits.max_redirects
        )))
    }

    /// `_read`.
    async fn read(&self, params: &Params) -> Result<ToolResult, Stop> {
        let (reply, final_url) = self.fetch(&params.url).await?;
        let status = reply.status;
        let content_type = reply.content_type.clone();
        let (body, cut) = read_capped(
            reply.body,
            reply.content_encoding.as_deref(),
            self.limits.max_body_bytes,
        )
        .await?;
        if !(200..300).contains(&status) {
            return Ok(ToolResult::text(format!(
                "HTTP {status} fetching {}",
                params.url
            )));
        }
        let raw = decode(&body, charset_of(&content_type).as_deref());
        let text = if params.extract_text && content_type.to_lowercase().contains("html") {
            // Off the async threads: it takes a while on a big page.
            zycode_core::panic_scope::spawn_blocking(move || crate::html::simple_html_to_text(&raw))
                .await
                .map_err(|e| Stop::Failed(e.to_string()))?
        } else {
            raw
        };
        let (shown, note) = limit_output(&text, params.max_lines);
        let mut notes: Vec<String> = note.into_iter().collect();
        if cut {
            notes.push(format!(
                "[The response was cut off after {}.]",
                format_size(self.limits.max_body_bytes)
            ));
        }
        let mut content = shown;
        for note in &notes {
            content.push('\n');
            content.push_str(note);
        }
        Ok(ToolResult::text(content).with_details(json!({
            "url": params.url,
            "finalUrl": final_url.as_str(),
            "statusCode": status,
            "contentType": content_type,
            "truncated": !notes.is_empty(),
        })))
    }
}

impl Default for FetchUrlTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl AgentTool for FetchUrlTool {
    fn name(&self) -> &str {
        NAME
    }

    fn label(&self) -> &str {
        "Fetch URL"
    }

    fn description(&self) -> &str {
        "Fetch and read the contents of a URL. Extracts readable text from HTML pages. Only public http(s) addresses can be fetched."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "url": {
                    "type": "string",
                    "description": "The URL to fetch (http or https, on the public internet)",
                },
                "extract_text": {
                    "type": "boolean",
                    "description": "Extract readable text from HTML (strip tags). Set false for raw content.",
                    "default": true,
                },
                "max_length": {
                    "type": "integer",
                    "description": "Maximum number of lines to return (default: 2000)",
                },
            },
            "required": ["url"],
        })
    }

    fn annotations(&self) -> Option<ToolAnnotations> {
        Some(ToolAnnotations {
            read_only_hint: Some(true),
            open_world_hint: Some(true),
            ..ToolAnnotations::default()
        })
    }

    fn validate_arguments(&self, args: Value) -> Result<Value, String> {
        PARAMS.validate(&args)
    }

    async fn execute(
        &self,
        _tool_call_id: &str,
        args: Value,
        _signal: CancellationToken,
        _on_update: UpdateSink,
    ) -> Result<ToolResult, String> {
        let params = params(&args)?;
        let url = params.url.clone();
        Ok(
            match tokio::time::timeout(self.limits.total, self.read(&params)).await {
                Ok(Ok(result)) => result,
                Ok(Err(Stop::Refused(why))) => {
                    ToolResult::text(format!("Refusing to fetch {url}: {why}"))
                }
                Ok(Err(Stop::Timeout)) | Err(_) => {
                    ToolResult::text(format!("Timed out fetching {url}"))
                }
                Ok(Err(Stop::Failed(why))) => {
                    ToolResult::text(format!("Failed to fetch {url}: {why}"))
                }
            },
        )
    }
}

#[cfg(test)]
mod tests;
