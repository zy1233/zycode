//! The `task` tool: give one job to one sub-agent and get one answer back
//! (`pi_dynamic_workflows/task_tool.py` and `subagent.py`, phase M1 of
//! `docs/specs/2026-12-18-multi-agent-design.md`).
//!
//! A sub-agent is a new agent loop in the same process, with no history: the session's model
//! (or the model of a tier or of its definition, on the session's provider only), the coding
//! tools of its definition, and its own system prompt. Each of its tool calls goes through the
//! session's gate ([`SubagentHost::gate`]) with the sub-agent's working folder as the origin,
//! and the calls run one at a time, so that a verdict that looks at files is never given before
//! an earlier call has changed them. A call of the sub-agent has its own id for the gate
//! (`subagent-<8 hex>:<id>`): the ids of a model repeat across runs, and a permission prompt
//! and the limits of a `bash` call are keyed by id.
//!
//! While the sub-agent runs, the tool sends one short line for each of its tool calls as a
//! partial result (section 5.5). The answer is cut to the limits of `bash` output. With
//! `isolation`, the sub-agent works in a temporary git worktree, and its changes are applied
//! back when it finishes; that runs `git`, so it needs a trusted project.
//!
//! The tool declares no annotations (option (b) of decision D2): the sub-agent can write files
//! and run commands, so in `ask` mode the user is asked before each `task` call, and Auto asks
//! too.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use zycode_core::agent_loop::{
    AgentContext, AgentLoopConfig, BeforeToolCallContext, BeforeToolCallResult, LoopHooks,
    run_agent_loop,
};
use zycode_core::sync::LockExt as _;
use zycode_core::tool::UpdateSink;
use zycode_core::{
    AgentEvent, AgentEventKind, AgentTool, AssistantMessage, EventSink, ExecutionMode, Message,
    Model, StopReason, StreamFn, ThinkingLevel, ToolAnnotations, ToolRef, ToolResult, UserMessage,
};
use zycode_protocol::ApprovalOrigin;
use zycode_safety::pydantic::{DefaultValue, Field, Kind, Model as Params};
use zycode_tools::LimitsForCall;
use zycode_tools::truncate::{DEFAULT_MAX_BYTES, DEFAULT_MAX_LINES, format_size, truncate_head};

use crate::agents::{AgentDefinition, AgentDefinitions};

pub const NAME: &str = "task";
pub const SNIPPET: &str = "Give one self-contained job to a sub-agent and get its answer back";
/// `TASK_GUIDELINE` of `task_tool.py` without its last sentence, which names the tool `workflow`:
/// `pi-rust` has no such tool.
pub const GUIDELINE: &str = "The `task` tool gives one self-contained job to one sub-agent, which has its own context and the coding tools, and returns only its final answer. Use it when the job needs many reads or searches whose output you do not need to keep (for example 'find every place that writes the session file and list them'). The sub-agent does not see this conversation: put every fact it needs in `prompt`, and say what its answer must contain. Do not use it for one read or one search; do those yourself.";

/// The system prompt of a sub-agent whose definition has none (the default of a harness).
const DEFAULT_SUBAGENT_PROMPT: &str = "You are a helpful assistant.";

const TIERS: &[&str] = &["small", "medium", "big"];

/// `TaskParams` of `task_tool.py`.
pub static TASK_PARAMS: Params = Params {
    name: "TaskParams",
    fields: &[
        Field::required("description", Kind::Str).length(Some(1), Some(120)),
        Field::required("prompt", Kind::Str).length(Some(1), None),
        Field::optional("agent", Kind::Str),
        Field::optional("tier", Kind::Literal(TIERS)),
        Field::with_default("isolation", Kind::Bool, DefaultValue::Bool(false)),
    ],
};

/// The partial result shows the last lines only: a long run would otherwise send a long list
/// again for each new call.
pub const MAX_PROGRESS_LINES: usize = 20;
const PROGRESS_ARG_KEYS: [&str; 6] = ["command", "path", "pattern", "file_path", "query", "url"];
const MAX_PROGRESS_ARG_CHARS: usize = 80;

/// One call of a sub-agent, for the session's gate.
pub struct SubagentCall<'a> {
    /// The id for the gate: `subagent-<8 hex>:<id of the model>`.
    pub id: &'a str,
    pub name: &'a str,
    pub args: &'a Value,
    pub annotations: Option<ToolAnnotations>,
    /// Whether the tool is a built-in one (every tool of a sub-agent is).
    pub builtin: bool,
    /// The sub-agent's working folder (the worktree with `isolation`).
    pub cwd: &'a str,
    /// Optional runtime-assigned X16 origin attribution (`actor`, `taskId`, `parentToolCallId`).
    pub origin: Option<&'a ApprovalOrigin>,
}

/// What a sub-agent needs of the session that runs the `task` call.
#[async_trait]
pub trait SubagentHost: Send + Sync {
    /// The session's project folder, as an absolute path.
    fn cwd(&self) -> PathBuf;
    /// Whether the user trusts the project (rule of `isolation`).
    fn trusted(&self) -> bool;
    /// The session's model (with no thinking), its stream function and its key.
    fn session_model(&self) -> (Model, Arc<dyn StreamFn>, Option<String>);
    /// The limits of the `bash` calls that the gate let through, by gate id.
    fn limits_for_call(&self) -> LimitsForCall;
    /// The seconds that a `bash` command of a sub-agent may run when nothing else limits it
    /// (`[bash] timeout_seconds`); `None`: no limit.
    fn bash_timeout_seconds(&self) -> Option<f64>;
    /// What the session adds to the environment of each `bash` command (the PDD Kit bridge);
    /// a sub-agent's commands get the same. `None`: nothing.
    fn session_env(&self) -> Option<zycode_tools::SessionEnvHandle> {
        None
    }
    /// The session's permission check for one call of a sub-agent. `None`: it may run.
    async fn gate(
        &self,
        call: SubagentCall<'_>,
        signal: &CancellationToken,
    ) -> Option<BeforeToolCallResult>;
}

/// Called with the name and the arguments of each tool call of a sub-agent as it starts (the
/// `on_tool_start` of `HarnessSubagentExecutor.run_agent`).
pub(crate) type ToolStartHook = Arc<dyn Fn(&str, &Value) + Send + Sync>;

/// Called with selected live agent events of a sub-agent (ACP X16).
pub(crate) type SubagentEventHook = Arc<dyn Fn(&AgentEvent) + Send + Sync>;

/// One short line for one tool call of a sub-agent: its name and its main argument.
pub fn progress_line(tool_name: &str, args: &Value) -> String {
    let mut summary = String::new();
    if let Some(map) = args.as_object() {
        let main = PROGRESS_ARG_KEYS.iter().find_map(|key| {
            map.get(*key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|v| !v.is_empty())
        });
        summary = match main {
            Some(value) => value.to_string(),
            None => zycode_safety::pyjson::dumps_unsorted(args),
        };
    }
    let summary = summary.split_whitespace().collect::<Vec<_>>().join(" ");
    let summary = if summary.chars().count() > MAX_PROGRESS_ARG_CHARS {
        let kept: String = summary.chars().take(MAX_PROGRESS_ARG_CHARS - 3).collect();
        format!("{kept}...")
    } else {
        summary
    };
    format!("{tool_name} {summary}").trim_end().to_string()
}

/// A time for a result block: seconds with one decimal (`12.3 s`), as `pi-python`.
pub(crate) fn block_seconds(ms: u64) -> String {
    format!("{:.1} s", ms as f64 / 1000.0)
}

/// A cell of a result block: one line of at most `BLOCK_MAX_CELL_CHARS` characters (X15).
pub(crate) fn block_cell(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let max = zycode_protocol::BLOCK_MAX_CELL_CHARS;
    if text.chars().count() <= max {
        return text;
    }
    let kept: String = text.chars().take(max - 3).collect();
    format!("{kept}...")
}

/// The `facts` block of a finished `task` (X15): the agent, the model, the tool calls, the
/// tokens, the cost (when there is one) and the time. `pi-python` makes the same block.
pub(crate) fn task_facts(
    agent: &str,
    model: Option<&str>,
    tool_calls: Option<u64>,
    usage: &Value,
    tokens_used: u64,
    duration_ms: u64,
) -> Value {
    let mut items = vec![json!({"label": "Agent", "value": block_cell(agent)})];
    if let Some(model) = model.filter(|m| !m.is_empty()) {
        items.push(json!({"label": "Model", "value": block_cell(model)}));
    }
    if let Some(n) = tool_calls {
        items.push(json!({"label": "Tool calls", "value": n.to_string()}));
    }
    items.push(json!({"label": "Tokens", "value": tokens_used.to_string()}));
    let cost = usage
        .get("costTotal")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    if cost > 0.0 {
        items.push(json!({"label": "Cost", "value": format!("${cost:.4}")}));
    }
    items.push(json!({"label": "Time", "value": block_seconds(duration_ms)}));
    json!({"kind": "facts", "title": "Sub-agent", "items": items})
}

/// The text of the partial result: the last [`MAX_PROGRESS_LINES`] lines, after a count of the
/// ones left out.
fn progress_text(lines: &[String]) -> String {
    let start = lines.len().saturating_sub(MAX_PROGRESS_LINES);
    let shown = lines[start..].join("\n");
    if start > 0 {
        format!("[{start} earlier tool calls]\n{shown}")
    } else {
        shown
    }
}

/// The answer, cut to the limits of `bash` output (decision D5, proposal). The start is kept,
/// with a note on how much was left out.
pub(crate) fn cut(text: &str) -> (String, Option<Value>) {
    let cut = truncate_head(text, DEFAULT_MAX_LINES, DEFAULT_MAX_BYTES);
    if !cut.truncated {
        return (text.to_string(), None);
    }
    let note = format!(
        "\n\n[The sub-agent's answer was cut: {} of {} lines ({} of {}) are shown. Ask for a shorter answer if you need the rest.]",
        cut.output_lines,
        cut.total_lines,
        format_size(cut.output_bytes),
        format_size(cut.total_bytes)
    );
    let mut details = cut.to_json();
    if let Some(map) = details.as_object_mut() {
        map.remove("content");
    }
    (format!("{}{note}", cut.content), Some(details))
}

fn refusal(text: impl Into<String>, extra: Value) -> ToolResult {
    let mut details = json!({"refused": true});
    if let (Some(map), Some(more)) = (details.as_object_mut(), extra.as_object()) {
        map.extend(more.clone());
    }
    ToolResult::text(text).with_details(details)
}

/// Built-in tier defaults, keyed by the session's provider (`model_routing.py`). A default
/// names only a model of the provider it is keyed under: a tier never moves a sub-agent to a
/// vendor the user has not configured.
fn resolve_tier(tier: &str, provider: &str) -> Option<&'static str> {
    if !provider.eq_ignore_ascii_case("anthropic") {
        return None;
    }
    Some(match tier {
        "small" | "medium" => "anthropic/claude-sonnet-4-20250514",
        "big" => "anthropic/claude-opus-4-20250514",
        _ => return None,
    })
}

/// `_parse_model_id`: `provider/id` or a bare id (the session's provider). The endpoint goes
/// with the provider; what belongs to one model (images, reasoning, the thinking format) is
/// kept only for the same model.
fn parse_model_id(model_id: &str, parent: &Model) -> Model {
    let (provider, name) = match model_id.split_once('/') {
        Some((provider, name)) => (provider.to_string(), name.to_string()),
        None => (parent.provider.clone(), model_id.to_string()),
    };
    let same_provider = provider.to_lowercase() == parent.provider.to_lowercase();
    let same_model = same_provider && name == parent.model_id;
    let mut model = Model::new(
        if same_provider {
            parent.provider.clone()
        } else {
            provider
        },
        name,
    );
    model.api = parent.api.clone();
    model.context_window = parent.context_window;
    model.base_url = if same_provider {
        parent.base_url.clone()
    } else {
        None
    };
    model.thinking_format = if same_model {
        parent.thinking_format
    } else {
        None
    };
    model.replay_reasoning = if same_model {
        parent.replay_reasoning
    } else {
        None
    };
    model
}

/// Rule R3: a definition's `model` may name only the session's provider (or no provider).
fn model_refusal(model: &str, parent_provider: &str) -> Option<String> {
    let (provider, _) = model.split_once('/')?;
    if provider.to_lowercase() == parent_provider.to_lowercase() {
        return None;
    }
    Some(format!(
        "The task was not run: the sub-agent definition names the model {}, whose provider is not the session's provider ({parent_provider}). A sub-agent uses only the session's provider; give a model id without a provider, or a tier.",
        py_repr(model)
    ))
}

/// Python's `repr` of a `str` (the quotes it picks; the escapes of the usual characters).
fn py_repr(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::from(quote);
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

/// The `task` tool of one turn.
pub struct TaskTool {
    host: Arc<dyn SubagentHost>,
    definitions: Arc<AgentDefinitions>,
}

impl TaskTool {
    pub fn new(host: Arc<dyn SubagentHost>, definitions: Arc<AgentDefinitions>) -> Self {
        Self { host, definitions }
    }
}

#[async_trait]
impl AgentTool for TaskTool {
    fn name(&self) -> &str {
        NAME
    }
    fn label(&self) -> &str {
        "Task"
    }
    fn description(&self) -> &str {
        "Give one self-contained job to a sub-agent with its own context and the coding tools. Returns the sub-agent's final answer."
    }
    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "description": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": 120,
                    "description": "Three to eight words that say what the sub-agent does (shown to the user).",
                },
                "prompt": {
                    "type": "string",
                    "minLength": 1,
                    "description": "The complete job for the sub-agent. It does not see this conversation, so give every fact, path and constraint it needs, and say what its answer must contain.",
                },
                "agent": {
                    "type": ["string", "null"],
                    "description": "The name of a sub-agent definition (see the list in the guidelines). Leave it out for `general`, which has all the coding tools.",
                },
                "tier": {
                    "type": ["string", "null"],
                    "enum": ["small", "medium", "big", null],
                    "description": "Cost tier of the sub-agent's model. Leave it out to use the tier or model of the definition, or else the session's model.",
                },
                "isolation": {
                    "type": "boolean",
                    "default": false,
                    "description": "Run the sub-agent in a temporary git worktree; its changes are applied back when it finishes. Requires a git repository and a trusted project; in a project that is not trusted the call is refused.",
                },
            },
            "required": ["description", "prompt"],
        })
    }
    fn validate_arguments(&self, args: Value) -> Result<Value, String> {
        TASK_PARAMS.validate(&args)
    }
    async fn execute(
        &self,
        _tool_call_id: &str,
        args: Value,
        signal: CancellationToken,
        on_update: UpdateSink,
    ) -> Result<ToolResult, String> {
        let description = args["description"].as_str().unwrap_or_default().to_string();
        let prompt = args["prompt"].as_str().unwrap_or_default().to_string();
        let agent_name = args["agent"].as_str().unwrap_or("general").to_string();
        let param_tier = args["tier"].as_str().map(str::to_string);
        let isolation = args["isolation"].as_bool().unwrap_or(false);

        let Some(definition) = self.definitions.get(&agent_name).cloned() else {
            let names: Vec<&str> = self.definitions.keys().map(String::as_str).collect();
            return Ok(refusal(
                format!(
                    "The task was not run: there is no sub-agent definition {}. The definitions are: {}.",
                    py_repr(&agent_name),
                    names.join(", ")
                ),
                json!({"agent": agent_name}),
            ));
        };
        let tier = param_tier.clone().or_else(|| {
            definition
                .model
                .is_none()
                .then(|| definition.tier.clone())
                .flatten()
        });
        let model_name = if param_tier.is_some() {
            None
        } else {
            definition.model.clone()
        };
        let (parent_model, stream_fn, api_key) = self.host.session_model();
        if let Some(model) = &model_name
            && let Some(text) = model_refusal(model, &parent_model.provider)
        {
            return Ok(refusal(text, json!({"agent": agent_name})));
        }
        if isolation && !self.host.trusted() {
            return Ok(refusal(
                "The task was not run: `isolation` is refused because this project is not trusted. Isolation makes a git worktree, and git runs the hooks and programs that the repository names. Run the task without isolation, or ask the user to trust the project.",
                json!({}),
            ));
        }
        if signal.is_cancelled() {
            return Ok(
                ToolResult::text("The task was cancelled before it started.")
                    .with_details(json!({"cancelled": true, "description": description})),
            );
        }

        let effective_model = match (&model_name, &tier) {
            (Some(model), _) => parse_model_id(model, &parent_model),
            (None, Some(tier)) => match resolve_tier(tier, &parent_model.provider) {
                Some(id) => parse_model_id(id, &parent_model),
                None => parent_model.clone(),
            },
            (None, None) => parent_model.clone(),
        };
        let run = SubagentRun {
            host: self.host.clone(),
            model: effective_model,
            stream_fn,
            api_key,
            definition,
            description: description.clone(),
            on_update,
            on_tool: None,
            on_event: None,
            origin: None,
            local_tools: Vec::new(),
            timeout: None,
        };
        let outcome = run.run(&prompt, isolation, &signal).await;
        if signal.is_cancelled() {
            return Ok(
                ToolResult::text("The task was cancelled; the sub-agent stopped.")
                    .with_details(json!({"cancelled": true, "description": description})),
            );
        }
        let mut details = json!({
            "description": description,
            "agent": agent_name,
            "tier": tier,
            "model": outcome.model,
            "toolCalls": outcome.tool_calls,
            "usage": outcome.usage,
            "tokensUsed": outcome.tokens_used,
            "durationMs": outcome.duration_ms,
            "error": outcome.error,
            "blocks": [task_facts(
                &agent_name,
                outcome.model.as_deref(),
                Some(outcome.tool_calls as u64),
                &outcome.usage,
                outcome.tokens_used,
                outcome.duration_ms,
            )],
        });
        if let Some(error) = &outcome.error {
            return Ok(
                ToolResult::text(format!("The sub-agent failed: {error}")).with_details(details)
            );
        }
        let (mut text, truncation) = cut(&outcome.text);
        if let (Some(truncation), Some(map)) = (truncation, details.as_object_mut()) {
            map.insert("truncation".into(), truncation);
        }
        if text.is_empty() {
            text = "The sub-agent finished with no text in its answer.".into();
        }
        Ok(ToolResult::text(text).with_details(details))
    }
}

/// What one sub-agent run came to.
pub(crate) struct RunOutcome {
    pub(crate) text: String,
    pub(crate) error: Option<String>,
    pub(crate) model: Option<String>,
    pub(crate) usage: Value,
    pub(crate) tokens_used: u64,
    pub(crate) tool_calls: usize,
    pub(crate) duration_ms: u64,
}

/// One sub-agent run (`HarnessSubagentExecutor.run_agent`), for `task` and `swarm`.
pub(crate) struct SubagentRun {
    pub(crate) host: Arc<dyn SubagentHost>,
    pub(crate) model: Model,
    pub(crate) stream_fn: Arc<dyn StreamFn>,
    pub(crate) api_key: Option<String>,
    pub(crate) definition: AgentDefinition,
    pub(crate) description: String,
    pub(crate) on_update: UpdateSink,
    /// When set, called for each tool call in place of the progress lines of `task`.
    pub(crate) on_tool: Option<ToolStartHook>,
    /// When set, receives selected live agent events for X16 streaming.
    pub(crate) on_event: Option<SubagentEventHook>,
    /// Optional runtime-assigned X16 origin attribution for permission prompts.
    pub(crate) origin: Option<ApprovalOrigin>,
    /// More tools that touch no file, no command and no network (the `board` of `swarm`):
    /// their calls do not go through the gate, because there is nothing on the machine for it
    /// to judge. A name of another tool is refused (the run ends with an error).
    pub(crate) local_tools: Vec<ToolRef>,
    /// The limit of the run (`timeout_ms`): past it the run ends with the error `timeout`.
    pub(crate) timeout: Option<Duration>,
}

impl SubagentRun {
    pub(crate) async fn run(
        self,
        prompt: &str,
        isolation: bool,
        signal: &CancellationToken,
    ) -> RunOutcome {
        let start = Instant::now();
        let elapsed =
            |start: Instant| u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
        let source = self.host.cwd();
        let mut worktree = None;
        let cwd = if isolation {
            match Worktree::create(&source).await {
                Ok(created) => {
                    let path = created.path.clone();
                    worktree = Some(created);
                    path
                }
                Err(error) => {
                    tracing::warn!("Worktree creation failed: cannot guarantee isolation");
                    return RunOutcome {
                        text: String::new(),
                        error: Some(format!("worktree creation failed: {error}")),
                        model: None,
                        usage: Value::Null,
                        tokens_used: 0,
                        tool_calls: 0,
                        duration_ms: elapsed(start),
                    };
                }
            }
        } else {
            source.clone()
        };
        let mut outcome = self.run_in(prompt, &cwd, signal).await;
        if let Some(worktree) = worktree {
            // Only an answer's changes are applied; the worktree goes with the call, whatever
            // ended it.
            if outcome.error.is_none()
                && !signal.is_cancelled()
                && let Err(error) = worktree.apply_changes(&source).await
            {
                tracing::warn!(
                    "Worktree apply_changes failed for {}: changes may be lost ({error})",
                    worktree.path.display()
                );
            }
            worktree.remove(&source).await;
        }
        outcome.duration_ms = elapsed(start);
        outcome
    }

    async fn run_in(&self, prompt: &str, cwd: &Path, signal: &CancellationToken) -> RunOutcome {
        let run_id = format!(
            "subagent-{}",
            &uuid::Uuid::new_v4().simple().to_string()[..8]
        );
        let parent_limits = self.host.limits_for_call();
        let prefix = run_id.clone();
        let limits: LimitsForCall =
            Arc::new(move |id: &str| parent_limits(&format!("{prefix}:{id}")));
        let bash = zycode_tools::BashOptions {
            limits_for_call: Some(limits),
            session_env: self.host.session_env(),
            default_timeout_seconds: self.host.bash_timeout_seconds(),
        };
        let mut tools: Vec<ToolRef> = zycode_tools::coding_tools_with_options(cwd, bash);
        let coding: Vec<String> = tools.iter().map(|t| t.name().to_string()).collect();
        if let Some(allowed) = &self.definition.tools {
            tools.retain(|t| allowed.iter().any(|a| a == t.name()));
        }
        let mut local_names: Vec<String> = Vec::new();
        for tool in &self.local_tools {
            let name = tool.name().to_string();
            if coding.contains(&name) || local_names.contains(&name) {
                return RunOutcome {
                    text: String::new(),
                    error: Some(format!("local tool '{name}' has the name of another tool")),
                    model: None,
                    usage: Value::Null,
                    tokens_used: 0,
                    tool_calls: 0,
                    duration_ms: 0,
                };
            }
            local_names.push(name);
            tools.push(tool.clone());
        }
        let cwd_text = cwd.to_string_lossy().into_owned();
        let context = AgentContext {
            system_prompt: self
                .definition
                .system_prompt
                .clone()
                .unwrap_or_else(|| DEFAULT_SUBAGENT_PROMPT.into()),
            messages: Vec::new(),
            tools,
        };
        let mut config = AgentLoopConfig::new(self.model.clone(), self.stream_fn.clone());
        config.thinking_level = Some(ThinkingLevel::Off);
        config.api_key = self.api_key.clone();
        // The gate judges a call by the files as they are when it is asked: in parallel it
        // would be asked about every call of one message before any of them ran.
        config.tool_execution = ExecutionMode::Sequential;
        config.hooks = Arc::new(GateHooks {
            host: self.host.clone(),
            run_id,
            cwd: cwd_text,
            local_names,
            origin: self.origin.clone(),
        });
        let sink = SubagentSink {
            progress: Mutex::new(Vec::new()),
            totals: Mutex::new(Totals::default()),
            last: Mutex::new(None),
            on_update: self.on_update.clone(),
            on_tool: self.on_tool.clone(),
            on_event: self.on_event.clone(),
            description: self.description.clone(),
        };
        let user = Message::User(UserMessage::text(prompt));
        let run = run_agent_loop(vec![user], &context, &config, &sink, signal.clone());
        let mut timed_out = false;
        let result = match self.timeout {
            None => run.await,
            Some(limit) => match tokio::time::timeout(limit, run).await {
                Ok(result) => result,
                Err(_) => {
                    timed_out = true;
                    Ok(Vec::new())
                }
            },
        };
        let model_name = format!("{}/{}", self.model.provider, self.model.model_id);
        let totals = sink.totals.lock_ignore_poison().clone();
        let tool_calls = sink.progress.lock_ignore_poison().len();
        let last = sink.last.lock_ignore_poison().take();
        let error = match (&result, &last) {
            _ if timed_out => Some("timeout".to_string()),
            (Err(error), _) => Some(error.to_string()),
            (Ok(_), Some(message)) if message.stop_reason == StopReason::Error => Some(
                message
                    .error_message
                    .clone()
                    .unwrap_or_else(|| "the model call failed".into()),
            ),
            _ => None,
        };
        RunOutcome {
            text: last
                .as_ref()
                .map(AssistantMessage::text)
                .unwrap_or_default(),
            error,
            model: Some(model_name),
            usage: totals.to_json(),
            tokens_used: totals.input + totals.output,
            tool_calls,
            duration_ms: 0,
        }
    }
}

/// The usage of one sub-agent run: the sum over its assistant messages (each one was billed).
#[derive(Debug, Clone, Default)]
struct Totals {
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
    total_tokens: u64,
    reasoning_tokens: u64,
    cost_total: f64,
}

impl Totals {
    fn to_json(&self) -> Value {
        json!({
            "input": self.input,
            "output": self.output,
            "cacheRead": self.cache_read,
            "cacheWrite": self.cache_write,
            "totalTokens": self.total_tokens,
            "reasoningTokens": self.reasoning_tokens,
            "costTotal": self.cost_total,
        })
    }
}

struct SubagentSink {
    progress: Mutex<Vec<String>>,
    totals: Mutex<Totals>,
    last: Mutex<Option<AssistantMessage>>,
    on_update: UpdateSink,
    on_tool: Option<ToolStartHook>,
    on_event: Option<SubagentEventHook>,
    description: String,
}

#[async_trait]
impl EventSink for SubagentSink {
    async fn emit(&self, event: AgentEvent) {
        if let Some(hook) = &self.on_event
            && matches!(
                event.kind,
                AgentEventKind::MessageUpdate { .. }
                    | AgentEventKind::MessageEnd { .. }
                    | AgentEventKind::ToolExecutionStart { .. }
                    | AgentEventKind::ToolExecutionEnd { .. }
            )
        {
            hook(&event);
        }
        match event.kind {
            AgentEventKind::MessageEnd {
                message: Message::Assistant(message),
            } => {
                {
                    let usage = &message.usage;
                    let mut totals = self.totals.lock_ignore_poison();
                    totals.input += usage.input;
                    totals.output += usage.output;
                    totals.cache_read += usage.cache_read;
                    totals.cache_write += usage.cache_write;
                    totals.total_tokens += usage.total_tokens;
                    totals.reasoning_tokens += usage.reasoning_tokens;
                    totals.cost_total += usage.cost.total;
                }
                *self.last.lock_ignore_poison() = Some(message);
            }
            AgentEventKind::ToolExecutionStart {
                tool_name, args, ..
            } => {
                if let Some(hook) = &self.on_tool {
                    self.progress
                        .lock_ignore_poison()
                        .push(progress_line(&tool_name, &args));
                    hook(&tool_name, &args);
                    return;
                }
                let line = progress_line(&tool_name, &args);
                let (text, count) = {
                    let mut progress = self.progress.lock_ignore_poison();
                    progress.push(line.clone());
                    (progress_text(&progress), progress.len())
                };
                // X14: the card of the call, beside the text lines.
                let card = json!({
                    "kind": "task",
                    "description": self.description,
                    "toolCalls": count,
                    "last": line,
                });
                (self.on_update)(ToolResult::text(text).with_details(json!({
                    "description": self.description,
                    "toolCalls": count,
                    "progress": card,
                })));
            }
            _ => {}
        }
    }
}

/// Every tool call of a sub-agent goes through the session's gate.
struct GateHooks {
    host: Arc<dyn SubagentHost>,
    run_id: String,
    cwd: String,
    /// The run's local tools (`SubagentRun::local_tools`): not judged.
    local_names: Vec<String>,
    origin: Option<ApprovalOrigin>,
}

#[async_trait]
impl LoopHooks for GateHooks {
    async fn before_tool_call(
        &self,
        ctx: BeforeToolCallContext<'_>,
        signal: &CancellationToken,
    ) -> Option<BeforeToolCallResult> {
        let name = ctx.tool_call.name.as_str();
        if self.local_names.iter().any(|n| n == name) {
            return None;
        }
        let tool = ctx.context.tools.iter().find(|t| t.name() == name);
        let id = format!("{}:{}", self.run_id, ctx.tool_call.id);
        self.host
            .gate(
                SubagentCall {
                    id: &id,
                    name,
                    args: ctx.args,
                    annotations: tool.and_then(|t| t.annotations()),
                    builtin: tool.is_some(),
                    cwd: &self.cwd,
                    origin: self.origin.as_ref(),
                },
                signal,
            )
            .await
    }
}

// ------------------------------------------------------------------------ worktrees

/// A temporary linked worktree of the project (`worktree.py`). Only made for a trusted
/// project: every `git` here runs the programs that the repository's own configuration names.
struct Worktree {
    path: PathBuf,
}

async fn git(
    args: &[&str],
    cwd: &Path,
    stdin: Option<&[u8]>,
) -> Result<(bool, Vec<u8>, String), String> {
    use tokio::io::AsyncWriteExt as _;
    let mut command = tokio::process::Command::new("git");
    command
        .args(args)
        .current_dir(cwd)
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(zycode_tools::process::CREATE_NO_WINDOW);
    let mut child = command.spawn().map_err(|e| e.to_string())?;
    if let (Some(input), Some(mut pipe)) = (stdin, child.stdin.take()) {
        let input = input.to_vec();
        // Written from another task, so that a large patch cannot block on a full stdout pipe.
        tokio::spawn(async move {
            let _ = pipe.write_all(&input).await;
        });
    }
    let output = child.wait_with_output().await.map_err(|e| e.to_string())?;
    Ok((
        output.status.success(),
        output.stdout,
        String::from_utf8_lossy(&output.stderr).trim().to_string(),
    ))
}

impl Worktree {
    async fn create(source: &Path) -> Result<Self, String> {
        let tag = &uuid::Uuid::new_v4().simple().to_string()[..12];
        let path = std::env::temp_dir().join(format!("pi-wt-{tag}"));
        let path_text = path.to_string_lossy().into_owned();
        let (ok, _, err) = git(
            &["worktree", "add", "--detach", &path_text, "HEAD"],
            source,
            None,
        )
        .await?;
        if !ok {
            return Err(format!("git worktree add failed: {err}"));
        }
        let worktree = Self { path };
        worktree.apply_snapshot(source).await;
        Ok(worktree)
    }

    /// Copy the staged and unstaged changes of the source into the worktree, then make a
    /// baseline commit, so that the diff at the end holds the sub-agent's changes only.
    async fn apply_snapshot(&self, source: &Path) {
        let unstaged = git(&["diff", "--binary", "HEAD"], source, None)
            .await
            .map(|(_, out, _)| out)
            .unwrap_or_default();
        if !unstaged.trim_ascii().is_empty() {
            match git(&["apply", "--allow-empty"], &self.path, Some(&unstaged)).await {
                Ok((true, _, _)) => {}
                Ok((false, _, err)) | Err(err) => {
                    tracing::warn!("Snapshot unstaged apply failed: {err}")
                }
            }
        }
        let staged = git(&["diff", "--binary", "--cached", "HEAD"], source, None)
            .await
            .map(|(_, out, _)| out)
            .unwrap_or_default();
        if !staged.trim_ascii().is_empty() {
            match git(
                &["apply", "--cached", "--allow-empty"],
                &self.path,
                Some(&staged),
            )
            .await
            {
                Ok((true, _, _)) => {}
                Ok((false, _, err)) | Err(err) => {
                    tracing::warn!("Snapshot staged apply failed: {err}")
                }
            }
        }
        if !unstaged.trim_ascii().is_empty() || !staged.trim_ascii().is_empty() {
            let _ = git(&["add", "-A"], &self.path, None).await;
            let _ = git(
                &[
                    "-c",
                    "user.email=pi@local",
                    "-c",
                    "user.name=pi",
                    "commit",
                    "--allow-empty",
                    "-m",
                    "pi-snapshot-baseline",
                ],
                &self.path,
                None,
            )
            .await;
        }
    }

    /// The sub-agent's changes, as a patch (bytes: never decoded), applied to the source.
    async fn apply_changes(&self, source: &Path) -> Result<(), String> {
        let (ok, _, err) = git(&["add", "-A"], &self.path, None).await?;
        if !ok {
            return Err(format!("git add failed: {err}"));
        }
        let (ok, diff, err) =
            git(&["diff", "--binary", "--cached", "HEAD"], &self.path, None).await?;
        if !ok {
            return Err(format!("git diff failed: {err}"));
        }
        if diff.trim_ascii().is_empty() {
            return Ok(());
        }
        let (ok, _, err) = git(&["apply", "--allow-empty"], source, Some(&diff)).await?;
        if !ok {
            return Err(format!("apply_changes failed: {err}"));
        }
        Ok(())
    }

    async fn remove(&self, source: &Path) {
        let path = self.path.to_string_lossy().into_owned();
        match git(&["worktree", "remove", "--force", &path], source, None).await {
            Ok((true, _, _)) => {}
            Ok((false, _, err)) | Err(err) => tracing::warn!("worktree remove failed: {err}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `isolation` with a real git repository: the worktree starts from the source's
    /// uncommitted changes, and only the sub-agent's changes come back.
    #[tokio::test]
    async fn a_worktree_gives_back_only_the_sub_agent_changes() {
        let repo = tempfile::tempdir().unwrap();
        let source = dunce::canonicalize(repo.path()).unwrap();
        let run = |args: &[&str]| {
            let status = std::process::Command::new("git")
                .args(["-c", "user.email=t@t", "-c", "user.name=t"])
                .args(args)
                .current_dir(&source)
                .output()
                .unwrap();
            assert!(status.status.success(), "{args:?}: {status:?}");
        };
        run(&["init", "-q"]);
        // Windows runners set core.autocrlf, which would turn LF into CRLF on checkout.
        run(&["config", "core.autocrlf", "false"]);
        std::fs::write(source.join("a.txt"), "one\n").unwrap();
        run(&["add", "a.txt"]);
        run(&["commit", "-q", "-m", "first"]);
        // An unstaged change of the user, which the sub-agent sees and must not give back.
        std::fs::write(source.join("a.txt"), "one\ntwo\n").unwrap();

        let worktree = Worktree::create(&source).await.unwrap();
        assert_eq!(
            std::fs::read_to_string(worktree.path.join("a.txt")).unwrap(),
            "one\ntwo\n"
        );
        std::fs::write(worktree.path.join("b.txt"), "new\n").unwrap();
        worktree.apply_changes(&source).await.unwrap();
        worktree.remove(&source).await;

        assert!(!worktree.path.exists());
        assert_eq!(
            std::fs::read_to_string(source.join("b.txt")).unwrap(),
            "new\n"
        );
        assert_eq!(
            std::fs::read_to_string(source.join("a.txt")).unwrap(),
            "one\ntwo\n"
        );
    }

    #[test]
    fn a_progress_line_names_the_tool_and_its_main_argument() {
        assert_eq!(
            progress_line("bash", &json!({"command": "  ls\n -la "})),
            "bash ls -la"
        );
        assert_eq!(
            progress_line("read", &json!({"path": "a.rs", "offset": 3})),
            "read a.rs"
        );
        assert_eq!(
            progress_line("edit", &json!({"edits": [], "x": "é"})),
            "edit {\"edits\": [], \"x\": \"é\"}"
        );
        assert_eq!(progress_line("ls", &json!({})), "ls {}");
        assert_eq!(progress_line("ls", &json!(null)), "ls");
        let long = "x".repeat(100);
        assert_eq!(
            progress_line("grep", &json!({"pattern": long})),
            format!("grep {}...", "x".repeat(77))
        );
        let lines: Vec<String> = (0..25).map(|i| format!("ls {i}")).collect();
        let text = progress_text(&lines);
        assert!(text.starts_with("[5 earlier tool calls]\nls 5\n"), "{text}");
        assert!(text.ends_with("ls 24"));
    }

    #[test]
    fn a_definition_model_of_another_provider_is_refused() {
        assert!(model_refusal("bare-id", "openai").is_none());
        assert!(model_refusal("OpenAI/x", "openai").is_none());
        assert_eq!(
            model_refusal("anthropic/x", "openai").unwrap(),
            "The task was not run: the sub-agent definition names the model 'anthropic/x', whose provider is not the session's provider (openai). A sub-agent uses only the session's provider; give a model id without a provider, or a tier."
        );
    }

    #[test]
    fn a_tier_names_a_model_of_the_session_provider_only() {
        assert_eq!(resolve_tier("big", "openai"), None);
        assert_eq!(
            resolve_tier("small", "Anthropic"),
            Some("anthropic/claude-sonnet-4-20250514")
        );
        let mut parent = Model::new("anthropic", "claude-x");
        parent.base_url = Some("https://gw".into());
        parent.reasoning = true;
        parent.supports_images = false;
        parent.replay_reasoning = Some(true);
        let model = parse_model_id("anthropic/claude-opus-4-20250514", &parent);
        assert_eq!(model.provider, "anthropic");
        assert_eq!(model.model_id, "claude-opus-4-20250514");
        assert_eq!(model.base_url.as_deref(), Some("https://gw"));
        assert!(!model.reasoning);
        assert!(model.supports_images);
        assert_eq!(model.replay_reasoning, None, "the endpoint decides");
        let same = parse_model_id("claude-x", &parent);
        assert_eq!(same.replay_reasoning, Some(true));
    }

    #[test]
    fn a_long_answer_is_cut_with_a_note() {
        let text = (0..2500)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let (shown, details) = cut(&text);
        assert!(
            shown.contains("[The sub-agent's answer was cut: 2000 of 2500 lines"),
            "{}",
            &shown[shown.len() - 200..]
        );
        let details = details.unwrap();
        assert_eq!(details["truncated"], true);
        assert!(details.get("content").is_none());
        assert_eq!(cut("short").0, "short");
    }
}
