//! Grok tools library.

/// Default maximum output size (in bytes) for tool results sent to the model.
/// 40 KB ≈ 10 000 tokens
pub(crate) const DEFAULT_TOOL_OUTPUT_BYTES: usize = 40_000;


/// MCP inline tool-result cap (`MCP_MAX_OUTPUT_BYTES` and host/env helpers).


pub mod computer;
pub mod implementations;
pub mod mcp_elicitation;
pub mod notification;
pub(crate) mod registry;
pub mod reminders;
pub mod tool_taxonomy;
pub mod types;
pub mod util;
pub use implementations::grok_build::is_task_tool_id;
pub use implementations::SEARCH_TOOL_NAME;
pub use implementations::USE_TOOL_NAME;
