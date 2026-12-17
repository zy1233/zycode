//! API-agnostic conversation representation.
//!
//! The types here capture a superset of what the backends accept, so a caller
//! can switch between them by configuration. Each backend owns its own wire
//! conversion in a sibling module.

mod chat_completions;
mod messages;

use std::sync::Arc;

const STRUCTURED_OUTPUT_SCHEMA_NAME: &str = "structured_output";

/// Truncate to at most `max_bytes`, walking back to a char boundary. Plain
/// `&s[..n]` panics when `n` lands inside a multi-byte character, which
/// tool-call arguments routinely contain. `pub` for `pi-shell`.
pub(crate) fn truncate_bytes(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// A provider that validates `function.arguments` rejects the whole request,
/// so one malformed call from an earlier turn breaks every turn after it. The
/// matching `tool_result` keeps the original text, so the model can recover.
fn sanitize_tool_arguments(id: &str, name: &str, arguments: Arc<str>) -> Arc<str> {
    // `IgnoredAny` avoids building a DOM on a path that runs for every call.
    if serde_json::from_str::<serde::de::IgnoredAny>(&arguments).is_err() {
        tracing::warn!(
            tool_call_id = id,
            tool_name = name,
            args_preview = truncate_bytes(&arguments, 200),
            "Tool call has invalid JSON arguments; replacing with {{}} to prevent provider 400"
        );
        Arc::<str>::from("{}")
    } else {
        arguments
    }
}

use serde::{Deserialize, Serialize};

use crate::rs;
use crate::tool_overrides::{WebSearchOptions, XSearchOptions};
use crate::types::{
    ChatCompletionRequest, ChatContentBlock, ChatRequestMessage, ChatResponseMessage, ImageUrl, MessageContent, Role, ToolCallRequest, ToolChoice, ToolDefinition, TraceContext,
    Usage,
};

// ============================================================================
// Core Conversation Types
// ============================================================================

/// A single item in a conversation - the unified internal representation.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ConversationItem {
    /// System instructions/prompt
    System(SystemItem),
    /// User input message
    User(UserItem),
    /// Assistant response
    Assistant(AssistantItem),
    /// Tool/function result
    ToolResult(ToolResultItem),
    /// A tool call executed server-side by the backend agentic sampler
    /// (e.g. web search, X search, code interpreter). These are NOT
    /// executed by the client — the server already ran them and fed
    /// results into the model's context. Stored so they can be:
    /// 1. Persisted to chat_history.jsonl for session replay/fork
    /// 2. Sent back to the Responses API as input items for context continuity
    /// 3. Rendered by the pager (search queries, sources, etc.)
    BackendToolCall(BackendToolCallItem),
    /// A reasoning item from the Responses API, stored as a sibling of the
    /// assistant message so that:
    ///
    /// 1. N parallel `tco_*` reasoning items (one per backend tool call)
    ///    round-trip losslessly without last-write-wins clobbering.
    /// 2. The interleaved order of `[reasoning, tool_call, reasoning, ...,
    ///    message]` produced by the model is preserved byte-stable across
    ///    turns, which is what lets the server-side prefix KV-cache hit.
    ///
    /// Wraps `rs::ReasoningItem` directly (symmetric with `BackendToolCall`
    /// wrapping `rs::WebSearchToolCall` etc.) so no field is dropped on the
    /// way through.
    Reasoning(rs::ReasoningItem),
}

/// System message content
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemItem {
    pub content: Arc<str>,
}

/// Reason why a `UserItem` was synthesized by the runtime rather than typed
/// by a real user.  Stored alongside the item so downstream code (pruning,
/// replay, analytics) can distinguish synthetic injections from real input
/// without parsing message text.
///
/// Serialized as a lowercase string (e.g. `"auto_continue"`).
/// Unknown variants (from future clients or removed historical tags such as
/// `"doom_loop_warning"`) deserialize as [`SyntheticReason::Unknown`]
/// so old clients can still read sessions written by newer versions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyntheticReason {
    /// Metadata injected by the compaction pipeline (e.g., re-read file
    /// contents). Not real user input.
    CompactionMeta,
    /// Runtime-injected `<system-reminder>` message. Not real user input.
    SystemReminder,
    /// Project-level instruction message (AGENTS.md / CLAUDE.md) injected at
    /// session spawn. Invariant: once placed, never replaced (would bust the
    /// KV-cache prefix).
    ProjectInstructions,
    /// Injected by the auto-continue logic after compaction so the agent
    /// keeps working.  Not real user input.
    AutoContinue,
    /// Injected by the auto-recovery logic after a transient tool failure
    /// to retry the operation.  Not real user input.
    AutoRecovery,
    /// User-initiated mid-turn interjection sent via Ctrl+Enter while the
    /// model was actively running.  Injected between tool batches so the
    /// model sees it as steering context without canceling the turn.
    Interjection,
    /// Model-authored input sent by another agent.
    #[serde(alias = "parent_agent_message")]
    AgentMessage,
    /// Auto-wake synthetic prompt injected when a background bash task
    /// completed.  Wakes the agent for a new turn.
    TaskCompleted,
    /// Auto-wake synthetic prompt injected when a background subagent
    /// completed.  Wakes the agent for a new turn.
    SubagentCompleted,
    /// Idle-gated notification drain: batched monitor events and/or bash
    /// task completions drained when the session is idle.  Wakes the agent.
    NotificationDrain,
    /// Goal orchestrator summary turn.  The goal system triggers a model
    /// turn so it can print visible progress.  Wakes the agent.
    GoalSummary,
    /// Goal-achievement classifier nudge injected after the classifier
    /// rejects an `update_goal(completed: true)` attempt. Wakes the
    /// agent with a "not yet achieved — keep working" reminder pointing
    /// at the persisted details file.
    GoalClassifierNudge,
    /// Scheduled task (`/loop`) prompt fired by the scheduler.  Wakes the
    /// agent.
    SchedulerFired,
    /// Feedback from a `Stop`/`SubagentStop` hook that blocked the agent from
    /// stopping. Injected in-turn so the model keeps working within the same turn.
    StopHookFeedback,
    /// Working-directory switch context appended after a session relocation.
    /// Carries a generation marker so recovery can detect an existing append.
    WorkingDirectorySwitch,
    /// Catch-all for unknown/future variants.  Preserves forward compatibility
    /// so older clients can deserialize sessions written by newer versions.
    #[serde(other)]
    Unknown,
}

impl SyntheticReason {
    /// Whether a user item with this reason **starts a prompt turn** — i.e.
    /// the turn pipeline pushed it while consuming a `prompt_index` slot
    /// (auto-wake and other server-initiated turns), as opposed to a
    /// mid-turn injection that never incremented the index.
    ///
    /// Used by [`conversation_truncate_for_prompt`]'s counting fallback for
    /// items persisted before [`UserItem::prompt_index`] existed. Exhaustive
    /// match — adding a variant forces an explicit decision here.
    ///
    /// `GoalSummary` is deliberately `false`: the same reason tags both the
    /// legacy goal-continuation *turn* (index-consuming) and the in-turn goal
    /// directive (mid-turn). Unknown future reasons fail safe as boundaries so
    /// older readers cannot merge a newer conversational origin into a prior turn.
    pub fn starts_prompt_turn(&self) -> bool {
        match self {
            Self::AgentMessage
            | Self::Unknown
            | Self::TaskCompleted
            | Self::SubagentCompleted
            | Self::NotificationDrain
            | Self::GoalClassifierNudge
            | Self::SchedulerFired => true,
            Self::CompactionMeta
            | Self::SystemReminder
            | Self::ProjectInstructions
            | Self::AutoContinue
            | Self::AutoRecovery
            | Self::Interjection
            | Self::GoalSummary
            | Self::StopHookFeedback
            | Self::WorkingDirectorySwitch => false,
        }
    }
}

/// How the user *fatally* interrupted (cancelled) the turn immediately
/// preceding this *real* user message. Set only on genuine user messages
/// (`synthetic_reason == None`) that directly follow a cancelled turn, so
/// downstream code (replay, analytics, the model itself) can see that the user
/// redirected after stopping work — without parsing message text.
///
/// Reserved for the *fatal* user-interrupt causes that end the turn:
/// `mid_turn_abort` (ESC / Ctrl+C), `permission_rejected`, `permission_cancelled`.
/// A mid-turn *interjection* is deliberately NOT represented here — it does not
/// cancel the turn and is captured on its own message via
/// [`SyntheticReason::Interjection`] (and the `interjected` telemetry event).
/// Automatic terminations (hook-denied, max-turns) are not user interrupts
/// and never set this.
///
/// Serialized as a lowercase string. Unknown variants from future writers
/// deserialize as [`PriorTurnInterrupt::Unknown`] for forward compatibility.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PriorTurnInterrupt {
    /// Previous turn was aborted mid-flight (ESC / Ctrl+C while streaming or
    /// running tools).
    MidTurnAbort,
    /// User clicked "No" on a permission prompt, ending the previous turn.
    PermissionRejected,
    /// User cancelled a permission prompt (Cmd+C), ending the previous turn.
    PermissionCancelled,
    /// Forward-compat catch-all for variants written by newer clients.
    #[serde(other)]
    Unknown,
}

/// User message with text and optional images
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserItem {
    pub content: Vec<ContentPart>,
    /// Set when this item was synthesized by the runtime rather than typed by
    /// a real user.  `None` for all genuine user messages.
    ///
    /// Uses `skip_serializing_if` so old JSONL sessions that lack this field
    /// deserialize correctly (`serde(default)` fills in `None`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub synthetic_reason: Option<SyntheticReason>,
    /// Relocation generation for a working-directory switch reminder.
    /// Structural metadata keeps recovery dedup independent of reminder text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd_generation: Option<u64>,
    /// Set on a genuine user message that directly follows a user-interrupted
    /// turn (see [`PriorTurnInterrupt`]). `None` for synthetic messages and for
    /// real messages that did not follow an interrupt. `skip_serializing_if`
    /// keeps old sessions/round-trips byte-stable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prior_turn_interrupt: Option<PriorTurnInterrupt>,
    /// Prompt-turn index this user item started, recorded at push time. Same
    /// coordinate space as the session's `prompt_index` / rewind targets
    /// (every `handle_prompt` turn counts, synthetic-origin turns included)
    /// and the `promptIndex` meta on `UserMessageChunk` updates.
    ///
    /// `None` for items that do not start a turn (the `<user_info>` preamble,
    /// mid-turn synthetic injections, freshly rebuilt compaction messages —
    /// though tail messages cloned into a compacted history keep their
    /// markers) and for items persisted before this field existed. Rewind
    /// truncation prefers a present value over counting
    /// ([`conversation_truncate_for_prompt`]).
    ///
    /// Caveat: session resume recounts `prompt_index` from `updates.jsonl`,
    /// which can drift from this coordinate (interjection echoes, image-only
    /// prompts), so markers stamped before and after a restart may disagree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_index: Option<usize>,
}

/// Assistant response with tool calls.
///
/// Reasoning items, when present, sit beside this item as
/// `ConversationItem::Reasoning(_)` siblings preceding the assistant turn —
/// not bundled here. That keeps N parallel reasoning items (e.g. `tco_*`
/// blobs from parallel backend tool calls) lossless and preserves the
/// interleaved order the model emits. Old sessions on disk may still carry
/// a `reasoning` field; serde silently ignores it on read (no
/// `deny_unknown_fields`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssistantItem {
    /// Text content of the response
    pub content: Arc<str>,
    /// Tool calls made by the assistant (client must execute these locally)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    /// The model that generated this response
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        alias = "system_fingerprint",
        deserialize_with = "crate::serde_helpers::empty_string_as_none"
    )]
    pub model_fingerprint: Option<String>,
    /// The reasoning effort the server applied for this response, echoed on
    /// `response.reasoning.effort` (Responses API). Stored beside
    /// `model_id`/`model_fingerprint` so per-response effort survives
    /// mid-session model/effort switches. `None` for synthetic items and
    /// backends that don't echo it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<crate::ReasoningEffort>,
}

/// Tool result message
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolResultItem {
    /// ID of the tool call this is responding to
    pub tool_call_id: String,
    /// The result content
    pub content: Arc<str>,
    /// Inline images associated with this tool result (e.g. from `read_file`
    /// on an image/PDF). When non-empty, the API conversion layers embed
    /// these directly in the tool result message instead of requiring a
    /// separate follow-up user message.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<ContentPart>,
}

/// A server-side tool call from the backend agentic sampler.
///
/// Wraps the typed Responses API output items so they can be round-tripped
/// back to the server and rendered by the pager.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackendToolCallItem {
    /// The specific backend tool that was called.
    pub kind: BackendToolKind,
}

impl BackendToolCallItem {

    /// Human-readable summary for token estimation and text extraction.
    pub fn text_summary(&self) -> String {
        match &self.kind {
            BackendToolKind::WebSearch(ws) => {
                let action_desc = match &ws.action {
                    rs::WebSearchToolCallAction::Search(s) => format!("search: {}", s.query),
                    rs::WebSearchToolCallAction::OpenPage(o) => {
                        format!("open: {}", o.url.as_deref().unwrap_or("?"))
                    }
                    rs::WebSearchToolCallAction::Find(f)
                    | rs::WebSearchToolCallAction::FindInPage(f) => {
                        format!("find \"{}\" in {}", f.pattern, f.url)
                    }
                };
                format!("[backend web_search] {action_desc}")
            }
            BackendToolKind::XSearch(ct) => {
                format!("[backend x_search] {}({})", ct.name, ct.input)
            }
            BackendToolKind::CodeInterpreter(ci) => {
                let code_preview = ci
                    .code
                    .as_deref()
                    .map(|c| {
                        if c.len() > 100 {
                            format!("{}...", &c[..100])
                        } else {
                            c.to_string()
                        }
                    })
                    .unwrap_or_default();
                format!("[backend code_interpreter] {code_preview}")
            }
        }
    }
}

/// Discriminated union of backend-executed tool call types.
///
/// Each variant wraps the native Responses API struct, enabling
/// zero-copy round-tripping when building subsequent API requests.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "tool_type", rename_all = "snake_case")]
pub enum BackendToolKind {
    /// Server-side web search (query + sources).
    WebSearch(rs::WebSearchToolCall),
    /// Server-side X/Twitter search (keyword, semantic, user, thread).
    XSearch(rs::CustomToolCall),
    /// Server-side code interpreter execution.
    CodeInterpreter(rs::CodeInterpreterToolCall),
}

// ============================================================================
// Content Parts
// ============================================================================

/// A part of message content - text, image, etc.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentPart {
    /// Plain text content
    Text { text: Arc<str> },
    /// Image content (URL or base64 data URI)
    Image { url: Arc<str> },
}

// ============================================================================
// Reasoning Content
// ============================================================================



// ============================================================================
// Tool Definitions and Calls
// ============================================================================

/// A tool call made by the assistant that the client must execute locally.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCall {
    /// Unique identifier for this tool call
    pub id: Arc<str>,
    /// Name of the function to call
    pub name: String,
    /// JSON-encoded arguments
    pub arguments: Arc<str>,
}

/// Tool/function definition for the model
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolSpec {
    /// Name of the tool
    pub name: String,
    /// Description of what the tool does
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// JSON Schema for the parameters
    pub parameters: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostedTool {
    WebSearch { options: Option<WebSearchOptions> },
    XSearch { options: Option<XSearchOptions> },
}

impl HostedTool {}


impl From<ToolDefinition> for ToolSpec {
    fn from(td: ToolDefinition) -> Self {
        Self {
            name: td.function.name,
            description: td.function.description,
            parameters: td.function.parameters,
        }
    }
}

// ============================================================================
// Conversation Request
// ============================================================================

/// A complete conversation request that can be sent to either API.
#[derive(Debug, Clone, Default)]
pub struct ConversationRequest {
    /// The conversation items (messages)
    pub items: Vec<ConversationItem>,
    /// Available tools (client-side, sent as Function definitions)
    pub tools: Vec<ToolSpec>,
    /// Backend-hosted tools (sent as native Responses API tool types).
    /// These are executed server-side by the agentic sampler during inference.
    pub hosted_tools: Vec<HostedTool>,
    /// Tool choice behavior
    pub tool_choice: Option<ConversationToolChoice>,
    /// Model to use (if not using client default)
    pub model: Option<String>,
    /// Sampling temperature
    pub temperature: Option<f32>,
    /// Maximum output tokens
    pub max_output_tokens: Option<u32>,
    /// Top-p sampling
    pub top_p: Option<f32>,
    /// Custom headers for pi tracking
    pub x_grok_conv_id: Option<String>,
    pub x_grok_req_id: Option<String>,
    pub x_grok_session_id: Option<String>,
    pub x_grok_turn_idx: Option<String>,
    pub x_grok_agent_id: Option<String>,
    pub x_grok_deployment_id: Option<String>,
    pub x_grok_user_id: Option<String>,
    /// Optional opaque tracing context (e.g., where to persist the finalized request payload).
    /// Consumers downcast via `trace.as_ref().unwrap().as_any().downcast_ref::<T>()`.
    pub trace: Option<Box<dyn TraceContext>>,
    /// Reasoning effort level for reasoning models.
    pub reasoning_effort: Option<crate::ReasoningEffort>,
    /// JSON Schema for structured output (strict mode).
    pub json_schema: Option<serde_json::Value>,
    /// Sticky routing key for prompt-cache reuse; overrides `x_grok_conv_id` for routing.
    pub prompt_cache_key: Option<String>,
}

impl ConversationRequest {}

/// Strip only `urls`. Unlisted images (compaction, newer turns) stay.
/// Returns the number of stripped occurrences (one per replaced part, so a
/// URL stored twice counts twice).
///
/// Invariant: replaces parts in place, never adds or removes a
/// `ConversationItem` (the `&mut [_]` signature cannot resize); chat-state
/// relies on this to skip turn-capture rebasing.
pub fn strip_images_by_url(items: &mut [ConversationItem], urls: &[Arc<str>]) -> usize {
    strip_images_where(items, |url| urls.iter().any(|u| u.as_ref() == url)).len()
}

/// Replaces a stripped user image. Deliberately verbose, like the eviction
/// placeholder: a silently-stripped image otherwise induces confident
/// hallucination of its contents.
pub(crate) const IMAGE_STRIP_PLACEHOLDER: &str = "[image removed — the server could not process it; \
     its contents are unavailable. Ask the user to re-attach the image if it is still needed.]";

/// User images become [`IMAGE_STRIP_PLACEHOLDER`]; tool-result images are
/// dropped (a placeholder there is invisible to the conversion layers).
fn strip_images_where(
    items: &mut [ConversationItem],
    mut should_strip: impl FnMut(&str) -> bool,
) -> Vec<Arc<str>> {
    let mut stripped = Vec::new();
    for item in items {
        match item {
            ConversationItem::User(user) => {
                for part in &mut user.content {
                    match part {
                        ContentPart::Image { url } if should_strip(url) => {
                            stripped.push(Arc::clone(url));
                            *part = ContentPart::Text {
                                text: Arc::<str>::from(IMAGE_STRIP_PLACEHOLDER),
                            };
                        }
                        ContentPart::Image { .. } | ContentPart::Text { .. } => {}
                    }
                }
            }
            ConversationItem::ToolResult(t) => {
                t.images.retain(|part| match part {
                    ContentPart::Image { url } if should_strip(url) => {
                        stripped.push(Arc::clone(url));
                        false
                    }
                    ContentPart::Image { .. } | ContentPart::Text { .. } => true,
                });
            }
            // Exhaustive on purpose, items here and content parts above: a
            // future image-bearing variant of either must choose its strip
            // behavior here, not silently keep images.
            ConversationItem::System(_)
            | ConversationItem::Assistant(_)
            | ConversationItem::BackendToolCall(_)
            | ConversationItem::Reasoning(_) => {}
        }
    }
    stripped
}

/// Tool choice options
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConversationToolChoice {
    /// Model decides whether to use tools
    Auto,
    /// Model must not use tools
    None,
    /// Model must use a tool
    Required,
    /// Model must use a specific tool
    Function(String),
}

// ============================================================================
// Conversation Response
// ============================================================================




/// Token usage statistics, normalized across OpenAI Chat Completions, OpenAI Responses, and
/// Anthropic Messages backends. `prompt_tokens` is always the FULL prompt size (uncached + cache
/// reads + cache writes) and `cached_prompt_tokens` is only the cache-hit subset; do not subtract.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TokenUsage {
    pub prompt_tokens: u32,
    pub completion_tokens: u32,
    pub total_tokens: u32,
    pub reasoning_tokens: u32,
    /// Prompt tokens served from cache (the cache-hit subset of `prompt_tokens`).
    /// OpenAI: `prompt_tokens_details.cached_tokens`. Messages: `cache_read_input_tokens`.
    #[serde(default)]
    pub cached_prompt_tokens: u32,
    /// Prompt tokens written to cache this call (Messages `cache_creation_input_tokens`,
    /// billed at ~1.25x). Part of `prompt_tokens` but distinct from cache reads; 0 on
    /// backends without a cache-write signal.
    #[serde(default)]
    pub cache_creation_prompt_tokens: u32,
}

impl TokenUsage {}

impl From<Usage> for TokenUsage {
    fn from(u: Usage) -> Self {
        let cached_prompt_tokens = u
            .prompt_tokens_details
            .as_ref()
            .map_or(0, |d| d.cached_tokens);
        Self {
            prompt_tokens: u.prompt_tokens,
            completion_tokens: u.completion_tokens,
            total_tokens: u.total_tokens,
            reasoning_tokens: u
                .completion_tokens_details
                .as_ref()
                .map_or(0, |d| d.reasoning_tokens),
            cached_prompt_tokens,
            cache_creation_prompt_tokens: 0,
        }
    }
}


/// Normalize a wire cost-ticks value at capture.
///
/// The REST layer backfills `0` for unreported cost, and negative ticks are
/// never valid, so both become `None` ("unreported", never "free"). Every
/// ingestion path must route through this before storing
/// [`ConversationResponse::cost_usd_ticks`].
pub fn reported_cost_ticks(raw: Option<i64>) -> Option<i64> {
    raw.filter(|&t| t > 0)
}


// ============================================================================
// ConversationItem Constructors
// ============================================================================

impl ConversationItem {
    /// Create a system message
    pub fn system(content: impl Into<String>) -> Self {
        Self::System(SystemItem {
            content: Arc::<str>::from(content.into()),
        })
    }

    /// Create a user message with text content.
    ///
    /// `synthetic_reason` is `None` — this represents real user input.
    /// For synthetic injections, use a dedicated constructor such as
    /// [`ConversationItem::user_meta`] or [`ConversationItem::system_reminder`].
    pub fn user(content: impl Into<String>) -> Self {
        Self::User(UserItem {
            content: vec![ContentPart::Text {
                text: Arc::<str>::from(content.into()),
            }],
            synthetic_reason: None,
            cwd_generation: None,
            prior_turn_interrupt: None,
            prompt_index: None,
        })
    }

    /// Create a user message with multiple content parts.
    ///
    /// `synthetic_reason` is `None` — this represents real user input.
    pub fn user_with_parts(parts: Vec<ContentPart>) -> Self {
        Self::User(UserItem {
            content: parts,
            synthetic_reason: None,
            cwd_generation: None,
            prior_turn_interrupt: None,
            prompt_index: None,
        })
    }

    /// Create a synthetic user message for metadata injection.
    ///
    /// Used by the compaction pipeline to inject file contents as
    /// plain-text user messages. Tagged with [`SyntheticReason::CompactionMeta`]
    /// so downstream code (pruning, compaction helpers) skips it.
    pub fn user_meta(content: impl Into<String>) -> Self {
        Self::User(UserItem {
            content: vec![ContentPart::Text {
                text: Arc::<str>::from(content.into()),
            }],
            synthetic_reason: Some(SyntheticReason::CompactionMeta),
            cwd_generation: None,
            prior_turn_interrupt: None,
            prompt_index: None,
        })
    }

    /// Create a synthetic user message for a runtime system reminder.
    ///
    /// Used for injected `<system-reminder>` content such as skill discovery
    /// updates and plan-mode reminders. Tagged with
    /// [`SyntheticReason::SystemReminder`] so downstream code can skip it when
    /// counting real user prompts.
    pub fn system_reminder(content: impl Into<String>) -> Self {
        Self::User(UserItem {
            content: vec![ContentPart::Text {
                text: Arc::<str>::from(content.into()),
            }],
            synthetic_reason: Some(SyntheticReason::SystemReminder),
            cwd_generation: None,
            prior_turn_interrupt: None,
            prompt_index: None,
        })
    }

    /// Return the working-directory generation carried by this switch reminder.
    pub fn working_directory_switch_generation(&self) -> Option<u64> {
        match self {
            Self::User(user)
                if user.synthetic_reason.as_ref()
                    == Some(&SyntheticReason::WorkingDirectorySwitch) =>
            {
                user.cwd_generation
            }
            _ => None,
        }
    }

    /// User message containing project instructions (AGENTS.md / CLAUDE.md),
    /// tagged [`SyntheticReason::ProjectInstructions`] for spawn-time
    /// idempotence. Once in the conversation, MUST NOT be replaced or
    /// re-inserted — see the variant docstring.
    pub fn project_instructions(content: impl Into<String>) -> Self {
        Self::User(UserItem {
            content: vec![ContentPart::Text {
                text: Arc::<str>::from(content.into()),
            }],
            synthetic_reason: Some(SyntheticReason::ProjectInstructions),
            cwd_generation: None,
            prior_turn_interrupt: None,
            prompt_index: None,
        })
    }

    /// Working-directory switch reminder with a structural generation marker.
    pub fn working_directory_switch(content: impl Into<String>, cwd_generation: u64) -> Self {
        Self::User(UserItem {
            content: vec![ContentPart::Text {
                text: Arc::<str>::from(content.into()),
            }],
            synthetic_reason: Some(SyntheticReason::WorkingDirectorySwitch),
            cwd_generation: Some(cwd_generation),
            prior_turn_interrupt: None,
            prompt_index: None,
        })
    }

    /// Create a model-authored message received from another agent.
    pub fn agent_message(content: impl Into<String>) -> Self {
        Self::User(UserItem {
            content: vec![ContentPart::Text {
                text: Arc::<str>::from(content.into()),
            }],
            synthetic_reason: Some(SyntheticReason::AgentMessage),
            cwd_generation: None,
            prior_turn_interrupt: None,
            prompt_index: None,
        })
    }

    /// Create a synthetic user message for an auto-continue prompt.
    ///
    /// Used after compaction to tell the agent to keep working. Tagged with
    /// [`SyntheticReason::AutoContinue`] so it is not counted as a real user
    /// prompt by truncation / rewind logic.
    pub fn auto_continue(content: impl Into<String>) -> Self {
        Self::User(UserItem {
            content: vec![ContentPart::Text {
                text: Arc::<str>::from(content.into()),
            }],
            synthetic_reason: Some(SyntheticReason::AutoContinue),
            cwd_generation: None,
            prior_turn_interrupt: None,
            prompt_index: None,
        })
    }

    /// Create a synthetic user message for an auto-recovery retry prompt.
    ///
    /// Used by the auto-recovery loop after a transient tool failure. Tagged
    /// with [`SyntheticReason::AutoRecovery`] so it is not counted as a real
    /// user prompt by truncation / rewind logic.
    pub fn auto_recovery(content: impl Into<String>) -> Self {
        Self::User(UserItem {
            content: vec![ContentPart::Text {
                text: Arc::<str>::from(content.into()),
            }],
            synthetic_reason: Some(SyntheticReason::AutoRecovery),
            cwd_generation: None,
            prior_turn_interrupt: None,
            prompt_index: None,
        })
    }


    /// Auto-wake synthetic prompt for a completed background bash task.
    pub fn task_completed(content: impl Into<String>) -> Self {
        Self::User(UserItem {
            content: vec![ContentPart::Text {
                text: Arc::<str>::from(content.into()),
            }],
            synthetic_reason: Some(SyntheticReason::TaskCompleted),
            cwd_generation: None,
            prior_turn_interrupt: None,
            prompt_index: None,
        })
    }


    /// Idle-gated notification drain (batched completions / monitor events).
    pub fn notification_drain(content: impl Into<String>) -> Self {
        Self::User(UserItem {
            content: vec![ContentPart::Text {
                text: Arc::<str>::from(content.into()),
            }],
            synthetic_reason: Some(SyntheticReason::NotificationDrain),
            cwd_generation: None,
            prior_turn_interrupt: None,
            prompt_index: None,
        })
    }




    /// See [`SyntheticReason::StopHookFeedback`].
    pub fn stop_hook_feedback(content: impl Into<String>) -> Self {
        Self::User(UserItem {
            content: vec![ContentPart::Text {
                text: Arc::<str>::from(content.into()),
            }],
            synthetic_reason: Some(SyntheticReason::StopHookFeedback),
            cwd_generation: None,
            prior_turn_interrupt: None,
            prompt_index: None,
        })
    }

    /// Create an assistant message
    pub fn assistant(content: impl Into<String>) -> Self {
        Self::Assistant(AssistantItem {
            content: Arc::<str>::from(content.into()),
            tool_calls: Vec::new(),
            model_id: None,
            model_fingerprint: None,
            reasoning_effort: None,
        })
    }


    /// Create an assistant message that makes tool calls
    pub fn assistant_tool_calls(tool_calls: Vec<ToolCall>) -> Self {
        Self::Assistant(AssistantItem {
            content: Arc::<str>::from(""),
            tool_calls,
            model_id: None,
            model_fingerprint: None,
            reasoning_effort: None,
        })
    }

    /// Create a tool result message
    pub fn tool_result(tool_call_id: impl Into<String>, content: impl Into<String>) -> Self {
        Self::ToolResult(ToolResultItem {
            tool_call_id: tool_call_id.into(),
            content: Arc::<str>::from(content.into()),
            images: Vec::new(),
        })
    }

    /// Create a tool result message with inline images.
    ///
    /// The images are embedded directly in the tool result message sent to
    /// the API, rather than being deferred to a follow-up user message.
    pub fn tool_result_with_images(
        tool_call_id: impl Into<String>,
        content: impl Into<String>,
        images: Vec<ContentPart>,
    ) -> Self {
        Self::ToolResult(ToolResultItem {
            tool_call_id: tool_call_id.into(),
            content: Arc::<str>::from(content.into()),
            images,
        })
    }

    /// Get the role of this item
    pub(crate) fn role(&self) -> Role {
        match self {
            Self::System(_) => Role::System,
            Self::User(_) => Role::User,
            Self::Assistant(_) => Role::Assistant,
            Self::ToolResult(_) => Role::Tool,
            Self::BackendToolCall(_) => Role::Assistant,
            // Reasoning is semantically part of the assistant's turn.
            Self::Reasoning(_) => Role::Assistant,
        }
    }

    /// Add an image to a user message. No-op for other message types.
    pub fn add_image(&mut self, url: impl Into<String>) {
        if let Self::User(user) = self {
            user.content.push(ContentPart::Image {
                url: Arc::<str>::from(url.into()),
            });
        }
    }

    /// Extract text content from this item
    pub fn text_content(&self) -> String {
        match self {
            Self::System(s) => s.content.as_ref().to_owned(),
            Self::User(u) => u
                .content
                .iter()
                .filter_map(|p| match p {
                    ContentPart::Text { text } => Some(text.as_ref()),
                    ContentPart::Image { .. } => None,
                })
                .collect::<Vec<_>>()
                .join("\n"),
            Self::Assistant(a) => a.content.as_ref().to_owned(),
            Self::ToolResult(t) => t.content.as_ref().to_owned(),
            Self::BackendToolCall(b) => b.text_summary(),
            Self::Reasoning(r) => reasoning_item_text(r),
        }
    }
}

// ---------------------------------------------------------------------------
// Shared-compaction L1 bridge: `CompactionItem` / `CompactionItemFactory`
// for `ConversationItem`
// ---------------------------------------------------------------------------
//
// Part of the Grok Compaction unification. Lets the shared, transport-agnostic
// engine in `crates/common/pi-compaction` operate over grok-build's
// `ConversationItem` without depending on this crate — the orphan rule forces
// the impls to live here, next to the type. Mirrors the harness's
// `impl CompactionItem` for its own turn type.
//
// `CompactionItem` is the read seam (role/text/tool classification);
// `CompactionItemFactory` is the write seam the full-replace assembler
// (`apply_full_replace_compaction` / `assemble_compacted_history`) uses to
// rebuild the compacted history. Each factory constructor maps to the matching
// `ConversationItem` constructor so the `SyntheticReason` tags that the
// replay / spawn-time idempotence guards rely on are preserved.
impl pi_compaction::CompactionItem for ConversationItem {
    fn role(&self) -> pi_compaction::CompactionRole {
        use pi_compaction::CompactionRole;
        // grok-build has no distinct `Developer` role; everything maps onto
        // the four `Role` variants `ConversationItem::role()` already returns.
        match self.role() {
            Role::System => CompactionRole::System,
            Role::User => CompactionRole::User,
            Role::Assistant => CompactionRole::Assistant,
            Role::Tool => CompactionRole::Tool,
        }
    }

    fn text(&self) -> Option<String> {
        // Tool results and tool-only assistant turns can be textless; the
        // shared algorithms expect `None` rather than an empty string there.
        let text = self.text_content();
        if text.is_empty() { None } else { Some(text) }
    }

    fn has_tool_requests(&self) -> bool {
        matches!(self, Self::Assistant(a) if !a.tool_calls.is_empty())
    }

    fn is_compaction_summary(&self) -> bool {
        // grok-build has no structural marker that uniquely identifies a prior
        // compaction summary: the carrier is a `user_meta` item whose
        // `SyntheticReason::CompactionMeta` is also used for re-injected file
        // contents. Returning `false` is safe for the full-replace path, which
        // does not consult this (it summarizes the whole conversation). Revisit
        // (add a dedicated marker) before routing grok-build history through
        // the shared `history`/`inter` filter.
        false
    }

    fn attachment_refs(&self) -> Vec<pi_compaction::CompactionFileRef> {
        // grok-build `UserItem`s carry only `Text`/`Image { url }` content
        // parts — there is no id+name attachment-ref concept like the chat harness's
        // `GrokTurn`. The full-replace path does not read this; revisit if
        // image attachments need to survive into the `<grok_user_queries>`
        // preamble.
        Vec::new()
    }
}

impl pi_compaction::CompactionItemFactory for ConversationItem {
    fn new_user(text: String) -> Self {
        Self::user(text)
    }

    fn new_user_meta(text: String) -> Self {
        Self::user_meta(text)
    }

    fn new_project_instructions(text: String) -> Self {
        Self::project_instructions(text)
    }

    fn new_system_reminder(text: String) -> Self {
        Self::system_reminder(text)
    }
}

/// Extract human-readable text from a Responses-API reasoning item by
/// joining its `summary` parts (in order) followed by its `content`
/// blocks. Both fields are optional; encrypted-only reasoning items
/// (e.g. `tco_*` backend-tool blobs) return an empty string since
/// their text is not user-visible.
///
/// Ordering contract: summary parts come first, then content blocks.
/// Streaming consumers and the Anthropic `Thinking` emitter rely on
/// this ordering to round-trip display text consistently.
pub fn reasoning_item_text(r: &rs::ReasoningItem) -> String {
    let mut parts: Vec<String> = Vec::new();
    for sp in &r.summary {
        match sp {
            rs::SummaryPart::SummaryText(t) => parts.push(t.text.clone()),
        }
    }
    if let Some(ref content) = r.content {
        for c in content {
            parts.push(c.text.clone());
        }
    }
    parts.join("\n")
}

/// Construct an `rs::ReasoningItem` carrying a single `SummaryText`
/// part — the shape every non-Responses-API streaming consumer
/// (`stream/chat_completions`, `stream/messages`, `stream/responses`
/// fallback) synthesizes when adapting a non-typed reasoning string to
/// the sibling-`Reasoning` data model.
///
/// `id` is left empty because none of the synthesizing paths carry a
/// stable upstream id; `encrypted_content` is `None` because the only
/// source of `encrypted_content` is the Responses API itself (which
/// hits the typed-`OutputItem::Reasoning` path, not this helper).
pub fn synthesized_reasoning_item(text: impl Into<String>) -> rs::ReasoningItem {
    rs::ReasoningItem {
        id: String::new(),
        summary: vec![rs::SummaryPart::SummaryText(rs::SummaryTextContent {
            text: text.into(),
        })],
        content: None,
        encrypted_content: None,
        status: None,
    }
}




impl UserItem {
    /// Add an image to this user message
    pub fn add_image(&mut self, url: impl Into<String>) {
        self.content.push(ContentPart::Image {
            url: Arc::<str>::from(url.into()),
        });
    }
}

impl AssistantItem {}

impl ConversationItem {}

// ============================================================================
// ConversationRequest Builder
// ============================================================================

impl ConversationRequest {}







// ============================================================================
// Conversation Repair
// ============================================================================

/// Why a tool call ended up dangling — controls the synthetic-result wording.
///
/// Each variant maps to a distinct synthetic `ToolResult` body produced by
/// [`repair_dangling_tool_calls`]. The wording is model-actionable: the
/// model needs to know whether to retry, switch strategy, or treat the
/// failure as terminal.
///
/// A `PostProcessingFailed` variant existed in an earlier revision for
/// a mid-turn tool post-processing error path. It is now intentionally
/// absent because that path no longer returns `Err` between
/// `tool_completed` and `push_tool_result` — every error mode is
/// degraded inline. The variant would have shipped without any
/// production producer. If a future error path between
/// `tool_completed` and `push_tool_result` is added, add a fresh
/// variant here so [`synthetic_dangling_result_text`]'s exhaustive
/// match flags every renderer.
#[derive(Debug, Clone, Copy)]
pub enum DanglingToolCallReason {
    /// User pressed Ctrl+C / aborted, or the cause cannot be determined.
    ///
    /// Default fallback when no more specific reason is plumbed through.
    UserCancelled,
    /// Harness halted the turn (internal error, policy guard, etc.).
    ///
    /// `class` is a stable taxonomy tag used by metrics and the synthetic
    /// message; it is `&'static str` because every call site is known at
    /// compile time.
    HarnessHalted { class: &'static str },
}

/// Insert synthetic `ToolResult` items for any tool calls that lack a result.
///
/// When a turn is cancelled mid-tool-execution, the conversation can have an
/// assistant message with `tool_calls` but no matching `ToolResult`. The API
/// rejects this with "No tool output found for function call …".
///
/// Scans the entire conversation front-to-back. For every assistant message
/// that has `tool_calls`, it checks which calls are answered by the
/// immediately following `ToolResult` items and inserts synthetic results
/// for any that are missing, preserving the original call order. `reason`
/// controls the wording of those synthetic results.
///
/// A full scan is necessary because old sessions (or sessions that switched
/// API providers) may have dangling tool calls anywhere in the history, not
/// just at the tail.
///
/// Returns the number of synthetic tool results inserted.
pub fn repair_dangling_tool_calls(
    conversation: &mut Vec<ConversationItem>,
    reason: DanglingToolCallReason,
) -> usize {
    // Phase 1: forward scan to find every assistant with unanswered tool calls.
    // We record (insert_position, synthetic_items) for each repair site.
    let mut repairs: Vec<(usize, Vec<ConversationItem>)> = Vec::new();
    let mut i = 0;

    while i < conversation.len() {
        if let ConversationItem::Assistant(a) = &conversation[i]
            && !a.tool_calls.is_empty()
        {
            // Snapshot the call metadata we need (avoids borrowing `conversation`).
            let tool_calls: Vec<(Arc<str>, String)> = a
                .tool_calls
                .iter()
                .map(|tc| (tc.id.clone(), tc.name.clone()))
                .collect();

            // Collect answered IDs from the immediately following ToolResult items.
            let mut answered = std::collections::HashSet::new();
            let mut j = i + 1;
            while j < conversation.len() {
                if let ConversationItem::ToolResult(tr) = &conversation[j] {
                    answered.insert(tr.tool_call_id.clone());
                    j += 1;
                } else {
                    break;
                }
            }

            // Build synthetic results for unanswered calls, preserving call order.
            let synthetic: Vec<ConversationItem> = tool_calls
                .iter()
                .filter(|(id, _)| !answered.contains(id.as_ref()))
                .map(|(id, name)| {
                    ConversationItem::tool_result(
                        id.as_ref(),
                        synthetic_dangling_result_text(name, reason),
                    )
                })
                .collect();

            if !synthetic.is_empty() {
                repairs.push((j, synthetic));
            }

            i = j;
            continue;
        }
        i += 1;
    }

    // Phase 2: apply repairs in reverse index order so earlier indices stay valid.
    let total: usize = repairs.iter().map(|(_, s)| s.len()).sum();
    for (insert_at, synthetic) in repairs.into_iter().rev() {
        conversation.splice(insert_at..insert_at, synthetic);
    }
    total
}

/// Read-only counterpart to [`repair_dangling_tool_calls`]: returns `true` if
/// any assistant message has a tool call that is not answered by a `ToolResult`
/// in the immediately-following run of results.
///
/// Lets callers decide whether the repair *would* fire (and therefore already
/// signal a cancellation to the model) without mutating the conversation. Uses
/// the same forward-scan / immediately-following-results logic as
/// [`repair_dangling_tool_calls`], short-circuiting on the first unanswered call.
pub fn has_dangling_tool_calls(conversation: &[ConversationItem]) -> bool {
    let mut i = 0;
    while i < conversation.len() {
        if let ConversationItem::Assistant(a) = &conversation[i]
            && !a.tool_calls.is_empty()
        {
            // Collect answered IDs from the immediately following ToolResults.
            let mut answered = std::collections::HashSet::new();
            let mut j = i + 1;
            while j < conversation.len() {
                if let ConversationItem::ToolResult(tr) = &conversation[j] {
                    answered.insert(tr.tool_call_id.clone());
                    j += 1;
                } else {
                    break;
                }
            }
            if a.tool_calls
                .iter()
                .any(|tc| !answered.contains(tc.id.as_ref()))
            {
                return true;
            }
            i = j;
            continue;
        }
        i += 1;
    }
    false
}

fn synthetic_dangling_result_text(name: &str, reason: DanglingToolCallReason) -> String {
    // Exhaustive match — no `_ =>` guard — so adding a new variant is a
    // compile-time error at every call site that renders these messages.
    match reason {
        DanglingToolCallReason::UserCancelled => {
            format!("Tool execution was cancelled by the user (tool `{name}` was not executed).")
        }
        DanglingToolCallReason::HarnessHalted { class } => format!(
            "Tool execution was halted by the harness ({class}); the tool `{name}` was not executed.",
        ),
    }
}

/// Remove duplicate `ToolResult` entries for the same `tool_call_id`.
///
/// When a tool call is cancelled (e.g. Ctrl-C or crash) and then later the
/// real result also arrives, the conversation can end up with two `ToolResult`
/// entries sharing the same `tool_call_id`.  The LLM API rejects this with
/// "each tool_use must have a single result".
///
/// This function scans the `ToolResult` items immediately following each
/// assistant message.  If a `tool_call_id` appears more than once, only the
/// **last** occurrence is kept (the real result), and earlier duplicates are
/// removed.
///
/// Returns the number of duplicate entries removed.
pub fn dedup_duplicate_tool_results(conversation: &mut Vec<ConversationItem>) -> usize {
    let mut total_removed = 0;
    let mut i = 0;

    while i < conversation.len() {
        // Look for assistant messages with tool calls.
        if let ConversationItem::Assistant(a) = &conversation[i]
            && !a.tool_calls.is_empty()
        {
            // Scan the run of ToolResult items immediately after.
            let start = i + 1;
            let mut end = start;
            while end < conversation.len() {
                if matches!(&conversation[end], ConversationItem::ToolResult(_)) {
                    end += 1;
                } else {
                    break;
                }
            }

            // Within [start..end), find duplicates by tool_call_id.
            // Keep the *last* occurrence of each id (the real result).
            if end > start {
                let mut seen = std::collections::HashMap::<String, usize>::new();
                let mut to_remove = Vec::<usize>::new();

                for (idx, item) in conversation.iter().enumerate().take(end).skip(start) {
                    if let ConversationItem::ToolResult(tr) = item
                        && let Some(prev) = seen.insert(tr.tool_call_id.clone(), idx)
                    {
                        // We've seen this id before — mark the *previous* for removal.
                        to_remove.push(prev);
                    }
                }

                if !to_remove.is_empty() {
                    // Remove in reverse order so indices stay valid.
                    to_remove.sort_unstable();
                    to_remove.reverse();
                    for idx in &to_remove {
                        conversation.remove(*idx);
                    }
                    total_removed += to_remove.len();
                    // Don't advance i — the window shifted, re-scan from same spot.
                    continue;
                }
            }

            i = end;
            continue;
        }
        i += 1;
    }

    total_removed
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod compaction_item_bridge_tests {
    use super::*;
    use pi_compaction::{CompactionItem, CompactionItemFactory, CompactionRole};

    #[test]
    fn role_maps_every_variant() {
        assert_eq!(
            CompactionItem::role(&ConversationItem::system("s")),
            CompactionRole::System
        );
        assert_eq!(
            CompactionItem::role(&ConversationItem::user("u")),
            CompactionRole::User
        );
        assert_eq!(
            CompactionItem::role(&ConversationItem::assistant("a")),
            CompactionRole::Assistant
        );
        assert_eq!(
            CompactionItem::role(&ConversationItem::tool_result("tc1", "r")),
            CompactionRole::Tool
        );
        // BackendToolCall / Reasoning are semantically part of the assistant
        // turn — they must map to Assistant, never Tool.
        assert_eq!(
            CompactionItem::role(&ConversationItem::Reasoning(synthesized_reasoning_item(
                "t"
            ))),
            CompactionRole::Assistant
        );
    }

    #[test]
    fn text_is_none_when_empty_some_otherwise() {
        assert_eq!(
            CompactionItem::text(&ConversationItem::user("hello")),
            Some("hello".to_string())
        );
        // An assistant tool-only turn has empty text content -> None.
        let tool_only = ConversationItem::assistant_tool_calls(vec![ToolCall {
            id: "tc1".into(),
            name: "read_file".into(),
            arguments: "{}".into(),
        }]);
        assert_eq!(CompactionItem::text(&tool_only), None);
    }

    #[test]
    fn has_tool_requests_only_for_assistant_with_tool_calls() {
        let with_tools = ConversationItem::assistant_tool_calls(vec![ToolCall {
            id: "tc1".into(),
            name: "read_file".into(),
            arguments: "{}".into(),
        }]);
        assert!(CompactionItem::has_tool_requests(&with_tools));
        assert!(!CompactionItem::has_tool_requests(
            &ConversationItem::assistant("no tools")
        ));
        assert!(!CompactionItem::has_tool_requests(&ConversationItem::user(
            "u"
        )));
        assert!(!CompactionItem::has_tool_requests(
            &ConversationItem::tool_result("tc1", "r")
        ));
    }

    #[test]
    fn is_tool_result_default_tracks_role() {
        assert!(CompactionItem::is_tool_result(
            &ConversationItem::tool_result("tc1", "r")
        ));
        assert!(!CompactionItem::is_tool_result(&ConversationItem::user(
            "u"
        )));
    }

    #[test]
    fn metadata_accessors_are_conservative() {
        // grok-build has no structural compaction-summary marker, and no
        // id+name attachment refs, so both return empty/false.
        assert!(!CompactionItem::is_compaction_summary(
            &ConversationItem::user("u")
        ));
        assert!(!CompactionItem::is_compaction_summary(
            &ConversationItem::user_meta("summary")
        ));
        assert!(CompactionItem::attachment_refs(&ConversationItem::user("u")).is_empty());
    }

    /// The write seam must map each constructor to the matching
    /// `ConversationItem` with the `SyntheticReason` tag the replay /
    /// spawn-time idempotence guards rely on, so a compacted history rebuilt
    /// through the shared assembler is indistinguishable from the in-shell one.
    #[test]
    fn factory_constructors_preserve_synthetic_reason_tags() {
        let plain = <ConversationItem as CompactionItemFactory>::new_user("q".into());
        assert_matches_user_reason(&plain, None);

        let meta = <ConversationItem as CompactionItemFactory>::new_user_meta("m".into());
        assert_matches_user_reason(&meta, Some(SyntheticReason::CompactionMeta));

        let proj =
            <ConversationItem as CompactionItemFactory>::new_project_instructions("p".into());
        assert_matches_user_reason(&proj, Some(SyntheticReason::ProjectInstructions));

        let reminder = <ConversationItem as CompactionItemFactory>::new_system_reminder("r".into());
        assert_matches_user_reason(&reminder, Some(SyntheticReason::SystemReminder));
    }

    fn assert_matches_user_reason(item: &ConversationItem, expected: Option<SyntheticReason>) {
        let ConversationItem::User(parts) = item else {
            panic!("factory must produce a User item, got {item:?}");
        };
        assert_eq!(parts.synthetic_reason, expected);
    }
}

#[cfg(test)]
#[path = "conversation/test_support.rs"]
mod test_support;

#[cfg(test)]
#[path = "conversation/chat_completions_tests.rs"]
mod chat_completions_tests;


#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;
    use assert_matches::assert_matches;


    #[test]
    fn prior_turn_interrupt_serde_round_trip_and_unknown_fallback() {
        for (variant, wire) in [
            (PriorTurnInterrupt::MidTurnAbort, "\"mid_turn_abort\""),
            (
                PriorTurnInterrupt::PermissionRejected,
                "\"permission_rejected\"",
            ),
            (
                PriorTurnInterrupt::PermissionCancelled,
                "\"permission_cancelled\"",
            ),
        ] {
            assert_eq!(serde_json::to_string(&variant).unwrap(), wire);
            let back: PriorTurnInterrupt = serde_json::from_str(wire).unwrap();
            assert_eq!(back, variant);
        }
        // Forward-compat: an unknown wire string decodes to `Unknown`.
        let unknown: PriorTurnInterrupt = serde_json::from_str("\"some_future_cause\"").unwrap();
        assert_eq!(unknown, PriorTurnInterrupt::Unknown);
    }







    // ============================================================================
    // Encrypted Reasoning Tests
    // ============================================================================






    #[test]
    fn test_tool_definition_from_tool_spec() {
        let spec = ToolSpec {
            name: "my_tool".to_string(),
            description: Some("Does something".to_string()),
            parameters: serde_json::json!({"type": "object"}),
        };

        let def = ToolDefinition::function(
            spec.name.clone(),
            spec.description.clone(),
            spec.parameters.clone(),
        );

        assert_eq!(def.function.name, "my_tool");
        assert_eq!(def.function.description, Some("Does something".to_string()));
    }

    // ============================================================================
    // Edge Cases Tests
    // ============================================================================

    #[test]
    fn test_empty_content() {
        // Empty user message
        let user = ConversationItem::user("");
        assert_eq!(user.text_content(), "");

        // Empty assistant message
        let assistant = ConversationItem::assistant("");
        assert_eq!(assistant.text_content(), "");

        // Empty system message
        let system = ConversationItem::system("");
        assert_eq!(system.text_content(), "");
    }

    #[test]
    fn test_empty_tool_calls() {
        let assistant = ConversationItem::assistant_tool_calls(vec![]);
        let ConversationItem::Assistant(a) = assistant else {
            panic!("Expected Assistant item");
        };
        assert!(a.tool_calls.is_empty());
        assert!(a.content.is_empty());
    }

    #[test]
    fn test_user_with_only_image() {
        let parts = vec![ContentPart::Image {
            url: "https://example.com/image.png".into(),
        }];

        let user = ConversationItem::user_with_parts(parts);
        assert_eq!(user.text_content(), ""); // No text content
    }


    /// Same truncation pattern should also strip trailing ToolResult items
    /// that appear without their owning assistant (edge case from partial
    /// conversation state).
    #[test]
    fn test_btw_mid_turn_truncation_strips_partial_tool_result_run() {
        let mut items = vec![
            ConversationItem::user("hello"),
            ConversationItem::assistant("I'll search."),
            ConversationItem::assistant_tool_calls(vec![
                ToolCall {
                    id: "call_A".into(),
                    name: "grep".to_string(),
                    arguments: "{}".into(),
                },
                ToolCall {
                    id: "call_B".into(),
                    name: "read_file".to_string(),
                    arguments: "{}".into(),
                },
            ]),
            // Only one of two tool results arrived
            ConversationItem::tool_result("call_A", "match found"),
        ];

        while let Some(last) = items.last() {
            match last {
                ConversationItem::Assistant(a) if !a.tool_calls.is_empty() => {
                    items.pop();
                }
                ConversationItem::ToolResult(_) => {
                    items.pop();
                }
                _ => break,
            }
        }

        // The trailing tool_result and the assistant with tool_calls should
        // both be removed, leaving just user + assistant text.
        assert_eq!(items.len(), 2);
        assert!(matches!(items[0], ConversationItem::User(_)));
        assert!(matches!(items[1], ConversationItem::Assistant(_)));
    }

    /// truncate_bytes must not panic on a multi-byte char boundary.
    #[test]
    fn test_truncate_bytes_non_ascii() {
        // "路径" is 6 bytes (2 CJK chars × 3 bytes each).
        // Truncating at 4 would land inside the second char — must walk back to 3.
        let s = "路径";
        assert_eq!(s.len(), 6);
        assert_eq!(truncate_bytes(s, 4), "路"); // only 3 bytes fit
        assert_eq!(truncate_bytes(s, 3), "路"); // exact boundary
        assert_eq!(truncate_bytes(s, 6), s); // full string
        assert_eq!(truncate_bytes(s, 100), s); // larger than string
        assert_eq!(truncate_bytes(s, 0), ""); // zero

        // Emoji (4-byte): truncating at 5 must back up to 4.
        let e = "🎉!";
        assert_eq!(e.len(), 5); // 4 + 1
        assert_eq!(truncate_bytes(e, 5), "🎉!");
        assert_eq!(truncate_bytes(e, 4), "🎉");
        assert_eq!(truncate_bytes(e, 3), ""); // 3 < 4, walks back to 0
    }

    // ============================================================================
    // conversation_truncate_for_prompt Tests
    // ============================================================================















    // ============================================================================
    // transform_conversation_cwd Tests
    // ============================================================================








    // ============================================================================
    // transform_conversation_cwd Tool Call & Edge Case Tests
    // ============================================================================









    // ============================================================================
    // ConversationResponse Tests
    // ============================================================================









    // ============================================================================
    // StopReason Conversion Tests
    // ============================================================================


    // ============================================================================
    // Builder Pattern Tests
    // ============================================================================





    // ============================================================================
    // Serialization Tests
    // ============================================================================

    #[test]
    fn test_conversation_item_serialization() {
        let items = vec![
            ConversationItem::system("System prompt"),
            ConversationItem::user("User message"),
            ConversationItem::assistant("Assistant response"),
            ConversationItem::tool_result("call_1", "Tool output"),
        ];

        for item in &items {
            let json = serde_json::to_string(item).expect("Should serialize");
            let back: ConversationItem = serde_json::from_str(&json).expect("Should deserialize");
            assert_eq!(item.text_content(), back.text_content());
        }
    }

    #[test]
    fn test_tool_call_serialization() {
        let tool_call = ToolCall {
            id: "call_123".into(),
            name: "bash".to_string(),
            arguments: r#"{"command": "ls"}"#.into(),
        };

        let json = serde_json::to_string(&tool_call).expect("Should serialize");
        let back: ToolCall = serde_json::from_str(&json).expect("Should deserialize");

        assert_eq!(back.id.as_ref(), "call_123");
        assert_eq!(back.name, "bash");
        assert_eq!(back.arguments.as_ref(), r#"{"command": "ls"}"#);
    }


    #[test]
    fn test_repair_no_tool_calls() {
        let mut conv = vec![
            ConversationItem::system("sys"),
            ConversationItem::user("hello"),
            ConversationItem::assistant("hi"),
        ];
        assert_eq!(
            repair_dangling_tool_calls(&mut conv, DanglingToolCallReason::UserCancelled),
            0
        );
        assert_eq!(conv.len(), 3);
    }

    #[test]
    fn test_repair_all_answered() {
        let mut conv = vec![
            assistant_with_calls(&[("c1", "read_file")]),
            ConversationItem::tool_result("c1", "ok"),
        ];
        assert_eq!(
            repair_dangling_tool_calls(&mut conv, DanglingToolCallReason::UserCancelled),
            0
        );
    }

    #[test]
    fn test_repair_single_dangling() {
        let mut conv = vec![
            ConversationItem::user("hello"),
            assistant_with_calls(&[("c1", "run_terminal_cmd")]),
        ];
        assert_eq!(
            repair_dangling_tool_calls(&mut conv, DanglingToolCallReason::UserCancelled),
            1
        );
        assert_eq!(conv.len(), 3);
        assert_matches!(&conv[2], ConversationItem::ToolResult(tr) => {
            assert_eq!(tr.tool_call_id, "c1");
            assert!(tr.content.contains("cancelled"));
            assert!(tr.content.contains("run_terminal_cmd"));
        });
    }

    #[test]
    fn test_has_dangling_tool_calls() {
        // No tool calls → not dangling.
        assert!(!has_dangling_tool_calls(&[
            ConversationItem::user("hello"),
            ConversationItem::assistant("hi"),
        ]));
        // Fully answered tool call → not dangling.
        assert!(!has_dangling_tool_calls(&[
            assistant_with_calls(&[("c1", "read_file")]),
            ConversationItem::tool_result("c1", "ok"),
        ]));
        // Unanswered tool call (mid-tool / parked-on-permission case) → dangling.
        assert!(has_dangling_tool_calls(&[
            ConversationItem::user("hello"),
            assistant_with_calls(&[("c1", "run_terminal_cmd")]),
        ]));
        // Partially answered parallel calls → dangling.
        assert!(has_dangling_tool_calls(&[
            assistant_with_calls(&[("c1", "a"), ("c2", "b")]),
            ConversationItem::tool_result("c1", "ok"),
        ]));
    }

    #[test]
    fn test_repair_single_dangling_harness_halted() {
        let mut conv = vec![
            ConversationItem::user("hello"),
            assistant_with_calls(&[("c1", "run_terminal_cmd")]),
        ];
        assert_eq!(
            repair_dangling_tool_calls(
                &mut conv,
                DanglingToolCallReason::HarnessHalted {
                    class: "policy_guard",
                },
            ),
            1
        );
        assert_eq!(conv.len(), 3);
        assert_matches!(&conv[2], ConversationItem::ToolResult(tr) => {
            assert_eq!(tr.tool_call_id, "c1");
            assert_eq!(
                tr.content.as_ref(),
                "Tool execution was halted by the harness (policy_guard); \
                 the tool `run_terminal_cmd` was not executed.",
            );
            assert!(!tr.content.contains("user"));
        });
    }

    #[test]
    fn test_repair_multiple_dangling_with_harness_halted_preserves_order() {
        // Two parallel dangling tool calls, both rendered with the
        // harness-halted wording, must be appended in original call
        // order with each carrying its own tool name.
        let mut conv = vec![assistant_with_calls(&[
            ("read_call_1", "read_file"),
            ("grep_call_2", "grep"),
        ])];
        assert_eq!(
            repair_dangling_tool_calls(
                &mut conv,
                DanglingToolCallReason::HarnessHalted {
                    class: "policy_guard",
                },
            ),
            2
        );
        assert_eq!(conv.len(), 3);
        assert_matches!(&conv[1], ConversationItem::ToolResult(tr) => {
            assert_eq!(tr.tool_call_id, "read_call_1");
            assert!(tr.content.contains("`read_file`"));
            assert!(tr.content.contains("policy_guard"));
        });
        assert_matches!(&conv[2], ConversationItem::ToolResult(tr) => {
            assert_eq!(tr.tool_call_id, "grep_call_2");
            assert!(tr.content.contains("`grep`"));
        });
    }

    #[test]
    fn test_repair_multiple_dangling() {
        let mut conv = vec![assistant_with_calls(&[("c1", "read_file"), ("c2", "grep")])];
        assert_eq!(
            repair_dangling_tool_calls(&mut conv, DanglingToolCallReason::UserCancelled),
            2
        );
        assert_eq!(conv.len(), 3);
        assert_matches!(&conv[1], ConversationItem::ToolResult(tr) => {
            assert_eq!(tr.tool_call_id, "c1");
        });
        assert_matches!(&conv[2], ConversationItem::ToolResult(tr) => {
            assert_eq!(tr.tool_call_id, "c2");
        });
    }

    #[test]
    fn test_repair_partial() {
        // call_1 answered, call_2 not
        let mut conv = vec![
            assistant_with_calls(&[("c1", "read_file"), ("c2", "grep")]),
            ConversationItem::tool_result("c1", "file contents"),
        ];
        assert_eq!(
            repair_dangling_tool_calls(&mut conv, DanglingToolCallReason::UserCancelled),
            1
        );
        assert_eq!(conv.len(), 3);
        // Existing result stays at index 1, synthetic inserted after it
        assert_matches!(&conv[1], ConversationItem::ToolResult(tr) => {
            assert_eq!(tr.tool_call_id, "c1");
            assert_eq!(tr.content.as_ref(), "file contents");
        });
        assert_matches!(&conv[2], ConversationItem::ToolResult(tr) => {
            assert_eq!(tr.tool_call_id, "c2");
            assert!(tr.content.contains("cancelled"));
        });
    }

    #[test]
    fn test_repair_idempotent() {
        let mut conv = vec![
            assistant_with_calls(&[("c1", "run_terminal_cmd")]),
            ConversationItem::user("hi"),
        ];
        assert_eq!(
            repair_dangling_tool_calls(&mut conv, DanglingToolCallReason::UserCancelled),
            1
        );
        assert_eq!(conv.len(), 3);
        // Synthetic result inserted right after the assistant, before the user message
        assert_matches!(&conv[1], ConversationItem::ToolResult(tr) => {
            assert_eq!(tr.tool_call_id, "c1");
        });
        assert_matches!(&conv[2], ConversationItem::User(_));
        // Second call: nothing to repair
        assert_eq!(
            repair_dangling_tool_calls(&mut conv, DanglingToolCallReason::UserCancelled),
            0
        );
        assert_eq!(conv.len(), 3);
    }

    #[test]
    fn test_repair_first_turn_resolved_second_dangling() {
        // First turn fully resolved, second turn dangling
        let mut conv = vec![
            assistant_with_calls(&[("c1", "read_file")]),
            ConversationItem::tool_result("c1", "ok"),
            ConversationItem::assistant("done"),
            ConversationItem::user("second"),
            assistant_with_calls(&[("c2", "run_terminal_cmd")]),
        ];
        assert_eq!(
            repair_dangling_tool_calls(&mut conv, DanglingToolCallReason::UserCancelled),
            1
        );
        assert_eq!(conv.len(), 6);
        assert_matches!(&conv[5], ConversationItem::ToolResult(tr) => {
            assert_eq!(tr.tool_call_id, "c2");
        });
    }

    #[test]
    fn test_repair_dangling_before_text_only_assistant() {
        // First assistant has dangling tool call, second is text-only.
        // The full scan must still repair the first assistant's dangling call.
        let mut conv = vec![
            assistant_with_calls(&[("c1", "read_file")]),
            ConversationItem::assistant("text-only response"),
        ];
        assert_eq!(
            repair_dangling_tool_calls(&mut conv, DanglingToolCallReason::UserCancelled),
            1
        );
        assert_eq!(conv.len(), 3);
        assert_matches!(&conv[1], ConversationItem::ToolResult(tr) => {
            assert_eq!(tr.tool_call_id, "c1");
            assert!(tr.content.contains("cancelled"));
        });
        assert_matches!(&conv[2], ConversationItem::Assistant(a) => {
            assert!(a.tool_calls.is_empty());
        });
    }

    #[test]
    fn test_repair_inserts_after_last_tool_result() {
        // Assistant made 3 calls, first two answered, third dangling.
        // There's a user message after the tool results. The synthetic result
        // should be inserted after the last tool result, before the user message.
        let mut conv = vec![
            assistant_with_calls(&[("c1", "read_file"), ("c2", "grep"), ("c3", "bash")]),
            ConversationItem::tool_result("c1", "file contents"),
            ConversationItem::tool_result("c2", "grep results"),
        ];
        assert_eq!(
            repair_dangling_tool_calls(&mut conv, DanglingToolCallReason::UserCancelled),
            1
        );
        assert_eq!(conv.len(), 4);
        // c1 result at index 1, c2 result at index 2, synthetic c3 at index 3
        assert_matches!(&conv[3], ConversationItem::ToolResult(tr) => {
            assert_eq!(tr.tool_call_id, "c3");
            assert!(tr.content.contains("cancelled"));
        });
    }

    #[test]
    fn test_repair_inserts_before_trailing_user_message() {
        // Assistant made calls, no answers, then user sent a message.
        // Synthetic results should go right after the assistant, before the user message.
        let mut conv = vec![
            ConversationItem::user("do stuff"),
            assistant_with_calls(&[("c1", "read_file"), ("c2", "grep")]),
            ConversationItem::user("never mind"),
        ];
        assert_eq!(
            repair_dangling_tool_calls(&mut conv, DanglingToolCallReason::UserCancelled),
            2
        );
        assert_eq!(conv.len(), 5);
        // Original: [user, assistant, user]
        // After:    [user, assistant, tool(c1), tool(c2), user]
        assert_matches!(&conv[2], ConversationItem::ToolResult(tr) => {
            assert_eq!(tr.tool_call_id, "c1");
        });
        assert_matches!(&conv[3], ConversationItem::ToolResult(tr) => {
            assert_eq!(tr.tool_call_id, "c2");
        });
        assert_matches!(&conv[4], ConversationItem::User(_));
    }

    #[test]
    fn test_repair_multiple_assistants_dangling_throughout() {
        // Simulates an old session where the user interrupted multiple tool calls
        // across the conversation. All dangling calls must be repaired, not just
        // the last one.
        let mut conv = vec![
            ConversationItem::user("hello"),
            // Turn 1: assistant makes a call, user interrupts
            assistant_with_calls(&[("c1", "run_terminal_cmd")]),
            ConversationItem::user("no, the repo is already cloned"),
            // Turn 2: assistant works normally
            assistant_with_calls(&[("c2", "read_file")]),
            ConversationItem::tool_result("c2", "file contents"),
            ConversationItem::assistant("here's what I found"),
            // Turn 3: assistant makes a call, user interrupts again
            ConversationItem::user("now do something else"),
            assistant_with_calls(&[("c3", "run_terminal_cmd")]),
            ConversationItem::user("actually never mind"),
            // Turn 4: assistant makes a call, user interrupts yet again
            assistant_with_calls(&[("c4", "grep")]),
        ];
        // c1, c3, c4 are dangling; c2 is answered → 3 repairs
        assert_eq!(
            repair_dangling_tool_calls(&mut conv, DanglingToolCallReason::UserCancelled),
            3
        );
        // 10 original + 3 synthetic = 13
        assert_eq!(conv.len(), 13);
        // After repair the conversation should be:
        //  0: user("hello")
        //  1: assistant([c1])
        //  2: tool_result(c1)  ← synthetic
        //  3: user("no, the repo is already cloned")
        //  4: assistant([c2])
        //  5: tool_result(c2)
        //  6: assistant("here's what I found")
        //  7: user("now do something else")
        //  8: assistant([c3])
        //  9: tool_result(c3)  ← synthetic
        // 10: user("actually never mind")
        // 11: assistant([c4])
        // 12: tool_result(c4)  ← synthetic
        assert_matches!(&conv[2], ConversationItem::ToolResult(tr) => {
            assert_eq!(tr.tool_call_id, "c1");
            assert!(tr.content.contains("cancelled"));
        });
        assert_matches!(&conv[9], ConversationItem::ToolResult(tr) => {
            assert_eq!(tr.tool_call_id, "c3");
            assert!(tr.content.contains("cancelled"));
        });
        assert_matches!(&conv[12], ConversationItem::ToolResult(tr) => {
            assert_eq!(tr.tool_call_id, "c4");
            assert!(tr.content.contains("cancelled"));
        });
        // Idempotent: second run should find nothing
        assert_eq!(
            repair_dangling_tool_calls(&mut conv, DanglingToolCallReason::UserCancelled),
            0
        );
    }

    // ====================================================================
    // dedup_duplicate_tool_results tests
    // ====================================================================

    #[test]
    fn test_dedup_no_duplicates() {
        let mut conv = vec![
            assistant_with_calls(&[("c1", "read_file"), ("c2", "grep")]),
            ConversationItem::tool_result("c1", "ok"),
            ConversationItem::tool_result("c2", "found it"),
        ];
        assert_eq!(dedup_duplicate_tool_results(&mut conv), 0);
        assert_eq!(conv.len(), 3);
    }

    #[test]
    fn test_dedup_single_duplicate_keeps_last() {
        // This is the exact bug scenario: cancelled result followed by real result.
        let mut conv = vec![
            assistant_with_calls(&[("c1", "run_terminal_cmd")]),
            ConversationItem::tool_result(
                "c1",
                "Tool execution was cancelled by the user (tool `run_terminal_cmd` was not executed).",
            ),
            ConversationItem::tool_result("c1", "exit: 0\nreal output here"),
        ];
        assert_eq!(dedup_duplicate_tool_results(&mut conv), 1);
        assert_eq!(conv.len(), 2); // assistant + 1 tool_result
        assert_matches!(&conv[1], ConversationItem::ToolResult(tr) => {
            assert_eq!(tr.tool_call_id, "c1");
            assert!(tr.content.contains("real output here"));
        });
    }

    #[test]
    fn test_dedup_multiple_calls_one_has_dup() {
        let mut conv = vec![
            assistant_with_calls(&[("c1", "read_file"), ("c2", "grep")]),
            ConversationItem::tool_result("c1", "cancelled"),
            ConversationItem::tool_result("c2", "found it"),
            ConversationItem::tool_result("c1", "real content"),
        ];
        assert_eq!(dedup_duplicate_tool_results(&mut conv), 1);
        assert_eq!(conv.len(), 3); // assistant + 2 tool_results
        // c1 should be the real content (last occurrence)
        let c1_results: Vec<_> = conv
            .iter()
            .filter_map(|item| {
                if let ConversationItem::ToolResult(tr) = item
                    && tr.tool_call_id == "c1"
                {
                    return Some(tr.content.as_ref());
                }
                None
            })
            .collect();
        assert_eq!(c1_results, vec!["real content"]);
    }

    #[test]
    fn test_dedup_no_tool_calls() {
        let mut conv = vec![
            ConversationItem::system("sys"),
            ConversationItem::user("hello"),
            ConversationItem::assistant("hi"),
        ];
        assert_eq!(dedup_duplicate_tool_results(&mut conv), 0);
        assert_eq!(conv.len(), 3);
    }

    #[test]
    fn test_dedup_empty_conversation() {
        let mut conv = vec![];
        assert_eq!(dedup_duplicate_tool_results(&mut conv), 0);
    }

    #[test]
    fn test_dedup_multiple_assistant_messages() {
        // Two assistant messages, each with a duplicate.
        let mut conv = vec![
            assistant_with_calls(&[("c1", "read_file")]),
            ConversationItem::tool_result("c1", "old"),
            ConversationItem::tool_result("c1", "new"),
            ConversationItem::user("ok"),
            assistant_with_calls(&[("c2", "grep")]),
            ConversationItem::tool_result("c2", "stale"),
            ConversationItem::tool_result("c2", "fresh"),
        ];
        assert_eq!(dedup_duplicate_tool_results(&mut conv), 2);
        assert_eq!(conv.len(), 5); // 2 assistants + 2 tool_results + 1 user
        assert_matches!(&conv[1], ConversationItem::ToolResult(tr) => {
            assert_eq!(tr.tool_call_id, "c1");
            assert_eq!(tr.content.as_ref(), "new");
        });
        assert_matches!(&conv[4], ConversationItem::ToolResult(tr) => {
            assert_eq!(tr.tool_call_id, "c2");
            assert_eq!(tr.content.as_ref(), "fresh");
        });
    }

    #[test]
    fn test_dedup_idempotent() {
        let mut conv = vec![
            assistant_with_calls(&[("c1", "read_file")]),
            ConversationItem::tool_result("c1", "cancelled"),
            ConversationItem::tool_result("c1", "real"),
        ];
        assert_eq!(dedup_duplicate_tool_results(&mut conv), 1);
        assert_eq!(conv.len(), 2);
        // Second run should be a no-op.
        assert_eq!(dedup_duplicate_tool_results(&mut conv), 0);
        assert_eq!(conv.len(), 2);
    }

    // ========== strip_images tests ==========








    /// The URL-scoped strip: listed URLs are stripped from both part kinds
    /// (User images → placeholder, ToolResult images removed), unlisted
    /// images survive, and the count reflects parts stripped.
    #[test]
    fn test_strip_images_by_url_strips_only_listed_urls() {
        let listed: Arc<str> = "data:image/png;base64,aaa".into();
        let mut user = ConversationItem::user("look");
        user.add_image(listed.to_string());
        user.add_image("data:image/png;base64,unlisted".to_string());
        let mut items = vec![
            user,
            ConversationItem::tool_result_with_images(
                "call_1",
                "read photo.png",
                vec![
                    ContentPart::Image {
                        url: listed.clone(),
                    },
                    ContentPart::Image {
                        url: "data:image/png;base64,unlisted".into(),
                    },
                ],
            ),
        ];

        assert_eq!(strip_images_by_url(&mut items, &[listed]), 2);

        // The whole safety case for persisting via `replace_history`: an
        // in-place strip never changes item count or ordering.
        assert_eq!(items.len(), 2, "strip must never add or remove items");

        let ConversationItem::User(u) = &items[0] else {
            panic!("expected User");
        };
        assert!(
            u.content.iter().any(|p| matches!(
                p,
                ContentPart::Text { text } if text.as_ref() == IMAGE_STRIP_PLACEHOLDER
            )),
            "listed user image must be replaced by the strip placeholder: {:?}",
            u.content
        );
        let user_image_urls: Vec<_> = u
            .content
            .iter()
            .filter_map(|p| match p {
                ContentPart::Image { url } => Some(url.as_ref()),
                _ => None,
            })
            .collect();
        assert_eq!(
            user_image_urls,
            ["data:image/png;base64,unlisted"],
            "listed user image replaced, unlisted survives"
        );
        let ConversationItem::ToolResult(t) = &items[1] else {
            panic!("expected ToolResult");
        };
        assert!(
            matches!(&t.images[..], [ContentPart::Image { url }] if url.contains("unlisted")),
            "listed tool image removed, unlisted survives: {:?}",
            t.images
        );
    }

    #[test]
    fn test_tool_result_with_images_serde_round_trip() {
        let item = ConversationItem::tool_result_with_images(
            "call_1",
            "Read image file: photo.png",
            vec![ContentPart::Image {
                url: "data:image/png;base64,iVBOR".into(),
            }],
        );
        let json = serde_json::to_string(&item).expect("serialize");
        let back: ConversationItem = serde_json::from_str(&json).expect("deserialize");

        if let ConversationItem::ToolResult(t) = &back {
            assert_eq!(t.images.len(), 1);
            assert!(matches!(&t.images[0], ContentPart::Image { url } if url.contains("iVBOR")));
        } else {
            panic!("Expected ToolResult");
        }
    }

    #[test]
    fn test_tool_result_without_images_serde_omits_field() {
        let item = ConversationItem::tool_result("call_1", "just text");
        let json = serde_json::to_string(&item).expect("serialize");
        // "images" key should not appear in JSON when empty
        assert!(
            !json.contains("images"),
            "empty images should be omitted: {json}"
        );

        let back: ConversationItem = serde_json::from_str(&json).expect("deserialize");
        if let ConversationItem::ToolResult(t) = &back {
            assert!(t.images.is_empty());
        } else {
            panic!("Expected ToolResult");
        }
    }

    // ── SyntheticReason tests ─────────────────────────────────────────────────

    /// Real user messages must have `synthetic_reason = None`.
    #[test]
    fn user_message_has_no_synthetic_reason() {
        let item = ConversationItem::user("hello");
        if let ConversationItem::User(u) = item {
            assert!(
                u.synthetic_reason.is_none(),
                "real user messages must not have a synthetic_reason"
            );
        } else {
            panic!("expected User variant");
        }
    }

    /// Historical `doom_loop_warning` tags deserialize as Unknown after removal.
    #[test]
    fn historical_doom_loop_warning_deserializes_as_unknown() {
        let json = serde_json::json!({
            "type": "user",
            "content": [{"type": "text", "text": "legacy"}],
            "synthetic_reason": "doom_loop_warning"
        });
        let item: ConversationItem = serde_json::from_value(json).expect("deserialize");
        if let ConversationItem::User(u) = item {
            assert_eq!(u.synthetic_reason, Some(SyntheticReason::Unknown));
        } else {
            panic!("expected User variant");
        }
    }

    #[test]
    fn working_directory_switch_round_trips_generation() {
        let item = ConversationItem::working_directory_switch("moved", 7);
        let json = serde_json::to_value(&item).expect("serialize");
        assert_eq!(json["synthetic_reason"], "working_directory_switch");
        assert_eq!(json["cwd_generation"], 7);
        let back: ConversationItem = serde_json::from_value(json).expect("deserialize");
        assert_eq!(back.working_directory_switch_generation(), Some(7));
    }

    #[test]
    fn legacy_user_defaults_cwd_generation_to_none() {
        let item: ConversationItem = serde_json::from_value(serde_json::json!({
            "type": "user",
            "content": [{"type": "text", "text": "hello"}],
            "synthetic_reason": "system_reminder"
        }))
        .expect("deserialize legacy user");
        let ConversationItem::User(user) = item else {
            panic!("expected user");
        };
        assert!(user.cwd_generation.is_none());
    }

    /// `synthetic_reason` round-trips through JSON.  Old sessions that omit
    /// the field entirely deserialize as `None` (via `#[serde(default)]`);
    /// sessions with the field preserve the value.
    #[test]
    fn synthetic_reason_json_roundtrip() {
        // New: has synthetic_reason.
        let item = ConversationItem::system_reminder("test");
        let json = serde_json::to_value(&item).expect("serialize");
        assert_eq!(
            json["synthetic_reason"],
            serde_json::json!("system_reminder"),
            "synthetic_reason must serialize as snake_case string"
        );
        let back: ConversationItem = serde_json::from_value(json).expect("deserialize");
        if let ConversationItem::User(u) = back {
            assert_eq!(u.synthetic_reason, Some(SyntheticReason::SystemReminder));
        } else {
            panic!("expected User variant after round-trip");
        }

        // Old JSONL without the field must deserialize as None.
        let old_json = serde_json::json!({
            "type": "user",
            "content": [{"type": "text", "text": "hello"}]
        });
        let old: ConversationItem = serde_json::from_value(old_json).expect("deserialize old");
        if let ConversationItem::User(u) = old {
            assert!(
                u.synthetic_reason.is_none(),
                "old sessions without synthetic_reason must deserialize as None"
            );
        } else {
            panic!("expected User variant for old JSON");
        }
    }

    /// Real user messages must NOT serialize the `synthetic_reason` key at all
    /// (ensured by `skip_serializing_if = "Option::is_none"`).
    #[test]
    fn real_user_message_omits_synthetic_reason_key() {
        let item = ConversationItem::user("hello");
        let json = serde_json::to_value(&item).expect("serialize");
        assert!(
            json.get("synthetic_reason").is_none(),
            "real user messages must not include synthetic_reason in JSON"
        );
    }

    // -----------------------------------------------------------------------
    // user_meta / CompactionMeta tests
    // -----------------------------------------------------------------------

    #[test]
    fn user_meta_tagged_correctly() {
        let item = ConversationItem::user_meta("file contents here");
        if let ConversationItem::User(u) = item {
            assert_eq!(u.synthetic_reason, Some(SyntheticReason::CompactionMeta));
        } else {
            panic!("expected User variant");
        }
    }

    #[test]
    fn user_meta_content_preserved() {
        let text = "  1→use jwt::Claims;";
        let item = ConversationItem::user_meta(text);
        assert_eq!(item.text_content(), text);
    }

    #[test]
    fn user_meta_serde_roundtrip() {
        let item = ConversationItem::user_meta("test");
        let json = serde_json::to_value(&item).expect("serialize");
        assert_eq!(
            json["synthetic_reason"],
            serde_json::json!("compaction_meta")
        );
        let back: ConversationItem = serde_json::from_value(json).expect("deserialize");
        if let ConversationItem::User(u) = back {
            assert_eq!(u.synthetic_reason, Some(SyntheticReason::CompactionMeta));
        } else {
            panic!("expected User variant after round-trip");
        }
    }

    #[test]
    fn system_reminder_tagged_correctly() {
        let item = ConversationItem::system_reminder("<system-reminder>test</system-reminder>");
        if let ConversationItem::User(u) = item {
            assert_eq!(u.synthetic_reason, Some(SyntheticReason::SystemReminder));
        } else {
            panic!("expected User variant");
        }
    }

    #[test]
    fn system_reminder_serde_roundtrip() {
        let item = ConversationItem::system_reminder("test");
        let json = serde_json::to_value(&item).expect("serialize");
        assert_eq!(
            json["synthetic_reason"],
            serde_json::json!("system_reminder")
        );
        let back: ConversationItem = serde_json::from_value(json).expect("deserialize");
        if let ConversationItem::User(u) = back {
            assert_eq!(u.synthetic_reason, Some(SyntheticReason::SystemReminder));
        } else {
            panic!("expected User variant after round-trip");
        }
    }

    #[test]
    fn auto_continue_tagged_correctly() {
        let item = ConversationItem::auto_continue("keep going");
        if let ConversationItem::User(u) = item {
            assert_eq!(u.synthetic_reason, Some(SyntheticReason::AutoContinue));
        } else {
            panic!("expected User variant");
        }
    }

    #[test]
    fn auto_continue_serde_roundtrip() {
        let item = ConversationItem::auto_continue("keep going");
        let json = serde_json::to_value(&item).expect("serialize");
        assert_eq!(json["synthetic_reason"], serde_json::json!("auto_continue"));
        let back: ConversationItem = serde_json::from_value(json).expect("deserialize");
        if let ConversationItem::User(u) = back {
            assert_eq!(u.synthetic_reason, Some(SyntheticReason::AutoContinue));
        } else {
            panic!("expected User variant after round-trip");
        }
    }

    #[test]
    fn auto_recovery_tagged_correctly() {
        let item = ConversationItem::auto_recovery("try again");
        if let ConversationItem::User(u) = item {
            assert_eq!(u.synthetic_reason, Some(SyntheticReason::AutoRecovery));
        } else {
            panic!("expected User variant");
        }
    }

    #[test]
    fn auto_recovery_serde_roundtrip() {
        let item = ConversationItem::auto_recovery("try again");
        let json = serde_json::to_value(&item).expect("serialize");
        assert_eq!(json["synthetic_reason"], serde_json::json!("auto_recovery"));
        let back: ConversationItem = serde_json::from_value(json).expect("deserialize");
        if let ConversationItem::User(u) = back {
            assert_eq!(u.synthetic_reason, Some(SyntheticReason::AutoRecovery));
        } else {
            panic!("expected User variant after round-trip");
        }
    }

    /// `project_instructions` must be tagged with `ProjectInstructions` and
    /// preserve the text intact in a single `ContentPart::Text` part.
    #[test]
    fn project_instructions_tagged_correctly() {
        let item = ConversationItem::project_instructions("foo");
        if let ConversationItem::User(u) = item {
            assert_eq!(
                u.synthetic_reason,
                Some(SyntheticReason::ProjectInstructions),
                "project_instructions must carry SyntheticReason::ProjectInstructions"
            );
            match u.content.as_slice() {
                [ContentPart::Text { text }] => {
                    assert_eq!(
                        text.as_ref(),
                        "foo",
                        "text content must be preserved verbatim"
                    );
                }
                other => panic!("expected single text part, got {other:?}"),
            }
        } else {
            panic!("expected User variant");
        }
    }

    /// The text content of a project-instructions message is preserved
    /// unchanged through `text_content()`.
    #[test]
    fn project_instructions_content_preserved() {
        let text = "# AGENTS.md\n\nProject conventions go here.";
        let item = ConversationItem::project_instructions(text);
        assert_eq!(item.text_content(), text);
    }

    /// Serializes to snake_case `"project_instructions"` and round-trips
    /// back to the same variant.
    #[test]
    fn project_instructions_serde_roundtrip() {
        let item = ConversationItem::project_instructions("AGENTS.md body");
        let json = serde_json::to_value(&item).expect("serialize");
        assert_eq!(
            json["synthetic_reason"],
            serde_json::json!("project_instructions"),
            "synthetic_reason must serialize as snake_case string"
        );
        let back: ConversationItem = serde_json::from_value(json).expect("deserialize");
        if let ConversationItem::User(u) = back {
            assert_eq!(
                u.synthetic_reason,
                Some(SyntheticReason::ProjectInstructions)
            );
        } else {
            panic!("expected User variant after round-trip");
        }
    }

    #[test]
    fn agent_message_reason_round_trips() {
        let item = ConversationItem::agent_message("agent context");
        let json = serde_json::to_value(&item).expect("serialize");
        assert_eq!(json["synthetic_reason"], "agent_message");
        let back: ConversationItem = serde_json::from_value(json).expect("deserialize");
        assert!(matches!(
            back,
            ConversationItem::User(UserItem {
                synthetic_reason: Some(SyntheticReason::AgentMessage),
                ..
            })
        ));
    }

    #[test]
    fn parent_agent_message_alias_deserializes() {
        let payload = serde_json::json!({
            "type": "user",
            "content": [{"type": "text", "text": "agent context"}],
            "synthetic_reason": "parent_agent_message"
        });
        let item: ConversationItem =
            serde_json::from_value(payload).expect("deserialize staged spelling");
        assert!(matches!(
            item,
            ConversationItem::User(UserItem {
                synthetic_reason: Some(SyntheticReason::AgentMessage),
                ..
            })
        ));
    }

    /// Forward-compat regression guard for the `#[serde(other)]` arm:
    /// payloads from newer clients with an unknown `synthetic_reason` value
    /// must deserialize as `Some(SyntheticReason::Unknown)` rather than
    /// failing.
    #[test]
    fn unknown_synthetic_reason_deserializes_for_forward_compat() {
        let payload = serde_json::json!({
            "type": "user",
            "content": [{"type": "text", "text": "hello"}],
            "synthetic_reason": "some_future_variant"
        });
        let item: ConversationItem =
            serde_json::from_value(payload).expect("deserialize forward-compat payload");
        if let ConversationItem::User(u) = item {
            assert_eq!(u.synthetic_reason, Some(SyntheticReason::Unknown));
            assert!(u.synthetic_reason.as_ref().unwrap().starts_prompt_turn());
        } else {
            panic!("expected User variant");
        }
    }






    // ============================================================================
    // Reasoning-as-sibling regression tests
    //
    // These pin the invariants that motivated this refactor:
    //
    // 1. `tco_*` reasoning items from parallel backend tool calls round-trip
    //    losslessly as N sibling `Reasoning` items (a prior data-loss
    //    bug — was last-write-wins on `AssistantItem.reasoning`).
    //
    // 2. Multi-turn conversations preserve emission order
    //    `[Sys, U1, R, BTC*, A1, U2, R, BTC*, A2, ...]` rather than
    //    `[Sys, U1, ..., UN, R*, A*]` (a prior ordering bug that
    //    torched the server-side prefix cache).
    //
    // 3. `conversation_to_chat_messages` folds preceding Reasoning siblings
    //    into the next assistant's `reasoning_content` for the
    //    chat-completions wire path.
    //
    // 4. `patch_reasoning_text_types` injects the `type: "reasoning_text"`
    //    discriminator on nested `content[]` items that async-openai's
    //    derived Serialize omits.
    // ============================================================================





    // ========================================================================
    // upgrade_legacy_reasoning — legacy in-memory reconstruction
    // ========================================================================
    //
    // Three legacy on-disk shapes that the on-read upgrader must lift to
    // sibling Reasoning / BackendToolCall items:
    //
    //   1. v1 assistant with `raw_output: Vec<OutputItem>` (backend-search era)
    //   2. v1 assistant with singular `reasoning: ReasoningContent`
    //      (earlier grok-build / chat-completions written as v1)
    //   3. v0 `ChatRequestMessage` with top-level `reasoning_content`
    //
    // Idempotent (current-format rows produce zero siblings) — verified by
    // `upgrade_is_idempotent_on_post_pr_rows`.








    /// Rows and request fields written before the local `rs` types replaced
    /// the `async-openai` ones. The fixture is the JSON that the old types
    /// produced (checked against the old build), so a session file on disk
    /// must load and save back byte for byte.
    #[test]
    fn old_session_items_round_trip_byte_for_byte() {
        let fixture = include_str!("conversation/fixtures/old_session_items.json");
        let doc: serde_json::Value = serde_json::from_str(fixture).unwrap();

        let items: Vec<ConversationItem> =
            serde_json::from_value(doc["items"].clone()).expect("old session rows still load");
        assert_eq!(items.len(), 11);
        assert_eq!(
            items
                .iter()
                .filter(|i| matches!(i, ConversationItem::Reasoning(_)))
                .count(),
            3
        );
        assert_eq!(
            items
                .iter()
                .filter(|i| matches!(i, ConversationItem::BackendToolCall(_)))
                .count(),
            8
        );
        assert_eq!(
            serde_json::to_string(&items).unwrap(),
            serde_json::to_string(&doc["items"]).unwrap(),
            "rows must save back exactly as they were written"
        );

        let formats: Vec<rs::ResponseFormat> =
            serde_json::from_value(doc["response_formats"].clone())
                .expect("old response_format values still load");
        assert_eq!(
            serde_json::to_string(&formats).unwrap(),
            serde_json::to_string(&doc["response_formats"]).unwrap()
        );
    }

}
