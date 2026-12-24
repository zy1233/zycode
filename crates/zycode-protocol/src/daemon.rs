//! RM-2 daemon discovery, handshake, status, and drain-and-restart wire types (roadmap §3.2.2).

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Atomic discovery metadata written to `<home>/daemon/daemon.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DaemonDiscovery {
    pub pid: u32,
    pub daemon_epoch: String,
    pub daemon_version: String,
    pub protocol_version: String,
    pub ipc_endpoint: String,
    pub ws_port: u16,
    pub started_at_ms: u64,
    /// Port of the Agent Host Protocol endpoint, when the daemon serves one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ahp_port: Option<u16>,
    /// HTTP path of the AHP WebSocket endpoint (`/ahp`), with `ahp_port`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ahp_path: Option<String>,
}

/// `zycode/daemon/handshake` request (carries 256-bit hex `daemon.token`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HandshakeRequest {
    pub token: String,
    pub client_name: String,
    pub client_version: String,
    pub protocol_version: String,
    /// `"local"` (none: local) or `"remote"`. A remote connection (the chat gateway) gets the
    /// narrower rights of a remote client (chat gateway design §13.6; audit D9). A connection
    /// that is remote stays remote. Another value is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_scope: Option<String>,
}

/// The `client_scope` of a remote client in [`HandshakeRequest`].
pub const CLIENT_SCOPE_REMOTE: &str = "remote";
/// The `client_scope` of a local client (the default).
pub const CLIENT_SCOPE_LOCAL: &str = "local";

/// `zycode/daemon/handshake` response.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HandshakeResponse {
    pub daemon_epoch: String,
    pub daemon_version: String,
    pub protocol_version: String,
    pub compatible: bool,
    pub engine_default: String,
    /// Whether the daemon found a `pi-rust` program, so that a session can ask for
    /// `engine = "rust"`. A daemon of 1.10.0 or older does not say it (false).
    #[serde(default)]
    pub rust_available: bool,
    /// The scope the daemon gave this connection (`local` or `remote`).
    #[serde(default = "default_client_scope")]
    pub client_scope: String,
    /// `[daemon] remote_always_approve`: the daemon lets a remote client choose
    /// `always-approve`. A client on another computer does not offer the mode without it.
    #[serde(default)]
    pub remote_always_approve: bool,
}

fn default_client_scope() -> String {
    CLIENT_SCOPE_LOCAL.to_owned()
}

/// `zycode/daemon/sessions_changed` notification: the daemon sends it to every `zycode/*`
/// connection when a session opens in it (`session/create`, `session/load`) or leaves it
/// (`session/close`, `session/delete`), whoever asked. A client refreshes its list of sessions;
/// the notification carries no more than the id (added 2026-12-12: a session that the chat
/// gateway opened did not show in the desktop app until a refresh).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionsChangedNotification {
    pub session_id: String,
    /// [`SESSION_CHANGE_ADDED`] or [`SESSION_CHANGE_REMOVED`].
    pub change: String,
}

/// `change` of a session that opened in the daemon.
pub const SESSION_CHANGE_ADDED: &str = "added";
/// `change` of a session that was closed or deleted.
pub const SESSION_CHANGE_REMOVED: &str = "removed";

/// `zycode/daemon/drain_and_restart` request.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct DrainAndRestartRequest {
    #[serde(default)]
    pub force: bool,
}

/// `zycode/daemon/drain_and_restart` response.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DrainAndRestartResponse {
    pub drained: bool,
    pub active_turns: usize,
    pub pending_approvals: usize,
    pub daemon_epoch: String,
}

/// `zycode/daemon/status` response.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DaemonStatusResponse {
    pub daemon_epoch: String,
    pub pid: u32,
    pub active_turns: usize,
    pub pending_approvals: usize,
    pub attached_clients: usize,
    pub session_count: usize,
    /// The configuration opens a port for paired devices. A local client that ends must not stop
    /// this daemon, also when it is the only one: a device could not reach it any more.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub remote_access: bool,
}

/// `zycode/session/create` request.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct CreateSessionRequest {
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// `python`, `rust` or `mock`; none: the daemon's default (`engine_default` of the
    /// handshake). Another name is refused (`unknown_engine`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_root: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_path: Option<String>,
}

/// `zycode/session/create` response.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CreateSessionResponse {
    pub session_id: String,
    pub daemon_epoch: String,
    pub engine: String,
}

/// Summary of one saved conversation file under `<home>/sessions/*.jsonl`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PersistedSessionSummary {
    pub session_id: String,
    pub cwd: String,
    pub title: String,
    pub created_at: String,
    pub updated_at_ms: u64,
}

/// `zycode/session/history` request.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ListSessionHistoryRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

/// `zycode/session/history_page` request for upward timeline pagination.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct HistoryPageRequest {
    pub session_id: String,
    pub before_index: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

/// `zycode/session/history_page` response.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HistoryPageResponse {
    pub messages: Vec<crate::CommittedMessage>,
    pub start_index: usize,
    pub has_more: bool,
    pub total_messages: usize,
}

/// `zycode/session/load` request (resumes a persisted JSONL conversation or returns an already-open session).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LoadSessionRequest {
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<String>,
    /// As in [`CreateSessionRequest`]. Both agents read the same session files, so a chat
    /// started on one engine continues on the other. Not used when the session is open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
}

/// `zycode/session/load` response.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LoadSessionResponse {
    pub session_id: String,
    pub daemon_epoch: String,
    pub engine: String,
    pub cwd: String,
    pub already_open: bool,
}

/// Attachment (currently base64 image) included on `PromptRequest` or `SteerRequest`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PromptAttachment {
    #[serde(default = "default_attachment_kind")]
    pub kind: String,
    pub mime_type: String,
    pub data: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

fn default_attachment_kind() -> String {
    "image".to_owned()
}

/// `zycode/session/prompt` request.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PromptRequest {
    pub session_id: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<PromptAttachment>,
}

/// `zycode/session/compact` request.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct CompactSessionRequest {
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
}

/// `zycode/session/context` request: the session's context, part by part (ACP `X13`).
/// `count` is `None` or `"local"` for the local count, `"provider"` for the provider's count.
/// The result is the agent's `pi/session/context` result, unchanged.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionContextRequest {
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<String>,
}

/// `zycode/session/steer` (`X9`) request.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SteerRequest {
    pub session_id: String,
    pub steer_id: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<PromptAttachment>,
}

/// `zycode/session/steer` response.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SteerResponse {
    pub queued: bool,
    pub steer_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// `zycode/session/btw` (`X10`) request.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BtwRequest {
    pub session_id: String,
    pub btw_id: String,
    pub text: String,
    #[serde(default)]
    pub history: Vec<Value>,
}

/// `zycode/session/btw_cancel` request.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct BtwCancelRequest {
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub btw_id: Option<String>,
}

/// `zycode/session/btw` response.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BtwResponse {
    pub btw_id: String,
    pub text: String,
    pub stop_reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `zycode/approval/respond` request.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApprovalRespondRequest {
    pub session_id: String,
    pub request_id: String,
    pub decision: String,
}

/// `zycode/approval/respond` response.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApprovalRespondResponse {
    pub claimed: bool,
    pub request_id: String,
    pub decision: String,
}

/// `zycode/daemon/capabilities` request: what the client of this connection can do. A daemon
/// older than 0.2.1 answers "method not found"; the client goes on without the feature.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ClientCapabilitiesRequest {
    /// The client shows the agent's form questions (`ask_user_question`) of the sessions that it
    /// attaches to after this request, and answers them with `zycode/question/respond`.
    #[serde(default)]
    pub questions: bool,
}

/// `zycode/question/respond` request: the ACP result of the question (`{"action": "accept",
/// "content": {...}}`, or `{"action": "cancel"}`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct QuestionRespondRequest {
    pub session_id: String,
    pub request_id: String,
    pub result: serde_json::Value,
}

/// `zycode/question/respond` response: `claimed` is false when the question was answered or
/// closed already.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct QuestionRespondResponse {
    pub claimed: bool,
    pub request_id: String,
}

/// `zycode/question/list` response: the open questions of the session, oldest first.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct QuestionListResponse {
    pub questions: Vec<crate::PendingQuestion>,
}

/// `zycode/workspace/revert` request (trust-gated).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkspaceRevertRequest {
    pub path: String,
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default)]
    pub include_untracked: bool,
}

/// `zycode/workspace/create_pr` request (trust-gated `gh pr create`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkspaceCreatePrRequest {
    pub path: String,
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    #[serde(default)]
    pub draft: bool,
}

/// `zycode/workspace/create_pr` response.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkspaceCreatePrResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    pub output: String,
}

/// `zycode/workspace/list_files` request (pure filesystem walk for `@` mentions).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkspaceListFilesRequest {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

/// `zycode/handoff/open` request (IDE at file/line or system terminal).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct HandoffOpenRequest {
    pub path: String,
    #[serde(default = "default_handoff_target")]
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ide: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
}

fn default_handoff_target() -> String {
    "ide".to_owned()
}

/// Can a client and a daemon with these protocol versions work together? The major versions must
/// be equal; while it is 0, the minor versions too. The patch version does not matter: see the
/// rule at [`crate::PROTOCOL_VERSION`].
pub fn protocol_versions_compatible(client_ver: &str, daemon_ver: &str) -> bool {
    let parse_major_minor = |v: &str| -> Option<(u64, u64)> {
        let mut parts = v.split('.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next()?.parse().ok()?;
        Some((major, minor))
    };
    match (parse_major_minor(client_ver), parse_major_minor(daemon_ver)) {
        (Some((0, c_min)), Some((0, d_min))) => c_min == d_min,
        (Some((c_maj, _)), Some((d_maj, _))) => c_maj == d_maj,
        _ => false,
    }
}
