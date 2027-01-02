//! Independent `zycode-daemon` background service implementing RM-1, RM-2, RM-3, and RM-7.

pub mod ahp;
mod companion_file;
pub mod engine;
pub mod keychain;
pub mod lifecycle;
mod qr;
mod relay;
pub mod remote;
pub mod session_bus;
pub mod transport;
pub mod workspace;

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde_json::Value;
use thiserror::Error;
use tokio::net::TcpListener;
use tokio::sync::{Mutex, broadcast, watch};
use tokio::task::JoinHandle;
use zycode_protocol::{
    BtwResponse, CommittedMessage, CreateSessionRequest, CreateSessionResponse, DaemonDiscovery,
    HandoffOpenRequest, HistoryPageResponse, NO_SUCH_FOLDER_REASON, PROTOCOL_VERSION,
    PromptAttachment, RpcError, SESSION_CHANGE_ADDED, SESSION_CHANGE_REMOVED, SessionEventKind,
    SessionMeta, SessionStatus, SessionsChangedNotification, SteerResponse,
    UNTRUSTED_PROJECT_REASON, error_codes, resolve_home,
};

use crate::engine::{
    Engine, EngineError, MockWorker, OpenOptions, PreparedPythonChild, PythonAcpWorker,
    PythonWorkerConfig, SessionWorker, validate_initial_permission_mode,
};
#[cfg(unix)]
use crate::lifecycle::restrict_socket_permissions;
use crate::lifecycle::{
    DaemonInstanceLock, LifecycleError, allocate_daemon_ipc_endpoint, cleanup_runtime_files,
    generate_and_write_ahp_token, generate_and_write_token, now_unix_ms, read_ahp_opt_in,
    read_remembered_ahp_port, remember_ahp_port, write_discovery_atomic,
};
use crate::session_bus::{RingConfig, SessionBus};
use crate::transport::{serve_ipc_stream, serve_ws_stream};
use crate::workspace::TrustedRepoGate;

/// What the user reads when a session does not start in the `always-approve` of `agent.toml`.
const ASKS_WITHOUT_TRUST: &str = "This session asks before each action. agent.toml sets \
     always-approve, but this folder is not trusted. Trust the folder to use always-approve here.";
/// The same for a session that a remote client opens in a trusted folder.
const ASKS_FROM_AFAR: &str = "This session asks before each action. agent.toml sets \
     always-approve, but a remote client opened the session, and remote_always_approve in the \
     [daemon] section of agent.toml is off.";

#[derive(Debug, Error)]
pub enum DaemonError {
    #[error("could not resolve zycode home directory")]
    NoHome,
    #[error("lifecycle error: {0}")]
    Lifecycle(#[from] LifecycleError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Configuration for starting a [`DaemonServer`].
#[derive(Debug, Clone)]
pub struct DaemonConfig {
    /// Explicit home override (`None` resolves via RM-7 `ZYCODE_HOME > PI_HOME > ~/.zycode`).
    pub home: Option<PathBuf>,
    /// Localhost WebSocket port (`0` asks OS for an ephemeral port on `127.0.0.1`).
    pub ws_port: u16,
    /// Continuous idle grace duration before auto-exit (`None` disables idle exit for system-service mode).
    pub idle_timeout: Option<Duration>,
    /// Bounded event ring-buffer limits (defaults to RM-1 `2,048` events / `8 MiB`).
    pub ring_config: RingConfig,
    /// Use in-process [`MockWorker`] instead of spawning ACP workers.
    pub use_mock_engine: bool,
    /// The engine of a session whose request names none (`--engine`).
    pub default_engine: Engine,
    /// The engine of the warm standby worker (`--standby`; `None`: the default engine). The
    /// desktop app asks for its own engine by name in each request, so it sets this one too.
    pub standby_engine: Option<Engine>,
    /// Command used to spawn `pi-python` ACP workers when `use_mock_engine == false`.
    pub python_worker: PythonWorkerConfig,
    /// Command used to spawn `pi-rust` ACP workers when `use_mock_engine == false`.
    pub rust_worker: PythonWorkerConfig,
    /// Agent Host Protocol endpoint (`None`: off). See [`ahp`].
    pub ahp: Option<ahp::AhpConfig>,
    /// The port for paired devices. `None`: what `[daemon.remote]` of `<home>/agent.toml` says,
    /// and without that section the daemon opens none. See [`remote`].
    pub remote: Option<remote::RemoteConfig>,
    /// The version the daemon reports in `daemon.json` and the handshake (`None`: this build's).
    /// For tests of a client that replaces an older daemon; the program has no flag for it.
    pub reported_version: Option<String>,
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            home: None,
            ws_port: 0,
            idle_timeout: Some(Duration::from_secs(600)),
            ring_config: RingConfig::default(),
            use_mock_engine: false,
            default_engine: Engine::default(),
            standby_engine: None,
            python_worker: PythonWorkerConfig::discover(),
            rust_worker: PythonWorkerConfig::discover_rust(),
            ahp: None,
            remote: None,
            reported_version: None,
        }
    }
}

struct ManagedSession {
    bus: Arc<SessionBus>,
    worker: SessionWorker,
}

/// Shared runtime state held by the daemon across IPC and WebSocket handlers.
pub struct DaemonState {
    pub home: PathBuf,
    pub daemon_epoch: String,
    pub token: String,
    pub workspace_gate: Arc<TrustedRepoGate>,
    pub attached_clients: AtomicUsize,
    /// What `daemon.json` and `zycode/daemon/handshake` say `daemon_version` is.
    pub daemon_version: String,
    ring_config: RingConfig,
    use_mock_engine: bool,
    default_engine: Engine,
    standby_engine: Engine,
    rust_available: bool,
    python_worker: PythonWorkerConfig,
    rust_worker: PythonWorkerConfig,
    sessions: Mutex<HashMap<String, ManagedSession>>,
    standby: Mutex<Option<JoinHandle<Result<PreparedPythonChild, EngineError>>>>,
    /// The paired devices, their connections and the open pairing link.
    remote: Arc<remote::RemoteAccess>,
    /// Sessions that open in or leave the daemon, for every `zycode/*` connection
    /// (`zycode/daemon/sessions_changed`) and for the AHP host.
    sessions_changed_tx: broadcast::Sender<SessionsChangedNotification>,
    shutdown_tx: watch::Sender<bool>,
    _shutdown_rx: watch::Receiver<bool>,
}

impl DaemonState {
    pub fn default_engine_name(&self) -> &'static str {
        if self.use_mock_engine {
            "mock"
        } else {
            self.default_engine.as_str()
        }
    }

    /// Whether a `pi-rust` program was found when the daemon started.
    pub fn rust_available(&self) -> bool {
        self.rust_available
    }

    fn worker_config(&self, engine: Engine) -> &PythonWorkerConfig {
        match engine {
            Engine::Python => &self.python_worker,
            Engine::Rust => &self.rust_worker,
        }
    }

    /// The engine a create or load request asks for: its name as the session reports it, and
    /// the ACP engine to start (`None`: the mock). With no name, the daemon's default. A daemon
    /// in mock mode runs every session on the mock, under the name the request gave (as
    /// before engines could be chosen). An unknown name is refused before anything starts.
    fn resolve_engine(
        &self,
        requested: Option<&str>,
    ) -> Result<(String, Option<Engine>), RpcError> {
        let name = match requested.map(str::trim) {
            None | Some("") => self.default_engine_name(),
            Some(name) => name,
        };
        if name == "mock" {
            return Ok((name.to_owned(), None));
        }
        let Some(engine) = Engine::parse(name) else {
            return Err(RpcError::with_reason(
                error_codes::INVALID_PARAMS,
                "unknown_engine",
                format!("unknown engine {name:?}: use {}", Engine::NAMES),
            ));
        };
        Ok((name.to_owned(), (!self.use_mock_engine).then_some(engine)))
    }

    /// Pre-warm one ACP worker process of the standby engine in the background.
    pub async fn ensure_warm_standby(&self) {
        if self.use_mock_engine || self.is_shutting_down() {
            return;
        }
        let mut guard = self.standby.lock().await;
        if guard.is_some() || self.is_shutting_down() {
            return;
        }
        let cfg = self.worker_config(self.standby_engine).clone();
        let home = self.home.clone();
        *guard = Some(tokio::spawn(async move {
            PreparedPythonChild::spawn_standby(&cfg, &home).await
        }));
    }

    /// A started worker of `engine`: the warm standby when it is of that engine and still
    /// fits the home's configuration, else a new one.
    async fn take_or_spawn_prepared_worker(
        &self,
        engine: Engine,
    ) -> Result<PreparedPythonChild, EngineError> {
        if engine != self.standby_engine {
            return PreparedPythonChild::spawn_and_initialize(
                self.worker_config(engine),
                &self.home,
            )
            .await;
        }
        let standby = self.standby.lock().await.take();
        if let Some(handle) = standby
            && let Ok(Ok(mut child)) = handle.await
        {
            if child.is_alive_for(&self.home) {
                return Ok(child);
            }
            child.shutdown().await;
        }
        PreparedPythonChild::spawn_and_initialize(self.worker_config(engine), &self.home).await
    }

    pub async fn clear_standby(&self) {
        let standby = self.standby.lock().await.take();
        if let Some(handle) = standby {
            if handle.is_finished() {
                if let Ok(Ok(mut prepared)) = handle.await {
                    prepared.shutdown().await;
                }
            } else {
                handle.abort();
                let _ = handle.await;
            }
        }
    }

    pub async fn invalidate_warm_standby(&self) {
        self.clear_standby().await;
        self.ensure_warm_standby().await;
    }

    pub fn abort_standby_sync(&self) {
        if let Ok(mut guard) = self.standby.try_lock()
            && let Some(handle) = guard.take()
        {
            handle.abort();
        }
    }

    pub fn request_shutdown(&self) {
        let _ = self.shutdown_tx.send_replace(true);
    }

    pub fn is_shutting_down(&self) -> bool {
        *self.shutdown_tx.borrow()
    }

    pub async fn wait_shutdown(&self) {
        let mut rx = self.shutdown_tx.subscribe();
        let _ = rx.wait_for(|&shutting_down| shutting_down).await;
    }

    /// Receive each session that opens in or leaves the daemon from now on.
    pub fn subscribe_sessions_changed(&self) -> broadcast::Receiver<SessionsChangedNotification> {
        self.sessions_changed_tx.subscribe()
    }

    fn session_opened(&self, session_id: &str) {
        let _ = self.sessions_changed_tx.send(SessionsChangedNotification {
            session_id: session_id.to_owned(),
            change: SESSION_CHANGE_ADDED.to_owned(),
        });
    }

    fn session_left(&self, session_id: &str) {
        let _ = self.sessions_changed_tx.send(SessionsChangedNotification {
            session_id: session_id.to_owned(),
            change: SESSION_CHANGE_REMOVED.to_owned(),
        });
    }

    pub async fn get_session_bus(&self, session_id: &str) -> Option<Arc<SessionBus>> {
        self.sessions
            .lock()
            .await
            .get(session_id)
            .map(|s| Arc::clone(&s.bus))
    }

    /// Every open session with its id.
    async fn session_buses(&self) -> Vec<(String, Arc<SessionBus>)> {
        self.sessions
            .lock()
            .await
            .iter()
            .map(|(id, session)| (id.clone(), Arc::clone(&session.bus)))
            .collect()
    }

    pub async fn list_sessions(&self) -> Vec<SessionMeta> {
        let buses: Vec<Arc<SessionBus>> = self
            .sessions
            .lock()
            .await
            .values()
            .map(|s| Arc::clone(&s.bus))
            .collect();
        let mut out = Vec::with_capacity(buses.len());
        for b in buses {
            out.push(b.snapshot().await.session_meta);
        }
        out
    }

    pub async fn activity_counts(&self) -> (usize, usize, usize) {
        let buses: Vec<Arc<SessionBus>> = self
            .sessions
            .lock()
            .await
            .values()
            .map(|s| Arc::clone(&s.bus))
            .collect();
        let mut active_turns = 0usize;
        let mut pending_approvals = 0usize;
        for bus in &buses {
            if bus.is_busy().await {
                active_turns += 1;
            }
            pending_approvals += bus.pending_approval_count().await;
        }
        (active_turns, pending_approvals, buses.len())
    }

    /// `[daemon] remote_always_approve` of `<home>/agent.toml`, read on each call, so a
    /// change needs no restart.
    pub fn remote_always_approve_allowed(&self) -> bool {
        zycode_protocol::read_daemon_remote_always_approve(&self.home)
    }

    /// Run `work` on the paired devices. It reads and writes files, so it runs on a thread for
    /// such work.
    pub(crate) async fn with_remote<T, E>(
        &self,
        work: impl FnOnce(&remote::RemoteAccess) -> Result<T, E> + Send + 'static,
    ) -> Result<T, E>
    where
        T: Send + 'static,
        E: Send + 'static,
    {
        let remote = Arc::clone(&self.remote);
        tokio::task::spawn_blocking(move || work(&remote))
            .await
            .expect("the work on the paired devices does not panic")
    }

    async fn check_permission_mode_allowed(
        &self,
        mode: Option<&str>,
        cwd: &str,
    ) -> Result<(), RpcError> {
        if let Some(m) = mode
            && m.trim().eq_ignore_ascii_case("always-approve")
            && !self.workspace_gate.is_trusted_async(Path::new(cwd)).await
        {
            return Err(RpcError::with_reason(
                error_codes::UNTRUSTED_PROJECT,
                UNTRUSTED_PROJECT_REASON,
                "cannot enable always-approve in an untrusted workspace",
            ));
        }
        Ok(())
    }

    /// A request that names no permission mode gets the one of `agent.toml`, which only the agent
    /// knows. When that is `always-approve`, the session asks instead, and a line in the chat says
    /// why, if the folder is not trusted, or if a remote client opens the session and
    /// `[daemon] remote_always_approve` is off (the user, 2026-12-25). (A request that names the
    /// mode is refused before an agent starts: [`Self::check_permission_mode_allowed`] and
    /// `transport::check_remote_client`.)
    async fn limit_default_mode(
        &self,
        worker: &PythonAcpWorker,
        bus: &SessionBus,
        remote: bool,
    ) -> Result<(), EngineError> {
        if !worker.opened_always_approve() {
            return Ok(());
        }
        // The folder as the agent has it: a saved chat can have another one than the request.
        let cwd = bus.snapshot().await.session_meta.cwd;
        let why = if !self.workspace_gate.is_trusted_async(Path::new(&cwd)).await {
            ASKS_WITHOUT_TRUST
        } else if remote && !self.remote_always_approve_allowed() {
            ASKS_FROM_AFAR
        } else {
            return Ok(());
        };
        worker.set_base_permission_mode("ask".to_owned()).await?;
        tracing::info!(remote, "always-approve of agent.toml not used: {why}");
        bus.emit(SessionEventKind::MessageCommitted {
            message: CommittedMessage {
                id: format!("notice-{}", uuid::Uuid::now_v7()),
                role: "system".to_owned(),
                text: why.to_owned(),
                timestamp_ms: now_unix_ms(),
                ..Default::default()
            },
        })
        .await;
        Ok(())
    }

    pub async fn create_session(
        &self,
        req: CreateSessionRequest,
    ) -> Result<CreateSessionResponse, RpcError> {
        self.create_session_for(req, false).await
    }

    /// `remote`: a remote client (the chat gateway) opens the session, so it has no Plan mode:
    /// other people than the owner can write in the chat that would approve a plan.
    pub async fn create_session_for(
        &self,
        req: CreateSessionRequest,
        remote: bool,
    ) -> Result<CreateSessionResponse, RpcError> {
        let session_id = req
            .session_id
            .unwrap_or_else(|| uuid::Uuid::now_v7().to_string());

        // Reject duplicate session_id before spawning a worker so an existing session is never killed.
        if self.sessions.lock().await.contains_key(&session_id) {
            return Err(RpcError::with_reason(
                error_codes::INVALID_PARAMS,
                "session_already_exists",
                format!("session already exists: {session_id}"),
            ));
        }

        let (engine_choice, engine) = self.resolve_engine(req.engine.as_deref())?;
        // The agent would start all the same, and then every tool call would fail. (The mock
        // uses no folder.)
        if engine.is_some() && !Path::new(&req.cwd).is_dir() {
            return Err(RpcError::with_reason(
                error_codes::INVALID_PARAMS,
                NO_SUCH_FOLDER_REASON,
                format!("the daemon's computer has no folder {}", req.cwd),
            ));
        }
        let canonical_cwd = dunce::canonicalize(Path::new(&req.cwd))
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| req.cwd.clone());
        let requested_permission_mode = req.permission_mode.clone();
        self.check_permission_mode_allowed(requested_permission_mode.as_deref(), &canonical_cwd)
            .await?;

        let mut meta = SessionMeta {
            session_id: session_id.clone(),
            cwd: canonical_cwd.clone(),
            status: SessionStatus::Idle,
            engine: engine_choice.clone(),
            thinking_level: "off".to_owned(),
            permission_mode: req.permission_mode.unwrap_or_else(|| "ask".to_owned()),
            workspace_root: req.workspace_root.clone(),
            worktree_path: req.worktree_path.clone(),
            ..Default::default()
        };
        if engine.is_none() {
            crate::engine::mock_agent_options(&mut meta);
        }
        let bus = Arc::new(SessionBus::new(
            self.daemon_epoch.clone(),
            meta,
            self.ring_config,
        ));

        let worker = if let Some(engine) = engine {
            validate_initial_permission_mode(requested_permission_mode.as_deref())
                .map_err(|e| RpcError::new(error_codes::INVALID_PARAMS, e.to_string()))?;
            let prepared = self
                .take_or_spawn_prepared_worker(engine)
                .await
                .map_err(|e| RpcError::new(error_codes::ENGINE_ERROR, e.to_string()))?;
            let py = PythonAcpWorker::from_prepared(
                prepared,
                &self.worker_config(engine).program,
                Path::new(&canonical_cwd),
                session_id.clone(),
                Arc::clone(&bus),
                requested_permission_mode.as_deref(),
                OpenOptions {
                    load_existing: false,
                    no_plan: remote,
                },
            )
            .await;
            // The standby was taken: make the next one also when the session failed.
            self.ensure_warm_standby().await;
            let py = py.map_err(|e| RpcError::new(error_codes::ENGINE_ERROR, e.to_string()))?;
            self.limit_default_mode(&py, &bus, remote)
                .await
                .map_err(|e| RpcError::new(error_codes::ENGINE_ERROR, e.to_string()))?;
            SessionWorker::Python(py)
        } else {
            let mock = MockWorker::new(Arc::clone(&bus));
            if let Some(mode) = requested_permission_mode {
                mock.set_permission_mode(mode)
                    .await
                    .map_err(|e| RpcError::new(error_codes::INVALID_PARAMS, e.to_string()))?;
            }
            SessionWorker::Mock(mock)
        };

        let mut sessions = self.sessions.lock().await;
        match sessions.entry(session_id.clone()) {
            Entry::Occupied(_) => {
                // Another concurrent create_session won the race; drop only our unused worker.
                return Err(RpcError::with_reason(
                    error_codes::INVALID_PARAMS,
                    "session_already_exists",
                    format!("session already exists: {session_id}"),
                ));
            }
            Entry::Vacant(slot) => {
                slot.insert(ManagedSession { bus, worker });
            }
        }
        drop(sessions);
        self.session_opened(&session_id);

        Ok(CreateSessionResponse {
            session_id,
            daemon_epoch: self.daemon_epoch.clone(),
            engine: engine_choice,
        })
    }

    pub async fn list_session_history(
        &self,
        req: zycode_protocol::ListSessionHistoryRequest,
    ) -> Vec<zycode_protocol::PersistedSessionSummary> {
        let home = self.home.clone();
        let cwd = req.cwd;
        let limit = req.limit.unwrap_or(50).clamp(1, 200);
        tokio::task::spawn_blocking(move || {
            zycode_protocol::list_persisted_sessions(&home, cwd.as_deref(), limit)
        })
        .await
        .unwrap_or_default()
    }

    pub async fn load_session(
        &self,
        req: zycode_protocol::LoadSessionRequest,
    ) -> Result<zycode_protocol::LoadSessionResponse, RpcError> {
        self.load_session_for(req, false).await
    }

    /// `remote`: as in [`Self::create_session_for`]. A chat that is in Plan mode keeps it.
    pub async fn load_session_for(
        &self,
        req: zycode_protocol::LoadSessionRequest,
        remote: bool,
    ) -> Result<zycode_protocol::LoadSessionResponse, RpcError> {
        let session_id = req.session_id.trim().to_owned();
        if session_id.is_empty() {
            return Err(RpcError::new(
                error_codes::INVALID_PARAMS,
                "session_id must not be empty",
            ));
        }

        // If already open in memory, return immediately so the client simply attaches to its live bus.
        if let Some(bus) = self.get_session_bus(&session_id).await {
            let meta = bus.snapshot().await.session_meta;
            return Ok(zycode_protocol::LoadSessionResponse {
                session_id,
                daemon_epoch: self.daemon_epoch.clone(),
                engine: meta.engine,
                cwd: meta.cwd,
                already_open: true,
            });
        }

        let home_for_find = self.home.clone();
        let sid_for_find = session_id.clone();
        let persisted = tokio::task::spawn_blocking(move || {
            zycode_protocol::find_persisted_session(&home_for_find, &sid_for_find)
        })
        .await
        .ok()
        .flatten();

        let effective_cwd = persisted
            .as_ref()
            .map(|p| p.cwd.clone())
            .filter(|p| Path::new(p).is_dir())
            .or_else(|| {
                req.cwd
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && Path::new(s).is_dir())
                    .map(str::to_owned)
            })
            .or_else(|| persisted.as_ref().map(|p| p.cwd.clone()))
            .or_else(|| req.cwd.clone())
            .unwrap_or_else(|| {
                std::env::current_dir()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|_| ".".to_owned())
            });
        let effective_cwd = dunce::canonicalize(Path::new(&effective_cwd))
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or(effective_cwd);

        let (engine_choice, engine) = self.resolve_engine(req.engine.as_deref())?;
        let requested_permission_mode = req.permission_mode.clone();
        self.check_permission_mode_allowed(requested_permission_mode.as_deref(), &effective_cwd)
            .await?;

        let mut meta = SessionMeta {
            session_id: session_id.clone(),
            cwd: effective_cwd.clone(),
            status: SessionStatus::Idle,
            engine: engine_choice.clone(),
            thinking_level: "off".to_owned(),
            permission_mode: req.permission_mode.unwrap_or_else(|| "ask".to_owned()),
            ..Default::default()
        };
        if engine.is_none() {
            crate::engine::mock_agent_options(&mut meta);
        }
        let bus = Arc::new(SessionBus::new(
            self.daemon_epoch.clone(),
            meta,
            self.ring_config,
        ));

        let worker = match engine {
            None => {
                let home_for_read = self.home.clone();
                let sid_for_read = session_id.clone();
                let hist_msgs = tokio::task::spawn_blocking(move || {
                    zycode_protocol::read_persisted_session_messages(&home_for_read, &sid_for_read)
                })
                .await
                .unwrap_or_default();
                for message in hist_msgs {
                    bus.emit(zycode_protocol::SessionEventKind::MessageCommitted { message })
                        .await;
                }
                let mock = MockWorker::new(Arc::clone(&bus));
                if let Some(mode) = requested_permission_mode {
                    mock.set_permission_mode(mode)
                        .await
                        .map_err(|e| RpcError::new(error_codes::INVALID_PARAMS, e.to_string()))?;
                }
                SessionWorker::Mock(mock)
            }
            Some(engine) => {
                validate_initial_permission_mode(requested_permission_mode.as_deref())
                    .map_err(|e| RpcError::new(error_codes::INVALID_PARAMS, e.to_string()))?;
                let prepared = self
                    .take_or_spawn_prepared_worker(engine)
                    .await
                    .map_err(|e| RpcError::new(error_codes::ENGINE_ERROR, e.to_string()))?;
                let py = PythonAcpWorker::from_prepared(
                    prepared,
                    &self.worker_config(engine).program,
                    Path::new(&effective_cwd),
                    session_id.clone(),
                    Arc::clone(&bus),
                    requested_permission_mode.as_deref(),
                    OpenOptions {
                        load_existing: true,
                        no_plan: remote,
                    },
                )
                .await;
                // The standby was taken: make the next one also when the load failed.
                self.ensure_warm_standby().await;
                let py = py.map_err(|e| RpcError::new(error_codes::ENGINE_ERROR, e.to_string()))?;
                self.limit_default_mode(&py, &bus, remote)
                    .await
                    .map_err(|e| RpcError::new(error_codes::ENGINE_ERROR, e.to_string()))?;
                SessionWorker::Python(py)
            }
        };

        let mut sessions = self.sessions.lock().await;
        match sessions.entry(session_id.clone()) {
            Entry::Occupied(existing) => {
                let meta = existing.get().bus.snapshot().await.session_meta;
                Ok(zycode_protocol::LoadSessionResponse {
                    session_id,
                    daemon_epoch: self.daemon_epoch.clone(),
                    engine: meta.engine,
                    cwd: meta.cwd,
                    already_open: true,
                })
            }
            Entry::Vacant(slot) => {
                let final_cwd = bus.snapshot().await.session_meta.cwd;
                slot.insert(ManagedSession { bus, worker });
                self.session_opened(&session_id);
                Ok(zycode_protocol::LoadSessionResponse {
                    session_id,
                    daemon_epoch: self.daemon_epoch.clone(),
                    engine: engine_choice,
                    cwd: final_cwd,
                    already_open: false,
                })
            }
        }
    }

    pub async fn submit_prompt(&self, session_id: &str, text: String) -> Result<String, RpcError> {
        self.submit_prompt_with_attachments(session_id, text, Vec::new())
            .await
    }

    pub async fn submit_prompt_with_attachments(
        &self,
        session_id: &str,
        text: String,
        attachments: Vec<PromptAttachment>,
    ) -> Result<String, RpcError> {
        let worker = self.clone_worker(session_id).await?;
        worker
            .submit_prompt_with_attachments(text, attachments, None)
            .await
            .map_err(|e| RpcError::new(error_codes::ENGINE_ERROR, e.to_string()))
    }

    /// `submit_prompt`, telling `started` when the turn has begun (see
    /// `SessionWorker::submit_prompt_with`).
    pub async fn submit_prompt_with(
        &self,
        session_id: &str,
        text: String,
        started: crate::engine::TurnStarted,
    ) -> Result<String, RpcError> {
        let worker = self.clone_worker(session_id).await?;
        worker
            .submit_prompt_with(text, Some(started))
            .await
            .map_err(|e| RpcError::new(error_codes::ENGINE_ERROR, e.to_string()))
    }

    pub async fn cancel_session(&self, session_id: &str) -> Result<(), RpcError> {
        let worker = self.clone_worker(session_id).await?;
        worker
            .cancel()
            .await
            .map_err(|e| RpcError::new(error_codes::ENGINE_ERROR, e.to_string()))
    }

    pub async fn steer_session(
        &self,
        session_id: &str,
        steer_id: String,
        text: String,
    ) -> Result<SteerResponse, RpcError> {
        self.steer_session_with_attachments(session_id, steer_id, text, Vec::new())
            .await
    }

    pub async fn steer_session_with_attachments(
        &self,
        session_id: &str,
        steer_id: String,
        text: String,
        attachments: Vec<PromptAttachment>,
    ) -> Result<SteerResponse, RpcError> {
        let worker = self.clone_worker(session_id).await?;
        worker
            .steer_with_attachments(steer_id, text, attachments)
            .await
            .map_err(|e| RpcError::new(error_codes::ENGINE_ERROR, e.to_string()))
    }

    pub async fn ask_btw(
        &self,
        session_id: &str,
        btw_id: String,
        text: String,
        history: Vec<Value>,
    ) -> Result<BtwResponse, RpcError> {
        let worker = self.clone_worker(session_id).await?;
        worker
            .ask_btw(btw_id, text, history)
            .await
            .map_err(|e| RpcError::new(error_codes::ENGINE_ERROR, e.to_string()))
    }

    pub async fn cancel_btw(&self, session_id: &str, btw_id: String) -> Result<bool, RpcError> {
        let worker = self.clone_worker(session_id).await?;
        worker
            .cancel_btw(btw_id)
            .await
            .map_err(|e| RpcError::new(error_codes::ENGINE_ERROR, e.to_string()))
    }

    pub async fn compact_session(
        &self,
        session_id: &str,
        instructions: Option<String>,
    ) -> Result<String, RpcError> {
        let worker = self.clone_worker(session_id).await?;
        worker
            .compact(instructions)
            .await
            .map_err(|e| RpcError::new(error_codes::ENGINE_ERROR, e.to_string()))
    }

    /// The session's context, part by part (`X13`). `count` must be `None`, `"local"` or
    /// `"provider"`. An agent that does not report it gives `METHOD_NOT_FOUND`.
    pub async fn session_context(
        &self,
        session_id: &str,
        count: Option<String>,
    ) -> Result<Value, RpcError> {
        if let Some(c) = count.as_deref()
            && c != "local"
            && c != "provider"
        {
            return Err(RpcError::new(
                error_codes::INVALID_PARAMS,
                format!("count must be \"local\" or \"provider\", not {c:?}"),
            ));
        }
        let worker = self.clone_worker(session_id).await?;
        worker.context_breakdown(count).await.map_err(|e| match e {
            EngineError::Rpc { code, message } if code == error_codes::METHOD_NOT_FOUND => {
                RpcError::new(
                    error_codes::METHOD_NOT_FOUND,
                    format!("this agent does not report its context part by part: {message}"),
                )
            }
            EngineError::Rpc { code, message } if code == error_codes::INVALID_PARAMS => {
                RpcError::new(error_codes::INVALID_PARAMS, message)
            }
            e => RpcError::new(error_codes::ENGINE_ERROR, e.to_string()),
        })
    }

    /// Open the page of a tool call of an MCP server (`X17`). `data.reason` of an error:
    /// `app_gone` (the engine no longer has the call: the session was opened again, or many
    /// calls came after it), `app_failed` (the server gave no page), or none.
    pub async fn open_mcp_app(
        &self,
        req: &zycode_protocol::McpAppOpenRequest,
    ) -> Result<zycode_protocol::McpAppOpenResponse, RpcError> {
        let worker = self.clone_worker(&req.session_id).await?;
        let with_reason = |code: i32, message: String, reason: &str| {
            let mut error = RpcError::new(code, message);
            error.data = Some(serde_json::json!({ "reason": reason }));
            error
        };
        let opened = worker.open_mcp_app(req).await.map_err(|e| match e {
            EngineError::Rpc { code, message } if code == error_codes::METHOD_NOT_FOUND => {
                RpcError::new(
                    error_codes::METHOD_NOT_FOUND,
                    format!("this agent has no pages of MCP tools: {message}"),
                )
            }
            EngineError::Rpc { code, .. } if code == error_codes::INVALID_PARAMS => with_reason(
                error_codes::INVALID_PARAMS,
                "the page of this tool call can no longer be opened".to_owned(),
                "app_gone",
            ),
            EngineError::Rpc { message, .. } => {
                with_reason(error_codes::ENGINE_ERROR, message, "app_failed")
            }
            e => RpcError::new(error_codes::ENGINE_ERROR, e.to_string()),
        })?;
        // The client shows this address: it must be a page of the engine on this computer.
        if !opened.url.starts_with("http://127.0.0.1:") {
            return Err(with_reason(
                error_codes::ENGINE_ERROR,
                "the agent gave an address that is not on this computer".to_owned(),
                "app_failed",
            ));
        }
        Ok(opened)
    }

    /// Close a page of [`Self::open_mcp_app`]. `false`: it was not open.
    pub async fn close_mcp_app(&self, session_id: &str, app_id: &str) -> Result<bool, RpcError> {
        let worker = self.clone_worker(session_id).await?;
        worker
            .close_mcp_app(app_id)
            .await
            .map_err(|e| RpcError::new(error_codes::ENGINE_ERROR, e.to_string()))
    }

    pub async fn history_page(
        &self,
        session_id: &str,
        before_index: usize,
        limit: Option<usize>,
    ) -> Result<HistoryPageResponse, RpcError> {
        let bus = self.get_session_bus(session_id).await.ok_or_else(|| {
            RpcError::new(
                error_codes::SESSION_NOT_FOUND,
                format!("unknown session: {session_id}"),
            )
        })?;
        Ok(bus
            .history_page(Some(before_index), limit.unwrap_or(100))
            .await)
    }

    pub async fn set_permission_mode(
        &self,
        session_id: &str,
        mode: String,
    ) -> Result<String, RpcError> {
        self.change_permission_mode(session_id, mode, false).await
    }

    /// `keep_plan`: a session in Plan mode stays in it, and `mode` is the permission mode under
    /// it. Returns the mode that the session is in now.
    pub async fn change_permission_mode(
        &self,
        session_id: &str,
        mode: String,
        keep_plan: bool,
    ) -> Result<String, RpcError> {
        let (bus, worker) = self.clone_session(session_id).await?;
        let cwd = bus.snapshot().await.session_meta.cwd;
        self.check_permission_mode_allowed(Some(&mode), &cwd)
            .await?;
        let changed = if keep_plan {
            worker.set_base_permission_mode(mode).await
        } else {
            worker.set_permission_mode(mode).await
        };
        changed.map_err(|e| match e {
            crate::engine::EngineError::Rpc { code, message } => RpcError::new(code, message),
            other => RpcError::new(error_codes::ENGINE_ERROR, other.to_string()),
        })
    }

    pub async fn set_thinking_level(
        &self,
        session_id: &str,
        level: String,
    ) -> Result<String, RpcError> {
        let worker = self.clone_worker(session_id).await?;
        worker.set_thinking_level(level).await.map_err(|e| match e {
            crate::engine::EngineError::Rpc { code, message } => RpcError::new(code, message),
            other => RpcError::new(error_codes::ENGINE_ERROR, other.to_string()),
        })
    }

    /// Choose the session's model: one of the ids in its `SessionMeta::models`.
    pub async fn set_model(&self, session_id: &str, model: String) -> Result<String, RpcError> {
        let worker = self.clone_worker(session_id).await?;
        worker.set_model(model).await.map_err(|e| match e {
            crate::engine::EngineError::Rpc { code, message } => RpcError::new(code, message),
            other => RpcError::new(error_codes::ENGINE_ERROR, other.to_string()),
        })
    }

    /// Close a live session in memory (cancelling pending approvals and stopping its worker)
    /// while preserving persisted JSONL history on disk.
    pub async fn close_session(&self, session_id: &str) -> Result<bool, RpcError> {
        let removed = self.sessions.lock().await.remove(session_id);
        let Some(managed) = removed else {
            return Ok(false);
        };
        managed.bus.cancel_pending_approvals("cancelled").await;
        drop(managed.worker);
        self.session_left(session_id);
        Ok(true)
    }

    /// Delete a session both in memory and on disk (`<home>/sessions/*.jsonl`).
    pub async fn delete_session(&self, session_id: &str) -> Result<bool, RpcError> {
        let clean_id = session_id.trim();
        if clean_id.is_empty()
            || clean_id.contains('/')
            || clean_id.contains('\\')
            || clean_id.contains("..")
            || clean_id.contains('\0')
        {
            return Err(RpcError::new(
                error_codes::INVALID_PARAMS,
                "invalid session_id",
            ));
        }

        let removed = self.sessions.lock().await.remove(clean_id);
        let mut existed = false;
        if let Some(managed) = removed {
            existed = true;
            managed.bus.cancel_pending_approvals("cancelled").await;
            let _ =
                tokio::time::timeout(Duration::from_secs(3), managed.worker.delete_session()).await;
            drop(managed.worker);
            self.session_left(clean_id);
        }

        let home = self.home.clone();
        let sid = clean_id.to_owned();
        let deleted_disk = tokio::task::spawn_blocking(move || delete_session_jsonl(&home, &sid))
            .await
            .unwrap_or(false);

        Ok(existed || deleted_disk)
    }

    /// Open a workspace, file/line in an IDE, system terminal, or file manager.
    pub async fn handoff_open(&self, req: HandoffOpenRequest) -> Result<bool, RpcError> {
        tokio::task::spawn_blocking(move || spawn_handoff_open(req))
            .await
            .map_err(|e| RpcError::new(error_codes::INTERNAL_ERROR, e.to_string()))?
    }

    /// Close a session that nothing was said in and that no other client follows: its agent
    /// stops and the daemon forgets it. `max_subscribers` is the number of event
    /// subscriptions the caller itself holds. Returns `false`, changing nothing, when the
    /// session has messages, runs a turn, or has other subscribers.
    pub async fn close_unused_session(
        &self,
        session_id: &str,
        max_subscribers: usize,
    ) -> Result<bool, RpcError> {
        let mut guard = self.sessions.lock().await;
        let managed = guard.get(session_id).ok_or_else(|| {
            RpcError::new(
                error_codes::SESSION_NOT_FOUND,
                format!("session not found: {session_id}"),
            )
        })?;
        if !managed.bus.is_unused().await || managed.bus.subscriber_count() > max_subscribers {
            return Ok(false);
        }
        // Dropping the worker stops the agent process (`kill_on_drop`).
        guard.remove(session_id);
        drop(guard);
        self.session_left(session_id);
        Ok(true)
    }

    async fn clone_session(
        &self,
        session_id: &str,
    ) -> Result<(Arc<SessionBus>, SessionWorker), RpcError> {
        let guard = self.sessions.lock().await;
        let managed = guard.get(session_id).ok_or_else(|| {
            RpcError::new(
                error_codes::SESSION_NOT_FOUND,
                format!("unknown session: {session_id}"),
            )
        })?;
        let worker = match &managed.worker {
            SessionWorker::Python(w) => SessionWorker::Python(Arc::clone(w)),
            SessionWorker::Mock(w) => SessionWorker::Mock(Arc::clone(w)),
        };
        Ok((Arc::clone(&managed.bus), worker))
    }

    async fn clone_worker(&self, session_id: &str) -> Result<SessionWorker, RpcError> {
        Ok(self.clone_session(session_id).await?.1)
    }
}

/// Bind the AHP listener on `127.0.0.1`. A port set with `--ahp-port` (`explicit`) must be
/// free. Otherwise the order is: the port asked for, the remembered port of the last
/// endpoint (so VS Code keeps one address), then a port from the OS.
async fn bind_ahp_listener(
    home: &std::path::Path,
    port: u16,
    explicit: bool,
) -> std::io::Result<TcpListener> {
    if explicit && port != 0 {
        return TcpListener::bind(("127.0.0.1", port)).await;
    }
    let mut tries = Vec::new();
    if port != 0 {
        tries.push(port);
    }
    if let Some(remembered) = read_remembered_ahp_port(home)
        && !tries.contains(&remembered)
    {
        tries.push(remembered);
    }
    for candidate in tries {
        match TcpListener::bind(("127.0.0.1", candidate)).await {
            Ok(listener) => return Ok(listener),
            Err(err) => {
                tracing::info!(port = candidate, %err, "AHP port not free; trying the next");
            }
        }
    }
    TcpListener::bind(("127.0.0.1", 0)).await
}

/// Running `zycode-daemon` server instance holding the single-instance lock and listeners.
pub struct DaemonServer {
    _lock: DaemonInstanceLock,
    discovery: DaemonDiscovery,
    state: Arc<DaemonState>,
    tasks: Vec<JoinHandle<()>>,
}

impl DaemonServer {
    /// Start `zycode-daemon`, acquiring `daemon.lock`, writing `daemon.token` & `daemon.json`,
    /// and binding Local IPC + Localhost WebSocket listeners.
    pub async fn start(config: DaemonConfig) -> Result<Self, DaemonError> {
        let resolved = resolve_home(config.home.as_deref()).ok_or(DaemonError::NoHome)?;
        let home = resolved.write_path;

        // RM-2: exclusive OS single-instance lock MUST be acquired before touching any runtime file.
        let lock = DaemonInstanceLock::acquire(&home)?;
        let token = generate_and_write_token(&home)?;
        let daemon_epoch = uuid::Uuid::now_v7().to_string();
        let ipc_endpoint = allocate_daemon_ipc_endpoint(&home)?;

        // Bind Localhost WS first so ws_port is concrete before publishing daemon.json.
        let ws_listener = TcpListener::bind(("127.0.0.1", config.ws_port)).await?;
        let ws_port = ws_listener.local_addr()?.port();

        // Optional AHP endpoint (VS Code Agents window): own token file, own port. On with
        // `--ahp` (config), or with the user's opt-in in `<home>/daemon/ahp.json`, so that a
        // daemon that the desktop app or zypi starts serves it too.
        let ahp_wanted = match &config.ahp {
            Some(ahp_config) => Some((ahp_config.clone(), true)),
            None => match read_ahp_opt_in(&home) {
                Ok(Some(opt_in)) => Some((
                    ahp::AhpConfig {
                        port: opt_in.port,
                        ..Default::default()
                    },
                    false,
                )),
                Ok(None) => None,
                Err(reason) => {
                    tracing::warn!(%reason, "ahp.json is not valid; no AHP endpoint");
                    None
                }
            },
        };
        let ahp_bound = match ahp_wanted {
            Some((ahp_config, explicit)) => {
                let ahp_token = generate_and_write_ahp_token(&home)?;
                let listener = bind_ahp_listener(&home, ahp_config.port, explicit).await?;
                let port = listener.local_addr()?.port();
                if let Err(err) = remember_ahp_port(&home, port) {
                    tracing::warn!(%err, "could not remember the AHP port");
                }
                Some((ahp_config, ahp_token, listener, port))
            }
            None => None,
        };

        let remote_config = match config.remote {
            Some(remote) => Ok(Some(remote)),
            None => remote::RemoteConfig::of_home(&home),
        };
        if let Err(why) = &remote_config {
            tracing::error!(why, "remote access stays off");
        }

        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let state = Arc::new(DaemonState {
            home: home.clone(),
            daemon_epoch: daemon_epoch.clone(),
            token,
            workspace_gate: Arc::new(TrustedRepoGate::new(home.clone())),
            attached_clients: AtomicUsize::new(0),
            daemon_version: config
                .reported_version
                .clone()
                .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned()),
            ring_config: config.ring_config,
            use_mock_engine: config.use_mock_engine,
            default_engine: config.default_engine,
            standby_engine: config.standby_engine.unwrap_or(config.default_engine),
            rust_available: config.rust_worker.program_exists(),
            python_worker: config.python_worker,
            rust_worker: config.rust_worker,
            sessions: Mutex::new(HashMap::new()),
            standby: Mutex::new(None),
            remote: Arc::new(remote::RemoteAccess::new(home.clone(), remote_config)),
            sessions_changed_tx: broadcast::channel(256).0,
            shutdown_tx,
            _shutdown_rx: shutdown_rx,
        });

        let mut tasks = Vec::new();

        // Bind Local IPC listener
        #[cfg(unix)]
        {
            let sock_path = PathBuf::from(&ipc_endpoint);
            if sock_path.symlink_metadata().is_ok() {
                let _ = std::fs::remove_file(&sock_path);
            }
            let uds_listener = tokio::net::UnixListener::bind(&sock_path)?;
            restrict_socket_permissions(&sock_path)?;
            let ipc_state = Arc::clone(&state);
            tasks.push(tokio::spawn(async move {
                loop {
                    tokio::select! {
                        _ = ipc_state.wait_shutdown() => break,
                        res = uds_listener.accept() => {
                            match res {
                                Ok((stream, _)) => {
                                    let st = Arc::clone(&ipc_state);
                                    tokio::spawn(async move {
                                        serve_ipc_stream(stream, st).await;
                                    });
                                }
                                Err(_) => break,
                            }
                        }
                    }
                }
            }));
        }

        #[cfg(windows)]
        {
            use tokio::net::windows::named_pipe::ServerOptions;
            let pipe_name = ipc_endpoint.clone();
            let first_pipe = ServerOptions::new()
                .first_pipe_instance(true)
                .reject_remote_clients(true)
                .create(&pipe_name)?;
            let ipc_state = Arc::clone(&state);
            tasks.push(tokio::spawn(async move {
                let mut server = first_pipe;
                loop {
                    tokio::select! {
                        _ = ipc_state.wait_shutdown() => break,
                        res = server.connect() => {
                            if res.is_err() {
                                break;
                            }
                            let connected = server;
                            let st = Arc::clone(&ipc_state);
                            tokio::spawn(async move {
                                serve_ipc_stream(connected, st).await;
                            });
                            match ServerOptions::new().reject_remote_clients(true).create(&pipe_name) {
                                Ok(next) => server = next,
                                Err(_) => break,
                            }
                        }
                    }
                }
            }));
        }

        // Spawn Localhost WebSocket accept loop
        {
            let ws_state = Arc::clone(&state);
            tasks.push(tokio::spawn(async move {
                loop {
                    tokio::select! {
                        _ = ws_state.wait_shutdown() => break,
                        res = ws_listener.accept() => {
                            match res {
                                Ok((stream, _)) => {
                                    let st = Arc::clone(&ws_state);
                                    tokio::spawn(async move {
                                        serve_ws_stream(stream, st).await;
                                    });
                                }
                                Err(_) => break,
                            }
                        }
                    }
                }
            }));
        }

        let mut ahp_port = None;
        if let Some((ahp_config, ahp_token, listener, port)) = ahp_bound {
            let hub = ahp::AhpHub::new(Arc::clone(&state), ahp_token, &ahp_config);
            tasks.push(tokio::spawn(hub.run(listener)));
            ahp_port = Some(port);
        }

        // A daemon that ends cannot be reached: with remote access on, it does not end by itself.
        let mut idle_timeout = config.idle_timeout;
        if let Some(listener) = remote::RemoteListener::open(Arc::clone(&state)).await {
            idle_timeout = None;
            tasks.push(tokio::spawn(listener.run()));
        }
        if let Some(relay) = state.remote.config().and_then(|c| c.relay.clone()) {
            idle_timeout = None;
            tasks.push(tokio::spawn(relay::run(Arc::clone(&state), relay)));
        }

        tasks.push(tokio::spawn(companion_file::run(Arc::clone(&state))));

        // RM-2 decoupled idle exit task: never exits while active turns, pending approvals, or attached clients exist.
        if let Some(idle_timeout) = idle_timeout {
            let idle_state = Arc::clone(&state);
            tasks.push(tokio::spawn(async move {
                let check_every =
                    (idle_timeout / 4).clamp(Duration::from_millis(25), Duration::from_secs(5));
                let mut idle_since: Option<Instant> = None;
                loop {
                    tokio::select! {
                        _ = idle_state.wait_shutdown() => break,
                        _ = tokio::time::sleep(check_every) => {
                            let (active, approvals, _) = idle_state.activity_counts().await;
                            let clients = idle_state.attached_clients.load(Ordering::SeqCst);
                            if active == 0 && approvals == 0 && clients == 0 {
                                let start = *idle_since.get_or_insert_with(Instant::now);
                                if start.elapsed() >= idle_timeout {
                                    idle_state.request_shutdown();
                                    break;
                                }
                            } else {
                                idle_since = None;
                            }
                        }
                    }
                }
            }));
        }

        // Publish daemon.json atomically ONLY after listeners are bound and ready!
        let discovery = DaemonDiscovery {
            pid: std::process::id(),
            daemon_epoch,
            daemon_version: state.daemon_version.clone(),
            protocol_version: PROTOCOL_VERSION.to_owned(),
            ipc_endpoint,
            ws_port,
            started_at_ms: now_unix_ms(),
            ahp_port,
            ahp_path: ahp_port.map(|_| ahp::AHP_PATH.to_owned()),
        };
        write_discovery_atomic(&home, &discovery)?;
        state.ensure_warm_standby().await;

        Ok(Self {
            _lock: lock,
            discovery,
            state,
            tasks,
        })
    }

    pub fn discovery(&self) -> &DaemonDiscovery {
        &self.discovery
    }

    pub fn token(&self) -> &str {
        &self.state.token
    }

    pub fn state(&self) -> Arc<DaemonState> {
        Arc::clone(&self.state)
    }

    /// Trigger graceful shutdown and wait for accept loops to exit.
    pub async fn shutdown(mut self) {
        self.state.request_shutdown();
        for task in self.tasks.drain(..) {
            let _ = task.await;
        }
        self.state.clear_standby().await;
        self.state.sessions.lock().await.clear();
        cleanup_runtime_files(&self.state.home, &self.state.daemon_epoch);
    }

    /// Block until shutdown is triggered (via `drain_and_restart`, idle timeout, or signal).
    pub async fn run_until_shutdown(mut self) {
        self.state.wait_shutdown().await;
        for task in self.tasks.drain(..) {
            let _ = task.await;
        }
        self.state.clear_standby().await;
        self.state.sessions.lock().await.clear();
        cleanup_runtime_files(&self.state.home, &self.state.daemon_epoch);
    }
}

impl Drop for DaemonServer {
    fn drop(&mut self) {
        self.state.request_shutdown();
        self.state.abort_standby_sync();
        for task in &self.tasks {
            task.abort();
        }
        cleanup_runtime_files(&self.state.home, &self.state.daemon_epoch);
    }
}

fn delete_session_jsonl(home: &Path, session_id: &str) -> bool {
    let sessions_dir = home.join("sessions");
    let Ok(rd) = std::fs::read_dir(&sessions_dir) else {
        return false;
    };
    let suffix = format!("-{session_id}.jsonl");
    let exact = format!("{session_id}.jsonl");
    let mut removed = false;
    for entry in rd.filter_map(Result::ok) {
        let path = entry.path();
        if path.extension().and_then(std::ffi::OsStr::to_str) != Some("jsonl") || !path.is_file() {
            continue;
        }
        let file_name = entry.file_name();
        let name = file_name.to_string_lossy();
        let name_matches = name == exact || name.ends_with(&suffix);
        let id_matches = name_matches
            || zycode_protocol::list_persisted_sessions(home, None, 0)
                .iter()
                .any(|s| s.session_id == session_id)
                && std::fs::read_to_string(&path)
                    .ok()
                    .and_then(|raw| raw.lines().next().map(str::to_owned))
                    .and_then(|first| serde_json::from_str::<Value>(&first).ok())
                    .and_then(|v| v.get("id").and_then(Value::as_str).map(str::to_owned))
                    .as_deref()
                    == Some(session_id);
        if (name_matches || id_matches) && std::fs::remove_file(&path).is_ok() {
            removed = true;
        }
    }
    removed
}

fn spawn_handoff_open(req: HandoffOpenRequest) -> Result<bool, RpcError> {
    use std::process::{Command, Stdio};

    let raw_root = Path::new(&req.path);
    if !raw_root.is_dir() {
        return Err(RpcError::new(
            error_codes::INVALID_PARAMS,
            format!("workspace directory does not exist: {}", req.path),
        ));
    }
    let canon_root = dunce::canonicalize(raw_root)
        .map_err(|e| RpcError::new(error_codes::INVALID_PARAMS, e.to_string()))?;

    let resolved_file: Option<PathBuf> = if let Some(ref f) = req.file {
        let trimmed = f.trim();
        if trimmed.is_empty() || trimmed.contains('\0') {
            return Err(RpcError::new(
                error_codes::INVALID_PARAMS,
                "invalid file path for handoff",
            ));
        }
        let p = Path::new(trimmed);
        if p.components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(RpcError::new(
                error_codes::INVALID_PARAMS,
                "handoff file path must not contain '..'",
            ));
        }
        let candidate = if p.is_absolute() {
            p.to_path_buf()
        } else {
            canon_root.join(p)
        };
        let canon_file = dunce::canonicalize(&candidate).unwrap_or(candidate);
        if p.is_relative() && !canon_file.starts_with(&canon_root) {
            return Err(RpcError::new(
                error_codes::INVALID_PARAMS,
                "handoff file path escapes workspace root",
            ));
        }
        Some(canon_file)
    } else {
        None
    };

    let target = req.target.trim().to_ascii_lowercase();
    let spawn_detached = |prog: &str, args: &[String]| -> Result<(), std::io::Error> {
        let mut cmd = Command::new(prog);
        cmd.args(args)
            .current_dir(&canon_root)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        cmd.spawn().map(|_| ())
    };

    match target.as_str() {
        "terminal" => {
            #[cfg(target_os = "macos")]
            {
                let args = vec![
                    "-a".to_owned(),
                    "Terminal".to_owned(),
                    canon_root.to_string_lossy().into_owned(),
                ];
                spawn_detached("open", &args)
                    .map_err(|e| RpcError::new(error_codes::INTERNAL_ERROR, e.to_string()))?;
                Ok(true)
            }
            #[cfg(target_os = "linux")]
            {
                let root_str = canon_root.to_string_lossy().into_owned();
                let candidates: &[(&str, Vec<String>)] = &[
                    ("x-terminal-emulator", vec![]),
                    (
                        "gnome-terminal",
                        vec![format!("--working-directory={root_str}")],
                    ),
                    ("konsole", vec!["--workdir".to_owned(), root_str.clone()]),
                    (
                        "alacritty",
                        vec!["--working-directory".to_owned(), root_str.clone()],
                    ),
                    ("kitty", vec!["--directory".to_owned(), root_str.clone()]),
                    (
                        "xfce4-terminal",
                        vec![format!("--working-directory={root_str}")],
                    ),
                    ("xterm", vec![]),
                ];
                for (prog, args) in candidates {
                    if spawn_detached(prog, args).is_ok() {
                        return Ok(true);
                    }
                }
                Err(RpcError::new(
                    error_codes::INTERNAL_ERROR,
                    "no supported terminal emulator found on PATH",
                ))
            }
            #[cfg(windows)]
            {
                let root_str = canon_root.to_string_lossy().into_owned();
                if spawn_detached("wt", &["-d".to_owned(), root_str.clone()]).is_ok() {
                    return Ok(true);
                }
                spawn_detached(
                    "cmd",
                    &[
                        "/c".to_owned(),
                        "start".to_owned(),
                        String::new(),
                        "/D".to_owned(),
                        root_str,
                    ],
                )
                .map_err(|e| RpcError::new(error_codes::INTERNAL_ERROR, e.to_string()))?;
                Ok(true)
            }
            #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
            {
                Err(RpcError::new(
                    error_codes::INTERNAL_ERROR,
                    "terminal handoff unsupported on this OS",
                ))
            }
        }
        "finder" | "file_manager" | "files" => {
            let root_arg = vec![canon_root.to_string_lossy().into_owned()];
            #[cfg(target_os = "macos")]
            let prog = "open";
            #[cfg(target_os = "linux")]
            let prog = "xdg-open";
            #[cfg(windows)]
            let prog = "explorer";
            #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
            let prog = "xdg-open";
            spawn_detached(prog, &root_arg)
                .map_err(|e| RpcError::new(error_codes::INTERNAL_ERROR, e.to_string()))?;
            Ok(true)
        }
        _ => {
            // IDE handoff (`vscode`, `cursor`, `zed`, or auto-detect).
            let ide = req
                .ide
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_ascii_lowercase);
            let candidates: Vec<&str> = match ide.as_deref() {
                Some("cursor") => vec!["cursor"],
                Some("zed") => vec!["zed"],
                Some("code") | Some("vscode") => vec!["code"],
                Some(other) => {
                    return Err(RpcError::new(
                        error_codes::INVALID_PARAMS,
                        format!("unsupported IDE handoff target: {other}"),
                    ));
                }
                None => vec!["code", "cursor", "zed"],
            };
            let goto_spec = resolved_file.as_ref().map(|f| {
                let s = f.to_string_lossy().into_owned();
                if let Some(line) = req.line {
                    format!("{s}:{line}")
                } else {
                    s
                }
            });
            for prog in candidates {
                let mut args = vec![canon_root.to_string_lossy().into_owned()];
                if let Some(ref target_file) = goto_spec {
                    if prog == "zed" {
                        args.push(target_file.clone());
                    } else {
                        args.push("-g".to_owned());
                        args.push(target_file.clone());
                    }
                }
                if spawn_detached(prog, &args).is_ok() {
                    return Ok(true);
                }
            }
            Err(RpcError::new(
                error_codes::INTERNAL_ERROR,
                "no supported IDE CLI ('code', 'cursor', or 'zed') found on PATH",
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn free_port() -> u16 {
        let probe = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        probe.local_addr().unwrap().port()
    }

    /// Review of PR 167, finding 3: the AHP endpoint listens on the loopback address only,
    /// whichever way its port is chosen.
    #[tokio::test]
    async fn the_ahp_listener_binds_the_loopback_address_only() {
        let home = tempfile::tempdir().unwrap();
        let explicit = free_port();
        let listener = bind_ahp_listener(home.path(), explicit, true)
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        assert!(addr.ip().is_loopback() && addr.port() == explicit, "{addr}");
        drop(listener);

        let remembered = free_port();
        crate::lifecycle::remember_ahp_port(home.path(), remembered).unwrap();
        let listener = bind_ahp_listener(home.path(), 0, false).await.unwrap();
        let addr = listener.local_addr().unwrap();
        assert!(
            addr.ip().is_loopback() && addr.port() == remembered,
            "{addr}"
        );

        // The remembered port is taken now: the OS gives one.
        let other = bind_ahp_listener(home.path(), 0, false).await.unwrap();
        let addr = other.local_addr().unwrap();
        assert!(
            addr.ip().is_loopback() && addr.port() != remembered,
            "{addr}"
        );
    }
}
