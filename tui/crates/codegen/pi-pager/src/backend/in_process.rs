//! pi-rust in this process (Phase 3 step W2): [`InProcessPiRustBackend`] calls pi-rust's typed
//! session service (`zycode-session`, `zycode-acp`'s `PiSessionService`) with no ACP and no child
//! process.
//!
//! This module and the panic-scope probe of `pi-pager-bin` are the only code of `tui/` that uses
//! the `zycode_*` crates.
//!
//! # Events
//!
//! The service gives each event a number (`seq`) and passes it to [`SessionClient::event`] in
//! order. The client puts it, as an `Arc`, into a bounded `broadcast` channel
//! ([`EVENT_CAPACITY`]); it never waits. A pump task ([`Pump`]) takes the events from the
//! channel and hands them to the pager's event loop as the ACP messages that the stdio bridge
//! gives (`AcpClientMessage`), so the event loop handles both backends in one way. The pump lets
//! at most [`IN_FLIGHT`] messages wait for the event loop; when the event loop is slower than the
//! agent, the channel fills, and the pump gets `RecvError::Lagged` (roadmap §4.3, RM-6).
//!
//! On `Lagged` the pump does not go on as if nothing was lost. For each open session it takes a
//! snapshot ([`SessionService::snapshot_session`]) and rebuilds the pager's view of it: a
//! [`RESYNC_BEGIN`] notification (the pager clears the view and opens a replay window), the
//! snapshot's history, its modes, config options, commands and steer queue, then [`RESYNC_END`]
//! (with whether a prompt runs). Events of that session with a number up to the snapshot's are
//! then dropped: the snapshot has them. Extension events (a side question's text, for one) are
//! not in a snapshot, so they always go on.
//!
//! While it rebuilds, the pump goes on reading the channel into a backlog (at most
//! [`BACKLOG_LIMIT`] events), so the channel does not fill again while the pager takes in a long
//! history; the backlog goes to the pager after the rebuild, before newer events. If events were
//! lost during the rebuild all the same, the pump rebuilds again. A session is open for the
//! rebuild from the moment the agent has it, before the pager has the answer that names it.
//!
//! A permission question waits in the pump until the events before it are with the pager, so the
//! pager sees a tool call before the question about it, as on the ACP stdio stream.
//!
//! The answer of a call that makes events (a prompt, a new or loaded session, a change of mode,
//! model or config option) waits until the pager's event loop has handled the events made before
//! it ([`InProcessPiRustBackend::settled`]). On the ACP stdio stream the notifications come
//! before the answer, so the pager draws the last reply of a turn before it marks the turn done;
//! without the wait the answer can overtake the events in the pump, and the turn's
//! "Worked for" line shows before its reply (W4, `scripts/tui_pty/smoke.py --agent in-process`).
//!
//! # Panics
//!
//! Every call into the agent runs in an agent scope (`zycode_core::panic_scope`): the service's
//! methods catch a panic and answer an internal error (-32603), and the calls below that go past
//! the service ([`catch`]) do the same. `zypi`'s panic hook asks [`in_agent_scope`], so a panic of
//! the agent ends one call or one turn and a panic of the pager still ends the process.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use agent_client_protocol as acp;
use pi_acp_lib::extensions::{btw, context, steer};
use pi_acp_lib::{AcpArgs, AcpClientMessage, AcpClientTx, AcpRequest, AcpResult};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{Semaphore, broadcast, mpsc, oneshot};
use zycode_acp::agent::Agent;
use zycode_acp::service::{
    PiSessionService, btw_cancel_request, btw_request, delete_session_request, steer_request,
};
use zycode_core::panic_scope;
use zycode_session::{
    BackendEvent, EventKind, QueueUpdate, ServiceError, ServiceResult, SessionClient,
    SessionService, SessionSnapshot, SnapshotRequest,
};

use super::{BackendKind, DeleteSessionRequest, PermissionModeChanged, SessionBackend};

/// How many events the channel between the agent and the pump holds. When the pager falls this
/// far behind, the pump rebuilds its sessions from snapshots.
pub const EVENT_CAPACITY: usize = 4096;

/// How many messages the pump lets wait for the pager's event loop.
pub const IN_FLIGHT: usize = 256;

/// How many events the pump keeps while it rebuilds the pager's sessions (a snapshot, then its
/// history). Past this many, it drops them and rebuilds again.
pub const BACKLOG_LIMIT: usize = 16 * EVENT_CAPACITY;

/// The pager clears its view of a session and opens a replay window (`sessionId`).
pub const RESYNC_BEGIN: &str = "zypi/session/resync_begin";

/// The rebuild of a session's view is done (`sessionId`, `running`).
pub const RESYNC_END: &str = "zypi/session/resync_end";

/// A script of pi-rust's `codemode` runs in a process of its own: this program, started again
/// with a hidden argument. In such a process this does not return. Call it first in `main`.
pub fn run_codemode_worker_if_asked() {
    zycode_acp::codemode::run_if_worker();
}

/// `true` in an agent scope (`zycode_core::panic_scope`): the panic hook of `zypi` lets a panic
/// there unwind to the agent's `catch_unwind`.
pub fn in_agent_scope() -> bool {
    panic_scope::in_agent_scope()
}

/// Make the agent: the home folder as every zycode program finds it (RM-7), the keys of
/// `local.env` in the overlay of `zycode_core::env` (not in this process's environment), and
/// the model from the environment (`PI_USE_MOCK=1` is the mock model, as for `pi-rust`).
pub fn default_agent(client: Arc<dyn SessionClient>) -> Agent {
    let home: PathBuf = zycode_acp::agent::resolve_home();
    zycode_acp::config::load_local_env(&home);
    let (stream_fn, mock) = zycode_acp::stream_from_env();
    Agent::with_client(client, home, stream_fn, mock)
}

/// The session service of pi-rust in this process.
pub struct InProcessPiRustBackend {
    agent: Arc<Agent>,
    service: Arc<PiSessionService>,
    open: Arc<Mutex<BTreeSet<String>>>,
    client: Arc<PagerClient>,
    barriers: mpsc::UnboundedSender<Barrier>,
}

impl InProcessPiRustBackend {
    /// Make the agent with `make_agent` and start the pump, which sends the agent's events and
    /// questions to `out` (the pager's `AcpClientRx`). Call it in a tokio runtime.
    pub fn start(
        out: AcpClientTx,
        capacity: usize,
        make_agent: impl FnOnce(Arc<dyn SessionClient>) -> Agent,
    ) -> Self {
        let (events, events_rx) = broadcast::channel(capacity);
        let (questions, questions_rx) = mpsc::unbounded_channel();
        let (barriers, barriers_rx) = mpsc::unbounded_channel();
        let client = Arc::new(PagerClient {
            events,
            last_seq: AtomicU64::new(0),
            questions,
        });
        let agent = Arc::new(make_agent(client.clone()));
        let service = Arc::new(PiSessionService::in_process(agent.clone()));
        let open = Arc::new(Mutex::new(BTreeSet::new()));
        let snapshots = service.clone();
        let snapshot: SnapshotFn = Arc::new(move |request| {
            let service = snapshots.clone();
            Box::pin(async move { service.snapshot_session(request).await })
        });
        tokio::spawn(
            Pump::new(events_rx, questions_rx, out, snapshot, open.clone())
                .with_barriers(barriers_rx)
                .run(),
        );
        Self {
            agent,
            service,
            open,
            client,
            barriers,
        }
    }

    /// Wait until the pager's event loop has handled every event that the agent made so far,
    /// then give back `result` (see the module's documentation). When the pump has stopped there
    /// is no pager to wait for.
    pub async fn settled<T>(&self, result: T) -> T {
        let (done, done_rx) = oneshot::channel();
        let barrier = Barrier {
            after: self.client.last_seq.load(Ordering::SeqCst),
            done,
        };
        if self.barriers.send(barrier).is_ok() {
            let _ = done_rx.await;
        }
        result
    }

    pub fn agent(&self) -> &Arc<Agent> {
        &self.agent
    }

    /// The thread that `AgentProcessGuard` joins for `pi-rust` in this process: on `cancel` it
    /// runs [`Self::shut_down`] in an agent scope. It needs the current tokio runtime.
    pub fn stop_thread(
        &self,
        cancel: tokio_util::sync::CancellationToken,
    ) -> std::io::Result<std::thread::JoinHandle<anyhow::Result<()>>> {
        let agent = self.agent.clone();
        let runtime = tokio::runtime::Handle::current();
        std::thread::Builder::new()
            .name("pi-rust-in-process".into())
            .spawn(move || {
                runtime.block_on(async move {
                    cancel.cancelled().await;
                    panic_scope::catch_future(Self::shut_down(&agent))
                        .await
                        .map_err(|payload| {
                            anyhow::anyhow!(
                                "pi-rust panicked while it stopped: {}",
                                panic_scope::panic_text(payload.as_ref())
                            )
                        })
                })
            })
    }

    /// Stop the running turns and end the MCP servers of the open sessions (a stdio server is a
    /// child process), as `pi-rust` does when its client goes away.
    pub async fn shut_down(agent: &Agent) {
        tracing::info!("pi-rust stop: cancelling the turns");
        agent.cancel_all();
        let closed =
            tokio::time::timeout(std::time::Duration::from_secs(8), agent.close_all_mcp()).await;
        tracing::info!(
            timed_out = closed.is_err(),
            "pi-rust stop: MCP servers closed"
        );
    }

    fn opened(&self, session_id: &acp::SessionId) {
        self.open.lock().unwrap().insert(session_id.0.to_string());
    }

    /// A request that has no typed method in the service: its ACP request, in an agent scope.
    async fn raw<T: Serialize, R: DeserializeOwned>(
        &self,
        method: &str,
        params: &T,
    ) -> AcpResult<R> {
        let params = to_value(params)?;
        let answer = catch(method, self.agent.handle_request(method, params))
            .await?
            .map_err(acp_error)?;
        serde_json::from_value(answer).map_err(|e| pi_acp_lib::acp_internal_error(e.to_string()))
    }
}

/// Run a call into the agent in an agent scope; a panic answers an internal error.
async fn catch<T>(method: &str, call: impl std::future::Future<Output = T>) -> AcpResult<T> {
    panic_scope::catch_future(call).await.map_err(|payload| {
        let text = panic_scope::panic_text(payload.as_ref());
        tracing::error!(method, %text, "a call into pi-rust panicked");
        acp_error(ServiceError::internal(format!("{method} failed: {text}")))
    })
}

fn to_value<T: Serialize>(value: &T) -> AcpResult<Value> {
    serde_json::to_value(value).map_err(|e| pi_acp_lib::acp_internal_error(e.to_string()))
}

fn from_value<R: DeserializeOwned>(value: Value) -> AcpResult<R> {
    serde_json::from_value(value).map_err(|e| pi_acp_lib::acp_internal_error(e.to_string()))
}

/// The service's error as the ACP error that the ACP adapter would send.
fn acp_error(error: ServiceError) -> acp::Error {
    let code = i32::try_from(error.code).unwrap_or(-32603);
    let mut out = acp::Error::new(code, error.message);
    if let Some(data) = error.data {
        out = out.data(data);
    }
    out
}

fn service_error(error: acp::Error) -> ServiceError {
    ServiceError {
        code: i64::from(i32::from(error.code)),
        message: error.message,
        data: error.data,
    }
}

#[async_trait::async_trait]
impl SessionBackend for InProcessPiRustBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::InProcessPiRust
    }

    async fn initialize(
        &self,
        request: acp::InitializeRequest,
    ) -> AcpResult<acp::InitializeResponse> {
        self.raw("initialize", &request).await
    }

    async fn authenticate(
        &self,
        request: acp::AuthenticateRequest,
    ) -> AcpResult<acp::AuthenticateResponse> {
        self.raw("authenticate", &request).await
    }

    async fn new_session(
        &self,
        request: acp::NewSessionRequest,
    ) -> AcpResult<acp::NewSessionResponse> {
        let response = self.service.new_session(request).await.map_err(acp_error);
        // Open before the wait: a pager that falls behind now gets the new session rebuilt too.
        if let Ok(response) = &response {
            self.opened(&response.session_id);
        }
        self.settled(response).await
    }

    async fn load_session(
        &self,
        request: acp::LoadSessionRequest,
    ) -> AcpResult<acp::LoadSessionResponse> {
        let id = request.session_id.clone();
        // Open before the load sends the session's history: a pager that falls behind during the
        // load gets the session rebuilt from a snapshot.
        let was_open = !self.open.lock().unwrap().insert(id.0.to_string());
        let response = self.service.load_session(request).await.map_err(acp_error);
        if response.is_err() && !was_open {
            self.open.lock().unwrap().remove(id.0.as_ref());
        }
        self.settled(response).await
    }

    async fn list_sessions(
        &self,
        request: acp::ListSessionsRequest,
    ) -> AcpResult<acp::ListSessionsResponse> {
        self.service.list_sessions(request).await.map_err(acp_error)
    }

    async fn delete_session(&self, request: DeleteSessionRequest) -> AcpResult<()> {
        let typed = delete_session_request(&to_value(&request)?).map_err(acp_error)?;
        self.service
            .delete_session(typed)
            .await
            .map_err(acp_error)?;
        self.open.lock().unwrap().remove(&request.session_id);
        Ok(())
    }

    async fn prompt(&self, request: acp::PromptRequest) -> AcpResult<acp::PromptResponse> {
        let response = self.service.prompt(request).await.map_err(acp_error);
        self.settled(response).await
    }

    async fn cancel(&self, notification: acp::CancelNotification) -> AcpResult<()> {
        self.service.cancel(notification).await;
        Ok(())
    }

    async fn set_session_mode(
        &self,
        request: acp::SetSessionModeRequest,
    ) -> AcpResult<acp::SetSessionModeResponse> {
        let response = self.service.set_mode(request).await.map_err(acp_error);
        self.settled(response).await
    }

    async fn set_session_model(
        &self,
        request: acp::SetSessionModelRequest,
    ) -> AcpResult<acp::SetSessionModelResponse> {
        // pi-rust has no `session/set_model` (the model is a config option); the answer is the
        // one that the ACP program gives.
        let response = self.raw("session/set_model", &request).await;
        self.settled(response).await
    }

    async fn set_session_config_option(
        &self,
        request: acp::SetSessionConfigOptionRequest,
    ) -> AcpResult<acp::SetSessionConfigOptionResponse> {
        let response = self
            .service
            .set_config_option(request)
            .await
            .map_err(acp_error);
        self.settled(response).await
    }

    async fn steer(
        &self,
        request: steer::SteerSessionRequest,
    ) -> AcpResult<steer::SteerSessionResponse> {
        // The request is read as the ACP adapter reads it, so both backends accept the same.
        let typed = steer_request(&to_value(&request)?).map_err(acp_error)?;
        let answer = self.service.steer(typed).await.map_err(acp_error)?;
        from_value(answer.to_json())
    }

    async fn btw(&self, request: btw::BtwRequest) -> AcpResult<btw::BtwResponse> {
        let agent = self.agent.clone();
        let typed =
            btw_request(&to_value(&request)?, |id| agent.session_exists(id)).map_err(acp_error)?;
        let answer = self.service.btw(typed).await.map_err(acp_error)?;
        from_value(answer.to_json())
    }

    async fn btw_cancel(&self, request: btw::BtwCancelRequest) -> AcpResult<()> {
        let typed = btw_cancel_request(&to_value(&request)?).map_err(acp_error)?;
        self.service.btw_cancel(typed).await.map_err(acp_error)?;
        Ok(())
    }

    async fn context_breakdown(
        &self,
        request: context::ContextBreakdownRequest,
    ) -> AcpResult<context::ContextBreakdownResponse> {
        self.raw("_pi/session/context", &request).await
    }

    async fn permission_mode_changed(&self, change: PermissionModeChanged) -> AcpResult<()> {
        let params = to_value(&change)?;
        catch(
            "pi/yolo_mode_changed",
            self.agent
                .handle_notification("_pi/yolo_mode_changed", params),
        )
        .await
    }
}

/// A permission question, held by the pump until the events before it are with the pager.
struct Question {
    /// The number of the last event before the question.
    after: u64,
    /// The request to the pager, with its answer's sender: a permission question, or a form
    /// question (`ask_user_question`) as the extension request [`ELICITATION_EXT`].
    message: AcpClientMessage,
}

/// The extension request that carries a form question (ACP `session/elicitation`) to the
/// pager: the ACP library knows no client method for it. The stdio bridge renames the agent's
/// request to the same name (`acp/spawn.rs`), so the pager answers one request.
pub const ELICITATION_EXT: &str = "pi/elicitation";

/// A caller that waits until the events up to `after` are handled by the pager.
struct Barrier {
    after: u64,
    done: oneshot::Sender<()>,
}

/// The agent's client: events into the bounded channel, questions to the pump.
struct PagerClient {
    events: broadcast::Sender<Arc<BackendEvent>>,
    last_seq: AtomicU64,
    questions: mpsc::UnboundedSender<Question>,
}

#[async_trait::async_trait]
impl SessionClient for PagerClient {
    fn event(&self, event: Arc<BackendEvent>) {
        // The agent calls this in its scope and under its emitter's lock. This is pager code, so
        // it runs outside the agent scope: a panic here ends the process (`zypi`'s panic hook),
        // and is not taken for a panic of the agent.
        panic_scope::outside(|| {
            self.last_seq.store(event.seq, Ordering::SeqCst);
            // No receiver: the pump has stopped (the pager is going away).
            let _ = self.events.send(event);
        })
    }

    async fn request_permission(
        &self,
        request: acp::RequestPermissionRequest,
    ) -> ServiceResult<acp::RequestPermissionResponse> {
        let (answer, answered) = oneshot::channel();
        // Pager code, outside the agent scope (see `event`).
        panic_scope::outside(|| {
            let question = Question {
                after: self.last_seq.load(Ordering::SeqCst),
                message: AcpClientMessage::from(AcpArgs {
                    request,
                    response_tx: answer,
                }),
            };
            self.questions.send(question)
        })
        .map_err(|_| ServiceError::client_gone())?;
        answered
            .await
            .map_err(|_| ServiceError::client_gone())?
            .map_err(service_error)
    }

    async fn elicit(&self, request: Value) -> ServiceResult<Value> {
        let raw = serde_json::value::to_raw_value(&request)
            .map_err(|e| ServiceError::internal(e.to_string()))?;
        let (answer, answered) = oneshot::channel();
        panic_scope::outside(|| {
            let question = Question {
                after: self.last_seq.load(Ordering::SeqCst),
                message: AcpClientMessage::from(AcpArgs {
                    request: acp::ExtRequest::new(ELICITATION_EXT, raw.into()),
                    response_tx: answer,
                }),
            };
            self.questions.send(question)
        })
        .map_err(|_| ServiceError::client_gone())?;
        let response = answered
            .await
            .map_err(|_| ServiceError::client_gone())?
            .map_err(service_error)?;
        serde_json::from_str(response.0.get()).map_err(|e| ServiceError::internal(e.to_string()))
    }
}

/// Takes a snapshot of an open session.
type SnapshotFn = Arc<
    dyn Fn(SnapshotRequest) -> Pin<Box<dyn Future<Output = ServiceResult<SessionSnapshot>> + Send>>
        + Send
        + Sync,
>;

/// Moves the agent's events and questions to the pager (see the module's documentation).
struct Pump {
    events: broadcast::Receiver<Arc<BackendEvent>>,
    questions: mpsc::UnboundedReceiver<Question>,
    out: AcpClientTx,
    snapshot: SnapshotFn,
    open: Arc<Mutex<BTreeSet<String>>>,
    in_flight: Arc<Semaphore>,
    /// The number of the last event that is with the pager (forwarded, or in a snapshot).
    forwarded: u64,
    waiting: Vec<Question>,
    barriers: Option<mpsc::UnboundedReceiver<Barrier>>,
    /// Barriers whose events are not all with the pager yet.
    held: Vec<Barrier>,
    /// For each rebuilt session, the number of its snapshot: the events up to it are dropped.
    resynced: HashMap<String, u64>,
    /// Events read from the channel while the pump rebuilds the pager's sessions; forwarded after
    /// the rebuild, before newer events.
    backlog: VecDeque<Arc<BackendEvent>>,
    /// Whether the pump reads the channel into `backlog` while it waits (during a rebuild).
    buffering: bool,
    /// Events lost during a rebuild (the backlog overflowed, or the channel lagged).
    lost_during_rebuild: u64,
}

impl Pump {
    fn new(
        events: broadcast::Receiver<Arc<BackendEvent>>,
        questions: mpsc::UnboundedReceiver<Question>,
        out: AcpClientTx,
        snapshot: SnapshotFn,
        open: Arc<Mutex<BTreeSet<String>>>,
    ) -> Self {
        Self {
            events,
            questions,
            out,
            snapshot,
            open,
            in_flight: Arc::new(Semaphore::new(IN_FLIGHT)),
            forwarded: 0,
            waiting: Vec::new(),
            barriers: None,
            held: Vec::new(),
            resynced: HashMap::new(),
            backlog: VecDeque::new(),
            buffering: false,
            lost_during_rebuild: 0,
        }
    }

    fn with_barriers(mut self, barriers: mpsc::UnboundedReceiver<Barrier>) -> Self {
        self.barriers = Some(barriers);
        self
    }

    /// The next barrier, or never when there is no barrier channel or it is closed.
    async fn next_barrier(barriers: &mut Option<mpsc::UnboundedReceiver<Barrier>>) -> Barrier {
        if let Some(rx) = barriers.as_mut()
            && let Some(barrier) = rx.recv().await
        {
            return barrier;
        }
        *barriers = None;
        std::future::pending().await
    }

    async fn run(mut self) {
        loop {
            // The events read during a rebuild go first, in their order.
            if let Some(event) = self.backlog.pop_front() {
                self.forward(&event).await;
                self.ask_ready();
                self.release_ready();
                continue;
            }
            tokio::select! {
                received = self.events.recv() => match received {
                    Ok(event) => self.forward(&event).await,
                    Err(RecvError::Lagged(missed)) => self.resync(missed).await,
                    Err(RecvError::Closed) => break,
                },
                Some(question) = self.questions.recv() => self.waiting.push(question),
                barrier = Self::next_barrier(&mut self.barriers) => self.held.push(barrier),
                () = self.out.closed() => break,
            }
            self.ask_ready();
            self.release_ready();
        }
    }

    /// For each barrier whose events are with the pager: wait (in a task of its own, so the
    /// pump goes on) until the event loop has handled every message sent so far, then release
    /// it. The semaphore is fair, so the wait for all its permits ends after the messages that
    /// hold them now, and messages sent later queue behind it.
    fn release_ready(&mut self) {
        let forwarded = self.forwarded;
        let (ready, held): (Vec<_>, Vec<_>) = std::mem::take(&mut self.held)
            .into_iter()
            .partition(|b| b.after <= forwarded);
        self.held = held;
        for barrier in ready {
            let in_flight = self.in_flight.clone();
            tokio::spawn(async move {
                let all = u32::try_from(IN_FLIGHT).unwrap_or(u32::MAX);
                let _permits = in_flight.acquire_many(all).await;
                let _ = barrier.done.send(());
            });
        }
    }

    /// Hand the questions whose events are with the pager to it.
    fn ask_ready(&mut self) {
        let forwarded = self.forwarded;
        let (ready, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut self.waiting)
            .into_iter()
            .partition(|q| q.after <= forwarded);
        self.waiting = waiting;
        for question in ready {
            // A closed channel drops the answer's sender: the agent sees the client gone.
            let _ = self.out.send(question.message);
        }
    }

    async fn forward(&mut self, event: &BackendEvent) {
        // A snapshot has the session's chat and state (session updates) and its steer queue, not
        // its extension events (a side question's text, for one): those always go on.
        let in_snapshot = matches!(event.kind, EventKind::Session(_) | EventKind::Queue(_));
        let rebuilt = in_snapshot
            && session_of(&event.kind)
                .and_then(|id| self.resynced.get(id))
                .is_some_and(|&seq| event.seq <= seq);
        if !rebuilt {
            match &event.kind {
                EventKind::Session(notification) => self.send((**notification).clone()).await,
                EventKind::Queue(update) => self.send_queue(update).await,
                EventKind::Extension { method, params } => {
                    // The ACP library gives an extension's name without the wire's `_`.
                    let name = method.strip_prefix('_').unwrap_or(method);
                    self.send(ext_notification(name, params)).await;
                }
            }
        }
        self.forwarded = self.forwarded.max(event.seq);
    }

    async fn send_queue(&mut self, update: &QueueUpdate) {
        let params = serde_json::to_value(update).unwrap_or(Value::Null);
        self.send(ext_notification(steer::QUEUE_UPDATE_NOTIFICATION, &params))
            .await;
    }

    /// Send a notification to the pager. At most [`IN_FLIGHT`] wait for the event loop.
    async fn send<T>(&mut self, notification: T)
    where
        T: AcpRequest<Response = ()>,
        AcpClientMessage: From<AcpArgs<T>>,
    {
        let Ok(permit) = self.buffered(self.in_flight.clone().acquire_owned()).await else {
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

    /// Wait for `wait`. During a rebuild, read the agent's events into the backlog meanwhile, so
    /// the channel does not fill while the pager takes in a snapshot.
    async fn buffered<F: Future>(&mut self, wait: F) -> F::Output {
        tokio::pin!(wait);
        loop {
            // The channel first: empty it before the wait goes on, so it has room for what the
            // agent sends next.
            tokio::select! {
                biased;
                received = self.events.recv(), if self.buffering => match received {
                    Ok(event) if self.backlog.len() < BACKLOG_LIMIT => {
                        self.backlog.push_back(event);
                    }
                    Ok(_) => {
                        self.lost_during_rebuild += self.backlog.len() as u64 + 1;
                        self.backlog.clear();
                    }
                    Err(RecvError::Lagged(missed)) => self.lost_during_rebuild += missed,
                    // The run loop sees the end of the channel too.
                    Err(RecvError::Closed) => self.buffering = false,
                },
                done = &mut wait => return done,
            }
        }
    }

    /// The pager fell behind: rebuild its view of each open session from a snapshot. The events
    /// that come meanwhile wait in the backlog. If events were lost during the rebuild too, the
    /// pump rebuilds again: each snapshot is newer than the events it replaces.
    async fn resync(&mut self, missed: u64) {
        let mut missed = missed;
        for round in 1u32.. {
            self.buffering = true;
            self.lost_during_rebuild = 0;
            self.rebuild(missed, round).await;
            self.buffering = false;
            if self.lost_during_rebuild == 0 {
                break;
            }
            missed = self.lost_during_rebuild;
        }
    }

    async fn rebuild(&mut self, missed: u64, round: u32) {
        let ids: Vec<String> = self.open.lock().unwrap().iter().cloned().collect();
        tracing::warn!(
            missed,
            round,
            sessions = ids.len(),
            "the pager fell behind pi-rust's events; its sessions are rebuilt from snapshots"
        );
        // A session that is no longer open needs no number.
        self.resynced.retain(|id, _| ids.contains(id));
        let mut covered: Option<u64> = None;
        for id in ids {
            let request = SnapshotRequest {
                session_id: acp::SessionId::new(id.clone()),
            };
            match self.buffered((self.snapshot)(request)).await {
                Ok(snapshot) => {
                    covered = Some(covered.map_or(snapshot.seq, |c| c.min(snapshot.seq)));
                    self.resynced.insert(id, snapshot.seq);
                    self.replay(snapshot).await;
                }
                Err(error) => {
                    self.resynced.remove(&id);
                    tracing::warn!(session_id = %id, %error, "no snapshot of a session");
                }
            }
        }
        if let Some(covered) = covered {
            self.forwarded = self.forwarded.max(covered);
        }
    }

    async fn replay(&mut self, snapshot: SessionSnapshot) {
        let id = snapshot.session_id.clone();
        let sid = json!({"sessionId": id.0.as_ref()});
        self.send(ext_notification(RESYNC_BEGIN, &sid)).await;
        for update in snapshot.history {
            self.send(acp::SessionNotification::new(id.clone(), update))
                .await;
        }
        if let Some(modes) = snapshot.modes {
            let update = acp::SessionUpdate::CurrentModeUpdate(acp::CurrentModeUpdate::new(
                modes.current_mode_id,
            ));
            self.send(acp::SessionNotification::new(id.clone(), update))
                .await;
        }
        if !snapshot.config_options.is_empty() {
            let update = acp::SessionUpdate::ConfigOptionUpdate(acp::ConfigOptionUpdate::new(
                snapshot.config_options,
            ));
            self.send(acp::SessionNotification::new(id.clone(), update))
                .await;
        }
        if !snapshot.commands.is_empty() {
            let update = acp::SessionUpdate::AvailableCommandsUpdate(
                acp::AvailableCommandsUpdate::new(snapshot.commands),
            );
            self.send(acp::SessionNotification::new(id.clone(), update))
                .await;
        }
        self.send_queue(&QueueUpdate {
            session_id: id.clone(),
            steer: snapshot.steer_queue,
            cleared_by_abort: false,
            cleared_steer_ids: None,
        })
        .await;
        let end = json!({"sessionId": id.0.as_ref(), "running": snapshot.running});
        self.send(ext_notification(RESYNC_END, &end)).await;
    }
}

fn ext_notification(method: &str, params: &Value) -> acp::ExtNotification {
    let raw = serde_json::value::to_raw_value(params)
        .unwrap_or_else(|_| serde_json::value::to_raw_value(&Value::Null).expect("null"));
    acp::ExtNotification::new(method, Arc::from(raw))
}

/// The session that an event is about.
fn session_of(kind: &EventKind) -> Option<&str> {
    match kind {
        EventKind::Session(notification) => Some(notification.session_id.0.as_ref()),
        EventKind::Queue(update) => Some(update.session_id.0.as_ref()),
        EventKind::Extension { params, .. } => params.get("sessionId").and_then(Value::as_str),
    }
}

#[cfg(test)]
#[path = "in_process_tests.rs"]
mod tests;
