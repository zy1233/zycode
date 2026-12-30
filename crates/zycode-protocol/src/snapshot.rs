//! RM-1 event replay, `daemon_epoch`, `event_seq`, and `SessionStateSnapshot` types (roadmap §3.2.3).

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Default bounded ring-buffer capacity in events (roadmap §3.2.3).
pub const DEFAULT_RING_MAX_EVENTS: usize = 2048;

/// Default bounded ring-buffer capacity in serialized UTF-8 bytes (8 MiB, roadmap §3.2.3).
pub const DEFAULT_RING_MAX_BYTES: usize = 8 * 1024 * 1024;

/// Maximum retained tail bytes per running tool's live output in `SessionStateSnapshot` (64 KiB).
pub const MAX_RUNNING_TOOL_OUTPUT_BYTES: usize = 64 * 1024;

/// ACP extension X12: the `_meta` key of a `tool_call` (and of a permission request's
/// `toolCall`) that names the tool itself, such as `bash`. ACP has no tool-name field, and
/// the `title` is for people. Register: `docs/specs/2026-11-05-acp-extension-registry.md`.
pub const ACP_TOOL_NAME_META: &str = "pi/toolName";

/// Default committed message window size in `SessionStateSnapshot`.
pub const DEFAULT_COMMITTED_WINDOW: usize = 200;

/// The most messages of one session that the daemon keeps. Then the oldest one goes, and the
/// numbers of the others (`history_start_index`) go down by one.
pub const MAX_RETAINED_MESSAGES: usize = 5000;

/// Coarse runtime status of a session.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    #[default]
    Idle,
    Busy,
    Aborting,
}

/// Context window utilization reported by ACP `usage_update`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct ContextUsage {
    pub used: u64,
    pub size: u64,
}

/// Kind of interactive approval request held by `ApprovalBroker`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalKind {
    #[default]
    ToolCall,
    ProjectTrust,
}

/// Option presented on an ACP `session/request_permission` prompt.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApprovalOption {
    pub option_id: String,
    pub name: String,
    pub kind: String,
}

/// Full structured record of an executing or finished tool call (persisted across TurnFinished & resync).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct ToolCallRecord {
    pub tool_call_id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_input: Option<Value>,
    #[serde(default)]
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i64>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub output: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diffs: Vec<FileDiff>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub progress_lines: Vec<String>,
    /// The structured progress of a sub-agent tool (`task`, `swarm`): the last one the agent
    /// sent (ACP extension X14, `_meta["pi/progress"]`).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::progress::known_progress"
    )]
    pub progress: Option<crate::progress::ToolProgress>,
    /// The structured result blocks of the call (`facts`, `table`): the last list the agent
    /// sent (ACP extension X15, `_meta["pi/blocks"]`).
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "crate::blocks::known_blocks"
    )]
    pub blocks: Vec<crate::blocks::ResultBlock>,
    /// The page of the call (ACP extension X17, `_meta["pi/mcpApp"]`), while its session is
    /// open in the engine that ran it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_app: Option<crate::mcp_app::McpAppRef>,
    /// Bounded live sub-agent events (ACP extension X16, `_meta["pi/subagentEvents"]`).
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "crate::subagent::known_subagent_events"
    )]
    pub subagent_events: Vec<crate::subagent::SubagentEvent>,
    /// Cumulative live per-`(actor, task_id)` usage retained outside the bounded transcript ring.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subagent_usage: Vec<crate::subagent::SubagentUsageEntry>,
    /// Number of older sub-agent transcript events evicted by bounds or committed history caps.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub subagent_events_dropped: u64,
    #[serde(default)]
    pub started_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at_ms: Option<u64>,
}

fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}

/// Retains `subagent_events` on at most [`crate::subagent::MAX_COMMITTED_SWARM_TRANSCRIPTS_PER_SESSION`]
/// newest committed tool calls per session; older calls keep `subagent_usage`, `progress`,
/// `blocks`, and `output`, recording evicted event counts in `subagent_events_dropped`.
pub fn trim_committed_swarm_transcripts<'a>(
    messages: impl DoubleEndedIterator<Item = &'a mut CommittedMessage>,
) {
    let mut kept = 0usize;
    for msg in messages.rev() {
        for tc in msg.tool_calls.iter_mut().rev() {
            if tc.subagent_events.is_empty() {
                continue;
            }
            if kept < crate::subagent::MAX_COMMITTED_SWARM_TRANSCRIPTS_PER_SESSION {
                kept += 1;
            } else {
                tc.subagent_events_dropped = tc
                    .subagent_events_dropped
                    .saturating_add(tc.subagent_events.len() as u64);
                tc.subagent_events.clear();
            }
        }
    }
}

/// Summary of an attachment included on a committed user message (no raw base64 bytes).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct MessageAttachment {
    pub kind: String,
    pub mime_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
}

/// A message already committed to JSONL v3 history.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct CommittedMessage {
    pub id: String,
    pub role: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<String>,
    pub timestamp_ms: u64,
    #[serde(default, skip_serializing_if = "is_false")]
    pub steered: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steer_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<MessageAttachment>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCallRecord>,
}

fn is_false(v: &bool) -> bool {
    !*v
}

/// Accumulated in-flight assistant turn before `message_end`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct InFlightAssistant {
    pub text: String,
    #[serde(default)]
    pub thinking: String,
    #[serde(default)]
    pub partial_tool_calls: Vec<String>,
}

impl InFlightAssistant {
    /// The model starts a new part of the turn (a tool call, a steered message). What it writes
    /// next is a new paragraph: without the blank line, the last word of one part and the first
    /// word of the next are one text. The daemon and each client do this at the same event, so
    /// their states stay equal.
    pub fn end_part(&mut self) {
        for part in [&mut self.text, &mut self.thinking] {
            if !part.is_empty() {
                while !part.ends_with("\n\n") {
                    part.push('\n');
                }
            }
        }
    }

    /// The text and the thinking of the finished turn. The line breaks at the end go: no part
    /// came after them.
    pub fn finish(mut self) -> (String, Option<String>) {
        for part in [&mut self.text, &mut self.thinking] {
            part.truncate(part.trim_end_matches('\n').len());
        }
        let thinking = (!self.thinking.is_empty()).then_some(self.thinking);
        (self.text, thinking)
    }
}

/// Live metadata and bounded output tail of an executing tool call.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RunningTool {
    pub tool_call_id: String,
    pub name: String,
    pub status: String,
    #[serde(default)]
    pub output_tail: String,
}

/// Pending HITL approval record held authoritatively by `ApprovalBroker`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct PendingApproval {
    pub request_id: String,
    pub session_id: String,
    pub tool_name: String,
    pub summary: String,
    pub payload: Value,
    pub requested_at_ms: u64,
    pub seq: u64,
    #[serde(default)]
    pub kind: ApprovalKind,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<ApprovalOption>,
    /// Optional structured sub-agent attribution (ACP extension X16, `_meta["pi/origin"]`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<crate::subagent::ApprovalOrigin>,
}

/// A form question that waits for the user's answer (`ask_user_question`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PendingQuestion {
    pub request_id: String,
    pub session_id: String,
    /// The parameters of the agent's ACP `session/elicitation` (`message`, `requestedSchema`,
    /// `_meta["pi/questions"]`, `toolCallId`).
    pub params: Value,
    pub requested_at_ms: u64,
}

/// Pending mid-turn steer entry (`X9`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PendingSteer {
    pub steer_id: String,
    pub preview: String,
    pub seq: u64,
}

/// Session runtime metadata embedded in `SessionStateSnapshot`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct SessionMeta {
    pub session_id: String,
    pub cwd: String,
    pub status: SessionStatus,
    pub engine: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default = "default_thinking_level")]
    pub thinking_level: String,
    #[serde(default = "default_permission_mode")]
    pub permission_mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_root: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_usage: Option<ContextUsage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_usage: Option<TokenUsage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_stop_reason: Option<String>,
    /// The models the agent offers (the options of its ACP `model` config option). Empty
    /// until the agent tells.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<ModelChoice>,
    /// The thinking levels the agent offers (its ACP `thinking_level` config option). Empty
    /// when the agent offers none (for example, reasoning is off in its configuration).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub thinking_levels: Vec<String>,
    /// The slash commands the agent offers (ACP `available_commands_update`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<SlashCommand>,
}

/// One model the agent offers.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ModelChoice {
    pub id: String,
    pub name: String,
}

/// One slash command the agent offers, without the leading `/`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SlashCommand {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
}

fn default_thinking_level() -> String {
    "off".to_owned()
}

fn default_permission_mode() -> String {
    "ask".to_owned()
}

/// Authoritative snapshot returned on `gap: true` attach (RM-1) and in-process `Lagged` resync (RM-6).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionStateSnapshot {
    pub snapshot_seq: u64,
    pub daemon_epoch: String,
    pub committed_messages: Vec<CommittedMessage>,
    #[serde(default)]
    pub has_more_history: bool,
    #[serde(default)]
    pub total_messages: usize,
    #[serde(default)]
    pub history_start_index: usize,
    pub in_flight_assistant: Option<InFlightAssistant>,
    pub running_tools: Vec<RunningTool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub active_tool_calls: Vec<ToolCallRecord>,
    pub pending_approvals: Vec<PendingApproval>,
    pub pending_steers: Vec<PendingSteer>,
    pub session_meta: SessionMeta,
}

/// The tokens one prompt used, as the agent reports them (the ACP `PromptResponse.usage`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct TokenUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thought_tokens: Option<u64>,
}

impl TokenUsage {
    /// Read the ACP `usage` object; `None` when it is missing or has no numbers.
    pub fn from_acp(usage: &Value) -> Option<Self> {
        let n = |key: &str| usage.get(key).and_then(Value::as_u64);
        let parsed = Self {
            input_tokens: n("inputTokens")?,
            output_tokens: n("outputTokens")?,
            total_tokens: n("totalTokens").unwrap_or(0),
            cache_read_tokens: n("cachedReadTokens"),
            cache_write_tokens: n("cachedWriteTokens"),
            thought_tokens: n("thoughtTokens"),
        };
        (parsed.input_tokens > 0 || parsed.output_tokens > 0).then_some(parsed)
    }
}

/// One file a tool call changed: the ACP `diff` tool call content.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileDiff {
    /// As the agent sent it; it can be relative to the session's folder.
    pub path: String,
    /// The text before the change; `None` for a new file or when the agent does not know it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_text: Option<String>,
    pub new_text: String,
}

impl FileDiff {
    /// The `diff` items of an ACP tool call `content` list. Items too large to carry
    /// (`max_bytes` for old and new text together) are left out.
    pub fn from_acp_content(content: &Value, max_bytes: usize) -> Vec<Self> {
        content
            .as_array()
            .into_iter()
            .flatten()
            .filter(|c| c.get("type").and_then(Value::as_str) == Some("diff"))
            .filter_map(|c| {
                let diff = Self {
                    path: c.get("path")?.as_str()?.to_owned(),
                    old_text: c.get("oldText").and_then(Value::as_str).map(str::to_owned),
                    new_text: c.get("newText")?.as_str()?.to_owned(),
                };
                let size = diff.new_text.len() + diff.old_text.as_ref().map_or(0, String::len);
                (size <= max_bytes && !diff.path.is_empty()).then_some(diff)
            })
            .collect()
    }
}

/// Strongly typed session events emitted on the daemon event bus.
///
/// To add, change or remove one, follow the rule at [`crate::PROTOCOL_VERSION`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SessionEventKind {
    SessionStatusChanged {
        status: SessionStatus,
    },
    SessionMetaUpdated {
        meta: SessionMeta,
    },
    TextDelta {
        delta: String,
    },
    ThinkingDelta {
        delta: String,
    },
    ToolStart {
        tool_call_id: String,
        /// Display title of the call (the ACP `title`).
        name: String,
        /// The tool's own name (`bash`, `edit`, ...) from the agent's `_meta["pi/toolName"]`
        /// (ACP extension X12), when the agent sends it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool_name: Option<String>,
        /// The call's arguments (the ACP `rawInput`), when the agent sends them.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        raw_input: Option<Value>,
    },
    ToolUpdate {
        tool_call_id: String,
        chunk: String,
    },
    /// The structured progress of a sub-agent tool (`task`, `swarm`), from the agent's
    /// `_meta["pi/progress"]` (ACP extension X14). It replaces the last one of the call. `None`:
    /// a card of a kind that this version does not know, so there is none to show.
    ToolProgress {
        tool_call_id: String,
        #[serde(default, deserialize_with = "crate::progress::known_progress")]
        progress: Option<crate::progress::ToolProgress>,
    },
    /// The structured result blocks of a tool call (`facts`, `table`), from the agent's
    /// `_meta["pi/blocks"]` (ACP extension X15). They replace the last list of the call.
    ToolBlocks {
        tool_call_id: String,
        #[serde(deserialize_with = "crate::blocks::known_blocks")]
        blocks: Vec<crate::blocks::ResultBlock>,
    },
    /// The call has a page that a client can open (ACP extension X17, `_meta["pi/mcpApp"]`).
    ToolMcpApp {
        tool_call_id: String,
        app: crate::mcp_app::McpAppRef,
    },
    /// Bounded live sub-agent events (ACP extension X16, `_meta["pi/subagentEvents"]`).
    SubagentEvents {
        tool_call_id: String,
        #[serde(deserialize_with = "crate::subagent::known_subagent_events")]
        events: Vec<crate::subagent::SubagentEvent>,
    },
    ToolEnd {
        tool_call_id: String,
        status: String,
        /// The files the call changed, as the agent reports them (ACP `diff` content).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        diffs: Vec<FileDiff>,
        /// The exit code of a shell command, when the agent reports one
        /// (`_meta.terminal_exit.exit_code` of the final `tool_call_update`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exit_code: Option<i64>,
        /// The final text of a call that streams to a terminal (the text blocks of the final
        /// `content`), when the agent sends one. The streamed parts can differ from it: the
        /// agent's `bash` tool sends a window of its last output, not every part.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<String>,
    },
    MessageCommitted {
        message: CommittedMessage,
    },
    ApprovalRequested {
        approval: PendingApproval,
    },
    ApprovalResolved {
        request_id: String,
        decision: String,
    },
    /// The agent asks the user a form question (`ask_user_question`, ACP `session/elicitation`).
    /// Only a client that declared [`crate::ClientCapabilitiesRequest::questions`] gets it: the
    /// daemon asks none when no such client is attached to the session.
    QuestionRequested {
        question: PendingQuestion,
    },
    /// The question was answered or closed. `action` is the ACP result's action: `accept`,
    /// `decline` or `cancel`.
    QuestionResolved {
        request_id: String,
        action: String,
    },
    SteerQueued {
        steer_id: String,
        preview: String,
    },
    SteerAnnounced {
        steer_id: String,
    },
    SteerCleared {
        steer_id: String,
        reason: String,
    },
    BtwDelta {
        btw_id: String,
        delta: String,
    },
    BtwDone {
        btw_id: String,
        stop_reason: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Context window usage reported by the agent (`sessionUpdate: "usage_update"`).
    ContextUsageUpdated {
        usage: ContextUsage,
    },
    /// The tokens of the prompt that is ending; comes just before its `TurnFinished`.
    TurnUsage {
        usage: TokenUsage,
    },
    TurnFinished {
        stop_reason: String,
    },
    Error {
        message: String,
    },
    /// An event of a type that this version does not know: the daemon is newer than the client.
    /// The client ignores it, but it keeps its place in the sequence, so there is no gap. A
    /// daemon never sends it.
    #[serde(other)]
    Unknown,
}

/// Ordered event envelope carrying monotonic `seq` within `(session_id, daemon_epoch)`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EventEnvelope {
    pub session_id: String,
    pub daemon_epoch: String,
    pub seq: u64,
    pub timestamp_ms: u64,
    pub event: SessionEventKind,
}

/// `zycode/daemon/attach` request parameters (roadmap §3.2.3).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AttachRequest {
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_epoch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_seq: Option<u64>,
}

/// `zycode/daemon/attach` response payload (roadmap §3.2.3).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AttachResponse {
    pub gap: bool,
    pub current_epoch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot_seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub events: Option<Vec<EventEnvelope>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<SessionStateSnapshot>,
}

/// Pure RM-1 gap decision predicate shared between daemon and conformance tests.
///
/// Returns `true` (`gap: true`, snapshot required) whenever:
/// 1. `last_epoch` or `after_seq` is absent (initial attach), OR
/// 2. `last_epoch != current_epoch` (daemon restarted), OR
/// 3. `after_seq + 1 < oldest_seq` (ring buffer evicted missed events), OR
/// 4. `after_seq > latest_seq` (client cursor is ahead of daemon state).
pub fn attach_needs_snapshot(
    current_epoch: &str,
    oldest_seq: u64,
    latest_seq: u64,
    last_epoch: Option<&str>,
    after_seq: Option<u64>,
) -> bool {
    match (last_epoch, after_seq) {
        (Some(ep), Some(seq)) => {
            ep != current_epoch || seq.saturating_add(1) < oldest_seq || seq > latest_seq
        }
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn each_part_of_a_turn_is_its_own_paragraph() {
        let mut turn = InFlightAssistant::default();
        turn.end_part();
        assert_eq!(turn, InFlightAssistant::default(), "nothing to end yet");
        turn.text.push_str("I read the file.");
        turn.thinking.push_str("Which file?\n");
        // Two tool calls of one step: one blank line.
        turn.end_part();
        turn.end_part();
        turn.text.push_str("It is fine.");
        assert_eq!(turn.text, "I read the file.\n\nIt is fine.");
        assert_eq!(turn.thinking, "Which file?\n\n");
        turn.end_part();
        assert_eq!(
            turn.finish(),
            (
                "I read the file.\n\nIt is fine.".to_owned(),
                Some("Which file?".to_owned())
            )
        );
        assert_eq!(InFlightAssistant::default().finish(), (String::new(), None));
    }

    #[test]
    fn token_usage_reads_the_acp_usage() {
        let usage = TokenUsage::from_acp(&json!({
            "inputTokens": 1200, "outputTokens": 34, "totalTokens": 2234,
            "cachedReadTokens": 1000,
        }))
        .unwrap();
        assert_eq!(usage.input_tokens, 1200);
        assert_eq!(usage.cache_read_tokens, Some(1000));
        assert_eq!(usage.cache_write_tokens, None);
        // No numbers, or none that count: no usage.
        assert!(TokenUsage::from_acp(&json!({})).is_none());
        assert!(TokenUsage::from_acp(&json!({ "inputTokens": 0, "outputTokens": 0 })).is_none());
        assert!(TokenUsage::from_acp(&json!({ "inputTokens": -1, "outputTokens": 3 })).is_none());
    }

    #[test]
    fn file_diffs_from_acp_content() {
        let content = json!([
            { "type": "content", "content": { "type": "text", "text": "x" } },
            { "type": "diff", "path": "/p/a.txt", "oldText": "a\n", "newText": "b\n" },
            { "type": "diff", "path": "b.txt", "newText": "new\n" },
            { "type": "diff", "path": "big.txt", "oldText": "0123456789", "newText": "x" },
            { "type": "diff", "newText": "no path" },
        ]);
        let diffs = FileDiff::from_acp_content(&content, 10);
        assert_eq!(diffs.len(), 2);
        assert_eq!(diffs[0].old_text.as_deref(), Some("a\n"));
        assert_eq!(
            (diffs[1].path.as_str(), diffs[1].old_text.as_ref()),
            ("b.txt", None)
        );
    }
}
