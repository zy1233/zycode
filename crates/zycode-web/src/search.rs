//! `web_search` (`pi_web_access/web_search.py` and `providers/`): search the web with Brave,
//! Tavily, SearXNG or Ateve.
//!
//! The provider and its key come from the environment (`BRAVE_API_KEY`, `TAVILY_API_KEY`,
//! `SEARXNG_URL`, `ATEVE_API_KEY`, in that order when the model names none). As in `pi-python`, the request
//! follows the proxy of the environment, follows no redirect, and waits up to 30 seconds for
//! each step.

use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use url::Url;
use zycode_core::tool::UpdateSink;
use zycode_core::{AgentTool, ToolAnnotations, ToolResult};
use zycode_llm::http::{ca_from_env, error_chain};
use zycode_safety::pydantic::{DefaultValue, Field, Kind, Model};

use crate::body::read_capped;
use crate::net::{NetError, USER_AGENT, Vars, process_vars, proxy_for_vars};

pub const NAME: &str = "web_search";
pub const PROMPT_SNIPPET: &str = "Search the web for real-time information";
pub const PROMPT_GUIDELINES: [&str; 2] = [
    "Use web_search when the user asks about current events, recent news, or information that may not be in your training data.",
    "Prefer web_search over guessing when you are unsure about facts.",
];

pub const BRAVE_URL: &str = "https://api.search.brave.com/res/v1/web/search";
pub const TAVILY_URL: &str = "https://api.tavily.com/search";
pub const ATEVE_URL: &str = "https://api.ateve.ai/v1/search";
const ATEVE_USER_AGENT: &str = "ateve-zycode/0.1.0";
const ATEVE_MAX_QUERY_CHARS: usize = 2000;
const ATEVE_MAX_RESULTS_CAP: usize = 100;

/// The answer of `web_search`, and of `/web_search`, when no provider is set up.
pub const NO_PROVIDER: &str = "No search provider configured. Set one of these environment variables:\n  BRAVE_API_KEY   — Brave Search API key\n  TAVILY_API_KEY  — Tavily Search API key\n  SEARXNG_URL     — SearXNG instance URL (e.g. http://localhost:8080)\n  ATEVE_API_KEY   — Ateve Search API key";

/// Where the providers are. Tests point them at a local server.
#[derive(Debug, Clone)]
pub struct Endpoints {
    pub brave: String,
    pub tavily: String,
    pub ateve: String,
}

impl Default for Endpoints {
    fn default() -> Self {
        Self {
            brave: BRAVE_URL.into(),
            tavily: TAVILY_URL.into(),
            ateve: ATEVE_URL.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    Brave,
    Tavily,
    Searxng,
    Ateve,
}

impl Provider {
    pub fn name(self) -> &'static str {
        match self {
            Provider::Brave => "brave",
            Provider::Tavily => "tavily",
            Provider::Searxng => "searxng",
            Provider::Ateve => "ateve",
        }
    }

    fn variable(self) -> &'static str {
        match self {
            Provider::Brave => "BRAVE_API_KEY",
            Provider::Tavily => "TAVILY_API_KEY",
            Provider::Searxng => "SEARXNG_URL",
            Provider::Ateve => "ATEVE_API_KEY",
        }
    }

    fn named(name: &str) -> Option<Self> {
        [
            Provider::Brave,
            Provider::Tavily,
            Provider::Searxng,
            Provider::Ateve,
        ]
        .into_iter()
        .find(|p| p.name() == name)
    }
}

/// The value of an environment variable, as `os.environ.get` reads it (without regard to case
/// on Windows).
fn var(vars: &[(String, String)], name: &str) -> Option<String> {
    vars.iter()
        .find(|(k, _)| {
            if cfg!(windows) {
                k.eq_ignore_ascii_case(name)
            } else {
                k == name
            }
        })
        .map(|(_, v)| v.clone())
}

/// `_detect_provider`: the first provider whose variable is set and not empty.
pub fn detect_provider(vars: &[(String, String)]) -> Option<(Provider, String)> {
    [
        Provider::Brave,
        Provider::Tavily,
        Provider::Searxng,
        Provider::Ateve,
    ]
    .into_iter()
    .find_map(|p| {
        var(vars, p.variable())
            .map(|v| {
                if p == Provider::Ateve {
                    v.trim().to_string()
                } else {
                    v
                }
            })
            .filter(|v| !v.is_empty())
            .map(|v| (p, v))
    })
}

/// Whether a search provider is set up. Without one, each call of `web_search` can only answer
/// [`NO_PROVIDER`], so a session that opens then does not offer the tool to the model.
pub fn configured() -> bool {
    detect_provider(&process_vars()()).is_some()
}

/// One result, its fields as the provider gave them.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchResult {
    pub title: Value,
    pub url: Value,
    pub snippet: Value,
}

/// The name of the Python type that `json.loads` makes of `value`.
fn py_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(n) if n.is_f64() => "float",
        Value::Number(_) => "int",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

/// Python truthiness.
fn py_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// `str(value)` for what JSON holds. Strings, `None`, booleans and whole numbers read as in
/// Python; other numbers, lists and objects are written as JSON.
fn py_str(value: &Value) -> String {
    match value {
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// `value.get(key, default)` on what must be a `dict`.
fn get<'a>(value: &'a Value, key: &str) -> Result<Option<&'a Value>, String> {
    match value {
        Value::Object(map) => Ok(map.get(key)),
        other => Err(format!(
            "'{}' object has no attribute 'get'",
            py_type(other)
        )),
    }
}

/// `(items or [])[:max_results]`, each item read with `title`, `url` and `snippet_key`.
fn results(
    items: Option<&Value>,
    max_results: usize,
    snippet_key: &str,
) -> Result<Vec<SearchResult>, String> {
    let items = match items {
        Some(items) if py_truthy(items) => items,
        _ => return Ok(Vec::new()),
    };
    let Value::Array(items) = items else {
        return Err(format!("'{}' object is not subscriptable", py_type(items)));
    };
    let empty = Value::String(String::new());
    items
        .iter()
        .take(max_results)
        .map(|item| {
            Ok(SearchResult {
                title: get(item, "title")?.unwrap_or(&empty).clone(),
                url: get(item, "url")?.unwrap_or(&empty).clone(),
                snippet: get(item, snippet_key)?.unwrap_or(&empty).clone(),
            })
        })
        .collect()
}

/// Brave: `data["web"]["results"]`, the snippet in `description`.
pub fn brave_results(data: &Value, max_results: usize) -> Result<Vec<SearchResult>, String> {
    let empty = json!({});
    let web = get(data, "web")?.unwrap_or(&empty);
    results(get(web, "results")?, max_results, "description")
}

/// Tavily and SearXNG: `data["results"]`, the snippet in `content`.
pub fn content_results(data: &Value, max_results: usize) -> Result<Vec<SearchResult>, String> {
    results(get(data, "results")?, max_results, "content")
}

fn ateve_safe_url(value: &str) -> bool {
    if value
        .chars()
        .any(|c| c.is_whitespace() || (c as u32) < 32 || c == '\\')
    {
        return false;
    }
    let Ok(parsed) = Url::parse(value) else {
        return false;
    };
    matches!(parsed.scheme(), "http" | "https")
        && parsed.host_str().is_some()
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.port() != Some(0)
}

/// Ateve: `data["results"]`, filtering unsafe URLs and redacting `api_key`.
pub fn ateve_results(
    data: &Value,
    max_results: usize,
    api_key: &str,
) -> Result<Vec<SearchResult>, String> {
    let Value::Object(map) = data else {
        return Err("Invalid Ateve search response".into());
    };
    if map.get("error").is_some_and(py_truthy) {
        return Err("Invalid Ateve search response".into());
    }
    let Some(Value::Array(hits)) = map.get("results") else {
        return Err("Invalid Ateve search response".into());
    };
    let limit = max_results.clamp(1, ATEVE_MAX_RESULTS_CAP);
    let mut out = Vec::new();
    for hit in hits {
        let Value::Object(obj) = hit else {
            continue;
        };
        let Some(Value::String(url)) = obj.get("url") else {
            continue;
        };
        if !ateve_safe_url(url) || (!api_key.is_empty() && url.contains(api_key)) {
            continue;
        }
        let raw_title = match obj.get("title") {
            Some(v) if py_truthy(v) => py_str(v),
            _ => url.clone(),
        };
        let raw_snippet = match obj.get("snippet") {
            Some(v) if py_truthy(v) => py_str(v),
            _ => String::new(),
        };
        let redact = |s: String| {
            if api_key.is_empty() {
                s
            } else {
                s.replace(api_key, "[redacted]")
            }
        };
        out.push(SearchResult {
            title: Value::String(redact(raw_title)),
            url: Value::String(url.clone()),
            snippet: Value::String(redact(raw_snippet)),
        });
        if out.len() >= limit {
            break;
        }
    }
    Ok(out)
}

/// The text the model sees.
pub fn format_results(query: &str, results: &[SearchResult]) -> String {
    let mut lines = vec![format!("Search results for: {query}\n")];
    for (i, r) in results.iter().enumerate() {
        lines.push(format!("{}. {}", i + 1, py_str(&r.title)));
        lines.push(format!("   {}", py_str(&r.url)));
        if py_truthy(&r.snippet) {
            lines.push(format!("   {}", py_str(&r.snippet)));
        }
        lines.push(String::new());
    }
    lines.join("\n")
}

/// The results as a `table` block (X15): the title and the site of each, as `pi-python`.
pub fn results_table(results: &[SearchResult]) -> Value {
    use zycode_tools::blocks::{BLOCK_MAX_ROWS, block_cell, site_of};
    let rows: Vec<Value> = results
        .iter()
        .take(BLOCK_MAX_ROWS)
        .map(|r| {
            json!([
                block_cell(&py_str(&r.title)),
                block_cell(&site_of(&py_str(&r.url)))
            ])
        })
        .collect();
    let mut table = json!({
        "kind": "table",
        "title": "Search results",
        "columns": [{"name": "Title"}, {"name": "Site"}],
        "rows": rows,
    });
    let more = results.len().saturating_sub(BLOCK_MAX_ROWS);
    if more > 0 {
        table["more"] = json!(more);
    }
    table
}

/// httpx `Response.raise_for_status`: the text of the error for an answer that is not 2xx.
pub fn status_error(status: u16, url: &str, location: Option<&str>) -> String {
    let kind = match status / 100 {
        1 => "Informational response",
        3 => "Redirect response",
        4 => "Client error",
        5 => "Server error",
        _ => "Invalid status code",
    };
    let reason = reqwest::StatusCode::from_u16(status)
        .ok()
        .and_then(|s| s.canonical_reason())
        .unwrap_or("");
    let mut message = format!("{kind} '{status} {reason}' for url '{url}'\n");
    if let Some(location) = location {
        message.push_str(&format!("Redirect location: '{location}'\n"));
    }
    message.push_str(&format!(
        "For more information check: https://developer.mozilla.org/en-US/docs/Web/HTTP/Status/{status}"
    ));
    message
}

/// The `web_search` tool.
pub struct WebSearchTool {
    vars: Vars,
    endpoints: Endpoints,
    step: Duration,
}

impl WebSearchTool {
    pub fn new() -> Self {
        Self::with(process_vars(), Endpoints::default())
    }

    pub fn with(vars: Vars, endpoints: Endpoints) -> Self {
        Self {
            vars,
            endpoints,
            step: Duration::from_secs(30),
        }
    }

    /// `httpx.AsyncClient(timeout=30)`: the proxy of the environment, the roots of
    /// `SSL_CERT_FILE` / `SSL_CERT_DIR`, no redirects.
    fn client(&self, vars: &[(String, String)]) -> Result<reqwest::Client, String> {
        let owned = vars.to_vec();
        let proxy = reqwest::Proxy::custom(move |url| {
            let host = url
                .host_str()?
                .trim_start_matches('[')
                .trim_end_matches(']');
            proxy_for_vars(&owned, url.scheme(), host).and_then(|p| Url::parse(&p).ok())
        });
        let mut builder = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(self.step)
            .read_timeout(self.step)
            .no_proxy()
            .proxy(proxy);
        if let Some(certs) = ca_from_env(|name| var(vars, name)) {
            builder = builder.tls_built_in_root_certs(false);
            for cert in certs {
                builder = builder.add_root_certificate(cert);
            }
        }
        builder.build().map_err(|e| error_chain(&e))
    }

    /// Send, check the status, read the body as JSON.
    async fn json(request: reqwest::RequestBuilder) -> Result<Value, String> {
        let response = request.send().await.map_err(|e| error_chain(&e))?;
        let status = response.status().as_u16();
        let header = |name: &str| {
            response
                .headers()
                .get(name)
                .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned())
        };
        if !(200..300).contains(&status) {
            let location = matches!(status, 301 | 302 | 303 | 307 | 308)
                .then(|| header("location"))
                .flatten();
            return Err(status_error(
                status,
                response.url().as_str(),
                location.as_deref(),
            ));
        }
        let encoding = header("content-encoding");
        let stream =
            futures::StreamExt::boxed(futures::StreamExt::map(response.bytes_stream(), |chunk| {
                chunk.map_err(|e| NetError::Failed(error_chain(&e)))
            }));
        let (body, _) = read_capped(stream, encoding.as_deref(), usize::MAX)
            .await
            .map_err(|e| match e {
                NetError::Connect { message, .. }
                | NetError::Timeout(message)
                | NetError::Failed(message) => message,
            })?;
        serde_json::from_slice(&body).map_err(|e| e.to_string())
    }

    async fn search(
        &self,
        vars: &[(String, String)],
        provider: Provider,
        credential: &str,
        query: &str,
        max_results: usize,
    ) -> Result<Vec<SearchResult>, String> {
        let client = self.client(vars)?;
        let count = max_results.min(20);
        match provider {
            Provider::Brave => {
                let request = client
                    .get(&self.endpoints.brave)
                    .query(&[("q", query), ("count", &count.to_string())])
                    .header("Accept", "application/json")
                    .header("Accept-Encoding", "gzip")
                    .header("X-Subscription-Token", credential)
                    .header("User-Agent", USER_AGENT);
                brave_results(&Self::json(request).await?, max_results)
            }
            Provider::Tavily => {
                let request = client
                    .post(&self.endpoints.tavily)
                    .json(&json!({
                        "api_key": credential,
                        "query": query,
                        "max_results": count,
                        "include_answer": false,
                    }))
                    .header("User-Agent", USER_AGENT);
                content_results(&Self::json(request).await?, max_results)
            }
            Provider::Searxng => {
                let base = format!("{}/search", credential.trim_end_matches('/'));
                let url = Url::parse(&base)
                    .ok()
                    .filter(|u| matches!(u.scheme(), "http" | "https"))
                    .ok_or("Request URL is missing an 'http://' or 'https://' protocol.")?;
                let request = client
                    .get(url)
                    .query(&[("q", query), ("format", "json"), ("pageno", "1")])
                    .header("User-Agent", USER_AGENT);
                content_results(&Self::json(request).await?, max_results)
            }
            Provider::Ateve => {
                let normalized: String = query.trim().chars().take(ATEVE_MAX_QUERY_CHARS).collect();
                if normalized.is_empty() {
                    return Ok(Vec::new());
                }
                let limit = max_results.clamp(1, ATEVE_MAX_RESULTS_CAP);
                let key = credential.trim();
                let request = client
                    .post(&self.endpoints.ateve)
                    .header("Authorization", format!("Bearer {key}"))
                    .header("User-Agent", ATEVE_USER_AGENT)
                    .json(&json!({
                        "query": normalized,
                        "max_results": limit,
                    }));
                let response = request
                    .send()
                    .await
                    .map_err(|_| "Ateve search failed".to_string())?;
                let status = response.status().as_u16();
                if !(200..300).contains(&status) {
                    return Err(format!("Ateve search failed (HTTP {status})"));
                }
                let encoding = response
                    .headers()
                    .get("content-encoding")
                    .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned());
                let stream = futures::StreamExt::boxed(futures::StreamExt::map(
                    response.bytes_stream(),
                    |chunk| chunk.map_err(|e| NetError::Failed(error_chain(&e))),
                ));
                let (body, _) = read_capped(stream, encoding.as_deref(), usize::MAX)
                    .await
                    .map_err(|_| "Ateve search failed".to_string())?;
                let data: Value = serde_json::from_slice(&body)
                    .map_err(|_| "Invalid Ateve search response".to_string())?;
                ateve_results(&data, limit, key)
            }
        }
    }
}

impl Default for WebSearchTool {
    fn default() -> Self {
        Self::new()
    }
}

fn text(message: impl Into<String>) -> ToolResult {
    ToolResult::text(message.into())
}

/// `WebSearchParams` of `pi_web_access/web_search.py`.
static PARAMS: Model = Model {
    name: "WebSearchParams",
    fields: &[
        Field::required("query", Kind::Str),
        Field::optional("provider", Kind::Str),
        Field::with_default("max_results", Kind::Int, DefaultValue::Int(5)).range(1, 20),
    ],
};

#[async_trait]
impl AgentTool for WebSearchTool {
    fn name(&self) -> &str {
        NAME
    }

    fn label(&self) -> &str {
        "Web Search"
    }

    fn description(&self) -> &str {
        "Search the web for real-time information using Brave, Tavily, SearXNG, or Ateve"
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "query": {"type": "string", "description": "The search query"},
                "provider": {
                    "type": ["string", "null"],
                    "description": "Search provider: 'brave', 'tavily', 'searxng', or 'ateve'. Auto-detected if omitted.",
                },
                "max_results": {
                    "type": "integer",
                    "description": "Maximum number of results to return",
                    "default": 5,
                    "minimum": 1,
                    "maximum": 20,
                },
            },
            "required": ["query"],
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
        // The arguments are those of `WebSearchParams`: `validate_arguments` has checked them.
        let query = args
            .get("query")
            .and_then(Value::as_str)
            .ok_or("query: field required")?
            .to_string();
        let max_results = args
            .get("max_results")
            .and_then(Value::as_u64)
            .map_or(5, |n| n as usize);
        let vars = (self.vars)();
        let named = args
            .get("provider")
            .and_then(Value::as_str)
            .filter(|p| !p.is_empty());
        let (provider, credential) = match named {
            Some(name) => {
                let Some(provider) = Provider::named(name) else {
                    return Ok(text(format!("Unknown provider: {name}")));
                };
                let raw = var(&vars, provider.variable()).unwrap_or_default();
                let cred = if provider == Provider::Ateve {
                    raw.trim().to_string()
                } else {
                    raw
                };
                if provider == Provider::Ateve && cred.is_empty() {
                    return Ok(text("Set ATEVE_API_KEY to use Ateve search."));
                }
                (Some(provider), cred)
            }
            None => match detect_provider(&vars) {
                Some((provider, credential)) => (Some(provider), credential),
                None => (None, String::new()),
            },
        };
        let Some(provider) = provider.filter(|_| !credential.is_empty()) else {
            return Ok(text(NO_PROVIDER));
        };
        Ok(
            match self
                .search(&vars, provider, &credential, &query, max_results)
                .await
            {
                Ok(results) if results.is_empty() => text(format!("No results found for: {query}")),
                Ok(results) => text(format_results(&query, &results)).with_details(json!({
                    "provider": provider.name(),
                    "resultCount": results.len(),
                    "blocks": [results_table(&results)],
                })),
                Err(e) if provider == Provider::Ateve => text(e),
                Err(e) => text(format!("Search failed ({}): {e}", provider.name())),
            },
        )
    }
}

#[cfg(test)]
mod tests;
