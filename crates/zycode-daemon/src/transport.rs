//! Local IPC (Unix Domain Socket / Windows Named Pipe) and Bearer-token-authenticated
//! Localhost WebSocket transport + JSON-RPC 2.0 `zycode/*` dispatcher.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::{Mutex, mpsc};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::handshake::server::{
    ErrorResponse, Request as WsRequest, Response as WsResponse,
};
use zycode_protocol::{
    ApprovalRespondRequest, ApprovalRespondResponse, AttachRequest, BtwRequest,
    CreateSessionRequest, CreateSessionResponse, DaemonStatusResponse, DrainAndRestartRequest,
    DrainAndRestartResponse, HandshakeRequest, HandshakeResponse, PROTOCOL_VERSION, PromptRequest,
    RpcError, RpcNotification, RpcRequest, RpcResponse, SteerRequest, error_codes, methods,
    protocol_versions_compatible,
};

use crate::DaemonState;
use crate::lifecycle::constant_time_token_eq;
use crate::workspace::WorkspaceError;

/// Maximum IPC JSON-RPC line size allowed before `zycode/daemon/handshake` succeeds (64 KiB).
const MAX_PRE_AUTH_LINE_BYTES: usize = 64 * 1024;
/// Maximum IPC JSON-RPC line size allowed after authentication (16 MiB).
const MAX_AUTH_LINE_BYTES: usize = 16 * 1024 * 1024;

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
    subscriptions: HashMap<String, JoinHandle<()>>,
}

impl ConnectionState {
    fn new(pre_authenticated: bool) -> Self {
        Self {
            authenticated: pre_authenticated,
            subscriptions: HashMap::new(),
        }
    }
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
    state.attached_clients.fetch_add(1, Ordering::SeqCst);
    let (read_half, mut write_half) = tokio::io::split(stream);
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<String>();

    let writer_task = tokio::spawn(async move {
        while let Some(mut line) = out_rx.recv().await {
            if !line.ends_with('\n') {
                line.push('\n');
            }
            if write_half.write_all(line.as_bytes()).await.is_err() {
                break;
            }
            if write_half.flush().await.is_err() {
                break;
            }
        }
    });

    let conn = Arc::new(Mutex::new(ConnectionState::new(false)));
    let mut reader = BufReader::new(read_half);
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
        if !handle_incoming_frame(line, &state, &conn, &out_tx).await {
            break;
        }
    }

    drop(conn);
    drop(out_tx);
    let _ = writer_task.await;
    state.attached_clients.fetch_sub(1, Ordering::SeqCst);
}

/// Handle one Localhost WebSocket connection, enforcing constant-time `Authorization: Bearer <token>`
/// during the HTTP upgrade handshake (rejecting unauthorized origins/clients with HTTP 401).
pub async fn serve_ws_stream(tcp: TcpStream, state: Arc<DaemonState>) {
    let expected_token = state.token.clone();
    #[allow(clippy::result_large_err)]
    let auth_cb = move |req: &WsRequest, resp: WsResponse| -> Result<WsResponse, ErrorResponse> {
        let auth = req
            .headers()
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.strip_prefix("Bearer "));
        match auth {
            Some(tok) if constant_time_token_eq(tok.trim(), &expected_token) => Ok(resp),
            _ => {
                let mut err = ErrorResponse::new(Some("unauthorized".to_owned()));
                *err.status_mut() = tokio_tungstenite::tungstenite::http::StatusCode::UNAUTHORIZED;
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
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<String>();

    let writer_task = tokio::spawn(async move {
        while let Some(text) = out_rx.recv().await {
            if ws_write.send(WsMessage::Text(text.into())).await.is_err() {
                break;
            }
        }
    });

    // WS connection already proved `daemon.token` in HTTP Authorization header.
    let conn = Arc::new(Mutex::new(ConnectionState::new(true)));
    while let Some(Ok(msg)) = ws_read.next().await {
        match msg {
            WsMessage::Text(text) => {
                if !handle_incoming_frame(text.to_string(), &state, &conn, &out_tx).await {
                    break;
                }
            }
            WsMessage::Close(_) => break,
            _ => {}
        }
    }

    drop(conn);
    drop(out_tx);
    let _ = writer_task.await;
    state.attached_clients.fetch_sub(1, Ordering::SeqCst);
}

/// Process one incoming JSON-RPC line.
///
/// Handshake and unauthenticated checks execute inline so authentication settles before pipelined
/// frames; authenticated requests spawn concurrently so long-running turns (`session/prompt`)
/// never block `approval/respond`, `session/steer`, `session/btw`, or `session/cancel` on the
/// same connection (and survive client disconnect per RM-2).
async fn handle_incoming_frame(
    raw: String,
    state: &Arc<DaemonState>,
    conn: &Arc<Mutex<ConnectionState>>,
    out_tx: &mpsc::UnboundedSender<String>,
) -> bool {
    let req: RpcRequest = match serde_json::from_str(&raw) {
        Ok(r) => r,
        Err(err) => {
            let resp = RpcResponse::err(
                Value::Null,
                RpcError::new(error_codes::PARSE_ERROR, format!("invalid JSON-RPC: {err}")),
            );
            return serde_json::to_string(&resp)
                .map(|enc| out_tx.send(enc).is_ok())
                .unwrap_or(true);
        }
    };

    let id = req.id.clone();

    if req.method == methods::DAEMON_HANDSHAKE {
        let resp = handle_handshake(id, req.params, state, conn).await;
        return serde_json::to_string(&resp)
            .map(|enc| out_tx.send(enc).is_ok())
            .unwrap_or(true);
    }

    if !conn.lock().await.authenticated {
        let resp = RpcResponse::err(
            id,
            RpcError::unauthorized("must complete zycode/daemon/handshake with valid daemon.token"),
        );
        return serde_json::to_string(&resp)
            .map(|enc| out_tx.send(enc).is_ok())
            .unwrap_or(true);
    }

    let state = Arc::clone(state);
    let conn = Arc::clone(conn);
    let out_tx = out_tx.clone();
    tokio::spawn(async move {
        let resp = match dispatch_authenticated(req, &state, &conn, &out_tx).await {
            Ok(result) => RpcResponse::ok(id, result),
            Err(error) => RpcResponse::err(id, error),
        };
        if let Ok(encoded) = serde_json::to_string(&resp) {
            let _ = out_tx.send(encoded);
        }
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
    if !constant_time_token_eq(req.token.trim(), &state.token) {
        return RpcResponse::err(id, RpcError::unauthorized("invalid daemon token"));
    }
    conn.lock().await.authenticated = true;
    let compatible = protocol_versions_compatible(&req.protocol_version, PROTOCOL_VERSION);
    let resp = HandshakeResponse {
        daemon_epoch: state.daemon_epoch.clone(),
        daemon_version: env!("CARGO_PKG_VERSION").to_owned(),
        protocol_version: PROTOCOL_VERSION.to_owned(),
        compatible,
        engine_default: state.default_engine_name().to_owned(),
    };
    RpcResponse::ok(id, serde_json::to_value(resp).unwrap_or(Value::Null))
}

async fn dispatch_authenticated(
    req: RpcRequest,
    state: &Arc<DaemonState>,
    conn: &Arc<Mutex<ConnectionState>>,
    out_tx: &mpsc::UnboundedSender<String>,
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
            let handle = tokio::spawn(async move {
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
                            if let Ok(line) = serde_json::to_string(&notif)
                                && tx_clone.send(line).is_err()
                            {
                                break;
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            // Client will detect sequence discontinuity or re-attach with gap:true.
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
            let created: CreateSessionResponse = state.create_session(parsed).await?;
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
            let loaded = state.load_session(parsed).await?;
            Ok(serde_json::to_value(loaded).unwrap())
        }

        methods::SESSION_PROMPT => {
            let parsed: PromptRequest = parse_params(req.params)?;
            let stop_reason = state.submit_prompt(&parsed.session_id, parsed.text).await?;
            Ok(json!({ "session_id": parsed.session_id, "stop_reason": stop_reason }))
        }

        methods::SESSION_CANCEL => {
            let session_id = req_string(&req.params, "session_id")?;
            state.cancel_session(&session_id).await?;
            Ok(json!({ "cancelled": true }))
        }

        methods::SESSION_STEER => {
            let parsed: SteerRequest = parse_params(req.params)?;
            let resp = state
                .steer_session(&parsed.session_id, parsed.steer_id, parsed.text)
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

        methods::SESSION_SET_PERMISSION_MODE => {
            let session_id = req_string(&req.params, "session_id")?;
            let mode = req_string(&req.params, "mode")?;
            let applied = state.set_permission_mode(&session_id, mode).await?;
            Ok(json!({ "session_id": session_id, "mode": applied }))
        }

        methods::SESSION_SET_THINKING_LEVEL => {
            let session_id = req_string(&req.params, "session_id")?;
            let level = req_string(&req.params, "level")?;
            let applied = state.set_thinking_level(&session_id, level).await?;
            Ok(json!({ "session_id": session_id, "level": applied }))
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
                .register_workspace(Path::new(&path))
                .map_err(map_ws_err)?;
            Ok(serde_json::to_value(rec).unwrap())
        }

        methods::WORKSPACE_LIST => {
            let list = state.workspace_gate.list_workspaces();
            Ok(json!({ "workspaces": list }))
        }

        methods::WORKSPACE_REMOVE => {
            let path = req_string(&req.params, "path")?;
            let removed = state
                .workspace_gate
                .remove_workspace(Path::new(&path))
                .map_err(map_ws_err)?;
            Ok(json!({ "removed": removed }))
        }

        methods::WORKSPACE_TRUST_STATUS => {
            let path = req_string(&req.params, "path")?;
            let trusted = state.workspace_gate.is_trusted(Path::new(&path));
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
                .set_trusted(Path::new(&path), trusted)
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

        methods::CONFIG_GET => Ok(json!({
            "home": PathBuf::from(&state.home).to_string_lossy(),
            "daemon_epoch": state.daemon_epoch,
            "engine_default": state.default_engine_name(),
        })),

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
}
