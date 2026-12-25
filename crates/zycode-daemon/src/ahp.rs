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
//! - `createSession` in a folder that is not trusted asks the calling client for its trust
//!   prompt (`vscode/requestWorkspaceTrust`); only `trusted: true` records trust, else it
//!   fails (invariant 9, decision D5).
//!
//! Design: `docs/specs/2026-12-05-ahp-host-design.md`. One chat per session. Resource commands are read-only
//! (`ahp/resources.rs`). Phase H1 added the settings pickers, the agent's models, slash
//! command completions, `resourceRead`, `disposeSession` and the session actions of a
//! client's own `activeClients` entry.
//! - Phase H2: `reconnect` replays the actions a client missed from a bounded log, else
//!   sends snapshots. `serverSeq` starts from the clock, so it grows across daemon restarts
//!   and a client of an earlier run gets snapshots. A reply that carries state (snapshots or
//!   replayed actions) goes out before any action that follows it.
//! - Phase H3: pending messages (steering goes to `zycode/session/steer`; queued messages and
//!   unused steering start the next turn), host-to-client requests (the trust prompt), and
//!   `resourceRead` of the `zycode-content:` texts behind a tool call's file edits.

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::SocketAddr;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::handshake::server::{
    ErrorResponse, Request as WsRequest, Response as WsResponse,
};
use tokio_tungstenite::tungstenite::http::StatusCode;
use zycode_ahp::ahp::reducers::{ReduceOutcome, apply_action_to_root};
use zycode_ahp::ahp_types::actions::{ActionEnvelope, ActionOrigin};
use zycode_ahp::ahp_types::state::{RootState, Snapshot, SnapshotState};
use zycode_ahp::ahp_types::{SUPPORTED_PROTOCOL_VERSIONS, StateAction, negotiate_protocol_version};
use zycode_ahp::config::{self, ConfigChoice};
use zycode_ahp::context_card::{self, ContextCommand};
use zycode_ahp::{
    AGENT_PROVIDER, CONTENT_SCHEME, ClientEffect, Emitted, SessionProjection, agents_json,
    changeset_session_id, file_uri, root_state, session_id_from_uri, terminal_session_id,
    working_directory_from_uri,
};
use zycode_protocol::{CreateSessionRequest, EventEnvelope, ModelChoice};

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
/// Most actions the replay log keeps for `reconnect`.
const MAX_LOG_ACTIONS: usize = 4096;
/// Most bytes (serialized envelopes) the replay log keeps.
const MAX_LOG_BYTES: usize = 16 * 1024 * 1024;
/// How long the host waits for the person to answer a trust prompt.
const TRUST_PROMPT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(600);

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
    /// The folder that `resourceResolve` and `resourceList` show in place of the user's home
    /// directory (decision D6; tests). `None`: the home directory. Trusted folders, the
    /// folders of sessions and the recorded start folder are shown in both cases.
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
    /// Frames held back while a reply with state is on its way (`hold_until_reply`).
    held: Option<Vec<String>>,
}

impl Conn {
    fn send(&mut self, frame: String) {
        match &mut self.held {
            Some(held) => held.push(frame),
            None => {
                let _ = self.tx.send(frame);
            }
        }
    }

    /// Hold the frames that follow until the reply to the current request is sent, so a
    /// client sees a snapshot or replay before the actions after it.
    fn hold_until_reply(&mut self) {
        self.held.get_or_insert_with(Vec::new);
    }

    /// Send nothing more, and close the WebSocket so that the client reconnects (an empty
    /// frame tells the writer to close).
    fn close_for_resync(&mut self) {
        self.initialized = false;
        self.subscriptions.clear();
        self.held = None;
        let _ = self.tx.send(String::new());
    }
}

/// One action in the replay log.
struct Logged {
    seq: u64,
    channel: String,
    envelope: Value,
    bytes: usize,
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
    /// The agent's models and thinking levels, as the latest session told them (the agent's
    /// configuration is the same for all sessions).
    models: Vec<ModelChoice>,
    thinking_levels: Vec<String>,
    /// Daemon session id → the summary fields last sent in `root/sessionSummaryChanged`.
    notified: HashMap<String, Value>,
    /// Daemon session id → the queue of its clients' effects (`run_effects`).
    effects: HashMap<String, mpsc::UnboundedSender<ClientEffect>>,
    /// The latest actions, oldest first, for `reconnect`.
    log: VecDeque<Logged>,
    log_bytes: usize,
    /// A client that saw up to this `serverSeq` (or later) can get a replay; one that saw
    /// less gets snapshots. It moves up when the log drops an action, and to the current
    /// `serverSeq` when a session's state is rebuilt.
    replay_floor: u64,
    /// Requests the host sent to a client, by JSON-RPC id: the connection and the waiter.
    requests: HashMap<u64, (u64, oneshot::Sender<Result<Value, Value>>)>,
    next_request: u64,
    /// Daemon session id → its bus, for the question count below.
    buses: HashMap<String, Arc<crate::session_bus::SessionBus>>,
    /// Daemon session id → the host's count as a client that shows form questions, while a
    /// connection subscribes to the session's chat (`sync_question_clients`).
    question_clients: HashMap<String, crate::session_bus::QuestionClientGuard>,
    /// Daemon session id → ends the task that follows the session's events, when dropped.
    pumps: HashMap<String, oneshot::Sender<()>>,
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
            inner: Mutex::new({
                let base = seq_base();
                HubInner {
                    root: Some(root_state(0, &[])),
                    server_seq: base,
                    replay_floor: base,
                    ..HubInner::default()
                }
            }),
            next_conn: AtomicU64::new(1),
        })
    }

    /// Accept connections and follow the daemon's sessions until shutdown.
    pub async fn run(self: Arc<Self>, listener: TcpListener) {
        // D3: the Agents window shows every daemon session, also those of other clients.
        let mut changes = self.daemon.subscribe_sessions_changed();
        for meta in self.daemon.list_sessions().await {
            self.ensure_session(&meta.session_id).await;
        }
        loop {
            tokio::select! {
                _ = self.daemon.wait_shutdown() => break,
                res = changes.recv() => match res {
                    // Added or removed: what the daemon has now counts, not the event. A session
                    // can close and open again before the event comes here.
                    Ok(change) => self.ensure_session(&change.session_id).await,
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        let followed: Vec<String> = self.lock().sessions.keys().cloned().collect();
                        let live = self.daemon.list_sessions().await;
                        for id in followed.into_iter().chain(live.into_iter().map(|m| m.session_id)) {
                            self.ensure_session(&id).await;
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
        #[allow(
            clippy::result_large_err,
            reason = "tungstenite gives the error type of the upgrade callback"
        )]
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
                if text.is_empty() {
                    // `Conn::close_for_resync`: 1012 (service restart) asks the client to
                    // connect again; its `reconnect` gets snapshots.
                    let frame = tokio_tungstenite::tungstenite::protocol::CloseFrame {
                        code: tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode::Restart,
                        reason: "state resynchronised".into(),
                    };
                    let _ = write.send(WsMessage::Close(Some(frame))).await;
                    break;
                }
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
                held: None,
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
                            tokio::spawn(async move {
                                let reply = hub.handle_frame(conn_id, &text).await;
                                hub.send_reply(conn_id, reply);
                            });
                        } else {
                            let reply = self.handle_frame(conn_id, &text).await;
                            self.send_reply(conn_id, reply);
                        }
                    }
                    Some(Ok(WsMessage::Close(_))) | None | Some(Err(_)) => break,
                    Some(Ok(_)) => {}
                },
            }
        }

        self.forget_connection(conn_id);
        drop(tx);
        let _ = writer.await;
        self.daemon.attached_clients.fetch_sub(1, Ordering::SeqCst);
        tracing::info!(%peer, "ahp: client disconnected");
    }

    // ---- JSON-RPC ---------------------------------------------------------------------

    /// Send a reply (if the request had an id), then the frames held back behind it.
    fn send_reply(&self, conn_id: u64, reply: Option<String>) {
        let mut inner = self.lock();
        let Some(conn) = inner.conns.get_mut(&conn_id) else {
            return;
        };
        if let Some(reply) = reply {
            let _ = conn.tx.send(reply);
        }
        for frame in conn.held.take().unwrap_or_default() {
            let _ = conn.tx.send(frame);
        }
    }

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
            // A response to a request of the host (`ask_client`).
            if let Some(id) = id.as_ref().and_then(Value::as_u64) {
                let waiter = {
                    let mut inner = self.lock();
                    match inner.requests.get(&id) {
                        Some((conn, _)) if *conn == conn_id => inner.requests.remove(&id),
                        _ => None,
                    }
                };
                if let Some((_, tx)) = waiter {
                    let answer = match msg.get("error") {
                        Some(err) => Err(err.clone()),
                        None => Ok(msg.get("result").cloned().unwrap_or(Value::Null)),
                    };
                    let _ = tx.send(answer);
                }
            }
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
                log_refusal(method, &err);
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
        // AHP: the server answers `ping` whether or not the client has initialized.
        if method != "initialize" && method != "reconnect" && method != "ping" {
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
                let mut inner = self.lock();
                if let Some(c) = inner.conns.get_mut(&conn_id) {
                    c.subscriptions.remove(channel);
                }
                sync_question_clients(&mut inner);
                Ok(Value::Null)
            }
            "listSessions" => Ok(self.list_sessions()),
            "createSession" => self.create_session(conn_id, &params).await,
            "disposeSession" => self.dispose_session(&params).await,
            "dispatchAction" => {
                self.dispatch_action(conn_id, &params);
                Ok(Value::Null)
            }
            "fetchTurns" => self.fetch_turns(&params),
            "resolveSessionConfig" => Ok(self.resolve_session_config(&params)),
            "completions" => self.completions(&params),
            "resourceResolve" => resources::resolve(&params, &self.browse_roots(), |path| {
                self.daemon.workspace_gate.trusted_ancestor(path)
            }),
            "resourceList" => resources::list(&params, &self.browse_roots(), |path| {
                self.daemon.workspace_gate.trusted_ancestor(path)
            }),
            "resourceRead" if is_content_uri(&params) => self.read_content(&params),
            "resourceRead" => resources::read(&params, &self.read_roots(), |path| {
                self.daemon.workspace_gate.trusted_ancestor(path)
            }),
            // VS Code's own notification: the permission rules of its managed (policy)
            // settings. zycode's permissions come from the agent's configuration and the
            // person's answers, never from a client (invariant 8); it is accepted and
            // ignored.
            "setClientManagedSettingsPermissions" => Ok(Value::Null),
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
            c.hold_until_reply();
        }
        sync_question_clients(&mut inner);
        drop(inner);
        // Where the Agents window's folder picker starts: the folder that the VS Code
        // extension recorded (the one an editor window has open, or the one the user chose
        // in the extension's folder dialog), else the home directory.
        let home_dir = resources::start_folder(&self.daemon.home)
            .or_else(resources::home_dir)
            .map(|h| file_uri(&h.to_string_lossy()));
        let mut result = json!({
            "protocolVersion": version,
            "serverSeq": server_seq,
            "serverInfo": { "name": "zycode-daemon", "version": env!("CARGO_PKG_VERSION") },
            "snapshots": snapshots,
            "environment": { "pathStyle": if cfg!(windows) { "windows" } else { "posix" } },
            // The Agents window sends `completions` only after one of these characters;
            // without them it never asks for the agent's slash commands.
            "completionTriggerCharacters": ["/"],
        });
        if let Some(dir) = home_dir {
            result["defaultDirectory"] = json!(dir);
        }
        Ok(result)
    }

    /// `reconnect`: the actions the client missed on the channels it was subscribed to,
    /// when the log still has all of them (`replay`); else a snapshot of each channel
    /// (`snapshot`). A channel that no longer exists is left out (`missing` in a replay).
    fn reconnect(&self, conn_id: u64, params: &Value) -> RpcResult {
        let client_id = str_param(params, "clientId")?.to_owned();
        let last_seen = params
            .get("lastSeenServerSeq")
            .and_then(Value::as_u64)
            .ok_or_else(|| {
                RpcFailure::new(codes::INVALID_PARAMS, "lastSeenServerSeq is required")
            })?;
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
        let (kept, missing): (Vec<String>, Vec<String>) = requested
            .into_iter()
            .partition(|channel| channel_exists(&inner, channel));
        let kept_set: HashSet<String> = kept.iter().cloned().collect();
        // `last_seen` above `server_seq`: the client saw an earlier run of the host whose
        // numbers went further (the clock went back); it cannot be replayed.
        let replay = last_seen >= inner.replay_floor && last_seen <= inner.server_seq;
        let result = if replay {
            let actions: Vec<Value> = inner
                .log
                .iter()
                .filter(|l| l.seq > last_seen && kept_set.contains(&l.channel))
                .map(|l| l.envelope.clone())
                .collect();
            json!({ "type": "replay", "actions": actions, "missing": missing })
        } else {
            let snapshots: Vec<Value> = kept
                .iter()
                .filter_map(|channel| snapshot_of(&inner, channel))
                .collect();
            json!({ "type": "snapshot", "snapshots": snapshots })
        };
        if let Some(c) = inner.conns.get_mut(&conn_id) {
            c.initialized = true;
            c.client_id = client_id;
            c.subscriptions = kept_set;
            c.hold_until_reply();
        }
        sync_question_clients(&mut inner);
        tracing::info!(conn = conn_id, replay, "ahp: reconnect");
        Ok(result)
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
            c.hold_until_reply();
        }
        sync_question_clients(&mut inner);
        Ok(json!({ "snapshot": snap }))
    }

    fn list_sessions(&self) -> Value {
        let inner = self.lock();
        let mut items: Vec<_> = inner.sessions.values().map(|p| p.summary()).collect();
        items.sort_by(|a, b| b.modified_at.cmp(&a.modified_at));
        json!({ "items": items })
    }

    async fn create_session(self: &Arc<Self>, conn_id: u64, params: &Value) -> RpcResult {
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
        let choice = match params.get("config").and_then(Value::as_object) {
            Some(values) => config::check(values, &self.known_thinking_levels())
                .map_err(|e| RpcFailure::new(codes::INVALID_PARAMS, e))?,
            None => ConfigChoice::default(),
        };
        // Invariant 9 / D5: fail closed. The person trusts a folder in the zycode app or
        // CLI, or in the trust prompt that the client shows when the host asks; trust is
        // never read from a file inside the project.
        if !self
            .daemon
            .workspace_gate
            .is_trusted_async(Path::new(&cwd))
            .await
            && !self.ask_for_trust(conn_id, dir_uri, &cwd).await
        {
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
                // The daemon checks it again: `always-approve` needs a trusted folder.
                permission_mode: choice.permission_mode.clone(),
                ..Default::default()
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
        if let Some(level) = choice.thinking_level
            && let Err(err) = self.daemon.set_thinking_level(&session_id, level).await
        {
            // The session keeps the agent's level; its config shows that level.
            tracing::warn!(code = err.code, message = %err.message, "ahp: thinking level refused");
        }
        self.ensure_session(&session_id).await;
        if let Some(entry) = params.get("activeClient").cloned() {
            let mut inner = self.lock();
            let client_id = inner
                .conns
                .get(&conn_id)
                .map(|c| c.client_id.clone())
                .unwrap_or_default();
            let out = match inner.sessions.get_mut(&session_id) {
                Some(p) => p
                    .set_active_client(entry, &client_id)
                    .unwrap_or_else(|reason| {
                        tracing::warn!(%reason, "ahp: createSession activeClient ignored");
                        Vec::new()
                    }),
                None => Vec::new(),
            };
            broadcast_all(&mut inner, out);
        }
        Ok(Value::Null)
    }

    /// `resourceRead` of a file text that a session keeps for the diff view of its edits.
    fn read_content(&self, params: &Value) -> RpcResult {
        let uri = str_param(params, "uri")?;
        let session_id = uri
            .strip_prefix(CONTENT_SCHEME)
            .and_then(|rest| rest.strip_prefix(":/"))
            .and_then(|rest| rest.split('/').next())
            .unwrap_or("");
        let inner = self.lock();
        let text = inner
            .sessions
            .get(session_id)
            .and_then(|p| p.content(uri))
            .ok_or_else(|| RpcFailure::new(codes::NOT_FOUND, "The content is not kept any more"))?;
        Ok(resources::read_result(params, text.as_bytes().to_vec()))
    }

    /// D5: ask the client to show its trust prompt for an untrusted folder
    /// (`vscode/requestWorkspaceTrust`). On `trusted: true` the daemon records trust for the
    /// folder as it is now (its fingerprint), as when the person trusts it in the zycode app.
    /// Any other answer, an error, or a closed connection is a refusal.
    ///
    /// The list of folders that VS Code trusts and forwards in its settings is not used: only
    /// this answer, given for this folder, counts.
    async fn ask_for_trust(&self, conn_id: u64, dir_uri: &str, cwd: &str) -> bool {
        let answer = self
            .ask_client(
                conn_id,
                "vscode/requestWorkspaceTrust",
                json!({ "workspace": dir_uri }),
                TRUST_PROMPT_TIMEOUT,
            )
            .await;
        let trusted = matches!(&answer, Ok(v) if v.get("trusted") == Some(&Value::Bool(true)));
        tracing::info!(conn = conn_id, trusted, "ahp: trust prompt answered");
        if !trusted {
            return false;
        }
        match self
            .daemon
            .workspace_gate
            .set_trusted_async(Path::new(cwd), true)
            .await
        {
            Ok(_) => true,
            Err(err) => {
                tracing::warn!(error = %err, "ahp: could not record trust");
                false
            }
        }
    }

    /// Send a request to one client and wait for its answer. `Err` holds the client's error,
    /// or `null` when the connection closed or the time ran out.
    async fn ask_client(
        &self,
        conn_id: u64,
        method: &str,
        params: Value,
        timeout: std::time::Duration,
    ) -> Result<Value, Value> {
        let (tx, rx) = oneshot::channel();
        let id = {
            let mut inner = self.lock();
            inner.next_request += 1;
            let id = inner.next_request;
            let Some(conn) = inner.conns.get_mut(&conn_id) else {
                return Err(Value::Null);
            };
            conn.send(
                json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
                    .to_string(),
            );
            inner.requests.insert(id, (conn_id, tx));
            id
        };
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(answer)) => answer,
            _ => {
                self.lock().requests.remove(&id);
                Err(Value::Null)
            }
        }
    }

    /// `disposeSession`: close a session that nothing was said in (VS Code disposes a
    /// session it made and did not use). Its agent stops and the daemon forgets it. A
    /// session with messages, a turn, or another client is kept: zycode does not delete
    /// history from here, and the session file stays in any case.
    async fn dispose_session(self: &Arc<Self>, params: &Value) -> RpcResult {
        let channel = str_param(params, "channel")?;
        let session_id = {
            let inner = self.lock();
            match inner.channels.get(channel) {
                Some(id)
                    if inner
                        .sessions
                        .get(id)
                        .is_some_and(|p| p.session_uri() == channel) =>
                {
                    id.clone()
                }
                _ => {
                    return Err(RpcFailure::new(
                        codes::SESSION_NOT_FOUND,
                        format!("Unknown session {channel}"),
                    ));
                }
            }
        };
        // The hub's own event subscription is one.
        let closed = self
            .daemon
            .close_unused_session(&session_id, 1)
            .await
            .map_err(|e| RpcFailure::new(codes::SESSION_NOT_FOUND, e.message))?;
        if !closed {
            return Err(RpcFailure::new(
                codes::PERMISSION_DENIED,
                "zycode keeps a session that has messages or that another client uses",
            ));
        }
        forget_session(&mut self.lock(), &session_id);
        tracing::info!(session = %session_id, "ahp: disposed an unused session");
        Ok(Value::Null)
    }

    /// `fetchTurns`: every turn the daemon keeps is in the chat snapshot, so there is no
    /// older page and no cursor (`ChatState.turnsNextCursor` is never set).
    fn fetch_turns(&self, params: &Value) -> RpcResult {
        let channel = str_param(params, "channel")?;
        let known = {
            let inner = self.lock();
            inner
                .channels
                .get(channel)
                .and_then(|id| inner.sessions.get(id))
                .is_some_and(|p| p.chat_uri() == channel)
        };
        if !known {
            return Err(RpcFailure::new(
                codes::SESSION_NOT_FOUND,
                format!("Unknown chat {channel}"),
            ));
        }
        if params.get("cursor").is_some_and(|c| !c.is_null()) {
            return Err(RpcFailure::new(
                codes::INVALID_PARAMS,
                "Unrecognized fetchTurns cursor",
            ));
        }
        Ok(json!({}))
    }

    /// `resolveSessionConfig`: the settings schema for a new session, and the values the
    /// client chose that the schema accepts (the others are dropped, so a stale choice does
    /// not stop the window from starting a session).
    fn resolve_session_config(&self, params: &Value) -> Value {
        let levels = self.known_thinking_levels();
        let mut values = serde_json::Map::new();
        if let Some(chosen) = params.get("config").and_then(Value::as_object) {
            for (key, value) in chosen {
                let one = serde_json::Map::from_iter([(key.clone(), value.clone())]);
                if let Ok(choice) = config::check(&one, &levels) {
                    values.extend(choice.values());
                }
            }
        }
        json!({ "schema": config::schema(&levels), "values": values })
    }

    /// The thinking levels to offer: the agent's, once a session has told them.
    fn known_thinking_levels(&self) -> Vec<String> {
        let inner = self.lock();
        if inner.thinking_levels.is_empty() && inner.sessions.is_empty() {
            config::DEFAULT_THINKING_LEVELS
                .iter()
                .map(|l| (*l).to_owned())
                .collect()
        } else {
            inner.thinking_levels.clone()
        }
    }

    /// `completions` for a user message: the agent's slash commands, when the text before
    /// the cursor is `/` and the start of a command name.
    fn completions(&self, params: &Value) -> RpcResult {
        let channel = str_param(params, "channel")?;
        let text = str_param(params, "text")?;
        let offset = params
            .get("offset")
            .and_then(Value::as_u64)
            .ok_or_else(|| RpcFailure::new(codes::INVALID_PARAMS, "offset is required"))?;
        let commands = {
            let inner = self.lock();
            let p = inner
                .channels
                .get(channel)
                .and_then(|id| inner.sessions.get(id))
                .ok_or_else(|| {
                    RpcFailure::new(
                        codes::SESSION_NOT_FOUND,
                        format!("Unknown channel {channel}"),
                    )
                })?;
            let mut commands = p.meta().commands.clone();
            // `/context` is the daemon's own command (the usage card); an agent command of
            // the same name wins.
            if !commands
                .iter()
                .any(|c| c.name == context_card::CONTEXT_COMMAND)
            {
                commands.push(zycode_protocol::SlashCommand {
                    name: context_card::CONTEXT_COMMAND.to_owned(),
                    description: context_card::CONTEXT_COMMAND_DESCRIPTION.to_owned(),
                });
            }
            commands
        };
        if params.get("kind").and_then(Value::as_str) != Some("userMessage") {
            return Ok(json!({ "items": [] }));
        }
        let units: Vec<u16> = text.encode_utf16().collect();
        let offset = usize::try_from(offset).unwrap_or(usize::MAX);
        if offset > units.len() {
            return Err(RpcFailure::new(
                codes::INVALID_PARAMS,
                "offset is past the end of text",
            ));
        }
        let before = String::from_utf16_lossy(&units[..offset]);
        let Some(partial) = before.strip_prefix('/') else {
            return Ok(json!({ "items": [] }));
        };
        if partial.chars().any(char::is_whitespace) {
            return Ok(json!({ "items": [] }));
        }
        let partial = partial.to_lowercase();
        let items: Vec<Value> = commands
            .iter()
            .filter(|c| c.name.to_lowercase().starts_with(&partial))
            .map(|c| {
                // The text stays in the message (`/name args`); the agent reads its own
                // commands from it. The attachment only labels the item.
                let attachment = json!({ "type": "simple", "label": format!("/{}", c.name) });
                json!({
                    "insertText": format!("/{} ", c.name),
                    "rangeStart": 0,
                    "rangeEnd": offset,
                    "attachment": attachment,
                })
            })
            .collect();
        Ok(json!({ "items": items }))
    }

    /// The folders that the folder picker (`resourceResolve`, `resourceList`) may show besides
    /// trusted folders (decision D6, changed on 2026-12-08): the home directory (or
    /// `AhpConfig::browse_root`), the working directories of the daemon's sessions, and the
    /// start folder that the VS Code extension recorded.
    fn browse_roots(&self) -> Vec<std::path::PathBuf> {
        let mut roots = self.read_roots();
        roots.extend(self.browse_root.clone().or_else(resources::home_dir));
        roots.extend(resources::start_folder(&self.daemon.home));
        roots
    }

    /// The folders `resourceRead` may read besides trusted folders: the working directories
    /// of the daemon's sessions (design section 5).
    fn read_roots(&self) -> Vec<std::path::PathBuf> {
        let inner = self.lock();
        inner
            .sessions
            .values()
            .map(|p| std::path::PathBuf::from(&p.meta().cwd))
            .collect()
    }

    /// A connection closed: drop it, and when it was the client's last one, its entries in
    /// `activeClients`.
    fn forget_connection(&self, conn_id: u64) {
        let mut inner = self.lock();
        // Its open requests get no answer: their waiters see a closed channel.
        inner.requests.retain(|_, (conn, _)| *conn != conn_id);
        let Some(conn) = inner.conns.remove(&conn_id) else {
            return;
        };
        sync_question_clients(&mut inner);
        if conn.client_id.is_empty() || inner.conns.values().any(|c| c.client_id == conn.client_id)
        {
            return;
        }
        let mut out = Vec::new();
        for p in inner.sessions.values_mut() {
            out.extend(p.remove_active_client(&conn.client_id));
        }
        broadcast_all(&mut inner, out);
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
        // Read state, drafts and settings do not move `modifiedAt` (the projection keeps
        // it), and an unchanged summary is not announced (`root_summary_changed`).
        let client_id = origin.client_id.clone();
        let session_id = inner.channels.get(&channel).cloned().or_else(|| {
            changeset_session_id(&channel)
                .or_else(|| terminal_session_id(&channel))
                .map(str::to_owned)
        });
        let outcome = match session_id
            .as_deref()
            .and_then(|id| inner.sessions.get_mut(id))
        {
            Some(p) if p.chat_uri() == channel => p.client_chat_action(&action, now),
            Some(p) if p.session_uri() == channel => p.client_session_action(&action, &client_id),
            Some(p) => Err(p.client_resource_action(&channel, &action)),
            None => Err("Unknown or unsupported channel".to_owned()),
        };
        match outcome {
            Err(reason) => {
                let env = next_envelope(&mut inner, &channel, action, Some(origin), Some(reason));
                broadcast(&mut inner, &env);
            }
            Ok((emitted, effect)) => {
                let session_id = session_id.unwrap_or_default();
                for (i, e) in emitted.into_iter().enumerate() {
                    let origin = (i == 0).then(|| origin.clone());
                    let env = next_envelope(&mut inner, &e.channel, e.action, origin, None);
                    broadcast(&mut inner, &env);
                }
                self.root_summary_changed(&mut inner, &session_id);
                drop(inner);
                self.run_effect(session_id, effect);
            }
        }
    }

    /// Queue a client's effect for its session. A session's effects run one after another,
    /// in the order of the clients' actions; see `apply_effect`.
    fn run_effect(self: &Arc<Self>, session_id: String, effect: ClientEffect) {
        if matches!(effect, ClientEffect::None) {
            return;
        }
        let inner = self.lock();
        if let Some(tx) = inner.effects.get(&session_id) {
            let _ = tx.send(effect);
        }
    }

    async fn run_effects(
        self: Arc<Self>,
        session_id: String,
        mut rx: mpsc::UnboundedReceiver<ClientEffect>,
    ) {
        while let Some(effect) = rx.recv().await {
            self.apply_effect(&session_id, effect).await;
        }
    }

    /// Make one effect's daemon call. A prompt is done here once its turn has begun (the
    /// turn goes on by itself), so a cancel that follows it is applied to that turn and is
    /// not lost before the turn exists.
    async fn apply_effect(self: &Arc<Self>, session_id: &str, effect: ClientEffect) {
        let daemon = &self.daemon;
        let failed = match effect {
            ClientEffect::None => None,
            ClientEffect::Prompt { text, model } => {
                if let Some(command) = context_card::parse_context_command(&text)
                    && !self.agent_has_command(session_id, context_card::CONTEXT_COMMAND)
                {
                    // `/context`: the daemon answers it; it does not go to the agent.
                    self.answer_context(session_id, command).await;
                    return;
                }
                let switched = match model {
                    Some(model) => daemon.set_model(session_id, model).await.err(),
                    None => None,
                };
                match switched {
                    Some(err) => Some(err),
                    None => self.start_prompt(session_id, text).await,
                }
            }
            ClientEffect::SetConfig(choice) => {
                let mut failed = None;
                if let Some(mode) = choice.permission_mode {
                    failed = daemon.set_permission_mode(session_id, mode).await.err();
                }
                if failed.is_none()
                    && let Some(level) = choice.thinking_level
                {
                    failed = daemon.set_thinking_level(session_id, level).await.err();
                }
                if let Some(err) = failed {
                    // Not a turn: the settings go back to what the daemon has.
                    tracing::warn!(session = %session_id, code = err.code, message = %err.message, "ahp: settings refused");
                    let mut inner = self.lock();
                    let out = match inner.sessions.get_mut(session_id) {
                        Some(p) => p.revert_config(),
                        None => Vec::new(),
                    };
                    broadcast_all(&mut inner, out);
                }
                None
            }
            ClientEffect::Cancel => daemon.cancel_session(session_id).await.err(),
            ClientEffect::Steer { id, text } => {
                let (queued, reason) = match daemon
                    .steer_session(session_id, id.clone(), text)
                    .await
                {
                    Ok(r) => (r.queued, r.reason),
                    Err(err) => {
                        tracing::warn!(session = %session_id, code = err.code, message = %err.message, "ahp: steer refused");
                        (false, None)
                    }
                };
                {
                    let mut inner = self.lock();
                    let out = match inner.sessions.get_mut(session_id) {
                        Some(p) => p.on_steer_result(&id, queued, reason.as_deref()),
                        None => Vec::new(),
                    };
                    self.broadcast_emitted(&mut inner, session_id, out);
                }
                // Not taken because the turn ended: it starts the next one.
                self.start_next_queued(session_id);
                None
            }
            ClientEffect::Answer { request_id, result } => {
                if let Some(bus) = daemon.get_session_bus(session_id).await {
                    // `false`: another client answered first.
                    let _ = bus.respond_question(&request_id, result).await;
                }
                None
            }
            ClientEffect::Approve {
                request_id,
                decision,
            } => {
                if let Some(bus) = daemon.get_session_bus(session_id).await {
                    // `false`: another client answered first; its answer is already on the
                    // bus and the projection shows it.
                    let _ = bus.respond_approval(&request_id, decision).await;
                }
                None
            }
        };
        if let Some(err) = failed {
            self.client_turn_failed(session_id, &err);
        }
    }

    /// Start a prompt's turn; return when it has begun. A failure before the turn begins is
    /// returned; a failure of the turn later ends the client's turn when it comes.
    async fn start_prompt(
        self: &Arc<Self>,
        session_id: &str,
        text: String,
    ) -> Option<zycode_protocol::RpcError> {
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let hub = Arc::clone(self);
        let id = session_id.to_owned();
        // The prompt call returns when the turn ends; its events come from the bus.
        let turn =
            tokio::spawn(async move { hub.daemon.submit_prompt_with(&id, text, started_tx).await });
        if started_rx.await.is_ok() {
            let hub = Arc::clone(self);
            let id = session_id.to_owned();
            tokio::spawn(async move {
                if let Ok(Err(err)) = turn.await {
                    hub.client_turn_failed(&id, &err);
                }
            });
            return None;
        }
        // The call ended before a turn began.
        match turn.await {
            Ok(Err(err)) => Some(err),
            _ => None,
        }
    }

    /// The agent of the session announces a slash command of this name.
    fn agent_has_command(&self, session_id: &str, name: &str) -> bool {
        let inner = self.lock();
        inner
            .sessions
            .get(session_id)
            .is_some_and(|p| p.meta().commands.iter().any(|c| c.name == name))
    }

    /// Answer `/context` or `/context exact` with the detailed usage card (ACP `X13`), in
    /// the turn that the client started. An agent without it gets a line that says so.
    async fn answer_context(self: &Arc<Self>, session_id: &str, command: ContextCommand) {
        let answer = match command {
            ContextCommand::Usage => Ok(context_card::CONTEXT_USAGE.to_owned()),
            _ => match self
                .daemon
                .session_context(session_id, command.count().map(str::to_owned))
                .await
            {
                Ok(raw) => {
                    context_card::render_context_card(&raw, command == ContextCommand::Provider)
                        .ok_or_else(|| {
                            "The agent sent a context report that zycode cannot read.".to_owned()
                        })
                }
                Err(err) if err.code == zycode_protocol::error_codes::METHOD_NOT_FOUND => {
                    Ok(context_card::CONTEXT_UNSUPPORTED.to_owned())
                }
                Err(err) => {
                    tracing::warn!(session = %session_id, code = err.code, message = %err.message, "ahp: context refused");
                    Err(format!("Could not read the context: {}", err.message))
                }
            },
        };
        {
            let mut inner = self.lock();
            let now = now_unix_ms();
            let out = match inner.sessions.get_mut(session_id) {
                Some(p) => match &answer {
                    Ok(markdown) => p.answer_client_turn(markdown, now),
                    Err(message) => p.fail_client_turn(message, now),
                },
                None => Vec::new(),
            };
            self.broadcast_emitted(&mut inner, session_id, out);
        }
        self.start_next_queued(session_id);
    }

    /// A daemon call for a client failed: end the client's turn if it is still open.
    fn client_turn_failed(self: &Arc<Self>, session_id: &str, err: &zycode_protocol::RpcError) {
        tracing::warn!(session = %session_id, code = err.code, message = %err.message, "ahp: daemon call failed");
        {
            let mut inner = self.lock();
            let now = now_unix_ms();
            let out = match inner.sessions.get_mut(session_id) {
                Some(p) => p.fail_client_turn("The agent did not accept the request.", now),
                None => Vec::new(),
            };
            self.broadcast_emitted(&mut inner, session_id, out);
        }
        self.start_next_queued(session_id);
    }

    /// When the session's chat is idle and has pending messages, start a turn with the next
    /// one (D4: a message sent while a turn runs is steering or waits in the queue).
    fn start_next_queued(self: &Arc<Self>, session_id: &str) {
        let effect = {
            let mut inner = self.lock();
            let (out, effect) = match inner.sessions.get_mut(session_id) {
                Some(p) => p.next_queued_turn(now_unix_ms()),
                None => return,
            };
            self.broadcast_emitted(&mut inner, session_id, out);
            effect
        };
        self.run_effect(session_id.to_owned(), effect);
    }

    // ---- sessions -----------------------------------------------------------------------

    /// Follow a daemon session: projection from its snapshot, then a pump for its events. A
    /// session that the daemon no longer has goes from the host, and so does the old one when a
    /// session was closed and opened again.
    async fn ensure_session(self: &Arc<Self>, session_id: &str) {
        let bus = self.daemon.get_session_bus(session_id).await;
        {
            let mut inner = self.lock();
            match (inner.buses.get(session_id), &bus) {
                (Some(followed), Some(bus)) if Arc::ptr_eq(followed, bus) => return,
                (Some(_), _) => forget_session(&mut inner, session_id),
                (None, _) => {}
            }
        }
        let Some(bus) = bus else {
            return;
        };
        // Subscribe first, then take the snapshot: events in between are in `rx` with a
        // sequence at or below the snapshot's, and the projection skips them.
        let (_, mut rx) = bus.attach(None, None).await;
        let pump_bus = Arc::clone(&bus);
        let snapshot = bus.snapshot().await;
        let now = now_unix_ms();
        let (follows, mut ended) = oneshot::channel::<()>();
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
            inner
                .notified
                .insert(session_id.to_owned(), summary_changes(&summary));
            let meta = p.meta().clone();
            inner.sessions.insert(session_id.to_owned(), p);
            inner.buses.insert(session_id.to_owned(), Arc::clone(&bus));
            inner.pumps.insert(session_id.to_owned(), follows);
            let (effect_tx, effect_rx) = mpsc::unbounded_channel();
            inner.effects.insert(session_id.to_owned(), effect_tx);
            tokio::spawn(Arc::clone(self).run_effects(session_id.to_owned(), effect_rx));
            let count = inner.sessions.len() as i64;
            apply_root(
                &mut inner,
                json!({ "type": "root/activeSessionsChanged", "activeSessions": count }),
            );
            learn_agent_options(&mut inner, &meta);
            notify_root(
                &mut inner,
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
                    // First: an event that waits is of a session that is gone.
                    biased;
                    _ = &mut ended => break,
                    _ = hub.daemon.wait_shutdown() => break,
                    res = rx.recv() => match res {
                        Ok(env) => hub.on_event(&session_id, &env),
                        Err(broadcast::error::RecvError::Lagged(n)) => {
                            tracing::warn!(session = %session_id, missed = n, "ahp: session events lagged; resynchronising");
                            let snapshot = pump_bus.snapshot().await;
                            hub.resync_session(&session_id, &snapshot);
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    },
                }
            }
        });
    }

    /// The hub missed events of a session: rebuild its projection from a daemon snapshot.
    /// AHP has no action that replaces a channel's state, so the connections subscribed to
    /// the session are closed; they reconnect and get snapshots, because no replay may cross
    /// this point.
    fn resync_session(&self, session_id: &str, snapshot: &zycode_protocol::SessionStateSnapshot) {
        let mut inner = self.lock();
        let now = now_unix_ms();
        let session_uri = match inner.sessions.get_mut(session_id) {
            Some(p) => {
                p.resync(snapshot, now);
                p.session_uri().to_owned()
            }
            None => return,
        };
        end_replays(&mut inner);
        let mut closed = 0;
        for c in inner.conns.values_mut() {
            let mut watched = c.subscriptions.iter();
            if watched.any(|s| !inner_channel_alive(s, &session_uri, session_id)) {
                c.close_for_resync();
                closed += 1;
            }
        }
        if let Some(meta) = inner.sessions.get(session_id).map(|p| p.meta().clone()) {
            learn_agent_options(&mut inner, &meta);
        }
        self.root_summary_changed(&mut inner, session_id);
        tracing::info!(session = %session_id, closed, "ahp: session resynchronised");
    }

    fn on_event(self: &Arc<Self>, session_id: &str, env: &EventEnvelope) {
        {
            let mut inner = self.lock();
            let out = match inner.sessions.get_mut(session_id) {
                Some(p) => p.apply_event(env),
                None => return,
            };
            if let zycode_protocol::SessionEventKind::SessionMetaUpdated { meta } = &env.event {
                learn_agent_options(&mut inner, meta);
            }
            self.broadcast_emitted(&mut inner, session_id, out);
        }
        if matches!(
            env.event,
            zycode_protocol::SessionEventKind::TurnFinished { .. }
        ) {
            self.start_next_queued(session_id);
        }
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

    /// Announce the session's summary when its title, status or `modifiedAt` changed since
    /// the last announcement. An announcement with no change made VS Code mark the session
    /// read again, in a loop.
    fn root_summary_changed(&self, inner: &mut HubInner, session_id: &str) {
        let Some(p) = inner.sessions.get(session_id) else {
            return;
        };
        let s = p.summary();
        let changes = summary_changes(&s);
        if inner.notified.get(session_id) == Some(&changes) {
            return;
        }
        inner
            .notified
            .insert(session_id.to_owned(), changes.clone());
        notify_root(
            inner,
            "root/sessionSummaryChanged",
            json!({ "channel": ROOT_URI, "session": s.resource, "changes": changes }),
        );
    }
}

// ---- helpers ------------------------------------------------------------------------------

fn summary_changes(s: &zycode_ahp::ahp_types::state::SessionSummary) -> Value {
    let mut changes = json!({ "title": s.title, "status": s.status, "modifiedAt": s.modified_at });
    if let Some(files) = &s.changes {
        changes["changes"] = json!(files);
    }
    changes
}

/// Apply a root action the host makes, and broadcast it.
fn apply_root(inner: &mut HubInner, value: Value) {
    let Ok(action) = serde_json::from_value::<StateAction>(value) else {
        debug_assert!(false, "host root action does not match ahp-types");
        return;
    };
    if let Some(root) = inner.root.as_mut()
        && matches!(apply_action_to_root(root, &action), ReduceOutcome::Applied)
    {
        let env = next_envelope(inner, ROOT_URI, action, None, None);
        broadcast(inner, &env);
    }
}

/// Keep the agent's models (root `agents`) and thinking levels as a session reports them.
fn learn_agent_options(inner: &mut HubInner, meta: &zycode_protocol::SessionMeta) {
    if !meta.thinking_levels.is_empty() {
        inner.thinking_levels = meta.thinking_levels.clone();
    }
    if !meta.models.is_empty() && meta.models != inner.models {
        inner.models = meta.models.clone();
        let agents = agents_json(&inner.models);
        apply_root(
            inner,
            json!({ "type": "root/agentsChanged", "agents": agents }),
        );
    }
}

/// Broadcast actions the host made itself (no origin).
fn broadcast_all(inner: &mut HubInner, out: Vec<Emitted>) {
    for e in out {
        let env = next_envelope(inner, &e.channel, e.action, None, None);
        broadcast(inner, &env);
    }
}

/// No client gets a replay across this point. It is a number with no action: every client saw
/// less than the floor, and a snapshot made from now on has it as `fromSeq`.
fn end_replays(inner: &mut HubInner) {
    inner.server_seq += 1;
    inner.replay_floor = inner.server_seq;
}

/// The daemon no longer has a session: drop all that the host keeps of it, and tell the clients.
fn forget_session(inner: &mut HubInner, session_id: &str) {
    let Some(p) = inner.sessions.remove(session_id) else {
        return;
    };
    let session_uri = p.session_uri().to_owned();
    inner.channels.remove(&session_uri);
    inner.channels.remove(p.chat_uri());
    inner.notified.remove(session_id);
    inner.effects.remove(session_id);
    inner.buses.remove(session_id);
    inner.pumps.remove(session_id);
    inner.question_clients.remove(session_id);
    for c in inner.conns.values_mut() {
        c.subscriptions
            .retain(|s| inner_channel_alive(s, &session_uri, session_id));
    }
    // The session can open again with the same channels and another state.
    end_replays(inner);
    let count = inner.sessions.len() as i64;
    apply_root(
        inner,
        json!({ "type": "root/activeSessionsChanged", "activeSessions": count }),
    );
    notify_root(
        inner,
        "root/sessionRemoved",
        json!({ "channel": ROOT_URI, "session": session_uri }),
    );
}

/// Whether a subscription survives the disposal of `session_uri` (daemon id `session_id`).
fn inner_channel_alive(subscription: &str, session_uri: &str, session_id: &str) -> bool {
    subscription != session_uri
        && subscription != zycode_ahp::chat_uri(session_id)
        && changeset_session_id(subscription) != Some(session_id)
        && terminal_session_id(subscription) != Some(session_id)
}

fn is_content_uri(params: &Value) -> bool {
    params
        .get("uri")
        .and_then(Value::as_str)
        .is_some_and(|u| u.starts_with(&format!("{CONTENT_SCHEME}:")))
}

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

/// One log line for a request the host answers with an error, so a refusal (an untrusted
/// folder, a session that is kept) shows in the log. The message of a `resource*` method
/// names a path, so for those only the code is logged; a missing file there is routine
/// (the Agents window probes for files) and logged at info.
fn log_refusal(method: &str, err: &RpcFailure) {
    if err.code == codes::METHOD_NOT_FOUND {
        return; // Logged as "ahp: method not supported".
    }
    if method.starts_with("resource") {
        if err.code == codes::NOT_FOUND {
            tracing::info!(method, code = err.code, "ahp: request refused");
        } else {
            tracing::warn!(method, code = err.code, "ahp: request refused");
        }
    } else if err.code == codes::INTERNAL_ERROR {
        tracing::warn!(method, message = %err.message, "ahp: request failed");
    } else {
        tracing::warn!(method, code = err.code, message = %err.message, "ahp: request refused");
    }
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
    } else if let Some(session_id) = changeset_session_id(channel) {
        let p = inner.sessions.get(session_id)?;
        SnapshotState::Changeset(Box::new(p.changeset_state(channel)?))
    } else if let Some(session_id) = terminal_session_id(channel) {
        let p = inner.sessions.get(session_id)?;
        SnapshotState::Terminal(Box::new(p.terminal_state(channel)?))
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

/// The host shows a session's form questions (as `chat/inputRequested`) while a connection
/// subscribes to the session's chat, so it counts as a question client then. With no such
/// connection the agent hears that its question could not be shown, and does not wait for
/// an answer that nobody can give.
fn sync_question_clients(inner: &mut HubInner) {
    let watched: HashSet<String> = inner
        .sessions
        .iter()
        .filter(|(_, p)| {
            inner
                .conns
                .values()
                .any(|c| c.subscriptions.contains(p.chat_uri()))
        })
        .map(|(id, _)| id.clone())
        .collect();
    inner.question_clients.retain(|id, _| watched.contains(id));
    for id in watched {
        if inner.question_clients.contains_key(&id) {
            continue;
        }
        if let Some(bus) = inner.buses.get(&id) {
            let guard = bus.question_client();
            inner.question_clients.insert(id, guard);
        }
    }
}

/// Send an action to the connections subscribed to its channel, and keep it in the replay
/// log.
fn broadcast(inner: &mut HubInner, env: &ActionEnvelope) {
    let Ok(params) = serde_json::to_value(env) else {
        return;
    };
    let frame = notification("action", params.clone());
    for c in inner.conns.values_mut() {
        if c.initialized && c.subscriptions.contains(&env.channel) {
            c.send(frame.clone());
        }
    }
    let bytes = frame.len();
    inner.log.push_back(Logged {
        seq: env.server_seq,
        channel: env.channel.clone(),
        envelope: params,
        bytes,
    });
    inner.log_bytes += bytes;
    while inner.log.len() > MAX_LOG_ACTIONS || inner.log_bytes > MAX_LOG_BYTES {
        let Some(old) = inner.log.pop_front() else {
            break;
        };
        inner.log_bytes -= old.bytes;
        inner.replay_floor = inner.replay_floor.max(old.seq);
    }
}

fn notify_root(inner: &mut HubInner, method: &str, params: Value) {
    let frame = notification(method, params);
    for c in inner.conns.values_mut() {
        if c.initialized && c.subscriptions.contains(ROOT_URI) {
            c.send(frame.clone());
        }
    }
}

/// The first `serverSeq` of this run: the clock in milliseconds times 1000, so a later run
/// starts above any number an earlier one reached (unless it made 1000 actions a
/// millisecond). Below 2^53 until about the year 2255, so a JavaScript client reads it
/// exactly.
fn seq_base() -> u64 {
    now_unix_ms().saturating_mul(1000)
}

/// Whether a channel URI names one that the host has now, of the kinds that `subscribe` takes.
fn channel_exists(inner: &HubInner, channel: &str) -> bool {
    let session = |id: &str| inner.sessions.get(id);
    if channel == ROOT_URI {
        true
    } else if let Some(id) = changeset_session_id(channel) {
        session(id).is_some_and(|p| p.changeset_state(channel).is_some())
    } else if let Some(id) = terminal_session_id(channel) {
        session(id).is_some_and(|p| p.terminal_state(channel).is_some())
    } else {
        let p = inner.channels.get(channel).and_then(|id| session(id));
        p.is_some_and(|p| p.session_uri() == channel || p.chat_uri() == channel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_drops_old_actions_and_raises_the_replay_floor() {
        let mut inner = HubInner {
            server_seq: 100,
            replay_floor: 100,
            ..HubInner::default()
        };
        let action: StateAction = serde_json::from_value(
            json!({ "type": "root/activeSessionsChanged", "activeSessions": 1 }),
        )
        .unwrap();
        for _ in 0..MAX_LOG_ACTIONS + 10 {
            let env = next_envelope(&mut inner, ROOT_URI, action.clone(), None, None);
            broadcast(&mut inner, &env);
        }
        assert_eq!(inner.log.len(), MAX_LOG_ACTIONS);
        // Actions 101..=110 were dropped: a client that saw 110 still gets a replay.
        assert_eq!(inner.replay_floor, 110);
        assert_eq!(inner.log.front().unwrap().seq, 111);
        assert_eq!(
            inner.log_bytes,
            inner.log.iter().map(|l| l.bytes).sum::<usize>()
        );
    }

    #[test]
    fn the_first_number_is_exact_in_javascript() {
        let base = seq_base();
        assert!(base > 1_700_000_000_000_000);
        assert!(base < (1u64 << 53));
    }
}
