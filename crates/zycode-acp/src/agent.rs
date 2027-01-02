//! The ACP agent: session methods, prompts, permissions (`pi_agent_cli/agent.py`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use zycode_core::sync::LockExt as _;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;
use zycode_core::agent_loop::{BeforeToolCallContext, BeforeToolCallResult, LoopHooks};
use zycode_core::panic_scope;
use zycode_core::{
    AgentContext, AgentEvent, AgentEventKind, AgentLoopConfig, ContentBlock, EventSink,
    ExecutionMode, LoopError, Message, StopReason, StreamFn, ThinkingLevel, ToolAnnotations,
    ToolRef, UserContent, UserMessage, run_agent_loop,
};
use zycode_harness::compaction::{
    CompactionSettings, compact_preparation, estimate_context_tokens, prepare_compaction,
    should_compact,
};
use zycode_harness::skills::{Skill, expand_skill_command};
use zycode_harness::{Session, SessionRepo, convert_to_llm, decode_cursor, encode_cursor};
use zycode_safety::classifier::ModelTarget;

use crate::auto::{
    AUDIT_ENTRY_TYPE, AutoCall, AutoInputs, AutoOrdered, AutoSession, BUILTIN_TOOL_NAMES,
    LOG_COMMAND, LOG_COMMAND_DESCRIPTION,
};
use crate::btw::{
    BTW_MAX_CONCURRENT_PER_SESSION, BtwHistoryTurn, BtwResult, LITERAL_BTW_NOTICE,
    build_btw_context, check_btw_history, is_literal_btw,
};
use crate::config::{AgentConfig, MOCK_PROVIDER, PermissionMode, compaction_settings, load_config};
use crate::context_usage::{
    CONTEXT_BREAKDOWN_METHOD, CountOptions, add_context_files, context_breakdown_result,
    context_texts, count_context, estimated_context_tokens, prompt_usage, stored_context_tokens,
    turn_context_tokens, usage_update,
};
use crate::git_context::{budget, format_git_status, snapshot_git_context};
use crate::projection::{Projector, project_replay, tool_kind};
use crate::rpc::{Connection, RpcError, RpcResult};
use crate::service::{AcpClient, PiSessionService, selected_option, session_update};
use crate::system_prompt::{build_system_prompt, load_prompt_files, load_session_skills};
use crate::token_count::{
    AnthropicCountCall, AnthropicCounter, COUNT_LOCAL, COUNT_PROVIDER, ProviderCache,
    TokenizerStore,
};
use crate::trust::{
    NoticeReason, ProjectTrustDecision, TRUST_OPTION_ID, TrustReason, TrustStore,
    decide_project_trust, notice_reason, project_key, realpath, skipped_project_resources,
    trust_explanation, trust_options, trust_tool_call, unsaved_trust_notice,
    untrusted_project_notice,
};
use zycode_session::{
    BtwCancelRequest, BtwCancelResponse, BtwRequest, BtwResponse, Committed, Emitter, EventKind,
    QueueUpdate, QueuedSteer, SessionClient, SessionService, SessionSnapshot, SteerOutcome,
    SteerRefusal, SteerRequest, SteerResponse, acp,
};

pub const AGENT_NAME: &str = "pi-rust";
pub const SESSION_LIST_PAGE_SIZE: usize = 50;
/// How long `session/load`, `session/resume` and `session/close` wait for a cancelled turn of
/// the same session to end before they answer with an error.
pub const STOP_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// One open session.
struct SessionState {
    id: String,
    cwd: PathBuf,
    inner: tokio::sync::Mutex<SessionInner>,
    /// The running prompt's cancel token.
    run: Mutex<Option<CancellationToken>>,
    /// Held for the whole of a prompt, until its last write to the session file.
    running: Arc<tokio::sync::Mutex<()>>,
    mode: Mutex<PermissionMode>,
    model_id: Mutex<String>,
    thinking: Mutex<ThinkingLevel>,
    /// One permission question at a time per session.
    asking: tokio::sync::Mutex<()>,
    trust: SessionTrust,
    /// The system prompt, built at the first turn and kept for the session (a stable prefix
    /// for the provider's prompt cache), as the harness keeps it; a change of model, thinking
    /// level or trust, and the first goal, build it again (`invalidate_system_prompt_cache`).
    system_prompt: tokio::sync::Mutex<Option<String>>,
    /// The skills of the session (`resources.skills`): loaded when it opens, again when the
    /// project becomes trusted. The system prompt, `/skill:` and the command list use them.
    skills: Mutex<Arc<Vec<Skill>>>,
    /// The tokens in the context as last counted (`_context_used`), for `usage_update`.
    context_used: Mutex<Option<u64>>,
    /// Whether `available_commands_update` went out (`_commands_advertised`).
    commands_advertised: AtomicBool,
    /// Swarm mode (`/swarm on`, `/swarm <job>`; `/swarm off`): the `swarm` tool and its mode line
    /// in every turn. It lives in this process: a session that is opened again has it off.
    swarm_mode: AtomicBool,
    /// What the user chose with `/codemode` in this session; `None`: `[codemode]` of `agent.toml`.
    codemode: Mutex<Option<crate::codemode::Mode>>,
    /// Plan mode ([`crate::plan`]), on top of `mode`: taken back from the file when the session
    /// opens.
    plan: crate::plan::Plan,
    /// The client opened the session with `_meta.planMode: false`: no Plan mode (the daemon, for
    /// a remote client).
    no_plan: bool,
    /// The client opened the session with `_meta.intelligentUi: false` (X18): no `iui` views, also
    /// when the client announced them (the daemon, for a remote client).
    no_iui: bool,
    /// The notes that the user said no to ([`crate::memory`]).
    declined_notes: Arc<crate::memory::Declined>,
    /// X9: the steers of the running prompt, and where that prompt is.
    steers: Mutex<SteerState>,
    /// Auto for this session (`AutoSession`): on while the mode is `auto`.
    auto: Arc<AutoSession>,
    /// The MCP servers that the client passed (`pi-mcp`): their tools, `/mcp`, the barrier.
    mcp: Arc<zycode_mcp::Manager>,
    /// The pages of MCP tools that a client has open ([`crate::mcp_apps`]).
    mcp_apps: crate::mcp_apps::AppServers,
    /// The lines of the MCP servers for the user, held until the client knows the session.
    notices: Arc<NoticeGate>,
    /// `/goal` and its tools (`pi-goal-x`), taken back from the file when the session opens.
    goal: Arc<crate::goal::Goal>,
    /// A search provider was set up when the session opened, so its requests carry `web_search`.
    /// Looked at once: the tools of a session do not change by themselves (a stable prefix).
    web_search: bool,
    /// The sub-agent definitions of `task`, loaded at the first prompt (once the question
    /// about the project is answered) and again when the project becomes trusted.
    agents: Mutex<Option<Arc<crate::agents::AgentDefinitions>>>,
    /// The PDD Kit bridge (`[pdd_kit]`, [`crate::pdd_kit`]): what it added to this session's
    /// commands. `None` when it is off or found nothing to load.
    pdd: Option<PddBridge>,
}

/// What the PDD Kit bridge loaded for one session: the variables that each of its `bash`
/// commands gets (the main loop, `task` and swarm sub-agents, post-edit checks), and what it
/// knows of the pinned Verus for the system prompt.
struct PddBridge {
    env: zycode_tools::SessionEnvHandle,
    status: Mutex<crate::pdd_kit::PddStatus>,
    /// The session has `pdd-kit mcp`, so the prompt block names `ast_grep`'s MCP name.
    ast_grep: bool,
}

/// The lines that the MCP servers of a session send the user (`ExtensionAPI.notify`). A client
/// knows a session only from the response that set it up on, so the lines wait until the
/// setup has sent the command list (`_open_notices`); after that they go out at once. A session
/// that is closed or bound again drops them (`_forget_notices`).
struct NoticeGate {
    events: Arc<Emitter>,
    session_id: String,
    inner: Mutex<GateState>,
}

#[derive(Default)]
struct GateState {
    open: bool,
    closed: bool,
    held: Vec<String>,
}

impl NoticeGate {
    fn new(events: Arc<Emitter>, session_id: &str) -> Self {
        Self {
            events,
            session_id: session_id.to_string(),
            inner: Mutex::new(GateState::default()),
        }
    }

    fn notify(&self, text: String) {
        if zycode_safety::pytext::strip(&text).is_empty() {
            return;
        }
        let mut inner = self.inner.lock_ignore_poison();
        if inner.closed {
            return;
        }
        if !inner.open {
            inner.held.push(text);
            return;
        }
        // under the lock: a line keeps its place after the held ones
        self.send(&text);
    }

    fn open(&self) {
        let mut inner = self.inner.lock_ignore_poison();
        if inner.closed {
            return;
        }
        for text in std::mem::take(&mut inner.held) {
            self.send(&text);
        }
        inner.open = true;
    }

    fn close(&self) {
        let mut inner = self.inner.lock_ignore_poison();
        inner.closed = true;
        inner.held.clear();
    }

    fn send(&self, text: &str) {
        self.events.emit(session_update(
            &self.session_id,
            crate::projection::chunk("agent_message_chunk", text, None),
        ));
    }
}

/// A user message that `pi/session/steer` put in (register item X9).
#[derive(Clone)]
struct Steer {
    id: String,
    message: UserMessage,
}

/// Where the registered prompt of a session is, for `pi/session/steer`.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum RunPhase {
    /// No run: no prompt, or a prompt whose run has not started (`waiting_for_barriers`).
    #[default]
    Idle,
    /// The run goes on: a steer joins the queue.
    Running,
    /// The run has ended and the prompt answers soon: a steer is a new prompt (`idle`).
    Over,
}

/// The steers of a session (`steer_queue` and `_steer_ids`). One lock for the queue and the
/// phase: a steer is taken only while the run goes on, and the end of the run clears what the
/// model has not seen, so nothing goes over to a later prompt.
#[derive(Default)]
struct SteerState {
    phase: RunPhase,
    /// Waiting for the next turn boundary, in order.
    queue: Vec<Steer>,
    /// Taken out of the queue by the loop and not shown to the model yet (`pending`).
    taken: Vec<Steer>,
    /// Shown to the model (`message_start`) until their `message_end` (`announced`).
    shown: Vec<Steer>,
}

/// One session's standing on its project's prompt files and skills (`_SessionTrust`).
///
/// The project's files are hashed when the session opens. When the answer is the user's to
/// give, the question goes out after the response of `session/new` (or load or resume), and
/// `settled` is cancelled once it is closed: answered, or never to be asked. A prompt waits
/// for that (or for its own cancel).
struct SessionTrust {
    trusted: AtomicBool,
    /// Why things were left out, for the notice (`None`: nothing was, or nothing to explain).
    why: Mutex<Option<NoticeReason>>,
    /// Cancelled once the question is closed: an event, not a cancel.
    settled: CancellationToken,
    /// Why a "yes" could not be saved (it holds for this session regardless).
    save_error: Mutex<Option<String>>,
    /// The task that asks; stopped when the session is replaced or closed.
    task: Mutex<Option<tokio::task::AbortHandle>>,
}

impl SessionTrust {
    fn new(decision: &ProjectTrustDecision) -> Self {
        let settled = CancellationToken::new();
        // Only a question that `pi-rust` puts keeps the session unsettled (Python:
        // `decision.can_ask`): a question about Python extensions alone changes nothing here.
        if !decision.pi_rust_asks() {
            settled.cancel();
        }
        Self {
            trusted: AtomicBool::new(decision.trusted()),
            why: Mutex::new(notice_reason(decision)),
            settled,
            save_error: Mutex::new(None),
            task: Mutex::new(None),
        }
    }

    fn trusted(&self) -> bool {
        self.trusted.load(Ordering::SeqCst)
    }

    fn set_why(&self, why: Option<NoticeReason>) {
        *self.why.lock_ignore_poison() = why;
    }

    /// `_drop_trust`: a question still open is withdrawn, and a prompt that waits for it is
    /// let go (it ends as cancelled: its turn token is cancelled with the session).
    fn end(&self) {
        if let Some(task) = self.task.lock_ignore_poison().take() {
            task.abort();
        }
        self.settled.cancel();
    }
}

/// What a session that was just set up sends after the response (`_deferred_session_setup`).
struct Setup {
    state: Arc<SessionState>,
    /// The settings of `agent.toml` that were not used (once per session in this process).
    notes: Option<String>,
    /// Whether to tell which project resources were left out (not when an earlier setup of
    /// the same open session still asks: that one tells).
    trust_notices: bool,
}

/// A registered turn of `session/prompt`. Dropping it frees the session for the next prompt:
/// first the cancel token, then the run lock (`stop_run` waits for that lock).
pub struct Turn {
    state: Arc<SessionState>,
    token: CancellationToken,
    /// The prompt's text (the text blocks joined with nothing between) and its images.
    text: String,
    images: Vec<ContentBlock>,
    _running: tokio::sync::OwnedMutexGuard<()>,
}

impl Drop for Turn {
    fn drop(&mut self) {
        // Only this turn can be registered while its guard lives (`start_prompt`).
        *self.state.run.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.state.steers.lock_ignore_poison().phase = RunPhase::Idle;
    }
}

struct SessionInner {
    file: Session,
    /// The conversation as the model sees it.
    messages: Vec<Message>,
    /// The first failed write of the running turn: the turn stops and answers with it.
    write_error: Option<RpcError>,
}

impl SessionState {
    fn mode(&self) -> PermissionMode {
        *self.mode.lock_ignore_poison()
    }
    fn model_id(&self) -> String {
        self.model_id.lock_ignore_poison().clone()
    }
    fn skills(&self) -> Arc<Vec<Skill>> {
        self.skills.lock_ignore_poison().clone()
    }
    fn thinking(&self) -> ThinkingLevel {
        *self.thinking.lock_ignore_poison()
    }
    /// The tools of `pi-goal-x` and `pi-web-access` that a request carries now: the goal tools
    /// once the session had a goal, `web_search` only with a search provider. A turn, the
    /// context card and `/btw` all take them from here, so they agree.
    fn goal_and_web_tools(&self) -> Vec<ToolRef> {
        let mut tools = Vec::new();
        if self.goal.offered() {
            tools.extend(self.goal.tools());
        }
        tools.extend(
            zycode_web::web_tools()
                .into_iter()
                .filter(|tool| self.web_search || tool.name() != zycode_web::search::NAME),
        );
        tools
    }
    /// What the PDD Kit bridge adds to this session's commands, if it is on.
    fn pdd_env(&self) -> Option<zycode_tools::SessionEnvHandle> {
        self.pdd.as_ref().map(|pdd| pdd.env.clone())
    }
}

pub struct Agent {
    /// Where the events go, and who answers the permission questions (the client).
    events: Arc<Emitter>,
    config: Mutex<AgentConfig>,
    repo: SessionRepo,
    sessions: Mutex<HashMap<String, Arc<SessionState>>>,
    /// Ids of open sessions that have no file yet: taken, though no file says so.
    reserved: Mutex<HashSet<String>>,
    /// Sessions whose setup goes on after the response that set them up.
    setups: Mutex<Vec<Setup>>,
    /// One question about trusting a project at a time, per project.
    project_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// The sessions that got their notices in this process: once per session, as Python.
    noticed: Mutex<HashSet<String>>,
    stream_fn: Arc<dyn StreamFn>,
    mock: bool,
    /// Whether the client opted into `/btw` (`clientCapabilities._meta["pi/capabilities"]`).
    client_btw: AtomicBool,
    /// Whether the client can show a form question (`clientCapabilities.elicitation.form`,
    /// ACP unstable): then the sessions get `ask_user_question`.
    client_elicitation: AtomicBool,
    /// Whether the client offers Plan mode: all but the chat gateway, where other people than
    /// the owner can write in the chat that would approve a plan.
    client_plan: AtomicBool,
    /// The client can show the pages of MCP tools (X17: `_meta["pi/capabilities"].mcpApps`).
    client_mcp_apps: AtomicBool,
    /// Parsed X18 client capability (`{version: 1, components: [...]}`).
    client_intelligent_ui: Mutex<Option<zycode_protocol::IntelligentUiClientCap>>,
    /// Whether the connected client is an interactive user client (not chat gateway).
    /// Used by X18 independently of Plan mode.
    client_interactive: AtomicBool,
    /// The side chats in flight, by session and `btwId` (X10).
    btw_runs: Mutex<HashMap<(String, String), CancellationToken>>,
    /// One change of a session's mode at a time (`_mode_lock`).
    mode_lock: tokio::sync::Mutex<()>,
    /// `pi/session/context`: the tokenizer files of the models (downloaded on first use) and
    /// the counts that the provider gave.
    tokenizers: TokenizerStore,
    provider_counts: Arc<Mutex<ProviderCache>>,
    /// The tools that the program which embeds the agent adds to every session
    /// ([`Agent::with_tools`]), after the built-in ones.
    extra_tools: Vec<ToolRef>,
}

/// A `pi/session/btw` request that passed its checks and holds its slot.
pub struct BtwRun {
    state: Arc<SessionState>,
    btw_id: String,
    text: String,
    images: Vec<ContentBlock>,
    history: Vec<BtwHistoryTurn>,
    token: CancellationToken,
}

/// What a client may select with the standard items (`SELECTABLE_MODES`).
const SELECTABLE_MODES: [PermissionMode; 2] = [PermissionMode::Ask, PermissionMode::Auto];

/// The mode that a client may select with `value`, or `None` (`selectable_mode`).
fn selectable_mode(value: &str) -> Option<PermissionMode> {
    SELECTABLE_MODES
        .into_iter()
        .find(|mode| mode.as_str() == value)
}

/// Whether a notification is the pager's change of the mode (`mode_from_notification`): the
/// last part of the method is `yolo_mode_changed` or `permission_mode_changed`.
fn is_mode_notification(method: &str) -> bool {
    let suffix = method
        .rsplit('/')
        .next()
        .unwrap_or("")
        .trim()
        .to_lowercase();
    matches!(
        suffix.as_str(),
        "yolo_mode_changed" | "permission_mode_changed"
    )
}

/// `clientInfo.name` of the chat gateway (`packages/pi-chat-gateway`).
const CHAT_GATEWAY_CLIENT: &str = "zycode-chat";

/// The mode of a session on the wire: `plan` while Plan mode is on, else the permission mode.
fn wire_mode(state: &SessionState) -> &'static str {
    if state.plan.on() {
        crate::plan::MODE_ID
    } else {
        state.mode().as_str()
    }
}

/// The modes a session lists: the ones a client can choose, and the current mode when it is
/// another one, so that a client can show it (Python's `_listed`). `plan`: Plan mode is one of
/// them. While Plan mode is on, `current` is the mode under it.
fn listed_modes(
    current: PermissionMode,
    plan: bool,
) -> Vec<(&'static str, &'static str, &'static str)> {
    let describe = |mode: PermissionMode| match mode {
        PermissionMode::Ask => (
            "ask",
            "Ask",
            "Ask before every action that is not read-only.",
        ),
        PermissionMode::Auto => ("auto", "Auto", "Run safe actions. Ask about the rest."),
        PermissionMode::AlwaysApprove => (
            "always-approve",
            "Always approve",
            "Run every action with no question. Set in agent.toml.",
        ),
    };
    let mut modes: Vec<_> = SELECTABLE_MODES.into_iter().map(describe).collect();
    if plan {
        modes.push((
            crate::plan::MODE_ID,
            crate::plan::MODE_NAME,
            crate::plan::MODE_DESCRIPTION,
        ));
    }
    if !SELECTABLE_MODES.contains(&current) {
        modes.push(describe(current));
    }
    modes
}

fn modes_json(state: &SessionState, plan: bool) -> Value {
    let available: Vec<Value> = listed_modes(state.mode(), plan)
        .into_iter()
        .map(|(id, name, description)| json!({"id": id, "name": name, "description": description}))
        .collect();
    json!({
        "currentModeId": wire_mode(state),
        "availableModes": available,
    })
}

/// A UUID in the form this agent gives out (lower case, hyphens).
fn is_canonical_uuid(id: &str) -> bool {
    uuid::Uuid::parse_str(id).is_ok_and(|u| u.hyphenated().to_string() == id)
}

fn str_param<'a>(params: &'a Value, key: &str) -> Option<&'a str> {
    params.get(key).and_then(Value::as_str)
}

pub(crate) fn require_session_id(params: &Value) -> Result<String, RpcError> {
    str_param(params, "sessionId")
        .map(str::to_string)
        .ok_or_else(|| RpcError::invalid_params(json!({"reason": "sessionId is required"})))
}

/// `_create_user_message`: the text, then the images.
fn user_message(text: String, images: Vec<ContentBlock>) -> UserMessage {
    let mut content = vec![ContentBlock::text(text)];
    content.extend(images);
    UserMessage {
        content: UserContent::Blocks(content),
        timestamp: zycode_core::messages::now_ms(),
        steered: None,
        steer_id: None,
    }
}

/// `_prompt_to_text_images`: the text blocks joined with nothing between, and the images.
fn typed_text_images(blocks: &[acp::ContentBlock]) -> (String, Vec<ContentBlock>) {
    let mut text = String::new();
    let mut images = Vec::new();
    for block in blocks {
        match block {
            acp::ContentBlock::Text(t) => text.push_str(&t.text),
            acp::ContentBlock::Image(i) => images.push(ContentBlock::Image {
                data: i.data.clone(),
                mime_type: i.mime_type.clone(),
            }),
            _ => {}
        }
    }
    (text, images)
}

/// The command of a prompt and its arguments (`_try_slash_dispatch`: the text after `/`,
/// `split(None, 1)`). `None`: the prompt does not start with `/`, or names nothing.
fn slash_command(text: &str) -> Option<(&str, &str)> {
    let rest = zycode_safety::pytext::strip(text).strip_prefix('/')?;
    let rest = rest.trim_start_matches(zycode_safety::pytext::is_space);
    let end = rest
        .find(zycode_safety::pytext::is_space)
        .unwrap_or(rest.len());
    let (name, args) = rest.split_at(end);
    if name.is_empty() {
        return None;
    }
    Some((
        name,
        args.trim_start_matches(zycode_safety::pytext::is_space),
    ))
}

/// `/compact`: the command that compacts the context now (`_advertise_commands`).
const COMPACT_COMMAND: &str = "compact";
const COMPACT_COMMAND_DESCRIPTION: &str =
    "Summarize older conversation turns to free context space";

/// `/compact [instructions]` as a prompt (`_LITERAL_COMPACT_RE`:
/// `^\s*/compact(?:\s+(?P<instructions>.*))?$`, any case): `Some` with the instructions
/// (stripped; `None` when there are none), `None` when the prompt is not this command.
fn literal_compact(text: &str) -> Option<Option<String>> {
    literal_command(text, COMPACT_COMMAND)
}

/// `/<command> [text]` as a prompt, any case: `Some` with the text (stripped; `None` when there
/// is none), `None` when the prompt is not this command.
fn literal_command(text: &str, command: &str) -> Option<Option<String>> {
    let rest = text.trim_start_matches(zycode_safety::pytext::is_space);
    // The command is ASCII, and no other character matches one of its letters in any case.
    let name = rest.get(..command.len() + 1)?;
    if !name.eq_ignore_ascii_case(&format!("/{command}")) {
        return None;
    }
    let after = &rest[name.len()..];
    if after.is_empty() {
        return Some(None);
    }
    if !after.starts_with(zycode_safety::pytext::is_space) {
        return None;
    }
    let instructions = zycode_safety::pytext::strip(after);
    Some((!instructions.is_empty()).then(|| instructions.to_string()))
}

/// The replay updates of a session's messages, as `session/load` sends them.
fn replay_updates(messages: &[zycode_harness::ContextMessage]) -> Vec<Value> {
    messages
        .iter()
        .filter_map(|message| match message {
            zycode_harness::ContextMessage::Core(m) => Some(project_replay(m)),
            _ => None,
        })
        .flatten()
        .collect()
}

/// The JSON of a typed answer.
fn to_wire<T: serde::Serialize>(value: &T) -> Value {
    serde_json::to_value(value).unwrap_or(Value::Null)
}

/// A typed answer of JSON that pi-rust builds; it fails the request when the type cannot read
/// it (a test covers each answer of the service).
fn from_wire<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, RpcError> {
    serde_json::from_value(value)
        .map_err(|e| RpcError::internal(format!("an answer has no ACP type: {e}")))
}

/// A string parameter by its ACP name or its snake_case name, trimmed; `None` when blank.
fn trimmed_param(params: &Value, name: &str, snake: &str) -> Option<String> {
    params
        .get(name)
        .or_else(|| params.get(snake))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// The steers in the queue of a session, as `pi/queue_update` lists them.
fn queued_steers(state: &SessionState) -> Vec<QueuedSteer> {
    state
        .steers
        .lock_ignore_poison()
        .queue
        .iter()
        .map(|steer| {
            let text = steer.message.content.joined_text();
            let flat = text.trim().replace('\n', " ");
            let preview = match flat.char_indices().nth(120) {
                Some((at, _)) => format!("{}...", &flat[..at]),
                None => flat,
            };
            QueuedSteer {
                steer_id: steer.id.clone(),
                preview,
            }
        })
        .collect()
}

impl Agent {
    /// The agent of the ACP program: its client is the other end of `conn`.
    pub fn new(
        conn: Arc<Connection>,
        home: PathBuf,
        stream_fn: Arc<dyn StreamFn>,
        mock: bool,
    ) -> Self {
        Self::with_client(Arc::new(AcpClient::new(conn)), home, stream_fn, mock)
    }

    /// The agent of a client in this process.
    pub fn with_client(
        client: Arc<dyn SessionClient>,
        home: PathBuf,
        stream_fn: Arc<dyn StreamFn>,
        mock: bool,
    ) -> Self {
        let config = load_config(&home);
        let tokenizers = TokenizerStore::new(home.join("cache").join("tokenizers"));
        let sessions_dir = home.join("sessions");
        let _ = std::fs::create_dir_all(&sessions_dir);
        Self {
            events: Arc::new(Emitter::new(client)),
            config: Mutex::new(config),
            repo: SessionRepo::new(sessions_dir),
            sessions: Mutex::new(HashMap::new()),
            reserved: Mutex::new(HashSet::new()),
            setups: Mutex::new(Vec::new()),
            project_locks: Mutex::new(HashMap::new()),
            noticed: Mutex::new(HashSet::new()),
            stream_fn,
            mock,
            client_btw: AtomicBool::new(false),
            client_elicitation: AtomicBool::new(false),
            client_plan: AtomicBool::new(true),
            client_mcp_apps: AtomicBool::new(false),
            client_intelligent_ui: Mutex::new(None),
            client_interactive: AtomicBool::new(true),
            btw_runs: Mutex::new(HashMap::new()),
            mode_lock: tokio::sync::Mutex::new(()),
            tokenizers,
            provider_counts: Arc::new(Mutex::new(ProviderCache::default())),
            extra_tools: Vec::new(),
        }
    }

    /// Add tools to every session of this agent, after the built-in tools and those of
    /// `pi-goal-x` and `pi-web-access`, before those of the MCP servers. For a program that
    /// embeds the agent; the tests use it for a tool that panics.
    pub fn with_tools(mut self, tools: Vec<ToolRef>) -> Self {
        self.extra_tools = tools;
        self
    }

    fn config(&self) -> AgentConfig {
        self.config.lock_ignore_poison().clone()
    }

    /// `Ok` when the session is open; its error is the one of an unknown session.
    pub fn session_exists(&self, id: &str) -> Result<(), RpcError> {
        self.session(id).map(|_| ())
    }

    fn session(&self, id: &str) -> Result<Arc<SessionState>, RpcError> {
        self.sessions
            .lock_ignore_poison()
            .get(id)
            .cloned()
            .ok_or_else(|| {
                RpcError::invalid_params(json!({"sessionId": id, "reason": "unknown session"}))
            })
    }

    /// Cancel every running prompt (the client went away).
    /// `harness.close()` of a session that ends: the cleanup of `pi-mcp` ends its servers (a
    /// stdio server is a child process), and the lines they still send are dropped.
    async fn end_mcp(state: &SessionState) {
        state.notices.close();
        state.mcp_apps.close_all();
        state.mcp.close().await;
    }

    /// End the MCP servers of every open session (the client went away). A server that does
    /// not end in time is left to its process group's end with this process.
    pub async fn close_all_mcp(&self) {
        let states: Vec<Arc<SessionState>> = self
            .sessions
            .lock_ignore_poison()
            .values()
            .cloned()
            .collect();
        futures::future::join_all(states.iter().map(|s| Self::end_mcp(s))).await;
    }

    pub fn cancel_all(&self) {
        for state in self.sessions.lock_ignore_poison().values() {
            if let Some(token) = state.run.lock_ignore_poison().as_ref() {
                token.cancel();
            }
        }
        for token in self.btw_runs.lock_ignore_poison().values() {
            token.cancel();
        }
    }

    pub async fn handle_request(self: &Arc<Self>, method: &str, params: Value) -> RpcResult {
        match method {
            "initialize" => {
                // What the lock file of a session that this process writes says about it, for
                // the error that another process gets (X11): `name version` of the client.
                let info = params.get("clientInfo");
                let label: Vec<&str> = ["name", "version"]
                    .iter()
                    .filter_map(|k| info.and_then(|i| i.get(*k)).and_then(Value::as_str))
                    .filter(|s| !s.is_empty())
                    .collect();
                zycode_harness::file_lock::set_client(Some(&label.join(" ")));
                // `_client_supports_btw`: the client routes `/btw` (X10).
                let btw = params
                    .pointer("/clientCapabilities/_meta/pi~1capabilities/btw")
                    .and_then(Value::as_bool)
                    == Some(true);
                self.client_btw.store(btw, Ordering::SeqCst);
                let mcp_apps = params
                    .pointer("/clientCapabilities/_meta/pi~1capabilities")
                    .and_then(|c| c.get(zycode_protocol::ACP_MCP_APPS_CAPABILITY))
                    .and_then(Value::as_bool)
                    == Some(true);
                self.client_mcp_apps.store(mcp_apps, Ordering::SeqCst);
                let intelligent_ui = zycode_protocol::parse_intelligent_ui_client_cap(
                    params.pointer("/clientCapabilities/_meta"),
                );
                *self.client_intelligent_ui.lock_ignore_poison() = intelligent_ui;
                let elicitation = params
                    .pointer("/clientCapabilities/elicitation/form")
                    .is_some_and(Value::is_object);
                self.client_elicitation.store(elicitation, Ordering::SeqCst);
                let gateway = info.and_then(|i| i.get("name")).and_then(Value::as_str)
                    == Some(CHAT_GATEWAY_CLIENT);
                self.client_plan.store(!gateway, Ordering::SeqCst);
                self.client_interactive.store(!gateway, Ordering::SeqCst);
                Ok(self.initialize())
            }
            "authenticate" => Ok(json!({})),
            "session/new" => {
                let request = crate::service::new_session_request(&params)?;
                let response = self.service().new_session(request).await?;
                Ok(to_wire(&response))
            }
            "session/load" => {
                let request = crate::service::load_session_request(&params)?;
                let response = self.service().load_session(request).await?;
                Ok(to_wire(&response))
            }
            "session/resume" => {
                let request = crate::service::resume_session_request(&params)?;
                let response = self.service().resume_session(request).await?;
                Ok(to_wire(&response))
            }
            "session/close" => {
                let request = crate::service::close_session_request(&params)?;
                let response = self.service().close_session(request).await?;
                Ok(to_wire(&response))
            }
            "session/list" => {
                let request = crate::service::list_sessions_request(&params);
                let response = self.service().list_sessions(request).await?;
                Ok(to_wire(&response))
            }
            "session/prompt" => {
                let request = crate::service::prompt_request(&params)?;
                let response = self.service().prompt(request).await?;
                Ok(to_wire(&response))
            }
            "session/set_config_option" => {
                let request = crate::service::set_config_option_request(&params)?;
                let response = self.service().set_config_option(request).await?;
                Ok(to_wire(&response))
            }
            "session/set_mode" => {
                let request = crate::service::set_mode_request(&params, |id| self.session(id))?;
                let response = self.service().set_mode(request).await?;
                Ok(to_wire(&response))
            }
            // Register item X1 (an extension method: `_` on the wire).
            "_pi/session/delete" => {
                let request = crate::service::delete_session_request(&params)?;
                Ok(self.service().delete_session(request).await?.to_json())
            }
            // Register items X9 and X10.
            "_pi/session/steer" => {
                let request = crate::service::steer_request(&params)?;
                Ok(self.service().steer(request).await?.to_json())
            }
            "_pi/session/btw" => {
                let request = crate::service::btw_request(&params, |id| self.session(id))?;
                Ok(self.service().btw(request).await?.to_json())
            }
            "_pi/session/btw_cancel" => {
                let request = crate::service::btw_cancel_request(&params)?;
                Ok(self.service().btw_cancel(request).await?.to_json())
            }
            // Register item X13.
            "_pi/session/context" => self.context_breakdown(&params).await,
            // Register item X17.
            "_pi/session/mcp_app_open" => self.open_mcp_app(&params).await,
            "_pi/session/mcp_app_close" => self.close_mcp_app(&params),
            other => Err(RpcError::method_not_found(other)),
        }
    }

    /// The typed session service of this agent, for the ACP program.
    pub fn service(self: &Arc<Self>) -> PiSessionService {
        PiSessionService::acp(self.clone())
    }

    /// Cancel the running prompt of a session and empty its steer queue (`session/cancel`).
    /// The queue first, as in Python (where the cancelled task stops only at its next wait): the
    /// emptied queue goes out before the updates of the turn that stops.
    pub fn cancel_session(&self, id: &str) {
        if let Ok(state) = self.session(id) {
            self.abort_steers(&state);
            if let Some(token) = state.run.lock_ignore_poison().as_ref() {
                token.cancel();
            }
        }
    }

    pub async fn handle_notification(self: &Arc<Self>, method: &str, params: Value) {
        match method {
            "session/cancel" => {
                if let Some(id) = str_param(&params, "sessionId") {
                    let cancel = acp::CancelNotification::new(id.to_string());
                    self.service().cancel(cancel).await;
                }
            }
            // `pi/yolo_mode_changed` (the pager's mode setting): the mode of every open session,
            // and the start mode of the sessions that open later. It has no session id.
            m if is_mode_notification(m) => {
                let raw = params
                    .get("permission_mode")
                    .filter(|v| !v.is_null())
                    .or_else(|| params.get("permissionMode"))
                    .and_then(Value::as_str);
                if let Some(raw) = raw {
                    self.service()
                        .set_default_mode(acp::SessionModeId::new(raw))
                        .await;
                }
            }
            _ => {}
        }
    }

    fn initialize(&self) -> Value {
        let mut pi_caps = serde_json::Map::new();
        pi_caps.insert("steer".into(), json!(true));
        pi_caps.insert("btw".into(), json!(true));
        pi_caps.insert("singleWriter".into(), json!(true));
        pi_caps.insert("toolName".into(), json!(true));
        pi_caps.insert("contextBreakdown".into(), json!(true));
        pi_caps.insert("progress".into(), json!(true));
        pi_caps.insert("blocks".into(), json!(zycode_protocol::BLOCK_KINDS));
        pi_caps.insert("subagentStream".into(), json!(true));
        pi_caps.insert("mcpApps".into(), json!(self.shows_mcp_apps()));
        if self.config().intelligent_ui {
            pi_caps.insert(
                zycode_protocol::ACP_INTELLIGENT_UI_CAPABILITY.into(),
                zycode_protocol::intelligent_ui_agent_cap(),
            );
        }
        json!({
            "protocolVersion": 1,
            "agentCapabilities": {
                "loadSession": true,
                "promptCapabilities": {"image": true, "audio": false, "embeddedContext": false},
                "mcpCapabilities": {"http": true, "sse": true},
                "sessionCapabilities": {"list": {}, "resume": {}, "close": {}},
            },
            "authMethods": [],
            "agentInfo": {
                "name": AGENT_NAME,
                "title": "pi-rust ACP agent",
                "version": env!("CARGO_PKG_VERSION"),
            },
            // One writer per chat (X11): `session_in_use`, and `pi/synced` replays.
            // X12: tool calls name their tool in `_meta["pi/toolName"]`.
            // X9 steer and X10 `/btw`. X13: `pi/session/context`, the parts of the context.
            // X14: `task` and `swarm` updates carry their card in `_meta["pi/progress"]`.
            // X15: result blocks in `_meta["pi/blocks"]`, of the kinds listed.
            // X16: live sub-agent stream (`_meta["pi/subagentEvents"]`) and origin (`_meta["pi/origin"]`).
            // X17: the pages of MCP tools (`_meta["pi/mcpApp"]`, `pi/session/mcp_app_open`).
            // X18: model-authored `iui` interactive views (`{version: 1}`, only when enabled).
            "_meta": {
                "pi/capabilities": Value::Object(pi_caps),
            },
        })
    }

    fn config_options(&self, state: &SessionState) -> Value {
        let config = self.config();
        let model_options: Vec<Value> = config
            .models
            .iter()
            .map(|m| json!({"value": m.id, "name": m.display_name()}))
            .collect();
        let mut options = vec![
            json!({
                "currentValue": state.model_id(),
                "options": model_options,
                "id": "model", "name": "Model", "category": "model", "type": "select",
            }),
            json!({
                "currentValue": wire_mode(state),
                "options": listed_modes(state.mode(), self.offers_plan(state))
                    .into_iter()
                    .map(|(value, name, description)| json!({"value": value, "name": name, "description": description}))
                    .collect::<Vec<_>>(),
                "id": "mode", "name": "Mode", "description": "Which tool calls run with no question.",
                "category": "mode", "type": "select",
            }),
        ];
        let reasoning_off = config
            .choice(&state.model_id())
            .is_some_and(|c| c.reasoning == Some(false));
        if !reasoning_off {
            let levels: Vec<Value> = ThinkingLevel::ALL_DESC
                .iter()
                .map(|l| json!({"value": l.as_str(), "name": l.as_str()}))
                .collect();
            options.push(json!({
                "currentValue": state.thinking().as_str(),
                "options": levels,
                "id": "thinking_level", "name": "Thinking", "category": "thought_level", "type": "select",
            }));
        }
        Value::Array(options)
    }

    fn session_response(&self, state: &SessionState, with_id: bool) -> Value {
        let config = self.config();
        let model_id = state.model_id();
        let choice = config
            .choice(&model_id)
            .cloned()
            .unwrap_or_else(|| config.default_choice().clone());
        let mut response = Map::new();
        if with_id {
            response.insert("sessionId".into(), state.id.clone().into());
        }
        response.insert("modes".into(), modes_json(state, self.offers_plan(state)));
        response.insert("configOptions".into(), self.config_options(state));
        response.insert(
            "_meta".into(),
            json!({
                "pi/cwd": state.cwd.display().to_string(),
                "pi/currentModelId": choice.id,
                "pi/currentModelDisplayName": choice.display_name(),
                "pi/provider": choice.provider,
            }),
        );
        Value::Object(response)
    }

    /// The start mode (`_start_mode`): what the client asked for in `_meta` (the pager's two
    /// flags; `yoloMode` wins), else the mode the session had when it was bound before, else
    /// `permission` of the config (which the pager's notification may have changed since). The
    /// second value says that the mode came from the config.
    fn start_mode(
        &self,
        meta: Option<&Map<String, Value>>,
        previous: Option<PermissionMode>,
    ) -> (PermissionMode, bool) {
        let flag = |key: &str| meta.and_then(|m| m.get(key)).and_then(Value::as_bool) == Some(true);
        if flag("yoloMode") {
            return (PermissionMode::AlwaysApprove, false);
        }
        if flag("autoMode") {
            return (PermissionMode::Auto, false);
        }
        if let Some(previous) = previous {
            return (previous, false);
        }
        let mode = self.config().permission;
        (mode, mode == PermissionMode::Auto)
    }

    /// Auto for a new binding of a session: the breaker of its model step tells the user.
    fn new_auto(&self, session_id: &str) -> AutoSession {
        let events = self.events.clone();
        let id = session_id.to_string();
        AutoSession::new(Some(Box::new(move |text: String| {
            events.emit(session_update(
                &id,
                crate::projection::chunk("agent_message_chunk", &text, None),
            ));
        })))
    }

    /// What a decision of Auto reads of the session now. The project folder is resolved, as
    /// the harness's `env.cwd` is.
    fn auto_inputs(&self, state: &SessionState) -> AutoInputs {
        AutoInputs {
            config: self.config(),
            cwd: realpath(&state.cwd).to_string_lossy().into_owned(),
            trusted: state.trust.trusted(),
        }
    }

    async fn register(
        &self,
        file: Session,
        cwd: PathBuf,
        (meta, mcp_servers): (
            Option<&Map<String, Value>>,
            Vec<zycode_mcp::ClientMcpServer>,
        ),
        (trust, skills): (ProjectTrustDecision, Vec<Skill>),
    ) -> Arc<SessionState> {
        let config = self.config();
        let context = file.build_context();
        // A saved model and level come back if they are still offered.
        let model_id = context
            .model
            .as_ref()
            .filter(|m| config.choice(&m.model_id).is_some())
            .map(|m| m.model_id.clone())
            .unwrap_or_else(|| config.default_choice().id.clone());
        let saved_level = file
            .entries()
            .iter()
            .rev()
            .find(|e| e.get("type").and_then(Value::as_str) == Some("thinking_level_change"))
            .and_then(|e| e.get("thinkingLevel").and_then(Value::as_str))
            .and_then(ThinkingLevel::parse);
        let id = file.metadata().id;
        // The count of the saved history (`_report_stored_context_use`): only for a model
        // with a window, and only a number that is still true.
        let context_used = config
            .choice(&model_id)
            .and_then(|c| c.context_window)
            .and_then(|_| stored_context_tokens(&file.branch()));
        let trust = SessionTrust::new(&trust);
        // Auto is made for every binding, with the user's messages of the session (the model
        // step reads them); it is ready before the session answers when it starts in Auto.
        let previous = self
            .sessions
            .lock_ignore_poison()
            .get(&id)
            .map(|s| s.mode());
        let (mode, from_config) = self.start_mode(meta, previous);
        let auto = Arc::new(self.new_auto(&id));
        auto.load_history(&file.branch());
        auto.set_from_config(from_config);
        if mode == PermissionMode::Auto {
            let inputs = AutoInputs {
                config: config.clone(),
                cwd: realpath(&cwd).to_string_lossy().into_owned(),
                trusted: trust.trusted(),
            };
            auto.enter(&inputs).await;
        }
        // The MCP servers of the client (`set_client_mcp_servers`, then `pi-mcp`), and after
        // them those of `[pdd_kit]` (`pdd-kit mcp`, pldb) that the client did not pass.
        let notices = Arc::new(NoticeGate::new(self.events.clone(), &id));
        let mut mcp_servers = mcp_servers;
        let pdd_servers = crate::pdd_kit::mcp_servers(&config.pdd_kit, &mcp_servers);
        mcp_servers.extend(pdd_servers);
        let ast_grep = config.pdd_kit.enabled && crate::pdd_kit::serves_ast_grep(&mcp_servers);
        let mcp = {
            let notices = notices.clone();
            Arc::new(zycode_mcp::Manager::new(
                mcp_servers,
                Some(cwd.clone()),
                config.home.clone(),
                zycode_mcp::Settings {
                    apps: self.shows_mcp_apps(),
                    ..zycode_mcp::Settings::from_env()
                },
                Arc::new(move |text| notices.notify(text)),
            ))
        };
        // `session_start` of `pi-goal-x`: the last saved goal, if it is still active.
        let goal = Arc::new(crate::goal::Goal::restored(file.entries()));
        let plan = crate::plan::Plan::restored(file.entries());
        let codemode = crate::codemode::Mode::restored(file.entries());
        // The PDD Kit bridge: `pdd-kit tool env` in the session's folder, for this session's
        // commands only. A failure leaves a line for the user and no bridge.
        let pdd = if config.pdd_kit.enabled {
            match crate::pdd_kit::load(&config.pdd_kit, &cwd).await {
                Ok(loaded) => Some(PddBridge {
                    env: Arc::new(std::sync::RwLock::new(loaded.env)),
                    status: Mutex::new(loaded.status),
                    ast_grep,
                }),
                Err(why) => {
                    notices.notify(why);
                    None
                }
            }
        } else {
            None
        };
        let state = Arc::new(SessionState {
            id: id.clone(),
            cwd,
            inner: tokio::sync::Mutex::new(SessionInner {
                messages: convert_to_llm(&context.messages),
                write_error: None,
                file,
            }),
            run: Mutex::new(None),
            running: Arc::new(tokio::sync::Mutex::new(())),
            mode: Mutex::new(mode),
            model_id: Mutex::new(model_id),
            thinking: Mutex::new(saved_level.unwrap_or(config.thinking_level)),
            asking: tokio::sync::Mutex::new(()),
            trust,
            system_prompt: tokio::sync::Mutex::new(None),
            skills: Mutex::new(Arc::new(skills)),
            context_used: Mutex::new(context_used),
            commands_advertised: AtomicBool::new(false),
            swarm_mode: AtomicBool::new(false),
            codemode: Mutex::new(codemode),
            plan,
            no_plan: meta
                .and_then(|m| m.get("planMode"))
                .and_then(Value::as_bool)
                == Some(false),
            no_iui: meta
                .and_then(|m| m.get(zycode_protocol::ACP_INTELLIGENT_UI_CAPABILITY))
                .and_then(Value::as_bool)
                == Some(false),
            declined_notes: Arc::default(),
            steers: Mutex::new(SteerState::default()),
            auto,
            mcp,
            mcp_apps: Default::default(),
            notices,
            goal,
            web_search: zycode_web::search::configured(),
            agents: Mutex::new(None),
            pdd,
        });
        let old = self.sessions.lock_ignore_poison().insert(id, state.clone());
        if let Some(old) = old {
            // Binding again: a question still open is for the old one.
            old.trust.end();
            if let Some(token) = old.run.lock_ignore_poison().as_ref() {
                token.cancel();
            }
            // `_end_replaced_harness`: what the old binding started (an MCP server is a child
            // process) would run on.
            old.notices.close();
            old.mcp_apps.close_all();
            old.mcp.close().await;
        }
        // Extensions are code: with a question about the project they start with the answer
        // (`settle_project_trust`), else now (`load_extensions` at the end of `_bind_session`).
        if state.trust.settled.is_cancelled() {
            state.mcp.start();
        }
        state
    }

    /// Decide about a project on a blocking thread: that reads and hashes files, which on
    /// the async threads would stall every other session and the client's traffic.
    async fn decide_trust(&self, cwd: &Path) -> ProjectTrustDecision {
        let config = self.config();
        let cwd = cwd.to_path_buf();
        zycode_core::panic_scope::spawn_blocking(move || decide_project_trust(&config, &cwd))
            .await
            .unwrap_or_else(|error| {
                tracing::error!(%error, "deciding about the project failed");
                ProjectTrustDecision {
                    reason: TrustReason::Unpinnable,
                    resources: Vec::new(),
                    fingerprint: None,
                }
            })
    }

    /// What a session needs from its project when it opens: the decision about trust, and the
    /// skills that it allows (both read files: on a blocking thread).
    async fn open_project(&self, cwd: &Path) -> (ProjectTrustDecision, Vec<Skill>) {
        let decision = self.decide_trust(cwd).await;
        let skills = self.session_skills(cwd, decision.trusted()).await;
        (decision, skills)
    }

    /// `load_session_resources(...).skills`, on a blocking thread.
    async fn session_skills(&self, cwd: &Path, trusted: bool) -> Vec<Skill> {
        let config = self.config();
        let cwd = cwd.to_path_buf();
        zycode_core::panic_scope::spawn_blocking(move || {
            load_session_skills(&cwd, &config, trusted)
        })
        .await
        .unwrap_or_else(|error| {
            tracing::error!(%error, "loading the skills failed");
            Vec::new()
        })
    }

    fn id_taken(&self, id: &str) -> bool {
        self.sessions.lock_ignore_poison().contains_key(id)
            || self.reserved.lock_ignore_poison().contains(id)
            || self.repo.has_session(id)
    }

    /// Make a session (`session/new`). Of `meta`, `sessionId` (a UUID the client chose),
    /// `yoloMode`, `autoMode`, `planMode` and `intelligentUi` are read.
    pub async fn create_session(
        &self,
        cwd: String,
        meta: Option<&Map<String, Value>>,
        mcp_servers: Vec<zycode_mcp::ClientMcpServer>,
    ) -> Result<acp::NewSessionResponse, RpcError> {
        let chosen = meta.and_then(|m| m.get("sessionId"));
        let id = match chosen {
            None | Some(Value::Null) => uuid::Uuid::now_v7().to_string(),
            Some(raw) => {
                let text = raw.as_str().unwrap_or_default();
                let Ok(parsed) = uuid::Uuid::parse_str(text) else {
                    return Err(RpcError::invalid_params(
                        json!({"sessionId": raw, "reason": "must be a UUID"}),
                    ));
                };
                let id = parsed.hyphenated().to_string();
                if self.id_taken(&id) {
                    return Err(RpcError::invalid_params(
                        json!({"sessionId": id, "reason": "a session with this id already exists"}),
                    ));
                }
                id
            }
        };
        let opened = self.open_project(Path::new(&cwd)).await;
        let file = self
            .repo
            .create(&id, &cwd, true)
            .map_err(|e| RpcError::internal(e.to_string()))?;
        self.reserved.lock_ignore_poison().insert(id.clone());
        let state = self
            .register(file, PathBuf::from(&cwd), (meta, mcp_servers), opened)
            .await;
        self.queue_setup(&state);
        from_wire(self.session_response(&state, true))
    }

    /// Cancel the session's running turn and wait until it wrote its last entry, so that no
    /// second `Session` of the same file is opened while the first one still writes.
    async fn stop_run(&self, state: &SessionState) -> Result<(), RpcError> {
        if let Some(token) = state.run.lock_ignore_poison().as_ref() {
            token.cancel();
        }
        match tokio::time::timeout(STOP_WAIT, state.running.lock()).await {
            Ok(_ended) => Ok(()),
            Err(_) => Err(RpcError::internal(format!(
                "the running turn of session {} did not stop within {} seconds",
                state.id,
                STOP_WAIT.as_secs()
            ))),
        }
    }

    /// `session/load` (`replay`) and `session/resume`: bind a saved session, or an empty one for
    /// a canonical UUID with no file. The answer is the JSON of the load response.
    pub async fn load_session(
        &self,
        id: &str,
        cwd: &str,
        meta: Option<&Map<String, Value>>,
        servers: Vec<zycode_mcp::ClientMcpServer>,
        replay: bool,
    ) -> RpcResult {
        let id = id.to_string();
        let open = self.sessions.lock_ignore_poison().get(&id).cloned();
        if let Some(open) = open {
            self.stop_run(&open).await?;
        }
        // A config fixed while the agent runs (an edit of `agent.toml`) counts from here.
        if self.config().default_choice().provider == MOCK_PROVIDER {
            let fresh = load_config(&self.config().home);
            *self.config.lock_ignore_poison() = fresh;
        }
        let state = match self.repo.find(&id) {
            Some(meta_file) => {
                let file = self
                    .repo
                    .open(&meta_file)
                    .map_err(|e| RpcError::internal(e.to_string()))?;
                let opened = self.open_project(Path::new(&meta_file.cwd)).await;
                // What was shown of the session before is in its file now.
                self.events.forget(&id);
                let state = self
                    .register(file, PathBuf::from(&meta_file.cwd), (meta, servers), opened)
                    .await;
                if replay {
                    let messages = {
                        let inner = state.inner.try_lock().expect("a new state is free");
                        inner.file.build_context().messages
                    };
                    for update in replay_updates(&messages) {
                        self.update(&id, update);
                    }
                }
                state
            }
            None => {
                // No file: a session in which nobody typed opens empty; any other id is unknown.
                if !is_canonical_uuid(&id) {
                    return Err(RpcError {
                        code: -32002,
                        message: "Resource not found".into(),
                        data: Some(json!({"uri": id})),
                    });
                }
                let existing = self.sessions.lock_ignore_poison().get(&id).cloned();
                match existing {
                    Some(state) => state,
                    None => {
                        let opened = self.open_project(Path::new(cwd)).await;
                        let file = self
                            .repo
                            .create(&id, cwd, true)
                            .map_err(|e| RpcError::internal(e.to_string()))?;
                        self.reserved.lock_ignore_poison().insert(id.clone());
                        self.events.forget(&id);
                        self.register(file, PathBuf::from(cwd), (meta, servers), opened)
                            .await
                    }
                }
            }
        };
        self.queue_setup(&state);
        Ok(self.session_response(&state, false))
    }

    /// `session/close`: end an open session. An unknown one is accepted.
    pub async fn close_session(&self, id: &str) -> Result<(), RpcError> {
        self.cancel_session_btw(id);
        let state = self.sessions.lock_ignore_poison().remove(id);
        self.reserved.lock_ignore_poison().remove(id);
        self.events.forget(id);
        if let Some(state) = state {
            state.trust.end();
            let stopped = self.stop_run(&state).await;
            Self::end_mcp(&state).await;
            stopped?;
        }
        Ok(())
    }

    /// `pi/session/delete` (register item X1): end the session as `session/close` does, forget
    /// it, and delete its file. Idempotent. A chat that another process writes is not deleted
    /// under it (X11).
    pub async fn delete_session(&self, id: &str) -> Result<(), RpcError> {
        let metadata = self.repo.find(id);
        let held = match &metadata {
            Some(meta) => Some(
                zycode_harness::file_lock::try_hold(&meta.path)
                    .map_err(|busy| session_in_use_error(busy.holder.as_ref()))?,
            ),
            None => None,
        };
        self.close_session(id).await?;
        if let Some(meta) = &metadata {
            let deleted = self.repo.delete(meta);
            drop(held);
            // The lock file is removed after the lock is let go (Windows keeps an open one).
            zycode_harness::file_lock::discard(&meta.path);
            deleted.map_err(|e| RpcError::internal(e.to_string()))?;
        }
        Ok(())
    }

    /// `session/list`: a page of the saved sessions, newest first. `cursor` is one that this
    /// agent issued.
    pub fn list_sessions(
        &self,
        cursor: Option<&str>,
        cwd: Option<&str>,
    ) -> Result<acp::ListSessionsResponse, RpcError> {
        let after = match cursor {
            None => None,
            Some(cursor) => Some(decode_cursor(cursor).ok_or_else(|| {
                RpcError::invalid_params(
                    json!({"cursor": cursor, "reason": "not a cursor this agent issued"}),
                )
            })?),
        };
        let page = self
            .repo
            .list_page(SESSION_LIST_PAGE_SIZE, after.as_deref(), cwd);
        let sessions = page
            .sessions
            .iter()
            .map(|m| {
                acp::SessionInfo::new(m.id.clone(), m.cwd.clone())
                    .title(zycode_harness::session_title(&m.path))
                    .updated_at(zycode_harness::updated_at(&m.path, &m.created_at))
            })
            .collect();
        Ok(acp::ListSessionsResponse::new(sessions)
            .next_cursor(page.next_after.as_deref().map(encode_cursor)))
    }

    /// The state of an open session now (`snapshot_session`). The file and the shown updates are
    /// read under the lock of the file, which a message that goes into the file holds too.
    pub async fn snapshot_session(&self, id: &str) -> Result<SessionSnapshot, RpcError> {
        let state = self.session(id)?;
        let (messages, (seq, live)) = {
            let inner = state.inner.lock().await;
            (inner.file.build_context().messages, self.events.live(id))
        };
        let mut history: Vec<acp::SessionUpdate> = replay_updates(&messages)
            .into_iter()
            .map(from_wire)
            .collect::<Result<_, _>>()?;
        // A tool call that the file has already: its creation is in the history.
        let known: HashSet<String> = history
            .iter()
            .filter_map(|u| match u {
                acp::SessionUpdate::ToolCall(call) => Some(call.tool_call_id.0.to_string()),
                _ => None,
            })
            .collect();
        history.extend(live.into_iter().filter(|u| match u {
            acp::SessionUpdate::ToolCall(call) => !known.contains(&*call.tool_call_id.0),
            _ => true,
        }));
        let response: acp::LoadSessionResponse = from_wire(self.session_response(&state, false))?;
        let commands = if state.commands_advertised.load(Ordering::SeqCst) {
            from_wire(Value::Array(self.commands(&state)))?
        } else {
            Vec::new()
        };
        Ok(SessionSnapshot {
            session_id: id.to_string().into(),
            seq,
            history,
            running: state.run.lock_ignore_poison().is_some(),
            modes: response.modes,
            config_options: response.config_options.unwrap_or_default(),
            commands,
            steer_queue: queued_steers(&state),
        })
    }

    /// `session/set_config_option`: `model`, `thinking_level` or `mode`.
    pub async fn set_config_option(
        &self,
        request: &acp::SetSessionConfigOptionRequest,
    ) -> Result<Vec<acp::SessionConfigOption>, RpcError> {
        let id = request.session_id.0.to_string();
        let state = self.session(&id)?;
        let config_id: &str = &request.config_id.0;
        // The value as the client sent it, for the answer to a refused value.
        let (value, text): (Value, &str) = match &request.value {
            acp::SessionConfigOptionValue::ValueId { value } => {
                (Value::String(value.0.to_string()), &value.0)
            }
            acp::SessionConfigOptionValue::Boolean { value } => (Value::Bool(*value), ""),
            _ => (Value::Null, ""),
        };
        match config_id {
            "model" => {
                let config = self.config();
                let Some(choice) = config.choice(text) else {
                    return Err(RpcError::invalid_params(
                        json!({"configId": config_id, "value": value, "reason": "unknown model"}),
                    ));
                };
                // Saved first: a refused or failed write changes nothing (Python raises too).
                let mut inner = state.inner.lock().await;
                let _held = hold_for_write(&inner.file).await?;
                inner
                    .file
                    .append_model_change(&choice.provider, &choice.id)
                    .map_err(|e| write_error(&id, &e))?;
                *state.model_id.lock_ignore_poison() = choice.id.clone();
                *state.system_prompt.lock().await = None;
                drop(inner);
                // The count stays true, but it is now a part of another window. When the new
                // model has no window, nothing is sent (the client keeps what it shows).
                self.send_context_use(&state);
            }
            "thinking_level" => {
                let Some(level) = ThinkingLevel::parse(text) else {
                    return Err(RpcError::invalid_params(
                        json!({"configId": config_id, "value": value, "reason": "unknown thinking level"}),
                    ));
                };
                let mut inner = state.inner.lock().await;
                let _held = hold_for_write(&inner.file).await?;
                inner
                    .file
                    .append_thinking_level_change(level.as_str())
                    .map_err(|e| write_error(&id, &e))?;
                *state.thinking.lock_ignore_poison() = level;
                *state.system_prompt.lock().await = None;
            }
            "mode" => {
                self.select_mode(&state, text, json!({"configId": config_id, "value": value}))
                    .await?
            }
            _ => {
                return Err(RpcError::invalid_params(
                    json!({"configId": config_id, "reason": "unknown config option"}),
                ));
            }
        }
        from_wire(self.config_options(&state))
    }

    /// Whether other people than the owner can write in the session: the chat gateway, or a
    /// session that a remote client opened in the daemon.
    fn is_chat(&self, state: &SessionState) -> bool {
        !self.client_plan.load(Ordering::SeqCst) || state.no_plan
    }

    /// The notes of a session (`_memory_of`), for a client that can show the question; not in a
    /// chat, and not while context files are off (no session would read a note).
    fn memory(self: &Arc<Self>, state: &Arc<SessionState>) -> Option<crate::memory::Memory> {
        if !self.offers_memory(state) {
            return None;
        }
        Some(crate::memory::Memory {
            files: crate::memory::MemoryFiles::of(&self.config().home, &state.cwd),
            host: Arc::new(SessionBridge {
                agent: self.clone(),
                state: state.clone(),
            }),
            declined: state.declined_notes.clone(),
            today: zycode_harness::time::local_day(),
        })
    }

    fn offers_memory(&self, state: &SessionState) -> bool {
        let config = self.config();
        config.memory.remember
            && !config.no_context_files
            && !self.is_chat(state)
            && self.client_elicitation.load(Ordering::SeqCst)
    }

    /// Whether the session has Plan mode: its mode, tools and command. A session that is in it
    /// keeps them with any client, or it could not leave it.
    fn offers_plan(&self, state: &SessionState) -> bool {
        (self.client_plan.load(Ordering::SeqCst) && !state.no_plan) || state.plan.on()
    }

    /// Turn Plan mode on or off (`_set_plan`); `true` when that changed it. The change is kept
    /// in the session file, the system prompt is built again (its Plan line comes or goes), and
    /// the client is told in both standard ways, whoever made the change.
    async fn set_plan(&self, state: &SessionState, on: bool) -> bool {
        if !state.plan.set(on) {
            return false;
        }
        self.keep_in_file(state, crate::plan::ENTRY_TYPE, crate::plan::entry_data(on))
            .await;
        *state.system_prompt.lock().await = None;
        self.send_current_mode(state);
        self.update(
            &state.id,
            json!({
                "sessionUpdate": "config_option_update",
                "configOptions": self.config_options(state),
            }),
        );
        true
    }

    /// Write a choice of the user into the session file, as a custom entry. A failure leaves the
    /// choice in this process only.
    async fn keep_in_file(&self, state: &SessionState, entry_type: &str, data: Value) {
        let mut inner = state.inner.lock().await;
        let mut fields = Map::new();
        fields.insert("customType".into(), entry_type.into());
        fields.insert("data".into(), data);
        let written = match hold_for_write(&inner.file).await {
            Ok(_held) => inner
                .file
                .append("custom", fields)
                .map(|_| ())
                .map_err(|e| write_error(&state.id, &e)),
            Err(e) => Err(e),
        };
        if let Err(error) = written {
            tracing::warn!(session = %state.id, entry_type, ?error, "a choice was not saved in the session file");
        }
    }

    /// Code mode of the session: the choice of the user (`/codemode`), else `[codemode]`.
    fn codemode(&self, state: &SessionState) -> crate::codemode::Mode {
        let chosen = *state.codemode.lock_ignore_poison();
        chosen.unwrap_or_else(|| self.config().codemode.mode)
    }

    /// `/codemode on`, `only` and `off`. The kept system prompt goes, as the tools change.
    async fn set_codemode(&self, state: &SessionState, mode: crate::codemode::Mode) {
        if self.codemode(state) == mode {
            return;
        }
        *state.codemode.lock_ignore_poison() = Some(mode);
        self.keep_in_file(state, crate::codemode::ENTRY_TYPE, mode.entry_data())
            .await;
        *state.system_prompt.lock().await = None;
    }

    fn send_current_mode(&self, state: &SessionState) {
        self.update(
            &state.id,
            json!({"sessionUpdate": "current_mode_update", "currentModeId": wire_mode(state)}),
        );
    }

    /// The user left Plan mode without a plan: the model may not enter it again in this turn.
    async fn leave_plan(&self, state: &SessionState) -> bool {
        if state.plan.on() {
            state.plan.user_left();
        }
        self.set_plan(state, false).await
    }

    /// A client chose a mode with a standard item (`_select_mode`). `plan` turns Plan mode on;
    /// any other mode, and `default` (keep the mode under it), turns it off. Only `ask` and
    /// `auto` can be chosen: `always-approve` comes from `agent.toml` or the pager's own notification
    /// (decision D6 of the Auto design). The mode the session is in already is accepted too,
    /// so that a client that sends the current value back is not refused.
    async fn select_mode(
        &self,
        state: &SessionState,
        value: &str,
        detail: Value,
    ) -> Result<(), RpcError> {
        if value == crate::plan::MODE_ID && self.offers_plan(state) {
            self.set_plan(state, true).await;
            return Ok(());
        }
        if value == crate::plan::LEAVE_MODE_ID && self.offers_plan(state) {
            self.leave_plan(state).await;
            return Ok(());
        }
        let Some(mode) = selectable_mode(value) else {
            if value == state.mode().as_str() {
                self.leave_plan(state).await;
                return Ok(());
            }
            let mut data = detail;
            data["reason"] = "unknown mode".into();
            return Err(RpcError::invalid_params(data));
        };
        // The new mode first: nothing is decided by the old one after Plan mode is off.
        self.switch_mode(state, mode).await;
        self.leave_plan(state).await;
        Ok(())
    }

    /// `session/set_mode`.
    pub async fn set_mode(&self, request: &acp::SetSessionModeRequest) -> Result<(), RpcError> {
        let state = self.session(&request.session_id.0)?;
        let mode: &str = &request.mode_id.0;
        self.select_mode(&state, mode, json!({"modeId": mode}))
            .await
    }

    /// The pager's mode setting (`pi/yolo_mode_changed`): the mode of every open session, and
    /// the start mode of the sessions that open later. An unknown mode is ignored.
    pub async fn set_default_mode(&self, raw: &str) {
        let Some(mode) = PermissionMode::parse(raw) else {
            return;
        };
        self.config.lock_ignore_poison().permission = mode;
        let open: Vec<Arc<SessionState>> = self
            .sessions
            .lock_ignore_poison()
            .values()
            .cloned()
            .collect();
        for state in open {
            if state.mode() != mode {
                self.switch_mode(&state, mode).await;
                // The client did not ask: tell it (`_push_mode_option`).
                self.update(
                    &state.id,
                    json!({
                        "sessionUpdate": "config_option_update",
                        "configOptions": self.config_options(&state),
                    }),
                );
            }
        }
    }

    /// Put the session in `mode` (`_switch_mode`); `true` when that changed it.
    ///
    /// Turning Auto on comes first and the mode after it: until Auto is ready, a call is asked
    /// about as in `ask` mode. Turning it off sets the mode first, so no call is decided by
    /// Auto after the user left it. A session that enters Auto gets the entry message.
    async fn switch_mode(&self, state: &SessionState, mode: PermissionMode) -> bool {
        {
            let _one = self.mode_lock.lock().await;
            if state.mode() == mode {
                return false;
            }
            if mode == PermissionMode::Auto {
                state.auto.enter(&self.auto_inputs(state)).await;
            }
            *state.mode.lock_ignore_poison() = mode;
            if mode != PermissionMode::Auto {
                state.auto.leave();
            }
        }
        if mode == PermissionMode::Auto {
            let text = self.auto_notice(state);
            self.say(&state.id, &text);
        }
        true
    }

    /// One line of the agent to the user.
    fn say(&self, session_id: &str, text: &str) {
        self.update(
            session_id,
            crate::projection::chunk("agent_message_chunk", text, None),
        );
    }

    /// The text that tells the user that the session is in Auto (`_send_auto_notice`): what it
    /// means, and what is wrong with the session if anything is (then Auto asks about every
    /// call). With `classifier = "model"` and an `[auto] model` that no model entry has, it
    /// says that no model judges, and the agent logs one warning. Neither changes a decision.
    fn auto_notice(&self, state: &SessionState) -> String {
        let config = self.config();
        let unknown = crate::auto::unknown_judge(&config);
        if let Some(unknown) = unknown {
            tracing::warn!(
                model = %crate::auto::shown_model_id(unknown),
                session = %state.id,
                "Auto is on with classifier = \"model\", and [auto] model is not the id of a model in [model] or [[models]]. No model judges, and every shell command that Auto cannot show to be safe asks."
            );
        }
        let mut parts = vec![crate::auto::entry_message(
            state.auto.take_from_config(),
            config.auto.classifier,
            &crate::auto::model_description(&config, &state.model_id()),
            unknown,
        )];
        let problems = state.auto.problems(&config);
        if !problems.is_empty() {
            parts.push(crate::auto::problems_message(&problems));
        }
        parts.join("\n\n")
    }

    /// `_notify_permission_mode`: at the start of a session, the entry message when it is in
    /// Auto (it lists what is wrong with the settings), else the values of `[auto]` that Auto
    /// cannot work with.
    fn permission_mode_notice(&self, state: &SessionState) -> Option<String> {
        if state.mode() == PermissionMode::Auto {
            return Some(self.auto_notice(state));
        }
        let problems = self.config().auto.problems;
        (!problems.is_empty()).then(|| crate::auto::config_problems_message(&problems))
    }

    /// Queue the rest of a session's setup (`_schedule_deferred_setup`): the question about
    /// trusting the project, then the notices. The settings of `agent.toml` that were not used
    /// are told once per session in this process. All of it goes out after the response ([`Agent::send_notices`]): a client
    /// knows the session only from the response on (zed-industries/zed#60199), and a request
    /// to the client is no different.
    fn queue_setup(&self, state: &Arc<SessionState>) {
        let mut setup = Setup {
            state: state.clone(),
            notes: None,
            trust_notices: true,
        };
        if self.noticed.lock_ignore_poison().insert(state.id.clone()) {
            let notes = self.config().notes;
            if !notes.is_empty() {
                setup.notes = Some(config_notes_message(&notes));
            }
        }
        self.setups.lock_ignore_poison().push(setup);
    }

    /// Go on with the setups that wait for the response of `session/new`, `session/load` or
    /// `session/resume`. Call it after that response is written. A session whose project
    /// question is open gets a task that asks it and then sends the notices (the answer can
    /// take long); the notices of any other session go out here, before the next request is
    /// read.
    pub fn send_notices(self: &Arc<Self>) {
        let setups = std::mem::take(&mut *self.setups.lock_ignore_poison());
        for mut setup in setups {
            let state = setup.state.clone();
            // Before the question about the project: that one can wait for the user for long.
            self.send_context_use(&state);
            if state.trust.settled.is_cancelled() {
                self.finish_setup(&setup);
                continue;
            }
            let mut task = state.trust.task.lock_ignore_poison();
            if task.is_some() {
                // A load of a session that is open, while its first setup still asks.
                drop(task);
                setup.trust_notices = false;
                self.finish_setup(&setup);
                continue;
            }
            let agent = self.clone();
            let handle = zycode_core::panic_scope::spawn(async move {
                // Settled after the notices, as in Python (one task, no wait between): a prompt
                // that waited for the answer then finds the command list sent, and does not send
                // it a second time. Also when the task is stopped (a load or close of the
                // session), since the guard is dropped then.
                let _settle = setup.state.trust.settled.clone().drop_guard();
                agent.settle_project_trust(&setup.state).await;
                agent.finish_setup(&setup);
            });
            *task = Some(handle.abort_handle());
        }
    }

    /// The command list, then the notices of a setup, in Python's order: the lines the MCP
    /// servers sent meanwhile (`_open_notices`), the permission mode, unused settings, the
    /// project resources that were left out.
    fn finish_setup(&self, setup: &Setup) {
        if setup.state.plan.was_restored() {
            // A session that was planning. The response says so in `modes`, which not every
            // client reads (`zypi`).
            self.send_current_mode(&setup.state);
        }
        self.advertise_commands(&setup.state);
        // The client has taken an update for the session, so it knows the session.
        setup.state.notices.open();
        let say = |text: &str| self.say(&setup.state.id, text);
        if let Some(text) = self.permission_mode_notice(&setup.state) {
            say(&text);
        }
        if let Some(text) = &setup.notes {
            say(text);
        }
        if setup.trust_notices {
            for text in self.untrusted_project_notices(&setup.state) {
                say(&text);
            }
        }
    }

    /// `_notify_untrusted_project`: which prompt files and skills were left out because the
    /// project is untrusted, and how to enable them; and if a "yes" could not be saved, that
    /// it will have to be given again.
    fn untrusted_project_notices(&self, state: &SessionState) -> Vec<String> {
        let config = self.config();
        let mut texts = Vec::new();
        let skipped = skipped_project_resources(&config, &state.cwd, state.trust.trusted());
        let why = *state.trust.why.lock_ignore_poison();
        if let Some(text) =
            untrusted_project_notice(&skipped, &state.cwd, &config.agent_toml(), why)
        {
            texts.push(text);
        }
        if let Some(error) = state.trust.save_error.lock_ignore_poison().as_deref() {
            texts.push(unsaved_trust_notice(
                error,
                &state.cwd,
                &config.agent_toml(),
            ));
        }
        texts
    }

    /// `_settle_project_trust`: put the question to the user and act on the answer. The caller
    /// settles the session afterwards, whatever happens, so a prompt held back by the question
    /// goes on: with the project's resources on a yes, without them otherwise (also when asking
    /// failed: the session is still useful).
    async fn settle_project_trust(&self, state: &SessionState) {
        if let Err(error) = self.ask_about_project(state).await {
            tracing::warn!(cwd = %state.cwd.display(), %error, "could not ask about trusting the project");
            state.trust.set_why(Some(NoticeReason::Unasked));
        }
        // `load_extensions`, before the session is settled: a prompt that waited for the
        // answer then finds the servers starting, and waits for them at the barrier.
        state.mcp.start();
    }

    /// `_ask_about_project`: decide afresh and, when it is the user's call, ask; trust the
    /// session on a yes. The session becomes trusted only at the end, after the answer was
    /// checked against what is on disk now.
    async fn ask_about_project(&self, state: &SessionState) -> Result<(), String> {
        let project = realpath(&state.cwd);
        // One question per project at a time: sessions opened together in one directory would
        // otherwise stack identical dialogs, and the later ones can then use the answer.
        let lock = self
            .project_locks
            .lock_ignore_poison()
            .entry(project_key(&project))
            .or_default()
            .clone();
        let _one = lock.lock().await;
        // Afresh: another session may have answered meanwhile, and the files may have changed.
        let decision = self.decide_trust(&state.cwd).await;
        state.trust.set_why(notice_reason(&decision));
        if !decision.trusted() {
            if !decision.pi_rust_asks() {
                return Ok(()); // nothing to put to the user (`never`, unpinnable, nothing gated)
            }
            // What the user decides about goes first, as a message: the TUI shows a request's
            // title and options and nothing else of it.
            self.update(
                &state.id,
                crate::projection::chunk(
                    "agent_message_chunk",
                    &trust_explanation(&project, &decision),
                    None,
                ),
            );
            let request = from_wire::<acp::RequestPermissionRequest>(json!({
                "sessionId": state.id,
                "toolCall": trust_tool_call(&project, &decision),
                "options": trust_options(),
            }))
            .map_err(|e| e.to_string())?;
            let answer = self.events.client().request_permission(request).await;
            let result = match answer {
                Err(error) if error.is_client_gone() => return Err("the client went away".into()),
                Err(error) => return Err(format!("{} ({})", error.message, error.code)),
                Ok(result) => result,
            };
            if selected_option(&result) != Some(TRUST_OPTION_ID) {
                state.trust.set_why(Some(NoticeReason::Declined));
                return Ok(());
            }
            // The dialog can stay open for long, and the answer is about what it described.
            let current = self.decide_trust(&state.cwd).await;
            if current.fingerprint != decision.fingerprint {
                state.trust.set_why(Some(NoticeReason::Modified));
                return Ok(());
            }
            let store = TrustStore::new(&self.config().home);
            let fingerprint = decision.fingerprint.clone().unwrap_or_default();
            let described: Vec<String> = decision.resources.iter().map(|r| r.describe()).collect();
            let path = project.clone();
            let saved = zycode_core::panic_scope::spawn_blocking(move || {
                store.remember(&path, &fingerprint, &described)
            })
            .await
            .map_err(|e| std::io::Error::other(e.to_string()))
            .and_then(|r| r);
            if let Err(error) = saved {
                tracing::warn!(project = %project.display(), %error, "could not save the trust decision");
                *state.trust.save_error.lock_ignore_poison() = Some(error.to_string());
            }
        }
        state.trust.set_why(None);
        state.trust.trusted.store(true, Ordering::SeqCst);
        // `set_resources(load_session_resources(trusted=True))`: the project's skills too.
        let skills = self.session_skills(&state.cwd, true).await;
        *state.skills.lock_ignore_poison() = Arc::new(skills);
        // The project's sub-agent definitions too, and the guideline that lists them.
        *state.agents.lock_ignore_poison() = None;
        *state.system_prompt.lock().await = None;
        Ok(())
    }

    /// `pi/queue_update` (X9): the steers in the queue; with `cleared`, the ids of the steers
    /// that were dropped (`clearedByAbort`), so that a client can give their text back.
    fn send_queue_update(&self, state: &SessionState, cleared: Option<Vec<String>>) {
        let items = queued_steers(state);
        self.events.emit(EventKind::Queue(QueueUpdate {
            session_id: state.id.clone().into(),
            steer: items,
            cleared_by_abort: cleared.is_some(),
            cleared_steer_ids: cleared.filter(|ids| !ids.is_empty()),
        }));
    }

    /// `_clear_undelivered_steers`: at the end of a run, the steers that the model never saw
    /// (taken out of the queue at the last turn boundary, or still in it) are dropped and
    /// reported, so that none goes into a later prompt.
    fn clear_undelivered_steers(&self, state: &SessionState) {
        let cleared: Vec<String> = {
            let mut steers = state.steers.lock_ignore_poison();
            steers.phase = RunPhase::Over;
            let mut gone = std::mem::take(&mut steers.taken);
            // A message with no steer id (a reminder of `pi-goal-x`) stays for the next run.
            let (kept, steered): (Vec<Steer>, Vec<Steer>) = std::mem::take(&mut steers.queue)
                .into_iter()
                .partition(|s| s.id.is_empty());
            steers.queue = kept;
            gone.extend(steered);
            steers.shown.clear();
            gone.into_iter().map(|s| s.id).collect()
        };
        if !cleared.is_empty() {
            self.send_queue_update(state, Some(cleared));
        }
    }

    /// `abort()` on `session/cancel`: the queue is emptied at once (`queue_update`), and once
    /// the prompt has ended the dropped steers are reported (the `abort` event).
    fn abort_steers(&self, state: &Arc<SessionState>) {
        let cleared = std::mem::take(&mut state.steers.lock_ignore_poison().queue);
        self.send_queue_update(state, None);
        if cleared.is_empty() {
            return;
        }
        // A reminder of `pi-goal-x` goes too; only the user's steers have an id to report.
        let cleared: Vec<String> = cleared
            .into_iter()
            .map(|s| s.id)
            .filter(|id| !id.is_empty())
            .collect();
        let events = self.events.clone();
        let state = state.clone();
        zycode_core::panic_scope::spawn(async move {
            // The prompt holds this lock to its end (`idle_event.wait()`).
            let _idle = state.running.lock().await;
            events.emit(EventKind::Queue(QueueUpdate {
                session_id: state.id.clone().into(),
                steer: Vec::new(),
                cleared_by_abort: true,
                cleared_steer_ids: (!cleared.is_empty()).then_some(cleared),
            }));
        });
    }

    /// `pi/session/steer` (X9, `_handle_steer`): a user message for the running prompt, given
    /// to the model at the next turn boundary.
    pub fn steer(&self, request: SteerRequest) -> Result<SteerResponse, RpcError> {
        let invalid = |reason: &str| {
            RpcError::invalid_params(json!({"reason": reason, "method": "pi/session/steer"}))
        };
        let id = request.session_id.0.to_string();
        let state = self.session(&id)?;
        if request.prompt.is_empty() {
            return Err(invalid("prompt must be a non-empty list"));
        }
        let (text, images) = typed_text_images(&request.prompt);
        if text.trim().is_empty() && images.is_empty() {
            return Err(invalid("prompt must contain text or image content"));
        }
        let steer_id = request
            .steer_id
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let answer = |outcome| SteerResponse {
            session_id: id.clone().into(),
            steer_id: steer_id.clone(),
            outcome,
        };
        let refused = |reason| Ok(answer(SteerOutcome::Refused(reason)));
        if !state.trust.settled.is_cancelled() {
            return refused(SteerRefusal::WaitingForTrust);
        }
        let token = state.run.lock_ignore_poison().clone();
        if token.as_ref().is_some_and(CancellationToken::is_cancelled) {
            return refused(SteerRefusal::Aborting);
        }
        let queue_length = {
            let mut steers = state.steers.lock_ignore_poison();
            match steers.phase {
                RunPhase::Running => {}
                // A prompt whose run has not started yet; after the run, the answer is near and
                // the client sends the text as a prompt.
                RunPhase::Idle if token.is_some() => {
                    return refused(SteerRefusal::WaitingForBarriers);
                }
                _ => return refused(SteerRefusal::Idle),
            }
            let mut steered_msg = user_message(text, images);
            steered_msg.steered = Some(true);
            steered_msg.steer_id = Some(steer_id.clone());
            steers.queue.push(Steer {
                id: steer_id.clone(),
                message: steered_msg,
            });
            steers.queue.len()
        };
        self.send_queue_update(&state, None);
        Ok(answer(SteerOutcome::Queued { queue_length }))
    }

    /// The checks of `pi/session/btw` (X10, `_handle_btw`), and its slot: taken before the
    /// next request is read, so that two requests cannot pass the limit together. The ACP
    /// program reads the request first (`service::btw_request`), in the order of the old checks.
    pub fn start_btw(&self, request: &BtwRequest) -> Result<BtwRun, RpcError> {
        let invalid = |reason: &str| {
            RpcError::invalid_params(json!({"reason": reason, "method": "pi/session/btw"}))
        };
        let id = request.session_id.0.trim().to_string();
        if id.is_empty() {
            return Err(invalid("sessionId is required"));
        }
        let state = self.session(&id)?;
        let btw_id = request.btw_id.trim().to_string();
        if btw_id.is_empty() {
            return Err(invalid("btwId is required"));
        }
        if request.prompt.is_empty() {
            return Err(invalid("prompt must be a non-empty list"));
        }
        let (text, images) = typed_text_images(&request.prompt);
        if text.trim().is_empty() && images.is_empty() {
            return Err(invalid("prompt must contain text or image content"));
        }
        check_btw_history(&request.history).map_err(|e| invalid(&e))?;
        let history = request
            .history
            .iter()
            .filter(|t| !t.text.trim().is_empty())
            .cloned()
            .collect();
        let token = CancellationToken::new();
        {
            let mut runs = self.btw_runs.lock_ignore_poison();
            let key = (id.clone(), btw_id.clone());
            if runs.contains_key(&key) {
                return Err(invalid("btwId is already in flight"));
            }
            if runs.keys().filter(|(s, _)| *s == id).count() >= BTW_MAX_CONCURRENT_PER_SESSION {
                return Err(invalid("too many concurrent btw requests"));
            }
            runs.insert(key, token.clone());
        }
        Ok(BtwRun {
            state,
            btw_id,
            text,
            images,
            history,
            token,
        })
    }

    /// Run a side chat that [`Agent::start_btw`] let through: `pi/btw_update` as it streams,
    /// then a last one (`done` or `error`) and the answer. Nothing is written to the session.
    pub async fn run_btw(&self, run: BtwRun) -> Result<BtwResponse, RpcError> {
        let result = self.side_answer(&run).await;
        self.btw_runs
            .lock_ignore_poison()
            .remove(&(run.state.id.clone(), run.btw_id.clone()));
        let result = result?;
        let kind = if result.stop_reason == "error" {
            "error"
        } else {
            "done"
        };
        self.events.emit(EventKind::Extension {
            method: "_pi/btw_update".into(),
            params: json!({
                "sessionId": run.state.id, "btwId": run.btw_id, "kind": kind, "delta": "",
                "error": result.error, "stopReason": result.stop_reason,
            }),
        });
        Ok(BtwResponse {
            session_id: run.state.id.clone().into(),
            btw_id: run.btw_id,
            stop_reason: result.stop_reason.to_string(),
            error: result.error,
        })
    }

    /// The sub-agent definitions of `task` (`_agent_definitions`): built-in, the user's, and
    /// the project's only when it is trusted.
    async fn agent_definitions(
        &self,
        state: &SessionState,
    ) -> Arc<crate::agents::AgentDefinitions> {
        if let Some(definitions) = state.agents.lock_ignore_poison().clone() {
            return definitions;
        }
        let cwd = realpath(&state.cwd);
        let home = self.config().home.clone();
        let trusted = state.trust.trusted();
        let definitions = zycode_core::panic_scope::spawn_blocking(move || {
            crate::agents::load_agent_definitions(&cwd, &home, trusted)
        })
        .await
        .unwrap_or_else(|_| {
            tracing::warn!("sub-agent definitions could not be loaded; only the built-in ones");
            crate::agents::builtin_agents()
        });
        let definitions = Arc::new(definitions);
        *state.agents.lock_ignore_poison() = Some(definitions.clone());
        definitions
    }

    /// The settings of the `advisor` tool (`_advisor_for`), or `None` when `[advisor]` names
    /// no model of `agent.toml`.
    fn advisor_settings(&self) -> Option<crate::advisor::AdvisorSettings> {
        let config = self.config();
        let choice = config.advisor_choice()?.clone();
        let advisor = config.advisor.clone();
        let (mut model, stream_fn) = self.model_and_stream(&config, &choice, advisor.thinking);
        // `model_for_choice(reasoning=config.reasoning is not False and thinking != "off")`.
        model.reasoning = config.default_choice().reasoning != Some(false)
            && advisor.thinking != ThinkingLevel::Off;
        Some(crate::advisor::AdvisorSettings {
            model,
            stream_fn,
            api_key: choice.api_key(),
            thinking_level: advisor.thinking,
            max_calls_per_turn: advisor.max_calls_per_turn,
            timeout_seconds: advisor.timeout_seconds,
        })
    }

    /// `snapshot_context_for_btw`: the kept system prompt or a new one that is not kept, and
    /// the context as the session file has it. It takes no lock of a turn and writes nothing,
    /// so `/btw` and the `advisor` tool can read it while a turn runs.
    async fn context_snapshot(
        &self,
        state: &SessionState,
    ) -> Result<(String, Vec<Message>), String> {
        let kept = state.system_prompt.lock().await.clone();
        let system_prompt = match kept {
            Some(prompt) => prompt,
            None => {
                let mut tools = zycode_tools::coding_tools(&state.cwd);
                tools.extend(state.goal_and_web_tools());
                tools.extend(self.extra_tools.iter().cloned());
                let tool_names: Vec<&str> = tools.iter().map(|t| t.name()).collect();
                self.build_system_prompt(state, &tool_names, Vec::new())
                    .await?
            }
        };
        let messages = convert_to_llm(&state.inner.lock().await.file.build_context().messages);
        Ok((system_prompt, messages))
    }

    /// The snapshot (`snapshot_context_for_btw`: the kept system prompt or a new one that is
    /// not kept, the context as the file has it) and the side answer. It does not wait for the
    /// question about the project, nor for a running turn.
    async fn side_answer(&self, run: &BtwRun) -> Result<BtwResult, RpcError> {
        let state = &run.state;
        let (system_prompt, messages) = self
            .context_snapshot(state)
            .await
            .map_err(|e| RpcError::internal(format!("could not build the system prompt: {e}")))?;
        if run.token.is_cancelled() {
            return Ok(BtwResult {
                stop_reason: "cancelled",
                error: None,
            });
        }
        let config = self.config();
        let session_choice = config
            .choice(&state.model_id())
            .cloned()
            .unwrap_or_else(|| config.default_choice().clone());
        let mut level = if config.btw.inherit_thinking {
            state.thinking()
        } else {
            ThinkingLevel::Off
        };
        if config.default_choice().reasoning == Some(false) {
            level = ThinkingLevel::Off;
        }
        // `[btw] model` when it names a model of `agent.toml`, else the session's.
        let choice = Some(config.btw.model.as_str())
            .filter(|m| !m.is_empty())
            .and_then(|m| config.choice(m))
            .cloned()
            .unwrap_or(session_choice);
        let mut model = choice.to_model(level);
        model.reasoning = level != ThinkingLevel::Off;
        if self.mock {
            model.provider = MOCK_PROVIDER.into();
        }
        let stream_fn: Arc<dyn StreamFn> = if !self.mock && choice.provider == MOCK_PROVIDER {
            Arc::new(NoModel(zycode_llm::no_model_message(
                &config.agent_toml().display().to_string(),
                false,
            )))
        } else {
            self.stream_fn.clone()
        };
        let context = build_btw_context(
            system_prompt,
            messages,
            &run.text,
            run.images.clone(),
            &run.history,
            &model,
        );
        let on_update = |kind: &'static str, delta: &str| {
            self.events.emit(EventKind::Extension {
                method: "_pi/btw_update".into(),
                params: json!({
                    "sessionId": state.id, "btwId": run.btw_id, "kind": kind, "delta": delta,
                    "error": null,
                }),
            });
        };
        Ok(crate::btw::run_btw(
            context,
            stream_fn.as_ref(),
            &model,
            level,
            choice.api_key(),
            run.token.clone(),
            std::time::Duration::from_secs_f64(config.btw.timeout_seconds),
            &on_update,
        )
        .await)
    }

    /// `pi/session/btw_cancel`: ends a side chat; one that is not running is fine too.
    pub fn btw_cancel(&self, request: &BtwCancelRequest) -> Result<BtwCancelResponse, RpcError> {
        let invalid = |reason: &str| {
            RpcError::invalid_params(json!({"reason": reason, "method": "pi/session/btw_cancel"}))
        };
        let id = request.session_id.0.trim().to_string();
        if id.is_empty() {
            return Err(invalid("sessionId is required"));
        }
        let btw_id = request.btw_id.trim().to_string();
        if btw_id.is_empty() {
            return Err(invalid("btwId is required"));
        }
        if let Some(token) = self
            .btw_runs
            .lock_ignore_poison()
            .get(&(id.clone(), btw_id.clone()))
        {
            token.cancel();
        }
        Ok(BtwCancelResponse {
            session_id: id.into(),
            btw_id,
            cancelled: true,
        })
    }

    /// X13 `pi/session/context`: the tokens of each part of what the next model call carries
    /// (`_handle_context_breakdown`). It reads and changes nothing, so it can run while a turn
    /// runs. `count` `local` (the default) counts with the tokenizer of the model when there is
    /// one, `provider` asks the provider (Anthropic `count_tokens`); each falls back to the
    /// estimate (`count_context`). `used` is the last count of `usage_update`, `size` the
    /// model's window.
    async fn context_breakdown(&self, params: &Value) -> RpcResult {
        let id = trimmed_param(params, "sessionId", "session_id").ok_or_else(|| {
            RpcError::invalid_params(
                json!({"reason": "sessionId is required", "method": CONTEXT_BREAKDOWN_METHOD}),
            )
        })?;
        let mode = match params.get("count") {
            None | Some(Value::Null) => COUNT_LOCAL,
            Some(Value::String(m)) if m == COUNT_LOCAL => COUNT_LOCAL,
            Some(Value::String(m)) if m == COUNT_PROVIDER => COUNT_PROVIDER,
            Some(_) => {
                return Err(RpcError::invalid_params(json!({
                    "reason": "count must be \"local\" or \"provider\"",
                    "method": CONTEXT_BREAKDOWN_METHOD,
                })));
            }
        };
        let state = self.session(&id)?;
        // The tools of a turn (`run_turn`): the built-in ones, `pi-goal-x`, `pi-web-access`,
        // then those of the MCP servers that are ready.
        let mut tools = zycode_tools::coding_tools(&state.cwd);
        tools.extend(state.goal_and_web_tools());
        tools.extend(self.extra_tools.iter().cloned());
        tools.extend(state.mcp.tools());
        let tool_names: Vec<&str> = tools.iter().map(|t| t.name()).collect();
        let kept = state.system_prompt.lock().await.clone();
        let system_prompt = match kept {
            Some(prompt) => prompt,
            None => self
                .build_system_prompt(&state, &tool_names, Vec::new())
                .await
                .map_err(|e| {
                    RpcError::internal(format!("could not build the system prompt: {e}"))
                })?,
        };
        let definitions: Vec<(String, String, Value)> = tools
            .iter()
            .map(|t| {
                (
                    t.name().to_string(),
                    t.description().to_string(),
                    t.parameters(),
                )
            })
            .collect();
        let messages = state.inner.lock().await.file.build_context().messages;
        let texts = context_texts(&system_prompt, &definitions, &messages);
        let used = *state.context_used.lock_ignore_poison();
        let model_id = state.model_id();
        let choice = self.config().choice(&model_id).cloned();
        let size = choice.as_ref().and_then(|c| c.context_window);
        let provider = choice
            .as_ref()
            .filter(|c| mode == COUNT_PROVIDER && c.provider.eq_ignore_ascii_case("anthropic"))
            .map(|c| AnthropicCounter {
                model_id: c.id.clone(),
                call: Arc::new(AnthropicCountCall {
                    client: zycode_llm::http::client_from_env(|name| std::env::var(name).ok()),
                    base_url: c.base_url.clone(),
                    api_key: c.api_key(),
                }),
                cache: self.provider_counts.clone(),
            });
        let provider_tools: Vec<Value> = if provider.is_some() {
            definitions
                .iter()
                .map(|(name, description, parameters)| {
                    let schema = if parameters.is_null() {
                        json!({"type": "object"})
                    } else {
                        parameters.clone()
                    };
                    json!({"name": name, "description": description, "input_schema": schema})
                })
                .collect()
        } else {
            Vec::new()
        };
        let counted = count_context(
            &texts,
            CountOptions {
                mode,
                model_id: choice.as_ref().map_or(model_id.as_str(), |c| c.id.as_str()),
                tokenizer: choice.as_ref().and_then(|c| c.tokenizer.as_deref()),
                store: Some(&self.tokenizers),
                provider,
                tools: provider_tools,
            },
        )
        .await;
        let mut result = context_breakdown_result(
            &id,
            &counted.parts,
            used,
            size,
            Some(&counted.methods),
            Some(&counted.counter),
        );
        add_context_files(
            &mut result,
            &system_prompt,
            self.config().context_files_hint_bytes,
        );
        Ok(result)
    }

    /// `_cancel_session_btw_tasks`: a closed or deleted session's side chats end.
    fn cancel_session_btw(&self, session_id: &str) {
        let mut runs = self.btw_runs.lock_ignore_poison();
        runs.retain(|(id, _), token| {
            if id == session_id {
                token.cancel();
                false
            } else {
                true
            }
        });
    }

    /// `_send_context_use`: `usage_update` when the session has a count and its model has a
    /// window. A model with no `context_window` in `agent.toml` gets none: the agent does not
    /// guess a size.
    fn send_context_use(&self, state: &SessionState) {
        let used = *state.context_used.lock_ignore_poison();
        let size = self
            .config()
            .choice(&state.model_id())
            .and_then(|c| c.context_window);
        if let (Some(used), Some(size)) = (used, size) {
            self.update(&state.id, usage_update(used, size));
        }
    }

    /// `_advertise_commands`: the commands of the session (`/auto-log`, `/mcp`, then `/goal`,
    /// `/web_search` and `/fetch_url`, in the order their extensions load), then its skills as
    /// `/skill:<name>` commands, then `/btw` for a client that routes it, then `/compact`. The
    /// web commands are passthrough: the prompt goes to the model as it is, which calls the tool.
    /// With no search provider, `/web_search` says how to set one up (no model call).
    fn advertise_commands(&self, state: &SessionState) {
        let commands = self.commands(state);
        self.update(
            &state.id,
            json!({"sessionUpdate": "available_commands_update", "availableCommands": commands}),
        );
        state.commands_advertised.store(true, Ordering::SeqCst);
    }

    /// The slash commands of a session, as `available_commands_update` lists them.
    fn commands(&self, state: &SessionState) -> Vec<Value> {
        let mut seen: HashSet<String> = HashSet::from([
            LOG_COMMAND.to_string(),
            zycode_mcp::COMMAND.to_string(),
            crate::goal::COMMAND.to_string(),
        ]);
        let mut commands = vec![
            json!({
                "name": LOG_COMMAND,
                "description": LOG_COMMAND_DESCRIPTION,
                "input": {"hint": "<args>"},
            }),
            json!({
                "name": zycode_mcp::COMMAND,
                "description": zycode_mcp::COMMAND_DESCRIPTION,
                "input": {"hint": "<args>"},
            }),
            json!({
                "name": crate::goal::COMMAND,
                "description": crate::goal::COMMAND_DESCRIPTION,
                "input": {"hint": "<args>"},
            }),
        ];
        for (name, description) in zycode_web::COMMANDS {
            seen.insert(name.to_string());
            commands.push(json!({
                "name": name,
                "description": description,
                "input": {"hint": "<args>"},
            }));
        }
        // `/swarm` (`pi-dynamic-workflows`): swarm mode for the session.
        seen.insert(crate::swarm::COMMAND.to_string());
        commands.push(json!({
            "name": crate::swarm::COMMAND,
            "description": crate::swarm::COMMAND_DESCRIPTION,
            "input": {"hint": "<job> | on | off"},
        }));
        seen.insert(crate::codemode::COMMAND.to_string());
        commands.push(json!({
            "name": crate::codemode::COMMAND,
            "description": crate::codemode::COMMAND_DESCRIPTION,
            "input": {"hint": "status | on | only | off"},
        }));
        if self.offers_plan(state) {
            seen.insert(crate::plan::COMMAND.to_string());
            commands.push(json!({
                "name": crate::plan::COMMAND,
                "description": crate::plan::COMMAND_DESCRIPTION,
                "input": {"hint": "<task> | on | off"},
            }));
        }
        if self.offers_memory(state) {
            seen.insert(crate::memory::COMMAND.to_string());
            commands.push(json!({
                "name": crate::memory::COMMAND,
                "description": crate::memory::COMMAND_DESCRIPTION,
                "input": {"hint": crate::memory::COMMAND_HINT},
            }));
        }
        for skill in state.skills().iter() {
            let name = format!("skill:{}", skill.name);
            if !seen.insert(name.clone()) {
                continue;
            }
            commands.push(json!({
                "name": name,
                "description": skill.description,
                "input": {"hint": "<args>"},
            }));
        }
        if self.client_btw.load(Ordering::SeqCst) && !seen.contains("btw") {
            commands.push(json!({
                "name": "btw",
                "description": "Ask a quick side question without polluting the main chat",
                "input": {"hint": "<question>"},
            }));
        }
        if !seen.contains(COMPACT_COMMAND) {
            commands.push(json!({
                "name": COMPACT_COMMAND,
                "description": COMPACT_COMMAND_DESCRIPTION,
                "input": {"hint": "[instructions]"},
            }));
        }
        commands
    }

    fn update(&self, session_id: &str, update: Value) {
        self.events.emit(session_update(session_id, update));
    }

    /// Register a turn of `session/prompt` before anything awaits, so that a `session/cancel`,
    /// `session/load` or `session/close` that comes right after it (in the same write) finds it,
    /// as in Python, where the turn is registered before its first `await`.
    pub fn start_prompt(&self, request: &acp::PromptRequest) -> Result<Turn, RpcError> {
        let state = self.session(&request.session_id.0)?;
        let (text, images) = typed_text_images(&request.prompt);
        let busy = || RpcError::invalid_params(json!({"reason": "busy"}));
        let mut run = state.run.lock_ignore_poison();
        if run.is_some() {
            return Err(busy());
        }
        // Free while no turn is registered, except in the moment a turn's guard drops.
        let running = state.running.clone().try_lock_owned().map_err(|_| busy())?;
        let token = CancellationToken::new();
        *run = Some(token.clone());
        drop(run);
        Ok(Turn {
            state: state.clone(),
            token,
            text,
            images,
            _running: running,
        })
    }

    /// Run a turn that [`Agent::start_prompt`] registered. Every prompt gets an answer: a
    /// panic in the turn is answered with -32603, as Python answers an uncaught error. The
    /// turn's slot is free again when this returns, and also when its future is dropped.
    /// The turn runs in an agent scope (`panic_scope`).
    pub async fn run_turn(self: &Arc<Self>, turn: Turn) -> Result<acp::PromptResponse, RpcError> {
        panic_scope::catch_future(self.run_turn_unguarded(turn))
            .await
            .unwrap_or_else(|payload| {
                let text = panic_scope::panic_text(payload.as_ref());
                tracing::error!(%text, "a turn panicked");
                Err(RpcError::internal(format!("the turn failed: {text}")))
            })
    }

    async fn run_turn_unguarded(
        self: &Arc<Self>,
        turn: Turn,
    ) -> Result<acp::PromptResponse, RpcError> {
        let token = turn.token.clone();
        let state = turn.state.clone();
        // Until the user has answered the question about the project, nothing of it is
        // loaded, and a prompt would run without it (and then again with it, differently).
        // `session/cancel`, and a load or close of the session, end the wait as cancelled.
        tokio::select! {
            _ = state.trust.settled.cancelled() => {}
            _ = token.cancelled() => {}
        }
        if token.is_cancelled() {
            return Ok(acp::PromptResponse::new(acp::StopReason::Cancelled));
        }
        // The turn barrier (`_wait_for_turn_barriers`): an MCP server that is starting may soon
        // supply tools. The wait ends when the servers are ready, or given up, or on
        // `session/cancel` (a load or close of the session cancels the turn too).
        tokio::select! {
            _ = state.mcp.wait_started() => {}
            _ = token.cancelled() => {}
        }
        if token.is_cancelled() {
            return Ok(acp::PromptResponse::new(acp::StopReason::Cancelled));
        }
        // Fallback: the command list, if the setup sent none (a skill may have come since).
        if !state.commands_advertised.load(Ordering::SeqCst) {
            self.advertise_commands(&state);
        }
        // A literal `/btw` from a client that cannot route the side chat: a notice, no turn,
        // nothing written (X10).
        let (text, images) = (turn.text.clone(), turn.images.clone());
        if is_literal_btw(&text) {
            self.update(
                &state.id,
                crate::projection::chunk("agent_message_chunk", LITERAL_BTW_NOTICE, None),
            );
            return Ok(acp::PromptResponse::new(acp::StopReason::EndTurn));
        }
        // `/compact [instructions]`: the context is compacted now. No turn runs, and the prompt
        // is not written; the user sees what came of it (`harness.compact`).
        if let Some(instructions) = literal_compact(&text) {
            let answer = self.compact_now(&state, instructions.as_deref()).await;
            self.update(
                &state.id,
                crate::projection::chunk("agent_message_chunk", &answer, None),
            );
            drop(turn);
            return Ok(acp::PromptResponse::new(acp::StopReason::EndTurn));
        }
        // `/remember <text>`: the note is saved after a question. No turn runs, and the prompt is
        // not written.
        if let Some(note) = literal_command(&text, crate::memory::COMMAND) {
            let answer = match self.memory(&state) {
                None => crate::memory::COMMAND_NOT_HERE.to_string(),
                Some(memory) => tokio::select! {
                    _ = token.cancelled() => {
                        return Ok(acp::PromptResponse::new(acp::StopReason::Cancelled));
                    }
                    answer = memory.command(note.as_deref().unwrap_or("")) => answer,
                },
            };
            self.update(
                &state.id,
                crate::projection::chunk("agent_message_chunk", &answer, None),
            );
            drop(turn);
            return Ok(acp::PromptResponse::new(acp::StopReason::EndTurn));
        }
        // Auto's model step reads what the user typed (never text of the assistant or a tool).
        state.auto.note_user_message(&text);
        // `/auto-log`, `/mcp` and `/goal`: commands of the session, answered with no model call
        // (`dispatch_command`).
        // `/swarm`: swarm mode (`pi-dynamic-workflows`). `/swarm <job>` turns it on and asks for
        // the tool in this turn (`CommandPrompt`); `on`, `off` and nothing are answered with no
        // model call.
        let mut swarm_job: Option<String> = None;
        // `/plan`: Plan mode. `/plan <task>` turns it on and gives the task to the model.
        let mut plan_task: Option<String> = None;
        state.plan.new_message();
        if let Some((name, args)) = slash_command(&text) {
            let output = match name {
                LOG_COMMAND => Some(crate::auto::format_log(
                    &self.auto_records(&state).await,
                    self.config().auto.classifier,
                )),
                zycode_mcp::COMMAND => Some(state.mcp.command(args).await),
                crate::goal::COMMAND => {
                    let offered = state.goal.offered();
                    let answer = state.goal.command(args);
                    if state.goal.offered() != offered {
                        // The first goal of the session brings the tools and their lines.
                        *state.system_prompt.lock().await = None;
                    }
                    Some(answer)
                }
                // Sent to the model as it is when it has the tool (`zycode_web::COMMANDS`).
                zycode_web::search::NAME if !state.web_search => {
                    Some(zycode_web::search::NO_PROVIDER.to_string())
                }
                crate::swarm::COMMAND => {
                    let workers = self.config().swarm.workers;
                    match crate::swarm::parse_command(args) {
                        crate::swarm::Command::Usage => Some(crate::swarm::fill(
                            crate::swarm::COMMAND_USAGE,
                            workers,
                            state.swarm_mode.load(Ordering::SeqCst),
                        )),
                        crate::swarm::Command::On => {
                            self.set_swarm_mode(&state, true).await;
                            Some(crate::swarm::fill(crate::swarm::COMMAND_ON, workers, true))
                        }
                        crate::swarm::Command::Off => {
                            self.set_swarm_mode(&state, false).await;
                            Some(crate::swarm::COMMAND_OFF.to_string())
                        }
                        crate::swarm::Command::Job(job) => {
                            if self.set_swarm_mode(&state, true).await {
                                // The model's reply follows in the same message: an empty line
                                // keeps them apart.
                                let on =
                                    crate::swarm::fill(crate::swarm::COMMAND_ON, workers, true);
                                state.notices.notify(format!("{on}\n\n"));
                            }
                            swarm_job = Some(job.to_string());
                            None
                        }
                    }
                }
                crate::codemode::COMMAND => {
                    let command = crate::codemode::parse_command(args);
                    if let crate::codemode::Command::Set(mode) = command {
                        self.set_codemode(&state, mode).await;
                    }
                    Some(match command {
                        crate::codemode::Command::Usage => crate::codemode::COMMAND_USAGE.into(),
                        _ => {
                            crate::codemode::status(self.codemode(&state), &self.config().codemode)
                        }
                    })
                }
                crate::plan::COMMAND if self.offers_plan(&state) => {
                    match crate::plan::parse_command(args) {
                        crate::plan::Command::Usage => Some(crate::plan::COMMAND_USAGE.to_string()),
                        crate::plan::Command::On => {
                            self.set_plan(&state, true).await;
                            Some(crate::plan::COMMAND_ON.to_string())
                        }
                        crate::plan::Command::Off => {
                            self.leave_plan(&state).await;
                            Some(crate::plan::COMMAND_OFF.to_string())
                        }
                        crate::plan::Command::Task(task) => {
                            if self.set_plan(&state, true).await {
                                state
                                    .notices
                                    .notify(format!("{}\n\n", crate::plan::COMMAND_ON));
                            }
                            plan_task = Some(task.to_string());
                            None
                        }
                    }
                }
                _ => None,
            };
            if let Some(output) = output {
                return self.command_turn(turn, text, images, output).await;
            }
        }
        // The Bash tool takes the limits of a call that Auto let through, once
        // (`bash_limits=limits.take`); the calls run one at a time while Auto is on.
        let limits = state.auto.limits.clone();
        let limits_for_call: zycode_tools::LimitsForCall =
            Arc::new(move |id: &str| limits.take(id));
        // The built-in tools, those of `pi-goal-x` and `pi-web-access` (extensions that
        // `pi-python` loads before the MCP servers are ready), then those of the MCP servers that
        // have been ready, in the order they came (`_put_extension_tool`). While Auto is on, all
        // of them run one at a time.
        let bash = zycode_tools::BashOptions {
            limits_for_call: Some(limits_for_call),
            session_env: state.pdd_env(),
            default_timeout_seconds: self.config().bash_timeout_seconds,
        };
        let mut tools = zycode_tools::coding_tools_with_options(&state.cwd, bash.clone());
        // The multi-agent tools: `advisor` only when `[advisor]` names a model of `agent.toml`
        // (it sends the whole conversation to that model; a tool of the CLI's own list in
        // Python), and `task` (an extension's tool, as `pi-dynamic-workflows` adds it).
        let bridge = Arc::new(SessionBridge {
            agent: self.clone(),
            state: state.clone(),
        });
        if let Some(settings) = self.advisor_settings() {
            tools.push(Arc::new(crate::advisor::AdvisorTool::new(
                settings,
                bridge.clone(),
            )));
        }
        tools.extend(state.goal_and_web_tools());
        // `ask_user_question`: only for a client that can show a form question. A sub-agent
        // (`task`, a swarm worker) never gets it: its tools are not built here.
        if self.client_elicitation.load(Ordering::SeqCst) {
            tools.push(Arc::new(crate::ask::AskTool::new(bridge.clone())));
        }
        if let Some(memory) = self.memory(&state) {
            tools.push(Arc::new(crate::memory::RememberTool(memory)));
        }
        if self.config().memory.search_sessions && !self.is_chat(&state) {
            let search = Arc::new(crate::session_search::SessionSearch {
                directory: self.config().home.join("sessions"),
                cwd: state.cwd.clone(),
                session_id: state.id.clone(),
                limit: crate::session_search::TIME_LIMIT,
            });
            tools.push(Arc::new(crate::session_search::SearchSessionsTool(
                search.clone(),
            )));
            tools.push(Arc::new(crate::session_search::ReadSessionTool(search)));
        }
        if self.offers_plan(&state) {
            tools.push(Arc::new(crate::plan::EnterPlanTool(bridge.clone())));
            tools.push(Arc::new(crate::plan::SubmitPlanTool(bridge.clone())));
        }
        // `[task] enabled = false` and `[swarm] enabled = true` (the rows of the swarm
        // comparison), in the order `pi-dynamic-workflows` registers them.
        let config = self.config();
        if config.task.enabled {
            let definitions = self.agent_definitions(&state).await;
            tools.push(Arc::new(crate::task::TaskTool::new(
                bridge.clone(),
                definitions,
            )));
        }
        if config.swarm.enabled || state.swarm_mode.load(Ordering::SeqCst) {
            tools.push(Arc::new(crate::swarm::SwarmTool::new(
                bridge.clone(),
                config.swarm.settings(),
            )));
        }
        tools.extend(self.extra_tools.iter().cloned());
        tools.extend(state.mcp.tools());
        // `codemode`: the coding tools and the MCP tools in the form for a program, and the tools
        // that read the web and old sessions. Not the tools that ask the user, change the mode
        // of the session or start other agents.
        let codemode = self.codemode(&state);
        let mut script_only_tools = Vec::new();
        if codemode != crate::codemode::Mode::Off {
            let mut callable = zycode_tools::script_tools(&state.cwd, bash);
            callable.extend(
                tools
                    .iter()
                    .filter(|t| SCRIPT_TOOLS.contains(&t.name()))
                    .cloned(),
            );
            callable.extend(state.mcp.script_tools());
            if codemode == crate::codemode::Mode::Only {
                let in_programs: HashSet<String> =
                    callable.iter().map(|t| t.name().to_string()).collect();
                tools.retain(|tool| !in_programs.contains(tool.name()));
                script_only_tools.extend(in_programs);
            }
            let settings = crate::codemode::Settings {
                mode: codemode,
                ..config.codemode.clone()
            };
            tools.push(Arc::new(crate::codemode::CodemodeTool::new(
                bridge, callable, settings,
            )));
        }
        let tools = AutoOrdered::wrap(tools, &state.auto);
        let tool_names: Vec<&str> = tools.iter().map(|t| t.name()).collect();
        // A prompt file that is there and cannot be read fails the prompt before anything is
        // written, as the exception of the prompt callback does in Python.
        let system_prompt = self
            .system_prompt(&state, &tool_names, script_only_tools)
            .await
            .map_err(|e| RpcError::internal(format!("could not build the system prompt: {e}")))?;
        // One writer per session file (X11): the turn holds the file from start to end, after it
        // took in what another process wrote.
        let path = turn.state.inner.lock().await.file.path().to_path_buf();
        let _held = hold_async(&path, zycode_harness::file_lock::RUN_WAIT)
            .await
            .map_err(|busy| session_in_use_error(busy.holder.as_ref()))?;
        self.take_in_other_writes(&turn.state).await?;
        let user_text = match (&swarm_job, &plan_task) {
            (Some(job), _) => crate::swarm::command_prompt(job),
            (None, Some(task)) => crate::plan::command_prompt(task),
            (None, None) => expand_skill_command(&turn.text, &state.skills()),
        };
        let user = user_message(user_text, turn.images.clone());
        let (result, calls) = self
            .run_prompt(&turn.state, user, tools, system_prompt, token.clone())
            .await;
        drop(turn);
        // A write that failed stopped the turn (`persist`): the client learns that the chat is
        // not saved, as from Python (-32603, or `session_in_use`).
        if let Some(error) = state.inner.lock().await.write_error.take() {
            return Err(error);
        }
        let stop_reason = match result {
            _ if token.is_cancelled() => "cancelled",
            Ok(reason) => reason,
            Err(LoopError::MaxTurns(_)) => "max_turn_requests",
            Err(_) => "end_turn",
        };
        let stop_reason: acp::StopReason = from_wire(json!(stop_reason))?;
        let usage = prompt_usage(&calls).map(from_wire).transpose()?;
        Ok(acp::PromptResponse::new(stop_reason).usage(usage))
    }

    async fn run_prompt(
        self: &Arc<Self>,
        state: &Arc<SessionState>,
        user: UserMessage,
        tools: Vec<Arc<dyn zycode_core::AgentTool>>,
        system_prompt: String,
        token: CancellationToken,
    ) -> (
        Result<&'static str, LoopError>,
        Vec<zycode_core::AssistantMessage>,
    ) {
        let config = self.config();
        let choice = config
            .choice(&state.model_id())
            .cloned()
            .unwrap_or_else(|| config.default_choice().clone());
        let level = state.thinking();
        let (model, stream_fn) = self.model_and_stream(&config, &choice, level);
        let messages = state.inner.lock().await.messages.clone();
        let context = AgentContext {
            system_prompt,
            messages,
            tools: tools.clone(),
        };
        let mut loop_config = AgentLoopConfig::new(model, stream_fn.clone());
        loop_config.thinking_level = Some(level);
        loop_config.api_key = choice.api_key();
        loop_config.session_id = Some(state.id.clone());
        loop_config.max_turns = config.max_turns;
        loop_config.tool_execution = ExecutionMode::Parallel;
        let compacted = Arc::new(AtomicBool::new(false));
        loop_config.hooks = Arc::new(TurnHooks {
            agent: self.clone(),
            state: state.clone(),
            compacted: compacted.clone(),
        });
        let sink = TurnSink {
            agent: self.clone(),
            state: state.clone(),
            projector: Mutex::new(Projector::default()),
            last_stop: Mutex::new((StopReason::Stop, None)),
            calls: Mutex::new(Vec::new()),
            compaction: CompactionRun {
                settings: compaction_settings(
                    &choice,
                    config.auto_compact_enabled(&choice),
                    config.auto_compact_window,
                ),
                model: loop_config.model.clone(),
                stream_fn: stream_fn.clone(),
                api_key: loop_config.api_key.clone(),
                signal: token.clone(),
            },
            compacted,
        };
        state.steers.lock_ignore_poison().phase = RunPhase::Running;
        let result = run_agent_loop(
            vec![Message::User(user)],
            &context,
            &loop_config,
            &sink,
            token,
        )
        .await;
        if result.is_err() {
            // `_emit_run_failure` ends the run with a turn end: `pi-goal-x` checks the goal.
            self.goal_turn_end(state);
        }
        self.clear_undelivered_steers(state);
        // The decisions and goal states that no turn end wrote (a run that failed).
        self.write_auto_records(state).await;
        {
            let mut inner = state.inner.lock().await;
            self.write_goal_records(state, &mut inner);
        }
        if let Err(error) = &result {
            // As the Python `Agent` does: an error message that stops the run, stored and shown.
            let mut failure = zycode_core::AssistantMessage::empty(
                &loop_config.model.api,
                &loop_config.model.provider,
                &loop_config.model.model_id,
            );
            failure.content.push(ContentBlock::text(""));
            failure.stop_reason = StopReason::Error;
            failure.error_message = Some(error.to_string());
            {
                let mut inner = state.inner.lock().await;
                self.persist(state, &mut inner, &Message::Assistant(failure));
            }
            self.update(
                &state.id,
                crate::projection::chunk("agent_message_chunk", &format!("Error: {error}"), None),
            );
            return (Err(error.clone()), sink.calls.into_inner().unwrap());
        }
        let (stop, error) = sink.last_stop.lock_ignore_poison().clone();
        (
            Ok(stop_reason(stop, error.as_deref())),
            sink.calls.into_inner().unwrap(),
        )
    }

    /// The model of a choice and the stream that calls it: the mock model under `PI_USE_MOCK`,
    /// and a stream that fails with what to do when the config names no model.
    fn model_and_stream(
        &self,
        config: &AgentConfig,
        choice: &crate::config::ModelChoice,
        level: ThinkingLevel,
    ) -> (zycode_core::Model, Arc<dyn StreamFn>) {
        let mut model = choice.to_model(level);
        if self.mock {
            model.provider = MOCK_PROVIDER.into();
        }
        let stream_fn: Arc<dyn StreamFn> = if !self.mock && choice.provider == MOCK_PROVIDER {
            Arc::new(NoModel(zycode_llm::no_model_message(
                &config.agent_toml().display().to_string(),
                false,
            )))
        } else {
            self.stream_fn.clone()
        };
        (model, stream_fn)
    }

    /// The model that Auto's model step asks (`_model_target`): the session's model now, or
    /// the entry that `[auto] model` names (with no reasoning). `None`: that entry is not there.
    fn auto_target(&self, state: &SessionState) -> Option<ModelTarget> {
        let config = self.config();
        let wanted = config.auto.model.clone();
        let (choice, level) = if wanted.is_empty() {
            let choice = config
                .choice(&state.model_id())
                .cloned()
                .unwrap_or_else(|| config.default_choice().clone());
            (choice, state.thinking())
        } else {
            (config.choice(&wanted)?.clone(), ThinkingLevel::Off)
        };
        let (mut model, stream_fn) = self.model_and_stream(&config, &choice, level);
        if !wanted.is_empty() {
            model.reasoning = false;
        }
        Some(ModelTarget {
            label: model.model_id.clone(),
            model,
            stream_fn,
            api_key: choice.api_key(),
        })
    }

    /// Write the decisions of Auto that wait (`pi.auto_decision` custom entries), as the
    /// harness flushes its pending writes at the end of a turn. A failed write stops the turn
    /// as a failed message write does.
    async fn write_auto_records(&self, state: &SessionState) {
        let records = state.auto.take_pending();
        if records.is_empty() {
            return;
        }
        let mut inner = state.inner.lock().await;
        for data in records {
            if inner.write_error.is_some() {
                return;
            }
            let mut fields = Map::new();
            fields.insert("customType".into(), AUDIT_ENTRY_TYPE.into());
            fields.insert("data".into(), data);
            if let Err(error) = inner.file.append("custom", fields) {
                inner.write_error = Some(write_error(&state.id, &error));
                if let Some(token) = state.run.lock_ignore_poison().as_ref() {
                    token.cancel();
                }
            }
        }
    }

    /// `pi-goal-x` at the end of a turn (`_check_goal_progress`): a goal whose steps are all
    /// done puts a reminder in the steer queue. It has no steer id, so the client is not shown it
    /// (`send_message`), and a run that ends before the model saw it leaves it for the next one.
    fn goal_turn_end(&self, state: &SessionState) {
        if let Some(text) = state.goal.turn_end() {
            state.steers.lock_ignore_poison().queue.push(Steer {
                id: String::new(),
                message: user_message(text, Vec::new()),
            });
        }
    }

    /// Write the goal states that wait (`goal_state` custom entries), after those of Auto, as
    /// the harness flushes its pending writes. A failed write stops the turn.
    fn write_goal_records(&self, state: &SessionState, inner: &mut SessionInner) {
        for data in state.goal.take_pending() {
            if inner.write_error.is_some() {
                return;
            }
            let mut fields = Map::new();
            fields.insert("customType".into(), crate::goal::ENTRY_TYPE.into());
            fields.insert("data".into(), data);
            if let Err(error) = inner.file.append("custom", fields) {
                inner.write_error = Some(write_error(&state.id, &error));
                if let Some(token) = state.run.lock_ignore_poison().as_ref() {
                    token.cancel();
                }
            }
        }
    }

    /// The records of Auto in this session: what the file holds, then what waits to be written
    /// (`get_custom_entries`).
    async fn auto_records(&self, state: &SessionState) -> Vec<Value> {
        let mut records: Vec<Value> = {
            let inner = state.inner.lock().await;
            inner
                .file
                .entries()
                .iter()
                .filter(|e| e.get("type").and_then(Value::as_str) == Some("custom"))
                .filter(|e| e.get("customType").and_then(Value::as_str) == Some(AUDIT_ENTRY_TYPE))
                .map(|e| e.get("data").cloned().unwrap_or(Value::Null))
                .collect()
        };
        records.extend(state.auto.pending());
        records
    }

    /// `/compact` (`harness.compact`): the model summarizes the older part of the chat now, with
    /// the limits of auto-compaction, and a `compaction` entry replaces it. The answer is the
    /// text for the user: the count before and the summary, or why nothing was done. As in
    /// Python, the summary call does not end on `session/cancel`.
    async fn compact_now(&self, state: &Arc<SessionState>, instructions: Option<&str>) -> String {
        let failed = |error: &dyn std::fmt::Display| format!("Compaction failed: {error}");
        // Held to the end: the summary is of the branch as it is in the file (X11).
        let path = state.inner.lock().await.file.path().to_path_buf();
        let _held = match hold_async(&path, zycode_harness::file_lock::RUN_WAIT).await {
            Ok(held) => held,
            Err(busy) => {
                let who = zycode_harness::file_lock::describe_holder(busy.holder.as_ref());
                return failed(&format!(
                    "Session file {} is being written by another process{who}",
                    busy.path.display()
                ));
            }
        };
        if let Err(error) = self.take_in_other_writes(state).await {
            return failed(&error.message);
        }
        let config = self.config();
        let choice = config
            .choice(&state.model_id())
            .cloned()
            .unwrap_or_else(|| config.default_choice().clone());
        let (model, stream_fn) = self.model_and_stream(&config, &choice, state.thinking());
        let settings = compaction_settings(
            &choice,
            config.auto_compact_enabled(&choice),
            config.auto_compact_window,
        );
        let preparation = {
            let inner = state.inner.lock().await;
            prepare_compaction(&inner.file.branch(), &settings)
        };
        let Some(preparation) = preparation else {
            return failed(&"Nothing to compact");
        };
        let options = zycode_core::stream::StreamOptions {
            api_key: choice.api_key(),
            signal: CancellationToken::new(),
            session_id: None,
            reasoning: None,
            max_retries: 2,
            temperature: None,
            max_tokens: None,
            response_schema: None,
        };
        let result = match compact_preparation(
            &preparation,
            stream_fn.as_ref(),
            &model,
            instructions,
            options,
        )
        .await
        {
            Ok(result) => result,
            Err(error) => return failed(&error),
        };
        let estimate = {
            let mut inner = state.inner.lock().await;
            if let Err(error) = inner.file.append_compaction(
                &result.summary,
                &result.first_kept_entry_id,
                result.tokens_before,
                &result.details,
            ) {
                return failed(&error);
            }
            let context = inner.file.build_context().messages;
            inner.messages = convert_to_llm(&context);
            estimated_context_tokens(&context)
        };
        tracing::info!(session = %state.id, tokens_before = result.tokens_before, "compacted the context (/compact)");
        // `_context_after_compaction`: only a session that has a count has one to correct.
        let corrected = {
            let mut used = state.context_used.lock_ignore_poison();
            used.as_mut().map(|used| *used = estimate).is_some()
        };
        if corrected {
            self.send_context_use(state);
        }
        let header = format!(
            "Compacted context ({} tokens before).",
            result.tokens_before
        );
        let summary = zycode_safety::pytext::strip(&result.summary);
        if summary.is_empty() {
            header
        } else {
            format!("{header}\n\n{summary}")
        }
    }

    /// A command (`/auto-log`, `/mcp`) as a turn of its own (`_try_slash_dispatch`): the user's
    /// message and an answer with the output of the command are written to the session, and the
    /// client gets the answer's text. No model is called.
    async fn command_turn(
        &self,
        turn: Turn,
        text: String,
        images: Vec<ContentBlock>,
        output: String,
    ) -> Result<acp::PromptResponse, RpcError> {
        let state = turn.state.clone();
        let mut reply = zycode_core::AssistantMessage::empty("langchain", "unknown", "unknown");
        reply.content.push(ContentBlock::text(output.clone()));
        {
            let mut inner = state.inner.lock().await;
            inner.write_error = None;
            let _held = hold_for_write(&inner.file).await?;
            self.persist(
                &state,
                &mut inner,
                &Message::User(user_message(text, images)),
            );
            if inner.write_error.is_none() {
                self.say(&state.id, &output);
                self.persist(&state, &mut inner, &Message::Assistant(reply));
            }
            // The end of this turn (`turn_end`, then the pending writes), as for a model turn.
            self.goal_turn_end(&state);
            self.write_goal_records(&state, &mut inner);
        }
        drop(turn);
        if let Some(error) = state.inner.lock().await.write_error.take() {
            return Err(error);
        }
        Ok(acp::PromptResponse::new(acp::StopReason::EndTurn))
    }

    /// The session's system prompt: the kept one, else built now (prompt files and skills on
    /// a blocking thread; `<git_status>` only in a trusted project, Invariant 9).
    /// Turn swarm mode on or off; `true` when it changed. The kept system prompt goes, as the
    /// tool and its mode line come or go (`register_tool` again in Python).
    async fn set_swarm_mode(&self, state: &SessionState, on: bool) -> bool {
        if state.swarm_mode.swap(on, Ordering::SeqCst) == on {
            return false;
        }
        *state.system_prompt.lock().await = None;
        true
    }

    async fn system_prompt(
        &self,
        state: &SessionState,
        tools: &[&str],
        script_only_tools: Vec<String>,
    ) -> Result<String, String> {
        let mut kept = state.system_prompt.lock().await;
        if let Some(prompt) = kept.as_ref() {
            return Ok(prompt.clone());
        }
        let prompt = self
            .build_system_prompt(state, tools, script_only_tools)
            .await?;
        *kept = Some(prompt.clone());
        Ok(prompt)
    }

    /// A new system prompt for the session, not kept (`_compute_system_prompt`).
    async fn build_system_prompt(
        &self,
        state: &SessionState,
        tools: &[&str],
        script_only_tools: Vec<String>,
    ) -> Result<String, String> {
        let config = self.config();
        let trusted = state.trust.trusted();
        let cwd = realpath(&state.cwd);
        let mut options = {
            let (cwd, config) = (cwd.clone(), config.clone());
            zycode_core::panic_scope::spawn_blocking(move || {
                let mut opts = load_prompt_files(&cwd, &config, trusted)?;
                let avatar_cfg = zycode_protocol::inspect_avatar_config(&config.home);
                opts.avatar_persona = zycode_protocol::render_avatar_persona_prompt(&avatar_cfg);
                Ok::<_, String>(opts)
            })
            .await
            .map_err(|e| e.to_string())??
        };
        options.skills = state.skills().as_ref().clone();
        options.script_only_tools = script_only_tools;
        options.agents_guideline = state
            .agents
            .lock_ignore_poison()
            .as_deref()
            .map(crate::agents::agents_guideline);
        options.swarm_mode = state.swarm_mode.load(Ordering::SeqCst);
        options.plan_mode = state.plan.on().then(|| state.pdd.is_some());
        options.pdd_kit = state.pdd.as_ref().map(|pdd| {
            crate::pdd_kit::prompt_block(&pdd.status.lock_ignore_poison(), pdd.ast_grep)
        });
        options.intelligent_ui = if config.intelligent_ui
            && self.client_interactive.load(Ordering::SeqCst)
            && !state.no_iui
        {
            self.client_intelligent_ui
                .lock_ignore_poison()
                .as_ref()
                .and_then(|cap| {
                    zycode_protocol::render_intelligent_ui_prompt(
                        &cap.components,
                        tools.contains(&crate::ask::NAME),
                    )
                })
        } else {
            None
        };
        if config.git_enabled && trusted {
            options.git_status = snapshot_git_context(
                &cwd,
                budget(config.git_timeout_seconds),
                config.git_max_status_lines,
            )
            .await
            .map(|snapshot| format_git_status(&snapshot));
        }
        Ok(build_system_prompt(&cwd, tools, &options))
    }

    /// Put a call to the user. `title` is the tool name, with why Auto asks when it does
    /// (`_prompt_title`).
    #[allow(
        clippy::too_many_arguments,
        reason = "matches existing ask_permission signature plus optional X16 origin"
    )]
    async fn ask_permission(
        &self,
        state: &SessionState,
        call_id: &str,
        name: &str,
        title: &str,
        args: &Value,
        origin: Option<&zycode_protocol::ApprovalOrigin>,
        signal: &CancellationToken,
    ) -> Option<BeforeToolCallResult> {
        let options = json!([
            {"optionId": "allow-once", "name": "Allow once", "kind": "allow_once"},
            {"optionId": "reject-once", "name": "Reject", "kind": "reject_once"},
        ]);
        let answer = self
            .put_question(
                state,
                permission_tool_call(call_id, name, title, args, origin),
                options,
                signal,
            )
            .await;
        match answer {
            Ok(option) if option_allows(option.as_deref()) => None,
            Ok(_) => Some(blocked("User denied permission")),
            Err(reason) => Some(blocked(reason)),
        }
    }

    /// Send `session/request_permission` and give back the id of the chosen option (`None`: no
    /// option, or the client failed). `Err`: nobody answered, with the reason for the model.
    async fn put_question(
        &self,
        state: &SessionState,
        tool_call: Value,
        options: Value,
        signal: &CancellationToken,
    ) -> Result<Option<String>, &'static str> {
        let _one_at_a_time = state.asking.lock().await;
        let request = from_wire::<acp::RequestPermissionRequest>(json!({
            "sessionId": state.id,
            "toolCall": tool_call,
            "options": options,
        }));
        let answer = match request {
            Ok(request) => {
                let client = self.events.client();
                tokio::select! {
                    _ = signal.cancelled() => return Err("Cancelled"),
                    answer = client.request_permission(request) => answer,
                }
            }
            Err(error) => Err(error),
        };
        match answer {
            Err(error) if error.is_client_gone() => Err("No ACP client connected"),
            Ok(result) => Ok(selected_option(&result).map(str::to_string)),
            Err(_) => Ok(None),
        }
    }

    /// Write a message of the turn. The message joins the model's history only once it is
    /// written. A failed write stops the turn, which then answers with the error (Python's
    /// harness raises it): the user must not see a normal answer that the chat does not keep.
    fn persist(&self, state: &SessionState, inner: &mut SessionInner, message: &Message) {
        if inner.write_error.is_some() {
            return;
        }
        match inner.file.append_message(message) {
            Ok(_) => {
                inner.messages.push(message.clone());
                // Under the lock of the file, as a snapshot reads it.
                let committed = match message {
                    Message::User(_) => Committed::User,
                    Message::Assistant(_) => Committed::Assistant,
                    Message::ToolResult(result) => Committed::ToolResult(&result.tool_call_id),
                };
                self.events.commit(&state.id, committed);
            }
            Err(error) => {
                inner.write_error = Some(write_error(&state.id, &error));
                if let Some(token) = state.run.lock_ignore_poison().as_ref() {
                    token.cancel();
                }
                return;
            }
        }
        if !inner.file.is_deferred() {
            self.reserved.lock_ignore_poison().remove(&state.id);
        }
    }

    /// Take in what another process wrote to the chat since this one read it (X11). The client
    /// gets those messages as history (`isReplay` and `pi/synced`) before the turn's updates,
    /// and the model sees them.
    async fn take_in_other_writes(&self, state: &SessionState) -> Result<(), RpcError> {
        let mut inner = state.inner.lock().await;
        inner.write_error = None;
        inner.file.sync().map_err(|e| read_error(&state.id, &e))?;
        let synced = inner.file.take_synced();
        if synced.is_empty() {
            return Ok(());
        }
        tracing::info!(session = %state.id, entries = synced.len(), "took in entries that another process wrote");
        for entry in &synced {
            if entry.get("type").and_then(Value::as_str) != Some("message") {
                continue;
            }
            let Some(Ok(message)) = entry
                .get("message")
                .map(|m| serde_json::from_value::<Message>(m.clone()))
            else {
                continue;
            };
            for mut update in project_replay(&message) {
                if let Some(meta) = update.get_mut("_meta").and_then(Value::as_object_mut) {
                    meta.insert("pi/synced".into(), true.into());
                }
                self.update(&state.id, update);
            }
        }
        inner.messages = convert_to_llm(&inner.file.build_context().messages);
        Ok(())
    }
}

/// [`outcome_allows`] of a typed answer: the id of the selected option.
pub fn option_allows(option: Option<&str>) -> bool {
    let Some(id) = option else { return false };
    let id = id.trim().to_lowercase();
    !id.is_empty() && !id.starts_with("reject")
}

fn blocked(reason: &str) -> BeforeToolCallResult {
    BeforeToolCallResult {
        block: true,
        reason: Some(reason.into()),
    }
}

/// The `toolCall` of a question about a call (`permission_tool_call`).
fn permission_tool_call(
    call_id: &str,
    name: &str,
    title: &str,
    args: &Value,
    origin: Option<&zycode_protocol::ApprovalOrigin>,
) -> Value {
    let mut meta = json!({ (zycode_protocol::ACP_TOOL_NAME_META): name });
    if let Some(origin) = origin
        && (origin.actor.is_some() || origin.parent_tool_call_id.is_some())
        && let Ok(value) = serde_json::to_value(origin)
    {
        meta[zycode_protocol::ACP_ORIGIN_META] = value;
    }
    json!({
        "toolCallId": call_id,
        "title": title,
        "kind": tool_kind(name),
        "status": "pending",
        "rawInput": args,
        "_meta": meta,
    })
}

/// A selected option whose id does not start with `reject` (`permissions.outcome_allows`).
pub fn outcome_allows(outcome: Option<&Value>) -> bool {
    let Some(outcome) = outcome else { return false };
    if outcome.get("outcome").and_then(Value::as_str) != Some("selected") {
        return false;
    }
    let Some(id) = outcome
        .get("optionId")
        .or_else(|| outcome.get("option_id"))
        .and_then(Value::as_str)
    else {
        return false;
    };
    let id = id.trim().to_lowercase();
    !id.is_empty() && !id.starts_with("reject")
}

/// A turn with no model fails with the text that says what to do.
struct NoModel(String);

#[async_trait]
impl StreamFn for NoModel {
    async fn stream(
        &self,
        model: &zycode_core::Model,
        _context: zycode_core::stream::LlmContext,
        _options: zycode_core::stream::StreamOptions,
    ) -> zycode_core::AssistantStream {
        zycode_core::stream::error_stream(model, false, self.0.clone())
    }
}

struct TurnHooks {
    agent: Arc<Agent>,
    state: Arc<SessionState>,
    /// Set by the sink when a compaction changed the history at the end of a turn.
    compacted: Arc<AtomicBool>,
}

#[async_trait]
impl LoopHooks for TurnHooks {
    /// `_drain_queue` (one at a time): the oldest steer goes to the model at this turn
    /// boundary; the client learns what is left in the queue.
    async fn get_steering_messages(&self) -> Vec<Message> {
        let message = {
            let mut steers = self.state.steers.lock_ignore_poison();
            if steers.queue.is_empty() {
                return Vec::new();
            }
            let steer = steers.queue.remove(0);
            // A reminder of `pi-goal-x` is not a steer of the user: nothing to show or report.
            if !steer.id.is_empty() {
                steers.taken.push(steer.clone());
            }
            steer.message
        };
        self.agent.send_queue_update(&self.state, None);
        vec![Message::User(message)]
    }

    /// `prepare_next_turn`: after a compaction, the next turn sees the history as the session
    /// file has it now (the summary and the kept messages).
    async fn prepare_next_turn(
        &self,
        ctx: zycode_core::agent_loop::TurnContext<'_>,
    ) -> Option<zycode_core::agent_loop::TurnUpdate> {
        if !self.compacted.swap(false, Ordering::SeqCst) {
            return None;
        }
        let messages = self.state.inner.lock().await.messages.clone();
        Some(zycode_core::agent_loop::TurnUpdate {
            context: Some(AgentContext {
                system_prompt: ctx.context.system_prompt.clone(),
                messages,
                tools: ctx.context.tools.clone(),
            }),
            ..Default::default()
        })
    }

    async fn before_tool_call(
        &self,
        ctx: BeforeToolCallContext<'_>,
        signal: &CancellationToken,
    ) -> Option<BeforeToolCallResult> {
        let name = ctx.tool_call.name.as_str();
        let tool = ctx.context.tools.iter().find(|t| t.name() == name);
        // Every tool of a pi-rust session is one of its own: a tool of the turn with a
        // built-in name is the built-in one (`builtin` by identity in Python).
        let call = GateCall {
            id: &ctx.tool_call.id,
            name,
            args: ctx.args,
            annotations: tool.and_then(|t| t.annotations()),
            builtin: BUILTIN_TOOL_NAMES.contains(&name) && tool.is_some(),
            subagent_cwd: None,
            subagent_origin: None,
            app_server: None,
            script: None,
        };
        self.agent.gate_call(&self.state, call, signal).await
    }

    /// What the session adds to the result of a tool that ran ([`Agent::after_call`]).
    async fn after_tool_call(
        &self,
        ctx: zycode_core::agent_loop::AfterToolCallContext<'_>,
        signal: &CancellationToken,
    ) -> Result<Option<zycode_core::agent_loop::AfterToolCallResult>, String> {
        if ctx.is_error {
            return Ok(None);
        }
        let added = self
            .agent
            .after_call(&self.state, &ctx.tool_call.name, ctx.args, signal)
            .await;
        Ok(added.map(|text| {
            let mut content = ctx.result.content.clone();
            content.push(zycode_core::messages::ContentBlock::text(format!(
                "\n\n{text}"
            )));
            zycode_core::agent_loop::AfterToolCallResult {
                content: Some(content),
                ..Default::default()
            }
        }))
    }
}

impl Agent {
    /// What comes after a tool call that ran without an error: a text for its result, or `None`.
    ///
    /// - After a `bash` call that installs or checks a PDD Kit backend: load the environment
    ///   again.
    /// - Post-edit checks (rule U1, `make_post_edit_hook` of `pi-python`): after an `edit` or
    ///   `write`, the commands of `[post_edit_checks]` whose glob matches the file run in the
    ///   project, only when it is trusted (Invariant 9); the text says what failed.
    async fn after_call(
        &self,
        state: &SessionState,
        name: &str,
        args: &Value,
        signal: &CancellationToken,
    ) -> Option<String> {
        if name == "bash" {
            return self.reload_pdd_after(state, args).await;
        }
        if !crate::post_edit::EDIT_TOOLS.contains(&name) {
            return None;
        }
        let path = args.get("path").and_then(Value::as_str)?;
        let checks = self.config().post_edit_checks;
        if path.is_empty() || !checks.active() || !state.trust.trusted() {
            return None;
        }
        crate::post_edit::run_post_edit_checks(&checks, &state.cwd, path, state.pdd_env(), signal)
            .await
    }

    /// After a successful `bash` call that installs or checks a PDD Kit backend, load the
    /// environment again ([`crate::pdd_kit::wants_reload`]) and say so at the end of that
    /// call's result. A failed load keeps the environment the session had. The system prompt
    /// is not built again: the result tells the model.
    async fn reload_pdd_after(&self, state: &SessionState, args: &Value) -> Option<String> {
        let pdd = state.pdd.as_ref()?;
        let command = args.get("command").and_then(Value::as_str)?;
        if !crate::pdd_kit::wants_reload(command) {
            return None;
        }
        let config = self.config().pdd_kit;
        let outcome = crate::pdd_kit::load(&config, &state.cwd).await;
        if let Ok(loaded) = &outcome {
            *pdd.env
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = loaded.env.clone();
            *pdd.status.lock_ignore_poison() = loaded.status.clone();
        }
        Some(crate::pdd_kit::reload_line(&outcome))
    }
}

/// One tool call for the session's permission check: a call of the session, or of a `task`
/// sub-agent (`subagent_cwd`).
struct GateCall<'a> {
    id: &'a str,
    name: &'a str,
    args: &'a Value,
    annotations: Option<ToolAnnotations>,
    builtin: bool,
    subagent_cwd: Option<&'a str>,
    subagent_origin: Option<&'a zycode_protocol::ApprovalOrigin>,
    /// The call comes from the page of a tool of this MCP server, not from the model.
    app_server: Option<&'a str>,
    /// The call comes from a program of the model: the id of its `codemode` call.
    script: Option<&'a str>,
}

impl GateCall<'_> {
    /// Who asks, when it is not the model itself: the user must see that.
    fn asker(&self) -> Option<String> {
        if self.script.is_some() {
            return Some("from a codemode script".into());
        }
        self.app_server
            .map(|server| format!("asked by the page of the MCP server \"{server}\""))
    }
}

impl Agent {
    /// The permission check of one tool call (`_gate`): the mode, the annotations, Auto, then
    /// the question to the user. The title tells why Auto asks, and where a sub-agent's call
    /// runs (`_prompt_title`).
    async fn gate_call(
        &self,
        state: &SessionState,
        call: GateCall<'_>,
        signal: &CancellationToken,
    ) -> Option<BeforeToolCallResult> {
        // Plan mode answers first: no permission mode skips it.
        if state.plan.on()
            && let Some(answer) = self.plan_gate(state, &call, signal).await
        {
            return answer;
        }
        if state.mode() == PermissionMode::AlwaysApprove {
            return None;
        }
        // Invariant 8: ask unless the tool of that name declares itself harmless.
        if ToolAnnotations::declares_harmless(call.annotations.as_ref()) {
            return None;
        }
        let name = call.name;
        let mut notes: Vec<String> = call.asker().into_iter().collect();
        if state.mode() == PermissionMode::Auto {
            let auto_call = AutoCall {
                id: call.id,
                name,
                input: call.args,
                annotations: call
                    .annotations
                    .as_ref()
                    .and_then(|a| serde_json::to_value(a).ok()),
                builtin: call.builtin,
                subagent_cwd: call.subagent_cwd,
                script: call.script,
            };
            let inputs = self.auto_inputs(state);
            let verdict = state
                .auto
                .decide(auto_call, &inputs, || self.auto_target(state), signal)
                .await;
            if verdict.allows() {
                return None;
            }
            if verdict.cancelled {
                // `session/cancel` came while the model step was asked: the user stopped the
                // turn, so the call is not put to them as a question.
                return Some(BeforeToolCallResult {
                    block: true,
                    reason: Some("Cancelled".into()),
                });
            }
            notes.push(format!("Auto: {}", verdict.reason.sentence()));
        }
        if let Some(cwd) = call.subagent_cwd {
            notes.push(format!("workflow sub-agent in {cwd}"));
        }
        let title = if notes.is_empty() {
            name.to_string()
        } else {
            format!("{name} ({})", notes.join("; "))
        };
        self.ask_permission(
            state,
            call.id,
            name,
            &title,
            call.args,
            call.subagent_origin,
            signal,
        )
        .await
    }
}

impl Agent {
    /// The rules of Plan mode for one call (`_plan_gate`). `None`: the permission mode decides,
    /// as if Plan mode were off. `Some(None)`: run it.
    async fn plan_gate(
        &self,
        state: &SessionState,
        call: &GateCall<'_>,
        signal: &CancellationToken,
    ) -> Option<Option<BeforeToolCallResult>> {
        use crate::plan::{self, PlanVerdict};
        let verdict = plan::decide(
            &plan::PlanCall {
                name: call.name,
                args: call.args,
                harmless: ToolAnnotations::declares_harmless(call.annotations.as_ref()),
                subagent: call.subagent_cwd.is_some(),
            },
            &plan::PlanContext {
                cwd: &state.cwd,
                pdd: state.pdd.is_some(),
                base: state.mode(),
                allowed: &state.plan.allowed(),
            },
        );
        let (note, file) = match verdict {
            PlanVerdict::Base => return None,
            PlanVerdict::Refuse(text) => return Some(Some(blocked(text))),
            PlanVerdict::Run => {
                self.note_plan_change(state, call);
                return Some(None);
            }
            PlanVerdict::ReadOnlyShell => {
                let auto_call = AutoCall {
                    id: call.id,
                    name: call.name,
                    input: call.args,
                    annotations: None,
                    builtin: call.builtin,
                    subagent_cwd: call.subagent_cwd,
                    script: call.script,
                };
                let inputs = self.auto_inputs(state);
                if crate::auto::only_reads(&auto_call, &inputs).await {
                    if state.mode() == PermissionMode::Auto {
                        state.auto.put_limits(call.id, &inputs.config);
                    }
                    return Some(None);
                }
                (plan::NOTE, None)
            }
            PlanVerdict::Ask { note, file } => (note, file),
        };
        let note = match call.asker() {
            Some(asker) => format!("{asker}; {note}"),
            None => note.to_string(),
        };
        let title = match call.subagent_cwd {
            Some(cwd) => format!("{} ({note}; workflow sub-agent in {cwd})", call.name),
            None => format!("{} ({note})", call.name),
        };
        let mut options = vec![
            json!({"optionId": "allow-once", "name": "Allow once", "kind": "allow_once"}),
            json!({"optionId": "reject-once", "name": "Reject", "kind": "reject_once"}),
        ];
        if file.is_some() {
            options.insert(
                1,
                json!({
                    "optionId": plan::OPTION_ALLOW_FILE,
                    "name": plan::OPTION_ALLOW_FILE_NAME,
                    "kind": "allow_always",
                }),
            );
        }
        let answer = self
            .put_question(
                state,
                permission_tool_call(call.id, call.name, &title, call.args, call.subagent_origin),
                Value::Array(options),
                signal,
            )
            .await;
        let option = match answer {
            Ok(option) => option,
            Err(reason) => return Some(Some(blocked(reason))),
        };
        if !option_allows(option.as_deref()) {
            return Some(Some(blocked("User denied permission")));
        }
        if option.as_deref() == Some(plan::OPTION_ALLOW_FILE)
            && let Some(file) = file
        {
            state.plan.allow_file(file);
        }
        self.note_plan_change(state, call);
        Some(None)
    }

    /// An `edit` or `write` runs in Plan mode: keep the text that the file has now.
    fn note_plan_change(&self, state: &SessionState, call: &GateCall<'_>) {
        if !matches!(call.name, "edit" | "write") {
            return;
        }
        let path = call.args.get("path").and_then(Value::as_str);
        if let Some(file) = path.and_then(|p| crate::plan::real_target(p, &state.cwd)) {
            state.plan.note_change(&file);
        }
    }
}

#[async_trait]
impl crate::plan::PlanHost for SessionBridge {
    async fn enter_plan(&self, reason: &str) -> Result<String, String> {
        if self.state.plan.on() {
            return Ok(crate::plan::ALREADY_ON.into());
        }
        if self.state.plan.was_left_by_user() {
            return Err(crate::plan::USER_LEFT.into());
        }
        self.agent.set_plan(&self.state, true).await;
        tracing::info!(session = %self.state.id, reason, "the model turned Plan mode on");
        let mut text = crate::plan::ENTERED.to_string();
        if self.state.pdd.is_some() {
            text.push(' ');
            text.push_str(crate::plan::MODE_GUIDELINE_PDD);
        }
        Ok(text)
    }

    async fn submit_plan(
        &self,
        tool_call_id: &str,
        args: Value,
        signal: &CancellationToken,
    ) -> Result<zycode_core::ToolResult, String> {
        use crate::plan;
        use zycode_core::ToolResult;
        let state = &self.state;
        if !state.plan.on() {
            return Err(plan::NOT_ON.into());
        }
        let pdd = state.pdd.is_some();
        let submitted = plan::read_submission(&args, &state.cwd, pdd)?;
        let path = match &submitted.pdd_path {
            Some(path) => Some(path.clone()),
            None => plan::save_plan(&self.agent.config().home, &state.id, &submitted.text)
                .map(|p| p.display().to_string()),
        };
        let base = state.mode();
        let question = plan::question(
            &submitted,
            path.as_deref(),
            pdd,
            base,
            &state.plan.changes(&state.cwd),
            state.plan.was_restored(),
        );
        let mut tool_call = permission_tool_call(
            tool_call_id,
            plan::SUBMIT_NAME,
            &question.title,
            &question.raw_input,
            None,
        );
        tool_call["content"] = json!([
            {"type": "content", "content": {"type": "text", "text": question.markdown}},
        ]);
        let option = self
            .agent
            .put_question(state, tool_call, plan::question_options(&question), signal)
            .await?;
        let auto = option.as_deref() == Some(plan::OPTION_APPROVE_AUTO) && question.offer_auto;
        let approved = auto || option.as_deref() == Some(plan::OPTION_APPROVE);
        // The user can leave Plan mode while the question is open; that is no approval.
        let left = !state.plan.on();
        if approved && left {
            return Err(plan::USER_LEFT.into());
        }
        let details = json!({"plan": {
            "outcome": if approved { "approved" } else { "changes" },
            "path": path,
        }});
        if !approved {
            let text = if left {
                plan::NOT_APPROVED_LEFT
            } else {
                plan::NOT_APPROVED
            };
            let mut result = ToolResult::text(text).with_details(details);
            result.terminate = Some(true);
            return Ok(result);
        }
        if auto && self.agent.switch_mode(state, PermissionMode::Auto).await {
            // The text of the model comes after the notice, in the same message.
            self.agent.say(&state.id, "\n\n");
        }
        self.agent.set_plan(state, false).await;
        Ok(
            ToolResult::text(plan::approved_text(&submitted, path.as_deref(), pdd))
                .with_details(details),
        )
    }
}

impl Agent {
    /// `[mcp_apps] enabled` is on and the client can show the pages (X17).
    fn shows_mcp_apps(&self) -> bool {
        self.client_mcp_apps.load(Ordering::SeqCst) && self.config().mcp_apps
    }

    /// `pi/session/mcp_app_open` (X17): serve the page of a finished tool call, and say where.
    /// `sessionId` and `toolCallId` are needed; `theme`, `locale`, `browser` and `embed` say how
    /// it is shown ([`crate::mcp_apps::Look`]).
    async fn open_mcp_app(self: &Arc<Self>, params: &Value) -> RpcResult {
        let method = zycode_protocol::ACP_MCP_APP_OPEN_METHOD;
        let need = |name: &str, snake: &str| {
            trimmed_param(params, name, snake).ok_or_else(|| {
                RpcError::invalid_params(
                    json!({"reason": format!("{name} is required"), "method": method}),
                )
            })
        };
        let id = need("sessionId", "session_id")?;
        let tool_call_id = need("toolCallId", "tool_call_id")?;
        let state = self.session(&id)?;
        let call = state
            .mcp
            .apps()
            .and_then(|apps| apps.get(&tool_call_id))
            .ok_or_else(|| {
                RpcError::invalid_params(json!({"reason": "app_gone", "method": method}))
            })?;
        let failed = |text: String| {
            let mut error = RpcError::internal(text);
            error.data = Some(json!({"reason": "app_failed", "method": method}));
            error
        };
        let page = call
            .connection
            .read_app(&call.resource_uri, &CancellationToken::new())
            .await
            .map_err(failed)?;
        let host = Arc::new(SessionBridge {
            agent: self.clone(),
            state: state.clone(),
        });
        let look = crate::mcp_apps::Look::from_params(params);
        let opened = state
            .mcp_apps
            .open(host, &tool_call_id, call, page, look)
            .await
            .map_err(|e| failed(format!("The page could not be served: {e}")))?;
        // The session may have ended while the page was read: nothing would end this one.
        if !self
            .sessions
            .lock_ignore_poison()
            .get(&id)
            .is_some_and(|now| Arc::ptr_eq(now, &state))
        {
            state.mcp_apps.close_all();
            return Err(RpcError::invalid_params(
                json!({"reason": "app_gone", "method": method}),
            ));
        }
        Ok(json!({
            "appId": opened.id,
            "url": opened.url,
            "appUrl": opened.app_url,
            "prefersBorder": opened.prefers_border,
        }))
    }

    /// `pi/session/mcp_app_close` (X17).
    fn close_mcp_app(&self, params: &Value) -> RpcResult {
        let method = zycode_protocol::ACP_MCP_APP_CLOSE_METHOD;
        let need = |name: &str, snake: &str| {
            trimmed_param(params, name, snake).ok_or_else(|| {
                RpcError::invalid_params(
                    json!({"reason": format!("{name} is required"), "method": method}),
                )
            })
        };
        let state = self.session(&need("sessionId", "session_id")?)?;
        let closed = state.mcp_apps.close(&need("appId", "app_id")?);
        Ok(json!({"closed": closed}))
    }
}

#[async_trait]
impl crate::mcp_apps::AppHost for SessionBridge {
    async fn call_tool(
        &self,
        app: &zycode_mcp::AppCall,
        tool: &str,
        arguments: Value,
        signal: &CancellationToken,
    ) -> Result<Value, String> {
        let server = app.connection.name();
        let info = app
            .connection
            .tool(tool)
            .filter(|info| info.ui.app)
            .ok_or_else(|| format!("The tool \"{tool}\" is not for pages."))?;
        // The name that the user knows from the calls of the model; a tool that the model does
        // not have gets the name that it would have.
        let name = self
            .state
            .mcp
            .public_name(server, tool)
            .unwrap_or_else(|| zycode_mcp::names::public_name(server, tool, &mut Vec::new()));
        let id = format!("mcp-app-{}", uuid::Uuid::new_v4().simple());
        let gate = GateCall {
            id: &id,
            name: &name,
            args: &arguments,
            annotations: info.annotations.clone(),
            builtin: false,
            subagent_cwd: None,
            subagent_origin: None,
            app_server: Some(server),
            script: None,
        };
        if let Some(stopped) = self.agent.gate_call(&self.state, gate, signal).await
            && stopped.block
        {
            return Err(stopped.reason.unwrap_or_else(|| "Not allowed".into()));
        }
        let (raw, _) = app.connection.call(tool, arguments, signal).await?;
        Ok(raw)
    }
}

/// What a `task` call needs of its session (`SubagentHost`): its folder, trust, model and
/// permission check.
struct SessionBridge {
    agent: Arc<Agent>,
    state: Arc<SessionState>,
}

#[async_trait]
impl crate::task::SubagentHost for SessionBridge {
    fn cwd(&self) -> PathBuf {
        realpath(&self.state.cwd)
    }

    fn trusted(&self) -> bool {
        self.state.trust.trusted()
    }

    fn session_env(&self) -> Option<zycode_tools::SessionEnvHandle> {
        self.state.pdd_env()
    }

    fn session_model(&self) -> (zycode_core::Model, Arc<dyn StreamFn>, Option<String>) {
        let config = self.agent.config();
        let choice = config
            .choice(&self.state.model_id())
            .cloned()
            .unwrap_or_else(|| config.default_choice().clone());
        let (model, stream_fn) = self
            .agent
            .model_and_stream(&config, &choice, ThinkingLevel::Off);
        (model, stream_fn, choice.api_key())
    }

    fn bash_timeout_seconds(&self) -> Option<f64> {
        self.agent.config().bash_timeout_seconds
    }

    fn limits_for_call(&self) -> zycode_tools::LimitsForCall {
        let limits = self.state.auto.limits.clone();
        Arc::new(move |id: &str| limits.take(id))
    }

    async fn gate(
        &self,
        call: crate::task::SubagentCall<'_>,
        signal: &CancellationToken,
    ) -> Option<BeforeToolCallResult> {
        let gate = GateCall {
            id: call.id,
            name: call.name,
            args: call.args,
            annotations: call.annotations,
            builtin: call.builtin,
            subagent_cwd: Some(call.cwd),
            subagent_origin: call.origin,
            app_server: None,
            script: None,
        };
        self.agent.gate_call(&self.state, gate, signal).await
    }
}

/// The tools of a turn that a program of `codemode` can call as they are, beside the coding tools
/// and the MCP tools, which have a form of their own for programs.
const SCRIPT_TOOLS: [&str; 4] = [
    zycode_web::search::NAME,
    zycode_web::fetch::NAME,
    crate::session_search::SEARCH_NAME,
    crate::session_search::READ_NAME,
];

#[async_trait]
impl crate::codemode::ScriptSession for SessionBridge {
    fn one_at_a_time(&self) -> bool {
        self.state.auto.active()
    }

    fn open(&self, call_id: &str) -> crate::auto::ScriptCallOpen {
        self.state.auto.script_call(call_id)
    }

    async fn gate(
        &self,
        call: crate::codemode::ScriptCall<'_>,
        signal: &CancellationToken,
    ) -> Option<BeforeToolCallResult> {
        let gate = GateCall {
            id: call.id,
            name: call.name,
            args: call.args,
            annotations: call.annotations,
            // The tools of a program are those of the session itself, as in `before_tool_call`.
            builtin: BUILTIN_TOOL_NAMES.contains(&call.name),
            subagent_cwd: None,
            subagent_origin: None,
            app_server: None,
            script: Some(call.parent),
        };
        self.agent.gate_call(&self.state, gate, signal).await
    }

    async fn after(&self, name: &str, args: &Value, signal: &CancellationToken) -> Option<String> {
        self.agent.after_call(&self.state, name, args, signal).await
    }
}

#[async_trait]
impl crate::ask::AskHost for SessionBridge {
    fn session_id(&self) -> String {
        self.state.id.clone()
    }

    async fn elicit(&self, request: Value) -> Result<Value, Option<String>> {
        // One question to the user at a time, permission questions included.
        let _one_at_a_time = self.state.asking.lock().await;
        match self.agent.events.client().elicit(request).await {
            Ok(result) => Ok(result),
            Err(error) if error.code == -32601 || error.is_client_gone() => Err(None),
            Err(error) => Err(Some(error.message)),
        }
    }
}

#[async_trait]
impl crate::advisor::AdvisorHost for SessionBridge {
    async fn snapshot(&self) -> Result<(String, Vec<Message>), String> {
        self.agent.context_snapshot(&self.state).await
    }
}

struct TurnSink {
    agent: Arc<Agent>,
    state: Arc<SessionState>,
    projector: Mutex<Projector>,
    last_stop: Mutex<(StopReason, Option<String>)>,
    /// The assistant message of each turn: one for each model call (`_prompt_calls`).
    calls: Mutex<Vec<zycode_core::AssistantMessage>>,
    compaction: CompactionRun,
    compacted: Arc<AtomicBool>,
}

/// What the compaction at the end of a turn uses: the turn's model and stream, its key and
/// its cancel token.
struct CompactionRun {
    settings: CompactionSettings,
    model: zycode_core::Model,
    stream_fn: Arc<dyn StreamFn>,
    api_key: Option<String>,
    signal: CancellationToken,
}

impl TurnSink {
    /// `_maybe_auto_compact`: when the context is near the window, the model summarizes the
    /// older part and a `compaction` entry replaces it. Best effort, as in Python: a failure
    /// is logged and the session goes on as it was; a summary call that fails writes nothing.
    async fn maybe_auto_compact(&self) {
        let run = &self.compaction;
        // A cancelled turn has no model call left to make (Python's call fails at once).
        if !run.settings.auto_compact || run.signal.is_cancelled() {
            return;
        }
        let preparation = {
            let inner = self.state.inner.lock().await;
            // A turn that a failed write stopped writes nothing more.
            if inner.write_error.is_some() {
                return;
            }
            let tokens = estimate_context_tokens(&inner.file.build_context().messages);
            if !should_compact(tokens, Some(run.model.context_window), &run.settings) {
                return;
            }
            prepare_compaction(&inner.file.branch(), &run.settings)
        };
        let Some(preparation) = preparation else {
            tracing::warn!(session = %self.state.id, "auto-compaction skipped: nothing to compact");
            return;
        };
        let options = zycode_core::stream::StreamOptions {
            api_key: run.api_key.clone(),
            signal: run.signal.clone(),
            session_id: None,
            reasoning: None,
            max_retries: 2,
            temperature: None,
            max_tokens: None,
            response_schema: None,
        };
        let result = compact_preparation(
            &preparation,
            run.stream_fn.as_ref(),
            &run.model,
            None,
            options,
        )
        .await;
        let result = match result {
            Ok(result) => result,
            Err(error) => {
                tracing::warn!(session = %self.state.id, %error, "auto-compaction failed (best effort); skipping");
                return;
            }
        };
        let estimate = {
            let mut inner = self.state.inner.lock().await;
            if let Err(error) = inner.file.append_compaction(
                &result.summary,
                &result.first_kept_entry_id,
                result.tokens_before,
                &result.details,
            ) {
                tracing::warn!(session = %self.state.id, %error, "auto-compaction failed (best effort); skipping");
                return;
            }
            let context = inner.file.build_context().messages;
            inner.messages = convert_to_llm(&context);
            estimated_context_tokens(&context)
        };
        self.compacted.store(true, Ordering::SeqCst);
        tracing::info!(session = %self.state.id, tokens_before = result.tokens_before, "compacted the context");
        // `_context_after_compaction`: only a session that has a count has one to correct.
        let corrected = {
            let mut used = self.state.context_used.lock_ignore_poison();
            used.as_mut().map(|used| *used = estimate).is_some()
        };
        if corrected {
            self.agent.send_context_use(&self.state);
        }
    }
}

/// The ACP stop reason of the last assistant message (`agent._stop_reason`).
pub fn stop_reason(stop: StopReason, error: Option<&str>) -> &'static str {
    match stop {
        StopReason::Aborted => "cancelled",
        StopReason::Length => "max_tokens",
        StopReason::Error => {
            let err = error.unwrap_or("").to_lowercase();
            if err.contains(&zycode_core::MAX_TURNS_MESSAGE.to_lowercase()) {
                "max_turn_requests"
            } else if ["refus", "policy", "filter", "safety"]
                .iter()
                .any(|w| err.contains(w))
            {
                "refusal"
            } else {
                "end_turn"
            }
        }
        _ => "end_turn",
    }
}

#[async_trait]
impl EventSink for TurnSink {
    async fn emit(&self, event: AgentEvent) {
        // Which calls have started and not ended, for Auto's guard against a parallel batch.
        let call_id = match &event.kind {
            AgentEventKind::ToolExecutionStart { tool_call_id, .. }
            | AgentEventKind::ToolExecutionEnd { tool_call_id, .. } => Some(tool_call_id.as_str()),
            _ => None,
        };
        self.state.auto.on_event(event.kind.type_name(), call_id);
        let cwd = self.state.cwd.display().to_string();
        // A turn that a failed write stopped answers with that error; the aborted message it
        // leaves is not shown as one more error (Python sends no chunk for it).
        let stopped_by_write = match &event.kind {
            AgentEventKind::MessageEnd {
                message: Message::Assistant(a),
            } if a.stop_reason.is_failure() => self.state.inner.lock().await.write_error.is_some(),
            _ => false,
        };
        let updates = if stopped_by_write {
            Vec::new()
        } else {
            self.projector
                .lock_ignore_poison()
                .project(&event.kind, &cwd)
        };
        for update in updates {
            self.agent.update(&self.state.id, update);
        }
        match &event.kind {
            // The model sees the steer from here on (`announced`).
            AgentEventKind::MessageStart {
                message: Message::User(user),
            } => {
                let mut steers = self.state.steers.lock_ignore_poison();
                if let Some(at) = steers.taken.iter().position(|s| &s.message == user) {
                    let steer = steers.taken.remove(at);
                    steers.shown.push(steer);
                    // Auto gets only what the user typed: a steer is that.
                    let text = user.content.joined_text();
                    if !text.is_empty() {
                        self.state.auto.note_user_message(&text);
                    }
                }
            }
            // `project_steered_user_message`: the client shows the steer where it went in.
            AgentEventKind::MessageEnd {
                message: Message::User(user),
            } => {
                let shown = {
                    let mut steers = self.state.steers.lock_ignore_poison();
                    steers
                        .shown
                        .iter()
                        .position(|s| &s.message == user)
                        .map(|at| steers.shown.remove(at))
                };
                if let Some(steer) = shown {
                    let text = user.content.joined_text();
                    if !text.is_empty() {
                        let shown =
                            zycode_harness::skills::skill_invocation_command(&text).unwrap_or(text);
                        self.agent.update(
                            &self.state.id,
                            crate::projection::chunk(
                                "user_message_chunk",
                                &shown,
                                Some(json!({"pi/steered": true, "pi/steerId": steer.id})),
                            ),
                        );
                    }
                }
            }
            _ => {}
        }
        if let AgentEventKind::TurnEnd {
            message,
            tool_results,
        } = &event.kind
        {
            // `_report_context_use`: the provider counted the context at the end of the turn.
            if let Some(used) = turn_context_tokens(message, tool_results) {
                *self.state.context_used.lock_ignore_poison() = Some(used);
                self.agent.send_context_use(&self.state);
            }
            if let Message::Assistant(a) = message {
                self.calls.lock_ignore_poison().push(a.clone());
            }
            // The hooks of the turn end (`pi-goal-x`), then the pending writes: the decisions of
            // the turn (`pi.auto_decision`) and the goal states (`goal_state`).
            self.agent.goal_turn_end(&self.state);
            self.agent.write_auto_records(&self.state).await;
            {
                let mut inner = self.state.inner.lock().await;
                self.agent.write_goal_records(&self.state, &mut inner);
            }
            self.maybe_auto_compact().await;
        }
        if let AgentEventKind::AgentEnd { .. } = &event.kind {
            self.agent.write_auto_records(&self.state).await;
            let mut inner = self.state.inner.lock().await;
            self.agent.write_goal_records(&self.state, &mut inner);
        }
        if let AgentEventKind::MessageEnd { message } = &event.kind {
            if let Message::Assistant(a) = message {
                *self.last_stop.lock_ignore_poison() = (a.stop_reason, a.error_message.clone());
            }
            let mut inner = self.state.inner.lock().await;
            self.agent.persist(&self.state, &mut inner, message);
        }
    }
}

/// Resolve the home folder as every zycode program does (RM-7).
pub fn resolve_home() -> PathBuf {
    zycode_protocol::home::resolve_home(None)
        .map(|h| h.read_path)
        .unwrap_or_else(|| Path::new(".").join(".zycode"))
}

/// The lock for a single write outside a turn, taken here with an async wait so that the
/// append (which takes it again, re-entrant) does not block the thread for `WRITE_WAIT`
/// (review finding 29). A chat that is not on disk yet writes nothing and takes no lock.
async fn hold_for_write(
    file: &Session,
) -> Result<Option<zycode_harness::file_lock::HoldGuard>, RpcError> {
    if file.is_deferred() {
        return Ok(None);
    }
    hold_async(file.path(), zycode_harness::file_lock::WRITE_WAIT)
        .await
        .map(Some)
        .map_err(|busy| session_in_use_error(busy.holder.as_ref()))
}

/// Take the chat lock, waiting up to `wait` without blocking the thread (`file_lock.hold` of
/// Python awaits too): a turn waits `RUN_WAIT`, a single write `WRITE_WAIT`.
async fn hold_async(
    path: &Path,
    wait: std::time::Duration,
) -> Result<zycode_harness::file_lock::HoldGuard, zycode_harness::file_lock::Busy> {
    use zycode_harness::file_lock::{POLL, try_hold};
    let deadline = std::time::Instant::now() + wait;
    loop {
        match try_hold(path) {
            Ok(guard) => return Ok(guard),
            Err(busy) if std::time::Instant::now() >= deadline => return Err(busy),
            Err(_) => tokio::time::sleep(POLL).await,
        }
    }
}

/// The answer to a request that would write a session another process is writing (X11;
/// `session_in_use_error` of `agent.py`).
pub fn session_in_use_error(holder: Option<&Map<String, Value>>) -> RpcError {
    let mut shown = Map::new();
    if let Some(holder) = holder {
        for key in ["client", "pid", "since"] {
            if let Some(value) = holder.get(key) {
                shown.insert(key.into(), value.clone());
            }
        }
    }
    let who = zycode_harness::file_lock::describe_holder(Some(&shown));
    let message = format!(
        "This chat is in use in another zycode process{who}: one process writes a chat at a time. Try again when its turn there has ended."
    );
    let mut data = json!({"reason": "session_in_use", "message": message});
    if !shown.is_empty() {
        data["holder"] = Value::Object(shown);
    }
    RpcError {
        code: -32602,
        message,
        data: Some(data),
    }
}

/// A failed write of the session file as an answer: `session_in_use` when another process holds
/// the file, else an internal error that says the chat was not saved.
fn write_error(session_id: &str, error: &zycode_harness::SessionError) -> RpcError {
    if let zycode_harness::SessionError::Busy(busy) = error {
        return session_in_use_error(busy.holder.as_ref());
    }
    tracing::warn!(%error, session = %session_id, "could not write the session file");
    RpcError::internal(format!("This chat could not be saved: {error}"))
}

/// The answer when the lines that another process wrote cannot be taken in (a damaged line).
fn read_error(session_id: &str, error: &zycode_harness::SessionError) -> RpcError {
    tracing::warn!(%error, session = %session_id, "could not read what another process wrote");
    RpcError::internal(format!("This chat could not be read: {error}"))
}

/// `config_notes_message` of `auto_mode.py`.
pub fn config_notes_message(notes: &[String]) -> String {
    let mut lines = vec!["Settings in agent.toml that are not used:".to_string()];
    lines.extend(notes.iter().map(|n| format!("- {n}")));
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::literal_compact;

    /// The answers of `_LITERAL_COMPACT_RE` and `.strip()` in `pi-python` on the same texts.
    #[test]
    fn a_literal_compact_is_read_as_python_reads_it() {
        let some = |s: &str| Some(Some(s.to_string()));
        let cases: [(&str, Option<Option<String>>); 11] = [
            ("/compact", Some(None)),
            ("/compactx", None),
            (" /Compact  a b ", some("a b")),
            ("/compact\n", Some(None)),
            ("/compact\u{1f}foo", some("foo")),
            ("x /compact", None),
            ("/compact\u{a0}foo\nbar", some("foo\nbar")),
            ("\u{2003}/COMPACT", Some(None)),
            ("/compact \u{200b}", some("\u{200b}")),
            ("/ compact", None),
            ("/compact\u{212a}", None),
        ];
        for (text, want) in cases {
            assert_eq!(literal_compact(text), want, "{text:?}");
        }
    }
}
