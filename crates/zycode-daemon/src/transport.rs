//! Local IPC (Unix Domain Socket / Windows Named Pipe) and Bearer-token-authenticated
//! Localhost WebSocket transport + JSON-RPC 2.0 `zycode/*` dispatcher.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::{Mutex, OwnedSemaphorePermit, Semaphore, mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::handshake::server::{
    ErrorResponse, Request as WsRequest, Response as WsResponse,
};
use zycode_protocol::{
    AgentConfigUpdateRequest, ApprovalKind, ApprovalRespondRequest, ApprovalRespondResponse,
    AttachRequest, BtwCancelRequest, BtwRequest, CLIENT_SCOPE_LOCAL, CLIENT_SCOPE_REMOTE,
    ClientCapabilitiesRequest, CompactSessionRequest, CreateSessionRequest, CreateSessionResponse,
    DaemonStatusResponse, DrainAndRestartRequest, DrainAndRestartResponse, HandoffOpenRequest,
    HandshakeRequest, HandshakeResponse, HistoryPageRequest, McpServerConfig, PROTOCOL_VERSION,
    PendingApproval, PromptRequest, QuestionListResponse, QuestionRespondRequest,
    QuestionRespondResponse, RevokeDeviceRequest, RevokeDeviceResponse, RpcError, RpcNotification,
    RpcRequest, RpcResponse, SessionContextRequest, SkillsConfigSummary, SteerRequest,
    WorkspaceCreatePrRequest, WorkspaceListFilesRequest, WorkspaceRevertRequest,
    collect_referenced_secret_envs, discover_skills_metadata, error_codes, inspect_agent_config,
    inspect_agent_config_document, load_user_mcp_servers, methods, protocol_versions_compatible,
    save_agent_config_update, save_user_mcp_servers,
};

use crate::DaemonState;
use crate::lifecycle::constant_time_token_eq;
use crate::remote::RemoteAccess;
use crate::workspace::WorkspaceError;

/// Maximum IPC JSON-RPC line size allowed before `zycode/daemon/handshake` succeeds (64 KiB).
const MAX_PRE_AUTH_LINE_BYTES: usize = 64 * 1024;
/// Maximum IPC JSON-RPC line size allowed after authentication (16 MiB).
const MAX_AUTH_LINE_BYTES: usize = 16 * 1024 * 1024;

/// Frames that wait for one connection's socket. When they are all in use, whatever sends to this
/// connection waits, and its reader takes no more requests. A session goes on without the
/// connection: its live channel drops the oldest events, the client sees a hole in their numbers
/// and attaches again (`gap: true` when the ring buffer does not have them).
const OUT_QUEUE_FRAMES: usize = 256;
/// Requests of one connection that run at a time, without the turns. The next one waits in the
/// socket.
const MAX_REQUESTS: usize = 64;
/// Turns (`is_turn`) of one connection that run at a time. The next one gets an error: if it
/// waited in the socket, the answer to an approval behind it could not come in, and a turn can
/// wait for that answer.
const MAX_TURNS: usize = 256;

/// The places for the requests of one connection.
struct Places {
    requests: Arc<Semaphore>,
    turns: Arc<Semaphore>,
}

impl Places {
    fn new() -> Self {
        Self {
            requests: Arc::new(Semaphore::new(MAX_REQUESTS)),
            turns: Arc::new(Semaphore::new(MAX_TURNS)),
        }
    }

    /// A place for a request of `method`, held until its reply is in the queue.
    async fn take(&self, method: &str) -> Result<OwnedSemaphorePermit, RpcError> {
        let place = if is_turn(method) {
            Arc::clone(&self.turns).try_acquire_owned().ok()
        } else {
            Arc::clone(&self.requests).acquire_owned().await.ok()
        };
        place.ok_or_else(|| {
            RpcError::new(
                error_codes::TOO_MANY_REQUESTS,
                format!("this connection already has {MAX_TURNS} turns in progress"),
            )
        })
    }
}

/// A request whose reply comes at the end of the agent's work: it can take hours.
fn is_turn(method: &str) -> bool {
    matches!(
        method,
        methods::SESSION_PROMPT | methods::SESSION_COMPACT | methods::SESSION_BTW
    )
}

/// Put `frame` into the connection's queue, waiting for a place. `false`: the connection is gone.
async fn send_frame<T: serde::Serialize>(out_tx: &mpsc::Sender<String>, frame: &T) -> bool {
    match serde_json::to_string(frame) {
        Ok(line) => out_tx.send(line).await.is_ok(),
        Err(_) => true,
    }
}

#[derive(Debug)]
enum LineReadError {
    TooLong,
    InvalidUtf8,
    Io,
}

async fn read_bounded_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Option<String>, LineReadError> {
    let mut buf = Vec::new();
    loop {
        let available = reader.fill_buf().await.map_err(|_| LineReadError::Io)?;
        if available.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            break;
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            let take = &available[..pos];
            if buf.len().saturating_add(take.len()) > max_bytes {
                reader.consume(pos + 1);
                return Err(LineReadError::TooLong);
            }
            buf.extend_from_slice(take);
            reader.consume(pos + 1);
            break;
        }
        if buf.len().saturating_add(available.len()) > max_bytes {
            let n = available.len();
            reader.consume(n);
            return Err(LineReadError::TooLong);
        }
        buf.extend_from_slice(available);
        let n = available.len();
        reader.consume(n);
    }
    if buf.last() == Some(&b'\r') {
        buf.pop();
    }
    String::from_utf8(buf)
        .map(Some)
        .map_err(|_| LineReadError::InvalidUtf8)
}

/// Per-connection session state (tracks authentication and active `attach` forwarder tasks).
struct ConnectionState {
    authenticated: bool,
    /// `client_scope: "remote"` in the handshake (chat gateway design §13.6), or a paired
    /// device. Once true, it stays true for this connection.
    remote: bool,
    /// A paired device: its key proved who it is, so the handshake asks for no `daemon.token`
    /// (which a device must never have: it opens the `local` scope).
    device: bool,
    subscriptions: HashMap<String, JoinHandle<()>>,
    /// The client shows form questions (`zycode/daemon/capabilities`): the sessions that it
    /// attaches to after that count it as a question client.
    questions: bool,
}

impl ConnectionState {
    fn new(pre_authenticated: bool) -> Self {
        Self {
            authenticated: pre_authenticated,
            remote: false,
            device: false,
            subscriptions: HashMap::new(),
            questions: false,
        }
    }

    /// The connection of a paired device. It is remote from the start, whatever its handshake
    /// says (Phase 4 design §5).
    fn of_device() -> Self {
        let mut conn = Self::new(false);
        conn.remote = true;
        conn.device = true;
        conn
    }
}

/// The methods a remote client may call (chat gateway design §13.6, audit D9). Every other
/// method is refused, so a method added later is closed to remote clients until it is put
/// here. The handshake is handled before this check.
const REMOTE_CLIENT_METHODS: &[&str] = &[
    methods::DAEMON_STATUS,
    methods::DAEMON_ATTACH,
    methods::DAEMON_DETACH,
    methods::SESSION_CREATE,
    methods::SESSION_LIST,
    methods::SESSION_HISTORY,
    methods::SESSION_HISTORY_PAGE,
    methods::SESSION_LOAD,
    methods::SESSION_PROMPT,
    methods::SESSION_CANCEL,
    methods::SESSION_STEER,
    methods::SESSION_BTW,
    methods::SESSION_BTW_CANCEL,
    methods::SESSION_SET_PERMISSION_MODE,
    methods::SESSION_SET_MODEL,
    methods::SESSION_SET_THINKING_LEVEL,
    methods::APPROVAL_RESPOND,
    // Form questions of the agent (the user, 2026-12-24: Q8 of the Phase 4 plan).
    methods::DAEMON_CAPABILITIES,
    methods::QUESTION_LIST,
    methods::QUESTION_RESPOND,
];

fn is_always_approve(mode: Option<&str>) -> bool {
    mode.is_some_and(|m| m.trim().eq_ignore_ascii_case("always-approve"))
}

/// The rules the daemon keeps for a remote client, before the method runs. A remote client
/// may: not call a method outside [`REMOTE_CLIENT_METHODS`]; not answer a project-trust
/// question at all; not choose an `allow_always` option; not put a session in
/// `always-approve` unless `[daemon] remote_always_approve = true` in the daemon's own
/// `agent.toml` (the user, 2026-12-10); not turn on Plan mode (`docs/specs/2026-12-23-plan-mode.md`).
async fn check_remote_client(req: &RpcRequest, state: &Arc<DaemonState>) -> Result<(), RpcError> {
    if !REMOTE_CLIENT_METHODS.contains(&req.method.as_str()) {
        return Err(RpcError::remote_client_forbidden(format!(
            "a remote client may not call {}",
            req.method
        )));
    }
    let mode = match req.method.as_str() {
        methods::SESSION_CREATE | methods::SESSION_LOAD => {
            req.params.get("permission_mode").and_then(Value::as_str)
        }
        methods::SESSION_SET_PERMISSION_MODE => req.params.get("mode").and_then(Value::as_str),
        _ => None,
    };
    if is_always_approve(mode) && !state.remote_always_approve_allowed() {
        return Err(RpcError::remote_client_forbidden(
            "a remote client may not turn on always-approve \
             (the daemon's [daemon] remote_always_approve is off)",
        ));
    }
    if mode.is_some_and(|m| m.trim().eq_ignore_ascii_case(crate::engine::PLAN_MODE)) {
        return Err(RpcError::remote_client_forbidden(
            "a remote client may not turn on Plan mode",
        ));
    }
    if req.method == methods::APPROVAL_RESPOND {
        let parsed: ApprovalRespondRequest = parse_params(req.params.clone())?;
        let Some(bus) = state.get_session_bus(&parsed.session_id).await else {
            return Ok(()); // the method answers SESSION_NOT_FOUND
        };
        let Some(pending) = bus.pending_approval(&parsed.request_id).await else {
            return Ok(()); // not open: the method answers claimed = false
        };
        if pending.kind == ApprovalKind::ProjectTrust {
            return Err(RpcError::remote_client_forbidden(
                "a remote client may not answer the project trust question",
            ));
        }
        if chosen_option_kind(&pending, &parsed.decision).as_deref() == Some("allow_always") {
            return Err(RpcError::remote_client_forbidden(
                "a remote client may not choose an allow-always option",
            ));
        }
    }
    Ok(())
}

/// The ACP option kind that `decision` selects: the kind of the option whose id it is (in
/// the request's options, or in the forwarded ACP `options` of its payload), else the
/// decision itself when it names a kind (`allow_always`, ...).
fn chosen_option_kind(pending: &PendingApproval, decision: &str) -> Option<String> {
    if let Some(option) = pending.options.iter().find(|o| o.option_id == decision) {
        return Some(option.kind.clone());
    }
    let forwarded = pending
        .payload
        .get("options")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|o| o.get("optionId").and_then(Value::as_str) == Some(decision));
    if let Some(option) = forwarded {
        return option
            .get("kind")
            .and_then(Value::as_str)
            .map(str::to_owned);
    }
    Some(decision.to_owned())
}

impl Drop for ConnectionState {
    fn drop(&mut self) {
        for (_, handle) in self.subscriptions.drain() {
            handle.abort();
        }
    }
}

/// Handle one Local IPC connection (Unix Domain Socket or Windows Named Pipe).
pub async fn serve_ipc_stream<S>(stream: S, state: Arc<DaemonState>)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let conn = ConnectionState::new(false);
    serve_lines(stream, state, conn, None, std::future::pending()).await;
}

/// Handle the connection of a paired device, after the secure channel and the list of devices let
/// it in. `revoked` ends it, and so does a device that takes no data for `write_limit`.
pub(crate) async fn serve_device_stream<S>(
    stream: S,
    state: Arc<DaemonState>,
    write_limit: Duration,
    revoked: impl Future<Output = ()>,
) where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let conn = ConnectionState::of_device();
    serve_lines(stream, state, conn, Some(write_limit), revoked).await;
}

/// Write one line. With a `limit`, each part of it must go out in that time. The limit is not for
/// the whole line: a long one (the state of a session) takes its time on a slow network.
async fn write_line<W>(out: &mut W, line: &str, limit: Option<Duration>) -> std::io::Result<()>
where
    W: tokio::io::AsyncWrite + Unpin,
{
    let Some(limit) = limit else {
        out.write_all(line.as_bytes()).await?;
        return out.flush().await;
    };
    let mut rest = line.as_bytes();
    while !rest.is_empty() {
        let n = tokio::time::timeout(limit, out.write(rest)).await??;
        if n == 0 {
            return Err(std::io::ErrorKind::WriteZero.into());
        }
        rest = &rest[n..];
    }
    tokio::time::timeout(limit, out.flush()).await?
}

/// Serve `zycode/*` on a stream of lines until the client goes away or `cut` is ready.
async fn serve_lines<S>(
    stream: S,
    state: Arc<DaemonState>,
    conn: ConnectionState,
    write_limit: Option<Duration>,
    cut: impl Future<Output = ()>,
) where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    state.attached_clients.fetch_add(1, Ordering::SeqCst);
    let device = conn.device;
    let (read_half, mut write_half) = tokio::io::split(stream);
    let (out_tx, mut out_rx) = mpsc::channel::<String>(OUT_QUEUE_FRAMES);

    // Dropped when the writer ends.
    let (writing, writer_ended) = oneshot::channel::<()>();
    let writer_task = tokio::spawn(async move {
        let _writing = writing;
        while let Some(mut line) = out_rx.recv().await {
            if !line.ends_with('\n') {
                line.push('\n');
            }
            if let Err(error) = write_line(&mut write_half, &line, write_limit).await {
                if error.kind() == std::io::ErrorKind::TimedOut {
                    tracing::info!("a device took no data for too long; its connection ends");
                }
                break;
            }
        }
    });

    let conn = Arc::new(Mutex::new(conn));
    let changes = forward_sessions_changed(&state, &conn, &out_tx);
    let places = Places::new();
    let mut reader = BufReader::new(read_half);
    let serve = async {
        loop {
            let max_bytes = if conn.lock().await.authenticated {
                MAX_AUTH_LINE_BYTES
            } else {
                MAX_PRE_AUTH_LINE_BYTES
            };
            let line = match read_bounded_line(&mut reader, max_bytes).await {
                Ok(Some(line)) => line,
                Ok(None) => break,
                Err(LineReadError::TooLong | LineReadError::InvalidUtf8 | LineReadError::Io) => {
                    break;
                }
            };
            if line.trim().is_empty() {
                continue;
            }
            if !handle_incoming_frame(line, &state, &conn, &places, &out_tx).await {
                break;
            }
        }
    };
    tokio::select! {
        // The cut comes first: no request that waits in the socket runs after it.
        biased;
        () = cut => {}
        // A device that takes no data must not keep its connection.
        _ = writer_ended, if device => {}
        () = serve => {}
    }
    if device {
        // Close the socket now: after a revocation, and after a frame that did not decrypt. The
        // writer alone would go on while a request of the device runs (a turn can wait for hours),
        // or while the device does not read.
        writer_task.abort();
    }

    changes.abort();
    drop(conn);
    drop(out_tx);
    let _ = writer_task.await;
    state.attached_clients.fetch_sub(1, Ordering::SeqCst);
}

fn is_loopback_host(host: &str) -> bool {
    let trimmed = host.trim().to_ascii_lowercase();
    if trimmed.is_empty() || trimmed.contains('@') || trimmed.contains('/') {
        return false;
    }
    if let Some(after) = trimmed.strip_prefix("[::1]") {
        return after.is_empty()
            || after
                .strip_prefix(':')
                .is_some_and(|port| !port.is_empty() && port.parse::<u16>().is_ok());
    }
    let host_only = match trimmed.split_once(':') {
        Some((h, port)) => {
            if port.is_empty() || port.parse::<u16>().is_err() {
                return false;
            }
            h
        }
        None => trimmed.as_str(),
    };
    matches!(host_only, "127.0.0.1" | "localhost")
}

fn is_allowed_ws_origin(origin: &str) -> bool {
    let trimmed = origin.trim().to_ascii_lowercase();
    if trimmed.is_empty() || trimmed == "null" {
        return false;
    }
    if trimmed.starts_with("app://") || trimmed.starts_with("nsh://") {
        return true;
    }
    let Some(rest) = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))
    else {
        return false;
    };
    let authority = rest.split('/').next().unwrap_or("");
    is_loopback_host(authority)
}

fn validate_ws_upgrade_headers(
    headers: &tokio_tungstenite::tungstenite::http::HeaderMap,
    expected_token: &str,
) -> Result<
    (),
    (
        tokio_tungstenite::tungstenite::http::StatusCode,
        &'static str,
    ),
> {
    use tokio_tungstenite::tungstenite::http::StatusCode;

    if let Some(host_val) = headers.get("host") {
        let host_ok = host_val.to_str().is_ok_and(is_loopback_host);
        if !host_ok {
            return Err((StatusCode::FORBIDDEN, "forbidden host"));
        }
    }
    if let Some(origin_val) = headers.get("origin") {
        let origin_ok = origin_val.to_str().is_ok_and(is_allowed_ws_origin);
        if !origin_ok {
            return Err((StatusCode::FORBIDDEN, "forbidden origin"));
        }
    }
    let auth = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "));
    match auth {
        Some(tok) if constant_time_token_eq(tok.trim(), expected_token) => Ok(()),
        _ => Err((StatusCode::UNAUTHORIZED, "unauthorized")),
    }
}

/// Handle one Localhost WebSocket connection, enforcing RM-19 loopback `Host`/`Origin` and
/// constant-time `Authorization: Bearer <token>` during the HTTP upgrade handshake.
pub async fn serve_ws_stream(tcp: TcpStream, state: Arc<DaemonState>) {
    let expected_token = state.token.clone();
    #[allow(
        clippy::result_large_err,
        reason = "tungstenite gives the error type of the upgrade callback"
    )]
    let auth_cb = move |req: &WsRequest, resp: WsResponse| -> Result<WsResponse, ErrorResponse> {
        match validate_ws_upgrade_headers(req.headers(), &expected_token) {
            Ok(()) => Ok(resp),
            Err((status, msg)) => {
                let mut err = ErrorResponse::new(Some(msg.to_owned()));
                *err.status_mut() = status;
                Err(err)
            }
        }
    };
    let ws_result = tokio_tungstenite::accept_hdr_async(tcp, auth_cb).await;

    let Ok(ws_stream) = ws_result else {
        return;
    };

    state.attached_clients.fetch_add(1, Ordering::SeqCst);
    let (mut ws_write, mut ws_read) = ws_stream.split();
    let (out_tx, mut out_rx) = mpsc::channel::<String>(OUT_QUEUE_FRAMES);

    let writer_task = tokio::spawn(async move {
        while let Some(text) = out_rx.recv().await {
            if ws_write.send(WsMessage::Text(text.into())).await.is_err() {
                break;
            }
        }
    });

    // WS connection already proved `daemon.token` in HTTP Authorization header.
    let conn = Arc::new(Mutex::new(ConnectionState::new(true)));
    let changes = forward_sessions_changed(&state, &conn, &out_tx);
    let places = Places::new();
    while let Some(Ok(msg)) = ws_read.next().await {
        match msg {
            WsMessage::Text(text) => {
                if !handle_incoming_frame(text.to_string(), &state, &conn, &places, &out_tx).await {
                    break;
                }
            }
            WsMessage::Close(_) => break,
            _ => {}
        }
    }

    changes.abort();
    drop(conn);
    drop(out_tx);
    let _ = writer_task.await;
    state.attached_clients.fetch_sub(1, Ordering::SeqCst);
}

/// Send `zycode/daemon/sessions_changed` to this connection once it has authenticated, for every
/// session that opens in or leaves the daemon. The caller aborts the task when the connection
/// ends (it holds a sender of the connection's writer).
fn forward_sessions_changed(
    state: &Arc<DaemonState>,
    conn: &Arc<Mutex<ConnectionState>>,
    out_tx: &mpsc::Sender<String>,
) -> JoinHandle<()> {
    let mut changes = state.subscribe_sessions_changed();
    let conn = Arc::clone(conn);
    let out_tx = out_tx.clone();
    tokio::spawn(async move {
        loop {
            match changes.recv().await {
                Ok(change) => {
                    if !conn.lock().await.authenticated {
                        continue;
                    }
                    let notif = RpcNotification::new(
                        methods::DAEMON_SESSIONS_CHANGED,
                        serde_json::to_value(&change).unwrap_or(Value::Null),
                    );
                    if !send_frame(&out_tx, &notif).await {
                        break;
                    }
                }
                // Missed some: the client refreshes on the next one, or on its own.
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    })
}

/// Process one incoming JSON-RPC line.
///
/// Handshake and unauthenticated checks execute inline so authentication settles before pipelined
/// frames; authenticated requests spawn concurrently so long-running turns (`session/prompt`)
/// never block `approval/respond`, `session/steer`, `session/btw`, or `session/cancel` on the
/// same connection (and survive client disconnect per RM-2). `places` limits how many run.
async fn handle_incoming_frame(
    raw: String,
    state: &Arc<DaemonState>,
    conn: &Arc<Mutex<ConnectionState>>,
    places: &Places,
    out_tx: &mpsc::Sender<String>,
) -> bool {
    let req: RpcRequest = match serde_json::from_str(&raw) {
        Ok(r) => r,
        Err(err) => {
            let resp = RpcResponse::err(
                Value::Null,
                RpcError::new(error_codes::PARSE_ERROR, format!("invalid JSON-RPC: {err}")),
            );
            return send_frame(out_tx, &resp).await;
        }
    };

    let id = req.id.clone();

    if req.method == methods::DAEMON_HANDSHAKE {
        let resp = handle_handshake(id, req.params, state, conn).await;
        return send_frame(out_tx, &resp).await;
    }

    if !conn.lock().await.authenticated {
        let resp = RpcResponse::err(
            id,
            RpcError::unauthorized("must complete zycode/daemon/handshake with valid daemon.token"),
        );
        return send_frame(out_tx, &resp).await;
    }

    let place = match places.take(&req.method).await {
        Ok(place) => place,
        Err(error) => return send_frame(out_tx, &RpcResponse::err(id, error)).await,
    };
    let remote = conn.lock().await.remote;
    let state = Arc::clone(state);
    let conn = Arc::clone(conn);
    let out_tx = out_tx.clone();
    tokio::spawn(async move {
        let checked = if remote {
            check_remote_client(&req, &state).await
        } else {
            Ok(())
        };
        let resp = match checked {
            Err(error) => RpcResponse::err(id, error),
            Ok(()) => match dispatch_authenticated(req, &state, &conn, &out_tx).await {
                Ok(result) => RpcResponse::ok(id, result),
                Err(error) => RpcResponse::err(id, error),
            },
        };
        send_frame(&out_tx, &resp).await;
        drop(place);
    });
    true
}

async fn handle_handshake(
    id: Value,
    params: Value,
    state: &Arc<DaemonState>,
    conn: &Arc<Mutex<ConnectionState>>,
) -> RpcResponse {
    let req: HandshakeRequest = match serde_json::from_value(params) {
        Ok(r) => r,
        Err(e) => {
            return RpcResponse::err(
                id,
                RpcError::new(error_codes::INVALID_PARAMS, format!("bad handshake: {e}")),
            );
        }
    };
    let device = conn.lock().await.device;
    if !device && !constant_time_token_eq(req.token.trim(), &state.token) {
        return RpcResponse::err(id, RpcError::unauthorized("invalid daemon token"));
    }
    let remote = match req.client_scope.as_deref() {
        None | Some(CLIENT_SCOPE_LOCAL) => false,
        Some(CLIENT_SCOPE_REMOTE) => true,
        Some(other) => {
            return RpcResponse::err(
                id,
                RpcError::new(
                    error_codes::INVALID_PARAMS,
                    format!("unknown client_scope: {other:?}"),
                ),
            );
        }
    };
    {
        let mut guard = conn.lock().await;
        if guard.remote && !remote {
            // A remote connection stays remote: a second handshake may not widen it.
            return RpcResponse::err(
                id,
                RpcError::remote_client_forbidden("a remote connection stays remote"),
            );
        }
        guard.authenticated = true;
        guard.remote = remote;
    }
    let compatible = protocol_versions_compatible(&req.protocol_version, PROTOCOL_VERSION);
    let resp = HandshakeResponse {
        daemon_epoch: state.daemon_epoch.clone(),
        daemon_version: state.daemon_version.clone(),
        protocol_version: PROTOCOL_VERSION.to_owned(),
        compatible,
        engine_default: state.default_engine_name().to_owned(),
        rust_available: state.rust_available(),
        client_scope: if remote {
            CLIENT_SCOPE_REMOTE
        } else {
            CLIENT_SCOPE_LOCAL
        }
        .to_owned(),
        remote_always_approve: state.remote_always_approve_allowed(),
    };
    RpcResponse::ok(id, serde_json::to_value(resp).unwrap_or(Value::Null))
}

async fn dispatch_authenticated(
    req: RpcRequest,
    state: &Arc<DaemonState>,
    conn: &Arc<Mutex<ConnectionState>>,
    out_tx: &mpsc::Sender<String>,
) -> Result<Value, RpcError> {
    match req.method.as_str() {
        methods::DAEMON_STATUS => {
            let (active_turns, pending_approvals, session_count) = state.activity_counts().await;
            let status = DaemonStatusResponse {
                daemon_epoch: state.daemon_epoch.clone(),
                pid: std::process::id(),
                active_turns,
                pending_approvals,
                attached_clients: state.attached_clients.load(Ordering::SeqCst),
                session_count,
                remote_access: state.remote.config().is_some(),
            };
            Ok(serde_json::to_value(status).unwrap())
        }

        methods::DAEMON_DRAIN_AND_RESTART => {
            let parsed: DrainAndRestartRequest =
                serde_json::from_value(req.params).unwrap_or_default();
            let (active_turns, pending_approvals, _) = state.activity_counts().await;
            let can_drain = parsed.force || (active_turns == 0 && pending_approvals == 0);
            if can_drain {
                let st = Arc::clone(state);
                tokio::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                    st.request_shutdown();
                });
            }
            let resp = DrainAndRestartResponse {
                drained: can_drain,
                active_turns,
                pending_approvals,
                daemon_epoch: state.daemon_epoch.clone(),
            };
            Ok(serde_json::to_value(resp).unwrap())
        }

        methods::REMOTE_PAIR_START => {
            let made = state.with_remote(RemoteAccess::start_pairing).await?;
            Ok(serde_json::to_value(made).unwrap())
        }

        methods::REMOTE_DEVICES => {
            let list = state.with_remote(RemoteAccess::overview).await?;
            Ok(serde_json::to_value(list).unwrap())
        }

        methods::REMOTE_REVOKE => {
            let parsed: RevokeDeviceRequest = parse_params(req.params)?;
            let revoked = state.with_remote(move |r| r.revoke(&parsed.id)).await?;
            Ok(serde_json::to_value(RevokeDeviceResponse { revoked }).unwrap())
        }

        methods::DAEMON_ATTACH => {
            let parsed: AttachRequest = parse_params(req.params)?;
            let bus = state
                .get_session_bus(&parsed.session_id)
                .await
                .ok_or_else(|| {
                    RpcError::new(
                        error_codes::SESSION_NOT_FOUND,
                        format!("unknown session: {}", parsed.session_id),
                    )
                })?;
            let (attach_resp, mut rx) = bus
                .attach(parsed.last_epoch.as_deref(), parsed.after_seq)
                .await;

            // Watermark above which live events are forwarded without duplicating snapshot/replay.
            let watermark = if attach_resp.gap {
                attach_resp.snapshot_seq.unwrap_or(0)
            } else {
                attach_resp
                    .events
                    .as_ref()
                    .and_then(|evs| evs.last().map(|e| e.seq))
                    .or(parsed.after_seq)
                    .unwrap_or(0)
            };

            let tx_clone = out_tx.clone();
            // A client that shows questions counts for this session while it stays attached.
            let question_client = conn.lock().await.questions.then(|| bus.question_client());
            let handle = tokio::spawn(async move {
                let _question_client = question_client;
                loop {
                    match rx.recv().await {
                        Ok(env) => {
                            if env.seq <= watermark {
                                continue;
                            }
                            let notif = RpcNotification::new(
                                methods::DAEMON_EVENT,
                                serde_json::to_value(&*env).unwrap_or(Value::Null),
                            );
                            if !send_frame(&tx_clone, &notif).await {
                                break;
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            // The client read too slowly. The next event shows it the hole in the
                            // numbers, and it attaches again.
                            continue;
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            });

            let mut guard = conn.lock().await;
            if let Some(old) = guard.subscriptions.insert(parsed.session_id, handle) {
                old.abort();
            }
            Ok(serde_json::to_value(attach_resp).unwrap())
        }

        methods::DAEMON_CAPABILITIES => {
            let parsed: ClientCapabilitiesRequest = parse_params(req.params)?;
            conn.lock().await.questions = parsed.questions;
            Ok(json!({ "questions": parsed.questions }))
        }

        methods::QUESTION_LIST => {
            let session_id = req_string(&req.params, "session_id")?;
            let bus = state.get_session_bus(&session_id).await.ok_or_else(|| {
                RpcError::new(
                    error_codes::SESSION_NOT_FOUND,
                    format!("unknown session: {session_id}"),
                )
            })?;
            let resp = QuestionListResponse {
                questions: bus.pending_questions().await,
            };
            Ok(serde_json::to_value(resp).unwrap())
        }

        methods::QUESTION_RESPOND => {
            let parsed: QuestionRespondRequest = parse_params(req.params)?;
            let bus = state
                .get_session_bus(&parsed.session_id)
                .await
                .ok_or_else(|| {
                    RpcError::new(
                        error_codes::SESSION_NOT_FOUND,
                        format!("unknown session: {}", parsed.session_id),
                    )
                })?;
            let claimed = bus
                .respond_question(&parsed.request_id, parsed.result)
                .await;
            let resp = QuestionRespondResponse {
                claimed,
                request_id: parsed.request_id,
            };
            Ok(serde_json::to_value(resp).unwrap())
        }

        methods::DAEMON_DETACH => {
            let session_id = req_string(&req.params, "session_id")?;
            let removed = conn.lock().await.subscriptions.remove(&session_id);
            if let Some(handle) = removed {
                handle.abort();
            }
            Ok(json!({ "detached": true, "session_id": session_id }))
        }

        methods::SESSION_CREATE => {
            let parsed: CreateSessionRequest = parse_params(req.params)?;
            // Not in the call: the lock of the connection would stay taken while the agent starts.
            let remote = conn.lock().await.remote;
            let created: CreateSessionResponse = state.create_session_for(parsed, remote).await?;
            Ok(serde_json::to_value(created).unwrap())
        }

        methods::SESSION_LIST => {
            let list = state.list_sessions().await;
            Ok(json!({ "sessions": list }))
        }

        methods::SESSION_HISTORY => {
            let parsed: zycode_protocol::ListSessionHistoryRequest =
                serde_json::from_value(req.params).unwrap_or_default();
            let list = state.list_session_history(parsed).await;
            Ok(json!({ "sessions": list }))
        }

        methods::SESSION_LOAD => {
            let parsed: zycode_protocol::LoadSessionRequest = parse_params(req.params)?;
            let remote = conn.lock().await.remote;
            let loaded = state.load_session_for(parsed, remote).await?;
            Ok(serde_json::to_value(loaded).unwrap())
        }

        methods::SESSION_PROMPT => {
            let parsed: PromptRequest = parse_params(req.params)?;
            let stop_reason = state
                .submit_prompt_with_attachments(&parsed.session_id, parsed.text, parsed.attachments)
                .await?;
            Ok(json!({ "session_id": parsed.session_id, "stop_reason": stop_reason }))
        }

        methods::SESSION_HISTORY_PAGE => {
            let parsed: HistoryPageRequest = parse_params(req.params)?;
            let page = state
                .history_page(&parsed.session_id, parsed.before_index, parsed.limit)
                .await?;
            Ok(serde_json::to_value(page).unwrap())
        }

        methods::SESSION_CANCEL => {
            let session_id = req_string(&req.params, "session_id")?;
            state.cancel_session(&session_id).await?;
            Ok(json!({ "cancelled": true }))
        }

        methods::SESSION_CLOSE => {
            let session_id = req_string(&req.params, "session_id")?;
            let closed = state.close_session(&session_id).await?;
            Ok(json!({ "closed": closed, "session_id": session_id }))
        }

        methods::SESSION_DELETE => {
            let session_id = req_string(&req.params, "session_id")?;
            let deleted = state.delete_session(&session_id).await?;
            Ok(json!({ "deleted": deleted, "session_id": session_id }))
        }

        methods::SESSION_COMPACT => {
            let parsed: CompactSessionRequest = parse_params(req.params)?;
            let stop_reason = state
                .compact_session(&parsed.session_id, parsed.instructions)
                .await?;
            Ok(json!({ "session_id": parsed.session_id, "stop_reason": stop_reason }))
        }

        methods::SESSION_CONTEXT => {
            let parsed: SessionContextRequest = parse_params(req.params)?;
            state
                .session_context(&parsed.session_id, parsed.count)
                .await
        }

        methods::SESSION_MCP_APP_OPEN => {
            let parsed: zycode_protocol::McpAppOpenRequest = parse_params(req.params)?;
            let opened = state.open_mcp_app(&parsed).await?;
            Ok(serde_json::to_value(opened).unwrap())
        }

        methods::SESSION_MCP_APP_CLOSE => {
            let parsed: zycode_protocol::McpAppCloseRequest = parse_params(req.params)?;
            let closed = state
                .close_mcp_app(&parsed.session_id, &parsed.app_id)
                .await?;
            Ok(json!({ "closed": closed }))
        }

        methods::SESSION_STEER => {
            let parsed: SteerRequest = parse_params(req.params)?;
            let resp = state
                .steer_session_with_attachments(
                    &parsed.session_id,
                    parsed.steer_id,
                    parsed.text,
                    parsed.attachments,
                )
                .await?;
            Ok(serde_json::to_value(resp).unwrap())
        }

        methods::SESSION_BTW => {
            let parsed: BtwRequest = parse_params(req.params)?;
            let resp = state
                .ask_btw(
                    &parsed.session_id,
                    parsed.btw_id,
                    parsed.text,
                    parsed.history,
                )
                .await?;
            Ok(serde_json::to_value(resp).unwrap())
        }

        methods::SESSION_BTW_CANCEL => {
            let parsed: BtwCancelRequest = parse_params(req.params)?;
            let cancelled = state
                .cancel_btw(&parsed.session_id, parsed.btw_id.unwrap_or_default())
                .await?;
            Ok(json!({ "cancelled": cancelled }))
        }

        methods::SESSION_SET_PERMISSION_MODE => {
            let session_id = req_string(&req.params, "session_id")?;
            let mode = req_string(&req.params, "mode")?;
            // Optional: change the mode under Plan mode and stay in Plan mode.
            let keep_plan = req.params.get("keep_plan").and_then(Value::as_bool) == Some(true);
            let applied = state
                .change_permission_mode(&session_id, mode, keep_plan)
                .await?;
            Ok(json!({ "session_id": session_id, "mode": applied }))
        }

        methods::SESSION_SET_THINKING_LEVEL => {
            let session_id = req_string(&req.params, "session_id")?;
            let level = req_string(&req.params, "level")?;
            let applied = state.set_thinking_level(&session_id, level).await?;
            Ok(json!({ "session_id": session_id, "level": applied }))
        }

        methods::SESSION_SET_MODEL => {
            let session_id = req_string(&req.params, "session_id")?;
            let model = req_string(&req.params, "model")?;
            let applied = state.set_model(&session_id, model).await?;
            Ok(json!({ "session_id": session_id, "model": applied }))
        }

        methods::APPROVAL_RESPOND => {
            let parsed: ApprovalRespondRequest = parse_params(req.params)?;
            let bus = state
                .get_session_bus(&parsed.session_id)
                .await
                .ok_or_else(|| {
                    RpcError::new(
                        error_codes::SESSION_NOT_FOUND,
                        format!("unknown session: {}", parsed.session_id),
                    )
                })?;
            let claimed = bus
                .respond_approval(&parsed.request_id, parsed.decision.clone())
                .await;
            let resp = ApprovalRespondResponse {
                claimed,
                request_id: parsed.request_id,
                decision: parsed.decision,
            };
            Ok(serde_json::to_value(resp).unwrap())
        }

        // ---- RM-3 Workspace methods (all git ops strictly gated by TrustedRepoGate) ----
        methods::WORKSPACE_REGISTER => {
            let path = req_string(&req.params, "path")?;
            let rec = state
                .workspace_gate
                .register_workspace_async(Path::new(&path))
                .await
                .map_err(map_ws_err)?;
            Ok(serde_json::to_value(rec).unwrap())
        }

        methods::WORKSPACE_LIST => {
            let list = state.workspace_gate.list_workspaces_async().await;
            Ok(json!({ "workspaces": list }))
        }

        methods::WORKSPACE_REMOVE => {
            let path = req_string(&req.params, "path")?;
            let removed = state
                .workspace_gate
                .remove_workspace_async(Path::new(&path))
                .await
                .map_err(map_ws_err)?;
            Ok(json!({ "removed": removed }))
        }

        methods::WORKSPACE_TRUST_STATUS => {
            let path = req_string(&req.params, "path")?;
            let trusted = state
                .workspace_gate
                .is_trusted_async(Path::new(&path))
                .await;
            Ok(json!({ "path": path, "trusted": trusted }))
        }

        methods::WORKSPACE_TRUST_SET => {
            let path = req_string(&req.params, "path")?;
            let trusted = req
                .params
                .get("trusted")
                .and_then(Value::as_bool)
                .ok_or_else(|| {
                    RpcError::new(error_codes::INVALID_PARAMS, "missing boolean 'trusted'")
                })?;
            let now_trusted = state
                .workspace_gate
                .set_trusted_async(Path::new(&path), trusted)
                .await
                .map_err(map_ws_err)?;
            Ok(json!({ "path": path, "trusted": now_trusted }))
        }

        methods::WORKSPACE_GIT_STATUS => {
            let path = req_string(&req.params, "path")?;
            let summary = state
                .workspace_gate
                .git_status(Path::new(&path))
                .await
                .map_err(map_ws_err)?;
            Ok(serde_json::to_value(summary).unwrap())
        }

        methods::WORKSPACE_GIT_DIFF => {
            let path = req_string(&req.params, "path")?;
            let staged = req
                .params
                .get("staged")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let diff = state
                .workspace_gate
                .git_diff(Path::new(&path), staged)
                .await
                .map_err(map_ws_err)?;
            Ok(json!({ "diff": diff }))
        }

        methods::WORKSPACE_WORKTREE_CREATE => {
            let path = req_string(&req.params, "path")?;
            let worktree_path = req_string(&req.params, "worktree_path")?;
            let branch = req_string(&req.params, "branch")?;
            let info = state
                .workspace_gate
                .worktree_create(Path::new(&path), Path::new(&worktree_path), &branch)
                .await
                .map_err(map_ws_err)?;
            Ok(serde_json::to_value(info).unwrap())
        }

        methods::WORKSPACE_WORKTREE_LIST => {
            let path = req_string(&req.params, "path")?;
            let list = state
                .workspace_gate
                .worktree_list(Path::new(&path))
                .await
                .map_err(map_ws_err)?;
            Ok(json!({ "worktrees": list }))
        }

        methods::WORKSPACE_WORKTREE_MERGE => {
            let path = req_string(&req.params, "path")?;
            let branch = req_string(&req.params, "branch")?;
            let out = state
                .workspace_gate
                .worktree_merge(Path::new(&path), &branch)
                .await
                .map_err(map_ws_err)?;
            Ok(json!({ "output": out }))
        }

        methods::WORKSPACE_WORKTREE_REMOVE => {
            let path = req_string(&req.params, "path")?;
            let worktree_path = req_string(&req.params, "worktree_path")?;
            let force = req
                .params
                .get("force")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            state
                .workspace_gate
                .worktree_remove(Path::new(&path), Path::new(&worktree_path), force)
                .await
                .map_err(map_ws_err)?;
            Ok(json!({ "removed": true }))
        }

        methods::WORKSPACE_STAGE => {
            let path = req_string(&req.params, "path")?;
            let files: Vec<String> = req
                .params
                .get("paths")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            state
                .workspace_gate
                .stage(Path::new(&path), &files)
                .await
                .map_err(map_ws_err)?;
            Ok(json!({ "staged": true }))
        }

        methods::WORKSPACE_UNSTAGE => {
            let path = req_string(&req.params, "path")?;
            let files: Vec<String> = req
                .params
                .get("paths")
                .or_else(|| req.params.get("files"))
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            state
                .workspace_gate
                .unstage(Path::new(&path), &files)
                .await
                .map_err(map_ws_err)?;
            Ok(json!({ "unstaged": true }))
        }

        methods::WORKSPACE_REVERT => {
            let parsed: WorkspaceRevertRequest = parse_params(req.params)?;
            state
                .workspace_gate
                .revert(
                    Path::new(&parsed.path),
                    &parsed.files,
                    parsed.include_untracked,
                )
                .await
                .map_err(map_ws_err)?;
            Ok(json!({ "reverted": true }))
        }

        methods::WORKSPACE_COMMIT => {
            let path = req_string(&req.params, "path")?;
            let message = req_string(&req.params, "message")?;
            let out = state
                .workspace_gate
                .commit(Path::new(&path), &message)
                .await
                .map_err(map_ws_err)?;
            Ok(json!({ "output": out }))
        }

        methods::WORKSPACE_PUSH => {
            let path = req_string(&req.params, "path")?;
            let remote = req.params.get("remote").and_then(Value::as_str);
            let branch = req.params.get("branch").and_then(Value::as_str);
            let out = state
                .workspace_gate
                .push(Path::new(&path), remote, branch)
                .await
                .map_err(map_ws_err)?;
            Ok(json!({ "output": out }))
        }

        methods::WORKSPACE_CREATE_PR => {
            let parsed: WorkspaceCreatePrRequest = parse_params(req.params)?;
            let resp = state
                .workspace_gate
                .create_pr(
                    Path::new(&parsed.path),
                    &parsed.title,
                    &parsed.body,
                    parsed.base.as_deref(),
                    parsed.draft,
                )
                .await
                .map_err(map_ws_err)?;
            Ok(serde_json::to_value(resp).unwrap())
        }

        methods::WORKSPACE_LIST_FILES => {
            let parsed: WorkspaceListFilesRequest = parse_params(req.params)?;
            let files = state
                .workspace_gate
                .list_files(
                    Path::new(&parsed.path),
                    parsed.query.as_deref(),
                    parsed.limit.unwrap_or(500),
                )
                .await
                .map_err(map_ws_err)?;
            Ok(json!({ "files": files }))
        }

        methods::CONFIG_GET => {
            let home = state.home.clone();
            let (doc, overview, secret_statuses) = tokio::task::spawn_blocking(move || {
                let doc = inspect_agent_config_document(&home);
                let mut overview = inspect_agent_config(&home);
                let envs = collect_referenced_secret_envs(&home);
                let statuses: Vec<_> = envs
                    .iter()
                    .map(|name| crate::keychain::secret_status(&home, name))
                    .collect();
                if !overview.has_api_key
                    && let Some(env_name) = overview.api_key_env.as_deref()
                {
                    let configured = statuses
                        .iter()
                        .any(|s| s.env_name == env_name && s.configured)
                        || crate::keychain::secret_status(&home, env_name).configured;
                    if configured {
                        overview.has_api_key = true;
                    }
                }
                (doc, overview, statuses)
            })
            .await
            .map_err(|e| RpcError::new(error_codes::INTERNAL_ERROR, e.to_string()))?;

            Ok(json!({
                "home": PathBuf::from(&state.home).to_string_lossy(),
                "daemon_epoch": state.daemon_epoch,
                "engine_default": state.default_engine_name(),
                "document": doc,
                "overview": overview,
                "secret_statuses": secret_statuses,
            }))
        }

        methods::CONFIG_UPDATE => {
            let parsed: AgentConfigUpdateRequest = parse_params(req.params)?;
            let home = state.home.clone();
            let doc = tokio::task::spawn_blocking(move || save_agent_config_update(&home, &parsed))
                .await
                .map_err(|e| RpcError::new(error_codes::INTERNAL_ERROR, e.to_string()))?
                .map_err(|e| RpcError::new(error_codes::INVALID_PARAMS, e))?;
            state.invalidate_warm_standby().await;
            Ok(serde_json::to_value(doc).unwrap())
        }

        methods::CONFIG_SECRET_SET => {
            let env_name = req_string(&req.params, "env_name")?;
            let value = req_string(&req.params, "value")?;
            let home = state.home.clone();
            let env_for_closure = env_name.clone();
            let backend = tokio::task::spawn_blocking(move || {
                crate::keychain::set_secret(&home, &env_for_closure, &value)
            })
            .await
            .map_err(|e| RpcError::new(error_codes::INTERNAL_ERROR, e.to_string()))?
            .map_err(|e| RpcError::new(error_codes::INVALID_PARAMS, e))?;
            state.invalidate_warm_standby().await;
            Ok(json!({
                "saved": true,
                "env_name": env_name,
                "backend": backend,
            }))
        }

        methods::CONFIG_SECRET_DELETE => {
            let env_name = req_string(&req.params, "env_name")?;
            let home = state.home.clone();
            let env_for_closure = env_name.clone();
            tokio::task::spawn_blocking(move || {
                crate::keychain::delete_secret(&home, &env_for_closure)
            })
            .await
            .map_err(|e| RpcError::new(error_codes::INTERNAL_ERROR, e.to_string()))?
            .map_err(|e| RpcError::new(error_codes::INVALID_PARAMS, e))?;
            state.invalidate_warm_standby().await;
            Ok(json!({
                "deleted": true,
                "env_name": env_name,
            }))
        }

        methods::CONFIG_MCP_LIST => {
            let home = state.home.clone();
            let servers = tokio::task::spawn_blocking(move || load_user_mcp_servers(&home))
                .await
                .map_err(|e| RpcError::new(error_codes::INTERNAL_ERROR, e.to_string()))?;
            Ok(json!({ "servers": servers }))
        }

        methods::CONFIG_MCP_SAVE => {
            let servers_val = req.params.get("servers").cloned().unwrap_or(req.params);
            let servers: Vec<McpServerConfig> = parse_params(servers_val)?;
            let home = state.home.clone();
            let saved = tokio::task::spawn_blocking(move || save_user_mcp_servers(&home, &servers))
                .await
                .map_err(|e| RpcError::new(error_codes::INTERNAL_ERROR, e.to_string()))?
                .map_err(|e| RpcError::new(error_codes::INVALID_PARAMS, e))?;
            state.invalidate_warm_standby().await;
            Ok(json!({ "servers": saved }))
        }

        methods::CONFIG_SKILLS_LIST => {
            let cwd = req
                .params
                .get("cwd")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            // RM-3: NEVER load project-relative skills unless workspace is explicitly trusted.
            let trusted_ws = match cwd {
                Some(ref p) if state.workspace_gate.is_trusted_async(Path::new(p)).await => {
                    Some(PathBuf::from(p))
                }
                _ => None,
            };
            let home = state.home.clone();
            let (config, skills) = tokio::task::spawn_blocking(move || {
                let doc = inspect_agent_config_document(&home);
                let builtin_root = discover_builtin_skills_dir();
                let discovered =
                    discover_skills_metadata(&home, trusted_ws.as_deref(), builtin_root.as_deref());
                (doc.skills, discovered)
            })
            .await
            .map_err(|e| RpcError::new(error_codes::INTERNAL_ERROR, e.to_string()))?;
            Ok(json!({ "skills": skills, "config": config }))
        }

        methods::CONFIG_SKILLS_UPDATE => {
            let skills_val = req.params.get("skills").cloned().unwrap_or(req.params);
            let skills: SkillsConfigSummary = parse_params(skills_val)?;
            let home = state.home.clone();
            let req_update = AgentConfigUpdateRequest {
                permission: None,
                thinking_level: None,
                auto_compact: None,
                daemon_idle_timeout_secs: None,
                primary_model: None,
                models: None,
                skills: Some(skills),
                avatar: None,
            };
            let doc =
                tokio::task::spawn_blocking(move || save_agent_config_update(&home, &req_update))
                    .await
                    .map_err(|e| RpcError::new(error_codes::INTERNAL_ERROR, e.to_string()))?
                    .map_err(|e| RpcError::new(error_codes::INVALID_PARAMS, e))?;
            state.invalidate_warm_standby().await;
            Ok(serde_json::to_value(doc.skills).unwrap())
        }

        methods::HANDOFF_OPEN => {
            let parsed: HandoffOpenRequest = parse_params(req.params)?;
            let opened = state.handoff_open(parsed).await?;
            Ok(json!({ "opened": opened }))
        }

        other => Err(RpcError::new(
            error_codes::METHOD_NOT_FOUND,
            format!("method not found: {other}"),
        )),
    }
}

fn parse_params<T: serde::de::DeserializeOwned>(params: Value) -> Result<T, RpcError> {
    serde_json::from_value(params)
        .map_err(|e| RpcError::new(error_codes::INVALID_PARAMS, format!("invalid params: {e}")))
}

fn req_string(params: &Value, key: &str) -> Result<String, RpcError> {
    params
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| {
            RpcError::new(
                error_codes::INVALID_PARAMS,
                format!("missing string parameter '{key}'"),
            )
        })
}

fn map_ws_err(err: WorkspaceError) -> RpcError {
    match err {
        WorkspaceError::UntrustedProject(path) => RpcError::untrusted_project(&path),
        WorkspaceError::InvalidPath(p) => RpcError::new(error_codes::INVALID_PARAMS, p),
        WorkspaceError::InvalidArgument(msg) => RpcError::new(error_codes::INVALID_PARAMS, msg),
        WorkspaceError::GitTimeout(d) => RpcError::with_reason(
            error_codes::INTERNAL_ERROR,
            "git_timeout",
            format!("git command timed out after {d:?}"),
        ),
        other => RpcError::new(error_codes::INTERNAL_ERROR, other.to_string()),
    }
}

/// Discover built-in skills root without consulting `current_dir()` or compile-time
/// `CARGO_MANIFEST_DIR` (Item-9 security contract, matching `dev_monorepo_venv_from_exe`).
fn discover_builtin_skills_dir() -> Option<PathBuf> {
    if let Ok(env_dir) = std::env::var("ZYCODE_BUILTIN_SKILLS_DIR") {
        let trimmed = env_dir.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            if p.is_dir() {
                return Some(p);
            }
        }
    }
    let exe = std::env::current_exe().ok()?;
    discover_builtin_skills_dir_for_exe(&exe)
}

fn discover_builtin_skills_dir_for_exe(exe_path: &Path) -> Option<PathBuf> {
    if let Some(exe_dir) = exe_path.parent() {
        for rel in [
            "builtin_skills",
            "resources/builtin_skills",
            "../Resources/builtin_skills",
        ] {
            let candidate = exe_dir.join(rel);
            if candidate.is_dir() {
                return Some(candidate);
            }
        }
    }
    let mut cur = exe_path.parent()?;
    while let Some(parent) = cur.parent() {
        if cur.file_name().and_then(|n| n.to_str()) == Some("target")
            && parent.file_name().and_then(|n| n.to_str()) == Some("crates")
            && let Some(repo_root) = parent.parent()
        {
            let candidate = repo_root
                .join("packages")
                .join("pi-agent-cli")
                .join("pi_agent_cli")
                .join("builtin_skills");
            if candidate.is_dir() {
                return Some(candidate);
            }
        }
        cur = parent;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DaemonConfig, DaemonServer};

    #[tokio::test]
    async fn read_bounded_line_enforces_limit_and_handles_crlf_and_eof() {
        let data = b"hello\r\nworld\ntail";
        let mut reader = BufReader::new(&data[..]);
        assert_eq!(
            read_bounded_line(&mut reader, 16).await.unwrap(),
            Some("hello".to_owned())
        );
        assert_eq!(
            read_bounded_line(&mut reader, 16).await.unwrap(),
            Some("world".to_owned())
        );
        assert_eq!(
            read_bounded_line(&mut reader, 16).await.unwrap(),
            Some("tail".to_owned())
        );
        assert_eq!(read_bounded_line(&mut reader, 16).await.unwrap(), None);

        let too_long = [b'a'; 64];
        let mut reader = BufReader::new(&too_long[..]);
        assert!(matches!(
            read_bounded_line(&mut reader, 32).await,
            Err(LineReadError::TooLong)
        ));
    }

    #[tokio::test]
    async fn serve_ipc_stream_disconnects_oversized_pre_auth_frame() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let server = DaemonServer::start(DaemonConfig {
            home: Some(tmp.path().join("home")),
            use_mock_engine: true,
            idle_timeout: None,
            ..DaemonConfig::default()
        })
        .await
        .expect("start daemon");
        let state = server.state();

        let (mut client, daemon_side) = tokio::io::duplex(4096);
        let serve_task = tokio::spawn(serve_ipc_stream(daemon_side, Arc::clone(&state)));

        // Stream > MAX_PRE_AUTH_LINE_BYTES without a newline; daemon must disconnect cleanly.
        let chunk = vec![b'x'; 8192];
        let mut disconnected = false;
        for _ in 0..32 {
            if client.write_all(&chunk).await.is_err() {
                disconnected = true;
                break;
            }
        }
        drop(client);
        tokio::time::timeout(std::time::Duration::from_secs(5), serve_task)
            .await
            .expect("serve_ipc_stream should exit promptly")
            .expect("serve_ipc_stream join");
        assert!(
            disconnected || state.attached_clients.load(Ordering::SeqCst) == 0,
            "oversized pre-auth stream must disconnect cleanly"
        );
        assert_eq!(state.attached_clients.load(Ordering::SeqCst), 0);

        server.shutdown().await;
    }

    #[test]
    fn rm19_ws_host_and_origin_validation_enforces_loopback_and_app_schemes() {
        use tokio_tungstenite::tungstenite::http::{HeaderMap, HeaderValue, StatusCode};

        let mut headers = HeaderMap::new();
        headers.insert("host", HeaderValue::from_static("127.0.0.1:8787"));
        headers.insert("origin", HeaderValue::from_static("nsh://dev.zycode.app"));
        headers.insert(
            "authorization",
            HeaderValue::from_static("Bearer secret-tok"),
        );
        assert!(validate_ws_upgrade_headers(&headers, "secret-tok").is_ok());

        let mut app_origin = headers.clone();
        app_origin.insert("origin", HeaderValue::from_static("app://zycode"));
        assert!(validate_ws_upgrade_headers(&app_origin, "secret-tok").is_ok());

        let mut evil_origin = headers.clone();
        evil_origin.insert("origin", HeaderValue::from_static("https://evil.example"));
        assert_eq!(
            validate_ws_upgrade_headers(&evil_origin, "secret-tok"),
            Err((StatusCode::FORBIDDEN, "forbidden origin"))
        );

        let mut userinfo_trick = headers.clone();
        userinfo_trick.insert(
            "origin",
            HeaderValue::from_static("http://127.0.0.1@evil.example"),
        );
        assert_eq!(
            validate_ws_upgrade_headers(&userinfo_trick, "secret-tok"),
            Err((StatusCode::FORBIDDEN, "forbidden origin"))
        );

        let mut evil_host = headers.clone();
        evil_host.insert("host", HeaderValue::from_static("evil.example:8787"));
        assert_eq!(
            validate_ws_upgrade_headers(&evil_host, "secret-tok"),
            Err((StatusCode::FORBIDDEN, "forbidden host"))
        );

        let mut bad_auth = headers;
        bad_auth.insert("authorization", HeaderValue::from_static("Bearer wrong"));
        assert_eq!(
            validate_ws_upgrade_headers(&bad_auth, "secret-tok"),
            Err((StatusCode::UNAUTHORIZED, "unauthorized"))
        );
    }

    /// Phase 4 design §4: 30 seconds for one write, and not for a whole line. A long line on a
    /// slow network goes through; a device that stops to read does not hold the daemon.
    #[tokio::test(start_paused = true)]
    async fn a_write_ends_when_nothing_moves_and_not_when_it_is_slow() {
        use tokio::io::AsyncReadExt;
        let limit = Some(Duration::from_secs(30));
        let line = "x".repeat(100);
        for (reads, whole) in [(10, true), (4, false)] {
            let (mut out, mut device) = tokio::io::duplex(10);
            // 10 bytes every 29 seconds.
            let device = tokio::spawn(async move {
                let mut part = [0u8; 10];
                for _ in 0..reads {
                    tokio::time::sleep(Duration::from_secs(29)).await;
                    device.read_exact(&mut part).await.unwrap();
                }
                device
            });
            let start = tokio::time::Instant::now();
            let written = write_line(&mut out, &line, limit).await;
            let took = start.elapsed().as_secs();
            if whole {
                assert!(written.is_ok(), "{written:?} after {took} s");
            } else {
                let error = written.expect_err("nobody reads");
                assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
                // The last part that moved, and then 30 seconds.
                assert_eq!(took, 4 * 29 + 30);
            }
            drop(device.await.unwrap());
        }
    }
}
