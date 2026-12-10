//! How `fetch_url` reaches a host: the system resolver, the proxy of the environment, and one
//! HTTP request at a time (`fetch_url.py` `_resolve`, `_proxy_for`, `_make_client`, `_request`).

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use futures::StreamExt;
use futures::stream::BoxStream;
use url::{Host, Url};
use zycode_llm::http::{ca_from_env, error_chain};

/// The `User-Agent` of `fetch_url` (the same as `pi-python`'s).
pub const USER_AGENT: &str = "pi-python/0.1 (web-access extension)";

/// How one request gets to its host (`_Route`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    /// Send it through this proxy.
    pub proxy: Option<String>,
    /// Connect here instead of to the URL's host.
    pub address: Option<IpAddr>,
    /// The address was looked up for the URL's name: present the name (in `Host` and as the
    /// TLS server name).
    pub named: bool,
}

/// Why a request did not give an answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetError {
    /// No connection was made: the next address of the name may still work.
    Connect {
        timeout: bool,
        message: String,
    },
    /// A step took longer than its time limit.
    Timeout(String),
    Failed(String),
}

/// The head of an answer, and its body as it arrives.
pub struct Reply {
    pub status: u16,
    pub content_type: String,
    pub location: Option<String>,
    pub content_encoding: Option<String>,
    pub body: BoxStream<'static, Result<Bytes, NetError>>,
}

/// The network as `fetch_url` sees it. Tests put a fake one in its place.
#[async_trait]
pub trait Net: Send + Sync {
    /// The distinct addresses of `host`, in the order the resolver gives them.
    async fn resolve(&self, host: &str, port: u16) -> Result<Vec<IpAddr>, String>;
    /// The proxy for a URL of `scheme` on `host`, if the environment names one and does not
    /// bypass it for that host.
    fn proxy_for(&self, scheme: &str, host: &str) -> Option<String>;
    /// One GET request, without following a redirect.
    async fn send(&self, url: &Url, route: &Route) -> Result<Reply, NetError>;
}

/// The environment variables, read when they are needed.
pub type Vars = Arc<dyn Fn() -> Vec<(String, String)> + Send + Sync>;

pub fn process_vars() -> Vars {
    Arc::new(|| {
        std::env::vars_os()
            .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
            .collect()
    })
}

/// `urllib.request.getproxies_environment`: `<scheme>_proxy` in any case, the lowercase name
/// winning; an empty lowercase one removes the entry. Under CGI (`REQUEST_METHOD` set)
/// `HTTP_PROXY` is not trusted.
pub fn env_proxies(vars: &[(String, String)]) -> HashMap<String, String> {
    let mut proxies = HashMap::new();
    for (name, value) in vars {
        let lower = name.to_lowercase();
        if !value.is_empty() && lower.ends_with("_proxy") {
            proxies.insert(lower[..lower.len() - 6].to_string(), value.clone());
        }
    }
    if vars.iter().any(|(name, _)| name == "REQUEST_METHOD") {
        proxies.remove("http");
    }
    for (name, value) in vars {
        if name.ends_with("_proxy") {
            let lower = name.to_lowercase();
            let key = lower[..lower.len() - 6].to_string();
            if value.is_empty() {
                proxies.remove(&key);
            } else {
                proxies.insert(key, value.clone());
            }
        }
    }
    proxies
}

/// `urllib.request.proxy_bypass_environment`: whether `no_proxy` names `host` (or a domain it
/// is in).
pub fn proxy_bypass(proxies: &HashMap<String, String>, host: &str) -> bool {
    let Some(no_proxy) = proxies.get("no") else {
        return false;
    };
    if no_proxy == "*" {
        return true;
    }
    let host = host.to_lowercase();
    let hostonly = split_port(&host);
    for name in no_proxy.split(',') {
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        let name = name.trim_start_matches('.').to_lowercase();
        if hostonly == name || host == name {
            return true;
        }
        let dotted = format!(".{name}");
        if hostonly.ends_with(&dotted) || host.ends_with(&dotted) {
            return true;
        }
    }
    false
}

/// `urllib.parse._splitport`: the host without a `:<digits>` port at the end.
fn split_port(host: &str) -> &str {
    match host.rfind(':') {
        Some(i) if host[i + 1..].bytes().all(|b| b.is_ascii_digit()) => &host[..i],
        _ => host,
    }
}

/// `_proxy_for`: the proxy for the scheme, else the one for all schemes, unless bypassed.
pub fn proxy_for_vars(vars: &[(String, String)], scheme: &str, host: &str) -> Option<String> {
    let proxies = env_proxies(vars);
    let proxy = proxies
        .get(scheme)
        .or_else(|| proxies.get("all"))
        .filter(|p| !p.is_empty())?;
    if proxy_bypass(&proxies, host) {
        return None;
    }
    Some(proxy.clone())
}

/// The host of `url` as the proxy rules see it (an IPv6 address without brackets).
pub fn host_text(url: &Url) -> String {
    match url.host() {
        Some(Host::Domain(name)) => name.to_string(),
        Some(Host::Ipv4(ip)) => ip.to_string(),
        Some(Host::Ipv6(ip)) => ip.to_string(),
        None => String::new(),
    }
}

/// The time limit of each step (httpx `Timeout(10.0, read=20.0)`).
#[derive(Debug, Clone, Copy)]
pub struct StepTimeouts {
    pub connect: Duration,
    pub read: Duration,
}

impl Default for StepTimeouts {
    fn default() -> Self {
        Self {
            connect: Duration::from_secs(10),
            read: Duration::from_secs(20),
        }
    }
}

/// The real network.
pub struct SystemNet {
    pub vars: Vars,
    pub step: StepTimeouts,
}

impl SystemNet {
    pub fn new() -> Self {
        Self {
            vars: process_vars(),
            step: StepTimeouts::default(),
        }
    }

    /// A client for one request. It reads no proxy of its own (the proxy is chosen next to the
    /// address checks) and follows no redirect. It trusts `SSL_CERT_FILE` / `SSL_CERT_DIR` as
    /// the model client does.
    pub fn client(&self, url: &Url, route: &Route) -> Result<reqwest::Client, NetError> {
        let vars = (self.vars)();
        let get = |name: &str| vars.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());
        let mut builder = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(self.step.connect)
            .read_timeout(self.step.read)
            .pool_max_idle_per_host(0);
        if let Some(certs) = ca_from_env(get) {
            builder = builder.tls_built_in_root_certs(false);
            for cert in certs {
                builder = builder.add_root_certificate(cert);
            }
        }
        builder = match &route.proxy {
            Some(proxy) => builder.proxy(
                reqwest::Proxy::all(proxy.as_str())
                    .map_err(|e| NetError::Failed(error_chain(&e)))?,
            ),
            None => builder.no_proxy(),
        };
        if let (Some(address), true) = (route.address, route.named) {
            let port = url.port_or_known_default().unwrap_or(0);
            builder = builder.dns_resolver(Arc::new(Pinned {
                name: url.host_str().unwrap_or_default().to_ascii_lowercase(),
                address: SocketAddr::new(address, port),
            }));
        }
        builder
            .build()
            .map_err(|e| NetError::Failed(error_chain(&e)))
    }
}

impl Default for SystemNet {
    fn default() -> Self {
        Self::new()
    }
}

/// The resolver of a pinned request: the name that was checked gives the address that was
/// checked, and no other name is looked up, so there is no second lookup for a hostile DNS
/// server to answer differently.
struct Pinned {
    name: String,
    address: SocketAddr,
}

impl reqwest::dns::Resolve for Pinned {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let result: Result<reqwest::dns::Addrs, Box<dyn std::error::Error + Send + Sync>> =
            if name.as_str().eq_ignore_ascii_case(&self.name) {
                Ok(Box::new(std::iter::once(self.address)))
            } else {
                Err(format!(
                    "{} is not looked up: only the checked address is used",
                    name.as_str()
                )
                .into())
            };
        Box::pin(std::future::ready(result))
    }
}

fn classify(error: reqwest::Error) -> NetError {
    let message = error_chain(&error);
    if error.is_connect() {
        NetError::Connect {
            timeout: error.is_timeout(),
            message,
        }
    } else if error.is_timeout() {
        NetError::Timeout(message)
    } else {
        NetError::Failed(message)
    }
}

fn header(response: &reqwest::Response, name: &str) -> Option<String> {
    response
        .headers()
        .get(name)
        .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned())
}

#[async_trait]
impl Net for SystemNet {
    async fn resolve(&self, host: &str, port: u16) -> Result<Vec<IpAddr>, String> {
        let found = tokio::net::lookup_host((host, port))
            .await
            .map_err(|e| e.to_string())?;
        let mut addresses = Vec::new();
        for address in found {
            if !addresses.contains(&address.ip()) {
                addresses.push(address.ip());
            }
        }
        Ok(addresses)
    }

    fn proxy_for(&self, scheme: &str, host: &str) -> Option<String> {
        proxy_for_vars(&(self.vars)(), scheme, host)
    }

    async fn send(&self, url: &Url, route: &Route) -> Result<Reply, NetError> {
        let client = self.client(url, route)?;
        let response = client
            .get(url.clone())
            .header(reqwest::header::USER_AGENT, USER_AGENT)
            .header(reqwest::header::ACCEPT_ENCODING, "identity")
            .send()
            .await
            .map_err(classify)?;
        Ok(Reply {
            status: response.status().as_u16(),
            content_type: header(&response, "content-type").unwrap_or_default(),
            location: header(&response, "location"),
            content_encoding: header(&response, "content-encoding"),
            body: response
                .bytes_stream()
                .map(|chunk| chunk.map_err(classify))
                .boxed(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn the_lowercase_name_wins_and_an_empty_one_removes() {
        let p = env_proxies(&vars(&[
            ("HTTPS_PROXY", "http://upper:1"),
            ("https_proxy", "http://lower:2"),
            ("HTTP_PROXY", "http://upper:3"),
            ("http_proxy", ""),
        ]));
        assert_eq!(p.get("https").map(String::as_str), Some("http://lower:2"));
        assert_eq!(p.get("http"), None);
    }

    #[test]
    fn under_cgi_http_proxy_is_not_trusted() {
        let p = env_proxies(&vars(&[
            ("HTTP_PROXY", "http://x:1"),
            ("REQUEST_METHOD", "GET"),
        ]));
        assert_eq!(p.get("http"), None);
    }

    #[test]
    fn no_proxy_names_hosts_and_domains() {
        let v = vars(&[
            ("https_proxy", "http://p:1"),
            ("no_proxy", " .Example.com, other.org ,"),
        ]);
        assert_eq!(proxy_for_vars(&v, "https", "example.com"), None);
        assert_eq!(proxy_for_vars(&v, "https", "a.example.com"), None);
        assert_eq!(proxy_for_vars(&v, "https", "other.org"), None);
        assert_eq!(
            proxy_for_vars(&v, "https", "notexample.com").as_deref(),
            Some("http://p:1")
        );
        assert_eq!(proxy_for_vars(&v, "http", "x.net"), None);
        let all = vars(&[("ALL_PROXY", "http://a:1"), ("NO_PROXY", "*")]);
        assert_eq!(proxy_for_vars(&all, "http", "x.net"), None);
        let all = vars(&[("ALL_PROXY", "http://a:1")]);
        assert_eq!(
            proxy_for_vars(&all, "http", "x.net").as_deref(),
            Some("http://a:1")
        );
    }
}
