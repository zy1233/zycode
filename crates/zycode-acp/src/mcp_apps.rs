//! The page server of MCP Apps: it shows the page of one tool call to the user (register item
//! X17; the client side of the extension is `zycode_mcp::apps`).
//!
//! Each open app has two listeners on `127.0.0.1`, on ports that the system picks:
//!
//! ```text
//! http://127.0.0.1:P1/<key>/      the host page (ours): frames the app and speaks the protocol
//! http://127.0.0.1:P1/<key>/rpc   what the host page asks the engine: tools/call, resources/read
//! http://127.0.0.1:P2/<key>/      the app's page (from the MCP server), another origin
//! ```
//!
//! What keeps an app in its box:
//!
//! - The app's page has the `Content-Security-Policy` of what its server declared, as a header,
//!   so its HTML cannot loosen it (`AppCsp::header`).
//! - The host page has `frame-src <origin of the app>`. The browser checks it for each navigation
//!   of the frame, so an app that sends its own frame to another address (which its own policy
//!   does not stop) goes nowhere: GHSA-h9j8-vj8g-v3gg.
//! - The two origins differ, so the app cannot read the host page or its key. The frame is in a
//!   sandbox with no popups and no navigation of the top page.
//! - Each request needs the key in its path (256 random bits, one for each listener) and the
//!   right `Host`, so another page of the browser, or a name that points at 127.0.0.1, gets
//!   nothing. `rpc` also wants the `Origin` of the host page.
//! - A tool call of an app goes through the permission check of the session ([`AppHost`]).
//!
//! The listeners end with [`AppServers::close`], [`AppServers::close_all`], or when more than
//! [`MAX_OPEN`] apps are open (the oldest one ends).

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;
use zycode_core::sync::LockExt as _;
use zycode_mcp::AppCall;
use zycode_mcp::apps::{APPS_PROTOCOL_VERSION, AppResource};

/// How many apps of one session can be open at a time.
pub const MAX_OPEN: usize = 16;
const MAX_HEAD_BYTES: usize = 16 * 1024;
const MAX_BODY_BYTES: usize = 4 * 1024 * 1024;
/// How long a request may take to arrive.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// The calls of one app that can run (or wait for the user) at a time.
const MAX_CALLS_AT_A_TIME: usize = 8;

/// What frames the host page in a chat view of VS Code: the web view, and the window around it.
const VSCODE_ANCESTORS: &str = "vscode-webview: vscode-file:";

const HOST_PAGE: &str = include_str!("mcp_apps.html");
const HOST_SCRIPT: &str = include_str!("mcp_apps.js");

/// What an app may ask of its session.
#[async_trait]
pub trait AppHost: Send + Sync {
    /// Call `tool` of the server of `app`, after the permission check: the raw result, or a
    /// sentence that says why not.
    async fn call_tool(
        &self,
        app: &AppCall,
        tool: &str,
        arguments: Value,
        signal: &CancellationToken,
    ) -> Result<Value, String>;
}

/// How the client shows the page (`pi/session/mcp_app_open`).
#[derive(Debug, Clone, Default)]
pub struct Look {
    /// `light` or `dark`.
    pub theme: Option<String>,
    /// A BCP 47 language tag.
    pub locale: Option<String>,
    /// The page opens in the user's own browser. The app then gets a host name of its own
    /// (`app-<random>.localhost`, which browsers send to this computer): cookies do not know
    /// ports, so on `127.0.0.1` it would see those of the user's other local pages.
    pub browser: bool,
    /// The page opens in a frame of a VS Code web view, which may frame it then. The page talks
    /// to that view with `postMessage`.
    pub vscode: bool,
}

impl Look {
    pub fn from_params(params: &Value) -> Self {
        let text = |key: &str| params.get(key).and_then(Value::as_str);
        let vscode = text("embed") == Some("vscode");
        Self {
            theme: text("theme")
                .filter(|t| matches!(*t, "light" | "dark"))
                .map(str::to_string),
            locale: text("locale")
                .filter(|l| {
                    (1..=35).contains(&l.len())
                        && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                })
                .map(str::to_string),
            browser: params.get("browser").and_then(Value::as_bool) == Some(true) && !vscode,
            vscode,
        }
    }
}

/// An app that was opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenedApp {
    pub id: String,
    pub url: String,
    /// The page inside. A client that shows the pages of another computer forwards its port too.
    pub app_url: String,
    pub prefers_border: Option<bool>,
}

/// The open apps of one session.
#[derive(Default)]
pub struct AppServers {
    open: Mutex<VecDeque<(String, CancellationToken)>>,
}

impl Drop for AppServers {
    fn drop(&mut self) {
        self.close_all();
    }
}

impl AppServers {
    /// Serve the page of `call`.
    pub async fn open(
        &self,
        host: Arc<dyn AppHost>,
        tool_call_id: &str,
        call: AppCall,
        page: AppResource,
        look: Look,
    ) -> std::io::Result<OpenedApp> {
        let host_listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let app_listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let host_port = host_listener.local_addr()?.port();
        let app_port = app_listener.local_addr()?.port();
        let (id, host_key, app_key) = (random_key(), random_key(), random_key());
        let host_name = format!("127.0.0.1:{host_port}");
        let app_name = if look.browser {
            format!("app-{}.localhost:{app_port}", &id[..16])
        } else {
            format!("127.0.0.1:{app_port}")
        };
        let host_origin = format!("http://{host_name}");
        let app_origin = format!("http://{app_name}");
        let app_url = format!("{app_origin}/{app_key}/");
        let prefers_border = page.prefers_border;
        let ancestors = if look.vscode {
            format!("{host_origin} {VSCODE_ANCESTORS}")
        } else {
            host_origin.clone()
        };
        let app_page = Arc::new(AppPage {
            name: app_name,
            path: format!("/{app_key}/"),
            csp: page.csp.header(&ancestors),
            html: page.html,
        });
        let config = host_config(tool_call_id, &call, &look, &host_key, &app_origin, &app_url);
        let stop = CancellationToken::new();
        let host_page = Arc::new(HostPage {
            name: host_name,
            origin: host_origin.clone(),
            path: format!("/{host_key}/"),
            rpc_path: format!("/{host_key}/rpc"),
            app_origin,
            ancestors: if look.vscode {
                VSCODE_ANCESTORS
            } else {
                "'none'"
            },
            config,
            call,
            host,
            slots: tokio::sync::Semaphore::new(MAX_CALLS_AT_A_TIME),
            stop: stop.clone(),
        });
        {
            let mut open = self.open.lock_ignore_poison();
            open.push_back((id.clone(), stop.clone()));
            while open.len() > MAX_OPEN {
                if let Some((_, oldest)) = open.pop_front() {
                    oldest.cancel();
                }
            }
        }
        zycode_core::panic_scope::spawn(serve(app_listener, stop.clone(), move |request| {
            let page = app_page.clone();
            async move { page.answer(&request) }
        }));
        zycode_core::panic_scope::spawn(serve(host_listener, stop, move |request| {
            let page = host_page.clone();
            async move { page.answer(request).await }
        }));
        Ok(OpenedApp {
            id,
            url: format!("{host_origin}/{host_key}/"),
            app_url,
            prefers_border,
        })
    }

    /// End one app. `false`: it was not open.
    pub fn close(&self, id: &str) -> bool {
        let mut open = self.open.lock_ignore_poison();
        let Some(index) = open.iter().position(|(open_id, _)| open_id == id) else {
            return false;
        };
        if let Some((_, stop)) = open.remove(index) {
            stop.cancel();
        }
        true
    }

    /// End every app (the session is over, or bound again).
    pub fn close_all(&self) {
        for (_, stop) in self.open.lock_ignore_poison().drain(..) {
            stop.cancel();
        }
    }
}

/// 256 random bits as hex (two version 4 UUIDs hold 122 bits each; three give more than enough).
fn random_key() -> String {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    for _ in 0..3 {
        hash.update(uuid::Uuid::new_v4().as_bytes());
    }
    hex::encode(hash.finalize())
}

/// What the script of the host page knows (`mcp_apps.js`).
fn host_config(
    tool_call_id: &str,
    call: &AppCall,
    look: &Look,
    host_key: &str,
    app_origin: &str,
    app_url: &str,
) -> Value {
    let info = call.connection.tool(&call.tool);
    let mut tool = json!({
        "name": call.tool,
        "inputSchema": info.as_ref().map(|i| i.input_schema.clone()).unwrap_or_else(|| json!({"type": "object"})),
    });
    if let Some(description) = info.and_then(|i| i.description) {
        tool["description"] = description.into();
    }
    let mut context = json!({
        "displayMode": "inline",
        "availableDisplayModes": ["inline"],
        "platform": "desktop",
        "userAgent": "zycode",
        "toolInfo": {"id": tool_call_id, "tool": tool},
    });
    if let Some(theme) = &look.theme {
        context["theme"] = theme.as_str().into();
    }
    if let Some(locale) = &look.locale {
        context["locale"] = locale.as_str().into();
    }
    json!({
        "key": host_key,
        "rpcPath": format!("/{host_key}/rpc"),
        "appOrigin": app_origin,
        "appUrl": app_url,
        "embedded": look.vscode,
        "protocolVersion": APPS_PROTOCOL_VERSION,
        "hostInfo": {"name": "zycode", "version": env!("CARGO_PKG_VERSION")},
        "hostContext": context,
        "arguments": call.arguments,
        "result": call.result,
    })
}

// -- the two pages --------------------------------------------------------------------------

/// The page of the MCP server.
struct AppPage {
    name: String,
    path: String,
    csp: String,
    html: String,
}

impl AppPage {
    fn answer(&self, request: &Request) -> Response {
        if !request.is_for(&self.name) || request.method != "GET" || request.path != self.path {
            return Response::plain("404 Not Found", "Not found");
        }
        Response {
            status: "200 OK",
            headers: vec![
                ("content-type", "text/html; charset=utf-8".into()),
                ("content-security-policy", self.csp.clone()),
                ("permissions-policy", PERMISSIONS_POLICY.into()),
                ("x-dns-prefetch-control", "off".into()),
            ],
            body: self.html.clone().into_bytes(),
        }
    }
}

/// An app gets no device of the user, whatever it declares.
const PERMISSIONS_POLICY: &str = "camera=(), microphone=(), geolocation=(), display-capture=(), \
clipboard-read=(), clipboard-write=(), usb=(), serial=(), hid=(), midi=(), payment=(), \
publickey-credentials-get=()";

/// The page that frames it.
struct HostPage {
    name: String,
    origin: String,
    path: String,
    rpc_path: String,
    app_origin: String,
    /// `frame-ancestors` of this page.
    ancestors: &'static str,
    config: Value,
    call: AppCall,
    host: Arc<dyn AppHost>,
    slots: tokio::sync::Semaphore,
    stop: CancellationToken,
}

impl HostPage {
    async fn answer(&self, request: Request) -> Response {
        if !request.is_for(&self.name) {
            return Response::plain("404 Not Found", "Not found");
        }
        if request.method == "GET" && request.path == self.path {
            return self.page();
        }
        if request.method == "POST" && request.path == self.rpc_path {
            if request.header("origin") != Some(self.origin.as_str()) {
                return Response::plain("403 Forbidden", "Forbidden");
            }
            let Ok(message) = serde_json::from_slice::<Value>(&request.body) else {
                return Response::plain("400 Bad Request", "Bad request");
            };
            let answer = match self.rpc(&message).await {
                Ok(result) => json!({"result": result}),
                Err((code, text)) => json!({"error": {"code": code, "message": text}}),
            };
            return Response {
                status: "200 OK",
                headers: vec![("content-type", "application/json".into())],
                body: answer.to_string().into_bytes(),
            };
        }
        Response::plain("404 Not Found", "Not found")
    }

    fn page(&self) -> Response {
        let nonce = random_key();
        // In a `script` element, `<` could end it.
        let config = self.config.to_string().replace('<', "\\u003c");
        let body = HOST_PAGE
            .replace("{{NONCE}}", &nonce)
            .replace("{{SCRIPT}}", HOST_SCRIPT)
            .replace("{{CONFIG}}", &config);
        let csp = format!(
            "default-src 'none'; script-src 'nonce-{nonce}'; style-src 'nonce-{nonce}'; \
             connect-src 'self'; frame-src {}; base-uri 'none'; form-action 'none'; \
             object-src 'none'; frame-ancestors {}",
            self.app_origin, self.ancestors
        );
        Response {
            status: "200 OK",
            headers: vec![
                ("content-type", "text/html; charset=utf-8".into()),
                ("content-security-policy", csp),
                ("permissions-policy", PERMISSIONS_POLICY.into()),
            ],
            body: body.into_bytes(),
        }
    }

    async fn rpc(&self, message: &Value) -> Result<Value, (i64, String)> {
        let method = message.get("method").and_then(Value::as_str).unwrap_or("");
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        let text = |key: &str| {
            params
                .get(key)
                .and_then(Value::as_str)
                .map(str::to_string)
                .ok_or((-32602, format!("{key} is required")))
        };
        let Ok(_slot) = self.slots.try_acquire() else {
            return Err((-32000, "Too many calls at a time".into()));
        };
        match method {
            "tools/call" => {
                let tool = text("name")?;
                let arguments = match params.get("arguments") {
                    None | Some(Value::Null) => json!({}),
                    Some(arguments) if arguments.is_object() => arguments.clone(),
                    Some(_) => return Err((-32602, "arguments must be an object".into())),
                };
                self.host
                    .call_tool(&self.call, &tool, arguments, &self.stop)
                    .await
                    .map_err(|text| (-32000, text))
            }
            "resources/read" => {
                let uri = text("uri")?;
                self.call
                    .connection
                    .read_resource(&uri, &self.stop)
                    .await
                    .map_err(|text| (-32000, text))
            }
            _ => Err((-32601, "Method not found".into())),
        }
    }
}

// -- HTTP -----------------------------------------------------------------------------------

struct Request {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(String::as_str)
    }

    /// The request names this server (`Host`), so no other name points at it.
    fn is_for(&self, name: &str) -> bool {
        self.header("host")
            .is_some_and(|host| host.eq_ignore_ascii_case(name))
    }
}

struct Response {
    status: &'static str,
    headers: Vec<(&'static str, String)>,
    body: Vec<u8>,
}

impl Response {
    fn plain(status: &'static str, text: &str) -> Self {
        Self {
            status,
            headers: vec![("content-type", "text/plain; charset=utf-8".into())],
            body: text.as_bytes().to_vec(),
        }
    }
}

/// Answer one request on each connection, until `stop`.
async fn serve<F, Fut>(listener: TcpListener, stop: CancellationToken, answer: F)
where
    F: Fn(Request) -> Fut + Clone + Send + Sync + 'static,
    Fut: std::future::Future<Output = Response> + Send + 'static,
{
    loop {
        let accepted = tokio::select! {
            _ = stop.cancelled() => return,
            accepted = listener.accept() => accepted,
        };
        let Ok((stream, _)) = accepted else {
            // Out of file handles, say: do not spin.
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        let (stop, answer) = (stop.clone(), answer.clone());
        zycode_core::panic_scope::spawn(async move {
            tokio::select! {
                _ = stop.cancelled() => {}
                _ = connection(stream, answer) => {}
            }
        });
    }
}

async fn connection<F, Fut>(mut stream: TcpStream, answer: F)
where
    F: Fn(Request) -> Fut,
    Fut: std::future::Future<Output = Response>,
{
    let response = match tokio::time::timeout(REQUEST_TIMEOUT, read_request(&mut stream)).await {
        Ok(Ok(request)) => answer(request).await,
        Ok(Err(Some(status))) => Response::plain(status, status),
        // Nothing came, or not in time.
        Ok(Err(None)) | Err(_) => return,
    };
    let mut head = format!(
        "HTTP/1.1 {}\r\ncontent-length: {}\r\nconnection: close\r\ncache-control: no-store\r\n\
         x-content-type-options: nosniff\r\nreferrer-policy: no-referrer\r\n",
        response.status,
        response.body.len()
    );
    for (name, value) in &response.headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    let _ = stream.write_all(head.as_bytes()).await;
    let _ = stream.write_all(&response.body).await;
    let _ = stream.shutdown().await;
}

/// `Err(Some(status))`: a request that is not taken; `Err(None)`: the connection ended.
async fn read_request(stream: &mut TcpStream) -> Result<Request, Option<&'static str>> {
    const BAD: Option<&str> = Some("400 Bad Request");
    let mut data = Vec::new();
    let mut chunk = [0u8; 8192];
    let head_end = loop {
        if let Some(at) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            break at;
        }
        if data.len() > MAX_HEAD_BYTES {
            return Err(Some("431 Request Header Fields Too Large"));
        }
        let read = stream.read(&mut chunk).await.map_err(|_| None)?;
        if read == 0 {
            return Err(None);
        }
        data.extend_from_slice(&chunk[..read]);
    };
    let head = std::str::from_utf8(&data[..head_end]).map_err(|_| BAD)?;
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or("").split(' ');
    let (Some(method), Some(target)) = (first.next(), first.next()) else {
        return Err(BAD);
    };
    let path = target.split(['?', '#']).next().unwrap_or("").to_string();
    let method = method.to_string();
    let mut headers = HashMap::new();
    for line in lines {
        let (name, value) = line.split_once(':').ok_or(BAD)?;
        // Two `Host` lines, say: which one counts is unclear, so neither does.
        if headers
            .insert(name.to_ascii_lowercase(), value.trim().to_string())
            .is_some()
            && matches!(
                name.to_ascii_lowercase().as_str(),
                "host" | "origin" | "content-length"
            )
        {
            return Err(BAD);
        }
    }
    if headers.contains_key("transfer-encoding") {
        return Err(Some("411 Length Required"));
    }
    let length: usize = match headers.get("content-length") {
        None => 0,
        Some(text) => text.parse().map_err(|_| BAD)?,
    };
    if length > MAX_BODY_BYTES {
        return Err(Some("413 Content Too Large"));
    }
    let mut body = data.split_off(head_end + 4);
    body.truncate(length);
    let have = body.len();
    body.resize(length, 0);
    stream
        .read_exact(&mut body[have..])
        .await
        .map_err(|_| None)?;
    Ok(Request {
        method,
        path,
        headers,
        body,
    })
}
