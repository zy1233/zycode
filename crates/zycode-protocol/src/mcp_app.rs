//! MCP Apps on the wire between an engine, the daemon and its local clients (register item X17
//! in `docs/specs/2026-11-05-acp-extension-registry.md`).
//!
//! The engine marks a finished tool call that has an interactive page with
//! `_meta["pi/mcpApp"]`. A client that wants to show the page asks for its address with
//! `pi/session/mcp_app_open`, and shows it in a web view or a browser. The pages are served by
//! the engine on `127.0.0.1`, so only a client on the same computer can use them.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The key in `_meta` of a `tool_call_update`.
pub const ACP_MCP_APP_META: &str = "pi/mcpApp";
/// The capability key in `_meta["pi/capabilities"]`: a client that can show the pages sends it,
/// and an engine whose `[mcp_apps] enabled` is on.
pub const ACP_MCP_APPS_CAPABILITY: &str = "mcpApps";
/// Open the page of a tool call (an ACP request, `_pi/session/mcp_app_open` on the wire).
pub const ACP_MCP_APP_OPEN_METHOD: &str = "pi/session/mcp_app_open";
/// End it.
pub const ACP_MCP_APP_CLOSE_METHOD: &str = "pi/session/mcp_app_close";

/// `_meta["pi/mcpApp"]`: the page of a finished tool call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpAppRef {
    /// The MCP server of the tool.
    pub server: String,
    /// The name of the tool on its server.
    pub tool: String,
    #[serde(rename = "resourceUri", alias = "resource_uri")]
    pub resource_uri: String,
}

/// `zycode/session/mcp_app_open`: open the page of a finished tool call. For a local client only.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpAppOpenRequest {
    pub session_id: String,
    pub tool_call_id: String,
    /// `light` or `dark`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    /// A BCP 47 language tag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    /// The page opens in the user's own browser, not in a web view of the client.
    #[serde(default)]
    pub browser: bool,
}

/// The answer to [`McpAppOpenRequest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpAppOpenResponse {
    /// For [`McpAppCloseRequest`].
    #[serde(alias = "appId")]
    pub app_id: String,
    /// `http://127.0.0.1:<port>/<key>/`. The key opens the page, so the address is a secret of
    /// this user: a client shows it and does not write it to a log.
    pub url: String,
    #[serde(
        default,
        alias = "prefersBorder",
        skip_serializing_if = "Option::is_none"
    )]
    pub prefers_border: Option<bool>,
}

/// `zycode/session/mcp_app_close`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpAppCloseRequest {
    pub session_id: String,
    pub app_id: String,
}

/// The page in the `_meta` of an ACP update; `None` when there is none, or it is not valid.
pub fn mcp_app_from_meta(meta: Option<&Value>) -> Option<McpAppRef> {
    let value = meta?.get(ACP_MCP_APP_META)?;
    serde_json::from_value(value.clone()).ok()
}
