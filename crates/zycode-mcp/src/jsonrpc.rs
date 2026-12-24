//! A JSON-RPC 2.0 client over one transport: the requests that wait for their answers, the
//! answers to the requests of the server, and the end of the connection.
//!
//! The behaviour follows `ClientSession` of the MCP Python SDK: `initialize` with the newest
//! protocol version and no client capabilities (but the MCP Apps extension when it is on), `notifications/initialized` after it, `ping`
//! answered with `{}`, and `roots/list`, `sampling/createMessage` and `elicitation/create`
//! refused with "... not supported" (`INVALID_REQUEST`). When the connection ends, every request
//! that still waits fails at once (`Connection closed`, the SDK's `CONNECTION_CLOSED`).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use zycode_core::sync::LockExt as _;

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::errors::RequestError;

/// `mcp.types.LATEST_PROTOCOL_VERSION` of the SDK that `pi-mcp` uses (1.30).
pub const PROTOCOL_VERSION: &str = "2025-11-25";
/// `mcp.shared.version.SUPPORTED_PROTOCOL_VERSIONS`.
pub const SUPPORTED_PROTOCOL_VERSIONS: [&str; 4] =
    ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"];
/// The SDK's `DEFAULT_CLIENT_INFO` (`pi-mcp` sets none of its own).
pub const CLIENT_NAME: &str = "mcp";
pub const CLIENT_VERSION: &str = "0.1.0";
/// The text of the SDK's `CONNECTION_CLOSED` error.
pub const CONNECTION_CLOSED: &str = "Connection closed";

const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
/// `tools/list` pages at most this many times (`langchain-mcp-adapters`).
const MAX_PAGES: usize = 1000;

type Waiter = oneshot::Sender<Result<Value, RequestError>>;

/// What a transport shares with the client: where answers go, and whether the connection is
/// over.
pub struct Core {
    pending: Mutex<Pending>,
    ended: CancellationToken,
    /// Requests of the server, to answer.
    requests: tokio::sync::mpsc::UnboundedSender<Value>,
}

#[derive(Default)]
struct Pending {
    waiters: HashMap<String, Waiter>,
    /// Why the connection ended (`None`: it goes on).
    end: Option<String>,
}

/// The key of a request id: its JSON text, so `1` and `"1"` stay apart.
fn key(id: &Value) -> String {
    id.to_string()
}

impl Core {
    fn new() -> (Arc<Self>, tokio::sync::mpsc::UnboundedReceiver<Value>) {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        (
            Arc::new(Self {
                pending: Mutex::new(Pending::default()),
                ended: CancellationToken::new(),
                requests: tx,
            }),
            rx,
        )
    }

    /// A message from the server: the answer of a request, a request of the server, or a
    /// notification (they are not used).
    pub fn deliver(&self, message: Value) {
        let has_method = message.get("method").is_some();
        let id = message.get("id").filter(|id| !id.is_null()).cloned();
        match (has_method, id) {
            (true, Some(_)) => {
                let _ = self.requests.send(message);
            }
            (false, Some(id)) => {
                let waiter = self.pending.lock_ignore_poison().waiters.remove(&key(&id));
                let Some(waiter) = waiter else {
                    return;
                };
                let outcome = if let Some(error) = message.get("error") {
                    Err(RequestError::Rpc {
                        code: error.get("code").and_then(Value::as_i64).unwrap_or(0),
                        message: error
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                    })
                } else {
                    Ok(message.get("result").cloned().unwrap_or(Value::Null))
                };
                let _ = waiter.send(outcome);
            }
            _ => {}
        }
    }

    /// End one request with `error` (its message failed, or its answer cannot come).
    pub fn fail(&self, id: &Value, error: RequestError) {
        if let Some(waiter) = self.pending.lock_ignore_poison().waiters.remove(&key(id)) {
            let _ = waiter.send(Err(error));
        }
    }

    /// The connection is over: every request that waits fails with `reason` (they were sent,
    /// so they are lost). The first reason stays.
    pub fn end(&self, reason: &str) {
        let waiters = {
            let mut pending = self.pending.lock_ignore_poison();
            if pending.end.is_none() {
                pending.end = Some(reason.to_string());
            }
            std::mem::take(&mut pending.waiters)
        };
        self.ended.cancel();
        for (_, waiter) in waiters {
            let _ = waiter.send(Err(RequestError::Lost(reason.to_string())));
        }
    }

    pub fn ended(&self) -> &CancellationToken {
        &self.ended
    }

    /// Why the connection ended, once it has.
    pub fn end_reason(&self) -> Option<String> {
        self.pending.lock_ignore_poison().end.clone()
    }
}

/// How messages reach a server.
#[async_trait]
pub trait Transport: Send + Sync {
    /// Send one message. The answer of a request comes through the [`Core`].
    async fn send(&self, message: Value) -> Result<(), RequestError>;
    /// End the connection and what belongs to it (the child process of a stdio server).
    async fn close(&self);
}

/// A connection to one server.
pub struct Peer {
    core: Arc<Core>,
    transport: Arc<dyn Transport>,
    next_id: AtomicU64,
    answering: tokio::task::JoinHandle<()>,
}

impl Drop for Peer {
    fn drop(&mut self) {
        self.answering.abort();
    }
}

/// The result of `initialize`: the protocol version that the server took.
pub struct Initialized {
    pub protocol_version: String,
}

impl Peer {
    /// A client over a transport that `open` makes with the core it is given.
    pub async fn connect<F, Fut>(open: F) -> Result<Arc<Self>, RequestError>
    where
        F: FnOnce(Arc<Core>) -> Fut,
        Fut: std::future::Future<Output = Result<Arc<dyn Transport>, RequestError>>,
    {
        let (core, mut requests) = Core::new();
        let transport = open(core.clone()).await?;
        let answer_with = transport.clone();
        // The requests of the server get the answers of the SDK's default callbacks.
        let answering = zycode_core::panic_scope::spawn(async move {
            while let Some(request) = requests.recv().await {
                let id = request.get("id").cloned().unwrap_or(Value::Null);
                let method = request.get("method").and_then(Value::as_str).unwrap_or("");
                let reply = match method {
                    "ping" => json!({"jsonrpc": "2.0", "id": id, "result": {}}),
                    _ => {
                        let (code, message) = match method {
                            "roots/list" => (INVALID_REQUEST, "List roots not supported"),
                            "sampling/createMessage" => (INVALID_REQUEST, "Sampling not supported"),
                            "elicitation/create" => (INVALID_REQUEST, "Elicitation not supported"),
                            _ => (METHOD_NOT_FOUND, "Method not found"),
                        };
                        json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
                    }
                };
                let _ = answer_with.send(reply).await;
            }
        });
        Ok(Arc::new(Self {
            core,
            transport,
            next_id: AtomicU64::new(1),
            answering,
        }))
    }

    pub fn core(&self) -> &Arc<Core> {
        &self.core
    }

    /// Send a request and wait for its answer. A connection that has ended sends nothing.
    pub async fn request(
        &self,
        method: &str,
        params: Option<Value>,
    ) -> Result<Value, RequestError> {
        let id = json!(self.next_id.fetch_add(1, Ordering::SeqCst));
        let (tx, rx) = oneshot::channel();
        {
            let mut pending = self.core.pending.lock_ignore_poison();
            if let Some(reason) = &pending.end {
                return Err(RequestError::Unsent(reason.clone()));
            }
            pending.waiters.insert(key(&id), tx);
        }
        let mut message = json!({"jsonrpc": "2.0", "id": id, "method": method});
        if let Some(params) = params {
            message["params"] = params;
        }
        if let Err(error) = self.transport.send(message).await {
            self.core
                .pending
                .lock_ignore_poison()
                .waiters
                .remove(&key(&id));
            return Err(error);
        }
        match rx.await {
            Ok(outcome) => outcome,
            Err(_) => Err(RequestError::Lost(
                self.core
                    .end_reason()
                    .unwrap_or_else(|| CONNECTION_CLOSED.into()),
            )),
        }
    }

    /// Send a notification.
    pub async fn notify(&self, method: &str) -> Result<(), RequestError> {
        if let Some(reason) = self.core.end_reason() {
            return Err(RequestError::Unsent(reason));
        }
        self.transport
            .send(json!({"jsonrpc": "2.0", "method": method}))
            .await
    }

    /// `initialize`, then `notifications/initialized`.
    /// `apps`: the client shows MCP Apps ([`crate::apps`]).
    pub async fn initialize(&self, apps: bool) -> Result<Initialized, RequestError> {
        let mut capabilities = json!({});
        if apps {
            capabilities["extensions"] = crate::apps::client_extensions();
        }
        let result = self
            .request(
                "initialize",
                Some(json!({
                    "protocolVersion": PROTOCOL_VERSION,
                    "capabilities": capabilities,
                    "clientInfo": {"name": CLIENT_NAME, "version": CLIENT_VERSION},
                })),
            )
            .await?;
        let version = result
            .get("protocolVersion")
            .map(|v| {
                v.as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| v.to_string())
            })
            .unwrap_or_default();
        if !SUPPORTED_PROTOCOL_VERSIONS.contains(&version.as_str()) {
            return Err(RequestError::Invalid(format!(
                "Unsupported protocol version from the server: {version}"
            )));
        }
        self.notify("notifications/initialized").await?;
        Ok(Initialized {
            protocol_version: version,
        })
    }

    /// Every tool of the server, page by page.
    pub async fn list_tools(&self) -> Result<Vec<Value>, RequestError> {
        let mut tools = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let params = cursor.as_ref().map(|c| json!({"cursor": c}));
            let page = self.request("tools/list", params).await?;
            if let Some(items) = page.get("tools").and_then(Value::as_array) {
                tools.extend(items.iter().cloned());
            }
            match page.get("nextCursor").and_then(Value::as_str) {
                Some(next) if !next.is_empty() => cursor = Some(next.to_string()),
                _ => return Ok(tools),
            }
        }
        Err(RequestError::Invalid(
            "Reached max of 1000 iterations while listing tools.".into(),
        ))
    }

    pub async fn call_tool(&self, name: &str, arguments: Value) -> Result<Value, RequestError> {
        self.request(
            "tools/call",
            Some(json!({"name": name, "arguments": arguments})),
        )
        .await
    }

    pub async fn read_resource(&self, uri: &str) -> Result<Value, RequestError> {
        self.request("resources/read", Some(json!({"uri": uri})))
            .await
    }

    pub async fn ping(&self) -> Result<Value, RequestError> {
        self.request("ping", None).await
    }

    /// End the connection.
    pub async fn close(&self) {
        self.transport.close().await;
        self.core.end(CONNECTION_CLOSED);
    }
}
