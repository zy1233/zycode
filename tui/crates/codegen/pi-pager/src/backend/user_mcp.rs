//! The user's MCP servers (`<home>/mcp.json`, the desktop app's MCP settings) for the engine
//! that `zypi` starts itself. The daemon passes the same list (`zycode_protocol::acp_mcp_servers`)
//! to the engine of the desktop app and `zypi attach`.

use agent_client_protocol as acp;

/// The MCP servers of `<home>/mcp.json`, for `session/new` and `session/load`: the list that the
/// daemon gives the engine for the desktop app and `zypi attach`
/// ([`zycode_protocol::acp_mcp_servers`], with the secrets of `${NAME}` resolved). A server that
/// the ACP library cannot read is left out with a log line; a missing or broken file is none.
pub(crate) fn user_mcp_servers() -> Vec<acp::McpServer> {
    let Some(home) = zycode_protocol::home::resolve_home(None).map(|h| h.read_path) else {
        return Vec::new();
    };
    mcp_servers_from_json(zycode_protocol::acp_mcp_servers(&home))
}

/// [`user_mcp_servers`] after the file is read: JSON records as ACP's `McpServer`.
pub(crate) fn mcp_servers_from_json(records: Vec<serde_json::Value>) -> Vec<acp::McpServer> {
    records
        .into_iter()
        .filter_map(|record| {
            let name = record
                .get("name")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_owned();
            match serde_json::from_value::<acp::McpServer>(record) {
                Ok(server) => Some(server),
                Err(e) => {
                    tracing::warn!(server = %name, error = %e, "mcp.json: a server is left out");
                    None
                }
            }
        })
        .collect()
}
