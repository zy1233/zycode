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

/// Coarse runtime status of a session.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    #[default]
    Idle,
    Busy,
    Aborting,
}

/// A message already committed to JSONL v3 history.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CommittedMessage {
    pub id: String,
    pub role: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<String>,
    pub timestamp_ms: u64,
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
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PendingApproval {
    pub request_id: String,
    pub session_id: String,
    pub tool_name: String,
    pub summary: String,
    pub payload: Value,
    pub requested_at_ms: u64,
    pub seq: u64,
}

/// Pending mid-turn steer entry (`X9`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PendingSteer {
    pub steer_id: String,
    pub preview: String,
    pub seq: u64,
}

/// Session runtime metadata embedded in `SessionStateSnapshot`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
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
    pub in_flight_assistant: Option<InFlightAssistant>,
    pub running_tools: Vec<RunningTool>,
    pub pending_approvals: Vec<PendingApproval>,
    pub pending_steers: Vec<PendingSteer>,
    pub session_meta: SessionMeta,
}

/// Strongly typed session events emitted on the daemon event bus.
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
    },
    ToolUpdate {
        tool_call_id: String,
        chunk: String,
    },
    ToolEnd {
        tool_call_id: String,
        status: String,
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
    TurnFinished {
        stop_reason: String,
    },
    Error {
        message: String,
    },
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
