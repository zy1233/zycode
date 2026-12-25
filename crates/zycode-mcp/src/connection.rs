//! One MCP server of one session: its task, its state, its calls (`connection.py`, design
//! §5.2).
//!
//! States:
//!
//! ```text
//! new -> starting -> ready -> stopped / closed
//!           |          |
//!           v          v
//!         failed      dead        (dead: a call found the server gone, or the connection ended)
//! ```
//!
//! A server that is `dead` is connected again by the next tool call, at most
//! `MAX_AUTO_RECONNECTS` times in a row (a call that gets an answer starts the count again). So
//! is a `failed` one: only a server that has been ready has tools to call, so a `failed` server
//! that gets a call is one that did not come back. `/mcp reconnect` has no such limit.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
use zycode_core::sync::LockExt as _;

use serde_json::Value;
use tokio_util::sync::CancellationToken;
use zycode_core::ToolAnnotations;

use crate::apps::{AppResource, PAGE_TIMEOUT, ToolUi};
use crate::errors::{RequestError, describe_error, error_text_for_model, startup_timeout_text};
use crate::jsonrpc::Peer;
use crate::redact::secrets_of;
use crate::server::{ClientMcpServer, Transport};
use crate::settings::{CLOSE_GRACE, MAX_AUTO_RECONNECTS, PING_TIMEOUT, Settings, format_g};
use crate::transport::{executable_name, open, open_server_log};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    New,
    Starting,
    Ready,
    Failed,
    Dead,
    Stopped,
    Closed,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Starting => "starting",
            Self::Ready => "ready",
            Self::Failed => "failed",
            Self::Dead => "dead",
            Self::Stopped => "stopped",
            Self::Closed => "closed",
        }
    }
}

/// A tool as the server lists it.
#[derive(Debug, Clone)]
pub struct ToolInfo {
    pub name: String,
    /// The description of the server, as it gave it (`None`: none or not text).
    pub description: Option<String>,
    pub input_schema: Value,
    pub annotations: Option<ToolAnnotations>,
    pub has_output_schema: bool,
    /// `_meta.ui`: its page, and who may call it (MCP Apps).
    pub ui: ToolUi,
}

impl ToolInfo {
    fn from_listing(tool: &Value) -> Option<Self> {
        let name = tool.get("name").and_then(Value::as_str)?.to_string();
        let hints = tool.get("annotations");
        let hint = |key: &str| hints.and_then(|h| h.get(key)).and_then(Value::as_bool);
        let annotations = ToolAnnotations {
            read_only_hint: hint("readOnlyHint"),
            destructive_hint: hint("destructiveHint"),
            idempotent_hint: hint("idempotentHint"),
            open_world_hint: hint("openWorldHint"),
        };
        Some(Self {
            name,
            description: tool
                .get("description")
                .and_then(Value::as_str)
                .map(str::to_string),
            input_schema: tool
                .get("inputSchema")
                .filter(|s| s.is_object())
                .cloned()
                .unwrap_or_else(|| Value::Object(Default::default())),
            annotations: (annotations != ToolAnnotations::default()).then_some(annotations),
            has_output_schema: tool.get("outputSchema").is_some_and(|s| !s.is_null()),
            ui: ToolUi::from_meta(tool.get("_meta")),
        })
    }
}

/// What a connection tells its owner.
pub(crate) type ReadyFn = Arc<dyn Fn(&Arc<ServerConnection>, Vec<ToolInfo>) + Send + Sync>;
pub(crate) type EventFn = Arc<dyn Fn(&str, &str, String) + Send + Sync>;

struct Inner {
    state: State,
    error: Option<String>,
    log_path: Option<PathBuf>,
    barrier_spent: bool,
    tools: HashMap<String, ToolInfo>,
    peer: Option<Arc<Peer>>,
    task: Option<tokio::task::JoinHandle<()>>,
    stop: CancellationToken,
    /// Cancelled when the current start is over: ready, failed or stopped.
    started: CancellationToken,
    generation: u64,
    closing: bool,
    auto_reconnects: u32,
}

/// The connection to one server that the client passed.
pub struct ServerConnection {
    pub server: ClientMcpServer,
    cwd: Option<PathBuf>,
    home: PathBuf,
    settings: Settings,
    secrets: Vec<String>,
    on_ready: ReadyFn,
    on_event: EventFn,
    me: Weak<ServerConnection>,
    inner: Mutex<Inner>,
    /// One reconnect at a time.
    lock: tokio::sync::Mutex<()>,
}

impl ServerConnection {
    pub(crate) fn new(
        server: ClientMcpServer,
        cwd: Option<PathBuf>,
        home: PathBuf,
        settings: Settings,
        on_ready: ReadyFn,
        on_event: EventFn,
    ) -> Arc<Self> {
        let secrets = secrets_of(&server);
        Arc::new_cyclic(|me| Self {
            server,
            cwd: cwd.filter(|c| c.is_dir()),
            home,
            settings,
            secrets,
            on_ready,
            on_event,
            me: me.clone(),
            inner: Mutex::new(Inner {
                state: State::New,
                error: None,
                log_path: None,
                barrier_spent: false,
                tools: HashMap::new(),
                peer: None,
                task: None,
                stop: CancellationToken::new(),
                started: CancellationToken::new(),
                generation: 0,
                closing: false,
                auto_reconnects: 0,
            }),
            lock: tokio::sync::Mutex::new(()),
        })
    }

    pub fn name(&self) -> &str {
        &self.server.name
    }

    pub fn state(&self) -> State {
        self.inner.lock_ignore_poison().state
    }

    /// Why the server failed or stopped, for the user: short, one line, no secret.
    pub fn error(&self) -> Option<String> {
        self.inner.lock_ignore_poison().error.clone()
    }

    pub fn log_path(&self) -> Option<PathBuf> {
        self.inner.lock_ignore_poison().log_path.clone()
    }

    /// The tools of the model (a server can have more, for its pages only).
    pub fn tool_count(&self) -> usize {
        let inner = self.inner.lock_ignore_poison();
        inner.tools.values().filter(|tool| tool.ui.model).count()
    }

    /// A tool of the server, as it listed it.
    pub fn tool(&self, name: &str) -> Option<ToolInfo> {
        self.inner.lock_ignore_poison().tools.get(name).cloned()
    }

    pub fn secrets(&self) -> &[String] {
        &self.secrets
    }

    pub(crate) fn barrier_spent(&self) -> bool {
        self.inner.lock_ignore_poison().barrier_spent
    }

    pub(crate) fn spend_barrier(&self) {
        self.inner.lock_ignore_poison().barrier_spent = true;
    }

    /// Return when the server is ready, or when it failed (or was stopped).
    pub async fn wait_started(&self) {
        let started = self.inner.lock_ignore_poison().started.clone();
        started.cancelled().await;
    }

    // -- life ---------------------------------------------------------------------------

    /// Begin to connect. This starts a task and returns: nothing is awaited here.
    pub fn start(&self) {
        let mut inner = self.inner.lock_ignore_poison();
        if inner.closing || matches!(inner.state, State::Starting | State::Ready) {
            return;
        }
        self.launch(&mut inner);
    }

    fn launch(&self, inner: &mut Inner) {
        inner.generation += 1;
        inner.state = State::Starting;
        inner.error = None;
        inner.stop = CancellationToken::new();
        inner.started = CancellationToken::new();
        let Some(me) = self.me.upgrade() else {
            return;
        };
        let generation = inner.generation;
        let stop = inner.stop.clone();
        let started = inner.started.clone();
        inner.task = Some(zycode_core::panic_scope::spawn(
            me.run(generation, stop, started),
        ));
    }

    async fn run(
        self: Arc<Self>,
        generation: u64,
        stop: CancellationToken,
        started: CancellationToken,
    ) {
        let mut log = None;
        if self.server.transport == Transport::Stdio {
            let (file, path) = open_server_log(&self.home, &self.server.name);
            log = file;
            self.inner.lock_ignore_poison().log_path = path;
        }
        let mut failure: Option<String> = None;
        let mut peer: Option<Arc<Peer>> = None;
        // `initialize` and the tool list, with a time limit; told to stop meanwhile: `None`.
        // A value too large for a `Duration` is no limit (`PI_MCP_STARTUP_TIMEOUT=1e30`).
        let limit =
            Duration::try_from_secs_f64(self.settings.startup_timeout).unwrap_or(Duration::MAX);
        let start_up = async {
            let opened =
                Peer::connect(|core| open(&self.server, core, self.cwd.as_deref(), log)).await?;
            peer = Some(opened.clone());
            opened.initialize(self.settings.apps).await?;
            opened.list_tools().await
        };
        let outcome = tokio::select! {
            _ = stop.cancelled() => None,
            result = tokio::time::timeout(limit, start_up) => Some(result),
        };
        match outcome {
            None => {}
            Some(Err(_)) => failure = Some(startup_timeout_text(self.settings.startup_timeout)),
            Some(Ok(Err(error))) => failure = Some(self.reason(&error)),
            Some(Ok(Ok(listing))) => {
                let peer = peer.clone().expect("the connection is open");
                // A name that comes twice keeps its first place and its last listing (a dict).
                let mut tools: Vec<ToolInfo> = Vec::new();
                for info in listing.iter().filter_map(ToolInfo::from_listing) {
                    match tools.iter_mut().find(|t| t.name == info.name) {
                        Some(slot) => *slot = info,
                        None => tools.push(info),
                    }
                }
                let ready = {
                    let mut inner = self.inner.lock_ignore_poison();
                    if inner.generation == generation {
                        inner.tools = tools.iter().map(|t| (t.name.clone(), t.clone())).collect();
                        inner.peer = Some(peer.clone());
                        inner.state = State::Ready;
                        true
                    } else {
                        false
                    }
                };
                if ready {
                    (self.on_ready)(&self, tools);
                    started.cancel();
                    tokio::select! {
                        _ = stop.cancelled() => {}
                        _ = peer.core().ended().cancelled() => {
                            let reason = peer.core().end_reason().unwrap_or_default();
                            failure = Some(describe_error(&reason, &self.secrets));
                        }
                    }
                }
            }
        }
        // Closing the transport is the last thing the task does, outside the time limit.
        if let Some(peer) = peer {
            peer.close().await;
        }
        let event = {
            let mut inner = self.inner.lock_ignore_poison();
            if inner.generation == generation {
                // (a task that ended late must not overwrite the state of its successor)
                inner.peer = None;
                self.finish(&mut inner, failure)
            } else {
                None
            }
        };
        if let Some(text) = event {
            (self.on_event)(&self.server.name, "failed", text);
        }
        started.cancel();
    }

    /// Why the start failed, for the user.
    fn reason(&self, error: &RequestError) -> String {
        if *error == RequestError::CommandNotFound {
            return format!(
                "command not found: \"{}\". Check that it is on PATH.",
                executable_name(&self.server)
            );
        }
        describe_error(error.message(), &self.secrets)
    }

    /// Set the state when the task ends. A `dead` or `failed` server stays so. Returns the
    /// notice of a failed start.
    fn finish(&self, inner: &mut Inner, failure: Option<String>) -> Option<String> {
        if let Some(reason) = failure {
            let was_ready = inner.state == State::Ready;
            inner.error = Some(reason);
            inner.state = if was_ready {
                State::Dead
            } else {
                State::Failed
            };
            return (!was_ready).then(|| self.failure_notice(inner));
        }
        if matches!(inner.state, State::Starting | State::Ready) {
            inner.state = if inner.closing {
                State::Closed
            } else {
                State::Stopped
            };
        }
        None
    }

    fn failure_notice(&self, inner: &Inner) -> String {
        let mut text = format!(
            "MCP server \"{}\" did not start: {}",
            self.server.name,
            inner.error.as_deref().unwrap_or("")
        );
        if !text.ends_with('.') {
            text.push('.');
        }
        text.push_str(" Its tools are not available in this session.");
        if let Some(path) = &inner.log_path {
            text.push_str(&format!(" Log: {}", path.display()));
        }
        text
    }

    /// Ask the task to end, give it `CLOSE_GRACE`, then stop it.
    async fn stop_task(&self) {
        let (task, stop) = {
            let mut inner = self.inner.lock_ignore_poison();
            (inner.task.take(), inner.stop.clone())
        };
        let Some(mut task) = task else {
            return;
        };
        if task.is_finished() {
            return;
        }
        stop.cancel();
        if tokio::time::timeout(CLOSE_GRACE, &mut task).await.is_err() {
            task.abort();
            let _ = tokio::time::timeout(CLOSE_GRACE, task).await;
        }
    }

    /// End the server for good (the session is over).
    pub async fn close(&self) {
        self.inner.lock_ignore_poison().closing = true;
        self.stop_task().await;
        let mut inner = self.inner.lock_ignore_poison();
        if inner.state != State::Failed {
            inner.state = State::Closed;
        }
        inner.peer = None;
        inner.started.cancel();
    }

    /// Connect again, whatever the state is (`/mcp reconnect`). Waits for the result. When it
    /// works, the user has stepped in, so the reconnects that calls start by themselves count
    /// from zero again.
    pub async fn reconnect(&self) -> Result<(), String> {
        let _one = self.lock.lock().await;
        if self.inner.lock_ignore_poison().closing {
            return Err(format!("MCP server \"{}\" is closed.", self.server.name));
        }
        self.restart().await;
        let mut inner = self.inner.lock_ignore_poison();
        if inner.state == State::Ready {
            inner.auto_reconnects = 0;
        }
        Ok(())
    }

    async fn restart(&self) {
        self.stop_task().await;
        let started = {
            let mut inner = self.inner.lock_ignore_poison();
            if inner.closing {
                // the session ended while the old task was stopping
                return;
            }
            self.launch(&mut inner);
            inner.started.clone()
        };
        started.cancelled().await;
    }

    /// A call found the server gone. The next call connects it again.
    pub fn mark_dead(&self, reason: String) {
        let mut inner = self.inner.lock_ignore_poison();
        if inner.state != State::Ready {
            return;
        }
        inner.state = State::Dead;
        inner.error = Some(reason);
        // the task ends and closes what is left of the transport
        inner.stop.cancel();
    }

    /// Ping a server that should be ready. A server that is gone becomes `dead`; one that is
    /// only slow (busy with a call) is left as it is.
    pub async fn probe(&self) {
        let peer = {
            let inner = self.inner.lock_ignore_poison();
            if inner.state != State::Ready {
                return;
            }
            inner.peer.clone()
        };
        let Some(peer) = peer else {
            return;
        };
        if let Ok(Err(error)) = tokio::time::timeout(PING_TIMEOUT, peer.ping()).await
            && error.connection_lost()
        {
            self.mark_dead(describe_error(error.message(), &self.secrets));
        }
    }

    // -- calls --------------------------------------------------------------------------

    /// Make sure a call can go out: wait for a start in progress, connect a dead server.
    async fn ensure_ready(&self) -> Result<(), String> {
        if self.state() == State::Starting {
            self.wait_started().await;
        }
        match self.state() {
            State::Ready => Ok(()),
            // "failed" counts too: only a server that was ready has tools to call, so a failed
            // one that gets a call is one that did not come back.
            State::Dead | State::Stopped | State::Failed => self.reconnect_by_call().await,
            State::Closed => Err(format!("MCP server \"{}\" is closed.", self.server.name)),
            other => Err(format!(
                "MCP server \"{}\" is not connected ({}).",
                self.server.name,
                other.as_str()
            )),
        }
    }

    async fn reconnect_by_call(&self) -> Result<(), String> {
        let name = self.server.name.clone();
        let seen = self.inner.lock_ignore_poison().generation;
        {
            let _one = self.lock.lock().await;
            let (closing, generation, count) = {
                let inner = self.inner.lock_ignore_poison();
                (inner.closing, inner.generation, inner.auto_reconnects)
            };
            if closing {
                return Err(format!("MCP server \"{name}\" is closed."));
            }
            if generation == seen {
                // nobody else connected it while this call waited
                if count >= MAX_AUTO_RECONNECTS {
                    let text = format!(
                        "MCP server \"{name}\" stopped and cannot reconnect by itself. Use /mcp reconnect {name}."
                    );
                    (self.on_event)(&name, "exhausted", text.clone());
                    return Err(text);
                }
                self.inner.lock_ignore_poison().auto_reconnects += 1;
                self.restart().await;
            }
        }
        if self.state() == State::Ready {
            return Ok(());
        }
        let text = format!(
            "MCP server \"{name}\" stopped and did not come back: {}. Use /mcp reconnect {name}.",
            self.error().unwrap_or_default()
        );
        (self.on_event)(&name, "not-back", text.clone());
        Err(text)
    }

    /// `resources/read` of `uri`: the raw result. An error text is cleaned of secrets.
    pub async fn read_resource(
        &self,
        uri: &str,
        signal: &CancellationToken,
    ) -> Result<Value, String> {
        let name = &self.server.name;
        self.ensure_ready().await?;
        let peer = self.inner.lock_ignore_poison().peer.clone();
        let Some(peer) = peer else {
            return Err(format!("MCP server \"{name}\" is not connected (ready)."));
        };
        let outcome = tokio::select! {
            result = peer.read_resource(uri) => result,
            _ = signal.cancelled() => return Err("Operation aborted".into()),
            _ = tokio::time::sleep(PAGE_TIMEOUT) => {
                return Err(format!(
                    "MCP server \"{name}\" did not give the resource within {} s.",
                    PAGE_TIMEOUT.as_secs()
                ));
            }
        };
        outcome.map_err(|error| error_text_for_model(error.message(), &self.secrets))
    }

    /// The page `uri` of this server (MCP Apps).
    pub async fn read_app(
        &self,
        uri: &str,
        signal: &CancellationToken,
    ) -> Result<AppResource, String> {
        AppResource::from_read(&self.read_resource(uri, signal).await?)
    }

    /// Call `tool` of this server and return the raw `tools/call` result.
    ///
    /// The call has a time limit (`Settings::call_timeout`) and ends when the user aborts. A
    /// server that is gone is connected again, and a request that never left is sent again,
    /// once. An error text is cleaned of secrets.
    pub async fn call(
        &self,
        tool: &str,
        arguments: Value,
        signal: &CancellationToken,
    ) -> Result<(Value, bool), String> {
        let name = self.server.name.clone();
        let mut retried = false;
        loop {
            if signal.is_cancelled() {
                return Err("Operation aborted".into());
            }
            self.ensure_ready().await?;
            let (peer, info) = {
                let inner = self.inner.lock_ignore_poison();
                (inner.peer.clone(), inner.tools.get(tool).cloned())
            };
            let Some(info) = info else {
                return Err(format!(
                    "MCP server \"{name}\" does not offer the tool \"{tool}\" any more."
                ));
            };
            let Some(peer) = peer else {
                return Err(format!("MCP server \"{name}\" is not connected (ready)."));
            };
            let timeout =
                Duration::try_from_secs_f64(self.settings.call_timeout).unwrap_or(Duration::MAX);
            let outcome = tokio::select! {
                biased;
                result = peer.call_tool(tool, arguments.clone()) => result,
                _ = signal.cancelled() => return Err("Operation aborted".into()),
                _ = tokio::time::sleep(timeout) => {
                    return Err(format!(
                        "MCP server \"{name}\" did not answer the call of \"{tool}\" within {} s.",
                        format_g(self.settings.call_timeout)
                    ));
                }
            };
            match outcome {
                Ok(result) => {
                    // it works again: the next stop is a new case
                    self.inner.lock_ignore_poison().auto_reconnects = 0;
                    return Ok((result, info.has_output_schema));
                }
                Err(error) if !error.connection_lost() => {
                    // the server answered, with an error
                    self.inner.lock_ignore_poison().auto_reconnects = 0;
                    return Err(error_text_for_model(error.message(), &self.secrets));
                }
                Err(error) => {
                    let reason = describe_error(error.message(), &self.secrets);
                    self.mark_dead(reason.clone());
                    if matches!(error, RequestError::Unsent(_)) && !retried {
                        retried = true;
                        continue;
                    }
                    return Err(format!(
                        "MCP server \"{name}\" stopped while the tool ran: {reason}. The next call tries to connect it again."
                    ));
                }
            }
        }
    }
}
