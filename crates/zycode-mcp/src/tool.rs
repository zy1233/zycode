//! A tool of an MCP server as the model sees it (`Manager._definition` of `pi-mcp`).

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use zycode_core::tool::UpdateSink;
use zycode_core::{AgentTool, ToolAnnotations, ToolResult};
use zycode_safety::pytext;

use crate::apps::{AppCall, AppStore};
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
    /// The page of the tool and where its calls are kept for it (MCP Apps, when they are on).
    app: Option<(String, Arc<AppStore>)>,
}

impl McpTool {
    pub(crate) fn new(
        connection: Arc<ServerConnection>,
        info: &ToolInfo,
        name: String,
        apps: Option<Arc<AppStore>>,
    ) -> Self {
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
            app: info.ui.resource_uri.clone().zip(apps),
            connection,
        }
    }

    /// The server of the tool.
    pub fn server(&self) -> &str {
        self.connection.name()
    }

    /// Its calls have a page for the user (MCP Apps, when they are on).
    pub(crate) fn has_page(&self) -> bool {
        self.app.is_some()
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
        tool_call_id: &str,
        args: Value,
        signal: CancellationToken,
        _on_update: UpdateSink,
    ) -> Result<ToolResult, String> {
        let for_page = self.app.as_ref().map(|_| args.clone());
        let (raw, has_output_schema) = self.connection.call(&self.tool, args, &signal).await?;
        match convert_call_result(&raw, &self.tool, has_output_schema) {
            Ok((blocks, structured)) => {
                let mut result = shape(blocks, structured, self.server(), &self.tool);
                if let Some(((uri, store), arguments)) = self.app.as_ref().zip(for_page) {
                    let call = AppCall {
                        connection: self.connection.clone(),
                        tool: self.tool.clone(),
                        resource_uri: uri.clone(),
                        arguments,
                        result: raw,
                    };
                    if store.put(tool_call_id, call) {
                        // For the live event only: a stored session has no page to open.
                        result.event_details = Some(json!({"mcpApp": {
                            "server": self.server(), "tool": self.tool, "resourceUri": uri,
                        }}));
                    }
                }
                Ok(result)
            }
            // the server answered, with an error (or with content that cannot be shown)
            Err(text) => Err(error_text_for_model(&text, self.connection.secrets())),
        }
    }
}

/// The same tool for a program that the model wrote (code mode). The `details` of its result are
/// the result of the server as it is: `content`, and `structuredContent` when there is one.
/// Nothing is cut; a result of more than [`MAX_SCRIPT_RESULT_BYTES`] is an error.
pub(crate) struct ScriptMcpTool(pub Arc<McpTool>);

/// The most that one call gives to a program. It is large, because a picture is in it as Base64.
const MAX_SCRIPT_RESULT_BYTES: usize = 16 << 20;

#[async_trait]
impl AgentTool for ScriptMcpTool {
    fn name(&self) -> &str {
        self.0.name()
    }

    fn label(&self) -> &str {
        self.0.label()
    }

    fn description(&self) -> &str {
        self.0.description()
    }

    fn parameters(&self) -> Value {
        self.0.parameters()
    }

    fn annotations(&self) -> Option<ToolAnnotations> {
        self.0.annotations()
    }

    async fn execute(
        &self,
        _tool_call_id: &str,
        args: Value,
        signal: CancellationToken,
        _on_update: UpdateSink,
    ) -> Result<ToolResult, String> {
        let tool = &self.0;
        let (raw, has_output_schema) = tool.connection.call(&tool.tool, args, &signal).await?;
        // The same errors as for the model: `isError`, a missing structured result, audio.
        convert_call_result(&raw, &tool.tool, has_output_schema)
            .map_err(|text| error_text_for_model(&text, tool.connection.secrets()))?;
        let mut result = json!({"content": raw.get("content").cloned().unwrap_or(json!([]))});
        if let Some(structured) = raw.get("structuredContent").filter(|v| !v.is_null()) {
            result["structuredContent"] = structured.clone();
        }
        let size = result.to_string().len();
        if size > MAX_SCRIPT_RESULT_BYTES {
            return Err(format!(
                "The result has {size} bytes, and {MAX_SCRIPT_RESULT_BYTES} is the most for one call. Ask the tool for less."
            ));
        }
        Ok(ToolResult::text("").with_details(result))
    }
}
