//! The Rust consumer of `tests/conformance/web_access/vectors.json`. It makes the same checks
//! as the Python consumer, `tests/conformance/web_access/test_web_access_conformance.py`: the
//! network is a fake with the DNS table of the vectors (for `fetch_url`) and a server on
//! loopback (for `web_search`).

use std::collections::{BTreeSet, HashMap};
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use bytes::Bytes;
use futures::StreamExt;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;
use url::Url;
use zycode_core::messages::ContentBlock;
use zycode_core::{AgentTool, ToolResult};
use zycode_web::address::{embedded_ipv4, is_public};
use zycode_web::fetch::{FetchUrlTool, Limits};
use zycode_web::html::simple_html_to_text;
use zycode_web::net::{Net, NetError, Reply, Route, Vars};
use zycode_web::search::{Endpoints, WebSearchTool};

const INVALID_LOCATION: &str = "Invalid URL in location header: ";

fn vectors() -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/conformance/web_access/vectors.json");
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
}

fn text_of(result: &ToolResult) -> String {
    match &result.content[0] {
        ContentBlock::Text { text } => text.clone(),
        other => panic!("not text: {other:?}"),
    }
}

#[test]
fn the_vectors_have_no_part_without_a_consumer() {
    let v = vectors();
    let parts: BTreeSet<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        parts,
        BTreeSet::from([
            "version",
            "description",
            "html_to_text",
            "is_public",
            "embedded_ipv4",
            "dns",
            "refusals",
            "redirects",
            "web_search",
        ]),
        "a new part of web_access/vectors.json needs a consumer here"
    );
}

#[test]
fn html_to_text() {
    for case in vectors()["html_to_text"].as_array().unwrap() {
        let html = case["html"].as_str().unwrap();
        assert_eq!(simple_html_to_text(html), case["text"], "{html:?}");
    }
}

#[test]
fn is_public_and_embedded_ipv4() {
    let v = vectors();
    for case in v["is_public"].as_array().unwrap() {
        let address: IpAddr = case["address"].as_str().unwrap().parse().unwrap();
        assert_eq!(Value::Bool(is_public(address)), case["public"], "{address}");
    }
    for case in v["embedded_ipv4"].as_array().unwrap() {
        let address = case["address"].as_str().unwrap().parse().unwrap();
        let found = embedded_ipv4(address).map(|a| a.to_string());
        assert_eq!(json!(found), case["ipv4"], "{address}");
    }
}

/// The DNS table of the vectors, no proxy, and a server that answers each request with what
/// the handler gives.
struct FakeNet {
    dns: HashMap<String, Vec<IpAddr>>,
    sent: Mutex<Vec<Url>>,
    handler: Box<dyn Fn(usize) -> Reply + Send + Sync>,
}

fn fake(handler: impl Fn(usize) -> Reply + Send + Sync + 'static) -> Arc<FakeNet> {
    let dns = vectors()["dns"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(name, addresses)| {
            let addresses = addresses
                .as_array()
                .unwrap()
                .iter()
                .map(|a| a.as_str().unwrap().parse().unwrap())
                .collect();
            (name.clone(), addresses)
        })
        .collect();
    Arc::new(FakeNet {
        dns,
        sent: Mutex::default(),
        handler: Box::new(handler),
    })
}

#[async_trait]
impl Net for FakeNet {
    async fn resolve(&self, host: &str, _port: u16) -> Result<Vec<IpAddr>, String> {
        self.dns
            .get(host)
            .cloned()
            .ok_or_else(|| format!("cannot resolve {host}"))
    }

    fn proxy_for(&self, _scheme: &str, _host: &str) -> Option<String> {
        None
    }

    async fn send(&self, url: &Url, _route: &Route) -> Result<Reply, NetError> {
        let count = {
            let mut sent = self.sent.lock().unwrap();
            sent.push(url.clone());
            sent.len()
        };
        Ok((self.handler)(count))
    }
}

fn reply(status: u16, location: Option<&str>, body: &'static [u8]) -> Reply {
    Reply {
        status,
        content_type: "text/plain".into(),
        location: location.map(str::to_string),
        content_encoding: None,
        body: futures::stream::iter([Ok(Bytes::from_static(body))]).boxed(),
    }
}

async fn fetch(net: &Arc<FakeNet>, url: &str) -> ToolResult {
    FetchUrlTool::with_net(net.clone(), Limits::default())
        .execute(
            "tc",
            json!({"url": url}),
            CancellationToken::new(),
            Arc::new(|_| {}),
        )
        .await
        .unwrap()
}

#[tokio::test]
async fn refusals() {
    for case in vectors()["refusals"].as_array().unwrap() {
        let url = case["url"].as_str().unwrap();
        let net = fake(|_| reply(200, None, b"ok"));
        let result = fetch(&net, url).await;
        assert_eq!(text_of(&result), case["text"], "{url:?}");
        assert!(net.sent.lock().unwrap().is_empty(), "{url:?}");
    }
}

#[tokio::test]
async fn redirects() {
    let v = vectors();
    let base = v["redirects"]["base"].as_str().unwrap();
    for case in v["redirects"]["cases"].as_array().unwrap() {
        let location = case["location"].as_str().unwrap().to_string();
        let net = fake(move |count| {
            if count == 1 {
                reply(302, Some(&location), b"")
            } else {
                reply(200, None, b"ok")
            }
        });
        let result = fetch(&net, base).await;
        let what = &case["location"];
        assert_eq!(
            json!(net.sent.lock().unwrap().len()),
            case["requests"],
            "{what}"
        );
        if let Some(final_url) = case.get("finalUrl") {
            assert_eq!(text_of(&result), "ok", "{what}");
            assert_eq!(&result.details["finalUrl"], final_url, "{what}");
        } else {
            let expected = case["text"].as_str().unwrap();
            if expected.ends_with(INVALID_LOCATION) {
                // What follows is the URL library's own description of the fault.
                assert!(text_of(&result).starts_with(expected), "{what}");
            } else {
                assert_eq!(text_of(&result), expected, "{what}");
            }
        }
    }
}

/// A server on loopback that answers every request with `body` as JSON.
async fn serve(body: Value) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let body = body.to_string();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let body = body.clone();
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
                let head = String::from_utf8_lossy(&buf[..end]).to_lowercase();
                let length: usize = head
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length:"))
                    .map(|v| v.trim().parse().unwrap())
                    .unwrap_or(0);
                while buf.len() < end + length {
                    let n = socket.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    base
}

#[tokio::test]
async fn web_search() {
    for case in vectors()["web_search"].as_array().unwrap() {
        let provider = case["provider"].as_str().unwrap();
        let base = serve(case["answer"].clone()).await;
        let (name, value) = match provider {
            "brave" => ("BRAVE_API_KEY", "key".to_string()),
            "tavily" => ("TAVILY_API_KEY", "key".to_string()),
            "searxng" => ("SEARXNG_URL", base.clone()),
            "ateve" => ("ATEVE_API_KEY", "sk_test_key".to_string()),
            other => panic!("unknown provider {other}"),
        };
        let vars: Vars = Arc::new(move || vec![(name.to_string(), value.clone())]);
        let tool = WebSearchTool::with(
            vars,
            Endpoints {
                brave: format!("{base}/res/v1/web/search"),
                tavily: format!("{base}/search"),
                ateve: format!("{base}/v1/search"),
            },
        );
        let result = tool
            .execute(
                "tc",
                case["args"].clone(),
                CancellationToken::new(),
                Arc::new(|_| {}),
            )
            .await
            .unwrap();
        assert_eq!(text_of(&result), case["text"], "{provider}");
        assert_eq!(result.details, case["details"], "{provider}");
    }
}
