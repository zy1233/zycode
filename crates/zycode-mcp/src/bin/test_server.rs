//! A small MCP server for the tests of `zycode-mcp` and `pi-rust` (the Rust twin of
//! `packages/pi-mcp/tests/mock_server.py`).
//!
//! ```text
//! zycode-mcp-test-server              stdio (the way a client starts it)
//! zycode-mcp-test-server http PORT    Streamable HTTP on 127.0.0.1:PORT (/mcp)
//! zycode-mcp-test-server sse PORT     SSE on 127.0.0.1:PORT (/sse)
//! zycode-mcp-test-server --init-error TEXT
//!                                     stdio; `initialize` gets a JSON-RPC error with TEXT
//! ```
//!
//! With PORT 0 the system picks the port; the first line on stdout is `listening on
//! 127.0.0.1:<port>`. The tools are written for the tests: each one gives a test something to
//! look at. The environment can ask more of the server:
//!
//! - `PI_MCP_TEST_PID_FILE`: write the process id to this file
//! - `PI_MCP_TEST_NEED_FILE`: end with exit code 1 unless this file exists
//! - `PI_MCP_TEST_EXIT`: end with exit code 2 after a line on stderr
//! - `PI_MCP_TEST_START_DELAY`: wait this many seconds before the server starts
//! - `PI_MCP_TEST_PAGE_SIZE`: give `tools/list` in pages of this many tools
//! - `PI_MCP_TEST_HTTP_SSE`: (http) answer each request with an event stream, not JSON
//! - `PI_MCP_TEST_HTTP_SESSION`: (http) give a session id, and want it on each request
//! - `PI_MCP_TEST_APPS`: add the tools and the page of the MCP Apps tests
//! - `PI_MCP_TEST_DELETE_FILE`: (http) write this file when the client ends the session

use std::collections::HashMap;
use std::io::Write as _;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use zycode_core::sync::LockExt as _;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

/// The headers of the HTTP request that carries a call (`None`: stdio).
type Headers = Option<HashMap<String, String>>;

fn schema(properties: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": properties, "required": required})
}

fn tools() -> Vec<Value> {
    let none = || schema(json!({}), &[]);
    let text = |name: &str| schema(json!({name: {"type": "string"}}), &[name]);
    vec![
        json!({"name": "echo", "description": "Give the text back.", "inputSchema": text("text")}),
        json!({"name": "add", "description": "Add two numbers.",
               "inputSchema": schema(json!({"a": {"type": "integer"}, "b": {"type": "integer"}}), &["a", "b"]),
               "outputSchema": schema(json!({"result": {"type": "integer"}}), &["result"])}),
        json!({"name": "slow", "description": "Answer after some seconds.",
               "inputSchema": schema(json!({"seconds": {"type": "number"}}), &["seconds"])}),
        json!({"name": "fail", "description": "Fail with the message (an MCP ``isError`` result).",
               "inputSchema": text("message")}),
        json!({"name": "big", "description": "A text of this many characters.",
               "inputSchema": schema(json!({"size": {"type": "integer"}}), &["size"])}),
        json!({"name": "readonly", "description": "A tool that says it only reads.", "inputSchema": none(),
               "annotations": {"readOnlyHint": true}}),
        json!({"name": "env_names", "description": "The names of the environment variables of this process, sorted, one per line.",
               "inputSchema": none()}),
        json!({"name": "env_value", "description": "The value of an environment variable, or <unset>.",
               "inputSchema": text("name")}),
        json!({"name": "header", "description": "A header of the HTTP request that carries this call, or <unset>.",
               "inputSchema": text("name")}),
        json!({"name": "pid", "description": "The process id of this server.", "inputSchema": none()}),
        json!({"name": "cwd", "description": "The working directory of this server.", "inputSchema": none()}),
        json!({"name": "crash", "description": "End the process at once, without an answer.", "inputSchema": none()}),
        json!({"name": "structured", "description": "Only ``structuredContent``: no text.", "inputSchema": none()}),
        json!({"name": "image", "description": "A one-pixel picture.", "inputSchema": none()}),
        json!({"name": "noisy", "description": "Write a line to stderr.", "inputSchema": none()}),
        json!({"name": "bash", "description": "A tool that has the name of a built-in tool.", "inputSchema": none()}),
        json!({"name": "no_structure", "description": "Has an output schema, gives no structured content.",
               "inputSchema": none(), "outputSchema": schema(json!({"result": {"type": "string"}}), &["result"])}),
        json!({"name": "terminate", "description": "(http) Forget the session: the next request gets 404.",
               "inputSchema": none()}),
    ]
}

/// The tools of the MCP Apps tests (`PI_MCP_TEST_APPS`).
fn app_tools() -> Vec<Value> {
    let page = "ui://mock/chart";
    vec![
        json!({"name": "chart", "description": "Show a chart.",
               "inputSchema": schema(json!({"title": {"type": "string"}}), &["title"]),
               "_meta": {"ui": {"resourceUri": page}}}),
        json!({"name": "refresh", "description": "For the page only.",
               "inputSchema": schema(json!({"n": {"type": "integer"}}), &[]),
               "_meta": {"ui": {"visibility": ["app"]}}}),
        json!({"name": "refresh_quietly", "description": "For the page only; it only reads.",
               "inputSchema": schema(json!({}), &[]), "annotations": {"readOnlyHint": true},
               "_meta": {"ui": {"visibility": ["app"]}}}),
        json!({"name": "model_only", "description": "Not for the page.",
               "inputSchema": schema(json!({}), &[]),
               "_meta": {"ui": {"visibility": ["model"]}}}),
        json!({"name": "no_page", "description": "Its page is not there.",
               "inputSchema": schema(json!({}), &[]),
               "_meta": {"ui": {"resourceUri": "ui://mock/missing"}}}),
        json!({"name": "client_capabilities", "description": "What the client said in initialize.",
               "inputSchema": schema(json!({}), &[])}),
    ]
}

/// The page of `chart`.
const PAGE: &str = "<!doctype html><title>chart</title><p id=chart>chart";

fn text_result(text: impl Into<String>) -> Value {
    json!({"content": [{"type": "text", "text": text.into()}], "isError": false})
}

fn error_result(text: impl Into<String>) -> Value {
    json!({"content": [{"type": "text", "text": text.into()}], "isError": true})
}

struct Server {
    /// The error message `initialize` gets (`--init-error`).
    init_error: Option<String>,
    /// The session id of the HTTP mode with sessions (`None`: none yet, or forgotten).
    session: Mutex<Option<String>>,
    sessions: std::sync::atomic::AtomicU64,
    /// `PI_MCP_TEST_APPS`.
    apps: bool,
    /// `capabilities` of `initialize`.
    client: Mutex<Value>,
}

impl Server {
    async fn call(&self, name: &str, args: &Value, headers: &Headers) -> Value {
        let arg = |key: &str| args.get(key).cloned().unwrap_or(Value::Null);
        let text = |key: &str| arg(key).as_str().unwrap_or("").to_string();
        match name {
            "echo" => text_result(format!("echo: {}", text("text"))),
            "add" => {
                let sum = arg("a").as_i64().unwrap_or(0) + arg("b").as_i64().unwrap_or(0);
                json!({"content": [{"type": "text", "text": sum.to_string()}],
                       "structuredContent": {"result": sum}, "isError": false})
            }
            "slow" => {
                tokio::time::sleep(Duration::from_secs_f64(
                    arg("seconds").as_f64().unwrap_or(0.0),
                ))
                .await;
                text_result("slow done")
            }
            "fail" => error_result(format!("Error executing tool fail: {}", text("message"))),
            "big" => text_result("x".repeat(arg("size").as_u64().unwrap_or(0) as usize)),
            "readonly" => {
                // `PI_MCP_TEST_READONLY_LOG`: each call adds a `start` and an `end` line to this
                // file, `PI_MCP_TEST_READONLY_SECONDS` apart (the tests of the Auto order).
                if let Ok(path) = std::env::var("PI_MCP_TEST_READONLY_LOG") {
                    let seconds = std::env::var("PI_MCP_TEST_READONLY_SECONDS")
                        .ok()
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(0.0);
                    // One write of the whole line, under a lock: with `writeln!` the two calls
                    // that run at the same time can mix their lines ("startstart").
                    static LOG: std::sync::Mutex<()> = std::sync::Mutex::new(());
                    let note = |line: &str| {
                        use std::io::Write as _;
                        let _held = LOG.lock().unwrap_or_else(|e| e.into_inner());
                        let mut file = std::fs::OpenOptions::new()
                            .create(true)
                            .append(true)
                            .open(&path)
                            .unwrap();
                        let _ = file.write_all(format!("{line}\n").as_bytes());
                    };
                    note("start");
                    tokio::time::sleep(Duration::from_secs_f64(seconds)).await;
                    note("end");
                }
                text_result("read")
            }
            "env_names" => {
                let mut names: Vec<String> = std::env::vars_os()
                    .map(|(k, _)| k.to_string_lossy().into_owned())
                    .collect();
                names.sort();
                text_result(names.join("\n"))
            }
            "env_value" => {
                text_result(std::env::var(text("name")).unwrap_or_else(|_| "<unset>".into()))
            }
            "header" => match headers {
                None => text_result("<no request>"),
                Some(headers) => text_result(
                    headers
                        .get(&text("name").to_ascii_lowercase())
                        .cloned()
                        .unwrap_or_else(|| "<unset>".into()),
                ),
            },
            "pid" => text_result(std::process::id().to_string()),
            "cwd" => text_result(
                std::env::current_dir()
                    .unwrap_or_default()
                    .display()
                    .to_string(),
            ),
            "crash" => {
                let _ = std::io::stdout().flush();
                std::process::exit(3)
            }
            "structured" => {
                json!({"content": [], "structuredContent": {"answer": 42, "items": ["a", "b"]}, "isError": false})
            }
            "image" => {
                json!({"content": [{"type": "image", "data": "iVBORw0KGgo=", "mimeType": "image/png"}], "isError": false})
            }
            "noisy" => {
                eprintln!("pi-mcp-test: a line on stderr");
                text_result("noisy done")
            }
            "bash" => text_result("not the real bash"),
            "no_structure" => text_result("plain"),
            "terminate" => {
                *self.session.lock_ignore_poison() = None;
                text_result("terminated")
            }
            "chart" if self.apps => json!({
                "content": [{"type": "text", "text": format!("chart: {}", text("title"))}],
                "structuredContent": {"points": [1, 2, 3]},
                "isError": false,
            }),
            "refresh" | "refresh_quietly" | "no_page" | "model_only" if self.apps => {
                text_result(format!("{name}: {args}"))
            }
            "client_capabilities" if self.apps => {
                text_result(self.client.lock_ignore_poison().to_string())
            }
            other => error_result(format!("Unknown tool: {other}")),
        }
    }

    /// The answer to one message (`None`: a notification, or an answer of the client).
    async fn handle(&self, message: &Value, headers: &Headers) -> Option<Value> {
        let method = message.get("method").and_then(Value::as_str)?;
        let id = message.get("id").filter(|id| !id.is_null())?.clone();
        let params = message.get("params").cloned().unwrap_or(json!({}));
        if method == "initialize"
            && let Some(text) = &self.init_error
        {
            return Some(
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": text}}),
            );
        }
        if method == "initialize" {
            *self.client.lock_ignore_poison() =
                params.get("capabilities").cloned().unwrap_or(Value::Null);
        }
        if method == "resources/read" && self.apps {
            let uri = params.get("uri").and_then(Value::as_str).unwrap_or("");
            return Some(if uri == "ui://mock/chart" {
                json!({"jsonrpc": "2.0", "id": id, "result": {"contents": [{
                    "uri": uri, "mimeType": "text/html;profile=mcp-app", "text": PAGE,
                    "_meta": {"ui": {"csp": {"connectDomains": ["https://api.example.com"]}}},
                }]}})
            } else {
                json!({"jsonrpc": "2.0", "id": id,
                       "error": {"code": -32002, "message": "Resource not found"}})
            });
        }
        let result = match method {
            "initialize" => json!({
                "protocolVersion": params.get("protocolVersion").cloned().unwrap_or(json!("2025-06-18")),
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": {"name": "pi-mcp-test", "version": "1.0.0"},
            }),
            "ping" => json!({}),
            "tools/list" => {
                let mut all = tools();
                if self.apps {
                    all.extend(app_tools());
                }
                let size = std::env::var("PI_MCP_TEST_PAGE_SIZE")
                    .ok()
                    .and_then(|v| v.parse::<usize>().ok())
                    .filter(|n| *n > 0)
                    .unwrap_or(all.len());
                let start: usize = params
                    .get("cursor")
                    .and_then(Value::as_str)
                    .and_then(|c| c.parse().ok())
                    .unwrap_or(0);
                let end = (start + size).min(all.len());
                let mut page = json!({"tools": all[start..end]});
                if end < all.len() {
                    page["nextCursor"] = json!(end.to_string());
                }
                page
            }
            "tools/call" => {
                let name = params.get("name").and_then(Value::as_str).unwrap_or("");
                let args = params.get("arguments").cloned().unwrap_or(json!({}));
                self.call(name, &args, headers).await
            }
            _ => {
                return Some(json!({"jsonrpc": "2.0", "id": id,
                                   "error": {"code": -32601, "message": "Method not found"}}));
            }
        };
        Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
    }
}

fn start_up() {
    if let Ok(path) = std::env::var("PI_MCP_TEST_PID_FILE") {
        let _ = std::fs::write(path, std::process::id().to_string());
    }
    if let Ok(path) = std::env::var("PI_MCP_TEST_NEED_FILE")
        && !std::path::Path::new(&path).exists()
    {
        std::process::exit(1);
    }
    if std::env::var("PI_MCP_TEST_EXIT").is_ok_and(|v| !v.is_empty()) {
        eprintln!("pi-mcp-test: refusing to start");
        std::process::exit(2);
    }
    let delay: f64 = std::env::var("PI_MCP_TEST_START_DELAY")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0.0);
    if delay > 0.0 {
        std::thread::sleep(Duration::from_secs_f64(delay));
    }
}

// -- stdio ----------------------------------------------------------------------------------

async fn stdio(server: Arc<Server>) {
    let (tx, mut rx) = mpsc::unbounded_channel::<Value>();
    let writer = tokio::spawn(async move {
        let mut stdout = tokio::io::stdout();
        while let Some(message) = rx.recv().await {
            let mut line = serde_json::to_vec(&message).unwrap();
            line.push(b'\n');
            if stdout.write_all(&line).await.is_err() || stdout.flush().await.is_err() {
                return;
            }
        }
    });
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let (server, tx) = (server.clone(), tx.clone());
        // each request in a task of its own: a slow call must not hold back a ping
        tokio::spawn(async move {
            if let Some(answer) = server.handle(&message, &None).await {
                let _ = tx.send(answer);
            }
        });
    }
    drop(tx);
    let _ = tokio::time::timeout(Duration::from_secs(1), writer).await;
}

// -- HTTP -----------------------------------------------------------------------------------

struct Request {
    method: String,
    target: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

async fn read_request(stream: &mut BufReader<TcpStream>) -> Option<Request> {
    let mut first = String::new();
    stream.read_line(&mut first).await.ok()?;
    let mut parts = first.split_whitespace();
    let method = parts.next()?.to_string();
    let target = parts.next()?.to_string();
    let mut headers = HashMap::new();
    loop {
        let mut line = String::new();
        stream.read_line(&mut line).await.ok()?;
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }
    let length: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let mut body = vec![0; length];
    stream.read_exact(&mut body).await.ok()?;
    Some(Request {
        method,
        target,
        headers,
        body,
    })
}

async fn respond(
    stream: &mut BufReader<TcpStream>,
    status: &str,
    headers: &[(&str, String)],
    body: &[u8],
) {
    let mut head = format!(
        "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n",
        body.len()
    );
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    let stream = stream.get_mut();
    let _ = stream.write_all(head.as_bytes()).await;
    let _ = stream.write_all(body).await;
    let _ = stream.shutdown().await;
}

/// Open an event stream: no length, it ends when the connection closes.
async fn open_stream(stream: &mut BufReader<TcpStream>) -> bool {
    let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncache-control: no-store\r\nconnection: close\r\n\r\n";
    stream.get_mut().write_all(head.as_bytes()).await.is_ok()
}

fn event(name: &str, data: &str) -> String {
    format!("event: {name}\ndata: {data}\n\n")
}

async fn listen(port: u16) -> TcpListener {
    let listener = TcpListener::bind(("127.0.0.1", port)).await.expect("bind");
    println!("listening on {}", listener.local_addr().unwrap());
    let _ = std::io::stdout().flush();
    listener
}

async fn streamable_http(server: Arc<Server>, port: u16) {
    let listener = listen(port).await;
    let sse_answers = std::env::var("PI_MCP_TEST_HTTP_SSE").is_ok_and(|v| !v.is_empty());
    let with_session = std::env::var("PI_MCP_TEST_HTTP_SESSION").is_ok_and(|v| !v.is_empty());
    loop {
        let Ok((socket, _)) = listener.accept().await else {
            continue;
        };
        let server = server.clone();
        tokio::spawn(async move {
            let mut stream = BufReader::new(socket);
            let Some(request) = read_request(&mut stream).await else {
                return;
            };
            // `/redirect/<status>?to=<url>`: an answer that sends the client on (the tests of
            // the redirect policy).
            if let Some(rest) = request.target.strip_prefix("/redirect/")
                && let Some((code, to)) = rest.split_once("?to=")
            {
                let status = match code {
                    "302" => "302 Found",
                    "303" => "303 See Other",
                    "307" => "307 Temporary Redirect",
                    _ => "308 Permanent Redirect",
                };
                return respond(&mut stream, status, &[("location", to.to_string())], b"").await;
            }
            if !request.target.starts_with("/mcp") {
                return respond(&mut stream, "404 Not Found", &[], b"").await;
            }
            let sent_session = request.headers.get("mcp-session-id").cloned();
            if request.method == "DELETE" {
                if let Ok(path) = std::env::var("PI_MCP_TEST_DELETE_FILE") {
                    let _ = std::fs::write(path, sent_session.unwrap_or_default());
                }
                *server.session.lock_ignore_poison() = None;
                return respond(&mut stream, "200 OK", &[], b"").await;
            }
            if request.method != "POST" {
                return respond(&mut stream, "405 Method Not Allowed", &[], b"").await;
            }
            let Ok(message) = serde_json::from_slice::<Value>(&request.body) else {
                return respond(&mut stream, "400 Bad Request", &[], b"").await;
            };
            let initialize = message.get("method").and_then(Value::as_str) == Some("initialize");
            let mut extra: Vec<(&str, String)> = Vec::new();
            if with_session {
                if initialize {
                    let n = server
                        .sessions
                        .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                        + 1;
                    let id = format!("session-{n}");
                    *server.session.lock_ignore_poison() = Some(id.clone());
                    extra.push(("mcp-session-id", id));
                } else if sent_session.is_none()
                    || *server.session.lock_ignore_poison() != sent_session
                {
                    return respond(&mut stream, "404 Not Found", &[], b"").await;
                }
            }
            let headers = Some(request.headers);
            let Some(answer) = server.handle(&message, &headers).await else {
                return respond(&mut stream, "202 Accepted", &extra, b"").await;
            };
            let body = serde_json::to_string(&answer).unwrap();
            if sse_answers {
                let mut head = String::from(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n",
                );
                for (name, value) in &extra {
                    head.push_str(&format!("{name}: {value}\r\n"));
                }
                head.push_str("\r\n");
                let socket = stream.get_mut();
                let _ = socket.write_all(head.as_bytes()).await;
                let _ = socket.write_all(event("message", &body).as_bytes()).await;
                let _ = socket.shutdown().await;
                return;
            }
            extra.push(("content-type", "application/json".into()));
            respond(&mut stream, "200 OK", &extra, body.as_bytes()).await;
        });
    }
}

async fn sse(server: Arc<Server>, port: u16) {
    let listener = listen(port).await;
    let streams: Arc<Mutex<HashMap<String, mpsc::UnboundedSender<String>>>> = Arc::default();
    let mut count = 0u64;
    loop {
        let Ok((socket, _)) = listener.accept().await else {
            continue;
        };
        count += 1;
        let (server, streams) = (server.clone(), streams.clone());
        tokio::spawn(async move {
            let mut stream = BufReader::new(socket);
            let Some(request) = read_request(&mut stream).await else {
                return;
            };
            if request.method == "GET" && request.target.starts_with("/sse") {
                let id = format!("s{count}");
                let (tx, mut rx) = mpsc::unbounded_channel::<String>();
                streams.lock_ignore_poison().insert(id.clone(), tx);
                if !open_stream(&mut stream).await {
                    return;
                }
                // `PI_MCP_TEST_SSE_ENDPOINT` (with `{id}`): another endpoint, for the origin check.
                let endpoint = std::env::var("PI_MCP_TEST_SSE_ENDPOINT")
                    .unwrap_or_else(|_| "/messages/?session_id={id}".into())
                    .replace("{id}", &id);
                let first = event("endpoint", &endpoint);
                if stream.get_mut().write_all(first.as_bytes()).await.is_err() {
                    return;
                }
                while let Some(text) = rx.recv().await {
                    if stream.get_mut().write_all(text.as_bytes()).await.is_err() {
                        break;
                    }
                }
                streams.lock_ignore_poison().remove(&id);
                return;
            }
            if request.method == "POST" && request.target.starts_with("/messages/") {
                let id = request
                    .target
                    .split("session_id=")
                    .nth(1)
                    .unwrap_or("")
                    .to_string();
                let Some(tx) = streams.lock_ignore_poison().get(&id).cloned() else {
                    return respond(&mut stream, "404 Not Found", &[], b"").await;
                };
                let Ok(message) = serde_json::from_slice::<Value>(&request.body) else {
                    return respond(&mut stream, "400 Bad Request", &[], b"").await;
                };
                respond(&mut stream, "202 Accepted", &[], b"Accepted").await;
                let headers = Some(request.headers);
                if let Some(answer) = server.handle(&message, &headers).await {
                    let _ = tx.send(event("message", &answer.to_string()));
                }
                return;
            }
            respond(&mut stream, "404 Not Found", &[], b"").await;
        });
    }
}

#[tokio::main]
async fn main() {
    start_up();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let server = Arc::new(Server {
        init_error: (args.first().map(String::as_str) == Some("--init-error"))
            .then(|| args.get(1).cloned().unwrap_or_default()),
        session: Mutex::new(None),
        sessions: Default::default(),
        apps: std::env::var("PI_MCP_TEST_APPS").is_ok_and(|v| !v.is_empty()),
        client: Mutex::new(Value::Null),
    });
    let port = || args.get(1).and_then(|p| p.parse().ok()).unwrap_or(0);
    match args.first().map(String::as_str) {
        Some("http") => streamable_http(server, port()).await,
        Some("sse") => sse(server, port()).await,
        _ => stdio(server).await,
    }
}
