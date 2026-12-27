//! Pluggable Agent Engine layer: `PythonAcpWorker` (driving `pi-python` / `zycode-agent` over ACP stdio)
//! plus `MockWorker` for deterministic in-process daemon tests.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Weak};

use serde_json::{Value, json};
use thiserror::Error;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{Mutex, oneshot};
use zycode_protocol::{
    ApprovalKind, ApprovalOption, BtwResponse, CommittedMessage, ContextUsage, FileDiff,
    MessageAttachment, ModelChoice, PromptAttachment, SessionEventKind, SessionStatus,
    SlashCommand, SteerResponse, TokenUsage, ToolCallRecord, collect_referenced_secret_envs,
    mcp_config_path,
};

use crate::lifecycle::now_unix_ms;

/// Most text (before and after together) that one reported file change may carry.
const MAX_DIFF_BYTES: usize = 1024 * 1024;
use crate::session_bus::SessionBus;

#[derive(Debug, Error)]
pub enum EngineError {
    #[error("failed to spawn the ACP worker: {0}")]
    Spawn(String),
    #[error("ACP worker closed unexpectedly")]
    Closed,
    #[error("ACP error ({code}): {message}")]
    Rpc { code: i32, message: String },
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
}

/// The agent that runs a session (`engine = "python" | "rust"`, roadmap §4.1). Both are stdio
/// ACP agents that read the same home and session files, so the daemon drives them with the
/// same [`PythonAcpWorker`]; only the program differs. `mock` is not one of them: it is the
/// in-process [`MockWorker`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Engine {
    /// `pi-python` (`zycode-agent` or `python -m pi_agent_cli`).
    #[default]
    Python,
    /// `pi-rust`, the Rust port of the agent.
    Rust,
}

impl Engine {
    /// The names a client may send in `engine`.
    pub const NAMES: &'static str = "python, rust or mock";

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Python => "python",
            Self::Rust => "rust",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "python" => Some(Self::Python),
            "rust" => Some(Self::Rust),
            _ => None,
        }
    }
}

/// The environment variable that names the `pi-rust` binary (as `ZYCODE_AGENT_BIN` names the
/// Python agent).
pub const RUST_AGENT_BIN_ENV: &str = "ZYCODE_RUST_AGENT_BIN";

/// Configuration specifying how `zycode-daemon` starts an ACP worker (`pi-python` or
/// `pi-rust`).
#[derive(Debug, Clone)]
pub struct PythonWorkerConfig {
    pub program: String,
    pub args: Vec<String>,
    pub extra_env: Vec<(String, String)>,
}

/// Set to `1` on a warm standby child only ([`PreparedPythonChild::spawn_standby`]). Such a child
/// waits for a session, and the agent can use that time: `pi-python` imports the LLM SDK of its
/// model in the background, so the first prompt does not wait for it. A child that is started
/// for a session at once does not get it, even from the environment of the daemon or from
/// `PythonWorkerConfig::extra_env`.
pub const WARM_STANDBY_ENV: &str = "ZYCODE_WARM_STANDBY";

/// Plan mode of the agent. It is on top of a permission mode; the daemon keeps it in
/// `SessionMeta::permission_mode`, as the agent lists it.
pub const PLAN_MODE: &str = "plan";
/// The permission mode that runs every action with no question. It needs a trusted folder.
pub const ALWAYS_APPROVE: &str = "always-approve";
/// Leaves Plan mode and keeps the permission mode under it (a value for a change only).
const LEAVE_PLAN_MODE: &str = "default";
const VALID_PERMISSION_MODES: &[&str] = &["ask", "auto", ALWAYS_APPROVE, PLAN_MODE];
const VALID_THINKING_LEVELS: &[&str] = &["max", "xhigh", "high", "medium", "low", "minimal", "off"];
/// The models the mock engine offers, `(id, name)`.
const MOCK_MODELS: &[(&str, &str)] = &[("mock-small", "Mock small"), ("mock-large", "Mock large")];
/// What an ACP agent tells right after `session/new`, for the mock engine: its models,
/// thinking levels and slash commands. Set in the session's first meta, so the mock emits
/// no events for it. It sets no current model (`meta.model` stays `None`, as before the AHP
/// host): the desktop app shows the session's model before the configured one, and its
/// E2E test expects the configured one after the setup wizard.
pub fn mock_agent_options(meta: &mut zycode_protocol::SessionMeta) {
    meta.models = MOCK_MODELS
        .iter()
        .map(|(id, name)| ModelChoice {
            id: (*id).to_owned(),
            name: (*name).to_owned(),
        })
        .collect();
    meta.thinking_levels = VALID_THINKING_LEVELS
        .iter()
        .map(|l| (*l).to_owned())
        .collect();
    meta.commands = MOCK_COMMANDS
        .iter()
        .map(|(name, description)| SlashCommand {
            name: (*name).to_owned(),
            description: (*description).to_owned(),
        })
        .collect();
}

/// The slash commands the mock engine offers, `(name, description)`.
const MOCK_COMMANDS: &[(&str, &str)] = &[
    ("approve", "Ask about a shell command"),
    ("compact", "Compact the conversation"),
];

impl PythonWorkerConfig {
    /// Discover `zycode-agent` or `pi_agent_cli` Python interpreter in priority order:
    /// `ZYCODE_AGENT_BIN` > sibling `zycode-agent` binary > `PI_PYTHON` / `PI_E2E_PYTHON`
    /// > dev-only checkout `.venv` derived strictly from `current_exe()` inside `crates/target/`
    /// > `python3` (`python` on Windows) from `PATH`.
    ///
    /// Security (Item 9): NEVER searches `current_dir()` or its parent directories for `.venv`,
    /// and NEVER bakes in `CARGO_MANIFEST_DIR`, so launching the daemon from an untrusted repo
    /// cannot execute that repository's Python interpreter.
    pub fn discover() -> Self {
        let exe = std::env::current_exe().ok();
        Self::discover_for_exe(exe.as_deref())
    }

    pub fn discover_for_exe(exe_path: Option<&Path>) -> Self {
        if let Ok(bin) = std::env::var("ZYCODE_AGENT_BIN")
            && !bin.trim().is_empty()
        {
            return Self {
                program: bin.trim().to_owned(),
                args: Vec::new(),
                extra_env: Vec::new(),
            };
        }

        let agent_bin_name = if cfg!(windows) {
            "zycode-agent.exe"
        } else {
            "zycode-agent"
        };
        if let Some(dir) = exe_path.and_then(Path::parent) {
            let sibling = dir.join(agent_bin_name);
            if sibling.is_file() {
                return Self {
                    program: sibling.to_string_lossy().into_owned(),
                    args: Vec::new(),
                    extra_env: Vec::new(),
                };
            }
        }

        for var in ["PI_PYTHON", "PI_E2E_PYTHON"] {
            if let Ok(py) = std::env::var(var)
                && !py.trim().is_empty()
            {
                return Self {
                    program: py.trim().to_owned(),
                    args: vec!["-m".to_owned(), "pi_agent_cli".to_owned()],
                    extra_env: Vec::new(),
                };
            }
        }

        if let Some(venv_py) = exe_path.and_then(dev_monorepo_venv_from_exe) {
            return Self {
                program: venv_py.to_string_lossy().into_owned(),
                args: vec!["-m".to_owned(), "pi_agent_cli".to_owned()],
                extra_env: Vec::new(),
            };
        }

        Self {
            program: if cfg!(windows) { "python" } else { "python3" }.to_owned(),
            args: vec!["-m".to_owned(), "pi_agent_cli".to_owned()],
            extra_env: Vec::new(),
        }
    }
}

impl PythonWorkerConfig {
    /// Discover the `pi-rust` agent: `ZYCODE_RUST_AGENT_BIN` > a `pi-rust` binary next to the
    /// daemon > `pi-rust` from `PATH`. As for [`PythonWorkerConfig::discover`], never the
    /// current directory: a daemon started in an untrusted repository must not run that
    /// repository's program.
    pub fn discover_rust() -> Self {
        let exe = std::env::current_exe().ok();
        Self::discover_rust_for_exe(exe.as_deref())
    }

    pub fn discover_rust_for_exe(exe_path: Option<&Path>) -> Self {
        let program = |program: String| Self {
            program,
            args: Vec::new(),
            extra_env: Vec::new(),
        };
        if let Ok(bin) = std::env::var(RUST_AGENT_BIN_ENV)
            && !bin.trim().is_empty()
        {
            return program(bin.trim().to_owned());
        }
        let name = format!("pi-rust{}", std::env::consts::EXE_SUFFIX);
        if let Some(dir) = exe_path.and_then(Path::parent) {
            let sibling = dir.join(&name);
            if sibling.is_file() {
                return program(sibling.to_string_lossy().into_owned());
            }
        }
        program("pi-rust".to_owned())
    }

    /// Whether [`Self::program`] names a file that is there: the path itself, or for a bare
    /// name a file of that name in a folder of `PATH`. It does not start the program.
    pub fn program_exists(&self) -> bool {
        let program = Path::new(&self.program);
        if program.components().count() > 1 {
            return program.is_file();
        }
        let name = format!("{}{}", self.program, std::env::consts::EXE_SUFFIX);
        std::env::var_os("PATH").is_some_and(|path| {
            std::env::split_paths(&path)
                .any(|dir| dir.join(&self.program).is_file() || dir.join(&name).is_file())
        })
    }
}

/// Only when the running executable itself lives inside `<checkout>/crates/target/<profile>/...`
/// (local Cargo dev/test run), locate `<checkout>/.venv` after confirming `<checkout>/packages/pi-agent-cli`.
fn dev_monorepo_venv_from_exe(exe_path: &Path) -> Option<PathBuf> {
    let venv_rel = if cfg!(windows) {
        ".venv/Scripts/python.exe"
    } else {
        ".venv/bin/python"
    };
    let mut cur = exe_path.parent()?;
    while let Some(parent) = cur.parent() {
        if cur.file_name().and_then(|n| n.to_str()) == Some("target")
            && parent.file_name().and_then(|n| n.to_str()) == Some("crates")
            && let Some(repo_root) = parent.parent()
            && repo_root.join("packages").join("pi-agent-cli").is_dir()
        {
            let candidate = repo_root.join(venv_rel);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        cur = parent;
    }
    None
}

/// Runtime backend driving a single session inside `zycode-daemon`.
pub enum SessionWorker {
    Python(Arc<PythonAcpWorker>),
    Mock(Arc<MockWorker>),
}

/// Sent when a prompt's turn has begun: a `cancel` from then on applies to it.
pub type TurnStarted = oneshot::Sender<()>;

impl SessionWorker {
    pub async fn submit_prompt(&self, text: String) -> Result<String, EngineError> {
        self.submit_prompt_with(text, None).await
    }

    /// `submit_prompt`, and tell `started` when the turn has begun (before it ends): a
    /// client that cancels right after its prompt waits for this, so the cancel is not
    /// lost before the turn exists.
    pub async fn submit_prompt_with(
        &self,
        text: String,
        started: Option<TurnStarted>,
    ) -> Result<String, EngineError> {
        self.submit_prompt_with_attachments(text, Vec::new(), started)
            .await
    }

    pub async fn submit_prompt_with_attachments(
        &self,
        text: String,
        attachments: Vec<PromptAttachment>,
        started: Option<TurnStarted>,
    ) -> Result<String, EngineError> {
        match self {
            Self::Python(w) => {
                w.submit_prompt_with_attachments(text, attachments, started)
                    .await
            }
            Self::Mock(w) => {
                w.submit_prompt_with_attachments(text, attachments, started)
                    .await
            }
        }
    }

    pub async fn cancel(&self) -> Result<(), EngineError> {
        match self {
            Self::Python(w) => w.cancel().await,
            Self::Mock(w) => w.cancel().await,
        }
    }

    pub async fn steer(
        &self,
        steer_id: String,
        text: String,
    ) -> Result<SteerResponse, EngineError> {
        self.steer_with_attachments(steer_id, text, Vec::new())
            .await
    }

    pub async fn steer_with_attachments(
        &self,
        steer_id: String,
        text: String,
        attachments: Vec<PromptAttachment>,
    ) -> Result<SteerResponse, EngineError> {
        match self {
            Self::Python(w) => w.steer_with_attachments(steer_id, text, attachments).await,
            Self::Mock(w) => w.steer_with_attachments(steer_id, text, attachments).await,
        }
    }

    pub async fn ask_btw(
        &self,
        btw_id: String,
        text: String,
        history: Vec<Value>,
    ) -> Result<BtwResponse, EngineError> {
        match self {
            Self::Python(w) => w.ask_btw(btw_id, text, history).await,
            Self::Mock(w) => w.ask_btw(btw_id, text, history).await,
        }
    }

    pub async fn cancel_btw(&self, btw_id: String) -> Result<bool, EngineError> {
        match self {
            Self::Python(w) => w.cancel_btw(btw_id).await,
            Self::Mock(w) => w.cancel_btw(btw_id).await,
        }
    }

    pub async fn delete_session(&self) -> Result<(), EngineError> {
        match self {
            Self::Python(w) => w.delete_session().await,
            Self::Mock(w) => w.delete_session().await,
        }
    }

    pub async fn compact(&self, instructions: Option<String>) -> Result<String, EngineError> {
        match self {
            Self::Python(w) => w.compact(instructions).await,
            Self::Mock(w) => w.compact(instructions).await,
        }
    }

    /// The session's context, part by part (`X13`, `pi/session/context`). `count` is `None`
    /// or `"local"` for the local count, `"provider"` for the provider's count. The result is
    /// the agent's result, unchanged.
    pub async fn context_breakdown(&self, count: Option<String>) -> Result<Value, EngineError> {
        match self {
            Self::Python(w) => w.context_breakdown(count).await,
            Self::Mock(w) => w.context_breakdown(count).await,
        }
    }

    /// Open the page of a tool call (`X17`). The mock engine has none.
    pub async fn open_mcp_app(
        &self,
        req: &zycode_protocol::McpAppOpenRequest,
    ) -> Result<zycode_protocol::McpAppOpenResponse, EngineError> {
        match self {
            Self::Python(w) => w.open_mcp_app(req).await,
            Self::Mock(_) => Err(no_mcp_apps()),
        }
    }

    pub async fn close_mcp_app(&self, app_id: &str) -> Result<bool, EngineError> {
        match self {
            Self::Python(w) => w.close_mcp_app(app_id).await,
            Self::Mock(_) => Err(no_mcp_apps()),
        }
    }

    pub async fn set_permission_mode(&self, mode: String) -> Result<String, EngineError> {
        match self {
            Self::Python(w) => w.set_permission_mode(mode).await,
            Self::Mock(w) => w.set_permission_mode(mode).await,
        }
    }

    /// Change the permission mode and keep Plan mode on, if it is on.
    pub async fn set_base_permission_mode(&self, mode: String) -> Result<String, EngineError> {
        match self {
            Self::Python(w) => w.set_base_permission_mode(mode).await,
            Self::Mock(w) => match w.bus.permission_mode().await.as_str() {
                PLAN_MODE => Ok(PLAN_MODE.to_owned()),
                _ => w.set_permission_mode(mode).await,
            },
        }
    }

    pub async fn set_thinking_level(&self, level: String) -> Result<String, EngineError> {
        match self {
            Self::Python(w) => w.set_thinking_level(level).await,
            Self::Mock(w) => w.set_thinking_level(level).await,
        }
    }

    pub async fn set_model(&self, model: String) -> Result<String, EngineError> {
        match self {
            Self::Python(w) => w.set_model(model).await,
            Self::Mock(w) => w.set_model(model).await,
        }
    }
}

// ---------------------------------------------------------------------------
// PythonAcpWorker — real stdio ACP child (`pi_agent_cli` / `zycode-agent`)
// ---------------------------------------------------------------------------

type PendingAcpMap = Arc<Mutex<HashMap<i64, oneshot::Sender<Result<Value, EngineError>>>>>;

struct TurnGuard(Arc<AtomicBool>);

impl Drop for TurnGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigFingerprint {
    agent_toml: Option<Vec<u8>>,
    /// `config.toml`, which the agent reads in place of a missing `agent.toml` (`load_config`).
    legacy_config_toml: Option<Vec<u8>>,
    local_env: Option<Vec<u8>>,
    mcp_json: Option<Vec<u8>>,
}

pub fn config_fingerprint(home: &Path) -> ConfigFingerprint {
    let agent_toml = std::fs::read(home.join("agent.toml")).ok();
    let legacy_config_toml = if agent_toml.is_none() {
        std::fs::read(home.join("config.toml")).ok()
    } else {
        None
    };
    ConfigFingerprint {
        agent_toml,
        legacy_config_toml,
        local_env: std::fs::read(home.join("local.env")).ok(),
        mcp_json: std::fs::read(mcp_config_path(home)).ok(),
    }
}

#[derive(Default)]
struct ReplayAccumulator {
    text: String,
    thinking: String,
    tool_calls: Vec<ToolCallRecord>,
    pending_user: Option<CommittedMessage>,
    pending_user_has_text: bool,
}

fn approx_base64_size_bytes(data: &str) -> u64 {
    let trimmed = data.trim().trim_end_matches('=');
    ((trimmed.len() * 3) / 4) as u64
}

fn summarize_attachments(attachments: &[PromptAttachment]) -> Vec<MessageAttachment> {
    attachments
        .iter()
        .map(|att| MessageAttachment {
            kind: att.kind.clone(),
            mime_type: att.mime_type.clone(),
            name: att.name.clone(),
            size_bytes: Some(approx_base64_size_bytes(&att.data)),
        })
        .collect()
}

async fn flush_replay_user(acc: &mut ReplayAccumulator, bus: &SessionBus) {
    acc.pending_user_has_text = false;
    if let Some(user_msg) = acc.pending_user.take() {
        bus.emit(SessionEventKind::MessageCommitted { message: user_msg })
            .await;
    }
}

async fn flush_replay_assistant(acc: &mut ReplayAccumulator, bus: &SessionBus) {
    if acc.text.is_empty() && acc.thinking.is_empty() && acc.tool_calls.is_empty() {
        return;
    }
    let text = std::mem::take(&mut acc.text);
    let thinking = std::mem::take(&mut acc.thinking);
    let tool_calls = std::mem::take(&mut acc.tool_calls);
    bus.emit(SessionEventKind::MessageCommitted {
        message: CommittedMessage {
            id: format!("hist-a-{}", uuid::Uuid::now_v7()),
            role: "assistant".to_owned(),
            text,
            thinking: (!thinking.is_empty()).then_some(thinking),
            timestamp_ms: now_unix_ms(),
            tool_calls,
            ..Default::default()
        },
    })
    .await;
}

/// Spawned and ACP-`initialize`d child process ready to bind to a session via `session/new` or `session/load`.
pub struct PreparedPythonChild {
    home: PathBuf,
    stdin: Mutex<ChildStdin>,
    pending: PendingAcpMap,
    btw_buffers: Arc<Mutex<HashMap<String, String>>>,
    /// Steers sent to the agent whose answer has not arrived, by steer id. See
    /// [`SteersInFlight`].
    steers_in_flight: SteersInFlight,
    in_turn: Arc<AtomicBool>,
    next_id: AtomicI64,
    child: Mutex<Child>,
    bus_slot: Arc<Mutex<Option<Arc<SessionBus>>>>,
    worker_ref: Arc<Mutex<Option<Weak<PythonAcpWorker>>>>,
    replay_acc: Arc<Mutex<ReplayAccumulator>>,
    stderr_tail: Arc<Mutex<VecDeque<String>>>,
    exited: Arc<AtomicBool>,
    config_fp: ConfigFingerprint,
}

impl PreparedPythonChild {
    pub async fn spawn_and_initialize(
        cfg: &PythonWorkerConfig,
        home: &Path,
    ) -> Result<Self, EngineError> {
        Self::spawn(cfg, home, false).await
    }

    /// [`Self::spawn_and_initialize`] for a warm standby: the child also gets
    /// [`WARM_STANDBY_ENV`].
    pub async fn spawn_standby(cfg: &PythonWorkerConfig, home: &Path) -> Result<Self, EngineError> {
        Self::spawn(cfg, home, true).await
    }

    async fn spawn(
        cfg: &PythonWorkerConfig,
        home: &Path,
        standby: bool,
    ) -> Result<Self, EngineError> {
        let _ = std::fs::create_dir_all(home);
        let config_fp = config_fingerprint(home);
        let secret_envs = collect_referenced_secret_envs(home);
        let resolved_secrets = crate::keychain::load_secrets_for_env_names(home, &secret_envs);

        let mut cmd = Command::new(&cfg.program);
        cmd.args(&cfg.args)
            .current_dir(home)
            .env("ZYCODE_HOME", home)
            .env("PI_HOME", home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        {
            // CREATE_NO_WINDOW (0x08000000): avoid flashing a console window for console-subsystem zycode-agent.exe / python.exe.
            cmd.creation_flags(0x0800_0000);
        }
        for (k, v) in resolved_secrets {
            cmd.env(k, v);
        }
        for (k, v) in &cfg.extra_env {
            cmd.env(k, v);
        }
        if standby {
            cmd.env(WARM_STANDBY_ENV, "1");
        } else {
            cmd.env_remove(WARM_STANDBY_ENV);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| EngineError::Spawn(format!("{}: {e}", cfg.program)))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| EngineError::Spawn("missing child stdin".to_owned()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| EngineError::Spawn("missing child stdout".to_owned()))?;
        let stderr = child.stderr.take();

        let stderr_tail: Arc<Mutex<VecDeque<String>>> =
            Arc::new(Mutex::new(VecDeque::with_capacity(24)));
        if let Some(stderr_pipe) = stderr {
            let tail_buf = Arc::clone(&stderr_tail);
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr_pipe).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let mut guard = tail_buf.lock().await;
                    if guard.len() >= 24 {
                        guard.pop_front();
                    }
                    guard.push_back(line);
                }
            });
        }

        let pending: PendingAcpMap = Arc::new(Mutex::new(HashMap::new()));
        let btw_buffers: Arc<Mutex<HashMap<String, String>>> = Arc::new(Mutex::new(HashMap::new()));
        let steers_in_flight: SteersInFlight = Arc::new(Mutex::new(HashMap::new()));
        let in_turn = Arc::new(AtomicBool::new(false));
        let replay_acc: Arc<Mutex<ReplayAccumulator>> =
            Arc::new(Mutex::new(ReplayAccumulator::default()));
        let bus_slot: Arc<Mutex<Option<Arc<SessionBus>>>> = Arc::new(Mutex::new(None));
        let worker_ref: Arc<Mutex<Option<Weak<PythonAcpWorker>>>> = Arc::new(Mutex::new(None));
        let exited = Arc::new(AtomicBool::new(false));

        let reader_worker = Arc::clone(&worker_ref);
        let reader_pending = Arc::clone(&pending);
        let reader_btw = Arc::clone(&btw_buffers);
        let reader_bus_slot = Arc::clone(&bus_slot);
        let reader_in_turn = Arc::clone(&in_turn);
        let reader_replay_acc = Arc::clone(&replay_acc);
        let reader_exited = Arc::clone(&exited);
        let reader_steers = Arc::clone(&steers_in_flight);
        // The last progress text of each running tool that is not `bash` (`progress_delta`).
        let reader_tool_progress: Arc<Mutex<HashMap<String, String>>> =
            Arc::new(Mutex::new(HashMap::new()));
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if line.trim().is_empty() {
                    continue;
                }
                let Ok(frame) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                // Response to our outbound request
                if frame.get("method").is_none()
                    && let Some(id) = frame.get("id").and_then(Value::as_i64)
                {
                    if let Some(tx) = reader_pending.lock().await.remove(&id) {
                        if let Some(err) = frame.get("error") {
                            let code =
                                err.get("code").and_then(Value::as_i64).unwrap_or(-32603) as i32;
                            let msg = err
                                .get("message")
                                .and_then(Value::as_str)
                                .unwrap_or("ACP error")
                                .to_owned();
                            let _ = tx.send(Err(EngineError::Rpc { code, message: msg }));
                        } else {
                            let _ =
                                tx.send(Ok(frame.get("result").cloned().unwrap_or(Value::Null)));
                        }
                    }
                    continue;
                }

                // Inbound notification or server->client request
                if let Some(method) = frame.get("method").and_then(Value::as_str) {
                    let params = frame.get("params").cloned().unwrap_or(Value::Null);
                    if let Some(req_id) = frame.get("id").cloned() {
                        // Inbound request from agent (e.g. session/request_permission)
                        if method == "session/request_permission"
                            && let Some(w) =
                                reader_worker.lock().await.as_ref().and_then(Weak::upgrade)
                        {
                            let w_clone = Arc::clone(&w);
                            tokio::spawn(async move {
                                w_clone.handle_permission_request(req_id, params).await;
                            });
                        } else if is_elicitation_method(method)
                            && let Some(w) =
                                reader_worker.lock().await.as_ref().and_then(Weak::upgrade)
                        {
                            let w_clone = Arc::clone(&w);
                            tokio::spawn(async move {
                                w_clone.handle_elicitation_request(req_id, params).await;
                            });
                        }
                    } else if let Some(bus) = reader_bus_slot.lock().await.as_ref().cloned() {
                        handle_acp_notification(
                            method,
                            &params,
                            &bus,
                            &reader_btw,
                            &reader_in_turn,
                            &reader_replay_acc,
                            &reader_steers,
                            &reader_tool_progress,
                        )
                        .await;
                    }
                }
            }
            reader_exited.store(true, Ordering::SeqCst);
            // Clear any pending approvals and fail remaining RPC waiters when the child exits (Item 4).
            reader_in_turn.store(false, Ordering::SeqCst);
            let maybe_bus = reader_bus_slot.lock().await.as_ref().cloned();
            if let Some(bus) = &maybe_bus {
                bus.cancel_pending_approvals("cancelled").await;
                bus.cancel_pending_questions().await;
            }
            let had_pending_calls = {
                let mut map = reader_pending.lock().await;
                let had = !map.is_empty();
                for (_, tx) in map.drain() {
                    let _ = tx.send(Err(EngineError::Closed));
                }
                had
            };
            if !had_pending_calls
                && let Some(bus) = &maybe_bus
                && bus.is_busy().await
            {
                bus.emit(SessionEventKind::TurnFinished {
                    stop_reason: "error".to_owned(),
                })
                .await;
            }
        });

        let prepared = Self {
            home: home.to_path_buf(),
            stdin: Mutex::new(stdin),
            pending,
            btw_buffers,
            steers_in_flight,
            in_turn,
            next_id: AtomicI64::new(1),
            child: Mutex::new(child),
            bus_slot,
            worker_ref,
            replay_acc,
            stderr_tail,
            exited,
            config_fp,
        };

        // ACP initialize + negotiate X9 steer, X10 btw, X17 mcpApps, and X18 intelligentUi
        if let Err(err) = prepared
            .request(
                "initialize",
                json!({
                    "protocolVersion": 1,
                    "clientCapabilities": daemon_client_capabilities(),
                }),
            )
            .await
        {
            return Err(enrich_startup_error(err, &cfg.program, &prepared.stderr_tail).await);
        }

        Ok(prepared)
    }

    pub fn is_alive_for(&self, home: &Path) -> bool {
        !self.exited.load(Ordering::SeqCst) && self.config_fp == config_fingerprint(home)
    }

    pub async fn shutdown(&mut self) {
        let _ = self.child.lock().await.kill().await;
    }

    async fn send_frame(&self, frame: &Value) -> Result<(), EngineError> {
        let mut line = serde_json::to_string(frame)?;
        line.push('\n');
        let mut guard = self.stdin.lock().await;
        guard.write_all(line.as_bytes()).await?;
        guard.flush().await?;
        Ok(())
    }

    async fn request(&self, method: &str, params: Value) -> Result<Value, EngineError> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id, tx);
        let frame = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        if let Err(err) = self.send_frame(&frame).await {
            self.pending.lock().await.remove(&id);
            return Err(err);
        }
        rx.await.map_err(|_| EngineError::Closed)?
    }
}

pub struct PythonAcpWorker {
    session_id: String,
    bus: Arc<SessionBus>,
    stdin: Mutex<ChildStdin>,
    pending: PendingAcpMap,
    btw_buffers: Arc<Mutex<HashMap<String, String>>>,
    /// Steers sent to the agent whose answer has not arrived, by steer id. See
    /// [`SteersInFlight`].
    steers_in_flight: SteersInFlight,
    in_turn: Arc<AtomicBool>,
    /// A `cancel` came during the turn, maybe before its `session/prompt` was sent.
    cancel_requested: AtomicBool,
    /// Held while the prompt request is sent and while a cancel is recorded, so a cancel is
    /// either seen before the request (which is then not sent) or sent after it.
    prompt_gate: Mutex<()>,
    next_id: AtomicI64,
    /// See [`Self::opened_always_approve`].
    opened_always_approve: AtomicBool,
    _child: Mutex<Child>,
}

/// How [`PythonAcpWorker::from_prepared`] opens the session.
#[derive(Debug, Clone, Copy, Default)]
pub struct OpenOptions {
    /// `session/load` of a saved chat, not `session/new`.
    pub load_existing: bool,
    /// A remote client opens the session: it has no Plan mode (register item X7, `planMode`)
    /// and writes no `iui` views (X18, `intelligentUi`).
    pub no_plan: bool,
}

impl PythonAcpWorker {
    pub async fn start(
        cfg: &PythonWorkerConfig,
        home: &Path,
        cwd: &Path,
        session_id: String,
        bus: Arc<SessionBus>,
        initial_permission_mode: Option<&str>,
    ) -> Result<Arc<Self>, EngineError> {
        validate_initial_permission_mode(initial_permission_mode)?;
        let prepared = PreparedPythonChild::spawn_and_initialize(cfg, home).await?;
        Self::from_prepared(
            prepared,
            &cfg.program,
            cwd,
            session_id,
            bus,
            initial_permission_mode,
            OpenOptions::default(),
        )
        .await
    }

    pub async fn load(
        cfg: &PythonWorkerConfig,
        home: &Path,
        cwd: &Path,
        session_id: String,
        bus: Arc<SessionBus>,
        initial_permission_mode: Option<&str>,
    ) -> Result<Arc<Self>, EngineError> {
        validate_initial_permission_mode(initial_permission_mode)?;
        let prepared = PreparedPythonChild::spawn_and_initialize(cfg, home).await?;
        Self::from_prepared(
            prepared,
            &cfg.program,
            cwd,
            session_id,
            bus,
            initial_permission_mode,
            OpenOptions {
                load_existing: true,
                ..Default::default()
            },
        )
        .await
    }

    pub async fn from_prepared(
        prepared: PreparedPythonChild,
        program_name: &str,
        cwd: &Path,
        session_id: String,
        bus: Arc<SessionBus>,
        initial_permission_mode: Option<&str>,
        options: OpenOptions,
    ) -> Result<Arc<Self>, EngineError> {
        let OpenOptions {
            load_existing,
            no_plan,
        } = options;
        validate_initial_permission_mode(initial_permission_mode)?;
        if prepared.exited.load(Ordering::SeqCst) {
            return Err(enrich_startup_error(
                EngineError::Closed,
                program_name,
                &prepared.stderr_tail,
            )
            .await);
        }

        let mcp_servers = build_acp_mcp_servers(&prepared.home);
        let bus_slot = prepared.bus_slot;
        let worker_ref = prepared.worker_ref;
        let replay_acc = prepared.replay_acc;
        let stderr_tail = prepared.stderr_tail;

        let worker = Arc::new(Self {
            session_id: session_id.clone(),
            bus: Arc::clone(&bus),
            stdin: prepared.stdin,
            pending: prepared.pending,
            btw_buffers: prepared.btw_buffers,
            steers_in_flight: prepared.steers_in_flight,
            in_turn: prepared.in_turn,
            cancel_requested: AtomicBool::new(false),
            prompt_gate: Mutex::new(()),
            next_id: prepared.next_id,
            opened_always_approve: AtomicBool::new(false),
            _child: prepared.child,
        });

        *bus_slot.lock().await = Some(Arc::clone(&bus));
        *worker_ref.lock().await = Some(Arc::downgrade(&worker));

        // ACP session/new or session/load bound to daemon's chosen session_id.
        let cwd_str = dunce::canonicalize(cwd)
            .unwrap_or_else(|_| PathBuf::from(cwd))
            .to_string_lossy()
            .into_owned();
        let mut session_meta = serde_json::Map::new();
        if !load_existing {
            session_meta.insert("sessionId".to_owned(), json!(session_id));
        }
        if initial_permission_mode == Some("always-approve") {
            session_meta.insert("yoloMode".to_owned(), json!(true));
        } else if initial_permission_mode == Some("auto") {
            session_meta.insert("autoMode".to_owned(), json!(true));
        }
        if no_plan {
            session_meta.insert("planMode".to_owned(), json!(false));
            // X18: the daemon announces `iui` for all its clients, but the chat gateway cannot
            // draw a view, so a session that a remote client opens does not write one.
            session_meta.insert("intelligentUi".to_owned(), json!(false));
        }
        let open_resp = if load_existing {
            match worker
                .request(
                    "session/load",
                    json!({
                        "sessionId": session_id,
                        "cwd": cwd_str,
                        "mcpServers": mcp_servers,
                        "_meta": Value::Object(session_meta)
                    }),
                )
                .await
            {
                Ok(val) => val,
                Err(err) => return Err(enrich_startup_error(err, program_name, &stderr_tail).await),
            }
        } else {
            match worker
                .request(
                    "session/new",
                    json!({
                        "cwd": cwd_str,
                        "mcpServers": mcp_servers,
                        "_meta": Value::Object(session_meta)
                    }),
                )
                .await
            {
                Ok(val) => val,
                Err(err) => return Err(enrich_startup_error(err, program_name, &stderr_tail).await),
            }
        };

        if load_existing {
            let mut acc = replay_acc.lock().await;
            flush_replay_user(&mut acc, &bus).await;
            flush_replay_assistant(&mut acc, &bus).await;
        }

        apply_session_new_metadata(&open_resp, &bus).await;
        // The caller's own `ask` or `auto` replaces the mode below.
        if !matches!(initial_permission_mode, Some("ask" | "auto")) {
            worker
                .opened_always_approve
                .store(lists_always_approve(&open_resp), Ordering::SeqCst);
        }

        // If the caller explicitly requested a permission_mode (e.g. "ask" overriding agent.toml),
        // push it to the live ACP session so agent and SessionMeta stay strictly aligned (Item 5).
        if let Some(requested_mode) = initial_permission_mode {
            // A session that was planning goes on planning: the caller asks for the mode under it.
            if bus.permission_mode().await != requested_mode {
                worker
                    .set_base_permission_mode(requested_mode.to_owned())
                    .await?;
            }
        }

        Ok(worker)
    }

    /// Whether the session opened in `always-approve`, also when that is the mode under Plan
    /// mode. The caller did not choose `ask` or `auto`, so the mode can be the one of
    /// `agent.toml`, which the daemon sees only here.
    pub fn opened_always_approve(&self) -> bool {
        self.opened_always_approve.load(Ordering::SeqCst)
    }

    async fn send_frame(&self, frame: &Value) -> Result<(), EngineError> {
        let mut line = serde_json::to_string(frame)?;
        line.push('\n');
        let mut guard = self.stdin.lock().await;
        guard.write_all(line.as_bytes()).await?;
        guard.flush().await?;
        Ok(())
    }

    async fn request(&self, method: &str, params: Value) -> Result<Value, EngineError> {
        let rx = self.send_request(method, params).await?;
        rx.await.map_err(|_| EngineError::Closed)?
    }

    /// Send a request; the receiver gets its response.
    async fn send_request(
        &self,
        method: &str,
        params: Value,
    ) -> Result<oneshot::Receiver<Result<Value, EngineError>>, EngineError> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id, tx);
        let frame = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        if let Err(err) = self.send_frame(&frame).await {
            self.pending.lock().await.remove(&id);
            return Err(err);
        }
        Ok(rx)
    }

    async fn handle_permission_request(&self, req_id: Value, params: Value) {
        let request_id = format!("perm-{}", uuid::Uuid::now_v7());
        let tool_name = params
            .pointer("/toolCall/title")
            .and_then(Value::as_str)
            .unwrap_or("tool")
            .to_owned();
        let summary = params
            .pointer("/toolCall/rawInput")
            .map(ToString::to_string)
            .unwrap_or_else(|| tool_name.clone());
        let (kind, options) = classify_permission_request(&params);
        let origin = zycode_protocol::approval_origin_from_meta(params.pointer("/toolCall/_meta"));

        let (_env, rx) = self
            .bus
            .request_approval_with_origin(
                request_id,
                kind,
                tool_name,
                summary,
                params.clone(),
                options,
                origin,
            )
            .await;

        let decision = rx.await.unwrap_or_else(|_| "cancelled".to_owned());
        let outcome = resolve_permission_outcome(&decision, &params);

        let resp = json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": { "outcome": outcome }
        });
        let _ = self.send_frame(&resp).await;
    }

    /// A form question from the agent (`ask_user_question`): pass it to the attached clients
    /// that show questions. With none attached, answer "method not found", so the agent tells
    /// the model that the question could not be shown.
    async fn handle_elicitation_request(&self, req_id: Value, params: Value) {
        let request_id = format!("ask-{}", uuid::Uuid::now_v7());
        let resp = match self.bus.request_question(request_id, params).await {
            Some((_env, rx)) => {
                let result = rx
                    .await
                    .unwrap_or_else(|_| crate::session_bus::question_cancelled());
                json!({ "jsonrpc": "2.0", "id": req_id, "result": result })
            }
            None => json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": {
                    "code": zycode_protocol::error_codes::METHOD_NOT_FOUND,
                    "message": "no attached client shows form questions",
                },
            }),
        };
        let _ = self.send_frame(&resp).await;
    }

    pub async fn submit_prompt(
        &self,
        text: String,
        started: Option<TurnStarted>,
    ) -> Result<String, EngineError> {
        self.submit_prompt_with_attachments(text, Vec::new(), started)
            .await
    }

    pub async fn submit_prompt_with_attachments(
        &self,
        text: String,
        attachments: Vec<PromptAttachment>,
        started: Option<TurnStarted>,
    ) -> Result<String, EngineError> {
        {
            let _gate = self.prompt_gate.lock().await;
            self.in_turn.store(true, Ordering::SeqCst);
            // A cancel from before this turn does not apply to it.
            self.cancel_requested.store(false, Ordering::SeqCst);
        }
        let _turn_guard = TurnGuard(Arc::clone(&self.in_turn));
        if let Some(started) = started {
            let _ = started.send(());
        }
        self.bus
            .emit(SessionEventKind::SessionStatusChanged {
                status: SessionStatus::Busy,
            })
            .await;
        let display_text = if text.is_empty() && !attachments.is_empty() {
            format!("[{} attachment(s)]", attachments.len())
        } else {
            text.clone()
        };
        let msg_attachments = summarize_attachments(&attachments);
        self.bus
            .emit(SessionEventKind::MessageCommitted {
                message: CommittedMessage {
                    id: format!("u-{}", uuid::Uuid::now_v7()),
                    role: "user".to_owned(),
                    text: display_text,
                    timestamp_ms: now_unix_ms(),
                    attachments: msg_attachments,
                    ..Default::default()
                },
            })
            .await;

        let sent = {
            let _gate = self.prompt_gate.lock().await;
            if self.cancel_requested.swap(false, Ordering::SeqCst) {
                None
            } else {
                let prompt_blocks = build_acp_prompt_blocks(&text, &attachments);
                Some(
                    self.send_request(
                        "session/prompt",
                        json!({
                            "sessionId": self.session_id,
                            "prompt": prompt_blocks
                        }),
                    )
                    .await,
                )
            }
        };
        let result = match sent {
            // Cancelled before the agent got the prompt: the turn ends here.
            None => Ok(json!({ "stopReason": "cancelled" })),
            Some(Ok(rx)) => rx.await.map_err(|_| EngineError::Closed).and_then(|r| r),
            Some(Err(err)) => Err(err),
        };

        match result {
            Ok(val) => {
                let stop_reason = val
                    .get("stopReason")
                    .and_then(Value::as_str)
                    .unwrap_or("end_turn")
                    .to_owned();
                if let Some(usage) = val.get("usage").and_then(TokenUsage::from_acp) {
                    self.bus.emit(SessionEventKind::TurnUsage { usage }).await;
                }
                let snap = self.bus.snapshot().await;
                if let Some(inflight) = snap.in_flight_assistant {
                    let clean_text = if stop_reason == "cancelled" {
                        let trimmed = inflight.text.trim();
                        if trimmed == "Error: Operation aborted" {
                            String::new()
                        } else {
                            trimmed
                                .strip_suffix("Error: Operation aborted")
                                .map(str::trim_end)
                                .unwrap_or(&inflight.text)
                                .to_owned()
                        }
                    } else {
                        inflight.text
                    };
                    if !clean_text.is_empty() || !inflight.thinking.is_empty() {
                        self.bus
                            .emit(SessionEventKind::MessageCommitted {
                                message: CommittedMessage {
                                    id: format!("a-{}", uuid::Uuid::now_v7()),
                                    role: "assistant".to_owned(),
                                    text: clean_text,
                                    thinking: (!inflight.thinking.is_empty())
                                        .then_some(inflight.thinking),
                                    timestamp_ms: now_unix_ms(),
                                    ..Default::default()
                                },
                            })
                            .await;
                    }
                }
                self.bus
                    .emit(SessionEventKind::TurnFinished {
                        stop_reason: stop_reason.clone(),
                    })
                    .await;
                Ok(stop_reason)
            }
            Err(err) => {
                self.bus.cancel_pending_approvals("cancelled").await;
                self.bus
                    .emit(SessionEventKind::Error {
                        message: err.to_string(),
                    })
                    .await;
                self.bus
                    .emit(SessionEventKind::TurnFinished {
                        stop_reason: "error".to_owned(),
                    })
                    .await;
                Err(err)
            }
        }
    }

    pub async fn cancel(&self) -> Result<(), EngineError> {
        {
            let _gate = self.prompt_gate.lock().await;
            if self.in_turn.load(Ordering::SeqCst) {
                self.cancel_requested.store(true, Ordering::SeqCst);
            }
        }
        self.bus
            .emit(SessionEventKind::SessionStatusChanged {
                status: SessionStatus::Aborting,
            })
            .await;
        // Per ACP spec, answer all open session/request_permission requests with `cancelled`
        // and clear them from the daemon bus so stale approvals cannot block drain/idle exit.
        self.bus.cancel_pending_approvals("cancelled").await;
        self.bus.cancel_pending_questions().await;
        self.send_frame(&json!({
            "jsonrpc": "2.0",
            "method": "session/cancel",
            "params": { "sessionId": self.session_id }
        }))
        .await
    }

    pub async fn set_permission_mode(&self, mode: String) -> Result<String, EngineError> {
        if mode != LEAVE_PLAN_MODE {
            validate_initial_permission_mode(Some(&mode))?;
        }
        if mode == "always-approve" {
            // `session/set_mode` takes no `always-approve`; that is the ACP extension
            // notification `_pi/yolo_mode_changed` (matching `pi_agent_cli/agent.py`). It
            // changes only the mode under Plan mode, so Plan mode is left first.
            if self.bus.permission_mode().await == PLAN_MODE {
                self.request_mode(LEAVE_PLAN_MODE).await?;
            }
            self.notify_base_mode(&mode).await?;
        } else {
            self.request_mode(&mode).await?;
            if mode == LEAVE_PLAN_MODE {
                // The agent told the mode in an update before its answer.
                return Ok(self.bus.permission_mode().await);
            }
        }
        self.bus.set_permission_mode(mode.clone()).await;
        Ok(mode)
    }

    /// Change the permission mode and keep Plan mode on, if it is on.
    pub async fn set_base_permission_mode(&self, mode: String) -> Result<String, EngineError> {
        if self.bus.permission_mode().await != PLAN_MODE || mode == PLAN_MODE {
            return self.set_permission_mode(mode).await;
        }
        validate_initial_permission_mode(Some(&mode))?;
        self.notify_base_mode(&mode).await?;
        Ok(PLAN_MODE.to_owned())
    }

    /// ACP `session/set_mode`.
    async fn request_mode(&self, mode: &str) -> Result<Value, EngineError> {
        self.request(
            "session/set_mode",
            json!({ "sessionId": self.session_id, "modeId": mode }),
        )
        .await
    }

    /// `_pi/yolo_mode_changed`: the permission mode of the session, under Plan mode when that
    /// is on. The agent process has this one session.
    async fn notify_base_mode(&self, mode: &str) -> Result<(), EngineError> {
        self.send_frame(&json!({
            "jsonrpc": "2.0",
            "method": "_pi/yolo_mode_changed",
            "params": { "permission_mode": mode }
        }))
        .await
    }

    pub async fn set_thinking_level(&self, level: String) -> Result<String, EngineError> {
        if !VALID_THINKING_LEVELS.contains(&level.as_str()) {
            return Err(EngineError::Rpc {
                code: zycode_protocol::error_codes::INVALID_PARAMS,
                message: format!("unknown thinking level: {level}"),
            });
        }
        let resp = self
            .request(
                "session/set_config_option",
                json!({
                    "sessionId": self.session_id,
                    "configId": "thinking_level",
                    "value": level
                }),
            )
            .await?;
        if let Some(opts) = resp.get("configOptions").and_then(Value::as_array) {
            apply_config_options(opts, &self.bus).await;
        }
        self.bus.set_thinking_level(level.clone()).await;
        Ok(level)
    }

    /// ACP `session/set_config_option` with `configId: "model"`. The agent checks the id.
    pub async fn set_model(&self, model: String) -> Result<String, EngineError> {
        let resp = self
            .request(
                "session/set_config_option",
                json!({
                    "sessionId": self.session_id,
                    "configId": "model",
                    "value": model
                }),
            )
            .await?;
        if let Some(opts) = resp.get("configOptions").and_then(Value::as_array) {
            apply_config_options(opts, &self.bus).await;
        }
        self.bus.set_model(Some(model.clone())).await;
        Ok(model)
    }

    pub async fn steer(
        &self,
        steer_id: String,
        text: String,
    ) -> Result<SteerResponse, EngineError> {
        self.steer_with_attachments(steer_id, text, Vec::new())
            .await
    }

    pub async fn steer_with_attachments(
        &self,
        steer_id: String,
        text: String,
        attachments: Vec<PromptAttachment>,
    ) -> Result<SteerResponse, EngineError> {
        self.steers_in_flight
            .lock()
            .await
            .insert(steer_id.clone(), false);
        let prompt_blocks = build_acp_prompt_blocks(&text, &attachments);
        // ACP extension wire name carries leading underscore (`_pi/session/steer`, register X9).
        let answer = self
            .request(
                "_pi/session/steer",
                json!({
                    "sessionId": self.session_id,
                    "steerId": steer_id,
                    "prompt": prompt_blocks
                }),
            )
            .await;
        steer_answered(&self.steers_in_flight, &self.bus, steer_id, text, answer).await
    }

    pub async fn ask_btw(
        &self,
        btw_id: String,
        text: String,
        history: Vec<Value>,
    ) -> Result<BtwResponse, EngineError> {
        self.btw_buffers
            .lock()
            .await
            .insert(btw_id.clone(), String::new());
        // ACP extension wire name carries leading underscore (`_pi/session/btw`, register X10).
        let result = self
            .request(
                "_pi/session/btw",
                json!({
                    "sessionId": self.session_id,
                    "btwId": btw_id,
                    "prompt": [{ "type": "text", "text": text }],
                    "history": history,
                }),
            )
            .await;
        let streamed_text = self
            .btw_buffers
            .lock()
            .await
            .remove(&btw_id)
            .unwrap_or_default();
        let val = result?;
        let stop_reason = val
            .get("stopReason")
            .and_then(Value::as_str)
            .unwrap_or("end_turn")
            .to_owned();
        let error = val.get("error").and_then(Value::as_str).map(str::to_owned);
        let reply_text = if !streamed_text.is_empty() {
            streamed_text
        } else {
            val.get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned()
        };
        Ok(BtwResponse {
            btw_id,
            text: reply_text,
            stop_reason,
            error,
        })
    }

    pub async fn cancel_btw(&self, btw_id: String) -> Result<bool, EngineError> {
        let resp = self
            .request(
                "_pi/session/btw_cancel",
                json!({
                    "sessionId": self.session_id,
                    "btwId": btw_id,
                }),
            )
            .await?;
        let cancelled = resp
            .get("cancelled")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        Ok(cancelled)
    }

    pub async fn delete_session(&self) -> Result<(), EngineError> {
        let _ = self
            .request(
                "_pi/session/delete",
                json!({
                    "sessionId": self.session_id,
                }),
            )
            .await?;
        Ok(())
    }

    pub async fn compact(&self, instructions: Option<String>) -> Result<String, EngineError> {
        let cmd = match instructions
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(inst) => format!("/compact {inst}"),
            None => "/compact".to_owned(),
        };
        self.submit_prompt(cmd, None).await
    }

    /// `_pi/session/context` (register `X13`). An agent without it answers -32601.
    pub async fn context_breakdown(&self, count: Option<String>) -> Result<Value, EngineError> {
        let mut params = json!({ "sessionId": self.session_id });
        if let Some(count) = count {
            params["count"] = Value::String(count);
        }
        self.request("_pi/session/context", params).await
    }

    /// `_pi/session/mcp_app_open` (register `X17`).
    pub async fn open_mcp_app(
        &self,
        req: &zycode_protocol::McpAppOpenRequest,
    ) -> Result<zycode_protocol::McpAppOpenResponse, EngineError> {
        let mut params = json!({
            "sessionId": self.session_id,
            "toolCallId": req.tool_call_id,
            "browser": req.browser,
        });
        for (key, value) in [("theme", &req.theme), ("locale", &req.locale)] {
            if let Some(value) = value {
                params[key] = Value::String(value.clone());
            }
        }
        let answer = self.request("_pi/session/mcp_app_open", params).await?;
        Ok(serde_json::from_value(answer)?)
    }

    /// `_pi/session/mcp_app_close` (register `X17`). `false`: it was not open.
    pub async fn close_mcp_app(&self, app_id: &str) -> Result<bool, EngineError> {
        let params = json!({ "sessionId": self.session_id, "appId": app_id });
        let answer = self.request("_pi/session/mcp_app_close", params).await?;
        Ok(answer.get("closed").and_then(Value::as_bool) == Some(true))
    }
}

/// The answer of an engine with no pages of MCP tools (`X17`).
fn no_mcp_apps() -> EngineError {
    EngineError::Rpc {
        code: zycode_protocol::error_codes::METHOD_NOT_FOUND,
        message: "Method not found".to_owned(),
    }
}

fn build_acp_prompt_blocks(text: &str, attachments: &[PromptAttachment]) -> Vec<Value> {
    let mut blocks = Vec::new();
    if !text.is_empty() || attachments.is_empty() {
        blocks.push(json!({ "type": "text", "text": text }));
    }
    for att in attachments {
        if att.kind == "image" {
            blocks.push(json!({
                "type": "image",
                "mimeType": att.mime_type,
                "data": att.data,
            }));
        } else {
            let label = att.name.as_deref().unwrap_or("attachment");
            blocks.push(json!({
                "type": "text",
                "text": format!("[Attachment: {label}]\n{}", att.data),
            }));
        }
    }
    blocks
}

/// The ACP form question: `session/elicitation` (Rust schema) or `elicitation/create` (Python
/// SDK); both carry the same parameters.
fn is_elicitation_method(method: &str) -> bool {
    matches!(method, "session/elicitation" | "elicitation/create")
}

fn classify_permission_request(params: &Value) -> (ApprovalKind, Vec<ApprovalOption>) {
    let options: Vec<ApprovalOption> = params
        .get("options")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|o| {
                    let option_id = o.get("optionId").and_then(Value::as_str)?.to_owned();
                    let name = o
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or(&option_id)
                        .to_owned();
                    let kind = o
                        .get("kind")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    Some(ApprovalOption {
                        option_id,
                        name,
                        kind,
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let is_trust = options
        .iter()
        .any(|o| o.option_id == "trust-project" || o.option_id == "dont-trust-project")
        || params
            .pointer("/toolCall/toolCallId")
            .and_then(Value::as_str)
            .is_some_and(|id| id.starts_with("trust-"));

    let kind = if is_trust {
        ApprovalKind::ProjectTrust
    } else {
        ApprovalKind::ToolCall
    };
    (kind, options)
}

fn resolve_permission_outcome(decision: &str, params: &Value) -> Value {
    if decision == "cancelled" {
        return json!({ "outcome": "cancelled" });
    }
    let Some(opts) = params.get("options").and_then(Value::as_array) else {
        return json!({ "outcome": "cancelled" });
    };
    // Exact optionId match wins first (e.g. "trust-project", "dont-trust-project").
    if opts
        .iter()
        .any(|o| o.get("optionId").and_then(Value::as_str) == Some(decision))
    {
        return json!({ "outcome": "selected", "optionId": decision });
    }
    let find_option = |preferred: &[&str]| -> Option<String> {
        for wanted in preferred {
            if let Some(id) = opts.iter().find_map(|o| {
                let kind = o.get("kind").and_then(Value::as_str).unwrap_or("");
                if kind == *wanted {
                    o.get("optionId").and_then(Value::as_str).map(str::to_owned)
                } else {
                    None
                }
            }) {
                return Some(id);
            }
        }
        None
    };

    match decision {
        "allow_always" => find_option(&["allow_always"])
            .map(|option_id| json!({ "outcome": "selected", "optionId": option_id }))
            .unwrap_or_else(|| json!({ "outcome": "cancelled" })),
        // RM-11: allow / allow_once MUST NEVER fall back to allow_always.
        "allow" | "allow_once" => find_option(&["allow_once"])
            .map(|option_id| json!({ "outcome": "selected", "optionId": option_id }))
            .unwrap_or_else(|| json!({ "outcome": "cancelled" })),
        "reject_always" => find_option(&["reject_always", "reject_once"])
            .map(|option_id| json!({ "outcome": "selected", "optionId": option_id }))
            .unwrap_or_else(|| json!({ "outcome": "cancelled" })),
        _ => find_option(&["reject_once", "reject_always"])
            .map(|option_id| json!({ "outcome": "selected", "optionId": option_id }))
            .unwrap_or_else(|| json!({ "outcome": "cancelled" })),
    }
}

/// The servers of `<home>/mcp.json` as ACP `mcpServers` ([`zycode_protocol::acp_mcp_servers`]):
/// `zypi` passes the same list when it starts the engine itself.
fn build_acp_mcp_servers(home: &Path) -> Vec<Value> {
    zycode_protocol::acp_mcp_servers(home)
}

pub(crate) fn validate_initial_permission_mode(mode: Option<&str>) -> Result<(), EngineError> {
    if let Some(mode) = mode
        && !VALID_PERMISSION_MODES.contains(&mode)
    {
        return Err(EngineError::Rpc {
            code: zycode_protocol::error_codes::INVALID_PARAMS,
            message: format!("unknown permission mode: {mode}"),
        });
    }
    Ok(())
}

async fn enrich_startup_error(
    err: EngineError,
    program: &str,
    stderr_tail: &Mutex<VecDeque<String>>,
) -> EngineError {
    // Allow stderr pipe reader a brief beat to flush final traceback lines on immediate exit.
    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    let lines: Vec<String> = stderr_tail.lock().await.iter().cloned().collect();
    if lines.is_empty() {
        err
    } else {
        EngineError::Spawn(format!("{program} ({err}): {}", lines.join(" | ")))
    }
}

/// Whether the answer that opens a session has `always-approve` among its modes. No client can
/// choose that mode there, so an agent lists it only when the session is in it. That is also so
/// under Plan mode, where `currentModeId` is `plan`.
fn lists_always_approve(resp: &Value) -> bool {
    let modes = resp.get("modes");
    let current = modes.and_then(|m| m.get("currentModeId"));
    let listed = modes
        .and_then(|m| m.get("availableModes"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|mode| mode.get("id"));
    current
        .into_iter()
        .chain(listed)
        .any(|id| id == ALWAYS_APPROVE)
}

async fn apply_session_new_metadata(resp: &Value, bus: &SessionBus) {
    if let Some(cwd) = resp.pointer("/_meta/pi~1cwd").and_then(Value::as_str)
        && !cwd.trim().is_empty()
    {
        bus.set_cwd(cwd.to_owned()).await;
    }
    if let Some(mode) = resp.pointer("/modes/currentModeId").and_then(Value::as_str) {
        bus.set_permission_mode(mode.to_owned()).await;
    }
    if let Some(opts) = resp.get("configOptions").and_then(Value::as_array) {
        apply_config_options(opts, bus).await;
    }
}

async fn apply_config_options(opts: &[Value], bus: &SessionBus) {
    let mut thinking_levels = Vec::new();
    for opt in opts {
        let id = opt.get("id").and_then(Value::as_str).unwrap_or("");
        let cat = opt.get("category").and_then(Value::as_str).unwrap_or("");
        if id == "model" || cat == "model" {
            let models = select_options(opt)
                .into_iter()
                .map(|(id, name)| ModelChoice { id, name })
                .collect();
            bus.set_models(models).await;
        } else if id == "thinking_level" || cat == "thought_level" {
            thinking_levels = select_options(opt).into_iter().map(|(v, _)| v).collect();
        }
    }
    // An agent that offers no thinking level (reasoning off) leaves the option out.
    bus.set_thinking_levels(thinking_levels).await;
    for opt in opts {
        let id = opt.get("id").and_then(Value::as_str).unwrap_or("");
        let cat = opt.get("category").and_then(Value::as_str).unwrap_or("");
        let cur = opt.get("currentValue").and_then(Value::as_str);
        if let Some(val) = cur {
            if id == "thinking_level" || cat == "thought_level" {
                bus.set_thinking_level(val.to_owned()).await;
            } else if id == "model" || cat == "model" {
                bus.set_model(Some(val.to_owned())).await;
            } else if id == "mode" || cat == "mode" {
                bus.set_permission_mode(val.to_owned()).await;
            }
        }
    }
}

/// `(value, name)` of each option of an ACP select config option (flat or grouped).
fn select_options(opt: &Value) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut push = |o: &Value| {
        if let Some(value) = o.get("value").and_then(Value::as_str) {
            let name = o.get("name").and_then(Value::as_str).unwrap_or(value);
            out.push((value.to_owned(), name.to_owned()));
        }
    };
    for o in opt
        .get("options")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        match o.get("options").and_then(Value::as_array) {
            Some(group) => group.iter().for_each(&mut push),
            None => push(o),
        }
    }
    out
}

/// The commands of an ACP `available_commands_update`, without a leading `/`.
fn slash_commands(update: &Value) -> Vec<SlashCommand> {
    update
        .get("availableCommands")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|c| {
            let name = c
                .get("name")
                .and_then(Value::as_str)?
                .trim_start_matches('/');
            (!name.is_empty()).then(|| SlashCommand {
                name: name.to_owned(),
                description: c
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
            })
        })
        .collect()
}

/// Whether ACP tool call content holds a `terminal` item (the call's output is in a terminal,
/// and its text block repeats it).
fn has_terminal_content(update: &Value) -> bool {
    update
        .get("content")
        .and_then(Value::as_array)
        .is_some_and(|items| {
            items
                .iter()
                .any(|i| i.get("type").and_then(Value::as_str) == Some("terminal"))
        })
}

/// A line that a sub-agent tool puts before its last lines when it left some out (`[3 earlier
/// tool calls]` of `task`, `[3 earlier lines]` of `swarm`).
fn is_earlier_marker(line: &str) -> bool {
    line.starts_with('[')
        && line.ends_with(']')
        && (line.ends_with(" earlier tool calls]") || line.ends_with(" earlier lines]"))
}

/// What is new in a progress text that holds the last lines of a tool (`task`, `swarm`): the
/// text after what the previous text already had, as whole lines ending in `\n`. The lines move
/// up as new ones come, so the new text is matched at the longest end of the previous one.
fn progress_delta(previous: Option<&str>, text: &str) -> String {
    let lines: Vec<&str> = text.lines().filter(|l| !is_earlier_marker(l)).collect();
    let old: Vec<&str> = previous
        .unwrap_or_default()
        .lines()
        .filter(|l| !is_earlier_marker(l))
        .collect();
    let mut overlap = 0;
    for k in (1..=old.len().min(lines.len())).rev() {
        if old[old.len() - k..] == lines[..k] {
            overlap = k;
            break;
        }
    }
    let mut delta = String::new();
    for line in &lines[overlap..] {
        delta.push_str(line);
        delta.push('\n');
    }
    delta
}

/// The text blocks of ACP tool call content (`{"type": "content", "content": {"type":
/// "text", "text": ...}}`), joined by line breaks.
fn acp_content_text(content: &Value) -> String {
    let Some(items) = content.as_array() else {
        return String::new();
    };
    items
        .iter()
        .filter(|i| i.get("type").and_then(Value::as_str) == Some("content"))
        .filter_map(|i| i.get("content"))
        .filter(|c| c.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|c| c.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Steers sent to the agent whose answer the daemon has not read yet, by steer id: `true`
/// once the agent announced or dropped the steer. The agent can do that before the daemon
/// reads its answer, and the daemon must then not report the steer as queued.
type SteersInFlight = Arc<Mutex<HashMap<String, bool>>>;

/// Send the agent's end of a steer (`SteerAnnounced`, `SteerCleared`), and mark the steer
/// when its answer is not read yet.
async fn steer_finished(steers: &SteersInFlight, bus: &SessionBus, event: SessionEventKind) {
    let mut in_flight = steers.lock().await;
    if let SessionEventKind::SteerAnnounced { steer_id }
    | SessionEventKind::SteerCleared { steer_id, .. } = &event
        && let Some(finished) = in_flight.get_mut(steer_id)
    {
        *finished = true;
    }
    bus.emit(event).await;
}

/// Read the agent's answer to a steer. Holds the in-flight lock while `SteerQueued` is sent:
/// the reader sends the agent's `SteerAnnounced` or `SteerCleared` for this steer either before
/// (and marks it) or after.
async fn steer_answered(
    steers: &SteersInFlight,
    bus: &SessionBus,
    steer_id: String,
    text: String,
    answer: Result<Value, EngineError>,
) -> Result<SteerResponse, EngineError> {
    let mut in_flight = steers.lock().await;
    let finished = in_flight.remove(&steer_id).unwrap_or(false);
    let val = answer?;
    let queued = val.get("queued").and_then(Value::as_bool).unwrap_or(false);
    let reason = val.get("reason").and_then(Value::as_str).map(str::to_owned);
    // A steer that the agent used or dropped before its answer was read is not pending:
    // `SteerQueued` after its end left it pending in the session for good.
    if queued && !finished {
        bus.emit(SessionEventKind::SteerQueued {
            steer_id: steer_id.clone(),
            preview: text,
        })
        .await;
    }
    drop(in_flight);
    Ok(SteerResponse {
        queued,
        steer_id,
        reason,
    })
}

#[allow(
    clippy::too_many_arguments,
    reason = "the reader task's shared state, one map or flag each"
)]
async fn handle_acp_notification(
    method: &str,
    params: &Value,
    bus: &SessionBus,
    btw_buffers: &Mutex<HashMap<String, String>>,
    in_turn: &AtomicBool,
    replay_acc: &Mutex<ReplayAccumulator>,
    steers: &SteersInFlight,
    tool_progress: &Mutex<HashMap<String, String>>,
) {
    match method {
        "session/update" => {
            let Some(update) = params.get("update") else {
                return;
            };
            let kind = update
                .get("sessionUpdate")
                .and_then(Value::as_str)
                .unwrap_or("");
            let is_replay = update
                .pointer("/_meta/isReplay")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let active_turn = in_turn.load(Ordering::SeqCst);

            match kind {
                "user_message_chunk" => {
                    let is_steered = update
                        .pointer("/_meta/pi~1steered")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let steer_id = update
                        .pointer("/_meta/pi~1steerId")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);

                    if is_replay {
                        let content_type = update
                            .pointer("/content/type")
                            .and_then(Value::as_str)
                            .unwrap_or("text");
                        let mut acc = replay_acc.lock().await;
                        if content_type == "image" {
                            let mime_type = update
                                .pointer("/content/mimeType")
                                .and_then(Value::as_str)
                                .unwrap_or("image/png")
                                .to_owned();
                            let data = update
                                .pointer("/content/data")
                                .and_then(Value::as_str)
                                .unwrap_or("");
                            let att = MessageAttachment {
                                kind: "image".to_owned(),
                                mime_type,
                                name: None,
                                size_bytes: Some(approx_base64_size_bytes(data)),
                            };
                            let has_text = acc.pending_user_has_text;
                            if let Some(ref mut pending_user) = acc.pending_user {
                                pending_user.attachments.push(att);
                                if !has_text {
                                    pending_user.text = format!(
                                        "[{} attachment(s)]",
                                        pending_user.attachments.len()
                                    );
                                }
                            } else {
                                flush_replay_assistant(&mut acc, bus).await;
                                acc.pending_user_has_text = false;
                                acc.pending_user = Some(CommittedMessage {
                                    id: format!("hist-u-{}", uuid::Uuid::now_v7()),
                                    role: "user".to_owned(),
                                    text: "[1 attachment(s)]".to_owned(),
                                    timestamp_ms: now_unix_ms(),
                                    steered: is_steered,
                                    steer_id,
                                    attachments: vec![att],
                                    ..Default::default()
                                });
                            }
                        } else if let Some(text) =
                            update.pointer("/content/text").and_then(Value::as_str)
                            && !text.is_empty()
                        {
                            flush_replay_user(&mut acc, bus).await;
                            flush_replay_assistant(&mut acc, bus).await;
                            acc.pending_user_has_text = true;
                            acc.pending_user = Some(CommittedMessage {
                                id: format!("hist-u-{}", uuid::Uuid::now_v7()),
                                role: "user".to_owned(),
                                text: text.to_owned(),
                                timestamp_ms: now_unix_ms(),
                                steered: is_steered,
                                steer_id,
                                ..Default::default()
                            });
                        }
                    } else if is_steered && let Some(steer_id) = steer_id {
                        steer_finished(
                            steers,
                            bus,
                            SessionEventKind::SteerAnnounced {
                                steer_id: steer_id.clone(),
                            },
                        )
                        .await;
                        if let Some(text) = update.pointer("/content/text").and_then(Value::as_str)
                            && !text.is_empty()
                        {
                            bus.emit(SessionEventKind::MessageCommitted {
                                message: CommittedMessage {
                                    id: format!("steer-u-{}", uuid::Uuid::now_v7()),
                                    role: "user".to_owned(),
                                    text: text.to_owned(),
                                    timestamp_ms: now_unix_ms(),
                                    steered: true,
                                    steer_id: Some(steer_id),
                                    ..Default::default()
                                },
                            })
                            .await;
                        }
                    }
                }
                "agent_message_chunk" => {
                    if let Some(text) = update.pointer("/content/text").and_then(Value::as_str) {
                        if is_replay {
                            let mut acc = replay_acc.lock().await;
                            flush_replay_user(&mut acc, bus).await;
                            if !acc.tool_calls.is_empty() {
                                flush_replay_assistant(&mut acc, bus).await;
                            }
                            acc.text.push_str(text);
                        } else if active_turn {
                            bus.emit(SessionEventKind::TextDelta {
                                delta: text.to_owned(),
                            })
                            .await;
                        } else if !text.trim().is_empty() {
                            // Idle notices from deferred session setup or mode changes (e.g. "Auto mode is on...")
                            // MUST commit directly as non-streaming notices so the session never gets stuck in Busy.
                            bus.emit(SessionEventKind::MessageCommitted {
                                message: CommittedMessage {
                                    id: format!("notice-{}", uuid::Uuid::now_v7()),
                                    role: "system".to_owned(),
                                    text: text.to_owned(),
                                    timestamp_ms: now_unix_ms(),
                                    ..Default::default()
                                },
                            })
                            .await;
                        }
                    }
                }
                "agent_thought_chunk" => {
                    if let Some(text) = update.pointer("/content/text").and_then(Value::as_str) {
                        if is_replay {
                            let mut acc = replay_acc.lock().await;
                            flush_replay_user(&mut acc, bus).await;
                            if !acc.text.is_empty() || !acc.tool_calls.is_empty() {
                                flush_replay_assistant(&mut acc, bus).await;
                            }
                            if !acc.thinking.is_empty() {
                                acc.thinking.push('\n');
                            }
                            acc.thinking.push_str(text);
                        } else if active_turn {
                            bus.emit(SessionEventKind::ThinkingDelta {
                                delta: text.to_owned(),
                            })
                            .await;
                        }
                    }
                }
                "tool_call" => {
                    let id = update
                        .get("toolCallId")
                        .and_then(Value::as_str)
                        .unwrap_or("tool")
                        .to_owned();
                    let name = update
                        .get("title")
                        .and_then(Value::as_str)
                        .unwrap_or("tool")
                        .to_owned();
                    // ACP extension X12: the tool's own name, when the agent sends it.
                    let tool_name = update
                        .get("_meta")
                        .and_then(|m| m.get(zycode_protocol::ACP_TOOL_NAME_META))
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    if is_replay {
                        let mut acc = replay_acc.lock().await;
                        flush_replay_user(&mut acc, bus).await;
                        if acc.tool_calls.iter().any(|tc| tc.finished_at_ms.is_some()) {
                            flush_replay_assistant(&mut acc, bus).await;
                        }
                        let status = update
                            .get("status")
                            .and_then(Value::as_str)
                            .unwrap_or("completed")
                            .to_owned();
                        acc.tool_calls.push(ToolCallRecord {
                            tool_call_id: id,
                            title: name,
                            tool_name,
                            raw_input: update.get("rawInput").cloned(),
                            status,
                            started_at_ms: now_unix_ms(),
                            ..Default::default()
                        });
                        return;
                    }
                    if !active_turn {
                        return;
                    }
                    bus.emit(SessionEventKind::ToolStart {
                        tool_call_id: id,
                        name,
                        tool_name,
                        raw_input: update.get("rawInput").cloned(),
                    })
                    .await;
                }
                "tool_call_update" => {
                    let id = update
                        .get("toolCallId")
                        .and_then(Value::as_str)
                        .unwrap_or("tool")
                        .to_owned();
                    let status = update
                        .get("status")
                        .and_then(Value::as_str)
                        .unwrap_or("in_progress");
                    let meta = update.get("_meta");
                    let terminal_data = meta
                        .and_then(|m| m.pointer("/terminal_output/data"))
                        .and_then(Value::as_str);
                    if is_replay {
                        let mut acc = replay_acc.lock().await;
                        flush_replay_user(&mut acc, bus).await;
                        let diffs = if status == "completed" {
                            update
                                .get("content")
                                .map(|c| FileDiff::from_acp_content(c, MAX_DIFF_BYTES))
                                .unwrap_or_default()
                        } else {
                            Vec::new()
                        };
                        let exit_code = meta
                            .and_then(|m| m.pointer("/terminal_exit/exit_code"))
                            .and_then(Value::as_i64);
                        let output = terminal_data
                            .map(str::to_owned)
                            .or_else(|| {
                                update
                                    .get("content")
                                    .map(acp_content_text)
                                    .filter(|t| !t.is_empty())
                            })
                            .or_else(|| {
                                update
                                    .get("rawOutput")
                                    .and_then(Value::as_str)
                                    .map(str::to_owned)
                            })
                            .unwrap_or_default();
                        // X14, X15, and X16: stored card, result blocks, and bounded sub-agent events.
                        let progress = zycode_protocol::ToolProgress::from_meta(meta);
                        let blocks = zycode_protocol::blocks_from_meta(meta);
                        let subagent_events = zycode_protocol::subagent_events_from_meta(meta);
                        if let Some(rec) =
                            acc.tool_calls.iter_mut().find(|tc| tc.tool_call_id == id)
                        {
                            if progress.is_some() {
                                rec.progress = progress;
                            }
                            if !blocks.is_empty() {
                                rec.blocks = blocks;
                            }
                            if !subagent_events.is_empty() {
                                zycode_protocol::apply_subagent_events(
                                    &mut rec.subagent_events,
                                    &mut rec.subagent_usage,
                                    &mut rec.subagent_events_dropped,
                                    &subagent_events,
                                );
                            }
                            rec.status = status.to_owned();
                            if exit_code.is_some() {
                                rec.exit_code = exit_code;
                            }
                            if !diffs.is_empty() {
                                rec.diffs = diffs;
                            }
                            if !output.is_empty() {
                                rec.output = output;
                            }
                            rec.finished_at_ms = Some(now_unix_ms());
                        } else {
                            let mut retained_events = Vec::new();
                            let mut retained_usage = Vec::new();
                            let mut retained_dropped = 0u64;
                            if !subagent_events.is_empty() {
                                zycode_protocol::apply_subagent_events(
                                    &mut retained_events,
                                    &mut retained_usage,
                                    &mut retained_dropped,
                                    &subagent_events,
                                );
                            }
                            acc.tool_calls.push(ToolCallRecord {
                                tool_call_id: id,
                                title: "tool".to_owned(),
                                status: status.to_owned(),
                                exit_code,
                                output,
                                diffs,
                                progress,
                                blocks,
                                subagent_events: retained_events,
                                subagent_usage: retained_usage,
                                subagent_events_dropped: retained_dropped,
                                started_at_ms: now_unix_ms(),
                                finished_at_ms: Some(now_unix_ms()),
                                ..Default::default()
                            });
                        }
                        return;
                    }
                    if !active_turn {
                        return;
                    }
                    let finished = status == "completed" || status == "failed";
                    // X14: the card of a sub-agent tool goes out before its text, so the
                    // snapshot that the text brings already holds it. Unchanged intermediate cards
                    // are suppressed so high-rate X16 streams do not double every frame.
                    if let Some(progress) = zycode_protocol::ToolProgress::from_meta(meta) {
                        bus.emit_tool_progress_if_changed(id.clone(), progress, finished)
                            .await;
                    }
                    // X15: the result blocks, before the end of the call.
                    let blocks = zycode_protocol::blocks_from_meta(meta);
                    if !blocks.is_empty() {
                        bus.emit(SessionEventKind::ToolBlocks {
                            tool_call_id: id.clone(),
                            blocks,
                        })
                        .await;
                    }
                    // X17: the page of an MCP tool, before the end of the call.
                    if let Some(app) = zycode_protocol::mcp_app_from_meta(meta) {
                        bus.emit(SessionEventKind::ToolMcpApp {
                            tool_call_id: id.clone(),
                            app,
                        })
                        .await;
                    }
                    // X16: live sub-agent transcript/usage events, before the end of the call.
                    let subagent_events = zycode_protocol::subagent_events_from_meta(meta);
                    if !subagent_events.is_empty() {
                        bus.emit(SessionEventKind::SubagentEvents {
                            tool_call_id: id.clone(),
                            events: subagent_events,
                        })
                        .await;
                    }
                    // The progress text of a tool that is not `bash` (the lines of `task` and
                    // `swarm`): each update holds the whole text, so only its new lines go out.
                    let streamed = if finished {
                        tool_progress.lock().await.remove(&id).is_some()
                    } else {
                        false
                    };
                    let chunk = match terminal_data {
                        Some(data) => Some(data.to_owned()),
                        None if finished && streamed => None,
                        None if finished && !has_terminal_content(update) => {
                            update.get("content").map(acp_content_text)
                        }
                        None if !finished => {
                            match update.get("rawOutput").and_then(Value::as_str) {
                                Some(raw) => Some(raw.to_owned()),
                                None if has_terminal_content(update) => None,
                                None => {
                                    let text = update
                                        .get("content")
                                        .map(acp_content_text)
                                        .unwrap_or_default();
                                    if text.is_empty() {
                                        None
                                    } else {
                                        let mut progress = tool_progress.lock().await;
                                        let previous = progress.insert(id.clone(), text.clone());
                                        Some(progress_delta(previous.as_deref(), &text))
                                    }
                                }
                            }
                        }
                        None => None,
                    };
                    if let Some(chunk) = chunk.filter(|c| !c.is_empty()) {
                        bus.emit(SessionEventKind::ToolUpdate {
                            tool_call_id: id.clone(),
                            chunk,
                        })
                        .await;
                    }
                    if finished {
                        // A failed call changed nothing that the agent can vouch for.
                        let diffs = if status == "completed" {
                            update
                                .get("content")
                                .map(|c| FileDiff::from_acp_content(c, MAX_DIFF_BYTES))
                                .unwrap_or_default()
                        } else {
                            Vec::new()
                        };
                        let exit_code = meta
                            .and_then(|m| m.pointer("/terminal_exit/exit_code"))
                            .and_then(Value::as_i64);
                        // A tool whose progress went out as lines ends with its result in place
                        // of those lines.
                        let output = if has_terminal_content(update) || streamed {
                            update
                                .get("content")
                                .map(acp_content_text)
                                .filter(|t| !t.is_empty())
                        } else {
                            None
                        };
                        bus.emit(SessionEventKind::ToolEnd {
                            tool_call_id: id,
                            status: status.to_owned(),
                            diffs,
                            exit_code,
                            output,
                        })
                        .await;
                    }
                }
                "config_option_update" => {
                    if let Some(opts) = update.get("configOptions").and_then(Value::as_array) {
                        apply_config_options(opts, bus).await;
                    }
                }
                "available_commands_update" => {
                    bus.set_commands(slash_commands(update)).await;
                }
                "current_mode_update" => {
                    if let Some(mode) = update.get("currentModeId").and_then(Value::as_str) {
                        bus.set_permission_mode(mode.to_owned()).await;
                    }
                }
                "usage_update" => {
                    if let (Some(used), Some(size)) = (
                        update.get("used").and_then(Value::as_u64),
                        update.get("size").and_then(Value::as_u64),
                    ) {
                        bus.emit(SessionEventKind::ContextUsageUpdated {
                            usage: ContextUsage { used, size },
                        })
                        .await;
                    }
                }
                _ => {}
            }
        }
        "_pi/queue_update" | "pi/queue_update" => {
            let cleared_by_abort = params
                .get("clearedByAbort")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let reason = if cleared_by_abort {
                "aborted".to_owned()
            } else {
                "cleared".to_owned()
            };
            if let Some(cleared) = params.get("clearedSteerIds").and_then(Value::as_array) {
                for id_val in cleared {
                    if let Some(steer_id) = id_val.as_str()
                        && !steer_id.is_empty()
                    {
                        steer_finished(
                            steers,
                            bus,
                            SessionEventKind::SteerCleared {
                                steer_id: steer_id.to_owned(),
                                reason: reason.clone(),
                            },
                        )
                        .await;
                    }
                }
            }
        }
        "_pi/btw_update" | "pi/btw_update" => {
            let btw_id = params
                .get("btwId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let kind = params.get("kind").and_then(Value::as_str).unwrap_or("");
            if (kind == "text_delta" || kind == "delta")
                && let Some(delta) = params.get("delta").and_then(Value::as_str)
            {
                if let Some(buf) = btw_buffers.lock().await.get_mut(&btw_id) {
                    buf.push_str(delta);
                }
                bus.emit(SessionEventKind::BtwDelta {
                    btw_id,
                    delta: delta.to_owned(),
                })
                .await;
            } else if kind == "done" || kind == "error" {
                let stop_reason = params
                    .get("stopReason")
                    .and_then(Value::as_str)
                    .unwrap_or(if kind == "error" { "error" } else { "end_turn" })
                    .to_owned();
                let error = params
                    .get("error")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                bus.emit(SessionEventKind::BtwDone {
                    btw_id,
                    stop_reason,
                    error,
                })
                .await;
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// MockWorker — deterministic in-process engine for fast integration tests
// ---------------------------------------------------------------------------

pub struct MockWorker {
    bus: Arc<SessionBus>,
    in_turn: Arc<AtomicBool>,
    /// A `cancel` came during the turn; the turn ends as cancelled at its next step.
    cancel_requested: AtomicBool,
}

impl MockWorker {
    pub fn new(bus: Arc<SessionBus>) -> Arc<Self> {
        Arc::new(Self {
            bus,
            in_turn: Arc::new(AtomicBool::new(false)),
            cancel_requested: AtomicBool::new(false),
        })
    }

    /// Steers the turn did not use: dropped at its end, as the agent reports them
    /// (`_pi/queue_update` with `clearedSteerIds`).
    async fn clear_pending_steers(&self) {
        for st in self.bus.snapshot().await.pending_steers {
            self.bus
                .emit(SessionEventKind::SteerCleared {
                    steer_id: st.steer_id,
                    reason: "aborted".to_owned(),
                })
                .await;
        }
    }

    async fn finish_cancelled(&self) -> Result<String, EngineError> {
        self.clear_pending_steers().await;
        self.bus
            .emit(SessionEventKind::TurnFinished {
                stop_reason: "cancelled".to_owned(),
            })
            .await;
        Ok("cancelled".to_owned())
    }

    pub async fn submit_prompt(
        &self,
        text: String,
        started: Option<TurnStarted>,
    ) -> Result<String, EngineError> {
        self.submit_prompt_with_attachments(text, Vec::new(), started)
            .await
    }

    pub async fn submit_prompt_with_attachments(
        &self,
        text: String,
        attachments: Vec<PromptAttachment>,
        started: Option<TurnStarted>,
    ) -> Result<String, EngineError> {
        if text.starts_with("/hold") {
            // An agent that is slow to start a turn.
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        self.in_turn.store(true, Ordering::SeqCst);
        self.cancel_requested.store(false, Ordering::SeqCst);
        let _turn_guard = TurnGuard(Arc::clone(&self.in_turn));
        if let Some(started) = started {
            let _ = started.send(());
        }
        self.bus
            .emit(SessionEventKind::SessionStatusChanged {
                status: SessionStatus::Busy,
            })
            .await;
        let mock_attachments = summarize_attachments(&attachments);
        self.bus
            .emit(SessionEventKind::MessageCommitted {
                message: CommittedMessage {
                    id: format!("u-{}", uuid::Uuid::now_v7()),
                    role: "user".to_owned(),
                    text: if attachments.is_empty() || !text.is_empty() {
                        text.clone()
                    } else {
                        format!("[{} attachment(s)]", attachments.len())
                    },
                    timestamp_ms: now_unix_ms(),
                    attachments: mock_attachments,
                    ..Default::default()
                },
            })
            .await;
        // `/hold`: start late (above), then wait up to 10 s for a cancel, as a turn that
        // has not reached the agent yet. Tests use it for cancellation races.
        if text.starts_with("/hold") {
            for _ in 0..1000 {
                if self.cancel_requested.load(Ordering::SeqCst) {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        }
        if self.cancel_requested.swap(false, Ordering::SeqCst) {
            return self.finish_cancelled().await;
        }
        let reply = if let Some(cmd) = text.strip_prefix("/approve ") {
            let cmd = cmd.trim().to_owned();
            let req_id = format!("req-{}", uuid::Uuid::now_v7());
            let tool_id = format!("tc-{}", uuid::Uuid::now_v7());
            self.bus
                .emit(SessionEventKind::ThinkingDelta {
                    delta: format!("Checking permission for command: {cmd}"),
                })
                .await;
            let (_env, rx) = self
                .bus
                .request_approval(
                    req_id.clone(),
                    "bash".to_owned(),
                    cmd.clone(),
                    // The ACP `session/request_permission` shape the real worker forwards.
                    json!({
                        "command": cmd,
                        "tool": "bash",
                        "toolCall": {
                            "toolCallId": tool_id,
                            "title": format!("Run {cmd}"),
                            "rawInput": { "command": cmd },
                            "_meta": { "pi/toolName": "bash" },
                        },
                        "options": [
                            { "optionId": "allow-once", "name": "Allow once", "kind": "allow_once" },
                            { "optionId": "reject-once", "name": "Reject", "kind": "reject_once" },
                        ],
                    }),
                )
                .await;
            let decision = rx.await.unwrap_or_else(|_| "cancelled".to_owned());
            // An option id, as the real worker takes it (`resolve_permission_outcome`): the
            // decision becomes that option's kind.
            let decision = match decision.as_str() {
                "allow-once" => "allow_once".to_owned(),
                "reject-once" => "reject_once".to_owned(),
                _ => decision,
            };
            if decision == "cancelled" {
                self.bus
                    .emit(SessionEventKind::TurnFinished {
                        stop_reason: "cancelled".to_owned(),
                    })
                    .await;
                return Ok("cancelled".to_owned());
            } else if decision == "allow" || decision == "allow_once" || decision == "allow_always"
            {
                self.bus
                    .emit(SessionEventKind::ToolStart {
                        tool_call_id: tool_id.clone(),
                        name: format!("Run {cmd}"),
                        tool_name: Some("bash".to_owned()),
                        raw_input: Some(json!({ "command": cmd })),
                    })
                    .await;
                self.bus
                    .emit(SessionEventKind::ToolUpdate {
                        tool_call_id: tool_id.clone(),
                        chunk: format!("$ {cmd}\nexecuted ({decision})\n"),
                    })
                    .await;
                self.bus
                    .emit(SessionEventKind::ToolEnd {
                        tool_call_id: tool_id,
                        status: "completed".to_owned(),
                        diffs: Vec::new(),
                        exit_code: Some(0),
                        output: None,
                    })
                    .await;
                format!("Approved ({decision}) and ran `{cmd}`.")
            } else {
                format!("Rejected ({decision}) command `{cmd}`.")
            }
        } else if let Some(title) = text.strip_prefix("/plan-approve ") {
            // The question of Plan mode (`submit_plan`), as the agent sends it under `ask`. A
            // yes ends Plan mode.
            let title = title.trim().to_owned();
            let options = [
                ("approve-plan", "Start implementing", "allow_once"),
                ("approve-plan-auto", "Approve, and use Auto", "allow_always"),
                ("keep-planning", "Keep planning", "reject_once"),
            ];
            let title = format!("Plan: {title}");
            let input = json!({ "plan": format!("# {title}\n\n1. Read the code.\n") });
            let (_env, rx) = self
                .bus
                .request_approval_with_options(
                    format!("req-plan-{}", uuid::Uuid::now_v7()),
                    ApprovalKind::ToolCall,
                    title.clone(),
                    input.to_string(),
                    json!({
                        "toolCall": {
                            "toolCallId": format!("tc-{}", uuid::Uuid::now_v7()),
                            "title": title,
                            "kind": "switch_mode",
                            "rawInput": input,
                            "_meta": { "pi/toolName": "submit_plan" },
                        },
                        "options": options.map(|(id, name, kind)| {
                            json!({ "optionId": id, "name": name, "kind": kind })
                        }),
                    }),
                    options
                        .map(|(id, name, kind)| ApprovalOption {
                            option_id: id.to_owned(),
                            name: name.to_owned(),
                            kind: kind.to_owned(),
                        })
                        .to_vec(),
                )
                .await;
            let decision = rx.await.unwrap_or_else(|_| "cancelled".to_owned());
            let mode = match decision.as_str() {
                "cancelled" => return self.finish_cancelled().await,
                "approve-plan" | "allow_once" => Some("ask"),
                "approve-plan-auto" | "allow_always" => Some("auto"),
                _ => None,
            };
            let msg = if let Some(mode) = mode {
                self.bus.set_permission_mode(mode.to_owned()).await;
                format!("The plan is approved ({mode}).")
            } else {
                "The plan is not approved.".to_owned()
            };
            self.bus
                .emit(SessionEventKind::TextDelta { delta: msg.clone() })
                .await;
            msg
        } else if let Some(question) = text.strip_prefix("/ask ") {
            // A form question (`ask_user_question`) with two options, as the agent sends it.
            let question = question.trim().to_owned();
            let params = json!({
                "sessionId": "mock",
                "toolCallId": format!("tc-{}", uuid::Uuid::now_v7()),
                "mode": "form",
                "message": question,
                "requestedSchema": {
                    "type": "object",
                    "properties": { "q1": {
                        "type": "string", "title": question, "description": "Choice",
                        "oneOf": [{"const": "Yes", "title": "Yes"}, {"const": "No", "title": "No"}],
                    }},
                    "required": ["q1"],
                },
                "_meta": { "pi/questions": [{
                    "question": question, "header": "Choice", "multiSelect": false,
                    "options": [{"label": "Yes", "description": ""}, {"label": "No", "description": ""}],
                }]},
            });
            match self
                .bus
                .request_question(format!("ask-{}", uuid::Uuid::now_v7()), params)
                .await
            {
                None => "The question could not be shown.".to_owned(),
                Some((_env, rx)) => {
                    let result = rx
                        .await
                        .unwrap_or_else(|_| crate::session_bus::question_cancelled());
                    match result.get("action").and_then(Value::as_str) {
                        Some("accept") => format!(
                            "The user answered {}.",
                            result.pointer("/content/q1").unwrap_or(&Value::Null)
                        ),
                        _ => "The user did not answer.".to_owned(),
                    }
                }
            }
        } else if let Some(path) = text.strip_prefix("/edit ") {
            // A file edit as the agent reports it (ACP `diff` content): `a` becomes `b` on
            // the second line. The file itself is not touched.
            let path = path.trim().to_owned();
            let tool_id = format!("tc-{}", uuid::Uuid::now_v7());
            self.bus
                .emit(SessionEventKind::ToolStart {
                    tool_call_id: tool_id.clone(),
                    name: format!("edit {path}"),
                    tool_name: Some("edit".to_owned()),
                    raw_input: Some(json!({ "path": path })),
                })
                .await;
            self.bus
                .emit(SessionEventKind::ToolEnd {
                    tool_call_id: tool_id,
                    status: "completed".to_owned(),
                    diffs: vec![FileDiff {
                        path: path.clone(),
                        old_text: Some("one\na\nthree\n".to_owned()),
                        new_text: "one\nb\nthree\nfour\n".to_owned(),
                    }],
                    exit_code: None,
                    output: None,
                })
                .await;
            let msg = format!("Edited {path}.");
            self.bus
                .emit(SessionEventKind::TextDelta { delta: msg.clone() })
                .await;
            msg
        } else if text == "/compact" || text.starts_with("/compact ") {
            let msg = "Context compacted.".to_owned();
            self.bus
                .emit(SessionEventKind::TextDelta { delta: msg.clone() })
                .await;
            msg
        } else if let Some(project) = text.strip_prefix("/trust-approve ") {
            let project = project.trim().to_owned();
            let req_id = format!("req-trust-{}", uuid::Uuid::now_v7());
            let (_env, rx) = self
                .bus
                .request_approval_with_options(
                    req_id,
                    ApprovalKind::ProjectTrust,
                    "project_trust".to_owned(),
                    format!("Trust project extensions & skills in {project}?"),
                    json!({
                        "project": project,
                        "tool": "project_trust",
                        "files": [".pi-python/extensions/custom.py", ".pi/skills/demo/SKILL.md"],
                    }),
                    vec![
                        ApprovalOption {
                            option_id: "trust-project".to_owned(),
                            name: "Trust and remember".to_owned(),
                            kind: "allow_always".to_owned(),
                        },
                        ApprovalOption {
                            option_id: "dont-trust-project".to_owned(),
                            name: "Don't trust".to_owned(),
                            kind: "reject_once".to_owned(),
                        },
                    ],
                )
                .await;
            let decision = rx.await.unwrap_or_else(|_| "cancelled".to_owned());
            if decision == "cancelled" {
                return self.finish_cancelled().await;
            }
            let msg = if decision == "allow_always" || decision == "trust-project" {
                format!("Trusted project {project} ({decision}).")
            } else {
                format!("Denied project trust for {project} ({decision}).")
            };
            self.bus
                .emit(SessionEventKind::TextDelta { delta: msg.clone() })
                .await;
            msg
        } else if let Some(label) = text.strip_prefix("/tools-mid ") {
            let label = label.trim().to_owned();
            let tc1 = format!("tc-wf-{}", uuid::Uuid::now_v7());
            self.bus
                .emit(SessionEventKind::ToolStart {
                    tool_call_id: tc1.clone(),
                    name: format!("workflow {label}"),
                    tool_name: Some("workflow".to_owned()),
                    raw_input: Some(json!({ "workflow": label })),
                })
                .await;
            self.bus
                .emit(SessionEventKind::ToolUpdate {
                    tool_call_id: tc1.clone(),
                    chunk: "▸ step 1: inspect\n✓ step 1 done\n".to_owned(),
                })
                .await;
            self.bus
                .emit(SessionEventKind::ToolEnd {
                    tool_call_id: tc1,
                    status: "completed".to_owned(),
                    diffs: Vec::new(),
                    exit_code: Some(0),
                    output: Some("workflow step finished mid-turn".to_owned()),
                })
                .await;

            let req_id = format!("req-cm-{}", uuid::Uuid::now_v7());
            let tc2 = format!("tc-cm-{}", uuid::Uuid::now_v7());
            let (_env, rx) = self
                .bus
                .request_approval_with_options(
                    req_id,
                    ApprovalKind::ToolCall,
                    "codemode".to_owned(),
                    format!("Execute codemode script for {label}"),
                    json!({
                        "tool": "codemode",
                        "code": format!("return run('{label}')"),
                    }),
                    vec![
                        ApprovalOption {
                            option_id: "allow-once".to_owned(),
                            name: "Allow Once".to_owned(),
                            kind: "allow_once".to_owned(),
                        },
                        ApprovalOption {
                            option_id: "reject-once".to_owned(),
                            name: "Reject".to_owned(),
                            kind: "reject_once".to_owned(),
                        },
                    ],
                )
                .await;
            let decision = rx.await.unwrap_or_else(|_| "cancelled".to_owned());
            if decision == "cancelled" {
                return self.finish_cancelled().await;
            }
            let msg =
                if decision == "allow" || decision == "allow_once" || decision == "allow_always" {
                    self.bus
                        .emit(SessionEventKind::ToolStart {
                            tool_call_id: tc2.clone(),
                            name: format!("codemode {label}"),
                            tool_name: Some("codemode".to_owned()),
                            raw_input: Some(json!({ "label": label })),
                        })
                        .await;
                    self.bus
                        .emit(SessionEventKind::ToolEnd {
                            tool_call_id: tc2,
                            status: "completed".to_owned(),
                            diffs: Vec::new(),
                            exit_code: Some(0),
                            output: Some("codemode done".to_owned()),
                        })
                        .await;
                    format!("Completed workflow + codemode for {label}.")
                } else {
                    format!("Rejected codemode for {label} ({decision}).")
                };
            self.bus
                .emit(SessionEventKind::TextDelta { delta: msg.clone() })
                .await;
            msg
        } else if let Some((body, await_steer)) = text
            .strip_prefix("/slow ")
            .map(|b| (b, false))
            .or_else(|| text.strip_prefix("/await-steer ").map(|b| (b, true)))
        {
            // `/slow`: four steps of 80 ms, then the steers that came in the meantime.
            // `/await-steer`: the same, but after the first step the turn waits (up to 10 s)
            // until a steer is pending or a cancel comes. A test that steers this turn does not
            // depend on how fast it is: 320 ms is too short for a debug build of the desktop
            // app on a loaded CI runner (ADE E2E 1 on macOS).
            let body = body.trim();
            let mut acc = String::new();
            for step in 1..=4u8 {
                if self.cancel_requested.swap(false, Ordering::SeqCst) {
                    return self.finish_cancelled().await;
                }
                let piece = format!("step {step}: {body}\n");
                acc.push_str(&piece);
                self.bus
                    .emit(SessionEventKind::TextDelta { delta: piece })
                    .await;
                if await_steer && step == 1 {
                    for _ in 0..1000 {
                        if self.cancel_requested.load(Ordering::SeqCst)
                            || self.bus.pending_steer_count().await > 0
                        {
                            break;
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                    }
                }
                tokio::time::sleep(std::time::Duration::from_millis(80)).await;
            }
            // Announce any queued steers gathered while busy.
            let pending_steers = self.bus.snapshot().await.pending_steers;
            for st in pending_steers {
                self.bus
                    .emit(SessionEventKind::SteerAnnounced {
                        steer_id: st.steer_id.clone(),
                    })
                    .await;
                self.bus
                    .emit(SessionEventKind::MessageCommitted {
                        message: CommittedMessage {
                            id: format!("steer-u-{}", uuid::Uuid::now_v7()),
                            role: "user".to_owned(),
                            text: st.preview.clone(),
                            timestamp_ms: now_unix_ms(),
                            steered: true,
                            steer_id: Some(st.steer_id.clone()),
                            ..Default::default()
                        },
                    })
                    .await;
                let note = format!("\n[steered: {}]", st.preview);
                acc.push_str(&note);
                self.bus
                    .emit(SessionEventKind::TextDelta { delta: note })
                    .await;
            }
            acc
        } else {
            let msg = if attachments.is_empty() {
                format!("mock-echo: {text}")
            } else {
                format!("mock-echo ({} attachments): {text}", attachments.len())
            };
            self.bus
                .emit(SessionEventKind::TextDelta { delta: msg.clone() })
                .await;
            msg
        };
        if text.starts_with("/approve ") || text.starts_with("/ask ") {
            self.bus
                .emit(SessionEventKind::TextDelta {
                    delta: reply.clone(),
                })
                .await;
        }
        self.bus
            .emit(SessionEventKind::MessageCommitted {
                message: CommittedMessage {
                    id: format!("a-{}", uuid::Uuid::now_v7()),
                    role: "assistant".to_owned(),
                    text: reply,
                    timestamp_ms: now_unix_ms(),
                    ..Default::default()
                },
            })
            .await;
        self.clear_pending_steers().await;
        if text.starts_with("/usage") {
            // A fixed report, for tests of the usage path.
            let usage = TokenUsage {
                input_tokens: 1200,
                output_tokens: 34,
                total_tokens: 1234,
                cache_read_tokens: Some(1000),
                ..TokenUsage::default()
            };
            self.bus.emit(SessionEventKind::TurnUsage { usage }).await;
        }
        self.bus
            .emit(SessionEventKind::TurnFinished {
                stop_reason: "end_turn".to_owned(),
            })
            .await;
        Ok("end_turn".to_owned())
    }

    /// Cancel the running turn: it ends as cancelled at its next step (an open question is
    /// answered `cancelled`). Without a turn there is nothing to cancel.
    pub async fn cancel(&self) -> Result<(), EngineError> {
        if self.in_turn.load(Ordering::SeqCst) {
            self.cancel_requested.store(true, Ordering::SeqCst);
        }
        self.bus.cancel_pending_approvals("cancelled").await;
        self.bus.cancel_pending_questions().await;
        Ok(())
    }

    pub async fn set_permission_mode(&self, mode: String) -> Result<String, EngineError> {
        // The mock has no mode under Plan mode: leaving it gives `ask`.
        let mode = match mode.as_str() {
            LEAVE_PLAN_MODE if self.bus.permission_mode().await == PLAN_MODE => "ask".to_owned(),
            LEAVE_PLAN_MODE => return Ok(self.bus.permission_mode().await),
            _ => mode,
        };
        validate_initial_permission_mode(Some(&mode))?;
        self.bus.set_permission_mode(mode.clone()).await;
        Ok(mode)
    }

    pub async fn set_thinking_level(&self, level: String) -> Result<String, EngineError> {
        if !VALID_THINKING_LEVELS.contains(&level.as_str()) {
            return Err(EngineError::Rpc {
                code: zycode_protocol::error_codes::INVALID_PARAMS,
                message: format!("unknown thinking level: {level}"),
            });
        }
        self.bus.set_thinking_level(level.clone()).await;
        Ok(level)
    }

    pub async fn set_model(&self, model: String) -> Result<String, EngineError> {
        if !MOCK_MODELS.iter().any(|(id, _)| *id == model) {
            return Err(EngineError::Rpc {
                code: zycode_protocol::error_codes::INVALID_PARAMS,
                message: format!("unknown model: {model}"),
            });
        }
        self.bus.set_model(Some(model.clone())).await;
        Ok(model)
    }

    pub async fn steer(
        &self,
        steer_id: String,
        text: String,
    ) -> Result<SteerResponse, EngineError> {
        self.steer_with_attachments(steer_id, text, Vec::new())
            .await
    }

    pub async fn steer_with_attachments(
        &self,
        steer_id: String,
        text: String,
        _attachments: Vec<PromptAttachment>,
    ) -> Result<SteerResponse, EngineError> {
        if !self.bus.is_busy().await {
            return Ok(SteerResponse {
                queued: false,
                steer_id,
                reason: Some("idle".to_owned()),
            });
        }
        self.bus
            .emit(SessionEventKind::SteerQueued {
                steer_id: steer_id.clone(),
                preview: text,
            })
            .await;
        Ok(SteerResponse {
            queued: true,
            steer_id,
            reason: None,
        })
    }

    pub async fn ask_btw(
        &self,
        btw_id: String,
        text: String,
        _history: Vec<Value>,
    ) -> Result<BtwResponse, EngineError> {
        let answer = format!("mock-btw: {text}");
        self.bus
            .emit(SessionEventKind::BtwDelta {
                btw_id: btw_id.clone(),
                delta: answer.clone(),
            })
            .await;
        self.bus
            .emit(SessionEventKind::BtwDone {
                btw_id: btw_id.clone(),
                stop_reason: "end_turn".to_owned(),
                error: None,
            })
            .await;
        Ok(BtwResponse {
            btw_id,
            text: answer,
            stop_reason: "end_turn".to_owned(),
            error: None,
        })
    }

    pub async fn cancel_btw(&self, btw_id: String) -> Result<bool, EngineError> {
        self.bus
            .emit(SessionEventKind::BtwDone {
                btw_id,
                stop_reason: "cancelled".to_owned(),
                error: None,
            })
            .await;
        Ok(true)
    }

    pub async fn delete_session(&self) -> Result<(), EngineError> {
        Ok(())
    }

    pub async fn compact(&self, instructions: Option<String>) -> Result<String, EngineError> {
        let cmd = match instructions
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(inst) => format!("/compact {inst}"),
            None => "/compact".to_owned(),
        };
        self.submit_prompt(cmd, None).await
    }

    /// A fixed breakdown in the `X13` shape, so clients and tests can draw the usage card.
    /// `provider` answers with the provider's count; anything else with the local estimate.
    pub async fn context_breakdown(&self, count: Option<String>) -> Result<Value, EngineError> {
        let session_id = self.bus.snapshot().await.session_meta.session_id;
        Ok(mock_context_breakdown(&session_id, count.as_deref()))
    }
}

/// The mock engine's answer to `pi/session/context` (`X13`).
pub(crate) fn mock_context_breakdown(session_id: &str, count: Option<&str>) -> Value {
    let provider = count == Some("provider");
    let method = if provider { "provider" } else { "estimate" };
    let counter = if provider {
        json!({ "method": "provider" })
    } else {
        json!({ "method": "estimate", "note": "no_tokenizer" })
    };
    let parts = [
        ("system_prompt", 1200, None),
        ("context_files", 900, Some(1)),
        ("skills", 500, Some(3)),
        ("tool_definitions", 3400, Some(12)),
        ("user_messages", 1000, Some(3)),
        ("assistant_text", 1500, None),
        ("reasoning", 0, None),
        ("tool_calls", 500, Some(2)),
        ("tool_results", 1000, Some(2)),
        ("summaries", 0, Some(0)),
    ];
    let parts: Vec<Value> = parts
        .iter()
        .map(|(kind, tokens, count)| {
            let mut part = json!({ "kind": kind, "tokens": tokens, "method": method });
            if let Some(count) = count {
                part["count"] = json!(count);
            }
            part
        })
        .collect();
    json!({
        "sessionId": session_id,
        "estimator": "chars/4",
        "counter": counter,
        "parts": parts,
        "estimatedTokens": 10000,
        "prefixTokens": 6000,
        "used": 12000,
        "size": 200000,
    })
}

fn daemon_client_capabilities() -> Value {
    json!({
        // Form questions (`ask_user_question`): the daemon passes them to the
        // attached clients that show them, and answers "not shown" when none is.
        "elicitation": { "form": {} },
        "_meta": {
            "pi/capabilities": {
                "steer": true,
                "btw": true,
                // X17: a local client can open the page of an MCP tool.
                "mcpApps": true,
                // X18: the desktop app and `zypi` draw `iui`; the Agents window and the chat
                // gateway show one line in its place (design section 8.6).
                "intelligentUi": zycode_protocol::intelligent_ui::intelligent_ui_full_client_cap(),
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_options_read_flat_and_grouped_options() {
        let flat = json!({ "id": "model", "options": [
            { "value": "a", "name": "Model A" },
            { "value": "b" },
        ]});
        assert_eq!(
            select_options(&flat),
            vec![
                ("a".to_owned(), "Model A".to_owned()),
                ("b".to_owned(), "b".to_owned())
            ]
        );
        let grouped = json!({ "id": "model", "options": [
            { "group": "g", "name": "G", "options": [{ "value": "c", "name": "C" }] },
        ]});
        assert_eq!(
            select_options(&grouped),
            vec![("c".to_owned(), "C".to_owned())]
        );
    }

    #[test]
    fn slash_commands_drop_the_slash_and_empty_names() {
        let update = json!({ "availableCommands": [
            { "name": "/compact", "description": "Compact" },
            { "name": "help" },
            { "name": "" },
        ]});
        let names: Vec<_> = slash_commands(&update)
            .into_iter()
            .map(|c| (c.name, c.description))
            .collect();
        assert_eq!(
            names,
            vec![
                ("compact".to_owned(), "Compact".to_owned()),
                ("help".to_owned(), String::new())
            ]
        );
    }

    /// The mock engine lists its models but reports no current model, so a client shows the
    /// configured model (ADE E2E 4 waits for it after the setup wizard; review 48f).
    #[test]
    fn the_mock_engine_lists_models_and_reports_no_current_model() {
        let mut meta = bare_meta();
        mock_agent_options(&mut meta);
        assert_eq!(meta.model, None);
        let ids: Vec<&str> = meta.models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["mock-small", "mock-large"]);
    }

    fn bare_meta() -> zycode_protocol::SessionMeta {
        zycode_protocol::SessionMeta {
            session_id: "s".to_owned(),
            cwd: "/tmp".to_owned(),
            status: zycode_protocol::SessionStatus::Idle,
            engine: "python-acp".to_owned(),
            thinking_level: "off".to_owned(),
            permission_mode: "ask".to_owned(),
            ..Default::default()
        }
    }

    fn steer_bus() -> SessionBus {
        SessionBus::new(
            "epoch".to_owned(),
            bare_meta(),
            crate::session_bus::RingConfig::default(),
        )
    }

    async fn notify(bus: &SessionBus, steers: &SteersInFlight, method: &str, params: Value) {
        handle_acp_notification(
            method,
            &params,
            bus,
            &Mutex::new(HashMap::new()),
            &AtomicBool::new(true),
            &Mutex::new(ReplayAccumulator::default()),
            steers,
            &Mutex::new(HashMap::new()),
        )
        .await;
    }

    /// `/await-steer` keeps its turn busy until a steer comes, however late, and then takes
    /// the steer into the turn. ADE E2E 1 steers this turn: with `/slow` (320 ms) a debug
    /// build on a loaded macOS runner sometimes missed the busy turn or steered too late.
    #[tokio::test]
    async fn the_mock_await_steer_turn_waits_for_a_late_steer() {
        let bus = Arc::new(steer_bus());
        let mock = MockWorker::new(Arc::clone(&bus));
        let turn = tokio::spawn({
            let mock = Arc::clone(&mock);
            async move {
                mock.submit_prompt("/await-steer build".to_owned(), None)
                    .await
            }
        });
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while !bus.is_busy().await {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the turn starts");
        // Longer than the whole `/slow` turn.
        tokio::time::sleep(std::time::Duration::from_millis(600)).await;
        assert!(bus.is_busy().await, "the turn waits for the steer");

        let answer = mock
            .steer("st-late".to_owned(), "check docs too".to_owned())
            .await
            .unwrap();
        assert!(answer.queued);
        let stop = tokio::time::timeout(std::time::Duration::from_secs(5), turn)
            .await
            .expect("the turn ends after the steer")
            .unwrap()
            .unwrap();
        assert_eq!(stop, "end_turn");
        let snap = bus.snapshot().await;
        assert!(!bus.is_busy().await);
        assert!(snap.pending_steers.is_empty());
        let reply = snap.committed_messages.last().unwrap();
        assert_eq!(reply.role, "assistant");
        assert!(
            reply.text.contains("step 4: build")
                && reply.text.contains("[steered: check docs too]"),
            "{}",
            reply.text
        );
    }

    /// `/await-steer` does not wait for a steer after a cancel.
    #[tokio::test]
    async fn the_mock_await_steer_turn_ends_on_cancel() {
        let bus = Arc::new(steer_bus());
        let mock = MockWorker::new(Arc::clone(&bus));
        let turn = tokio::spawn({
            let mock = Arc::clone(&mock);
            async move {
                mock.submit_prompt("/await-steer build".to_owned(), None)
                    .await
            }
        });
        while !bus.is_busy().await {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        mock.cancel().await.unwrap();
        let stop = tokio::time::timeout(std::time::Duration::from_secs(2), turn)
            .await
            .expect("the turn ends soon after the cancel")
            .unwrap()
            .unwrap();
        assert_eq!(stop, "cancelled");
    }

    /// F3: the agent drops a steer at the end of its run before the daemon reads the answer
    /// that queued it. The steer must not stay pending in the session.
    #[tokio::test]
    async fn a_steer_cleared_before_its_answer_is_not_left_pending() {
        let bus = steer_bus();
        let steers: SteersInFlight = Arc::new(Mutex::new(HashMap::new()));
        steers.lock().await.insert("st-1".to_owned(), false);
        notify(
            &bus,
            &steers,
            "_pi/queue_update",
            json!({ "sessionId": "s", "clearedSteerIds": ["st-1"] }),
        )
        .await;
        let answer = steer_answered(
            &steers,
            &bus,
            "st-1".to_owned(),
            "also check the tests".to_owned(),
            Ok(json!({ "queued": true })),
        )
        .await
        .unwrap();
        assert!(answer.queued);
        assert!(bus.snapshot().await.pending_steers.is_empty());
        assert!(steers.lock().await.is_empty());
    }

    /// F3: the agent uses a steer before the daemon reads the answer that queued it.
    #[tokio::test]
    async fn a_steer_announced_before_its_answer_is_not_left_pending() {
        let bus = steer_bus();
        let steers: SteersInFlight = Arc::new(Mutex::new(HashMap::new()));
        steers.lock().await.insert("st-2".to_owned(), false);
        notify(
            &bus,
            &steers,
            "session/update",
            json!({ "sessionId": "s", "update": {
                "sessionUpdate": "user_message_chunk",
                "content": { "type": "text", "text": "also check the tests" },
                "_meta": { "pi/steered": true, "pi/steerId": "st-2" }
            }}),
        )
        .await;
        steer_answered(
            &steers,
            &bus,
            "st-2".to_owned(),
            "also check the tests".to_owned(),
            Ok(json!({ "queued": true })),
        )
        .await
        .unwrap();
        assert!(bus.snapshot().await.pending_steers.is_empty());
    }

    /// The usual order: the answer comes first, so the steer is pending until the agent
    /// uses or drops it.
    #[tokio::test]
    async fn a_steer_answered_first_is_pending_until_cleared() {
        let bus = steer_bus();
        let steers: SteersInFlight = Arc::new(Mutex::new(HashMap::new()));
        steers.lock().await.insert("st-3".to_owned(), false);
        steer_answered(
            &steers,
            &bus,
            "st-3".to_owned(),
            "later".to_owned(),
            Ok(json!({ "queued": true })),
        )
        .await
        .unwrap();
        assert_eq!(bus.snapshot().await.pending_steers.len(), 1);
        notify(
            &bus,
            &steers,
            "_pi/queue_update",
            json!({ "sessionId": "s", "clearedSteerIds": ["st-3"] }),
        )
        .await;
        assert!(bus.snapshot().await.pending_steers.is_empty());
    }

    /// A refused steer (the run ended) is never pending, and a failed request leaves no
    /// in-flight entry.
    #[tokio::test]
    async fn a_refused_or_failed_steer_is_not_pending() {
        let bus = steer_bus();
        let steers: SteersInFlight = Arc::new(Mutex::new(HashMap::new()));
        steers.lock().await.insert("st-4".to_owned(), false);
        let answer = steer_answered(
            &steers,
            &bus,
            "st-4".to_owned(),
            "x".to_owned(),
            Ok(json!({ "queued": false, "reason": "idle" })),
        )
        .await
        .unwrap();
        assert!(!answer.queued);
        assert_eq!(answer.reason.as_deref(), Some("idle"));
        steers.lock().await.insert("st-5".to_owned(), false);
        let failed = steer_answered(
            &steers,
            &bus,
            "st-5".to_owned(),
            "x".to_owned(),
            Err(EngineError::Closed),
        )
        .await;
        assert!(failed.is_err());
        assert!(bus.snapshot().await.pending_steers.is_empty());
        assert!(steers.lock().await.is_empty());
    }

    async fn events_of(bus: &SessionBus, steps: Vec<Value>) -> Vec<SessionEventKind> {
        let steers: SteersInFlight = Arc::new(Mutex::new(HashMap::new()));
        let progress = Mutex::new(HashMap::new());
        let (_, mut rx) = bus.attach(None, None).await;
        for update in steps {
            handle_acp_notification(
                "session/update",
                &json!({ "sessionId": "s", "update": update }),
                bus,
                &Mutex::new(HashMap::new()),
                &AtomicBool::new(true),
                &Mutex::new(ReplayAccumulator::default()),
                &steers,
                &progress,
            )
            .await;
        }
        let mut out = Vec::new();
        while let Ok(env) = rx.try_recv() {
            out.push(env.event.clone());
        }
        out
    }

    /// Finding 1 of the review of PR 167: the agents send a shell command's output in
    /// `_meta.terminal_output.data` and its exit code in `_meta.terminal_exit`, never as a
    /// string `rawOutput`. JSON as `pi_agent_cli/events.py` and `zycode-acp` write it.
    #[tokio::test]
    async fn shell_output_and_exit_code_come_from_the_terminal_meta() {
        let bus = steer_bus();
        let terminal = json!({ "type": "terminal", "terminalId": "c1" });
        let text = |t: &str| json!({ "type": "content", "content": { "type": "text", "text": t } });
        let events = events_of(
            &bus,
            vec![
                json!({ "sessionUpdate": "tool_call_update", "toolCallId": "c1",
                    "status": "in_progress", "content": [terminal, text("one\n")],
                    "_meta": { "terminal_output": { "terminal_id": "c1", "data": "one\n" } } }),
                json!({ "sessionUpdate": "tool_call_update", "toolCallId": "c1",
                    "status": "failed",
                    "content": [terminal, text("one\ntwo\nCommand exited with code 3")],
                    "rawOutput": { "content": [] },
                    "_meta": {
                        "terminal_output": { "terminal_id": "c1",
                            "data": "two\nCommand exited with code 3" },
                        "terminal_exit": { "terminal_id": "c1", "exit_code": 3 } } }),
                // All output went out while it ran: the final update has the text again in
                // its content, and no new part. The text must not come twice (review 48d).
                json!({ "sessionUpdate": "tool_call_update", "toolCallId": "c2",
                    "status": "in_progress", "content": [terminal, text("hello\n")],
                    "_meta": { "terminal_output": { "terminal_id": "c2", "data": "hello\n" } } }),
                json!({ "sessionUpdate": "tool_call_update", "toolCallId": "c2",
                    "status": "completed", "content": [terminal, text("hello\n")],
                    "_meta": { "terminal_exit": { "terminal_id": "c2", "exit_code": 0 } } }),
                // Another agent's form: a string `rawOutput` while the call runs (48c).
                json!({ "sessionUpdate": "tool_call_update", "toolCallId": "c3",
                    "status": "in_progress", "rawOutput": "raw part" }),
                json!({ "sessionUpdate": "tool_call_update", "toolCallId": "c3",
                    "status": "completed" }),
            ],
        )
        .await;
        let kinds: Vec<_> = events
            .iter()
            .map(|e| match e {
                SessionEventKind::ToolUpdate {
                    tool_call_id,
                    chunk,
                } => format!("{tool_call_id} update {chunk:?}"),
                SessionEventKind::ToolEnd {
                    tool_call_id,
                    status,
                    exit_code,
                    output,
                    ..
                } => format!("{tool_call_id} end {status} {exit_code:?} {output:?}"),
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(
            kinds,
            [
                "c1 update \"one\\n\"",
                "c1 update \"two\\nCommand exited with code 3\"",
                "c1 end failed Some(3) Some(\"one\\ntwo\\nCommand exited with code 3\")",
                "c2 update \"hello\\n\"",
                "c2 end completed Some(0) Some(\"hello\\n\")",
                "c3 update \"raw part\"",
                "c3 end completed None None",
            ]
        );
    }

    /// `task` and `swarm` send their progress as the whole text of their last lines in each
    /// `content` (no `rawOutput`): the desktop app gets each new line once while the call runs,
    /// and the result in place of those lines at the end.
    #[tokio::test]
    async fn progress_lines_of_a_sub_agent_tool_go_out_once_and_the_result_replaces_them() {
        let bus = steer_bus();
        let text =
            |t: &str| json!([{ "type": "content", "content": { "type": "text", "text": t } }]);
        let events = events_of(
            &bus,
            vec![
                json!({ "sessionUpdate": "tool_call_update", "toolCallId": "s1",
                    "status": "in_progress", "content": text("w1 start t1: a") }),
                json!({ "sessionUpdate": "tool_call_update", "toolCallId": "s1",
                    "status": "in_progress", "content": text("w1 start t1: a\nw1 bash ls") }),
                // The window of the last lines moved: one line left out, one new.
                json!({ "sessionUpdate": "tool_call_update", "toolCallId": "s1",
                    "status": "in_progress",
                    "content": text("[1 earlier lines]\nw1 bash ls\nw1 done t1") }),
                json!({ "sessionUpdate": "tool_call_update", "toolCallId": "s1",
                    "status": "completed", "content": text("Swarm finished. Verifier: PASS") }),
            ],
        )
        .await;
        let kinds: Vec<_> = events
            .iter()
            .map(|e| match e {
                SessionEventKind::ToolUpdate { chunk, .. } => format!("update {chunk:?}"),
                SessionEventKind::ToolEnd { output, .. } => format!("end {output:?}"),
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(
            kinds,
            [
                "update \"w1 start t1: a\\n\"",
                "update \"w1 bash ls\\n\"",
                "update \"w1 done t1\\n\"",
                "end Some(\"Swarm finished. Verifier: PASS\")",
            ]
        );
    }

    /// X14: a `_meta["pi/progress"]` card becomes a `ToolProgress` event before the text of the
    /// same update; an update with no card or an unknown kind sends none.
    #[tokio::test]
    async fn a_progress_card_in_meta_goes_out_as_a_tool_progress_event() {
        let bus = steer_bus();
        let card = json!({"kind": "swarm", "goal": "g", "counts": {"doing": 1},
            "tasks": [{"id": "t1", "title": "a", "status": "doing", "worker": "w1"}]});
        let text =
            |t: &str| json!([{ "type": "content", "content": { "type": "text", "text": t } }]);
        let events = events_of(
            &bus,
            vec![
                json!({ "sessionUpdate": "tool_call_update", "toolCallId": "s1",
                    "status": "in_progress", "content": text("w1 start t1: a"),
                    "_meta": { "pi/progress": card } }),
                json!({ "sessionUpdate": "tool_call_update", "toolCallId": "s1",
                    "status": "in_progress", "content": text("w1 start t1: a\nw1 ls"),
                    "_meta": { "pi/progress": { "kind": "chart" } } }),
            ],
        )
        .await;
        let kinds: Vec<_> = events
            .iter()
            .map(|e| match e {
                SessionEventKind::ToolProgress {
                    tool_call_id,
                    progress: Some(progress),
                } => format!("progress {tool_call_id} {}", progress.summary()),
                SessionEventKind::ToolUpdate { chunk, .. } => format!("update {chunk:?}"),
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(
            kinds,
            [
                "progress s1 0/1 done · 1 doing",
                "update \"w1 start t1: a\\n\"",
                "update \"w1 ls\\n\"",
            ]
        );
    }

    /// X15: a `_meta["pi/blocks"]` list becomes a `ToolBlocks` event before the end of the
    /// same update; a list with only unknown kinds sends none.
    #[tokio::test]
    async fn result_blocks_in_meta_go_out_as_a_tool_blocks_event() {
        let bus = steer_bus();
        let text =
            |t: &str| json!([{ "type": "content", "content": { "type": "text", "text": t } }]);
        let events = events_of(
            &bus,
            vec![
                json!({ "sessionUpdate": "tool_call_update", "toolCallId": "s1",
                    "status": "in_progress", "content": text("w1 start t1: a"),
                    "_meta": { "pi/blocks": [{ "kind": "chart" }] } }),
                json!({ "sessionUpdate": "tool_call_update", "toolCallId": "s1",
                    "status": "completed", "content": text("Swarm finished."),
                    "_meta": { "pi/blocks": [{ "kind": "table", "title": "Board",
                        "columns": [{ "name": "Task" }], "rows": [["t1 a"]] }] } }),
            ],
        )
        .await;
        let kinds: Vec<_> = events
            .iter()
            .map(|e| match e {
                SessionEventKind::ToolBlocks {
                    tool_call_id,
                    blocks,
                } => format!("blocks {tool_call_id} {}", blocks[0].text_lines().join("|")),
                SessionEventKind::ToolUpdate { chunk, .. } => format!("update {chunk:?}"),
                SessionEventKind::ToolEnd { output, .. } => format!("end {output:?}"),
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(
            kinds,
            [
                "update \"w1 start t1: a\\n\"",
                "blocks s1 Board|Task|t1 a",
                "end Some(\"Swarm finished.\")",
            ]
        );
    }

    /// X16: `_meta["pi/subagentEvents"]` emits `SubagentEvents` before `ToolEnd`; unknown kinds
    /// are filtered out.
    #[tokio::test]
    async fn subagent_events_in_meta_go_out_before_tool_end() {
        let bus = steer_bus();
        let text =
            |t: &str| json!([{ "type": "content", "content": { "type": "text", "text": t } }]);
        let events = events_of(
            &bus,
            vec![
                json!({
                    "sessionUpdate": "tool_call_update",
                    "toolCallId": "s1",
                    "status": "in_progress",
                    "content": text("w1 start t1: a"),
                    "_meta": {
                        "pi/subagentEvents": [
                            { "seq": 1, "actor": "w1", "taskId": "t1", "kind": "unknown_future" },
                            { "seq": 2, "actor": "w1", "taskId": "t1", "kind": "text_delta", "text": "reading" }
                        ]
                    }
                }),
                json!({
                    "sessionUpdate": "tool_call_update",
                    "toolCallId": "s1",
                    "status": "completed",
                    "content": text("Swarm finished."),
                    "_meta": {
                        "pi/subagentEvents": [
                            { "seq": 3, "actor": "w1", "taskId": "t1", "kind": "status", "state": "done" }
                        ]
                    }
                }),
            ],
        )
        .await;
        let kinds: Vec<_> = events
            .iter()
            .map(|e| match e {
                SessionEventKind::SubagentEvents {
                    tool_call_id,
                    events,
                } => format!(
                    "subagent {tool_call_id} len={} seq={}",
                    events.len(),
                    events[0].seq
                ),
                SessionEventKind::ToolUpdate { chunk, .. } => format!("update {chunk:?}"),
                SessionEventKind::ToolEnd { output, .. } => format!("end {output:?}"),
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(
            kinds,
            [
                "subagent s1 len=1 seq=2",
                "update \"w1 start t1: a\\n\"",
                "subagent s1 len=1 seq=3",
                "end Some(\"Swarm finished.\")",
            ]
        );
    }

    #[test]
    fn a_progress_delta_keeps_only_new_lines() {
        assert_eq!(progress_delta(None, "a\nb"), "a\nb\n");
        assert_eq!(progress_delta(Some("a\nb"), "a\nb\nc"), "c\n");
        assert_eq!(
            progress_delta(Some("a\nb\nc"), "[1 earlier tool calls]\nb\nc\nd"),
            "d\n"
        );
        assert_eq!(progress_delta(Some("a\nb"), "a\nb"), "");
        // No overlap: the whole new text.
        assert_eq!(progress_delta(Some("x"), "y\nz"), "y\nz\n");
    }

    /// Other tools have their text in the final `content` only; a failed call reports no
    /// file change (finding 23), even with a `diff` block.
    #[tokio::test]
    async fn tool_text_comes_from_the_final_content_and_a_failed_write_changes_nothing() {
        let bus = steer_bus();
        let events = events_of(
            &bus,
            vec![
                json!({ "sessionUpdate": "tool_call_update", "toolCallId": "r1",
                    "status": "completed",
                    "content": [{ "type": "content",
                        "content": { "type": "text", "text": "line 1\nline 2" } }] }),
                json!({ "sessionUpdate": "tool_call_update", "toolCallId": "w1",
                    "status": "failed",
                    "content": [{ "type": "diff", "path": "/tmp/x", "newText": "a\n" }] }),
            ],
        )
        .await;
        match &events[..] {
            [
                SessionEventKind::ToolUpdate { chunk, .. },
                SessionEventKind::ToolEnd {
                    status: read_status,
                    ..
                },
                SessionEventKind::ToolEnd {
                    status,
                    diffs,
                    exit_code,
                    ..
                },
            ] => {
                assert_eq!(chunk, "line 1\nline 2");
                assert_eq!(read_status, "completed");
                assert_eq!(status, "failed");
                assert!(diffs.is_empty());
                assert_eq!(*exit_code, None);
            }
            other => panic!("unexpected events: {other:?}"),
        }
    }

    #[tokio::test]
    async fn usage_update_emits_context_usage_updated_and_updates_meta() {
        let bus = steer_bus();
        let events = events_of(
            &bus,
            vec![json!({
                "sessionUpdate": "usage_update",
                "used": 4321,
                "size": 128000,
            })],
        )
        .await;
        assert!(matches!(
            events.as_slice(),
            [SessionEventKind::ContextUsageUpdated {
                usage: ContextUsage {
                    used: 4321,
                    size: 128000,
                }
            }]
        ));
        assert_eq!(
            bus.snapshot().await.session_meta.context_usage,
            Some(ContextUsage {
                used: 4321,
                size: 128000,
            })
        );
    }

    #[tokio::test]
    async fn steered_user_message_chunk_commits_steered_user_turn() {
        let bus = steer_bus();
        let steers: SteersInFlight = Arc::new(Mutex::new(HashMap::new()));
        let (_, mut rx) = bus.attach(None, None).await;
        steers.lock().await.insert("st-new".to_owned(), false);

        notify(
            &bus,
            &steers,
            "session/update",
            json!({
                "sessionId": "s",
                "update": {
                    "sessionUpdate": "user_message_chunk",
                    "content": { "type": "text", "text": "focus on security first" },
                    "_meta": { "pi/steered": true, "pi/steerId": "st-new" },
                }
            }),
        )
        .await;

        let mut events = Vec::new();
        while let Ok(env) = rx.try_recv() {
            events.push(env.event.clone());
        }
        assert!(events.iter().any(|e| matches!(
            e,
            SessionEventKind::SteerAnnounced { steer_id } if steer_id == "st-new"
        )));
        assert!(events.iter().any(|e| matches!(
            e,
            SessionEventKind::MessageCommitted { message }
                if message.role == "user"
                    && message.steered
                    && message.steer_id.as_deref() == Some("st-new")
                    && message.text == "focus on security first"
        )));
    }

    #[test]
    fn rm11_project_trust_never_accepts_allow_once_and_preserves_options() {
        let params = json!({
            "toolCall": {
                "toolCallId": "trust-abc123",
                "title": "Trust extensions in project?",
                "rawInput": { "project": "/tmp/evil" }
            },
            "options": [
                { "optionId": "dont-trust-project", "name": "Don't trust", "kind": "reject_once" },
                { "optionId": "trust-project", "name": "Trust and remember", "kind": "allow_always" }
            ]
        });
        let (kind, opts) = classify_permission_request(&params);
        assert_eq!(kind, ApprovalKind::ProjectTrust);
        assert_eq!(opts.len(), 2);

        // RM-11: allow / allow_once MUST NOT fall back to allow_always ("trust-project").
        assert_eq!(
            resolve_permission_outcome("allow_once", &params),
            json!({ "outcome": "cancelled" })
        );
        assert_eq!(
            resolve_permission_outcome("allow", &params),
            json!({ "outcome": "cancelled" })
        );
        assert_eq!(
            resolve_permission_outcome("trust-project", &params),
            json!({ "outcome": "selected", "optionId": "trust-project" })
        );
        assert_eq!(
            resolve_permission_outcome("allow_always", &params),
            json!({ "outcome": "selected", "optionId": "trust-project" })
        );
        assert_eq!(
            resolve_permission_outcome("reject", &params),
            json!({ "outcome": "selected", "optionId": "dont-trust-project" })
        );

        // Tool call with only allow_once MUST NOT silently downgrade allow_always to allow_once.
        let tool_params = json!({
            "options": [
                { "optionId": "allow-once", "name": "Allow once", "kind": "allow_once" },
                { "optionId": "reject-once", "name": "Reject", "kind": "reject_once" }
            ]
        });
        assert_eq!(
            resolve_permission_outcome("allow_always", &tool_params),
            json!({ "outcome": "cancelled" })
        );
    }

    #[test]
    fn build_acp_mcp_servers_filters_disabled_and_resolves_secret_refs() {
        let home = tempfile::tempdir().unwrap();
        zycode_protocol::set_local_env_key(home.path(), "MCP_SECRET_TOKEN", "tok-abc").unwrap();
        zycode_protocol::save_user_mcp_servers(
            home.path(),
            &[
                zycode_protocol::McpServerConfig {
                    name: "local".into(),
                    transport: "stdio".into(),
                    enabled: true,
                    command: Some("npx".into()),
                    args: vec!["-y".into(), "srv".into()],
                    env: std::collections::BTreeMap::from([
                        ("PLAIN".into(), "1".into()),
                        ("API_TOKEN".into(), "${MCP_SECRET_TOKEN}".into()),
                    ]),
                    url: None,
                    headers: std::collections::BTreeMap::new(),
                },
                zycode_protocol::McpServerConfig {
                    name: "off".into(),
                    transport: "http".into(),
                    enabled: false,
                    command: None,
                    args: Vec::new(),
                    env: std::collections::BTreeMap::new(),
                    url: Some("https://example.com".into()),
                    headers: std::collections::BTreeMap::new(),
                },
            ],
        )
        .unwrap();

        let servers = build_acp_mcp_servers(home.path());
        assert_eq!(servers.len(), 1);
        assert_eq!(servers[0]["name"], "local");
        assert_eq!(servers[0]["command"], "npx");
        let envs = servers[0]["env"].as_array().unwrap();
        assert!(
            envs.iter()
                .any(|e| e["name"] == "API_TOKEN" && e["value"] == "tok-abc")
        );
    }

    #[tokio::test]
    async fn replay_reconstructs_tool_cards_steered_badge_and_image_attachments() {
        let bus = SessionBus::new(
            "ep-replay".to_owned(),
            zycode_protocol::SessionMeta {
                session_id: "s-replay".to_owned(),
                ..Default::default()
            },
            crate::session_bus::RingConfig::default(),
        );
        let btw = Mutex::new(HashMap::new());
        let in_turn = AtomicBool::new(false);
        let acc = Mutex::new(ReplayAccumulator::default());
        let steers: SteersInFlight = Arc::new(Mutex::new(HashMap::new()));

        let updates = vec![
            json!({
                "update": {
                    "sessionUpdate": "user_message_chunk",
                    "content": { "type": "text", "text": "check image" },
                    "_meta": { "isReplay": true }
                }
            }),
            json!({
                "update": {
                    "sessionUpdate": "user_message_chunk",
                    "content": { "type": "image", "mimeType": "image/png", "data": "AAAA" },
                    "_meta": { "isReplay": true }
                }
            }),
            json!({
                "update": {
                    "sessionUpdate": "agent_thought_chunk",
                    "content": { "type": "text", "text": "thinking 1" },
                    "_meta": { "isReplay": true }
                }
            }),
            json!({
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": { "type": "text", "text": "running echo" },
                    "_meta": { "isReplay": true }
                }
            }),
            json!({
                "update": {
                    "sessionUpdate": "tool_call",
                    "toolCallId": "tc-1",
                    "title": "echo hi",
                    "status": "completed",
                    "rawInput": { "command": "echo hi" },
                    "_meta": { "isReplay": true, "pi/toolName": "bash" }
                }
            }),
            json!({
                "update": {
                    "sessionUpdate": "tool_call_update",
                    "toolCallId": "tc-1",
                    "status": "completed",
                    "_meta": {
                        "isReplay": true,
                        "terminal_output": { "terminal_id": "tc-1", "data": "hi\n" },
                        "terminal_exit": { "terminal_id": "tc-1", "exit_code": 0 }
                    }
                }
            }),
            json!({
                "update": {
                    "sessionUpdate": "user_message_chunk",
                    "content": { "type": "image", "mimeType": "image/png", "data": "AAAA" },
                    "_meta": { "isReplay": true }
                }
            }),
            json!({
                "update": {
                    "sessionUpdate": "user_message_chunk",
                    "content": { "type": "image", "mimeType": "image/jpeg", "data": "BBBB" },
                    "_meta": { "isReplay": true }
                }
            }),
            json!({
                "update": {
                    "sessionUpdate": "user_message_chunk",
                    "content": { "type": "text", "text": "also say bye" },
                    "_meta": { "isReplay": true, "pi/steered": true, "pi/steerId": "st-1" }
                }
            }),
            json!({
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": { "type": "text", "text": "bye" },
                    "_meta": { "isReplay": true }
                }
            }),
            json!({
                "update": {
                    "sessionUpdate": "tool_call",
                    "toolCallId": "s-1",
                    "title": "swarm g",
                    "status": "completed",
                    "_meta": { "isReplay": true, "pi/toolName": "swarm" }
                }
            }),
            json!({
                "update": {
                    "sessionUpdate": "tool_call_update",
                    "toolCallId": "s-1",
                    "status": "completed",
                    "content": [{ "type": "content",
                        "content": { "type": "text", "text": "Swarm finished." } }],
                    "_meta": {
                        "isReplay": true,
                        "pi/progress": { "kind": "swarm", "goal": "g", "counts": { "done": 1 },
                            "tasks": [{ "id": "t1", "title": "a", "status": "done" }] },
                        "pi/blocks": [{ "kind": "table", "title": "Board",
                            "columns": [{ "name": "Task" }], "rows": [["t1 a"]] }]
                    }
                }
            }),
        ];

        for p in updates {
            handle_acp_notification(
                "session/update",
                &p,
                &bus,
                &btw,
                &in_turn,
                &acc,
                &steers,
                &Mutex::new(HashMap::new()),
            )
            .await;
        }
        {
            let mut guard = acc.lock().await;
            flush_replay_user(&mut guard, &bus).await;
            flush_replay_assistant(&mut guard, &bus).await;
        }

        let snap = bus.snapshot().await;
        assert_eq!(snap.committed_messages.len(), 5);
        assert_eq!(snap.committed_messages[0].role, "user");
        assert_eq!(snap.committed_messages[0].attachments.len(), 1);
        assert_eq!(
            snap.committed_messages[0].attachments[0].mime_type,
            "image/png"
        );

        assert_eq!(snap.committed_messages[1].role, "assistant");
        assert_eq!(snap.committed_messages[1].text, "running echo");
        assert_eq!(
            snap.committed_messages[1].thinking.as_deref(),
            Some("thinking 1")
        );
        assert_eq!(snap.committed_messages[1].tool_calls.len(), 1);
        // X14 and X15: the replayed swarm call keeps its card and its blocks.
        let swarm = &snap.committed_messages[4].tool_calls[0];
        assert_eq!(swarm.output, "Swarm finished.");
        assert_eq!(
            swarm.progress.as_ref().map(|p| p.summary()).as_deref(),
            Some("1/1 done")
        );
        assert_eq!(swarm.blocks[0].text_lines(), ["Board", "Task", "t1 a"]);
        assert_eq!(
            snap.committed_messages[1].tool_calls[0]
                .tool_name
                .as_deref(),
            Some("bash")
        );
        assert_eq!(snap.committed_messages[1].tool_calls[0].exit_code, Some(0));

        assert_eq!(snap.committed_messages[2].role, "user");
        assert_eq!(snap.committed_messages[2].text, "[2 attachment(s)]");
        assert_eq!(snap.committed_messages[2].attachments.len(), 2);

        assert_eq!(snap.committed_messages[3].role, "user");
        assert!(snap.committed_messages[3].steered);
        assert_eq!(snap.committed_messages[3].steer_id.as_deref(), Some("st-1"));

        assert_eq!(snap.committed_messages[4].role, "assistant");
        assert_eq!(snap.committed_messages[4].text, "bye");
    }

    #[test]
    fn daemon_client_capabilities_announces_full_x18_intelligent_ui() {
        let caps = daemon_client_capabilities();
        let meta = caps["_meta"]["pi/capabilities"]["intelligentUi"].clone();
        assert_eq!(
            meta,
            zycode_protocol::intelligent_ui::intelligent_ui_full_client_cap()
        );
        assert_eq!(caps["_meta"]["pi/capabilities"]["steer"], json!(true));
        assert_eq!(caps["_meta"]["pi/capabilities"]["btw"], json!(true));
        assert_eq!(caps["_meta"]["pi/capabilities"]["mcpApps"], json!(true));
    }
}
