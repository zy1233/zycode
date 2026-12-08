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
}

/// `zycode/daemon/handshake` response.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HandshakeResponse {
    pub daemon_epoch: String,
    pub daemon_version: String,
    pub protocol_version: String,
    pub compatible: bool,
    pub engine_default: String,
}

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
}

/// `zycode/session/create` request.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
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

/// `zycode/session/prompt` request.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PromptRequest {
    pub session_id: String,
    pub text: String,
}

/// `zycode/session/steer` (`X9`) request.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SteerRequest {
    pub session_id: String,
    pub steer_id: String,
    pub text: String,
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

/// Check major-version compatibility between client and daemon protocol versions.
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
