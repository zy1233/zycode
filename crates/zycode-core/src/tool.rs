//! Tools that the agent loop runs (`types.py` `AgentTool`, `ToolAnnotations`).

use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::messages::ContentBlock;
use crate::stream::ToolSpec;

/// What a tool says about itself, named and meant as in the Model Context Protocol.
///
/// A key that is not set means "not declared". MCP's defaults assume the worst, so a tool that
/// declares nothing counts as one that changes things and reaches out (Invariant 8).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolAnnotations {
    #[serde(
        rename = "readOnlyHint",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub read_only_hint: Option<bool>,
    #[serde(
        rename = "destructiveHint",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub destructive_hint: Option<bool>,
    #[serde(
        rename = "idempotentHint",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub idempotent_hint: Option<bool>,
    #[serde(
        rename = "openWorldHint",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub open_world_hint: Option<bool>,
}

impl ToolAnnotations {
    pub const READ_ONLY: ToolAnnotations = ToolAnnotations {
        read_only_hint: Some(true),
        destructive_hint: None,
        idempotent_hint: None,
        open_world_hint: None,
    };

    /// Invariant 8: a call needs no question when the tool declares `readOnlyHint`, or
    /// declares that it is neither destructive nor open-world.
    pub fn declares_harmless(annotations: Option<&ToolAnnotations>) -> bool {
        let Some(a) = annotations else {
            return false;
        };
        a.read_only_hint == Some(true)
            || (a.destructive_hint == Some(false) && a.open_world_hint == Some(false))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionMode {
    Sequential,
    Parallel,
}

/// What a tool returns.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolResult {
    pub content: Vec<ContentBlock>,
    pub details: Value,
    pub terminate: Option<bool>,
    /// Data for the live `tool_execution_end` event only; never stored in the session.
    pub event_details: Option<Value>,
}

impl ToolResult {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            content: vec![ContentBlock::text(text)],
            details: Value::Null,
            terminate: None,
            event_details: None,
        }
    }

    pub fn with_details(mut self, details: Value) -> Self {
        self.details = details;
        self
    }

    /// The result that stands for a failure: the message as text, empty details.
    pub fn error(message: impl Into<String>) -> Self {
        Self::text(message).with_details(Value::Object(Default::default()))
    }
}

/// Partial results of a running tool.
pub type UpdateSink = Arc<dyn Fn(ToolResult) + Send + Sync>;

#[async_trait]
pub trait AgentTool: Send + Sync {
    fn name(&self) -> &str;
    fn label(&self) -> &str {
        self.name()
    }
    fn description(&self) -> &str;
    /// JSON schema of the arguments.
    fn parameters(&self) -> Value;
    fn annotations(&self) -> Option<ToolAnnotations> {
        None
    }
    fn execution_mode(&self) -> Option<ExecutionMode> {
        None
    }
    /// Fix up the arguments before validation (for example, old argument names).
    fn prepare_arguments(&self, args: Value) -> Value {
        args
    }
    /// Check the arguments and give the ones the hooks and [`AgentTool::execute`] get
    /// (`validate_tool_arguments`). A tool whose `pi-python` counterpart has a pydantic model
    /// checks them with that model (`zycode_safety::pydantic`); an `Err` is the error result
    /// the model sees. The default takes them as they are, as `pi-python` does for a tool
    /// whose parameters are a JSON schema (an MCP tool).
    fn validate_arguments(&self, args: Value) -> Result<Value, String> {
        Ok(args)
    }
    /// Run the tool. An `Err` becomes an error result that the model sees.
    async fn execute(
        &self,
        tool_call_id: &str,
        args: Value,
        signal: CancellationToken,
        on_update: UpdateSink,
    ) -> Result<ToolResult, String>;

    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: self.name().to_string(),
            description: self.description().to_string(),
            parameters: self.parameters(),
        }
    }
}

pub type ToolRef = Arc<dyn AgentTool>;
