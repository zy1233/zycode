//! Input/output types for the background-task / sub-agent task tools
//! (`task`, `get_task_output`, `wait_tasks`).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

// ───────────────────────────────────────────────────────────────────────────
// `task` (spawn) tool — Input
// ───────────────────────────────────────────────────────────────────────────

/// Input for the `task` tool — launches a subagent to handle a task
/// autonomously.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct TaskToolInput {
    /// The full task prompt for the subagent to execute.
    #[schemars(description = "The full task prompt for the subagent to execute.")]
    pub prompt: String,

    /// Short description of the task (3-5 words).
    #[schemars(description = "Short description of the task (3-5 words).")]
    pub description: String,

    /// Name of the subagent type to launch. Built-in types: "general-purpose",
    /// "explore", "plan". Additional user-defined types may also be available.
    #[schemars(
        description = "Name of the subagent type to launch. Built-in types: \"general-purpose\", \"explore\", \"plan\". Additional user-defined types may also be available."
    )]
    #[serde(default = "default_subagent_type")]
    pub subagent_type: String,

    /// Whether to run the subagent in the background.
    ///
    /// Returns immediately with a subagent_id. Use the task output tool to
    /// retrieve results. This is set to true by default.
    #[schemars(
        description = "Returns immediately with a subagent_id. Use the task output tool to \
            retrieve results. This is set to true by default."
    )]
    #[serde(
        default = "default_true",
        deserialize_with = "crate::serde_lenient::deserialize_lenient_bool"
    )]
    pub run_in_background: bool,

    /// Harness-internal only. Not advertised on the model-facing schema;
    /// JSON that still sends this key is ignored so a `general-purpose`
    /// child keeps its type's full toolset. Compat-harness adapters and
    /// role/definition defaults still set this in-process.
    #[schemars(skip)]
    #[serde(default, skip_deserializing, skip_serializing)]
    pub capability_mode: Option<SubagentCapabilityMode>,

    /// Isolation mode for the child's execution environment.
    #[schemars(
        description = "Isolation mode: \"none\" (default, shared workspace) or \"worktree\" \
            (isolated git worktree). Worktree mode prevents the child's edits from \
            affecting the parent workspace until explicitly merged."
    )]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isolation: Option<SubagentIsolationMode>,

    /// Resume a previous subagent's conversation instead of starting fresh.
    ///
    /// The new subagent inherits the source's raw transcript, tool state, and
    /// model. The system prompt and tool configuration are freshly rendered
    /// from the current agent definition. The new task prompt is appended as
    /// the next user message.
    ///
    /// The source subagent must be completed (not active or unknown) and
    /// belong to the same parent session.
    #[schemars(
        description = "Resume from a previously completed subagent's conversation. \
            Pass the subagent_id returned by a prior task call. The new subagent \
            continues the previous one's raw transcript with the new task prompt \
            appended. The source must be completed (not running), belong to the \
            current session, and use the same subagent_type."
    )]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_from: Option<String>,

    /// Explicit working directory for the subagent. When set, the child
    /// session operates in this directory instead of the parent's cwd.
    /// Mutually exclusive with `isolation: "worktree"` (both set the
    /// effective cwd — setting both is ambiguous).
    /// Path validation (exists, is a directory) happens at subagent launch
    /// time, not here.
    #[schemars(
        description = "Explicit working directory for the subagent. The path must exist and \
            be a directory. Mutually exclusive with isolation=\"worktree\". \
            Ignored when resume_from is set (the resumed child inherits \
            its source's cwd/worktree)."
    )]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,

    /// Optional model slug for this subagent.
    #[schemars(
        description = "Optional model slug for this agent. If provided, it must resolve to one \
            of the available model slugs. If omitted, the subagent uses the same model as the \
            parent agent. Do not pass if resume_from is set (prior model will be used). Only \
            choose an explicit model when the user directly requests it."
    )]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,

    /// Server-injected before execution. Becomes the subagent's session ID.
    #[schemars(skip)]
    #[serde(default)]
    pub task_id: Option<String>,
}

/// Default `subagent_type` for [`TaskToolInput`] when the caller omits it.
pub(crate) fn default_subagent_type() -> String {
    "general-purpose".to_string()
}



fn default_true() -> bool {
    true
}

/// Capability mode controlling which tool classes a child agent can use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum SubagentCapabilityMode {
    #[serde(
        alias = "readonly",
        alias = "readOnly",
        alias = "read_only",
        alias = "ReadOnly"
    )]
    ReadOnly,
    #[serde(
        alias = "readwrite",
        alias = "readWrite",
        alias = "read_write",
        alias = "ReadWrite"
    )]
    ReadWrite,
    #[serde(alias = "Execute", alias = "EXECUTE")]
    Execute,
    #[serde(alias = "All", alias = "ALL")]
    All,
}

impl SubagentCapabilityMode {}

/// Isolation mode for subagent execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum SubagentIsolationMode {
    #[default]
    #[serde(alias = "None")]
    None,
    #[serde(alias = "Worktree", alias = "work_tree", alias = "work-tree")]
    Worktree,
}

impl SubagentIsolationMode {}

// ───────────────────────────────────────────────────────────────────────────
// `task` (spawn) tool — Output
// ───────────────────────────────────────────────────────────────────────────

/// Structured completion output from a subagent (`task` tool).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubagentCompletedOutput {
    pub output: String,
    pub subagent_id: String,
    pub subagent_type: String,
    pub tool_calls: u32,
    pub turns: u32,
    pub duration_ms: u64,
    pub worktree_path: Option<String>,
    /// Persona used by this subagent, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persona: Option<String>,
    /// The `subagent_id` to pass as `resume_from` to continue this subagent.
    /// Always equals `subagent_id` — provided as a convenience so programmatic
    /// consumers can extract the resume handle without parsing text.
    pub resume_from_hint: String,
    /// If the subagent used a persona, the persona name to pass when resuming.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persona_hint: Option<String>,
}

impl SubagentCompletedOutput {}














/// Input for the `get_task_output` tool.
#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
pub struct TaskOutputToolInput {
    /// Task IDs to query. Pass one or more; a single task is a one-element list.
    ///
    /// Lenient on the wire (invisible to the advertised schema — schemars
    /// ignores serde aliases and custom deserializers): also accepts the
    /// singular `task_id` key and a bare string/number instead of an array.
    /// Models frequently mirror `kill_task`'s singular `task_id` here (in
    /// soak rollouts 3 of 4 organic calls did) and previously hard-failed
    /// with "Provide a non-empty task_ids list", after which they abandoned
    /// the background-task workflow for shell polling.
    #[schemars(
        description = "Task IDs to get output from. Pass one or more; for a single task use a one-element array. With a positive timeout_ms, multiple ids wait until all complete. Omit timeout_ms or pass 0 for a non-blocking snapshot."
    )]
    #[serde(
        default,
        alias = "task_id",
        deserialize_with = "crate::serde_lenient::deserialize_lenient_string_list"
    )]
    pub task_ids: Vec<String>,

    /// When set and positive, wait up to this many milliseconds; omit or `0` polls.
    ///
    /// `{max_wait_ms}` is resolved at finalize from the session's wait ceiling,
    /// which also pins it as the schema `maximum` — the tool description cannot
    /// carry the bound alone, since randomization may replace it wholesale.
    #[schemars(
        description = "Max wait time in milliseconds, up to {max_wait_ms}. A positive value waits for completion; omit or pass 0 for a non-blocking status poll."
    )]
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}


impl TaskOutputToolInput {}







/// Output from the `get_task_output` tool.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub enum TaskOutputOutput {
    Result(TaskOutputResult),
    TaskNotFound(String),
    MultiResult(MultiTaskOutputResult),
}

/// Successful result from the `get_task_output` tool.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct TaskOutputResult {
    pub task_id: String,
    pub command: String,
    pub status: String,
    pub exit_code: Option<i32>,
    /// Wall-clock start time (ISO 8601 format)
    pub started: String,
    /// Wall-clock end time if completed (ISO 8601 format)
    pub ended: Option<String>,
    /// Duration in seconds
    pub duration_secs: f64,
    pub output: String,
    pub output_file: String,
    pub truncated: bool,
    /// Pre-resolved hint text for truncated output.
    /// Built by the tool's run() using resolved tool names.
    #[serde(default)]
    pub truncation_hint: String,
    /// Raw output byte count before any truncation or soft-wrapping.
    ///
    /// When `truncated` is true the `output` field only contains a short
    /// preview; the formatted string length stays roughly constant even as
    /// the underlying task output grows.  This field always reflects the
    /// actual task output size and is therefore used by doom-loop polling-
    /// progress detection to distinguish genuine output growth from
    /// stagnation.
    #[serde(default)]
    pub raw_output_bytes: usize,
}

impl TaskOutputOutput {}

/// Result from a multi-wait `get_task_output` / `wait_tasks` call.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct MultiTaskOutputResult {
    pub mode: String,
    pub results: Vec<TaskOutputResult>,
    pub summary: String,
}

impl TaskOutputResult {

    /// Compute a progress signature from the semantically meaningful output
    /// fields of a `get_task_output` result.
    ///
    /// Two results with the same signature are considered stagnant — the task
    /// state has not changed between polls.  Used by the doom-loop detector to
    /// distinguish legitimate waiting (progress) from a true polling stall.
    ///
    /// Included fields: `status`, `exit_code`, `ended` (presence), and
    /// `raw_output_bytes`.
    ///
    /// `raw_output_bytes` is used instead of `output.len()` because when the
    /// output is truncated the formatted `output` string stays roughly the
    /// same length even as the underlying task output grows.  `raw_output_bytes`
    /// always reflects the true task output size, so it correctly detects
    /// progress for long-running tasks whose output exceeds the truncation limit.
    pub fn progress_signature(&self) -> u64 {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};
        let mut hasher = DefaultHasher::new();
        self.status.hash(&mut hasher);
        self.exit_code.hash(&mut hasher);
        self.ended.is_some().hash(&mut hasher);
        self.raw_output_bytes.hash(&mut hasher);
        hasher.finish()
    }
}

// ───────────────────────────────────────────────────────────────────────────
// `wait_tasks` tool — Input
// ───────────────────────────────────────────────────────────────────────────

/// How a multi-wait (`wait_tasks`) request should resolve.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WaitMode {
    WaitAny,
    WaitAll,
}

/// Input for the `wait_tasks` tool — blocks until multiple background tasks /
/// sub-agents reach a terminal state.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct WaitTasksToolInput {
    #[schemars(description = "Task IDs to wait for")]
    pub task_ids: Vec<String>,

    #[schemars(
        description = "Wait mode: 'wait_any' (return when first completes) or 'wait_all' (wait for all)"
    )]
    pub mode: WaitMode,

    /// Carries the same `{max_wait_ms}` marker as `TaskOutputToolInput`: this
    /// tool blocks on the same ceiling, so it needs the same resolved bound.
    #[schemars(description = "Max wait time in milliseconds, up to {max_wait_ms}")]
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

// ───────────────────────────────────────────────────────────────────────────
// `kill_task` (cancel) tool — Input / Output
// ───────────────────────────────────────────────────────────────────────────

/// Input for the `kill_task` tool — terminates a running background task,
/// monitor, or subagent by id.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct KillTaskToolInput {
    #[schemars(description = "The task ID to terminate")]
    pub task_id: String,
}

/// Output from the `kill_task` tool.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub enum KillTaskOutput {
    Result(KillTaskResult),
    TaskNotFound(String),
}

/// Successful result from the `kill_task` tool.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct KillTaskResult {
    pub task_id: String,
    /// `"killed"` or `"already_exited"`.
    pub outcome: String,
    pub message: String,
}

impl KillTaskOutput {}

























#[cfg(test)]
mod tests {
    use super::*;





    #[test]
    fn task_tool_input_defaults_background_true() {
        let input: TaskToolInput =
            serde_json::from_str(r#"{"description": "test", "prompt": "do it"}"#).unwrap();
        assert_eq!(input.subagent_type, "general-purpose");
        assert!(
            input.run_in_background,
            "run_in_background should default to true"
        );

        let foreground: TaskToolInput = serde_json::from_str(
            r#"{"description": "test", "prompt": "do it", "run_in_background": false}"#,
        )
        .unwrap();
        assert!(!foreground.run_in_background);
    }

    #[test]
    fn task_tool_input_model_omitted_is_none() {
        let input: TaskToolInput =
            serde_json::from_str(r#"{"description": "d", "prompt": "p"}"#).unwrap();
        assert!(input.model.is_none());
    }

    #[test]
    fn task_tool_input_model_parses_explicit() {
        let input: TaskToolInput =
            serde_json::from_str(r#"{"description": "d", "prompt": "p", "model": "grok-3"}"#)
                .unwrap();
        assert_eq!(input.model.as_deref(), Some("grok-3"));
    }

    #[test]
    fn task_tool_input_model_none_skips_serialize() {
        let input = TaskToolInput {
            prompt: "p".into(),
            description: "d".into(),
            subagent_type: default_subagent_type(),
            run_in_background: false,
            capability_mode: None,
            isolation: None,
            resume_from: None,
            cwd: None,
            model: None,
            task_id: None,
        };
        let value = serde_json::to_value(&input).unwrap();
        assert!(value.get("model").is_none());
        assert!(value.get("capability_mode").is_none());
    }

    #[test]
    fn task_tool_input_ignores_capability_mode_json() {
        let input: TaskToolInput = serde_json::from_str(
            r#"{"description":"d","prompt":"p","capability_mode":"read-only"}"#,
        )
        .unwrap();
        assert!(input.capability_mode.is_none());
    }

    #[test]
    fn task_tool_input_schema_omits_capability_mode() {
        let schema = serde_json::to_value(schemars::schema_for!(TaskToolInput)).unwrap();
        assert!(schema["properties"].get("capability_mode").is_none());
    }


    #[test]
    fn task_output_input_schema_does_not_advertise_the_alias() {
        // The leniency is wire-only: the advertised schema must keep exactly
        // the canonical properties (task_ids, timeout_ms) so tool-definition
        // dumps and param randomization are unaffected.
        let schema = serde_json::to_value(schemars::schema_for!(TaskOutputToolInput)).unwrap();
        let props = schema["properties"].as_object().unwrap();
        assert!(props.contains_key("task_ids"));
        assert!(props.contains_key("timeout_ms"));
        assert!(
            !props.contains_key("task_id"),
            "singular alias must not leak into the schema: {props:?}"
        );
        assert_eq!(props.len(), 2);
        // And task_ids stays a plain string array.
        assert_eq!(props["task_ids"]["type"], "array");
        assert_eq!(props["task_ids"]["items"]["type"], "string");
    }











    // ── Lifecycle tool descriptions ──────────────────────────────────────
    //
    // These lock the exact model-facing text. The "cli_default" cases must
    // match what the grok-shell MiniJinja templates render for the default
    // grok-build toolset (monitor + task + bash + read present, POSIX). The
    // "toolbox" cases lock the subagent-only rendering used by the backend toolbox.













}
