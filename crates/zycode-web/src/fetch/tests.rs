//! `tests/test_fetch_url_safety.py`, ported: a fake network for the rules, and the real client
//! against servers on loopback.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use zycode_core::sync::LockExt as _;

use bytes::Bytes;
use futures::StreamExt;
use futures::future::BoxFuture;
use zycode_core::messages::ContentBlock;

use super::*;
use crate::net::{StepTimeouts, USER_AGENT, Vars};

const HTML: &str = "text/html; charset=utf-8";
const TEXT: &str = "text/plain; charset=utf-8";

type Handler =
    Box<dyn Fn(&Url, &Route) -> BoxFuture<'static, Result<Reply, NetError>> + Send + Sync>;

#[derive(Default)]
struct Log {
    resolved: Vec<(String, u16)>,
    sent: Vec<(Url, Route)>,
}

/// The network as `fetch_url` sees it: a DNS table, the proxies of the environment, and a
/// handler for every server. The log shows what was looked up and each request as it left,
/// with its route (the address connected to, and whether the name is presented).
struct FakeNet {
    dns: HashMap<String, Vec<IpAddr>>,
    proxies: HashMap<String, String>,
    bypass: Vec<String>,
    handler: Handler,
    log: Mutex<Log>,
}

impl FakeNet {
    fn new() -> Self {
        Self {
            dns: HashMap::new(),
            proxies: HashMap::new(),
            bypass: Vec::new(),
            handler: answer(|_, _| Ok(reply(200, HTML, b"<p>hello</p>"))),
            log: Mutex::default(),
        }
    }

    fn with_dns(mut self, name: &str, addresses: &[&str]) -> Self {
        self.dns.insert(
            name.to_string(),
            addresses.iter().map(|a| a.parse().unwrap()).collect(),
        );
        self
    }

    fn with_handler(
        mut self,
        handler: impl Fn(&Url, &Route) -> Result<Reply, NetError> + Send + Sync + 'static,
    ) -> Self {
        self.handler = answer(handler);
        self
    }

    fn resolved(&self) -> Vec<(String, u16)> {
        self.log.lock_ignore_poison().resolved.clone()
    }

    fn sent(&self) -> Vec<(Url, Route)> {
        self.log.lock_ignore_poison().sent.clone()
    }
}

fn answer(
    handler: impl Fn(&Url, &Route) -> Result<Reply, NetError> + Send + Sync + 'static,
) -> Handler {
    Box::new(move |url, route| {
        let result = handler(url, route);
        Box::pin(async move { result })
    })
}

#[async_trait]
impl Net for FakeNet {
    async fn resolve(&self, host: &str, port: u16) -> Result<Vec<IpAddr>, String> {
        self.log
            .lock_ignore_poison()
            .resolved
            .push((host.to_string(), port));
        self.dns
            .get(host)
            .cloned()
            .ok_or_else(|| format!("cannot resolve {host}"))
    }

    fn proxy_for(&self, scheme: &str, host: &str) -> Option<String> {
        if self.bypass.iter().any(|h| h == host) {
            return None;
        }
        self.proxies
            .get(scheme)
            .or_else(|| self.proxies.get("all"))
            .cloned()
    }

    async fn send(&self, url: &Url, route: &Route) -> Result<Reply, NetError> {
        self.log
            .lock_ignore_poison()
            .sent
            .push((url.clone(), route.clone()));
        (self.handler)(url, route).await
    }
}

fn reply_with(status: u16, content_type: &str, chunks: Vec<Vec<u8>>) -> Reply {
    Reply {
        status,
        content_type: content_type.to_string(),
        location: None,
        content_encoding: None,
        body: futures::stream::iter(chunks.into_iter().map(|c| Ok(Bytes::from(c)))).boxed(),
    }
}

fn reply(status: u16, content_type: &str, body: &[u8]) -> Reply {
    reply_with(status, content_type, vec![body.to_vec()])
}

fn redirect(location: &str, status: u16) -> Reply {
    Reply {
        location: Some(location.to_string()),
        ..reply(status, "", b"")
    }
}

fn host_header(url: &Url) -> String {
    match url.port() {
        Some(port) => format!("{}:{port}", url.host_str().unwrap()),
        None => url.host_str().unwrap().to_string(),
    }
}

async fn fetch_with(net: &Arc<FakeNet>, limits: Limits, args: Value) -> ToolResult {
    let tool = FetchUrlTool::with_net(net.clone(), limits);
    // As the agent loop calls it: the arguments checked by the model, then the tool.
    let args = tool.validate_arguments(args).unwrap();
    tool.execute("tc-1", args, CancellationToken::new(), Arc::new(|_| {}))
        .await
        .unwrap()
}

async fn fetch(net: &Arc<FakeNet>, url: &str) -> ToolResult {
    fetch_with(net, Limits::default(), json!({"url": url})).await
}

fn text_of(result: &ToolResult) -> String {
    match &result.content[0] {
        ContentBlock::Text { text } => text.clone(),
        other => panic!("not text: {other:?}"),
    }
}

// -- what is refused ---------------------------------------------------------------------

const NOT_PUBLIC: [&str; 28] = [
    "127.0.0.1",
    "127.1",
    "0.0.0.0",
    "10.0.0.5",
    "172.16.0.1",
    "192.168.1.1",
    "169.254.169.254",
    "100.64.0.1",
    "224.0.0.1",
    "240.0.0.1",
    "2130706433",
    "0x7f.1",
    "0177.0.0.1",
    "[::1]",
    "[::]",
    "[fe80::1]",
    "[fc00::1]",
    "[fd00:ec2::254]",
    "[ff02::1]",
    "[::ffff:127.0.0.1]",
    "[::ffff:7f00:1]",
    "[::ffff:10.0.0.1]",
    "[::7f00:1]",
    "[2002:7f00:1::]",
    "[64:ff9b::7f00:1]",
    "[fec0::1]",
    "127.0.0.1.",
    "\u{ff11}\u{ff12}\u{ff17}.\u{ff10}.\u{ff10}.\u{ff11}",
];

const LOCAL_NAMES: [&str; 9] = [
    "localhost",
    "LOCALHOST.",
    "app.localhost",
    "printer.local",
    "metadata.google.internal",
    "box.localdomain",
    "router.home.arpa",
    "intranet",
    "jira",
];

#[tokio::test]
async fn a_literal_address_that_is_not_public_is_refused_without_a_request() {
    for host in NOT_PUBLIC {
        let net = Arc::new(FakeNet::new());
        let result = fetch(&net, &format!("http://{host}/admin")).await;
        assert!(
            text_of(&result).contains("Refusing to fetch"),
            "{host}: {}",
            text_of(&result)
        );
        assert!(net.sent().is_empty(), "{host}");
        assert!(net.resolved().is_empty(), "{host}");
    }
}

#[tokio::test]
async fn a_name_that_is_local_by_convention_is_refused() {
    for host in LOCAL_NAMES {
        let bare = host.to_lowercase();
        let net = Arc::new(FakeNet::new().with_dns(bare.trim_end_matches('.'), &["93.184.216.34"]));
        let result = fetch(&net, &format!("http://{host}/")).await;
        assert!(text_of(&result).contains("Refusing to fetch"), "{host}");
        assert!(net.sent().is_empty(), "{host}");
    }
}

#[tokio::test]
async fn a_name_that_only_looks_similar_is_fetched() {
    for host in [
        "notlocalhost.example",
        "localhost.example.com",
        "internal.com",
        "local.dev",
    ] {
        let net = Arc::new(FakeNet::new().with_dns(host, &["93.184.216.34"]));
        let result = fetch(&net, &format!("http://{host}/")).await;
        assert!(text_of(&result).contains("hello"), "{host}");
    }
}

#[tokio::test]
async fn a_host_with_an_escape_in_it_is_refused() {
    let net = Arc::new(FakeNet::new().with_dns("%31%32%37.0.0.1", &["93.184.216.34"]));
    let result = fetch(&net, "http://%31%32%37.0.0.1/").await;
    assert_eq!(
        text_of(&result),
        "Refusing to fetch http://%31%32%37.0.0.1/: the host name is not valid"
    );
    assert!(net.sent().is_empty());
}

#[tokio::test]
async fn a_name_that_resolves_to_such_an_address_is_refused() {
    for address in ["127.0.0.1", "10.1.2.3", "169.254.169.254", "::1"] {
        let net = Arc::new(FakeNet::new().with_dns("evil.example", &[address]));
        let result = fetch(&net, "https://evil.example/").await;
        assert!(text_of(&result).contains("Refusing to fetch"), "{address}");
        assert!(net.sent().is_empty());
    }
}

#[tokio::test]
async fn one_private_address_among_public_ones_is_enough_to_refuse() {
    let net = Arc::new(FakeNet::new().with_dns("rebind.example", &["93.184.216.34", "10.0.0.7"]));
    let result = fetch(&net, "https://rebind.example/").await;
    assert!(text_of(&result).contains("Refusing to fetch"));
    assert!(net.sent().is_empty());
}

#[tokio::test]
async fn the_refusal_does_not_tell_what_the_name_resolved_to() {
    let net = Arc::new(FakeNet::new().with_dns("intranet.example", &["10.9.8.7"]));
    let result = fetch(&net, "https://intranet.example/").await;
    assert_eq!(
        text_of(&result),
        "Refusing to fetch https://intranet.example/: the name resolves to an address that is not on the public internet"
    );
}

#[tokio::test]
async fn a_public_literal_is_fetched_as_it_stands() {
    for (host, address) in [
        ("93.184.216.34", "93.184.216.34"),
        ("[2606:4700::1111]", "2606:4700::1111"),
    ] {
        let net = Arc::new(FakeNet::new());
        let result = fetch(&net, &format!("https://{host}/x")).await;
        assert!(text_of(&result).contains("hello"));
        assert!(net.resolved().is_empty());
        let (_, route) = &net.sent()[0];
        assert_eq!(route.address, Some(address.parse().unwrap()));
        assert!(!route.named);
    }
}

#[tokio::test]
async fn an_ipv6_form_of_a_public_ipv4_address_is_fetched() {
    for address in ["::ffff:8.8.8.8", "64:ff9b::808:808", "2002:808:808::"] {
        let net = Arc::new(FakeNet::new().with_dns("v6only.example", &[address]));
        let result = fetch(&net, "https://v6only.example/").await;
        assert!(text_of(&result).contains("hello"), "{address}");
    }
}

#[tokio::test]
async fn only_web_urls_are_fetched() {
    for (url, reason) in [
        ("file:///etc/passwd", "only http and https"),
        ("ftp://example.com/x", "only http and https"),
        ("gopher://example.com/", "only http and https"),
        ("example.com/no-scheme", "only http and https"),
        ("//example.com/x", "only http and https"),
        ("http:///no-host", "no host"),
        ("http://", "no host"),
        ("http:example.com", "no host"),
        ("http://:80/", "no host"),
        ("http://user@/", "no host"),
    ] {
        let net = Arc::new(FakeNet::new().with_dns("example.com", &["93.184.216.34"]));
        let result = fetch(&net, url).await;
        let text = text_of(&result);
        assert!(text.contains("Refusing to fetch"), "{url}: {text}");
        assert!(text.contains(reason), "{url}: {text}");
        assert!(net.sent().is_empty());
    }
}

#[tokio::test]
async fn credentials_in_the_url_are_refused() {
    for url in [
        "https://user:secret@example.com/",
        "https://user@example.com/",
        // httpx reads all before the last "@" as user information; the URL standard ends the
        // host at the "\" and would fetch a.example.
        "http://a.example\\@b.example/",
    ] {
        let net = Arc::new(
            FakeNet::new()
                .with_dns("example.com", &["93.184.216.34"])
                .with_dns("a.example", &["93.184.216.34"])
                .with_dns("b.example", &["93.184.216.34"]),
        );
        let result = fetch(&net, url).await;
        assert!(text_of(&result).contains("credentials"), "{url}");
        assert!(net.sent().is_empty());
    }
}

#[tokio::test]
async fn an_empty_user_information_is_not_a_credential() {
    let net = Arc::new(FakeNet::new().with_dns("example.com", &["93.184.216.34"]));
    let result = fetch(&net, "https://@example.com/").await;
    assert!(text_of(&result).contains("hello"));
}

#[tokio::test]
async fn what_httpx_cannot_read_is_not_a_valid_url() {
    for url in [
        "http://exa\tmple.com/",
        "http://example.com/\n",
        "http://[::1/",
        "http://example.com:abc/",
    ] {
        let net = Arc::new(FakeNet::new().with_dns("example.com", &["93.184.216.34"]));
        let result = fetch(&net, url).await;
        assert!(text_of(&result).ends_with(": not a valid URL"), "{url:?}");
        assert!(net.sent().is_empty());
    }
}

#[tokio::test]
async fn a_host_that_httpx_would_escape_is_not_valid() {
    for url in [
        "http://exa mple.com/",
        "http://evil.example\\.example.com/",
        "http://[fe80::1%25eth0]/",
    ] {
        let net = Arc::new(FakeNet::new());
        let result = fetch(&net, url).await;
        assert!(
            text_of(&result).ends_with(": the host name is not valid"),
            "{url}: {}",
            text_of(&result)
        );
    }
}

// -- the address that was checked is the one connected to ---------------------------------

#[tokio::test]
async fn the_request_goes_to_the_checked_address_named_by_host_and_sni() {
    let net = Arc::new(FakeNet::new().with_dns("example.com", &["93.184.216.34"]));
    fetch(&net, "https://example.com/a/b?q=1").await;
    let sent = net.sent();
    assert_eq!(sent.len(), 1);
    let (url, route) = &sent[0];
    assert_eq!(route.address, Some("93.184.216.34".parse().unwrap()));
    assert!(route.named);
    assert_eq!(route.proxy, None);
    assert_eq!(url.host_str(), Some("example.com"));
    assert_eq!(url.path(), "/a/b");
    assert_eq!(url.query(), Some("q=1"));
}

#[tokio::test]
async fn a_port_is_kept_and_looked_up() {
    let net = Arc::new(FakeNet::new().with_dns("example.com", &["93.184.216.34"]));
    fetch(&net, "http://example.com:8080/x").await;
    assert_eq!(net.resolved(), vec![("example.com".to_string(), 8080)]);
    assert_eq!(host_header(&net.sent()[0].0), "example.com:8080");
}

#[tokio::test]
async fn the_default_port_is_looked_up_for_the_scheme() {
    let net = Arc::new(FakeNet::new().with_dns("example.com", &["93.184.216.34"]));
    fetch(&net, "https://example.com/").await;
    fetch(&net, "http://example.com/").await;
    assert_eq!(
        net.resolved(),
        vec![
            ("example.com".to_string(), 443),
            ("example.com".to_string(), 80)
        ]
    );
}

#[tokio::test]
async fn an_ipv6_address_is_pinned() {
    let net = Arc::new(FakeNet::new().with_dns("example.com", &["2606:4700::1111"]));
    fetch(&net, "https://example.com/").await;
    let (url, route) = &net.sent()[0];
    assert_eq!(route.address, Some("2606:4700::1111".parse().unwrap()));
    assert!(route.named);
    assert_eq!(url.host_str(), Some("example.com"));
}

#[tokio::test]
async fn an_international_name_is_looked_up_and_sent_as_punycode() {
    let net = Arc::new(FakeNet::new().with_dns("xn--mnchen-3ya.de", &["93.184.216.34"]));
    fetch(&net, "https://münchen.de/").await;
    assert_eq!(net.resolved(), vec![("xn--mnchen-3ya.de".to_string(), 443)]);
    assert_eq!(net.sent()[0].0.host_str(), Some("xn--mnchen-3ya.de"));
}

#[tokio::test]
async fn the_next_address_is_tried_when_one_will_not_connect() {
    let net = Arc::new(
        FakeNet::new()
            .with_dns("example.com", &["2606:4700::1111", "93.184.216.34"])
            .with_handler(|_, route| {
                if route.address == Some("93.184.216.34".parse().unwrap()) {
                    return Err(NetError::Connect {
                        timeout: false,
                        message: "refused".into(),
                    });
                }
                Ok(reply(200, HTML, b"<p>via v6</p>"))
            }),
    );
    let result = fetch(&net, "https://example.com/").await;
    assert!(text_of(&result).contains("via v6"));
    let tried: Vec<_> = net.sent().iter().map(|(_, r)| r.address.unwrap()).collect();
    assert_eq!(
        tried,
        vec![
            "93.184.216.34".parse::<IpAddr>().unwrap(),
            "2606:4700::1111".parse().unwrap()
        ]
    );
}

#[tokio::test]
async fn the_next_address_is_tried_after_a_connect_timeout() {
    let net = Arc::new(
        FakeNet::new()
            .with_dns("example.com", &["93.184.216.34", "93.184.216.35"])
            .with_handler(|_, route| {
                if route.address == Some("93.184.216.34".parse().unwrap()) {
                    return Err(NetError::Connect {
                        timeout: true,
                        message: "no answer".into(),
                    });
                }
                Ok(reply(200, HTML, b"<p>the second</p>"))
            }),
    );
    let result = fetch(&net, "https://example.com/").await;
    assert!(text_of(&result).contains("the second"));
}

#[tokio::test]
async fn a_failure_after_connecting_is_not_retried_elsewhere() {
    let net = Arc::new(
        FakeNet::new()
            .with_dns("example.com", &["93.184.216.34", "93.184.216.35"])
            .with_handler(|_, _| Err(NetError::Failed("connection reset".into()))),
    );
    let result = fetch(&net, "https://example.com/").await;
    assert_eq!(
        text_of(&result),
        "Failed to fetch https://example.com/: connection reset"
    );
    assert_eq!(net.sent().len(), 1);
}

#[tokio::test]
async fn it_gives_up_when_no_address_connects() {
    let net = Arc::new(
        FakeNet::new()
            .with_dns("example.com", &["93.184.216.34", "93.184.216.35"])
            .with_handler(|_, route| {
                Err(NetError::Connect {
                    timeout: false,
                    message: format!("no route to {}", route.address.unwrap()),
                })
            }),
    );
    let result = fetch(&net, "https://example.com/").await;
    assert_eq!(
        text_of(&result),
        "Failed to fetch https://example.com/: no route to 93.184.216.35"
    );
    assert_eq!(net.sent().len(), 2);
}

#[tokio::test]
async fn a_name_that_does_not_resolve_is_a_failure_not_a_crash() {
    let net = Arc::new(FakeNet::new());
    let result = fetch(&net, "https://nowhere.example/").await;
    assert_eq!(
        text_of(&result),
        "Failed to fetch https://nowhere.example/: cannot resolve nowhere.example"
    );
    assert!(net.sent().is_empty());
}

#[tokio::test]
async fn a_name_with_no_addresses_is_refused() {
    let net = Arc::new(FakeNet::new().with_dns("empty.example", &[]));
    let result = fetch(&net, "https://empty.example/").await;
    assert_eq!(
        text_of(&result),
        "Refusing to fetch https://empty.example/: the name has no address"
    );
}

// -- redirects are followed by hand, and each hop is checked --------------------------------

#[tokio::test]
async fn a_redirect_is_followed_and_the_final_address_is_reported() {
    let net = Arc::new(
        FakeNet::new()
            .with_dns("a.example", &["93.184.216.34"])
            .with_dns("b.example", &["93.184.216.35"])
            .with_handler(|url, _| {
                if url.host_str() == Some("a.example") {
                    return Ok(redirect("https://b.example/final", 302));
                }
                Ok(reply(200, HTML, b"<p>arrived</p>"))
            }),
    );
    let result = fetch(&net, "https://a.example/start").await;
    assert!(text_of(&result).contains("arrived"));
    assert_eq!(result.details["finalUrl"], "https://b.example/final");
    let tried: Vec<_> = net.sent().iter().map(|(_, r)| r.address.unwrap()).collect();
    assert_eq!(
        tried,
        vec![
            "93.184.216.34".parse::<IpAddr>().unwrap(),
            "93.184.216.35".parse().unwrap()
        ]
    );
}

#[tokio::test]
async fn a_relative_location_is_resolved_against_the_name_not_the_pinned_address() {
    let net = Arc::new(
        FakeNet::new()
            .with_dns("example.com", &["93.184.216.34"])
            .with_handler(|url, _| {
                if url.path() == "/start" {
                    return Ok(redirect("/next?x=1", 301));
                }
                Ok(reply(200, HTML, b"<p>next</p>"))
            }),
    );
    let result = fetch(&net, "https://example.com/start").await;
    assert!(text_of(&result).contains("next"));
    let (second, route) = &net.sent()[1];
    assert_eq!(second.host_str(), Some("example.com"));
    assert!(route.named);
    assert_eq!(second.path(), "/next");
    assert_eq!(second.query(), Some("x=1"));
    assert_eq!(
        net.resolved(),
        vec![
            ("example.com".to_string(), 443),
            ("example.com".to_string(), 443)
        ]
    );
}

#[tokio::test]
async fn a_redirect_to_a_private_literal_is_refused_after_the_first_request() {
    let net = Arc::new(
        FakeNet::new()
            .with_dns("example.com", &["93.184.216.34"])
            .with_handler(|_, _| Ok(redirect("http://169.254.169.254/latest/meta-data/", 302))),
    );
    let result = fetch(&net, "https://example.com/").await;
    assert!(text_of(&result).contains("Refusing to fetch"));
    assert_eq!(net.sent().len(), 1);
}

#[tokio::test]
async fn a_redirect_to_a_name_that_resolves_privately_is_refused() {
    let net = Arc::new(
        FakeNet::new()
            .with_dns("example.com", &["93.184.216.34"])
            .with_dns("internal.example", &["10.0.0.9"])
            .with_handler(|_, _| Ok(redirect("http://internal.example/admin", 302))),
    );
    let result = fetch(&net, "https://example.com/").await;
    assert!(text_of(&result).contains("Refusing to fetch"));
    assert_eq!(net.sent().len(), 1);
}

#[tokio::test]
async fn a_redirect_to_another_scheme_is_refused() {
    for location in ["file:///etc/passwd", "ftp://example.com/x"] {
        let net = Arc::new(
            FakeNet::new()
                .with_dns("example.com", &["93.184.216.34"])
                .with_handler(move |_, _| Ok(redirect(location, 302))),
        );
        let result = fetch(&net, "https://example.com/").await;
        assert!(text_of(&result).contains("Refusing to fetch"), "{location}");
        assert_eq!(net.sent().len(), 1);
    }
}

#[tokio::test]
async fn a_redirect_to_an_invalid_url_is_a_failure() {
    for location in ["http://[::1/", "/a\tb"] {
        let net = Arc::new(
            FakeNet::new()
                .with_dns("example.com", &["93.184.216.34"])
                .with_handler(move |_, _| Ok(redirect(location, 302))),
        );
        let result = fetch(&net, "https://example.com/").await;
        assert!(
            text_of(&result).starts_with(
                "Failed to fetch https://example.com/: Invalid URL in location header: "
            ),
            "{location:?}: {}",
            text_of(&result)
        );
        assert_eq!(net.sent().len(), 1);
    }
}

#[tokio::test]
async fn a_location_is_joined_as_urljoin_joins_it() {
    for (location, expected) in [
        ("HTTP:/top", "http://example.com/top"),
        // An empty host keeps the base's.
        ("///x", "http://example.com/x"),
        ("http:///x", "http://example.com/x"),
        // A relative path loses its empty segments, as in `urljoin`.
        ("a//b/./c/../d", "http://example.com/dir/a/b/d"),
        ("..", "http://example.com/"),
        // A "\" or a space starts no host: it stays in the path. (httpx keeps the "\" as it
        // is; the URL standard would read it as "/", so it is escaped.)
        (
            "\\\\evil.example\\x",
            "http://example.com/dir/%5C%5Cevil.example%5Cx",
        ),
        (
            " //evil.example/",
            "http://example.com/dir/%20/evil.example/",
        ),
        // Another host.
        ("//b.example/x", "http://b.example/x"),
        ("https://b.example/y", "https://b.example/y"),
    ] {
        let net = Arc::new(
            FakeNet::new()
                .with_dns("example.com", &["93.184.216.34"])
                .with_dns("b.example", &["93.184.216.35"])
                .with_handler(move |url, _| {
                    if url.path() == "/dir/start" && url.query() == Some("q=1") {
                        return Ok(redirect(location, 302));
                    }
                    Ok(reply(200, TEXT, b"ok"))
                }),
        );
        let result = fetch(&net, "http://example.com/dir/start?q=1").await;
        assert_eq!(text_of(&result), "ok", "{location}");
        assert_eq!(result.details["finalUrl"], expected, "{location}");
    }
}

#[test]
fn urljoin_keeps_the_query_when_the_reference_has_no_path_and_no_query() {
    let base = Url::parse("http://example.com/dir/start?q=1#f").unwrap();
    for (reference, expected) in [
        ("?", "http://example.com/dir/start?q=1"),
        ("#g", "http://example.com/dir/start?q=1#g"),
        ("", "http://example.com/dir/start?q=1"),
        ("?r=2", "http://example.com/dir/start?r=2"),
        ("x?", "http://example.com/dir/x"),
        ("../../../..", "http://example.com/"),
        ("/a/./b/../c", "http://example.com/a/c"),
    ] {
        assert_eq!(
            urljoin_relative(&base, reference).unwrap().as_str(),
            expected,
            "{reference}"
        );
    }
}

#[tokio::test]
async fn a_location_with_a_scheme_and_a_bare_path_is_a_failure() {
    for location in ["http:next", "https:elsewhere", "mailto:x"] {
        let net = Arc::new(
            FakeNet::new()
                .with_dns("example.com", &["93.184.216.34"])
                .with_handler(move |_, _| Ok(redirect(location, 302))),
        );
        let result = fetch(&net, "http://example.com/").await;
        assert_eq!(
            text_of(&result),
            "Failed to fetch http://example.com/: For absolute URLs, path must be empty or begin with '/'",
            "{location}"
        );
    }
}

#[tokio::test]
async fn an_address_httpx_cannot_read_is_not_a_valid_url() {
    for url in [
        "http://0177.0.0.1/",
        "http://300.1.1.1/",
        "http://\u{ff11}\u{ff12}\u{ff17}.\u{ff10}.\u{ff10}.\u{ff11}/",
    ] {
        let net = Arc::new(FakeNet::new());
        let result = fetch(&net, url).await;
        assert_eq!(
            text_of(&result),
            format!("Refusing to fetch {url}: not a valid URL")
        );
    }
    let net = Arc::new(
        FakeNet::new()
            .with_dns("example.com", &["93.184.216.34"])
            .with_handler(|_, _| Ok(redirect("http://0177.0.0.1/", 302))),
    );
    let result = fetch(&net, "http://example.com/").await;
    assert_eq!(
        text_of(&result),
        "Failed to fetch http://example.com/: Invalid URL in location header: Invalid IPv4 address: '0177.0.0.1'."
    );
}

#[tokio::test]
async fn a_loop_of_redirects_ends() {
    let net = Arc::new(
        FakeNet::new()
            .with_dns("example.com", &["93.184.216.34"])
            .with_handler(|_, _| Ok(redirect("/again", 302))),
    );
    let result = fetch(&net, "https://example.com/").await;
    assert_eq!(
        text_of(&result),
        "Failed to fetch https://example.com/: too many redirects (more than 5)"
    );
    assert_eq!(net.sent().len(), Limits::default().max_redirects + 1);
}

#[tokio::test]
async fn a_redirect_without_a_location_is_the_final_answer() {
    let net = Arc::new(
        FakeNet::new()
            .with_dns("example.com", &["93.184.216.34"])
            .with_handler(|_, _| Ok(reply(302, "", b""))),
    );
    let result = fetch(&net, "https://example.com/").await;
    assert_eq!(text_of(&result), "HTTP 302 fetching https://example.com/");
    assert_eq!(net.sent().len(), 1);
}

// -- proxies ------------------------------------------------------------------------------

const PROXY: &str = "http://127.0.0.1:8899";

fn proxied(scheme: &str) -> FakeNet {
    let mut net = FakeNet::new();
    net.proxies.insert(scheme.into(), PROXY.into());
    net
}

#[tokio::test]
async fn through_a_proxy_the_name_is_not_looked_up_or_pinned() {
    let net = Arc::new(proxied("https"));
    let result = fetch(&net, "https://example.com/x").await;
    assert!(text_of(&result).contains("hello"));
    assert!(net.resolved().is_empty());
    let (url, route) = &net.sent()[0];
    assert_eq!(route.proxy.as_deref(), Some(PROXY));
    assert_eq!(route.address, None);
    assert_eq!(url.host_str(), Some("example.com"));
}

#[tokio::test]
async fn a_scheme_the_proxy_does_not_serve_goes_direct() {
    let net = Arc::new(proxied("https").with_dns("example.com", &["93.184.216.34"]));
    fetch(&net, "http://example.com/x").await;
    assert_eq!(net.sent()[0].1.proxy, None);
    assert_eq!(net.resolved(), vec![("example.com".to_string(), 80)]);
}

#[tokio::test]
async fn a_proxy_for_all_schemes_serves_both() {
    let net = Arc::new(proxied("all"));
    fetch(&net, "http://example.com/x").await;
    assert_eq!(net.sent()[0].1.proxy.as_deref(), Some(PROXY));
}

#[tokio::test]
async fn a_host_the_environment_bypasses_goes_direct() {
    let mut net = proxied("https").with_dns("example.com", &["93.184.216.34"]);
    net.bypass.push("example.com".into());
    let net = Arc::new(net);
    fetch(&net, "https://example.com/x").await;
    assert_eq!(net.sent()[0].1.proxy, None);
    assert_eq!(net.resolved(), vec![("example.com".to_string(), 443)]);
}

#[tokio::test]
async fn through_a_proxy_a_literal_address_or_local_name_is_still_refused() {
    let hosts = ["10.0.0.1", "127.0.0.1", "2130706433", "0x7f.1", "[::1]"];
    for host in hosts.iter().chain(LOCAL_NAMES.iter()) {
        let net = Arc::new(proxied("https"));
        let result = fetch(&net, &format!("https://{host}/")).await;
        assert!(text_of(&result).contains("Refusing to fetch"), "{host}");
        assert!(net.sent().is_empty());
    }
}

// -- limits -------------------------------------------------------------------------------

fn limits(max_body_bytes: usize, total_ms: u64) -> Limits {
    Limits {
        max_body_bytes,
        total: Duration::from_millis(total_ms),
        ..Limits::default()
    }
}

#[tokio::test]
async fn a_body_over_the_limit_is_cut_off_and_not_read_to_the_end() {
    let pulled = Arc::new(AtomicUsize::new(0));
    let counter = pulled.clone();
    let net = Arc::new(
        FakeNet::new()
            .with_dns("example.com", &["93.184.216.34"])
            .with_handler(move |_, _| {
                let counter = counter.clone();
                Ok(Reply {
                    body: futures::stream::iter(0..100_000)
                        .map(move |_| {
                            counter.fetch_add(1, Ordering::SeqCst);
                            Ok(Bytes::from(vec![b'x'; 100]))
                        })
                        .boxed(),
                    ..reply(200, TEXT, b"")
                })
            }),
    );
    let result = fetch_with(
        &net,
        limits(1000, 30_000),
        json!({"url": "https://example.com/big"}),
    )
    .await;
    assert!(pulled.load(Ordering::SeqCst) <= 12);
    assert_eq!(result.details["truncated"], true);
    assert!(text_of(&result).contains("cut off"));
    assert_eq!(text_of(&result).split('\n').next().unwrap().len(), 1000);
}

#[tokio::test]
async fn a_body_of_exactly_the_limit_is_not_cut() {
    let net = Arc::new(
        FakeNet::new()
            .with_dns("example.com", &["93.184.216.34"])
            .with_handler(|_, _| Ok(reply(200, TEXT, &[b'y'; 1000]))),
    );
    let result = fetch_with(
        &net,
        limits(1000, 30_000),
        json!({"url": "https://example.com/"}),
    )
    .await;
    assert_eq!(result.details["truncated"], false);
    assert!(!text_of(&result).contains("cut off"));
}

#[tokio::test]
async fn a_slow_server_ends_at_the_total_time_limit() {
    let mut net = FakeNet::new().with_dns("example.com", &["93.184.216.34"]);
    net.handler = Box::new(|_, _| {
        Box::pin(async {
            tokio::time::sleep(Duration::from_secs(3600)).await;
            unreachable!()
        })
    });
    let net = Arc::new(net);
    let started = std::time::Instant::now();
    let result = fetch_with(
        &net,
        limits(1000, 200),
        json!({"url": "https://example.com/"}),
    )
    .await;
    assert!(started.elapsed() < Duration::from_secs(3));
    assert_eq!(text_of(&result), "Timed out fetching https://example.com/");
}

#[tokio::test]
async fn a_timeout_from_the_client_reads_as_one() {
    let net = Arc::new(
        FakeNet::new()
            .with_dns("example.com", &["93.184.216.34"])
            .with_handler(|_, _| Err(NetError::Timeout(String::new()))),
    );
    let result = fetch(&net, "https://example.com/").await;
    assert_eq!(text_of(&result), "Timed out fetching https://example.com/");
}

#[tokio::test]
async fn a_timeout_while_reading_the_body_reads_as_one() {
    let net = Arc::new(
        FakeNet::new()
            .with_dns("example.com", &["93.184.216.34"])
            .with_handler(|_, _| {
                Ok(Reply {
                    body: futures::stream::iter([
                        Ok(Bytes::from_static(b"part")),
                        Err(NetError::Timeout("read".into())),
                    ])
                    .boxed(),
                    ..reply(200, TEXT, b"")
                })
            }),
    );
    let result = fetch(&net, "https://example.com/").await;
    assert_eq!(text_of(&result), "Timed out fetching https://example.com/");
}

#[tokio::test]
async fn the_time_limit_covers_the_whole_redirect_chain() {
    let mut net = FakeNet::new().with_dns("example.com", &["93.184.216.34"]);
    net.handler = Box::new(|_, _| {
        Box::pin(async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            Ok(redirect("/again", 302))
        })
    });
    let net = Arc::new(net);
    let result = fetch_with(
        &net,
        limits(1000, 300),
        json!({"url": "https://example.com/"}),
    )
    .await;
    assert_eq!(text_of(&result), "Timed out fetching https://example.com/");
}

#[tokio::test]
async fn a_compressed_body_is_decoded() {
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    std::io::Write::write_all(&mut gz, b"<p>packed</p>").unwrap();
    let packed = gz.finish().unwrap();
    let net = Arc::new(
        FakeNet::new()
            .with_dns("example.com", &["93.184.216.34"])
            .with_handler(move |_, _| {
                Ok(Reply {
                    content_encoding: Some("gzip".into()),
                    ..reply(200, HTML, &packed)
                })
            }),
    );
    let result = fetch(&net, "https://example.com/").await;
    assert_eq!(text_of(&result), "packed");
}

// -- what comes back ------------------------------------------------------------------

#[tokio::test]
async fn html_is_reduced_to_its_text() {
    let net = Arc::new(
        FakeNet::new()
            .with_dns("example.com", &["93.184.216.34"])
            .with_handler(|_, _| {
                Ok(reply(
                    200,
                    HTML,
                    b"<html><body><script>track()</script><p>Hello World</p></body></html>",
                ))
            }),
    );
    let result = fetch(&net, "https://example.com/").await;
    assert_eq!(text_of(&result), "Hello World");
    assert_eq!(
        result.details,
        json!({
            "url": "https://example.com/",
            "finalUrl": "https://example.com/",
            "statusCode": 200,
            "contentType": HTML,
            "truncated": false,
        })
    );
}

#[tokio::test]
async fn raw_content_is_returned_when_asked() {
    let net = Arc::new(
        FakeNet::new()
            .with_dns("api.example.com", &["93.184.216.34"])
            .with_handler(|_, _| Ok(reply(200, "application/json", br#"{"key": "value"}"#))),
    );
    let result = fetch_with(
        &net,
        Limits::default(),
        json!({"url": "https://api.example.com/data", "extract_text": false}),
    )
    .await;
    assert_eq!(text_of(&result), r#"{"key": "value"}"#);
}

#[tokio::test]
async fn html_is_returned_as_it_is_when_text_is_not_wanted() {
    let net = Arc::new(FakeNet::new().with_dns("example.com", &["93.184.216.34"]));
    let result = fetch_with(
        &net,
        Limits::default(),
        json!({"url": "https://example.com/", "extract_text": false}),
    )
    .await;
    assert_eq!(text_of(&result), "<p>hello</p>");
}

fn serving(content_type: &'static str, body: Vec<u8>) -> Arc<FakeNet> {
    Arc::new(
        FakeNet::new()
            .with_dns("example.com", &["93.184.216.34"])
            .with_handler(move |_, _| Ok(reply(200, content_type, &body))),
    )
}

#[tokio::test]
async fn the_declared_charset_is_used() {
    let (gbk, _, _) = encoding_rs::GBK.encode("中文内容");
    let net = serving("text/plain; charset=gbk", gbk.into_owned());
    assert_eq!(
        text_of(&fetch(&net, "https://example.com/").await),
        "中文内容"
    );
    let net = serving("text/plain; charset=\"ISO-8859-2\"", vec![b'z', 0xB9, b'a']);
    assert_eq!(text_of(&fetch(&net, "https://example.com/").await), "zša");
}

#[tokio::test]
async fn an_unknown_charset_falls_back_to_utf8() {
    let net = serving(
        "text/plain; charset=no-such-charset",
        "héllo".as_bytes().to_vec(),
    );
    assert_eq!(text_of(&fetch(&net, "https://example.com/").await), "héllo");
}

#[tokio::test]
async fn a_body_without_a_declared_charset_is_read_as_utf8() {
    let net = serving("text/plain", "h\u{e9}llo".as_bytes().to_vec());
    assert_eq!(
        text_of(&fetch(&net, "https://example.com/").await),
        "h\u{e9}llo"
    );
}

#[tokio::test]
async fn output_is_cut_to_the_requested_number_of_lines() {
    let page: Vec<String> = (0..50).map(|i| format!("line {i}")).collect();
    let net = serving(TEXT, page.join("\n").into_bytes());
    let result = fetch_with(
        &net,
        Limits::default(),
        json!({"url": "https://example.com/", "max_length": 5}),
    )
    .await;
    let text = text_of(&result);
    assert!(text.contains("line 4"));
    assert!(!text.contains("line 5"));
    assert!(text.contains("Showing 5 of 50 lines"));
    assert_eq!(result.details["truncated"], true);
}

#[tokio::test]
async fn a_line_limit_of_zero_or_less_means_the_default() {
    let page: Vec<String> = (0..2500).map(|i| format!("l{i}")).collect();
    let net = serving(TEXT, page.join("\n").into_bytes());
    for max_length in [json!(0), json!(-3), json!(null)] {
        let result = fetch_with(
            &net,
            Limits::default(),
            json!({"url": "https://example.com/", "max_length": max_length}),
        )
        .await;
        let text = text_of(&result);
        let (_, note) = text.rsplit_once('\n').unwrap();
        assert_eq!(
            note, "[Showing 2000 of 2500 lines. Content truncated at 2000 lines.]",
            "{max_length}"
        );
    }
}

#[tokio::test]
async fn a_long_page_is_cut_at_50kb_and_says_so() {
    let page: Vec<String> = (0..2000)
        .map(|i| format!("line {i:04} {}", "x".repeat(90)))
        .collect();
    let net = serving(TEXT, page.join("\n").into_bytes());
    let result = fetch(&net, "https://example.com/").await;
    let text = text_of(&result);
    let (shown, note) = text.rsplit_once('\n').unwrap();
    assert!(shown.starts_with("line 0000 "));
    assert!(shown.len() <= 50 * 1024);
    let pattern =
        regex::Regex::new(r"^\[Showing \d+ of 2000 lines\. Content truncated at 50\.0KB\.\]$")
            .unwrap();
    assert!(pattern.is_match(note), "{note}");
    assert_eq!(result.details["truncated"], true);
}

#[tokio::test]
async fn one_very_long_line_still_shows_its_beginning() {
    let mut page = vec![b'a'; 100_000];
    page.push(b'\n');
    page.extend(vec![b'b'; 100_000]);
    let net = serving(TEXT, page);
    let result = fetch(&net, "https://example.com/").await;
    let text = text_of(&result);
    let (shown, note) = text.rsplit_once('\n').unwrap();
    assert_eq!(shown, "a".repeat(50 * 1024));
    assert_eq!(
        note,
        "[The first line is 97.7KB; showing its first 50.0KB.]"
    );
    assert_eq!(result.details["truncated"], true);
}

#[tokio::test]
async fn the_cut_never_lands_inside_a_character() {
    let net = serving(TEXT, "\u{4e2d}".repeat(40_000).into_bytes());
    let result = fetch(&net, "https://example.com/").await;
    let text = text_of(&result);
    let (shown, _) = text.rsplit_once('\n').unwrap();
    assert_eq!(shown, "\u{4e2d}".repeat(50 * 1024 / 3));
}

#[tokio::test]
async fn a_body_cut_inside_a_character_is_still_text() {
    let net = serving(TEXT, "\u{4e2d}".repeat(400).into_bytes());
    let result = fetch_with(
        &net,
        limits(1000, 30_000),
        json!({"url": "https://example.com/"}),
    )
    .await;
    assert!(text_of(&result).starts_with(&"\u{4e2d}".repeat(333)));
    assert_eq!(result.details["truncated"], true);
}

#[tokio::test]
async fn a_success_status_is_content() {
    for status in [200, 201, 204, 299] {
        let net = Arc::new(
            FakeNet::new()
                .with_dns("example.com", &["93.184.216.34"])
                .with_handler(move |_, _| Ok(reply(status, TEXT, b""))),
        );
        let result = fetch(&net, "https://example.com/").await;
        assert_eq!(result.details["statusCode"], status);
    }
}

#[tokio::test]
async fn any_other_status_is_reported_as_an_error() {
    for status in [300, 304, 400, 404, 500, 599] {
        let net = Arc::new(
            FakeNet::new()
                .with_dns("example.com", &["93.184.216.34"])
                .with_handler(move |_, _| Ok(reply(status, TEXT, b"body"))),
        );
        let result = fetch(&net, "https://example.com/").await;
        assert_eq!(
            text_of(&result),
            format!("HTTP {status} fetching https://example.com/")
        );
        assert_eq!(result.details, Value::Null);
    }
}

#[tokio::test]
async fn html_is_reduced_to_text_whatever_the_case_of_its_type() {
    for content_type in [
        "text/html",
        "TEXT/HTML; charset=utf-8",
        "application/xhtml+xml",
    ] {
        let net = serving(content_type, b"<p>hello</p>".to_vec());
        assert_eq!(text_of(&fetch(&net, "https://example.com/").await), "hello");
    }
}

#[tokio::test]
async fn what_is_not_html_is_left_as_it_is() {
    for content_type in ["text/plain", "application/json", ""] {
        let net = serving(content_type, b"<p>hello</p>".to_vec());
        assert_eq!(
            text_of(&fetch(&net, "https://example.com/").await),
            "<p>hello</p>"
        );
    }
}

#[tokio::test]
async fn a_failure_is_reported_not_raised() {
    let net = Arc::new(
        FakeNet::new()
            .with_dns("example.com", &["93.184.216.34"])
            .with_handler(|_, _| {
                Err(NetError::Connect {
                    timeout: false,
                    message: "connection refused".into(),
                })
            }),
    );
    let result = fetch(&net, "https://example.com/").await;
    assert_eq!(
        text_of(&result),
        "Failed to fetch https://example.com/: connection refused"
    );
}

#[test]
fn a_missing_url_is_an_argument_error() {
    let net = Arc::new(FakeNet::new());
    let tool = FetchUrlTool::with_net(net, Limits::default());
    let error = tool.validate_arguments(json!({})).unwrap_err();
    assert_eq!(
        error,
        "1 validation error for FetchUrlParams\nurl\n  Field required [type=missing, input_value={}, input_type=dict]\n    For further information visit https://errors.pydantic.dev/2.14/v/missing"
    );
}

#[test]
fn the_tool_declares_itself_as_pi_python_does() {
    let tool = FetchUrlTool::new();
    assert_eq!(tool.name(), "fetch_url");
    assert_eq!(tool.label(), "Fetch URL");
    assert!(tool.description().contains("public http(s)"));
    let annotations = tool.annotations().unwrap();
    assert_eq!(annotations.read_only_hint, Some(true));
    assert_eq!(annotations.open_world_hint, Some(true));
    assert_eq!(tool.parameters()["required"], json!(["url"]));
}

#[test]
fn the_charset_parameter_is_found() {
    assert_eq!(
        charset_of("text/html; charset=UTF-8").as_deref(),
        Some("utf-8")
    );
    assert_eq!(
        charset_of("text/html;charset=\"gbk\"").as_deref(),
        Some("gbk")
    );
    assert_eq!(
        charset_of("text/html; Charset = 'x' ").as_deref(),
        Some("x")
    );
    assert_eq!(charset_of("text/html"), None);
    assert_eq!(charset_of(""), None);
}

// -- the real client, on loopback ------------------------------------------------------------

const OK_RESPONSE: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nhi";
const REDIRECT_RESPONSE: &[u8] = b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:9/never\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

/// A server on loopback that records each request head, and answers with `response` (or,
/// given `None`, reads the request and stays silent for a second).
async fn serve(response: Option<&'static [u8]>) -> (u16, Arc<Mutex<Vec<String>>>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let heads = Arc::new(Mutex::new(Vec::new()));
    let seen = heads.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let seen = seen.clone();
            tokio::spawn(async move {
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    if socket.read(&mut byte).await.unwrap_or(0) == 0 {
                        return;
                    }
                    head.push(byte[0]);
                }
                seen.lock_ignore_poison()
                    .push(String::from_utf8_lossy(&head).into_owned());
                match response {
                    Some(response) => {
                        let _ = socket.write_all(response).await;
                    }
                    None => tokio::time::sleep(Duration::from_secs(1)).await,
                }
            });
        }
    });
    (port, heads)
}

fn no_vars() -> Vars {
    Arc::new(Vec::new)
}

fn system(vars: Vars) -> SystemNet {
    SystemNet {
        vars,
        step: StepTimeouts::default(),
    }
}

fn direct(address: &str, named: bool) -> Route {
    Route {
        proxy: None,
        address: Some(address.parse().unwrap()),
        named,
    }
}

#[tokio::test]
async fn the_real_client_does_not_follow_a_redirect() {
    let (port, heads) = serve(Some(REDIRECT_RESPONSE)).await;
    let url = Url::parse(&format!("http://127.0.0.1:{port}/start")).unwrap();
    let reply = system(no_vars())
        .send(&url, &direct("127.0.0.1", false))
        .await
        .unwrap();
    assert_eq!(reply.status, 302);
    assert_eq!(reply.location.as_deref(), Some("http://127.0.0.1:9/never"));
    assert_eq!(heads.lock_ignore_poison().len(), 1);
}

#[tokio::test]
async fn a_proxy_is_sent_the_request_for_the_url() {
    let (port, heads) = serve(Some(OK_RESPONSE)).await;
    let url = Url::parse("http://example.com/x?y=1").unwrap();
    let route = Route {
        proxy: Some(format!("http://127.0.0.1:{port}")),
        address: None,
        named: false,
    };
    let reply = system(no_vars()).send(&url, &route).await.unwrap();
    assert_eq!(reply.status, 200);
    let head = heads.lock_ignore_poison()[0].clone();
    assert!(
        head.starts_with("GET http://example.com/x?y=1 HTTP/1.1\r\n"),
        "{head}"
    );
}

#[tokio::test]
async fn without_a_proxy_the_host_is_connected_to_and_asked_plainly() {
    let (port, heads) = serve(Some(OK_RESPONSE)).await;
    let url = Url::parse(&format!("http://127.0.0.1:{port}/x")).unwrap();
    let reply = system(no_vars())
        .send(&url, &direct("127.0.0.1", false))
        .await
        .unwrap();
    let (body, cut) = read_capped(reply.body, None, 100).await.unwrap();
    assert_eq!((body.as_slice(), cut), (&b"hi"[..], false));
    let head = heads.lock_ignore_poison()[0].to_lowercase();
    assert!(head.starts_with("get /x http/1.1\r\n"), "{head}");
    assert!(head.contains(&format!("user-agent: {}", USER_AGENT.to_lowercase())));
    assert!(head.contains("accept-encoding: identity"));
}

#[tokio::test]
async fn the_environment_is_not_asked_about_proxies() {
    // fetch_url picks the proxy itself, next to the address checks. A client that also read
    // HTTP_PROXY would send the request somewhere those checks did not look.
    let vars: Vars = Arc::new(|| {
        ["HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"]
            .iter()
            .map(|k| (k.to_string(), "http://127.0.0.1:9".to_string()))
            .collect()
    });
    let (port, _) = serve(Some(OK_RESPONSE)).await;
    let url = Url::parse(&format!("http://127.0.0.1:{port}/x")).unwrap();
    let reply = system(vars)
        .send(&url, &direct("127.0.0.1", false))
        .await
        .unwrap();
    assert_eq!(reply.status, 200);
}

#[tokio::test]
async fn a_server_that_does_not_answer_times_out() {
    let (port, _) = serve(None).await;
    let url = Url::parse(&format!("http://127.0.0.1:{port}/x")).unwrap();
    let net = SystemNet {
        vars: no_vars(),
        step: StepTimeouts {
            connect: Duration::from_millis(200),
            read: Duration::from_millis(200),
        },
    };
    match net.send(&url, &direct("127.0.0.1", false)).await {
        Err(NetError::Timeout(_)) => {}
        Err(other) => panic!("not a timeout: {other:?}"),
        Ok(reply) => panic!("an answer: {}", reply.status),
    }
}

#[tokio::test]
async fn a_closed_port_is_a_connect_error() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let url = Url::parse(&format!("http://127.0.0.1:{port}/x")).unwrap();
    match system(no_vars())
        .send(&url, &direct("127.0.0.1", false))
        .await
    {
        Err(NetError::Connect { timeout: false, .. }) => {}
        Err(other) => panic!("not a connect error: {other:?}"),
        Ok(reply) => panic!("an answer: {}", reply.status),
    }
}

#[tokio::test]
async fn a_pinned_request_connects_to_the_address_and_names_the_host() {
    // The name does not resolve anywhere: only the pinned address can be connected to.
    let (port, heads) = serve(Some(OK_RESPONSE)).await;
    let url = Url::parse(&format!("http://pinned.invalid:{port}/x")).unwrap();
    let reply = system(no_vars())
        .send(&url, &direct("127.0.0.1", true))
        .await
        .unwrap();
    assert_eq!(reply.status, 200);
    let head = heads.lock_ignore_poison()[0].to_lowercase();
    assert!(head.starts_with("get /x http/1.1\r\n"), "{head}");
    assert!(
        head.contains(&format!("host: pinned.invalid:{port}\r\n")),
        "{head}"
    );
}

#[tokio::test]
async fn a_pinned_tls_request_checks_the_certificate_for_the_name() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio_rustls::TlsAcceptor;
    use tokio_rustls::rustls::ServerConfig;
    use tokio_rustls::rustls::pki_types::pem::PemObject;
    use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};

    // The test CA of zycode-llm signed a certificate for 127.0.0.1 and "localhost".
    let fixtures =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../zycode-llm/tests/fixtures/tls");
    let certs: Vec<CertificateDer<'static>> =
        CertificateDer::pem_file_iter(fixtures.join("server.pem"))
            .unwrap()
            .map(Result::unwrap)
            .collect();
    let key = PrivateKeyDer::from_pem_file(fixtures.join("server.key")).unwrap();
    let config = ServerConfig::builder_with_provider(Arc::new(
        tokio_rustls::rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(certs, key)
    .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let names = Arc::new(Mutex::new(Vec::<Option<String>>::new()));
    let seen = names.clone();
    tokio::spawn(async move {
        loop {
            let (socket, _) = listener.accept().await.unwrap();
            let acceptor = acceptor.clone();
            let seen = seen.clone();
            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(socket).await else {
                    return;
                };
                seen.lock_ignore_poison()
                    .push(tls.get_ref().1.server_name().map(str::to_string));
                let mut buf = [0u8; 4096];
                let _ = tls.read(&mut buf).await;
                let _ = tls.write_all(OK_RESPONSE).await;
                let _ = tls.shutdown().await;
            });
        }
    });
    let ca = fixtures.join("ca.pem").to_string_lossy().into_owned();
    let vars: Vars = Arc::new(move || vec![("SSL_CERT_FILE".to_string(), ca.clone())]);
    let net = system(vars);

    // Pinned to 127.0.0.1, presenting "localhost": the certificate is checked for the name.
    let url = Url::parse(&format!("https://localhost:{port}/")).unwrap();
    let reply = net.send(&url, &direct("127.0.0.1", true)).await.unwrap();
    assert_eq!(reply.status, 200);
    assert_eq!(
        names.lock_ignore_poison().as_slice(),
        &[Some("localhost".to_string())]
    );

    // A name the certificate does not cover is refused, though the address is the same.
    let url = Url::parse(&format!("https://pinned.invalid:{port}/")).unwrap();
    assert!(net.send(&url, &direct("127.0.0.1", true)).await.is_err());
}
