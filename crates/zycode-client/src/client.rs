//! Zero-UI async JSON-RPC 2.0 client for `zycode-daemon` over Local IPC.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{Mutex, broadcast, mpsc, oneshot};
use tokio::task::JoinHandle;
use zycode_protocol::{
    ApprovalRespondRequest, ApprovalRespondResponse, AttachRequest, AttachResponse, BtwRequest,
    BtwResponse, CreateSessionRequest, CreateSessionResponse, DaemonStatusResponse,
    DrainAndRestartRequest, DrainAndRestartResponse, EventEnvelope, GitStatusSummary,
    HandshakeRequest, HandshakeResponse, PROTOCOL_VERSION, PromptRequest, RpcError, RpcRequest,
    SessionMeta, SessionsChangedNotification, SteerRequest, SteerResponse, WorkspaceRecord,
    WorktreeInfo, methods,
};

use crate::ClientError;
use crate::discovery::read_discovery;

type PendingRpcMap = Arc<Mutex<HashMap<i64, oneshot::Sender<Result<Value, RpcError>>>>>;
type EventSinkMap = Arc<Mutex<HashMap<String, mpsc::UnboundedSender<EventEnvelope>>>>;

/// Live authenticated connection to `zycode-daemon`.
pub struct ZycodeClient {
    out_tx: mpsc::UnboundedSender<String>,
    pending: PendingRpcMap,
    event_sinks: EventSinkMap,
    /// `zycode/daemon/sessions_changed` notifications, for every subscriber.
    sessions_changed: broadcast::Sender<SessionsChangedNotification>,
    next_id: AtomicI64,
    handshake: HandshakeResponse,
    tasks: Vec<JoinHandle<()>>,
}

impl ZycodeClient {
    /// Connect to a `zycode-daemon` Local IPC endpoint and complete token-authenticated handshake.
    pub async fn connect_ipc(
        endpoint: &str,
        token: &str,
        client_name: &str,
    ) -> Result<Self, ClientError> {
        Self::connect_ipc_inner(endpoint, token, client_name, None, true).await
    }

    pub(crate) async fn connect_ipc_with_pid(
        endpoint: &str,
        token: &str,
        client_name: &str,
        expected_pid: Option<u32>,
        require_compatible: bool,
    ) -> Result<Self, ClientError> {
        Self::connect_ipc_inner(
            endpoint,
            token,
            client_name,
            expected_pid,
            require_compatible,
        )
        .await
    }

    async fn connect_ipc_inner(
        endpoint: &str,
        token: &str,
        client_name: &str,
        expected_pid: Option<u32>,
        require_compatible: bool,
    ) -> Result<Self, ClientError> {
        #[cfg(unix)]
        {
            let stream = tokio::net::UnixStream::connect(endpoint).await?;
            // Item 6: verify peer UID (SO_PEERCRED / getpeereid) and expected PID BEFORE sending token.
            let cred = stream.peer_cred()?;
            let expected_uid = unsafe { libc::geteuid() };
            if cred.uid() != expected_uid {
                return Err(ClientError::PeerVerificationFailed(format!(
                    "socket peer uid {} does not match current uid {expected_uid}",
                    cred.uid()
                )));
            }
            if let (Some(want_pid), Some(got_pid)) = (expected_pid, cred.pid())
                && (got_pid <= 0 || got_pid as u32 != want_pid)
            {
                return Err(ClientError::PeerVerificationFailed(format!(
                    "socket peer pid {got_pid} does not match discovery pid {want_pid}"
                )));
            }
            Self::from_stream(stream, token, client_name, require_compatible).await
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            use tokio::net::windows::named_pipe::ClientOptions;
            use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;

            const ERROR_PIPE_BUSY: i32 = 231;
            let mut attempts = 0u32;
            let stream = loop {
                match ClientOptions::new().open(endpoint) {
                    Ok(client) => break client,
                    Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) && attempts < 60 => {
                        attempts += 1;
                        tokio::time::sleep(std::time::Duration::from_millis(15)).await;
                    }
                    Err(e) => return Err(e.into()),
                }
            };
            // Item 6: verify Named Pipe server PID against discovery.pid BEFORE sending daemon.token.
            if let Some(want_pid) = expected_pid {
                let mut server_pid: u32 = 0;
                let ok =
                    unsafe { GetNamedPipeServerProcessId(stream.as_raw_handle(), &mut server_pid) };
                if ok == 0 || server_pid != want_pid {
                    return Err(ClientError::PeerVerificationFailed(format!(
                        "named pipe server pid {server_pid} does not match discovery pid {want_pid}"
                    )));
                }
            }
            Self::from_stream(stream, token, client_name, require_compatible).await
        }
    }

    /// Connect to an already-running daemon discovered under `home`.
    pub async fn connect_home(home: &Path, client_name: &str) -> Result<Self, ClientError> {
        let (disc, token) = read_discovery(home)?.ok_or(ClientError::NotRunning)?;
        Self::connect_ipc_with_pid(
            &disc.ipc_endpoint,
            &token,
            client_name,
            Some(disc.pid),
            true,
        )
        .await
    }

    async fn from_stream<S>(
        stream: S,
        token: &str,
        client_name: &str,
        require_compatible: bool,
    ) -> Result<Self, ClientError>
    where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    {
        let (read_half, mut write_half) = tokio::io::split(stream);
        let (out_tx, mut out_rx) = mpsc::unbounded_channel::<String>();

        let writer = tokio::spawn(async move {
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

        let pending: PendingRpcMap = Arc::new(Mutex::new(HashMap::new()));
        let event_sinks: EventSinkMap = Arc::new(Mutex::new(HashMap::new()));

        let reader_pending = Arc::clone(&pending);
        let reader_sinks = Arc::clone(&event_sinks);
        let sessions_changed = broadcast::channel(256).0;
        let reader_changes = sessions_changed.clone();
        let reader = tokio::spawn(async move {
            let mut lines = BufReader::new(read_half).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if line.trim().is_empty() {
                    continue;
                }
                let Ok(frame) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                if frame.get("method").is_none()
                    && let Some(id) = frame.get("id").and_then(Value::as_i64)
                {
                    if let Some(tx) = reader_pending.lock().await.remove(&id) {
                        if let Some(err_val) = frame.get("error") {
                            let rpc_err = serde_json::from_value::<RpcError>(err_val.clone())
                                .unwrap_or_else(|_| RpcError::new(-32603, err_val.to_string()));
                            let _ = tx.send(Err(rpc_err));
                        } else {
                            let _ =
                                tx.send(Ok(frame.get("result").cloned().unwrap_or(Value::Null)));
                        }
                    }
                    continue;
                }

                if frame.get("method").and_then(Value::as_str)
                    == Some(methods::DAEMON_SESSIONS_CHANGED)
                {
                    if let Some(params) = frame.get("params").cloned()
                        && let Ok(change) =
                            serde_json::from_value::<SessionsChangedNotification>(params)
                    {
                        let _ = reader_changes.send(change);
                    }
                    continue;
                }

                if frame.get("method").and_then(Value::as_str) == Some(methods::DAEMON_EVENT)
                    && let Some(params) = frame.get("params").cloned()
                    && let Ok(env) = serde_json::from_value::<EventEnvelope>(params)
                {
                    let mut sinks = reader_sinks.lock().await;
                    if let Some(tx) = sinks.get(&env.session_id)
                        && tx.send(env.clone()).is_err()
                    {
                        sinks.remove(&env.session_id);
                    }
                }
            }

            // Fail all pending requests on EOF
            let mut map = reader_pending.lock().await;
            for (_, tx) in map.drain() {
                let _ = tx.send(Err(RpcError::new(-32000, "daemon connection closed")));
            }
            reader_sinks.lock().await.clear();
        });

        let mut client = Self {
            out_tx,
            pending,
            event_sinks,
            sessions_changed,
            next_id: AtomicI64::new(1),
            handshake: HandshakeResponse {
                daemon_epoch: String::new(),
                daemon_version: String::new(),
                protocol_version: String::new(),
                compatible: false,
                engine_default: String::new(),
                client_scope: String::new(),
            },
            tasks: vec![writer, reader],
        };

        let hs: HandshakeResponse = client
            .call(
                methods::DAEMON_HANDSHAKE,
                serde_json::to_value(HandshakeRequest {
                    token: token.to_owned(),
                    client_name: client_name.to_owned(),
                    client_version: env!("CARGO_PKG_VERSION").to_owned(),
                    protocol_version: PROTOCOL_VERSION.to_owned(),
                    client_scope: None,
                })?,
            )
            .await?;
        if require_compatible && !hs.compatible {
            return Err(ClientError::IncompatibleVersion {
                client_protocol: PROTOCOL_VERSION.to_owned(),
                daemon_protocol: hs.protocol_version,
                daemon_version: hs.daemon_version,
            });
        }
        client.handshake = hs;
        Ok(client)
    }

    pub fn handshake(&self) -> &HandshakeResponse {
        &self.handshake
    }

    pub async fn raw_call(&self, method: &str, params: Value) -> Result<Value, ClientError> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id, tx);
        let req = RpcRequest::new(id, method, params);
        let encoded = serde_json::to_string(&req)?;
        if self.out_tx.send(encoded).is_err() {
            self.pending.lock().await.remove(&id);
            return Err(ClientError::Closed);
        }
        let result = rx.await.map_err(|_| ClientError::Closed)?;
        result.map_err(ClientError::Rpc)
    }

    async fn call<T: DeserializeOwned>(
        &self,
        method: &str,
        params: Value,
    ) -> Result<T, ClientError> {
        let val = self.raw_call(method, params).await?;
        Ok(serde_json::from_value(val)?)
    }

    pub async fn status(&self) -> Result<DaemonStatusResponse, ClientError> {
        self.call(methods::DAEMON_STATUS, Value::Null).await
    }

    pub async fn drain_and_restart(
        &self,
        force: bool,
    ) -> Result<DrainAndRestartResponse, ClientError> {
        self.call(
            methods::DAEMON_DRAIN_AND_RESTART,
            serde_json::to_value(DrainAndRestartRequest { force })?,
        )
        .await
    }

    pub async fn create_session(
        &self,
        req: CreateSessionRequest,
    ) -> Result<CreateSessionResponse, ClientError> {
        self.call(methods::SESSION_CREATE, serde_json::to_value(req)?)
            .await
    }

    pub async fn list_sessions(&self) -> Result<Vec<SessionMeta>, ClientError> {
        let val = self.raw_call(methods::SESSION_LIST, Value::Null).await?;
        let sessions = val
            .get("sessions")
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new()));
        Ok(serde_json::from_value(sessions)?)
    }

    pub async fn list_session_history(
        &self,
        cwd: Option<String>,
        limit: Option<usize>,
    ) -> Result<Vec<zycode_protocol::PersistedSessionSummary>, ClientError> {
        let val = self
            .raw_call(
                methods::SESSION_HISTORY,
                serde_json::to_value(zycode_protocol::ListSessionHistoryRequest { cwd, limit })?,
            )
            .await?;
        let sessions = val
            .get("sessions")
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new()));
        Ok(serde_json::from_value(sessions)?)
    }

    pub async fn load_session(
        &self,
        req: zycode_protocol::LoadSessionRequest,
    ) -> Result<zycode_protocol::LoadSessionResponse, ClientError> {
        self.call(methods::SESSION_LOAD, serde_json::to_value(req)?)
            .await
    }

    pub async fn prompt(&self, session_id: &str, text: &str) -> Result<String, ClientError> {
        self.prompt_with_attachments(session_id, text, Vec::new())
            .await
    }

    pub async fn prompt_with_attachments(
        &self,
        session_id: &str,
        text: &str,
        attachments: Vec<zycode_protocol::PromptAttachment>,
    ) -> Result<String, ClientError> {
        let val = self
            .raw_call(
                methods::SESSION_PROMPT,
                serde_json::to_value(PromptRequest {
                    session_id: session_id.to_owned(),
                    text: text.to_owned(),
                    attachments,
                })?,
            )
            .await?;
        Ok(val
            .get("stop_reason")
            .and_then(Value::as_str)
            .unwrap_or("end_turn")
            .to_owned())
    }

    pub async fn cancel(&self, session_id: &str) -> Result<(), ClientError> {
        let _ = self
            .raw_call(methods::SESSION_CANCEL, json!({ "session_id": session_id }))
            .await?;
        Ok(())
    }

    pub async fn steer(&self, req: SteerRequest) -> Result<SteerResponse, ClientError> {
        self.call(methods::SESSION_STEER, serde_json::to_value(req)?)
            .await
    }

    pub async fn ask_btw(&self, req: BtwRequest) -> Result<BtwResponse, ClientError> {
        self.call(methods::SESSION_BTW, serde_json::to_value(req)?)
            .await
    }

    pub async fn set_permission_mode(
        &self,
        session_id: &str,
        mode: &str,
    ) -> Result<String, ClientError> {
        let val = self
            .raw_call(
                methods::SESSION_SET_PERMISSION_MODE,
                json!({ "session_id": session_id, "mode": mode }),
            )
            .await?;
        Ok(val
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or(mode)
            .to_owned())
    }

    pub async fn set_thinking_level(
        &self,
        session_id: &str,
        level: &str,
    ) -> Result<String, ClientError> {
        let val = self
            .raw_call(
                methods::SESSION_SET_THINKING_LEVEL,
                json!({ "session_id": session_id, "level": level }),
            )
            .await?;
        Ok(val
            .get("level")
            .and_then(Value::as_str)
            .unwrap_or(level)
            .to_owned())
    }

    /// Subscribe to a session's event stream (RM-1: returns incremental events or `gap: true` snapshot
    /// plus an async receiver for subsequent live `EventEnvelope` notifications).
    /// Each session that opens in or leaves the daemon from now on (any client's), as the
    /// daemon's `zycode/daemon/sessions_changed` notifications tell it.
    pub fn subscribe_sessions_changed(&self) -> broadcast::Receiver<SessionsChangedNotification> {
        self.sessions_changed.subscribe()
    }

    pub async fn attach(
        &self,
        req: AttachRequest,
    ) -> Result<(AttachResponse, mpsc::UnboundedReceiver<EventEnvelope>), ClientError> {
        let (tx, rx) = mpsc::unbounded_channel();
        self.event_sinks
            .lock()
            .await
            .insert(req.session_id.clone(), tx);
        let resp: AttachResponse = self
            .call(methods::DAEMON_ATTACH, serde_json::to_value(req)?)
            .await?;
        Ok((resp, rx))
    }

    pub async fn detach(&self, session_id: &str) -> Result<(), ClientError> {
        self.event_sinks.lock().await.remove(session_id);
        let _ = self
            .raw_call(methods::DAEMON_DETACH, json!({ "session_id": session_id }))
            .await?;
        Ok(())
    }

    pub async fn respond_approval(
        &self,
        req: ApprovalRespondRequest,
    ) -> Result<ApprovalRespondResponse, ClientError> {
        self.call(methods::APPROVAL_RESPOND, serde_json::to_value(req)?)
            .await
    }

    // ---- RM-3 Workspace methods ----

    pub async fn workspace_register(&self, path: &Path) -> Result<WorkspaceRecord, ClientError> {
        self.call(
            methods::WORKSPACE_REGISTER,
            json!({ "path": path.to_string_lossy() }),
        )
        .await
    }

    pub async fn workspace_list(&self) -> Result<Vec<WorkspaceRecord>, ClientError> {
        let val = self.raw_call(methods::WORKSPACE_LIST, Value::Null).await?;
        let arr = val
            .get("workspaces")
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new()));
        Ok(serde_json::from_value(arr)?)
    }

    pub async fn workspace_remove(&self, path: &Path) -> Result<bool, ClientError> {
        let val = self
            .raw_call(
                methods::WORKSPACE_REMOVE,
                json!({ "path": path.to_string_lossy() }),
            )
            .await?;
        Ok(val.get("removed").and_then(Value::as_bool).unwrap_or(false))
    }

    pub async fn workspace_trust_status(&self, path: &Path) -> Result<bool, ClientError> {
        let val = self
            .raw_call(
                methods::WORKSPACE_TRUST_STATUS,
                json!({ "path": path.to_string_lossy() }),
            )
            .await?;
        Ok(val.get("trusted").and_then(Value::as_bool).unwrap_or(false))
    }

    pub async fn workspace_trust_set(
        &self,
        path: &Path,
        trusted: bool,
    ) -> Result<bool, ClientError> {
        let val = self
            .raw_call(
                methods::WORKSPACE_TRUST_SET,
                json!({ "path": path.to_string_lossy(), "trusted": trusted }),
            )
            .await?;
        Ok(val.get("trusted").and_then(Value::as_bool).unwrap_or(false))
    }

    pub async fn workspace_git_status(&self, path: &Path) -> Result<GitStatusSummary, ClientError> {
        self.call(
            methods::WORKSPACE_GIT_STATUS,
            json!({ "path": path.to_string_lossy() }),
        )
        .await
    }

    pub async fn workspace_git_diff(
        &self,
        path: &Path,
        staged: bool,
    ) -> Result<String, ClientError> {
        let val = self
            .raw_call(
                methods::WORKSPACE_GIT_DIFF,
                json!({ "path": path.to_string_lossy(), "staged": staged }),
            )
            .await?;
        Ok(val
            .get("diff")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned())
    }

    pub async fn workspace_worktree_create(
        &self,
        path: &Path,
        worktree_path: &Path,
        branch: &str,
    ) -> Result<WorktreeInfo, ClientError> {
        self.call(
            methods::WORKSPACE_WORKTREE_CREATE,
            json!({
                "path": path.to_string_lossy(),
                "worktree_path": worktree_path.to_string_lossy(),
                "branch": branch,
            }),
        )
        .await
    }

    pub async fn workspace_worktree_list(
        &self,
        path: &Path,
    ) -> Result<Vec<WorktreeInfo>, ClientError> {
        let val = self
            .raw_call(
                methods::WORKSPACE_WORKTREE_LIST,
                json!({ "path": path.to_string_lossy() }),
            )
            .await?;
        let arr = val
            .get("worktrees")
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new()));
        Ok(serde_json::from_value(arr)?)
    }

    pub async fn workspace_worktree_merge(
        &self,
        path: &Path,
        branch: &str,
    ) -> Result<String, ClientError> {
        let val = self
            .raw_call(
                methods::WORKSPACE_WORKTREE_MERGE,
                json!({ "path": path.to_string_lossy(), "branch": branch }),
            )
            .await?;
        Ok(val
            .get("output")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned())
    }

    pub async fn workspace_worktree_remove(
        &self,
        path: &Path,
        worktree_path: &Path,
        force: bool,
    ) -> Result<(), ClientError> {
        let _ = self
            .raw_call(
                methods::WORKSPACE_WORKTREE_REMOVE,
                json!({
                    "path": path.to_string_lossy(),
                    "worktree_path": worktree_path.to_string_lossy(),
                    "force": force,
                }),
            )
            .await?;
        Ok(())
    }

    pub async fn workspace_stage(&self, path: &Path, paths: &[String]) -> Result<(), ClientError> {
        let _ = self
            .raw_call(
                methods::WORKSPACE_STAGE,
                json!({ "path": path.to_string_lossy(), "paths": paths }),
            )
            .await?;
        Ok(())
    }

    pub async fn workspace_commit(
        &self,
        path: &Path,
        message: &str,
    ) -> Result<String, ClientError> {
        let val = self
            .raw_call(
                methods::WORKSPACE_COMMIT,
                json!({ "path": path.to_string_lossy(), "message": message }),
            )
            .await?;
        Ok(val
            .get("output")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned())
    }

    pub async fn history_page(
        &self,
        session_id: &str,
        before_index: usize,
        limit: Option<usize>,
    ) -> Result<zycode_protocol::HistoryPageResponse, ClientError> {
        self.call(
            methods::SESSION_HISTORY_PAGE,
            serde_json::to_value(zycode_protocol::HistoryPageRequest {
                session_id: session_id.to_owned(),
                before_index,
                limit,
            })?,
        )
        .await
    }

    pub async fn close_session(&self, session_id: &str) -> Result<bool, ClientError> {
        let val = self
            .raw_call(methods::SESSION_CLOSE, json!({ "session_id": session_id }))
            .await?;
        Ok(val.get("closed").and_then(Value::as_bool).unwrap_or(false))
    }

    pub async fn delete_session(&self, session_id: &str) -> Result<bool, ClientError> {
        let val = self
            .raw_call(methods::SESSION_DELETE, json!({ "session_id": session_id }))
            .await?;
        Ok(val.get("deleted").and_then(Value::as_bool).unwrap_or(false))
    }

    pub async fn compact_session(
        &self,
        session_id: &str,
        instructions: Option<String>,
    ) -> Result<String, ClientError> {
        let val = self
            .raw_call(
                methods::SESSION_COMPACT,
                serde_json::to_value(zycode_protocol::CompactSessionRequest {
                    session_id: session_id.to_owned(),
                    instructions,
                })?,
            )
            .await?;
        Ok(val
            .get("stop_reason")
            .and_then(Value::as_str)
            .unwrap_or("end_turn")
            .to_owned())
    }

    /// The session's context, part by part (ACP `X13`). `count` is `None` or `"local"` for the
    /// local count, `"provider"` for the provider's count. Returns the agent's result as is.
    /// An agent that does not report it gives a `METHOD_NOT_FOUND` RPC error.
    pub async fn session_context(
        &self,
        session_id: &str,
        count: Option<String>,
    ) -> Result<Value, ClientError> {
        self.raw_call(
            methods::SESSION_CONTEXT,
            serde_json::to_value(zycode_protocol::SessionContextRequest {
                session_id: session_id.to_owned(),
                count,
            })?,
        )
        .await
    }

    pub async fn cancel_btw(
        &self,
        session_id: &str,
        btw_id: Option<String>,
    ) -> Result<bool, ClientError> {
        let val = self
            .raw_call(
                methods::SESSION_BTW_CANCEL,
                serde_json::to_value(zycode_protocol::BtwCancelRequest {
                    session_id: session_id.to_owned(),
                    btw_id,
                })?,
            )
            .await?;
        Ok(val
            .get("cancelled")
            .and_then(Value::as_bool)
            .unwrap_or(false))
    }

    pub async fn set_model(&self, session_id: &str, model: &str) -> Result<String, ClientError> {
        let val = self
            .raw_call(
                methods::SESSION_SET_MODEL,
                json!({ "session_id": session_id, "model": model }),
            )
            .await?;
        Ok(val
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or(model)
            .to_owned())
    }

    pub async fn workspace_unstage(
        &self,
        path: &Path,
        paths: &[String],
    ) -> Result<(), ClientError> {
        let _ = self
            .raw_call(
                methods::WORKSPACE_UNSTAGE,
                json!({ "path": path.to_string_lossy(), "paths": paths }),
            )
            .await?;
        Ok(())
    }

    pub async fn workspace_revert(
        &self,
        req: zycode_protocol::WorkspaceRevertRequest,
    ) -> Result<(), ClientError> {
        let _ = self
            .raw_call(methods::WORKSPACE_REVERT, serde_json::to_value(req)?)
            .await?;
        Ok(())
    }

    pub async fn workspace_push(
        &self,
        path: &Path,
        remote: Option<&str>,
        branch: Option<&str>,
    ) -> Result<String, ClientError> {
        let val = self
            .raw_call(
                methods::WORKSPACE_PUSH,
                json!({
                    "path": path.to_string_lossy(),
                    "remote": remote,
                    "branch": branch,
                }),
            )
            .await?;
        Ok(val
            .get("output")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned())
    }

    pub async fn workspace_create_pr(
        &self,
        req: zycode_protocol::WorkspaceCreatePrRequest,
    ) -> Result<zycode_protocol::WorkspaceCreatePrResponse, ClientError> {
        self.call(methods::WORKSPACE_CREATE_PR, serde_json::to_value(req)?)
            .await
    }

    pub async fn workspace_list_files(
        &self,
        path: &Path,
        query: Option<String>,
        limit: Option<usize>,
    ) -> Result<Vec<String>, ClientError> {
        let val = self
            .raw_call(
                methods::WORKSPACE_LIST_FILES,
                serde_json::to_value(zycode_protocol::WorkspaceListFilesRequest {
                    path: path.to_string_lossy().into_owned(),
                    query,
                    limit,
                })?,
            )
            .await?;
        let arr = val
            .get("files")
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new()));
        Ok(serde_json::from_value(arr)?)
    }

    pub async fn config_get(&self) -> Result<Value, ClientError> {
        self.raw_call(methods::CONFIG_GET, Value::Null).await
    }

    pub async fn config_update(
        &self,
        req: zycode_protocol::AgentConfigUpdateRequest,
    ) -> Result<zycode_protocol::AgentConfigDocument, ClientError> {
        self.call(methods::CONFIG_UPDATE, serde_json::to_value(req)?)
            .await
    }

    pub async fn config_secret_set(
        &self,
        env_name: &str,
        value: &str,
    ) -> Result<Value, ClientError> {
        self.raw_call(
            methods::CONFIG_SECRET_SET,
            json!({ "env_name": env_name, "value": value }),
        )
        .await
    }

    pub async fn config_secret_delete(&self, env_name: &str) -> Result<(), ClientError> {
        let _ = self
            .raw_call(
                methods::CONFIG_SECRET_DELETE,
                json!({ "env_name": env_name }),
            )
            .await?;
        Ok(())
    }

    pub async fn config_mcp_list(
        &self,
    ) -> Result<Vec<zycode_protocol::McpServerConfig>, ClientError> {
        let val = self.raw_call(methods::CONFIG_MCP_LIST, Value::Null).await?;
        let arr = val
            .get("servers")
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new()));
        Ok(serde_json::from_value(arr)?)
    }

    pub async fn config_mcp_save(
        &self,
        servers: &[zycode_protocol::McpServerConfig],
    ) -> Result<Vec<zycode_protocol::McpServerConfig>, ClientError> {
        let val = self
            .raw_call(methods::CONFIG_MCP_SAVE, json!({ "servers": servers }))
            .await?;
        let arr = val
            .get("servers")
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new()));
        Ok(serde_json::from_value(arr)?)
    }

    pub async fn config_skills_list(&self, cwd: Option<&str>) -> Result<Value, ClientError> {
        self.raw_call(methods::CONFIG_SKILLS_LIST, json!({ "cwd": cwd }))
            .await
    }

    pub async fn config_skills_update(
        &self,
        skills: zycode_protocol::SkillsConfigSummary,
    ) -> Result<zycode_protocol::SkillsConfigSummary, ClientError> {
        self.call(methods::CONFIG_SKILLS_UPDATE, json!({ "skills": skills }))
            .await
    }

    pub async fn handoff_open(
        &self,
        req: zycode_protocol::HandoffOpenRequest,
    ) -> Result<bool, ClientError> {
        let val = self
            .raw_call(methods::HANDOFF_OPEN, serde_json::to_value(req)?)
            .await?;
        Ok(val.get("opened").and_then(Value::as_bool).unwrap_or(false))
    }
}

impl Drop for ZycodeClient {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}
