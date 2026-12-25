//! `tests/test_web_access.py` (web_search), ported, with the providers' requests checked
//! against a server on loopback.

use std::sync::{Arc, Mutex};
use zycode_core::sync::LockExt as _;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use zycode_core::messages::ContentBlock;

use super::*;

fn vars(pairs: &[(&str, &str)]) -> Vars {
    let owned: Vec<(String, String)> = pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    Arc::new(move || owned.clone())
}

fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn text_of(result: &ToolResult) -> String {
    match &result.content[0] {
        ContentBlock::Text { text } => text.clone(),
        other => panic!("not text: {other:?}"),
    }
}

/// A call as the agent loop makes it: the arguments checked by the model, then the tool.
async fn search(tool: &WebSearchTool, args: Value) -> Result<ToolResult, String> {
    let args = tool.validate_arguments(args)?;
    tool.execute("tc-1", args, CancellationToken::new(), Arc::new(|_| {}))
        .await
}

/// One request as the server read it.
#[derive(Debug, Clone)]
struct Seen {
    head: String,
    body: Vec<u8>,
}

/// A server on loopback that answers every request with `response` and records it.
async fn serve(response: Vec<u8>) -> (String, Arc<Mutex<Vec<Seen>>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let log = log.clone();
            let response = response.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let end = loop {
                    let n = socket.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break p + 4;
                    }
                };
                let head = String::from_utf8_lossy(&buf[..end]).into_owned();
                let length: usize = head
                    .to_lowercase()
                    .lines()
                    .find_map(|l| {
                        l.strip_prefix("content-length:")
                            .map(|v| v.trim().parse().unwrap())
                    })
                    .unwrap_or(0);
                while buf.len() < end + length {
                    let n = socket.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                log.lock_ignore_poison().push(Seen {
                    head,
                    body: buf[end..].to_vec(),
                });
                let _ = socket.write_all(&response).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    (base, seen)
}

fn json_response(body: &Value) -> Vec<u8> {
    let body = body.to_string();
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

fn gzip_json_response(body: &Value) -> Vec<u8> {
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    std::io::Write::write_all(&mut gz, body.to_string().as_bytes()).unwrap();
    let packed = gz.finish().unwrap();
    let mut response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        packed.len()
    )
    .into_bytes();
    response.extend(packed);
    response
}

fn endpoints(base: &str) -> Endpoints {
    Endpoints {
        brave: format!("{base}/res/v1/web/search"),
        tavily: format!("{base}/search"),
        ateve: format!("{base}/v1/search"),
    }
}

// -- which provider -------------------------------------------------------------------------

#[test]
fn the_provider_is_detected_in_order() {
    let all = pairs(&[
        ("SEARXNG_URL", "http://localhost:8080"),
        ("TAVILY_API_KEY", "tvly-key"),
        ("BRAVE_API_KEY", "test-key"),
    ]);
    assert_eq!(
        detect_provider(&all),
        Some((Provider::Brave, "test-key".to_string()))
    );
    let two = pairs(&[
        ("BRAVE_API_KEY", ""),
        ("TAVILY_API_KEY", "tvly-key"),
        ("SEARXNG_URL", "http://localhost:8080"),
    ]);
    assert_eq!(
        detect_provider(&two),
        Some((Provider::Tavily, "tvly-key".to_string()))
    );
    let one = pairs(&[
        ("SEARXNG_URL", "http://localhost:8080"),
        ("ATEVE_API_KEY", "ateve-key"),
    ]);
    assert_eq!(
        detect_provider(&one),
        Some((Provider::Searxng, "http://localhost:8080".to_string()))
    );
    let ateve_only = pairs(&[("ATEVE_API_KEY", " ateve-key ")]);
    assert_eq!(
        detect_provider(&ateve_only),
        Some((Provider::Ateve, "ateve-key".to_string()))
    );
    assert_eq!(detect_provider(&[]), None);
}

#[tokio::test]
async fn without_a_provider_it_says_how_to_set_one() {
    let tool = WebSearchTool::with(vars(&[]), Endpoints::default());
    let result = search(&tool, json!({"query": "test"})).await.unwrap();
    assert!(text_of(&result).starts_with("No search provider configured."));
    assert!(text_of(&result).contains("SEARXNG_URL     — SearXNG instance URL"));
    assert!(text_of(&result).contains("ATEVE_API_KEY   — Ateve Search API key"));
    // A provider named without its variable is not configured either.
    let result = search(&tool, json!({"query": "test", "provider": "tavily"}))
        .await
        .unwrap();
    assert!(text_of(&result).starts_with("No search provider configured."));
    // Explicit Ateve without ATEVE_API_KEY returns a targeted hint and never falls back.
    let tool_with_brave =
        WebSearchTool::with(vars(&[("BRAVE_API_KEY", "k")]), Endpoints::default());
    let result = search(
        &tool_with_brave,
        json!({"query": "test", "provider": "ateve"}),
    )
    .await
    .unwrap();
    assert_eq!(text_of(&result), "Set ATEVE_API_KEY to use Ateve search.");
}

#[tokio::test]
async fn an_unknown_provider_is_named() {
    let tool = WebSearchTool::with(vars(&[("BRAVE_API_KEY", "x")]), Endpoints::default());
    let result = search(
        &tool,
        json!({"query": "test", "provider": "unknown_provider"}),
    )
    .await
    .unwrap();
    assert_eq!(text_of(&result), "Unknown provider: unknown_provider");
}

#[tokio::test]
async fn max_results_must_be_from_1_to_20() {
    let tool = WebSearchTool::with(vars(&[]), Endpoints::default());
    for (n, words) in [
        (0, "greater than or equal to 1"),
        (21, "less than or equal to 20"),
    ] {
        let error = search(&tool, json!({"query": "q", "max_results": n}))
            .await
            .unwrap_err();
        assert!(error.contains(words), "{error}");
    }
    let error = search(&tool, json!({})).await.unwrap_err();
    assert_eq!(
        error,
        "1 validation error for WebSearchParams\nquery\n  Field required [type=missing, input_value={}, input_type=dict]\n    For further information visit https://errors.pydantic.dev/2.14/v/missing"
    );
}

// -- the providers ---------------------------------------------------------------------------

#[tokio::test]
async fn brave_is_asked_with_its_key_and_its_answer_listed() {
    let answer = json!({"web": {"results": [
        {"title": "Result 1", "url": "https://example.com", "description": "Snippet 1"},
        {"title": "Result 2", "url": "https://example.org", "description": ""},
    ]}});
    let (base, seen) = serve(gzip_json_response(&answer)).await;
    let tool = WebSearchTool::with(vars(&[("BRAVE_API_KEY", "fake-key")]), endpoints(&base));
    let result = search(&tool, json!({"query": "a b&c", "provider": "brave"}))
        .await
        .unwrap();
    assert_eq!(
        text_of(&result),
        "Search results for: a b&c\n\n1. Result 1\n   https://example.com\n   Snippet 1\n\n2. Result 2\n   https://example.org\n"
    );
    assert_eq!(result.details["provider"], "brave");
    assert_eq!(result.details["resultCount"], 2);
    // X15: the results as a table, title and site.
    assert_eq!(
        result.details["blocks"][0]["rows"],
        json!([["Result 1", "example.com"], ["Result 2", "example.org"]])
    );
    let head = seen.lock_ignore_poison()[0].head.to_lowercase();
    assert!(
        head.starts_with("get /res/v1/web/search?q=a+b%26c&count=5 http/1.1\r\n"),
        "{head}"
    );
    assert!(head.contains("x-subscription-token: fake-key\r\n"));
    assert!(head.contains("accept: application/json\r\n"));
    assert!(head.contains("accept-encoding: gzip\r\n"));
}

#[tokio::test]
async fn tavily_is_sent_its_key_in_the_body() {
    let answer = json!({"results": [
        {"title": "T", "url": "https://t.example", "content": "C"},
    ]});
    let (base, seen) = serve(json_response(&answer)).await;
    let tool = WebSearchTool::with(vars(&[("TAVILY_API_KEY", "tvly-key")]), endpoints(&base));
    let result = search(&tool, json!({"query": "q", "max_results": 3}))
        .await
        .unwrap();
    assert_eq!(
        text_of(&result),
        "Search results for: q\n\n1. T\n   https://t.example\n   C\n"
    );
    assert_eq!(result.details["provider"], "tavily");
    assert_eq!(result.details["resultCount"], 1);
    let request = seen.lock_ignore_poison()[0].clone();
    assert!(
        request.head.starts_with("POST /search HTTP/1.1\r\n"),
        "{}",
        request.head
    );
    let body: Value = serde_json::from_slice(&request.body).unwrap();
    assert_eq!(
        body,
        json!({"api_key": "tvly-key", "query": "q", "max_results": 3, "include_answer": false})
    );
}

#[tokio::test]
async fn searxng_is_asked_for_json_on_the_instance_given() {
    let answer = json!({"results": [
        {"title": "S1", "url": "https://s1.example", "content": "one"},
        {"title": "S2", "url": "https://s2.example", "content": "two"},
        {"title": "S3", "url": "https://s3.example", "content": "three"},
    ]});
    let (base, seen) = serve(json_response(&answer)).await;
    let tool = WebSearchTool::with(
        vars(&[("SEARXNG_URL", &format!("{base}/sx/"))]),
        Endpoints::default(),
    );
    let result = search(&tool, json!({"query": "q", "max_results": 2}))
        .await
        .unwrap();
    assert_eq!(result.details["provider"], "searxng");
    assert_eq!(result.details["resultCount"], 2);
    assert!(!text_of(&result).contains("S3"));
    let head = seen.lock_ignore_poison()[0].head.clone();
    assert!(
        head.starts_with("GET /sx/search?q=q&format=json&pageno=1 HTTP/1.1\r\n"),
        "{head}"
    );
}

#[tokio::test]
async fn ateve_is_sent_bearer_token_and_filters_unsafe_urls() {
    let answer = json!({"results": [
        {"title": "Bad", "url": "file:///etc/passwd", "snippet": "nope"},
        {"title": "Creds", "url": "https://user:pass@example.org", "snippet": "nope"},
        {"title": "Guide", "url": "https://example.org/", "snippet": "Example"},
        {"title": "Extra", "url": "https://example.com/", "snippet": "Skipped"},
    ]});
    let (base, seen) = serve(json_response(&answer)).await;
    let tool = WebSearchTool::with(
        vars(&[("ATEVE_API_KEY", "fixture"), ("BRAVE_API_KEY", "other")]),
        endpoints(&base),
    );
    let result = search(
        &tool,
        json!({"query": "docs", "provider": "ateve", "max_results": 1}),
    )
    .await
    .unwrap();
    assert_eq!(
        text_of(&result),
        "Search results for: docs\n\n1. Guide\n   https://example.org/\n   Example\n"
    );
    assert_eq!(result.details["provider"], "ateve");
    assert_eq!(result.details["resultCount"], 1);
    let request = seen.lock_ignore_poison()[0].clone();
    let head_lower = request.head.to_lowercase();
    assert!(
        head_lower.starts_with("post /v1/search http/1.1\r\n"),
        "{head_lower}"
    );
    assert!(
        head_lower.contains("authorization: bearer fixture\r\n"),
        "{head_lower}"
    );
    assert!(
        head_lower.contains("user-agent: ateve-zycode/0.1.0\r\n"),
        "{head_lower}"
    );
    let body: Value = serde_json::from_slice(&request.body).unwrap();
    assert_eq!(body, json!({"query": "docs", "max_results": 1}));
}

#[tokio::test]
async fn ateve_errors_hide_credentials() {
    let (base, _) = serve(
        b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 14\r\nConnection: close\r\n\r\nBearer fixture"
            .to_vec(),
    )
    .await;
    let tool = WebSearchTool::with(vars(&[("ATEVE_API_KEY", "fixture")]), endpoints(&base));
    let result = search(&tool, json!({"query": "docs", "provider": "ateve"}))
        .await
        .unwrap();
    assert_eq!(text_of(&result), "Ateve search failed (HTTP 401)");
    assert!(!text_of(&result).contains("fixture"));

    let (bad_base, _) = serve(
        b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 14\r\nConnection: close\r\n\r\nBearer fixture"
            .to_vec(),
    )
    .await;
    let bad_tool = WebSearchTool::with(vars(&[("ATEVE_API_KEY", "fixture")]), endpoints(&bad_base));
    let bad_result = search(&bad_tool, json!({"query": "docs", "provider": "ateve"}))
        .await
        .unwrap();
    assert_eq!(text_of(&bad_result), "Invalid Ateve search response");
    assert!(!text_of(&bad_result).contains("fixture"));
}

#[tokio::test]
async fn searxng_without_a_scheme_fails_as_httpx_does() {
    let tool = WebSearchTool::with(
        vars(&[("SEARXNG_URL", "localhost:8080")]),
        Endpoints::default(),
    );
    let result = search(&tool, json!({"query": "q"})).await.unwrap();
    assert_eq!(
        text_of(&result),
        "Search failed (searxng): Request URL is missing an 'http://' or 'https://' protocol."
    );
}

#[tokio::test]
async fn no_results_are_said_to_be_none() {
    let (base, _) = serve(json_response(&json!({"web": {}}))).await;
    let tool = WebSearchTool::with(vars(&[("BRAVE_API_KEY", "k")]), endpoints(&base));
    let result = search(&tool, json!({"query": "nothing"})).await.unwrap();
    assert_eq!(text_of(&result), "No results found for: nothing");
    assert_eq!(result.details, Value::Null);
}

#[tokio::test]
async fn an_error_status_is_reported_as_httpx_words_it() {
    let (base, _) = serve(
        b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
    )
    .await;
    let tool = WebSearchTool::with(vars(&[("BRAVE_API_KEY", "k")]), endpoints(&base));
    let result = search(&tool, json!({"query": "a b"})).await.unwrap();
    assert_eq!(
        text_of(&result),
        format!(
            "Search failed (brave): Client error '401 Unauthorized' for url '{base}/res/v1/web/search?q=a+b&count=5'\nFor more information check: https://developer.mozilla.org/en-US/docs/Web/HTTP/Status/401"
        )
    );
}

#[tokio::test]
async fn a_redirect_is_not_followed() {
    let (base, seen) = serve(
        b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:9/x\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            .to_vec(),
    )
    .await;
    let tool = WebSearchTool::with(vars(&[("TAVILY_API_KEY", "k")]), endpoints(&base));
    let result = search(&tool, json!({"query": "q"})).await.unwrap();
    assert_eq!(
        text_of(&result),
        format!(
            "Search failed (tavily): Redirect response '302 Found' for url '{base}/search'\nRedirect location: 'http://127.0.0.1:9/x'\nFor more information check: https://developer.mozilla.org/en-US/docs/Web/HTTP/Status/302"
        )
    );
    assert_eq!(seen.lock_ignore_poison().len(), 1);
}

#[tokio::test]
async fn the_proxy_of_the_environment_is_used() {
    let answer = json!({"results": [{"title": "via proxy", "url": "u", "content": ""}]});
    let (proxy, seen) = serve(json_response(&answer)).await;
    let tool = WebSearchTool::with(
        vars(&[
            ("SEARXNG_URL", "http://searx.example"),
            ("HTTP_PROXY", &proxy),
        ]),
        Endpoints::default(),
    );
    let result = search(&tool, json!({"query": "q"})).await.unwrap();
    assert!(
        text_of(&result).contains("via proxy"),
        "{}",
        text_of(&result)
    );
    let head = seen.lock_ignore_poison()[0].head.clone();
    assert!(
        head.starts_with("GET http://searx.example/search?q=q&format=json&pageno=1 HTTP/1.1\r\n"),
        "{head}"
    );
}

#[tokio::test]
async fn a_host_in_no_proxy_is_reached_directly() {
    let answer = json!({"results": [{"title": "direct", "url": "u", "content": ""}]});
    let (base, seen) = serve(json_response(&answer)).await;
    let tool = WebSearchTool::with(
        vars(&[
            ("SEARXNG_URL", &base),
            ("HTTP_PROXY", "http://127.0.0.1:9"),
            ("NO_PROXY", "127.0.0.1"),
        ]),
        Endpoints::default(),
    );
    let result = search(&tool, json!({"query": "q"})).await.unwrap();
    assert!(text_of(&result).contains("direct"), "{}", text_of(&result));
    assert!(
        seen.lock_ignore_poison()[0]
            .head
            .starts_with("GET /search?")
    );
}

// -- reading the answer ----------------------------------------------------------------------

#[test]
fn fields_are_written_as_python_writes_them() {
    let results = vec![
        SearchResult {
            title: Value::Null,
            url: json!("https://a.example"),
            snippet: json!(0),
        },
        SearchResult {
            title: json!(true),
            url: json!(7),
            snippet: json!("s"),
        },
    ];
    assert_eq!(
        format_results("q", &results),
        "Search results for: q\n\n1. None\n   https://a.example\n\n2. True\n   7\n   s\n"
    );
}

#[test]
fn missing_fields_are_empty() {
    let results = content_results(&json!({"results": [{}]}), 5).unwrap();
    assert_eq!(
        results,
        vec![SearchResult {
            title: json!(""),
            url: json!(""),
            snippet: json!(""),
        }]
    );
    assert_eq!(
        content_results(&json!({"results": null}), 5).unwrap(),
        vec![]
    );
    assert_eq!(brave_results(&json!({}), 5).unwrap(), vec![]);
}

#[test]
fn an_answer_of_the_wrong_shape_is_an_error() {
    assert_eq!(
        content_results(&json!([1]), 5).unwrap_err(),
        "'list' object has no attribute 'get'"
    );
    assert_eq!(
        brave_results(&json!({"web": null}), 5).unwrap_err(),
        "'NoneType' object has no attribute 'get'"
    );
    assert_eq!(
        content_results(&json!({"results": ["x"]}), 5).unwrap_err(),
        "'str' object has no attribute 'get'"
    );
    assert_eq!(
        content_results(&json!({"results": 3}), 5).unwrap_err(),
        "'int' object is not subscriptable"
    );
}

#[test]
fn the_tool_declares_itself_as_pi_python_does() {
    let tool = WebSearchTool::new();
    assert_eq!(tool.name(), "web_search");
    assert_eq!(tool.label(), "Web Search");
    let annotations = tool.annotations().unwrap();
    assert_eq!(annotations.read_only_hint, Some(true));
    assert_eq!(annotations.open_world_hint, Some(true));
    assert_eq!(tool.parameters()["required"], json!(["query"]));
}
