//! JSON-RPC 2.0 wire types, method names, and error codes for `zycode/*` control plane.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Semver string for the `zycode/*` daemon control-plane protocol.
///
/// A client and its daemon are updated apart, so each change here has a rule (Phase 4 design,
/// `docs/specs/2026-12-22-phase4-remote-protocol-design.md` §8). While the major version is 0:
///
/// - **A new event, method or optional field: raise the patch version.** An older client ignores
///   an event, a result block or a progress card that it does not know. A client of 1.9.0 or
///   older cannot: it loses the session at a new event.
/// - **A change or a removal, a new required field, or a new value of a closed set
///   ([`crate::SessionStatus`], [`crate::ApprovalKind`]): raise the minor version.** An older
///   client cannot read it, and [`crate::protocol_versions_compatible`] refuses the pair.
///
/// `tests/forward_compat.rs` records the events of the current version.
pub const PROTOCOL_VERSION: &str = "0.2.4";

/// JSON-RPC 2.0 version literal.
pub const JSONRPC_VERSION: &str = "2.0";

/// Standard & zycode domain JSON-RPC error codes.
pub mod error_codes {
    pub const PARSE_ERROR: i32 = -32700;
    pub const INVALID_REQUEST: i32 = -32600;
    pub const METHOD_NOT_FOUND: i32 = -32601;
    pub const INVALID_PARAMS: i32 = -32602;
    pub const INTERNAL_ERROR: i32 = -32603;

    pub const UNAUTHORIZED: i32 = -32001;
    pub const UNTRUSTED_PROJECT: i32 = -32010;
    pub const SESSION_NOT_FOUND: i32 = -32020;
    pub const APPROVAL_ALREADY_RESOLVED: i32 = -32030;
    pub const VERSION_MISMATCH: i32 = -32040;
    pub const ENGINE_ERROR: i32 = -32050;
    /// A remote client (`client_scope: "remote"`) asked for something only a local client may
    /// do. `data.reason` is [`super::REMOTE_CLIENT_FORBIDDEN_REASON`].
    pub const REMOTE_CLIENT_FORBIDDEN: i32 = -32060;
    /// The connection already has as many turns in progress as the daemon allows. Clients show the
    /// message of a code that they do not know, so a new code needs no new protocol version.
    pub const TOO_MANY_REQUESTS: i32 = -32070;
}

/// `data.reason` of [`error_codes::REMOTE_CLIENT_FORBIDDEN`].
pub const REMOTE_CLIENT_FORBIDDEN_REASON: &str = "remote_client_forbidden";

/// Canonical machine-readable error reason string for RM-3 Project Trust rejection.
pub const UNTRUSTED_PROJECT_REASON: &str = "untrusted_project";

/// `data.reason` of a new session whose folder is not on the daemon's computer.
pub const NO_SUCH_FOLDER_REASON: &str = "no_such_folder";

/// `zycode/*` JSON-RPC method names (roadmap §3.2.1 & §3.2.4).
pub mod methods {
    pub const DAEMON_HANDSHAKE: &str = "zycode/daemon/handshake";
    pub const DAEMON_STATUS: &str = "zycode/daemon/status";
    pub const DAEMON_DRAIN_AND_RESTART: &str = "zycode/daemon/drain_and_restart";
    pub const DAEMON_ATTACH: &str = "zycode/daemon/attach";
    pub const DAEMON_DETACH: &str = "zycode/daemon/detach";
    pub const DAEMON_EVENT: &str = "zycode/daemon/event";
    /// Notification (daemon to client): see [`crate::SessionsChangedNotification`].
    pub const DAEMON_SESSIONS_CHANGED: &str = "zycode/daemon/sessions_changed";

    pub const SESSION_CREATE: &str = "zycode/session/create";
    pub const SESSION_LIST: &str = "zycode/session/list";
    pub const SESSION_HISTORY: &str = "zycode/session/history";
    pub const SESSION_HISTORY_PAGE: &str = "zycode/session/history_page";
    pub const SESSION_LOAD: &str = "zycode/session/load";
    pub const SESSION_CLOSE: &str = "zycode/session/close";
    pub const SESSION_DELETE: &str = "zycode/session/delete";
    pub const SESSION_PROMPT: &str = "zycode/session/prompt";
    pub const SESSION_CANCEL: &str = "zycode/session/cancel";
    pub const SESSION_COMPACT: &str = "zycode/session/compact";
    /// The session's context, part by part (ACP `X13`, `pi/session/context`).
    pub const SESSION_CONTEXT: &str = "zycode/session/context";
    /// The page of a tool call of an MCP server (ACP `X17`): open it, close it. A local client only.
    pub const SESSION_MCP_APP_OPEN: &str = "zycode/session/mcp_app_open";
    pub const SESSION_MCP_APP_CLOSE: &str = "zycode/session/mcp_app_close";
    pub const SESSION_STEER: &str = "zycode/session/steer";
    pub const SESSION_BTW: &str = "zycode/session/btw";
    pub const SESSION_BTW_CANCEL: &str = "zycode/session/btw_cancel";
    pub const SESSION_SET_PERMISSION_MODE: &str = "zycode/session/set_permission_mode";
    pub const SESSION_SET_THINKING_LEVEL: &str = "zycode/session/set_thinking_level";
    pub const SESSION_SET_MODEL: &str = "zycode/session/set_model";

    pub const APPROVAL_RESPOND: &str = "zycode/approval/respond";
    /// The user's answer to a form question ([`crate::QuestionRespondRequest`]).
    pub const QUESTION_RESPOND: &str = "zycode/question/respond";
    /// The open form questions of one session ([`crate::QuestionListResponse`]), for a client
    /// that attaches while a question waits.
    pub const QUESTION_LIST: &str = "zycode/question/list";
    /// What this connection can do ([`crate::ClientCapabilitiesRequest`]); added in 0.2.1.
    pub const DAEMON_CAPABILITIES: &str = "zycode/daemon/capabilities";

    pub const WORKSPACE_REGISTER: &str = "zycode/workspace/register";
    pub const WORKSPACE_LIST: &str = "zycode/workspace/list";
    pub const WORKSPACE_REMOVE: &str = "zycode/workspace/remove";
    pub const WORKSPACE_TRUST_STATUS: &str = "zycode/workspace/trust_status";
    pub const WORKSPACE_TRUST_SET: &str = "zycode/workspace/trust_set";
    pub const WORKSPACE_WORKTREE_CREATE: &str = "zycode/workspace/worktree_create";
    pub const WORKSPACE_WORKTREE_LIST: &str = "zycode/workspace/worktree_list";
    pub const WORKSPACE_WORKTREE_MERGE: &str = "zycode/workspace/worktree_merge";
    pub const WORKSPACE_WORKTREE_REMOVE: &str = "zycode/workspace/worktree_remove";
    pub const WORKSPACE_GIT_STATUS: &str = "zycode/workspace/git_status";
    pub const WORKSPACE_GIT_DIFF: &str = "zycode/workspace/git_diff";
    pub const WORKSPACE_STAGE: &str = "zycode/workspace/stage";
    pub const WORKSPACE_UNSTAGE: &str = "zycode/workspace/unstage";
    pub const WORKSPACE_REVERT: &str = "zycode/workspace/revert";
    pub const WORKSPACE_COMMIT: &str = "zycode/workspace/commit";
    pub const WORKSPACE_PUSH: &str = "zycode/workspace/push";
    pub const WORKSPACE_CREATE_PR: &str = "zycode/workspace/create_pr";
    pub const WORKSPACE_LIST_FILES: &str = "zycode/workspace/list_files";

    pub const CONFIG_GET: &str = "zycode/config/get";
    pub const CONFIG_UPDATE: &str = "zycode/config/update";
    pub const CONFIG_SECRET_SET: &str = "zycode/config/secret_set";
    pub const CONFIG_SECRET_DELETE: &str = "zycode/config/secret_delete";
    pub const CONFIG_MCP_LIST: &str = "zycode/config/mcp_list";
    pub const CONFIG_MCP_SAVE: &str = "zycode/config/mcp_save";
    pub const CONFIG_SKILLS_LIST: &str = "zycode/config/skills_list";
    pub const CONFIG_SKILLS_UPDATE: &str = "zycode/config/skills_update";
    pub const HANDOFF_OPEN: &str = "zycode/handoff/open";

    /// Make a pairing link ([`crate::PairStartResponse`]). The three `zycode/remote/*` requests
    /// are for a local client only; added in 0.2.3.
    pub const REMOTE_PAIR_START: &str = "zycode/remote/pair_start";
    /// The paired devices ([`crate::RemoteDevicesResponse`]).
    pub const REMOTE_DEVICES: &str = "zycode/remote/devices";
    /// Remove a device and close its connections ([`crate::RevokeDeviceRequest`]).
    pub const REMOTE_REVOKE: &str = "zycode/remote/revoke";
    /// Notification (daemon to a device that pairs): see [`crate::PairedNotification`].
    pub const REMOTE_PAIRED: &str = "zycode/remote/paired";
    /// Notification (daemon to a device): see [`crate::RefusedNotification`].
    pub const REMOTE_REFUSED: &str = "zycode/remote/refused";
}

/// JSON-RPC 2.0 request frame.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RpcRequest {
    pub jsonrpc: String,
    pub id: Value,
    pub method: String,
    #[serde(default = "default_null")]
    pub params: Value,
}

impl RpcRequest {
    pub fn new(id: impl Into<Value>, method: impl Into<String>, params: Value) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_owned(),
            id: id.into(),
            method: method.into(),
            params,
        }
    }
}

/// JSON-RPC 2.0 error object.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RpcError {
    pub code: i32,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl RpcError {
    pub fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }

    pub fn with_reason(code: i32, reason: &str, detail: impl Into<String>) -> Self {
        Self {
            code,
            message: detail.into(),
            data: Some(serde_json::json!({ "reason": reason })),
        }
    }

    pub fn untrusted_project(path: &str) -> Self {
        Self::with_reason(
            error_codes::UNTRUSTED_PROJECT,
            UNTRUSTED_PROJECT_REASON,
            format!("Project is not trusted for git/worktree operations: {path}"),
        )
    }

    pub fn remote_client_forbidden(detail: impl Into<String>) -> Self {
        Self::with_reason(
            error_codes::REMOTE_CLIENT_FORBIDDEN,
            REMOTE_CLIENT_FORBIDDEN_REASON,
            detail,
        )
    }

    pub fn unauthorized(detail: impl Into<String>) -> Self {
        Self::with_reason(error_codes::UNAUTHORIZED, "unauthorized", detail)
    }
}

/// JSON-RPC 2.0 response frame.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RpcResponse {
    pub jsonrpc: String,
    pub id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcError>,
}

impl RpcResponse {
    pub fn ok(id: Value, result: Value) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_owned(),
            id,
            result: Some(result),
            error: None,
        }
    }

    pub fn err(id: Value, error: RpcError) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_owned(),
            id,
            result: None,
            error: Some(error),
        }
    }
}

/// JSON-RPC 2.0 one-way notification frame (no `id`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RpcNotification {
    pub jsonrpc: String,
    pub method: String,
    pub params: Value,
}

impl RpcNotification {
    pub fn new(method: impl Into<String>, params: Value) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_owned(),
            method: method.into(),
            params,
        }
    }
}

fn default_null() -> Value {
    Value::Null
}
