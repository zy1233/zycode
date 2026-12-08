//! A tool of an MCP server as the model sees it (`Manager._definition` of `pi-mcp`).

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;
use tokio_util::sync::CancellationToken;
use zycode_core::tool::UpdateSink;
use zycode_core::{AgentTool, ToolAnnotations, ToolResult};
use zycode_safety::pytext;

use crate::connection::{ServerConnection, ToolInfo};
use crate::errors::error_text_for_model;
use crate::shape::{convert_call_result, shape};

/// `mcp__<server>__<tool>`: one tool of one server. The call goes through the connection, so a
/// reconnect makes the same tool call the new session.
pub struct McpTool {
    connection: Arc<ServerConnection>,
    /// The name of the tool on its server.
    tool: String,
    /// The name the model sees.
    name: String,
    label: String,
    description: String,
    parameters: Value,
    annotations: Option<ToolAnnotations>,
}

impl McpTool {
    pub(crate) fn new(connection: Arc<ServerConnection>, info: &ToolInfo, name: String) -> Self {
        let server = connection.name().to_string();
        let raw = info.description.clone().unwrap_or_default();
        let description = pytext::strip(&raw).to_string();
        // LangChain's `tool_call_schema` of a tool whose schema is a dict: the description of the
        // tool joins the schema when it has one.
        let mut parameters = info.input_schema.clone();
        if !raw.is_empty()
            && let Value::Object(map) = &mut parameters
        {
            map.insert("description".into(), Value::String(raw));
        }
        Self {
            description: if description.is_empty() {
                format!("The tool \"{}\" of the MCP server \"{server}\".", info.name)
            } else {
                description
            },
            label: format!("{server}: {}", info.name),
            tool: info.name.clone(),
            name,
            parameters,
            annotations: info.annotations.clone(),
            connection,
        }
    }

    /// The server of the tool.
    pub fn server(&self) -> &str {
        self.connection.name()
    }

    /// The name of the tool on its server.
    pub fn tool(&self) -> &str {
        &self.tool
    }
}

#[async_trait]
impl AgentTool for McpTool {
    fn name(&self) -> &str {
        &self.name
    }

    fn label(&self) -> &str {
        &self.label
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn parameters(&self) -> Value {
        self.parameters.clone()
    }

    fn annotations(&self) -> Option<ToolAnnotations> {
        self.annotations.clone()
    }

    async fn execute(
        &self,
        _tool_call_id: &str,
        args: Value,
        signal: CancellationToken,
        _on_update: UpdateSink,
    ) -> Result<ToolResult, String> {
        let (raw, has_output_schema) = self.connection.call(&self.tool, args, &signal).await?;
        match convert_call_result(&raw, &self.tool, has_output_schema) {
            Ok((blocks, structured)) => Ok(shape(blocks, structured, self.server(), &self.tool)),
            // the server answered, with an error (or with content that cannot be shown)
            Err(text) => Err(error_text_for_model(&text, self.connection.secrets())),
        }
    }
}
