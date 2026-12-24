//! Zero-UI async JSON-RPC 2.0 client for `zycode-daemon` over Local IPC.

use std::collections::HashMap;
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, OnceLock};
use std::task::{Context, Poll};
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWriteExt, BufReader, ReadBuf};
use tokio::sync::{Mutex, broadcast, mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep_until, timeout_at};
use zycode_protocol::{
    ApprovalRespondRequest, ApprovalRespondResponse, AttachRequest, AttachResponse, BtwRequest,
    BtwResponse, ClientCapabilitiesRequest, CreateSessionRequest, CreateSessionResponse,
    DaemonStatusResponse, DrainAndRestartRequest, DrainAndRestartResponse, EventEnvelope,
    GitStatusSummary, HandshakeRequest, HandshakeResponse, PROTOCOL_VERSION, PairStartResponse,
    PendingQuestion, PromptRequest, QuestionListResponse, QuestionRespondRequest,
    QuestionRespondResponse, RemoteDevicesResponse, RevokeDeviceRequest, RevokeDeviceResponse,
    RpcError, RpcRequest, SessionMeta, SessionsChangedNotification, SteerRequest, SteerResponse,
    WorkspaceRecord, WorktreeInfo, methods,
};

use crate::ClientError;
use crate::discovery::read_discovery;

/// The calls that wait for an answer; none: the connection ended, and no answer can come.
type PendingRpcMap = Arc<Mutex<Option<HashMap<i64, oneshot::Sender<Result<Value, RpcError>>>>>>;
type EventSinkMap = Arc<Mutex<HashMap<String, mpsc::Sender<EventEnvelope>>>>;

/// Events of one session that wait for the program that uses this library. At the limit the
/// channel of [`ZycodeClient::attach`] closes. The reader does not wait for a place in it: the
/// replies come through the same socket.
const EVENT_QUEUE: usize = 4096;

/// A network can go away and tell nobody: then a connection to another computer stays open, and
/// nothing comes. After this long with nothing from the daemon, the client asks for its status.
const QUIET: Duration = Duration::from_secs(15);
/// The time for something to come after that question. Then the connection counts as ended.
const ANSWER: Duration = Duration::from_secs(10);
/// The id of that question. The other calls count from 1, and nobody waits for this answer.
const QUIET_ID: i64 = 0;

/// How a client proves itself to the daemon.
pub(crate) enum Scope<'a> {
    /// A program on the same computer, with `daemon.token`.
    Local { token: &'a str },
    /// A paired device. Its key proved it already, on the encrypted channel.
    Remote,
}

/// Notes the time of each byte that comes. A line can take longer than [`QUIET`] on a slow
/// network, so a whole line is not the sign of life.
struct Heard<R> {
    inner: R,
    last: watch::Sender<Instant>,
}

impl<R: AsyncRead + Unpin> AsyncRead for Heard<R> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let read = Pin::new(&mut self.inner).poll_read(cx, buf);
        if buf.filled().len() > before {
            self.last.send_replace(Instant::now());
        }
        read
    }
}

/// Ends when the daemon does not answer any more (see [`QUIET`]).
async fn silence(mut heard: watch::Receiver<Instant>, out: mpsc::UnboundedSender<String>) {
    loop {
        let last = *heard.borrow_and_update();
        sleep_until(last + QUIET).await;
        if heard.has_changed().unwrap_or(false) {
            continue;
        }
        let ask = RpcRequest::new(QUIET_ID, methods::DAEMON_STATUS, Value::Null);
        let Ok(line) = serde_json::to_string(&ask) else {
            return;
        };
        let asked = Instant::now();
        // Whatever comes is an answer: a part of a long line too.
        if out.send(line).is_err() || timeout_at(asked + ANSWER, heard.changed()).await.is_err() {
            return;
        }
    }
}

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
            Self::from_stream(
                stream,
                Scope::Local { token },
                client_name,
                require_compatible,
            )
            .await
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
            Self::from_stream(
                stream,
                Scope::Local { token },
                client_name,
                require_compatible,
            )
            .await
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

    /// Speak the `zycode/*` protocol on `stream`, and do its handshake.
    pub(crate) async fn from_stream<S>(
        stream: S,
        scope: Scope<'_>,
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

        let pending: PendingRpcMap = Arc::new(Mutex::new(Some(HashMap::new())));
        let event_sinks: EventSinkMap = Arc::new(Mutex::new(HashMap::new()));

        let reader_pending = Arc::clone(&pending);
        let reader_sinks = Arc::clone(&event_sinks);
        let sessions_changed = broadcast::channel(256).0;
        let reader_changes = sessions_changed.clone();
        let refusal = Arc::new(OnceLock::new());
        let reader_refusal = Arc::clone(&refusal);
        let remote = matches!(scope, Scope::Remote);
        let (last, heard) = watch::channel(Instant::now());
        let silent = silence(heard, out_tx.clone());
        let writing = writer.abort_handle();
        let read = async move {
            let read_half = Heard {
                inner: read_half,
                last,
            };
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
                    let waiting = reader_pending
                        .lock()
                        .await
                        .as_mut()
                        .and_then(|m| m.remove(&id));
                    if let Some(tx) = waiting {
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

                if frame.get("method").and_then(Value::as_str) == Some(methods::REMOTE_REFUSED) {
                    let reason = frame["params"]["reason"].as_str().unwrap_or_default();
                    let _ = reader_refusal.set(reason.to_owned());
                    continue;
                }

                if frame.get("method").and_then(Value::as_str) == Some(methods::DAEMON_EVENT)
                    && let Some(params) = frame.get("params").cloned()
                    && let Ok(env) = serde_json::from_value::<EventEnvelope>(params)
                {
                    let mut sinks = reader_sinks.lock().await;
                    if let Some(tx) = sinks.get(&env.session_id)
                        && let Err(error) = tx.try_send(env)
                    {
                        let (mpsc::error::TrySendError::Full(env)
                        | mpsc::error::TrySendError::Closed(env)) = error;
                        sinks.remove(&env.session_id);
                    }
                }
            }
        };
        let end_pending = Arc::clone(&pending);
        let end_sinks = Arc::clone(&event_sinks);
        let reader = tokio::spawn(async move {
            tokio::select! {
                () = read => {}
                () = silent, if remote => {}
            }
            // The writer can wait for a network that is gone. Without it, the socket closes.
            writing.abort();
            // The calls that wait get no answer (`ClientError::Interrupted`), and a later one does
            // not start (`ClientError::Closed`).
            end_pending.lock().await.take();
            end_sinks.lock().await.clear();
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
                rust_available: false,
                client_scope: String::new(),
                remote_always_approve: false,
            },
            tasks: vec![writer, reader],
        };

        let (token, client_scope) = match scope {
            Scope::Local { token } => (token, None),
            Scope::Remote => ("", Some("remote".to_owned())),
        };
        let answer = client
            .call(
                methods::DAEMON_HANDSHAKE,
                serde_json::to_value(HandshakeRequest {
                    token: token.to_owned(),
                    client_name: client_name.to_owned(),
                    client_version: env!("CARGO_PKG_VERSION").to_owned(),
                    protocol_version: PROTOCOL_VERSION.to_owned(),
                    client_scope,
                })?,
            )
            .await;
        // The daemon says why it refuses a device, and then it closes the connection.
        let hs: HandshakeResponse = match (answer, refusal.get()) {
            (Err(_), Some(reason)) => return Err(ClientError::DeviceRefused(reason.clone())),
            (answer, _) => answer?,
        };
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

    /// Whether the connection ended. A call then fails with [`ClientError::Closed`].
    pub async fn is_closed(&self) -> bool {
        self.pending.lock().await.is_none()
    }

    pub async fn raw_call(&self, method: &str, params: Value) -> Result<Value, ClientError> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        match self.pending.lock().await.as_mut() {
            Some(waiting) => waiting.insert(id, tx),
            None => return Err(ClientError::Closed),
        };
        let req = RpcRequest::new(id, method, params);
        let encoded = serde_json::to_string(&req)?;
        if self.out_tx.send(encoded).is_err() {
            if let Some(waiting) = self.pending.lock().await.as_mut() {
                waiting.remove(&id);
            }
            return Err(ClientError::Closed);
        }
        let result = rx.await.map_err(|_| ClientError::Interrupted)?;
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

    /// Make a link that lets one device pair (local clients only, as the next two).
    pub async fn remote_pair_start(&self) -> Result<PairStartResponse, ClientError> {
        self.call(methods::REMOTE_PAIR_START, Value::Null).await
    }

    /// The paired devices, and where the daemon listens for them.
    pub async fn remote_devices(&self) -> Result<RemoteDevicesResponse, ClientError> {
        self.call(methods::REMOTE_DEVICES, Value::Null).await
    }

    /// Take the access of a device away. `false`: no device has this id.
    pub async fn remote_revoke(&self, id: String) -> Result<bool, ClientError> {
        let params = serde_json::to_value(RevokeDeviceRequest { id })?;
        let done: RevokeDeviceResponse = self.call(methods::REMOTE_REVOKE, params).await?;
        Ok(done.revoked)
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
        self.change_permission_mode(session_id, mode, false).await
    }

    /// Change the permission mode of a session. With `keep_plan`, a session in Plan mode stays
    /// in it and `mode` is the mode under it. Returns the mode that the session is in now.
    pub async fn change_permission_mode(
        &self,
        session_id: &str,
        mode: &str,
        keep_plan: bool,
    ) -> Result<String, ClientError> {
        let mut params = json!({ "session_id": session_id, "mode": mode });
        if keep_plan {
            params["keep_plan"] = json!(true);
        }
        let val = self
            .raw_call(methods::SESSION_SET_PERMISSION_MODE, params)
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

    /// Each session that opens in or leaves the daemon from now on (any client's), as the
    /// daemon's `zycode/daemon/sessions_changed` notifications tell it.
    pub fn subscribe_sessions_changed(&self) -> broadcast::Receiver<SessionsChangedNotification> {
        self.sessions_changed.subscribe()
    }

    /// Subscribe to a session's event stream (RM-1: returns incremental events or `gap: true` snapshot
    /// plus an async receiver for subsequent live `EventEnvelope` notifications).
    ///
    /// When the reply to a cursor (`last_epoch`, `after_seq`) is not readable, for example because
    /// a newer daemon replays an event that this version cannot read, this attaches once more
    /// without the cursor: the snapshot (`gap: true`) gives the same state another way.
    ///
    /// The channel ends when the connection ends, and also when the caller falls 4,096 events
    /// behind (the connection goes on then). In both cases take the events that are left and
    /// attach again with the last cursor. A second `attach` of the session on this connection
    /// ends the channel too, and the new one takes its place.
    pub async fn attach(
        &self,
        req: AttachRequest,
    ) -> Result<(AttachResponse, mpsc::Receiver<EventEnvelope>), ClientError> {
        let full = AttachRequest {
            session_id: req.session_id.clone(),
            last_epoch: None,
            after_seq: None,
        };
        let has_cursor = req != full;
        match self.attach_once(req).await {
            Err(ClientError::Json(_)) if has_cursor => self.attach_once(full).await,
            reply => reply,
        }
    }

    async fn attach_once(
        &self,
        req: AttachRequest,
    ) -> Result<(AttachResponse, mpsc::Receiver<EventEnvelope>), ClientError> {
        let (tx, rx) = mpsc::channel(EVENT_QUEUE);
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

    /// Tell the daemon what this connection can do. Call it before `attach`: a session that
    /// was attached before does not count the connection. Returns `false` when the daemon is
    /// older than protocol 0.2.1 and does not know the method.
    pub async fn declare_capabilities(
        &self,
        req: ClientCapabilitiesRequest,
    ) -> Result<bool, ClientError> {
        match self
            .raw_call(methods::DAEMON_CAPABILITIES, serde_json::to_value(req)?)
            .await
        {
            Ok(_) => Ok(true),
            Err(ClientError::Rpc(err))
                if err.code == zycode_protocol::error_codes::METHOD_NOT_FOUND =>
            {
                Ok(false)
            }
            Err(err) => Err(err),
        }
    }

    /// The open form questions of a session, oldest first.
    pub async fn list_questions(
        &self,
        session_id: &str,
    ) -> Result<Vec<PendingQuestion>, ClientError> {
        let resp: QuestionListResponse = self
            .call(methods::QUESTION_LIST, json!({ "session_id": session_id }))
            .await?;
        Ok(resp.questions)
    }

    /// Answer a form question with an ACP result.
    pub async fn respond_question(
        &self,
        req: QuestionRespondRequest,
    ) -> Result<QuestionRespondResponse, ClientError> {
        self.call(methods::QUESTION_RESPOND, serde_json::to_value(req)?)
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

    /// Open the page of a tool call of an MCP server (ACP `X17`). An engine without such pages
    /// gives a `METHOD_NOT_FOUND` RPC error.
    pub async fn open_mcp_app(
        &self,
        req: zycode_protocol::McpAppOpenRequest,
    ) -> Result<zycode_protocol::McpAppOpenResponse, ClientError> {
        self.call(methods::SESSION_MCP_APP_OPEN, serde_json::to_value(req)?)
            .await
    }

    /// Close a page of [`Self::open_mcp_app`]. `false`: it was not open.
    pub async fn close_mcp_app(&self, session_id: &str, app_id: &str) -> Result<bool, ClientError> {
        let answer = self
            .raw_call(
                methods::SESSION_MCP_APP_CLOSE,
                serde_json::to_value(zycode_protocol::McpAppCloseRequest {
                    session_id: session_id.to_owned(),
                    app_id: app_id.to_owned(),
                })?,
            )
            .await?;
        Ok(answer.get("closed").and_then(Value::as_bool) == Some(true))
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

/// A connection to another computer that ends without a word (Phase 4 step C3). The daemon here is
/// a script on an in-memory stream, and the clock is the test's own.
#[cfg(test)]
mod silence_tests {
    use super::*;

    /// What the daemon does after the handshake.
    #[derive(Clone, Copy, PartialEq)]
    enum Then {
        /// It reads, and it says nothing: as a network that is gone.
        Silent,
        /// It answers each call.
        Answers,
        /// It answers no call, and it sends a part of a line every 14 seconds.
        SendsParts,
    }

    /// The methods that the daemon got after the handshake, each with its time.
    type Got = Arc<std::sync::Mutex<Vec<(String, Instant)>>>;

    async fn connect(scope: Scope<'_>, then: Then) -> (ZycodeClient, Got) {
        let (ours, theirs) = tokio::io::duplex(1 << 16);
        let got = Got::default();
        let calls = Arc::clone(&got);
        tokio::spawn(async move {
            let (read, mut write) = tokio::io::split(theirs);
            let mut lines = BufReader::new(read).lines();
            loop {
                let line = tokio::select! {
                    line = lines.next_line() => line,
                    () = tokio::time::sleep(Duration::from_secs(14)), if then == Then::SendsParts => {
                        write.write_all(b" ").await.expect("send a part");
                        continue;
                    }
                };
                let Ok(Some(line)) = line else { return };
                let request: Value = serde_json::from_str(&line).unwrap();
                let method = request["method"].as_str().unwrap().to_owned();
                let result = if method == methods::DAEMON_HANDSHAKE {
                    json!({
                        "daemon_epoch": "e1", "daemon_version": "1", "engine_default": "mock",
                        "protocol_version": PROTOCOL_VERSION, "compatible": true,
                    })
                } else {
                    calls.lock().unwrap().push((method, Instant::now()));
                    if then != Then::Answers {
                        continue;
                    }
                    json!({})
                };
                let answer = json!({"jsonrpc": "2.0", "id": request["id"], "result": result});
                write
                    .write_all(format!("{answer}\n").as_bytes())
                    .await
                    .expect("answer");
            }
        });
        let client = ZycodeClient::from_stream(ours, scope, "test", true).await;
        (client.expect("connect"), got)
    }

    fn methods_of(got: &Got) -> Vec<String> {
        let got = got.lock().unwrap();
        got.iter().map(|(method, _)| method.clone()).collect()
    }

    #[tokio::test(start_paused = true)]
    async fn a_daemon_that_goes_silent_ends_the_connection_after_25_seconds() {
        let (client, got) = connect(Scope::Remote, Then::Silent).await;
        let start = Instant::now();
        let error = client.raw_call("zycode/session/prompt", json!({})).await;
        let error = error.expect_err("the daemon did not answer");
        assert!(matches!(error, ClientError::Interrupted), "{error}");
        assert_eq!(start.elapsed().as_secs(), 25);
        // The question went out after 15 seconds, once.
        assert_eq!(
            methods_of(&got),
            ["zycode/session/prompt", methods::DAEMON_STATUS]
        );
        let asked = got.lock().unwrap()[1].1;
        assert_eq!((asked - start).as_secs(), 15);
        // Everything that waited on the connection knows it.
        assert!(client.is_closed().await);
        let error = client.status().await.expect_err("no connection");
        assert!(matches!(error, ClientError::Closed), "{error}");
        assert!(client.event_sinks.lock().await.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_quiet_daemon_that_answers_keeps_its_connection() {
        let (client, got) = connect(Scope::Remote, Then::Answers).await;
        tokio::time::sleep(Duration::from_secs(3601)).await;
        assert!(!client.is_closed().await, "an hour of quiet is no loss");
        let asked = methods_of(&got);
        assert!(asked.iter().all(|m| m == methods::DAEMON_STATUS));
        assert_eq!(asked.len(), 240, "one question each 15 seconds");
    }

    #[tokio::test(start_paused = true)]
    async fn a_part_of_a_line_is_a_sign_of_life() {
        let (client, got) = connect(Scope::Remote, Then::SendsParts).await;
        tokio::time::sleep(Duration::from_secs(600)).await;
        assert!(!client.is_closed().await, "a slow line is no loss");
        assert_eq!(methods_of(&got), Vec::<String>::new());
    }

    /// A daemon on this computer closes its socket when it ends, so nobody has to ask.
    #[tokio::test(start_paused = true)]
    async fn a_local_connection_can_be_quiet() {
        let (client, got) = connect(Scope::Local { token: "t" }, Then::Silent).await;
        tokio::time::sleep(Duration::from_secs(3600)).await;
        assert!(!client.is_closed().await, "a local connection has no limit");
        assert_eq!(methods_of(&got), Vec::<String>::new());
    }
}

/// A client that is older than its daemon (Phase 4 step A6, design
/// `docs/specs/2026-12-22-phase4-remote-protocol-design.md` §8). The daemon here is a script on
/// an in-memory stream: a real one cannot send an event that this version does not know.
#[cfg(test)]
mod newer_daemon_tests {
    use std::time::Duration;

    use super::*;
    use crate::ClientSessionProjection;

    const WAIT: Duration = Duration::from_secs(5);

    /// The parameters of each `attach` call that the daemon got.
    type Attaches = Arc<Mutex<Vec<Value>>>;

    fn envelope(seq: u64, event: Value) -> Value {
        json!({
            "session_id": "s1",
            "daemon_epoch": "e1",
            "seq": seq,
            "timestamp_ms": 1,
            "event": event,
        })
    }

    fn text(seq: u64, delta: &str) -> Value {
        envelope(seq, json!({"type": "text_delta", "delta": delta}))
    }

    /// A full reply: the snapshot of a session at `seq`, with `text` in flight.
    fn full(seq: u64, text: &str) -> Value {
        json!({
            "gap": true,
            "current_epoch": "e1",
            "snapshot_seq": seq,
            "snapshot": {
                "snapshot_seq": seq,
                "daemon_epoch": "e1",
                "committed_messages": [],
                "in_flight_assistant": {"text": text, "thinking": ""},
                "running_tools": [],
                "pending_approvals": [],
                "pending_steers": [],
                "session_meta": serde_json::to_value(SessionMeta::default()).unwrap(),
            },
        })
    }

    /// A reply to an `attach` with a cursor.
    fn replay(events: &[Value]) -> Value {
        json!({"gap": false, "current_epoch": "e1", "events": events})
    }

    /// Connect to a daemon that answers the n-th `attach` with `replies[n]`, and then sends the
    /// live events of that reply.
    async fn connect(replies: Vec<(Value, Vec<Value>)>) -> (ZycodeClient, Attaches) {
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let attaches = Attaches::default();
        let seen = Arc::clone(&attaches);
        tokio::spawn(async move {
            let (read, mut write) = tokio::io::split(theirs);
            let mut lines = BufReader::new(read).lines();
            let mut replies = replies.into_iter();
            while let Ok(Some(line)) = lines.next_line().await {
                let request: Value = serde_json::from_str(&line).unwrap();
                let (result, live) = match request["method"].as_str() {
                    Some(methods::DAEMON_HANDSHAKE) => (
                        json!({
                            "daemon_epoch": "e1",
                            "daemon_version": "99.0.0",
                            "protocol_version": PROTOCOL_VERSION,
                            "compatible": true,
                            "engine_default": "mock",
                        }),
                        Vec::new(),
                    ),
                    Some(methods::DAEMON_ATTACH) => {
                        seen.lock().await.push(request["params"].clone());
                        replies.next().expect("no more than the scripted attaches")
                    }
                    other => panic!("unexpected method {other:?}"),
                };
                let mut out =
                    json!({"jsonrpc": "2.0", "id": request["id"], "result": result}).to_string();
                for event in live {
                    out += "\n";
                    out += &json!({
                        "jsonrpc": "2.0",
                        "method": methods::DAEMON_EVENT,
                        "params": event,
                    })
                    .to_string();
                }
                out += "\n";
                if write.write_all(out.as_bytes()).await.is_err() {
                    break;
                }
            }
        });
        let client =
            ZycodeClient::from_stream(ours, Scope::Local { token: "token" }, "old-client", true)
                .await
                .expect("connect");
        (client, attaches)
    }

    fn cursor(after_seq: u64) -> AttachRequest {
        AttachRequest {
            session_id: "s1".to_owned(),
            last_epoch: Some("e1".to_owned()),
            after_seq: Some(after_seq),
        }
    }

    fn no_cursor() -> AttachRequest {
        AttachRequest {
            session_id: "s1".to_owned(),
            last_epoch: None,
            after_seq: None,
        }
    }

    fn in_flight(projection: &ClientSessionProjection) -> (u64, String) {
        let text = projection.in_flight_assistant.as_ref().map(|a| &a.text);
        (projection.last_seq, text.cloned().unwrap_or_default())
    }

    #[tokio::test]
    async fn an_unknown_live_event_makes_no_gap() {
        let unknown = envelope(3, json!({"type": "from_the_future", "x": 1}));
        let live = vec![text(2, "b"), unknown, text(4, "c")];
        let (client, _attaches) = connect(vec![(full(1, "a"), live)]).await;
        let (reply, mut events) = client.attach(no_cursor()).await.expect("attach");
        let mut projection = ClientSessionProjection::empty();
        projection.apply_attach(&reply).expect("the snapshot");
        while projection.last_seq < 4 {
            let event = tokio::time::timeout(WAIT, events.recv())
                .await
                .expect("an event in time")
                .expect("an open channel");
            projection.apply_event(&event).expect("no gap");
        }
        assert_eq!(in_flight(&projection), (4, "abc".to_owned()));
    }

    /// The reply holds an event that this version knows by name but cannot read. The snapshot
    /// is another way to the same state, so the client takes it.
    #[tokio::test]
    async fn an_unreadable_replay_becomes_a_full_attach() {
        let changed = envelope(2, json!({"type": "message_committed", "message": {"v": 2}}));
        let (client, attaches) = connect(vec![
            (replay(&[changed, text(3, "x")]), Vec::new()),
            (full(3, "ab"), vec![text(4, "c")]),
        ])
        .await;
        let (reply, mut events) = client.attach(cursor(1)).await.expect("attach");
        assert!(reply.gap, "the client replaces its state");
        assert_eq!(
            *attaches.lock().await,
            [
                json!({"session_id": "s1", "last_epoch": "e1", "after_seq": 1}),
                json!({"session_id": "s1"}),
            ]
        );
        let mut projection = ClientSessionProjection::empty();
        projection.apply_attach(&reply).expect("the snapshot");
        let event = tokio::time::timeout(WAIT, events.recv())
            .await
            .expect("the events of the second attach arrive")
            .expect("an open channel");
        projection.apply_event(&event).expect("no gap");
        assert_eq!(in_flight(&projection), (4, "abc".to_owned()));
    }

    /// When the full reply is unreadable too, the caller gets the error: no endless retry.
    #[tokio::test]
    async fn an_unreadable_full_reply_is_an_error() {
        let unreadable = json!({"gap": "?"});
        for (request, calls) in [(no_cursor(), 1), (cursor(1), 2)] {
            let script = vec![(unreadable.clone(), Vec::new()); calls];
            let (client, attaches) = connect(script).await;
            let error = client.attach(request).await.map(|(reply, _)| reply);
            assert!(matches!(error, Err(ClientError::Json(_))), "got {error:?}");
            assert_eq!(attaches.lock().await.len(), calls);
        }
    }
}

/// The end of a connection. The daemon here is the other end of an in-memory stream.
#[cfg(test)]
mod closed_connection_tests {
    use std::time::Duration;

    use super::*;

    #[tokio::test]
    async fn a_call_on_a_closed_connection_is_an_error() {
        let (ours, theirs) = tokio::io::duplex(1 << 16);
        tokio::spawn(async move {
            let mut stream = BufReader::new(theirs);
            let mut line = String::new();
            stream.read_line(&mut line).await.unwrap();
            let id = serde_json::from_str::<Value>(&line).unwrap()["id"].clone();
            let result = json!({
                "daemon_epoch": "e1",
                "daemon_version": "1.0.0",
                "protocol_version": PROTOCOL_VERSION,
                "compatible": true,
                "engine_default": "mock",
            });
            let answer = json!({"jsonrpc": "2.0", "id": id, "result": result});
            let answer = format!("{answer}\n");
            stream.write_all(answer.as_bytes()).await.unwrap();
            // The daemon goes away here.
        });
        let client = ZycodeClient::from_stream(ours, Scope::Local { token: "token" }, "test", true)
            .await
            .expect("connect");
        // The first call can wait already when the connection ends. The others start after it.
        for call in 1..=3 {
            let answer = tokio::time::timeout(Duration::from_secs(5), client.status()).await;
            let answer = answer.unwrap_or_else(|_| panic!("call {call} waits without an end"));
            assert!(answer.is_err(), "call {call}: {answer:?}");
        }
    }
}
