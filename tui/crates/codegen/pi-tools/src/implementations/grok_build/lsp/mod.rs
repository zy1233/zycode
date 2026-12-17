//! `lsp` tool - code intelligence via language servers.
//!
//! Implementation is in `implementations::lsp`. This module provides the
//! `LspTool` (Tool trait impl) under the `GrokBuild` namespace.
use crate::types::output::ToolOutput;

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct LspToolOutput(pub String);

impl pi_tool_runtime::ToolOutput for LspToolOutput {}

impl From<LspToolOutput> for ToolOutput {
    fn from(o: LspToolOutput) -> Self {
        ToolOutput::Text(o.0.into())
    }
}



