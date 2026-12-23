//! A session in the local `zycode-daemon` (`zypi attach`, roadmap §5.2 Phase 4):
//! [`DaemonClientBackend`] sends the pager's requests to the daemon through `zycode-client`, and
//! a pump task per session turns the daemon's events into the ACP messages that the pager takes
//! (`AcpClientMessage`), so the event loop handles this backend as the others.
//!
//! The daemon runs the agent. When `zypi` quits, the pump detaches and the session goes on in
//! the daemon; `zypi attach <id>` attaches to it again.
//!
//! # Events
//!
//! The daemon gives each event of a session a number (`seq`) and an epoch (one per daemon
//! process). The pump checks that the numbers follow each other with no hole. When a number is
//! missing (the daemon dropped events for a slow client), the epoch changed, the connection
//! closed, or `zycode-client` ended the event channel (the pump was 4,096 events behind), the
//! pump attaches again with the last number that it has. The daemon then sends the
//! missing events, or a snapshot of the session when it no longer has them. The pump rebuilds
//! the pager's view from a snapshot as the in-process backend does: [`RESYNC_BEGIN`], the
//! snapshot's history and session data, the steer queue, then [`RESYNC_END`].
//!
//! When the connection closes, the pump connects again (`discover_or_spawn`, so a daemon that
//! stopped starts again) and loads the session again if the new daemon does not have it open.
//! It tries for [`RECONNECT_WINDOW`], then tells the user in the chat and stops.
//!
//! # Turns
//!
//! The daemon answers `session/prompt` when the turn ends, but the answer and the turn's last
//! events come on different paths, so the answer can come first. [`DaemonClientBackend::prompt`]
//! waits until the pump has given the pager the turn's `TurnFinished` and the pager has handled
//! every message before it, then answers. A turn that another client started (a foreign turn)
//! shows in the pager as it runs; at its end the pump rebuilds the view from a snapshot, so the
//! pager shows the turn as done.
//!
//! # Questions
//!
//! Each client of a session gets the same question (an approval, or a form question of
//! `ask_user_question`), and the first answer counts. When another client answers, or the daemon
//! no longer has the question after an attach, the pump stops waiting for the pager's answer and
//! sends [`QUESTIONS_WITHDRAWN`]: the pager takes the question away. A quit is no answer: the
//! question stays open in the daemon.
//!
//! # Limits
//!
//! - When a question goes while the user presses a key, the key reaches what stands there next:
//!   the next question, or the prompt.
//! - While a foreign turn runs, the pager does not show it as running.

use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use agent_client_protocol as acp;
use pi_acp_lib::extensions::{btw, context, steer};
use pi_acp_lib::{AcpArgs, AcpClientMessage, AcpClientTx, AcpRequest, AcpResult};
use serde_json::{Value, json};
use tokio::sync::{Semaphore, mpsc, oneshot};
use zycode_client::{ClientError, ZycodeClient};
use zycode_protocol::{
    ApprovalRespondRequest, ApprovalRespondResponse, AttachRequest, AttachResponse, BtwRequest,
    BtwResponse, ClientCapabilitiesRequest, CreateSessionRequest, CreateSessionResponse,
    EventEnvelope, LoadSessionRequest, LoadSessionResponse, PendingApproval, PendingQuestion,
    PersistedSessionSummary, PromptAttachment, QuestionRespondRequest, QuestionRespondResponse,
    SessionEventKind, SessionMeta, SessionStateSnapshot, SteerRequest, SteerResponse, error_codes,
};

use super::daemon_map::{self, Out, Translator};
use super::in_process::{ELICITATION_EXT, IN_FLIGHT, RESYNC_BEGIN, RESYNC_END};
use super::{BackendKind, DeleteSessionRequest, PermissionModeChanged, SessionBackend};
use crate::acp::spawn::program_next_to_exe;

/// `{sessionId, toolCallIds?}`: the pump no longer waits for the answer to some of the session's
/// questions (another client answered, or the question is gone). The pager drops each permission
/// question whose answer nobody waits for, and the form questions of the tool calls
/// `toolCallIds`. It stays in this process, as [`RESYNC_BEGIN`] does.
pub const QUESTIONS_WITHDRAWN: &str = "zypi/session/questions_withdrawn";

/// How long a pump tries to reach the daemon again after the connection closed.
pub const RECONNECT_WINDOW: Duration = Duration::from_secs(60);

/// How long [`DaemonClientBackend::prompt`] waits for the end of its turn after the daemon
/// answered. The wait ends sooner in all but a broken case: the pump gives the end of the turn
/// from the event, or from a snapshot after a reconnect.
const TURN_END_WAIT: Duration = Duration::from_secs(10);

/// The calls of `zycode-client` that the backend makes. [`IpcDaemon`] is the real one; the tests
/// give their own to make holes in the event numbers and closed connections at will.
#[async_trait::async_trait]
pub trait DaemonApi: Send + Sync {
    /// A number that changes each time the connection is made again.
    fn generation(&self) -> u64;
    /// Connect again, unless the connection changed since `generation`.
    async fn reconnect(&self, generation: u64) -> Result<(), ClientError>;

    async fn create_session(
        &self,
        req: CreateSessionRequest,
    ) -> Result<CreateSessionResponse, ClientError>;
    async fn load_session(
        &self,
        req: LoadSessionRequest,
    ) -> Result<LoadSessionResponse, ClientError>;
    async fn live_sessions(&self) -> Result<Vec<SessionMeta>, ClientError>;
    async fn history(
        &self,
        cwd: Option<String>,
    ) -> Result<Vec<PersistedSessionSummary>, ClientError>;
    async fn delete_session(&self, session_id: &str) -> Result<bool, ClientError>;
    async fn prompt(
        &self,
        session_id: &str,
        text: &str,
        attachments: Vec<PromptAttachment>,
    ) -> Result<String, ClientError>;
    async fn cancel(&self, session_id: &str) -> Result<(), ClientError>;
    async fn steer(&self, req: SteerRequest) -> Result<SteerResponse, ClientError>;
    async fn btw(&self, req: BtwRequest) -> Result<BtwResponse, ClientError>;
    async fn cancel_btw(
        &self,
        session_id: &str,
        btw_id: Option<String>,
    ) -> Result<bool, ClientError>;
    async fn set_permission_mode(
        &self,
        session_id: &str,
        mode: &str,
    ) -> Result<String, ClientError>;
    /// Change the permission mode and stay in Plan mode, if the session is in it.
    async fn set_base_permission_mode(
        &self,
        session_id: &str,
        mode: &str,
    ) -> Result<String, ClientError>;
    async fn set_model(&self, session_id: &str, model: &str) -> Result<String, ClientError>;
    async fn set_thinking_level(
        &self,
        session_id: &str,
        level: &str,
    ) -> Result<String, ClientError>;
    async fn session_context(
        &self,
        session_id: &str,
        count: Option<String>,
    ) -> Result<Value, ClientError>;
    async fn attach(
        &self,
        req: AttachRequest,
    ) -> Result<(AttachResponse, mpsc::Receiver<EventEnvelope>), ClientError>;
    async fn detach(&self, session_id: &str) -> Result<(), ClientError>;
    async fn respond_approval(
        &self,
        req: ApprovalRespondRequest,
    ) -> Result<ApprovalRespondResponse, ClientError>;
    /// Tell the daemon that this connection shows form questions (`ask_user_question`).
    /// `false`: the daemon is too old for questions.
    async fn declare_questions(&self) -> Result<bool, ClientError> {
        Ok(false)
    }
    /// The open form questions of a session.
    async fn list_questions(&self, _session_id: &str) -> Result<Vec<PendingQuestion>, ClientError> {
        Ok(Vec::new())
    }
    /// Answer a form question with its ACP result.
    async fn respond_question(
        &self,
        req: QuestionRespondRequest,
    ) -> Result<QuestionRespondResponse, ClientError> {
        Ok(QuestionRespondResponse {
            claimed: false,
            request_id: req.request_id,
        })
    }
}

/// Makes a new connection to the daemon.
pub type ConnectFn = Arc<
    dyn Fn() -> Pin<Box<dyn Future<Output = Result<ZycodeClient, ClientError>> + Send>>
        + Send
        + Sync,
>;

/// The daemon over its local IPC (a Unix socket, a named pipe on Windows).
pub struct IpcDaemon {
    client: RwLock<Arc<ZycodeClient>>,
    generation: AtomicU64,
    connect: ConnectFn,
    reconnecting: tokio::sync::Mutex<()>,
}

impl IpcDaemon {
    /// Connect with `connect`; the same function makes the later connections.
    pub async fn connect(connect: ConnectFn) -> Result<Self, ClientError> {
        let client = connect().await?;
        Ok(Self {
            client: RwLock::new(Arc::new(client)),
            generation: AtomicU64::new(0),
            connect,
            reconnecting: tokio::sync::Mutex::new(()),
        })
    }

    fn client(&self) -> Arc<ZycodeClient> {
        self.client
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

#[async_trait::async_trait]
impl DaemonApi for IpcDaemon {
    fn generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    async fn reconnect(&self, generation: u64) -> Result<(), ClientError> {
        let _one_at_a_time = self.reconnecting.lock().await;
        if self.generation() != generation {
            return Ok(());
        }
        let client = (self.connect)().await?;
        *self
            .client
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Arc::new(client);
        self.generation.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    async fn create_session(
        &self,
        req: CreateSessionRequest,
    ) -> Result<CreateSessionResponse, ClientError> {
        self.client().create_session(req).await
    }

    async fn load_session(
        &self,
        req: LoadSessionRequest,
    ) -> Result<LoadSessionResponse, ClientError> {
        self.client().load_session(req).await
    }

    async fn live_sessions(&self) -> Result<Vec<SessionMeta>, ClientError> {
        self.client().list_sessions().await
    }

    async fn history(
        &self,
        cwd: Option<String>,
    ) -> Result<Vec<PersistedSessionSummary>, ClientError> {
        self.client().list_session_history(cwd, None).await
    }

    async fn delete_session(&self, session_id: &str) -> Result<bool, ClientError> {
        self.client().delete_session(session_id).await
    }

    async fn prompt(
        &self,
        session_id: &str,
        text: &str,
        attachments: Vec<PromptAttachment>,
    ) -> Result<String, ClientError> {
        self.client()
            .prompt_with_attachments(session_id, text, attachments)
            .await
    }

    async fn cancel(&self, session_id: &str) -> Result<(), ClientError> {
        self.client().cancel(session_id).await
    }

    async fn steer(&self, req: SteerRequest) -> Result<SteerResponse, ClientError> {
        self.client().steer(req).await
    }

    async fn btw(&self, req: BtwRequest) -> Result<BtwResponse, ClientError> {
        self.client().ask_btw(req).await
    }

    async fn cancel_btw(
        &self,
        session_id: &str,
        btw_id: Option<String>,
    ) -> Result<bool, ClientError> {
        self.client().cancel_btw(session_id, btw_id).await
    }

    async fn set_permission_mode(
        &self,
        session_id: &str,
        mode: &str,
    ) -> Result<String, ClientError> {
        self.client().set_permission_mode(session_id, mode).await
    }

    async fn set_base_permission_mode(
        &self,
        session_id: &str,
        mode: &str,
    ) -> Result<String, ClientError> {
        self.client()
            .change_permission_mode(session_id, mode, true)
            .await
    }

    async fn set_model(&self, session_id: &str, model: &str) -> Result<String, ClientError> {
        self.client().set_model(session_id, model).await
    }

    async fn set_thinking_level(
        &self,
        session_id: &str,
        level: &str,
    ) -> Result<String, ClientError> {
        self.client().set_thinking_level(session_id, level).await
    }

    async fn session_context(
        &self,
        session_id: &str,
        count: Option<String>,
    ) -> Result<Value, ClientError> {
        self.client().session_context(session_id, count).await
    }

    async fn attach(
        &self,
        req: AttachRequest,
    ) -> Result<(AttachResponse, mpsc::Receiver<EventEnvelope>), ClientError> {
        self.client().attach(req).await
    }

    async fn detach(&self, session_id: &str) -> Result<(), ClientError> {
        self.client().detach(session_id).await
    }

    async fn respond_approval(
        &self,
        req: ApprovalRespondRequest,
    ) -> Result<ApprovalRespondResponse, ClientError> {
        self.client().respond_approval(req).await
    }

    async fn declare_questions(&self) -> Result<bool, ClientError> {
        self.client()
            .declare_capabilities(ClientCapabilitiesRequest { questions: true })
            .await
    }

    async fn list_questions(&self, session_id: &str) -> Result<Vec<PendingQuestion>, ClientError> {
        self.client().list_questions(session_id).await
    }

    async fn respond_question(
        &self,
        req: QuestionRespondRequest,
    ) -> Result<QuestionRespondResponse, ClientError> {
        self.client().respond_question(req).await
    }
}

/// The way to the pager's event loop, shared by the pumps. At most [`IN_FLIGHT`] messages wait
/// for the event loop.
#[derive(Clone)]
struct Sink {
    out: AcpClientTx,
    in_flight: Arc<Semaphore>,
}

impl Sink {
    fn new(out: AcpClientTx) -> Self {
        Self {
            out,
            in_flight: Arc::new(Semaphore::new(IN_FLIGHT)),
        }
    }

    async fn send<T>(&self, notification: T)
    where
        T: AcpRequest<Response = ()>,
        AcpClientMessage: From<AcpArgs<T>>,
    {
        let Ok(permit) = self.in_flight.clone().acquire_owned().await else {
            return;
        };
        let (handled, handled_rx) = oneshot::channel();
        let message = AcpClientMessage::from(AcpArgs {
            request: notification,
            response_tx: handled,
        });
        if self.out.send(message).is_err() {
            return;
        }
        tokio::spawn(async move {
            let _ = handled_rx.await;
            drop(permit);
        });
    }

    async fn update(&self, session_id: &str, update: acp::SessionUpdate) {
        self.send(acp::SessionNotification::new(
            acp::SessionId::new(session_id),
            update,
        ))
        .await;
    }

    async fn ext(&self, method: &str, params: &Value) {
        self.send(ext_notification(method, params)).await;
    }

    /// Wait until the event loop has handled every message sent so far. The semaphore is fair,
    /// so the wait for all its permits ends after the messages that hold them now.
    async fn settled(&self) {
        let all = u32::try_from(IN_FLIGHT).unwrap_or(u32::MAX);
        let _permits = self.in_flight.acquire_many(all).await;
    }

    /// Ask the pager a form question (the extension request [`ELICITATION_EXT`], as the
    /// in-process backend sends it); the ACP result comes on the returned channel.
    fn elicit(&self, params: &Value) -> oneshot::Receiver<AcpResult<acp::ExtResponse>> {
        let (answer, answered) = oneshot::channel();
        let raw = serde_json::value::to_raw_value(params)
            .unwrap_or_else(|_| serde_json::value::to_raw_value(&Value::Null).expect("null"));
        let _ = self.out.send(AcpClientMessage::from(AcpArgs {
            request: acp::ExtRequest::new(ELICITATION_EXT, Arc::from(raw)),
            response_tx: answer,
        }));
        answered
    }

    /// Ask the pager a permission question; the answer comes on the returned channel.
    fn ask(
        &self,
        request: acp::RequestPermissionRequest,
    ) -> oneshot::Receiver<AcpResult<acp::RequestPermissionResponse>> {
        let (answer, answered) = oneshot::channel();
        let _ = self.out.send(AcpClientMessage::from(AcpArgs {
            request,
            response_tx: answer,
        }));
        answered
    }
}

/// How a turn of the pager's own prompt ended.
#[derive(Debug, Clone)]
struct TurnEnd {
    stop_reason: String,
    usage: Option<acp::Usage>,
}

enum Command {
    /// The pager starts a prompt: the next `TurnFinished` is its end.
    Own {
        id: u64,
        done: oneshot::Sender<TurnEnd>,
    },
    /// The daemon refused the prompt: no turn will end for it.
    Abandon(u64),
    /// Stop the pump and detach from the session.
    Detach(oneshot::Sender<()>),
}

/// How the pump's first attach goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Start {
    /// A new session: the pager does not know it yet, so the pump sends no update for it.
    New,
    /// A loaded session: the pager is in its load window and takes the history as replay.
    Load,
}

/// What the first attach found.
struct Opened {
    meta: SessionMeta,
}

struct SessionEntry {
    commands: mpsc::UnboundedSender<Command>,
}

/// The pager's backend for sessions in the local `zycode-daemon`.
pub struct DaemonClientBackend {
    api: Arc<dyn DaemonApi>,
    sink: Sink,
    sessions: Arc<Mutex<HashMap<String, SessionEntry>>>,
    metas: Arc<Mutex<HashMap<String, SessionMeta>>>,
    next_prompt: AtomicU64,
    /// The engine of a new session (`rust`, `python`); none: the daemon's default.
    engine: Option<String>,
}

impl DaemonClientBackend {
    /// The backend over `api`; the pumps send the daemon's events to `out` (the pager's
    /// `AcpClientRx`).
    pub fn new(api: Arc<dyn DaemonApi>, out: AcpClientTx) -> Self {
        Self {
            api,
            sink: Sink::new(out),
            sessions: Arc::new(Mutex::new(HashMap::new())),
            metas: Arc::new(Mutex::new(HashMap::new())),
            next_prompt: AtomicU64::new(1),
            engine: None,
        }
    }

    /// Start new sessions on `engine` (`rust`, `python`); none: the daemon's default engine.
    #[must_use]
    pub fn with_engine(mut self, engine: Option<String>) -> Self {
        self.engine = engine;
        self
    }

    /// Detach from every open session. The sessions go on in the daemon.
    pub async fn detach_all(&self) {
        let entries: Vec<SessionEntry> = self
            .sessions
            .lock()
            .unwrap()
            .drain()
            .map(|(_, entry)| entry)
            .collect();
        for entry in entries {
            let (done, done_rx) = oneshot::channel();
            if entry.commands.send(Command::Detach(done)).is_ok() {
                let _ = done_rx.await;
            }
        }
    }

    /// The thread that `AgentProcessGuard` joins for this backend: on `cancel` it detaches from
    /// the open sessions (for at most a few seconds). It needs the current tokio runtime.
    pub fn stop_thread(
        self: &Arc<Self>,
        cancel: tokio_util::sync::CancellationToken,
    ) -> std::io::Result<std::thread::JoinHandle<anyhow::Result<()>>> {
        let backend = self.clone();
        let runtime = tokio::runtime::Handle::current();
        std::thread::Builder::new()
            .name("zycode-daemon-attach".into())
            .spawn(move || {
                runtime.block_on(async move {
                    cancel.cancelled().await;
                    let _ =
                        tokio::time::timeout(Duration::from_secs(3), backend.detach_all()).await;
                    Ok(())
                })
            })
    }

    fn commands(&self, session_id: &str) -> AcpResult<mpsc::UnboundedSender<Command>> {
        self.sessions
            .lock()
            .unwrap()
            .get(session_id)
            .map(|entry| entry.commands.clone())
            .ok_or_else(|| {
                pi_acp_lib::acp_internal_error(format!(
                    "zypi is not attached to session {session_id}"
                ))
            })
    }

    fn meta(&self, session_id: &str) -> Option<SessionMeta> {
        self.metas.lock().unwrap().get(session_id).cloned()
    }

    /// Start the pump of a session and wait for its first attach.
    async fn open(&self, session_id: &str, cwd: &str, start: Start) -> AcpResult<SessionMeta> {
        let old = self.sessions.lock().unwrap().remove(session_id);
        if let Some(old) = old {
            let (done, done_rx) = oneshot::channel();
            if old.commands.send(Command::Detach(done)).is_ok() {
                let _ = done_rx.await;
            }
        }
        let (commands, commands_rx) = mpsc::unbounded_channel();
        let (opened, opened_rx) = oneshot::channel();
        let pump = Pump {
            session_id: session_id.to_owned(),
            cwd: cwd.to_owned(),
            api: self.api.clone(),
            sink: self.sink.clone(),
            metas: self.metas.clone(),
            translator: Translator::new(session_id),
            epoch: None,
            last_seq: 0,
            asked: HashMap::new(),
            asked_forms: HashMap::new(),
            own: VecDeque::new(),
            advertised: false,
            commands: commands_rx,
            events: None,
        };
        tokio::spawn(pump.run(start, opened));
        let opened = opened_rx
            .await
            .map_err(|_| pi_acp_lib::acp_internal_error("the session pump stopped"))?
            .map_err(client_error)?;
        self.sessions
            .lock()
            .unwrap()
            .insert(session_id.to_owned(), SessionEntry { commands });
        Ok(opened.meta)
    }
}

/// The permission mode that the pager's session flags ask for.
fn permission_mode(meta: Option<&acp::Meta>) -> Option<String> {
    let meta = meta?;
    let flag = |key: &str| meta.get(key).and_then(Value::as_bool).unwrap_or(false);
    Some(if flag("yoloMode") {
        "always-approve".to_owned()
    } else if flag("autoMode") {
        "auto".to_owned()
    } else {
        "ask".to_owned()
    })
}

/// The answer of a new or loaded session: its modes, config options and data.
fn session_answer(session_id: Option<&str>, meta: &SessionMeta) -> Value {
    let mut answer = json!({
        "modes": daemon_map::modes(meta),
        "configOptions": daemon_map::config_options(meta),
        "_meta": {"pi/cwd": meta.cwd},
    });
    if let Some(model) = meta.model.as_deref().filter(|m| !m.is_empty()) {
        answer["_meta"]["pi/currentModelId"] = json!(model);
    }
    if let Some(id) = session_id {
        answer["sessionId"] = json!(id);
    }
    answer
}

/// The text of a prompt and its images.
fn prompt_parts(blocks: &[acp::ContentBlock]) -> (String, Vec<PromptAttachment>) {
    let mut text = String::new();
    let mut attachments = Vec::new();
    let mut push = |part: &str| {
        if !text.is_empty() && !part.is_empty() {
            text.push('\n');
        }
        text.push_str(part);
    };
    for block in blocks {
        match block {
            acp::ContentBlock::Text(t) => push(&t.text),
            acp::ContentBlock::Image(image) => attachments.push(PromptAttachment {
                kind: "image".to_owned(),
                mime_type: image.mime_type.clone(),
                data: image.data.clone(),
                name: None,
            }),
            acp::ContentBlock::ResourceLink(link) => push(&link.uri),
            acp::ContentBlock::Resource(resource) => {
                if let acp::EmbeddedResourceResource::TextResourceContents(contents) =
                    &resource.resource
                {
                    push(&contents.text);
                }
            }
            _ => {}
        }
    }
    (text, attachments)
}

fn stop_reason(reason: &str) -> acp::StopReason {
    daemon_map::from_json(json!(reason)).unwrap_or(acp::StopReason::EndTurn)
}

/// A daemon error as the ACP error that the pager shows.
fn client_error(error: ClientError) -> acp::Error {
    match error {
        ClientError::Rpc(rpc) => acp::Error::new(rpc.code, rpc.message),
        other => pi_acp_lib::acp_internal_error(format!("zycode-daemon: {other}")),
    }
}

fn is_not_found(error: &ClientError) -> bool {
    matches!(error, ClientError::Rpc(rpc) if rpc.code == error_codes::SESSION_NOT_FOUND)
}

/// The connection is gone: connecting again may help.
fn is_disconnect(error: &ClientError) -> bool {
    matches!(
        error,
        ClientError::Closed | ClientError::Io(_) | ClientError::NotRunning
    )
}

fn from_value<R: serde::de::DeserializeOwned>(value: Value) -> AcpResult<R> {
    daemon_map::from_json(value).map_err(|e| pi_acp_lib::acp_internal_error(e.to_string()))
}

#[async_trait::async_trait]
impl SessionBackend for DaemonClientBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::DaemonClient
    }

    async fn initialize(
        &self,
        _request: acp::InitializeRequest,
    ) -> AcpResult<acp::InitializeResponse> {
        from_value(json!({
            "protocolVersion": 1,
            "agentCapabilities": {
                "loadSession": true,
                "promptCapabilities": {"image": true, "audio": false, "embeddedContext": false},
                "sessionCapabilities": {"list": {}},
            },
            "authMethods": [],
            "agentInfo": {"name": "zycode-daemon", "version": env!("CARGO_PKG_VERSION")},
            "_meta": {
                steer::CAPABILITIES_META_KEY: {
                    "steer": true, "btw": true, "contextBreakdown": true,
                },
            },
        }))
    }

    async fn authenticate(
        &self,
        _request: acp::AuthenticateRequest,
    ) -> AcpResult<acp::AuthenticateResponse> {
        from_value(json!({}))
    }

    async fn new_session(
        &self,
        request: acp::NewSessionRequest,
    ) -> AcpResult<acp::NewSessionResponse> {
        let meta = request.meta.as_ref();
        let cwd = request.cwd.to_string_lossy().into_owned();
        let created = self
            .api
            .create_session(CreateSessionRequest {
                cwd: cwd.clone(),
                session_id: meta
                    .and_then(|m| m.get("sessionId"))
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                engine: self.engine.clone(),
                permission_mode: permission_mode(meta),
                workspace_root: None,
                worktree_path: None,
            })
            .await
            .map_err(client_error)?;
        let id = created.session_id;
        if let Some(model) = meta.and_then(|m| m.get("modelId")).and_then(Value::as_str)
            && let Err(error) = self.api.set_model(&id, model).await
        {
            tracing::warn!(session_id = %id, %error, "the daemon did not take the model");
        }
        let opened = self.open(&id, &cwd, Start::New).await?;
        from_value(session_answer(Some(&id), &opened))
    }

    async fn load_session(
        &self,
        request: acp::LoadSessionRequest,
    ) -> AcpResult<acp::LoadSessionResponse> {
        let id = request.session_id.0.to_string();
        let cwd = request.cwd.to_string_lossy().into_owned();
        let attached = self.sessions.lock().unwrap().contains_key(&id);
        let loaded = self
            .api
            .load_session(LoadSessionRequest {
                session_id: id.clone(),
                cwd: Some(cwd.clone()),
                permission_mode: if attached {
                    None
                } else {
                    permission_mode(request.meta.as_ref())
                },
                engine: None,
            })
            .await
            .map_err(client_error)?;
        let opened = self.open(&id, &loaded.cwd, Start::Load).await?;
        self.sink.settled().await;
        from_value(session_answer(None, &opened))
    }

    async fn list_sessions(
        &self,
        request: acp::ListSessionsRequest,
    ) -> AcpResult<acp::ListSessionsResponse> {
        let cwd = request.cwd.map(|c| c.to_string_lossy().into_owned());
        let live = self.api.live_sessions().await.map_err(client_error)?;
        let history = self.api.history(cwd.clone()).await.map_err(client_error)?;
        let titles: HashMap<&str, &PersistedSessionSummary> =
            history.iter().map(|s| (s.session_id.as_str(), s)).collect();
        let mut seen = HashSet::new();
        let mut sessions = Vec::new();
        for meta in live
            .iter()
            .filter(|m| cwd.as_deref().is_none_or(|c| c == m.cwd))
        {
            seen.insert(meta.session_id.clone());
            let saved = titles.get(meta.session_id.as_str());
            sessions.push(session_info(
                &meta.session_id,
                &meta.cwd,
                saved.map(|s| s.title.as_str()),
                saved.map(|s| s.updated_at_ms),
            ));
        }
        for saved in &history {
            if seen.insert(saved.session_id.clone()) {
                sessions.push(session_info(
                    &saved.session_id,
                    &saved.cwd,
                    Some(&saved.title),
                    Some(saved.updated_at_ms),
                ));
            }
        }
        from_value(json!({"sessions": sessions}))
    }

    async fn delete_session(&self, request: DeleteSessionRequest) -> AcpResult<()> {
        let entry = self.sessions.lock().unwrap().remove(&request.session_id);
        if let Some(entry) = entry {
            let (done, _) = oneshot::channel();
            let _ = entry.commands.send(Command::Detach(done));
        }
        self.api
            .delete_session(&request.session_id)
            .await
            .map_err(client_error)?;
        Ok(())
    }

    async fn prompt(&self, request: acp::PromptRequest) -> AcpResult<acp::PromptResponse> {
        let id = request.session_id.0.to_string();
        let commands = self.commands(&id)?;
        let (text, attachments) = prompt_parts(&request.prompt);
        let prompt_id = self.next_prompt.fetch_add(1, Ordering::SeqCst);
        let (done, done_rx) = oneshot::channel();
        commands
            .send(Command::Own {
                id: prompt_id,
                done,
            })
            .map_err(|_| pi_acp_lib::acp_internal_error("the session pump stopped"))?;
        let answer = self.api.prompt(&id, &text, attachments).await;
        let answer = match answer {
            Ok(answer) => answer,
            Err(error) => {
                let _ = commands.send(Command::Abandon(prompt_id));
                return Err(client_error(error));
            }
        };
        let end = match tokio::time::timeout(TURN_END_WAIT, done_rx).await {
            Ok(Ok(end)) => end,
            _ => {
                tracing::warn!(session_id = %id, "no end of turn from the daemon's events");
                TurnEnd {
                    stop_reason: answer,
                    usage: None,
                }
            }
        };
        Ok(acp::PromptResponse::new(stop_reason(&end.stop_reason)).usage(end.usage))
    }

    async fn cancel(&self, notification: acp::CancelNotification) -> AcpResult<()> {
        self.api
            .cancel(notification.session_id.0.as_ref())
            .await
            .map_err(client_error)
    }

    async fn set_session_mode(
        &self,
        request: acp::SetSessionModeRequest,
    ) -> AcpResult<acp::SetSessionModeResponse> {
        self.api
            .set_permission_mode(request.session_id.0.as_ref(), request.mode_id.0.as_ref())
            .await
            .map_err(client_error)?;
        Ok(acp::SetSessionModeResponse::new())
    }

    async fn set_session_model(
        &self,
        request: acp::SetSessionModelRequest,
    ) -> AcpResult<acp::SetSessionModelResponse> {
        self.api
            .set_model(request.session_id.0.as_ref(), request.model_id.0.as_ref())
            .await
            .map_err(client_error)?;
        Ok(acp::SetSessionModelResponse::new())
    }

    async fn set_session_config_option(
        &self,
        request: acp::SetSessionConfigOptionRequest,
    ) -> AcpResult<acp::SetSessionConfigOptionResponse> {
        let id = request.session_id.0.to_string();
        let raw = serde_json::to_value(&request)
            .map_err(|e| pi_acp_lib::acp_internal_error(e.to_string()))?;
        let value = raw
            .get("value")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let mut meta = self.meta(&id).unwrap_or_default();
        match request.config_id.0.as_ref() {
            "model" => {
                meta.model = Some(
                    self.api
                        .set_model(&id, &value)
                        .await
                        .map_err(client_error)?,
                );
            }
            "mode" => {
                meta.permission_mode = self
                    .api
                    .set_permission_mode(&id, &value)
                    .await
                    .map_err(client_error)?;
            }
            "thinking_level" => {
                meta.thinking_level = self
                    .api
                    .set_thinking_level(&id, &value)
                    .await
                    .map_err(client_error)?;
            }
            other => {
                return Err(acp::Error::invalid_params()
                    .data(json!(format!("unknown config option: {other}"))));
            }
        }
        from_value(json!({"configOptions": daemon_map::config_options(&meta)}))
    }

    async fn steer(
        &self,
        request: steer::SteerSessionRequest,
    ) -> AcpResult<steer::SteerSessionResponse> {
        let (text, attachments) = prompt_parts(&request.prompt);
        let steer_id = request
            .steer_id
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let answer = self
            .api
            .steer(SteerRequest {
                session_id: request.session_id.clone(),
                steer_id,
                text,
                attachments,
            })
            .await
            .map_err(client_error)?;
        Ok(steer::SteerSessionResponse {
            session_id: request.session_id,
            steer_id: answer.steer_id,
            queued: answer.queued,
            queue_length: None,
            reason: answer.reason,
        })
    }

    async fn btw(&self, request: btw::BtwRequest) -> AcpResult<btw::BtwResponse> {
        let (text, _) = prompt_parts(&request.prompt);
        let history = request
            .history
            .iter()
            .filter_map(|turn| serde_json::to_value(turn).ok())
            .collect();
        let answer = self
            .api
            .btw(BtwRequest {
                session_id: request.session_id.clone(),
                btw_id: request.btw_id,
                text,
                history,
            })
            .await
            .map_err(client_error)?;
        Ok(btw::BtwResponse {
            session_id: request.session_id,
            btw_id: answer.btw_id,
            stop_reason: answer.stop_reason,
            error: answer.error,
        })
    }

    async fn btw_cancel(&self, request: btw::BtwCancelRequest) -> AcpResult<()> {
        self.api
            .cancel_btw(&request.session_id, Some(request.btw_id))
            .await
            .map_err(client_error)?;
        Ok(())
    }

    async fn context_breakdown(
        &self,
        request: context::ContextBreakdownRequest,
    ) -> AcpResult<context::ContextBreakdownResponse> {
        let answer = self
            .api
            .session_context(&request.session_id, request.count)
            .await
            .map_err(client_error)?;
        from_value(answer)
    }

    async fn permission_mode_changed(&self, change: PermissionModeChanged) -> AcpResult<()> {
        let ids: Vec<String> = self.sessions.lock().unwrap().keys().cloned().collect();
        for id in ids {
            if let Err(error) = self
                .api
                .set_base_permission_mode(&id, &change.permission_mode)
                .await
            {
                tracing::warn!(session_id = %id, %error, "the daemon did not take the mode");
            }
        }
        Ok(())
    }
}

fn session_info(id: &str, cwd: &str, title: Option<&str>, updated_at_ms: Option<u64>) -> Value {
    let mut info = json!({"sessionId": id, "cwd": cwd});
    if let Some(title) = title.filter(|t| !t.is_empty()) {
        info["title"] = json!(title);
    }
    if let Some(at) = updated_at_ms
        .and_then(|ms| i64::try_from(ms).ok())
        .and_then(chrono::DateTime::from_timestamp_millis)
    {
        info["updatedAt"] = json!(at.to_rfc3339());
    }
    info
}

/// Why the pump attaches again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Again {
    /// Events are missing or the epoch changed: ask for what comes after the last event.
    Gap,
    /// A turn of another client ended: take a full snapshot, so the view shows the turn done.
    Rebuild,
}

/// A question that went to the pager: a task waits for the answer.
struct Asked {
    /// Ends the wait.
    withdraw: oneshot::Sender<()>,
    /// Closes when the task no longer waits, so when the pager sees that nobody does.
    waits: oneshot::Receiver<()>,
}

impl Asked {
    /// Take the question back. `false`: the pager answered it, and has taken it away.
    async fn withdraw(self) -> bool {
        let waited = self.withdraw.send(()).is_ok();
        if waited {
            let _ = self.waits.await;
        }
        waited
    }
}

/// Remove the questions that `open` does not name.
fn take_closed<T>(asked: &mut HashMap<String, T>, open: impl Fn(&str) -> bool) -> Vec<T> {
    let (kept, closed) = std::mem::take(asked)
        .into_iter()
        .partition::<HashMap<_, _>, _>(|(id, _)| open(id));
    *asked = kept;
    closed.into_values().collect()
}

/// Wait for the pager's answer to a question ([`Asked`]). `None`: the question was taken back,
/// or the pager is gone (the user quit). A quit is no answer: the question stays open for the
/// other clients and for the next `zypi attach`.
async fn answer_of<T>(
    answered: oneshot::Receiver<AcpResult<T>>,
    withdrawn: oneshot::Receiver<()>,
    waiting: oneshot::Sender<()>,
) -> Option<AcpResult<T>> {
    let answer = tokio::select! {
        // An answer that is there already goes to the daemon, which knows if it is late.
        biased;
        answer = answered => answer.ok(),
        _ = withdrawn => None,
    };
    drop(waiting);
    answer
}

/// Moves one session's events and questions to the pager (see the module's documentation).
struct Pump {
    session_id: String,
    cwd: String,
    api: Arc<dyn DaemonApi>,
    sink: Sink,
    metas: Arc<Mutex<HashMap<String, SessionMeta>>>,
    translator: Translator,
    epoch: Option<String>,
    /// The number of the last event that the pump has.
    last_seq: u64,
    /// The approval questions that went to the pager and are open in the daemon.
    asked: HashMap<String, Asked>,
    /// The form questions that went to the pager and are open in the daemon, each with the
    /// tool call that the pager's question view has as its name.
    asked_forms: HashMap<String, (String, Asked)>,
    /// The pager's prompts whose turns did not end yet, oldest first.
    own: VecDeque<(u64, oneshot::Sender<TurnEnd>)>,
    /// Whether the command list went to the pager after it knew the session.
    advertised: bool,
    commands: mpsc::UnboundedReceiver<Command>,
    events: Option<mpsc::Receiver<EventEnvelope>>,
}

impl Pump {
    async fn run(mut self, start: Start, opened: oneshot::Sender<Result<Opened, ClientError>>) {
        match self.first_attach(start).await {
            Ok(meta) => {
                if opened.send(Ok(Opened { meta })).is_err() {
                    self.detach().await;
                    return;
                }
            }
            Err(error) => {
                let _ = opened.send(Err(error));
                return;
            }
        }
        while let Some(events) = self.events.as_mut() {
            tokio::select! {
                biased;
                command = self.commands.recv() => match command {
                    Some(Command::Own { id, done }) => {
                        self.own.push_back((id, done));
                        self.advertise().await;
                    }
                    Some(Command::Abandon(id)) => self.own.retain(|(own, _)| *own != id),
                    Some(Command::Detach(done)) => {
                        self.detach().await;
                        let _ = done.send(());
                        return;
                    }
                    None => {
                        self.detach().await;
                        return;
                    }
                },
                event = events.recv() => match event {
                    Some(envelope) => {
                        if let Err(again) = self.on_event(&envelope).await
                            && !self.attach_again(again).await
                        {
                            break;
                        }
                    }
                    None => {
                        if !self.attach_again(Again::Gap).await {
                            break;
                        }
                    }
                },
                () = self.sink.out.closed() => {
                    self.detach().await;
                    return;
                }
            }
        }
        // The daemon could not be reached again: the pager's prompts get an end.
        for (_, done) in self.own.drain(..) {
            let _ = done.send(TurnEnd {
                stop_reason: "cancelled".to_owned(),
                usage: None,
            });
        }
    }

    async fn detach(&mut self) {
        self.events = None;
        if let Err(error) = self.api.detach(&self.session_id).await {
            tracing::debug!(session_id = %self.session_id, %error, "detach");
        }
    }

    /// Tell the daemon, on the current connection, that the pager shows form questions. It
    /// must come before the attach: the daemon counts the client for the sessions that it
    /// attaches to after it. An older daemon does not know it; the pager goes on without.
    async fn declare_questions(&self) {
        if let Err(error) = self.api.declare_questions().await {
            tracing::debug!(session_id = %self.session_id, %error, "questions not declared");
        }
    }

    async fn first_attach(&mut self, start: Start) -> Result<SessionMeta, ClientError> {
        self.declare_questions().await;
        let (response, events) = self
            .api
            .attach(AttachRequest {
                session_id: self.session_id.clone(),
                last_epoch: None,
                after_seq: None,
            })
            .await?;
        self.events = Some(events);
        let Some(snapshot) = response.snapshot.as_ref().filter(|_| response.gap) else {
            // The daemon sends a snapshot to a client that names no event; with none, the
            // events that it sent are the whole session.
            self.epoch = Some(response.current_epoch.clone());
            for envelope in response.events.unwrap_or_default() {
                let _ = self.on_event(&envelope).await;
            }
            self.ask_open_questions().await;
            return Ok(self.meta_now());
        };
        self.take_snapshot(snapshot);
        match start {
            Start::New => {
                // The pager does not know the session until `session/new` answers; the command
                // list goes with the first prompt, or when it changes.
                if let Some(meta) = self.translator_meta_mut() {
                    meta.commands.clear();
                }
            }
            Start::Load => {
                for update in daemon_map::snapshot_updates(snapshot) {
                    self.sink.update(&self.session_id, update).await;
                }
                self.send_queue(snapshot).await;
                self.advertised = !snapshot.session_meta.commands.is_empty();
                self.ask_pending(snapshot).await;
                self.ask_open_questions().await;
            }
        }
        Ok(snapshot.session_meta.clone())
    }

    fn meta_now(&self) -> SessionMeta {
        self.metas
            .lock()
            .unwrap()
            .get(&self.session_id)
            .cloned()
            .unwrap_or_default()
    }

    fn translator_meta_mut(&mut self) -> Option<&mut SessionMeta> {
        self.translator.meta_mut()
    }

    fn take_snapshot(&mut self, snapshot: &SessionStateSnapshot) {
        self.epoch = Some(snapshot.daemon_epoch.clone());
        self.last_seq = snapshot.snapshot_seq;
        self.translator.reset(snapshot);
        self.metas
            .lock()
            .unwrap()
            .insert(self.session_id.clone(), snapshot.session_meta.clone());
    }

    async fn send_queue(&self, snapshot: &SessionStateSnapshot) {
        let params = daemon_map::queue_params(
            &self.session_id,
            &snapshot.pending_steers,
            false,
            Vec::new(),
        );
        self.sink
            .ext(steer::QUEUE_UPDATE_NOTIFICATION, &params)
            .await;
    }

    /// The command list, once the pager knows the session (it prompts in it).
    async fn advertise(&mut self) {
        if self.advertised {
            return;
        }
        self.advertised = true;
        let meta = self.meta_now();
        if !meta.commands.is_empty() {
            for update in daemon_map::meta_changes(None, &meta)
                .into_iter()
                .filter(|u| matches!(u, acp::SessionUpdate::AvailableCommandsUpdate(_)))
            {
                self.sink.update(&self.session_id, update).await;
            }
        }
        let commands = self.meta_now().commands;
        if let Some(meta) = self.translator_meta_mut() {
            meta.commands = commands;
        }
    }

    /// One event from the daemon. An error asks for a new attach.
    async fn on_event(&mut self, envelope: &EventEnvelope) -> Result<(), Again> {
        if self
            .epoch
            .as_deref()
            .is_some_and(|epoch| epoch != envelope.daemon_epoch)
        {
            return Err(Again::Gap);
        }
        if envelope.seq <= self.last_seq {
            return Ok(());
        }
        if envelope.seq != self.last_seq + 1 {
            tracing::warn!(
                session_id = %self.session_id,
                expected = self.last_seq + 1,
                got = envelope.seq,
                "events of the daemon are missing; attaching again"
            );
            return Err(Again::Gap);
        }
        self.epoch = Some(envelope.daemon_epoch.clone());
        self.last_seq = envelope.seq;
        if let SessionEventKind::SessionMetaUpdated { meta } = &envelope.event {
            self.metas
                .lock()
                .unwrap()
                .insert(self.session_id.clone(), meta.clone());
        }
        for out in self.translator.map(&envelope.event) {
            match out {
                Out::Update(update) => self.sink.update(&self.session_id, update).await,
                Out::Ext(method, params) => self.sink.ext(method, &params).await,
                Out::Ask(approval) => self.ask(*approval),
                Out::Question(question) => self.ask_question(*question),
                Out::TurnFinished(stop_reason) => {
                    if !self.turn_finished(stop_reason) {
                        return Err(Again::Rebuild);
                    }
                }
            }
        }
        if let SessionEventKind::ApprovalResolved { request_id, .. } = &envelope.event {
            self.keep_questions(|asked| asked != request_id).await;
        }
        if let SessionEventKind::QuestionResolved { request_id, .. } = &envelope.event {
            self.keep_forms(|asked| asked != request_id).await;
        }
        Ok(())
    }

    /// A turn ended. The pager's own turn gets its end once the pager has handled the events
    /// before it; a foreign turn returns `false` (the view is rebuilt).
    fn turn_finished(&mut self, stop_reason: String) -> bool {
        let usage = self.translator.take_usage();
        let Some((_, done)) = self.own.pop_front() else {
            return false;
        };
        let sink = self.sink.clone();
        tokio::spawn(async move {
            sink.settled().await;
            let _ = done.send(TurnEnd { stop_reason, usage });
        });
        true
    }

    fn ask(&mut self, approval: PendingApproval) {
        if self.asked.contains_key(&approval.request_id) {
            return;
        }
        let (withdraw, withdrawn) = oneshot::channel();
        let (waiting, waits) = oneshot::channel::<()>();
        self.asked
            .insert(approval.request_id.clone(), Asked { withdraw, waits });
        let request = daemon_map::permission_request(&self.session_id, &approval);
        let answered = self.sink.ask(request);
        let api = self.api.clone();
        let session_id = self.session_id.clone();
        tokio::spawn(async move {
            let decision = match answer_of(answered, withdrawn, waiting).await {
                Some(Ok(answer)) => daemon_map::decision(&answer.outcome),
                Some(Err(_)) => "cancelled".to_owned(),
                None => return,
            };
            let request_id = approval.request_id;
            match api
                .respond_approval(ApprovalRespondRequest {
                    session_id: session_id.clone(),
                    request_id: request_id.clone(),
                    decision,
                })
                .await
            {
                Ok(answer) if !answer.claimed => {
                    tracing::info!(%session_id, %request_id, "the approval was answered elsewhere");
                }
                Ok(_) => {}
                Err(error) => {
                    tracing::warn!(%session_id, %request_id, %error, "approval answer failed");
                }
            }
        });
    }

    /// Show a form question in the pager and send its answer to the daemon. The pager's
    /// session id goes in the request (the agent's own session id may differ).
    fn ask_question(&mut self, question: PendingQuestion) {
        let request_id = question.request_id;
        if self.asked_forms.contains_key(&request_id) {
            return;
        }
        let mut params = question.params;
        if let Some(object) = params.as_object_mut() {
            object.insert("sessionId".to_owned(), json!(self.session_id));
        }
        // The name of the question view, to take it back. A question of no tool call gets one.
        let call = match params.get("toolCallId").and_then(Value::as_str) {
            Some(call) => call.to_owned(),
            None => {
                if let Some(object) = params.as_object_mut() {
                    object.insert("toolCallId".to_owned(), json!(request_id));
                }
                request_id.clone()
            }
        };
        let (withdraw, withdrawn) = oneshot::channel();
        let (waiting, waits) = oneshot::channel::<()>();
        self.asked_forms
            .insert(request_id.clone(), (call, Asked { withdraw, waits }));
        let answered = self.sink.elicit(&params);
        let api = self.api.clone();
        let session_id = self.session_id.clone();
        tokio::spawn(async move {
            let cancel = || json!({"action": "cancel"});
            let result = match answer_of(answered, withdrawn, waiting).await {
                Some(Ok(response)) => {
                    serde_json::from_str::<Value>(response.0.get()).unwrap_or_else(|_| cancel())
                }
                Some(Err(_)) => cancel(),
                None => return,
            };
            match api
                .respond_question(QuestionRespondRequest {
                    session_id: session_id.clone(),
                    request_id: request_id.clone(),
                    result,
                })
                .await
            {
                Ok(answer) if !answer.claimed => {
                    tracing::info!(%session_id, %request_id, "the question was answered elsewhere");
                }
                Ok(_) => {}
                Err(error) => {
                    tracing::warn!(%session_id, %request_id, %error, "question answer failed");
                }
            }
        });
    }

    /// Ask the open form questions that the pager does not have yet (a question asked before
    /// this attach is in no event that the pager gets), and take back those that the daemon
    /// does not have.
    async fn ask_open_questions(&mut self) {
        match self.api.list_questions(&self.session_id).await {
            Ok(questions) => {
                self.keep_forms(|asked| questions.iter().any(|q| q.request_id == asked))
                    .await;
                for question in questions {
                    self.ask_question(question);
                }
            }
            Err(error) => {
                tracing::debug!(session_id = %self.session_id, %error, "no list of open questions");
            }
        }
    }

    /// Ask the questions of a snapshot that the pager does not have yet, and take back those
    /// that the snapshot does not have.
    async fn ask_pending(&mut self, snapshot: &SessionStateSnapshot) {
        let pending = &snapshot.pending_approvals;
        self.keep_questions(|asked| pending.iter().any(|p| p.request_id == asked))
            .await;
        for approval in pending {
            self.ask(approval.clone());
        }
    }

    /// Take back the pager's approval questions that `open` does not name.
    async fn keep_questions(&mut self, open: impl Fn(&str) -> bool) {
        let mut withdrawn = false;
        for asked in take_closed(&mut self.asked, open) {
            withdrawn |= asked.withdraw().await;
        }
        if withdrawn {
            let params = json!({"sessionId": self.session_id});
            self.sink.ext(QUESTIONS_WITHDRAWN, &params).await;
        }
    }

    /// Take back the pager's form questions that `open` does not name.
    async fn keep_forms(&mut self, open: impl Fn(&str) -> bool) {
        let mut calls = Vec::new();
        for (call, asked) in take_closed(&mut self.asked_forms, open) {
            if asked.withdraw().await {
                calls.push(call);
            }
        }
        if !calls.is_empty() {
            let params = json!({"sessionId": self.session_id, "toolCallIds": calls});
            self.sink.ext(QUESTIONS_WITHDRAWN, &params).await;
        }
    }

    /// Attach again (see the module's documentation). `false` when the daemon could not be
    /// reached within [`RECONNECT_WINDOW`].
    async fn attach_again(&mut self, again: Again) -> bool {
        self.events = None;
        let deadline = tokio::time::Instant::now() + RECONNECT_WINDOW;
        let mut delay = Duration::from_millis(100);
        loop {
            let generation = self.api.generation();
            match self.attach_once(again).await {
                Ok(()) => return true,
                Err(error) if is_disconnect(&error) => {
                    match self.api.reconnect(generation).await {
                        // Connected again: attach on the new connection at once.
                        Ok(()) => continue,
                        Err(reconnect) => {
                            tracing::warn!(session_id = %self.session_id, error = %reconnect,
                                "the daemon is not reachable");
                        }
                    }
                }
                Err(error) => {
                    tracing::warn!(session_id = %self.session_id, %error, "attach failed");
                }
            }
            if tokio::time::Instant::now() >= deadline {
                let text = format!(
                    "[zycode-daemon] the connection to the daemon is lost; session {} goes on \
                     there. Run `zypi attach {}` to attach again.",
                    self.session_id, self.session_id
                );
                let update = daemon_map::from_json(json!({
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": text},
                }));
                if let Ok(update) = update {
                    self.sink.update(&self.session_id, update).await;
                }
                return false;
            }
            tokio::time::sleep(delay).await;
            delay = (delay * 2).min(Duration::from_secs(2));
        }
    }

    async fn attach_once(&mut self, again: Again) -> Result<(), ClientError> {
        let cursor = match again {
            Again::Gap => AttachRequest {
                session_id: self.session_id.clone(),
                last_epoch: self.epoch.clone(),
                after_seq: Some(self.last_seq),
            },
            Again::Rebuild => AttachRequest {
                session_id: self.session_id.clone(),
                last_epoch: None,
                after_seq: None,
            },
        };
        self.declare_questions().await;
        let attached = match self.api.attach(cursor.clone()).await {
            Err(error) if is_not_found(&error) => {
                // A new daemon: it loads the session from its saved history.
                self.api
                    .load_session(LoadSessionRequest {
                        session_id: self.session_id.clone(),
                        cwd: Some(self.cwd.clone()),
                        permission_mode: None,
                        engine: None,
                    })
                    .await?;
                self.api
                    .attach(AttachRequest {
                        last_epoch: None,
                        after_seq: None,
                        ..cursor
                    })
                    .await?
            }
            other => other?,
        };
        let (response, events) = attached;
        self.events = Some(events);
        if response.gap {
            let Some(snapshot) = response.snapshot else {
                return Err(ClientError::Rpc(zycode_protocol::RpcError::new(
                    error_codes::INTERNAL_ERROR,
                    "the daemon sent no snapshot",
                )));
            };
            self.resync(&snapshot).await;
            self.ask_open_questions().await;
            return Ok(());
        }
        self.epoch = Some(response.current_epoch.clone());
        for envelope in response.events.unwrap_or_default() {
            if let Err(again) = self.on_event(&envelope).await {
                // Events missing again: take a snapshot (the next round of the caller's loop
                // asks with the new cursor; a foreign turn's end asks for a full one).
                return Box::pin(self.attach_once(again)).await;
            }
        }
        self.ask_open_questions().await;
        Ok(())
    }

    /// Rebuild the pager's view of the session from a snapshot.
    async fn resync(&mut self, snapshot: &SessionStateSnapshot) {
        self.take_snapshot(snapshot);
        let sid = json!({"sessionId": self.session_id});
        self.sink.ext(RESYNC_BEGIN, &sid).await;
        for update in daemon_map::snapshot_updates(snapshot) {
            self.sink.update(&self.session_id, update).await;
        }
        self.send_queue(snapshot).await;
        let running = daemon_map::snapshot_running(snapshot);
        let end = json!({"sessionId": self.session_id, "running": running});
        self.sink.ext(RESYNC_END, &end).await;
        self.advertised = true;
        self.ask_pending(snapshot).await;
        if !running {
            // The pager's turns ended while the pump was away.
            let stop_reason = snapshot
                .session_meta
                .last_stop_reason
                .clone()
                .unwrap_or_else(|| "end_turn".to_owned());
            for (_, done) in self.own.drain(..) {
                let _ = done.send(TurnEnd {
                    stop_reason: stop_reason.clone(),
                    usage: None,
                });
            }
        }
    }
}

fn ext_notification(method: &str, params: &Value) -> acp::ExtNotification {
    let raw = serde_json::value::to_raw_value(params)
        .unwrap_or_else(|_| serde_json::value::to_raw_value(&Value::Null).expect("null"));
    acp::ExtNotification::new(method, Arc::from(raw))
}

/// Where `zypi attach` finds `zycode-daemon`: `ZYCODE_DAEMON_BIN`, then next to the `zypi`
/// executable (or next to the target of a link to it), then `PATH`.
pub fn daemon_binary() -> PathBuf {
    if let Some(path) = std::env::var_os("ZYCODE_DAEMON_BIN").filter(|p| !p.is_empty()) {
        return PathBuf::from(path);
    }
    daemon_program(std::env::current_exe().ok().as_deref())
}

fn daemon_program(zypi: Option<&Path>) -> PathBuf {
    let name = format!("zycode-daemon{}", std::env::consts::EXE_SUFFIX);
    program_next_to_exe(zypi, &name).into()
}

/// The connection of `zypi attach`: the running daemon of the zycode home, or a new one.
pub fn ipc_connect() -> ConnectFn {
    Arc::new(|| {
        Box::pin(async {
            zycode_client::discover_or_spawn(zycode_client::ConnectOptions {
                client_name: "zypi".to_owned(),
                daemon_binary: daemon_binary(),
                spawn_timeout: Duration::from_secs(10),
                ..Default::default()
            })
            .await
        })
    })
}

#[cfg(test)]
#[path = "daemon_tests.rs"]
mod tests;
