//! `zycode-mcp`: the MCP servers that an ACP client passes, connected for one session.
//!
//! A port of the `pi-mcp` extension of `pi-python` (`packages/pi-mcp/pi_mcp/`, design
//! `docs/specs/2026-10-23-mcp-extension-design.md`). An editor such as Zed hands the agent its
//! MCP servers in `session/new`, `session/load` and `session/resume`. Each session connects them:
//! stdio, Streamable HTTP and SSE servers, one connection per server and session. Their tools
//! reach the model as `mcp__<server>__<tool>`; `/mcp` shows the state of the servers.
//!
//! The JSON-RPC client is written here, with `tokio` and `reqwest`, after the wire behaviour of
//! the MCP Python SDK that `pi-mcp` uses (1.30): the same `initialize`, the same answers to the
//! requests of a server, the same session header of Streamable HTTP. Where `pi-rust` does
//! something else, plan §6 says so.
//!
//! Environment variables (as in `pi-mcp`):
//!   - `PI_MCP_STARTUP_TIMEOUT`: seconds a server may take to start (default 60)
//!   - `PI_MCP_CALL_TIMEOUT`: seconds a tool call may take (default 120)

pub mod apps;
pub mod connection;
pub mod errors;
pub mod jsonrpc;
pub mod manager;
pub mod names;
pub mod redact;
pub mod server;
pub mod settings;
pub mod shape;
pub mod tool;
pub mod transport;

pub use apps::{AppCall, AppCsp, AppResource, AppStore, ToolUi};
pub use connection::{ServerConnection, State};
pub use manager::{COMMAND, COMMAND_DESCRIPTION, Manager, NO_SERVERS, Notify};
pub use server::{ClientMcpServer, Transport, client_mcp_servers};
pub use settings::Settings;
