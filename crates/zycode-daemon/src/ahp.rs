//! Agent Host Protocol (AHP) endpoint: VS Code's Agents window and other AHP clients use the
//! daemon's sessions over a WebSocket at `ws://127.0.0.1:<ahp_port>/ahp`.
//!
//! - Listener on `127.0.0.1` only. Token from `?tkn=` (VS Code), `?token=`, or
//!   `Authorization: Bearer`, compared in constant time; 401 before the upgrade.
//! - `Origin`: none, `vscode-file://vscode-app`, or a configured origin; else 403.
//! - The state of each session is a `zycode_ahp::SessionProjection` built from the session
//!   bus. All AHP actions get one `serverSeq` order under the hub lock.
//! - The host never answers a permission question itself (invariant 8): only a client's
//!   `chat/toolCallConfirmed` becomes `respond_approval`.
//! - `createSession` in a folder that is not trusted fails (invariant 9, decision D5).
//!
//! Design: `docs/specs/2026-12-05-ahp-host-design.md`. Phase H0: no replay on `reconnect`
//! (it returns snapshots), one chat per session, and of the resource commands only the
//! read-only metadata that VS Code's folder picker needs (`ahp/resources.rs`).

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, mpsc};
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::handshake::server::{
    ErrorResponse, Request as WsRequest, Response as WsResponse,
};
use tokio_tungstenite::tungstenite::http::StatusCode;
use zycode_ahp::ahp::reducers::{ReduceOutcome, apply_action_to_root};
use zycode_ahp::ahp_types::actions::{ActionEnvelope, ActionOrigin};
use zycode_ahp::ahp_types::state::{RootState, Snapshot, SnapshotState};
use zycode_ahp::ahp_types::{SUPPORTED_PROTOCOL_VERSIONS, StateAction, negotiate_protocol_version};
use zycode_ahp::{
    AGENT_PROVIDER, ClientEffect, Emitted, SessionProjection, file_uri, root_state,
    session_id_from_uri, working_directory_from_uri,
};
use zycode_protocol::{CreateSessionRequest, EventEnvelope};

use crate::DaemonState;
use crate::lifecycle::{constant_time_token_eq, now_unix_ms};

/// HTTP path of the AHP WebSocket endpoint.
pub const AHP_PATH: &str = "/ahp";
/// The root channel.
pub const ROOT_URI: &str = "ahp-root://";
/// The `Origin` that VS Code's desktop app sends.
pub const VSCODE_ORIGIN: &str = "vscode-file://vscode-app";
/// Largest JSON-RPC frame accepted from a client.
const MAX_FRAME_BYTES: usize = 4 * 1024 * 1024;

mod resources;

mod codes {
    pub const PARSE_ERROR: i32 = -32700;
    pub const INVALID_REQUEST: i32 = -32600;
    pub const METHOD_NOT_FOUND: i32 = -32601;
    pub const INVALID_PARAMS: i32 = -32602;
    pub const INTERNAL_ERROR: i32 = -32603;
    pub const NOT_INITIALIZED: i32 = -32000;
    pub const SESSION_NOT_FOUND: i32 = -32001;
    pub const PROVIDER_NOT_FOUND: i32 = -32002;
    pub const SESSION_ALREADY_EXISTS: i32 = -32003;
    pub const UNSUPPORTED_PROTOCOL_VERSION: i32 = -32005;
    pub const NOT_FOUND: i32 = -32008;
    pub const PERMISSION_DENIED: i32 = -32009;
}

/// AHP endpoint settings (opt-in: the endpoint runs only when this is set).
#[derive(Debug, Clone, Default)]
pub struct AhpConfig {
    /// Port on `127.0.0.1`; `0` asks the OS for a free port.
    pub port: u16,
    /// Origins accepted in addition to none and [`VSCODE_ORIGIN`].
    pub extra_origins: Vec<String>,
    /// The folder that `resourceResolve` and `resourceList` may show (decision D6). `None`:
    /// the user's home directory.
    pub browse_root: Option<std::path::PathBuf>,
}

#[derive(Debug)]
struct RpcFailure {
    code: i32,
    message: String,
    data: Option<Value>,
}

impl RpcFailure {
    fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }
}

type RpcResult = Result<Value, RpcFailure>;

struct Conn {
    tx: mpsc::UnboundedSender<String>,
    initialized: bool,
    client_id: String,
    subscriptions: HashSet<String>,
}

#[derive(Default)]
struct HubInner {
    server_seq: u64,
    root: Option<RootState>,
    /// Daemon session id → projection.
    sessions: HashMap<String, SessionProjection>,
    /// Session or chat channel URI → daemon session id.
    channels: HashMap<String, String>,
    /// Session URIs that `createSession` chose, before the session exists.
    pending_uris: HashMap<String, String>,
    conns: HashMap<u64, Conn>,
}

/// The AHP host: one per daemon.
pub struct AhpHub {
    daemon: Arc<DaemonState>,
    token: String,
    extra_origins: Vec<String>,
    browse_root: Option<std::path::PathBuf>,
    inner: Mutex<HubInner>,
    next_conn: AtomicU64,
}

impl AhpHub {
    pub fn new(daemon: Arc<DaemonState>, token: String, config: &AhpConfig) -> Arc<Self> {
        Arc::new(Self {
            daemon,
            token,
            extra_origins: config.extra_origins.clone(),
            browse_root: config.browse_root.clone(),
            inner: Mutex::new(HubInner {
                root: Some(root_state(0)),
                ..HubInner::default()
            }),
            next_conn: AtomicU64::new(1),
        })
    }

    /// Accept connections and follow the daemon's sessions until shutdown.
    pub async fn run(self: Arc<Self>, listener: TcpListener) {
        // D3: the Agents window shows every daemon session, also those of other clients.
        let mut added = self.daemon.subscribe_session_added();
        for meta in self.daemon.list_sessions().await {
            self.ensure_session(&meta.session_id).await;
        }
        loop {
            tokio::select! {
                _ = self.daemon.wait_shutdown() => break,
                res = added.recv() => match res {
                    Ok(id) => self.ensure_session(&id).await,
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        for meta in self.daemon.list_sessions().await {
                            self.ensure_session(&meta.session_id).await;
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                },
                res = listener.accept() => match res {
                    Ok((stream, peer)) => {
                        let hub = Arc::clone(&self);
                        tokio::spawn(async move { hub.serve(stream, peer).await });
                    }
                    Err(err) => {
                        tracing::warn!(%err, "ahp: accept failed");
                    }
                },
            }
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HubInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    // ---- HTTP upgrade: path, token, origin -------------------------------------------

    /// Check one upgrade request. `Err` holds the HTTP status and the reason to log.
    fn check_upgrade(&self, req: &WsRequest) -> Result<(), (StatusCode, &'static str)> {
        if req.uri().path() != AHP_PATH {
            return Err((StatusCode::NOT_FOUND, "wrong path"));
        }
        if let Some(origin) = req.headers().get("origin") {
            let origin = origin.to_str().unwrap_or("");
            let allowed = origin == VSCODE_ORIGIN || self.extra_origins.iter().any(|o| o == origin);
            if !allowed {
                return Err((StatusCode::FORBIDDEN, "origin not allowed"));
            }
        }
        let from_query = req.uri().query().and_then(|q| {
            q.split('&').find_map(|kv| {
                kv.strip_prefix("tkn=")
                    .or_else(|| kv.strip_prefix("token="))
                    .map(str::to_owned)
            })
        });
        let from_header = req
            .headers()
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.strip_prefix("Bearer "))
            .map(|s| s.trim().to_owned());
        let ok = [from_query, from_header]
            .into_iter()
            .flatten()
            .any(|t| constant_time_token_eq(&t, &self.token));
        if ok {
            Ok(())
        } else {
            Err((StatusCode::UNAUTHORIZED, "missing or wrong token"))
        }
    }

    async fn serve(self: Arc<Self>, tcp: TcpStream, peer: SocketAddr) {
        let hub = Arc::clone(&self);
        #[allow(clippy::result_large_err)]
        let callback = move |req: &WsRequest,
                             resp: WsResponse|
              -> Result<WsResponse, ErrorResponse> {
            match hub.check_upgrade(req) {
                Ok(()) => Ok(resp),
                Err((status, reason)) => {
                    // Never log the URI or headers: they can hold the token.
                    tracing::warn!(%peer, status = status.as_u16(), reason, "ahp: upgrade refused");
                    let mut err = ErrorResponse::new(Some(reason.to_owned()));
                    *err.status_mut() = status;
                    Err(err)
                }
            }
        };
        let config = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default()
            .max_message_size(Some(MAX_FRAME_BYTES))
            .max_frame_size(Some(MAX_FRAME_BYTES));
        let Ok(ws) =
            tokio_tungstenite::accept_hdr_async_with_config(tcp, callback, Some(config)).await
        else {
            return;
        };
        tracing::info!(%peer, "ahp: client connected");
        self.daemon.attached_clients.fetch_add(1, Ordering::SeqCst);

        let (mut write, mut read) = ws.split();
        let (tx, mut rx) = mpsc::unbounded_channel::<String>();
        let writer = tokio::spawn(async move {
            while let Some(text) = rx.recv().await {
                if write.send(WsMessage::Text(text.into())).await.is_err() {
                    break;
                }
            }
        });
        let conn_id = self.next_conn.fetch_add(1, Ordering::SeqCst);
        self.lock().conns.insert(
            conn_id,
            Conn {
                tx: tx.clone(),
                initialized: false,
                client_id: String::new(),
                subscriptions: HashSet::new(),
            },
        );

        loop {
            tokio::select! {
                _ = self.daemon.wait_shutdown() => break,
                msg = read.next() => match msg {
                    Some(Ok(WsMessage::Text(text))) => {
                        let text = text.to_string();
                        // Frames are handled in order, so a client's actions apply in its
                        // `clientSeq` order. Only `createSession` (it starts an agent and can
                        // take seconds) runs on its own; its reply comes when it is done.
                        if is_create_session(&text) {
                            let hub = Arc::clone(&self);
                            let tx = tx.clone();
                            tokio::spawn(async move {
                                if let Some(reply) = hub.handle_frame(conn_id, &text).await {
                                    let _ = tx.send(reply);
                                }
                            });
                        } else if let Some(reply) = self.handle_frame(conn_id, &text).await {
                            let _ = tx.send(reply);
                        }
                    }
                    Some(Ok(WsMessage::Close(_))) | None | Some(Err(_)) => break,
                    Some(Ok(_)) => {}
                },
            }
        }

        self.lock().conns.remove(&conn_id);
        drop(tx);
        let _ = writer.await;
        self.daemon.attached_clients.fetch_sub(1, Ordering::SeqCst);
        tracing::info!(%peer, "ahp: client disconnected");
    }

    // ---- JSON-RPC ---------------------------------------------------------------------

    async fn handle_frame(self: &Arc<Self>, conn_id: u64, raw: &str) -> Option<String> {
        let msg: Value = match serde_json::from_str(raw) {
            Ok(v) => v,
            Err(err) => {
                return Some(error_frame(
                    Value::Null,
                    &RpcFailure::new(codes::PARSE_ERROR, format!("Invalid JSON: {err}")),
                ));
            }
        };
        let id = msg.get("id").cloned();
        let Some(method) = msg.get("method").and_then(Value::as_str) else {
            // A response from the client: the host sends no requests in H0.
            return None;
        };
        if msg.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            return id.map(|id| {
                error_frame(
                    id,
                    &RpcFailure::new(codes::INVALID_REQUEST, "jsonrpc must be 2.0"),
                )
            });
        }
        let params = msg.get("params").cloned().unwrap_or(Value::Null);
        let result = self.dispatch(conn_id, method, params).await;
        let id = id?;
        Some(match result {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string(),
            Err(err) => {
                if err.code == codes::INTERNAL_ERROR {
                    tracing::warn!(method, message = %err.message, "ahp: request failed");
                }
                error_frame(id, &err)
            }
        })
    }

    async fn dispatch(self: &Arc<Self>, conn_id: u64, method: &str, params: Value) -> RpcResult {
        // Which commands a client calls, and in which order (phase H1 measures VS Code's).
        // Never the params: they can hold a prompt or a path.
        let action = (method == "dispatchAction")
            .then(|| params.pointer("/action/type").and_then(Value::as_str))
            .flatten();
        tracing::info!(conn = conn_id, method, action, "ahp: call");
        if method != "initialize" && method != "reconnect" {
            let initialized = self
                .lock()
                .conns
                .get(&conn_id)
                .is_some_and(|c| c.initialized);
            if !initialized {
                return Err(RpcFailure::new(
                    codes::NOT_INITIALIZED,
                    "initialize or reconnect must be the first method",
                ));
            }
        }
        match method {
            "initialize" => self.initialize(conn_id, &params),
            "reconnect" => self.reconnect(conn_id, &params),
            "ping" => Ok(Value::Null),
            "subscribe" => self.subscribe(conn_id, &params),
            "unsubscribe" => {
                let channel = str_param(&params, "channel")?;
                if let Some(c) = self.lock().conns.get_mut(&conn_id) {
                    c.subscriptions.remove(channel);
                }
                Ok(Value::Null)
            }
            "listSessions" => Ok(self.list_sessions()),
            "createSession" => self.create_session(&params).await,
            "dispatchAction" => {
                self.dispatch_action(conn_id, &params);
                Ok(Value::Null)
            }
            // Older turns are all in the chat snapshot (the daemon keeps a bounded window).
            "fetchTurns" => Ok(json!({})),
            // No session settings yet (H1: mode and thinking level). VS Code calls this before
            // createSession and cannot start a session without it.
            "resolveSessionConfig" => {
                Ok(json!({ "schema": { "type": "object", "properties": {} }, "values": {} }))
            }
            "resourceResolve" => resources::resolve(&params, self.browse_root.as_deref()),
            "resourceList" => resources::list(&params, self.browse_root.as_deref()),
            _ => {
                tracing::warn!(method, "ahp: method not supported");
                Err(RpcFailure::new(
                    codes::METHOD_NOT_FOUND,
                    format!("Method not found: {method}"),
                ))
            }
        }
    }

    fn initialize(&self, conn_id: u64, params: &Value) -> RpcResult {
        let client_id = str_param(params, "clientId")?.to_owned();
        let offered: Vec<String> = params
            .get("protocolVersions")
            .and_then(Value::as_array)
            .ok_or_else(|| RpcFailure::new(codes::INVALID_PARAMS, "protocolVersions is required"))?
            .iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect();
        let version = negotiate_protocol_version(&offered)
            .map_err(|e| RpcFailure::new(codes::INVALID_PARAMS, e))?
            .map(str::to_owned)
            .ok_or_else(|| RpcFailure {
                code: codes::UNSUPPORTED_PROTOCOL_VERSION,
                message: "Unsupported protocol version".to_owned(),
                data: Some(json!({ "supportedVersions": SUPPORTED_PROTOCOL_VERSIONS })),
            })?;
        let initial: Vec<String> = params
            .get("initialSubscriptions")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        let mut inner = self.lock();
        let mut snapshots = Vec::new();
        for channel in &initial {
            let snap = snapshot_of(&inner, channel).ok_or_else(|| {
                RpcFailure::new(
                    codes::SESSION_NOT_FOUND,
                    format!("Unknown channel {channel}"),
                )
            })?;
            snapshots.push(snap);
        }
        let server_seq = inner.server_seq;
        if let Some(c) = inner.conns.get_mut(&conn_id) {
            c.initialized = true;
            c.client_id = client_id;
            c.subscriptions.extend(initial);
        }
        drop(inner);
        let home_dir = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
            .map(|h| file_uri(&h.to_string_lossy()));
        let mut result = json!({
            "protocolVersion": version,
            "serverSeq": server_seq,
            "serverInfo": { "name": "zycode-daemon", "version": env!("CARGO_PKG_VERSION") },
            "snapshots": snapshots,
            "environment": { "pathStyle": if cfg!(windows) { "windows" } else { "posix" } },
        });
        if let Some(dir) = home_dir {
            result["defaultDirectory"] = json!(dir);
        }
        Ok(result)
    }

    /// Phase H0: no action log yet, so a reconnect always gets fresh snapshots.
    fn reconnect(&self, conn_id: u64, params: &Value) -> RpcResult {
        let client_id = str_param(params, "clientId")?.to_owned();
        let requested: Vec<String> = params
            .get("subscriptions")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        let mut inner = self.lock();
        let mut snapshots = Vec::new();
        let mut kept = HashSet::new();
        for channel in requested {
            if let Some(snap) = snapshot_of(&inner, &channel) {
                snapshots.push(snap);
                kept.insert(channel);
            }
        }
        if let Some(c) = inner.conns.get_mut(&conn_id) {
            c.initialized = true;
            c.client_id = client_id;
            c.subscriptions = kept;
        }
        Ok(json!({ "type": "snapshot", "snapshots": snapshots }))
    }

    fn subscribe(&self, conn_id: u64, params: &Value) -> RpcResult {
        let channel = str_param(params, "channel")?;
        // `flowControl` is an offer of windowed delivery. The host declines it by leaving
        // `flowControl` out of the result: the subscription uses ordinary delivery with the
        // snapshot in the result (AHP `SubscribeParams.flowControl`). VS Code's Agents window
        // always offers it, and treats an error as a session it cannot open.
        let mut inner = self.lock();
        let snap = snapshot_of(&inner, channel).ok_or_else(|| {
            RpcFailure::new(
                codes::SESSION_NOT_FOUND,
                format!("Unknown channel {channel}"),
            )
        })?;
        if let Some(c) = inner.conns.get_mut(&conn_id) {
            c.subscriptions.insert(channel.to_owned());
        }
        Ok(json!({ "snapshot": snap }))
    }

    fn list_sessions(&self) -> Value {
        let inner = self.lock();
        let mut items: Vec<_> = inner.sessions.values().map(|p| p.summary()).collect();
        items.sort_by(|a, b| b.modified_at.cmp(&a.modified_at));
        json!({ "items": items })
    }

    async fn create_session(self: &Arc<Self>, params: &Value) -> RpcResult {
        let channel = str_param(params, "channel")?.to_owned();
        let session_id = session_id_from_uri(&channel).ok_or_else(|| {
            RpcFailure::new(
                codes::INVALID_PARAMS,
                "channel must be <scheme>:/<id> with an id of letters, digits, - and _",
            )
        })?;
        if channel.starts_with("ahp-chat:") || channel == ROOT_URI {
            return Err(RpcFailure::new(
                codes::INVALID_PARAMS,
                "session channel uses a reserved URI scheme",
            ));
        }
        if let Some(provider) = params.get("provider").and_then(Value::as_str)
            && provider != AGENT_PROVIDER
        {
            return Err(RpcFailure::new(
                codes::PROVIDER_NOT_FOUND,
                format!("Unknown provider {provider}"),
            ));
        }
        let dir_uri = params
            .get("workingDirectories")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .and_then(Value::as_str)
            .ok_or_else(|| {
                RpcFailure::new(codes::INVALID_PARAMS, "workingDirectories is required")
            })?;
        let cwd = working_directory_from_uri(dir_uri).ok_or_else(|| {
            RpcFailure::new(
                codes::INVALID_PARAMS,
                "the working directory must be a local file: URI",
            )
        })?;
        if !Path::new(&cwd).is_dir() {
            return Err(RpcFailure::new(
                codes::INVALID_PARAMS,
                "the working directory does not exist",
            ));
        }
        // Invariant 9 / D5: fail closed. The person trusts a folder in the zycode app or
        // CLI; trust is never read from a file inside the project.
        if !self.daemon.workspace_gate.is_trusted(Path::new(&cwd)) {
            return Err(RpcFailure::new(
                codes::PERMISSION_DENIED,
                "This folder is not trusted. Trust it in the zycode app or CLI, then try again.",
            ));
        }
        {
            let mut inner = self.lock();
            if inner.channels.contains_key(&channel) || inner.sessions.contains_key(&session_id) {
                return Err(RpcFailure::new(
                    codes::SESSION_ALREADY_EXISTS,
                    "Session already exists",
                ));
            }
            inner
                .pending_uris
                .insert(session_id.clone(), channel.clone());
        }
        let created = self
            .daemon
            .create_session(CreateSessionRequest {
                cwd,
                session_id: Some(session_id.clone()),
                engine: None,
                permission_mode: None,
            })
            .await;
        if let Err(err) = created {
            self.lock().pending_uris.remove(&session_id);
            let reason = err.data.as_ref().and_then(|d| d.get("reason"));
            if reason.and_then(Value::as_str) == Some("session_already_exists") {
                return Err(RpcFailure::new(
                    codes::SESSION_ALREADY_EXISTS,
                    "Session already exists",
                ));
            }
            // The daemon log has the details; the client gets a short message.
            tracing::warn!(code = err.code, message = %err.message, "ahp: createSession failed");
            return Err(RpcFailure::new(
                codes::INTERNAL_ERROR,
                "The agent could not start. See the zycode daemon log.",
            ));
        }
        self.ensure_session(&session_id).await;
        Ok(Value::Null)
    }

    fn dispatch_action(self: &Arc<Self>, conn_id: u64, params: &Value) {
        let mut inner = self.lock();
        let Some(conn) = inner.conns.get(&conn_id) else {
            return;
        };
        let client_id = conn.client_id.clone();
        let tx = conn.tx.clone();
        let channel = params
            .get("channel")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let client_seq = params.get("clientSeq").and_then(Value::as_i64).unwrap_or(0);
        let origin = ActionOrigin {
            client_id,
            client_seq,
        };
        let action: StateAction = match params
            .get("action")
            .cloned()
            .map(serde_json::from_value::<StateAction>)
        {
            Some(Ok(a)) => a,
            _ => {
                // Not a valid action: there is nothing to echo. Tell the sender only.
                let _ = tx.send(notification(
                    "action",
                    json!({
                        "channel": channel,
                        "action": params.get("action").cloned().unwrap_or(Value::Null),
                        "serverSeq": inner.server_seq,
                        "origin": origin,
                        "rejectionReason": "Invalid action",
                    }),
                ));
                return;
            }
        };
        let now = now_unix_ms();
        // Read state and drafts change nothing in the root summary (title, status,
        // `modifiedAt`). Announcing a newer `modifiedAt` for them made VS Code mark the
        // session read again, in a loop.
        let changes_summary = !matches!(
            action,
            StateAction::ChatIsReadChanged(_) | StateAction::ChatDraftChanged(_)
        );
        let session_id = inner.channels.get(&channel).cloned();
        let outcome = match session_id
            .as_deref()
            .and_then(|id| inner.sessions.get_mut(id))
        {
            Some(p) if p.chat_uri() == channel => p.client_chat_action(&action, now),
            Some(_) => Err("Session actions are not supported by this host yet".to_owned()),
            None => Err("Unknown or unsupported channel".to_owned()),
        };
        match outcome {
            Err(reason) => {
                let env = next_envelope(&mut inner, &channel, action, Some(origin), Some(reason));
                broadcast(&inner, &env);
            }
            Ok((emitted, effect)) => {
                let session_id = session_id.unwrap_or_default();
                for (i, e) in emitted.into_iter().enumerate() {
                    let origin = (i == 0).then(|| origin.clone());
                    let env = next_envelope(&mut inner, &e.channel, e.action, origin, None);
                    broadcast(&inner, &env);
                }
                if changes_summary {
                    self.root_summary_changed(&mut inner, &session_id);
                }
                drop(inner);
                self.run_effect(session_id, effect);
            }
        }
    }

    fn run_effect(self: &Arc<Self>, session_id: String, effect: ClientEffect) {
        let hub = Arc::clone(self);
        tokio::spawn(async move {
            let daemon = &hub.daemon;
            let failed = match effect {
                ClientEffect::None => None,
                // The prompt call returns when the turn ends; its events come from the bus.
                ClientEffect::Prompt { text } => {
                    daemon.submit_prompt(&session_id, text).await.err()
                }
                ClientEffect::Cancel => daemon.cancel_session(&session_id).await.err(),
                ClientEffect::Approve {
                    request_id,
                    decision,
                } => match daemon.get_session_bus(&session_id).await {
                    Some(bus) => {
                        // `false`: another client answered first; its answer is already
                        // on the bus and the projection shows it.
                        let _ = bus.respond_approval(&request_id, decision).await;
                        None
                    }
                    None => None,
                },
            };
            if let Some(err) = failed {
                tracing::warn!(session = %session_id, code = err.code, message = %err.message, "ahp: daemon call failed");
                let mut inner = hub.lock();
                let now = now_unix_ms();
                let out = match inner.sessions.get_mut(&session_id) {
                    Some(p) => p.fail_client_turn("The agent did not accept the request.", now),
                    None => Vec::new(),
                };
                hub.broadcast_emitted(&mut inner, &session_id, out);
            }
        });
    }

    // ---- sessions -----------------------------------------------------------------------

    /// Follow a daemon session: projection from its snapshot, then a pump for its events.
    async fn ensure_session(self: &Arc<Self>, session_id: &str) {
        if self.lock().sessions.contains_key(session_id) {
            return;
        }
        let Some(bus) = self.daemon.get_session_bus(session_id).await else {
            return;
        };
        // Subscribe first, then take the snapshot: events in between are in `rx` with a
        // sequence at or below the snapshot's, and the projection skips them.
        let (_, mut rx) = bus.attach(None, None).await;
        let snapshot = bus.snapshot().await;
        let now = now_unix_ms();
        {
            let mut inner = self.lock();
            if inner.sessions.contains_key(session_id) {
                return;
            }
            let uri = inner.pending_uris.remove(session_id);
            let p = SessionProjection::from_snapshot(&snapshot, uri.as_deref(), now);
            inner
                .channels
                .insert(p.session_uri().to_owned(), session_id.to_owned());
            inner
                .channels
                .insert(p.chat_uri().to_owned(), session_id.to_owned());
            let summary = p.summary();
            inner.sessions.insert(session_id.to_owned(), p);
            let count = inner.sessions.len() as i64;
            let action: StateAction = serde_json::from_value(json!({
                "type": "root/activeSessionsChanged", "activeSessions": count,
            }))
            .expect("root action JSON matches ahp-types");
            if let Some(root) = inner.root.as_mut()
                && matches!(apply_action_to_root(root, &action), ReduceOutcome::Applied)
            {
                let env = next_envelope(&mut inner, ROOT_URI, action, None, None);
                broadcast(&inner, &env);
            }
            notify_root(
                &inner,
                "root/sessionAdded",
                json!({ "channel": ROOT_URI, "summary": summary }),
            );
        }
        tracing::info!(session = %session_id, "ahp: following session");

        let hub = Arc::clone(self);
        let session_id = session_id.to_owned();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = hub.daemon.wait_shutdown() => break,
                    res = rx.recv() => match res {
                        Ok(env) => hub.on_event(&session_id, &env),
                        Err(broadcast::error::RecvError::Lagged(n)) => {
                            // Phase H2 resynchronises clients; H0 keeps the projection
                            // going and logs the gap.
                            tracing::warn!(session = %session_id, missed = n, "ahp: session events lagged");
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    },
                }
            }
        });
    }

    fn on_event(&self, session_id: &str, env: &EventEnvelope) {
        let mut inner = self.lock();
        let out = match inner.sessions.get_mut(session_id) {
            Some(p) => p.apply_event(env),
            None => return,
        };
        self.broadcast_emitted(&mut inner, session_id, out);
    }

    fn broadcast_emitted(&self, inner: &mut HubInner, session_id: &str, out: Vec<Emitted>) {
        if out.is_empty() {
            return;
        }
        for e in out {
            let env = next_envelope(inner, &e.channel, e.action, None, None);
            broadcast(inner, &env);
        }
        self.root_summary_changed(inner, session_id);
    }

    fn root_summary_changed(&self, inner: &mut HubInner, session_id: &str) {
        let Some(p) = inner.sessions.get(session_id) else {
            return;
        };
        let s = p.summary();
        notify_root(
            inner,
            "root/sessionSummaryChanged",
            json!({
                "channel": ROOT_URI,
                "session": s.resource,
                "changes": { "title": s.title, "status": s.status, "modifiedAt": s.modified_at },
            }),
        );
    }
}

// ---- helpers ------------------------------------------------------------------------------

fn is_create_session(raw: &str) -> bool {
    serde_json::from_str::<Value>(raw)
        .ok()
        .and_then(|v| v.get("method").and_then(Value::as_str).map(str::to_owned))
        .is_some_and(|m| m == "createSession")
}

fn str_param<'a>(params: &'a Value, key: &str) -> Result<&'a str, RpcFailure> {
    params
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| RpcFailure::new(codes::INVALID_PARAMS, format!("{key} is required")))
}

fn error_frame(id: Value, err: &RpcFailure) -> String {
    let mut error = json!({ "code": err.code, "message": err.message });
    if let Some(data) = &err.data {
        error["data"] = data.clone();
    }
    json!({ "jsonrpc": "2.0", "id": id, "error": error }).to_string()
}

fn notification(method: &str, params: Value) -> String {
    json!({ "jsonrpc": "2.0", "method": method, "params": params }).to_string()
}

fn snapshot_of(inner: &HubInner, channel: &str) -> Option<Value> {
    let from_seq = inner.server_seq as i64;
    let state = if channel == ROOT_URI {
        SnapshotState::Root(Box::new(inner.root.clone()?))
    } else {
        let p = inner.sessions.get(inner.channels.get(channel)?)?;
        if p.session_uri() == channel {
            SnapshotState::Session(Box::new(p.session.clone()))
        } else if p.chat_uri() == channel {
            SnapshotState::Chat(Box::new(p.chat.clone()))
        } else {
            return None;
        }
    };
    serde_json::to_value(Snapshot {
        resource: channel.to_owned(),
        state,
        from_seq,
    })
    .ok()
}

fn next_envelope(
    inner: &mut HubInner,
    channel: &str,
    action: StateAction,
    origin: Option<ActionOrigin>,
    rejection_reason: Option<String>,
) -> ActionEnvelope {
    inner.server_seq += 1;
    ActionEnvelope {
        channel: channel.to_owned(),
        action,
        server_seq: inner.server_seq,
        origin,
        rejection_reason,
    }
}

fn broadcast(inner: &HubInner, env: &ActionEnvelope) {
    let Ok(params) = serde_json::to_value(env) else {
        return;
    };
    let frame = notification("action", params);
    for c in inner.conns.values() {
        if c.initialized && c.subscriptions.contains(&env.channel) {
            let _ = c.tx.send(frame.clone());
        }
    }
}

fn notify_root(inner: &HubInner, method: &str, params: Value) {
    let frame = notification(method, params);
    for c in inner.conns.values() {
        if c.initialized && c.subscriptions.contains(ROOT_URI) {
            let _ = c.tx.send(frame.clone());
        }
    }
}
