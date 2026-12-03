//! Agent events (`types.py` `AgentEvent`) and the sink that receives them.

use async_trait::async_trait;
use serde_json::Value;

use crate::messages::{Message, ToolResultMessage};
use crate::stream::AssistantMessageEvent;
use crate::tool::ToolResult;

#[derive(Debug, Clone)]
pub enum AgentEventKind {
    AgentStart,
    AgentEnd {
        messages: Vec<Message>,
    },
    TurnStart,
    TurnEnd {
        message: Message,
        tool_results: Vec<ToolResultMessage>,
    },
    MessageStart {
        message: Message,
    },
    MessageUpdate {
        message: Message,
        assistant_message_event: Box<AssistantMessageEvent>,
    },
    MessageEnd {
        message: Message,
    },
    ToolExecutionStart {
        tool_call_id: String,
        tool_name: String,
        args: Value,
    },
    ToolExecutionUpdate {
        tool_call_id: String,
        tool_name: String,
        args: Value,
        partial_result: ToolResult,
    },
    ToolExecutionEnd {
        tool_call_id: String,
        tool_name: String,
        result: ToolResult,
        is_error: bool,
    },
}

impl AgentEventKind {
    pub fn type_name(&self) -> &'static str {
        match self {
            Self::AgentStart => "agent_start",
            Self::AgentEnd { .. } => "agent_end",
            Self::TurnStart => "turn_start",
            Self::TurnEnd { .. } => "turn_end",
            Self::MessageStart { .. } => "message_start",
            Self::MessageUpdate { .. } => "message_update",
            Self::MessageEnd { .. } => "message_end",
            Self::ToolExecutionStart { .. } => "tool_execution_start",
            Self::ToolExecutionUpdate { .. } => "tool_execution_update",
            Self::ToolExecutionEnd { .. } => "tool_execution_end",
        }
    }
}

/// An event with the correlation fields that the loop stamps on it.
///
/// `run_id` groups the events of one run; `turn_id` counts `turn_start` events (0 before the
/// first turn).
#[derive(Debug, Clone)]
pub struct AgentEvent {
    pub run_id: String,
    pub turn_id: u32,
    pub kind: AgentEventKind,
}

/// Receives the events of a run, in order. The loop waits for each `emit` to return.
#[async_trait]
pub trait EventSink: Send + Sync {
    async fn emit(&self, event: AgentEvent);
}

/// A sink that keeps nothing.
pub struct NullSink;

#[async_trait]
impl EventSink for NullSink {
    async fn emit(&self, _event: AgentEvent) {}
}
